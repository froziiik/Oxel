//! Worktrees: more folders of the same repository, each with a branch of its own.

use crate::run::validate_name;
use crate::{GitError, Operation, Repo, Result};
use std::ffi::OsString;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Worktree {
    pub path: PathBuf,
    /// `None` when it's on a commit without a branch.
    pub branch: Option<String>,
    pub oid: Option<String>,
    /// The folder with the repository itself. It can't be removed.
    pub main: bool,
    pub locked: bool,
    pub lock_reason: Option<String>,
    /// Why git would forget it, such as a folder that is gone.
    pub prunable: Option<String>,
}

/// What a new worktree starts with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeFrom {
    /// A branch that no other worktree has open.
    Branch(String),
    NewBranch {
        name: String,
        start: Option<String>,
    },
    /// A pull request. `head` is its branch when that is in the same repository.
    Pull {
        remote: String,
        number: u64,
        head: Option<String>,
    },
}

/// What would be lost with a worktree's folder.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Unsaved {
    /// Changed and new files that aren't committed.
    pub files: Vec<String>,
    /// Files and folders that git ignores. Nothing can bring these back.
    pub ignored: Vec<String>,
    /// Commits that are on no branch and no tag.
    pub commits: usize,
    /// A merge or rebase that isn't finished.
    pub operation: Option<Operation>,
}

impl Unsaved {
    /// Whether removing has to be asked for. Ignored files alone, such as a build, are only named.
    pub fn any(&self) -> bool {
        !self.files.is_empty() || self.commits > 0 || self.operation.is_some()
    }
}

/// A worktree that was removed, to bring it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedWorktree {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub oid: String,
    /// Holds what wasn't committed.
    snapshot: Option<String>,
}

impl Repo {
    pub fn worktrees(&self) -> Result<Vec<Worktree>> {
        let out = self.git_read(["worktree", "list", "--porcelain", "-z"])?;
        Ok(parse_worktrees(&out.stdout_string()))
    }

    pub fn add_worktree(&self, path: impl AsRef<Path>, from: &WorktreeFrom) -> Result<()> {
        let path = path.as_ref();
        if !path.is_absolute() {
            return Err(GitError::InvalidInput(format!("the folder needs its whole path: {}", path.display())));
        }
        let add = |options: &[&str], start: Option<&str>| {
            let mut args: Vec<OsString> = vec!["worktree".into(), "add".into()];
            args.extend(options.iter().map(Into::into));
            args.extend(["--".into(), path.into()]);
            args.extend(start.map(Into::into));
            self.new_worktree(args, path)
        };
        match from {
            WorktreeFrom::Branch(branch) => {
                validate_name(branch, "branch name")?;
                add(&[], Some(branch))
            }
            WorktreeFrom::NewBranch { name, start } => {
                validate_name(name, "branch name")?;
                let start = start.as_deref().map(|start| self.branch_first(start)).transpose()?;
                add(&["-b", name], start.as_deref())
            }
            WorktreeFrom::Pull { remote, number, head } => {
                validate_name(remote, "remote")?;
                add(&["--detach"], None)?;
                // From here on it's the same as in a clone, only in the new folder.
                let there = Repo::open(path).and_then(|new| new.checkout_pull(remote, *number, head.as_deref()));
                if let Err(e) = there {
                    // Made a moment ago, so nothing of anybody's is in it.
                    let args =
                        ["worktree".as_ref(), "remove".as_ref(), "--force".as_ref(), "--".as_ref(), path.as_os_str()];
                    let _ = self.git_write(args);
                    return Err(e);
                }
                Ok(())
            }
        }
    }

    /// A failed `post-checkout` hook is no reason to say that there is none. If git itself fails, it removes the folder.
    fn new_worktree(&self, args: Vec<OsString>, path: &Path) -> Result<()> {
        let made = || path.join(".git").exists();
        let before = made();
        self.git_write(args).map(drop).or_else(|err| if !before && made() { Ok(()) } else { Err(err) })
    }

    /// What would be lost if this worktree's folder went away.
    pub fn unsaved(&self) -> Result<Unsaved> {
        let files = self.status()?.files.into_iter().map(|f| f.path).collect();
        let ignored = self.ignored_files()?;
        let head = self.head()?;
        let commits = match (&head.branch, &head.oid) {
            (None, Some(oid)) => {
                let args = ["rev-list", "--count", oid, "--not", "--branches", "--remotes", "--tags"];
                self.git_read(args)?.stdout_string().trim().parse().unwrap_or(0)
            }
            _ => 0,
        };
        Ok(Unsaved { files, ignored, commits, operation: self.operation()? })
    }

