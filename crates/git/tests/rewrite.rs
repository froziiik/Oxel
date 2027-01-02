//! Rewriting earlier commits: messages, authors, squashing, dropping, splitting, and moving files.

use git::{Change, GitError, Operation, RebaseAction, Repo, Rewriting, valid_date};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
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

fn look(repo: &Repo, oids: &[&str]) -> Rewriting {
    let oids: Vec<String> = oids.iter().map(|s| (*s).to_owned()).collect();
    repo.look_at_rewriting(&oids).expect("looked")
}

fn files_in(dir: &Path, rev: &str) -> Vec<String> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["diff-tree", "-r", "-z", "--name-only", "--no-commit-id", "--root", rev])
        .output()
        .expect("git runs");
    assert!(out.status.success(), "diff-tree {rev}: {}", String::from_utf8_lossy(&out.stderr));
    let mut files: Vec<String> = out
        .stdout
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    files.sort();
    files
}

fn tree(dir: &Path, rev: &str) -> String {
    git(dir, &["rev-parse", &format!("{rev}^{{tree}}")])
}

#[cfg(unix)]
fn write_hook(dir: &Path, name: &str, body: &str) {
    let hook = dir.join(".git/hooks").join(name);
    fs::create_dir_all(hook.parent().expect("hooks dir")).expect("mkdir");
    fs::write(&hook, body).expect("write hook");
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).expect("chmod");
}

#[test]
fn message_in_the_middle_with_branches_and_undone() {
    let (_folder, repo) = world();
    let dir = repo.path();
    let oid = |rev: &str| git(dir, &["rev-parse", rev]);
    let authors = || git(dir, &["log", "--date=iso", "--format=%an%x00%ae%x00%ad"]);

    let before_head = oid("HEAD");
    let before_tree = tree(dir, "HEAD");
    let before_authors = authors();

    git(dir, &["branch", "at-second", "HEAD~2"]);
    git(dir, &["branch", "at-third", "HEAD~1"]);
    git(dir, &["switch", "-q", "-c", "diverged", "HEAD~2"]);
    write(dir, "div.txt", "side\n");
    commit(dir, "Diverged");
    git(dir, &["switch", "-q", "main"]);

    let (old_second, old_third, old_diverged) = (oid("at-second"), oid("at-third"), oid("diverged"));

    write(dir, "staged.txt", "staged only\n");
    git(dir, &["add", "staged.txt"]);
    write(dir, "b.txt", "BEE\nbeta\n");
    git(dir, &["add", "b.txt"]);
    write(dir, "b.txt", "BEE\nbeta\nunstaged edit\n");
    write(dir, "c.txt", "unstaged only\n");
    write(dir, "untracked.txt", "mine\n");
    let status_before = git(dir, &["status", "--porcelain"]);
    assert_eq!(status_before, "MM b.txt\n M c.txt\nA  staged.txt\n?? untracked.txt");

    let seen = look(&repo, &["HEAD~2"]);
    assert_eq!(seen.count, 3);
    assert!(seen.along.contains(&"at-second".to_owned()));
    assert!(seen.along.contains(&"at-third".to_owned()));
    assert_eq!(seen.staying, vec!["diverged"]);

    let tricky = "Say \"hi\" & 'bye' $(touch hacked) `touch hacked2`\n\n# kept comment\nTrailing body.";
    repo.rewrite(&seen, &Change::Message(tricky.into())).expect("rewritten");

    assert!(!dir.join("hacked").exists());
    assert!(!dir.join("hacked2").exists());
    assert_eq!(git(dir, &["log", "-1", "--format=%B", "HEAD~2"]), tricky);
    assert_eq!(git(dir, &["log", "-1", "--format=%s", "HEAD"]), "Fourth");
    assert_eq!(git(dir, &["log", "-1", "--format=%s", "HEAD~1"]), "Third");
    assert_eq!(git(dir, &["log", "-1", "--format=%s", "HEAD~3"]), "First");
    assert_eq!(tree(dir, "HEAD"), before_tree);
    assert_eq!(authors(), before_authors);

    assert_eq!(oid("at-second"), oid("HEAD~2"));
    assert_eq!(oid("at-third"), oid("HEAD~1"));
    assert_eq!(oid("diverged"), old_diverged);

    assert_eq!(git(dir, &["status", "--porcelain"]), status_before);
    assert_eq!(git(dir, &["show", ":b.txt"]), "BEE\nbeta");
    assert_eq!(read(dir, "b.txt"), "BEE\nbeta\nunstaged edit\n");
    assert_eq!(read(dir, "staged.txt"), "staged only\n");
    assert_eq!(read(dir, "c.txt"), "unstaged only\n");
    assert_eq!(read(dir, "untracked.txt"), "mine\n");

    repo.undo_last().expect("undone");
    assert_eq!(oid("HEAD"), before_head);
    assert_eq!((oid("at-second"), oid("at-third"), oid("diverged")), (old_second, old_third, old_diverged));
    assert_eq!(git(dir, &["status", "--porcelain"]), status_before);
    assert_eq!(git(dir, &["show", ":b.txt"]), "BEE\nbeta");
    assert_eq!(read(dir, "b.txt"), "BEE\nbeta\nunstaged edit\n");
}

