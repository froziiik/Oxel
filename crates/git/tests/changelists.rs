//! Committing only some files: everything else has to stay as it was, whatever happens.

use git::{Check, CommitOptions, Committed, Repo, Stop};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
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

fn empty() -> World {
    let dir = TempDir::new().unwrap();
    let work = dunce::canonicalize(dir.path()).unwrap();
    git(&work, &["init", "-qb", "main"]);
    for (key, value) in [
        ("user.name", "Ann"),
        ("user.email", "ann@oxel.dev"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
        ("core.hooksPath", ".git/hooks"),
        ("status.renames", "true"),
    ] {
        git(&work, &["config", key, value]);
    }
    let repo = Repo::open(&work).unwrap();
    World { _dir: dir, work, repo }
}

/// Outside of the group, every kind of change at once. `in.txt`, `both.txt` and `new [1].txt` are for the group.
fn world() -> World {
    let w = empty();
    let write = |name: &str, text: &str| fs::write(w.work.join(name), text).unwrap();
    for name in ["in.txt", "both.txt", "out.txt", "out-both.txt", "gone.txt", "gone-staged.txt", "mode.txt"] {
        write(name, "one\n");
    }
    write("moved.txt", "a\nb\nc\nd\ne\nf\n");
    git(&w.work, &["add", "."]);
    git(&w.work, &["commit", "-qm", "first"]);

    write("in.txt", "in\n");
    write("both.txt", "staged\n");
    write("out-both.txt", "staged\n");
    git(&w.work, &["add", "both.txt", "out-both.txt"]);
    write("both.txt", "staged\nand more\n");
    write("out-both.txt", "staged\nand more\n");
    write("new [1].txt", "new\n");

    write("out.txt", "changed\n");
    fs::remove_file(w.work.join("gone.txt")).unwrap();
    git(&w.work, &["rm", "-q", "gone-staged.txt"]);
    git(&w.work, &["mv", "moved.txt", "to.txt"]);
    #[cfg(unix)]
    fs::set_permissions(w.work.join("mode.txt"), fs::Permissions::from_mode(0o755)).unwrap();
    // Windows has no such permission, so there it's another change.
    #[cfg(windows)]
    write("mode.txt", "two\n");
    write("out-new.txt", "not known\n");
    write("out-staged-new.txt", "known\n");
    write("later.txt", "later\n");
    git(&w.work, &["add", "out-staged-new.txt"]);
    git(&w.work, &["add", "-N", "later.txt"]);
    w
}

const GROUP: [&str; 3] = ["in.txt", "both.txt", "new [1].txt"];

fn hook(w: &World, name: &str, script: &str) {
    let path = w.work.join(".git/hooks").join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// What git says and what is on disk, without the files in `but`.
fn picture(w: &World, but: &[&str]) -> Vec<String> {
    let status = git(&w.work, &["-c", "core.quotePath=false", "status", "--porcelain=v2", "-uall"]);
    let is = |line: &str, name: &str| line.split('\t').next().unwrap().ends_with(&format!(" {name}"));
    let mut all: Vec<String> = status.lines().filter(|l| !but.iter().any(|b| is(l, b))).map(str::to_owned).collect();
    let mut names: Vec<_> = fs::read_dir(&w.work).unwrap().map(|f| f.unwrap().path()).collect();
    names.sort();
    for path in names.iter().filter(|p| p.is_file()) {
        let name = path.file_name().unwrap().to_str().unwrap();
        if !but.contains(&name) {
            #[cfg(unix)]
            let mode = fs::metadata(path).unwrap().permissions().mode();
            #[cfg(windows)]
            let mode = 0;
            all.push(format!("{name} {mode:o} {:?}", fs::read_to_string(path).unwrap()));
        }
    }
    all
}

fn commit(w: &World, paths: &[&str], amend: bool, at: Option<&str>) -> git::Result<Committed> {
    let stop = Stop::default();
    let mut said = String::new();
    let opts = CommitOptions { message: "group".into(), amend, sign: None, all: false };
    w.repo.commit_group(&opts, paths, false, &stop, &mut |text| {
        said.push_str(text);
        if at.is_some_and(|at| said.contains(at)) {
            stop.stop();
        }
    })
}

fn committed(w: &World) -> Vec<String> {
    git(&w.work, &["show", "--format=", "--name-status", "--no-renames", "HEAD"]).lines().map(str::to_owned).collect()
}

fn no_leftovers(w: &World) {
    let oxel = w.work.join(".git/oxel");
    let left = fs::read_dir(oxel).unwrap().filter(|f| {
        let name = f.as_ref().unwrap().file_name();
        name.to_string_lossy().contains("index")
    });
    assert_eq!(left.count(), 0);
}

#[test]
fn only_the_group_goes_in() {
    let w = world();
    let before = picture(&w, &GROUP);
    let done = commit(&w, &GROUP, false, None).unwrap();
    assert_eq!(done, Committed::Done(git(&w.work, &["rev-parse", "HEAD"])));
    assert_eq!(committed(&w), ["M\tboth.txt", "M\tin.txt", "A\tnew [1].txt"]);
    assert_eq!(picture(&w, &GROUP), before);
    // The staged part went in, and the rest is still a change.
    assert_eq!(git(&w.work, &["show", "HEAD:both.txt"]), "staged");
    assert_eq!(git(&w.work, &["diff", "--name-only", "--", "both.txt", "in.txt", "new [1].txt"]), "both.txt");
    assert_eq!(git(&w.work, &["diff", "--cached", "--name-only", "--", "both.txt", "in.txt", "new [1].txt"]), "");
    assert_eq!(fs::read_to_string(w.work.join("both.txt")).unwrap(), "staged\nand more\n");
    assert_eq!(w.repo.undo_log().unwrap().last().unwrap().what, "commit");
    no_leftovers(&w);

    // The next one: a rename with both its names, deleted files, a mode, and a file that git was only told about.
    let next = ["to.txt", "gone.txt", "gone-staged.txt", "mode.txt", "later.txt"];
    let all = [&next[..], &GROUP].concat();
    let before = picture(&w, &all);
    commit(&w, &next, false, None).unwrap();
    assert_eq!(
        committed(&w),
        ["D\tgone-staged.txt", "D\tgone.txt", "A\tlater.txt", "M\tmode.txt", "D\tmoved.txt", "A\tto.txt"]
    );
    assert_eq!(picture(&w, &all), before);
    assert_eq!(git(&w.work, &["status", "--porcelain", "--", "later.txt", "mode.txt", "to.txt"]), "");
}

#[test]
fn nothing_changes_when_a_hook_refuses_or_is_stopped() {
    for (script, at) in [
        ("exit 1", None),
        ("git add -A; echo x > out.txt; echo y > out-both.txt; echo z > to.txt; exit 1", None),
        ("git add -A; echo x > out.txt; echo here; sleep 30", Some("here")),
    ] {
        let w = world();
        hook(&w, "pre-commit", script);
        let before = picture(&w, &[]);
        let index = git(&w.work, &["ls-files", "--stage"]);
        let head = git(&w.work, &["rev-parse", "HEAD"]);
        let done = commit(&w, &GROUP, false, at);
        match at {
            Some(_) => assert_eq!(done.unwrap(), Committed::Stopped { put_back: vec!["out.txt".into()] }),
            None if script.contains("add") => {
                let said = done.unwrap_err().to_string();
                assert!(said.contains("back as they were: out-both.txt, out.txt, to.txt"), "{said}");
            }
            None => assert!(done.is_err()),
        }
        assert_eq!(picture(&w, &[]), before, "{script}");
        assert_eq!(git(&w.work, &["ls-files", "--stage"]), index, "{script}");
        assert_eq!(git(&w.work, &["rev-parse", "HEAD"]), head);
        no_leftovers(&w);
    }
}

#[test]
fn hooks_see_the_group_and_may_add_to_it() {
    let w = world();
    let seen = w.work.join(".git/seen");
    let script =
        "git diff --cached --name-only > .git/seen; echo tidy > in.txt; echo 2 > version; git add in.txt version";
    hook(&w, "pre-commit", script);
    let but = ["in.txt", "version", "both.txt", "new [1].txt"];
    let before = picture(&w, &but);
    commit(&w, &GROUP, false, None).unwrap();
    assert_eq!(fs::read_to_string(seen).unwrap(), "both.txt\nin.txt\nnew [1].txt\n");
    assert_eq!(git(&w.work, &["show", "HEAD:in.txt"]), "tidy");
    assert_eq!(git(&w.work, &["status", "--porcelain", "--", "in.txt", "version"]), "");
    assert_eq!(picture(&w, &but), before);
}

#[test]
fn amend_and_the_first_commit() {
    let w = world();
    let before = picture(&w, &GROUP);
    commit(&w, &GROUP, true, None).unwrap();
    assert_eq!(git(&w.work, &["rev-list", "--count", "HEAD"]), "1");
    assert_eq!(git(&w.work, &["show", "HEAD:in.txt"]), "in");
    assert_eq!(git(&w.work, &["show", "HEAD:out.txt"]), "one");
    assert_eq!(picture(&w, &GROUP), before);

    let w = empty();
    for name in ["a", "b", "c"] {
        fs::write(w.work.join(name), name).unwrap();
    }
    git(&w.work, &["add", "b"]);
    commit(&w, &["a"], false, None).unwrap();
    assert_eq!(git(&w.work, &["ls-tree", "--name-only", "HEAD"]), "a");
    assert_eq!(git(&w.work, &["status", "--porcelain"]), "A  b\n?? c");
}

#[test]
fn a_file_that_became_a_folder() {
    let w = empty();
    fs::write(w.work.join("x"), "file").unwrap();
    fs::write(w.work.join("y"), "y").unwrap();
    git(&w.work, &["add", "."]);
    git(&w.work, &["commit", "-qm", "first"]);
    fs::write(w.work.join("y"), "y2").unwrap();
    fs::remove_file(w.work.join("x")).unwrap();
    fs::create_dir(w.work.join("x")).unwrap();
    fs::write(w.work.join("x/in"), "in").unwrap();
    commit(&w, &["x", "x/in"], false, None).unwrap();
    assert_eq!(git(&w.work, &["ls-tree", "-r", "--name-only", "HEAD"]), "x/in\ny");
    assert_eq!(git(&w.work, &["status", "--porcelain"]), " M y");
}

#[test]
fn it_refuses_what_it_can_not_do() {
    let w = world();
    let said = commit(&w, &["nothing.txt"], false, None).unwrap_err().to_string();
    assert!(said.contains("nothing in this changelist has changes"), "{said}");

    let w = empty();
    fs::write(w.work.join("a"), "1").unwrap();
    fs::write(w.work.join("b"), "1").unwrap();
    git(&w.work, &["add", "."]);
    git(&w.work, &["commit", "-qm", "first"]);
    git(&w.work, &["checkout", "-qb", "side"]);
    fs::write(w.work.join("a"), "2").unwrap();
    git(&w.work, &["commit", "-qam", "side"]);
    git(&w.work, &["checkout", "-q", "main"]);
    fs::write(w.work.join("b"), "3").unwrap();
    git(&w.work, &["commit", "-qam", "main"]);
    git(&w.work, &["merge", "-q", "--no-commit", "side"]);
    let said = commit(&w, &["a"], false, None).unwrap_err().to_string();
    assert!(said.contains("finish the merge or rebase first"), "{said}");
    assert!(w.work.join(".git/MERGE_HEAD").exists());
}

#[test]
fn checks_look_only_at_the_group() {
    let w = world();
    fs::write(w.work.join("in.txt"), "in\n// TODO: this\n").unwrap();
    fs::write(w.work.join("out-staged-new.txt"), "// TODO: not this\n").unwrap();
    git(&w.work, &["add", "out-staged-new.txt"]);
    let before = picture(&w, &[]);
    let found = w.repo.check_group(&GROUP, &[Check::Todo]).unwrap();
    assert_eq!(found.list.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["in.txt"]);
    assert_eq!(picture(&w, &[]), before);
}

#[test]
fn a_file_that_is_only_tracked() {
    let w = world();
    let write = |name: &str, text: &str| fs::write(w.work.join(name), text).unwrap();
    write("intent.txt", "intent\n");
    // Its blob is the one that git notes for a file without content yet.
    write("blank.txt", "");
    fs::rename(w.work.join("out.txt"), w.work.join("renamed.txt")).unwrap();
    git(&w.work, &["add", "-N", "intent.txt", "blank.txt", "renamed.txt"]);
    let group = ["intent.txt", "blank.txt"];
    let before = picture(&w, &group);
    assert!(matches!(commit(&w, &group, false, None).unwrap(), Committed::Done(_)));
    assert_eq!(committed(&w), ["A\tblank.txt", "A\tintent.txt"]);
    assert_eq!(git(&w.work, &["show", "HEAD:intent.txt"]), "intent");
    assert_eq!(picture(&w, &group), before);
    assert_eq!(git(&w.work, &["status", "--porcelain", "--", "intent.txt", "blank.txt"]), "");
    // Still only tracked.
    assert_eq!(git(&w.work, &["diff", "--cached", "--name-only", "--", "later.txt"]), "");
    no_leftovers(&w);
}
