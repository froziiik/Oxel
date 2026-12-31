use git::{
    Commit, CommitOptions, GitError, Kind, LogOptions, Operation, PushOptions, RebaseAction, Repo, ResetMode, Side,
    TreeEntryKind, WorktreeFrom, find_clones, graph, parse_github_url,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tempfile::TempDir;

/// Helper that runs git in a test directory with isolated config and fixed author.
fn git_cmd(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test Author")
        .env("GIT_AUTHOR_EMAIL", "test@oxel.dev")
        .env("GIT_COMMITTER_NAME", "Test Author")
        .env("GIT_COMMITTER_EMAIL", "test@oxel.dev")
        .env("LC_ALL", "C")
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} failed:\nstdout: {}\nstderr: {}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn init_repo() -> (TempDir, Repo) {
    let dir = TempDir::new().expect("tempdir");
    git_cmd(dir.path(), &["init", "-b", "main"]);
    git_cmd(dir.path(), &["config", "user.name", "Test Author"]);
    git_cmd(dir.path(), &["config", "user.email", "test@oxel.dev"]);
    git_cmd(dir.path(), &["config", "commit.gpgsign", "false"]);
    git_cmd(dir.path(), &["config", "core.autocrlf", "false"]);
    let repo = Repo::open(dir.path()).expect("open repo");
    (dir, repo)
}

fn init_bare_remote() -> TempDir {
    let dir = TempDir::new().expect("tempdir");
    git_cmd(dir.path(), &["init", "--bare", "-b", "main"]);
    dir
}

fn write_file(dir: &Path, rel: &str, content: &str) {
    let full = dir.join(rel);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(&full, content).expect("write file");
}

fn commit_opts(msg: &str) -> CommitOptions {
    CommitOptions { message: msg.into(), amend: false, sign: Some(false), all: false }
}

#[test]
fn status_renames_spaces_unicode_and_newline_names() {
    let (dir, repo) = init_repo();
    write_file(dir.path(), "old name.txt", "hello world\nline 2\nline 3\n");
    write_file(dir.path(), "café 日本語.txt", "unicode content\n");
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("initial")).unwrap();

    // Rename file with space
    fs::rename(dir.path().join("old name.txt"), dir.path().join("new name.txt")).unwrap();
    repo.stage(&["old name.txt", "new name.txt"]).unwrap();

    // Modify unicode file (unstaged)
    write_file(dir.path(), "café 日本語.txt", "unicode modified\n");

    // Untracked file with newline in name, which Windows doesn't have
    let nl_name = if cfg!(windows) { "line1 line2.txt" } else { "line1\nline2.txt" };
    write_file(dir.path(), nl_name, "newline file\n");

    let status = repo.status().unwrap();
    assert_eq!(status.head.branch.as_deref(), Some("main"));

    let renamed = status.files.iter().find(|f| f.path == "new name.txt").expect("renamed file");
    assert_eq!(renamed.old_path.as_deref(), Some("old name.txt"));
    assert_eq!(renamed.staged, Some(Kind::Renamed));

    let unicode = status.files.iter().find(|f| f.path == "café 日本語.txt").expect("unicode file");
    assert_eq!(unicode.unstaged, Some(Kind::Modified));

    let nl_file = status.files.iter().find(|f| f.path == nl_name).expect("newline filename");
    assert_eq!(nl_file.unstaged, Some(Kind::Untracked));

    // Diff on untracked file should be all-added
    let untracked_diff = repo.diff_file(nl_name, None, false).unwrap();
    assert!(untracked_diff.contains("+newline file"));
}

