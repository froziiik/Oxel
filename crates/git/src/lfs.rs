//! Local Git LFS operations via the `git-lfs` CLI, with offline pointer and `.gitattributes` inspection when
//! `git-lfs` is not installed.

use crate::hooks::watch;
use crate::run::{base_command, classify_error, parse_progress_line, run_git, validate_name};
use crate::submodules::Heard;
use crate::{GitError, Repo, Result, Stop};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_ATTR_FILES: usize = 64;
const MAX_ATTR_BYTES: u64 = 1 << 20;
const MAX_LFS_FILES: usize = 20_000;
const MAX_POINTER_BYTES: usize = 1024;

/// Offline summary of Git LFS in a local clone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LfsStatus {
    /// Installed `git-lfs` version (for example `"3.5.1"`), or `None` if `git-lfs` was not found.
    pub installed: Option<String>,
    /// Whether `filter.lfs.smudge` is configured (globally or locally).
    pub configured: bool,
    /// Whether this clone's `pre-push` hook invokes `git-lfs`.
    pub hooks_installed: bool,
    /// Tracked LFS rules read from `.gitattributes` files.
    pub patterns: Vec<LfsPattern>,
    /// LFS-tracked files in the current commit.
    pub files: Vec<LfsFile>,
    /// Number of object files cached in `.git/lfs/objects`.
    pub cache_objects: u64,
    /// Total bytes cached in `.git/lfs/objects`.
    pub cache_bytes: u64,
}

impl LfsStatus {
    pub fn uses_lfs(&self) -> bool {
        !self.patterns.is_empty() || !self.files.is_empty() || self.cache_objects > 0
    }

    pub fn missing_count(&self) -> usize {
        self.files.iter().filter(|f| !f.downloaded).count()
    }

    pub fn missing_bytes(&self) -> u64 {
        self.files.iter().filter(|f| !f.downloaded).fold(0u64, |acc, f| acc.saturating_add(f.size))
    }

    pub fn cached_pointer_count(&self) -> usize {
        self.files.iter().filter(|f| !f.downloaded && f.cached).count()
    }

    pub fn total_bytes(&self) -> u64 {
        self.files.iter().fold(0u64, |acc, f| acc.saturating_add(f.size))
    }
}

/// A `filter=lfs` rule from a `.gitattributes` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LfsPattern {
    pub pattern: String,
    pub source: String,
    pub lockable: bool,
}

/// One LFS-tracked file in the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LfsFile {
    pub path: String,
    pub oid: String,
    /// Original file size in bytes (from the LFS pointer or cached object).
    pub size: u64,
    /// `true` when the working tree holds the real file; `false` when it holds a pointer.
    pub downloaded: bool,
    /// `true` when the object is present in `.git/lfs/objects`.
    pub cached: bool,
}

/// A Git LFS file lock reported by the remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LfsLock {
    pub id: String,
    pub path: String,
    pub owner: String,
    pub locked_at: String,
    pub ours: bool,
}

/// Dry-run preview of `git lfs prune`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LfsPrunePreview {
    pub prunable_objects: u64,
    pub prunable_bytes: u64,
    pub retained_objects: u64,
    pub summary: String,
}

/// Controls `PATH` lookup when spawning `git lfs` so unit tests can inject a mock `git-lfs` without touching global
/// environment variables.
#[derive(Clone)]
enum LfsEnv {
    System,
    #[cfg(all(test, unix))]
    Override(OsString),
}

impl LfsEnv {
    fn path_value(&self) -> Option<OsString> {
        match self {
            Self::System => None,
            #[cfg(all(test, unix))]
            Self::Override(path) => Some(path.clone()),
        }
    }

    fn extra_env(&self) -> Vec<(&'static str, OsString)> {
        self.path_value().map(|p| vec![("PATH", p)]).unwrap_or_default()
    }
}

impl Repo {
    /// Fast, subprocess-free hint for whether this clone uses Git LFS.
    pub fn uses_lfs_hint(&self) -> bool {
        let attr = self.path().join(".gitattributes");
        if let Some(text) = read_capped_text(&attr, MAX_ATTR_BYTES)
            && !parse_gitattributes(&text, ".gitattributes").is_empty()
        {
            return true;
        }
        if let Ok(common) = self.common_dir()
            && common.join("lfs/objects").is_dir()
        {
            return true;
        }
        self.git_dir().join("lfs/objects").is_dir()
    }

    /// Installed `git-lfs` version, or `None` if `git-lfs` is not available.
    pub fn lfs_version(&self) -> Option<String> {
        self.lfs_version_with(&LfsEnv::System)
    }

    fn lfs_version_with(&self, env: &LfsEnv) -> Option<String> {
        let extra = env.extra_env();
        let out = run_git(self.path(), ["lfs", "version"], None, &extra, true, false).ok()?;
        out.status.success().then(|| parse_version(&out.stdout_string())).flatten()
    }

    /// Counts cached LFS object files and total bytes under `<common-git-dir>/lfs/objects`.
    pub fn lfs_cache_space(&self) -> (u64, u64) {
        let Ok(common) = self.common_dir() else { return (0, 0) };
        let objects = common.join("lfs/objects");
        if !objects.is_dir() {
            return (0, 0);
        }
        walk_lfs_objects(&objects)
    }

    /// Reads the offline Git LFS state of this clone without touching the network.
    pub fn lfs_status(&self) -> Result<LfsStatus> {
        self.lfs_status_with(&LfsEnv::System)
    }

