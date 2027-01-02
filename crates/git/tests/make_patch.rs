//! Making patches from commits and working-copy changes.

use git::{CommitOptions, GitError, Repo};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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

#[track_caller]
fn git_with_stdin(dir: &Path, args: &[&str], input: &[u8]) {
    let mut child = Command::new("git")
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

impl World {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let work = dir.path().join("work");
        fs::create_dir(&work).unwrap();
        git(&work, &["init", "-q", "-b", "main"]);
        for (key, value) in [
            ("user.name", "Mona"),
            ("user.email", "mona@example.com"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
            // While git 2.54 packs files in the background, a commit sometimes "could not parse HEAD".
            ("maintenance.auto", "false"),
        ] {
            git(&work, &["config", key, value]);
        }
        let repo = Repo::open(&work).unwrap();
        Self { _dir: dir, work, repo }
    }

    fn write_bytes(&self, file: &str, bytes: &[u8]) {
        let path = self.work.join(file);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    fn write(&self, file: &str, text: &str) {
        self.write_bytes(file, text.as_bytes());
    }

    fn git(&self, args: &[&str]) -> String {
        git(&self.work, args)
    }

    fn commit(&self, file: &str, bytes: &[u8], message: &str) -> String {
        self.write_bytes(file, bytes);
        self.git(&["add", "--", file]);
        self.repo.commit(&CommitOptions { message: message.into(), amend: false, sign: None, all: false }).unwrap()
    }

    fn clone_to(&self, name: &str) -> PathBuf {
        let dest = self._dir.path().join(name);
        git(
            self._dir.path(),
            &["clone", "-q", "-c", "core.autocrlf=false", self.work.to_str().unwrap(), dest.to_str().unwrap()],
        );
        for (key, value) in [
            ("user.name", "Mona"),
            ("user.email", "mona@example.com"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            git(&dest, &["config", key, value]);
        }
        dest
    }
}

#[test]
fn patch_of_commits_handles_spaces_umlauts_binary_and_applies_in_clone() {
    let w = World::new();
    w.commit("base.txt", b"base\n", "Initial commit");
    let clone = w.clone_to("clone");

    let c1 = w.commit("über Ordner/my file äöü.txt", "Grüße aus München\n".as_bytes(), "Add Grüße für äöü");
    let binary = [0u8, 1, 2, 3, 0xff, 0xfe, 0x00, 0x42, 0x80, 0x7f];
    let c2 = w.commit("assets/icon ä.bin", &binary, "Add binary asset");

    let patch = w.repo.patch_of_commits(&[&c1, &c2]).unwrap();
    git_with_stdin(&clone, &["am", "--3way"], &patch);

    let orig_tree = w.git(&["rev-parse", "HEAD^{tree}"]);
    let clone_tree = git(&clone, &["rev-parse", "HEAD^{tree}"]);
    assert_eq!(orig_tree, clone_tree);
    assert_eq!(fs::read(clone.join("assets/icon ä.bin")).unwrap(), binary);
    assert_eq!(fs::read_to_string(clone.join("über Ordner/my file äöü.txt")).unwrap(), "Grüße aus München\n");
}

#[test]
fn hostile_format_and_diff_settings_do_not_affect_patches() {
    let w = World::new();
    w.write(".gitattributes", "*.bin diff=bin\n");
    w.git(&["add", ".gitattributes"]);
    w.commit("a.txt", b"one\n", "Initial");
    let clone = w.clone_to("clone");

    let c1 = w.commit("a.txt", b"two\n", "Change a");
    let c2 = w.commit("data.bin", &[0u8, 0xff, 1, 2, 0, 9], "Add binary");

    for (k, v) in [
        ("format.attach", "true"),
        ("format.signOff", "true"),
        ("format.thread", "shallow"),
        ("format.coverLetter", "true"),
        ("format.headers", "X-Hostile: yes"),
        ("format.to", "nobody@example.com"),
        ("format.cc", "cc@example.com"),
        ("format.subjectPrefix", "HOSTILE"),
        ("format.noprefix", "true"),
        ("format.suffix", ".hostile"),
        ("diff.noprefix", "true"),
        ("diff.mnemonicPrefix", "true"),
        ("diff.external", "/usr/bin/false"),
        ("diff.bin.textconv", "/usr/bin/false"),
    ] {
        w.git(&["config", k, v]);
    }

    let patch = w.repo.patch_of_commits(&[&c1, &c2]).unwrap();
    let text = String::from_utf8_lossy(&patch);
    assert!(!text.contains("X-Hostile"), "header leaked:\n{text}");
    assert!(!text.contains("nobody@example.com"), "To leaked:\n{text}");
    assert!(!text.contains("cc@example.com"), "Cc leaked:\n{text}");
    assert!(!text.contains("Signed-off-by:"), "signoff leaked:\n{text}");
    assert!(!text.contains("HOSTILE"), "subjectPrefix leaked:\n{text}");
    assert!(!text.contains("multipart/mixed"), "attach leaked:\n{text}");
    assert!(!text.contains("Message-ID:"), "thread leaked:\n{text}");
    assert!(text.contains("diff --git a/a.txt b/a.txt"), "prefix broken:\n{text}");

    git_with_stdin(&clone, &["am"], &patch);
    assert_eq!(w.git(&["rev-parse", "HEAD^{tree}"]), git(&clone, &["rev-parse", "HEAD^{tree}"]));

    // Also verify save_patches ignores hostile format.suffix and applies cleanly.
    let out_dir = w._dir.path().join("saved");
    let files = w.repo.save_patches(&[&c1, &c2], &out_dir).unwrap();
    assert_eq!(files.len(), 2);
    assert!(files[0].file_name().unwrap().to_string_lossy().starts_with("0001-"));
    assert!(files[0].file_name().unwrap().to_string_lossy().ends_with(".patch"));
    assert!(files[1].file_name().unwrap().to_string_lossy().starts_with("0002-"));
    assert!(files[1].file_name().unwrap().to_string_lossy().ends_with(".patch"));
}

#[test]
fn merge_commit_empty_list_and_dash_names_are_refused() {
    let w = World::new();
    w.commit("base.txt", b"base\n", "base");
    w.git(&["switch", "-q", "-c", "side"]);
    w.commit("side.txt", b"side\n", "side");
    w.git(&["switch", "-q", "main"]);
    w.commit("main.txt", b"main\n", "main");
    w.git(&["merge", "--no-ff", "-q", "-m", "merge side", "side"]);
    let merge_oid = w.git(&["rev-parse", "HEAD"]);

    let err = w.repo.patch_of_commits(&[&merge_oid]).unwrap_err();
    assert!(matches!(err, GitError::InvalidInput(_)), "{err:?}");

    let err = w.repo.patch_of_commits(&[]).unwrap_err();
    assert!(matches!(err, GitError::InvalidInput(_)), "{err:?}");

    let err = w.repo.patch_of_commits(&["--bad"]).unwrap_err();
    assert!(matches!(err, GitError::InvalidInput(_)), "{err:?}");

    let err = w.repo.commits_up_from("--bad").unwrap_err();
    assert!(matches!(err, GitError::InvalidInput(_)), "{err:?}");
}

#[test]
fn commits_up_from_returns_oldest_first_without_merges_and_checks_limits() {
    let w = World::new();
    let c1 = w.commit("a.txt", b"1\n", "first");
    w.git(&["switch", "-q", "-c", "side"]);
    let side = w.commit("side.txt", b"s\n", "side");
    w.git(&["switch", "-q", "main"]);
    let c2 = w.commit("b.txt", b"2\n", "second");
    w.git(&["merge", "--no-ff", "-q", "-m", "merge side", "side"]);
    let merge = w.git(&["rev-parse", "HEAD"]);
    let c3 = w.commit("c.txt", b"3\n", "third");

    let list = w.repo.commits_up_from(&c1).unwrap();
    assert_eq!(list.first(), Some(&c1));
    assert_eq!(list.last(), Some(&c3));
    assert!(list.contains(&c2));
    assert!(list.contains(&side));
    assert!(!list.contains(&merge));
    assert_eq!(list.len(), 4);

    // Non-ancestor is refused.
    w.git(&["switch", "-q", "-c", "other", &c1]);
    let other = w.commit("other.txt", b"o\n", "other");
    w.git(&["switch", "-q", "main"]);
    let err = w.repo.commits_up_from(&other).unwrap_err();
    assert!(matches!(err, GitError::InvalidInput(_)), "{err:?}");

    // More than 200 commits is refused.
    let w2 = World::new();
    let first = w2.commit("f.txt", b"0\n", "c0");
    for i in 1..=200 {
        w2.git(&["commit", "--allow-empty", "-q", "-m", &format!("c{i}")]);
    }
    let err = w2.repo.commits_up_from(&first).unwrap_err();
    assert!(matches!(err, GitError::InvalidInput(_)), "{err:?}");
}

#[test]
fn save_patches_refuses_existing_file_without_writing_anything() {
    let w = World::new();
    let c1 = w.commit("a.txt", b"1\n", "First change");
    let c2 = w.commit("b.txt", b"2\n", "Second change");

    let out_dir = w._dir.path().join("patches");
    fs::create_dir(&out_dir).unwrap();
    let clash = out_dir.join("0002-Second-change.patch");
    fs::write(&clash, "do not overwrite").unwrap();

    let err = w.repo.save_patches(&[&c1, &c2], &out_dir).unwrap_err();
    match err {
        GitError::InvalidInput(msg) => assert!(msg.contains("0002-Second-change.patch"), "{msg}"),
        other => panic!("expected InvalidInput, got {other:?}"),
    }
    // Neither the clashing file nor the first patch was written/replaced.
    assert_eq!(fs::read_to_string(&clash).unwrap(), "do not overwrite");
    assert!(!out_dir.join("0001-First-change.patch").exists());
}

#[test]
fn patch_of_changes_leaves_index_untouched_includes_untracked_excludes_ignored_and_applies() {
    let w = World::new();
    w.write(".gitignore", "*.ignored\n");
    w.commit(".gitignore", b"*.ignored\n", "Add gitignore");
    w.commit("tracked.txt", b"before\n", "Add tracked");
    let clone = w.clone_to("clone");

    // No changes yet -> InvalidInput "There are no changes."
    let err = w.repo.patch_of_changes(false).unwrap_err();
    match err {
        GitError::InvalidInput(msg) => assert_eq!(msg, "There are no changes."),
        other => panic!("expected InvalidInput, got {other:?}"),
    }

    // Mix of staged, unstaged, untracked (with spaces/umlauts and binary), and ignored.
    w.write("tracked.txt", "staged\n");
    w.git(&["add", "tracked.txt"]);
    w.write("tracked.txt", "unstaged\n");
    w.write("new file ä.txt", "untracked content\n");
    let bin = [0u8, 0xff, 0x10, 0x20, 0x00, 0x30];
    w.write_bytes("raw.bin", &bin);
    w.write("skip.ignored", "ignored\n");

    let status_before = w.git(&["status", "--porcelain"]);
    let cached_before = w.git(&["diff", "--cached"]);

    let staged_patch = w.repo.patch_of_changes(true).unwrap();
    let all_patch = w.repo.patch_of_changes(false).unwrap();

    assert_eq!(w.git(&["status", "--porcelain"]), status_before);
    assert_eq!(w.git(&["diff", "--cached"]), cached_before);

    let staged_str = String::from_utf8_lossy(&staged_patch);
    assert!(staged_str.contains("+staged"));
    assert!(!staged_str.contains("new file ä.txt"));

    let all_str = String::from_utf8_lossy(&all_patch);
    assert!(!all_str.contains("skip.ignored"));

    // Apply all_patch in the second clone and compare working trees (excluding .git and ignored).
    git_with_stdin(&clone, &["apply", "--binary"], &all_patch);
    assert_eq!(fs::read_to_string(clone.join("tracked.txt")).unwrap(), "unstaged\n");
    assert_eq!(fs::read_to_string(clone.join("new file ä.txt")).unwrap(), "untracked content\n");
    assert_eq!(fs::read(clone.join("raw.bin")).unwrap(), bin);
    assert!(!clone.join("skip.ignored").exists());
}

#[test]
fn patch_of_changes_works_before_first_commit() {
    let w = World::new();
    // Unborn HEAD with no files -> no changes.
    let err = w.repo.patch_of_changes(false).unwrap_err();
    assert!(matches!(err, GitError::InvalidInput(msg) if msg == "There are no changes."));

    w.write("hello.txt", "world\n");
    let patch = w.repo.patch_of_changes(false).unwrap();
    assert!(String::from_utf8_lossy(&patch).contains("+world"));
    // Real index is still empty (hello.txt remains untracked).
    assert_eq!(w.git(&["status", "--porcelain"]), "?? hello.txt");
    let err = w.repo.patch_of_changes(true).unwrap_err();
    assert!(matches!(err, GitError::InvalidInput(msg) if msg == "There are no changes."));
}
