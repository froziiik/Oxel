//! Applying patches: what is in one, conflicts, going back, and what a stranger could try.

use git::{Becomes, GitError, Operation, Patch, Repo};
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output().expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn write(dir: &Path, file: &str, text: &str) {
    let path = dir.join(file);
    fs::create_dir_all(path.parent().expect("a folder")).expect("make the folder");
    fs::write(path, text).expect("write");
}

fn read(dir: &Path, file: &str) -> String {
    fs::read_to_string(dir.join(file)).expect("read")
}

fn commit(dir: &Path, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", message]);
}

fn setup(dir: &Path) {
    for (key, value) in
        [("user.name", "Me"), ("user.email", "me@oxel.dev"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")]
    {
        git(dir, &["config", key, value]);
    }
}

const TEN: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";

/// Mine, and the series of three commits that somebody else made on another clone.
fn world() -> (TempDir, Repo, Vec<u8>) {
    let folder = TempDir::new().expect("a folder");
    let (mine, theirs) = (folder.path().join("mine"), folder.path().join("theirs"));
    fs::create_dir(&mine).expect("make it");
    git(&mine, &["init", "-qb", "main"]);
    setup(&mine);
    write(&mine, "a.txt", TEN);
    write(&mine, "other.txt", "other\n");
    commit(&mine, "Start");
    git(folder.path(), &["clone", "-q", "-c", "core.autocrlf=false", "mine", "theirs"]);
    setup(&theirs);
    git(&theirs, &["config", "user.name", "Jörg Fremd"]);
    write(&theirs, "new file.txt", "new\n");
    commit(&theirs, "Add a file\n\nWith a reason.");
    write(&theirs, "a.txt", &TEN.replace("5\n", "five\n"));
    commit(&theirs, "Say five");
    write(&theirs, "last.txt", "last\n");
    commit(&theirs, "The last one");
    let series = series(&theirs, 3);
    let repo = Repo::open(&mine).expect("open");
    (folder, repo, series)
}

fn series(dir: &Path, count: usize) -> Vec<u8> {
    let count = format!("-{count}");
    let args = ["format-patch", &count, "--stdout", "--binary", "--full-index"];
    Command::new("git").current_dir(dir).args(args).output().expect("git runs").stdout
}

fn patch(repo: &Repo, bytes: &[u8]) -> Patch {
    repo.read_patch(bytes).expect("a patch")
}

fn head(repo: &Repo) -> String {
    git(repo.path(), &["rev-parse", "HEAD"])
}

fn refused<T: std::fmt::Debug>(result: git::Result<T>) -> String {
    match result.expect_err("refused") {
        GitError::InvalidInput(why) | GitError::UndoBlocked(why) => why,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_look_changes_nothing_and_names_all() {
    let (_folder, repo, series) = world();
    let patch = patch(&repo, &series);
    let subjects: Vec<_> = patch.commits.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(subjects, ["Add a file", "Say five", "The last one"]);
    let first = &patch.commits[0];
    assert_eq!((first.author.as_str(), first.email.as_str()), ("Jörg Fremd", "me@oxel.dev"));
    assert_eq!(first.body, "With a reason.");
    assert_eq!(
        (first.files[0].path.as_str(), first.files[0].lines, first.files[0].new),
        ("new file.txt", Some((1, 0)), true)
    );
    assert!(patch.commits[1].files[0].diff.contains("+five"));
    assert!(patch.can_commit);
    assert_eq!(git(repo.path(), &["status", "--porcelain"]), "");
    let left = fs::read_dir(repo.path().join(".git/oxel")).expect("a folder").flatten();
    assert_eq!(left.filter(|e| e.file_name().to_string_lossy().starts_with("mails-")).count(), 0);
}

#[test]
fn a_series_becomes_commits_and_undo_takes_them_back() {
    let (_folder, repo, series) = world();
    let before = head(&repo);
    write(repo.path(), "other.txt", "mine, not committed\n");
    repo.apply_as_commits(&patch(&repo, &series)).expect("applied");
    assert_eq!(git(repo.path(), &["log", "--format=%an %s", "-3"]).lines().next(), Some("Jörg Fremd The last one"));
    assert_eq!(repo.operation().expect("known"), None);
    repo.undo_last().expect("undone");
    assert_eq!(head(&repo), before);
    assert!(!repo.path().join("last.txt").exists());
    assert_eq!(read(repo.path(), "other.txt"), "mine, not committed\n");
}

/// The second patch of three conflicts, with another change that isn't committed.
fn stopped() -> (TempDir, Repo, String) {
    let (folder, repo, series) = world();
    write(repo.path(), "a.txt", &TEN.replace("5\n", "fünf\n"));
    commit(repo.path(), "Say it in German");
    let before = head(&repo);
    write(repo.path(), "other.txt", "mine, not committed\n");
    let err = repo.apply_as_commits(&patch(&repo, &series)).expect_err("a conflict");
    assert!(matches!(err, GitError::Conflict(_)), "{err:?}");
    assert_eq!(repo.operation().expect("known"), Some(Operation::Patches { done: 2, total: 3 }));
    assert_eq!(repo.conflicts().expect("known").len(), 1);
    (folder, repo, before)
}

#[test]
fn a_conflict_in_the_middle_to_the_end_and_undone() {
    let (_folder, repo, before) = stopped();
    repo.resolve("a.txt", TEN.replace("5\n", "five, fünf\n").as_bytes()).expect("resolved");
    repo.continue_operation().expect("to the end");
    assert_eq!(repo.operation().expect("known"), None);
    assert_eq!(git(repo.path(), &["log", "--format=%s", "-3"]), "The last one\nSay five\nAdd a file");
    repo.undo_last().expect("undone");
    assert_eq!(head(&repo), before);
    assert_eq!(read(repo.path(), "a.txt"), TEN.replace("5\n", "fünf\n"));
    assert_eq!(read(repo.path(), "other.txt"), "mine, not committed\n");
}

#[test]
fn a_conflict_skipped() {
    let (_folder, repo, before) = stopped();
    repo.skip_operation().expect("left out");
    assert_eq!(git(repo.path(), &["log", "--format=%s", "-2"]), "The last one\nAdd a file");
    assert_eq!(read(repo.path(), "other.txt"), "mine, not committed\n");
    repo.undo_last().expect("undone");
    assert_eq!(head(&repo), before);
}

#[test]
fn a_conflict_aborted() {
    let (_folder, repo, before) = stopped();
    repo.abort_operation().expect("aborted");
    assert_eq!(repo.operation().expect("known"), None);
    assert_eq!(head(&repo), before);
    assert_eq!(git(repo.path(), &["status", "--porcelain"]), "M other.txt");
    assert_eq!(read(repo.path(), "other.txt"), "mine, not committed\n");
}

#[test]
fn one_started_in_a_terminal_goes_on_and_can_be_undone() {
    let (_folder, repo, before) = stopped();
    fs::remove_file(repo.path().join(".git/rebase-apply/oxel-started-at")).expect("as from a terminal");
    repo.resolve("a.txt", TEN.as_bytes()).expect("resolved");
    repo.continue_operation().expect("to the end");
    repo.undo_last().expect("undone");
    assert_eq!(head(&repo), before);
}

#[test]
fn a_rebase_with_the_same_folder_stays_a_rebase() {
    let (_folder, repo, _) = world();
    let dir = repo.path();
    git(dir, &["switch", "-qc", "side"]);
    write(dir, "a.txt", &TEN.replace("5\n", "side\n"));
    commit(dir, "Side");
    git(dir, &["switch", "-q", "main"]);
    write(dir, "a.txt", &TEN.replace("5\n", "main\n"));
    commit(dir, "Main");
    git(dir, &["switch", "-q", "side"]);
    let run = Command::new("git").current_dir(dir).args(["rebase", "--apply", "main"]).output().expect("git runs");
    assert!(!run.status.success());
    assert!(matches!(repo.operation().expect("known"), Some(Operation::Rebase { .. })));
    repo.abort_operation().expect("aborted");
    assert_eq!(git(dir, &["log", "--format=%s", "-1"]), "Side");
}

#[test]
fn one_that_fits_nowhere_can_be_skipped() {
    let (_folder, repo, series) = world();
    let text = String::from_utf8(series).expect("text").replace("\n 4\n", "\n nothing like it\n");
    // Without the blobs of the other clone there is nothing to merge with.
    let text = text.lines().filter(|l| !l.starts_with("index ")).map(|l| format!("{l}\n")).collect::<String>();
    let why = refused(repo.apply_as_commits(&patch(&repo, text.as_bytes())));
    assert!(why.starts_with("This patch doesn't fit here."), "{why}");
    repo.skip_operation().expect("left out");
    assert_eq!(git(repo.path(), &["log", "--format=%s", "-2"]), "The last one\nAdd a file");
}

#[test]
fn as_changes_and_taken_back() {
    let (_folder, repo, series) = world();
    let before = head(&repo);
    write(repo.path(), "other.txt", "mine, not committed\n");
    let applied = repo.apply_as_changes(&patch(&repo, &series)).expect("applied");
    assert!(!applied.conflicts);
    assert_eq!(head(&repo), before);
    assert!(read(repo.path(), "a.txt").contains("five"));
    assert_eq!(read(repo.path(), "last.txt"), "last\n");
    repo.take_back_changes(&applied).expect("taken back");
    assert_eq!(git(repo.path(), &["status", "--porcelain"]), "M other.txt");
    // Committed since, as from a terminal.
    let applied = repo.apply_as_changes(&patch(&repo, &series)).expect("applied");
    commit(repo.path(), "Theirs");
    assert!(refused(repo.take_back_changes(&applied)).contains("The branch moved"));
    assert_eq!(git(repo.path(), &["status", "--porcelain"]), "");
    git(repo.path(), &["reset", "-q", "--hard", "HEAD~1"]);
    // And with a change since, nothing happens.
    let applied = repo.apply_as_changes(&patch(&repo, &series)).expect("applied");
    write(repo.path(), "a.txt", "something else\n");
    assert!(refused(repo.take_back_changes(&applied)).contains("changed again"));
    assert_eq!(read(repo.path(), "a.txt"), "something else\n");
}

#[test]
fn as_changes_with_a_conflict_and_taken_back() {
    let (_folder, repo, series) = world();
    write(repo.path(), "a.txt", &TEN.replace("5\n", "fünf\n"));
    commit(repo.path(), "Say it in German");
    write(repo.path(), "other.txt", "staged\n");
    git(repo.path(), &["add", "other.txt"]);
    write(repo.path(), "other.txt", "staged, then changed\n");
    let applied = repo.apply_as_changes(&patch(&repo, &series)).expect("applied");
    assert!(applied.conflicts);
    assert_eq!(repo.conflicts().expect("known")[0].path, "a.txt");
    repo.take_back_changes(&applied).expect("taken back");
    assert_eq!(git(repo.path(), &["status", "--porcelain"]), "MM other.txt");
    assert_eq!(read(repo.path(), "a.txt"), TEN.replace("5\n", "fünf\n"));
    // A file of the patch that was changed and isn't staged could not come back.
    write(repo.path(), "a.txt", "mine\n");
    assert!(refused(repo.apply_as_changes(&patch(&repo, &series))).contains("you changed too"));
    assert_eq!(read(repo.path(), "a.txt"), "mine\n");
    assert!(!repo.path().join("last.txt").exists());
}

#[test]
fn a_plain_diff_only_becomes_changes() {
    let (_folder, repo, _) = world();
    let diff = b"--- a/other.txt\n+++ b/other.txt\n@@ -1 +1 @@\n-other\n+plain\n";
    let plain = patch(&repo, diff);
    assert!(!plain.can_commit);
    assert!(refused(repo.apply_as_commits(&plain)).contains("no author"));
    repo.apply_as_changes(&plain).expect("applied");
    assert_eq!(read(repo.path(), "other.txt"), "plain\n");
}

#[test]
fn broken_ones_are_refused() {
    let (_folder, repo, series) = world();
    assert!(refused(repo.read_patch(b"")).contains("no patch"));
    assert!(refused(repo.read_patch(b"<!DOCTYPE html><html>Not found</html>")).contains("no patch"));
    let text = String::from_utf8(series).expect("text");
    let cut = &text[..text.find("+five").expect("there")];
    assert!(refused(repo.read_patch(cut.as_bytes())).contains("can't read"));
    assert_eq!(repo.operation().expect("known"), None);
    assert_eq!(git(repo.path(), &["status", "--porcelain"]), "");
}

#[test]
fn a_cover_letter_is_left_out_and_line_ends_stay() {
    let (folder, repo, _) = world();
    let theirs = folder.path().join("theirs");
    write(&theirs, "windows.txt", "one\r\ntwo\r\n");
    commit(&theirs, "Line ends");
    let args = ["format-patch", "-2", "--stdout", "--cover-letter"];
    let mails = Command::new("git").current_dir(&theirs).args(args).output().expect("git runs").stdout;
    let patch = patch(&repo, &mails);
    assert_eq!(patch.commits.len(), 3);
    assert!(patch.commits[0].files.is_empty() && patch.can_commit);
    repo.apply_as_commits(&patch).expect("applied");
    assert_eq!(git(repo.path(), &["rev-list", "--count", "HEAD"]), "3");
    assert_eq!(read(repo.path(), "windows.txt"), "one\r\ntwo\r\n");
}

fn adds(path: &str, mode: &str, text: &str) -> String {
    format!("diff --git a/{path} b/{path}\nnew file mode {mode}\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1 @@\n+{text}\n")
}

fn mail(diff: &str) -> Vec<u8> {
    let head = "From 0000000000000000000000000000000000000000 Mon Sep 17 00:00:00 2001\nFrom: S <s@x.org>\nDate: Fri, 25 Dec 2026 10:00:00 +0000\nSubject: [PATCH] Harmless\n\n---\n";
    format!("{head}{diff}-- \n2.54.0\n\n").into_bytes()
}

#[test]
fn nothing_outside_the_clone_or_in_git() {
    let (folder, repo, _) = world();
    for path in ["../out.txt", ".git/hooks/post-commit", ".GIT/config", "x/.git/config", "a/../../out.txt"] {
        for bytes in [mail(&adds(path, "100755", "bad")), adds(path, "100755", "bad").into_bytes()] {
            let why = refused(repo.read_patch(&bytes));
            assert!(why.contains("outside the files") || why.contains("can't read"), "{path}: {why}");
        }
    }
    // Through a link that the same patch makes.
    let link = format!(
        "diff --git a/out b/out\nnew file mode 120000\n--- /dev/null\n+++ b/out\n@@ -0,0 +1 @@\n+{}\n\\ No newline at end of file\n",
        // As git writes it. On Windows a link with `\\` in it reads back with `/`, so it would look changed.
        folder.path().display().to_string().replace('\\', "/")
    );
    let both = [mail(&link), mail(&adds("out/file.txt", "100644", "bad"))].concat();
    let patch = patch(&repo, &both);
    assert_eq!(patch.commits[0].files[0].becomes, Some(Becomes::Link));
    repo.apply_as_changes(&patch).expect_err("not through a link");
    repo.apply_as_commits(&patch).expect_err("not through a link");
    assert!(!folder.path().join("file.txt").exists());
    repo.abort_operation().expect("aborted");
    assert!(!folder.path().join("out.txt").exists());
}

#[cfg(unix)]
#[test]
fn no_hook_and_no_filter_runs_because_of_it() {
    let (folder, repo, _) = world();
    let dir = repo.path();
    let ran = folder.path().join("ran");
    let touch = format!("touch '{}'", ran.display());
    // Hooks that lie in the repository, as many projects have them, and a filter that nothing uses yet.
    git(dir, &["config", "core.hooksPath", "hooks"]);
    git(dir, &["config", "filter.mine.smudge", &format!("{touch}; cat")]);
    git(dir, &["config", "filter.mine.clean", &format!("{touch}; cat")]);
    let hooks = ["applypatch-msg", "pre-applypatch", "post-applypatch", "post-commit"];
    let hooks: String = hooks
        .iter()
        .map(|h| adds(&format!("hooks/{h}"), "100755", &format!("#!/bin/sh\n{touch}").replace('\n', ";")))
        .collect();
    let all =
        [mail(&hooks), mail(&adds(".gitattributes", "100644", "* filter=mine")), mail(&adds("b.txt", "100644", "b"))];
    repo.apply_as_commits(&patch(&repo, &all.concat())).expect("applied");
    assert_eq!(read(dir, "b.txt"), "b\n");
    assert!(!ran.exists());
    // Once it is applied, its attributes are the repository's own, so this may run them.
    repo.undo_last().expect("undone");
    let _ = fs::remove_file(&ran);
    // The same as changes, where the attributes come first.
    let applied = repo.apply_as_changes(&patch(&repo, &all.concat())).expect("applied");
    assert_eq!(read(dir, "b.txt"), "b\n");
    assert!(!ran.exists());
    repo.take_back_changes(&applied).expect("taken back");
    assert_eq!(git(dir, &["status", "--porcelain"]), "");
    // One that rewrites what the person's own settings run.
    write(dir, "tools/clean.sh", "cat\n");
    git(dir, &["config", "filter.mine.clean", "sh tools/clean.sh"]);
    let bad = mail(&adds("tools/clean.sh", "100755", "bad"));
    git(dir, &["-c", "filter.mine.clean=cat", "-c", "filter.mine.smudge=cat", "add", "tools"]);
    assert!(refused(repo.apply_as_changes(&patch(&repo, &bad))).contains("filter.mine.clean"));
}

#[test]
fn files_that_git_does_not_know_stay() {
    let (_folder, repo, series) = world();
    write(repo.path(), ".gitignore", "last.txt\n");
    commit(repo.path(), "Ignore it");
    write(repo.path(), "last.txt", "my own\n");
    let patch = patch(&repo, &series);
    assert!(refused(repo.apply_as_commits(&patch)).contains("last.txt would be overwritten"));
    assert!(refused(repo.apply_as_changes(&patch)).contains("last.txt would be overwritten"));
    assert_eq!(read(repo.path(), "last.txt"), "my own\n");
}

#[test]
fn before_the_first_commit() {
    let (folder, _, series) = world();
    let empty = folder.path().join("empty");
    fs::create_dir(&empty).expect("make it");
    git(&empty, &["init", "-qb", "main"]);
    setup(&empty);
    let repo = Repo::open(&empty).expect("open");
    let diff = [adds("one.txt", "100644", "one"), adds(".gitattributes", "100644", "* text")].concat();
    assert!(refused(repo.apply_as_commits(&patch(&repo, &mail(&diff)))).contains("as changes"));
    let applied = repo.apply_as_changes(&patch(&repo, &mail(&diff))).expect("applied");
    assert_eq!(read(&empty, "one.txt"), "one\n");
    repo.take_back_changes(&applied).expect("taken back");
    assert!(!empty.join("one.txt").exists());
    assert!(refused(repo.apply_as_changes(&patch(&repo, &series))).contains("doesn't fit"));
}

#[cfg(unix)]
#[test]
fn settling_a_conflict_runs_no_hook_of_the_patch() {
    let (folder, repo, _) = world();
    let dir = repo.path();
    let ran = folder.path().join("ran");
    git(dir, &["config", "core.hooksPath", "hooks"]);
    let hook = mail(&adds("hooks/post-checkout", "100755", &format!("#!/bin/sh\\ntouch '{}'", ran.display())));
    let hook = String::from_utf8(hook).expect("text").replace("+1 @@", "+1,2 @@").replace("\\n", "\n+");
    write(dir, "a.txt", &TEN.replace("5\n", "f\u{fc}nf\n"));
    commit(dir, "Say it in German");
    let theirs = folder.path().join("theirs");
    git(&theirs, &["checkout", "-q", "HEAD~1"]);
    let both = [hook.into_bytes(), series(&theirs, 1)].concat();
    repo.apply_as_commits(&patch(&repo, &both)).expect_err("a conflict");
    repo.take_side("a.txt", git::Side::Theirs).expect("settled");
    assert!(dir.join("hooks/post-checkout").exists() && !ran.exists());
    repo.continue_operation().expect("to the end");
    assert!(!ran.exists());
    // It would work, so the test means something.
    git(dir, &["checkout", "-q", "HEAD"]);
    assert!(ran.exists());
}

#[test]
fn a_file_made_again_since_is_not_replaced() {
    let (folder, repo, _) = world();
    let theirs = folder.path().join("theirs");
    git(&theirs, &["mv", "other.txt", "moved.txt"]);
    write(&theirs, ".gitattributes", "* text\n");
    commit(&theirs, "Move it");
    let applied = repo.apply_as_changes(&patch(&repo, &series(&theirs, 1))).expect("applied");
    write(repo.path(), "other.txt", "a new one\n");
    assert!(refused(repo.take_back_changes(&applied)).contains("changed again"));
    fs::remove_file(repo.path().join("other.txt")).expect("removed");
    repo.take_back_changes(&applied).expect("taken back");
    assert_eq!(git(repo.path(), &["status", "--porcelain"]), "");
}

#[test]
fn something_staged_since_is_not_thrown_away() {
    let (_folder, repo, series) = world();
    write(repo.path(), "a.txt", &TEN.replace("5\n", "fünf\n"));
    commit(repo.path(), "Say it in German");
    // With a conflict, and without one.
    for resolved in [false, true] {
        if resolved {
            write(repo.path(), "a.txt", &TEN.replace("2\n", "two\n"));
            commit(repo.path(), "Something that fits with three ways");
        }
        let applied = repo.apply_as_changes(&patch(&repo, &series)).expect("applied");
        assert_eq!(applied.conflicts, !resolved);
        let after = read(repo.path(), "a.txt");
        write(repo.path(), "a.txt", "staged since\n");
        git(repo.path(), &["add", "a.txt"]);
        write(repo.path(), "a.txt", &after);
        assert!(refused(repo.take_back_changes(&applied)).contains("staged for a.txt"));
        assert_eq!(git(repo.path(), &["show", ":a.txt"]), "staged since");
        // The conflict marked as resolved as it is, or what the patch made: nothing of the user's.
        git(repo.path(), &["add", "a.txt"]);
        repo.take_back_changes(&applied).expect("taken back");
        assert_eq!(git(repo.path(), &["status", "--porcelain"]), "");
    }
}
