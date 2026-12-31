//! Tidying up a clone: what has to survive it, and finding commits that nothing names.

use git::{Repo, ResetMode, Stop, Upkeep};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

struct World {
    _dir: TempDir,
    work: PathBuf,
    repo: Repo,
}

fn command(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git").current_dir(dir).args(args).output().unwrap()
}

#[track_caller]
fn git(dir: &Path, args: &[&str]) -> String {
    let out = command(dir, args);
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn commit(work: &Path, text: &str) -> String {
    fs::write(work.join("a.txt"), text).unwrap();
    git(work, &["commit", "-qam", text]);
    git(work, &["rev-parse", "HEAD"])
}

fn world() -> World {
    let dir = TempDir::new().unwrap();
    let work = dunce::canonicalize(dir.path()).unwrap().join("work");
    fs::create_dir(&work).unwrap();
    git(&work, &["init", "-qb", "main"]);
    for (key, value) in
        [("user.name", "Ann"), ("user.email", "ann@oxel.dev"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")]
    {
        git(&work, &["config", key, value]);
    }
    fs::write(work.join("a.txt"), "one").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-qm", "one"]);
    let repo = Repo::open(&work).unwrap();
    World { _dir: dir, work, repo }
}

/// A commit that nothing names, not even a reflog.
fn lost(w: &World, subject: &str) -> String {
    git(&w.work, &["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", subject])
}

/// Makes everything that git has so far look three weeks old, longer than it waits.
fn age(w: &World) {
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(21 * 86_400);
    fn walk(dir: &Path, old: std::time::SystemTime) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, old);
            } else if path.is_file() {
                let orig = fs::metadata(&path).unwrap().permissions();
                let readonly = orig.readonly();
                if readonly {
                    #[cfg(unix)]
                    let writable = {
                        use std::os::unix::fs::PermissionsExt;
                        fs::Permissions::from_mode(orig.mode() | 0o200)
                    };
                    #[cfg(not(unix))]
                    #[expect(
                        clippy::permissions_set_readonly_false,
                        reason = "it only makes files world-writable on Unix"
                    )]
                    let writable = {
                        let mut p = orig.clone();
                        p.set_readonly(false);
                        p
                    };
                    fs::set_permissions(&path, writable).unwrap();
                }
                fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
                if readonly {
                    fs::set_permissions(&path, orig).unwrap();
                }
            }
        }
    }
    walk(&w.work.join(".git/objects"), old);
}

fn has(w: &World, oid: &str) -> bool {
    command(&w.work, &["cat-file", "-e", oid]).status.success()
}

#[test]
fn what_undo_needs_survives_even_with_settings_that_throw_it_away() {
    let w = world();
    // Only in the reflog, and in Oxel's list for Undo.
    let undone = commit(&w.work, "two");
    // A snapshot is all that has this text.
    fs::write(w.work.join("a.txt"), "only in a snapshot").unwrap();
    w.repo.reset("HEAD~1", ResetMode::Hard).unwrap();
    let snapshot = w.repo.snapshots().unwrap()[0].clone();
    // A stash, a staged file, and the commit of a second folder without a branch.
    fs::write(w.work.join("a.txt"), "stashed").unwrap();
    git(&w.work, &["stash", "-q"]);
    fs::write(w.work.join("new.txt"), "staged").unwrap();
    git(&w.work, &["add", "new.txt"]);
    let staged = git(&w.work, &["rev-parse", ":new.txt"]);
    let beside = w.work.with_file_name("beside");
    git(&w.work, &["worktree", "add", "-q", "--detach", beside.to_str().unwrap()]);
    let detached = commit(&beside, "beside");
    age(&w);
    // Too young to go, although nothing names them.
    let young = lost(&w, "young");
    let stash = w.repo.stashes().unwrap()[0].clone();
    git(&w.work, &["update-ref", "refs/keep", &stash.oid]);
    git(&w.work, &["update-ref", "-d", "refs/keep"]);

    for key in ["gc.pruneExpire", "gc.reflogExpire", "gc.reflogExpireUnreachable", "gc.worktreePruneExpire"] {
        git(&w.work, &["config", key, "now"]);
    }
    let settings = fs::read(w.work.join(".git/config")).unwrap();
    let logs = git(&w.work, &["reflog", "--format=%H %gs"]);
    for how in [Upkeep::Quick, Upkeep::Full, Upkeep::Full] {
        assert!(w.repo.tidy_up(how, &Stop::default()).unwrap());
    }
    for oid in [&undone, &snapshot.oid, &staged, &detached, &young, &stash.oid] {
        assert!(has(&w, oid), "{oid} is gone");
    }
    assert_eq!(git(&w.work, &["show", &format!("{}:a.txt", snapshot.oid)]), "only in a snapshot");
    assert_eq!(w.repo.snapshots().unwrap()[0], snapshot);
    assert_eq!(git(&w.work, &["reflog", "--format=%H %gs"]), logs);
    assert_eq!(fs::read(w.work.join(".git/config")).unwrap(), settings);
    git(&w.work, &["fsck", "--strict"]);
    git(&w.work, &["reset", "-q"]);
    assert_eq!(w.repo.undo_last().unwrap().old_oid, undone);
}