    fn lfs_status_with(&self, env: &LfsEnv) -> Result<LfsStatus> {
        let installed = self.lfs_version_with(env);
        let configured = self.config("filter.lfs.smudge")?.is_some_and(|v| !v.trim().is_empty())
            || self.config("filter.lfs.process")?.is_some_and(|v| !v.trim().is_empty());
        let hooks_installed = self.has_lfs_hook();
        let patterns = self.lfs_patterns()?;
        let common = self.common_dir()?;
        let objects_dir = common.join("lfs/objects");
        let (cache_objects, cache_bytes) = if objects_dir.is_dir() { walk_lfs_objects(&objects_dir) } else { (0, 0) };

        let files = if self.has_head_commit() {
            if installed.is_some() {
                self.lfs_files_from_cli(env, &objects_dir)?
            } else if !patterns.is_empty() {
                self.lfs_files_offline(&objects_dir)?
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };

        Ok(LfsStatus { installed, configured, hooks_installed, patterns, files, cache_objects, cache_bytes })
    }

    /// Installs Git LFS filter configuration and hooks locally for this clone.
    pub fn lfs_install(&self) -> Result<()> {
        self.lfs_install_with(&LfsEnv::System)
    }

    fn lfs_install_with(&self, env: &LfsEnv) -> Result<()> {
        self.run_lfs_simple(env, ["lfs", "install", "--local"], "lfs install").map(drop)
    }

    /// Tracks `pattern` with Git LFS in `.gitattributes`.
    pub fn lfs_track(&self, pattern: &str, lockable: bool) -> Result<()> {
        self.lfs_track_with(&LfsEnv::System, pattern, lockable)
    }

    fn lfs_track_with(&self, env: &LfsEnv, pattern: &str, lockable: bool) -> Result<()> {
        validate_lfs_pattern(pattern)?;
        let mut args: Vec<&str> = vec!["lfs", "track"];
        if lockable {
            args.push("--lockable");
        }
        args.push("--");
        args.push(pattern);
        self.run_lfs_simple(env, args, "lfs track").map(drop)
    }

    /// Tracks the one file at `path`, whose name may hold characters that mean something in a pattern.
    pub fn lfs_track_file(&self, path: &str) -> Result<()> {
        validate_lfs_path(path)?;
        self.run_lfs_simple(&LfsEnv::System, ["lfs", "track", "--filename", "--", path], "lfs track").map(drop)
    }

    /// Removes a rule from the `.gitattributes` file that it is in. `git lfs untrack` only knows the one in the current
    /// folder, and doesn't find rules with an escaped character there.
    pub fn lfs_untrack(&self, rule: &LfsPattern) -> Result<()> {
        let inside = Path::new(&rule.source);
        let plain = inside.components().all(|part| matches!(part, std::path::Component::Normal(_)));
        if !plain || inside.file_name() != Some(OsStr::new(".gitattributes")) {
            return Err(GitError::InvalidInput(format!("{} has no Git LFS rules", rule.source)));
        }
        let file = self.path().join(inside);
        if !fs::symlink_metadata(&file)?.is_file() {
            return Err(GitError::InvalidInput(format!("{} isn't a regular file", rule.source)));
        }
        let before = fs::read(&file)?;
        let is_rule = |line: &[u8]| {
            let found = parse_gitattributes(&String::from_utf8_lossy(line), &rule.source);
            found.iter().any(|found| found.pattern == rule.pattern)
        };
        let after: Vec<u8> =
            before.split_inclusive(|b| *b == b'\n').filter(|line| !is_rule(line)).flatten().copied().collect();
        if after.len() == before.len() {
            return Err(GitError::NotFound(format!("the rule {} in {}", rule.pattern, rule.source)));
        }
        Ok(fs::write(&file, after)?)
    }

    /// Downloads and checks out LFS objects from `remote` (or the default remote).
    /// When `include` is `Some(path)`, pulls only that path. Returns `false` if stopped.
    pub fn lfs_pull(&self, remote: Option<&str>, include: Option<&str>, stop: &Stop, heard: Heard) -> Result<bool> {
        self.lfs_pull_with(&LfsEnv::System, remote, include, stop, heard)
    }

    fn lfs_pull_with(
        &self,
        env: &LfsEnv,
        remote: Option<&str>,
        include: Option<&str>,
        stop: &Stop,
        heard: Heard,
    ) -> Result<bool> {
        if let Some(remote) = remote {
            validate_name(remote, "remote")?;
        }
        let mut args: Vec<String> = vec!["lfs".into(), "pull".into()];
        if let Some(path) = include {
            args.push(format!("--include={}", escape_include_path(path)?));
        }
        if let Some(remote) = remote {
            args.push(remote.to_owned());
        }
        self.run_lfs_watched(env, &args, "lfs pull", stop, heard)
    }

    /// Downloads LFS objects into `.git/lfs/objects` without changing the working tree.
    /// Returns `false` if stopped.
    pub fn lfs_fetch(
        &self,
        remote: Option<&str>,
        include: Option<&str>,
        all: bool,
        stop: &Stop,
        heard: Heard,
    ) -> Result<bool> {
        self.lfs_fetch_with(&LfsEnv::System, remote, include, all, stop, heard)
    }

    fn lfs_fetch_with(
        &self,
        env: &LfsEnv,
        remote: Option<&str>,
        include: Option<&str>,
        all: bool,
        stop: &Stop,
        heard: Heard,
    ) -> Result<bool> {
        if let Some(remote) = remote {
            validate_name(remote, "remote")?;
        }
        let mut args: Vec<String> = vec!["lfs".into(), "fetch".into()];
        if all {
            args.push("--all".into());
        }
        if let Some(path) = include {
            args.push(format!("--include={}", escape_include_path(path)?));
        }
        if let Some(remote) = remote {
            args.push(remote.to_owned());
        }
        self.run_lfs_watched(env, &args, "lfs fetch", stop, heard)
    }

    /// Replaces LFS pointer files in the working tree using objects already cached locally.
    /// Pass an empty slice to check out all LFS files. Returns `false` if stopped.
    pub fn lfs_checkout(&self, paths: &[&str], stop: &Stop, heard: Heard) -> Result<bool> {
        self.lfs_checkout_with(&LfsEnv::System, paths, stop, heard)
    }

    fn lfs_checkout_with(&self, env: &LfsEnv, paths: &[&str], stop: &Stop, heard: Heard) -> Result<bool> {
        let mut args: Vec<String> = vec!["lfs".into(), "checkout".into()];
        if !paths.is_empty() {
            args.push("--".into());
            for path in paths {
                // Git LFS takes these for patterns too.
                args.push(escape_pattern(path)?);
            }
        }
        self.run_lfs_watched(env, &args, "lfs checkout", stop, heard)
    }

    /// Dry-run preview of what `git lfs prune` would remove.
    pub fn lfs_prune_preview(&self) -> Result<LfsPrunePreview> {
        self.lfs_prune_preview_with(&LfsEnv::System)
    }

    fn lfs_prune_preview_with(&self, env: &LfsEnv) -> Result<LfsPrunePreview> {
        let out = self.run_lfs_simple(
            env,
            ["lfs", "prune", "--dry-run", "--verify-remote", "--verify-unreachable"],
            "lfs prune",
        )?;
        let combined = if out.stdout_string().trim().is_empty() { out.stderr_string() } else { out.stdout_string() };
        Ok(parse_prune_dry_run(&combined))
    }

    /// Deletes old, unreferenced objects from `.git/lfs/objects`. Returns `false` if stopped.
    pub fn lfs_prune(&self, stop: &Stop, heard: Heard) -> Result<bool> {
        self.lfs_prune_with(&LfsEnv::System, stop, heard)
    }

    fn lfs_prune_with(&self, env: &LfsEnv, stop: &Stop, heard: Heard) -> Result<bool> {
        let args = ["lfs", "prune", "--verify-remote", "--verify-unreachable"].map(str::to_owned);
        self.run_lfs_watched(env, &args, "lfs prune", stop, heard)
    }

    /// Lists Git LFS file locks from the remote. Always hits the network; call only on explicit user action.
    pub fn lfs_locks(&self, remote: Option<&str>) -> Result<Vec<LfsLock>> {
        self.lfs_locks_with(&LfsEnv::System, remote)
    }

    fn lfs_locks_with(&self, env: &LfsEnv, remote: Option<&str>) -> Result<Vec<LfsLock>> {
        if let Some(remote) = remote {
            validate_name(remote, "remote")?;
        }
        let mut args: Vec<String> = vec!["lfs".into(), "locks".into(), "--verify".into(), "--json".into()];
        if let Some(remote) = remote {
            args.push(format!("--remote={remote}"));
        }
        let extra = env.extra_env();
        let out = run_git(self.path(), &args, None, &extra, true, false)?;
        if out.status.success() {
            return parse_locks_json(&out.stdout_string());
        }
        let stderr = out.stderr_string();
        if is_missing_lfs(&stderr) {
            return Err(GitError::NoGitLfs);
        }
        if stderr.contains("unknown flag") && stderr.contains("verify") {
            let mut fallback: Vec<String> = vec!["lfs".into(), "locks".into(), "--json".into()];
            if let Some(remote) = remote {
                fallback.push(format!("--remote={remote}"));
            }
            let out = self.run_lfs_simple(env, &fallback, "lfs locks")?;
            return parse_locks_json(&out.stdout_string());
        }
        Err(classify_error("lfs locks".into(), &stderr, &out.stdout_string()))
    }

    /// Locks `path` on the remote via Git LFS.
    pub fn lfs_lock(&self, path: &str, remote: Option<&str>) -> Result<LfsLock> {
        self.lfs_lock_with(&LfsEnv::System, path, remote)
    }

    fn lfs_lock_with(&self, env: &LfsEnv, path: &str, remote: Option<&str>) -> Result<LfsLock> {
        validate_lfs_path(path)?;
        if let Some(remote) = remote {
            validate_name(remote, "remote")?;
        }
        let mut args: Vec<String> = vec!["lfs".into(), "lock".into(), "--json".into()];
        if let Some(remote) = remote {
            args.push(format!("--remote={remote}"));
        }
        args.push("--".into());
        args.push(path.to_owned());
        let out = self.run_lfs_simple(env, &args, "lfs lock")?;
        parse_lock_json(&out.stdout_string(), path)
    }

    /// Unlocks `path` on the remote via Git LFS.
    pub fn lfs_unlock(&self, path: &str, force: bool, remote: Option<&str>) -> Result<()> {
        self.lfs_unlock_with(&LfsEnv::System, path, force, remote)
    }

    fn lfs_unlock_with(&self, env: &LfsEnv, path: &str, force: bool, remote: Option<&str>) -> Result<()> {
        validate_lfs_path(path)?;
        if let Some(remote) = remote {
            validate_name(remote, "remote")?;
        }
        let mut args: Vec<String> = vec!["lfs".into(), "unlock".into()];
        if force {
            args.push("--force".into());
        }
        if let Some(remote) = remote {
            args.push(format!("--remote={remote}"));
        }
        args.push("--".into());
        args.push(path.to_owned());
        self.run_lfs_simple(env, &args, "lfs unlock").map(drop)
    }

    fn run_lfs_simple<I, S>(&self, env: &LfsEnv, args: I, what: &str) -> Result<crate::run::Output>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let extra = env.extra_env();
        let out = run_git(self.path(), args, None, &extra, false, false)?;
        if out.status.success() {
            return Ok(out);
        }
        let stderr = out.stderr_string();
        if is_missing_lfs(&stderr) {
            return Err(GitError::NoGitLfs);
        }
        Err(classify_error(what.to_owned(), &stderr, &out.stdout_string()))
    }

