//! Remotes and worktrees, on repositories made for each test.

use git::{GitError, Repo, WorktreeFrom, folder_size, other_protocol};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

struct World {
    _dir: TempDir,
    root: PathBuf,
    repo: Repo,
}

#[track_caller]
fn git(dir: &Path, args: &[&str]) -> String {
    let who = ["-c", "user.name=Test", "-c", "user.email=test@oxel.dev", "-c", "commit.gpgsign=false"];
    let out = Command::new("git").current_dir(dir).args(who).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn commit(dir: &Path, file: &str, text: &str) {
    fs::write(dir.join(file), text).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", file]);
}

/// `server.git` with `main` and `feature`, `other` that somebody else works in, and `clone`.
fn world() -> World {
    let dir = TempDir::new().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    git(&root, &["init", "-q", "--bare", "-b", "main", "server.git"]);
    git(&root, &["clone", "-q", "server.git", "other"]);
    let other = root.join("other");
    git(&other, &["switch", "-qC", "main"]);
    commit(&other, "a.txt", "one\n");
    git(&other, &["push", "-q", "origin", "main", "main:feature"]);
    git(&root, &["clone", "-q", "server.git", "clone"]);
    let clone = root.join("clone");
    git(&clone, &["config", "core.autocrlf", "false"]);
    git(&clone, &["config", "user.name", "Test"]);
    git(&clone, &["config", "user.email", "test@oxel.dev"]);
    World { repo: Repo::open(&clone).unwrap(), root, _dir: dir }
}

impl World {
    fn clone(&self) -> PathBuf {
        self.root.join("clone")
    }

    fn other(&self) -> PathBuf {
        self.root.join("other")
    }

    fn server(&self) -> String {
        self.root.join("server.git").display().to_string()
    }

    fn all(&self) -> (String, String) {
        let mut config: Vec<_> =
            git(&self.clone(), &["config", "--local", "--list"]).lines().map(str::to_owned).collect();
        config.sort();
        let refs = "--format=%(refname) %(objectname) %(symref)";
        (config.join("\n"), git(&self.clone(), &["for-each-ref", refs, "refs/remotes", "refs/heads"]))
    }

    fn names(&self) -> Vec<String> {
        self.repo.remotes().unwrap().into_iter().map(|r| r.name).collect()
    }
}

#[test]
fn a_remote_is_added_changed_and_renamed() {
    let world = world();
    let repo = &world.repo;
    repo.add_remote("upstream", &world.server()).unwrap();
    repo.fetch_all(&mut |_| {}).unwrap();
    assert!(world.all().1.contains("refs/remotes/upstream/feature"));
    assert!(repo.add_remote("upstream", &world.server()).is_err(), "there is one already");

    repo.set_push_url("upstream", Some("git@github.com:acme/rocket.git")).unwrap();
    let find = |name: &str| repo.remotes().unwrap().into_iter().find(|r| r.name == name);
    let upstream = find("upstream").unwrap();
    assert_eq!((upstream.url, upstream.push_url.as_deref()), (world.server(), Some("git@github.com:acme/rocket.git")));
    repo.set_push_url("upstream", None).unwrap();
    repo.set_push_url("upstream", None).unwrap();
    assert_eq!(find("upstream").unwrap().push_url, None);
    assert!(repo.set_push_url("nobody", Some("https://github.com/a/b")).is_err());
    assert!(!git(&world.clone(), &["config", "--local", "--list"]).contains("nobody"), "no half remote is left");

    repo.set_remote_url("upstream", "https://github.com/acme/rocket").unwrap();
    assert_eq!(find("upstream").unwrap().github.as_deref(), Some("acme/rocket"));

    repo.rename_remote("origin", "mine").unwrap();
    assert!(find("origin").is_none() && find("mine").is_some());
    let main = repo.branches().unwrap().into_iter().find(|b| b.name == "main" && b.remote.is_none()).unwrap();
    assert_eq!(main.upstream.as_deref(), Some("mine/main"), "the branch still follows it");
    assert!(repo.rename_remote("mine", "upstream").is_err());
}

#[test]
fn names_and_addresses_never_become_options_or_programs() {
    let world = world();
    let repo = &world.repo;
    let before = world.all();
    let refused = |r: git::Result<()>| assert!(matches!(r, Err(GitError::InvalidInput(_))), "{r:?}");
    refused(repo.add_remote("--mirror=push", "https://github.com/a/b"));
    for address in ["--upload-pack=x", "ext::sh -c whoami", "fd::3", "", "https://host/a\nb"] {
        refused(repo.add_remote("x", address));
        refused(repo.set_remote_url("origin", address));
        refused(repo.set_push_url("origin", Some(address)));
    }
    refused(repo.rename_remote("origin", "-x"));
    refused(repo.rename_remote("-x", "y"));
    refused(repo.remove_remote("--all").map(drop));
    refused(repo.prune_remote("--all").map(drop));
    refused(repo.gone_branches("-n").map(drop));
    let folder = world.root.join("new");
    refused(repo.add_worktree(&folder, &WorktreeFrom::Branch("--force".into())));
    refused(repo.add_worktree(&folder, &WorktreeFrom::NewBranch { name: "-f".into(), start: None }));
    refused(repo.add_worktree(&folder, &WorktreeFrom::NewBranch { name: "x".into(), start: Some("--lock".into()) }));
    refused(repo.add_worktree("-relative", &WorktreeFrom::Branch("feature".into())));
    assert_eq!(world.all(), before);
    assert!(!folder.exists());
}

#[test]
fn a_removed_remote_comes_back_whole() {
    let world = world();
    let (repo, clone) = (&world.repo, world.clone());
    git(&clone, &["switch", "-q", "feature"]);
    git(&clone, &["config", "branch.feature.rebase", "true"]);
    git(&clone, &["config", "remote.pushDefault", "origin"]);
    git(&clone, &["config", "branch.main.pushRemote", "origin"]);
    // Names that begin the same aren't this one's.
    repo.add_remote("origin.old", &world.server()).unwrap();
    repo.fetch("origin.old", &mut |_| {}).unwrap();
    let before = world.all();

    let removed = repo.remove_remote("origin").unwrap();
    assert_eq!(world.names(), ["origin.old"]);
    assert_eq!(removed.branches(), ["feature", "main"]);
    let mut followers = removed.followers();
    followers.sort();
    assert_eq!(followers, ["feature", "main"]);
    assert!(!world.all().1.contains("refs/remotes/origin/"));

    repo.restore_remote(&removed).unwrap();
    assert_eq!(world.all(), before);
    assert!(matches!(repo.restore_remote(&removed), Err(GitError::UndoBlocked(_))), "only once");
    assert_eq!(world.all(), before);
}

#[test]
fn bringing_a_remote_back_leaves_what_was_set_since() {
    let world = world();
    let repo = &world.repo;
    repo.add_remote("second", &world.server()).unwrap();
    repo.fetch("second", &mut |_| {}).unwrap();
    let removed = repo.remove_remote("origin").unwrap();
    repo.set_upstream("main", Some("second/feature")).unwrap();
    repo.restore_remote(&removed).unwrap();
    let main = repo.branches().unwrap().into_iter().find(|b| b.name == "main" && b.remote.is_none()).unwrap();
    assert_eq!(main.upstream.as_deref(), Some("second/feature"));
    assert!(world.names().contains(&"origin".to_owned()));
    assert!(repo.remove_remote("nobody").is_err());
}

#[test]
fn pruning_forgets_only_what_is_gone_and_can_be_undone() {
    let world = world();
    let repo = &world.repo;
    assert!(repo.gone_branches("origin").unwrap().is_empty());
    assert!(repo.prune_remote("origin").unwrap().branches().is_empty());
    git(&world.other(), &["push", "-q", "origin", ":feature"]);
    let before = world.all();
    assert_eq!(repo.gone_branches("origin").unwrap(), ["feature"]);
    assert_eq!(world.all(), before, "asking changes nothing");
    let removed = repo.prune_remote("origin").unwrap();
    assert_eq!(removed.branches(), ["feature"]);
    assert!(!world.all().1.contains("origin/feature"));
    repo.restore_remote(&removed).unwrap();
    assert_eq!(world.all(), before);
}

#[test]
fn https_and_ssh() {
    let (web, ssh) = ("https://github.com/acme/rocket.git", "git@github.com:acme/rocket.git");
    assert_eq!(other_protocol(web).as_deref(), Some(ssh));
    assert_eq!(other_protocol("https://ana:s3cret@github.com/acme/rocket").as_deref(), Some(ssh));
    assert_eq!(other_protocol(ssh).as_deref(), Some(web));
    assert_eq!(other_protocol("ssh://git@github.com/acme/rocket.git").as_deref(), Some(web));
    assert_eq!(other_protocol("https://gitlab.com/acme/rocket"), None);
}

#[test]
fn fetching_quietly_moves_only_branches_of_remotes() {
    let world = world();
    let (repo, clone) = (&world.repo, world.clone());
    fs::write(clone.join("a.txt"), "mine\n").unwrap();
    fs::write(clone.join("new.txt"), "new\n").unwrap();
    git(&clone, &["add", "new.txt"]);
    git(&clone, &["branch", "feature", "origin/feature"]);
    commit(&world.other(), "b.txt", "two\n");
    git(&world.other(), &["push", "-q", "origin", "main", "main:feature"]);
    // Would overwrite local branches.
    repo.add_remote("mirror", &world.server()).unwrap();
    git(&clone, &["config", "remote.mirror.fetch", "+refs/heads/*:refs/heads/*"]);
    // Nobody is there.
    repo.add_remote("gone", &world.root.join("nowhere").display().to_string()).unwrap();
    git(&clone, &["remote", "add", "skipped", "/nowhere"]);
    git(&clone, &["config", "remote.skipped.skipFetchAll", "true"]);
    let locals = git(&clone, &["for-each-ref", "refs/heads"]);
    let status = repo.status().unwrap();

    let done = repo.fetch_quietly().unwrap();
    assert_eq!(done.fetched, ["origin"]);
    assert_eq!(done.failed.len(), 1, "{done:?}");
    assert_eq!(done.failed[0].0, "gone");

    assert_eq!(git(&clone, &["for-each-ref", "refs/heads"]), locals);
    assert_eq!(fs::read_to_string(clone.join("a.txt")).unwrap(), "mine\n");
    let after = repo.status().unwrap();
    assert_eq!((after.files, after.head.behind), (status.files, 1));
    assert!(!clone.join(".git/FETCH_HEAD").exists(), "a fetch in the terminal keeps its own");
    let branches = repo.branches().unwrap();
    let feature = branches.iter().find(|b| b.name == "feature" && b.remote.is_none()).unwrap();
    assert_eq!((feature.ahead, feature.behind), (0, 1), "a branch that isn't checked out says so too");
}

#[cfg(unix)]
#[test]
fn fetching_quietly_never_asks() {
    let world = world();
    let (repo, clone) = (&world.repo, world.clone());
    // A server that wants a password.
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/a/b.git", server.local_addr().unwrap());
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let answer = "HTTP/1.1 401 No\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(answer.as_bytes());
        }
    });
    let asked = world.root.join("asked");
    let ask = world.root.join("ask.sh");
    fs::write(&ask, format!("#!/bin/sh\ntouch '{}'\necho x\n", asked.display())).unwrap();
    Command::new("chmod").arg("+x").arg(&ask).status().unwrap();
    git(&clone, &["config", "core.askPass", ask.to_str().unwrap()]);
    git(&clone, &["config", "credential.helper", ""]);
    git(&clone, &["remote", "set-url", "origin", &address]);
    let done = repo.fetch_quietly().unwrap();
    assert_eq!(done.needs_you, ["origin"], "{done:?}");
    assert!(!asked.exists(), "the program for passwords was started");

    // Another program for ssh might ask, so it isn't started.
    git(&clone, &["config", "core.sshCommand", ask.to_str().unwrap()]);
    git(&clone, &["remote", "set-url", "origin", "git@localhost:a/b.git"]);
    assert_eq!(repo.fetch_quietly().unwrap().needs_you, ["origin"]);
    assert!(!asked.exists());
}

