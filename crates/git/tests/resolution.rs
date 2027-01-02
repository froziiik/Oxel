//! A child process keeps the engine's own git commands away from the user's configuration.
use git::{GitError, Operation, Prepared, PullTarget, Repo, WorktreeFrom};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;

fn isolated(test: fn()) {
    if std::env::var_os("OXEL_RESOLUTION_CHILD").is_some() {
        test();
        return;
    }
    let home = TempDir::new().unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", std::thread::current().name().unwrap()])
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_ALLOW_PROTOCOL", "file")
        .env("OXEL_RESOLUTION_CHILD", "1")
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success() && log.contains("1 passed"), "{log} {}", String::from_utf8_lossy(&output.stderr));
}

#[track_caller]
fn git(path: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(path).args(args).output().unwrap();
    assert!(out.status.success(), "{args:?} {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().into()
}

fn commit(path: &Path, file: &str, text: &str) {
    fs::write(path.join(file), text).unwrap();
    git(path, &["add", file]);
    git(path, &["commit", "-qm", text]);
}

struct Case {
    _dir: TempDir,
    repo: Repo,
    other: PathBuf,
    path: PathBuf,
    target: PullTarget,
}

impl Case {
    fn new(conflict: bool, fork: bool) -> Self {
        let dir = TempDir::new().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        for name in ["base.git", "fork.git"] {
            git(&root, &["init", "--bare", "-b", "main", name]);
        }
        git(&root, &["clone", "base.git", "other"]);
        let other = root.join("other");
        let identity = |p: &Path| {
            git(p, &["config", "user.email", "test@oxel.example"]);
            git(p, &["config", "user.name", "Test"]);
        };
        identity(&other);
        commit(&other, "a", "start");
        git(&other, &["push", "origin", "HEAD:main"]);
        git(&root, &["clone", "base.git", "clone"]);
        let clone = root.join("clone");
        identity(&clone);
        let repo = Repo::open(&clone).unwrap();
        let base = root.join("base.git").display().to_string();
        let head_repo = if fork { root.join("fork.git").display().to_string() } else { base.clone() };
        if fork {
            repo.add_remote("other", &head_repo).unwrap();
        }
        commit(&other, "a", "feature");
        git(&other, &["push", &head_repo, "HEAD:topic"]);
        commit(&clone, if conflict { "a" } else { "b" }, "base");
        git(&clone, &["push", "origin", "main"]);
        let target =
            PullTarget { account: 7, repo: base, number: 42, base: "main".into(), head_repo, head: "topic".into() };
        Self { _dir: dir, repo, other, path: root.join("linked"), target }
    }

    fn prepare(&self) -> git::Result<Prepared> {
        self.repo.prepare_resolution(self.target.clone(), &self.path)
    }

    fn open(&self) -> Repo {
        assert!(matches!(self.prepare().unwrap(),Prepared::Open(p) if p==self.path));
        Repo::open(&self.path).unwrap()
    }

    fn remote_tip(&self) -> String {
        git(Path::new(&self.target.head_repo), &["rev-parse", "refs/heads/topic"])
    }
}

#[test]
fn conflict_leaves_the_main_checkout_byte_for_byte_and_resumes_after_restart() {
    isolated(|| {
        let case = Case::new(true, false);
        let main = case.repo.path();
        fs::write(main.join("a"), "staged").unwrap();
        git(main, &["add", "a"]);
        fs::write(main.join("a"), [0, 1, 255]).unwrap();
        fs::write(main.join("new"), "untracked").unwrap();
        let snapshot = || [".git/HEAD", ".git/index", "a", "new"].map(|f| fs::read(main.join(f)).unwrap());
        let before = snapshot();
        let tree = case.open();
        assert_eq!(snapshot(), before);
        assert_eq!(tree.operation().unwrap(), Some(Operation::Merge));
        assert_eq!(tree.conflicts().unwrap().len(), 1);
        assert!(!tree.resolution().unwrap().ready);
        assert!(matches!(case.prepare(), Ok(Prepared::Busy(_))));
        tree.resolve("a", b"both").unwrap();
        tree.continue_operation().unwrap();
        let reopened = Repo::open(&case.path).unwrap();
        let note = reopened.resolution().unwrap();
        assert!(note.ready && !note.automatic);
        let tip = git(&case.path, &["rev-parse", "HEAD"]);
        reopened.push_resolution(&note, &tip).unwrap();
        assert_eq!(case.remote_tip(), tip);
        assert!(reopened.resolution().is_none());
        assert_eq!(snapshot(), before);
        assert!(case.path.exists());
        case.repo.remove_worktree(&case.path, false).unwrap();
        assert!(!case.path.exists());
    });
}

#[test]
fn dirty_worktree_and_local_commits_are_preserved() {
    isolated(|| {
        let case = Case::new(false, false);
        git(case.repo.path(), &["fetch", "origin"]);
        git(case.repo.path(), &["branch", "topic", "origin/topic"]);
        case.repo.add_worktree(&case.path, &WorktreeFrom::Branch("topic".into())).unwrap();
        fs::write(case.path.join("a"), "local").unwrap();
        assert!(matches!(case.prepare(),Ok(Prepared::Busy(p)) if p==case.path));
        assert_eq!(fs::read_to_string(case.path.join("a")).unwrap(), "local");
        commit(&case.path, "a", "local commit");
        let tip = git(&case.path, &["rev-parse", "HEAD"]);
        assert!(matches!(case.prepare(), Err(GitError::Changed(_))));
        commit(&case.other, "c", "remote");
        git(&case.other, &["push", "origin", "HEAD:topic"]);
        assert!(matches!(case.prepare(), Err(GitError::Changed(_))));
        assert_eq!(git(&case.path, &["rev-parse", "HEAD"]), tip);
    });
}

#[test]
fn behind_fast_forwards_then_merges_cleanly_and_pushes_only_the_fork_head() {
    isolated(|| {
        let case = Case::new(false, true);
        git(case.repo.path(), &["branch", "pr/42", "HEAD^"]);
        let before = case.remote_tip();
        let tree = case.open();
        assert_eq!(git(&case.path, &["rev-parse", "HEAD^1"]), before);
        assert_eq!(tree.head().unwrap().upstream.as_deref(), Some("other/topic"));
        let note = tree.resolution().unwrap();
        assert!(note.automatic && note.ready);
        let tip = git(&case.path, &["rev-parse", "HEAD"]);
        tree.push_resolution(&note, &tip).unwrap();
        assert_eq!(case.remote_tip(), tip);
        assert_eq!(git(Path::new(&case.target.repo), &["branch", "--format=%(refname)"]), "refs/heads/main");
        assert_eq!(git(Path::new(&case.target.head_repo), &["branch", "--format=%(refname)"]), "refs/heads/topic");
    });
}

#[test]
fn a_moved_remote_refuses_the_push_and_can_be_fetched() {
    isolated(|| {
        let case = Case::new(false, false);
        let tree = case.open();
        commit(&case.other, "c", "remote");
        git(&case.other, &["push", "origin", "HEAD:topic"]);
        let moved = case.remote_tip();
        let note = tree.resolution().unwrap();
        let tip = git(&case.path, &["rev-parse", "HEAD"]);
        assert!(matches!(tree.push_resolution(&note, &tip), Err(GitError::Rejected(_))));
        assert_eq!(case.remote_tip(), moved);
        tree.fetch_resolution(&note).unwrap();
        assert_eq!(git(&case.path, &["rev-parse", "origin/topic"]), moved);
        assert_eq!(tree.resolution(), Some(note));
    });
}