    fn run_lfs_watched(&self, env: &LfsEnv, args: &[String], what: &str, stop: &Stop, heard: Heard) -> Result<bool> {
        let mut command = base_command(self.path(), false);
        if let Some(path) = env.path_value() {
            command.env("PATH", path);
        }
        command.env("GIT_LFS_FORCE_PROGRESS", "1");
        command.args(args);
        let mut hear = |text: &str| {
            if let Some(progress) = text.split(['\r', '\n']).filter_map(parse_lfs_progress).next_back() {
                heard(progress);
            }
        };
        let Some(ended) = watch(command, None, None, stop, &mut hear)? else {
            return Ok(false);
        };
        if ended.status.success() {
            return Ok(true);
        }
        if stop.is_asked() {
            return Ok(false);
        }
        if is_missing_lfs(&ended.said) || is_missing_lfs(&ended.printed) {
            return Err(GitError::NoGitLfs);
        }
        Err(classify_error(what.to_owned(), ended.said.trim(), ended.printed.trim()))
    }

    fn has_lfs_hook(&self) -> bool {
        let Ok(hooks) = self.hooks() else { return false };
        hooks.list.iter().any(|h| {
            h.name == "pre-push"
                && h.state == crate::HookState::On
                && read_capped_text(&h.path, 64 * 1024).is_some_and(|t| t.contains("git-lfs") || t.contains("git lfs"))
        })
    }

