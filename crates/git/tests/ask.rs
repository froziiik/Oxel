//! A commit message from a command of the user.

use git::{GitError, Repo, Stop};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;
use tempfile::TempDir;

const LONG: Duration = Duration::from_secs(20);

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

/// `a.txt` is staged as "two" and is "three" on disk. `b.txt` is changed and not staged.
fn world() -> World {
    let dir = TempDir::new().unwrap();
    let work = dunce::canonicalize(dir.path()).unwrap();
    git(&work, &["init", "-qb", "main"]);
    for (key, value) in [("user.name", "Ann"), ("user.email", "ann@oxel.dev"), ("commit.gpgsign", "false")] {
        git(&work, &["config", key, value]);
    }
    fs::write(work.join("a.txt"), "one\n").unwrap();
    fs::write(work.join("b.txt"), "b\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-qm", "first"]);
    fs::write(work.join("a.txt"), "two\n").unwrap();
    git(&work, &["add", "."]);
    fs::write(work.join("a.txt"), "three\n").unwrap();
    fs::write(work.join("b.txt"), "changed\n").unwrap();
    let repo = Repo::open(&work).unwrap();
    World { _dir: dir, work, repo }
}

fn ask(w: &World, command: &str) -> git::Result<Option<String>> {
    w.repo.message_from(command, None, &Stop::default(), LONG)
}

#[track_caller]
fn refusal(res: git::Result<Option<String>>) -> String {
    match res {
        Err(GitError::Program { said, .. }) => said,
        other => panic!("{other:?}"),
    }
}

#[cfg(unix)]
fn running(w: &World, file: &str) -> bool {
    let pid = fs::read_to_string(w.work.join(".git").join(file)).unwrap();
    Command::new("kill").args(["-0", pid.trim()]).output().unwrap().status.success()
}

#[test]
fn it_gets_what_is_staged_and_nothing_changes() {
    let w = world();
    let before = (git(&w.work, &["ls-files", "--stage"]), git(&w.work, &["status", "--porcelain"]));
    let diff = ask(&w, "cat # all of it").unwrap().unwrap();
    assert!(diff.contains("+two") && !diff.contains("three") && !diff.contains("b.txt"), "{diff}");
    assert_eq!(ask(&w, "printf '\\n Subject\\r\\n\\r\\nBody \\n\\n'").unwrap().unwrap(), "Subject\n\nBody");
    assert_eq!((git(&w.work, &["ls-files", "--stage"]), git(&w.work, &["status", "--porcelain"])), before);
}

#[test]
fn a_list_gives_its_own_files() {
    let w = world();
    let index = git(&w.work, &["ls-files", "--stage"]);
    let diff = w.repo.message_from("cat", Some(&["b.txt"]), &Stop::default(), LONG).unwrap().unwrap();
    assert!(diff.contains("+changed") && !diff.contains("a.txt"), "{diff}");
    assert_eq!(git(&w.work, &["ls-files", "--stage"]), index);
}

#[test]
fn without_a_command_or_a_diff_nothing_runs() {
    let w = world();
    assert!(matches!(ask(&w, "  "), Err(GitError::InvalidInput(_))));
    git(&w.work, &["reset", "-q"]);
    assert!(matches!(ask(&w, "touch .git/ran; echo x"), Err(GitError::InvalidInput(_))));
    assert!(!w.work.join(".git/ran").exists());
    let stop = Stop::default();
    stop.stop();
    git(&w.work, &["add", "."]);
    assert_eq!(w.repo.message_from("touch .git/ran; echo x", None, &stop, LONG).unwrap(), None);
    assert!(!w.work.join(".git/ran").exists());
}

#[test]
fn failures_say_why() {
    let w = world();
    let said = refusal(ask(&w, "echo half; echo no key >&2; exit 3"));
    assert!(said.contains("no key") && said.contains('3') && !said.contains("half"), "{said}");
    assert!(refusal(ask(&w, "no-such-program-here")).contains("not found"));
    assert!(refusal(ask(&w, "true")).contains("printed nothing"));
    assert!(ask(&w, "yes").is_err(), "it never ends by itself");
    assert!(refusal(ask(&w, "yes | head -c 99999")).contains("far more"));
}

#[test]
fn a_big_diff_that_is_not_read_does_no_harm() {
    let w = world();
    fs::write(w.work.join("a.txt"), "a line\n".repeat(200_000)).unwrap();
    git(&w.work, &["add", "a.txt"]);
    assert_eq!(ask(&w, "echo Short").unwrap().unwrap(), "Short");
}

#[cfg(unix)]
#[test]
fn stopping_and_the_limit_end_everything() {
    let w = world();
    let script =
        "trap '' TERM; sleep 60 & echo $! > .git/child; echo $$ > .git/shell; touch .git/ready; wait; sleep 60";
    let start = Instant::now();
    let stop = Stop::default();
    std::thread::scope(|s| {
        s.spawn(|| {
            while !w.work.join(".git/ready").exists() && start.elapsed() < LONG {
                std::thread::sleep(Duration::from_millis(20));
            }
            stop.stop();
        });
        assert_eq!(w.repo.message_from(script, None, &stop, Duration::from_secs(60)).unwrap(), None);
    });
    assert!(!running(&w, "child") && !running(&w, "shell"));

    let said = refusal(w.repo.message_from(script, None, &Stop::default(), Duration::from_secs(1)));
    assert!(said.contains("longer than 1 second"), "{said}");
    assert!(!running(&w, "child") && !running(&w, "shell"));
    assert!(start.elapsed() < Duration::from_secs(30));
}

#[cfg(unix)]
#[test]
fn what_it_leaves_running_ends_and_the_message_stays() {
    let w = world();
    let start = Instant::now();
    let message = ask(&w, "sleep 60 & echo $! > .git/child; echo Subject").unwrap();
    assert_eq!(message.as_deref(), Some("Subject"));
    assert!(start.elapsed() < Duration::from_secs(5));
    std::thread::sleep(Duration::from_millis(200));
    assert!(!running(&w, "child"));
}
