//! Clones that hold a part, settings of one clone, and what goes to the Trash. On repositories made for each test.

use git::{CloneOptions, HookState, Ignore, IgnoreFor, OnlyHere, PullWay, Repo};
use std::fs;
use std::io;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

struct World {
    _dir: TempDir,
    root: PathBuf,
}

#[track_caller]
fn git(dir: &Path, args: &[&str]) -> String {
    let who = ["-c", "user.name=Test", "-c", "user.email=test@oxel.dev", "-c", "commit.gpgsign=false"];
    let out = Command::new("git").current_dir(dir).args(who).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn write(dir: &Path, file: &str, text: &str) {
    let path = dir.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// `server.git` with three commits on `main` and a branch `feature`, and `work`, a clone of it.
fn world() -> World {
    let dir = TempDir::new().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    git(&root, &["init", "-q", "--bare", "-b", "main", "server.git"]);
    // As on GitHub: without these a clone gets everything after all.
    git(&root.join("server.git"), &["config", "uploadpack.allowFilter", "true"]);
    git(&root.join("server.git"), &["config", "uploadpack.allowAnySHA1InWant", "true"]);
    git(&root, &["clone", "-q", "server.git", "work"]);
    let work = root.join("work");
    git(&work, &["switch", "-qC", "main"]);
    for (n, file) in ["top.txt", "docs/guide.md", "crates/ui/lib.rs"].into_iter().enumerate() {
        write(&work, file, &format!("{n}\n"));
        write(&work, "same.txt", &format!("version {n}\n"));
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-qm", file]);
    }
    write(&work, "crates/git/lib.rs", "git\n");
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-qm", "last"]);
    git(&work, &["push", "-qu", "origin", "main"]);
    git(&work, &["push", "-q", "origin", "main~1:refs/heads/feature"]);
    git(&work, &["fetch", "-q"]);
    World { root, _dir: dir }
}

impl World {
    fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    fn repo(&self) -> Repo {
        Repo::open(self.work()).unwrap()
    }

    fn clone(&self, name: &str, options: CloneOptions) -> Repo {
        // git leaves nothing out when it copies from a plain path.
        let path = self.root.join("server.git").display().to_string().replace('\\', "/");
        let url = format!("file:///{}", path.trim_start_matches('/'));
        Repo::clone_with(&url, self.root.join(name), &options, &mut |_| {}).unwrap()
    }

    /// Stands in for the Trash: a folder that keeps the names.
    fn trash(&self) -> impl Fn(&Path) -> io::Result<PathBuf> + use<> {
        let bin = self.root.join("trash");
        fs::create_dir_all(&bin).unwrap();
        move |path| {
            let to = bin.join(path.file_name().unwrap());
            fs::rename(path, &to).map(|()| to)
        }
    }
}

#[test]
fn a_clone_without_history_gets_it_later() {
    let w = world();
    let repo = w.clone("shallow", CloneOptions { no_history: true, ..Default::default() });
    assert!(repo.extent().unwrap().no_history);
    assert_eq!(git(repo.path(), &["rev-list", "--count", "HEAD"]), "1");
    assert!(git(repo.path(), &["branch", "-r"]).contains("origin/feature"), "the other branches are there");
    repo.fetch_history("origin", &mut |_| {}).unwrap();
    assert!(!repo.extent().unwrap().no_history);
    assert_eq!(git(repo.path(), &["rev-list", "--count", "HEAD"]), "4");
}

#[test]
fn contents_that_were_left_out_come_when_they_are_read() {
    let w = world();
    let repo = w.clone("partial", CloneOptions { no_contents: true, ..Default::default() });
    let extent = repo.extent().unwrap();
    assert!(extent.no_contents && !extent.no_history && extent.folders.is_none());
    let missing = || git(repo.path(), &["rev-list", "--objects", "--all", "--missing=print"]).matches('?').count();
    let before = missing();
    assert!(before > 0, "the server left nothing out");
    assert_eq!(repo.blob("HEAD~2", "same.txt").unwrap(), b"version 1\n");
    assert_eq!(missing(), before - 1);
}

#[test]
fn only_some_folders_are_on_the_disk() {
    let w = world();
    let repo = w.clone("sparse", CloneOptions { folders: vec!["crates/ui".into()], ..Default::default() });
    let has = |path: &str| repo.path().join(path).exists();
    assert!(has("top.txt") && has("crates/ui/lib.rs") && !has("crates/git") && !has("docs"));
    assert_eq!(repo.extent().unwrap().folders, Some(vec!["crates/ui".to_string()]));
    assert_eq!(repo.top_folders().unwrap(), ["crates", "docs"]);
    assert!(repo.status().unwrap().files.is_empty(), "what isn't on the disk isn't deleted");
    repo.set_folders(&["docs".into()]).unwrap();
    assert!(has("docs/guide.md") && !has("crates"));
    repo.set_folders(&[]).unwrap();
    assert!(has("docs/guide.md") && has("crates/git/lib.rs"));
    assert_eq!(repo.extent().unwrap().folders, None);
}

#[test]
fn a_folder_with_ignored_files_does_not_go() {
    let w = world();
    let repo = w.repo();
    write(repo.path(), ".git/info/exclude", ".env\n");
    write(repo.path(), "crates/git/.env", "KEY=1\n");
    let why = repo.set_folders(&["docs".into()]).unwrap_err().to_string();
    assert!(why.contains("crates/git/.env"), "{why}");
    assert!(repo.path().join("crates/git/.env").exists() && repo.path().join("crates/ui/lib.rs").exists());
    assert_eq!(repo.extent().unwrap().folders, None);
    repo.set_folders(&["crates/git".into()]).unwrap();
    assert!(repo.path().join("crates/git/.env").exists() && !repo.path().join("docs").exists());
}

#[test]
fn a_changed_file_stays_when_its_folder_goes() {
    let w = world();
    let repo = w.repo();
    write(repo.path(), "docs/guide.md", "mine\n");
    write(repo.path(), "docs/new.md", "new\n");
    let _ = repo.set_folders(&["crates".into()]);
    assert_eq!(fs::read_to_string(repo.path().join("docs/guide.md")).unwrap(), "mine\n");
    assert_eq!(fs::read_to_string(repo.path().join("docs/new.md")).unwrap(), "new\n");
}

#[test]
fn who_commits_here() {
    let w = world();
    let repo = w.repo();
    repo.set_identity(Some(" Mona "), Some("mona@oxel.dev")).unwrap();
    let who = repo.identity().unwrap();
    assert_eq!((who.own_name.as_deref(), who.own_email.as_deref()), (Some("Mona"), Some("mona@oxel.dev")));
    assert!(repo.set_identity(Some("Mona <x>"), None).is_err());
    repo.set_identity(None, Some("")).unwrap();
    let who = repo.identity().unwrap();
    assert_eq!((who.own_name, who.own_email), (None, None));
}

#[test]
fn how_pull_works_here() {
    let repo = &world_repo();
    assert_eq!(repo.1.pull_way().unwrap(), None);
    for way in [Some(PullWay::Rebase), Some(PullWay::FastForward), Some(PullWay::Merge), None] {
        repo.1.set_pull_way(way).unwrap();
        assert_eq!(repo.1.pull_way().unwrap(), way);
    }
}

fn world_repo() -> (World, Repo) {
    let w = world();
    let repo = w.repo();
    (w, repo)
}

#[test]
fn a_hook_runs_only_after_it_was_switched_on() {
    let (_w, repo) = world_repo();
    let _ = fs::remove_dir_all(repo.path().join(".git/hooks"));
    // The user's own setting must not decide this.
    git(repo.path(), &["config", "core.hooksPath", ".git/hooks"]);
    let state = || repo.hooks().unwrap().list.into_iter().find(|h| h.name == "pre-commit").map(|h| h.state);
    assert_eq!(state(), None);
    let path = repo.new_hook("pre-commit").unwrap();
    assert_eq!(state(), Some(HookState::Off));
    assert!(repo.new_hook("pre-commit").is_err(), "an existing one is never written over");
    let text = b"#!/bin/sh\ntouch ran\n";
    fs::write(&path, text).unwrap();
    git(repo.path(), &["commit", "-q", "--allow-empty", "-m", "off"]);
    assert!(!repo.path().join("ran").exists());

    assert!(repo.switch_hook_on("pre-commit", b"something else").is_err());
    assert_eq!(state(), Some(HookState::Off));
    repo.switch_hook_on("pre-commit", text).unwrap();
    assert_eq!(state(), Some(HookState::On));
    git(repo.path(), &["commit", "-q", "--allow-empty", "-m", "on"]);
    assert!(repo.path().join("ran").exists());
    repo.switch_hook_off("pre-commit").unwrap();
    assert_eq!(state(), Some(HookState::Off));
    assert_eq!(fs::read(&path).unwrap(), text);
    assert!(repo.new_hook("../../evil").is_err());
}

#[cfg(unix)]
#[test]
fn a_clone_behind_a_link_gets_its_first_hook() {
    let w = world();
    fs::remove_dir_all(w.work().join(".git/hooks")).unwrap();
    let link = w.root.join("link");
    std::os::unix::fs::symlink(w.work(), &link).unwrap();
    git(&link, &["config", "core.hooksPath", link.join(".git/hooks").to_str().unwrap()]);
    let repo = w.repo();
    assert!(!repo.hooks().unwrap().shared);
    repo.new_hook("pre-commit").unwrap();
}

#[test]
fn hooks_of_several_repositories_are_only_shown() {
    let (w, repo) = world_repo();
    let shared = w.root.join("hooks");
    write(&w.root, "hooks/pre-push", "#!/bin/sh\n");
    git(repo.path(), &["config", "core.hooksPath", shared.to_str().unwrap()]);
    assert!(repo.hooks().unwrap().shared);
    assert!(repo.switch_hook_on("pre-push", b"#!/bin/sh\n").is_err());
    assert!(repo.new_hook("pre-commit").is_err());
    #[cfg(unix)]
    assert_eq!(fs::metadata(shared.join("pre-push")).unwrap().permissions().mode() & 0o111, 0);
}

#[cfg(unix)]
#[test]
fn a_linked_hook_is_left_alone() {
    let (w, repo) = world_repo();
    git(repo.path(), &["config", "core.hooksPath", ".git/hooks"]);
    write(&w.root, "real.sh", "#!/bin/sh\n");
    fs::create_dir_all(repo.path().join(".git/hooks")).unwrap();
    std::os::unix::fs::symlink(w.root.join("real.sh"), repo.path().join(".git/hooks/pre-push")).unwrap();
    assert!(repo.switch_hook_on("pre-push", b"#!/bin/sh\n").is_err());
    assert_eq!(fs::metadata(w.root.join("real.sh")).unwrap().permissions().mode() & 0o111, 0);
}

#[test]
fn ignoring_a_file_an_ending_and_a_folder() {
    let (_w, repo) = world_repo();
    // Windows has no such last two.
    let odd = ["build/a [1].log", "notes/#draft!.txt", "end ", "star*.md"];
    let odd = if cfg!(windows) { &odd[..2] } else { &odd[..] };
    let plain = ["starfish.md", "deep/x.log", "deep/keep.txt"];
    odd.iter().chain(&plain).for_each(|file| write(repo.path(), file, "x"));
    let left = || repo.untracked().unwrap().into_iter().map(|f| f.path).collect::<Vec<_>>();
    for &file in odd {
        repo.ignore(&Ignore::File(file.into()), IgnoreFor::Me).unwrap();
        assert!(!left().contains(&file.to_string()), "{file}");
    }
    assert_eq!(left(), ["deep/keep.txt", "deep/x.log", "starfish.md"]);
    assert!(!repo.path().join(".gitignore").exists());

    // No line break at the end must not join two lines.
    fs::write(repo.path().join(".gitignore"), "target").unwrap();
    assert_eq!(repo.ignore(&Ignore::Ending("deep/x.log".into()), IgnoreFor::Everyone).unwrap(), "*.log");
    repo.ignore(&Ignore::Ending("other.log".into()), IgnoreFor::Everyone).unwrap();
    assert_eq!(fs::read_to_string(repo.path().join(".gitignore")).unwrap(), "target\n*.log\n");
    repo.ignore(&Ignore::Folder("deep/".into()), IgnoreFor::Me).unwrap();
    assert_eq!(left(), [".gitignore", "starfish.md"]);

    assert!(repo.ignore(&Ignore::File("top.txt".into()), IgnoreFor::Me).is_err(), "git has it");
    assert!(repo.ignore(&Ignore::Ending(".env".into()), IgnoreFor::Me).is_err());
    assert!(repo.ignore(&Ignore::File("a\nb".into()), IgnoreFor::Me).is_err());
}

#[test]
fn only_what_is_picked_goes_to_the_trash() {
    let (w, repo) = world_repo();
    write(repo.path(), ".git/info/exclude", "*.env\n");
    for file in ["a.tmp", "keep.tmp", "whole/one", "whole/in/two", "part/one", "part/two", "secret/x", "secret/my.env"]
    {
        write(repo.path(), file, "x");
    }
    fs::create_dir(repo.path().join("inner")).unwrap();
    git(&repo.path().join("inner"), &["init", "-q"]);
    write(repo.path(), "inner/mine", "x");
    let listed = repo.untracked().unwrap();
    assert!(listed.iter().any(|f| f.path == "inner/" && f.is_repository() && f.size > 0));
    assert!(!listed.iter().any(|f| f.path.ends_with(".env")));

    let picked = ["a.tmp", "whole/one", "whole/in/two", "part/one", "secret/x", "top.txt"].map(String::from);
    let trash = w.trash();
    let cleaned = repo.clean(&picked, &trash).unwrap();
    let mut gone: Vec<_> = cleaned.gone.iter().map(|(from, _)| from.strip_prefix(repo.path()).unwrap()).collect();
    gone.sort();
    assert_eq!(gone, ["a.tmp", "part/one", "secret/x", "whole"].map(Path::new));
    assert_eq!(cleaned.failed.len(), 1, "a file that git has is refused");
    for file in ["keep.tmp", "part/two", "secret/my.env", "top.txt", "inner/mine"] {
        assert!(repo.path().join(file).exists(), "{file}");
    }
    assert!(cleaned.gone.iter().all(|(_, to)| to.exists()));

    let refused = repo.clean(&["keep.tmp".into()], &|_| Err(io::Error::other("the Trash is full"))).unwrap();
    assert!(refused.gone.is_empty() && refused.failed[0].1.contains("full"));
    assert!(repo.path().join("keep.tmp").exists());
}

#[test]
fn a_clone_goes_only_with_what_was_named() {
    let (w, repo) = world_repo();
    assert_eq!(repo.only_here().unwrap(), OnlyHere::default());
    git(repo.path(), &["switch", "-qc", "idea"]);
    for n in 0..2 {
        git(repo.path(), &["commit", "-q", "--allow-empty", "-m", &n.to_string()]);
    }
    git(repo.path(), &["tag", "v1"]);
    write(repo.path(), "top.txt", "stashed\n");
    git(repo.path(), &["stash", "-q"]);
    write(repo.path(), "new.txt", "x");
    git(repo.path(), &["switch", "-q", "--detach"]);
    git(repo.path(), &["commit", "-q", "--allow-empty", "-m", "on no branch"]);
    let here = repo.only_here().unwrap();
    assert_eq!(here.branches, [("idea".to_string(), 2), (String::new(), 1)]);
    assert_eq!((here.tags.clone(), here.stashes, here.files.clone()), (vec!["v1".into()], 1, vec!["new.txt".into()]));
    assert!(here.any());

    let trash = w.trash();
    write(repo.path(), "later.txt", "x");
    assert!(repo.trash_clone(&here, &trash).unwrap_err().to_string().contains("changed"));
    assert!(repo.path().exists());
    let to = repo.trash_clone(&repo.only_here().unwrap(), &trash).unwrap();
    assert!(!repo.path().exists() && to.join(".git").exists() && to.join("later.txt").exists());
}

#[test]
fn a_clone_that_others_need_stays() {
    let (w, repo) = world_repo();
    git(repo.path(), &["worktree", "add", "-q", "../tree", "-b", "tree"]);
    let trash = w.trash();
    let here = repo.only_here().unwrap();
    assert_eq!(here.worktrees, [w.root.join("tree")]);
    assert!(repo.trash_clone(&here, &trash).is_err());
    let tree = Repo::open(w.root.join("tree")).unwrap();
    assert!(tree.trash_clone(&tree.only_here().unwrap(), &trash).is_err());
    assert!(repo.path().exists() && tree.path().exists());
}

#[test]
fn a_folder_becomes_a_repository() {
    let w = world();
    let folder = w.root.join("notes");
    write(&folder, "a.txt", "mine\n");
    assert!(Repo::init_on(&folder, "bad..name").is_err());
    assert!(!folder.join(".git").exists());
    let repo = Repo::init_on(&folder, "trunk").unwrap();
    assert_eq!(repo.head().unwrap().branch.as_deref(), Some("trunk"));
    assert_eq!(fs::read_to_string(folder.join("a.txt")).unwrap(), "mine\n");
    let here = repo.only_here().unwrap();
    assert_eq!((here.files, here.branches), (vec!["a.txt".into()], vec![]));
    // The disk that the home folder is on. Windows may run this on another one.
    let disk = std::env::home_dir().unwrap().ancestors().last().unwrap().to_path_buf();
    for taken in [folder, w.work().join("docs"), disk] {
        assert!(Repo::init_on(&taken, "main").is_err(), "{}", taken.display());
    }
    assert!(!w.work().join("docs/.git").exists());
}