#[test]
fn only_the_full_one_lets_go_and_only_of_what_is_old() {
    let w = world();
    let old = lost(&w, "old");
    age(&w);
    let young = lost(&w, "young");
    assert!(w.repo.tidy_up(Upkeep::Quick, &Stop::default()).unwrap());
    assert!(has(&w, &old) && has(&w, &young));

    // A clone that never lets go stays so.
    git(&w.work, &["config", "gc.pruneExpire", "never"]);
    assert!(w.repo.tidy_up(Upkeep::Full, &Stop::default()).unwrap());
    assert!(has(&w, &old));
}

#[test]
fn old_lost_commits_go_with_the_full_one() {
    let w = world();
    let old = lost(&w, "old");
    age(&w);
    let young = lost(&w, "young");
    assert!(w.repo.tidy_up(Upkeep::Full, &Stop::default()).unwrap());
    assert!(!has(&w, &old) && has(&w, &young));
}

#[test]
fn nothing_is_fetched_or_set_up() {
    let w = world();
    let origin = w.work.with_file_name("origin");
    git(w.work.parent().unwrap(), &["clone", "-q", "--bare", "work", "origin"]);
    git(&w.work, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&w.work, &["config", "maintenance.strategy", "incremental"]);
    git(&w.work, &["config", "maintenance.prefetch.enabled", "true"]);
    let settings = fs::read(w.work.join(".git/config")).unwrap();
    for how in [Upkeep::Quick, Upkeep::Full] {
        assert!(w.repo.tidy_up(how, &Stop::default()).unwrap());
    }
    assert_eq!(git(&w.work, &["for-each-ref", "--format=%(refname)"]), "refs/heads/main");
    assert_eq!(fs::read(w.work.join(".git/config")).unwrap(), settings);
}

#[test]
fn the_space_shrinks_and_a_second_run_waits() {
    let w = world();
    // Lines that hardly compress alone, so that packing them saves space wherever it is counted in whole files.
    let lines: String = (1..500_u32).map(|n| format!("{}\n", n.wrapping_mul(2_654_435_761))).collect();
    for i in 0..20 {
        commit(&w.work, &format!("text {i}\n{lines}"));
    }
    let before = w.repo.space().unwrap();
    assert!(before.loose >= 60 && before.packs == 0 && before.bytes > 0, "{before:?}");
    assert!(w.repo.tidy_up(Upkeep::Quick, &Stop::default()).unwrap());
    let quick = w.repo.space().unwrap();
    assert!(quick.loose == 0 && quick.packs == 1 && quick.bytes < before.bytes, "{quick:?}");
    assert!(w.repo.tidy_up(Upkeep::Full, &Stop::default()).unwrap());
    let after = w.repo.space().unwrap();
    assert!(after.loose == 0 && after.packs == 1 && after.bytes < before.bytes, "{after:?}");

    #[cfg(unix)]
    {
        let host = Command::new("uname").arg("-n").output().unwrap();
        assert!(host.status.success());
        let pid = format!("{} {}", std::process::id(), String::from_utf8_lossy(&host.stdout).trim());
        fs::write(w.work.join(".git/gc.pid"), pid).unwrap();
        let said = w.repo.tidy_up(Upkeep::Full, &Stop::default()).unwrap_err().to_string();
        assert!(said.contains("already tidying"), "{said}");
    }
}

#[test]
fn lost_commits_are_found_and_come_back() {
    let w = world();
    let stop = Stop::default();
    assert_eq!(w.repo.lost_commits(10, &stop).unwrap().unwrap(), []);
    // The reflog still leads to this one.
    commit(&w.work, "two");
    git(&w.work, &["reset", "-q", "--hard", "HEAD~1"]);
    let first = lost(&w, "first\n\nwith more");
    let second = git(&w.work, &["commit-tree", "HEAD^{tree}", "-p", &first, "-m", "second"]);
    let found = w.repo.lost_commits(10, &stop).unwrap().unwrap();
    // The first is part of the second, so one is enough to bring both back.
    assert_eq!(
        found.iter().map(|c| (&*c.oid, &*c.subject, &*c.author)).collect::<Vec<_>>(),
        [(&*second, "second", "Ann")]
    );
    w.repo.create_branch("back", Some(&second), false).unwrap();
    assert_eq!(w.repo.lost_commits(10, &stop).unwrap().unwrap(), []);
    assert_eq!(git(&w.work, &["log", "--format=%s", "-2", "back"]), "second\nfirst");

    stop.stop();
    assert!(w.repo.lost_commits(10, &stop).unwrap().is_none());
    assert!(!w.repo.tidy_up(Upkeep::Full, &stop).unwrap());
}
