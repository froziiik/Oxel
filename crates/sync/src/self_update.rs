//! Replaces Oxel with a newer release on macOS, Windows, and Linux (AppImage).
//!
//! A release has `SHA256SUMS` and its signature, made with a key that only the release job has. Its public half is part of
//! Oxel. The names in that list hold the version, so an old release can't pass for a new one. Only a package with a
//! checksum from there is ever opened or executed. It isn't marked as a download as other files are, because the signature
//! is the check, and a stronger one: GitHub or whoever gets into the account there can't make it.
//!
//! - **macOS:** The new `.app` waits next to the old one. On restart, the running app verifies the unpacked bundle again,
//!   hands its Keychain tokens to the new binary over a stdin pipe so `login.keychain-db` binds them to the new build's
//!   `cdhash`, and a small script waits for Oxel to end, swaps them, and starts the new one (rolling back if it doesn't
//!   reach its first window).
//! - **Windows:** The per-user Inno Setup installer (`Oxel-{version}-windows-x64.exe`) is downloaded and verified into
//!   the update directory. On restart, its checksum is verified again and the installer is launched silently to upgrade
//!   and relaunch Oxel.
//! - **Linux AppImage:** When running from a writable `APPIMAGE`, the new `Oxel-{version}-x86_64.AppImage` is downloaded
//!   and verified beside the current one, marked executable, and atomically swapped on exit with rollback via `say_started`.
//!   Non-AppImage installs (such as `.deb`) return `None` from `place()` so the UI directs users to their package manager
//!   or the release page.

use std::{
    fs::{File, OpenOptions},
    io::{BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, OnceLock},
    thread,
    time::{Duration, Instant},
};

