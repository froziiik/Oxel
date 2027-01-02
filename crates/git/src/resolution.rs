//! A pull request merge belongs to one linked worktree, even after a restart.
use crate::{GitError, Repo, Result, WorktreeFrom, run::validate_name};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PullTarget {
    pub account: u64,
    pub repo: String,
    pub number: u64,
    pub base: String,
    pub head_repo: String,
    pub head: String,
}

impl PullTarget {
    pub fn branch(&self) -> String {
        if self.repo.eq_ignore_ascii_case(&self.head_repo) { self.head.clone() } else { format!("pr/{}", self.number) }
    }
}

#[derive(Debug)]
pub enum Prepared {
    Open(PathBuf),
    Busy(PathBuf),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Resolution {
    pub target: PullTarget,
    pub remote: String,
    base_oid: String,
    head_oid: String,
    pub automatic: bool,
    #[serde(skip)]
    pub ready: bool,
}

fn changed() -> GitError {
    GitError::Changed("The branch or its remote changed. Check the pull request again.".into())
}

/// Compared as paths, because git writes `C:/a` where Windows says `C:\a`.
fn is_folder(url: &str, folder: &str) -> bool {
    Path::new(folder).is_absolute() && Path::new(url) == Path::new(folder)
}

impl Repo {
    pub(crate) fn pull_remote(&self, slug: &str) -> Result<Option<String>> {
        Ok(self
            .remotes()?
            .into_iter()
            .find(|r| r.github.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(slug)) || is_folder(&r.url, slug))
            .map(|r| r.name))
    }

    pub(crate) fn fetch_side(&self, remote: &str, branch: &str) -> Result<String> {
        validate_name(remote, "remote")?;
        validate_name(branch, "branch")?;
        let tracking = format!("refs/remotes/{remote}/{branch}");
        self.git_read(["check-ref-format", &tracking])?;
        self.git_read(["check-ref-format", &format!("refs/heads/{branch}")])?;
        // A symbolic remote HEAD would write through to a different branch.
        if self.git_read_raw(["symbolic-ref", "-q", &tracking])?.status.success() {
            return Err(changed());
        }
        let spec = format!("+refs/heads/{branch}:{tracking}");
        self.git_write([
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-write-fetch-head",
            "--refmap=",
            remote,
            &spec,
        ])?;
        Ok(tracking)
    }

    pub(crate) fn contains_commit(&self, ancestor: &str, tip: &str) -> Result<bool> {
        Ok(self.git_read_raw(["merge-base", "--is-ancestor", ancestor, tip])?.status.success())
    }