    fn lfs_patterns(&self) -> Result<Vec<LfsPattern>> {
        let mut sources = BTreeSet::new();
        let tracked = self.git_read_raw(["ls-files", "-z", "--", ".gitattributes", ":(glob)**/.gitattributes"])?;
        if tracked.status.success() {
            for rel in tracked.stdout_string().split('\0').filter(|s| !s.is_empty()).take(MAX_ATTR_FILES) {
                sources.insert(rel.to_owned());
            }
        }
        if self.path().join(".gitattributes").is_file() {
            sources.insert(".gitattributes".into());
        }
        let mut patterns = Vec::new();
        for rel in sources.into_iter().take(MAX_ATTR_FILES) {
            let full = self.path().join(&rel);
            let Ok(meta) = fs::symlink_metadata(&full) else { continue };
            if !meta.is_file() {
                continue;
            }
            if let Some(text) = read_capped_text(&full, MAX_ATTR_BYTES) {
                patterns.extend(parse_gitattributes(&text, &rel));
            }
        }
        Ok(patterns)
    }

    fn lfs_files_from_cli(&self, env: &LfsEnv, objects_dir: &Path) -> Result<Vec<LfsFile>> {
        let extra = env.extra_env();
        let out = run_git(self.path(), ["lfs", "ls-files", "--long"], None, &extra, true, false)?;
        if !out.status.success() {
            let stderr = out.stderr_string();
            if is_missing_lfs(&stderr) {
                return self.lfs_files_offline(objects_dir);
            }
            return Err(classify_error("lfs ls-files".into(), &stderr, &out.stdout_string()));
        }
        let entries = parse_ls_files_long(&out.stdout_string());
        let gix_repo = self.open_gix().ok();
        let head_tree = gix_repo.as_ref().and_then(|r| r.head_commit().ok()).and_then(|c| c.tree().ok());
        let mut files = Vec::with_capacity(entries.len().min(MAX_LFS_FILES));
        for (oid, downloaded, path) in entries.into_iter().take(MAX_LFS_FILES) {
            let obj_path = object_path(objects_dir, &oid);
            let cached = obj_path.as_ref().is_some_and(|p| p.is_file());
            let size = head_tree
                .as_ref()
                .and_then(|tree| pointer_size_in_tree(tree, &path))
                .or_else(|| obj_path.as_ref().and_then(|p| fs::metadata(p).ok()).map(|m| m.len()))
                .unwrap_or(0);
            files.push(LfsFile { path, oid, size, downloaded, cached });
        }
        Ok(files)
    }

    fn lfs_files_offline(&self, objects_dir: &Path) -> Result<Vec<LfsFile>> {
        let listed = self.git_read(["ls-files", "-z"])?;
        if listed.stdout.is_empty() {
            return Ok(Vec::new());
        }
        let attrs =
            run_git(self.path(), ["check-attr", "-z", "--stdin", "filter"], Some(&listed.stdout), &[], true, false)?;
        if !attrs.status.success() {
            return Ok(Vec::new());
        }
        let lfs_paths = parse_check_attr_lfs(&attrs.stdout);
        if lfs_paths.is_empty() {
            return Ok(Vec::new());
        }
        let gix_repo = self.open_gix()?;
        let Ok(head_commit) = gix_repo.head_commit() else { return Ok(Vec::new()) };
        let Ok(tree) = head_commit.tree() else { return Ok(Vec::new()) };

        let mut files = Vec::new();
        for path in lfs_paths.into_iter().take(MAX_LFS_FILES) {
            let Some((oid, size)) = pointer_in_tree(&tree, &path) else { continue };
            let cached = object_path(objects_dir, &oid).is_some_and(|p| p.is_file());
            let downloaded = is_smudged_on_disk(&self.path().join(&path), &oid);
            files.push(LfsFile { path, oid, size, downloaded, cached });
        }
        Ok(files)
    }
}

fn pointer_size_in_tree(tree: &gix::Tree<'_>, path: &str) -> Option<u64> {
    pointer_in_tree(tree, path).map(|(_, size)| size)
}

fn pointer_in_tree(tree: &gix::Tree<'_>, path: &str) -> Option<(String, u64)> {
    let entry = tree.lookup_entry_by_path(path).ok()??;
    if !entry.mode().is_blob() {
        return None;
    }
    let obj = entry.object().ok()?;
    if obj.data.len() > MAX_POINTER_BYTES {
        return None;
    }
    parse_pointer(&obj.data)
}

/// Whether the working-tree file at `path` contains the real smudged content rather than the pointer `oid`.
fn is_smudged_on_disk(path: &Path, oid: &str) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else { return false };
    if !meta.is_file() {
        return false;
    }
    if meta.len() > MAX_POINTER_BYTES as u64 {
        return true;
    }
    let Ok(bytes) = fs::read(path) else { return false };
    parse_pointer(&bytes).is_none_or(|(file_oid, _)| file_oid != oid)
}

fn object_path(objects_dir: &Path, oid: &str) -> Option<PathBuf> {
    let valid = oid.len() == 64 && oid.bytes().all(|b| b.is_ascii_hexdigit());
    valid.then(|| objects_dir.join(&oid[..2]).join(&oid[2..4]).join(oid))
}

fn walk_lfs_objects(root: &Path) -> (u64, u64) {
    let mut objects = 0u64;
    let mut bytes = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.file_type().is_symlink() {
                continue;
            }
            #[cfg(windows)]
            let is_reparse = {
                use std::os::windows::fs::MetadataExt;
                use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
                meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            };
            #[cfg(not(windows))]
            let is_reparse = false;
            if is_reparse {
                continue;
            }
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                objects = objects.saturating_add(1);
                bytes = bytes.saturating_add(meta.len());
            }
        }
    }
    (objects, bytes)
}

