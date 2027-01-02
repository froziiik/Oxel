//! What puts files or a whole clone in the Trash, and what makes a repository of a folder. Nothing here
//! deletes: `Trash` is the only way out.

use crate::run::{run_git, validate_name};
use crate::{GitError, Repo, Result};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Moves one file or folder to the Trash and says where it is now.
pub type Trash<'a> = &'a dyn Fn(&Path) -> io::Result<PathBuf>;

/// Something that git doesn't have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Untracked {
    /// With a slash at the end for a repository inside this one.
    pub path: String,
    pub size: u64,
}

impl Untracked {
    /// A repository of its own, whose commits may be nowhere else.
    pub fn is_repository(&self) -> bool {
        self.path.ends_with('/')
    }
}

/// What went to the Trash, and what didn't.
#[derive(Debug, Default)]
pub struct Cleaned {
    /// From where, to where.
    pub gone: Vec<(PathBuf, PathBuf)>,
    pub failed: Vec<(String, String)>,
}

/// What exists only in this clone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OnlyHere {
    /// Branches with the number of commits that no remote has. A detached HEAD has an empty name.
    pub branches: Vec<(String, usize)>,
    /// Tags on commits that no remote has.
    pub tags: Vec<String>,
    pub stashes: usize,
    /// Changed and untracked files.
    pub files: Vec<String>,
    /// Ignored files, or folders of them.
    pub ignored: Vec<String>,
    /// Folders of other worktrees, which stop working without this one.
    pub worktrees: Vec<PathBuf>,
    /// Submodules aren't looked into.
    pub submodules: bool,
}

impl OnlyHere {
    /// Whether something of the user's work is nowhere else. Ignored files alone are mostly built ones.
    pub fn any(&self) -> bool {
        !(self.branches.is_empty() && self.tags.is_empty() && self.stashes == 0 && self.files.is_empty())
    }
}

impl Repo {
    /// Files that git neither has nor ignores.
    pub fn untracked(&self) -> Result<Vec<Untracked>> {
        let size = |path: &str| {
            let full = self.path().join(path);
            if path.ends_with('/') {
                crate::folder_size(&full)
            } else {
                fs::symlink_metadata(full).map_or(0, |about| about.len())
            }
        };
        Ok(self.untracked_paths()?.into_iter().map(|path| Untracked { size: size(&path), path }).collect())
    }

    fn untracked_paths(&self) -> Result<Vec<String>> {
        let out = self.git_read(["ls-files", "--others", "--exclude-standard", "-z"])?.stdout;
        let paths = out.split(|b| *b == 0).filter(|path| !path.is_empty());
        // A name that isn't UTF-8 couldn't be found again, so it isn't offered.
        Ok(paths.filter_map(|path| std::str::from_utf8(path).ok()).map(str::to_owned).collect())
    }

    /// Moves these to the Trash, a folder as a whole when nothing else is in it. What is no longer untracked
    /// stays.
    pub fn clean(&self, paths: &[String], trash: Trash) -> Result<Cleaned> {
        let now: HashSet<String> = self.untracked_paths()?.into_iter().collect();
        let mut cleaned = Cleaned::default();
        let mut picked = HashSet::new();
        for path in paths {
            if now.contains(path) {
                picked.insert(self.path().join(path.trim_end_matches('/')));
            } else {
                cleaned.failed.push((path.clone(), "git has it now, or it is gone".into()));
            }
        }
        let mut whole: Vec<PathBuf> = picked.iter().map(|path| self.widest(path, &picked)).collect();
        whole.sort();
        whole.dedup();
        for path in whole {
            match trash(&path) {
                Ok(to) => cleaned.gone.push((path, to)),
                Err(e) => {
                    let shown = path.strip_prefix(self.path()).unwrap_or(&path).display().to_string();
                    cleaned.failed.push((shown, e.to_string()));
                }
            }
        }
        Ok(cleaned)
    }

    /// The widest folder around `path` that holds nothing but picked files.
    fn widest(&self, path: &Path, picked: &HashSet<PathBuf>) -> PathBuf {
        let mut best = path;
        for folder in path.ancestors().skip(1) {
            if folder == self.path() || !folder.starts_with(self.path()) || !holds_only(folder, picked) {
                break;
            }
            best = folder;
        }
        best.to_path_buf()
    }