use github::{
    ApiError, Client,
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

/// `/RELAUNCH=1` is our own, see `tools/installer.iss`. Inno's `/RESTARTAPPLICATIONS` only brings back programs that
/// registered with Windows and that the installer closed itself, but Oxel quits on its own.
const WINDOWS_SILENT_ARGS: &[&str] =
    &["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CLOSEAPPLICATIONS", "/RELAUNCH=1"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    MacOs,
    WindowsX64,
    LinuxX64AppImage,
}

fn current_target() -> Option<Target> {
    if cfg!(target_os = "macos") {
        Some(Target::MacOs)
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some(Target::WindowsX64)
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(Target::LinuxX64AppImage)
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Update {
    #[default]
    None,
    /// How much of the update package is here, in percent.
    Loading(u64),
    /// It waits for a restart.
    Ready(Prepared),
    Preparing,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PreparedKind {
    MacOs { app: PathBuf, new: PathBuf, cdhash: String },
    Windows { installer: PathBuf, sha256: String },
    LinuxAppImage { app: PathBuf, new: PathBuf, sha256: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub version: String,
    kind: PreparedKind,
}

/// The app that a program belongs to, on macOS.
fn bundle_of(program: &Path) -> Option<PathBuf> {
    let app = program.parent()?.parent()?.parent()?;
    (app.extension()? == "app" && program.starts_with(app.join("Contents/MacOS"))).then(|| app.to_path_buf())
}

fn same_path_case_insensitive(a: &Path, b: &Path) -> bool {
    let mut a = a.components();
    let mut b = b.components();
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some(ca), Some(cb)) => {
                let (Some(sa), Some(sb)) = (ca.as_os_str().to_str(), cb.as_os_str().to_str()) else {
                    return false;
                };
                if !sa.eq_ignore_ascii_case(sb) {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

/// The installed Windows executable, if `program` is a per-user `oxel.exe` installation.
fn windows_install_of(program: &Path, local_app_data: Option<&Path>) -> Option<PathBuf> {
    let name = program.file_name()?.to_str()?;
    if !name.eq_ignore_ascii_case("oxel.exe") {
        return None;
    }
    let parent = program.parent()?;
    let has_uninstaller = parent.join("unins000.exe").is_file();
    let in_local_programs =
        local_app_data.is_some_and(|dir| same_path_case_insensitive(parent, &dir.join("Programs").join("Oxel")));
    (has_uninstaller || in_local_programs).then(|| program.to_path_buf())
}

/// The running AppImage path from the `APPIMAGE` environment variable, if it points to an existing file.
fn appimage_of(env_value: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let raw = env_value.filter(|value| !value.is_empty())?;
    let path = PathBuf::from(raw);
    if !path.is_absolute() || !std::fs::metadata(&path).is_ok_and(|meta| meta.is_file()) {
        return None;
    }
    path.parent()?;
    Some(path)
}

fn detect_place() -> Option<PathBuf> {
    match current_target()? {
        Target::MacOs => {
            let app = bundle_of(&std::env::current_exe().ok()?)?;
            let parent = app.parent()?;
            let moved = app.components().any(|part| part.as_os_str() == "AppTranslocation");
            (!moved && writable(parent) && writable(&app)).then_some(app)
        }
        Target::WindowsX64 => {
            let exe = std::env::current_exe().ok()?;
            let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
            let installed = windows_install_of(&exe, local_app_data.as_deref())?;
            let parent = installed.parent()?;
            writable(parent).then_some(installed)
        }
        Target::LinuxX64AppImage => {
            let appimage = appimage_of(std::env::var_os("APPIMAGE").as_deref())?;
            let parent = appimage.parent()?;
            (writable(parent) && writable(&appimage)).then_some(appimage)
        }
    }
}

/// Where Oxel is, if it can be replaced there.
///
/// Cached for the lifetime of the process so UI renders never perform filesystem I/O.
pub fn place() -> Option<PathBuf> {
    static PLACE: OnceLock<Option<PathBuf>> = OnceLock::new();
    PLACE.get_or_init(detect_place).clone()
}

#[cfg(unix)]
fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(cpath) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return false };
    // SAFETY: the path ends with a zero and lives through the call.
    unsafe { libc::access(cpath.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(windows)]
fn writable(path: &Path) -> bool {
    if path.is_dir() {
        tempfile::Builder::new().prefix(".oxel-write-").tempfile_in(path).is_ok()
    } else {
        OpenOptions::new().write(true).open(path).is_ok()
    }
}

#[cfg(not(any(unix, windows)))]
fn writable(_: &Path) -> bool {
    false
}

fn asset_name_for(target: Target, version: &str) -> String {
    match target {
        Target::MacOs => format!("Oxel-{version}.dmg"),
        Target::WindowsX64 => format!("Oxel-{version}-windows-x64.exe"),
        Target::LinuxX64AppImage => format!("Oxel-{version}-x86_64.AppImage"),
    }
}

fn asset<'a>(release: &'a Release, name: &str) -> Option<&'a ReleaseAsset> {
    release.assets.iter().find(|a| a.name == name)
}

fn fits_for(release: &Release, version: &str, target: Target) -> bool {
    [SUMS, SIGNATURE, &asset_name_for(target, version)].iter().all(|name| asset(release, name).is_some())
}

/// Whether a release has what an update needs for this platform.
pub fn fits(release: &Release, version: &str) -> bool {
    current_target().is_some_and(|target| fits_for(release, version, target))
}

fn key(hex: &str) -> Option<Vec<u8>> {
    let hex = hex.trim();
    (hex.len() == 64 && hex.is_ascii()).then_some(())?;
    (0..64).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok()).collect()
}

/// The checksum of a version's package for `target`, if the list is really ours.
fn signed_sum_for(
    sums: &[u8],
    signature: &[u8],
    public: &str,
    version: &str,
    target: Target,
) -> Result<String, String> {
    let ours = key(public).is_some_and(|key| {
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key).verify(sums, signature).is_ok()
    });
    if !ours {
        return Err("the update isn't signed by Oxel's developer".into());
    }
    let wanted = asset_name_for(target, version);
    let list = std::str::from_utf8(sums).map_err(|_| "the list of checksums is unreadable")?;
    let mut found = list.lines().filter_map(|line| {
        let (sum, name) = line.split_once(char::is_whitespace)?;
        (name.trim_start().trim_start_matches('*') == wanted).then(|| sum.to_ascii_lowercase())
    });
    match (found.next(), found.next()) {
        (Some(sum), None) if sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()) => Ok(sum),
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

/// Maximum allowed size of an update package (512 MiB).
const MAX_PACKAGE: u64 = 512 << 20;

struct Hashed(BufWriter<File>, Sha256, u64);

impl Write for Hashed {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.2.saturating_add(bytes.len() as u64) > MAX_PACKAGE {
            return Err(std::io::Error::other("the update package is too large"));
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

fn sha256_file(path: &Path) -> Result<String, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 << 10];
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

struct PackageRef<'a> {
    repo: &'a str,
    release: &'a Release,
    version: &'a str,
    target: Target,
}

/// Loads the release package for `pkg` into `dest`, if its signature and checksum are right.
/// Closes the file before returning so callers on Windows can rename it safely.
fn load_for(
    client: &Client,
    pkg: &PackageRef<'_>,
    public: &str,
    dest: &Path,
    progress: &dyn Fn(u64) -> bool,
) -> Result<String, String> {
    let find = |name: &str| asset(pkg.release, name).ok_or_else(|| format!("the release has no {name}"));
    let path = |asset: &ReleaseAsset| format!("/repos/{}/releases/assets/{}", pkg.repo, asset.id);
    let small = |name: &str| {
        let mut to = Limited(vec![]);
        client.download_file(&path(find(name)?), &mut to, &|_| true).map_err(|e| e.to_string())?;
        Ok::<_, String>(to.0)
    };
    let sum = signed_sum_for(&small(SUMS)?, &small(SIGNATURE)?, public, pkg.version, pkg.target)?;
    let package = find(&asset_name_for(pkg.target, pkg.version))?;
    if package.size > MAX_PACKAGE {
        return Err("the update package is too large".into());
    }
    let got = {
        let file = File::create(dest).map_err(|e| e.to_string())?;
        let mut to = Hashed(BufWriter::new(file), Sha256::new(), 0);
        let percent = |got: u64| progress((got.min(package.size) * 100).checked_div(package.size).unwrap_or(0));
        client.download_file(&path(package), &mut to, &percent).map_err(|e| e.to_string())?;
        to.flush().map_err(|e| e.to_string())?;
        to.1.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>()
    };
    if got != sum {
        let _ = std::fs::remove_file(dest);
        return Err("the file has another checksum than the signed one".into());
    }
    Ok(sum)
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

fn beside_appimage(app: &Path, what: &str) -> Option<PathBuf> {
    let name = app.file_name()?.to_string_lossy();
    Some(app.with_file_name(format!(".{name}.{what}")))
}

#[cfg(unix)]
fn set_executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())
}

#[cfg(not(unix))]
fn set_executable(_: &Path) -> Result<(), String> {
    Ok(())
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
    let mut pipe = child.stdin.take();
    thread::scope(|scope| {
        // A helper that never reads stdin must still be killed at the deadline.
        let writer = scope.spawn(move || {
            pipe.take().ok_or_else(|| "no helper input".to_string())?.write_all(payload).map_err(|e| e.to_string())
        });
        let mut guard = ChildGuard(Some(child));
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
                return if status.success() {
                    writer.join().map_err(|_| "could not send sign-ins".to_string())?
                } else {
                    Err(format!("helper exited with {status}"))
                };
            }
            if Instant::now() >= deadline {
                return Err("helper timed out".into());
            }
            thread::sleep(Duration::from_millis(20));
        }
    })
}

/// Acquires the same per-account lock files that `Session::renew` uses, in sorted order.
fn lock_accounts(lock_dir: &Path, accounts: &[u64]) -> std::io::Result<Vec<File>> {
    std::fs::create_dir_all(lock_dir)?;
    accounts
        .iter()
        .map(|id| {
            let file = OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(lock_dir.join(format!("{id}.lock")))?;
            file.lock()?;
            Ok(file)
        })
        .collect()
}

fn handoff(
    vault: &dyn github::vault::Vault,
    locks: &Path,
    adopt: impl FnOnce(&[u8]) -> Result<(), String>,
    handed_off: &std::sync::atomic::AtomicBool,
) -> std::io::Result<()> {
    use std::io::Error;
    let mut accounts = vault.accounts().map_err(Error::other)?;
    accounts.sort_unstable();
    accounts.dedup();
    let _locks = lock_accounts(locks, &accounts)?;
    let mut entries = Vec::new();
    for id in accounts {
        if let Some(tokens) = vault.load(id).map_err(Error::other)? {
            entries.push((id, tokens));
        }
    }
    if !entries.is_empty() {
        let mut payload = serde_json::to_vec(&entries).map_err(Error::other)?;
        let result = adopt(&payload);
        payload.fill(0);
        if let Err(reason) = result {
            for (id, tokens) in entries {
                if matches!(vault.load(id), Ok(None)) {
                    vault.save(id, &tokens).map_err(Error::other)?;
                }
            }
            return Err(Error::other(reason));
        }
    }
    handed_off.store(true, std::sync::atomic::Ordering::Release);
    Ok(())
}

/// Where the new version says that it got to its first window.
fn started(home: &Path) -> PathBuf {
    home.join("update/started")
}

/// Folders that an update is loaded into. They stay if Oxel ends meanwhile.
const WORKING: &str = ".oxel-update-";
const INSTALLER: &str = "Oxel-update.exe";
/// A second copy of Oxel may still be loading into a younger one.
const LEFT_BEHIND: Duration = Duration::from_secs(24 * 3600);

fn working_folder(inside: &Path) -> Result<tempfile::TempDir, String> {
    tempfile::Builder::new().prefix(WORKING).tempdir_in(inside).map_err(|e| e.to_string())
}

/// Deletes what earlier updates left behind in `home` and beside the AppImage.
pub fn tidy(home: &Path) {
    let updates = home.join("update");
    tidy_folder(&updates, &[WORKING, ".tmp", INSTALLER], LEFT_BEHIND);
    if current_target() == Some(Target::LinuxX64AppImage)
        && let Some(beside) = detect_place().as_deref().and_then(Path::parent)
    {
        tidy_folder(beside, &[WORKING], LEFT_BEHIND);
    }
}

fn tidy_folder(folder: &Path, starts: &[&str], older: Duration) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let ours = starts.iter().any(|start| name.to_string_lossy().starts_with(start));
        // Of the entry itself, not of what a link leads to.
        let Ok(about) = entry.metadata() else { continue };
        let old = about.modified().is_ok_and(|at| at.elapsed().is_ok_and(|age| age >= older));
        if ours && old {
            let path = entry.path();
            let _ = if about.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
        }
    }
}

