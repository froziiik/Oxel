//! Remembering how conflicts were solved: switched on and off per clone, looked at, and forgotten.

use git::{GitError, Operation, Repo};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

struct World {
    _dir: TempDir,
    work: PathBuf,
    repo: Repo,
}

fn run(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

#[track_caller]
fn git(dir: &Path, args: &[&str]) -> String {
    let (worked, said) = run(dir, args);
    assert!(worked, "git {args:?}: {said}");
    said
}

/// `main` is checked out. Merging `topic` conflicts in `a folder/ä.txt`.
fn world() -> World {
    let dir = TempDir::new().unwrap();
    let work = dunce::canonicalize(dir.path()).unwrap();
    git(&work, &["init", "-qb", "main"]);
    for (key, value) in
        [("user.name", "Ann"), ("user.email", "ann@oxel.dev"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")]
    {
        git(&work, &["config", key, value]);
    }
    fs::create_dir(work.join("a folder")).unwrap();
    let commit = |middle: &str| {
        fs::write(work.join(FILE), format!("1\n{middle}\n3\n")).unwrap();
        git(&work, &["add", "."]);
        git(&work, &["commit", "-qm", middle]);
    };
    commit("2");
    git(&work, &["switch", "-qc", "topic"]);
    commit("topic");
    git(&work, &["switch", "-q", "main"]);
    commit("main");
    let repo = Repo::open(&work).unwrap();
    World { _dir: dir, work, repo }
}

const FILE: &str = "a folder/ä.txt";

fn text(w: &World) -> String {
    fs::read_to_string(w.work.join(FILE)).unwrap()
}

/// Merges, solves it as "both", and takes the merge back, so that it can come again.
fn solve_once(w: &World) {
    assert!(w.repo.merge("topic", false).is_err());
    assert!(text(w).contains("<<<<<<<"));
    assert_eq!(w.repo.solved_from_memory().unwrap(), Vec::<String>::new());
    fs::write(w.work.join(FILE), "1\nboth\n3\n").unwrap();
    git(&w.work, &["add", "."]);
    git(&w.work, &["commit", "-qm", "merged"]);
    git(&w.work, &["reset", "-q", "--hard", "HEAD^"]);
}

#[test]
fn nothing_is_switched_on_by_itself() {
    let w = world();
    assert!(!w.repo.remembers_conflicts().unwrap());
    solve_once(&w);
    assert!(!w.repo.remembers_conflicts().unwrap());
    assert_eq!(w.repo.remembered_conflicts().unwrap(), vec![]);
    assert!(!run(&w.work, &["config", "--local", "rerere.enabled"]).0);
}

#[test]
fn a_remembered_solution_is_filled_in_but_not_marked_as_resolved() {
    let w = world();
    // Also for someone who has it staged at once everywhere else.
    git(&w.work, &["config", "rerere.autoupdate", "true"]);
    w.repo.remember_conflicts(true).unwrap();
    assert!(w.repo.remembers_conflicts().unwrap());
    solve_once(&w);
    let known = w.repo.remembered_conflicts().unwrap();
    assert_eq!(known.len(), 1);
    assert!(known[0].conflict.contains("<<<<<<<"));
    assert_eq!(known[0].solution.as_deref(), Some("1\nboth\n3\n"));
    assert!(known[0].time > 1_600_000_000);

    assert!(matches!(w.repo.merge("topic", false), Err(GitError::Conflict(_))), "still a conflict");
    assert_eq!(w.repo.operation().unwrap(), Some(Operation::Merge));
    assert_eq!(text(&w), "1\nboth\n3\n");
    assert_eq!(w.repo.conflicts().unwrap().len(), 1, "to be looked at");
    assert_eq!(w.repo.solved_from_memory().unwrap(), [FILE]);
    assert_eq!(w.repo.filled_in(FILE).unwrap(), "@@ -1,3 +1,3 @@\n 1\n-main\n+both\n 3\n");
}

#[test]
fn forgetting_a_solution_brings_the_conflict_back() {
    // Git for Windows has the second unless told otherwise, and git alone doesn't forget there.
    for line_ends in ["false", "true"] {
        forget_and_solve_again(line_ends);
    }
}

fn forget_and_solve_again(line_ends: &str) {
    let w = world();
    git(&w.work, &["config", "core.autocrlf", line_ends]);
    w.repo.remember_conflicts(true).unwrap();
    solve_once(&w);
    assert!(w.repo.forget_solution(FILE).is_err(), "no conflict is open");
    assert!(w.repo.merge("topic", false).is_err());
    w.repo.forget_solution(FILE).unwrap();
    assert!(text(&w).contains("<<<<<<<"));
    assert!(text(&w).contains(">>>>>>>"));
    assert_eq!(w.repo.solved_from_memory().unwrap(), Vec::<String>::new());
    assert!(w.repo.forget_solution(FILE).is_err());
    // Solved another way, that is what comes the next time.
    fs::write(w.work.join(FILE), "1\nother\n3\n").unwrap();
    git(&w.work, &["add", "."]);
    git(&w.work, &["commit", "-qm", "merged"]);
    git(&w.work, &["reset", "-q", "--hard", "HEAD^"]);
    assert!(w.repo.merge("topic", false).is_err());
    assert_eq!(text(&w), "1\nother\n3\n");
}

#[test]
fn an_open_conflict_is_remembered_from_the_click_on() {
    let w = world();
    assert!(w.repo.merge("topic", false).is_err());
    let before = text(&w);
    w.repo.remember_conflicts(true).unwrap();
    assert_eq!(text(&w), before);
    assert_eq!(w.repo.solved_from_memory().unwrap(), Vec::<String>::new());
    let known = w.repo.remembered_conflicts().unwrap();
    assert_eq!((known.len(), known[0].solution.as_deref()), (1, None));
    assert!(w.repo.forget_conflicts(&[known[0].id.clone()]).is_err(), "it is open");
    fs::write(w.work.join(FILE), "1\nboth\n3\n").unwrap();
    git(&w.work, &["add", "."]);
    git(&w.work, &["commit", "-qm", "merged"]);
    assert!(w.repo.remembered_conflicts().unwrap()[0].solution.is_some());
}

#[test]
fn forgetting_removes_only_what_was_chosen_and_nothing_outside() {
    let w = world();
    w.repo.remember_conflicts(true).unwrap();
    solve_once(&w);
    let memory = w.work.join(".git/rr-cache");
    let other = "a".repeat(40);
    fs::create_dir(memory.join(&other)).unwrap();
    fs::write(memory.join(&other).join("preimage"), "x").unwrap();
    let ids: Vec<String> = w.repo.remembered_conflicts().unwrap().into_iter().map(|r| r.id).collect();
    assert_eq!(ids.len(), 2);
    for odd in ["", "..", "../refs", "-f", "abc"] {
        assert!(w.repo.forget_conflicts(&[odd.into()]).is_err(), "{odd}");
    }
    let solved = ids.iter().find(|id| **id != other).unwrap().clone();
    w.repo.forget_conflicts(&[solved]).unwrap();
    assert_eq!(w.repo.remembered_conflicts().unwrap()[0].id, other);
    assert!(w.repo.merge("topic", false).is_err());
    assert!(text(&w).contains("<<<<<<<"), "forgotten");
}

#[test]
fn switched_off_it_stays_off_and_keeps_what_it_knew() {
    let w = world();
    w.repo.remember_conflicts(true).unwrap();
    solve_once(&w);
    w.repo.remember_conflicts(false).unwrap();
    assert!(!w.repo.remembers_conflicts().unwrap(), "though its folder is there");
    assert!(w.repo.merge("topic", false).is_err());
    assert!(text(&w).contains("<<<<<<<"));
    assert_eq!(w.repo.solved_from_memory().unwrap(), Vec::<String>::new());
    assert_eq!(w.repo.remembered_conflicts().unwrap().len(), 1);
}

#[test]
fn a_solution_that_is_no_utf8_is_taken_as_it_is_on_disk() {
    let w = world();
    w.repo.remember_conflicts(true).unwrap();
    solve_once(&w);
    assert!(w.repo.merge("topic", false).is_err());
    let mine = b"1\nboth\n3\nna\xefve\n";
    fs::write(w.work.join(FILE), mine).unwrap();
    w.repo.accept_solution(FILE).unwrap();
    assert_eq!(fs::read(w.work.join(FILE)).unwrap(), mine);
    assert_eq!(w.repo.conflicts().unwrap(), vec![]);
    assert!(w.repo.accept_solution(FILE).is_err(), "it is settled");
}

#[test]
fn edits_made_after_git_filled_a_file_in_are_kept_in_a_snapshot() {
    let w = world();
    w.repo.remember_conflicts(true).unwrap();
    solve_once(&w);
    assert!(w.repo.merge("topic", false).is_err());
    fs::write(w.work.join(FILE), "1\nboth\n3\nmore work\n").unwrap();
    w.repo.forget_solution(FILE).unwrap();
    assert!(text(&w).contains("<<<<<<<"));
    let kept = git(&w.work, &["for-each-ref", "--format=%(refname)", "refs/oxel/snapshots"]);
    let kept = kept.lines().last().unwrap();
    assert_eq!(git(&w.work, &["show", &format!("{kept}:{FILE}")]), "1\nboth\n3\nmore work");
}

#[test]
fn a_worktree_that_takes_solutions_by_itself_is_refused() {
    let w = world();
    git(&w.work, &["config", "extensions.worktreeConfig", "true"]);
    git(&w.work, &["config", "--worktree", "rerere.autoupdate", "true"]);
    assert!(w.repo.remember_conflicts(true).is_err());
    assert!(!w.repo.remembers_conflicts().unwrap());
}

#[test]
fn solutions_of_the_same_lines_are_forgotten_one_by_one() {
    let w = world();
    w.repo.remember_conflicts(true).unwrap();
    solve_once(&w);
    let first = w.repo.remembered_conflicts().unwrap()[0].id.clone();
    let place = w.work.join(".git/rr-cache").join(&first);
    // As git keeps them if the lines conflict in two files with different surroundings.
    fs::copy(place.join("preimage"), place.join("preimage.1")).unwrap();
    fs::write(place.join("postimage.1"), "1\nanother\n3\n").unwrap();
    let known = w.repo.remembered_conflicts().unwrap();
    assert_eq!(known.len(), 2);
    let second = known.iter().find(|r| r.id == format!("{first}.1")).unwrap();
    assert!(second.solution.as_ref().unwrap().contains("another"));
    assert!(w.repo.forget_conflicts(&[format!("{first}.x")]).is_err());
    w.repo.forget_conflicts(std::slice::from_ref(&first)).unwrap();
    let left = w.repo.remembered_conflicts().unwrap();
    assert_eq!(left.iter().map(|r| &r.id).collect::<Vec<_>>(), [&second.id]);
    // Git still finds it.
    assert!(w.repo.merge("topic", false).is_err());
    assert_eq!(text(&w), "1\nanother\n3\n");
    w.repo.abort_operation().unwrap();
    w.repo.forget_conflicts(std::slice::from_ref(&second.id)).unwrap();
    assert!(!place.exists());
}

#[test]
fn a_conflict_that_is_open_in_another_working_copy_is_not_forgotten() {
    let w = world();
    w.repo.remember_conflicts(true).unwrap();
    let other = w.work.join("other");
    git(&w.work, &["worktree", "add", "-q", "other", "-b", "third"]);
    let there = Repo::open(&other).unwrap();
    for (open, asked) in [(&w.repo, &there), (&there, &w.repo)] {
        assert!(open.merge("topic", false).is_err());
        let id = asked.remembered_conflicts().unwrap()[0].id.clone();
        assert!(asked.forget_conflicts(std::slice::from_ref(&id)).is_err());
        assert!(w.work.join(".git/rr-cache").join(&id).join("preimage").exists());
        open.abort_operation().unwrap();
        asked.forget_conflicts(&[id]).unwrap();
    }
}
