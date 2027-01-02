//! What helps with a message, and what is checked before a commit. On repositories made for each test.

use git::{Check, CommitOptions, Counts, Finding, Repo, email_counts, with_trailers};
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
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn write(dir: &Path, file: &str, text: impl AsRef<[u8]>) {
    let path = dir.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn world() -> World {
    let dir = TempDir::new().unwrap();
    let work = dunce::canonicalize(dir.path()).unwrap();
    git(&work, &["init", "-qb", "main"]);
    for (key, value) in [
        ("user.name", "Ann"),
        ("user.email", "ann@oxel.dev"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
        ("commit.template", ""),
    ] {
        git(&work, &["config", key, value]);
    }
    let repo = Repo::open(&work).unwrap();
    World { _dir: dir, work, repo }
}

fn commit(work: &Path, message: &str) {
    git(work, &["commit", "-q", "--allow-empty", "-m", message]);
}

fn places(repo: &Repo, checks: &[Check]) -> Vec<(Check, String, Option<usize>)> {
    repo.check_staged(checks).unwrap().list.into_iter().map(|f| (f.check, f.path, f.line)).collect()
}

#[test]
fn a_template_keeps_its_comments_out_of_the_message() {
    let w = world();
    assert_eq!(w.repo.message_template().unwrap(), None);
    write(&w.work, ".gitmessage", "Why:\n\n# Say why, not what\n#\nIssue:\n");
    git(&w.work, &["config", "commit.template", ".gitmessage"]);
    let template = w.repo.message_template().unwrap().unwrap();
    assert_eq!(template.text, "Why:\n\nIssue:");
    assert_eq!(template.hints, ["Say why, not what"]);
    git(&w.work, &["config", "core.commentChar", ";"]);
    assert!(w.repo.message_template().unwrap().unwrap().text.contains("# Say why"));
    git(&w.work, &["config", "commit.template", "gone.txt"]);
    assert!(w.repo.message_template().is_err());
}

#[test]
fn last_messages_are_the_persons_own() {
    let w = world();
    assert!(w.repo.last_messages(5).unwrap().is_empty());
    git(&w.work, &["config", "user.email", "bob@oxel.dev"]);
    commit(&w.work, "Bob's");
    git(&w.work, &["config", "user.email", "ann@oxel.dev"]);
    assert_eq!(w.repo.last_messages(5).unwrap(), ["Bob's"]);
    commit(&w.work, "One\n\nWith text");
    commit(&w.work, "Two");
    commit(&w.work, "Two");
    assert_eq!(w.repo.last_messages(5).unwrap(), ["Two", "One\n\nWith text"]);
    assert_eq!(w.repo.last_messages(1).unwrap(), ["Two"]);
}

#[test]
fn who_commits_and_with_whom() {
    let w = world();
    let me = w.repo.commit_as().unwrap();
    assert_eq!((me.person.name.as_str(), me.person.email.as_str(), me.guessed), ("Ann", "ann@oxel.dev", false));
    assert_eq!(email_counts(&me.person.email, "ann", 1, None), Counts::Unknown);
    // `author.email` wins over `user.email`, as in git.
    git(&w.work, &["config", "author.email", "1+ann@users.noreply.github.com"]);
    let me = w.repo.commit_as().unwrap();
    assert_eq!(email_counts(&me.person.email, "ann", 1, None), Counts::Yes);
    git(&w.work, &["config", "--unset", "author.email"]);

    commit(&w.work, "mine");
    for (name, email, times) in [("Bob", "bob@oxel.dev", 1), ("Cy", "cy@oxel.dev", 2)] {
        for _ in 0..times {
            git(&w.work, &["commit", "-q", "--allow-empty", "-m", "x", "--author", &format!("{name} <{email}>")]);
        }
    }
    let people = w.repo.people().unwrap();
    assert_eq!(people.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Cy", "Bob"]);

    let message = with_trailers("Together", &[people[0].co_author().unwrap(), me.person.signed_off().unwrap()]);
    write(&w.work, "a.txt", "a");
    git(&w.work, &["add", "-A"]);
    w.repo.commit(&CommitOptions { message, amend: false, sign: Some(false), all: false }).unwrap();
    let read = git(
        &w.work,
        &["log", "-1", "--format=%(trailers:key=Co-authored-by,valueonly)%(trailers:key=Signed-off-by,valueonly)"],
    );
    assert_eq!(
        read.split_whitespace().collect::<Vec<_>>().join(" "),
        "Cy <cy@oxel.dev> Ann <1+ann@users.noreply.github.com>"
    );
}

#[test]
fn only_added_lines_are_checked() {
    let w = world();
    write(&w.work, "old.txt", "TODO old\n<<<<<<< ours\nlast\n");
    git(&w.work, &["add", "-A"]);
    commit(&w.work, "old");
    write(&w.work, "old.txt", "TODO old\n<<<<<<< ours\nmiddle\nlast\nTODO new\n");
    write(&w.work, "a b/\u{e9}.txt", "one\n>>>>>>> theirs\n");
    write(&w.work, "not staged.txt", "<<<<<<< ours\n");
    git(&w.work, &["add", "old.txt", "a b"]);
    assert_eq!(
        places(&w.repo, &Check::ALL),
        [(Check::ConflictMarks, "a b/\u{e9}.txt".into(), Some(2)), (Check::Todo, "old.txt".into(), Some(5)),]
    );
    let usual: Vec<Check> = Check::ALL.into_iter().filter(|c| c.usually_on()).collect();
    assert_eq!(places(&w.repo, &usual).len(), 1);
    assert!(places(&w.repo, &[]).is_empty());
}

#[test]
fn a_secret_is_named_and_never_repeated() {
    let w = world();
    let secret = format!("ghp_{}", "aB3dE5gH7jK9mN1pQ2rS4tU6vW8xY0zA1bC2");
    // Before the first commit, and in a file that counts as new.
    write(&w.work, "src/config.rs", format!("// config\nlet token = \"{secret}\";\n"));
    write(&w.work, ".env", "A=1\n");
    write(&w.work, ".env.example", "A=\n");
    git(&w.work, &["add", "-A"]);
    let found = w.repo.check_staged(&Check::ALL).unwrap();
    assert_eq!(
        found.list,
        [
            Finding { check: Check::SecretFiles, path: ".env".into(), line: None, kind: None, size: None },
            Finding {
                check: Check::Secrets,
                path: "src/config.rs".into(),
                line: Some(2),
                kind: Some("GitHub personal access token"),
                size: None,
            },
        ]
    );
    assert!(!format!("{found:?}").contains(&secret[4..]));
    git(&w.work, &["commit", "-qm", "all"]);
    // Taking it out again is no reason to warn, nor is a change to a file that is there already.
    write(&w.work, "src/config.rs", "// config\n");
    write(&w.work, ".env", "A=2\n");
    git(&w.work, &["add", "-A"]);
    assert!(places(&w.repo, &Check::ALL).is_empty());
}

#[test]
fn line_ends_that_differ_from_the_file() {
    let w = world();
    for (file, text) in
        [("lf", "a\nb\n"), ("crlf", "a\r\nb\r\n"), ("all", "a\nb\n"), ("back", "a\r\nb\r\n"), ("open", "a\r\nb")]
    {
        write(&w.work, file, text);
    }
    git(&w.work, &["add", "-A"]);
    commit(&w.work, "first");
    write(&w.work, "lf", "a\nb\nc\r\n"); // one line of the other kind
    write(&w.work, "crlf", "a\r\nb\r\nc\r\n"); // as it was
    write(&w.work, "all", "a\r\nb\r\n"); // turned over
    write(&w.work, "back", "a\nb\n");
    write(&w.work, "open", "a\r\nc"); // the last line has no end
    write(&w.work, "new", "a\r\nb\r\n"); // new and all alike
    git(&w.work, &["add", "-A"]);
    assert_eq!(
        places(&w.repo, &Check::ALL),
        [
            (Check::LineEnds, "all".into(), Some(1)),
            (Check::LineEnds, "back".into(), None),
            (Check::LineEnds, "lf".into(), Some(3)),
        ]
    );
}

#[test]
fn big_files_and_odd_ones() {
    let w = world();
    fs::File::create(w.work.join("big.bin")).unwrap().set_len(50_000_001).unwrap();
    write(&w.work, "small.bin", [0, 159, 146, 150]);
    write(&w.work, "gone.txt", "x\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink("gone.txt", w.work.join("link")).unwrap();
    git(&w.work, &["add", "-A"]);
    let found = w.repo.check_staged(&Check::ALL).unwrap();
    assert_eq!(found.list.len(), 1);
    assert_eq!((found.list[0].path.as_str(), found.list[0].size), ("big.bin", Some(50_000_001)));
    git(&w.work, &["rm", "-qf", "--cached", "big.bin"]);
    git(&w.work, &["commit", "-qm", "x"]);
    git(&w.work, &["rm", "-qf", "gone.txt"]);
    assert!(places(&w.repo, &Check::ALL).is_empty());
}

#[test]
fn many_findings_are_counted() {
    let w = world();
    write(&w.work, "many.txt", "TODO\n".repeat(130));
    git(&w.work, &["add", "-A"]);
    let found = w.repo.check_staged(&[Check::Todo]).unwrap();
    assert_eq!((found.list.len(), found.more), (100, 30));
}