#[test]
fn message_of_the_first_and_the_last() {
    let (_folder, repo) = world();
    let dir = repo.path();
    let before_tree = tree(dir, "HEAD");

    let seen = look(&repo, &["HEAD~3"]);
    repo.rewrite(&seen, &Change::Message("Root renamed".into())).expect("root rewritten");
    assert_eq!(subjects(&repo), "Fourth Third Second Root renamed");
    assert_eq!(tree(dir, "HEAD"), before_tree);

    let seen = look(&repo, &["HEAD"]);
    repo.rewrite(&seen, &Change::Message("Tip renamed".into())).expect("tip rewritten");
    assert_eq!(subjects(&repo), "Tip renamed Third Second Root renamed");
    assert_eq!(tree(dir, "HEAD"), before_tree);
}

#[test]
fn author_and_date() {
    let (_folder, repo) = world();
    let dir = repo.path();
    let seen = look(&repo, &["HEAD~2"]);
    let date = "2020-02-03 04:05:06 +0530";
    repo.rewrite(
        &seen,
        &Change::Author { name: "O'Connor".into(), email: "oc@example.com".into(), date: Some(date.into()) },
    )
    .expect("author rewritten");
    assert_eq!(
        git(dir, &["log", "-1", "--date=iso", "--format=%an|%ae|%ad", "HEAD~2"]),
        format!("O'Connor|oc@example.com|{date}")
    );
    assert_eq!(git(dir, &["log", "-1", "--format=%B", "HEAD~2"]), "Second\n\nWith a body.");

    let seen = look(&repo, &["HEAD~2"]);
    repo.rewrite(&seen, &Change::Author { name: "Ada".into(), email: "ada@example.com".into(), date: None })
        .expect("author without date");
    assert_eq!(
        git(dir, &["log", "-1", "--date=iso", "--format=%an|%ae|%ad", "HEAD~2"]),
        format!("Ada|ada@example.com|{date}")
    );

    let seen = look(&repo, &["HEAD~1"]);
    for bad in [
        Change::Author { name: "Ann\nBob".into(), email: "a@b.c".into(), date: None },
        Change::Author { name: "Ann <x>".into(), email: "a@b.c".into(), date: None },
        Change::Author { name: "Ann".into(), email: "   ".into(), date: None },
        Change::Author { name: "Ann".into(), email: "a@b.c".into(), date: Some("yesterday".into()) },
        Change::Author { name: "Ann".into(), email: "a@b.c".into(), date: Some("2026-02-30 12:00:00 +0000".into()) },
    ] {
        assert!(!refused(repo.rewrite(&seen, &bad)).is_empty(), "{bad:?}");
    }
}

#[test]
fn valid_date_table() {
    let cases = [
        ("2020-02-03 04:05:06 +0530", true),
        ("2024-02-29 23:59:59 -0700", true),
        ("2000-02-29 00:00:00 +0000", true),
        ("1971-01-01 00:00:00 +1400", true),
        ("2099-12-31 23:59:59 -1459", true),
        ("2026-02-29 12:00:00 +0000", false),
        ("2026-02-30 12:00:00 +0000", false),
        ("2100-02-29 12:00:00 +0000", false),
        ("1970-12-31 23:59:59 +0000", false),
        ("2026-04-31 12:00:00 +0000", false),
        ("2026-13-01 12:00:00 +0000", false),
        ("2026-00-01 12:00:00 +0000", false),
        ("2026-01-00 12:00:00 +0000", false),
        ("2026-01-01 24:00:00 +0000", false),
        ("2026-01-01 12:60:00 +0000", false),
        ("2026-01-01 12:00:60 +0000", false),
        ("2026-01-01 12:00:00 +1500", false),
        ("2026-01-01 12:00:00 +0060", false),
        ("2026-01-01 12:00:00 0000", false),
        ("yesterday", false),
        ("", false),
    ];
    for (input, expected) in cases {
        assert_eq!(valid_date(input), expected, "{input}");
    }
}

