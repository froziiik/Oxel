//! Adding staged changes to an earlier commit, and finding which one.

use git::{GitError, Operation, Repo};
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output().expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

fn write(dir: &Path, file: &str, text: &str) {
    fs::write(dir.join(file), text).expect("write");
}

fn read(dir: &Path, file: &str) -> String {
    fs::read_to_string(dir.join(file)).expect("read")
}

fn commit(dir: &Path, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", message]);
}

/// Four commits: a.txt, then b.txt, then the end of a.txt, then c.txt.
fn world() -> (TempDir, Repo) {
    let folder = TempDir::new().expect("a folder");
    let dir = folder.path();
    git(dir, &["init", "-qb", "main"]);
    for (key, value) in
        [("user.name", "Me"), ("user.email", "me@oxel.dev"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")]
    {
        git(dir, &["config", key, value]);
    }
    write(dir, "a.txt", "one\ntwo\nthree\nfour\nfive\n");
    commit(dir, "First");
    write(dir, "b.txt", "bee\nbeta\n");
    commit(dir, "Second\n\nWith a body.");
    write(dir, "a.txt", "one\ntwo\nthree\nfour\nFIVE\n");
    commit(dir, "Third");
    write(dir, "c.txt", "sea\n");
    commit(dir, "Fourth");
    let repo = Repo::open(dir).expect("open");
    (folder, repo)
}

fn subjects(repo: &Repo) -> String {
    git(repo.path(), &["log", "--format=%s"]).replace('\n', " ")
}

fn refused<T: std::fmt::Debug>(result: git::Result<T>) -> String {
    match result.expect_err("refused") {
        GitError::InvalidInput(why) | GitError::UndoBlocked(why) => why,
        other => panic!("{other:?}"),
    }
}

#[test]
fn into_the_middle_with_branches_and_undone() {
    let (_folder, repo) = world();
    let dir = repo.path();
    let before = git(dir, &["rev-parse", "HEAD"]);
    git(dir, &["branch", "at-second", "HEAD~2"]);
    git(dir, &["branch", "at-third", "HEAD~1"]);
    git(dir, &["branch", "at-first", "HEAD~3"]);
    let old = |name: &str| git(dir, &["rev-parse", name]);
    let (second, third, first) = (old("at-second"), old("at-third"), old("at-first"));
    write(dir, "b.txt", "BEE\nbeta\n");
    git(dir, &["add", "b.txt"]);
    write(dir, "b.txt", "BEE\nbeta\nnot staged\n");
    write(dir, "untracked.txt", "mine\n");

    repo.add_to_commit("HEAD~2").expect("added");
    assert_eq!(subjects(&repo), "Fourth Third Second First");
    assert_eq!(git(dir, &["show", "HEAD~2:b.txt"]), "BEE\nbeta");
    assert_eq!(git(dir, &["log", "-1", "--format=%b", "HEAD~2"]), "With a body.");
    assert_eq!(git(dir, &["status", "--porcelain"]), " M b.txt\n?? untracked.txt");
    assert_eq!(read(dir, "b.txt"), "BEE\nbeta\nnot staged\n");
    assert_eq!((old("at-second"), old("at-third")), (old("HEAD~2"), old("HEAD~1")));
    assert_eq!(old("at-first"), first);

    repo.undo_last().expect("undone");
    assert_eq!(old("HEAD"), before);
    assert_eq!((old("at-second"), old("at-third")), (second, third));
    assert_eq!(git(dir, &["status", "--porcelain"]), "MM b.txt\n?? untracked.txt");
    assert_eq!(git(dir, &["show", ":b.txt"]), "BEE\nbeta");
}

#[test]
fn into_the_first_and_the_last() {
    let (_folder, repo) = world();
    let dir = repo.path();
    for (file, at) in [("first.txt", "HEAD~3"), ("last.txt", "HEAD")] {
        write(dir, file, "more\n");
        git(dir, &["add", file]);
        repo.add_to_commit(at).expect("added");
        assert_eq!(subjects(&repo), "Fourth Third Second First");
        assert_eq!(git(dir, &["show", &format!("{at}:{file}")]), "more");
        assert_eq!(git(dir, &["status", "--porcelain"]), "");
    }
}

/// The third commit changes the same line that the staged changes put into the first.
fn stopped() -> (TempDir, Repo, String) {
    let (folder, repo) = world();
    let dir = repo.path();
    let before = git(dir, &["rev-parse", "HEAD"]);
    write(dir, "a.txt", "one\ntwo\nthree\nfour\nfive and a half\n");
    git(dir, &["add", "a.txt"]);
    write(dir, "c.txt", "not staged\n");
    let err = repo.add_to_commit("HEAD~3").expect_err("a conflict");
    assert!(matches!(err, GitError::Conflict(_)), "{err:?}");
    assert!(matches!(repo.operation().expect("known"), Some(Operation::Rebase { .. })));
    (folder, repo, before)
}

#[test]
fn a_conflict_aborted_brings_the_staged_changes_back() {
    let (_folder, repo, before) = stopped();
    let dir = repo.path();
    repo.abort_operation().expect("aborted");
    assert_eq!(git(dir, &["rev-parse", "HEAD"]), before);
    assert_eq!(git(dir, &["status", "--porcelain"]), "M  a.txt\n M c.txt");
    assert_eq!(git(dir, &["show", ":a.txt"]).lines().last(), Some("five and a half"));
    assert_eq!(read(dir, "c.txt"), "not staged\n");
}

#[test]
fn a_conflict_resolved_to_the_end_and_undone() {
    let (_folder, repo, before) = stopped();
    let dir = repo.path();
    let mut stops = 0;
    while repo.operation().expect("known").is_some() {
        stops += 1;
        assert!(stops < 5);
        for conflict in repo.conflicts().expect("known") {
            // Different each time, or git would leave out a commit without changes.
            let text = format!("one\ntwo\nthree\nfour\nresolved {stops}\n");
            repo.resolve(&conflict.path, text.as_bytes()).expect("resolved");
        }
        let _ = repo.continue_operation();
    }
    assert_eq!(subjects(&repo), "Fourth Third Second First");
    assert_eq!(read(dir, "c.txt"), "not staged\n");
    repo.undo_last().expect("undone");
    assert_eq!(git(dir, &["rev-parse", "HEAD"]), before);
    // Everything is as it was, though the resolved files were others.
    assert_eq!(git(dir, &["status", "--porcelain"]), "M  a.txt\n M c.txt");
    assert_eq!(read(dir, "a.txt").lines().last(), Some("five and a half"));
}

#[test]
fn what_was_not_staged_can_conflict_at_the_end() {
    let (_folder, repo) = world();
    let dir = repo.path();
    write(dir, "a.txt", "one\ntwo\nthree\nfour\nstaged\n");
    git(dir, &["add", "a.txt"]);
    write(dir, "a.txt", "one\ntwo\nthree\nfour\nnot staged\n");
    repo.add_to_commit("HEAD~3").expect_err("a conflict");
    while repo.operation().expect("known").is_some() {
        for conflict in repo.conflicts().expect("known") {
            repo.resolve(&conflict.path, b"one\ntwo\nthree\nfour\nresolved\n").expect("resolved");
        }
        if let Err(err) = repo.continue_operation().map_err(|_| repo.skip_operation()) {
            let _ = err;
        }
    }
    assert!(!repo.conflicts().expect("known").is_empty());
    assert!(refused(repo.undo_last()).contains("in progress"));
    assert_eq!(repo.stashes().expect("listed").len(), 1);
}

#[test]
fn an_ignored_file_that_was_a_commit_once_stays() {
    let (_folder, repo) = world();
    let dir = repo.path();
    write(dir, "secret.env", "old\n");
    commit(dir, "By mistake");
    git(dir, &["rm", "-q", "--cached", "secret.env"]);
    write(dir, ".gitignore", "secret.env\n");
    commit(dir, "Take it out");
    write(dir, "secret.env", "mine\n");
    write(dir, "b.txt", "BEE\n");
    git(dir, &["add", "b.txt"]);
    assert!(refused(repo.add_to_commit("HEAD~2")).contains("secret.env would be overwritten"));
    assert_eq!(read(dir, "secret.env"), "mine\n");
}

#[test]
fn what_it_refuses() {
    let (_folder, repo) = world();
    let dir = repo.path();
    let before = git(dir, &["rev-parse", "HEAD"]);
    assert!(refused(repo.add_to_commit("HEAD~1")).contains("Nothing is staged"));
    git(dir, &["branch", "side", "HEAD~1"]);
    git(dir, &["switch", "-q", "side"]);
    write(dir, "side.txt", "side\n");
    commit(dir, "Side");
    git(dir, &["switch", "-q", "main"]);
    write(dir, "b.txt", "BEE\nbeta\n");
    git(dir, &["add", "b.txt"]);
    assert!(refused(repo.add_to_commit("side")).contains("isn't on the branch"));
    git(dir, &["stash", "-q"]);
    git(dir, &["merge", "-q", "--no-edit", "side"]);
    git(dir, &["stash", "pop", "-q", "--index"]);
    assert!(refused(repo.add_to_commit(&format!("{before}~2"))).contains("merge"));
    assert_eq!(git(dir, &["status", "--porcelain"]), "M  b.txt");
}

#[cfg(unix)]
#[test]
fn a_hook_that_says_no_changes_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let (_folder, repo) = world();
    let dir = repo.path();
    let before = git(dir, &["rev-parse", "HEAD"]);
    let hook = dir.join(".git/hooks/pre-rebase");
    fs::create_dir_all(hook.parent().expect("a folder")).expect("made");
    fs::write(&hook, "#!/bin/sh\nexit 1\n").expect("write");
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).expect("made a program");
    write(dir, "b.txt", "BEE\nbeta\n");
    git(dir, &["add", "b.txt"]);
    repo.add_to_commit("HEAD~2").expect_err("refused");
    assert_eq!(git(dir, &["rev-parse", "HEAD"]), before);
    assert_eq!(git(dir, &["status", "--porcelain"]), "M  b.txt");
}

#[test]
fn the_right_commit_is_found() {
    let (_folder, repo) = world();
    let dir = repo.path();
    assert!(refused(repo.fixup_targets()).contains("Nothing is staged"));
    git(dir, &["update-ref", "refs/remotes/origin/main", "HEAD~2"]);
    write(dir, "b.txt", "bee\nbetter\n");
    write(dir, "a.txt", "one\ntwo\nthree\nfour\nSIX\n");
    write(dir, "new.txt", "new\n");
    git(dir, &["add", "-A"]);
    let found = repo.fixup_targets().expect("looked");
    let found: Vec<_> = found.iter().map(|t| (t.subject.as_str(), t.files.join(","), t.pushed.as_deref())).collect();
    assert_eq!(found, [("Third", "a.txt".into(), None), ("Second", "b.txt".into(), Some("origin/main"))]);
    // Added lines between two others belong to the newer neighbour.
    git(dir, &["reset", "-q", "--hard"]);
    write(dir, "a.txt", "one\ntwo\nthree\nfour\nfour and a half\nFIVE\n");
    git(dir, &["add", "-A"]);
    assert_eq!(repo.fixup_targets().expect("looked")[0].subject, "Third");
}