#[test]
fn stage_and_unstage_lines_edge_cases() {
    let (dir, repo) = init_repo();
    // 20-line file with no trailing newline on the last line
    let mut base_lines: Vec<String> = (1..=20).map(|i| format!("line {i}")).collect();
    let base_content = base_lines.join("\n"); // no trailing newline!
    write_file(dir.path(), "doc.txt", &base_content);
    repo.stage(&["doc.txt"]).unwrap();
    repo.commit(&commit_opts("base")).unwrap();

    // Modify first line, middle, and last line (still no newline at EOF) to create two hunks
    base_lines[0] = "FIRST EDITED".into();
    base_lines[19] = "LAST EDITED".into();
    let edited = base_lines.join("\n");
    write_file(dir.path(), "doc.txt", &edited);

    let patch = repo.diff_file("doc.txt", None, false).unwrap();
    let patch_lines: Vec<&str> = patch.lines().collect();
    let hunk_headers: Vec<usize> =
        patch_lines.iter().enumerate().filter(|(_, l)| l.starts_with("@@ ")).map(|(i, _)| i).collect();
    assert_eq!(hunk_headers.len(), 2, "expected two hunks in patch:\n{patch}");

    // Stage only the first hunk's changed lines (first line of file)
    let first_hunk_rows: Vec<usize> = patch_lines
        .iter()
        .enumerate()
        .filter(|(i, l)| *i > hunk_headers[0] && *i < hunk_headers[1] && (l.starts_with('+') || l.starts_with('-')))
        .map(|(i, _)| i)
        .collect();
    repo.stage_lines("doc.txt", &patch, &first_hunk_rows, false).unwrap();

    let staged_diff = repo.diff_file("doc.txt", None, true).unwrap();
    assert!(staged_diff.contains("+FIRST EDITED"));
    assert!(!staged_diff.contains("+LAST EDITED"));

    // Now stage the last line (no newline at EOF) from the remaining unstaged diff
    let unstaged_patch = repo.diff_file("doc.txt", None, false).unwrap();
    let last_rows: Vec<usize> = unstaged_patch
        .lines()
        .enumerate()
        .filter(|(_, l)| l.starts_with("+LAST EDITED") || l.starts_with("-line 20"))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(last_rows.len(), 2);
    repo.stage_lines("doc.txt", &unstaged_patch, &last_rows, false).unwrap();

    // Everything should now be staged
    assert!(repo.diff_file("doc.txt", None, false).unwrap().is_empty());

    // Unstage only the first hunk using reverse = true
    let full_staged = repo.diff_file("doc.txt", None, true).unwrap();
    let unstage_rows: Vec<usize> = full_staged
        .lines()
        .enumerate()
        .filter(|(_, l)| l.starts_with("+FIRST EDITED") || l.starts_with("-line 1"))
        .map(|(i, _)| i)
        .collect();
    repo.stage_lines("doc.txt", &full_staged, &unstage_rows, true).unwrap();

    let staged_after = repo.diff_file("doc.txt", None, true).unwrap();
    assert!(!staged_after.contains("+FIRST EDITED"));
    assert!(staged_after.contains("+LAST EDITED"));
}

#[test]
fn commit_amend_log_tree_blob_blame() {
    let (dir, repo) = init_repo();
    write_file(dir.path(), "src/main.rs", "fn main() {\n    println!(\"hi\");\n}\n");
    repo.stage_all().unwrap();
    let oid1 = repo.commit(&commit_opts("first commit")).unwrap();
    assert_eq!(repo.last_message().unwrap().as_deref(), Some("first commit\n"));

    // Amend message
    let mut amend = commit_opts("amended commit\n\nwith body");
    amend.amend = true;
    let oid2 = repo.commit(&amend).unwrap();
    assert_ne!(oid1, oid2);
    assert_eq!(repo.last_message().unwrap().as_deref(), Some("amended commit\n\nwith body\n"));

    let commits = repo.log(&LogOptions::default()).unwrap();
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].oid, oid2);
    assert_eq!(commits[0].subject, "amended commit");
    assert_eq!(commits[0].body, "with body");
    assert_eq!(commits[0].author, "Test Author");

    let root_tree = repo.tree("HEAD", "").unwrap();
    assert_eq!(root_tree.len(), 1);
    assert_eq!(root_tree[0].name, "src");
    assert_eq!(root_tree[0].kind, TreeEntryKind::Dir);

    let src_tree = repo.tree("HEAD", "src").unwrap();
    assert_eq!(src_tree[0].path, "src/main.rs");
    assert_eq!(src_tree[0].kind, TreeEntryKind::File);
    assert!(src_tree[0].size > 0);

    let content = repo.blob("HEAD", "src/main.rs").unwrap();
    assert_eq!(String::from_utf8(content).unwrap(), "fn main() {\n    println!(\"hi\");\n}\n");

    let blame = repo.blame("src/main.rs", "HEAD").unwrap();
    assert_eq!(blame.len(), 3);
    assert_eq!(blame[0].oid, oid2);
    assert_eq!(blame[0].author, "Test Author");
    assert_eq!(blame[0].line, 1);
    assert_eq!(blame[0].text, "fn main() {");

    let changes = repo.diff_commit(&oid2).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].0.path, "src/main.rs");
    assert!(changes[0].1.contains("+fn main()"));
}

