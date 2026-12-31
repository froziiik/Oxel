//! Replaces Oxel with a newer release, on the Mac.
//!
//! A release has `SHA256SUMS` and its signature, made with a key that only the release job has. Its public half is part of
//! Oxel. The names in that list hold the version, so an old release can't pass for a new one. Only a disk image with a
//! checksum from there is ever opened. It isn't marked as a download as other files are, because the signature is the
//! check, and a stronger one: GitHub or whoever gets into the account there can't make it.
//!
//! The new app waits next to the old one. When the user restarts, the running app verifies the unpacked bundle again,
//! hands its Keychain tokens to the new binary over a stdin pipe so `login.keychain-db` binds them to the new build's
//! `cdhash`, and then a small script waits for Oxel to end, swaps them and starts the new one. It puts the old one back
//! if the new one doesn't get to its first window.

use std::{
    fs::{File, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use github::{
    ApiError, Client,
    auth::Tokens,
    code::{Release, ReleaseAsset},
};
use sha2::{Digest, Sha256};
use store::Change;

use crate::{Engine, Inner};

/// Passed to the unpacked update binary on macOS right before swapping so it can re-save Keychain
/// items under its own `cdhash` Partition ID. Tokens arrive on stdin only.
pub const ADOPT_KEYCHAIN_ARG: &str = "--adopt-keychain";

/// The public half of the key that signs releases, in hex. `tools/make-signing-keys.sh` writes it.
const KEY: &str = include_str!("../../../assets/update-key.pub");
const SUMS: &str = "SHA256SUMS";
const SIGNATURE: &str = "SHA256SUMS.sig";
const IDENTIFIER: &str = "dev.oxel.Oxel";
/// The lists are tiny. Whatever is larger is something else.
const SMALL: usize = 64 << 10;
const TELL: Duration = Duration::from_millis(150);
const ADOPT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Update {
    #[default]
    None,
    /// How much of the disk image is here, in percent.
    Loading(u64),
    /// It waits next to this one for a restart.
    Ready(Prepared),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub version: String,
    app: PathBuf,
    new: PathBuf,
    cdhash: String,
}

/// The app that a program belongs to.
fn bundle_of(program: &Path) -> Option<PathBuf> {
    let app = program.parent()?.parent()?.parent()?;
    (app.extension()? == "app" && program.starts_with(app.join("Contents/MacOS"))).then(|| app.to_path_buf())
}

/// Where Oxel is, if it can be replaced there. Not on a disk image, not in the copy macOS runs from elsewhere while an
/// app wasn't moved out of the downloads, and not in a folder that belongs to somebody else.
pub fn place() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let app = bundle_of(&std::env::current_exe().ok()?)?;
    let parent = app.parent()?;
    let moved = app.components().any(|part| part.as_os_str() == "AppTranslocation");
    (!moved && writable(parent) && writable(&app)).then_some(app)
}

#[cfg(unix)]
fn writable(folder: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(folder.as_os_str().as_bytes()) else { return false };
    // SAFETY: the path ends with a zero and lives through the call.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(not(unix))]
fn writable(_: &Path) -> bool {
    false
}

fn image_name(version: &str) -> String {
    format!("Oxel-{version}.dmg")
}

fn asset<'a>(release: &'a Release, name: &str) -> Option<&'a ReleaseAsset> {
    release.assets.iter().find(|a| a.name == name)
}

/// Whether a release has what an update needs. The first ones have no signature.
pub fn fits(release: &Release, version: &str) -> bool {
    [SUMS, SIGNATURE, &image_name(version)].iter().all(|name| asset(release, name).is_some())
}

fn key(hex: &str) -> Option<Vec<u8>> {
    let hex = hex.trim();
    (hex.len() == 64 && hex.is_ascii()).then_some(())?;
    (0..64).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok()).collect()
}

/// The checksum of a version's disk image, if the list is really ours.
fn signed_sum(sums: &[u8], signature: &[u8], public: &str, version: &str) -> Result<String, String> {
    let ours = key(public).is_some_and(|key| {
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key).verify(sums, signature).is_ok()
    });
    if !ours {
        return Err("the update isn't signed by Oxel's developer".into());
    }
    let wanted = image_name(version);
    let list = std::str::from_utf8(sums).map_err(|_| "the list of checksums is unreadable")?;
    let mut found = list.lines().filter_map(|line| {
        let (sum, name) = line.split_once(char::is_whitespace)?;
        (name.trim_start().trim_start_matches('*') == wanted).then(|| sum.to_ascii_lowercase())
    });
    match (found.next(), found.next()) {
        (Some(sum), None) if sum.len() == 64 => Ok(sum),
        _ => Err("the signed list doesn't have this version".into()),
    }
}