    pub fn prepare_resolution(&self, target: PullTarget, beside: &Path) -> Result<Prepared> {
        let origin = self.pull_remote(&target.repo)?.ok_or_else(changed)?;
        let remote = match self.pull_remote(&target.head_repo)? {
            Some(name) => name,
            None => {
                let slug = &target.head_repo;
                let valid = |s: &str| {
                    !s.is_empty()
                        && !matches!(s, "." | "..")
                        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                };
                let (owner, name) = slug.split_once('/').filter(|(o, n)| valid(o) && valid(n)).ok_or_else(changed)?;
                let name = format!("oxel-{owner}-{name}");
                self.add_remote(&name, &format!("https://github.com/{slug}.git"))?;
                name
            }
        };
        let base = self.fetch_side(&origin, &target.base)?;
        let head = self.fetch_side(&remote, &target.head)?;
        let branch = target.branch();
        let base_oid = self.commit_named(&base)?;
        let head_oid = self.commit_named(&head)?;
        let ahead =
            || GitError::Changed(format!("{branch} has local commits outside the pull request. Nothing was merged."));
        let existing = self.worktrees()?.into_iter().find(|w| w.branch.as_ref() == Some(&branch));
        let path = if let Some(tree) = existing {
            if tree.main || tree.path.canonicalize()? == self.path().canonicalize()? {
                return Ok(Prepared::Busy(tree.path));
            }
            tree.path
        } else {
            if let Some(local) = self.local_branch_oid(&branch) {
                if !self.contains_commit(&local, &head_oid)? {
                    return Err(ahead());
                }
            } else {
                self.git_write(["branch", "--no-track", &branch, &head_oid])?;
            }
            self.add_worktree(beside, &WorktreeFrom::Branch(branch.clone()))?;
            beside.to_owned()
        };
        let there = Repo::open(&path)?;
        let status = there.status()?;
        if status.head.branch.as_ref() != Some(&branch) || there.operation()?.is_some() || !status.files.is_empty() {
            return Ok(Prepared::Busy(path));
        }
        let local = status.head.oid.ok_or_else(changed)?;
        if !there.contains_commit(&local, &head_oid)? {
            return Err(ahead());
        }
        if local != head_oid {
            there.can_check_out(&head_oid)?;
            there.git_write(["merge", "--ff-only", &head_oid])?;
        }
        if there.commit_named("HEAD")? != head_oid {
            return Err(changed());
        }
        // Explicit tracking also works for a clone fetched with a single branch.
        there.git_write(["config", "--local", &format!("branch.{branch}.remote"), &remote])?;
        there.git_write([
            "config",
            "--local",
            &format!("branch.{branch}.merge"),
            &format!("refs/heads/{}", target.head),
        ])?;
        let mut note = Resolution { target, remote, base_oid, head_oid, automatic: false, ready: false };
        there.save_resolution(&note)?;
        match there.merge(&base, false) {
            Ok(()) => {
                note.automatic = true;
                there.save_resolution(&note)?;
            }
            Err(_) if there.operation()? == Some(crate::Operation::Merge) && !there.conflicts()?.is_empty() => {}
            Err(e) => {
                let _ = fs::remove_file(there.resolution_path());
                return Err(e);
            }
        }
        Ok(Prepared::Open(path))
    }

    fn resolution_path(&self) -> PathBuf {
        self.git_dir().join("oxel-resolution.json")
    }

    fn save_resolution(&self, note: &Resolution) -> Result<()> {
        let bytes = serde_json::to_vec(note).map_err(std::io::Error::other)?;
        crate::run::atomic_write(&self.resolution_path(), &bytes)?;
        Ok(())
    }

    pub fn resolution(&self) -> Option<Resolution> {
        let mut note: Resolution = serde_json::from_slice(&fs::read(self.resolution_path()).ok()?).ok()?;
        let head = self.head().ok()?;
        if head.branch? != note.target.branch() {
            return None;
        }
        let tip = head.oid?;
        if self.operation().ok()?.is_none() {
            // An abort returns to the original tip. Never offer an unrelated commit.
            if !self.contains_commit(&note.base_oid, &tip).ok()? || !self.contains_commit(&note.head_oid, &tip).ok()? {
                return None;
            }
            note.ready = true;
        }
        Some(note)
    }

    pub fn fetch_resolution(&self, note: &Resolution) -> Result<()> {
        if self.pull_remote(&note.target.head_repo)?.as_ref() != Some(&note.remote) {
            return Err(changed());
        }
        self.fetch_side(&note.remote, &note.target.head).map(drop)
    }

    pub fn push_resolution(&self, note: &Resolution, tip: &str) -> Result<()> {
        if !note.ready
            || self.resolution().as_ref() != Some(note)
            || self.commit_named("HEAD")? != tip
            || self.pull_remote(&note.target.head_repo)?.as_ref() != Some(&note.remote)
        {
            return Err(changed());
        }
        let urls = self.git_read(["remote", "get-url", "--push", "--all", &note.remote])?.stdout_string();
        let url = urls.trim();
        if url.lines().count() != 1
            || !(crate::parse_github_url(url).is_some_and(|s| s.eq_ignore_ascii_case(&note.target.head_repo))
                || is_folder(url, &note.target.head_repo))
        {
            return Err(changed());
        }
        let spec = format!("{tip}:refs/heads/{}", note.target.head);
        self.git_write(["push", "--no-follow-tags", &note.remote, &spec])?;
        let _ = fs::remove_file(self.resolution_path());
        Ok(())
    }
}
