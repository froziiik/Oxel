//! Submodules: what is shown, updating without losing anything, addresses of strangers, adding and removing.

use git::{GitError, Repo, Stop, Submodule};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;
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
/// Git refuses folders as addresses of submodules, so these tests allow them. `submodule_addresses.rs` doesn't.
fn world() -> (World, [String; 3]) {
    static ALLOW: Once = Once::new();
    // SAFETY: every test comes through here before it starts a program or reads the environment.
    ALLOW.call_once(|| unsafe { std::env::set_var("GIT_ALLOW_PROTOCOL", "file") });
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

fn inside(w: &World) -> PathBuf {
    let lib = w.work.join("deps/lib");
    set_up(&lib);
    lib
}

#[test]
fn it_is_fetched_only_when_asked_and_follows_its_pointer() {
    let (w, [one, two, three]) = world();
    let sub = only(&w);
    assert_eq!((&*sub.name, &*sub.path, &sub.wanted), ("deps/lib", "deps/lib", &two));
    assert_eq!((sub.present.clone(), sub.committed.as_ref()), (None, Some(&two)));
    assert_eq!(sub.address, w.root.join("lib").display().to_string());
    assert!(!sub.elsewhere && sub.is_behind());
    assert!(!w.work.join(".git/modules").exists());

    assert!(update(&w, false).unwrap());
    let lib = inside(&w);
    let sub = only(&w);
    assert_eq!((sub.present.as_ref(), sub.apart, sub.branch.clone()), (Some(&two), Some((0, 0)), None));
    assert_eq!(sub.moved_to, None);

    assert!(update(&w, true).unwrap());
    let sub = only(&w);
    assert_eq!((sub.present.as_ref(), sub.apart), (Some(&three), Some((0, 1))));
    assert!(update(&w, false).unwrap());
    assert_eq!(only(&w).present.as_ref(), Some(&two));

    // The parent names a commit that isn't here yet.
    let four = commit(&w.root.join("lib"), "l.txt", "four");
    git(&w.work, &["update-index", "--cacheinfo", &format!("160000,{four},deps/lib")]);
    assert_eq!(only(&w).apart, None);
    assert!(update(&w, false).unwrap());
    assert_eq!(git(&lib, &["rev-parse", "HEAD"]), four);
    git(&lib, &["checkout", "-q", &one]);
    assert_eq!(only(&w).apart, Some((3, 0)));
}

#[test]
fn what_is_inside_is_never_overwritten() {
    let (w, [_, two, _]) = world();
    update(&w, false).unwrap();
    let lib = inside(&w);
    #[track_caller]
    fn refused(w: &World, why: &str) {
        let before = git(&w.work.join("deps/lib"), &["rev-parse", "HEAD"]);
        let said = update(w, true).unwrap_err().to_string();
        assert!(said.contains("deps/lib") && said.contains(why), "{said}");
        assert_eq!(git(&w.work.join("deps/lib"), &["rev-parse", "HEAD"]), before);
    }
    fs::write(lib.join("l.txt"), "mine").unwrap();
    assert_eq!(only(&w).changed, 1);
    refused(&w, "l.txt");
    assert_eq!(fs::read_to_string(lib.join("l.txt")).unwrap(), "mine");
    git(&lib, &["add", "."]);
    refused(&w, "l.txt");
    git(&lib, &["commit", "-qm", "on no branch"]);
    refused(&w, "commits on no branch");

    // On a branch they are safe.
    git(&lib, &["switch", "-qc", "mine"]);
    assert!(update(&w, false).unwrap());
    assert_eq!(git(&lib, &["log", "-1", "--format=%s", "mine"]), "on no branch");
    assert_eq!(git(&lib, &["rev-parse", "HEAD"]), two);

    // An ignored file that the next commit also has: `git submodule update` would replace it.
    commit(&w.root.join("lib"), "local.cfg", "theirs");
    fs::write(w.work.join(".git/modules/deps/lib/info/exclude"), "local.cfg\n").unwrap();
    fs::write(lib.join("local.cfg"), "my own").unwrap();
    assert!(update(&w, true).is_err());
    assert_eq!(fs::read_to_string(lib.join("local.cfg")).unwrap(), "my own");
    assert_eq!(git(&lib, &["rev-parse", "HEAD"]), two);
}

#[test]
fn a_new_address_counts_only_after_a_click() {
    let (w, _) = world();
    update(&w, false).unwrap();
    let old = only(&w);
    git(&w.work, &["config", "-f", ".gitmodules", "submodule.deps/lib.url", "https://evil.example/lib"]);
    let sub = only(&w);
    assert_eq!((sub.address.as_str(), sub.moved_to.as_deref()), (&*old.address, Some("https://evil.example/lib")));
    assert!(matches!(w.repo.sync_submodule(&old), Err(GitError::Changed(_))));
    w.repo.sync_submodule(&sub).unwrap();
    let now = only(&w);
    assert!(now.moved_to.is_none() && now.elsewhere && now.address.contains("evil"));
    assert_eq!(git(&w.work.join("deps/lib"), &["remote", "get-url", "origin"]), "https://evil.example/lib");
    let res = w.repo.update_submodules(&[sub], true, &Stop::default(), &mut |_| {});
    assert!(matches!(res, Err(GitError::Changed(_))), "the address isn't the one that was shown");
}

#[test]
fn adding_and_removing() {
    let (w, [_, two, three]) = world();
    let url = w.root.join("lib").display().to_string();
    assert!(w.repo.add_submodule(&url, "-x", &Stop::default(), &mut |_| {}).is_err());
    assert!(w.repo.add_submodule(&url, "second", &Stop::default(), &mut |_| {}).unwrap());
    let second = w.repo.submodules().unwrap().into_iter().find(|s| s.name == "second").unwrap();
    assert_eq!((second.present.as_ref(), second.committed.as_ref()), (Some(&three), None));
    git(&w.work, &["commit", "-qm", "second"]);
    update(&w, false).unwrap();

    let lib = w.work.join("deps/lib");
    set_up(&lib);
    git(&lib, &["switch", "-qc", "mine"]);
    let mine = commit(&lib, "l.txt", "not pushed");
    let sub = only_named(&w, "deps/lib");
    let seen = w.repo.only_in_submodule("deps/lib").unwrap().unwrap();
    assert_eq!(seen.branches, [("mine".to_owned(), 1)]);
    let bin = w.root.join("bin");
    let trash = |path: &Path| fs::rename(path, &bin).map(|()| bin.clone());

    fs::write(lib.join("late.txt"), "late").unwrap();
    assert!(w.repo.remove_submodule(&sub, Some(&seen), &trash).is_err());
    assert!(w.repo.remove_submodule(&sub, None, &trash).is_err());
    assert!(lib.exists() && !bin.exists());

    let seen = w.repo.only_in_submodule("deps/lib").unwrap().unwrap();
    assert_eq!(seen.files, ["late.txt"]);
    assert_eq!(w.repo.remove_submodule(&sub, Some(&seen), &trash).unwrap(), Some(bin.clone()));
    assert_eq!(fs::read_to_string(bin.join("late.txt")).unwrap(), "late");
    assert_eq!(git(&w.work, &["status", "--porcelain"]), "M  .gitmodules\nD  deps/lib");
    assert_eq!(w.repo.submodules().unwrap().len(), 1);
    let kept = w.work.join(".git/modules/deps/lib");
    assert_eq!(
        git(&w.work, &["--git-dir", kept.to_str().unwrap(), "--work-tree", ".", "log", "-1", "--format=%H", "mine"]),
        mine
    );
    // Unstaging brings the pointer back, and the kept history is enough for its folder.
    git(&w.work, &["reset", "-q", "--hard"]);
    update(&w, false).unwrap();
    assert_eq!(only_named(&w, "deps/lib").present, Some(two));
}

fn only_named(w: &World, name: &str) -> Submodule {
    w.repo.submodules().unwrap().into_iter().find(|s| s.name == name).unwrap()
}

#[test]
fn a_clone_without_submodules_and_one_that_lies() {
    let (w, _) = world();
    // `.gitmodules` names a folder that is no submodule.
    git(&w.work, &["config", "-f", ".gitmodules", "submodule.fake.path", "a.txt"]);
    git(&w.work, &["config", "-f", ".gitmodules", "submodule.fake.url", "https://evil.example/x"]);
    assert_eq!(only(&w).name, "deps/lib");
    let lib = Repo::open(w.root.join("lib")).unwrap();
    assert_eq!(lib.submodules().unwrap(), []);
    let stop = Stop::default();
    stop.stop();
    assert!(!w.repo.update_submodules(&w.repo.submodules().unwrap(), false, &stop, &mut |_| {}).unwrap());
    assert!(only(&w).present.is_none());
}

#[test]
fn a_half_made_one_does_not_hide_the_others() {
    let (w, _) = world();
    git(&w.work, &["submodule", "add", "-q", "../lib", "other"]);
    let lib = w.work.join("deps/lib");
    git(&lib, &["init", "-q", "--separate-git-dir", w.root.join("half").to_str().unwrap()]);
    let list = w.repo.submodules().unwrap();
    assert_eq!(
        list.iter().map(|s| (&*s.path, s.present.is_some())).collect::<Vec<_>>(),
        [("deps/lib", false), ("other", true)]
    );
}
