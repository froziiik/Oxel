//! A `post-checkout` hook that fails, as the one of LFS does without `git-lfs`. Git then ends with an error although
//! everything is checked out.

use git::{Repo, Verdict, WorktreeFrom};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

#[track_caller]
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// 16 commits on `main`, `topic` beside the last one, and the hook.
fn world() -> (TempDir, PathBuf, Repo) {
    let dir = TempDir::new().unwrap();
    let work = dunce::canonicalize(dir.path()).unwrap().join("work");
    fs::create_dir(&work).unwrap();
    git(&work, &["init", "-qb", "main"]);
    for (key, value) in
        [("user.name", "Ann"), ("user.email", "ann@oxel.dev"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")]
    {
        git(&work, &["config", key, value]);
    }
    for i in 1..=16 {
        if i == 16 {
            git(&work, &["switch", "-qc", "topic"]);
            fs::write(work.join("topic.txt"), "t\n").unwrap();
            git(&work, &["add", "."]);
            git(&work, &["commit", "-qm", "topic"]);
            git(&work, &["switch", "-q", "main"]);
        }
        fs::write(work.join("n"), format!("{i}\n")).unwrap();
        git(&work, &["add", "."]);
        git(&work, &["commit", "-qm", &format!("number {i}")]);
    }
    let hook = work.join(".git/hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/sh\necho 'git-lfs was not found' >&2\nexit 2\n").unwrap();
    #[cfg(unix)]
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let repo = Repo::open(&work).unwrap();
    (dir, work, repo)
}

#[test]
fn a_bisect_begins_counts_every_answer_and_ends() {
    let (_dir, work, repo) = world();
    fs::write(work.join("n"), "mine\n").unwrap();
    repo.bisect_start("main", "main~15").unwrap();
    let mut answers = 0;
    while let Some(now) = repo.bisect(None).unwrap().filter(|now| !now.is_over()) {
        assert_eq!(now.at.0, git(&work, &["rev-parse", "HEAD"]));
        let n: u32 = fs::read_to_string(work.join("n")).unwrap().trim().parse().unwrap();
        repo.bisect_mark(if n >= 6 { Verdict::Bad } else { Verdict::Good }, &now.at.0).unwrap();
        answers += 1;
        assert!(answers < 6);
    }
    assert_eq!(repo.bisect(None).unwrap().unwrap().found.unwrap().1, "number 6");
    repo.bisect_end().unwrap();
    assert_eq!(repo.operation().unwrap(), None);
    assert_eq!(git(&work, &["symbolic-ref", "HEAD"]), "refs/heads/main");
    assert_eq!(fs::read_to_string(work.join("n")).unwrap(), "mine\n");
}

#[test]
fn a_branch_that_is_not_checked_out_is_merged_and_rebased() {
    let (_dir, work, repo) = world();
    repo.merge_into("refs/heads/main", "topic").unwrap();
    assert_eq!(git(&work, &["log", "-1", "--format=%P", "topic"]).split(' ').count(), 2);
    git(&work, &["branch", "-f", "side", "main~3"]);
    repo.rebase_branch("side", "refs/heads/main").unwrap();
    assert_eq!(git(&work, &["rev-parse", "side"]), git(&work, &["rev-parse", "main"]));
    assert_eq!(git(&work, &["symbolic-ref", "HEAD"]), "refs/heads/side");
}

#[test]
fn a_worktree_and_a_branch_of_a_remote() {
    let (dir, work, repo) = world();
    let path = dunce::canonicalize(dir.path()).unwrap().join("beside");
    repo.add_worktree(&path, &WorktreeFrom::Branch("topic".into())).unwrap();
    assert_eq!(git(&path, &["symbolic-ref", "HEAD"]), "refs/heads/topic");
    assert!(repo.add_worktree(&path, &WorktreeFrom::Branch("topic".into())).is_err());
    // The local branch is behind: it is switched to and brought up to date.
    git(&work, &["update-ref", "refs/remotes/origin/far", "main"]);
    git(&work, &["branch", "far", "main~2"]);
    repo.switch_to_remote("origin", "far").unwrap();
    assert_eq!(git(&work, &["symbolic-ref", "HEAD"]), "refs/heads/far");
    assert_eq!(git(&work, &["rev-parse", "far"]), git(&work, &["rev-parse", "main"]));
}

#[test]
fn discarded_files_can_come_back() {
    let (_dir, work, repo) = world();
    fs::write(work.join("n"), "mine\n").unwrap();
    let gone = repo.discard(&["n"]).unwrap();
    assert_eq!(fs::read_to_string(work.join("n")).unwrap(), "16\n");
    repo.undo_discard(&gone).unwrap();
    assert_eq!(fs::read_to_string(work.join("n")).unwrap(), "mine\n");
}

#[test]
fn a_bisect_from_the_commit_in_the_middle_begins() {
    let (_dir, work, repo) = world();
    git(&work, &["-c", "core.hooksPath=/dev/null", "switch", "-q", "--detach", "main~2"]);
    let middle = git(&work, &["rev-parse", "HEAD"]);
    repo.bisect_start("main", "main~4").unwrap();
    assert_eq!(repo.bisect(None).unwrap().unwrap().at.0, middle);
    repo.bisect_end().unwrap();
    assert_eq!(git(&work, &["rev-parse", "HEAD"]), middle);
}

#[test]
fn a_switch_that_failed_before_the_first_commit_is_an_error() {
    let (dir, work, _) = world();
    let new = dir.path().join("new");
    fs::create_dir(&new).unwrap();
    git(&new, &["init", "-qb", "main"]);
    git(&new, &["fetch", "-q", work.to_str().unwrap(), "main:refs/remotes/origin/main"]);
    fs::write(new.join("n"), "mine\n").unwrap();
    git(&new, &["add", "n"]);
    assert!(Repo::open(&new).unwrap().switch_to_remote("origin", "main").is_err());
    assert_eq!(fs::read_to_string(new.join("n")).unwrap(), "mine\n");
}

#[test]
fn an_ignored_file_that_the_hook_made_stays_when_a_bisect_does_not_begin() {
    let (_dir, work, repo) = world();
    // The newest commit has `made`. The others ignore it.
    git(&work, &["config", "core.excludesFile", work.join(".git/ignored").to_str().unwrap()]);
    fs::write(work.join(".git/ignored"), "made\n").unwrap();
    fs::write(work.join("made"), "tracked\n").unwrap();
    git(&work, &["add", "-f", "made"]);
    git(&work, &["commit", "-qm", "made"]);
    fs::write(work.join("n"), "mine\n").unwrap();
    let hook = "#!/bin/sh\n[ -e made ] || echo hook > made\nexit 1\n";
    fs::write(work.join(".git/hooks/post-checkout"), hook).unwrap();
    let said = repo.bisect_start("main", "main~15").unwrap_err().to_string();
    assert!(said.contains("made would be overwritten") && said.contains("in the stash"), "{said}");
    assert_eq!(fs::read_to_string(work.join("made")).unwrap(), "hook\n");
    assert_eq!(repo.stashes().unwrap().len(), 1);
    // As it says: move the file, switch back, and take the stash.
    fs::remove_file(work.join("made")).unwrap();
    git(&work, &["-c", "core.hooksPath=/dev/null", "switch", "-q", "main"]);
    git(&work, &["stash", "pop", "-q"]);
    assert_eq!(fs::read_to_string(work.join("n")).unwrap(), "mine\n");
}

#[test]
fn a_refused_switch_to_the_branch_that_is_there_is_an_error() {
    let (dir, work, repo) = world();
    let bare = dunce::canonicalize(dir.path()).unwrap().join("bare");
    git(&work, &["init", "-q", "--bare", bare.to_str().unwrap()]);
    git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&work, &["push", "-q", "origin", "main~1:refs/heads/main"]);
    git(&work, &["fetch", "-q", "origin"]);
    // Only the hook fails.
    repo.switch_to_remote("origin", "main").unwrap();
    fs::write(work.join(".git/index.lock"), "").unwrap();
    assert!(repo.switch_to_remote("origin", "main").is_err());
}

#[test]
fn the_first_branch_of_a_new_clone_comes_from_a_remote() {
    let (dir, work, _) = world();
    let new = dunce::canonicalize(dir.path()).unwrap().join("new");
    git(dir.path(), &["init", "-qb", "main", new.to_str().unwrap()]);
    git(&new, &["remote", "add", "origin", work.to_str().unwrap()]);
    git(&new, &["fetch", "-q", "origin"]);
    fs::copy(work.join(".git/hooks/post-checkout"), new.join(".git/hooks/post-checkout")).unwrap();
    Repo::open(&new).unwrap().switch_to_remote("origin", "main").unwrap();
    assert_eq!(git(&new, &["rev-parse", "HEAD"]), git(&work, &["rev-parse", "main"]));
}
