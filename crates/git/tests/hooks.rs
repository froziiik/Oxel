//! Commits with hooks: what they print, stopping them, and going without them.

use git::{CommitOptions, Committed, Repo, Stop};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use tempfile::TempDir;

struct World {
    _dir: TempDir,
    work: PathBuf,
    repo: Repo,
}

#[track_caller]
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// One commit, `a.txt` staged as "two" and "three" on disk.
fn world() -> World {
    let dir = TempDir::new().unwrap();
    let work = dunce::canonicalize(dir.path()).unwrap();
    git(&work, &["init", "-qb", "main"]);
    for (key, value) in [
        ("user.name", "Ann"),
        ("user.email", "ann@oxel.dev"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
        ("core.hooksPath", ".git/hooks"),
    ] {
        git(&work, &["config", key, value]);
    }
    fs::write(work.join("a.txt"), "one\n").unwrap();
    fs::write(work.join("b.txt"), "b\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-qm", "first"]);
    fs::write(work.join("a.txt"), "two\n").unwrap();
    git(&work, &["add", "."]);
    fs::write(work.join("a.txt"), "three\n").unwrap();
    let repo = Repo::open(&work).unwrap();
    World { _dir: dir, work, repo }
}

fn hook(w: &World, name: &str, script: &str) {
    let path = w.work.join(".git/hooks").join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    // Git for Windows runs all that are there.
    #[cfg(unix)]
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn options() -> CommitOptions {
    CommitOptions { message: "second".into(), amend: false, sign: None, all: false }
}

/// Commits, and stops as soon as the hook has printed `at`.
fn commit(w: &World, without: bool, at: Option<&str>) -> (git::Result<Committed>, String) {
    let stop = Stop::default();
    let mut said = String::new();
    let res = w.repo.commit_watched(&options(), without, &stop, &mut |text| {
        said.push_str(text);
        if at.is_some_and(|at| said.contains(at)) {
            stop.stop();
        }
    });
    (res, said)
}

fn running(pid: &str) -> bool {
    Command::new("kill").args(["-0", pid.trim()]).output().unwrap().status.success()
}

#[test]
fn what_a_hook_prints_comes_while_it_runs() {
    let w = world();
    assert!(!w.repo.has_commit_hooks());
    hook(&w, "pre-commit", "echo out; echo err >&2; sleep 1; echo late");
    assert!(w.repo.has_commit_hooks());
    let start = Instant::now();
    let mut times = vec![];
    let mut said = String::new();
    let done = w.repo.commit_watched(&options(), false, &Stop::default(), &mut |text| {
        times.push(start.elapsed());
        said.push_str(text);
    });
    assert_eq!(done.unwrap(), Committed::Done(git(&w.work, &["rev-parse", "HEAD"])));
    assert_eq!(said, "out\nerr\nlate\n");
    assert!(*times.last().unwrap() - times[0] > Duration::from_millis(700), "{times:?}");
    assert_eq!(w.repo.undo_log().unwrap().last().unwrap().what, "commit");
    git(&w.work, &["checkout", "-q", "a.txt"]);
    w.repo.undo_last().unwrap();
    assert_eq!(git(&w.work, &["log", "--format=%s"]), "first");
}

#[test]
fn a_refusal_says_what_the_hook_said() {
    let w = world();
    hook(&w, "pre-commit", "echo 'tabs in a.txt'; exit 1");
    let (res, _) = commit(&w, false, None);
    assert!(res.unwrap_err().to_string().contains("tabs in a.txt"));
    assert_eq!(git(&w.work, &["log", "--format=%s"]), "first");
    git(&w.work, &["reset", "-q", "--hard"]);
    let (res, _) = commit(&w, true, None);
    assert!(res.unwrap_err().to_string().contains("nothing to commit"));
}

#[test]
fn stopping_ends_the_whole_group_and_leaves_everything_as_it_was() {
    let w = world();
    // It ignores being asked, has a child, stages something, and hides what isn't staged, as some tools do.
    hook(
        &w,
        "pre-commit",
        "trap '' TERM; echo x > b.txt; echo new > c.txt; git add b.txt c.txt; git checkout -q -- a.txt
         sleep 60 & echo $! > .git/child; echo $$ > .git/hook; echo ready; wait; sleep 60",
    );
    let staged = git(&w.work, &["ls-files", "--stage"]);
    let start = Instant::now();
    let (res, _) = commit(&w, false, Some("ready"));
    let Committed::Stopped { put_back } = res.unwrap() else { panic!("a commit was made") };
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(put_back, ["a.txt", "b.txt"]);
    for file in ["child", "hook"] {
        assert!(!running(&fs::read_to_string(w.work.join(".git").join(file)).unwrap()), "{file} still runs");
    }
    assert_eq!(git(&w.work, &["log", "--format=%s"]), "first");
    assert_eq!(git(&w.work, &["ls-files", "--stage"]), staged);
    assert_eq!(fs::read_to_string(w.work.join("a.txt")).unwrap(), "three\n");
    assert_eq!(fs::read_to_string(w.work.join("b.txt")).unwrap(), "b\n");
    assert!(!w.work.join(".git/index.lock").exists());
    let kept = &w.repo.snapshots().unwrap()[0];
    assert_eq!(git(&w.work, &["show", &format!("{}:b.txt", kept.oid)]), "x");

    fs::remove_file(w.work.join(".git/hooks/pre-commit")).unwrap();
    assert!(matches!(commit(&w, false, None).0, Ok(Committed::Done(_))));
}

#[cfg(unix)]
#[test]
fn a_thread_that_blocks_signals_can_still_stop_a_hook() {
    let w = world();
    hook(&w, "pre-commit", "trap 'touch .git/heard; exit 1' TERM; echo ready; sleep 60 & wait");
    // SAFETY: only the mask of this test's thread changes, and it ends with the test.
    unsafe {
        let mut all = std::mem::zeroed();
        libc::sigfillset(&mut all);
        assert_eq!(libc::pthread_sigmask(libc::SIG_SETMASK, &all, std::ptr::null_mut()), 0);
    }
    let (res, _) = commit(&w, false, Some("ready"));
    assert_eq!(res.unwrap(), Committed::Stopped { put_back: vec![] });
    // It was asked, not only killed later, so git takes its own locks away too.
    assert!(w.work.join(".git/heard").exists());
}

#[test]
fn stopping_after_the_commit_keeps_it() {
    let w = world();
    hook(&w, "post-commit", "echo ready; sleep 60");
    let (res, _) = commit(&w, false, Some("ready"));
    assert_eq!(res.unwrap(), Committed::Done(git(&w.work, &["rev-parse", "HEAD"])));
    assert_eq!(git(&w.work, &["log", "-1", "--format=%s"]), "second");
}

#[test]
fn without_hooks_none_runs_and_nothing_is_remembered() {
    let w = world();
    for name in git::COMMIT_HOOKS {
        hook(&w, name, &format!("echo {name}; touch .git/ran-{name}; [ {name} != pre-commit ]"));
    }
    let config = fs::read(w.work.join(".git/config")).unwrap();
    let (res, said) = commit(&w, true, None);
    assert!(matches!(res, Ok(Committed::Done(_))));
    assert_eq!(said, "");
    assert!(git::COMMIT_HOOKS.iter().all(|name| !w.work.join(format!(".git/ran-{name}")).exists()));
    assert_eq!(fs::read(w.work.join(".git/config")).unwrap(), config);
    git(&w.work, &["add", "."]);
    assert!(commit(&w, false, None).0.is_err());
}

#[test]
fn a_program_that_a_hook_leaves_running_holds_nothing_up() {
    let w = world();
    hook(&w, "post-commit", "sleep 8 &");
    let start = Instant::now();
    assert!(matches!(commit(&w, false, None).0, Ok(Committed::Done(_))));
    assert!(start.elapsed() < Duration::from_secs(5));
}
