use crate::run::validate_name;
use crate::status::{Kind, parse_kind};
use crate::{GitError, Repo, Result};
use std::ffi::OsString;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub old_path: Option<String>,
    pub kind: Kind,
}

impl Repo {
    /// Unified diff for a single file. Untracked files are returned as an all-added patch. With the
    /// old path of a renamed file, only what changed in it shows. Unstaged patches name the whole object, by which
    /// `edit_hunk` knows whether the file is still the one that was compared.
    pub fn diff_file(&self, path: &str, old_path: Option<&str>, staged: bool) -> Result<String> {
        self.diff_file_with_context(path, old_path, staged, 3)
    }

    pub fn diff_file_with_context(
        &self,
        path: &str,
        old_path: Option<&str>,
        staged: bool,
        context: u8,
    ) -> Result<String> {
        if path.is_empty() {
            return Err(GitError::InvalidInput("path cannot be empty".into()));
        }
        let ctx = format!("-U{context}");
        if staged {
            let mut args =
                vec!["--literal-pathspecs", "diff", "--no-ext-diff", "--no-color", &ctx, "--cached", "-M", "--"];
            args.extend(old_path);
            args.push(path);
            return Ok(self.git_read(args)?.stdout_string());
        }

        let tracked =
            self.git_read_raw(["--literal-pathspecs", "ls-files", "--error-unmatch", "--", path])?.status.success();
        if !tracked {
            return self.diff_untracked(path);
        }

        let out = self.git_read([
            "--literal-pathspecs",
            "diff",
            "--no-ext-diff",
            "--no-color",
            "--full-index",
            &ctx,
            "--",
            path,
        ])?;
        Ok(out.stdout_string())
    }

    fn diff_untracked(&self, path: &str) -> Result<String> {
        let full = self.place(path)?;
        let meta = std::fs::symlink_metadata(&full).map_err(|_| GitError::NotFound(path.to_owned()))?;
        if meta.is_symlink() {
            return Err(GitError::InvalidInput(format!("{path} is a link")));
        }
        let out = self.git_read_raw([
            "--literal-pathspecs",
            "diff",
            "--no-ext-diff",
            "--no-color",
            "--full-index",
            "--no-index",
            "--",
            "/dev/null",
            path,
        ])?;
        // `git diff --no-index` exits with 1 when files differ.
        if out.status.code() == Some(0) || out.status.code() == Some(1) {
            Ok(out.stdout_string())
        } else {
            Err(GitError::Command { what: "diff".into(), stderr: out.stderr_string() })
        }
    }

    /// Per-file changes and patches introduced by a single commit.
    pub fn diff_commit(&self, oid: &str) -> Result<Vec<(FileChange, String)>> {
        self.diff_commit_with_context(oid, 3)
    }

    pub fn diff_commit_with_context(&self, oid: &str, context: u8) -> Result<Vec<(FileChange, String)>> {
        validate_name(oid, "commit oid")?;
        let status_out =
            self.git_read(["diff-tree", "--root", "--no-commit-id", "-r", "--name-status", "-z", "-M", oid])?;
        let changes = parse_name_status_z(&status_out.stdout);
        let ctx = format!("-U{context}");
        let patch_out = self.git_read([
            "diff-tree",
            "--root",
            "--no-commit-id",
            "-r",
            "-p",
            "--no-ext-diff",
            "--no-color",
            &ctx,
            "-M",
            oid,
        ])?;
        Ok(pair_changes_with_patches(changes, &patch_out.stdout_string()))
    }

    /// Per-file changes and patches between two revisions.
    pub fn diff_range(&self, from: &str, to: &str) -> Result<Vec<(FileChange, String)>> {
        self.diff_range_with_context(from, to, 3)
    }

    pub fn diff_range_with_context(&self, from: &str, to: &str, context: u8) -> Result<Vec<(FileChange, String)>> {
        validate_name(from, "from revision")?;
        validate_name(to, "to revision")?;
        let status_out = self.git_read(["diff", "--name-status", "-z", "-M", from, to])?;
        let changes = parse_name_status_z(&status_out.stdout);
        let ctx = format!("-U{context}");
        // Git's own settings could show submodules and converted files without the part by which files are told apart.
        let plain = ["diff", "--no-ext-diff", "--no-textconv", "--no-color", "--submodule=short"];
        let patch_out = self.git_read([&plain[..], &[&ctx, "-M", from, to]].concat())?;
        Ok(pair_changes_with_patches(changes, &patch_out.stdout_string()))
    }

