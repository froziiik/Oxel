//! Files that git ignores can come while a rebase, a merge, a pick or a bisect waits. No step may replace them, and an
//! abort may not lose commits that came meanwhile.

use git::{GitError, Operation, Repo, Verdict};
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

fn commit(dir: &Path, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", message]);
}

fn empty() -> (TempDir, Repo) {
    let folder = TempDir::new().expect("a folder");
    let dir = folder.path();
    git(dir, &["init", "-qb", "main"]);
    for (key, value) in
        [("user.name", "Me"), ("user.email", "me@oxel.dev"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")]
    {
        git(dir, &["config", key, value]);
    }
    write(dir, ".git/info/exclude", "secret\n");
    write(dir, "a", "start\n");
    commit(dir, "Start");
    let repo = Repo::open(dir).expect("open");
    (folder, repo)
}

/// `main` has a file `secret`, `other` took it out. Both change `a`, so one onto the other conflicts.
fn apart() -> (TempDir, Repo) {
    let (folder, repo) = empty();
    let dir = repo.path();
    write(dir, "secret", "a commit's\n");
    git(dir, &["add", "-f", "secret"]);
    commit(dir, "Has it");
    git(dir, &["switch", "-qc", "other"]);
    git(dir, &["rm", "-q", "secret"]);
    write(dir, "a", "other\n");
    commit(dir, "Takes it out");
    git(dir, &["switch", "-q", "main"]);
    write(dir, "a", "main\n");
    commit(dir, "Main");
    (folder, repo)
}

#[track_caller]
fn refused<T: std::fmt::Debug>(repo: &Repo, result: git::Result<T>) {
    match result.expect_err("refused") {
        GitError::InvalidInput(why) => assert!(why.contains("secret") && why.contains("overwritten"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(fs::read_to_string(repo.path().join("secret")).expect("there"), "mine\n");
}

#[test]
fn aborting() {
    type Start = fn(&Repo) -> git::Result<()>;
    let ways: [(&str, Start); 3] = [
        ("rebase", |repo| repo.rebase("other")),
        ("merge", |repo| repo.merge("other", false)),
        ("cherry-pick", |repo| repo.cherry_pick(&["other"])),
    ];
    for (what, start) in ways {
        let (_folder, repo) = apart();
        let dir = repo.path();
        let before = git(dir, &["rev-parse", "main"]);
        start(&repo).expect_err("a conflict");
        let operation = repo.operation().expect("known").expect(what);
        assert!(!dir.join("secret").exists(), "{what}");
        write(dir, "secret", "mine\n");
        refused(&repo, repo.abort_operation());
        // Skipping a pick puts the file back too, before it goes on.
        if operation == Operation::CherryPick {
            refused(&repo, repo.skip_operation());
        }
        assert_eq!(repo.operation().expect("known"), Some(operation), "{what}");
        fs::rename(dir.join("secret"), dir.join(".git/aside")).expect("moved");
        repo.abort_operation().expect(what);
        assert_eq!(repo.operation().expect("known"), None, "{what}");
        assert_eq!(git(dir, &["rev-parse", "HEAD", "main"]), format!("{before}\n{before}"), "{what}");
        assert_eq!(git(dir, &["status", "--porcelain"]), "", "{what}");
    }
}

/// `main` has two commits more: one that conflicts with `other`, and one that adds `secret`.
fn stopped_before_it_comes(rebase: impl FnOnce(&Repo) -> git::Result<()>) -> (TempDir, Repo) {
    let (folder, repo) = empty();
    let dir = repo.path();
    git(dir, &["switch", "-qc", "other"]);
    write(dir, "a", "other\n");
    commit(dir, "Other");
    git(dir, &["switch", "-q", "main"]);
    write(dir, "a", "main\n");
    commit(dir, "Main");
    write(dir, "secret", "a commit's\n");
    git(dir, &["add", "-f", "secret"]);
    commit(dir, "Has it");
    rebase(&repo).expect_err("a conflict");
    write(dir, "secret", "mine\n");
    (folder, repo)
}

#[test]
fn going_on_and_skipping() {
    let rebase = |repo: &Repo| repo.rebase("other");
    let older = |repo: &Repo| {
        git(repo.path(), &["config", "rebase.backend", "apply"]);
        repo.rebase("other")
    };
    let picks = |repo: &Repo| {
        git(repo.path(), &["switch", "-q", "other"]);
        repo.cherry_pick(&["main~1", "main"])
    };
    for (n, (_folder, repo)) in
        [stopped_before_it_comes(rebase), stopped_before_it_comes(older), stopped_before_it_comes(picks)]
            .into_iter()
            .enumerate()
    {
        let dir = repo.path();
        let under_way = repo.operation().expect("known");
        refused(&repo, repo.skip_operation());
        write(dir, "a", "both\n");
        git(dir, &["add", "a"]);
        refused(&repo, repo.continue_operation());
        assert_eq!(repo.operation().expect("known"), under_way, "{n}");
        fs::remove_file(dir.join("secret")).expect("moved");
        repo.continue_operation().expect("goes on");
        assert_eq!(repo.operation().expect("known"), None, "{n}");
        assert_eq!(fs::read_to_string(dir.join("secret")).expect("there"), "a commit's\n", "{n}");
    }
}

#[test]
fn a_file_that_no_step_touches_is_none_of_our_business() {
    let (_folder, repo) = apart();
    let dir = repo.path();
    git(dir, &["switch", "-q", "other"]);
    write(dir, "secret", "mine\n");
    git(dir, &["config", "rebase.autostash", "true"]);
    git(dir, &["branch", "third", "other"]);
    write(dir, "a", "third\n");
    commit(dir, "Third");
    git(dir, &["switch", "-q", "third"]);
    write(dir, "a", "fourth\n");
    commit(dir, "Fourth");
    repo.rebase("other").expect_err("a conflict");
    write(dir, "a", "both\n");
    git(dir, &["add", "a"]);
    repo.continue_operation().expect("goes on");
    git(dir, &["reset", "-q", "--hard", "HEAD~1"]);
    write(dir, "a", "fourth\n");
    commit(dir, "Fourth again");
    git(dir, &["switch", "-qc", "fifth", "HEAD~1"]);
    write(dir, "a", "fifth\n");
    commit(dir, "Fifth");
    repo.rebase("third").expect_err("a conflict");
    repo.abort_operation().expect("aborted");
    assert_eq!(fs::read_to_string(dir.join("secret")).expect("there"), "mine\n");
}

#[test]
fn a_bisect_that_moves_on() {
    // The 4th and the 12th of 16 commits have the file. The first one to test is the 8th.
    let world = || {
        let (folder, repo) = empty();
        let dir = repo.path();
        for n in 2..=16 {
            write(dir, "n", &format!("{n}\n"));
            if n % 8 == 4 {
                write(dir, "secret", "a commit's\n");
                git(dir, &["add", "-f", "secret"]);
            } else if n % 8 == 5 {
                git(dir, &["rm", "-q", "secret"]);
            }
            commit(dir, &format!("{n}"));
        }
        repo.bisect_start("main", "main~15").expect("started");
        (folder, repo)
    };
    let look = |repo: &Repo| {
        let dir = repo.path();
        let refs = git(dir, &["for-each-ref", "refs/bisect"]);
        let expected = git(dir, &["rev-parse", "BISECT_EXPECTED_REV"]);
        (repo.bisect(None).expect("known").expect("under way"), refs, expected)
    };
    let mut hits = 0;
    for first in [Verdict::Good, Verdict::Bad, Verdict::Skip] {
        let (_folder, repo) = world();
        let dir = repo.path();
        let mut verdict = first;
        for _ in 0..8 {
            let before = look(&repo);
            if before.0.is_over() {
                break;
            }
            let tracked = !git(dir, &["ls-files", "secret"]).is_empty();
            if !tracked {
                write(dir, "secret", "mine\n");
            }
            if let Err(err) = repo.bisect_mark(verdict, &before.0.at.0) {
                refused::<()>(&repo, Err(err));
                assert_eq!(look(&repo), before, "as if nothing was answered");
                hits += 1;
                fs::remove_file(dir.join("secret")).expect("moved");
                repo.bisect_mark(verdict, &before.0.at.0).expect("the same answer again");
            } else if !tracked {
                assert_eq!(fs::read_to_string(dir.join("secret")).expect("there"), "mine\n");
                fs::remove_file(dir.join("secret")).expect("moved");
            }
            let refs = git(dir, &["for-each-ref"]);
            assert!(!refs.contains("BISECT_HEAD") && !dir.join(".git/BISECT_HEAD").exists());
            // Git's own choice, and it is checked out.
            if !look(&repo).0.is_over() {
                assert_eq!(git(dir, &["rev-parse", "HEAD"]), look(&repo).2);
            }
            verdict = if verdict == Verdict::Good { Verdict::Bad } else { Verdict::Good };
        }
        repo.bisect_end().expect("ended");
    }
    assert!(hits >= 2, "{hits}");
}

#[test]
fn an_abort_keeps_commits_that_came_meanwhile() {
    let (_folder, repo) = apart();
    let dir = repo.path();
    repo.rebase("other").expect_err("a conflict");
    let new = git(dir, &["commit-tree", "main^{tree}", "-p", "main", "-m", "From elsewhere"]);
    git(dir, &["update-ref", "refs/heads/main", &new]);
    let said = repo.abort_operation().expect_err("refused").to_string();
    assert!(said.contains("main") && said.contains("“From elsewhere”") && said.contains(&new[..7]), "{said}");
    assert_eq!(git(dir, &["rev-parse", "main"]), new);
    assert!(matches!(repo.operation().expect("known"), Some(Operation::Rebase { .. })));
    // Something else leads to it now.
    git(dir, &["branch", "kept", &new]);
    repo.abort_operation().expect("aborted");
    assert_eq!(git(dir, &["log", "-1", "--format=%s"]), "Main");
}

#[test]
fn a_folder_where_a_conflicted_file_was() {
    for skip in [false, true] {
        let (_folder, repo) = apart();
        let dir = repo.path();
        repo.cherry_pick(&["other"]).expect_err("a conflict");
        fs::remove_file(dir.join("a")).expect("removed");
        fs::create_dir(dir.join("a")).expect("made");
        write(dir, "a/secret", "mine\n");
        let done = if skip { repo.skip_operation() } else { repo.abort_operation() };
        assert!(done.expect_err("refused").to_string().contains("a/secret would be overwritten"));
        assert_eq!(fs::read_to_string(dir.join("a/secret")).expect("there"), "mine\n");
    }
}

#[test]
fn a_file_that_the_new_base_took_out_and_a_later_commit_changes() {
    for how in ["--apply", "--rebase-merges"] {
        let (_folder, repo) = apart();
        let dir = repo.path();
        write(dir, "secret", "changed\n");
        git(dir, &["add", "-f", "secret"]);
        commit(dir, "Changes it");
        let out = Command::new("git").current_dir(dir).args(["rebase", how, "other"]).output().expect("git runs");
        assert!(!out.status.success());
        write(dir, "secret", "mine\n");
        write(dir, "a", "both\n");
        git(dir, &["add", "a"]);
        refused(&repo, repo.continue_operation());
    }
}

#[test]
fn patches_given_up_without_a_branch() {
    let (_folder, repo) = apart();
    let dir = repo.path();
    // The first takes the file out, the second conflicts.
    git(dir, &["switch", "-q", "--detach", "main"]);
    git(dir, &["rm", "-q", "secret"]);
    commit(dir, "Out");
    write(dir, "a", "third\n");
    commit(dir, "Third");
    git(dir, &["format-patch", "-q", "-2", "-o", ".git/mails"]);
    git(dir, &["switch", "-q", "--detach", "main~1"]);
    let mails = ["am", ".git/mails/0001-Out.patch", ".git/mails/0002-Third.patch"];
    let out = Command::new("git").current_dir(dir).args(mails).output().expect("git runs");
    assert!(!out.status.success());
    assert!(!dir.join("secret").exists());
    write(dir, "secret", "mine\n");
    refused(&repo, repo.abort_operation());
}

#[test]
fn what_the_stopped_pick_brought_can_be_left_out() {
    let (_folder, repo) = empty();
    let dir = repo.path();
    git(dir, &["switch", "-qc", "other"]);
    write(dir, "a", "other\n");
    write(dir, "new", "new\n");
    commit(dir, "One");
    write(dir, "b", "b\n");
    commit(dir, "Two");
    git(dir, &["switch", "-q", "main"]);
    write(dir, "a", "main\n");
    commit(dir, "Main");
    repo.cherry_pick(&["other~1", "other"]).expect_err("a conflict");
    git(dir, &["rm", "-q", "--cached", "new"]);
    write(dir, "a", "both\n");
    git(dir, &["add", "a"]);
    repo.continue_operation().expect("goes on");
    assert_eq!(git(dir, &["log", "-2", "--format=%s"]), "Two\nOne");
    assert_eq!(git(dir, &["status", "--porcelain"]), "?? new");
}

#[test]
fn skipping_keeps_a_snapshot_of_what_was_resolved() {
    let (_folder, repo) = apart();
    let dir = repo.path();
    repo.cherry_pick(&["other"]).expect_err("a conflict");
    write(dir, "a", "half resolved\n");
    repo.skip_operation().expect("skipped");
    let kept = &repo.snapshots().expect("known")[0].oid;
    assert_eq!(git(dir, &["show", &format!("{kept}:a")]), "half resolved");
}

/// `b` is staged and then changed again, while a rebase stops at a conflict in `a`.
fn staged_and_changed_again() -> (TempDir, Repo) {
    let (folder, repo) = apart();
    let dir = repo.path();
    write(dir, "b", "first\n");
    git(dir, &["add", "b"]);
    commit(dir, "With b");
    let out = Command::new("git").current_dir(dir).args(["rebase", "other"]).output().expect("git runs");
    assert!(!out.status.success());
    write(dir, "b", "staged\n");
    git(dir, &["add", "b"]);
    write(dir, "b", "on disk\n");
    write(dir, "a", "half resolved\n");
    (folder, repo)
}

#[test]
fn giving_up_keeps_what_was_staged_and_changed_again() {
    for skip in [false, true] {
        let (_folder, repo) = staged_and_changed_again();
        let dir = repo.path();
        let done = if skip { repo.skip_operation() } else { repo.abort_operation() };
        done.expect("given up");
        let kept = repo.snapshots().expect("known").remove(0);
        assert!(kept.staged);
        let show = |what: &str| git(dir, &["show", what]);
        assert_eq!(show(&format!("{}:b", kept.oid)), "on disk");
        assert_eq!(show(&format!("{}:a", kept.oid)), "half resolved");
        // The page still shows what is on disk against the commit.
        let mut shown: Vec<String> =
            repo.diff_snapshot(&kept.oid).expect("a diff").into_iter().map(|(file, _)| file.path).collect();
        shown.sort();
        assert_eq!(shown, ["a", "b"]);

        repo.restore_snapshot(&kept.id).expect("restored");
        assert_eq!(fs::read_to_string(dir.join("b")).expect("there"), "on disk\n");
        assert_eq!(git(dir, &["diff", "--cached", "--name-only"]), "");
        repo.restore_staged(&kept.id).expect("staged");
        assert_eq!(git(dir, &["diff", "--cached", "--name-only"]), "b");
        assert_eq!(show(":b"), "staged");
        assert_eq!(fs::read_to_string(dir.join("b")).expect("there"), "on disk\n");
        // What was staged before that is in a snapshot too.
        write(dir, "b", "third\n");
        git(dir, &["add", "b"]);
        write(dir, "b", "fourth\n");
        repo.restore_staged(&kept.id).expect("staged");
        assert_eq!(show(&format!("{}^2:b", repo.snapshots().expect("known")[0].oid)), "third");
    }
}

#[test]
fn a_snapshot_without_a_staged_version_is_as_before() {
    let (_folder, repo) = apart();
    let dir = repo.path();
    repo.cherry_pick(&["other"]).expect_err("a conflict");
    write(dir, "new", "new\n");
    git(dir, &["add", "new"]);
    repo.abort_operation().expect("aborted");
    let kept = repo.snapshots().expect("known").remove(0);
    assert!(!kept.staged);
    assert_eq!(git(dir, &["log", "-1", "--format=%P", &kept.oid]).split(' ').count(), 1);
    assert!(repo.restore_staged(&kept.id).is_err());
    assert!(!repo.diff_snapshot(&kept.oid).expect("a diff").is_empty());
}