fn read_capped_text(path: &Path, max_bytes: u64) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(max_bytes).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn is_missing_lfs(stderr: &str) -> bool {
    let lower = stderr.to_lowercase();
    lower.contains("'lfs' is not a git command")
        || lower.contains("git-lfs: command not found")
        || lower.contains("git-lfs was not found")
        || lower.contains("git-lfs: not found")
}

fn validate_lfs_pattern(pattern: &str) -> Result<()> {
    if pattern.trim().is_empty() {
        return Err(GitError::InvalidInput("Enter a file pattern to track (for example *.psd).".into()));
    }
    if pattern.starts_with('-') {
        return Err(GitError::InvalidInput(format!("Pattern cannot start with '-': {pattern}")));
    }
    if pattern.contains(['\0', '\n', '\r']) {
        return Err(GitError::InvalidInput("Pattern cannot contain line breaks or NUL bytes.".into()));
    }
    Ok(())
}

fn validate_lfs_path(path: &str) -> Result<()> {
    if path.trim().is_empty() {
        return Err(GitError::InvalidInput("File path cannot be empty.".into()));
    }
    if path.starts_with('-') {
        return Err(GitError::InvalidInput(format!("File path cannot start with '-': {path}")));
    }
    if path.contains(['\0', '\n', '\r']) {
        return Err(GitError::InvalidInput("File path cannot contain line breaks or NUL bytes.".into()));
    }
    Ok(())
}

/// Escapes glob metacharacters for `git lfs pull/fetch --include=<path>`.
fn escape_include_path(path: &str) -> Result<String> {
    if path.contains(',') {
        return Err(GitError::InvalidInput(
            "Files with commas in their name cannot be fetched individually. Pull all Git LFS files instead.".into(),
        ));
    }
    escape_pattern(path)
}

/// A pattern for the file at `path`.
fn escape_pattern(path: &str) -> Result<String> {
    validate_lfs_path(path)?;
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        match c {
            // A backslash would be the start of a folder there. Any one character is close enough.
            '[' | ']' if cfg!(windows) => out.push('?'),
            '*' | '?' | '[' | ']' => out.extend(['\\', c]),
            _ => out.push(c),
        }
    }
    Ok(out)
}

/// Parses `"git-lfs/3.5.1 (GitHub; ...)"` into `Some("3.5.1")`.
pub(crate) fn parse_version(text: &str) -> Option<String> {
    let rest = text.split("git-lfs/").nth(1)?;
    let ver = rest.split(|c: char| c.is_whitespace() || c == '(').next()?;
    (!ver.is_empty()).then(|| ver.to_owned())
}

/// Parses a Git LFS v1 pointer file into `(sha256_hex_lowercase, size_bytes)`.
pub(crate) fn parse_pointer(bytes: &[u8]) -> Option<(String, u64)> {
    if bytes.len() > MAX_POINTER_BYTES {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let mut lines = text.lines();
    if lines.next()? != "version https://git-lfs.github.com/spec/v1" {
        return None;
    }
    let mut oid: Option<String> = None;
    let mut size: Option<u64> = None;
    for line in lines {
        if line.starts_with("ext-") {
            continue;
        }
        if let Some(hex) = line.strip_prefix("oid sha256:") {
            if oid.is_some() || hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            oid = Some(hex.to_ascii_lowercase());
        } else {
            let digits = line.strip_prefix("size ")?;
            if size.is_some() || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            size = Some(digits.parse().ok()?);
        }
    }
    Some((oid?, size?))
}

/// Extracts `filter=lfs` patterns from one `.gitattributes` file.
pub(crate) fn parse_gitattributes(text: &str, source: &str) -> Vec<LfsPattern> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((pattern, attrs)) = split_attr_line(line) else { continue };
        let mut filter_lfs = false;
        let mut lockable = false;
        for token in attrs.split_whitespace() {
            match token {
                "filter=lfs" => filter_lfs = true,
                "-filter" | "!filter" => filter_lfs = false,
                t if t.starts_with("filter=") => filter_lfs = false,
                "lockable" => lockable = true,
                "-lockable" | "!lockable" => lockable = false,
                _ => {}
            }
        }
        if filter_lfs {
            out.push(LfsPattern { pattern: unescape_attr_pattern(&pattern), source: source.to_owned(), lockable });
        }
    }
    out
}

fn split_attr_line(line: &str) -> Option<(String, &str)> {
    if let Some(rest) = line.strip_prefix('"') {
        let mut pattern = String::new();
        let mut chars = rest.char_indices();
        while let Some((idx, c)) = chars.next() {
            match c {
                '\\' => {
                    let (_, next) = chars.next()?;
                    pattern.push(next);
                }
                '"' => return Some((pattern, rest[idx + 1..].trim())),
                _ => pattern.push(c),
            }
        }
        None
    } else {
        let split = line.find(char::is_whitespace)?;
        Some((line[..split].to_owned(), line[split..].trim()))
    }
}

fn unescape_attr_pattern(pattern: &str) -> String {
    pattern.replace("[[:space:]]", " ")
}

/// Parses `git lfs ls-files --long` lines: `<64-hex-oid> <*|-> <path>`.
pub(crate) fn parse_ls_files_long(text: &str) -> Vec<(String, bool, String)> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let bytes = line.as_bytes();
        if bytes.len() < 68 || bytes[64] != b' ' || bytes[66] != b' ' {
            continue;
        }
        let oid = &line[..64];
        if !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let downloaded = match bytes[65] {
            b'*' => true,
            b'-' => false,
            _ => continue,
        };
        let path = &line[67..];
        if !path.is_empty() {
            out.push((oid.to_ascii_lowercase(), downloaded, path.to_owned()));
        }
    }
    out
}

fn parse_check_attr_lfs(stdout: &[u8]) -> Vec<String> {
    let mut parts = stdout.split(|&b| b == 0);
    let mut out = Vec::new();
    while let (Some(path), Some(attr), Some(val)) = (parts.next(), parts.next(), parts.next()) {
        if attr == b"filter" && val == b"lfs" && !path.is_empty() {
            out.push(String::from_utf8_lossy(path).into_owned());
        }
    }
    out
}

pub(crate) fn parse_lfs_progress(line: &str) -> Option<crate::Progress> {
    parse_progress_line(line)
}