#[test]
fn squash_adjacent_and_with_one_in_between() {
    let (_folder, repo) = world();
    let dir = repo.path();
    let before_head = git(dir, &["rev-parse", "HEAD"]);
    let before_tree = tree(dir, "HEAD");
    git(dir, &["branch", "melted", "HEAD~1"]);
    let old_melted = git(dir, &["rev-parse", "melted"]);

    let seen = look(&repo, &["HEAD~2", "HEAD~1"]);
    repo.rewrite(&seen, &Change::Squash("Two and three".into())).expect("squashed adjacent");
    assert_eq!(git(dir, &["rev-list", "--count", "HEAD"]), "3");
    assert_eq!(subjects(&repo), "Fourth Two and three First");
    assert_eq!(files_in(dir, "HEAD~1"), vec!["a.txt", "b.txt"]);
    assert_eq!(tree(dir, "HEAD"), before_tree);
    assert_eq!(git(dir, &["show", "melted:b.txt"]), "bee\nbeta");
    assert_eq!(git(dir, &["show", "melted:a.txt"]).lines().last(), Some("FIVE"));

    repo.undo_last().expect("undone adjacent");
    assert_eq!(git(dir, &["rev-parse", "HEAD"]), before_head);
    assert_eq!(git(dir, &["rev-parse", "melted"]), old_melted);
    assert_eq!(git(dir, &["rev-list", "--count", "HEAD"]), "4");

    git(dir, &["branch", "at-fourth", "HEAD"]);
    let seen = look(&repo, &["HEAD~2", "HEAD"]);
    repo.rewrite(&seen, &Change::Squash("Two and four".into())).expect("squashed non-adjacent");
    assert_eq!(git(dir, &["rev-list", "--count", "HEAD"]), "3");
    assert_eq!(subjects(&repo), "Third Two and four First");
    assert_eq!(files_in(dir, "HEAD~1"), vec!["b.txt", "c.txt"]);
    assert_eq!(tree(dir, "HEAD"), before_tree);
    assert_eq!(git(dir, &["show", "at-fourth:b.txt"]), "bee\nbeta");
    assert_eq!(git(dir, &["show", "at-fourth:c.txt"]), "sea");
    assert_eq!(git(dir, &["show", "at-fourth:a.txt"]).lines().last(), Some("FIVE"));

    repo.undo_last().expect("undone non-adjacent");
    assert_eq!(git(dir, &["rev-parse", "HEAD"]), before_head);
    assert_eq!(git(dir, &["rev-list", "--count", "HEAD"]), "4");
}

