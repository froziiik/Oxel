//! Signing commits: what git would sign with, setting it up with an SSH key, and who signed a commit.
//! Only public keys are read here. Private keys are only looked for by name, and `ssh-keygen` works with them.

use crate::run::{map_spawn_error, run_git};
use crate::{GitError, Repo, Result};
use std::collections::HashMap;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Verifying starts a program or two for each commit.
const MOST: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignWith {
    Gpg,
    Ssh,
    X509,
}

/// What git's settings say for this clone, wherever they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signing {
    /// Every commit is signed.
    pub on: bool,
    pub with: SignWith,
    /// `user.signingkey` as it is written there.
    pub key: Option<String>,
    /// The key, if it's an SSH key whose public half can be read.
    pub public: Option<PublicKey>,
    /// `commit.gpgsign` is set in this clone, not for all of them.
    pub only_here: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    /// Where the public half is. `None` if it's written in the settings.
    pub path: Option<PathBuf>,
    /// The line to give to GitHub.
    pub line: String,
    pub fingerprint: String,
    pub comment: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignScope {
    ThisClone,
    AllClones,
}

/// One setting that would be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingChange {
    pub key: &'static str,
    /// What the same file says now.
    pub now: Option<String>,
    pub new: String,
}

/// What `apply_signing` writes. Shown before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningPlan {
    pub scope: SignScope,
    pub changes: Vec<SettingChange>,
}

impl SigningPlan {
    /// Settings that are there and would become something else.
    pub fn replaced(&self) -> impl Iterator<Item = &SettingChange> {
        self.changes.iter().filter(|c| c.now.as_ref().is_some_and(|now| *now != c.new))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignState {
    /// By a key that this Mac trusts, or your own.
    Verified,
    /// The signature fits, but nothing here says whose key it is.
    UnknownKey,
    /// Made with a key that has expired or was withdrawn since.
    Expired,
    Revoked,
    /// The commit isn't what was signed.
    Bad,
    /// Signed, but it can't be checked here: GPG or the public key is missing.
    CantCheck,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub state: SignState,
    pub with: SignWith,
    pub signer: String,
    pub key: String,
}

impl SignWith {
    pub fn name(self) -> &'static str {
        match self {
            Self::Gpg => "GPG",
            Self::Ssh => "SSH",
            Self::X509 => "S/MIME",
        }
    }
}

impl Repo {
    pub fn signing(&self) -> Result<Signing> {
        let on = self.setting(&["--type=bool"], "commit.gpgsign")?.as_deref() == Some("true");
        let only_here = self.setting(&["--local"], "commit.gpgsign")?.is_some();
        let with = self.sign_format()?;
        let key = self.setting(&[], "user.signingkey")?;
        let public = match &key {
            Some(key) if with == SignWith::Ssh => match key.strip_prefix("key::").unwrap_or(key) {
                line if is_public_line(line) => public_key(line, None),
                _ => self.setting(&["--type=path"], "user.signingkey")?.and_then(|p| read_public(&public_path(&p))),
            },
            _ => None,
        };
        Ok(Signing { on, with, key, public, only_here })
    }

    /// What every commit is signed with. `None` if they aren't.
    pub fn signs_with(&self) -> Result<Option<SignWith>> {
        if self.setting(&["--type=bool"], "commit.gpgsign")?.as_deref() != Some("true") {
            return Ok(None);
        }
        self.sign_format().map(Some)
    }

    fn sign_format(&self) -> Result<SignWith> {
        Ok(match self.setting(&[], "gpg.format")?.as_deref() {
            Some("ssh") => SignWith::Ssh,
            Some("x509") => SignWith::X509,
            _ => SignWith::Gpg,
        })
    }

    /// Turns signing on or off for this clone. `None` goes back to what holds for all of them.
    pub fn sign_here(&self, on: Option<bool>) -> Result<()> {
        self.set_own("commit.gpgsign", on.map(|on| if on { "true" } else { "false" }))
    }

    /// What has to be written to sign with this key. `key` is its public half.
    pub fn plan_signing(&self, key: &Path, scope: SignScope) -> Result<SigningPlan> {
        if read_public(key).is_none() {
            return Err(GitError::InvalidInput(format!("{} isn't a public SSH key", key.display())));
        }
        let path = key.to_str().ok_or_else(|| GitError::InvalidInput("the key's path isn't readable text".into()))?;
        let file = scope_arg(scope);
        let wanted = [("gpg.format", "ssh"), ("user.signingkey", path), ("commit.gpgsign", "true")];
        let changes = wanted
            .into_iter()
            .map(|(key, new)| Ok(SettingChange { key, now: self.setting(&[file], key)?, new: new.to_owned() }))
            .collect::<Result<_>>()?;
        Ok(SigningPlan { scope, changes })
    }