#[test]
fn branches_ahead_behind_fetch_pull_push_and_force_with_lease() {
    let bare = init_bare_remote();
    let (dir1, repo1) = init_repo();
    git_cmd(dir1.path(), &["remote", "add", "origin", bare.path().to_str().unwrap()]);

    write_file(dir1.path(), "a.txt", "one\n");
    repo1.stage_all().unwrap();
    repo1.commit(&commit_opts("c1")).unwrap();

    let mut progress_seen = false;
    repo1
        .push(
            &PushOptions {
                remote: "origin".into(),
                branch: "main".into(),
                set_upstream: true,
                force_with_lease: false,
            },
            &mut |_| progress_seen = true,
        )
        .unwrap();

    // Clone into a second repo
    let clone_dir = TempDir::new().unwrap();
    let repo2_path = clone_dir.path().join("clone2");
    let repo2 = Repo::clone(bare.path().to_str().unwrap(), &repo2_path, &mut |_| {}).unwrap();
    git_cmd(repo2.path(), &["config", "user.name", "Test Author"]);
    git_cmd(repo2.path(), &["config", "user.email", "test@oxel.dev"]);
    git_cmd(repo2.path(), &["config", "commit.gpgsign", "false"]);

    // Make a commit in repo1 and push
    write_file(dir1.path(), "a.txt", "two\n");
    repo1.stage_all().unwrap();
    repo1.commit(&commit_opts("c2 from repo1")).unwrap();
    repo1
        .push(
            &PushOptions {
                remote: "origin".into(),
                branch: "main".into(),
                set_upstream: false,
                force_with_lease: false,
            },
            &mut |_| {},
        )
        .unwrap();

    // Make a divergent commit in repo2 WITHOUT fetching
    write_file(repo2.path(), "b.txt", "from repo2\n");
    repo2.stage_all().unwrap();
    repo2.commit(&commit_opts("c2 from repo2")).unwrap();

    // Force-with-lease must be refused because remote moved!
    let err = repo2
        .push(
            &PushOptions {
                remote: "origin".into(),
                branch: "main".into(),
                set_upstream: false,
                force_with_lease: true,
            },
            &mut |_| {},
        )
        .unwrap_err();
    assert!(matches!(err, GitError::Rejected(_)), "expected Rejected, got {err:?}");

    // Fetch in repo2 and check ahead=1, behind=1
    repo2.fetch("origin", &mut |_| {}).unwrap();
    let head = repo2.head().unwrap();
    assert_eq!(head.upstream.as_deref(), Some("origin/main"));
    assert_eq!(head.ahead, 1);
    assert_eq!(head.behind, 1);

    let branches = repo2.branches().unwrap();
    let main_br = branches.iter().find(|b| b.name == "main" && b.remote.is_none()).expect("local main");
    assert!(main_br.is_head);
    assert_eq!(main_br.ahead, 1);
    assert_eq!(main_br.behind, 1);

    // Pull with rebase brings repo2 ahead=1, behind=0, then normal push succeeds
    repo2.pull(true, &mut |_| {}).unwrap();
    let head_after = repo2.head().unwrap();
    assert_eq!(head_after.ahead, 1);
    assert_eq!(head_after.behind, 0);

    repo2
        .push(
            &PushOptions {
                remote: "origin".into(),
                branch: "main".into(),
                set_upstream: false,
                force_with_lease: false,
            },
            &mut |_| {},
        )
        .unwrap();
    let _ = progress_seen;
}

#[test]
fn checkout_pull_request_ref() {
    let bare = init_bare_remote();
    let (dir, repo) = init_repo();
    git_cmd(dir.path(), &["remote", "add", "origin", bare.path().to_str().unwrap()]);

    write_file(dir.path(), "f.txt", "base\n");
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("base")).unwrap();
    repo.push(
        &PushOptions { remote: "origin".into(), branch: "main".into(), set_upstream: true, force_with_lease: false },
        &mut |_| {},
    )
    .unwrap();

    // Create a PR commit on a branch and push it to refs/pull/7/head on the bare remote
    repo.create_branch("feat", None, true).unwrap();
    write_file(dir.path(), "pr.txt", "pr v1\n");
    repo.stage_all().unwrap();
    let pr_oid1 = repo.commit(&commit_opts("pr v1")).unwrap();
    git_cmd(dir.path(), &["push", "origin", &format!("{pr_oid1}:refs/pull/7/head")]);

    repo.switch("main").unwrap();
    let branch = repo.checkout_pull("origin", 7, None).unwrap();
    assert_eq!(branch, "pr/7");
    let head = repo.head().unwrap();
    assert_eq!(head.branch.as_deref(), Some("pr/7"));
    assert_eq!(head.oid.as_deref(), Some(pr_oid1.as_str()));

    // Advance refs/pull/7/head on remote and re-checkout_pull -> pr/7 updates
    repo.switch("feat").unwrap();
    write_file(dir.path(), "pr.txt", "pr v2\n");
    repo.stage_all().unwrap();
    let pr_oid2 = repo.commit(&commit_opts("pr v2")).unwrap();
    git_cmd(dir.path(), &["push", "origin", &format!("{pr_oid2}:refs/pull/7/head")]);

    repo.switch("main").unwrap();
    repo.checkout_pull("origin", 7, None).unwrap();
    assert_eq!(repo.head().unwrap().oid.as_deref(), Some(pr_oid2.as_str()));
}

