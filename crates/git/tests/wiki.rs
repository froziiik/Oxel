//! Integration tests for `git::Wiki` against `FakeGitHub`'s smart HTTP wiki server.

use std::path::Path;
use std::process::Command;

use git::{Author, GitError, Login, Wiki};
use testkit::FakeGitHub;

fn walk_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_files(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

#[test]
fn clone_then_fetch_sees_new_commit() {
    let gh = FakeGitHub::start();
    let c1 = gh.wikis().add("acme/rocket", &[("Home.md", b"# v1\n")]);

    let tmp = tempfile::tempdir().unwrap();
    let wiki = Wiki::new(tmp.path().join("rocket.wiki"), format!("{}/acme/rocket.wiki.git", gh.url()), None);
    assert!(!wiki.exists());
    wiki.fetch().unwrap();
    assert!(wiki.exists());
    assert_eq!(wiki.head().unwrap().as_deref(), Some(c1.as_str()));
    assert!(wiki.has(&c1));

    let c2 = gh.wikis().commit("acme/rocket", "Ada Lin", "Second commit", &[("Home.md", Some(b"# v2\n"))]);
    wiki.fetch().unwrap();
    assert_eq!(wiki.head().unwrap().as_deref(), Some(c2.as_str()));
    assert!(wiki.has(&c1));
    assert!(wiki.has(&c2));
}

#[test]
fn private_wiki_needs_login() {
    let gh = FakeGitHub::start();
    let token = gh.add_user(1, "mona-dev");
    gh.wikis().add("acme/secret", &[("Home.md", b"# Secret\n")]);
    gh.wikis().private("acme/secret");

    let tmp = tempfile::tempdir().unwrap();
    let url = format!("{}/acme/secret.wiki.git", gh.url());

    let anon = Wiki::new(tmp.path().join("anon.wiki"), &url, None);
    assert!(matches!(anon.fetch(), Err(GitError::Auth(_))));

    let login = Login { server: gh.url(), token };
    let authed = Wiki::new(tmp.path().join("authed.wiki"), &url, Some(login));
    authed.fetch().unwrap();
    assert!(authed.head().unwrap().is_some());
}

#[test]
fn missing_wiki_is_not_found_and_leaves_no_folder_or_part() {
    let gh = FakeGitHub::start();
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("missing.wiki");
    let part = tmp.path().join("missing.wiki.part");

    let wiki = Wiki::new(&target, format!("{}/acme/missing.wiki.git", gh.url()), None);
    let err = wiki.fetch();
    assert!(matches!(err, Err(GitError::NotFound(_))), "expected NotFound, got {err:?}");
    assert!(!target.exists());
    assert!(!part.exists());
}

#[test]
fn files_with_folders_non_ascii_colon_and_case_variants() {
    let gh = FakeGitHub::start();
    gh.wikis().add(
        "acme/names",
        &[
            ("guides/Deploy.md", b"deploy\n"),
            ("café/日本語.md", b"utf8\n"),
            ("a:b.md", b"colon\n"),
            ("Notes.md", b"upper\n"),
            ("notes.md", b"lower\n"),
        ],
    );

    let tmp = tempfile::tempdir().unwrap();
    let wiki = Wiki::new(tmp.path().join("names.wiki"), format!("{}/acme/names.wiki.git", gh.url()), None);
    wiki.fetch().unwrap();
    let head = wiki.head().unwrap().unwrap();

    let mut paths: Vec<String> = wiki.files(&head).unwrap().into_iter().map(|f| f.path).collect();
    paths.sort();
    assert_eq!(paths, vec!["Notes.md", "a:b.md", "café/日本語.md", "guides/Deploy.md", "notes.md"]);

    let upper = wiki.blob_of(&head, "Notes.md").unwrap().unwrap();
    let lower = wiki.blob_of(&head, "notes.md").unwrap().unwrap();
    assert_ne!(upper, lower);
    assert_eq!(wiki.read(&upper).unwrap(), b"upper\n");
    assert_eq!(wiki.read(&lower).unwrap(), b"lower\n");

    let author = Author { name: "Mona Dev".into(), email: "mona@acme.example".into() };
    let edited = wiki.commit(&head, &[("a:b.md".into(), Some(b"edited\n".to_vec()))], "Edit", &author).unwrap();
    assert_eq!(wiki.read(&wiki.blob_of(&edited, "a:b.md").unwrap().unwrap()).unwrap(), b"edited\n");
    assert_eq!(wiki.files(&edited).unwrap().len(), 5);
    assert_eq!(wiki.log(&edited, Some("a:b.md"), 10).unwrap().len(), 2);
    assert!(wiki.diff(Some(&head), &edited, Some("a:b.md")).unwrap().contains("+edited"));
    // A name is no pattern.
    assert!(wiki.log(&edited, Some("a*.md"), 10).unwrap().is_empty());
}

#[test]
fn a_commit_makes_and_drops_folders_and_leaves_the_others() {
    let gh = FakeGitHub::start();
    let files: [(&str, &[u8]); 4] = [
        ("Home.md", b"home\n"),
        ("guides/deep/One.md", b"one\n"),
        ("guides/Two.md", b"two\n"),
        ("other/Three.md", b"3\n"),
    ];
    let head = gh.wikis().add("acme/folders", &files);
    let tmp = tempfile::tempdir().unwrap();
    let wiki = Wiki::new(tmp.path().join("folders.wiki"), format!("{}/acme/folders.wiki.git", gh.url()), None);
    wiki.fetch().unwrap();

    let author = Author { name: "Mona Dev".into(), email: "mona@acme.example".into() };
    let new = |path: &str| (path.to_string(), Some(b"new\n".to_vec()));
    let gone = |path: &str| (path.to_string(), None);
    let changes = [
        gone("guides/deep/One.md"),
        new("new/very/Four.md"),
        new("guides/Five.md"),
        new("Home.md/Six.md"),
        gone("no/such.md"),
        gone("other"),
    ];
    let made = wiki.commit(&head, &changes, "Move things", &author).unwrap();
    let paths: Vec<String> = wiki.files(&made).unwrap().into_iter().map(|f| f.path).collect();
    assert_eq!(paths, ["Home.md/Six.md", "guides/Five.md", "guides/Two.md", "new/very/Four.md", "other/Three.md"]);
    assert_eq!(wiki.read(&wiki.blob_of(&made, "guides/Two.md").unwrap().unwrap()).unwrap(), b"two\n");
    // Sorted and whole, as git wants its folders.
    let dir = tmp.path().join("folders.wiki");
    let checked = Command::new("git").arg("--git-dir").arg(dir).args(["fsck", "--strict", &made]).output().unwrap();
    assert!(checked.status.success(), "{}", String::from_utf8_lossy(&checked.stderr));

    let empty = wiki.commit(&head, &files.map(|(path, _)| gone(path)), "Drop all", &author).unwrap();
    assert!(wiki.files(&empty).unwrap().is_empty());
    assert!(wiki.commit(&head, &[new(".git/config")], "No", &author).is_err());
}

#[test]
fn read_fetches_big_file_lazily() {
    let gh = FakeGitHub::start();
    let big = vec![b'B'; 80 * 1024];
    gh.wikis().add("acme/big", &[("Home.md", b"# Small\n"), ("images/big.bin", &big)]);

    let tmp = tempfile::tempdir().unwrap();
    let wiki = Wiki::new(tmp.path().join("big.wiki"), format!("{}/acme/big.wiki.git", gh.url()), None);
    wiki.fetch().unwrap();
    let head = wiki.head().unwrap().unwrap();

    let upload_packs_before = gh.wikis().requests().iter().filter(|r| r.path.ends_with("/git-upload-pack")).count();
    let blob = wiki.blob_of(&head, "images/big.bin").unwrap().unwrap();
    let bytes = wiki.read(&blob).unwrap();
    assert_eq!(bytes, big);

    let upload_packs_after = gh.wikis().requests().iter().filter(|r| r.path.ends_with("/git-upload-pack")).count();
    assert!(upload_packs_after > upload_packs_before, "expected big blob to be fetched lazily on read()");
}

#[test]
fn log_and_diff_for_single_file_and_all() {
    let gh = FakeGitHub::start();
    let c1 = gh.wikis().add("acme/history", &[("Home.md", b"line 1\n"), ("Other.md", b"other 1\n")]);
    let c2 = gh.wikis().commit("acme/history", "Ada Lin", "Edit home", &[("Home.md", Some(b"line 1\nline 2\n"))]);
    let c3 = gh.wikis().commit("acme/history", "Sam Work", "Edit other", &[("Other.md", Some(b"other 2\n"))]);

    let tmp = tempfile::tempdir().unwrap();
    let wiki = Wiki::new(tmp.path().join("history.wiki"), format!("{}/acme/history.wiki.git", gh.url()), None);
    wiki.fetch().unwrap();

    let all = wiki.log(&c3, None, 10).unwrap();
    assert_eq!(
        all.iter().map(|c| c.message.as_str()).collect::<Vec<_>>(),
        vec!["Edit other", "Edit home", "Initial wiki"]
    );

    let home_only = wiki.log(&c3, Some("Home.md"), 10).unwrap();
    assert_eq!(home_only.iter().map(|c| c.message.as_str()).collect::<Vec<_>>(), vec!["Edit home", "Initial wiki"]);

    let between = wiki.diff(Some(&c1), &c2, Some("Home.md")).unwrap();
    assert!(between.contains("+line 2"));

    let from_none = wiki.diff(None, &c1, None).unwrap();
    assert!(from_none.contains("+line 1"));
    assert!(from_none.contains("+other 1"));
}

#[test]
fn commit_push_race_refusal_and_token_secrecy() {
    let gh = FakeGitHub::start();
    let token = "secret-wiki-token-9f8e7d6c";
    gh.add_user_with_token(1, "mona-dev", token);

    let big = vec![b'X'; 72 * 1024];
    gh.wikis().add(
        "acme/edit",
        &[
            ("Keep.md", b"keep\n"),
            ("Edit.md", b"before\n"),
            ("Drop.md", b"remove me\n"),
            ("images/unfetched.bin", &big),
        ],
    );

    let login = Login { server: gh.url(), token: token.into() };
    assert!(!format!("{login:?}").contains(token), "Login Debug must not leak token");

    let tmp = tempfile::tempdir().unwrap();
    let clone_dir = tmp.path().join("edit.wiki");
    let wiki = Wiki::new(&clone_dir, format!("{}/acme/edit.wiki.git", gh.url()), Some(login));
    wiki.fetch().unwrap();
    let head = wiki.head().unwrap().unwrap();

    // Commit changes, adds, and deletes without fetching the >64 KB blob.
    let author = Author { name: "Mona Dev".into(), email: "mona@acme.example".into() };
    let new_sha = wiki
        .commit(
            &head,
            &[
                ("Edit.md".into(), Some(b"after\n".to_vec())),
                ("Add.md".into(), Some(b"brand new\n".to_vec())),
                ("Drop.md".into(), None),
            ],
            "Edit, add, and delete",
            &author,
        )
        .unwrap();
    wiki.push(&new_sha).unwrap();

    assert_eq!(gh.wikis().text("acme/edit", "Keep.md").as_deref(), Some("keep\n"));
    assert_eq!(gh.wikis().text("acme/edit", "Edit.md").as_deref(), Some("after\n"));
    assert_eq!(gh.wikis().text("acme/edit", "Add.md").as_deref(), Some("brand new\n"));
    assert_eq!(gh.wikis().text("acme/edit", "Drop.md"), None);
    assert!(wiki.blob_of(&new_sha, "images/unfetched.bin").unwrap().is_some());

    let tip = &wiki.log(&new_sha, None, 1).unwrap()[0];
    assert_eq!(
        (tip.author.as_str(), tip.email.as_str(), tip.message.as_str()),
        ("Mona Dev", "mona@acme.example", "Edit, add, and delete")
    );

    // Somebody else commits on the server first -> push is Rejected.
    gh.wikis().commit("acme/edit", "Ada Lin", "Faster change", &[("Keep.md", Some(b"raced\n"))]);
    let raced_sha =
        wiki.commit(&new_sha, &[("Edit.md".into(), Some(b"stale\n".to_vec()))], "Stale push", &author).unwrap();
    assert!(matches!(wiki.push(&raced_sha), Err(GitError::Rejected(_))));

    // Refused push fails even when up to date.
    wiki.fetch().unwrap();
    let latest = wiki.head().unwrap().unwrap();
    gh.wikis().refuse_push("acme/edit");
    let blocked = wiki.commit(&latest, &[("Edit.md".into(), Some(b"blocked\n".to_vec()))], "Blocked", &author).unwrap();
    assert!(wiki.push(&blocked).is_err());

    // The token must never appear in any file under the clone folder.
    let mut files = Vec::new();
    walk_files(&clone_dir, &mut files);
    assert!(!files.is_empty());
    for file in files {
        let bytes = std::fs::read(&file).unwrap();
        assert!(!bytes.windows(token.len()).any(|w| w == token.as_bytes()), "token leaked into {}", file.display());
    }
}

/// Reads a public wiki without a login. Needs the network, so it only runs when asked for:
/// `cargo test -p git --test wiki -- --ignored`.
#[test]
#[ignore]
fn a_real_wiki() {
    let dir = tempfile::tempdir().unwrap();
    let url = "https://github.com/gollum/gollum.wiki.git";
    let wiki = git::Wiki::new(dir.path().join("wiki"), url, None);
    let start = std::time::Instant::now();
    wiki.fetch().unwrap();
    let head = wiki.head().unwrap().unwrap();
    let files = wiki.files(&head).unwrap();
    println!("cloned in {:?}: {} files", start.elapsed(), files.len());
    let home = files.iter().find(|f| f.path.starts_with("Home.")).unwrap();
    assert!(!wiki.read(&home.blob).unwrap().is_empty());
    assert!(!wiki.log(&head, Some(&home.path), 5).unwrap().is_empty());
}

#[test]
fn keep_and_merge_without_leaving_temp_folders() {
    let gh = FakeGitHub::start();
    gh.wikis().add("acme/merge", &[("Home.md", b"initial\n")]);

    let tmp = tempfile::tempdir().unwrap();
    let clone_dir = tmp.path().join("merge.wiki");
    let wiki = Wiki::new(&clone_dir, format!("{}/acme/merge.wiki.git", gh.url()), None);
    wiki.fetch().unwrap();

    // keep then read gives back the exact same bytes (including arbitrary binary).
    let sample = b"\x00\x89PNG\r\n\x1a\nhello\xff";
    let kept = wiki.keep(sample).unwrap();
    assert_eq!(wiki.read(&kept).unwrap(), sample);

    // Changes in different places merge cleanly and keep both edits.
    let base = wiki.keep(b"line 1\nline 2\nline 3\nline 4\nline 5\n").unwrap();
    let ours = wiki.keep(b"line 1 ours\nline 2\nline 3\nline 4\nline 5\n").unwrap();
    let theirs = wiki.keep(b"line 1\nline 2\nline 3\nline 4\nline 5 theirs\n").unwrap();
    let merged = wiki.merge(&ours, &base, &theirs).unwrap();
    assert_eq!(merged.as_deref(), Some(b"line 1 ours\nline 2\nline 3\nline 4\nline 5 theirs\n".as_slice()));

    // Changes to the same line conflict and return None.
    let conflict_theirs = wiki.keep(b"line 1 theirs\nline 2\nline 3\nline 4\nline 5\n").unwrap();
    assert_eq!(wiki.merge(&ours, &base, &conflict_theirs).unwrap(), None);

    // Binary contents cannot be line-merged and return None.
    let bin_base = wiki.keep(b"\x00\x01\x02\x03").unwrap();
    let bin_ours = wiki.keep(b"\x00\x01\x02\x04").unwrap();
    let bin_theirs = wiki.keep(b"\x00\x09\x02\x03").unwrap();
    assert_eq!(wiki.merge(&bin_ours, &bin_base, &bin_theirs).unwrap(), None);

    // No oxel-merge temporary folder is left behind in the clone directory.
    let leftovers: Vec<_> = std::fs::read_dir(&clone_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("oxel-merge"))
        .collect();
    assert!(leftovers.is_empty(), "leftover merge folders: {leftovers:?}");
}