#[test]
fn worktrees_from_branches() {
    let world = world();
    let repo = &world.repo;
    let first_name = if cfg!(unix) { "one\nline" } else { "one space" };
    let (one, two) = (world.root.join(first_name), world.root.join("two"));
    repo.add_worktree(&one, &WorktreeFrom::Branch("feature".into())).unwrap();
    let start = Some("origin/main".into());
    repo.add_worktree(&two, &WorktreeFrom::NewBranch { name: "idea".into(), start }).unwrap();
    let trees = repo.worktrees().unwrap();
    let shown: Vec<_> = trees.iter().map(|w| (w.path.clone(), w.branch.as_deref(), w.main)).collect();
    let want = [(world.clone(), Some("main"), true), (one.clone(), Some("feature"), false), (two, Some("idea"), false)];
    assert_eq!(shown, want);
    let again = repo.add_worktree(world.root.join("three"), &WorktreeFrom::Branch("feature".into()));
    assert!(again.is_err(), "it's open in another one");
    assert!(folder_size(&one) > 0);

    repo.lock_worktree(&one, "on a disk").unwrap();
    let locked = &repo.worktrees().unwrap()[1];
    assert_eq!((locked.locked, locked.lock_reason.as_deref()), (true, Some("on a disk")));
    assert!(repo.remove_worktree(&one, true).is_err(), "locked");
    fs::remove_dir_all(&one).unwrap();
    repo.prune_worktrees().unwrap();
    assert_eq!(repo.worktrees().unwrap().len(), 3, "a locked one isn't forgotten");
    repo.unlock_worktree(&one).unwrap();
    assert!(repo.worktrees().unwrap()[1].prunable.is_some());
    repo.prune_worktrees().unwrap();
    assert_eq!(repo.worktrees().unwrap().len(), 2);
}