#[test]
fn merge_conflict_resolve_continue_and_abort() {
    let (dir, repo) = init_repo();
    write_file(dir.path(), "shared.txt", "base\n");
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("base")).unwrap();

    repo.create_branch("side", None, true).unwrap();
    write_file(dir.path(), "shared.txt", "theirs\n");
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("side change")).unwrap();

    repo.switch("main").unwrap();
    write_file(dir.path(), "shared.txt", "ours\n");
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("main change")).unwrap();

    // Merge -> conflict
    let err = repo.merge("side", false).unwrap_err();
    assert!(matches!(err, GitError::Conflict(_)), "expected Conflict, got {err:?}");
    assert_eq!(repo.operation().unwrap(), Some(Operation::Merge));

    let conflicts = repo.conflicts().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].path, "shared.txt");
    assert_eq!(conflicts[0].base.as_deref(), Some(b"base\n".as_slice()));
    assert_eq!(conflicts[0].ours.as_deref(), Some(b"ours\n".as_slice()));
    assert_eq!(conflicts[0].theirs.as_deref(), Some(b"theirs\n".as_slice()));

    // Abort restores clean state
    repo.abort_operation().unwrap();
    assert_eq!(repo.operation().unwrap(), None);
    assert!(repo.conflicts().unwrap().is_empty());

    // Merge again, resolve, and continue
    let _ = repo.merge("side", false).unwrap_err();
    repo.resolve("shared.txt", b"resolved\n").unwrap();
    repo.continue_operation().unwrap();
    assert_eq!(repo.operation().unwrap(), None);
    let message = git_cmd(dir.path(), &["log", "-1", "--format=%B"]);
    assert_eq!(message.trim(), "Merge branch 'side'");
    assert_eq!(fs::read_to_string(dir.path().join("shared.txt")).unwrap(), "resolved\n");
}

#[test]
fn interactive_rebase_squash_reword_drop() {
    let (dir, repo) = init_repo();
    write_file(dir.path(), "f.txt", "0\n");
    repo.stage_all().unwrap();
    let base = repo.commit(&commit_opts("base")).unwrap();

    write_file(dir.path(), "f.txt", "1\n");
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("first\n\nWhy it was done.")).unwrap();

    write_file(dir.path(), "f.txt", "2\n");
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("second")).unwrap();

    write_file(dir.path(), "drop_me.txt", "gone\n");
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("third to drop")).unwrap();

    let mut plan = repo.rebase_plan(&base).unwrap();
    assert_eq!(plan.len(), 3);
    assert_eq!(plan[0].subject, "first");
    assert_eq!(plan[1].subject, "second");
    assert_eq!(plan[2].subject, "third to drop");

    plan[0].action = RebaseAction::Reword("reworded first".into());
    plan[1].action = RebaseAction::Squash;
    plan[2].action = RebaseAction::Drop;

    repo.run_rebase(&base, &plan).unwrap();

    let commits = repo.log(&LogOptions::default()).unwrap();
    assert_eq!(commits.len(), 2, "expected base + 1 squashed commit, got {commits:?}");
    assert!(commits[0].subject.contains("reworded first"));
    assert!(commits[0].body.contains("Why it was done."));
    assert!(commits[0].body.contains("second") || commits[0].subject.contains("second"));
    assert!(!dir.path().join("drop_me.txt").exists());
    assert_eq!(fs::read_to_string(dir.path().join("f.txt")).unwrap(), "2\n");
}

#[test]
fn undo_commit_merge_and_refused_when_branch_moved() {
    let (dir, repo) = init_repo();
    write_file(dir.path(), "a.txt", "v1\n");
    repo.stage_all().unwrap();
    let base_oid = repo.commit(&commit_opts("base")).unwrap();

    // Commit and undo it while keeping an unrelated working tree edit
    write_file(dir.path(), "b.txt", "new\n");
    repo.stage_all().unwrap();
    let c2 = repo.commit(&commit_opts("add b")).unwrap();
    write_file(dir.path(), "a.txt", "dirty worktree\n");

    let undone = repo.undo_last().unwrap();
    assert_eq!(undone.what, "commit");
    assert_eq!(undone.old_oid, base_oid);
    assert_eq!(undone.new_oid, c2);
    assert_eq!(repo.head().unwrap().oid.as_deref(), Some(base_oid.as_str()));
    assert_eq!(fs::read_to_string(dir.path().join("a.txt")).unwrap(), "dirty worktree\n");

    // Clean worktree, test undo after merge
    repo.discard(&["a.txt"]).unwrap();
    repo.create_branch("feature", None, true).unwrap();
    write_file(dir.path(), "feat.txt", "hi\n");
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("feat")).unwrap();

    repo.switch("main").unwrap();
    repo.merge("feature", true).unwrap();
    let merged_oid = repo.head().unwrap().oid.unwrap();
    assert_ne!(merged_oid, base_oid);

    repo.undo_last().unwrap();
    assert_eq!(repo.head().unwrap().oid.as_deref(), Some(base_oid.as_str()));

    // Now make a commit via Repo, then move the branch externally -> undo must be refused
    write_file(dir.path(), "c.txt", "1\n");
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("recorded")).unwrap();

    write_file(dir.path(), "d.txt", "2\n");
    git_cmd(dir.path(), &["add", "d.txt"]);
    git_cmd(dir.path(), &["commit", "-m", "external move"]);

    let err = repo.undo_last().unwrap_err();
    assert!(matches!(err, GitError::UndoBlocked(_)), "expected UndoBlocked, got {err:?}");
}

