//! Local git client pages: clones list and per-repository workspace.

mod apply_patch;
mod away;
mod back;
mod background;
mod bisect;
mod changelists;
mod changes;
mod clean;
mod clones;
mod commit_form;
mod compare;
mod conflicts;
mod drag_branch;
mod edit;
mod extent;
mod file;
mod find;
mod fixup;
mod gone;
mod graph_look;
mod here;
mod history;
mod lfs;
mod maintain;
mod make_patch;
mod memory;
mod notes;
mod parts;
mod positions;
mod protection;
mod rebase;
mod refs;
mod remotes;
mod resolution;
mod rewrite;
mod signing;
mod stack;
mod stashes;
mod submodules;
mod tags;
pub mod util;
mod worktrees;

use std::{collections::HashSet, ops::Range, path::PathBuf, sync::Arc};

use git::{
    Branch, GitError, Operation, Progress, PullWay, PushOptions, RebaseAction, Remote, Repo, Snapshot, Stash, Status,
    Tag, UndoEntry, Watcher, Worktree,
};
use gpui_kit::{prelude::*, *};
use settings::PullMode;
use ui::{
    ActiveLook, Button, ButtonVariant, ButtonVariants, Disableable, Input, InputEvent, InputState, Octicon, Scrollbar,
    Spinner, Tooltip, WindowExt, color, octicon,
};

use crate::{
    Page, Route, SettingsChanged,
    bits::{counter, hstack, strong, vstack},
    hub,
    hub::CloneInfo,
    local::util::{ago_unix, describe_git_error, display_path, open_in_editor, short_ids},
};

pub use clones::ClonesPage;
pub(crate) use clones::repo_name_from_url;

gpui_kit::actions!(
    local,
    [
        Tab1,
        Tab2,
        Tab3,
        Tab4,
        Tab5,
        MoveNext,
        MovePrev,
        ToggleStage,
        OpenSelected,
        DiscardSelected,
        FocusMessage,
        CommitNow,
        RefreshRepo,
        RebaseUp,
        RebaseDown,
        RebasePick,
        RebaseReword,
        RebaseSquash,
        RebaseFixup,
        RebaseDrop,
        PastePatch,
        EscapeLocal
    ]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(fixed_keys().into_iter().map(|k| k.binding));
}

