use crate::pick::Pick;
use crate::run::validate_name;
use crate::{Compared, FileChange, GitError, Kind, Repo, Result};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stash {
    pub index: usize,
    pub oid: String,
    pub message: String,
    pub time: i64,
}

impl Repo {
    pub fn stashes(&self) -> Result<Vec<Stash>> {
        let out = self.git_read(["stash", "list", "--format=%gd%x00%H%x00%ct%x00%gs"])?;
        let mut stashes = Vec::new();
        for line in out.stdout_string().lines() {
            let mut parts = line.split('\0');
            let Some(selector) = parts.next() else { continue };
            let Some(oid) = parts.next() else { continue };
            let Some(time_str) = parts.next() else { continue };
            let Some(message) = parts.next() else { continue };

            let index = selector
                .strip_prefix("stash@{")
                .and_then(|s| s.strip_suffix('}'))
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(stashes.len());
            let time = time_str.parse::<i64>().unwrap_or(0);
            stashes.push(Stash { index, oid: oid.to_owned(), message: message.to_owned(), time });
        }
        Ok(stashes)
    }

    pub fn stash(&self, message: Option<&str>, untracked: bool) -> Result<()> {
        let mut args = vec!["stash", "push"];
        if untracked {
            args.push("-u");
        }
        if let Some(msg) = message {
            args.push("-m");
            args.push(msg);
        }
        self.git_write(args)?;
        Ok(())
    }

    /// Where a stash is now. Another program may have added or dropped one since it was listed.
    pub(crate) fn stash_selector(&self, oid: &str) -> Result<String> {
        let stash = self.stashes()?.into_iter().find(|s| s.oid == oid);
        let stash = stash.ok_or_else(gone)?;
        Ok(format!("stash@{{{}}}", stash.index))
    }

    pub fn stash_apply(&self, oid: &str, drop: bool) -> Result<()> {
        let selector = self.stash_selector(oid)?;
        let files = self.stash_files_in(oid)?;
        self.can_unstash(files.iter())?;
        let cmd = if drop { "pop" } else { "apply" };
        self.git_write(["stash", cmd, &selector])?;
        Ok(())
    }

    /// Returns what `stash_restore` needs to bring it back.
    pub fn stash_drop(&self, oid: &str) -> Result<Stash> {
        let stash = self.stashes()?.into_iter().find(|s| s.oid == oid);
        let stash = stash.ok_or_else(gone)?;
        self.git_write(["stash", "drop", &format!("stash@{{{}}}", stash.index)])?;
        Ok(stash)
    }

    /// Brings a dropped stash back, as the newest. Git keeps its contents for two weeks, if nobody cleans up.
    pub fn stash_restore(&self, stash: &Stash) -> Result<()> {
        validate_name(&stash.oid, "stash")?;
        if self.stashes()?.iter().any(|s| s.oid == stash.oid) {
            return Ok(());
        }
        self.git_write(["stash", "store", "-m", &stash.message, &stash.oid])?;
        Ok(())
    }

