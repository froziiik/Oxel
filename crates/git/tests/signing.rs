//! Signing with keys made here, in a home of its own. The real `~/.ssh` and settings are never touched.

use git::{CommitOptions, GitError, Repo, SignScope, SignState, SignWith, new_ssh_key, ssh_keys, try_ssh_key};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, OnceLock};
use tempfile::TempDir;

/// The tests share one home, so they take turns.
struct World {
    _turn: MutexGuard<'static, ()>,
    _dir: TempDir,
    home: PathBuf,
    work: PathBuf,
    repo: Repo,
}

fn world() -> World {
    static HOME: OnceLock<(TempDir, Mutex<()>)> = OnceLock::new();
    let (home, turn) = HOME.get_or_init(|| {
        let home = TempDir::new().unwrap();
        // SAFETY: every test starts here and waits for this, so nothing else reads or writes the environment.
        unsafe {
            std::env::set_var("HOME", home.path());
            std::env::set_var("GIT_CONFIG_GLOBAL", home.path().join("gitconfig"));
            std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
            std::env::set_var("GNUPGHOME", home.path().join("gnupg"));
            for name in ["SSH_AUTH_SOCK", "SSH_ASKPASS", "XDG_CONFIG_HOME", "GPG_TTY"] {
                std::env::remove_var(name);
            }
        }
        (home, Mutex::new(()))
    });
    let turn = turn.lock().unwrap_or_else(|e| e.into_inner());
    let home = dunce::canonicalize(home.path()).unwrap();
    let _ = fs::remove_dir_all(home.join(".ssh"));
    let _ = fs::remove_file(home.join("gitconfig"));
    let dir = TempDir::new().unwrap();
    let work = dunce::canonicalize(dir.path()).unwrap();
    git(&work, &["init", "-qb", "main"]);
    git(&work, &["config", "user.name", "Ann"]);
    git(&work, &["config", "user.email", "ann@oxel.dev"]);
    let repo = Repo::open(&work).unwrap();
    World { _turn: turn, _dir: dir, home, work, repo }
}

#[track_caller]
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn commit(w: &World, text: &str) -> git::Result<String> {
    fs::write(w.work.join("a.txt"), text).unwrap();
    git(&w.work, &["add", "."]);
    w.repo.commit(&CommitOptions { message: text.into(), amend: false, sign: None, all: false })
}