/// Says to the script that this version works. Does nothing if Oxel wasn't just replaced.
pub fn say_started(home: &Path) {
    let mark = started(home);
    if mark.parent().is_some_and(Path::exists) {
        let _ = std::fs::write(mark, "");
    }
}

/// $1 Oxel's process, $2 the app, $3 the new one, $4 where the old one goes, $5 the mark of a start.
const SWAP_MACOS: &str = r#"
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

/// $1 Oxel's process, $2 the current AppImage, $3 the new AppImage, $4 backup path, $5 the mark of a start.
const SWAP_APPIMAGE: &str = r#"
n=0
while kill -0 "$1" 2>/dev/null; do
  n=$((n + 1)); [ "$n" -lt 1200 ] || exit 1
  sleep 0.1
done
rm -f "$4" "$5"
unset APPIMAGE APPDIR OWD ARGV0
ln -f "$2" "$4" 2>/dev/null || cp -p "$2" "$4" || { "$2" </dev/null >/dev/null 2>&1 & exit 1; }
mv -f "$3" "$2" || { rm -f "$4"; "$2" </dev/null >/dev/null 2>&1 & exit 1; }
"$2" </dev/null >/dev/null 2>&1 &
new_pid=$!
n=0
while [ ! -e "$5" ]; do
  n=$((n + 1))
  if [ "$n" -gt 90 ]; then
    if kill -0 "$new_pid" 2>/dev/null; then
      rm -f "$4"
      exit 0
    fi
    mv -f "$4" "$2"
    "$2" </dev/null >/dev/null 2>&1 &
    exit 1
  fi
  sleep 1