    /// Writes a plan that was shown. Settings that would be replaced need `replace`.
    pub fn apply_signing(&self, plan: &SigningPlan, replace: bool) -> Result<()> {
        let file = scope_arg(plan.scope);
        for change in &plan.changes {
            if self.setting(&[file], change.key)? != change.now {
                return Err(GitError::InvalidInput("git's settings changed meanwhile. Look at them again".into()));
            }
        }
        if !replace && let Some(change) = plan.replaced().next() {
            return Err(GitError::InvalidInput(format!("{} is set already", change.key)));
        }
        // The switch comes last, so that a failure halfway doesn't leave commits that can't be signed.
        for change in plan.changes.iter().filter(|c| c.now.as_ref() != Some(&c.new)) {
            self.git_write(["config", file, "--replace-all", change.key, &change.new])?;
        }
        Ok(())
    }

    /// Checks who signed these commits. Only signed ones are in the answer.
    pub fn signatures(&self, oids: &[String]) -> Result<HashMap<String, Signature>> {
        let repo = self.open_gix()?;
        let mut signed = HashMap::new();
        for oid in oids {
            let Ok(id) = gix::ObjectId::from_hex(oid.as_bytes()) else { continue };
            let Ok(commit) = repo.find_commit(id) else { continue };
            let Ok(commit) = commit.decode() else { continue };
            let header = commit.extra_headers().find("gpgsig").or_else(|| commit.extra_headers().find("gpgsig-sha256"));
            if let Some(text) = header {
                let with = match text.to_string() {
                    text if text.starts_with("-----BEGIN SSH") => SignWith::Ssh,
                    text if text.starts_with("-----BEGIN SIGNED MESSAGE") => SignWith::X509,
                    _ => SignWith::Gpg,
                };
                signed.insert(oid.clone(), with);
                if signed.len() == MOST {
                    break;
                }
            }
        }
        if signed.is_empty() {
            return Ok(HashMap::new());
        }
        let own = self.signing()?.public.map(|key| key.fingerprint);
        let mut args = vec![];
        if self.setting(&[], "gpg.ssh.allowedSignersFile")?.is_none() {
            // Without the setting git checks nothing. With an empty list it still says which key it was.
            args.extend(["-c", "gpg.ssh.allowedSignersFile=/dev/null"]);
        }
        args.extend(["log", "--no-walk=unsorted", "--stdin", "--format=%H%x00%G?%x00%GS%x00%GK%x00%GF"]);
        let ask: String = signed.keys().map(|oid| format!("{oid}\n")).collect();
        let out = run_git(self.path(), args, Some(ask.as_bytes()), &[], true, true)?.stdout_string();
        let mut found = HashMap::new();
        for line in out.lines() {
            let [oid, state, signer, key, print] = line.split('\0').collect::<Vec<_>>()[..] else { continue };
            let Some(&with) = signed.get(oid) else { continue };
            let ours = own.as_deref().is_some_and(|own| own == print);
            let state = match state {
                "G" => SignState::Verified,
                "U" if ours => SignState::Verified,
                "U" => SignState::UnknownKey,
                "X" | "Y" => SignState::Expired,
                "R" => SignState::Revoked,
                "B" => SignState::Bad,
                _ => SignState::CantCheck,
            };
            let key = if key.is_empty() { print } else { key };
            found.insert(oid.to_owned(), Signature { state, with, signer: signer.to_owned(), key: key.to_owned() });
        }
        Ok(found)
    }

    fn setting(&self, how: &[&str], key: &str) -> Result<Option<String>> {
        let found = self.git_read_raw([&["config"], how, &["--get", key]].concat())?;
        let value = found.stdout_string().trim_end_matches('\n').to_owned();
        Ok((found.status.success() && !value.is_empty()).then_some(value))
    }
}

fn scope_arg(scope: SignScope) -> &'static str {
    match scope {
        SignScope::ThisClone => "--local",
        SignScope::AllClones => "--global",
    }
}

/// The SSH keys of `home` whose public half is there, in its `.ssh` folder.
pub fn ssh_keys(home: &Path) -> Vec<PublicKey> {
    let Ok(files) = std::fs::read_dir(home.join(".ssh")) else { return vec![] };
    let mut paths: Vec<PathBuf> =
        files.flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "pub")).collect();
    paths.sort();
    paths.iter().filter_map(|path| read_public(path)).collect()
}