struct Limited(Vec<u8>);

impl Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.0.len() + bytes.len() > SMALL {
            return Err(std::io::Error::other("the file is too large"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Maximum allowed size of an update disk image (512 MiB).
const MAX_DMG: u64 = 512 << 20;

struct Hashed(BufWriter<File>, Sha256, u64);

impl Write for Hashed {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.2.saturating_add(bytes.len() as u64) > MAX_DMG {
            return Err(std::io::Error::other("the disk image is too large"));
        }
        let written = self.0.write(bytes)?;
        self.1.update(&bytes[..written]);
        self.2 += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// Loads the disk image of a release into `folder`, if its signature and checksum are right.
fn load(
    client: &Client,
    repo: &str,
    release: &Release,
    version: &str,
    public: &str,
    folder: &Path,
    progress: &dyn Fn(u64) -> bool,
) -> Result<PathBuf, String> {
    let find = |name: &str| asset(release, name).ok_or_else(|| format!("the release has no {name}"));
    let path = |asset: &ReleaseAsset| format!("/repos/{repo}/releases/assets/{}", asset.id);
    let small = |name: &str| {
        let mut to = Limited(vec![]);
        client.download_file(&path(find(name)?), &mut to, &|_| true).map_err(|e| e.to_string())?;
        Ok::<_, String>(to.0)
    };
    let sum = signed_sum(&small(SUMS)?, &small(SIGNATURE)?, public, version)?;
    let image = find(&image_name(version))?;
    if image.size > MAX_DMG {
        return Err("the disk image is too large".into());
    }
    let at = folder.join("Oxel.dmg");
    let file = File::create(&at).map_err(|e| e.to_string())?;
    let mut to = Hashed(BufWriter::new(file), Sha256::new(), 0);
    let percent = |got: u64| progress((got.min(image.size) * 100).checked_div(image.size).unwrap_or(0));
    client.download_file(&path(image), &mut to, &percent).map_err(|e| e.to_string())?;
    to.flush().map_err(|e| e.to_string())?;
    let got: String = to.1.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != sum {
        return Err("the file has another checksum than the signed one".into());
    }
    Ok(at)
}

fn run(program: &str, args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let said = Command::new(program).args(args).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if said.status.success() {
        return Ok(String::from_utf8_lossy(&said.stdout).trim().to_string());
    }
    let why = String::from_utf8_lossy(&said.stderr);
    Err(format!("{}: {}", program.rsplit('/').next().unwrap_or(program), why.lines().last().unwrap_or("failed")))
}

/// Takes the image off again, also after an error.
struct Mounted(PathBuf);

impl Drop for Mounted {
    fn drop(&mut self) {
        let _ = run("/usr/bin/hdiutil", &["detach".as_ref(), "-quiet".as_ref(), "-force".as_ref(), self.0.as_ref()]);
    }
}

fn beside(app: &Path, what: &str) -> PathBuf {
    app.with_file_name(format!(".Oxel-{what}.app"))
}

/// Extracts the strongest code-directory hash reported by `codesign -dvvv`.
fn parse_cdhash(output: &str) -> Option<String> {
    let valid = |value: &str| {
        let value = value.trim();
        (value.len() >= 40 && value.bytes().all(|b| b.is_ascii_hexdigit())).then(|| value.to_ascii_lowercase())
    };
    let full = output.lines().find_map(|line| line.strip_prefix("CandidateCDHashFull sha256=").and_then(valid));
    full.or_else(|| output.lines().find_map(|line| line.strip_prefix("CDHash=").and_then(valid)))
}

/// Verifies that `bundle` is an intact, validly signed Oxel app and returns its `cdhash`.
fn verify_bundle(bundle: &Path) -> Result<String, String> {
    run("/usr/bin/codesign", &["--verify".as_ref(), "--strict".as_ref(), "--deep".as_ref(), bundle.as_ref()])?;
    let info = bundle.join("Contents/Info.plist");
    let words = ["-extract", "CFBundleIdentifier", "raw", "-o", "-"].map(std::ffi::OsStr::new);
    let id = run("/usr/bin/plutil", &[&words[..], &[info.as_ref()]].concat())?;
    if id != IDENTIFIER {
        return Err(format!("the disk image has another app: {id}"));
    }
    let said = Command::new("/usr/bin/codesign")
        .arg("-dvvv")
        .arg(bundle)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !said.status.success() {
        let why = String::from_utf8_lossy(&said.stderr);
        return Err(format!("codesign: {}", why.lines().last().unwrap_or("failed")));
    }
    // `codesign -d` writes signature metadata to stderr.
    let details = String::from_utf8_lossy(&said.stderr);
    parse_cdhash(&details).ok_or_else(|| "codesign: missing CDHash".into())
}

/// Copies the app in a disk image next to the one that runs, and looks whether it is whole and really Oxel.
fn unpack(image: &Path, app: &Path, folder: &Path) -> Result<(PathBuf, String), String> {
    let mount = folder.join("image");
    std::fs::create_dir_all(&mount).map_err(|e| e.to_string())?;
    let flags = ["attach", "-quiet", "-readonly", "-nobrowse", "-noautoopen", "-mountpoint"].map(std::ffi::OsStr::new);
    run("/usr/bin/hdiutil", &[&flags[..], &[mount.as_ref(), image.as_ref()]].concat())?;
    let mounted = Mounted(mount);
    let new = beside(app, "new");
    let _ = std::fs::remove_dir_all(&new);
    let check = || {
        run("/usr/bin/ditto", &[mounted.0.join("Oxel.app").as_ref(), new.as_ref()])?;
        verify_bundle(&new)
    };
    let cdhash = check().inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&new);
    })?;
    Ok((new, cdhash))
}

struct ChildGuard(Option<Child>);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Runs `program --adopt-keychain` with `payload` on stdin and waits up to `timeout`.
fn run_adopt_helper(program: &Path, payload: &[u8], timeout: Duration) -> Result<(), String> {
    let mut child = Command::new(program)
        .arg(ADOPT_KEYCHAIN_ARG)
        .env_remove("GPUI_KIT_DRIVER")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take();
    let mut guard = ChildGuard(Some(child));
    if let Some(mut pipe) = stdin.take() {
        pipe.write_all(payload).map_err(|e| e.to_string())?;
        pipe.flush().map_err(|e| e.to_string())?;
    }
    let deadline = Instant::now() + timeout;
    loop {
        let status = guard
            .0
            .as_mut()
            .ok_or_else(|| "helper exited unexpectedly".to_string())?
            .try_wait()
            .map_err(|e| e.to_string())?;
        if let Some(status) = status {
            guard.0 = None;
            return if status.success() { Ok(()) } else { Err(format!("helper exited with {status}")) };
        }
        if Instant::now() >= deadline {
            return Err("helper timed out".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// Acquires the same per-account lock files that `Session::renew` uses, in sorted order.
fn lock_accounts(lock_dir: &Path, accounts: &[u64]) -> Vec<File> {
    if std::fs::create_dir_all(lock_dir).is_err() {
        return vec![];
    }
    let mut ids = accounts.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let mut guards = Vec::with_capacity(ids.len());
    for id in ids {
        let path = lock_dir.join(format!("{id}.lock"));
        if let Ok(file) = OpenOptions::new().create(true).truncate(false).write(true).open(path)
            && file.lock().is_ok()
        {
            guards.push(file);
        }
    }
    guards
}

/// Where the new version says that it got to its first window.
fn started(home: &Path) -> PathBuf {
    home.join("update/started")
}

/// Says to the script that this version works. Does nothing if Oxel wasn't just replaced.
pub fn say_started(home: &Path) {
    let mark = started(home);
    if mark.parent().is_some_and(Path::exists) {
        let _ = std::fs::write(mark, "");
    }
}

/// $1 Oxel's process, $2 the app, $3 the new one, $4 where the old one goes, $5 the mark of a start.
const SWAP: &str = r#"
n=0
while kill -0 "$1" 2>/dev/null; do
  n=$((n + 1)); [ "$n" -lt 1200 ] || exit 1
  sleep 0.1
done
rm -rf "$4"; rm -f "$5"
mv "$2" "$4" || { /usr/bin/open -n "$2"; exit 1; }
mv "$3" "$2" || { mv "$4" "$2"; /usr/bin/open -n "$2"; exit 1; }
/usr/bin/open -n "$2"
n=0
while [ ! -e "$5" ]; do
  n=$((n + 1))
  if [ "$n" -gt 90 ]; then
    # Slow is fine, as long as it runs.
    if ps -Ao comm= | grep -Fqx "$2/Contents/MacOS/oxel"; then
      rm -rf "$4"
      exit 0
    fi
    mv "$2" "$3" && mv "$4" "$2" && rm -rf "$3"
    /usr/bin/open -n "$2"
    exit 1
  fi
  sleep 1
done
rm -rf "$4"
"#;

impl Inner {
    fn set_update(&self, update: Update) {
        self.state().update = update;
        self.store.announce(Change::Transfers);
    }

    fn prepare(&self, account: u64, repo: &str, release: &Release, version: &str) -> Result<Prepared, String> {
        let app = place().ok_or("Oxel can't be replaced where it is. Move it into Applications")?;
        let client = self.client(account).ok_or_else(|| ApiError::SignedOut.to_string())?;
        let updates = self.config.home.join("update");
        std::fs::create_dir_all(&updates).map_err(|e| e.to_string())?;
        let folder = tempfile::tempdir_in(&updates).map_err(|e| e.to_string())?;
        let told = std::cell::Cell::new(None::<Instant>);
        let progress = |percent: u64| {
            if told.get().is_none_or(|at| at.elapsed() >= TELL) {
                told.set(Some(Instant::now()));
                self.set_update(Update::Loading(percent));
            }
            !self.state().stop
        };
        let public = self.config.update_key.as_deref().unwrap_or(KEY);
        let image = load(&client, repo, release, version, public, folder.path(), &progress)?;
        let (new, cdhash) = unpack(&image, &app, folder.path())?;
        Ok(Prepared { version: version.into(), app, new, cdhash })
    }
}

impl Engine {
    pub fn self_update(&self) -> Update {
        self.inner.state().update.clone()
    }

    /// Loads a release and puts it next to this version, for a restart.
    pub fn load_update(&self, account: u64, repo: &str, release: Release, version: &str) {
        {
            let update = &mut self.inner.state().update;
            if matches!(update, Update::Loading(_)) {
                return;
            }
            *update = Update::Loading(0);
        }
        self.inner.store.announce(Change::Transfers);
        let (inner, repo, version): (Arc<Inner>, _, _) = (self.inner.clone(), repo.to_string(), version.to_string());
        thread::spawn(move || {
            let update = match inner.prepare(account, &repo, &release, &version) {
                Ok(ready) => Update::Ready(ready),
                Err(why) => Update::Failed(why),
            };
            inner.set_update(update);
        });
    }

    /// Re-verifies the unpacked bundle and hands saved Keychain tokens to the new binary before swap,
    /// so macOS `login.keychain-db` binds each item's Partition ID to the new build's `cdhash`.
    fn handoff_keychain(&self, ready: &Prepared) -> std::io::Result<()> {
        if !cfg!(target_os = "macos") {
            return Ok(());
        }
        let cdhash = verify_bundle(&ready.new).map_err(std::io::Error::other)?;
        if cdhash != ready.cdhash {
            return Err(std::io::Error::other("the unpacked update changed before restart"));
        }
        if !self.inner.vault.is_system() {
            return Ok(());
        }
        let Ok(mut accounts) = self.inner.vault.accounts() else {
            return Ok(());
        };
        if accounts.is_empty() {
            return Ok(());
        }
        accounts.sort_unstable();
        accounts.dedup();
        let _locks = lock_accounts(&self.inner.config.locks, &accounts);
        let entries: Vec<(u64, Tokens)> =
            accounts.into_iter().filter_map(|id| self.inner.vault.load(id).ok().flatten().map(|t| (id, t))).collect();
        if entries.is_empty() {
            return Ok(());
        }
        let Ok(mut payload) = serde_json::to_vec(&entries) else {
            return Ok(());
        };
        let helper = ready.new.join("Contents/MacOS/oxel");
        let adopted = run_adopt_helper(&helper, &payload, ADOPT_TIMEOUT);
        payload.fill(0);
        match adopted {
            Ok(()) => report::log::line("Keychain handed off to update", &[]),
            Err(_) => {
                // Restore any entry the helper may have deleted before failing.
                for (id, tokens) in &entries {
                    if !matches!(self.inner.vault.load(*id), Ok(Some(_))) {
                        let _ = self.inner.vault.delete(*id);
                        let _ = self.inner.vault.save(*id, tokens);
                    }
                }
                report::log::line("Keychain handoff failed", &[]);
            }
        }
        Ok(())
    }

    /// Swaps the versions once Oxel has ended. The caller ends it.
    pub fn swap_on_exit(&self, ready: &Prepared) -> std::io::Result<()> {
        if let Err(err) = self.handoff_keychain(ready) {
            self.inner.set_update(Update::Failed(err.to_string()));
            return Err(err);
        }
        let mut command = Command::new("/bin/sh");
        // The new one inherits everything else. This would end it at once.
        command.env_remove("GPUI_KIT_DRIVER");
        command.args(["-c", SWAP, "oxel-update"]).arg(std::process::id().to_string());
        command.args([&ready.app, &ready.new, &beside(&ready.app, "old"), &started(self.home())]);
        if let Some(parent) = ready.app.parent() {
            command.current_dir(parent);
        }
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(drop)
    }
}

#[cfg(test)]
mod tests {
    use ring::signature::{Ed25519KeyPair, KeyPair as _};

    use super::*;

    fn signed(sums: &str) -> (String, Vec<u8>) {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let public = pair.public_key().as_ref().iter().map(|b| format!("{b:02x}")).collect();
        (public, pair.sign(sums.as_bytes()).as_ref().to_vec())
    }

    #[test]
    fn only_a_signed_list_with_this_version_counts() {
        let sum = "ab".repeat(32);
        let sums = format!("{sum}  Oxel-0.2.0.dmg\n{}  Oxel-0.2.0.exe\n", "cd".repeat(32));
        let (public, signature) = signed(&sums);
        let ask = |sums: &str, signature: &[u8], public: &str, version: &str| {
            signed_sum(sums.as_bytes(), signature, public, version)
        };
        assert_eq!(ask(&sums, &signature, &public, "0.2.0"), Ok(sum));
        assert!(ask(&sums, &signature, &public, "0.3.0").is_err(), "an old release under a new name");
        assert!(ask(&sums.replace("ab", "ac"), &signature, &public, "0.2.0").is_err(), "a changed list");
        assert!(ask(&sums, &signature, KEY, "0.2.0").is_err(), "another key");
        assert!(ask(&sums, &[], &public, "0.2.0").is_err());
        assert!(ask(&sums, &signature, "", "0.2.0").is_err());
        let twice = format!("{sums}{sums}");
        let (public, signature) = signed(&twice);
        assert!(ask(&twice, &signature, &public, "0.2.0").is_err(), "which of the two?");
    }

    #[test]
    fn the_key_in_oxel_is_one() {
        assert_eq!(key(KEY).map(|key| key.len()), Some(32));
    }

    #[test]
    fn only_a_program_in_an_app_has_a_bundle() {
        let bundle = |path: &str| bundle_of(Path::new(path));
        assert_eq!(bundle("/Applications/Oxel.app/Contents/MacOS/oxel"), Some("/Applications/Oxel.app".into()));
        assert_eq!(bundle("/Users/me/Oxel/target/release/oxel"), None);
        assert_eq!(bundle("/oxel"), None);
    }

    #[test]
    fn a_release_without_a_signature_does_not_fit() {
        let asset = |name: &str| ReleaseAsset { name: name.into(), ..Default::default() };
        let mut release = Release { assets: vec![asset("Oxel-0.1.0-rc.1.dmg"), asset(SUMS)], ..Default::default() };
        assert!(!fits(&release, "0.1.0-rc.1"));
        release.assets.push(asset(SIGNATURE));
        assert!(fits(&release, "0.1.0-rc.1") && !fits(&release, "0.1.0-rc.2"));
    }

    #[test]
    fn parses_cdhash_from_codesign_output() {
        let full = "4da7236671f12625e989984f7d1095bdc83934189f5e6d62d096c77fd19d7b35";
        let short = "4da7236671f12625e989984f7d1095bdc8393418";
        let details = format!(
            "Executable=/Applications/Oxel.app/Contents/MacOS/oxel\n\
             CandidateCDHash sha256={short}\n\
             CandidateCDHashFull sha256={full}\n\
             CDHash={short}\n"
        );
        assert_eq!(parse_cdhash(&details).as_deref(), Some(full));
        assert_eq!(parse_cdhash(&format!("CDHash={}\n", short.to_uppercase())).as_deref(), Some(short));
        assert_eq!(parse_cdhash("CDHash=too-short\n"), None);
        assert_eq!(parse_cdhash("Identifier=dev.oxel.Oxel\n"), None);
    }

    #[cfg(unix)]
    #[test]
    fn adopt_helper_receives_payload_and_enforces_status_and_timeout() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let make_script = |name: &str, body: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };

        let out = dir.path().join("captured");
        let ok = make_script("ok.sh", &format!("[ \"$1\" = \"{ADOPT_KEYCHAIN_ARG}\" ] && cat > \"{}\"", out.display()));
        run_adopt_helper(&ok, b"[[1,{}]]", Duration::from_secs(5)).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), b"[[1,{}]]");

        let fail = make_script("fail.sh", "exit 1");
        assert!(run_adopt_helper(&fail, b"[]", Duration::from_secs(5)).is_err());

        let slow = make_script("slow.sh", "sleep 30");
        let started = Instant::now();
        assert!(run_adopt_helper(&slow, b"[]", Duration::from_millis(120)).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