/// Parses output from `git lfs prune --dry-run`.
pub(crate) fn parse_prune_dry_run(text: &str) -> LfsPrunePreview {
    let mut prunable_objects = 0u64;
    let mut prunable_bytes = 0u64;
    let mut retained_objects = 0u64;
    let mut clean_lines = Vec::new();

    for raw in text.lines() {
        let line = raw.trim().trim_start_matches('✔').trim();
        if line.is_empty() {
            continue;
        }
        clean_lines.push(line.to_owned());
        let lower = line.to_lowercase();
        if let Some(before) = lower.split(" retained").next()
            && let Some(num) = before.split([',', ' ']).rfind(|w| !w.is_empty()).and_then(|w| w.parse::<u64>().ok())
        {
            retained_objects = num;
        }
        if lower.contains("would be pruned") {
            if let Some(num) = lower.split_whitespace().next().and_then(|w| w.parse::<u64>().ok()) {
                prunable_objects = num;
            }
            if let Some(start) = line.rfind('(')
                && let Some(end) = line[start + 1..].find(')')
                && let Some(bytes) = parse_human_size(&line[start + 1..start + 1 + end])
            {
                prunable_bytes = bytes;
            }
        }
    }

    LfsPrunePreview { prunable_objects, prunable_bytes, retained_objects, summary: clean_lines.join("\n") }
}

fn parse_human_size(text: &str) -> Option<u64> {
    let mut parts = text.split_whitespace();
    let num: f64 = parts.next()?.parse().ok()?;
    if !num.is_finite() || num < 0.0 {
        return None;
    }
    let unit = parts.next().unwrap_or("B").to_ascii_uppercase();
    let mult: f64 = match unit.as_str() {
        "B" => 1.0,
        "KB" | "KIB" | "K" => 1024.0,
        "MB" | "MIB" | "M" => 1024.0 * 1024.0,
        "GB" | "GIB" | "G" => 1024.0 * 1024.0 * 1024.0,
        "TB" | "TIB" | "T" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    let scaled = (num * mult).round();
    if scaled.is_finite() && scaled >= 0.0 && scaled <= u64::MAX as f64 { Some(scaled as u64) } else { None }
}

#[derive(Debug, Default, Deserialize)]
struct RawOwner {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Default, Deserialize)]
struct RawLock {
    #[serde(default)]
    id: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    owner: Option<RawOwner>,
    #[serde(default)]
    locked_at: String,
}

#[derive(Debug, Default, Deserialize)]
struct RawVerifiedLocks {
    #[serde(default)]
    ours: Vec<RawLock>,
    #[serde(default)]
    theirs: Vec<RawLock>,
}

impl RawLock {
    fn into_lock(self, ours: bool) -> LfsLock {
        LfsLock {
            id: self.id,
            path: self.path,
            owner: self.owner.map(|o| o.name).unwrap_or_default(),
            locked_at: self.locked_at,
            ours,
        }
    }
}

pub(crate) fn parse_locks_json(text: &str) -> Result<Vec<LfsLock>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if trimmed.starts_with('{') {
        let verified: RawVerifiedLocks =
            serde_json::from_str(trimmed).map_err(|e| GitError::Gix(format!("invalid lfs locks json: {e}")))?;
        let mut out = Vec::with_capacity(verified.ours.len() + verified.theirs.len());
        out.extend(verified.ours.into_iter().map(|l| l.into_lock(true)));
        out.extend(verified.theirs.into_iter().map(|l| l.into_lock(false)));
        return Ok(out);
    }
    let list: Vec<RawLock> =
        serde_json::from_str(trimmed).map_err(|e| GitError::Gix(format!("invalid lfs locks json: {e}")))?;
    Ok(list.into_iter().map(|l| l.into_lock(false)).collect())
}