/// Makes a key without a passphrase in `home`'s `.ssh`, and returns its public half. Never replaces a file.
pub fn new_ssh_key(home: &Path, name: &str, comment: &str) -> Result<PublicKey> {
    let fits = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
    if name.is_empty() || name.starts_with(['-', '.']) || name.ends_with(".pub") || !name.chars().all(fits) {
        return Err(GitError::InvalidInput("a key's name has only letters, digits, - and _".into()));
    }
    if comment.chars().any(char::is_control) {
        return Err(GitError::InvalidInput("the comment can't have a line break".into()));
    }
    let folder = home.join(".ssh");
    let path = folder.join(name);
    let public = folder.join(format!("{name}.pub"));
    for file in [&path, &public] {
        if file.symlink_metadata().is_ok() {
            return Err(GitError::InvalidInput(format!("there is a file {} already", file.display())));
        }
    }
    if !folder.exists() {
        #[cfg(unix)]
        std::fs::DirBuilder::new().mode(0o700).create(&folder)?;
        #[cfg(windows)]
        std::fs::create_dir(&folder)?;
    }
    let mut command = crate::run::quiet(crate::shell::ssh_keygen());
    command.args(["-q", "-t", "ed25519", "-N", "", "-C", comment, "-f"]).arg(&path);
    // It would ask before it replaces a file, and gets no answer.
    let out = command.stdin(Stdio::null()).output().map_err(map_spawn_error)?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(GitError::Command { what: "ssh-keygen".into(), stderr });
    }
    read_public(&public).ok_or_else(|| GitError::NotFound(public.display().to_string()))
}

/// Signs a word with the key, to see that it works before git is told to use it.
pub fn try_ssh_key(key: &Path) -> Result<()> {
    if read_public(key).is_none() {
        return Err(GitError::InvalidInput(format!("{} isn't a public SSH key", key.display())));
    }
    let mut command = crate::run::quiet(crate::shell::ssh_keygen());
    command.args(["-Y", "sign", "-n", "git", "-f"]).arg(key);
    never_ask(&mut command);
    command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(map_spawn_error)?;
    if let Some(mut stdin) = child.stdin.take() {
        // It may have ended already, and says why.
        let _ = stdin.write_all(b"Oxel");
    }
    let out = child.wait_with_output()?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    let why = ssh_problem(&said).unwrap_or("ssh-keygen can't sign with this key.");
    Err(GitError::Signing { why: why.into(), said })
}

/// Without a terminal nobody can answer a question for a passphrase, and it would wait forever.
pub(crate) fn never_ask(command: &mut Command) {
    if std::env::var_os("SSH_ASKPASS").is_none() {
        command.env("SSH_ASKPASS", "/usr/bin/false");
    }
    command.env("SSH_ASKPASS_REQUIRE", "force");
}

fn is_public_line(line: &str) -> bool {
    ["ssh-", "ecdsa-", "sk-ssh-", "sk-ecdsa-"].iter().any(|start| line.starts_with(start))
}

/// Where the public half of a key is, for a setting that may name either half.
fn public_path(path: &str) -> PathBuf {
    if path.ends_with(".pub") { path.into() } else { format!("{path}.pub").into() }
}

/// Reads a public key, and nothing from a file that holds something else.
fn read_public(path: &Path) -> Option<PublicKey> {
    use std::io::Read;
    if path.extension().is_none_or(|e| e != "pub") {
        return None;
    }
    let mut start = [0; 4];
    let mut file = std::fs::File::open(path).ok()?;
    file.read_exact(&mut start).ok()?;
    if !matches!(&start, b"ssh-" | b"ecds" | b"sk-s" | b"sk-e") {
        return None;
    }
    let mut rest = String::new();
    file.take(20_000).read_to_string(&mut rest).ok()?;
    let line = format!("{}{rest}", String::from_utf8_lossy(&start));
    public_key(line.trim(), Some(path))
}