#[track_caller]
fn why(result: git::Result<impl std::fmt::Debug>) -> String {
    match result.unwrap_err() {
        GitError::Signing { why, said } => {
            assert!(!said.is_empty());
            why
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn from_no_key_to_a_verified_commit() {
    let w = world();
    let signing = w.repo.signing().unwrap();
    assert!(!signing.on && signing.key.is_none() && signing.with == SignWith::Gpg);
    let plain = commit(&w, "plain").unwrap();
    assert_eq!(ssh_keys(&w.home), []);

    let key = new_ssh_key(&w.home, "id_signing", "ann@mac").unwrap();
    assert_eq!(ssh_keys(&w.home), std::slice::from_ref(&key));
    assert_eq!(key.comment, "ann@mac");
    assert!(key.line.starts_with("ssh-ed25519 ") && key.fingerprint.starts_with("SHA256:"));
    #[cfg(unix)]
    {
        let mode = |path: &str| fs::metadata(w.home.join(path)).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(".ssh"), mode(".ssh/id_signing")), (0o700, 0o600));
    }
    let path = key.path.clone().unwrap();
    try_ssh_key(&path).unwrap();

    let plan = w.repo.plan_signing(&path, SignScope::ThisClone).unwrap();
    assert_eq!(plan.replaced().count(), 0);
    let keys: Vec<_> = plan.changes.iter().map(|c| (c.key, c.new.as_str())).collect();
    assert_eq!(keys, [("gpg.format", "ssh"), ("user.signingkey", path.to_str().unwrap()), ("commit.gpgsign", "true")]);
    // Looking writes nothing.
    assert!(!w.repo.signing().unwrap().on);
    w.repo.apply_signing(&plan, false).unwrap();
    assert!(!w.home.join("gitconfig").exists(), "only this clone");
    let signing = w.repo.signing().unwrap();
    assert!(signing.on && signing.only_here && signing.with == SignWith::Ssh);
    assert_eq!(signing.public, Some(key.clone()));

    let signed = commit(&w, "signed").unwrap();
    let found = w.repo.signatures(&[plain.clone(), signed.clone()]).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!((found[&signed].state, &found[&signed].key), (SignState::Verified, &key.fingerprint));

    // Somebody else's key, and a commit that was changed after it was signed.
    let other = new_ssh_key(&w.home, "other", "").unwrap();
    git(&w.work, &["config", "user.signingkey", other.path.unwrap().to_str().unwrap()]);
    assert_eq!(w.repo.signatures(std::slice::from_ref(&signed)).unwrap()[&signed].state, SignState::UnknownKey);
    let raw = git(&w.work, &["cat-file", "commit", &signed]).replace("\n\nsigned", "\n\nforged") + "\n";
    fs::write(w.work.join("raw"), raw).unwrap();
    let forged = git(&w.work, &["hash-object", "-t", "commit", "-w", "raw"]);
    assert_eq!(w.repo.signatures(std::slice::from_ref(&forged)).unwrap()[&forged].state, SignState::Bad);

    // A list of trusted people names them.
    fs::write(w.home.join("signers"), format!("ann@oxel.dev {}\n", key.line)).unwrap();
    git(&w.work, &["config", "gpg.ssh.allowedSignersFile", w.home.join("signers").to_str().unwrap()]);
    let found = w.repo.signatures(std::slice::from_ref(&signed)).unwrap();
    assert_eq!((found[&signed].state, found[&signed].signer.as_str()), (SignState::Verified, "ann@oxel.dev"));

    w.repo.sign_here(Some(false)).unwrap();
    let plain = commit(&w, "plain again").unwrap();
    assert!(w.repo.signatures(&[plain]).unwrap().is_empty());
    w.repo.sign_here(None).unwrap();
    assert!(!w.repo.signing().unwrap().only_here);
}

#[test]
fn nothing_is_replaced_without_asking() {
    let w = world();
    let key = new_ssh_key(&w.home, "id_signing", "").unwrap();
    let private = fs::read(w.home.join(".ssh/id_signing")).unwrap();
    assert!(new_ssh_key(&w.home, "id_signing", "").is_err());
    fs::remove_file(w.home.join(".ssh/id_signing.pub")).unwrap();
    assert!(new_ssh_key(&w.home, "id_signing", "").is_err(), "the private half is still there");
    assert_eq!(fs::read(w.home.join(".ssh/id_signing")).unwrap(), private);
    fs::write(w.home.join(".ssh/id_signing.pub"), format!("{}\n", key.line)).unwrap();
    for name in ["", "../x", "-f", ".x", "a b", "a.pub"] {
        assert!(new_ssh_key(&w.home, name, "").is_err(), "{name}");
    }

    let path = key.path.unwrap();
    git(&w.work, &["config", "--global", "user.signingkey", "ABCDEF"]);
    let plan = w.repo.plan_signing(&path, SignScope::AllClones).unwrap();
    assert_eq!(plan.replaced().map(|c| c.now.as_deref().unwrap()).collect::<Vec<_>>(), ["ABCDEF"]);
    let before = fs::read(w.home.join("gitconfig")).unwrap();
    assert!(w.repo.apply_signing(&plan, false).is_err());
    assert_eq!(fs::read(w.home.join("gitconfig")).unwrap(), before);
    git(&w.work, &["config", "--global", "user.signingkey", "OTHER"]);
    assert!(w.repo.apply_signing(&plan, true).unwrap_err().to_string().contains("changed meanwhile"));
    let plan = w.repo.plan_signing(&path, SignScope::AllClones).unwrap();
    w.repo.apply_signing(&plan, true).unwrap();
    assert_eq!(git(&w.work, &["config", "--local", "--get-regexp", "^user"]).lines().count(), 2);
    assert!(w.repo.signing().unwrap().on);
    commit(&w, "signed").unwrap();
}

#[test]
fn a_private_key_is_never_read() {
    let w = world();
    let key = new_ssh_key(&w.home, "id_signing", "").unwrap();
    let private = w.home.join(".ssh/id_signing");
    assert!(w.repo.plan_signing(&private, SignScope::ThisClone).is_err());
    // The setting may name the private half. The public one is read for it.
    git(&w.work, &["config", "gpg.format", "ssh"]);
    git(&w.work, &["config", "user.signingkey", "~/.ssh/id_signing"]);
    assert_eq!(w.repo.signing().unwrap().public.unwrap().line, key.line);
    // A private key with the wrong name isn't shown either.
    fs::copy(&private, w.home.join(".ssh/wrong.pub")).unwrap();
    assert_eq!(ssh_keys(&w.home).len(), 1);
    assert!(try_ssh_key(&w.home.join(".ssh/wrong.pub")).is_err());
}

#[test]
fn it_says_why_signing_failed() {
    let w = world();
    git(&w.work, &["config", "commit.gpgsign", "true"]);
    git(&w.work, &["config", "gpg.format", "ssh"]);
    assert!(why(commit(&w, "1")).contains("no key is chosen"));

    let key = new_ssh_key(&w.home, "id_signing", "").unwrap();
    let path = key.path.unwrap();
    let private = path.with_extension("");
    git(&w.work, &["config", "user.signingkey", path.to_str().unwrap()]);
    #[cfg(unix)]
    {
        fs::set_permissions(&private, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(why(commit(&w, "2")).contains("Other people"));
    }
    fs::remove_file(&private).unwrap();
    assert!(why(commit(&w, "3")).contains("Only the public half"));
    assert!(why(try_ssh_key(&path)).contains("Only the public half"));
    fs::remove_file(&path).unwrap();
    assert!(why(commit(&w, "4")).contains("isn't there any more"));

    let locked = w.home.join(".ssh/locked");
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "only a test", "-f"])
        .arg(&locked)
        .status()
        .unwrap();
    assert!(made.success());
    let public = w.home.join(".ssh/locked.pub");
    git(&w.work, &["config", "user.signingkey", public.to_str().unwrap()]);
    assert!(why(commit(&w, "5")).contains("has a passphrase"));
    assert!(why(try_ssh_key(&public)).contains("has a passphrase"));

    git(&w.work, &["config", "gpg.format", "openpgp"]);
    git(&w.work, &["config", "gpg.program", w.home.join("no-gpg").to_str().unwrap()]);
    assert!(why(commit(&w, "6")).contains("isn't on this computer"));
    let fake = w.home.join("fake-gpg");
    fs::write(&fake, "#!/bin/sh\necho 'gpg: signing failed: No secret key' >&2\nexit 2\n").unwrap();
    #[cfg(unix)]
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    git(&w.work, &["config", "gpg.program", fake.to_str().unwrap()]);
    assert!(why(commit(&w, "7")).contains("no private key"));
    git(&w.work, &["config", "gpg.format", "nope"]);
    assert!(why(commit(&w, "8")).contains("doesn't know"));
    assert!(w.repo.head().unwrap().oid.is_none(), "nothing was committed");
}