#[test]
fn discard_and_reset_hard_snapshot_and_restore() {
    let (dir, repo) = init_repo();
    write_file(dir.path(), "tracked.txt", "original\n");
    repo.stage_all().unwrap();
    let oid = repo.commit(&commit_opts("init")).unwrap();

    // Modify tracked file and add untracked file, then discard both
    write_file(dir.path(), "tracked.txt", "precious edit\n");
    write_file(dir.path(), "untracked.txt", "precious untracked\n");
    repo.discard(&["tracked.txt", "untracked.txt"]).unwrap();

    assert_eq!(fs::read_to_string(dir.path().join("tracked.txt")).unwrap(), "original\n");
    assert!(!dir.path().join("untracked.txt").exists());

    let snaps = repo.snapshots().unwrap();
    assert_eq!(snaps.len(), 1);
    repo.restore_snapshot(&snaps[0].id).unwrap();

    assert_eq!(fs::read_to_string(dir.path().join("tracked.txt")).unwrap(), "precious edit\n");
    assert_eq!(fs::read_to_string(dir.path().join("untracked.txt")).unwrap(), "precious untracked\n");

    // Reset --hard also saves a snapshot
    repo.reset(&oid, ResetMode::Hard).unwrap();
    assert_eq!(repo.snapshots().unwrap().len(), 3);
}

#[test]
fn graph_for_merge_commit() {
    let make = |oid: &str, parents: &[&str]| Commit {
        oid: oid.into(),
        parents: parents.iter().map(|s| (*s).into()).collect(),
        author: "A".into(),
        email: "a@b".into(),
        time: 0,
        subject: oid.into(),
        body: String::new(),
        refs: vec![],
    };

    // History: M merges C1 (main) and C2 (side), both descending from B
    let commits = vec![make("M", &["C1", "C2"]), make("C2", &["B"]), make("C1", &["B"]), make("B", &[])];

    let rows = graph(&commits);
    assert_eq!(rows.len(), 4);
    // Merge commit M sits on lane 0 and spawns lines to lane 0 (C1) and lane 1 (C2)
    assert_eq!(rows[0].lane, 0);
    assert!(rows[0].lanes.iter().any(|l| l.from == 0 && l.to == 0));
    assert!(rows[0].lanes.iter().any(|l| l.from == 0 && l.to == 1));
    // C2 is on lane 1, C1 is on lane 0, B is on lane 0
    assert_eq!(rows[1].lane, 1);
    assert_eq!(rows[2].lane, 0);
    assert_eq!(rows[3].lane, 0);
    // Main branch color stays stable from M -> C1
    let m_to_c1 = rows[0].lanes.iter().find(|l| l.from == 0 && l.to == 0).unwrap();
    let c1_to_b = rows[2].lanes.iter().find(|l| l.from == 0).unwrap();
    assert_eq!(m_to_c1.color, c1_to_b.color);
}

#[test]
fn github_url_parsing() {
    assert_eq!(parse_github_url("https://github.com/owner/repo"), Some("owner/repo".into()));
    assert_eq!(parse_github_url("https://github.com/owner/repo.git"), Some("owner/repo".into()));
    assert_eq!(parse_github_url("https://user@github.com/owner/repo.git/"), Some("owner/repo".into()));
    assert_eq!(parse_github_url("git@github.com:owner/repo"), Some("owner/repo".into()));
    assert_eq!(parse_github_url("git@github.com:owner/repo.git"), Some("owner/repo".into()));
    assert_eq!(parse_github_url("ssh://git@github.com/owner/repo.git"), Some("owner/repo".into()));
    assert_eq!(parse_github_url("ssh://git@github.com:22/owner/repo"), Some("owner/repo".into()));
    assert_eq!(parse_github_url("https://gitlab.com/owner/repo.git"), None);
    assert_eq!(parse_github_url("https://github.com/only-owner"), None);
}