#[test]
fn a_pull_request_in_a_folder_of_its_own() {
    let world = world();
    let (repo, other) = (&world.repo, world.other());
    git(&other, &["switch", "-qc", "fix"]);
    commit(&other, "fix.txt", "fix\n");
    git(&other, &["push", "-q", "origin", "fix", "fix:refs/pull/7/head", "fix:refs/pull/8/head"]);
    fs::write(world.clone().join("a.txt"), "mine\n").unwrap();
    let status = repo.status().unwrap();

    let pull = |number, head: Option<&str>| WorktreeFrom::Pull {
        remote: "origin".into(),
        number,
        head: head.map(str::to_owned),
    };
    let (seven, eight) = (world.root.join("seven"), world.root.join("eight"));
    repo.add_worktree(&seven, &pull(7, Some("fix"))).unwrap();
    repo.add_worktree(&eight, &pull(8, None)).unwrap();
    assert!(seven.join("fix.txt").exists() && eight.join("fix.txt").exists());
    let mut branches: Vec<_> = repo.worktrees().unwrap().into_iter().filter_map(|w| w.branch).collect();
    branches.sort();
    assert_eq!(branches, ["fix", "main", "pr/8"]);
    assert_eq!(repo.status().unwrap(), status, "the present folder stays as it was");

    let nine = world.root.join("nine");
    assert!(repo.add_worktree(&nine, &pull(9, None)).is_err());
    assert!(!nine.exists(), "nothing half is left");
    assert_eq!(repo.worktrees().unwrap().len(), 3);
    // A folder with something in it is never touched.
    fs::create_dir(&nine).unwrap();
    fs::write(nine.join("mine"), "x").unwrap();
    assert!(repo.add_worktree(&nine, &pull(8, None)).is_err());
    assert!(nine.join("mine").exists());
}

