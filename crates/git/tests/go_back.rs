//! Putting a branch back where it was, without losing what isn't committed.

use git::Repo;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

struct World {
    dir: TempDir,
    work: PathBuf,
    repo: Repo,
    first: String,
    second: String,
}

#[track_caller]
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

impl World {
    /// Two commits: the second changes `both`, takes `old` away and ignores it.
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
        let write = |file: &str, text: &str| fs::write(work.join(file), text).unwrap();
        write("both", "one\n");
        write("same", "same\n");
        write("old", "old\n");
        git(&work, &["add", "."]);
        git(&work, &["commit", "-qm", "first"]);
        let first = git(&work, &["rev-parse", "HEAD"]);
        write("both", "two\n");
        write(".gitignore", "old\n");
        git(&work, &["rm", "-q", "old"]);
        git(&work, &["add", "."]);
        git(&work, &["commit", "-qm", "second"]);
        let second = git(&work, &["rev-parse", "HEAD"]);
        let repo = Repo::open(&work).unwrap();
        Self { dir, work, repo, first, second }
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.work.join(file), text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.work.join(file)).unwrap()
    }

    fn at(&self, branch: &str) -> String {
        git(&self.work, &["rev-parse", &format!("refs/heads/{branch}")])
    }

    #[track_caller]
    fn refuses(&self, words: &str) {
        let said = self.repo.go_back("main", &self.second, &self.first).unwrap_err().to_string();
        assert!(said.contains(words), "{said}");
        assert_eq!(self.at("main"), self.second);
    }
}

#[test]
fn a_branch_goes_back_with_the_changes_and_undo_returns() {
    let w = World::new();
    w.write("same", "mine\n");
    w.write("new", "new\n");
    assert_eq!(w.repo.leaves(&w.second, &w.first).unwrap(), ["second"]);
    assert!(w.repo.leaves(&w.first, &w.second).unwrap().is_empty());
    w.repo.go_back("main", &w.second, &w.first).unwrap();
    assert_eq!(w.at("main"), w.first);
    assert_eq!((w.read("both"), w.read("same"), w.read("new")), ("one\n".into(), "mine\n".into(), "new\n".into()));
    let snapshot = &w.repo.snapshots().unwrap()[0];
    assert_eq!(git(&w.work, &["show", &format!("{}:new", snapshot.oid)]), "new");

    assert_eq!(w.repo.undo_last().unwrap().what, "going back");
    assert_eq!(w.at("main"), w.second);
    assert_eq!((w.read("both"), w.read("same")), ("two\n".into(), "mine\n".into()));
}

#[test]
fn changes_that_would_be_lost_stop_it() {
    let w = World::new();
    w.write("both", "mine\n");
    w.refuses("Commit or stash them first");
    assert_eq!(w.read("both"), "mine\n");

    let w = World::new();
    w.write("same", "staged\n");
    git(&w.work, &["add", "same"]);
    w.write("same", "later\n");
    w.refuses("same is staged and was changed again");
    assert_eq!(git(&w.work, &["show", ":same"]), "staged");
}

#[test]
fn an_ignored_file_is_not_overwritten() {
    let w = World::new();
    w.write("old", "secret\n");
    w.refuses("old would be overwritten");
    assert_eq!(w.read("old"), "secret\n");
}

#[test]
fn a_branch_that_moved_or_a_commit_that_is_gone_stops_it() {
    let w = World::new();
    assert!(w.repo.go_back("main", &w.first, &w.first).is_err());
    assert!(w.repo.go_back("main", &w.second, &"1".repeat(40)).unwrap_err().to_string().contains("cleaned up"));
    for bad in ["--hard", "-x"] {
        assert!(w.repo.go_back("main", &w.second, bad).is_err());
        assert!(w.repo.go_back(bad, &w.second, &w.first).is_err());
    }
    assert_eq!(w.at("main"), w.second);
}

#[test]
fn another_branch_goes_back_without_touching_the_files() {
    let w = World::new();
    git(&w.work, &["branch", "topic"]);
    w.write("both", "mine\n");
    w.repo.go_back("topic", &w.second, &w.first).unwrap();
    assert_eq!((w.at("topic"), w.at("main")), (w.first.clone(), w.second.clone()));
    assert_eq!(w.read("both"), "mine\n");
    w.repo.undo_last().unwrap();
    assert_eq!(w.at("topic"), w.second);

    let other = w.dir.path().join("other");
    git(&w.work, &["worktree", "add", "-q", other.to_str().unwrap(), "topic"]);
    let said = w.repo.go_back("topic", &w.second, &w.first).unwrap_err().to_string();
    assert!(said.contains("is checked out in"), "{said}");
    assert_eq!(w.at("topic"), w.second);
}

#[test]
fn nothing_moves_in_the_middle_of_a_merge() {
    let w = World::new();
    git(&w.work, &["switch", "-qc", "side", &w.first]);
    w.write("both", "side\n");
    git(&w.work, &["commit", "-qam", "side"]);
    git(&w.work, &["switch", "-q", "main"]);
    let _ = Command::new("git").current_dir(&w.work).args(["merge", "side"]).output().unwrap();
    w.refuses("in progress");
}