pub(crate) fn fixed_keys() -> Vec<crate::keys::Key> {
    use crate::keys::key;
    let nav = Some("Local && !Input");
    let page = Some("Local");
    let s = "Local repository";
    vec![
        key("1", Tab1, nav, "Changes tab", s),
        key("2", Tab2, nav, "History tab", s),
        key("3", Tab3, nav, "Branches tab", s),
        key("4", Tab4, nav, "Stashes tab", s),
        key("5", Tab5, nav, ui::mac!("This Mac tab"), s),
        key("j", MoveNext, nav, "Next", s),
        key("down", MoveNext, nav, "Next", s),
        key("k", MovePrev, nav, "Previous", s),
        key("up", MovePrev, nav, "Previous", s),
        key("space", ToggleStage, nav, "Stage or unstage", s),
        key("enter", OpenSelected, nav, "Open", s),
        key("backspace", DiscardSelected, nav, "Discard", s),
        key("c", FocusMessage, nav, "Commit message", s),
        key("alt-up", RebaseUp, nav, "Move rebase step up", s),
        key("alt-down", RebaseDown, nav, "Move rebase step down", s),
        key("p", RebasePick, nav, "Rebase: pick", s),
        key("r", RebaseReword, nav, "Rebase: reword", s),
        key("s", RebaseSquash, nav, "Rebase: squash", s),
        key("f", RebaseFixup, nav, "Rebase: fixup", s),
        key("d", RebaseDrop, nav, "Rebase: drop", s),
        key("cmd-v", PastePatch, nav, "Paste patch", s),
        key("cmd-enter", CommitNow, page, "Commit", s),
        key("cmd-r", RefreshRepo, page, "Refresh", s),
        key("escape", EscapeLocal, page, "Cancel", s),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LocalTab {
    Changes,
    History,
    Branches,
    Stashes,
    Here,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BusyOp {
    Fetch,
    Pull,
    Push,
    Commit,
    Message,
    Stage,
    Discard,
    Branch,
    Operation,
    Undo,
    History,
    Rebase,
    Bisect,
    Stash,
    Tag,
    Worktree,
    Remote,
    Resolve,
    Here,
    Clean,
    Edit,
    Upkeep,
    Submodule,
    Lfs,
    Patch,
}

pub(crate) struct ErrorBar {
    pub summary: String,
    pub details: Option<String>,
    pub show_details: bool,
    pub push_rejected: bool,
    /// Pushing was refused only because commits were rewritten here.
    pub rewritten: bool,
    /// Secrets because of which GitHub stopped a push.
    pub secrets: Vec<git::BlockedSecret>,
    /// The rules of a branch because of which GitHub stopped a push.
    pub refused: Option<git::RefusedPush>,
}

#[derive(PartialEq)]
struct RepoSnapshot {
    stack_ready: bool,
    resolution: Option<git::Resolution>,
    status: Status,
    info: commit_form::Info,
    operation: Option<Operation>,
    bisect: Option<git::Bisect>,
    remotes: Vec<Remote>,
    branches: Vec<Branch>,
    merged_branches: HashSet<String>,
    tags: Vec<Tag>,
    stashes: Vec<Stash>,
    assumed: Vec<String>,
    worktrees: Vec<Worktree>,
    submodules: Vec<git::Submodule>,
    uses_lfs: bool,
    snapshots: Vec<Snapshot>,
    last_undo: Option<UndoEntry>,
}

pub struct LocalPage {
    stack_ready: bool,
    resolution: Option<git::Resolution>,
    pub(crate) path: PathBuf,
    pub(crate) repo: Option<Arc<Repo>>,
    pub(crate) tab: LocalTab,
    here: here::Here,
    tidying: maintain::Tidying,
    pub(crate) status: Option<Status>,
    pub(crate) operation: Option<Operation>,
    pub(crate) remotes: Vec<Remote>,
    pub(crate) branches: Vec<Branch>,
    pub(crate) merged_branches: HashSet<String>,
    pub(crate) tags: Vec<Tag>,
    pub(crate) stashes: Vec<Stash>,
    /// Files in which git doesn't look for changes.
    pub(crate) assumed: Vec<String>,
    pub(crate) snapshots: Vec<Snapshot>,
    pub(crate) worktrees: Vec<Worktree>,
    positions: positions::Positions,
    submodules: submodules::Submodules,
    lfs: lfs::LfsState,
    pub(crate) tree_facts: Vec<worktrees::TreeFacts>,
    reading_trees: Option<Task<()>>,
    pub(crate) gone: gone::LastGone,
    pub(crate) busy: Option<BusyOp>,
    /// Remotes that fetching in the background leaves alone, because they want a password.
    pub(crate) needs_password: Vec<String>,
    pub(crate) progress: Option<Progress>,
    pub(crate) error: Option<ErrorBar>,
    pub(crate) undo_banner: Option<UndoEntry>,
    pub(crate) last_seen_undo: Option<UndoEntry>,
    form: commit_form::Form,
    changelists: changelists::Changelists,
    /// The changelist that the form commits. `None` is what is staged.
    target: Option<String>,
    /// The banner after a commit offers it.
    next_list: Option<String>,
    /// Opens when the running push has worked.
    after_push: Option<Route>,
    pub(crate) changes: changes::ChangesState,
    pub(crate) history: history::HistoryState,
    pub(crate) rebase: Option<rebase::RebaseEditor>,
    bisect: bisect::BisectState,
    pub(crate) refs: refs::RefsState,
    pub(crate) conflicts: conflicts::ConflictState,
    branch_picker_open: bool,
    branch_filter: Entity<InputState>,
    branch_scroll: UniformListScrollHandle,
    refreshing: bool,
    refresh_again: bool,
    /// Something changed on disk. Read again when the page is drawn next, so hidden tabs cost nothing.
    stale: bool,
    _watcher: Option<Watcher>,
    pub(crate) focus: FocusHandle,
}

impl LocalPage {
    pub fn new(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let branch_filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter or create branch…"));
        cx.subscribe_in(&branch_filter, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => this.activate_branch_picker_input(window, cx),
            _ => {}
        })
        .detach();
        cx.subscribe(&hub(cx).clone(), |this, _, _: &SettingsChanged, cx| {
            if this.changes.selected.is_some() {
                this.reload_selected_diff(cx);
            }
            if let Some(ix) = this.history.selected {
                this.history.detail_oid = None;
                this.load_commit_detail(ix, cx);
            }
            cx.notify();
        })
        .detach();

        cx.subscribe(&hub(cx).clone(), |this, _, open: &crate::hub::Open, cx| {
            if matches!(&open.place.route, Route::Local { path } if path == &this.path) {
                this.refresh(cx);
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&hub(cx).clone(), |this, _, change: &store::Change, cx| {
            if let store::Change::Page(_, key) = change
                && this
                    .remotes
                    .iter()
                    .filter_map(|r| r.github.as_ref())
                    .any(|slug| sync::code::repository(slug).key() == *key)
            {
                this.read_stack_permissions(cx);
                cx.notify()
            }
        })
        .detach();
        let changes = changes::ChangesState::new();
        let history = history::HistoryState::new(window, cx);
        let bisect = bisect::BisectState::new(window, cx);
        let refs = refs::RefsState::new(window, cx);
        let lfs = lfs::LfsState::new(window, cx);
        let mut this = Self {
            stack_ready: false,
            resolution: None,
            path: path.clone(),
            repo: None,
            tab: LocalTab::Changes,
            here: Default::default(),
            tidying: Default::default(),
            status: None,
            operation: None,
            remotes: vec![],
            branches: vec![],
            merged_branches: HashSet::new(),
            tags: vec![],
            stashes: vec![],
            assumed: vec![],
            snapshots: vec![],
            worktrees: vec![],
            positions: Default::default(),
            submodules: Default::default(),
            lfs,
            tree_facts: vec![],
            reading_trees: None,
            gone: gone::LastGone::default(),
            busy: None,
            needs_password: vec![],
            progress: None,
            error: None,
            undo_banner: None,
            last_seen_undo: None,
            changes,
            form: commit_form::Form::new(&path, window, cx),
            changelists: changelists::load(&path, cx),
            target: None,
            next_list: None,
            after_push: None,
            history,
            rebase: None,
            bisect,
            refs,
            conflicts: conflicts::ConflictState::new(),
            branch_picker_open: false,
            branch_filter,
            branch_scroll: UniformListScrollHandle::new(),
            refreshing: false,
            refresh_again: false,
            stale: false,
            _watcher: None,
            focus: cx.focus_handle(),
        };
        this.open_repo(cx);
        this.fetch_by_itself(cx);
        this
    }

    fn open_repo(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let (tx, rx) = async_channel::bounded::<()>(2);
        let work = cx.background_spawn(async move {
            let repo = Repo::open(&path)?;
            let watcher = repo.watch(Box::new(move || {
                let _ = tx.try_send(());
            }));
            Ok::<_, GitError>((Arc::new(repo), watcher.ok()))
        });
        cx.spawn(async move |this, cx| {
            let res = work.await;
            let _ = this.update(cx, |this, cx| match res {
                Ok((repo, watcher)) => {
                    this.repo = Some(repo);
                    this._watcher = watcher;
                    this.refresh(cx);
                    cx.spawn(async move |this, cx| {
                        while rx.recv().await.is_ok() {
                            if this
                                .update(cx, |this, cx| {
                                    this.stale = true;
                                    cx.notify();
                                })
                                .is_err()
                            {
                                return;
                            }
                        }
                    })
                    .detach();
                }
                Err(err) => {
                    this.set_git_error(err, cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else { return };
        if self.refreshing {
            self.refresh_again = true;
            return;
        }
        self.refreshing = true;
        let known_bisect = self.bisect.now.clone();
        let work = cx.background_spawn(async move {
            let status = repo.status()?;
            let operation = repo.operation()?;
            let bisect = repo.bisect(known_bisect.as_ref()).ok().flatten();
            let remotes = repo.remotes().unwrap_or_default();
            let mut branches = repo.branches().unwrap_or_default();
            // Recent first, local before remote.
            branches.sort_by(|a, b| a.remote.is_some().cmp(&b.remote.is_some()).then_with(|| b.time.cmp(&a.time)));
            let merged_branches = repo.merged_branches().unwrap_or_default();
            let mut tags = repo.tags().unwrap_or_default();
            tags.sort_by(|a, b| b.time.cmp(&a.time).then_with(|| a.name.cmp(&b.name)));
            let stashes = repo.stashes().unwrap_or_default();
            let assumed = repo.assumed_unchanged().unwrap_or_default();
            let worktrees = repo.worktrees().unwrap_or_default();
            let submodules = repo.submodules().unwrap_or_default();
            let uses_lfs = repo.uses_lfs_hint();
            let snapshots = repo.snapshots().unwrap_or_default();
            let last_undo = repo.undo_log().ok().and_then(|v| v.into_iter().last());
            Ok::<_, GitError>(RepoSnapshot {
                stack_ready: repo.pending_stack().is_some(),
                resolution: repo.resolution(),
                status,
                info: commit_form::Info::read(&repo),
                operation,
                bisect,
                remotes,
                branches,
                merged_branches,
                tags,
                stashes,
                assumed,
                worktrees,
                submodules,
                uses_lfs,
                snapshots,
                last_undo,
            })
        });
        cx.spawn(async move |this, cx| {
            let res = work.await;
            let _ = this.update(cx, |this, cx| {
                this.refreshing = false;
                match res {
                    Ok(snap) => {
                        let head = |s: &Status| (s.head.branch.clone(), s.head.oid.clone());
                        let moved = this.status.as_ref().map(head) != Some(head(&snap.status))
                            || this.branches != snap.branches
                            || this.tags != snap.tags;
                        let stashes_moved = this.stashes != snap.stashes;
                        let branch = |s: &Status| s.head.branch.clone();
                        if this.status.as_ref().is_some_and(|old| branch(old) != branch(&snap.status)) {
                            this.submodules.left_behind = true;
                        }
                        if this.resolution.is_none() && snap.resolution.is_some() {
                            this.tab = LocalTab::Changes;
                            this.changes.selected = None;
                        }
                        this.stack_ready = snap.stack_ready;
                        this.resolution = snap.resolution;
                        this.status = Some(snap.status);
                        this.form.pending = Some(snap.info);
                        this.operation = snap.operation;
                        this.bisect.sync(snap.bisect);
                        if !this.lists_enabled() {
                            this.target = None;
                        }
                        this.remotes = snap.remotes;
                        this.ask_stack_permissions(cx);
                        this.branches = snap.branches;
                        this.merged_branches = snap.merged_branches;
                        this.tags = snap.tags;
                        this.stashes = snap.stashes;
                        this.assumed = snap.assumed;
                        this.worktrees = snap.worktrees;
                        this.submodules.list = snap.submodules;
                        let newly_lfs = !this.lfs.hint && snap.uses_lfs;
                        this.lfs.hint = snap.uses_lfs;
                        if this.tab == LocalTab::Branches {
                            this.read_refs_tab(cx);
                        } else if newly_lfs {
                            this.read_lfs(cx);
                        }
                        this.snapshots = snap.snapshots;
                        this.last_seen_undo = snap.last_undo;
                        if let Some(banner) = &this.undo_banner
                            && this.last_seen_undo.as_ref() != Some(banner)
                        {
                            this.undo_banner = None;
                        }
                        this.sync_changes_selection(cx);
                        this.sync_conflict(cx);
                        if this
                            .history
                            .compare
                            .as_ref()
                            .is_some_and(|c| moved || stashes_moved || c.uses_working_copy())
                        {
                            this.reload_compare(cx);
                        } else if this.history.loaded_once && moved {
                            this.reload_history(cx);
                        }
                        this.tell_hub(cx);
                    }
                    Err(err) => this.set_git_error(err, cx),
                }
                if std::mem::take(&mut this.refresh_again) {
                    this.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Keeps the list of clones right without reading them all again.
    fn tell_hub(&self, cx: &mut Context<Self>) {
        let Some(status) = &self.status else { return };
        let info = CloneInfo {
            path: self.path.clone(),
            name: self.title(cx).to_string(),
            github: self.github_repo(),
            branch: status.head.branch.clone(),
            ahead: status.head.ahead,
            behind: status.head.behind,
            changes: status.files.len(),
        };
        hub(cx).clone().update(cx, |hub, cx| hub.put_clone(info, cx));
    }

    pub(crate) fn set_git_error(&mut self, err: GitError, cx: &mut Context<Self>) {
        let rewritten = matches!(err, GitError::Rewritten(_));
        let push_rejected = rewritten || matches!(err, GitError::Rejected(_));
        let (mut summary, details) = describe_git_error(&err);
        let secrets = details.as_deref().map(git::blocked_secrets).unwrap_or_default();
        if !secrets.is_empty() {
            summary = protection::summary(secrets.len());
        }
        let refused = details.as_deref().and_then(git::refused_push);
        if let Some(refused) = refused.as_ref().filter(|_| secrets.is_empty()) {
            summary = protection::refused_summary(refused);
        }
        let show_details = false;
        self.error = Some(ErrorBar { summary, details, show_details, push_rejected, rewritten, secrets, refused });
        cx.notify();
    }

    pub(crate) fn set_plain_error(&mut self, summary: String, cx: &mut Context<Self>) {
        self.error = Some(ErrorBar {
            summary,
            details: None,
            show_details: false,
            push_rejected: false,
            rewritten: false,
            secrets: vec![],
            refused: None,
        });
        cx.notify();
    }

    /// Runs one mutating git operation on the background executor, ensuring single-flight per repo.
    pub(crate) fn run_mutation<F>(&mut self, op: BusyOp, may_move_branch: bool, f: F, cx: &mut Context<Self>)
    where
        F: FnOnce(&Repo) -> git::Result<()> + Send + 'static,
    {
        self.run_mutation_then(op, may_move_branch, f, |_, _, _| false, cx);
    }

    pub(crate) fn run_mutation_then<F, T>(
        &mut self,
        op: BusyOp,
        may_move_branch: bool,
        f: F,
        then: T,
        cx: &mut Context<Self>,
    ) where
        F: FnOnce(&Repo) -> git::Result<()> + Send + 'static,
        T: FnOnce(&mut Self, Result<(), &GitError>, &mut Context<Self>) -> bool + 'static,
    {
        if self.busy.is_some() {
            return;
        }
        let Some(repo) = self.repo.clone() else { return };
        let prev_undo = self.last_seen_undo.clone();
        self.forget_applied(&op);
        self.busy = Some(op);
        self.error = None;
        cx.notify();

        let work = cx.background_spawn(async move {
            let res = f(&repo);
            let new_undo = repo.undo_log().ok().and_then(|v| v.into_iter().last());
            (res, new_undo)
        });
        cx.spawn(async move |this, cx| {
            let (res, new_undo) = work.await;
            let _ = this.update(cx, |this, cx| {
                if res.is_ok() && matches!(this.busy, Some(BusyOp::Here | BusyOp::Upkeep | BusyOp::Lfs)) {
                    this.here.reload();
                }
                let was_lfs = this.busy == Some(BusyOp::Lfs);
                if this.busy == Some(BusyOp::Tag) {
                    this.finish_tag_op(res.is_ok());
                }
                this.busy = None;
                this.progress = None;
                if was_lfs && this.lfs.status.is_some() {
                    this.read_lfs(cx);
                }
                match res {
                    Ok(()) => {
                        if may_move_branch && new_undo.is_some() && new_undo != prev_undo {
                            this.undo_banner = new_undo.clone();
                        }
                        this.last_seen_undo = new_undo;
                        this.refresh(cx);
                        then(this, Ok(()), cx);
                    }
                    Err(err) => {
                        let handled = then(this, Err(&err), cx);
                        if !handled {
                            this.set_git_error(err, cx);
                        }
                        this.refresh(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs a mutating git operation that emits progress updates (fetch, pull, push).
    pub(crate) fn run_progress_mutation<F>(&mut self, op: BusyOp, may_move_branch: bool, f: F, cx: &mut Context<Self>)
    where
        F: FnOnce(&Repo, &mut dyn FnMut(Progress)) -> git::Result<()> + Send + 'static,
    {
        if self.busy.is_some() {
            return;
        }
        let Some(repo) = self.repo.clone() else { return };
        let prev_undo = self.last_seen_undo.clone();
        self.forget_applied(&op);
        self.busy = Some(op.clone());
        self.progress = None;
        self.error = None;
        cx.notify();

        let (tx, rx) = async_channel::bounded::<Progress>(32);
        let work = cx.background_spawn(async move {
            let res = f(&repo, &mut |p| {
                let _ = tx.try_send(p);
            });
            let new_undo = repo.undo_log().ok().and_then(|v| v.into_iter().last());
            (res, new_undo)
        });

        cx.spawn(async move |this, cx| {
            while let Ok(p) = rx.recv().await {
                if this
                    .update(cx, |this, cx| {
                        this.progress = Some(p);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let (res, new_undo) = work.await;
            let _ = this.update(cx, |this, cx| {
                if res.is_ok() && matches!(this.busy, Some(BusyOp::Here | BusyOp::Lfs)) {
                    this.here.reload();
                }
                let was_lfs = this.busy == Some(BusyOp::Lfs);
                this.busy = None;
                this.progress = None;
                if was_lfs && this.lfs.status.is_some() {
                    this.read_lfs(cx);
                }
                let next = this.after_push.take();
                match res {
                    Ok(()) => {
                        if let Some(route) = next {
                            hub(cx).clone().update(cx, |h, cx| {
                                let account = h.main_account().map_or(0, |a| a.id);
                                h.open(account, route, false, cx)
                            });
                        }
                        this.reached_server(&op, cx);
                        if may_move_branch && new_undo.is_some() && new_undo != prev_undo {
                            this.undo_banner = new_undo.clone();
                        }
                        this.last_seen_undo = new_undo;
                        this.refresh(cx);
                    }
                    Err(err) => {
                        this.set_git_error(err, cx);
                        this.refresh(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn github_repo(&self) -> Option<String> {
        self.remotes
            .iter()
            .find(|r| r.name == "origin")
            .and_then(|r| r.github.clone())
            .or_else(|| self.remotes.iter().find_map(|r| r.github.clone()))
    }

    pub(crate) fn default_remote(&self) -> String {
        if self.remotes.iter().any(|r| r.name == "origin") {
            "origin".into()
        } else {
            self.remotes.first().map(|r| r.name.clone()).unwrap_or_else(|| "origin".into())
        }
    }

    fn do_fetch(&mut self, cx: &mut Context<Self>) {
        if let Some(note) = self.resolution.clone() {
            return self.run_mutation(BusyOp::Fetch, false, move |r| r.fetch_resolution(&note), cx);
        }
        let remote = self.default_remote();
        self.run_progress_mutation(BusyOp::Fetch, false, move |repo, p| repo.fetch(&remote, p), cx);
    }

    fn do_pull(&mut self, cx: &mut Context<Self>) {
        let mode = hub(cx).read(cx).settings.git.pull;
        self.run_progress_mutation(
            BusyOp::Pull,
            true,
            // What is set for this clone goes before what is set for all.
            move |repo, p| match (repo.pull_way()?, mode) {
                (Some(PullWay::Rebase), _) | (None, PullMode::Rebase) => repo.pull(true, p),
                (Some(PullWay::FastForward), _) | (None, PullMode::Ff) => repo.pull_ff_only(p),
                (Some(PullWay::Merge), _) | (None, PullMode::Merge) => repo.pull(false, p),
            },
            cx,
        );
    }

    pub(crate) fn do_push(&mut self, force_with_lease: bool, cx: &mut Context<Self>) {
        if let Some(note) = self.resolution.clone() {
            return self.push_resolution(note, cx);
        }
        let Some(head) = self.status.as_ref().map(|s| s.head.clone()) else { return };
        let Some(branch) = head.branch else {
            self.set_plain_error("Cannot push while HEAD is detached. Switch to a branch first.".into(), cx);
            return;
        };
        if branch.starts_with("oxel-stack/") {
            self.set_plain_error("Use Push rebased stack after resolving the rebase.".into(), cx);
            return;
        }
        let set_upstream = head.upstream.is_none();
        let remote = head
            .upstream
            .as_deref()
            .and_then(|u| u.split_once('/').map(|(r, _)| r.to_owned()))
            .unwrap_or_else(|| self.default_remote());
        let opts = PushOptions { remote, branch, set_upstream, force_with_lease };
        self.run_progress_mutation(BusyOp::Push, false, move |repo, p| repo.push(&opts, p), cx);
    }

    /// Where a pull request for `branch` is opened, unless it's the one that they go to.
    fn new_pull(&self, branch: &str) -> Option<Route> {
        let head = &self.status.as_ref()?.head;
        let default = self.form.info.default_branch.as_deref();
        if head.branch.as_deref() != Some(branch)
            || default.map_or(matches!(branch, "main" | "master"), |default| default == branch)
        {
            return None;
        }
        let pushed_to = head.upstream.as_deref().and_then(|u| u.split_once('/')).map(|(remote, _)| remote.to_owned());
        let pushed_to = pushed_to.unwrap_or_else(|| self.default_remote());
        let theirs = self.remotes.iter().find(|r| r.name == pushed_to)?.github.clone()?;
        let repo = self.github_repo()?;
        // From a fork the branch needs its owner.
        let range = match theirs.split_once('/') {
            Some((owner, _)) if theirs != repo => format!("{owner}:{branch}"),
            _ => branch.to_owned(),
        };
        Some(Route::NewPull { repo, range })
    }

    fn push_and_open(&mut self, route: Route, cx: &mut Context<Self>) {
        if self.busy.is_none() {
            self.after_push = Some(route);
            self.do_push(false, cx);
        }
    }

    fn confirm_force_push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let branch = self.status.as_ref().and_then(|s| s.head.branch.clone()).unwrap_or_else(|| "this branch".into());
        let view = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            dialog
                .title(format!("Force push {branch}?"))
                .description(
                    "This overwrites the remote branch history using --force-with-lease. Commits on the remote that \
                     are not in your local branch will be lost from the remote.",
                )
                .show_cancel(true)
                .ok_text("Force push")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| this.do_push(true, cx));
                    true
                })
        });
    }

    fn do_undo(&mut self, cx: &mut Context<Self>) {
        self.undo_banner = None;
        self.run_mutation(BusyOp::Undo, false, |repo| repo.undo_last().map(|_| ()), cx);
    }

    fn filtered_branches(&self, cx: &App) -> Vec<&Branch> {
        let q = self.branch_filter.read(cx).value().trim().to_lowercase();
        self.branches
            .iter()
            .filter(|b| {
                if q.is_empty() {
                    return true;
                }
                let full = match &b.remote {
                    Some(r) => format!("{r}/{}", b.name),
                    None => b.name.clone(),
                };
                full.to_lowercase().contains(&q) || b.subject.to_lowercase().contains(&q)
            })
            .collect()
    }

    fn activate_branch_picker_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.branch_filter.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        let exact = self.branches.iter().find(|b| b.remote.is_none() && b.name == text);
        // Enter takes the first match. A new branch is only made when nothing matches.
        let branch = exact.or_else(|| self.filtered_branches(cx).first().copied()).cloned();
        self.branch_picker_open = false;
        self.focus.clone().focus(window, cx);
        match branch {
            Some(branch) => self.switch_to(branch, cx),
            None => self.run_mutation(BusyOp::Branch, false, move |repo| repo.create_branch(&text, None, true), cx),
        }
    }

    pub(crate) fn switch_to(&mut self, branch: Branch, cx: &mut Context<Self>) {
        self.run_mutation(
            BusyOp::Branch,
            true,
            move |repo| match &branch.remote {
                Some(remote) => repo.switch_to_remote(remote, &branch.name),
                None => repo.switch(&branch.name),
            },
            cx,
        );
    }

    fn confirm_abort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            dialog
                .title("Abort and go back?")
                .description(
                    "The branch goes back to where it was. Conflicts you already resolved are undone. A snapshot of \
                     the files is kept under Stashes.",
                )
                .show_cancel(true)
                .ok_text("Abort")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.run_mutation(BusyOp::Operation, false, |repo| repo.abort_operation(), cx);
                    });
                    true
                })
        });
    }

    fn set_tab(&mut self, tab: LocalTab, window: &mut Window, cx: &mut Context<Self>) {
        if tab == LocalTab::Here {
            self.here.reload();
        }
        self.tab = tab;
        if tab == LocalTab::Branches {
            self.read_refs_tab(cx);
        }
        self.branch_picker_open = false;
        self.focus.clone().focus(window, cx);
        cx.notify();
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let name = self
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| self.path.display().to_string());
        let full_path = display_path(&self.path);
        let head = self.status.as_ref().map(|s| &s.head);
        let branch_label = head
            .and_then(|h| h.branch.clone())
            .or_else(|| head.and_then(|h| h.oid.as_deref()).map(|o| format!("detached {}", &o[..o.len().min(7)])))
            .unwrap_or_else(|| "HEAD".into());
        let ahead = head.map_or(0, |h| h.ahead);
        let behind = head.map_or(0, |h| h.behind);
        let has_upstream = head.is_some_and(|h| h.upstream.is_some());
        let any_busy = self.busy.is_some();
        let github = self.github_repo();
        let editor_path = self.path.clone();
        let finder_path = self.path.clone();
        let to_publish = self.path.clone();
        // Known once the folder was read.
        let nowhere = self.status.is_some() && self.remotes.is_empty();

        let push_label = if self.stack_ready {
            "Push rebased stack".to_string()
        } else if let Some(note) = self.resolution.as_ref().filter(|note| note.ready) {
            format!("Push to #{}", note.target.number)
        } else if !has_upstream {
            "Publish".to_string()
        } else if ahead > 0 {
            format!("Push ↑{ahead}")
        } else {
            "Push".to_string()
        };
        let pull_label = if behind > 0 { format!("Pull ↓{behind}") } else { "Pull".to_string() };

        hstack(8.)
            .px(px(16.))
            .py(px(10.))
            .bg(color(p.bg_muted))
            .border_b_1()
            .border_color(color(p.border_default))
            .child(
                hstack(6.)
                    .id("local-folder-name")
                    .tooltip(move |window, cx| Tooltip::new(full_path.clone()).build(window, cx))
                    .child(octicon(Octicon::Repo, p.fg_muted))
                    .child(strong(name)),
            )
            .child(ui::guard_menu_trigger(
                Button::new("local-branch-picker")
                    .small()
                    .icon(Octicon::GitBranch)
                    .label(branch_label)
                    .disabled(any_busy)
                    .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                        if ui::take_closed_trigger(e, window, cx) {
                            return;
                        }
                        this.branch_picker_open = !this.branch_picker_open;
                        if this.branch_picker_open {
                            this.branch_filter.update(cx, |i, cx| {
                                i.set_value("", window, cx);
                                i.focus(window, cx);
                            });
                        }
                        cx.notify();
                    })),
                self.branch_picker_open,
            ))
            .when(ahead > 0 || behind > 0, |d| {
                d.child(
                    div()
                        .font_family(cx.look().code_font.clone())
                        .text_size(px(12.))
                        .text_color(color(p.fg_muted))
                        .child(match (ahead, behind) {
                            (a, 0) => format!("↑{a}"),
                            (0, b) => format!("↓{b}"),
                            (a, b) => format!("↑{a} ↓{b}"),
                        }),
                )
            })
            .children(self.progress.as_ref().map(|pr| {
                let text = match pr.percent {
                    Some(pct) => format!("{} {pct}%", pr.phase),
                    None => pr.phase.clone(),
                };
                hstack(4.).text_size(px(12.)).text_color(color(p.fg_muted)).child(Spinner::new()).child(text)
            }))
            .child(div().flex_1())
            .when(nowhere, |d| {
                d.child(
                    Button::new("local-publish").small().primary().icon(Octicon::RepoPush).label("Publish…").on_click(
                        move |_, _, cx| {
                            let route = Route::Publish { path: to_publish.clone(), repo: None };
                            hub(cx).clone().update(cx, |hub, cx| {
                                let account = hub.main_account().map_or(0, |a| a.id);
                                hub.open(account, route, false, cx);
                            });
                        },
                    ),
                )
            })
            .when(!nowhere, |d| {
                d.child(
                    Button::new("local-fetch")
                        .small()
                        .icon(Octicon::Sync)
                        .label("Fetch")
                        .loading(self.busy == Some(BusyOp::Fetch))
                        .disabled(any_busy)
                        .on_click(cx.listener(|this, _, _, cx| this.do_fetch(cx))),
                )
                .child(
                    Button::new("local-pull")
                        .small()
                        .icon(Octicon::ArrowDown)
                        .label(pull_label)
                        .loading(self.busy == Some(BusyOp::Pull))
                        .disabled(any_busy)
                        .on_click(cx.listener(|this, _, _, cx| this.do_pull(cx))),
                )
                .child(
                    Button::new("local-push")
                        .small()
                        .icon(Octicon::ArrowUp)
                        .label(push_label)
                        .loading(self.busy == Some(BusyOp::Push))
                        .disabled(any_busy || self.resolution.as_ref().is_some_and(|n| !n.ready))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.stack_ready {
                                this.run_mutation(BusyOp::Push, false, git::Repo::push_stack, cx)
                            } else {
                                this.do_push(false, cx)
                            }
                        })),
                )
            })
            .children(github.map(|repo| {
                Button::new("local-open-github")
                    .small()
                    .ghost()
                    .icon(Octicon::Repo)
                    .tooltip(format!("Open {repo} on GitHub"))
                    .label("GitHub")
                    .on_click(move |e, _, cx| {
                        let route = Route::Repo(repo.clone());
                        hub(cx).clone().update(cx, |h, cx| {
                            let account = h.main_account().map_or(0, |a| a.id);
                            h.open(account, route, e.modifiers().secondary(cx), cx);
                        });
                    })
            }))
            .child(
                Button::new("local-open-editor")
                    .small()
                    .ghost()
                    .icon(Octicon::Code)
                    .tooltip("Open in editor")
                    .label("Editor")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let editor = hub(cx).read(cx).settings.git.editor.clone();
                        if let Err(msg) = open_in_editor(&editor, &editor_path, None) {
                            this.set_plain_error(msg, cx);
                        }
                    })),
            )
            .child(
                Button::new("local-show-finder")
                    .small()
                    .ghost()
                    .icon(Octicon::FileDirectory)
                    .tooltip(ui::mac!("Show in Finder"))
                    .label(ui::mac!("Finder"))
                    .on_click(cx.listener(move |_, _, _, cx| cx.reveal_path(&finder_path))),
            )
    }

    fn render_branch_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.branch_picker_open {
            return None;
        }
        let p = cx.palette();
        let typed = self.branch_filter.read(cx).value().trim().to_string();
        let items: Vec<Branch> = self.filtered_branches(cx).into_iter().cloned().collect();
        let exact_exists = !typed.is_empty() && self.branches.iter().any(|b| b.remote.is_none() && b.name == typed);
        let count = items.len();
        let list_h = (count as f32 * 36.).clamp(36., 260.);

        let list_el: AnyElement = if count == 0 {
            div()
                .p(px(16.))
                .text_center()
                .text_size(px(12.))
                .text_color(color(p.fg_muted))
                .child("No matching branches")
                .into_any_element()
        } else {
            let rows = uniform_list(
                "local-branch-picker-list",
                count,
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    let p = cx.palette();
                    let list = this.filtered_branches(cx);
                    range
                        .map(|i| {
                            let Some(b) = list.get(i) else {
                                return Empty.into_any_element();
                            };
                            let display = match &b.remote {
                                Some(r) => format!("{r}/{}", b.name),
                                None => b.name.clone(),
                            };
                            let target = Branch::clone(b);
                            let is_head = b.is_head;
                            let when = ago_unix(b.time);
                            hstack(8.)
                                .id(("bp-row", i))
                                .role(Role::ListItem)
                                .aria_label(format!("Switch to {display}"))
                                .aria_selected(is_head)
                                .w_full()
                                .h(px(36.))
                                .px(px(10.))
                                .cursor_pointer()
                                .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.branch_picker_open = false;
                                    this.focus.clone().focus(window, cx);
                                    this.switch_to(target.clone(), cx);
                                }))
                                .child(
                                    div()
                                        .w(px(14.))
                                        .flex_none()
                                        .when(is_head, |d| d.child(octicon(Octicon::Check, p.fg_accent).size(px(14.)))),
                                )
                                .child(div().flex_1().min_w_0().truncate().child(display))
                                .child(div().flex_none().text_size(px(12.)).text_color(color(p.fg_muted)).child(when))
                                .into_any_element()
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.branch_scroll)
            .size_full();
            div()
                .relative()
                .w_full()
                .h(px(list_h))
                .child(rows)
                .child(Scrollbar::vertical(&self.branch_scroll))
                .into_any_element()
        };

        let create_row = (!typed.is_empty() && !exact_exists).then(|| {
            let create_name = typed.clone();
            hstack(6.)
                .id("bp-create-branch")
                .role(Role::Button)
                .aria_label(format!("Create branch {create_name}"))
                .w_full()
                .px(px(16.))
                .py(px(8.))
                .border_t_1()
                .border_color(color(p.border_muted))
                .text_size(px(12.))
                .text_color(color(p.fg_link))
                .cursor_pointer()
                .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.branch_picker_open = false;
                    this.focus.clone().focus(window, cx);
                    let name = create_name.clone();
                    this.run_mutation(BusyOp::Branch, false, move |repo| repo.create_branch(&name, None, true), cx);
                }))
                .child(octicon(Octicon::Plus, p.fg_link).size(px(13.)))
                .child(format!("Create branch \"{typed}\""))
        });

        Some(
            deferred(
                div()
                    .absolute()
                    .top(px(46.))
                    .left(px(120.))
                    .w(px(320.))
                    .occlude()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color(p.overlay_border))
                    .bg(color(p.overlay_bg))
                    .shadow_lg()
                    .overflow_hidden()
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.branch_picker_open = false;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .p(px(8.))
                            .border_b_1()
                            .border_color(color(p.border_muted))
                            .child(Input::new(&self.branch_filter)),
                    )
                    .child(list_el)
                    .children(create_row),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    fn render_operation_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let op = self.operation.as_ref()?;
        if matches!(op, Operation::Bisect)
            && let Some(banner) = self.render_bisect_banner(cx)
        {
            return Some(banner);
        }
        let p = cx.palette();
        let (label, can_continue, can_skip) = match op {
            Operation::Merge => ("Merge in progress".to_string(), true, false),
            Operation::Rebase { done, total } => (format!("Rebase in progress ({done}/{total})"), true, true),
            Operation::Patches { done, total } => (format!("Applying patches ({done}/{total})"), true, true),
            Operation::CherryPick => ("Cherry-pick in progress".to_string(), true, true),
            Operation::Revert => ("Revert in progress".to_string(), true, true),
            Operation::Bisect => ("Bisect in progress".to_string(), false, false),
        };
        let busy = self.busy.is_some();
        let conflicts = self.status.as_ref().map_or(0, |s| s.files.iter().filter(|f| f.conflicted).count());
        let label = match conflicts {
            0 => label,
            1 => format!("{label}. One file has conflicts."),
            n => format!("{label}. {n} files have conflicts."),
        };
        Some(
            hstack(8.)
                .px(px(16.))
                .py(px(8.))
                .bg(color(p.bg_attention_muted))
                .border_b_1()
                .border_color(color(p.border_attention_muted))
                .child(octicon(Octicon::Alert, p.fg_attention))
                .child(div().flex_1().font_weight(FontWeight::MEDIUM).child(label))
                .when(can_continue, |d| {
                    d.child(
                        Button::new("op-continue")
                            .small()
                            .primary()
                            .label("Continue")
                            .loading(self.busy == Some(BusyOp::Operation))
                            .disabled(busy || conflicts > 0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.run_mutation(BusyOp::Operation, true, |repo| repo.continue_operation(), cx);
                            })),
                    )
                })
                .when(can_skip, |d| {
                    d.child(Button::new("op-skip").small().label("Skip").disabled(busy).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.run_mutation(BusyOp::Operation, false, |repo| repo.skip_operation(), cx);
                        },
                    )))
                })
                .child(
                    Button::new("op-abort")
                        .small()
                        .danger()
                        .label("Abort…")
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| this.confirm_abort(window, cx))),
                ),
        )
    }

    fn render_error_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let err = self.error.as_ref()?;
        let p = cx.palette();
        let show = err.show_details;
        let busy = self.busy.is_some();
        Some(
            vstack(6.)
                .px(px(16.))
                .py(px(8.))
                .bg(color(p.bg_danger_muted))
                .border_b_1()
                .border_color(color(p.border_danger_muted))
                .child(
                    hstack(8.)
                        .child(octicon(Octicon::Alert, p.fg_danger))
                        .child(div().flex_1().text_color(color(p.fg_danger)).child(err.summary.clone()))
                        .when(err.push_rejected, |d| {
                            if self.resolution.is_some() {
                                return d.child(
                                    Button::new("fetch-pr")
                                        .small()
                                        .label("Fetch")
                                        .disabled(busy)
                                        .on_click(cx.listener(|this, _, _, cx| this.do_fetch(cx))),
                                );
                            }
                            d.when(!err.rewritten, |d| {
                                d.child(
                                    Button::new("err-pull-first")
                                        .small()
                                        .primary()
                                        .label("Pull first")
                                        .disabled(busy)
                                        .on_click(cx.listener(|this, _, _, cx| this.do_pull(cx))),
                                )
                            })
                            .child(
                                Button::new("err-force-push")
                                    .small()
                                    .danger()
                                    .label("Force push…")
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, window, cx| this.confirm_force_push(window, cx))),
                            )
                        })
                        .when(err.details.is_some(), |d| {
                            d.child(
                                Button::new("err-toggle-details")
                                    .small()
                                    .ghost()
                                    .label(if show { "Hide details" } else { "Show details" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(e) = &mut this.error {
                                            e.show_details = !e.show_details;
                                            cx.notify();
                                        }
                                    })),
                            )
                        })
                        .child(
                            Button::new("err-dismiss")
                                .small()
                                .ghost()
                                .icon(Octicon::X)
                                .accessibility_label("Dismiss error")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.error = None;
                                    cx.notify();
                                })),
                        ),
                )
                .children(self.blocked_secrets(cx))
                .children(self.refused_push(cx))
                .when(show, |d| {
                    d.children(err.details.as_ref().map(|det| {
                        div()
                            .p(px(8.))
                            .rounded(px(4.))
                            .bg(color(p.bg_default))
                            .font_family(cx.look().code_font.clone())
                            .text_size(px(12.))
                            .child(det.clone())
                    }))
                }),
        )
    }

    fn render_undo_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let entry = self.undo_banner.as_ref()?;
        let p = cx.palette();
        let busy = self.busy.is_some();
        let committed = entry.keeps_changes();
        let head = self.status.as_ref().map(|s| &s.head);
        let here = head.is_some_and(|h| h.branch.as_ref() == Some(&entry.branch));
        if committed && !here {
            return None;
        }
        let said = match entry.what.as_str() {
            "commit" => format!("Committed on {}. Undo keeps your changes staged.", entry.branch),
            "amend" => format!("Amended on {}. Undo keeps your changes staged.", entry.branch),
            "fixup" => fixup::undo_banner_text(entry),
            _ if entry.rewrote() => rewrite::undo_banner_text(entry),
            what => format!("Completed {} on {}.", short_ids(what), entry.branch),
        };
        let has_upstream = head.is_some_and(|h| h.upstream.is_some());
        let ahead = head.map_or(0, |h| h.ahead);
        let pushed = has_upstream && ahead == 0;
        let next = self.resolution.is_none() && committed && here && !self.remotes.is_empty();
        let show_push = fixup::show_undo_push(&entry.what, next, has_upstream, ahead);
        let pull = self.new_pull(&entry.branch).filter(|_| fixup::show_undo_pull(&entry.what, next));
        let next_list = self.next_list.clone().filter(|_| entry.what == "commit" && self.lists_enabled());
        Some(
            hstack(8.)
                .px(px(16.))
                .py(px(6.))
                .bg(color(p.bg_accent_muted))
                .border_b_1()
                .border_color(color(p.border_accent_muted))
                .child(octicon(Octicon::History, p.fg_accent))
                .child(div().flex_1().min_w_0().child(said))
                .children(next_list.map(|name| {
                    let label = format!("Next: {}", changelists::short(&name));
                    Button::new("local-next-list").small().label(label).disabled(busy).on_click(
                        cx.listener(move |this, _, window, cx| this.set_target(Some(name.clone()), window, cx)),
                    )
                }))
                .when(show_push, |d| {
                    d.child(
                        Button::new("local-push-commit")
                            .small()
                            .label("Push")
                            .loading(self.busy == Some(BusyOp::Push))
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.do_push(false, cx))),
                    )
                })
                .children(pull.map(|route| {
                    let label = if pushed { "Open a pull request" } else { "Push and open a pull request" };
                    Button::new("local-pull-request").small().label(label).disabled(busy).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if pushed {
                                let route = route.clone();
                                hub(cx).clone().update(cx, |h, cx| {
                                    let account = h.main_account().map_or(0, |a| a.id);
                                    h.open(account, route, false, cx)
                                });
                            } else {
                                this.push_and_open(route.clone(), cx);
                            }
                        },
                    ))
                }))
                .child(
                    Button::new("local-undo-last")
                        .small()
                        .label("Undo")
                        .loading(self.busy == Some(BusyOp::Undo))
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.do_undo(cx))),
                )
                .child(
                    Button::new("local-undo-dismiss")
                        .small()
                        .ghost()
                        .icon(Octicon::X)
                        .accessibility_label("Dismiss undo")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.undo_banner = None;
                            cx.notify();
                        })),
                ),
        )
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let changes_count = self.status.as_ref().map_or(0, |s| s.files.len());
        let stashes_count = self.stashes.len();

        let tab_btn = |id: &'static str, tab: LocalTab, icon: Octicon, label: &'static str, count: Option<usize>| {
            let active = self.tab == tab;
            hstack(6.)
                .id(id)
                .role(Role::Tab)
                .aria_label(label)
                .aria_selected(active)
                .h(px(40.))
                .px(px(12.))
                .cursor_pointer()
                .border_b_2()
                .border_color(if active { color(p.underline_nav_border_active) } else { transparent_black() })
                .when(active, |d| d.font_weight(FontWeight::SEMIBOLD).text_color(color(p.fg_default)))
                .when(!active, |d| {
                    d.text_color(color(p.fg_muted))
                        .hover(|s| s.text_color(color(p.fg_default)).border_color(color(p.underline_nav_border_hover)))
                })
                .on_click(cx.listener(move |this, _, window, cx| this.set_tab(tab, window, cx)))
                .child(octicon(icon, if active { p.fg_default } else { p.fg_muted }).size(px(14.)))
                .child(label)
                .children(count.filter(|&n| n > 0).map(|n| counter(n, p)))
        };

        hstack(4.)
            .px(px(16.))
            .bg(color(p.bg_muted))
            .border_b_1()
            .border_color(color(p.border_default))
            .child(tab_btn("local-tab-changes", LocalTab::Changes, Octicon::Diff, "Changes", Some(changes_count)))
            .child(tab_btn("local-tab-history", LocalTab::History, Octicon::GitCommit, "History", None))
            .child(tab_btn("local-tab-branches", LocalTab::Branches, Octicon::GitBranch, "Branches", None))
            .child(tab_btn("local-tab-stashes", LocalTab::Stashes, Octicon::Archive, "Stashes", Some(stashes_count)))
            .child(tab_btn("local-tab-here", LocalTab::Here, Octicon::DeviceDesktop, ui::mac!("This Mac"), None))
    }
}