    /// Stashes everything in these files, staged or not, new ones too. The other files stay as they are.
    pub fn stash_files(&self, message: Option<&str>, paths: &[&str]) -> Result<()> {
        if paths.is_empty() {
            return Err(GitError::InvalidInput("choose at least one file".into()));
        }
        for path in paths {
            let full = self.place(path)?;
            match full.symlink_metadata() {
                Ok(meta) if meta.is_file() || meta.is_symlink() => {}
                Ok(_) => return Err(GitError::InvalidInput(format!("{path} is not a file"))),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        let head = self.head_for_stash()?;
        let known = |args: &[&str]| -> Result<HashSet<String>> {
            let args = [&["--literal-pathspecs"], args, &["--"], paths].concat();
            Ok(self.git_read(args)?.stdout_string().split('\0').map(str::to_owned).collect())
        };
        let in_head = known(&["ls-tree", "-r", "-z", "--name-only", "--full-tree", &head])?;
        let in_index = known(&["ls-files", "-z"])?;
        let staged =
            self.git_read([&["--literal-pathspecs", "ls-files", "--stage", "-z", "--"], paths].concat())?.stdout;
        if staged.split(|&b| b == 0).any(|e| {
            let meta = e.split(|&b| b == b'\t').next().unwrap_or_default();
            !meta.is_empty() && !meta.ends_with(b" 0")
        }) {
            return Err(GitError::InvalidInput("a file with a conflict can't be stashed. Resolve it first".into()));
        }

        let index_tree = self.with_own_index(false, |env| {
            self.git_write_env(["read-tree", &head], env, None)?;
            let old: Vec<&str> = paths.iter().copied().filter(|p| in_head.contains(*p)).collect();
            if !old.is_empty() {
                let args = [&["--literal-pathspecs", "rm", "-q", "--cached", "--"], &old[..]].concat();
                self.git_write_env(args, env, None)?;
            }
            self.git_write_env(["update-index", "-z", "--index-info"], env, Some(&staged))?;
            self.own_tree(env)
        })?;
        let work_tree = self.with_own_index(false, |env| {
            self.git_write_env(["read-tree", &index_tree], env, None)?;
            // A file that is gone from the index and from the disk would be an unknown path.
            let there: Vec<&str> = paths
                .iter()
                .copied()
                .filter(|p| in_index.contains(*p) || self.path().join(p).symlink_metadata().is_ok())
                .collect();
            if !there.is_empty() {
                let args = [&["--literal-pathspecs", "add", "-A", "--"], &there[..]].concat();
                self.git_write_env(args, env, None)?;
            }
            self.own_tree(env)
        })?;
        self.store_stash(message, &head, &index_tree, &work_tree)?;

        // The files may have changed since they were read.
        self.take_snapshot("before stashing files")?;
        let (old, new): (Vec<&str>, Vec<&str>) = paths.iter().partition(|p| in_head.contains(**p));
        if !old.is_empty() {
            let args = [&["--literal-pathspecs", "restore", "--source=HEAD", "--staged", "--worktree", "--"], &old[..]];
            self.write_files(&args.concat())?;
        }
        let added: Vec<&str> = new.iter().copied().filter(|p| in_index.contains(*p)).collect();
        if !added.is_empty() {
            self.git_write([&["--literal-pathspecs", "rm", "-q", "--cached", "-f", "--"], &added[..]].concat())?;
        }
        for path in new {
            crate::patch::remove_path(&self.place(path)?)?;
        }
        Ok(())
    }

    /// Stashes chosen lines of an unstaged `patch`. `rows` are its lines, as for `stage_lines`.
    pub fn stash_lines(&self, message: Option<&str>, path: &str, patch: &str, rows: &[usize]) -> Result<()> {
        let head = self.head_for_stash()?;
        if patch.lines().any(|l| l == "--- /dev/null" || l == "+++ /dev/null") {
            return Err(GitError::InvalidInput("a new or deleted file can only be stashed whole".into()));
        }
        let same = ["--literal-pathspecs", "diff", "--cached", "--quiet", "--no-ext-diff", &head, "--", path];
        if !self.git_read_raw(same)?.status.success() {
            return Err(GitError::InvalidInput(
                "this file has staged changes. Unstage them or stash the whole file".into(),
            ));
        }
        if rows.is_empty() {
            return Err(GitError::InvalidInput("choose at least one line".into()));
        }
        let work_tree = self.with_own_index(false, |env| {
            self.git_write_env(["read-tree", &head], env, None)?;
            self.pick_into_index(path, patch, &Pick::rows(rows), false, env)?;
            self.own_tree(env)
        })?;
        let index_tree = format!("{head}^{{tree}}");
        let oid = self.store_stash(message, &head, &index_tree, &work_tree)?;
        if let Err(e) = self.discard_lines(path, patch, rows) {
            // It took nothing away, so the stash would hold the lines twice.
            let _ = self.stash_drop(&oid);
            return Err(e);
        }
        Ok(())
    }

    /// The files of a stash, with those that git didn't know.
    pub fn stash_files_in(&self, oid: &str) -> Result<Vec<FileChange>> {
        validate_name(oid, "stash")?;
        let base = format!("{oid}^1");
        let args = ["diff", "--name-status", "-z", "--no-renames", "--no-ext-diff", &base, oid];
        let mut files = crate::patch::parse_name_status_z(&self.git_read(args)?.stdout);
        if let Some(new) = self.unknown_in_stash(oid)? {
            let names = self.git_read(["ls-tree", "-r", "-z", "--name-only", "--full-tree", &new])?.stdout_string();
            files.extend(names.split('\0').filter(|n| !n.is_empty()).map(|path| FileChange {
                path: path.to_owned(),
                old_path: None,
                kind: Kind::Added,
            }));
        }
        Ok(files)
    }

    fn can_unstash<'a>(&self, files: impl Iterator<Item = &'a FileChange>) -> Result<()> {
        let written = files.filter(|f| f.kind != Kind::Deleted).map(|f| &*f.path);
        self.none_in_the_way(self.untracked_among(written)?)
    }

    /// Applies only these files of a stash, and keeps it. A rename is two files here.
    pub fn stash_apply_files(&self, oid: &str, paths: &[&str]) -> Result<()> {
        let files = self.stash_files_in(oid)?;
        if paths.is_empty() || paths.iter().any(|p| !files.iter().any(|f| f.path == **p)) {
            return Err(GitError::InvalidInput("choose files of this stash".into()));
        }
        self.can_unstash(files.iter().filter(|f| paths.contains(&&*f.path)))?;
        let base = self.git_read(["rev-parse", "--verify", &format!("{oid}^1")])?.stdout_string().trim().to_owned();
        let new = self.unknown_in_stash(oid)?;
        let mut entries = Vec::new();
        for path in paths {
            let mut found = Vec::new();
            for tree in [Some(oid), new.as_deref()].into_iter().flatten() {
                if found.is_empty() {
                    let args = ["--literal-pathspecs", "ls-tree", "-r", "-z", "--full-tree", tree, "--", path];
                    found = self.git_read(args)?.stdout;
                }
            }
            if found.is_empty() {
                found = format!("0 {}\t{path}\0", "0".repeat(base.len())).into_bytes();
            }
            entries.extend(found);
        }
        let tree = self.with_own_index(false, |env| {
            self.git_write_env(["read-tree", &base], env, None)?;
            self.git_write_env(["update-index", "-z", "--index-info"], env, Some(&entries))?;
            self.own_tree(env)
        })?;
        // Git applies any commit that is built like a stash, with its usual care for conflicts.
        let part = self.stash_commit("part of a stash", &base, &format!("{base}^{{tree}}"), &tree)?;
        self.git_write(["stash", "apply", &part])?;
        Ok(())
    }

    /// Makes a branch where the stash was made, switches to it and applies the stash there. Returns the stash, which is
    /// dropped then.
    pub fn stash_branch(&self, oid: &str, name: &str) -> Result<Stash> {
        validate_name(name, "branch name")?;
        self.git_read(["check-ref-format", "--branch", name])
            .map_err(|_| GitError::InvalidInput(format!("{name} can't be the name of a branch")))?;
        if self.local_branch_oid(name).is_some() {
            return Err(GitError::InvalidInput(format!("there is a branch {name} already")));
        }
        let stash = self.stashes()?.into_iter().find(|s| s.oid == oid).ok_or_else(gone)?;
        // Checked first, because git makes the branch before it finds out.
        let status = self.status()?;
        if status.files.iter().any(|f| f.unstaged != Some(Kind::Untracked)) {
            return Err(GitError::InvalidInput("Commit or stash your changes first.".into()));
        }
        self.can_unstash(self.stash_files_in(oid)?.iter())?;
        self.can_check_out(&format!("{oid}^1"))?;
        self.git_write(["stash", "branch", name, &self.stash_selector(oid)?])?;
        Ok(stash)
    }

    fn head_for_stash(&self) -> Result<String> {
        self.head()?.oid.ok_or_else(|| GitError::InvalidInput("make a first commit before you stash".into()))
    }

    /// Files that git didn't know are in a third parent, which only some stashes have.
    fn unknown_in_stash(&self, oid: &str) -> Result<Option<String>> {
        let found = self.git_read_raw(["rev-parse", "--verify", "-q", &format!("{oid}^3")])?;
        Ok(found.status.success().then(|| found.stdout_string().trim().to_owned()))
    }

    fn own_tree(&self, env: &[(&str, std::ffi::OsString)]) -> Result<String> {
        Ok(self.git_write_env(["write-tree"], env, None)?.stdout_string().trim().to_owned())
    }

    /// The two commits that git makes for a stash. They are on no branch and in no list yet.
    fn stash_commit(&self, message: &str, head: &str, index_tree: &str, work_tree: &str) -> Result<String> {
        let commit = |args: &[&str]| -> Result<String> {
            Ok(self.git_write([&["commit-tree"], args].concat())?.stdout_string().trim().to_owned())
        };
        let index = commit(&["-p", head, "-m", &format!("index {message}"), index_tree])?;
        commit(&["-p", head, "-p", &index, "-m", message, work_tree])
    }

    fn store_stash(&self, message: Option<&str>, head: &str, index_tree: &str, work_tree: &str) -> Result<String> {
        let branch = self.head()?.branch.unwrap_or_else(|| "(no branch)".into());
        let message = match message.map(str::trim).filter(|m| !m.is_empty()) {
            Some(message) => format!("On {branch}: {message}"),
            None => format!(
                "WIP on {branch}: {}",
                self.git_read(["log", "-1", "--format=%h %s", head])?.stdout_string().trim()
            ),
        };
        let oid = self.stash_commit(&message, head, index_tree, work_tree)?;
        self.git_write(["stash", "store", "-m", &message, &oid])?;
        Ok(oid)
    }

    /// What a stash changes, with the files that were untracked.
    pub fn stash_changes(&self, oid: &str, context: u8) -> Result<Vec<(FileChange, String)>> {
        let base = Compared::Commit(format!("{oid}^1"));
        self.compare_with_context(&base, &Compared::Stash(oid.into()), false, context)
    }
}

fn gone() -> GitError {
    GitError::NotFound("this stash is no longer there".into())
}