#[test]
fn drop_middle_last_and_root() {
    let (_folder, repo) = world();
    let dir = repo.path();
    let before_head = git(dir, &["rev-parse", "HEAD"]);
    let first_oid = git(dir, &["rev-parse", "HEAD~3"]);
    git(dir, &["branch", "on-dropped", "HEAD~2"]);

    let seen = look(&repo, &["HEAD~2"]);
    repo.rewrite(&seen, &Change::Drop).expect("dropped middle");
    assert_eq!(subjects(&repo), "Fourth Third First");
    assert!(!dir.join("b.txt").exists());
    assert_eq!(git(dir, &["rev-parse", "on-dropped"]), first_oid);

    repo.undo_last().expect("undone drop");
    assert_eq!(git(dir, &["rev-parse", "HEAD"]), before_head);
    assert_eq!(read(dir, "b.txt"), "bee\nbeta\n");

    let seen = look(&repo, &["HEAD"]);
    repo.rewrite(&seen, &Change::Drop).expect("dropped last");
    assert_eq!(subjects(&repo), "Third Second First");
    assert!(!dir.join("c.txt").exists());

    let root_folder = TempDir::new().expect("folder");
    let rdir = root_folder.path();
    git(rdir, &["init", "-qb", "main"]);
    for (k, v) in
        [("user.name", "Me"), ("user.email", "me@oxel.dev"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")]
    {
        git(rdir, &["config", k, v]);
    }
    write(rdir, "one.txt", "1\n");
    commit(rdir, "One");
    write(rdir, "two.txt", "2\n");
    commit(rdir, "Two");
    let root_repo = Repo::open(rdir).expect("open");

    let all = look(&root_repo, &["HEAD~1", "HEAD"]);
    assert!(refused(root_repo.rewrite(&all, &Change::Drop)).contains("no commit left"));

    let seen = look(&root_repo, &["HEAD~1"]);
    root_repo.rewrite(&seen, &Change::Drop).expect("dropped root");
    assert_eq!(subjects(&root_repo), "Two");
    assert!(!rdir.join("one.txt").exists());
    assert_eq!(read(rdir, "two.txt"), "2\n");

    root_repo.undo_last().expect("undone root drop");
    assert_eq!(subjects(&root_repo), "Two One");
    assert_eq!(read(rdir, "one.txt"), "1\n");
}

fn conflicting_drop() -> (TempDir, Repo, String, String) {
    let (folder, repo) = world();
    let dir = repo.path();
    write(dir, "a.txt", "one\ntwo\nthree\nfour\nSIX\n");
    commit(dir, "Fifth");
    let before = git(dir, &["rev-parse", "HEAD"]);
    git(dir, &["branch", "at-fourth", "HEAD~1"]);
    let old_fourth = git(dir, &["rev-parse", "at-fourth"]);
    write(dir, "c.txt", "staged change\n");
    git(dir, &["add", "c.txt"]);
    write(dir, "b.txt", "unstaged change\n");

    let seen = look(&repo, &["HEAD~2"]);
    let err = repo.rewrite(&seen, &Change::Drop).expect_err("conflict");
    assert!(matches!(err, GitError::Conflict(_)), "{err:?}");
    assert!(matches!(repo.operation().expect("op"), Some(Operation::Rebase { .. })));
    (folder, repo, before, old_fourth)
}

#[test]
fn drop_conflict_aborted() {
    let (_folder, repo, before, old_fourth) = conflicting_drop();
    let dir = repo.path();
    repo.abort_operation().expect("aborted");
    assert_eq!(git(dir, &["rev-parse", "HEAD"]), before);
    assert_eq!(git(dir, &["rev-parse", "at-fourth"]), old_fourth);
    assert_eq!(git(dir, &["status", "--porcelain"]), " M b.txt\nM  c.txt");
    assert_eq!(git(dir, &["show", ":c.txt"]), "staged change");
    assert_eq!(read(dir, "b.txt"), "unstaged change\n");
}

#[test]
fn drop_conflict_resolved_and_undone() {
    let (_folder, repo, before, _old_fourth) = conflicting_drop();
    let dir = repo.path();
    while repo.operation().expect("op").is_some() {
        for conflict in repo.conflicts().expect("conflicts") {
            repo.resolve(&conflict.path, b"one\ntwo\nthree\nfour\nresolved\n").expect("resolved");
        }
        let _ = repo.continue_operation();
    }
    assert_eq!(subjects(&repo), "Fifth Fourth Second First");
    assert_eq!(read(dir, "b.txt"), "unstaged change\n");

    repo.undo_last().expect("undone");
    assert_eq!(git(dir, &["rev-parse", "HEAD"]), before);
}

#[test]
fn split_commit_and_root_with_special_names() {
    let (_folder, repo) = world();
    let dir = repo.path();
    let date = "2021-06-07 08:09:10 +0200";
    write(dir, "my file.txt", "added\n");
    write(dir, "a.txt", "changed\n");
    git(dir, &["mv", "b.txt", "über.txt"]);
    git(dir, &["add", "-A"]);
    let status = Command::new("git")
        .current_dir(dir)
        .args(["commit", "-qm", "Big commit"])
        .env("GIT_AUTHOR_NAME", "Split Author")
        .env("GIT_AUTHOR_EMAIL", "split@example.com")
        .env("GIT_AUTHOR_DATE", date)
        .status()
        .expect("commit");
    assert!(status.success());
    let old_tree = tree(dir, "HEAD");

    let seen = look(&repo, &["HEAD"]);
    assert!(
        !refused(repo.rewrite(&seen, &Change::Split { files: vec![], first: "A".into(), second: "B".into() },))
            .is_empty()
    );
    let all_files: Vec<String> = seen.commits[0].files.iter().map(|f| f.path.clone()).collect();
    assert!(
        !refused(repo.rewrite(&seen, &Change::Split { files: all_files, first: "A".into(), second: "B".into() },))
            .is_empty()
    );

    repo.rewrite(
        &seen,
        &Change::Split {
            files: vec!["my file.txt".into(), "über.txt".into()],
            first: "Part one".into(),
            second: "Part two".into(),
        },
    )
    .expect("split");

    assert_eq!(git(dir, &["log", "-1", "--format=%s", "HEAD~1"]), "Part one");
    assert_eq!(git(dir, &["log", "-1", "--format=%s", "HEAD"]), "Part two");
    assert_eq!(files_in(dir, "HEAD~1"), vec!["b.txt", "my file.txt", "über.txt"]);
    assert_eq!(files_in(dir, "HEAD"), vec!["a.txt"]);
    assert_eq!(tree(dir, "HEAD"), old_tree);
    for rev in ["HEAD~1", "HEAD"] {
        assert_eq!(
            git(dir, &["log", "-1", "--date=iso", "--format=%an|%ae|%ad", rev]),
            format!("Split Author|split@example.com|{date}")
        );
    }

    let root_folder = TempDir::new().expect("folder");
    let rdir = root_folder.path();
    git(rdir, &["init", "-qb", "main"]);
    for (k, v) in
        [("user.name", "Me"), ("user.email", "me@oxel.dev"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")]
    {
        git(rdir, &["config", k, v]);
    }
    write(rdir, "first file.txt", "1\n");
    write(rdir, "über root.txt", "2\n");
    commit(rdir, "Root");
    let root_tree = tree(rdir, "HEAD");
    let root_repo = Repo::open(rdir).expect("open");

    let seen = look(&root_repo, &["HEAD"]);
    root_repo
        .rewrite(
            &seen,
            &Change::Split { files: vec!["first file.txt".into()], first: "Root A".into(), second: "Root B".into() },
        )
        .expect("split root");
    assert_eq!(subjects(&root_repo), "Root B Root A");
    assert_eq!(files_in(rdir, "HEAD~1"), vec!["first file.txt"]);
    assert_eq!(files_in(rdir, "HEAD"), vec!["über root.txt"]);
    assert_eq!(tree(rdir, "HEAD"), root_tree);
}

#[test]
fn move_files_later_and_earlier() {
    let folder = TempDir::new().expect("folder");
    let dir = folder.path();
    git(dir, &["init", "-qb", "main"]);
    for (k, v) in
        [("user.name", "Me"), ("user.email", "me@oxel.dev"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")]
    {
        git(dir, &["config", k, v]);
    }
    write(dir, "x.txt", "x\n");
    write(dir, "y.txt", "y\n");
    commit(dir, "First");
    write(dir, "mid.txt", "mid\n");
    commit(dir, "Middle");
    write(dir, "z.txt", "z\n");
    write(dir, "w.txt", "w\n");
    commit(dir, "Last");
    let repo = Repo::open(dir).expect("open");
    let before_head = git(dir, &["rev-parse", "HEAD"]);
    let before_tree = tree(dir, "HEAD");

    let seen = look(&repo, &["HEAD~2", "HEAD"]);
    let (older, newer) = (seen.commits[0].oid.clone(), seen.commits[1].oid.clone());
    assert!(
        !refused(repo.rewrite(
            &seen,
            &Change::MoveFiles { files: vec!["x.txt".into(), "y.txt".into()], from: older.clone(), to: newer.clone() },
        ))
        .is_empty()
    );

    repo.rewrite(&seen, &Change::MoveFiles { files: vec!["y.txt".into()], from: older, to: newer })
        .expect("moved to later");
    assert_eq!(subjects(&repo), "Last Middle First");
    assert_eq!(files_in(dir, "HEAD~2"), vec!["x.txt"]);
    assert_eq!(files_in(dir, "HEAD~1"), vec!["mid.txt"]);
    assert_eq!(files_in(dir, "HEAD"), vec!["w.txt", "y.txt", "z.txt"]);
    assert_eq!(tree(dir, "HEAD"), before_tree);

    repo.undo_last().expect("undone later");
    assert_eq!(git(dir, &["rev-parse", "HEAD"]), before_head);

    let seen = look(&repo, &["HEAD~2", "HEAD"]);
    let (older, newer) = (seen.commits[0].oid.clone(), seen.commits[1].oid.clone());
    repo.rewrite(&seen, &Change::MoveFiles { files: vec!["w.txt".into()], from: newer, to: older })
        .expect("moved to earlier");
    assert_eq!(subjects(&repo), "Last Middle First");
    assert_eq!(files_in(dir, "HEAD~2"), vec!["w.txt", "x.txt", "y.txt"]);
    assert_eq!(files_in(dir, "HEAD~1"), vec!["mid.txt"]);
    assert_eq!(files_in(dir, "HEAD"), vec!["z.txt"]);
    assert_eq!(tree(dir, "HEAD"), before_tree);

    repo.undo_last().expect("undone earlier");
    assert_eq!(git(dir, &["rev-parse", "HEAD"]), before_head);
}

#[test]
fn what_it_refuses() {
    let (_folder, repo) = world();
    let dir = repo.path();

    let seen = look(&repo, &["HEAD~1"]);
    assert_eq!(seen.pushed, None);
    git(dir, &["update-ref", "refs/remotes/origin/main", "HEAD~1"]);
    assert!(matches!(repo.rewrite(&seen, &Change::Message("Nope".into())), Err(GitError::Changed(_))));

    let seen = look(&repo, &["HEAD~1"]);
    assert_eq!(seen.pushed.as_deref(), Some("origin/main"));
    write(dir, "extra.txt", "moved\n");
    commit(dir, "Fifth");
    assert!(matches!(repo.rewrite(&seen, &Change::Message("Nope".into())), Err(GitError::Changed(_))));

    git(dir, &["branch", "side", "HEAD~2"]);
    git(dir, &["switch", "-q", "side"]);
    write(dir, "side.txt", "side\n");
    commit(dir, "Side");
    git(dir, &["switch", "-q", "main"]);
    assert!(refused(repo.look_at_rewriting(&["side".into()])).contains("isn't on the branch"));

    git(dir, &["checkout", "-q", "--detach", "HEAD"]);
    assert!(refused(repo.look_at_rewriting(&["HEAD".into()])).contains("branch"));
    git(dir, &["switch", "-q", "main"]);

    let shallow_dir = TempDir::new().expect("shallow folder");
    let url = format!("file:///{}", dir.to_string_lossy().trim_start_matches('/').replace('\\', "/"));
    git(shallow_dir.path(), &["clone", "-q", "--depth", "2", &url, "clone"]);
    let clone_path = shallow_dir.path().join("clone");
    let shallow_repo = Repo::open(&clone_path).expect("open shallow");
    let oldest = git(&clone_path, &["rev-list", "--max-parents=0", "HEAD"]);
    let why = refused(shallow_repo.look_at_rewriting(&[oldest]));
    assert!(why.contains("whole history"), "{why}");

    let before_merge = git(dir, &["rev-parse", "HEAD~2"]);
    git(dir, &["merge", "-q", "--no-edit", "side"]);
    assert!(refused(repo.look_at_rewriting(&[before_merge])).contains("merge"));
}

#[cfg(unix)]
#[test]
fn hooks_commit_msg_and_pre_commit() {
    let (_folder, repo) = world();
    let dir = repo.path();
    git(dir, &["branch", "at-second", "HEAD~2"]);
    let before_head = git(dir, &["rev-parse", "HEAD"]);
    let before_branch = git(dir, &["rev-parse", "at-second"]);
    write(dir, "c.txt", "staged\n");
    git(dir, &["add", "c.txt"]);

    write_hook(dir, "commit-msg", "#!/bin/sh\necho 'missing ticket number' >&2\nexit 1\n");
    let seen = look(&repo, &["HEAD~2"]);
    let err = repo.rewrite(&seen, &Change::Message("New msg".into())).expect_err("hook failed");
    let git::GitError::Program { what, said } = &err else { panic!("{err:?}") };
    assert_eq!((&what[..], &said[..]), ("Making the new commit", "missing ticket number\n\nNothing was changed."));
    assert_eq!(repo.operation().expect("op"), None);
    assert_eq!(git(dir, &["rev-parse", "HEAD"]), before_head);
    assert_eq!(git(dir, &["rev-parse", "at-second"]), before_branch);
    assert_eq!(git(dir, &["status", "--porcelain"]), "M  c.txt");
    assert_eq!(git(dir, &["show", ":c.txt"]), "staged");

    fs::remove_file(dir.join(".git/hooks/commit-msg")).expect("rm hook");
    write_hook(dir, "pre-commit", "#!/bin/sh\nexit 1\n");
    let seen = look(&repo, &["HEAD~2"]);
    repo.rewrite(&seen, &Change::Author { name: "Ada".into(), email: "ada@oxel.dev".into(), date: None })
        .expect("pre-commit ignored for author");
    assert_eq!(git(dir, &["log", "-1", "--format=%an", "HEAD~2"]), "Ada");
}

#[test]
fn signing_commits() {
    let key_dir = TempDir::new().expect("key folder");
    let key_path = key_dir.path().join("id_ed25519");
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key_path)
        .status()
        .expect("ssh-keygen");
    assert!(made.success());
    let pub_key = key_dir.path().join("id_ed25519.pub");

    let (_folder, repo) = world();
    let dir = repo.path();
    write(dir, "x.txt", "x\n");
    write(dir, "y.txt", "y\n");
    commit(dir, "Fifth");
    write(dir, "z.txt", "z\n");
    commit(dir, "Sixth");

    git(dir, &["config", "gpg.format", "ssh"]);
    git(dir, &["config", "user.signingkey", pub_key.to_str().expect("utf8")]);
    git(dir, &["config", "commit.gpgsign", "true"]);

    let has_sig = |rev: &str| git(dir, &["cat-file", "commit", rev]).contains("\ngpgsig ");

    let seen = look(&repo, &["HEAD~2"]);
    repo.rewrite(&seen, &Change::Message("Signed msg".into())).expect("signed message");
    for rev in ["HEAD~2", "HEAD~1", "HEAD"] {
        assert!(has_sig(rev), "expected gpgsig on {rev} after Message");
    }

    let seen = look(&repo, &["HEAD~1"]);
    repo.rewrite(
        &seen,
        &Change::Split { files: vec!["x.txt".into()], first: "Split 1".into(), second: "Split 2".into() },
    )
    .expect("signed split");
    for rev in ["HEAD~2", "HEAD~1", "HEAD"] {
        assert!(has_sig(rev), "expected gpgsig on {rev} after Split");
    }

    let (_folder2, repo2) = world();
    let dir2 = repo2.path();
    write(dir2, "x.txt", "x\n");
    write(dir2, "y.txt", "y\n");
    commit(dir2, "Fifth");
    write(dir2, "mid.txt", "mid\n");
    commit(dir2, "Sixth");
    write(dir2, "z.txt", "z\n");
    commit(dir2, "Seventh");
    git(dir2, &["config", "gpg.format", "ssh"]);
    git(dir2, &["config", "user.signingkey", pub_key.to_str().expect("utf8")]);
    git(dir2, &["config", "commit.gpgsign", "true"]);
    let has_sig2 = |rev: &str| git(dir2, &["cat-file", "commit", rev]).contains("\ngpgsig ");

    let seen = look(&repo2, &["HEAD~2", "HEAD"]);
    let (older, newer) = (seen.commits[0].oid.clone(), seen.commits[1].oid.clone());
    repo2
        .rewrite(&seen, &Change::MoveFiles { files: vec!["y.txt".into()], from: older, to: newer })
        .expect("signed move");
    for rev in ["HEAD~2", "HEAD~1", "HEAD"] {
        assert!(has_sig2(rev), "expected gpgsig on {rev} after MoveFiles");
    }

    git(dir2, &["config", "commit.gpgsign", "false"]);
    let seen = look(&repo2, &["HEAD~2"]);
    repo2.rewrite(&seen, &Change::Message("Unsigned".into())).expect("unsigned");
    for rev in ["HEAD~2", "HEAD~1", "HEAD"] {
        assert!(!has_sig2(rev), "unexpected gpgsig on {rev}");
    }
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

    let seen = look(&repo, &["HEAD~2"]);
    assert!(refused(repo.rewrite(&seen, &Change::Message("Nope".into()))).contains("secret.env would be overwritten"));
    assert_eq!(read(dir, "secret.env"), "mine\n");
}

#[test]
fn rewritable_newest_first_after_last_merge() {
    let (_folder, repo) = world();
    let dir = repo.path();
    let list: Vec<String> = repo.rewritable().expect("rewritable").into_iter().map(|(_, s)| s).collect();
    assert_eq!(list, ["Fourth", "Third", "Second", "First"]);

    git(dir, &["branch", "side", "HEAD~1"]);
    git(dir, &["switch", "-q", "side"]);
    write(dir, "side.txt", "side\n");
    commit(dir, "Side");
    git(dir, &["switch", "-q", "main"]);
    git(dir, &["merge", "-q", "--no-edit", "side"]);
    write(dir, "after1.txt", "1\n");
    commit(dir, "After 1");
    write(dir, "after2.txt", "2\n");
    commit(dir, "After 2");

    let list: Vec<String> = repo.rewritable().expect("rewritable").into_iter().map(|(_, s)| s).collect();
    assert_eq!(list, ["After 2", "After 1"]);
}

#[test]
fn a_file_that_became_a_folder_goes_with_it_or_not_at_all() {
    let (_folder, repo) = world();
    let dir = repo.path();
    git(dir, &["rm", "-q", "b.txt"]);
    fs::create_dir(dir.join("b.txt")).expect("a folder");
    write(dir, "b.txt/in.txt", "inside\n");
    write(dir, "c.txt", "more\n");
    commit(dir, "Swap");
    let before = git(dir, &["rev-parse", "HEAD"]);
    let split = |files: &[&str]| Change::Split {
        files: files.iter().map(|f| (*f).to_owned()).collect(),
        first: "One".into(),
        second: "Two".into(),
    };
    let seen = look(&repo, &["HEAD"]);
    assert!(refused(repo.rewrite(&seen, &split(&["b.txt/in.txt"]))).contains("change places"));
    assert_eq!(git(dir, &["rev-parse", "HEAD"]), before);
    repo.rewrite(&seen, &split(&["b.txt/in.txt", "b.txt"])).expect("both");
    assert_eq!(files_in(dir, "HEAD"), ["c.txt"]);
}

#[test]
fn a_conflict_keeps_lines_with_a_hash_and_a_squash_is_not_skipped() {
    let (_folder, repo) = world();
    let dir = repo.path();
    git(dir, &["config", "core.commentChar", "p"]);
    write(dir, "a.txt", "one\ntwo\nthree\nfour\nSIX\n");
    git(dir, &["commit", "-qam", "Fifth\n\n# A heading\n#12 is done"]);
    let seen = look(&repo, &["HEAD~4", "HEAD"]);
    repo.rewrite(&seen, &Change::Squash("Both".into())).expect_err("a conflict");
    assert!(refused(repo.skip_operation()).contains("Skipping would lose"));
    repo.abort_operation().expect("aborted");

    let seen = look(&repo, &["HEAD~2"]);
    repo.rewrite(&seen, &Change::Drop).expect_err("a conflict");
    repo.resolve("a.txt", b"one\ntwo\nthree\nfour\nresolved\n").expect("resolved");
    repo.continue_operation().expect("went on");
    assert_eq!(git(dir, &["log", "-1", "--format=%B"]), "Fifth\n\n# A heading\n#12 is done");
    assert_eq!(subjects(&repo), "Fifth Fourth Second First");
}

#[test]
fn undo_waits_while_a_branch_that_moved_along_is_checked_out() {
    let (_folder, repo) = world();
    let dir = repo.path();
    git(dir, &["branch", "along", "HEAD~1"]);
    let before = git(dir, &["rev-parse", "main", "along"]);
    repo.rewrite(&look(&repo, &["HEAD~2"]), &Change::Message("New".into())).expect("rewritten");
    git(dir, &["switch", "-q", "along"]);
    assert!(refused(repo.undo_last()).contains("along is checked out"));
    git(dir, &["switch", "-q", "main"]);
    repo.undo_last().expect("undone");
    assert_eq!(git(dir, &["rev-parse", "main", "along"]), before);
}

#[test]
fn files_that_would_end_up_different_change_nothing() {
    let (_folder, repo) = world();
    let dir = repo.path();
    write(dir, "x.txt", "x\n");
    write(dir, "y.txt", "y\n");
    commit(dir, "Adds x and y");
    git(dir, &["rm", "-q", "x.txt"]);
    commit(dir, "Removes x");
    write(dir, "x.txt", "x\n");
    write(dir, "z.txt", "z\n");
    commit(dir, "Brings x back");
    git(dir, &["branch", "along", "HEAD~1"]);
    write(dir, "c.txt", "staged\n");
    git(dir, &["add", "c.txt"]);
    let state = || (git(dir, &["rev-parse", "main", "along"]), git(dir, &["status", "--porcelain"]));
    let before = state();
    let seen = look(&repo, &["HEAD~2", "HEAD"]);
    assert!(refused(repo.rewrite(&seen, &Change::Squash("Both".into()))).contains("end up different"));
    assert_eq!(state(), before);

    git(dir, &["commit", "-qm", "Changes c"]);
    git(dir, &["rm", "-q", "x.txt"]);
    commit(dir, "Removes x again");
    write(dir, "c.txt", "last\n");
    commit(dir, "Last");
    let before = state();
    let seen = look(&repo, &["HEAD~3", "HEAD"]);
    let (from, to) = (seen.commits[0].oid.clone(), seen.commits[1].oid.clone());
    let change = Change::MoveFiles { files: vec!["x.txt".into()], from, to };
    assert!(refused(repo.rewrite(&seen, &change)).contains("end up different"));
    assert_eq!(state(), before);
}

#[test]
fn skipping_a_reworded_commit_leaves_the_one_before_alone() {
    let (_folder, repo) = world();
    let dir = repo.path();
    write(dir, "a.txt", "one\ntwo\nthree\nfour\nSIX\n");
    commit(dir, "Fifth");
    let mut steps = repo.rebase_plan("HEAD~4").expect("planned");
    // The last commit needs the third one, which is dropped.
    steps[1].action = RebaseAction::Drop;
    steps[3].action = RebaseAction::Reword("Reworded".into());
    repo.run_rebase("HEAD~4", &steps).expect_err("a conflict");
    repo.skip_operation().expect("skipped");
    assert_eq!(repo.operation().expect("known"), None);
    assert_eq!(subjects(&repo), "Fourth Second First");
}