fn public_key(line: &str, path: Option<&Path>) -> Option<PublicKey> {
    if !is_public_line(line) || line.contains(['\n', '\r']) {
        return None;
    }
    let mut command = crate::run::quiet(crate::shell::ssh_keygen());
    command.args(["-l", "-E", "sha256", "-f", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(format!("{line}\n").as_bytes());
    }
    let out = child.wait_with_output().ok().filter(|out| out.status.success())?;
    // "256 SHA256:… comment (ED25519)"
    let fingerprint = String::from_utf8_lossy(&out.stdout).split(' ').nth(1)?.to_owned();
    let comment = line.splitn(3, ' ').nth(2).unwrap_or_default().to_owned();
    Some(PublicKey { path: path.map(Path::to_owned), line: line.to_owned(), fingerprint, comment })
}

const NO_PINENTRY: &str = if cfg!(target_os = "macos") {
    "GPG wanted to ask for the passphrase and has no window for it. Install pinentry-mac, or unlock the key in a \
     terminal first."
} else {
    "GPG wanted to ask for the passphrase and has no window for it. Install a pinentry with a window, or unlock the \
     key in a terminal first."
};

/// The `ssh-keygen` of Git for Windows doesn't reach the agent of Windows.
const LOCKED_KEY: &str = if cfg!(target_os = "macos") {
    "The SSH key has a passphrase, and nothing can ask for it here. Add the key to the agent first, with \
     ssh-add --apple-use-keychain."
} else if cfg!(windows) {
    "The SSH key has a passphrase, and nothing can ask for it here. Choose a key without one."
} else {
    "The SSH key has a passphrase, and nothing can ask for it here. Add the key to the agent first, with ssh-add."
};

/// Why a commit couldn't be signed, if that is what git says there.
pub(crate) fn signing_problem(said: &str) -> Option<&'static str> {
    let has = |text: &str| said.contains(text);
    if has("user.signingkey or gpg.ssh.defaultKeyCommand needs to be configured") {
        return Some("Signing with SSH is on, but no key is chosen.");
    }
    if has("gpg.format") && (has("invalid value") || has("bad config")) {
        return Some("The setting gpg.format has a value that git doesn't know.");
    }
    if !has("failed to write commit object") {
        return None;
    }
    // Git for Windows says "spawn".
    if has("cannot run ") || has("cannot exec ") || has("cannot spawn ") {
        return Some(
            "The program that signs isn't on this computer, or not where git looks for it. Install GPG, or sign with an \
             SSH key.",
        );
    }
    if has("gpg failed to sign") || has("gpgsm") {
        let lower = said.to_lowercase();
        let has = |text: &str| lower.contains(text);
        return Some(if has("no secret key") || has("secret key not available") {
            "GPG has no private key for the one that is set. Look at user.signingkey."
        } else if has("inappropriate ioctl") || has("no pinentry") || has("cannot open '/dev/tty'") {
            NO_PINENTRY
        } else if has("bad passphrase") {
            "The passphrase for the GPG key was wrong."
        } else if has("cancelled") || has("canceled") {
            "The question for the passphrase was canceled."
        } else if has("timeout") {
            "Nobody answered the question for the passphrase in time."
        } else if has("expired") {
            "The GPG key has expired."
        } else {
            "GPG couldn't sign the commit."
        });
    }
    ssh_problem(said)
}

fn ssh_problem(said: &str) -> Option<&'static str> {
    let has = |text: &str| said.contains(text);
    Some(if has("Couldn't load public key") {
        "The SSH key that is set for signing isn't there any more."
    } else if has("UNPROTECTED PRIVATE KEY") {
        "Other people on this computer can read the private key, so SSH refuses to use it. Allow only yourself to read it."
    } else if has("incorrect passphrase") {
        LOCKED_KEY
    } else if has("No private key found") {
        "Only the public half of the SSH key is here. The private one isn't beside it, nor in the SSH agent."
    } else if has("agent refused") || has("communication with agent failed") {
        "The SSH agent refused to sign. It may be locked, or somebody said no."
    } else if has("Load key") || has("Signing file") || has("Couldn't sign") {
        "SSH couldn't sign with this key."
    } else {
        return None;
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_words_for_what_signing_programs_say() {
        let gpg = |said: &str| {
            signing_problem(&format!(
                "error: gpg failed to sign the data:\n{said}\nfatal: failed to write commit object"
            ))
            .unwrap()
        };
        assert!(gpg("gpg: signing failed: No secret key").contains("no private key"));
        assert!(gpg("gpg: signing failed: Inappropriate ioctl for device").contains("no window"));
        assert!(gpg("gpg: signing failed: Operation cancelled").contains("canceled"));
        assert!(gpg("gpg: signing failed: Bad passphrase").contains("wrong"));
        assert!(gpg("something new").contains("couldn't sign"));
        for missing in ["cannot run gpg: No such file or directory", "cannot spawn gpg: No such file or directory"] {
            assert!(gpg(&format!("error: {missing}")).contains("isn't on this computer"));
        }
        // Not about signing.
        assert_eq!(signing_problem("error: insufficient permission\nfatal: failed to write commit object"), None);
        assert_eq!(signing_problem("fix: gpg failed to sign the data"), None);
    }

    #[test]
    fn only_one_public_line_counts() {
        assert!(is_public_line("ssh-ed25519 AAAA me"));
        assert!(!is_public_line("-----BEGIN OPENSSH PRIVATE KEY-----"));
        assert_eq!(public_key("ssh-ed25519 AAAA\nsecond", None), None);
        assert_eq!(public_path("/k/a"), Path::new("/k/a.pub"));
        assert_eq!(public_path("/k/a.pub"), Path::new("/k/a.pub"));
    }
}
