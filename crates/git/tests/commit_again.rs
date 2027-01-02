//! A commit that fails because git's cleanup had moved HEAD's commit away is tried once more.
//! Alone in its file: it puts another `git` in front for the whole process.
#![cfg(unix)]

use git::{CommitOptions, Repo, Stop};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

#[track_caller]
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// `git commit` fails as often as the file `fail` has lines, with what `words` says. Each try is noted in `tries`.
const FRONT: &str = r#"#!/bin/sh
here=$(dirname "$0")
for arg in "$@"; do
    if [ "$arg" = commit ]; then
        echo try >> "$here/tries"
        if [ -s "$here/fail" ]; then
            sed -i.old 1d "$here/fail"
            cat "$here/words" >&2
            if [ -e "$here/elsewhere" ]; then
                PATH=${PATH#*:} git --git-dir="$here/../work/.git" symbolic-ref HEAD refs/heads/other
            fi
            exit $(cat "$here/code")
        fi
        break
    fi
done
PATH=${PATH#*:} exec git "$@"
"#;

#[test]
fn only_a_plain_commit_is_tried_once_more() {
    let dir = TempDir::new().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    let (front, work) = (root.join("front"), root.join("work"));
    fs::create_dir_all(&front).unwrap();
    fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "-qb", "main"]);
    for (key, value) in [("user.name", "Ann"), ("user.email", "ann@oxel.dev"), ("commit.gpgsign", "false")] {
        git(&work, &["config", key, value]);
    }
    fs::write(work.join("a.txt"), "one\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-qm", "first"]);

    fs::write(front.join("git"), FRONT).unwrap();
    fs::set_permissions(front.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", front.display(), std::env::var("PATH").unwrap());
    // SAFETY: the only test in this process, and no thread of it runs yet.
    unsafe { std::env::set_var("PATH", path) };

    let repo = Repo::open(&work).unwrap();
    let lost = "error: Could not read 1234\nfatal: could not parse HEAD\n";
    let count = || git(&work, &["rev-list", "--count", "HEAD"]);
    let code = |code: &str| fs::write(front.join("code"), code).unwrap();
    code("128");
    let commit = |text: &str, fails: usize, words: &str, amend: bool| {
        fs::write(work.join("a.txt"), text).unwrap();
        git(&work, &["add", "."]);
        fs::write(front.join("fail"), "x\n".repeat(fails)).unwrap();
        fs::write(front.join("words"), words).unwrap();
        let _ = fs::remove_file(front.join("tries"));
        let opts = CommitOptions { message: text.into(), amend, sign: None, all: false };
        let done = repo.commit_watched(&opts, false, &Stop::default(), &mut |_| {});
        (done.is_ok(), fs::read_to_string(front.join("tries")).unwrap().lines().count())
    };

    assert_eq!(commit("two", 1, lost, false), (true, 2));
    assert_eq!(count(), "2", "one commit, not two");
    assert_eq!(commit("three", 2, lost, false), (false, 2), "once more, not again and again");
    assert_eq!(commit("three", 1, lost, true), (false, 1), "an amend isn't tried again");
    let hook = "checking\nfatal: could not parse HEAD\n";
    assert_eq!(commit("three", 1, hook, false), (false, 1), "a hook said it, and would run twice");
    assert_eq!(commit("three", 1, "fatal: something else\n", false), (false, 1));
    code("1");
    assert_eq!(commit("three", 1, lost, false), (false, 1), "a hook said it, with the same words");
    assert_eq!(count(), "2");
    assert_eq!(git(&work, &["diff", "--cached", "--name-only"]), "a.txt", "what was staged still is");

    // Somebody switched meanwhile, to a branch on the same commit.
    git(&work, &["branch", "-f", "other", "main"]);
    let main = git(&work, &["rev-parse", "main"]);
    fs::write(front.join("elsewhere"), "").unwrap();
    assert_eq!(commit("four", 1, lost, false), (false, 1), "not on another branch");
    assert_eq!(git(&work, &["rev-parse", "main", "other"]), format!("{main}\n{main}"));
}
