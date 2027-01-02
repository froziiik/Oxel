//! Merging and rebasing branches that needn't be checked out.

use git::{Operation, Repo};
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
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn commit(work: &Path, file: &str, text: &str) {
    fs::write(work.join(file), text).unwrap();
    git(work, &["add", "-f", file]);
    git(work, &["commit", "-qm", &format!("{file}: {}", text.trim())]);
}

/// `main` and `topic` went apart, each with a file of its own. `other` is checked out, at the first commit.
fn world() -> World {
    let dir = TempDir::new().unwrap();
    let work = dunce::canonicalize(dir.path()).unwrap();
    git(&work, &["init", "-qb", "main"]);
    for (key, value) in [("user.name", "Ann"), ("user.email", "ann@oxel.dev"), ("commit.gpgsign", "false")] {
        git(&work, &["config", key, value]);
    }
    commit(&work, "a.txt", "one\n");
    git(&work, &["branch", "other"]);
    git(&work, &["switch", "-qc", "topic"]);
    commit(&work, "topic.txt", "t\n");
    git(&work, &["switch", "-q", "main"]);
    commit(&work, "main.txt", "m\n");
    git(&work, &["switch", "-q", "other"]);
    let repo = Repo::open(&work).unwrap();
    World { _dir: dir, work, repo }
}

fn on(w: &World) -> String {
    git(&w.work, &["branch", "--show-current"])
}

#[test]
fn merges_into_a_branch_that_is_not_checked_out() {
    let w = world();
    let (main, topic) = (git(&w.work, &["rev-parse", "main"]), git(&w.work, &["rev-parse", "topic"]));
    w.repo.merge_into("refs/heads/topic", "main").unwrap();
    assert_eq!(on(&w), "main");
    assert_eq!(git(&w.work, &["rev-parse", "main^1", "main^2"]), format!("{main}\n{topic}"));
    assert_eq!(git(&w.work, &["log", "-1", "--format=%s"]), "Merge branch 'topic'");

    w.repo.undo_last().unwrap();
    assert_eq!(git(&w.work, &["rev-parse", "main"]), main);
    assert_eq!(git(&w.work, &["status", "--porcelain"]), "");
}

#[test]
fn rebases_a_branch_that_is_not_checked_out() {
    let w = world();
    let (main, topic) = (git(&w.work, &["rev-parse", "main"]), git(&w.work, &["rev-parse", "topic"]));
    w.repo.rebase_branch("topic", "refs/heads/main").unwrap();
    assert_eq!(on(&w), "topic");
    assert_eq!(git(&w.work, &["rev-parse", "topic^"]), main);
    assert_eq!(git(&w.work, &["rev-parse", "main"]), main, "the other branch doesn't move");

    w.repo.undo_last().unwrap();
    assert_eq!(git(&w.work, &["rev-parse", "topic"]), topic);
}

#[test]
fn a_refusal_goes_back_to_the_branch_before() {
    let w = world();
    // `main` ignores a file that `topic` brings: the guard refuses, after the switch.
    git(&w.work, &["switch", "-q", "main"]);
    commit(&w.work, ".gitignore", "topic.txt\n");
    git(&w.work, &["switch", "-q", "other"]);
    fs::write(w.work.join("topic.txt"), "mine\n").unwrap();
    let before = git(&w.work, &["for-each-ref"]);
    assert!(w.repo.merge_into("refs/heads/topic", "main").is_err());
    assert_eq!(on(&w), "other");
    assert_eq!(git(&w.work, &["for-each-ref"]), before);
    assert_eq!(fs::read_to_string(w.work.join("topic.txt")).unwrap(), "mine\n");
}

#[test]
fn changes_on_disk_survive_a_refused_rebase() {
    let w = world();
    fs::write(w.work.join("a.txt"), "changed\n").unwrap();
    assert!(w.repo.rebase_branch("topic", "refs/heads/main").is_err());
    assert_eq!(on(&w), "other");
    assert_eq!(fs::read_to_string(w.work.join("a.txt")).unwrap(), "changed\n");
}

#[test]
fn from_no_branch_a_refusal_goes_back_to_the_commit() {
    let w = world();
    git(&w.work, &["switch", "-q", "--detach", "other"]);
    let at = git(&w.work, &["rev-parse", "HEAD"]);
    fs::write(w.work.join("a.txt"), "changed\n").unwrap();
    assert!(w.repo.rebase_branch("topic", "refs/heads/main").is_err());
    assert_eq!(on(&w), "");
    assert_eq!(git(&w.work, &["rev-parse", "HEAD"]), at);
}

#[test]
fn a_conflict_stays_where_it_is_to_be_resolved() {
    let w = world();
    for branch in ["topic", "main"] {
        git(&w.work, &["switch", "-q", branch]);
        commit(&w.work, "a.txt", &format!("{branch}\n"));
    }
    git(&w.work, &["switch", "-q", "other"]);
    assert!(w.repo.merge_into("refs/heads/topic", "main").is_err());
    assert_eq!(on(&w), "main");
    assert_eq!(w.repo.operation().unwrap(), Some(Operation::Merge));
    let tips = git(&w.work, &["for-each-ref"]);
    assert!(w.repo.merge_into("refs/heads/topic", "other").is_err(), "one thing at a time");
    assert_eq!(git(&w.work, &["for-each-ref"]), tips);
}

#[test]
fn a_tag_with_the_name_of_the_branch_is_not_meant() {
    let w = world();
    git(&w.work, &["tag", "topic", "other"]);
    w.repo.merge_into("refs/heads/topic", "main").unwrap();
    assert_eq!(git(&w.work, &["rev-parse", "main^2"]), git(&w.work, &["rev-parse", "refs/heads/topic"]));
}

