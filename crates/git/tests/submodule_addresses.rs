//! Addresses in `.gitmodules` that git refuses for submodules. Nothing here allows them, unlike in `submodules.rs`.

use git::{Repo, Stop, Submodule};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

struct World {
    _dir: TempDir,
    root: PathBuf,
    work: PathBuf,
    repo: Repo,
}

#[track_caller]
fn git(dir: &Path, args: &[&str]) -> String {
    let out =
        Command::new("git").current_dir(dir).args(["-c", "protocol.file.allow=always"]).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn set_up(dir: &Path) {
    for (key, value) in [("user.name", "Ann"), ("user.email", "ann@oxel.dev"), ("commit.gpgsign", "false")] {
        git(dir, &["config", key, value]);
    }
}

#[track_caller]
fn commit(dir: &Path, file: &str, text: &str) -> String {
    fs::write(dir.join(file), text).unwrap();
    git(dir, &["add", "-f", file]);
    git(dir, &["commit", "-qm", text]);
    git(dir, &["rev-parse", "HEAD"])
}

/// `lib` with three commits. `work` is a clone of `app`, which names the second one as `deps/lib`, not fetched yet.
fn world() -> (World, [String; 3]) {
    let dir = TempDir::new().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    for name in ["lib", "app"] {
        fs::create_dir(root.join(name)).unwrap();
        git(&root.join(name), &["init", "-qb", "main"]);
        set_up(&root.join(name));
    }
    let lib = root.join("lib");
    let one = commit(&lib, "l.txt", "one");
    let two = commit(&lib, "l.txt", "two");
    let app = root.join("app");
    commit(&app, "a.txt", "app");
    git(&app, &["submodule", "add", "-q", "../lib", "deps/lib"]);
    git(&app, &["commit", "-qm", "with lib"]);
    let three = commit(&lib, "l.txt", "three");
    git(&root, &["clone", "-q", "app", "work"]);
    let work = root.join("work");
    set_up(&work);
    let repo = Repo::open(&work).unwrap();
    (World { _dir: dir, root, work, repo }, [one, two, three])
}

fn only(w: &World) -> Submodule {
    let mut list = w.repo.submodules().unwrap();
    assert_eq!(list.len(), 1);
    list.remove(0)
}

fn update(w: &World, newest: bool) -> git::Result<bool> {
    let list = w.repo.submodules().unwrap();
    w.repo.update_submodules(&list, newest, &Stop::default(), &mut |_| {})
}

#[test]
fn git_still_refuses_folders_and_programs_as_addresses() {
    let (w, _) = world();
    assert!(update(&w, false).is_err());
    assert!(only(&w).present.is_none());

    let ran = w.root.join("ran");
    git(&w.work, &["config", "-f", ".gitmodules", "submodule.deps/lib.url", &format!("ext::touch {}", ran.display())]);
    git(&w.work, &["config", "--remove-section", "submodule.deps/lib"]);
    assert!(update(&w, false).is_err());
    assert!(!ran.exists());
}

#[test]
fn a_present_one_does_not_fetch_from_a_folder_either() {
    let (w, _) = world();
    // As if the user had done it in the terminal.
    git(&w.work, &["submodule", "update", "-q", "--init"]);
    assert!(only(&w).present.is_some());
    assert!(update(&w, true).is_err());
}