#[test]
fn removing_a_worktree_with_changes_asks_and_can_be_undone() {
    let world = world();
    let repo = &world.repo;
    let folder = world.root.join("side");
    commit(&world.clone(), ".gitignore", "*.log\n");
    repo.add_worktree(&folder, &WorktreeFrom::NewBranch { name: "side".into(), start: None }).unwrap();
    assert!(repo.remove_worktree(world.clone(), true).is_err(), "the repository itself");
    assert!(Repo::open(&folder).unwrap().remove_worktree(&folder, true).is_err(), "not from within");

    fs::write(folder.join("a.txt"), "changed\n").unwrap();
    fs::write(folder.join("new.txt"), "new\n").unwrap();
    fs::write(folder.join("x.log"), "log\n").unwrap();
    let unsaved = Repo::open(&folder).unwrap().unsaved().unwrap();
    let mut files = unsaved.files.clone();
    files.sort();
    assert_eq!((files, unsaved.ignored.clone()), (vec!["a.txt".into(), "new.txt".into()], vec!["x.log".into()]));
    let refused = repo.remove_worktree(&folder, false).unwrap_err().to_string();
    assert!(refused.contains("a.txt") && folder.join("new.txt").exists(), "{refused}");

    let removed = repo.remove_worktree(&folder, true).unwrap();
    assert!(!folder.exists());
    assert_eq!(repo.worktrees().unwrap().len(), 1);
    repo.restore_worktree(&removed).unwrap();
    assert_eq!(fs::read_to_string(folder.join("a.txt")).unwrap(), "changed\n");
    assert_eq!(fs::read_to_string(folder.join("new.txt")).unwrap(), "new\n");
    assert_eq!(Repo::open(&folder).unwrap().head().unwrap().branch.as_deref(), Some("side"));
    assert!(matches!(repo.restore_worktree(&removed), Err(GitError::UndoBlocked(_))));

    // The branch went on in the meantime: bringing the old files back would undo that work.
    let removed = repo.remove_worktree(&folder, true).unwrap();
    git(&world.clone(), &["branch", "-f", "side", "origin/feature"]);
    assert!(matches!(repo.restore_worktree(&removed), Err(GitError::UndoBlocked(_))));
    assert!(!folder.exists());
}

#[test]
fn commits_on_no_branch_count_as_unsaved() {
    let world = world();
    let repo = &world.repo;
    let folder = world.root.join("loose");
    repo.add_worktree(&folder, &WorktreeFrom::NewBranch { name: "loose".into(), start: None }).unwrap();
    assert!(!Repo::open(&folder).unwrap().unsaved().unwrap().any());
    git(&folder, &["switch", "-q", "--detach"]);
    commit(&folder, "c.txt", "c\n");
    let there = Repo::open(&folder).unwrap();
    assert_eq!(there.unsaved().unwrap().commits, 1);
    let oid = there.head().unwrap().oid;
    assert!(repo.remove_worktree(&folder, false).is_err());
    let removed = repo.remove_worktree(&folder, true).unwrap();
    repo.restore_worktree(&removed).unwrap();
    assert_eq!(Repo::open(&folder).unwrap().head().unwrap().oid, oid);

    // Clean ones go without asking.
    git(&folder, &["switch", "-q", "loose"]);
    let removed = repo.remove_worktree(&folder, false).unwrap();
    repo.restore_worktree(&removed).unwrap();
    assert!(folder.join("a.txt").exists());
}