done
rm -f "$4"
"#;

fn cant_replace_message(target: Option<Target>) -> &'static str {
    match target {
        Some(Target::MacOs) => "Oxel can't be replaced where it is. Move it into Applications",
        Some(Target::WindowsX64) => "Oxel can't be replaced where it is. Download the installer from the release page",
        Some(Target::LinuxX64AppImage) | None => {
            "Oxel can't be replaced here. Update through your package manager or download the release"
        }
    }
}

/// Replaces `dest` with `src`, removing any existing `dest` first so Windows renames succeed.
fn replace_file(src: &Path, dest: &Path) -> Result<(), String> {
    if cfg!(windows) && dest.exists() {
        let _ = std::fs::remove_file(dest);
    }
    std::fs::rename(src, dest).map_err(|e| e.to_string())
}

impl Inner {
    fn set_update(&self, update: Update) {
        self.state().update = update;
        self.store.announce(Change::Transfers);
    }

    fn prepare(&self, account: u64, repo: &str, release: &Release, version: &str) -> Result<Prepared, String> {
        let target = current_target().ok_or_else(|| cant_replace_message(None))?;
        let app = detect_place().ok_or_else(|| cant_replace_message(Some(target)))?;
        let client = self.client(account).ok_or_else(|| ApiError::SignedOut.to_string())?;
        let updates = self.config.home.join("update");
        std::fs::create_dir_all(&updates).map_err(|e| e.to_string())?;
        let told = std::cell::Cell::new(None::<Instant>);
        let progress = |percent: u64| {
            if told.get().is_none_or(|at| at.elapsed() >= TELL) {
                told.set(Some(Instant::now()));
                self.set_update(Update::Loading(percent));
            }
            !self.state().stop
        };
        let public = self.config.update_key.as_deref().unwrap_or(KEY);

        let pkg = PackageRef { repo, release, version, target };

        let kind = match target {
            Target::MacOs => {
                let folder = working_folder(&updates)?;
                let image = folder.path().join("Oxel.dmg");
                load_for(&client, &pkg, public, &image, &progress)?;
                let (new, cdhash) = unpack(&image, &app, folder.path())?;
                PreparedKind::MacOs { app, new, cdhash }
            }
            Target::WindowsX64 => {
                let folder = working_folder(&updates)?;
                let download = folder.path().join("Oxel-installer.exe");
                let sha256 = load_for(&client, &pkg, public, &download, &progress)?;
                let installer = updates.join(INSTALLER);
                replace_file(&download, &installer)?;
                PreparedKind::Windows { installer, sha256 }
            }
            Target::LinuxX64AppImage => {
                let parent = app.parent().ok_or("AppImage has no parent directory")?;
                let folder = working_folder(parent)?;
                let download = folder.path().join("Oxel.AppImage");
                let sha256 = load_for(&client, &pkg, public, &download, &progress)?;
                set_executable(&download)?;
                let new = beside_appimage(&app, "new").ok_or("invalid AppImage filename")?;
                replace_file(&download, &new)?;
                PreparedKind::LinuxAppImage { app, new, sha256 }
            }
        };
        Ok(Prepared { version: version.into(), kind })
    }
}

