//! Stashing some files or lines, taking only some files out, branches from stashes, and undoing a drop.

use git::{GitError, Kind, Repo};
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
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

impl World {
    fn write(&self, file: &str, text: &str) {
        let path = self.work.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(&self, file: &str) -> Option<String> {
        fs::read_to_string(self.work.join(file)).ok()
    }

    fn status(&self) -> String {
        git(&self.work, &["status", "--porcelain", "--untracked-files=all"])
    }

    fn newest(&self) -> git::Stash {
        self.repo.stashes().unwrap().remove(0)
    }

    fn shown(&self, oid: &str) -> String {
        self.repo.stash_changes(oid, 3).unwrap().into_iter().map(|(_, patch)| patch).collect()
    }

    fn files(&self, oid: &str) -> Vec<String> {
        self.repo.stash_files_in(oid).unwrap().into_iter().map(|f| f.path).collect()
    }
}

/// `a.txt` with ten lines, `b.txt`, `gone.txt` and `sub/[c].txt`, all committed.
fn world() -> World {
    let dir = TempDir::new().unwrap();
    let work = dunce::canonicalize(dir.path()).unwrap();
    git(&work, &["init", "-qb", "main"]);
    for (key, value) in [
        ("user.name", "Ann"),
        ("user.email", "ann@oxel.dev"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
        ("core.hooksPath", ".git/hooks"),
    ] {
        git(&work, &["config", key, value]);
    }
    let repo = Repo::open(&work).unwrap();
    let w = World { _dir: dir, work, repo };
    w.write("a.txt", &(1..=10).map(|n| format!("{n}\n")).collect::<String>());
    w.write("b.txt", "b\n");
    w.write("gone.txt", "gone\n");
    w.write("sub/[c].txt", "c\n");
    git(&w.work, &["add", "."]);
    git(&w.work, &["commit", "-qm", "first"]);
    w
}

#[test]
fn chosen_files_go_and_the_others_stay() {
    let w = world();
    w.write("b.txt", "staged\n");
    w.write("sub/[c].txt", "staged c\n");
    git(&w.work, &["add", "."]);
    w.write("b.txt", "on disk\n");
    w.write("a.txt", "mine\n");
    w.write("sub/new.txt", "new\n");
    w.write("other.txt", "other\n");
    fs::remove_file(w.work.join("gone.txt")).unwrap();

    w.repo.stash_files(Some("some of it"), &["b.txt", "sub/new.txt", "gone.txt"]).unwrap();
    assert_eq!(w.status(), " M a.txt\nM  sub/[c].txt\n?? other.txt");
    assert_eq!((w.read("b.txt").unwrap().as_str(), w.read("gone.txt").unwrap().as_str()), ("b\n", "gone\n"));
    assert_eq!(w.read("sub/new.txt"), None);
    let stash = w.newest();
    assert_eq!(stash.message, "On main: some of it");
    assert_eq!(w.files(&stash.oid), ["b.txt", "gone.txt", "sub/new.txt"]);
    // What was staged is in it too, as git does it.
    assert_eq!(git(&w.work, &["show", &format!("{}^2:b.txt", stash.oid)]), "staged");
    let diff = w.shown(&stash.oid);
    assert!(diff.contains("+on disk") && !diff.contains("mine") && !diff.contains("staged c"));

    w.repo.stash_apply(&stash.oid, true).unwrap();
    assert_eq!(w.read("b.txt").unwrap(), "on disk\n");
    assert_eq!(w.read("sub/new.txt").unwrap(), "new\n");
    assert_eq!(w.read("gone.txt"), None);
    assert_eq!(w.read("a.txt").unwrap(), "mine\n");
}

#[test]
fn a_stash_shows_its_files_by_their_names() {
    let w = world();
    fs::create_dir(w.work.join("x b")).unwrap();
    w.write("größe.txt", "one\n");
    w.write("x b/y.txt", "one\n");
    git(&w.work, &["add", "größe.txt", "x b/y.txt"]);
    git(&w.work, &["commit", "-qm", "names", "--", "größe.txt", "x b/y.txt"]);
    w.write("größe.txt", "two\n");
    w.write("x b/y.txt", "two\n");
    w.write("neu ä.txt", "new\n");
    fs::remove_file(w.work.join("gone.txt")).unwrap();
    // As git does it, which keeps new files apart.
    git(&w.work, &["stash", "push", "-q", "-u", "--", "größe.txt", "x b/y.txt", "neu ä.txt", "gone.txt"]);
    let changes = w.repo.stash_changes(&w.newest().oid, 3).unwrap();
    let mut shown: Vec<_> = changes.iter().map(|(file, _)| (file.path.as_str(), file.kind)).collect();
    shown.sort_by_key(|(path, _)| *path);
    let expected = [
        ("gone.txt", Kind::Deleted),
        ("größe.txt", Kind::Modified),
        ("neu ä.txt", Kind::Added),
        ("x b/y.txt", Kind::Modified),
    ];
    assert_eq!(shown, expected);
}

#[test]
fn files_only_in_the_index_and_renames_can_be_stashed() {
    let w = world();
    git(&w.work, &["mv", "b.txt", "moved.txt"]);
    w.write("added.txt", "added\n");
    git(&w.work, &["add", "."]);
    fs::remove_file(w.work.join("added.txt")).unwrap();
    w.repo.stash_files(None, &["b.txt", "moved.txt", "added.txt"]).unwrap();
    assert_eq!(w.status(), "");
    assert_eq!(w.read("b.txt").unwrap(), "b\n");
    let stash = w.newest();
    assert!(stash.message.starts_with("WIP on main: ") && stash.message.ends_with(" first"));
    w.repo.stash_apply(&stash.oid, true).unwrap();
    assert_eq!((w.read("b.txt"), w.read("moved.txt").as_deref()), (None, Some("b\n")));
}

#[test]
fn chosen_lines_go_and_the_others_stay() {
    let w = world();
    let text = w.read("a.txt").unwrap();
    w.write("a.txt", &text.replace("2\n", "two\n").replace("9\n", "nine\n"));
    let patch = w.repo.diff_file("a.txt", None, false).unwrap();
    let rows: Vec<usize> =
        patch.lines().enumerate().filter(|(_, l)| ["-9", "+nine"].contains(l)).map(|(n, _)| n).collect();
    assert_eq!(rows.len(), 2);
    w.repo.stash_lines(Some("nine"), "a.txt", &patch, &rows).unwrap();
    assert_eq!(w.read("a.txt").unwrap(), text.replace("2\n", "two\n"));
    let stash = w.newest();
    let diff = w.shown(&stash.oid);
    assert!(diff.contains("+nine") && !diff.contains("two"));
    git(&w.work, &["commit", "-qam", "two"]);
    w.repo.stash_apply(&stash.oid, true).unwrap();
    assert_eq!(w.read("a.txt").unwrap(), text.replace("2\n", "two\n").replace("9\n", "nine\n"));
}

#[test]
fn lines_are_refused_where_they_could_go_wrong_and_nothing_is_left_behind() {
    let w = world();
    let text = w.read("a.txt").unwrap();
    w.write("a.txt", &text.replace("9\n", "nine\n"));
    let patch = w.repo.diff_file("a.txt", None, false).unwrap();
    let rows: Vec<usize> = (0..patch.lines().count()).collect();
    // The file changed after its lines were shown.
    w.write("a.txt", "something else\n");
    assert!(w.repo.stash_lines(None, "a.txt", &patch, &rows).is_err());
    assert_eq!(w.read("a.txt").unwrap(), "something else\n");
    git(&w.work, &["add", "a.txt"]);
    assert!(matches!(w.repo.stash_lines(None, "a.txt", &patch, &rows), Err(GitError::InvalidInput(_))));
    assert!(matches!(w.repo.stash_lines(None, "a.txt", "--- /dev/null", &rows), Err(GitError::InvalidInput(_))));
    assert!(w.repo.stashes().unwrap().is_empty());
}

#[test]
fn only_some_files_come_out_of_a_stash() {
    let w = world();
    w.write("a.txt", "a changed\n");
    w.write("b.txt", "b changed\n");
    w.write("new.txt", "new\n");
    fs::remove_file(w.work.join("gone.txt")).unwrap();
    w.repo.stash(Some("all"), true).unwrap();
    let stash = w.newest();
    assert_eq!(w.files(&stash.oid), ["a.txt", "b.txt", "gone.txt", "new.txt"]);
    assert!(w.repo.stash_apply_files(&stash.oid, &["nothing.txt"]).is_err());
    assert!(w.repo.stash_apply_files(&stash.oid, &[]).is_err());

    w.repo.stash_apply_files(&stash.oid, &["b.txt", "new.txt", "gone.txt"]).unwrap();
    assert_eq!(w.read("a.txt").unwrap().lines().count(), 10);
    assert_eq!(w.read("b.txt").unwrap(), "b changed\n");
    assert_eq!(w.read("new.txt").unwrap(), "new\n");
    assert_eq!(w.read("gone.txt"), None);
    assert_eq!(w.newest(), stash);

    // What is on disk isn't overwritten.
    w.write("a.txt", "mine\n");
    assert!(w.repo.stash_apply_files(&stash.oid, &["a.txt"]).is_err());
    assert_eq!(w.read("a.txt").unwrap(), "mine\n");
}

#[test]
fn a_stash_becomes_a_branch_where_it_was_made() {
    let w = world();
    let first = git(&w.work, &["rev-parse", "HEAD"]);
    w.write("b.txt", "b changed\n");
    w.write("new.txt", "new\n");
    w.repo.stash(Some("idea"), true).unwrap();
    let stash = w.newest();
    w.write("b.txt", "later\n");
    git(&w.work, &["commit", "-qam", "later"]);

    w.write("new.txt", "in the way\n");
    let refused = w.repo.stash_branch(&stash.oid, "idea").unwrap_err().to_string();
    assert!(refused.contains("new.txt"), "{refused}");
    fs::remove_file(w.work.join("new.txt")).unwrap();
    w.write("a.txt", "changed\n");
    assert!(w.repo.stash_branch(&stash.oid, "idea").is_err());
    git(&w.work, &["checkout", "-q", "a.txt"]);
    for name in ["main", "-x", "two words", ""] {
        assert!(w.repo.stash_branch(&stash.oid, name).is_err(), "{name}");
    }
    assert_eq!(git(&w.work, &["branch", "--format=%(refname:short)"]), "main");

    assert_eq!(w.repo.stash_branch(&stash.oid, "idea").unwrap(), stash);
    assert_eq!(git(&w.work, &["branch", "--show-current"]), "idea");
    assert_eq!(git(&w.work, &["rev-parse", "HEAD"]), first);
    assert_eq!(w.read("b.txt").unwrap(), "b changed\n");
    assert_eq!(w.read("new.txt").unwrap(), "new\n");
    assert!(w.repo.stashes().unwrap().is_empty());
}

#[test]
fn a_dropped_stash_comes_back_once() {
    let w = world();
    for text in ["one", "two"] {
        w.write("b.txt", text);
        w.repo.stash(Some(text), false).unwrap();
    }
    let old = w.repo.stashes().unwrap()[1].clone();
    let dropped = w.repo.stash_drop(&old.oid).unwrap();
    assert_eq!(dropped, old);
    assert!(w.repo.stash_drop(&old.oid).is_err());
    w.repo.stash_restore(&dropped).unwrap();
    w.repo.stash_restore(&dropped).unwrap();
    let now = w.repo.stashes().unwrap();
    assert_eq!(now.iter().map(|s| s.message.as_str()).collect::<Vec<_>>(), ["On main: one", "On main: two"]);
    assert_eq!((&now[0].oid, now[0].time), (&old.oid, old.time));
    w.repo.stash_apply(&old.oid, true).unwrap();
    assert_eq!(w.read("b.txt").unwrap(), "one");
}

#[test]
fn without_a_commit_nothing_can_be_stashed() {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-qb", "main"]);
    fs::write(dir.path().join("a"), "a").unwrap();
    let repo = Repo::open(dir.path()).unwrap();
    assert!(matches!(repo.stash_files(None, &["a"]), Err(GitError::InvalidInput(_))));
    assert_eq!(fs::read_to_string(dir.path().join("a")).unwrap(), "a");
}

#[test]
fn stashing_a_folder_never_deletes_ignored_files() {
    let w = world();
    w.write(".gitignore", "*.local\n");
    w.write("sub/secret.local", "keep me");
    w.write("sub/[c].txt", "changed");
    assert!(w.repo.stash_files(None, &["sub"]).is_err());
    assert_eq!(w.read("sub/secret.local").as_deref(), Some("keep me"));
    assert_eq!(w.read("sub/[c].txt").as_deref(), Some("changed"));
    assert!(w.repo.stashes().unwrap().is_empty());
}