    pub fn stage(&self, paths: &[&str]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        self.with_paths(&["add"], paths, &[])
    }

    /// Runs a command on files. Their names go in through stdin, since a command line has room for only some hundreds
    /// of them on Windows and some thousands elsewhere.
    pub(crate) fn with_paths(&self, args: &[&str], paths: &[&str], env: &[(&str, OsString)]) -> Result<()> {
        let args = [&["--literal-pathspecs"], args, &["--pathspec-from-file=-", "--pathspec-file-nul"]].concat();
        self.git_write_env(args, env, Some(paths.join("\0").as_bytes()))?;
        Ok(())
    }

    pub fn stage_all(&self) -> Result<()> {
        self.git_write(["add", "-A"])?;
        Ok(())
    }

    pub fn unstage(&self, paths: &[&str]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        if self.has_head_commit() {
            self.with_paths(&["reset", "-q", "HEAD"], paths, &[])
        } else {
            // Without `-f`, git refuses files that changed since they were staged. The files on disk stay either way.
            self.with_paths(&["rm", "--cached", "-q", "-r", "-f"], paths, &[])
        }
    }

    /// Files that are only tracked have nothing staged, so they stay as they are.
    pub fn unstage_all(&self) -> Result<()> {
        let args = ["diff", "--no-ext-diff", "--no-renames", "--name-only", "--diff-filter=A", "-z"];
        let intended = self.git_read(args)?.stdout_string();
        if self.has_head_commit() {
            self.git_write(["reset", "-q", "HEAD"])?;
        } else {
            self.git_write(["rm", "--cached", "-q", "-r", "-f", "--ignore-unmatch", "--", "."])?;
        }
        self.intend_to_add(&intended.split('\0').filter(|p| !p.is_empty()).collect::<Vec<_>>())
    }

    pub(crate) fn has_head_commit(&self) -> bool {
        self.open_gix().ok().and_then(|r| r.head_id().ok().map(|id| id.detach())).is_some()
    }
}

pub(crate) fn remove_path(path: &Path) -> Result<()> {
    // A directory may have replaced the selected file while Git was working.
    // Never recursively delete files the user didn't select.
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn parse_name_status_z(bytes: &[u8]) -> Vec<FileChange> {
    let mut out = Vec::new();
    let mut parts = bytes.split(|&b| b == 0).filter(|p| !p.is_empty());
    while let Some(status_bytes) = parts.next() {
        let status_str = String::from_utf8_lossy(status_bytes);
        let first = status_str.chars().next().unwrap_or('M');
        let kind = parse_kind(first).unwrap_or(Kind::Modified);
        if first == 'R' || first == 'C' {
            let Some(old) = parts.next() else { break };
            let Some(new) = parts.next() else { break };
            out.push(FileChange {
                path: String::from_utf8_lossy(new).into_owned(),
                old_path: Some(String::from_utf8_lossy(old).into_owned()),
                kind,
            });
        } else {
            let Some(path) = parts.next() else { break };
            out.push(FileChange { path: String::from_utf8_lossy(path).into_owned(), old_path: None, kind });
        }
    }
    out
}

fn pair_changes_with_patches(changes: Vec<FileChange>, full_patch: &str) -> Vec<(FileChange, String)> {
    let mut chunks = split_diff_chunks(full_patch).into_iter();
    changes
        .into_iter()
        .map(|change| {
            // A file that became a link, or the other way around, is one that went and one that came.
            let parts = if change.kind == Kind::TypeChanged { 2 } else { 1 };
            let patch = chunks.by_ref().take(parts).collect();
            (change, patch)
        })
        .collect()
}

fn split_diff_chunks(full_patch: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    for line in full_patch.split_inclusive('\n') {
        if line.starts_with("diff --git ") && !current.is_empty() {
            chunks.push(std::mem::take(&mut current));
        }
        current.push_str(line);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}
