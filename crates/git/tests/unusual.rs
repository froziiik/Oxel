//! Settings and files that few have, and that must not confuse anything.

use git::{FileChange, Kind, Repo};
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

#[track_caller]
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

fn empty() -> (TempDir, Repo) {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-qb", "main"]);
    let set = [("user.name", "Ann"), ("user.email", "ann@oxel.dev"), ("commit.gpgsign", "false")];
    for (key, value) in set.into_iter().chain([("core.autocrlf", "false"), ("core.symlinks", "true")]) {
        git(dir.path(), &["config", key, value]);
    }
    let repo = Repo::open(dir.path()).unwrap();
    (dir, repo)
}

fn commit(dir: &Path) -> String {
    git(dir, &["commit", "-qam", "x"]);
    git(dir, &["rev-parse", "HEAD"])
}

/// Every file has the patch with its own name.
#[track_caller]
fn belong_together(changes: &[(FileChange, String)], expected: &[&str]) {
    assert_eq!(changes.iter().map(|(file, _)| file.path.as_str()).collect::<Vec<_>>(), expected);
    for (file, patch) in changes {
        let first = patch.lines().next().unwrap_or_default();
        assert_eq!(first, format!("diff --git a/{0} b/{0}", file.path));
    }
}

#[test]
fn patches_stay_with_their_files_when_one_becomes_a_link() {
    let (dir, repo) = empty();
    let at = dir.path();
    for name in ["link.txt", "mid.txt", "zed.txt"] {
        fs::write(at.join(name), "one\n").unwrap();
    }
    git(at, &["add", "."]);
    let one = commit(at);
    for name in ["mid.txt", "zed.txt"] {
        fs::write(at.join(name), format!("two in {name}\n")).unwrap();
    }
    git(at, &["add", "."]);
    // Without a link on disk, which Windows allows only to some.
    fs::write(at.join("target"), "mid.txt").unwrap();
    let blob = git(at, &["hash-object", "-w", "target"]);
    git(at, &["update-index", "--cacheinfo", &format!("120000,{blob},link.txt")]);
    git(at, &["commit", "-qm", "x"]);
    let two = git(at, &["rev-parse", "HEAD"]);

    for changes in [repo.diff_range(&one, &two).unwrap(), repo.diff_commit(&two).unwrap()] {
        belong_together(&changes, &["link.txt", "mid.txt", "zed.txt"]);
        assert_eq!(changes[0].0.kind, Kind::TypeChanged);
        assert!(changes[0].1.contains("-one") && changes[0].1.contains("+mid.txt"));
        assert!(changes[2].1.contains("+two in zed.txt"));
    }
}

#[test]
fn patches_stay_with_their_files_whatever_git_is_set_to() {
    let (dir, repo) = empty();
    let at = dir.path();
    let (first, second) = ("1".repeat(40), "2".repeat(40));
    fs::write(at.join(".gitattributes"), "*.up diff=up\n").unwrap();
    for name in ["a.txt", "same.up", "z.txt"] {
        fs::write(at.join(name), "one\n").unwrap();
    }
    git(at, &["add", "."]);
    git(at, &["update-index", "--add", "--cacheinfo", &format!("160000,{first},lib")]);
    git(at, &["commit", "-qm", "x"]);
    let one = git(at, &["rev-parse", "HEAD"]);
    for name in ["a.txt", "same.up", "z.txt"] {
        fs::write(at.join(name), "two\n").unwrap();
    }
    git(at, &["add", "a.txt", "same.up", "z.txt"]);
    git(at, &["update-index", "--cacheinfo", &format!("160000,{second},lib")]);
    git(at, &["commit", "-qm", "x"]);
    let two = git(at, &["rev-parse", "HEAD"]);

    git(at, &["config", "diff.submodule", "log"]);
    // Both versions come out the same, so git would leave the file out.
    git(at, &["config", "diff.up.textconv", "true"]);
    for changes in [repo.diff_range(&one, &two).unwrap(), repo.diff_commit(&two).unwrap()] {
        belong_together(&changes, &["a.txt", "lib", "same.up", "z.txt"]);
    }
}