#[test]
fn what_was_staged_stays_staged() {
    let w = World::new();
    w.write("same", "mine\n");
    w.write("new", "new\n");
    git(&w.work, &["add", "same", "new"]);
    w.write("later", "not staged\n");
    git(&w.work, &["commit", "-q", "--allow-empty", "-m", "third"]);
    w.write("gone", "gone\n");
    git(&w.work, &["add", "gone"]);
    git(&w.work, &["commit", "-qm", "fourth"]);
    // As after a pull: the last commit is undone, and these have nothing to do with it.
    w.write("same", "staged\n");
    w.write("new", "staged too\n");
    git(&w.work, &["add", "same", "new"]);
    git(&w.work, &["rm", "-q", "gone"]);
    git(&w.work, &["mv", "both", "moved"]);
    let staged = || git(&w.work, &["status", "--porcelain", "--no-renames"]);
    let before = staged();
    let now = w.at("main");
    git(&w.work, &["update-ref", "refs/heads/old", "main~1"]);
    let old = w.at("old");
    let other = git(&w.work, &["commit-tree", "main^{tree}", "-p", &old, "-m", "other"]);
    w.repo.go_back("main", &now, &other).unwrap();
    assert_eq!(staged(), before);
    w.repo.undo_last().unwrap();
    assert_eq!((w.at("main"), staged()), (now, before));
}

#[test]
fn a_snapshot_does_not_replace_an_ignored_file() {
    let w = World::new();
    git(&w.work, &["switch", "-qc", "side", &w.first]);
    // Going back takes a snapshot, which has `old`.
    let third = git(&w.work, &["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "third"]);
    w.repo.go_back("side", &w.first, &third).unwrap();
    git(&w.work, &["switch", "-q", "main"]);
    w.write("old", "mine\n");
    let id = w.repo.snapshots().unwrap()[0].id.clone();
    let said = w.repo.restore_snapshot(&id).unwrap_err().to_string();
    assert!(said.contains("old would be overwritten"), "{said}");
    assert_eq!((w.read("old"), w.repo.snapshots().unwrap().len()), ("mine\n".into(), 1));
    fs::remove_file(w.work.join("old")).unwrap();
    // One that isn't ignored is in the snapshot before.
    fs::remove_file(w.work.join(".gitignore")).unwrap();
    w.write("old", "mine\n");
    w.repo.restore_snapshot(&id).unwrap();
    assert_eq!((w.read("old"), w.read("both")), ("old\n".into(), "one\n".into()));
    let newest = &w.repo.snapshots().unwrap()[0].oid;
    assert_eq!(git(&w.work, &["show", &format!("{newest}:old")]), "mine");
}

#[test]
fn a_file_that_is_only_announced_is_not_staged_as_empty() {
    let w = World::new();
    w.write("later", "text\n");
    git(&w.work, &["add", "-N", "later"]);
    w.repo.go_back("main", &w.second, &w.first).unwrap();
    assert_eq!(git(&w.work, &["diff", "--cached", "--name-only"]), "");
    assert_eq!(w.read("later"), "text\n");
}

#[test]
fn an_ignored_file_beside_others_in_a_folder_stops_a_snapshot() {
    let w = World::new();
    // The snapshot has a file `both`.
    w.repo.go_back("main", &w.second, &w.first).unwrap();
    let id = w.repo.snapshots().unwrap()[0].id.clone();
    git(&w.work, &["rm", "-q", "both"]);
    git(&w.work, &["commit", "-qm", "third"]);
    w.write(".git/info/exclude", "z.ign\n");
    fs::create_dir(w.work.join("both")).unwrap();
    w.write("both/a.txt", "not ignored\n");
    w.write("both/z.ign", "mine\n");
    let said = w.repo.restore_snapshot(&id).unwrap_err().to_string();
    assert!(said.contains("both/z.ign would be overwritten"), "{said}");
    assert_eq!(w.read("both/z.ign"), "mine\n");
}

#[test]
fn an_ignored_file_in_a_folder_where_the_snapshot_has_a_file() {
    let w = World::new();
    // The snapshot has a file `both`, and so does the index.
    w.repo.go_back("main", &w.second, &w.first).unwrap();
    let id = w.repo.snapshots().unwrap()[0].id.clone();
    w.write(".git/info/exclude", "secret\n");
    fs::remove_file(w.work.join("both")).unwrap();
    fs::create_dir(w.work.join("both")).unwrap();
    w.write("both/secret", "mine\n");
    let said = w.repo.restore_snapshot(&id).unwrap_err().to_string();
    assert!(said.contains("both/secret would be overwritten"), "{said}");
    assert_eq!(w.read("both/secret"), "mine\n");
}

#[test]
fn an_ignored_file_where_the_folder_of_a_submodule_was() {
    let w = World::new();
    git(&w.work, &["update-index", "--add", "--cacheinfo", &format!("160000,{},dir/sub", w.first)]);
    git(&w.work, &["commit", "-qm", "sub"]);
    let tip = w.at("main");
    let next = git(&w.work, &["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "next"]);
    fs::create_dir_all(w.work.join("dir/sub")).unwrap();
    w.repo.go_back("main", &tip, &next).unwrap();
    let id = w.repo.snapshots().unwrap()[0].id.clone();
    w.write(".git/info/exclude", "dir\n");
    fs::remove_dir_all(w.work.join("dir")).unwrap();
    w.write("dir", "mine\n");
    let said = w.repo.restore_snapshot(&id).unwrap_err().to_string();
    assert!(said.contains("dir would be overwritten"), "{said}");
    assert_eq!(w.read("dir"), "mine\n");
}
