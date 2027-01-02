//! Undo after a commit keeps the changes, and no undo replaces a file that git doesn't know.

use git::{CommitOptions, GitError, Repo};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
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
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

impl World {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let work = dir.path().join("work");
        fs::create_dir(&work).unwrap();
        git(&work, &["init", "-q", "-b", "main"]);
        for (key, value) in [
            ("user.name", "Mona"),
            ("user.email", "mona@example.com"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            git(&work, &["config", key, value]);
        }
        let repo = Repo::open(&work).unwrap();
        Self { _dir: dir, work, repo }
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.work.join(file), text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.work.join(file)).unwrap()
    }

    fn git(&self, args: &[&str]) -> String {
        git(&self.work, args)
    }

    fn commit(&self, file: &str, text: &str, message: &str, amend: bool) -> String {
        self.write(file, text);
        self.git(&["add", file]);
        self.repo.commit(&CommitOptions { message: message.into(), amend, sign: None, all: false }).unwrap()
    }

    #[track_caller]
    fn blocked(&self, words: &str) {
        match self.repo.undo_last().unwrap_err() {
            GitError::UndoBlocked(why) => assert!(why.contains(words), "{why}"),
            err => panic!("{err:?}"),
        }
    }
}

#[test]
fn a_commit_goes_and_its_changes_stay_staged() {
    let w = World::new();
    let first = w.commit("a", "one\n", "first", false);
    w.commit("a", "two\n", "second", false);
    // Edited further, and something else is staged.
    w.write("a", "three\n");
    w.write("b", "new\n");
    w.git(&["add", "b"]);
    assert!(w.repo.undo_last().unwrap().keeps_changes());
    assert_eq!(w.git(&["rev-parse", "HEAD"]), first);
    assert_eq!(
        (w.read("a"), w.git(&["show", ":a"]), w.git(&["show", ":b"])),
        ("three\n".into(), "two".into(), "new".into())
    );
    // The one before is next.
    assert_eq!(w.repo.undo_log().unwrap().len(), 1);
}

#[test]
fn an_amend_goes_back_to_the_commit_before_it() {
    let w = World::new();
    w.commit("a", "one\n", "first", false);
    let second = w.commit("a", "two\n", "second", false);
    w.commit("a", "three\n", "better", true);
    assert_eq!(w.repo.undo_last().unwrap().what, "amend");
    assert_eq!(w.git(&["rev-parse", "HEAD"]), second);
    assert_eq!(w.git(&["log", "-1", "--format=%s"]), "second");
    assert_eq!((w.read("a"), w.git(&["show", ":a"])), ("three\n".into(), "three".into()));
}

#[test]
fn the_first_commit_leaves_an_empty_branch_and_can_be_made_again() {
    let w = World::new();
    w.commit("a", "one\n", "first", false);
    w.repo.undo_last().unwrap();
    let head = w.repo.head().unwrap();
    assert_eq!((head.branch.as_deref(), head.oid), (Some("main"), None));
    assert_eq!((w.read("a"), w.git(&["status", "--porcelain"])), ("one\n".into(), "A  a".into()));
    w.commit("a", "one\n", "again", false);
    assert_eq!(w.git(&["log", "--format=%s"]), "again");
}

#[test]
fn after_a_switch_of_branches_it_waits_until_the_branch_is_back() {
    let w = World::new();
    let first = w.commit("a", "one\n", "first", false);
    let second = w.commit("a", "two\n", "second", false);
    w.git(&["switch", "-q", "-c", "topic", &first]);
    w.blocked("Switch to it first");
    assert_eq!((w.git(&["rev-parse", "main"]), w.read("a")), (second, "one\n".into()));
    w.git(&["switch", "-q", "main"]);
    w.repo.undo_last().unwrap();
    assert_eq!((w.git(&["rev-parse", "main"]), w.git(&["show", ":a"])), (first, "two".into()));
}

#[test]
fn nothing_is_undone_in_the_middle_of_a_merge() {
    let w = World::new();
    let first = w.commit("a", "one\n", "first", false);
    w.git(&["switch", "-q", "-c", "topic"]);
    w.commit("b", "b\n", "topic", false);
    w.git(&["switch", "-q", "main"]);
    let second = w.commit("a", "two\n", "second", false);
    w.git(&["merge", "-q", "--no-commit", "topic"]);
    w.blocked("in progress");
    // A commit that ends a merge is undone as a merge, since its second parent can't be staged.
    let merged =
        w.repo.commit(&CommitOptions { message: "merged".into(), amend: false, sign: None, all: false }).unwrap();
    assert_ne!(merged, first);
    assert_eq!(w.repo.undo_last().unwrap().what, "merge");
    assert_eq!((w.git(&["rev-parse", "HEAD"]), w.work.join("b").exists()), (second, false));
}

#[test]
fn undoing_a_merge_doesnt_replace_an_ignored_file() {
    let w = World::new();
    w.commit("old", "old\n", "first", false);
    w.git(&["switch", "-q", "-c", "topic"]);
    w.git(&["rm", "-q", "old"]);
    w.commit(".gitignore", "old\n", "ignored now", false);
    w.git(&["switch", "-q", "main"]);
    w.repo.merge("topic", true).unwrap();
    let merged = w.git(&["rev-parse", "HEAD"]);
    w.write("old", "secret\n");
    w.blocked("old would be overwritten");
    assert_eq!((w.read("old"), w.git(&["rev-parse", "HEAD"])), ("secret\n".into(), merged));
    fs::remove_file(w.work.join("old")).unwrap();
    w.repo.undo_last().unwrap();
    assert_eq!(w.read("old"), "old\n");
}