pub(crate) fn parse_lock_json(text: &str, fallback_path: &str) -> Result<LfsLock> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(LfsLock {
            id: String::new(),
            path: fallback_path.to_owned(),
            owner: String::new(),
            locked_at: String::new(),
            ours: true,
        });
    }
    // A list since Git LFS can lock several files at once, and a single lock before.
    let raw = if trimmed.starts_with('[') {
        serde_json::from_str::<Vec<RawLock>>(trimmed).map(|locks| locks.into_iter().next().unwrap_or_default())
    } else {
        serde_json::from_str::<RawLock>(trimmed)
    };
    let mut lock = raw.map_err(|e| GitError::Gix(format!("invalid lfs lock json: {e}")))?.into_lock(true);
    if lock.path.is_empty() {
        lock.path = fallback_path.to_owned();
    }
    Ok(lock)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_git_lfs_version_string() {
        assert_eq!(parse_version("git-lfs/3.5.1 (GitHub; darwin arm64; go 1.22.2)\n"), Some("3.5.1".into()));
        assert_eq!(parse_version("git-lfs/3.4.0"), Some("3.4.0".into()));
        assert_eq!(parse_version("git version 2.45.0"), None);
    }

    #[test]
    fn parses_valid_pointers_and_rejects_malformed_ones() {
        let oid = "a".repeat(64);
        let valid = format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize 8388608\n");
        assert_eq!(parse_pointer(valid.as_bytes()), Some((oid.clone(), 8388608)));
        let with_ext =
            format!("version https://git-lfs.github.com/spec/v1\next-0-foo=bar\noid sha256:{oid}\nsize 42\n");
        assert_eq!(parse_pointer(with_ext.as_bytes()), Some((oid, 42)));
        assert_eq!(parse_pointer(b"not a pointer"), None);
        assert_eq!(parse_pointer(&vec![b'x'; MAX_POINTER_BYTES + 1]), None);
    }

    #[test]
    fn parses_gitattributes_rules_including_lockable_spaces_and_overrides() {
        let attrs = r#"
# Comment
*.psd filter=lfs diff=lfs merge=lfs -text
assets/*.bin filter=lfs diff=lfs merge=lfs -text lockable
"my file.zip" filter=lfs diff=lfs merge=lfs -text
foo[[:space:]]bar.dat filter=lfs -text
ignored.bin filter=lfs -filter
plain.txt text=auto
"#;
        let rules = parse_gitattributes(attrs, ".gitattributes");
        assert_eq!(
            rules,
            vec![
                LfsPattern { pattern: "*.psd".into(), source: ".gitattributes".into(), lockable: false },
                LfsPattern { pattern: "assets/*.bin".into(), source: ".gitattributes".into(), lockable: true },
                LfsPattern { pattern: "my file.zip".into(), source: ".gitattributes".into(), lockable: false },
                LfsPattern { pattern: "foo bar.dat".into(), source: ".gitattributes".into(), lockable: false },
            ]
        );
    }

    #[test]
    fn parses_ls_files_long_output_including_spaces_and_parentheses() {
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let out = format!("{a} * models/engine (v2).bin\n{b} - assets/hero image.png\r\ninvalid line\n");
        let parsed = parse_ls_files_long(&out);
        assert_eq!(
            parsed,
            vec![(a, true, "models/engine (v2).bin".into()), (b, false, "assets/hero image.png".into())]
        );
    }

    #[test]
    fn parses_prune_dry_run_output() {
        let out = "✔ 5 local objects, 2 retained\n3 files would be pruned (12.5 MB)\n";
        let preview = parse_prune_dry_run(out);
        assert_eq!(preview.retained_objects, 2);
        assert_eq!(preview.prunable_objects, 3);
        assert_eq!(preview.prunable_bytes, (12.5 * 1024.0 * 1024.0) as u64);
        assert!(preview.summary.contains("3 files would be pruned (12.5 MB)"));
    }

    #[test]
    fn parses_locks_json_in_both_verified_and_plain_formats() {
        let verified = r#"{
            "ours": [{"id":"1","path":"a.bin","owner":{"name":"alice"},"locked_at":"2026-01-01T00:00:00Z"}],
            "theirs": [{"id":"2","path":"b.bin","owner":{"name":"bob"},"locked_at":"2026-01-02T00:00:00Z"}]
        }"#;
        let locks = parse_locks_json(verified).unwrap();
        assert_eq!(locks.len(), 2);
        assert!(locks[0].ours && locks[0].owner == "alice" && locks[0].path == "a.bin");
        assert!(!locks[1].ours && locks[1].owner == "bob" && locks[1].path == "b.bin");

        let plain = r#"[{"id":"3","path":"c.bin"}]"#;
        let locks = parse_locks_json(plain).unwrap();
        assert_eq!(locks.len(), 1);
        assert_eq!(locks[0].path, "c.bin");
        assert_eq!(locks[0].owner, "");
        assert!(!locks[0].ours);
    }

    #[test]
    fn validates_patterns_and_paths_against_injection() {
        assert!(validate_lfs_pattern("").is_err());
        assert!(validate_lfs_pattern("--lockable").is_err());
        assert!(validate_lfs_pattern("*.bin\nfoo").is_err());
        assert!(validate_lfs_pattern("*.psd").is_ok());

        assert!(escape_include_path("-rf").is_err());
        assert!(escape_include_path("a,b.bin").is_err());
        let escaped = if cfg!(windows) { r"models/v?1?\*.bin" } else { r"models/v\[1\]\*.bin" };
        assert_eq!(escape_include_path("models/v[1]*.bin").unwrap(), escaped);
        assert_eq!(escape_pattern("a,b.bin").unwrap(), "a,b.bin");
    }

    #[test]
    fn a_new_lock_is_read_from_a_list_and_from_a_single_one() {
        let one = r#"{"id":"1","path":"a.bin","owner":{"name":"ann"},"locked_at":"2026-01-01T00:00:00Z"}"#;
        for text in [one.to_owned(), format!("[{one}]\n")] {
            let lock = parse_lock_json(&text, "a.bin").unwrap();
            assert!(lock.ours && lock.id == "1" && lock.owner == "ann", "{text}");
        }
        assert_eq!(parse_lock_json("[]", "a.bin").unwrap().path, "a.bin");
    }

    #[test]
    fn parses_git_lfs_progress_lines() {
        let p = parse_lfs_progress("Downloading LFS objects:  42% (5/12), 14 MB | 3.2 MB/s").unwrap();
        assert_eq!(p.phase, "Downloading LFS objects");
        assert_eq!(p.percent, Some(42));
        let done = parse_lfs_progress("Filtering content: 100% (3/3), 8.0 MB | 4.0 MB/s, done.").unwrap();
        assert_eq!(done.phase, "Filtering content");
        assert_eq!(done.percent, Some(100));
    }

    #[cfg(unix)]
    #[test]
    fn mock_git_lfs_cli_round_trips_all_operations_and_stop() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let repo_dir = dir.path().join("repo");
        let bin_dir = dir.path().join("bin");
        fs::create_dir_all(&repo_dir).unwrap();
        fs::create_dir_all(&bin_dir).unwrap();

        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(&repo_dir)
                .args([
                    "-c",
                    "filter.lfs.process=",
                    "-c",
                    "filter.lfs.clean=",
                    "-c",
                    "filter.lfs.smudge=",
                    "-c",
                    "filter.lfs.required=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-qb", "main"]);
        git(&["config", "user.name", "Ann"]);
        git(&["config", "user.email", "ann@oxel.dev"]);
        git(&["config", "commit.gpgsign", "false"]);

        let oid = "a".repeat(64);
        let pointer = format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize 4096\n");
        fs::write(repo_dir.join(".gitattributes"), "*.bin filter=lfs diff=lfs merge=lfs -text\n").unwrap();
        fs::write(repo_dir.join("model.bin"), &pointer).unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "initial"]);

        let log_file = dir.path().join("calls.log");
        let script = format!(
            r#"#!/bin/sh
echo "$@" >> "{log}"
cmd="$1"
shift
case "$cmd" in
  version)
    echo "git-lfs/3.5.1 (GitHub; darwin arm64; go 1.22.2)"
    ;;
  install)
    git config --local filter.lfs.smudge "git-lfs smudge -- %f"
    mkdir -p .git/hooks
    printf '#!/bin/sh\ncommand -v git-lfs >/dev/null && git lfs pre-push "$@"\n' > .git/hooks/pre-push
    chmod +x .git/hooks/pre-push
    ;;
  track)
    lockable=""
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --lockable) lockable=" lockable"; shift ;;
        --) shift; break ;;
        *) break ;;
      esac
    done
    printf '%s filter=lfs diff=lfs merge=lfs -text%s\n' "$1" "$lockable" >> .gitattributes
    ;;
  ls-files)
    echo "{oid} - model.bin"
    ;;
  pull|fetch|checkout)
    printf 'Downloading LFS objects:  50%% (1/2), 2.0 KB | 1.0 MB/s\r' >&2
    printf 'Downloading LFS objects: 100%% (2/2), 4.0 KB | 2.0 MB/s, done.\n' >&2
    ;;
  prune)
    if [ "$1" = "--dry-run" ]; then
      echo "4 local objects, 2 retained"
      echo "2 files would be pruned (8 KB)"
    else
      echo "Pruning 2 files" >&2
    fi
    ;;
  locks)
    echo '{{"ours":[{{"id":"11","path":"model.bin","owner":{{"name":"ann"}},"locked_at":"2026-01-01T00:00:00Z"}}],"theirs":[]}}'
    ;;
  lock)
    if [ "$3" = refused.bin ]; then echo "already locked" >&2; exit 1; fi
    echo '[{{"id":"12","path":"model.bin","owner":{{"name":"ann"}},"locked_at":"2026-01-01T00:00:00Z"}}]'
    ;;
  unlock)
    exit 0
    ;;
  *)
    echo "unexpected subcommand: $cmd" >&2
    exit 1
    ;;
esac
"#,
            log = log_file.display(),
            oid = oid
        );
        let mock = bin_dir.join("git-lfs");
        fs::write(&mock, script).unwrap();
        fs::set_permissions(&mock, fs::Permissions::from_mode(0o755)).unwrap();

        let orig_path = std::env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![bin_dir.clone()];
        paths.extend(std::env::split_paths(&orig_path));
        let env = LfsEnv::Override(std::env::join_paths(paths).unwrap());

        let repo = Repo::open(&repo_dir).unwrap();
        assert_eq!(repo.lfs_version_with(&env), Some("3.5.1".into()));

        repo.lfs_install_with(&env).unwrap();
        repo.lfs_track_with(&env, "*.psd", true).unwrap();

        let status = repo.lfs_status_with(&env).unwrap();
        assert_eq!(status.installed.as_deref(), Some("3.5.1"));
        assert!(status.configured);
        assert!(status.hooks_installed);
        assert_eq!(status.patterns.len(), 2);
        assert!(status.patterns.iter().any(|p| p.pattern == "*.psd" && p.lockable));
        assert_eq!(status.files.len(), 1);
        assert_eq!(status.files[0].path, "model.bin");
        assert_eq!(status.files[0].size, 4096);
        assert!(!status.files[0].downloaded);

        repo.lfs_untrack(status.patterns.iter().find(|p| p.pattern == "*.psd").unwrap()).unwrap();
        assert_eq!(repo.lfs_status_with(&env).unwrap().patterns.len(), 1);

        let mut seen_progress = Vec::new();
        let stop = Stop::default();
        assert!(
            repo.lfs_pull_with(&env, Some("origin"), Some("model.bin"), &stop, &mut |p| seen_progress.push(p)).unwrap()
        );
        assert!(seen_progress.iter().any(|p| p.phase == "Downloading LFS objects"));

        assert!(repo.lfs_fetch_with(&env, None, None, true, &stop, &mut |_| {}).unwrap());
        assert!(repo.lfs_checkout_with(&env, &["model.bin"], &stop, &mut |_| {}).unwrap());

        let stopped = Stop::default();
        stopped.stop();
        assert!(!repo.lfs_pull_with(&env, None, None, &stopped, &mut |_| {}).unwrap());

        let preview = repo.lfs_prune_preview_with(&env).unwrap();
        assert_eq!(preview.prunable_objects, 2);
        assert_eq!(preview.retained_objects, 2);
        assert_eq!(preview.prunable_bytes, 8 * 1024);
        assert!(repo.lfs_prune_with(&env, &stop, &mut |_| {}).unwrap());

        let locks = repo.lfs_locks_with(&env, Some("origin")).unwrap();
        assert_eq!(locks.len(), 1);
        assert!(locks[0].ours && locks[0].id == "11");

        assert!(repo.lfs_lock_with(&env, "refused.bin", None).is_err());
        let locked = repo.lfs_lock_with(&env, "model.bin", None).unwrap();
        assert_eq!(locked.id, "12");
        repo.lfs_unlock_with(&env, "model.bin", true, None).unwrap();

        let calls = fs::read_to_string(&log_file).unwrap();
        assert!(calls.contains("pull --include=model.bin origin"));
        assert!(calls.contains("prune --dry-run --verify-remote --verify-unreachable"));
        assert!(calls.contains("prune --verify-remote --verify-unreachable"));
        assert!(calls.contains("fetch --all"));
        assert!(calls.contains("checkout -- model.bin"));
        assert!(calls.contains("unlock --force -- model.bin"));

        // Without git-lfs on PATH, writes return NoGitLfs and status still inspects pointers offline.
        let no_lfs_dir = dir.path().join("only-git");
        fs::create_dir_all(&no_lfs_dir).unwrap();
        let git_bin =
            std::env::split_paths(&orig_path).map(|d| d.join("git")).find(|p| p.is_file()).expect("git in PATH");
        std::os::unix::fs::symlink(git_bin, no_lfs_dir.join("git")).unwrap();
        let no_lfs_env = LfsEnv::Override(no_lfs_dir.into_os_string());

        assert_eq!(repo.lfs_version_with(&no_lfs_env), None);
        assert!(matches!(repo.lfs_install_with(&no_lfs_env), Err(GitError::NoGitLfs)));
        let offline = repo.lfs_status_with(&no_lfs_env).unwrap();
        assert_eq!(offline.installed, None);
        assert_eq!(offline.files.len(), 1);
        assert_eq!(offline.files[0].path, "model.bin");
        assert_eq!(offline.files[0].size, 4096);
        assert!(!offline.files[0].downloaded);
    }
}