    /// Removes a worktree and its folder. With something unsaved it refuses, unless `lose_changes` is set.
    /// Even then a snapshot stays, from which `restore_worktree` brings back all but ignored files.
    pub fn remove_worktree(&self, path: impl AsRef<Path>, lose_changes: bool) -> Result<RemovedWorktree> {
        let path = path.as_ref();
        let known = self.worktrees()?.into_iter().find(|w| same_folder(&w.path, path));
        let known = known.ok_or_else(|| GitError::NotFound(format!("worktree {}", path.display())))?;
        if known.main {
            return Err(GitError::InvalidInput("this folder holds the repository itself".into()));
        }
        if same_folder(&known.path, self.path()) {
            return Err(GitError::InvalidInput("a worktree can't remove itself".into()));
        }
        if known.locked {
            return Err(GitError::InvalidInput("this worktree is locked".into()));
        }
        let there = Repo::open(&known.path)?;
        let unsaved = there.unsaved()?;
        if unsaved.any() && !lose_changes {
            return Err(GitError::InvalidInput(format!(
                "{} has something that isn't committed: {}",
                known.path.display(),
                unsaved.files.first().map_or("commits on no branch", String::as_str)
            )));
        }
        // An unborn branch has nothing to come back to.
        let oid = there.head()?.oid.unwrap_or_default();
        let snapshot = match unsaved.any() {
            true => Some(there.take_snapshot("before removing a worktree")?),
            false => None,
        };
        let mut args: Vec<OsString> = vec!["worktree".into(), "remove".into()];
        // Without it git looks once more, and refuses what changed since.
        if lose_changes {
            args.push("--force".into());
        }
        args.extend(["--".into(), known.path.clone().into()]);
        self.git_write(args)?;
        Ok(RemovedWorktree { path: known.path, branch: known.branch, oid, snapshot })
    }

    /// Undoes `remove_worktree`, with what wasn't committed.
    pub fn restore_worktree(&self, removed: &RemovedWorktree) -> Result<()> {
        if fs::symlink_metadata(&removed.path).is_ok() {
            return Err(GitError::UndoBlocked(format!("{} is there again", removed.path.display())));
        }
        if removed.oid.is_empty() {
            return Err(GitError::UndoBlocked("it had no commit yet".into()));
        }
        let mut args: Vec<OsString> = vec!["worktree".into(), "add".into()];
        let start = match &removed.branch {
            Some(branch) => {
                if self.local_branch_oid(branch).as_deref() != Some(&removed.oid) {
                    return Err(GitError::UndoBlocked(format!("branch '{branch}' has moved since")));
                }
                branch
            }
            None => {
                args.push("--detach".into());
                &removed.oid
            }
        };
        args.extend(["--".into(), removed.path.clone().into(), start.into()]);
        self.new_worktree(args, &removed.path)?;
        match &removed.snapshot {
            Some(id) => Repo::open(&removed.path)?.restore_snapshot(id),
            None => Ok(()),
        }
    }

    /// Forgets worktrees whose folder is gone. Locked ones stay.
    pub fn prune_worktrees(&self) -> Result<()> {
        self.git_write(["worktree", "prune"]).map(drop)
    }

    /// Keeps a worktree from being removed or forgotten, for one on a disk that isn't always there.
    pub fn lock_worktree(&self, path: impl AsRef<Path>, reason: &str) -> Result<()> {
        let mut args: Vec<OsString> = vec!["worktree".into(), "lock".into()];
        if !reason.trim().is_empty() {
            args.push(format!("--reason={}", reason.trim()).into());
        }
        args.extend(["--".into(), path.as_ref().into()]);
        self.git_write(args).map(drop)
    }

    pub fn unlock_worktree(&self, path: impl AsRef<Path>) -> Result<()> {
        self.git_write(["worktree".as_ref(), "unlock".as_ref(), "--".as_ref(), path.as_ref().as_os_str()]).map(drop)
    }
}

/// What a folder takes on the disk, in bytes. Reads every folder in it, so keep it off the main thread.
pub fn folder_size(folder: &Path) -> u64 {
    let mut size = 0;
    let mut left = vec![folder.to_path_buf()];
    while let Some(folder) = left.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            // Doesn't follow links, so nothing outside counts and nothing goes in circles.
            let Ok(meta) = entry.metadata() else { continue };
            #[cfg(unix)]
            let bytes = meta.blocks() * 512;
            #[cfg(windows)]
            let bytes = meta.len();
            size += bytes;
            #[cfg(windows)]
            let is_reparse = {
                use std::os::windows::fs::MetadataExt;
                use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
                meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            };
            #[cfg(not(windows))]
            let is_reparse = false;
            if meta.is_dir() && !is_reparse {
                left.push(entry.path());
            }
        }
    }
    size
}

/// Git names folders without links in them, such as `/private/var` for `/var`.
pub fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn parse_worktrees(output: &str) -> Vec<Worktree> {
    let mut found: Vec<Worktree> = Vec::new();
    for line in output.split('\0') {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        let reason = || Some(value.to_owned()).filter(|v| !v.is_empty());
        if key == "worktree" {
            found.push(Worktree { path: value.into(), main: found.is_empty(), ..Default::default() });
            continue;
        }
        let Some(tree) = found.last_mut() else { continue };
        match key {
            "HEAD" => tree.oid = reason().filter(|oid| oid.bytes().any(|b| b != b'0')),
            "branch" => tree.branch = Some(value.strip_prefix("refs/heads/").unwrap_or(value).to_owned()),
            "locked" => (tree.locked, tree.lock_reason) = (true, reason()),
            "prunable" => tree.prunable = Some(value.to_owned()),
            _ => {}
        }
    }
    found
}