#[test]
fn names_starting_with_dash_are_refused() {
    let (_dir, repo) = init_repo();
    assert!(matches!(repo.switch("-evil"), Err(GitError::InvalidInput(_))));
    assert!(matches!(repo.create_branch("-bad", None, false), Err(GitError::InvalidInput(_))));
    assert!(matches!(repo.delete_branch("-f", false), Err(GitError::InvalidInput(_))));
    assert!(matches!(repo.merge("--no-ff", false), Err(GitError::InvalidInput(_))));
    assert!(matches!(repo.rebase("-i"), Err(GitError::InvalidInput(_))));
    assert!(matches!(repo.reset("--hard", ResetMode::Soft), Err(GitError::InvalidInput(_))));
    assert!(matches!(repo.create_tag("-v1", "HEAD", None), Err(GitError::InvalidInput(_))));
    assert!(matches!(repo.fetch("--all", &mut |_| {}), Err(GitError::InvalidInput(_))));
}

#[test]
fn stash_worktrees_find_clones_and_watch() {
    let (dir, repo) = init_repo();
    git_cmd(dir.path(), &["remote", "add", "origin", "git@github.com:acme/oxel.git"]);
    write_file(dir.path(), "a.txt", "init\n");
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("init")).unwrap();

    // Stash
    write_file(dir.path(), "a.txt", "stashed\n");
    repo.stash(Some("wip"), false).unwrap();
    let stashes = repo.stashes().unwrap();
    assert_eq!(stashes.len(), 1);
    assert!(stashes[0].message.contains("wip"));
    repo.stash_apply(&stashes[0].oid, true).unwrap();
    assert!(repo.stashes().unwrap().is_empty());
    assert_eq!(fs::read_to_string(dir.path().join("a.txt")).unwrap(), "stashed\n");
    repo.discard(&["a.txt"]).unwrap();

    // Worktrees
    repo.create_branch("wt-branch", None, false).unwrap();
    let wt_parent = TempDir::new().unwrap();
    let wt_path = wt_parent.path().join("linked");
    repo.add_worktree(&wt_path, &WorktreeFrom::Branch("wt-branch".into())).unwrap();
    let wts = repo.worktrees().unwrap();
    assert_eq!(wts.len(), 2);
    repo.remove_worktree(&wt_path, true).unwrap();
    assert_eq!(repo.worktrees().unwrap().len(), 1);

    // find_clones
    let parent_dir = dir.path().parent().unwrap().to_path_buf();
    let found = find_clones(&[dir.path().to_path_buf()], 2);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].1[0].github.as_deref(), Some("acme/oxel"));
    let _ = parent_dir;

    // watch
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&hits);
    let _watcher = repo
        .watch(Box::new(move || {
            hits_clone.fetch_add(1, Ordering::Relaxed);
        }))
        .unwrap();
    std::thread::sleep(Duration::from_millis(50));
    write_file(dir.path(), "watched.txt", "ping\n");
    std::thread::sleep(Duration::from_millis(350));
    assert!(hits.load(Ordering::Relaxed) >= 1, "expected watcher callback to fire");

    // Files git ignores don't count
    write_file(dir.path(), ".gitignore", "target/\n");
    write_file(dir.path(), "target/first.o", "x");
    std::thread::sleep(Duration::from_millis(900));
    let before = hits.load(Ordering::Relaxed);
    write_file(dir.path(), "target/second.o", "x");
    std::thread::sleep(Duration::from_millis(900));
    assert_eq!(hits.load(Ordering::Relaxed), before);
    let _: PathBuf = repo.path().to_path_buf();
}

/// Two commits that change the same line, on `main` and `side`. Leaves `main` checked out.
fn diverged(dir: &Path, repo: &Repo) -> String {
    write_file(dir, "f.txt", "base\n");
    repo.stage_all().unwrap();
    let base = repo.commit(&commit_opts("base")).unwrap();
    repo.create_branch("side", None, true).unwrap();
    write_file(dir, "f.txt", "side\n");
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("side change")).unwrap();
    repo.switch("main").unwrap();
    write_file(dir, "f.txt", "main\n");
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("main change")).unwrap();
    base
}

#[test]
fn a_reworded_rebase_survives_a_conflict_and_can_be_undone() {
    let (dir, repo) = init_repo();
    let base = diverged(dir.path(), &repo);
    repo.switch("side").unwrap();
    let old = repo.head().unwrap().oid.unwrap();

    let mut plan = repo.rebase_plan(&base).unwrap();
    plan[0].action = RebaseAction::Reword("a better message".into());
    let err = repo.run_rebase("main", &plan).unwrap_err();
    assert!(matches!(err, GitError::Conflict(_)), "expected Conflict, got {err:?}");
    assert!(repo.run_rebase("main", &plan).is_err(), "a second one must not start");

    repo.resolve("f.txt", b"both\n").unwrap();
    repo.continue_operation().unwrap();
    assert_eq!(repo.operation().unwrap(), None);
    assert_eq!(repo.last_message().unwrap().unwrap().trim(), "a better message");
    let left = fs::read_dir(repo.git_dir().join("oxel")).unwrap().flatten();
    assert!(left.map(|e| e.file_name()).all(|n| !n.to_string_lossy().starts_with("re")));

    repo.undo_last().unwrap();
    assert_eq!(repo.head().unwrap().oid, Some(old));
}