#[test]
fn only_a_local_branch_can_move() {
    let w = world();
    let sha = git(&w.work, &["rev-parse", "main"]);
    git(&w.work, &["update-ref", "refs/remotes/origin/far", &sha]);
    assert!(w.repo.merge_into("refs/heads/topic", "far").is_err());
    assert_eq!(git(&w.work, &["branch", "--list", "far"]), "", "none is made for it");
    w.repo.merge_into("refs/remotes/origin/far", "topic").unwrap();
    assert_eq!(on(&w), "topic");
}

#[test]
fn a_local_branch_named_like_a_remote_one_is_not_meant() {
    let w = world();
    let (topic, main) = (git(&w.work, &["rev-parse", "topic"]), git(&w.work, &["rev-parse", "main"]));
    git(&w.work, &["update-ref", "refs/remotes/origin/x", &topic]);
    git(&w.work, &["update-ref", "refs/heads/origin/x", &main]);
    w.repo.merge_into("refs/remotes/origin/x", "other").unwrap();
    assert_eq!(git(&w.work, &["rev-parse", "other"]), topic);
    assert!(w.repo.merge_into("topic", "other").is_err(), "only full names");
}

/// Two branches where git takes the short name of the second for the first.
fn alike() -> (World, String) {
    let w = world();
    git(&w.work, &["switch", "-qc", "heads/topic", "other"]);
    commit(&w.work, "right.txt", "r\n");
    git(&w.work, &["switch", "-q", "other"]);
    let right = git(&w.work, &["rev-parse", "refs/heads/heads/topic"]);
    (w, right)
}

#[test]
fn a_branch_with_heads_in_its_name_is_not_another_one() {
    let (w, right) = alike();
    w.repo.merge_into("refs/heads/heads/topic", "main").unwrap();
    assert_eq!(git(&w.work, &["rev-parse", "main^2"]), right);
    assert_eq!(git(&w.work, &["log", "-1", "--format=%s", "main"]), "Merge branch 'heads/topic'");
    assert_eq!(w.repo.undo_log().unwrap()[0].what, "merge heads/topic");
    w.repo.undo_last().unwrap();
    w.repo.rebase_branch("main", "refs/heads/heads/topic").unwrap();
    assert_eq!(git(&w.work, &["rev-parse", "main~1"]), right);
    // And the ordinary one has git's own message.
    w.repo.merge_into("refs/heads/topic", "main").unwrap();
    assert_eq!(git(&w.work, &["log", "-1", "--format=%s", "main"]), "Merge branch 'topic'");
}

#[test]
fn pushing_takes_the_branch_that_is_meant() {
    let (w, right) = alike();
    git(&w.work, &["init", "-q", "--bare", "remote"]);
    git(&w.work, &["remote", "add", "origin", "remote"]);
    git(&w.work, &["tag", "main", "other"]);
    for (branch, oid) in [("heads/topic", right), ("main", git(&w.work, &["rev-parse", "refs/heads/main"]))] {
        let options = git::PushOptions {
            remote: "origin".into(),
            branch: branch.into(),
            set_upstream: true,
            force_with_lease: false,
        };
        w.repo.push(&options, &mut |_| {}).unwrap();
        assert_eq!(
            git(&w.work, &["ls-remote", "remote", &format!("refs/heads/{branch}")]),
            format!("{oid}\trefs/heads/{branch}")
        );
        assert_eq!(git(&w.work, &["config", &format!("branch.{branch}.merge")]), format!("refs/heads/{branch}"));
    }
    assert_eq!(git(&w.work, &["ls-remote", "remote"]).lines().count(), 2, "nothing else");
}

/// `top` stands on `low`, both after the first commit, and git moves both. Another one stands beside them.
fn stacked(file: &str) -> World {
    let w = world();
    git(&w.work, &["config", "rebase.updateRefs", "true"]);
    git(&w.work, &["switch", "-qc", "low", "other"]);
    commit(&w.work, file, "low\n");
    git(&w.work, &["switch", "-qc", "top"]);
    commit(&w.work, "top.txt", "top\n");
    w
}

fn branches(w: &World) -> String {
    git(&w.work, &["for-each-ref", "refs/heads"])
}

#[test]
fn undo_puts_back_the_branches_that_moved_along() {
    for conflict in [false, true] {
        let w = stacked(if conflict { "main.txt" } else { "low.txt" });
        let (before, low) = (branches(&w), git(&w.work, &["rev-parse", "low"]));
        let done = w.repo.rebase_branch("top", "refs/heads/main");
        if conflict {
            done.unwrap_err();
            fs::write(w.work.join("main.txt"), "both\n").unwrap();
            git(&w.work, &["add", "main.txt"]);
            w.repo.continue_operation().unwrap();
        } else {
            done.unwrap();
        }
        assert_eq!(git(&w.work, &["rev-parse", "low"]), git(&w.work, &["rev-parse", "top~1"]), "git moved it");
        let entry = w.repo.undo_log().unwrap().pop().unwrap();
        assert_eq!(entry.also.iter().map(|m| (&m.branch[..], &m.old_oid)).collect::<Vec<_>>(), [("low", &low)]);
        w.repo.undo_last().unwrap();
        assert_eq!(branches(&w), before);
        assert_eq!(git(&w.work, &["status", "--porcelain"]), "");
    }
}

#[test]
fn undo_leaves_a_branch_that_went_on_since() {
    let w = stacked("low.txt");
    w.repo.rebase_branch("top", "refs/heads/main").unwrap();
    git(&w.work, &["branch", "-f", "low", "other"]);
    let low = git(&w.work, &["rev-parse", "low"]);
    w.repo.undo_last().unwrap();
    assert_eq!(git(&w.work, &["rev-parse", "low"]), low);
}
