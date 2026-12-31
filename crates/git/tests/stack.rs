//! A child process keeps the engine's own git commands away from the user's configuration.
use git::Repo;
use std::{fs, path::Path, process::Command};
use tempfile::TempDir;

fn isolated(test: fn()) {
    if std::env::var_os("OXEL_STACK_CHILD").is_some() {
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
        .env("OXEL_STACK_CHILD", "1")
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

fn exercise(conflict: bool, refuse: bool) {
    let dir = TempDir::new().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    let remote = root.join("bare");
    let slug = remote.to_str().unwrap();
    let work = root.join("work");
    git(&root, &["init", "--bare", "bare"]);
    git(&root, &["init", "-b", "main", "work"]);
    let run = |args: &[&str]| git(&work, args);
    run(&["config", "user.name", "Test"]);
    run(&["config", "user.email", "dev@oxel.example"]);
    run(&["remote", "add", "origin", slug]);
    commit(&work, "file", "base");
    run(&["push", "origin", "main"]);
    run(&["switch", "-c", "one"]);
    commit(&work, "a", "first");
    commit(&work, "b", "second");
    run(&["switch", "-c", "two"]);
    commit(&work, "middle", "middle");
    run(&["switch", "-c", "three"]);
    commit(&work, "file", "top");
    let repo = Repo::open(&work).unwrap();
    let start = repo.stack_choices("refs/remotes/origin/main").unwrap();
    assert_eq!(start.len(), 1);
    assert_eq!(start[0].count, 2);
    assert_eq!(start[0].title, "first");
    repo.push_layer("origin", slug, &start[0]).unwrap();
    run(&["push", "origin", "two", "three"]);
    run(&["switch", "main"]);
    commit(&work, "basefile", "new base");
    run(&["push", "origin", "main"]);
    run(&["switch", "two"]);
    commit(&work, if conflict { "file" } else { "extra" }, "changed");
    run(&["push", "origin", "two"]);
    assert_eq!(repo.stack_choices("refs/heads/one").unwrap().len(), 2);
    let branches = ["one", "two", "three"].map(String::from);
    assert!(repo.stack_stale(slug, &branches).unwrap());
    fs::write(work.join("file"), "dirty").unwrap();
    let old = run(&["rev-parse", "HEAD"]);
    let path = root.join("beside");
    repo.rebase_stack(slug, "main", &branches, &path).unwrap();
    let tree = Repo::open(&path).unwrap();
    if conflict {
        assert!(tree.pending_stack().is_none());
        tree.resolve("file", b"resolved").unwrap();
        tree.continue_operation().unwrap();
    }
    assert!(tree.pending_stack().is_some());
    assert!(!tree.undo_log().unwrap().is_empty());
    assert_eq!(old, run(&["rev-parse", "HEAD"]));
    assert_eq!(fs::read_to_string(work.join("file")).unwrap(), "dirty");
    if refuse {
        let before = git(&remote, &["rev-parse", "two"]);
        git(&remote, &["update-ref", "refs/heads/three", "main"]);
        assert!(tree.push_stack().unwrap_err().to_string().contains("Someone pushed meanwhile"));
        assert_eq!(before, git(&remote, &["rev-parse", "two"]));
        assert_eq!(git(&remote, &["rev-parse", "main"]), git(&remote, &["rev-parse", "three"]));
    } else {
        tree.push_stack().unwrap();
        assert!(!repo.stack_stale(slug, &branches).unwrap());
        assert_eq!(git(&remote, &["show", "three:file"]), if conflict { "resolved" } else { "top" });
    }
}
#[test]
fn chain_fork_and_middle_change() {
    isolated(|| exercise(false, false))
}
#[test]
fn refuse_atomic() {
    isolated(|| exercise(false, true))
}
#[test]
fn resolve_and_continue() {
    isolated(|| exercise(true, false))
}

/// The lower branch was amended and pushed. The upper one still has the commit as it was before.
#[test]
fn a_rewritten_branch_below_is_not_replayed() {
    isolated(|| {
        let dir = TempDir::new().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let remote = root.join("bare");
        let slug = remote.to_str().unwrap();
        let work = root.join("work");
        git(&root, &["init", "--bare", "bare"]);
        git(&root, &["init", "-b", "main", "work"]);
        let run = |args: &[&str]| git(&work, args);
        run(&["config", "user.name", "Test"]);
        run(&["config", "user.email", "dev@oxel.example"]);
        run(&["remote", "add", "origin", slug]);
        commit(&work, "file", "base");
        run(&["switch", "-c", "one"]);
        commit(&work, "a", "before");
        run(&["switch", "-c", "two"]);
        commit(&work, "b", "upper");
        run(&["push", "origin", "main", "one", "two"]);
        run(&["switch", "one"]);
        fs::write(work.join("a"), "after").unwrap();
        run(&["commit", "-qam", "after", "--amend"]);
        run(&["push", "--force", "origin", "one"]);
        run(&["switch", "main"]);
        let repo = Repo::open(&work).unwrap();
        let branches = ["one", "two"].map(String::from);
        assert!(repo.stack_stale(slug, &branches).unwrap());
        let path = root.join("beside");
        repo.rebase_stack(slug, "main", &branches, &path).unwrap();
        let tree = Repo::open(&path).unwrap();
        assert!(tree.operation().unwrap().is_none(), "no conflict with the old version");
        tree.push_stack().unwrap();
        assert_eq!(git(&remote, &["show", "two:a"]), "after");
        assert_eq!(git(&remote, &["log", "--format=%s", "main..two"]), "upper\nafter");
    })
}