#[test]
fn a_side_can_be_taken_whole_even_if_it_deletes_the_file() {
    let (dir, repo) = init_repo();
    diverged(dir.path(), &repo);
    repo.merge("side", false).unwrap_err();
    repo.take_side("f.txt", Side::Theirs).unwrap();
    assert!(repo.conflicts().unwrap().is_empty());
    assert_eq!(fs::read_to_string(dir.path().join("f.txt")).unwrap(), "side\n");
    repo.continue_operation().unwrap();

    // Changed here, deleted there. The bytes aren't text.
    fs::write(dir.path().join("logo.bin"), [0u8, 159, 146, 150]).unwrap();
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("add logo")).unwrap();
    repo.create_branch("gone", None, true).unwrap();
    fs::remove_file(dir.path().join("logo.bin")).unwrap();
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("remove logo")).unwrap();
    repo.switch("main").unwrap();
    fs::write(dir.path().join("logo.bin"), [0u8, 159, 146, 151]).unwrap();
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("change logo")).unwrap();

    repo.merge("gone", false).unwrap_err();
    repo.take_side("logo.bin", Side::Ours).unwrap();
    assert_eq!(fs::read(dir.path().join("logo.bin")).unwrap(), [0u8, 159, 146, 151]);
    repo.abort_operation().unwrap();
    repo.merge("gone", false).unwrap_err();
    repo.take_side("logo.bin", Side::Theirs).unwrap();
    assert!(!dir.path().join("logo.bin").exists());
    assert!(repo.conflicts().unwrap().is_empty());
}

#[test]
fn aborting_a_merge_keeps_what_was_resolved() {
    let (dir, repo) = init_repo();
    diverged(dir.path(), &repo);
    repo.merge("side", false).unwrap_err();
    write_file(dir.path(), "f.txt", "an hour of work\n");
    repo.abort_operation().unwrap();
    assert_eq!(fs::read_to_string(dir.path().join("f.txt")).unwrap(), "main\n");
    let snapshot = repo.snapshots().unwrap().remove(0);
    repo.restore_snapshot(&snapshot.id).unwrap();
    assert_eq!(fs::read_to_string(dir.path().join("f.txt")).unwrap(), "an hour of work\n");
    assert_eq!(repo.snapshots().unwrap().len(), 2, "what the restore replaced is kept too");
}

#[test]
fn a_pull_request_of_the_same_repository_can_be_pushed_back() {
    let bare = init_bare_remote();
    let (dir, repo) = init_repo();
    git_cmd(dir.path(), &["remote", "add", "origin", bare.path().to_str().unwrap()]);
    diverged(dir.path(), &repo);
    git_cmd(dir.path(), &["push", "origin", "side"]);
    git_cmd(dir.path(), &["branch", "-D", "side"]);

    assert_eq!(repo.checkout_pull("origin", 3, Some("side")).unwrap(), "side");
    let head = repo.head().unwrap();
    assert_eq!(head.branch.as_deref(), Some("side"));
    assert_eq!(head.upstream.as_deref(), Some("origin/side"));

    // The branch is gone after merging, but the pull request's commits stay.
    git_cmd(dir.path(), &["push", "origin", "side:refs/pull/3/head", ":side"]);
    repo.switch("main").unwrap();
    assert_eq!(repo.checkout_pull("origin", 3, Some("side")).unwrap(), "pr/3");

    // Force pushed: follows, unless there are commits of one's own.
    repo.switch("main").unwrap();
    git_cmd(dir.path(), &["push", "-f", "origin", "main:refs/pull/3/head"]);
    repo.checkout_pull("origin", 3, None).unwrap();
    assert_eq!(repo.last_message().unwrap().unwrap().trim(), "main change");
    write_file(dir.path(), "mine.txt", "mine\n");
    repo.stage_all().unwrap();
    let mine = repo.commit(&commit_opts("mine")).unwrap();
    git_cmd(dir.path(), &["push", "-f", "origin", "main~1:refs/pull/3/head"]);
    repo.checkout_pull("origin", 3, None).unwrap();
    assert_eq!(repo.head().unwrap().oid, Some(mine));
}

