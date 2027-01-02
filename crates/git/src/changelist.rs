//! Committing only some files. Whatever is staged or changed in the others stays as it is.

use crate::{Check, CommitOptions, Committed, FileStatus, Findings, GitError, Operation, Repo, Result, Stop};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::time::Duration;

/// Another program may hold the index for a moment.
const TRIES: usize = 20;

/// What a commit of some files takes from where.
struct Group {
    /// Everything that belongs to the group, with the old names of renamed files.
    paths: HashSet<String>,
    /// Go in as they are staged.
    staged: Vec<String>,
    /// Go in as they are on disk.
    whole: Vec<String>,
}

/// Entries of an index or a tree, as "mode blob", by path.
type Entries = HashMap<String, String>;

impl Repo {
    /// Commits only `paths`. A file with staged changes goes in as it is staged, and its other changes stay. The others
    /// go in whole, new ones too. Hooks see an index with only these files, as with `git commit --only`.
    ///
    /// If a hook refuses, tracked files outside of `paths` that hooks changed are put back, after a snapshot.
    pub fn commit_group(
        &self,
        opts: &CommitOptions,
        paths: &[&str],
        without_hooks: bool,
        stop: &Stop,
        output: &mut dyn FnMut(&str),
    ) -> Result<Committed> {
        if opts.all {
            return Err(GitError::InvalidInput("a changelist can't be committed together with everything".into()));
        }
        let group = self.group(paths)?;
        let old_head = self.head()?.oid;
        let index = self.index_entries()?;
        let done = self.with_group_index(&group, |env| {
            self.commit_with(opts, without_hooks, stop, output, Some((&group.paths, env)))
        })?;
        if let Committed::Done(new) = &done {
            self.follow_commit(&group, &index, old_head.as_deref(), new)?;
        }
        Ok(done)
    }

    /// `check_staged` for what `commit_group` would commit.
    pub fn check_group(&self, paths: &[&str], checks: &[Check]) -> Result<Findings> {
        let group = self.group(paths)?;
        self.with_group_index(&group, |env| self.check_index(checks, env))
    }

    /// What `commit_group` would commit, as `git diff` with `args` shows it.
    pub(crate) fn group_diff(&self, paths: &[&str], args: &[&str]) -> Result<Vec<u8>> {
        let group = self.group(paths)?;
        self.with_group_index(&group, |env| Ok(self.git_write_env(args, env, None)?.stdout))
    }

    fn group(&self, paths: &[&str]) -> Result<Group> {
        match self.operation()? {
            None | Some(Operation::Bisect) => {}
            Some(_) => {
                return Err(GitError::InvalidInput(
                    "finish the merge or rebase first. Only everything together can be committed until then".into(),
                ));
            }
        }
        let wanted: HashSet<&str> = paths.iter().copied().collect();
        let files = self.status()?.files;
        let listed: HashSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
        let index = self.index_entries()?;
        let mut group = Group { paths: HashSet::new(), staged: vec![], whole: vec![] };
        for FileStatus { path, old_path, staged, conflicted, .. } in
            files.iter().filter(|f| wanted.contains(f.path.as_str()))
        {
            if *conflicted {
                return Err(GitError::InvalidInput(format!("{path} has a conflict. Resolve it first")));
            }
            let into = if staged.is_some() { &mut group.staged } else { &mut group.whole };
            into.push(path.clone());
            group.paths.insert(path.clone());
            // The other half of a rename. The source of a copy is still there, and has its own changes.
            if let Some(old) = old_path {
                if staged.is_some() && !index.contains_key(old) {
                    group.staged.push(old.clone());
                    group.paths.insert(old.clone());
                } else if staged.is_none() && !listed.contains(old.as_str()) {
                    group.whole.push(old.clone());
                    group.paths.insert(old.clone());
                }
            }
        }
        if group.paths.is_empty() {
            return Err(GitError::InvalidInput("nothing in this changelist has changes".into()));
        }
        Ok(group)
    }

