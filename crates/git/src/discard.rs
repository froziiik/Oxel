//! Taking changes out of files, and bringing them back byte by byte.

use std::{
    fs,
    io::{self, ErrorKind, Write},
    path::PathBuf,
};

#[cfg(unix)]
use std::os::unix::{
    ffi::OsStrExt,
    fs::{PermissionsExt, symlink},
};

use crate::{GitError, Repo, Result, patch::remove_path};

/// A file as it was, kept as an object of the repository. Unlike a snapshot it isn't converted, so line ends stay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Kept {
    oid: String,
    mode: u32,
    link: bool,
}

impl Kept {
    pub(crate) fn is_link(&self) -> bool {
        self.link
    }

    /// Whether `id` is the start of its object's name.
    pub(crate) fn is(&self, id: &str) -> bool {
        self.oid.starts_with(id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    path: String,
    before: Option<Kept>,
    after: Option<Kept>,
}

/// What was discarded, for `Repo::undo_discard`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discarded {
    files: Vec<Change>,
    /// Were marked as to be added.
    intended: Vec<String>,
}

impl Discarded {
    pub(crate) fn one(path: &str, before: Option<Kept>, after: Option<Kept>) -> Self {
        Self { files: vec![Change { path: path.into(), before, after }], intended: vec![] }
    }

    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.iter().map(|f| f.path.as_str())
    }
}

