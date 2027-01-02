use git::{GitError, Repo, SearchEnd, Stop};
use std::{fs, path::Path, process::Command};
use tempfile::TempDir;

#[track_caller]
fn git(dir: &Path, args: &[&str]) -> String {
    let date = args.iter().find_map(|a| a.strip_prefix("--date=")).unwrap_or("2024-03-02T12:00:00");
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_COMMITTER_DATE", date)
        .env("GIT_AUTHOR_NAME", "Ann [A]")
        .env("GIT_AUTHOR_EMAIL", "ann@example.org")
        .env("GIT_COMMITTER_NAME", "Ann")
        .env("GIT_COMMITTER_EMAIL", "ann@example.org")
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim_end().into()
}

fn setup() -> (TempDir, Repo) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    git(p, &["init", "-qb", "main"]);
    fs::write(p.join("one"), "first\nsecond\nthird\n").unwrap();
    git(p, &["add", "."]);
    git(p, &["commit", "-qm", "start"]);
    let repo = Repo::open(p).unwrap();
    (dir, repo)
}
fn history(repo: &Repo, path: &str, lines: Option<(usize, usize)>) -> git::Result<Vec<String>> {
    let mut subjects = vec![];
    repo.file_history(path, lines, 100, &Stop::default(), &mut |c| subjects.push(c.subject))?;
    Ok(subjects)
}
#[test]
fn renames() {
    let (dir, repo) = setup();
    let p = dir.path();
    // Windows has no files with a colon.
    let name = if cfg!(windows) { "new [file" } else { "new : [file" };
    git(p, &["mv", "one", name]);
    for lines in [None, Some((2, 2))] {
        assert_eq!(history(&repo, name, lines).unwrap(), ["start"]);
    }
    git(p, &["commit", "-qm", "move"]);
    fs::write(p.join(name), "first\nchanged\nthird\n").unwrap();
    git(p, &["commit", "-qam", "update"]);
    assert_eq!(history(&repo, name, None).unwrap(), ["update", "move", "start"]);
    assert_eq!(history(&repo, name, Some((2, 2))).unwrap(), ["update", "start"]);
    fs::write(p.join(name), "new\nfirst\nchanged\nthird\n").unwrap();
    assert_eq!(history(&repo, name, Some((3, 3))).unwrap(), ["update", "start"]);
    assert_eq!(history(&repo, name, Some((1, 2))).unwrap(), ["start"]);
    assert!(
        matches!(history(&repo,name,Some((1,1))),Err(GitError::InvalidInput(s)) if s=="These lines aren't committed yet.")
    );
    let mut count = 0;
    assert_eq!(repo.file_history(name, None, 1, &Stop::default(), &mut |_| count += 1).unwrap(), SearchEnd::Limit);
    assert_eq!(count, 1);
    assert_eq!(repo.blame_here(name).unwrap()[2].subject, "update");
}
#[test]
fn working_copy() {
    let (dir, repo) = setup();
    let p = dir.path().join("one");
    fs::write(&p, b"first\nsecond\nnew\xff\r\n").unwrap();
    let lines = repo.blame_here("one").unwrap();
    assert!(lines[0].committed);
    assert_eq!(lines[1].subject, "start");
    assert!(!lines[2].committed);
    assert_eq!(lines[2].text, "new�");
    fs::write(&p, "").unwrap();
    assert!(repo.blame_here("one").unwrap().is_empty());
    fs::write(p, b"a\0b").unwrap();
    assert!(matches!(repo.blame_here("one"),Err(GitError::InvalidInput(s)) if s=="This is a binary file."));
    fs::write(dir.path().join("unknown"), "new").unwrap();
    assert!(
        matches!(repo.blame_here("unknown"),Err(GitError::InvalidInput(s)) if s=="Git doesn't know this file yet.")
    );
    assert!(
        matches!(history(&repo,"unknown",None),Err(GitError::InvalidInput(s)) if s=="This file isn't committed yet.")
    );
    for name in ["a\nb", "a\rb", "a\0b"] {
        assert!(matches!(history(&repo, name, None), Err(GitError::InvalidInput(_))));
        assert!(matches!(repo.blame_here(name), Err(GitError::InvalidInput(_))));
    }
}
