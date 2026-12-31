mod apply_patch;
mod ask;
mod bisect;
mod branches;
mod changelist;
mod check_out;
mod checks;
mod clones;
mod compare;
mod discard;
mod extent;
mod file_history;
mod find;
mod fixup;
mod graph;
mod guard;
mod here;
mod history;
mod hooks;
mod lfs;
mod maintain;
mod make_patch;
mod message;
mod names;
mod onto;
mod patch;
mod pick;
mod positions;
mod process_group;
mod protection;
mod publish;
mod pull;
mod rebase;
mod remote;
mod remotes;
mod rerere;
mod resolution;
mod rewrite;
mod run;
mod search;
mod shell;
mod signing;
pub mod stack;
mod stash;
mod status;
mod submodules;
mod tags;
mod tidy;
mod under_way;
mod undo;
mod wiki;
mod worktrees;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;

pub use apply_patch::{AppliedChanges, Becomes, LARGEST_PATCH, Patch, PatchCommit, PatchFile};
pub use bisect::{Bisect, BisectRun, Verdict};
pub use branches::{Branch, Tag};
pub use checks::{Check, Finding, Findings};
pub use clones::{Watcher, find_clones};
pub use compare::Compared;
pub use discard::Discarded;
pub use extent::{CloneOptions, Extent};
pub use find::{HistorySearch, InChanges, SearchEnd};
pub use fixup::FixupTarget;
pub use graph::{GraphRow, Line, graph, graph_following};
pub use here::{HOOKS, Hook, HookState, Hooks, Identity, Ignore, IgnoreFor, PullWay};
pub use history::{BlameLine, Commit, CommitOptions, LogOptions, TreeEntry, TreeEntryKind, Unpushed};
pub use hooks::{COMMIT_HOOKS, Committed, Stop};
pub use lfs::{LfsFile, LfsLock, LfsPattern, LfsPrunePreview, LfsStatus};
pub use maintain::{LostCommit, Space, Upkeep};
pub use message::{CommitAs, Counts, Person, Template, email_counts, issue_in_branch, with_trailers};
pub use patch::FileChange;
pub use pick::{
    HunkText, Pick, Piece, WordPair, changed_lines, hunk_text, split_hunk, whitespace_rows, with_words, word_pair,
};
pub use positions::{Position, move_words};
pub use protection::{BlockedSecret, RefusedPush, blocked_secrets, refused_push};
pub use publish::{BIG, FirstCommit, is_server_address, look_at_folder, looks_secret, without_passwords};
pub use rebase::{Amend, Conflict, RebaseAction, RebaseStep, ResetMode, Side};
pub use remote::{Progress, PushOptions, Remote, parse_github_url};
pub use remotes::{QuietFetch, RemovedRemote, other_protocol};
pub use rerere::Remembered;
pub use resolution::{Prepared, PullTarget, Resolution};
pub use rewrite::{Change, Rewriting, RewrittenCommit, valid_date};
pub use search::{FoundLine, FoundLines, Search, StopSearch};
pub use signing::{
    PublicKey, SettingChange, SignScope, SignState, SignWith, Signature, Signing, SigningPlan, new_ssh_key, ssh_keys,
    try_ssh_key,
};
pub use stash::Stash;
pub use status::{FileStatus, Head, Kind, Operation, Status};
pub use submodules::Submodule;
pub use tags::{NewTag, Note, RemoteTag};
pub use tidy::{Cleaned, OnlyHere, Trash, Untracked};
pub use undo::{Moved, Snapshot, UndoEntry};
pub use wiki::{Author, Login, Wiki, WikiCommit, WikiFile};
pub use worktrees::{RemovedWorktree, Unsaved, Worktree, WorktreeFrom, folder_size, same_folder};

#[derive(Debug, Error)]
pub enum GitError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("git executable not found in PATH")]
    NoGit,
    #[error("git-lfs executable not found in PATH")]
    NoGitLfs,
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("push rejected: {0}")]
    Rejected(String),
    /// The remote still has commits that were rewritten here, by an amend or a rebase.
    #[error("push rejected, the branch was rewritten: {0}")]
    Rewritten(String),
    #[error("authentication failed: {0}")]
    Auth(String),
    #[error("git hook failed: {0}")]
    HookFailed(String),
    #[error("{what} failed: {said}")]
    Program { what: String, said: String },
    #[error("signing failed: {why}")]
    Signing { why: String, said: String },
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// What was shown isn't there any more, so nothing was written.
    #[error("{0}")]
    Changed(String),
    #[error("cannot undo: {0}")]
    UndoBlocked(String),
    #[error("git {what} failed: {stderr}")]
    Command { what: String, stderr: String },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("git read error: {0}")]
    Gix(String),
}

pub type Result<T> = std::result::Result<T, GitError>;

#[derive(Debug)]
struct RepoInner {
    workdir: PathBuf,
    git_dir: PathBuf,
}

/// Handle to a local git repository. Cheap to clone and safe to share across threads.
#[derive(Debug, Clone)]
pub struct Repo {
    inner: Arc<RepoInner>,
}

impl Repo {
    /// Opens a git repository at `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let gix_repo = gix::open(path.as_ref()).map_err(|e| map_open_error(path.as_ref(), e.to_string()))?;
        Ok(Self::from_gix(gix_repo))
    }

    /// Discovers a git repository by searching upwards from `path`.
    pub fn discover(path: impl AsRef<Path>) -> Result<Self> {
        // gix walks past Git's configured discovery boundary.
        if std::env::var_os("GIT_CEILING_DIRECTORIES").is_some() {
            run::run_git(path.as_ref(), ["rev-parse", "--git-dir"], None, &[], true, true)?;
        }
        let gix_repo = gix::discover(path.as_ref()).map_err(|e| map_open_error(path.as_ref(), e.to_string()))?;
        Ok(Self::from_gix(gix_repo))
    }

    fn from_gix(gix_repo: gix::Repository) -> Self {
        let git_dir = gix_repo.git_dir().to_path_buf();
        let workdir = gix_repo.workdir().map(Path::to_path_buf).unwrap_or_else(|| git_dir.clone());
        Self { inner: Arc::new(RepoInner { workdir, git_dir }) }
    }

    /// Working tree root, or the git directory for bare repositories.
    pub fn path(&self) -> &Path {
        &self.inner.workdir
    }

    /// Path to the `.git` directory (or linked worktree gitdir).
    pub fn git_dir(&self) -> &Path {
        &self.inner.git_dir
    }

    pub(crate) fn open_gix(&self) -> Result<gix::Repository> {
        gix::open(&self.inner.git_dir).map_err(|e| GitError::Gix(e.to_string()))
    }
}

fn map_open_error(path: &Path, msg: String) -> GitError {
    if !path.exists() || msg.contains("not a git repository") || msg.contains("No git repository") {
        GitError::NotFound(format!("{}: {msg}", path.display()))
    } else {
        GitError::Gix(msg)
    }
}