#[test]
fn thousands_of_files_go_in_and_out_at_once() {
    let (dir, repo) = empty();
    let at = dir.path();
    let folder = "a-folder-with-a-rather-long-name/and-another-one-with-a-long-name-below-it";
    fs::create_dir_all(at.join(folder)).unwrap();
    // More than any system's command line takes.
    let names: Vec<String> =
        (0..9000).map(|i| format!("{folder}/generated-file-with-a-name-{i}.snapshot.txt")).collect();
    for name in &names {
        fs::write(at.join(name), "").unwrap();
    }
    let paths: Vec<&str> = names.iter().map(String::as_str).collect();
    let staged = || git(at, &["ls-files"]).lines().count();
    repo.stage(&paths).unwrap();
    assert_eq!(staged(), 9000);
    repo.unstage(&paths[1..]).unwrap();
    assert_eq!(staged(), 1);
    git(at, &["commit", "-qm", "x"]);
    repo.stage(&paths).unwrap();
    repo.unstage(&paths[2..]).unwrap();
    assert_eq!(git(at, &["diff", "--cached", "--name-only"]), names[1]);
}

#[test]
fn a_patch_with_thousands_of_files_can_be_taken_back() {
    let (dir, repo) = empty();
    let at = dir.path();
    fs::write(at.join("a.txt"), "a\n").unwrap();
    git(at, &["add", "."]);
    commit(at);
    let folder = "a-folder-with-a-rather-long-name/and-another-one-with-a-long-name-below-it";
    // With attributes of its own the patch goes through the index.
    let text: String = (0..9000)
        .map(|i| {
            let name = match i {
                0 => ".gitattributes".into(),
                _ => format!("{folder}/generated-file-with-a-name-{i}.snapshot.txt"),
            };
            format!(
                "diff --git a/{name} b/{name}\nnew file mode 100644\n--- /dev/null\n+++ b/{name}\n@@ -0,0 +1 @@\n+x\n"
            )
        })
        .collect();
    let patch = repo.read_patch(text.as_bytes()).unwrap();
    let applied = repo.apply_as_changes(&patch).unwrap();
    assert!(at.join(folder).is_dir());
    repo.take_back_changes(&applied).unwrap();
    assert!(!at.join(folder).exists());
    assert_eq!(git(at, &["status", "--porcelain"]), "");
}

#[test]
fn signatures_shown_in_the_log_stay_out_of_messages_and_people() {
    let (dir, repo) = empty();
    let at = dir.path();
    let key = at.join("key");
    let made = Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-C", "", "-f"]).arg(&key).output();
    if !made.is_ok_and(|out| out.status.success()) {
        eprintln!("skipped: no ssh-keygen here");
        return;
    }
    let key = key.to_str().unwrap();
    let set = [("gpg.format", "ssh"), ("user.signingKey", key), ("log.showSignature", "true")];
    for (name, value) in set {
        git(at, &["config", name, value]);
    }
    let author = "--author=Bob <bob@oxel.dev>";
    git(at, &["commit", "-q", "-S", "--allow-empty", "-m", "Signed by Bob", author]);
    git(at, &["commit", "-q", "-S", "--allow-empty", "-m", "Signed by Ann"]);
    assert_eq!(repo.last_messages(5).unwrap(), ["Signed by Ann"]);
    let people = repo.people().unwrap();
    assert_eq!(people.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Bob"]);
}

#[test]
fn before_the_first_commit_files_edited_after_staging_can_be_unstaged() {
    let (dir, repo) = empty();
    let at = dir.path();
    let staged = || git(at, &["ls-files"]);
    repo.unstage_all().unwrap();
    for name in ["a.txt", "b.txt"] {
        fs::write(at.join(name), "staged\n").unwrap();
    }
    repo.stage_all().unwrap();
    for name in ["a.txt", "b.txt"] {
        fs::write(at.join(name), "edited\n").unwrap();
    }
    repo.unstage(&["a.txt"]).unwrap();
    assert_eq!(staged(), "b.txt");
    repo.unstage_all().unwrap();
    assert_eq!(staged(), "");
    for name in ["a.txt", "b.txt"] {
        assert_eq!(fs::read_to_string(at.join(name)).unwrap(), "edited\n");
    }
}