impl Repo {
    /// The place of a file, if nothing on the way is a link to somewhere else.
    pub(crate) fn place(&self, path: &str) -> Result<PathBuf> {
        let mut full = self.path().to_path_buf();
        let parts: Vec<_> = std::path::Path::new(path).components().collect();
        if parts.is_empty() || !parts.iter().all(|p| matches!(p, std::path::Component::Normal(_))) {
            return Err(GitError::InvalidInput(format!("{path} isn't a file of this repository")));
        }
        for (i, part) in parts.iter().enumerate() {
            let name = part.as_os_str().to_string_lossy();
            let trimmed = name.trim_end_matches(['.', ' ']);
            if trimmed.eq_ignore_ascii_case(".git") {
                return Err(GitError::InvalidInput(format!("{path} touches git's own folder")));
            }
            full.push(part);
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
                // Junctions can redirect a write even when is_symlink() is false.
                if part.as_os_str().as_encoded_bytes().contains(&b':')
                    || fs::symlink_metadata(&full)
                        .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
                {
                    return Err(GitError::InvalidInput(format!("Cannot safely change {path} on Windows")));
                }
            }
            if i + 1 < parts.len() && fs::symlink_metadata(&full).is_ok_and(|m| m.is_symlink()) {
                return Err(GitError::InvalidInput(format!("{path} is behind a link")));
            }
        }
        Ok(full)
    }

    /// Keeps a file as it is now. `None` if there is none.
    pub(crate) fn keep(&self, path: &str) -> Result<Option<Kept>> {
        let full = self.place(path)?;
        let about = match fs::symlink_metadata(&full) {
            Ok(about) => about,
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let bytes = if about.is_symlink() {
            #[cfg(windows)]
            return Err(GitError::InvalidInput(format!("Cannot safely discard a Windows link at {path}")));
            #[cfg(unix)]
            {
                fs::read_link(&full)?.as_os_str().as_bytes().to_vec()
            }
        } else if about.is_file() {
            fs::read(&full)?
        } else {
            return Err(GitError::InvalidInput(format!("{path} is a folder, and Oxel leaves it alone")));
        };
        let oid = self.git_write_env(["hash-object", "-w", "--no-filters", "--stdin"], &[], Some(&bytes))?;
        #[cfg(windows)]
        let mode = u32::from(about.permissions().readonly());
        #[cfg(unix)]
        let mode = about.permissions().mode() & 0o7777;
        Ok(Some(Kept { oid: oid.stdout_string().trim().into(), mode, link: about.is_symlink() }))
    }

    pub(crate) fn kept_bytes(&self, kept: &Kept) -> Result<Vec<u8>> {
        Ok(self.git_read(["cat-file", "blob", &kept.oid])?.stdout)
    }

    /// Writes into the file that is there, so that its permissions and whatever else belongs to it stay.
    pub(crate) fn write_file(&self, path: &str, content: &[u8], mode: Option<u32>) -> Result<()> {
        let full = self.place(path)?;
        if let Some(folder) = full.parent() {
            fs::create_dir_all(folder)?;
        }
        let existing_meta = match fs::symlink_metadata(&full) {
            Ok(meta) if !meta.is_file() => return Err(io::Error::other(format!("{path} isn't a plain file")).into()),
            Ok(meta) => Some(meta),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let parent = full.parent().unwrap_or_else(|| self.path());
        let stem = full.file_name().and_then(|n| n.to_str()).unwrap_or("file");
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let pid = std::process::id();
        let (tmp, mut file) = loop {
            let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let candidate = parent.join(format!(".oxel-{stem}-{pid}-{seq}.tmp"));
            match fs::File::create_new(&candidate) {
                Ok(file) => break (candidate, file),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        };
        let write_res = (|| -> io::Result<()> {
            file.write_all(content)?;
            if let Some(mode) = mode {
                #[cfg(unix)]
                file.set_permissions(fs::Permissions::from_mode(mode))?;
                #[cfg(windows)]
                if mode != 0 {
                    let mut permissions = file.metadata()?.permissions();
                    permissions.set_readonly(true);
                    file.set_permissions(permissions)?;
                }
            } else if let Some(meta) = &existing_meta {
                let _ = file.set_permissions(meta.permissions());
            }
            file.sync_all()
        })();
        drop(file);
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
        #[cfg(windows)]
        #[expect(clippy::permissions_set_readonly_false, reason = "it only makes files world-writable on Unix")]
        if let Some(meta) = &existing_meta
            && meta.permissions().readonly()
        {
            let mut perms = meta.permissions();
            perms.set_readonly(false);
            let _ = fs::set_permissions(&full, perms);
        }
        if let Err(e) = fs::rename(&tmp, &full) {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
        Ok(())
    }

    /// Discards the unstaged changes of files, saving a snapshot first. New files are deleted.
    pub fn discard(&self, paths: &[&str]) -> Result<Discarded> {
        // Before anything else, since it also refuses folders with a repository of their own.
        let before = paths.iter().map(|p| self.keep(p)).collect::<Result<Vec<_>>>()?;
        self.take_snapshot("before discarding files")?;
        let list = |args: &[&str]| -> Result<Vec<String>> {
            if paths.is_empty() {
                return Ok(vec![]);
            }
            let out = self.git_read([&["--literal-pathspecs"], args, &["-z", "--"], paths].concat())?.stdout_string();
            Ok(out.split('\0').filter(|p| !p.is_empty()).map(str::to_owned).collect())
        };
        let tracked = list(&["ls-files"])?;
        let intended = list(&["diff", "--no-ext-diff", "--no-renames", "--name-only", "--diff-filter=A"])?;
        let is_in = |list: &[String], path: &str| list.iter().any(|p| p == path);
        let (old, new): (Vec<&str>, Vec<&str>) = paths.iter().partition(|p| is_in(&tracked, p) && !is_in(&intended, p));
        if !old.is_empty() {
            self.write_files(&[&["--literal-pathspecs", "checkout", "--"], &old[..]].concat())?;
        }
        let marked: Vec<&str> = new.iter().copied().filter(|p| is_in(&intended, p)).collect();
        if !marked.is_empty() {
            self.git_write([&["update-index", "--force-remove", "--"], &marked[..]].concat())?;
        }
        for path in new {
            remove_path(&self.place(path)?)?;
        }
        let files = paths
            .iter()
            .zip(before)
            .map(|(path, before)| Ok(Change { path: path.to_string(), before, after: self.keep(path)? }));
        Ok(Discarded { files: files.collect::<Result<_>>()?, intended })
    }

    /// Brings discarded changes back. Refuses if one of the files changed since.
    pub fn undo_discard(&self, gone: &Discarded) -> Result<()> {
        for file in &gone.files {
            if self.keep(&file.path)? != file.after {
                return Err(GitError::UndoBlocked(format!("{} changed since", file.path)));
            }
        }
        for Change { path, before, .. } in &gone.files {
            let full = self.place(path)?;
            match before {
                None => remove_path(&full)?,
                Some(kept) => {
                    let bytes = self.kept_bytes(kept)?;
                    if kept.link || fs::symlink_metadata(&full).is_ok_and(|m| m.is_symlink()) {
                        remove_path(&full)?;
                    }
                    if kept.link {
                        if let Some(folder) = full.parent() {
                            fs::create_dir_all(folder)?;
                        }
                        #[cfg(unix)]
                        symlink(std::ffi::OsStr::from_bytes(&bytes), &full)?;
                    } else {
                        self.write_file(path, &bytes, Some(kept.mode))?;
                    }
                }
            }
        }
        let intended: Vec<&str> = gone.intended.iter().map(String::as_str).collect();
        self.intend_to_add(&intended)
    }

    /// Lets git know of new files without their content, so that they show in diffs.
    pub fn intend_to_add(&self, paths: &[&str]) -> Result<()> {
        if !paths.is_empty() {
            self.git_write([&["--literal-pathspecs", "add", "--intent-to-add", "--"], paths].concat())?;
        }
        Ok(())
    }

    /// Makes git stop looking for changes in a file, or look again.
    pub fn assume_unchanged(&self, paths: &[&str], on: bool) -> Result<()> {
        if !paths.is_empty() {
            let how = if on { "--assume-unchanged" } else { "--no-assume-unchanged" };
            self.git_write([&["update-index", how, "--"], paths].concat())?;
        }
        Ok(())
    }

    /// The files in which git doesn't look for changes.
    pub fn assumed_unchanged(&self) -> Result<Vec<String>> {
        let out = self.git_read(["ls-files", "-v", "-z"])?.stdout_string();
        let assumed =
            |e: &str| e.starts_with(|c: char| c.is_ascii_lowercase()).then(|| e.get(2..)).flatten().map(Into::into);
        Ok(out.split('\0').filter_map(assumed).collect())
    }
}