    /// Runs `f` with an index that is the last commit and the changes of the group.
    fn with_group_index<T>(&self, group: &Group, f: impl FnOnce(&[(&str, OsString)]) -> Result<T>) -> Result<T> {
        let index = self.index_entries()?;
        let id_len = self.head()?.oid.map_or(40, |oid| oid.len());
        self.with_own_index(true, |env| {
            if self.has_head_commit() {
                self.git_write_env(["read-tree", "--reset", "HEAD"], env, None)?;
            } else {
                self.git_write_env(["read-tree", "--empty"], env, None)?;
            }
            let staged = group.staged.iter().map(|path| (path, index.get(path)));
            self.git_write_env(["update-index", "-z", "--index-info"], env, Some(&index_info(staged, id_len)))?;
            if !group.whole.is_empty() {
                let whole: Vec<&str> = group.whole.iter().map(String::as_str).collect();
                self.with_paths(&["add", "-A"], &whole, env)?;
            }
            // It fails if a file differs from the index, which is normal here.
            let _ = self.git_write_env(["update-index", "-q", "--refresh"], env, None);
            f(env)
        })
    }

    /// Brings the real index up to the new commit, for the files that the commit changed and nobody else did.
    fn follow_commit(&self, group: &Group, before: &Entries, old_head: Option<&str>, new_head: &str) -> Result<()> {
        let old = old_head.map(|head| self.tree_entries(head)).transpose()?.unwrap_or_default();
        let new = self.tree_entries(new_head)?;
        let changed: HashSet<&String> = old.keys().chain(new.keys()).filter(|p| old.get(*p) != new.get(*p)).collect();
        let mut tried = 0;
        loop {
            let now = self.index_entries()?;
            // A hook may have added files of its own to the commit.
            let expected = |path: &String| if group.paths.contains(path) { before.get(path) } else { old.get(path) };
            // An empty file that is only tracked already has its blob in the index, but git still takes it as not staged.
            let differs = |path: &String| now.get(path) != new.get(path) || group.whole.contains(path);
            let entries = changed
                .iter()
                .filter(|path| now.get(**path) == expected(path) && differs(path))
                .map(|path| (*path, new.get(*path)));
            let info = index_info(entries, new_head.len());
            if info.is_empty() {
                return Ok(());
            }
            match self.git_write_env(["update-index", "-z", "--index-info"], &[], Some(&info)) {
                Ok(_) => {
                    let _ = self.git_write(["update-index", "-q", "--refresh"]);
                    return Ok(());
                }
                Err(_) if tried < TRIES => {
                    tried += 1;
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => {
                    return Err(GitError::Command {
                        what: "commit".into(),
                        stderr: format!(
                            "The commit is made, but another program holds git's index, so its files still show as \
                             staged the old way. Unstage them to put that right. {e}"
                        ),
                    });
                }
            }
        }
    }

    fn index_entries(&self) -> Result<Entries> {
        let out = self.git_read(["ls-files", "--stage", "-z"])?.stdout;
        // "mode blob stage\tpath"
        Ok(entries(&out, |about| {
            let mut words = about.split(' ');
            Some(format!("{} {}", words.next()?, words.next()?))
        }))
    }

    fn tree_entries(&self, rev: &str) -> Result<Entries> {
        let out = self.git_read(["ls-tree", "-r", "-z", "--full-tree", rev])?.stdout;
        // "mode type blob\tpath"
        Ok(entries(&out, |about| {
            let mut words = about.split(' ');
            Some(format!("{} {}", words.next()?, words.nth(1)?))
        }))
    }
}

fn entries(out: &[u8], read: impl Fn(&str) -> Option<String>) -> Entries {
    String::from_utf8_lossy(out)
        .split('\0')
        .filter_map(|line| line.split_once('\t'))
        .filter_map(|(about, path)| Some((path.to_owned(), read(about)?)))
        .collect()
}

/// Input for `git update-index -z --index-info`. No entry takes the path out.
fn index_info<'a>(entries: impl Iterator<Item = (&'a String, Option<&'a String>)>, id_len: usize) -> Vec<u8> {
    let mut gone = Vec::new();
    let mut there = Vec::new();
    for (path, entry) in entries {
        match entry {
            Some(entry) => there.extend(format!("{entry}\t{path}\0").into_bytes()),
            None => gone.extend(format!("0 {}\t{path}\0", "0".repeat(id_len)).into_bytes()),
        }
    }
    // First out, then in: a file may have become a folder.
    gone.extend(there);
    gone
}