impl Focusable for LocalPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for LocalPage {
    fn title(&self, _: &App) -> SharedString {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| self.path.display().to_string())
            .into()
    }
    fn icon(&self, cx: &App) -> (Octicon, u32) {
        (Octicon::Repo, cx.palette().fg_muted)
    }
}

impl Render for LocalPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_form(window, cx);
        self.sync_tags(window, cx);
        if std::mem::take(&mut self.stale) {
            self.refresh(cx);
        }
        let body = match self.tab {
            LocalTab::Here => self.render_here(window, cx),
            LocalTab::Changes => self.render_changes(window, cx),
            LocalTab::History => self.render_history(window, cx),
            LocalTab::Branches => self.render_branches_tab(window, cx),
            LocalTab::Stashes => self.render_stashes_tab(window, cx),
        };

        vstack(0.)
            .id("local-page")
            .key_context("Local")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .on_action(cx.listener(|this, _: &Tab1, window, cx| this.set_tab(LocalTab::Changes, window, cx)))
            .on_action(cx.listener(|this, _: &Tab2, window, cx| this.set_tab(LocalTab::History, window, cx)))
            .on_action(cx.listener(|this, _: &Tab3, window, cx| this.set_tab(LocalTab::Branches, window, cx)))
            .on_action(cx.listener(|this, _: &Tab4, window, cx| this.set_tab(LocalTab::Stashes, window, cx)))
            .on_action(cx.listener(|this, _: &Tab5, window, cx| this.set_tab(LocalTab::Here, window, cx)))
            .on_action(cx.listener(|this, _: &MoveNext, _, cx| match this.tab {
                LocalTab::Changes => this.step_change(1, cx),
                LocalTab::History if this.rebase.is_some() => this.rebase_step_select(1, cx),
                LocalTab::History => this.step_history(1, cx),
                _ => {}
            }))
            .on_action(cx.listener(|this, _: &MovePrev, _, cx| match this.tab {
                LocalTab::Changes => this.step_change(-1, cx),
                LocalTab::History if this.rebase.is_some() => this.rebase_step_select(-1, cx),
                LocalTab::History => this.step_history(-1, cx),
                _ => {}
            }))
            .on_action(cx.listener(|this, _: &RebaseUp, _, cx| this.rebase_move(-1, cx)))
            .on_action(cx.listener(|this, _: &RebaseDown, _, cx| this.rebase_move(1, cx)))
            .on_action(cx.listener(|this, _: &RebasePick, window, cx| {
                this.rebase_set_action(RebaseAction::Pick, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RebaseReword, window, cx| {
                this.rebase_set_action(RebaseAction::Reword(String::new()), window, cx);
            }))
            .on_action(cx.listener(|this, _: &RebaseSquash, window, cx| {
                this.rebase_set_action(RebaseAction::Squash, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RebaseFixup, window, cx| {
                this.rebase_set_action(RebaseAction::Fixup, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RebaseDrop, window, cx| {
                this.rebase_set_action(RebaseAction::Drop, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleStage, _, cx| {
                if this.tab == LocalTab::Changes {
                    this.toggle_selected_stage(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSelected, _, cx| {
                if this.tab == LocalTab::Changes {
                    this.open_selected_change_in_editor(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DiscardSelected, window, cx| {
                if this.tab == LocalTab::Changes {
                    this.confirm_discard_selected(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FocusMessage, window, cx| {
                if this.tab == LocalTab::Changes {
                    this.focus_commit_message(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CommitNow, window, cx| {
                if this.tab == LocalTab::Changes {
                    let push = this.resolution.is_none() && hub(cx).read(cx).settings.git.push_after_commit;
                    this.do_commit(push, false, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &RefreshRepo, _, cx| {
                this.here.reload();
                this.refresh(cx);
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &PastePatch, _, cx| {
                if this.tab == LocalTab::History && this.history.apply_patch.is_some() {
                    this.paste_patch_from_clipboard(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &EscapeLocal, window, cx| {
                if this.branch_picker_open {
                    this.branch_picker_open = false;
                    this.focus.clone().focus(window, cx);
                    cx.notify();
                } else if this.history.compare.as_ref().is_some_and(|c| c.has_open_chooser()) {
                    this.close_compare_chooser(window, cx);
                } else if this.history.compare.is_some() {
                    this.close_compare(window, cx);
                } else if this.history.apply_patch.is_some() {
                    this.close_apply_patch(window, cx);
                } else if this.bisect.form.is_some() {
                    this.close_bisect_form(window, cx);
                } else if this.history.new_branch_at.take().is_some() || this.rebase.take().is_some() {
                    this.focus.clone().focus(window, cx);
                    cx.notify();
                } else if this.history.find.is_some() || this.history.file.is_some() {
                    this.close_find(window, cx);
                }
            }))
            .child(self.render_header(cx))
            .child(self.render_tabs(cx))
            .children(self.resolution_notice(cx))
            .children(self.render_operation_banner(cx))
            .children(self.render_error_banner(cx))
            .children(self.render_undo_banner(cx))
            .children(self.render_gone_banner(cx))
            .children(self.render_left_behind(cx))
            .children(self.render_lfs_notice(cx))
            .child(div().flex_1().min_h_0().w_full().child(body))
            .children(self.render_branch_picker(cx))
    }
}