    /// What would be lost with this clone.
    pub fn only_here(&self) -> Result<OnlyHere> {
        let count = |tip: &str| -> Result<usize> {
            let out = self.git_read(["rev-list", "--count", tip, "--not", "--remotes"])?.stdout_string();
            out.trim().parse().map_err(|_| GitError::Gix(format!("git counted {out}")))
        };
        let mut here = OnlyHere::default();
        for (kind, prefix) in [("refs/heads", "refs/heads/"), ("refs/tags", "refs/tags/")] {
            let refs = self.git_read(["for-each-ref", "--format=%(refname)", kind])?.stdout_string();
            for full in refs.lines() {
                // A tag can also name a file or a folder, which has no commits to count.
                let commit = format!("{full}^{{commit}}");
                let is_commit = self.git_read_raw(["rev-parse", "--verify", "--quiet", &commit])?.status.success();
                let name = full.strip_prefix(prefix).unwrap_or(full).to_owned();
                match if is_commit { count(full)? } else { 0 } {
                    0 => {}
                    n if kind == "refs/heads" => here.branches.push((name, n)),
                    _ => here.tags.push(name),
                }
            }
        }
        let head = self.head()?;
        if let (None, Some(oid)) = (&head.branch, &head.oid) {
            let args = ["rev-list", "--count", oid, "--not", "--branches", "--remotes", "--tags"];
            let n = self.git_read(args)?.stdout_string().trim().parse().unwrap_or(0);
            if n > 0 {
                here.branches.push((String::new(), n));
            }
        }
        here.stashes = self.git_read(["stash", "list", "--format=%H"])?.stdout_string().lines().count();
        here.files = self.status()?.files.into_iter().map(|file| file.path).collect();
        here.ignored = self.ignored_files()?;
        here.worktrees = self.worktrees()?.into_iter().filter(|tree| !tree.main).map(|tree| tree.path).collect();
        here.submodules = self.path().join(".gitmodules").exists();
        Ok(here)
    }

    /// Moves the clone's folder to the Trash. `seen` is what the user was told would go with it: if there is
    /// something else now, this refuses.
    pub fn trash_clone(&self, seen: &OnlyHere, trash: Trash) -> Result<PathBuf> {
        let refuse = |why: &str| Err(GitError::InvalidInput(why.into()));
        let folder = self.path().canonicalize()?;
        if !self.git_dir().canonicalize()?.starts_with(&folder) || self.git_dir().canonicalize()? == folder {
            return refuse("this folder doesn't hold its own repository");
        }
        let now = self.only_here()?;
        if !now.worktrees.is_empty() {
            return refuse("other worktrees need this folder. Remove them first");
        }
        if now != *seen {
            return refuse("something changed in this clone meanwhile. Look again");
        }
        // Without the prefix `\\?\` of a real path on Windows, which its Recycle Bin doesn't take.
        Ok(trash(dunce::simplified(&folder))?)
    }

    /// Makes a repository of a folder that isn't in one, on this branch. Its files stay as they are, and nothing is committed.
    pub fn init_on(folder: &Path, branch: &str) -> Result<Self> {
        validate_name(branch, "branch")?;
        let refuse = |why: String| Err(GitError::InvalidInput(why));
        let folder = folder.canonicalize()?;
        if !folder.is_dir() {
            return refuse(format!("{} is not a folder", folder.display()));
        }
        if std::env::home_dir().and_then(|home| home.canonicalize().ok()).is_some_and(|home| home.starts_with(&folder))
        {
            return refuse("this folder holds everything of yours. Choose one inside it".into());
        }
        // Git doesn't take the prefix `\\?\` of a real path on Windows.
        let folder = dunce::simplified(&folder);
        if let Ok(outer) = Self::discover(folder) {
            return refuse(format!("{} is in a repository already", outer.path().display()));
        }
        run_git(folder, ["check-ref-format", "--branch", branch], None, &[], true, true)
            .map_err(|_| GitError::InvalidInput(format!("{branch} can't be the name of a branch")))?;
        run_git(folder, ["init", "--quiet", &format!("--initial-branch={branch}")], None, &[], false, true)?;
        Self::open(folder)
    }

    /// The first branch that git gives new repositories on this Mac.
    pub fn usual_first_branch() -> String {
        let args = ["config", "--global", "--includes", "--get", "init.defaultBranch"];
        let found = run_git(Path::new("/"), args, None, &[], true, false).ok().filter(|out| out.status.success());
        let name = found.map(|out| out.stdout_string().trim().to_owned()).unwrap_or_default();
        if name.is_empty() { "main".into() } else { name }
    }
}

/// Whether every file in a folder is picked. Folders without files don't count.
fn holds_only(folder: &Path, picked: &HashSet<PathBuf>) -> bool {
    let Ok(entries) = fs::read_dir(folder) else { return false };
    entries.into_iter().all(|entry| {
        entry.is_ok_and(|entry| {
            let path = entry.path();
            #[cfg(windows)]
            let is_reparse = {
                use std::os::windows::fs::MetadataExt;
                use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
                fs::symlink_metadata(&path).is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
            };
            #[cfg(not(windows))]
            let is_reparse = false;
            let is_folder = !is_reparse && entry.file_type().is_ok_and(|kind| kind.is_dir());
            picked.contains(&path) || (is_folder && holds_only(&path, picked))
        })
    })
}
