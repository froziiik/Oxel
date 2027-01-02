//! Clones that hold only a part: without history, without the contents of files, or only some folders.

use crate::remote::Progress;
use crate::run::{run_git_progress_env, validate_name};
use crate::{GitError, Repo, Result};
use gix::ObjectId;
use std::ffi::OsString;
use std::path::Path;

/// What to leave out of a new clone. The default leaves out nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloneOptions {
    /// Only the newest commit of each branch.
    pub no_history: bool,
    /// What files hold is fetched when something needs it.
    pub no_contents: bool,
    /// Only these folders, and the files beside them on the way there. Empty for all.
    pub folders: Vec<String>,
    /// Keep Git LFS files as pointers during clone (`GIT_LFS_SKIP_SMUDGE=1`).
    pub skip_lfs: bool,
}

/// What a clone holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extent {
    pub no_history: bool,
    pub no_contents: bool,
    /// `None` when every folder is there.
    pub folders: Option<Vec<String>>,
    /// Folders were picked by patterns, which only the terminal can change.
    pub patterns: bool,
}

impl Repo {
    /// Clones `url` into `dir`, without what `options` leaves out.
    pub fn clone_with(
        url: &str,
        dir: impl AsRef<Path>,
        options: &CloneOptions,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<Self> {
        validate_name(url, "clone url")?;
        let folders = clean_folders(&options.folders)?;
        let target = dir.as_ref();
        let parent = target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
        let mut args: Vec<OsString> = vec!["clone".into(), "--progress".into()];
        if options.no_history {
            // One commit deep alone would leave out the other branches.
            args.extend(["--depth=1".into(), "--no-single-branch".into()]);
        }
        if options.no_contents {
            args.push("--filter=blob:none".into());
        }
        if !folders.is_empty() {
            args.push("--sparse".into());
        }
        args.extend(["--".into(), url.into(), target.as_os_str().to_os_string()]);
        let mut env = Vec::new();
        if options.skip_lfs {
            env.push(("GIT_LFS_SKIP_SMUDGE", OsString::from("1")));
        }
        run_git_progress_env(parent, args, &env, progress)?;
        let repo = Self::open(target)?;
        if !folders.is_empty() {
            repo.set_folders(&folders)?;
        }
        Ok(repo)
    }

    pub fn extent(&self) -> Result<Extent> {
        let shallow = self.git_read(["rev-parse", "--is-shallow-repository"])?.stdout_string();
        let mut extent =
            Extent { no_history: shallow.trim() == "true", no_contents: self.is_partial()?, ..Extent::default() };
        if self.flag("core.sparseCheckout")? {
            // Not set means folders, since git 2.37.
            let cone = self.config("core.sparseCheckoutCone")?.is_none_or(|on| on != "false");
            if cone {
                let listed = self.git_read(["-c", "core.quotePath=false", "sparse-checkout", "list"])?.stdout_string();
                extent.folders = Some(listed.lines().map(str::to_owned).collect());
            } else {
                extent.patterns = true;
            }
        }
        Ok(extent)
    }

    fn is_partial(&self) -> Result<bool> {
        let found = self.git_read_raw(["config", "--get-regexp", r"^remote\..*\.promisor$"])?.stdout_string();
        Ok(found.lines().any(|line| line.ends_with(" true")))
    }

    /// Gets the commits that a clone without history left out.
    pub fn fetch_history(&self, remote: &str, progress: &mut dyn FnMut(Progress)) -> Result<()> {
        validate_name(remote, "remote")?;
        self.git_write_progress(["fetch", "--unshallow", "--progress", "--", remote], progress).map(drop)
    }

    /// The folders at the top of the present commit, also those that aren't on the disk.
    pub fn top_folders(&self) -> Result<Vec<String>> {
        if self.head()?.oid.is_none() {
            return Ok(Vec::new());
        }
        let listed = self.git_read(["ls-tree", "-d", "--name-only", "--full-tree", "-z", "HEAD"])?.stdout_string();
        Ok(listed.split('\0').filter(|name| !name.is_empty()).map(str::to_owned).collect())
    }

    /// Keeps only these folders on the disk, or all if there are none. What isn't committed stays where it is.
    /// Git would delete ignored files in folders that go, so this refuses and names them.
    pub fn set_folders(&self, folders: &[String]) -> Result<()> {
        let folders = clean_folders(folders)?;
        if folders.is_empty() {
            return self.git_write(["sparse-checkout", "disable"]).map(drop);
        }
        let lost: Vec<_> = self.ignored_files()?.into_iter().filter(|path| !stays(path, &folders)).collect();
        if let Some(first) = lost.first() {
            let more = if lost.len() > 1 { format!(" and {} more", lost.len() - 1) } else { String::new() };
            return Err(GitError::InvalidInput(format!(
                "git ignores {first}{more}, and would delete it with its folder. Move it away first, or keep that folder"
            )));
        }
        let lines = folders.iter().map(|folder| quoted(folder)).collect::<Vec<_>>().join("\n") + "\n";
        self.git_write_env(["sparse-checkout", "set", "--cone", "--stdin"], &[], Some(lines.as_bytes())).map(drop)
    }

    /// Files that git ignores, or folders that hold nothing else (with a slash at the end).
    pub fn ignored_files(&self) -> Result<Vec<String>> {
        let args = ["status", "--porcelain", "-z", "--ignored=traditional", "--untracked-files=normal"];
        let listed = self.git_read(args)?.stdout_string();
        Ok(listed.split('\0').filter_map(|entry| entry.strip_prefix("!! ")).map(str::to_owned).collect())
    }

    /// What a file holds. In a clone without contents it may have to be fetched, which only git itself does.
    pub(crate) fn read_blob(&self, repo: &gix::Repository, oid: ObjectId) -> Result<Vec<u8>> {
        match repo.find_blob(oid) {
            Ok(blob) => Ok(blob.data.clone()),
            Err(_) if self.is_partial()? => Ok(self.git_read(["cat-file", "blob", &oid.to_string()])?.stdout),
            Err(e) => Err(GitError::Gix(e.to_string())),
        }
    }

    /// One setting of git, from wherever it's set.
    pub(crate) fn config(&self, key: &str) -> Result<Option<String>> {
        let found = self.git_read_raw(["config", "--get", key])?;
        Ok(found.status.success().then(|| found.stdout_string().trim_end_matches('\n').to_owned()))
    }

    fn flag(&self, key: &str) -> Result<bool> {
        Ok(self.git_read_raw(["config", "--type=bool", "--get", key])?.stdout_string().trim() == "true")
    }
}

fn clean_folders(folders: &[String]) -> Result<Vec<String>> {
    let mut clean = Vec::new();
    for folder in folders {
        let folder = folder.trim_matches('/');
        if folder.is_empty() {
            continue;
        }
        if folder.contains(['\n', '\0']) || folder.split('/').any(|part| matches!(part, "" | "." | "..")) {
            return Err(GitError::InvalidInput(format!("not a folder of the repository: {folder}")));
        }
        if !clean.iter().any(|known| known == folder) {
            clean.push(folder.to_owned());
        }
    }
    Ok(clean)
}

/// Whether a file or folder is still on the disk when only `folders` are.
fn stays(path: &str, folders: &[String]) -> bool {
    let path = path.trim_end_matches('/');
    let under = |inner: &str, outer: &str| inner.strip_prefix(outer).is_some_and(|rest| rest.starts_with('/'));
    let parent = path.rsplit_once('/').map(|(parent, _)| parent);
    folders.iter().any(|folder| {
        // In it, or a file on the way to it, which stays too.
        path == folder || under(path, folder) || parent.is_some_and(|parent| under(folder, parent))
    }) || parent.is_none()
}

/// Lines on stdin are read like strings in C when they start with a quote.
fn quoted(folder: &str) -> String {
    if !folder.contains(['"', '\\']) {
        return folder.to_owned();
    }
    format!("\"{}\"", folder.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_stays_with_some_folders() {
        let folders = ["docs".to_string(), "crates/ui".to_string()];
        for path in ["docs/a.log", "docs/", "crates/ui/target/", "crates/.env", ".env", "target/"] {
            assert!(stays(path, &folders), "{path}");
        }
        for path in ["crates/git/.env", "documents/a.log", "crates/ui2/x"] {
            assert!(!stays(path, &folders), "{path}");
        }
    }

    #[test]
    fn folders_outside_the_repository_are_refused() {
        assert!(clean_folders(&["../up".into()]).is_err());
        assert!(clean_folders(&["a//b".into()]).is_err());
        assert_eq!(clean_folders(&["/a/".into(), "a".into(), " ".into(), "".into()]).unwrap(), ["a", " "]);
    }
}