#[test]
fn lines_of_a_renamed_file_can_be_unstaged() {
    let (dir, repo) = init_repo();
    write_file(dir.path(), "old.txt", "1\n2\n3\n4\n5\n6\n7\n8\n");
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("init")).unwrap();
    fs::remove_file(dir.path().join("old.txt")).unwrap();
    write_file(dir.path(), "new.txt", "1\n2\n3\n4\n5\n6\n7\neight\n");
    repo.stage_all().unwrap();

    let patch = repo.diff_file("new.txt", Some("old.txt"), true).unwrap();
    let changed: Vec<usize> =
        patch.lines().enumerate().filter(|(_, l)| *l == "-8" || *l == "+eight").map(|(i, _)| i).collect();
    assert_eq!(changed.len(), 2, "{patch}");
    repo.stage_lines("new.txt", &patch, &changed, true).unwrap();
    assert_eq!(git_cmd(dir.path(), &["show", ":new.txt"]).lines().last(), Some("8"));
    assert_eq!(repo.status().unwrap().files.iter().filter(|f| f.staged == Some(Kind::Renamed)).count(), 1);
}

#[test]
fn history_leaves_out_stashes_and_snapshots() {
    let (dir, repo) = init_repo();
    write_file(dir.path(), "a.txt", "1\n");
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("init")).unwrap();
    write_file(dir.path(), "a.txt", "2\n");
    repo.stash(Some("wip"), true).unwrap();
    write_file(dir.path(), "a.txt", "3\n");
    repo.discard(&["a.txt"]).unwrap();
    let all = LogOptions { all: true, limit: 50, ..LogOptions::default() };
    assert_eq!(repo.log(&all).unwrap().len(), 1);
}

#[test]
fn a_push_after_rewriting_is_told_apart_from_missing_commits() {
    let bare = init_bare_remote();
    let (dir, repo) = init_repo();
    git_cmd(dir.path(), &["remote", "add", "origin", bare.path().to_str().unwrap()]);
    let push = |repo: &Repo, force| {
        let (remote, branch) = ("origin".into(), "main".into());
        repo.push(&PushOptions { remote, branch, set_upstream: false, force_with_lease: force }, &mut |_| {})
    };
    write_file(dir.path(), "a.txt", "one\n");
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("one")).unwrap();
    push(&repo, false).unwrap();

    repo.commit(&CommitOptions { amend: true, ..commit_opts("one, better") }).unwrap();
    let err = push(&repo, false).unwrap_err();
    assert!(matches!(err, GitError::Rewritten(_)), "expected Rewritten, got {err:?}");
    push(&repo, true).unwrap();

    // Someone else pushed in between. Amending here as well doesn't make their commit ours.
    let elsewhere = TempDir::new().unwrap();
    let other = Repo::clone(bare.path().to_str().unwrap(), elsewhere.path().join("other"), &mut |_| {}).unwrap();
    git_cmd(other.path(), &["commit", "--allow-empty", "-m", "theirs"]);
    git_cmd(other.path(), &["push", "origin", "HEAD:main"]);
    repo.commit(&CommitOptions { amend: true, ..commit_opts("one, best") }).unwrap();
    for _ in 0..2 {
        let err = push(&repo, false).unwrap_err();
        assert!(matches!(err, GitError::Rejected(_)), "expected Rejected, got {err:?}");
        repo.fetch("origin", &mut |_| {}).unwrap();
    }
}

#[test]
fn a_clone_follows_a_branch_with_a_new_name() {
    let bare = init_bare_remote();
    let (dir, repo) = init_repo();
    git_cmd(dir.path(), &["remote", "add", "origin", bare.path().to_str().unwrap()]);
    write_file(dir.path(), "a.txt", "one\n");
    repo.stage_all().unwrap();
    repo.commit(&commit_opts("c1")).unwrap();
    git_cmd(dir.path(), &["push", "-u", "origin", "main"]);
    write_file(dir.path(), "a.txt", "not committed\n");

    // Before the remote has the new name, nothing changes.
    assert!(repo.follow_rename("origin", "main", "trunk").is_err());
    assert_eq!(git_cmd(dir.path(), &["branch", "--show-current"]), "main");

    git_cmd(bare.path(), &["branch", "-m", "main", "trunk"]);
    repo.follow_rename("origin", "main", "trunk").unwrap();
    assert_eq!(git_cmd(dir.path(), &["branch", "--show-current"]), "trunk");
    assert_eq!(git_cmd(dir.path(), &["rev-parse", "--abbrev-ref", "trunk@{upstream}"]), "origin/trunk");
    assert_eq!(git_cmd(dir.path(), &["rev-parse", "--abbrev-ref", "origin/HEAD"]), "origin/trunk");
    assert_eq!(git_cmd(dir.path(), &["branch", "--list", "main"]), "");
    assert_eq!(fs::read_to_string(dir.path().join("a.txt")).unwrap(), "not committed\n");
}