impl Engine {
    pub fn self_update(&self) -> Update {
        self.inner.state().update.clone()
    }

    /// Loads a release and stages it for a restart.
    pub fn load_update(&self, account: u64, repo: &str, release: Release, version: &str) {
        {
            let update = &mut self.inner.state().update;
            if matches!(update, Update::Loading(_) | Update::Preparing | Update::Ready(_)) {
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
    fn handoff_keychain(&self, new: &Path, expected_cdhash: &str) -> std::io::Result<()> {
        if !cfg!(target_os = "macos") {
            return Ok(());
        }
        let cdhash = verify_bundle(new).map_err(std::io::Error::other)?;
        if cdhash != expected_cdhash {
            return Err(std::io::Error::other("the unpacked update changed before restart"));
        }
        if !self.inner.vault.is_system() {
            return Ok(());
        }
        let helper = new.join("Contents/MacOS/oxel");
        handoff(
            self.inner.vault.as_ref(),
            &self.inner.config.locks,
            |payload| run_adopt_helper(&helper, payload, ADOPT_TIMEOUT),
            &self.inner.handed_off,
        )
    }

    pub fn finish_migration(&self) {
        let vault = &self.inner.vault;
        if cfg!(target_os = "macos")
            && vault.is_system()
            && let Ok(accounts) = vault.accounts()
        {
            for id in accounts {
                if let Ok(_lock) = lock_accounts(&self.inner.config.locks, &[id]) {
                    let _ = vault.finish_migration(id);
                }
            }
        }
    }

    pub fn begin_restart(&self) -> Option<Prepared> {
        let ready = {
            let mut state = self.inner.state();
            let Update::Ready(ready) = &state.update else { return None };
            let ready = ready.clone();
            state.update = Update::Preparing;
            ready
        };
        self.inner.store.announce(Change::Transfers);
        Some(ready)
    }

    /// Swaps the versions once Oxel has ended. The caller ends it.
    pub fn swap_on_exit(&self, ready: &Prepared) -> std::io::Result<()> {
        let result = (|| -> std::io::Result<()> {
            match &ready.kind {
                PreparedKind::MacOs { app, new, cdhash } => {
                    self.handoff_keychain(new, cdhash)?;
                    let mut command = Command::new("/bin/sh");
                    // The new one inherits everything else. This would end it at once.
                    command.env_remove("GPUI_KIT_DRIVER");
                    command.args(["-c", SWAP_MACOS, "oxel-update"]).arg(std::process::id().to_string());
                    command.args([app, new, &beside(app, "old"), &started(self.home())]);
                    if let Some(parent) = app.parent() {
                        command.current_dir(parent);
                    }
                    #[cfg(unix)]
                    std::os::unix::process::CommandExt::process_group(&mut command, 0);
                    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(drop)
                }
                PreparedKind::Windows { installer, sha256 } => {
                    let actual = sha256_file(installer).map_err(std::io::Error::other)?;
                    if actual != *sha256 {
                        return Err(std::io::Error::other("the downloaded installer changed before restart"));
                    }
                    let mut command = Command::new(installer);
                    command.env_remove("GPUI_KIT_DRIVER");
                    command.args(WINDOWS_SILENT_ARGS);
                    #[cfg(windows)]
                    {
                        // CREATE_NEW_PROCESS_GROUP so the installer survives Oxel exiting.
                        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
                        std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NEW_PROCESS_GROUP);
                    }
                    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(drop)
                }
                PreparedKind::LinuxAppImage { app, new, sha256 } => {
                    let actual = sha256_file(new).map_err(std::io::Error::other)?;
                    if actual != *sha256 {
                        return Err(std::io::Error::other("the staged AppImage changed before restart"));
                    }
                    set_executable(new).map_err(std::io::Error::other)?;
                    let mark = started(self.home());
                    if let Some(dir) = mark.parent() {
                        std::fs::create_dir_all(dir)?;
                    }
                    let old = beside_appimage(app, "old")
                        .ok_or_else(|| std::io::Error::other("invalid AppImage filename"))?;
                    let mut command = Command::new("/bin/sh");
                    command.env_remove("GPUI_KIT_DRIVER");
                    command.args(["-c", SWAP_APPIMAGE, "oxel-update"]).arg(std::process::id().to_string());
                    command.args([app, new, &old, &mark]);
                    if let Some(parent) = app.parent() {
                        command.current_dir(parent);
                    }
                    #[cfg(unix)]
                    std::os::unix::process::CommandExt::process_group(&mut command, 0);
                    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(drop)
                }
            }
        })();
        if let Err(err) = &result {
            self.inner.handed_off.store(false, std::sync::atomic::Ordering::Release);
            self.inner.set_update(Update::Failed(err.to_string()));
        }
        result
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
    fn only_old_leftovers_of_updates_are_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let left = working_folder(dir.path()).unwrap().keep();
        std::fs::write(left.join("Oxel.dmg"), "half").unwrap();
        for name in [INSTALLER, "started", "Notes.txt"] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        let names = || {
            let found = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().into_string().unwrap());
            let mut found: Vec<_> = found.collect();
            found.sort();
            found
        };
        tidy_folder(dir.path(), &[WORKING, INSTALLER], LEFT_BEHIND);
        assert_eq!(names().len(), 4);
        tidy_folder(dir.path(), &[WORKING, INSTALLER], Duration::ZERO);
        assert_eq!(names(), ["Notes.txt", "started"]);
        tidy_folder(&dir.path().join("none"), &[WORKING], Duration::ZERO);
    }

    #[test]
    fn only_a_signed_list_with_this_version_counts() {
        let mac_sum = "ab".repeat(32);
        let win_sum = "cd".repeat(32);
        let linux_sum = "ef".repeat(32);
        let sums = format!(
            "{mac_sum}  Oxel-0.2.0.dmg\n\
             {win_sum}  Oxel-0.2.0-windows-x64.exe\n\
             {linux_sum}  Oxel-0.2.0-x86_64.AppImage\n"
        );
        let (public, signature) = signed(&sums);
        let ask = |sums: &str, signature: &[u8], public: &str, version: &str, target: Target| {
            signed_sum_for(sums.as_bytes(), signature, public, version, target)
        };
        assert_eq!(ask(&sums, &signature, &public, "0.2.0", Target::MacOs), Ok(mac_sum));
        assert_eq!(ask(&sums, &signature, &public, "0.2.0", Target::WindowsX64), Ok(win_sum));
        assert_eq!(ask(&sums, &signature, &public, "0.2.0", Target::LinuxX64AppImage), Ok(linux_sum));
        assert!(ask(&sums, &signature, &public, "0.3.0", Target::MacOs).is_err(), "an old release under a new name");
        assert!(
            ask(&sums, &signature, &public, "0.3.0", Target::WindowsX64).is_err(),
            "an old Windows release under a new name"
        );
        assert!(
            ask(&sums, &signature, &public, "0.3.0", Target::LinuxX64AppImage).is_err(),
            "an old Linux release under a new name"
        );
        assert!(ask(&sums.replace("ab", "ac"), &signature, &public, "0.2.0", Target::MacOs).is_err(), "a changed list");
        assert!(ask(&sums, &signature, KEY, "0.2.0", Target::WindowsX64).is_err(), "another key");
        assert!(ask(&sums, &[], &public, "0.2.0", Target::LinuxX64AppImage).is_err());
        assert!(ask(&sums, &signature, "", "0.2.0", Target::MacOs).is_err());
        let twice = format!("{sums}{sums}");
        let (public, signature) = signed(&twice);
        assert!(ask(&twice, &signature, &public, "0.2.0", Target::MacOs).is_err(), "which of the two?");
        assert!(ask(&twice, &signature, &public, "0.2.0", Target::WindowsX64).is_err());
        assert!(ask(&twice, &signature, &public, "0.2.0", Target::LinuxX64AppImage).is_err());
    }

    #[test]
    fn non_hex_checksum_is_rejected() {
        let bad_sum = "zz".repeat(32);
        let sums = format!("{bad_sum}  Oxel-0.2.0-windows-x64.exe\n");
        let (public, signature) = signed(&sums);
        assert!(signed_sum_for(sums.as_bytes(), &signature, &public, "0.2.0", Target::WindowsX64).is_err());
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
    fn windows_install_detection_requires_per_user_oxel_exe() {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("Local");
        let default_dir = local.join("Programs").join("Oxel");
        std::fs::create_dir_all(&default_dir).unwrap();
        let default_exe = default_dir.join("oxel.exe");
        std::fs::write(&default_exe, b"exe").unwrap();

        assert_eq!(windows_install_of(&default_exe, Some(&local)), Some(default_exe.clone()));

        // Custom per-user install folder with Inno Setup uninstaller.
        let custom_dir = dir.path().join("CustomOxel");
        std::fs::create_dir_all(&custom_dir).unwrap();
        let custom_exe = custom_dir.join("Oxel.exe");
        std::fs::write(&custom_exe, b"exe").unwrap();
        assert_eq!(windows_install_of(&custom_exe, Some(&local)), None);
        std::fs::write(custom_dir.join("unins000.exe"), b"unins").unwrap();
        assert_eq!(windows_install_of(&custom_exe, Some(&local)), Some(custom_exe));

        // Dev build in target/release is not detected.
        let dev_exe = dir.path().join("target").join("release").join("oxel.exe");
        assert_eq!(windows_install_of(&dev_exe, Some(&local)), None);

        // Wrong binary name is not detected.
        let other = default_dir.join("other.exe");
        assert_eq!(windows_install_of(&other, Some(&local)), None);
    }

    #[test]
    fn the_windows_installer_opens_oxel_again_after_an_update() {
        let script = include_str!("../../../tools/installer.iss");
        assert!(WINDOWS_SILENT_ARGS.contains(&"/RELAUNCH=1"));
        assert!(script.contains("ExpandConstant('{param:RELAUNCH|0}') = '1'"));
        let run = script.lines().find(|line| line.ends_with("Check: Relaunch")).unwrap();
        assert!(run.starts_with(r#"Filename: "{app}\oxel.exe""#));
        assert!(!run.contains("skipifsilent") && !run.contains("postinstall"), "{run}");
    }

    #[test]
    fn appimage_detection_checks_env_and_file_existence() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("Oxel-0.2.0-x86_64.AppImage");
        std::fs::write(&image, b"appimage").unwrap();

        assert_eq!(appimage_of(None), None);
        assert_eq!(appimage_of(Some(std::ffi::OsStr::new(""))), None);
        assert_eq!(appimage_of(Some(std::ffi::OsStr::new("relative/Oxel.AppImage"))), None);
        assert_eq!(appimage_of(Some(dir.path().as_os_str())), None);
        assert_eq!(appimage_of(Some(dir.path().join("missing.AppImage").as_os_str())), None);
        assert_eq!(appimage_of(Some(image.as_os_str())), Some(image.clone()));
        assert_eq!(beside_appimage(&image, "new"), Some(dir.path().join(".Oxel-0.2.0-x86_64.AppImage.new")));
        assert_eq!(beside_appimage(&image, "old"), Some(dir.path().join(".Oxel-0.2.0-x86_64.AppImage.old")));
    }

    #[test]
    fn a_release_fits_each_platform_only_with_its_asset_and_signature() {
        let asset = |name: &str| ReleaseAsset { name: name.into(), ..Default::default() };
        let mut release = Release {
            assets: vec![
                asset("Oxel-0.1.0-rc.1.dmg"),
                asset("Oxel-0.1.0-rc.1-windows-x64.exe"),
                asset("Oxel-0.1.0-rc.1-x86_64.AppImage"),
                asset(SUMS),
            ],
            ..Default::default()
        };
        assert!(!fits_for(&release, "0.1.0-rc.1", Target::MacOs));
        assert!(!fits_for(&release, "0.1.0-rc.1", Target::WindowsX64));
        assert!(!fits_for(&release, "0.1.0-rc.1", Target::LinuxX64AppImage));

        release.assets.push(asset(SIGNATURE));
        assert!(fits_for(&release, "0.1.0-rc.1", Target::MacOs));
        assert!(fits_for(&release, "0.1.0-rc.1", Target::WindowsX64));
        assert!(fits_for(&release, "0.1.0-rc.1", Target::LinuxX64AppImage));
        assert!(!fits_for(&release, "0.1.0-rc.2", Target::MacOs));
        assert!(!fits_for(&release, "0.1.0-rc.2", Target::WindowsX64));
        assert!(!fits_for(&release, "0.1.0-rc.2", Target::LinuxX64AppImage));
    }

    #[test]
    fn cant_replace_messages_match_platform() {
        assert!(cant_replace_message(Some(Target::MacOs)).contains("Applications"));
        assert!(!cant_replace_message(Some(Target::WindowsX64)).contains("Applications"));
        assert!(!cant_replace_message(Some(Target::LinuxX64AppImage)).contains("Applications"));
        assert!(!cant_replace_message(None).contains("Applications"));
    }

    #[test]
    fn sha256_file_matches_known_digest() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.bin");
        std::fs::write(&file, b"oxel-update").unwrap();
        let expected: String = Sha256::digest(b"oxel-update").iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(sha256_file(&file).unwrap(), expected);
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

        let slow = make_script("slow.sh", "exec sleep 30");
        let started = Instant::now();
        assert!(run_adopt_helper(&slow, &vec![0; 1 << 20], Duration::from_millis(120)).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[test]
    fn writable_checks_permissions_on_files_and_dirs() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Oxel.AppImage");
        std::fs::write(&file, b"appimage").unwrap();
        assert!(writable(dir.path()));
        assert!(writable(&file));

        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
        // Root ignores mode bits, so only assert non-writable when not running as uid 0.
        if unsafe { libc::geteuid() } != 0 {
            assert!(!writable(&file));
        }
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn appimage_swap_script_replaces_binary_and_cleans_backup_on_start() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Oxel.AppImage");
        let new = dir.path().join(".Oxel.AppImage.new");
        let old = dir.path().join(".Oxel.AppImage.old");
        let mark = dir.path().join("started");
        let ran = dir.path().join("ran");

        std::fs::write(&app, "#!/bin/sh\necho old\n").unwrap();
        set_executable(&app).unwrap();
        std::fs::write(&new, format!("#!/bin/sh\necho new > \"{}\"\ntouch \"{}\"\n", ran.display(), mark.display()))
            .unwrap();
        set_executable(&new).unwrap();

        // Spawn a short-lived dummy process for the script to wait on.
        let mut dummy = Command::new("/bin/sh").args(["-c", "exit 0"]).spawn().unwrap();
        let dummy_pid = dummy.id();
        let _ = dummy.wait();

        let status = Command::new("/bin/sh")
            .args(["-c", SWAP_APPIMAGE, "oxel-update"])
            .arg(dummy_pid.to_string())
            .args([&app, &new, &old, &mark])
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(std::fs::read_to_string(&ran).unwrap().trim(), "new");
        assert!(!old.exists(), "backup should be removed after successful start");
        assert!(!new.exists(), "staged file should have been moved into place");
    }
    #[test]
    fn handoff_recovers_missing_items_but_never_overwrites_newer_ones() {
        use github::{
            auth::Tokens,
            vault::{MemoryVault, Vault},
        };
        let dir = tempfile::tempdir().unwrap();
        let vault = MemoryVault::default();
        let gate = std::sync::atomic::AtomicBool::new(false);
        let mut t = Tokens { access: "old".into(), refresh: None, expires_at: None, scopes: String::new() };
        vault.save(1, &t).unwrap();
        vault.save(2, &t).unwrap();
        t.access = "new".into();
        for reason in ["helper failed", "helper timed out"] {
            assert!(
                handoff(
                    &vault,
                    dir.path(),
                    |_| {
                        vault.save(1, &t).unwrap();
                        vault.delete(2).unwrap();
                        Err(reason.into())
                    },
                    &gate
                )
                .is_err()
            );
            assert_eq!(vault.load(1).unwrap(), Some(t.clone()));
            assert_eq!(vault.load(2).unwrap().unwrap().access, "old");
            assert!(!gate.load(std::sync::atomic::Ordering::Acquire));
        }
        handoff(
            &vault,
            dir.path(),
            |payload| {
                let entries: Vec<(u64, Tokens)> = serde_json::from_slice(payload).unwrap();
                assert_eq!(entries.len(), 2);
                Ok(())
            },
            &gate,
        )
        .unwrap();
        assert!(gate.load(std::sync::atomic::Ordering::Acquire));
    }
}
