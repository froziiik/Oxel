//! A pull request or an issue.

mod aim;
mod blockers;
mod branch;
mod checks;
mod commits;
mod drafts;
mod draw;
mod fate;
mod files;
mod find;
mod gap;
mod links;
mod live;
#[cfg(test)]
mod long_checks;
mod merge;
mod model;
mod offers;
#[cfg(test)]
mod offers_checks;
pub(crate) mod peek;
mod pending;
mod projects;
mod resolution;
mod restack;
mod revert;
pub(crate) mod side;
mod stack;
mod suggestions;
mod tools;
#[cfg(test)]
mod tools_checks;
mod top;
mod verdict;
#[cfg(test)]
mod verdict_checks;

pub(crate) use draw::role_name;
pub(crate) use model::REACTIONS;

use std::{collections::HashSet, sync::Arc, time::Duration};

use github::models::{Issue, Reactions, User};
use gpui_kit::{prelude::*, *};
use store::{Change, ItemState, OutboxEntry};
use sync::{
    Action, Created, Edit, Priority, Remark, Suggestion, Want, agents, editing, task_issue::Conversion, tasks::Tick,
    wants,
};
use ui::{ActiveLook, InputEvent, InputState, Octicon, TextareaState, WindowExt};

use crate::{
    ClonesChanged, Page, Route, SettingsChanged,
    editor::{EditorEvent, MarkdownEditor},
    hub,
    local::util::describe_git_error,
    route::{Mark, PullTab as Tab},
    search::repo_of,
};
use files::{Files, Lines};
use model::{Entry, Model, Post, Subject};
use side::ActivePicker;

gpui_kit::actions!(
    thread,
    [
        Refresh,
        NextTab,
        PreviousTab,
        Comment,
        Send,
        NextFile,
        PreviousFile,
        ToggleViewed,
        NextConversation,
        PreviousConversation,
        Leave,
        PickLabels,
        PickAssignees,
        PickMilestone,
        PickReviewers,
        CheckoutPull
    ]
);

pub(crate) fn keys() -> Vec<crate::keys::Key> {
    use crate::keys::key;
    let page = Some("Thread");
    let reading = Some("Thread && !Input");
    vec![
        key("cmd-r", Refresh, page, "Refresh", "Issues and pull requests"),
        key("]", NextTab, reading, "Next tab of the page", "Issues and pull requests"),
        key("[", PreviousTab, reading, "Previous tab of the page", "Issues and pull requests"),
        key("r", Comment, reading, "Write a comment, or quote", "Issues and pull requests"),
        key("j", NextFile, reading, "Next file", "Issues and pull requests"),
        key("k", PreviousFile, reading, "Previous file", "Issues and pull requests"),
        key("v", ToggleViewed, reading, "Mark the file as viewed", "Issues and pull requests"),
        key("n", NextConversation, reading, "Next conversation", "Issues and pull requests"),
        key("p", PreviousConversation, reading, "Previous conversation", "Issues and pull requests"),
        key("l", PickLabels, reading, "Label", "Issues and pull requests"),
        key("a", PickAssignees, reading, "Assign", "Issues and pull requests"),
        key("m", PickMilestone, reading, "Choose the milestone", "Issues and pull requests"),
        key("q", PickReviewers, reading, "Choose reviewers", "Issues and pull requests"),
        key("shift-o", CheckoutPull, reading, "Check out", "Issues and pull requests"),
        key("cmd-enter", Send, page, "Send", "Issues and pull requests"),
        key("escape", Leave, Some("Thread > Input"), "Leave the field", "Issues and pull requests"),
    ]
}

use crate::content::Fold;

/// Saved answers younger than this are shown without asking again.
const FRESH: u64 = 15;

/// A post in the conversation, or in a thread about lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    Entry(usize),
    Reply(usize, usize),
    /// A comment of the review being written.
    Pending(usize),
}

/// Set in a place in the reading order, except on the left of two columns. That way a
/// selection stays in the column where it started.
const NEW_SIDE: u64 = 1 << 62;

/// One row of the conversation. Long comments are split into their blocks, so that
/// drawing never has to lay out more than what is on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    /// Room for the top of the page, which is drawn over the list.
    Top,
    Stack,
    Head(At),
    Block(At, usize),
    /// Above the timeline: the head of the comment that is pinned to the issue.
    Pinned(usize),
    /// The whole post as a text field.
    Editor(At),
    Foot(At),
    Note(usize),
    /// Where several commits in a row start, and how many they are.
    Commits(usize, usize),
    Commit(usize),
    /// Entries that are hidden: the first one, how many, and what they are.
    Gap(usize, usize, gap::Count),
    ThreadHead(usize),
    Hunk(usize),
    ThreadFoot(usize),
    SubIssues,
    /// The review being written, to finish or cancel.
    Review,
    Merge,
    Suggestions,
    Composer,
}

/// Where something is being typed.
struct Writing {
    on: Target,
    editor: Entity<MarkdownEditor>,
    /// What the text was before.
    source: String,
}

/// Inline input open inside the sub-issues card.
enum SubIssueMode {
    AddExisting(Entity<InputState>),
    CreateNew(Entity<InputState>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// A thread, by its first comment.
    Reply(u64),
    Edit(Remark),
    /// A comment of the review being written, by its post's key.
    Pending(u64),
    /// Lines of the diff.
    Lines(Lines),
}

struct MergeForm {
    method: String,
    title: Entity<InputState>,
    message: Entity<TextareaState>,
    /// The repository's rules aren't met, and the user may ignore them.
    bypass: bool,
}

pub struct ThreadPage {
    /// When a suggestion was last accepted or dismissed.
    decided: Option<std::time::Instant>,
    subject: Subject,
    model: Arc<Model>,
    /// Saved answers this page is drawn from.
    keys: HashSet<String>,
    /// The commit whose checks were asked for.
    checked: String,
    /// The base branch whose merge rules were asked for.
    base_rules: String,
    /// Non-default base branch whose parent pull request was asked for ("Stack on #N").
    parent_pull_base: String,
    /// Parent pull request whose stacks were asked for ("Stack on #N").
    stack_parent_asked: Option<u64>,
    /// Whether a long stack box (>8 entries) is expanded.
    stack_expanded: bool,
    restack: restack::State,
    /// What the user's own reactions were last asked for: how many there were, and of what.
    reacted: Option<(Vec<(String, Reactions)>, usize)>,
    /// The comments on code and reviews that were last asked about, in case they are hidden.
    maybe_hidden: Vec<String>,
    /// Comments folded by their header, by key.
    folded: HashSet<u64>,
    /// Hidden comments the user opened, by key.
    shown: HashSet<u64>,
    /// The comment that a link points to, while it is looked for, and its key once it was found.
    aim: crate::aim::Aim,
    marked: Option<u64>,
    /// The middle of a long conversation.
    hidden: gap::Hidden,
    rows: Vec<Row>,
    list: ListState,
    /// Projects whose other fields are shown, by the item's id.
    unfolded_projects: HashSet<String>,
    field_edit: Option<projects::FieldEdit>,
    side_scroll: ScrollHandle,
    /// Of the tabs that aren't lists.
    scroll: ScrollHandle,
    /// Height of the page's top, when none of it is scrolled away.
    top: Pixels,
    tab: Tab,
    /// Commits whose whole message is shown.
    opened_commits: HashSet<String>,
    folds: HashSet<Fold>,
    /// Resolved threads the user opened, by their first comment.
    unfolded: HashSet<u64>,
    checks_shown: bool,
    composer: Entity<MarkdownEditor>,
    writing: Option<Writing>,
    /// Suggestions that go into one commit.
    batch: Vec<Suggestion>,
    /// What was typed about a comment that is gone, until it goes into the comment field.
    homeless: Option<String>,
    new_title: Option<Entity<InputState>>,
    merge_form: Option<MergeForm>,
    revert_form: Option<revert::RevertForm>,
    /// Outbox id of a revert pull request waiting for `created:<id>`.
    reverting_id: Option<u64>,
    /// Chosen in the menu next to the merge button.
    merge_method: Option<String>,
    picker: Option<ActivePicker>,
    /// Issues found for the picker.
    finder: links::Finder,
    /// What to do once GitHub has made a branch, by the change's place in the outbox.
    after_branch: Option<(u64, branch::After)>,
    /// Set once the issue was deleted or is somewhere else.
    left: Option<sync::issue_fate::Left>,
    /// What was last chosen for an issue, and its place in the outbox. GitHub's answer about an
    /// issue doesn't say whether the user is subscribed.
    subscribed: Option<(i64, bool)>,
    /// Outbox entry id and head SHA of the last rebase update sent from this page.
    rebased_head: Option<(i64, String)>,
    sub_issue_mode: Option<SubIssueMode>,
    /// Existing issue `(repo, number)` waiting to be fetched so we can send `Edit::AddSubIssue { id }`.
    pending_sub_issue: Option<(String, u64)>,
    /// Outbox id of a newly created sub-issue waiting for `created:<id>`.
    creating_sub_issue: Option<u64>,
    sub_issue_error: Option<String>,
    files: Option<Files>,
    resolution: resolution::State,
    checking_out: bool,
    checkout_error: Option<String>,
    focus: FocusHandle,
    find: crate::find::Find,
    find_hits: Vec<find::FindHit>,
    find_left: find::FindLeft,
    live: live::Live,
    reload: Option<Task<()>>,
    reload_again: bool,
    save_draft: Option<Task<()>>,
    save_writing: Option<Task<()>>,
}

impl ThreadPage {
    /// `tab` is the part of a pull request to show first, `None` for an issue.
    pub fn new(
        account: u64,
        repo: String,
        number: u64,
        tab: Option<Tab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subject = Subject { account, repo, number, is_pull: tab.is_some() };
        cx.on_release(|this: &mut Self, cx| {
            if this.save_draft.is_some() {
                let text = this.composer.read(cx).value(cx).to_string();
                let _ = hub(cx).read(cx).store.set_setting(&draft_key(&this.subject), &text);
            }
            if this.save_writing.is_some() {
                this.keep_writing(cx);
            }
        })
        .detach();
        let hub = hub(cx).clone();
        cx.subscribe(&hub, |this, _, change: &Change, cx| match change {
            Change::Page(account, key) if *account == this.subject.account && this.text_arrived(key, cx) => {}
            Change::Page(account, key) if *account == this.subject.account && this.rich_arrived(key, cx) => {}
            Change::Page(account, key)
                if *account == this.subject.account && (this.keys.contains(key) || this.is_files_key(key)) =>
            {
                if this.is_files_key(key) {
                    this.load_files(cx);
                } else {
                    // The menu with the commits.
                    let checks = wants::check_runs(&this.subject.repo, this.model.sha()).key();
                    if *key == checks || *key == wants::commits(&this.subject.repo, this.subject.number).key() {
                        this.load_files(cx);
                    }
                    this.reload(cx);
                    this.refresh_picker(cx);
                    this.resolve_pending_sub_issue(cx);
                }
            }
            Change::Outbox(account) if *account == this.subject.account => {
                this.check_created_sub_issue(cx);
                this.check_new_branch(cx);
                this.check_reverted(cx);
                this.reload(cx);
            }
            Change::Image(_) => {
                this.list.remeasure();
                cx.notify();
            }
            _ => {}
        })
        .detach();
        cx.subscribe(&hub, |this, _, _: &SettingsChanged, cx| {
            this.list.remeasure();
            this.apply_diff_settings(cx);
            cx.notify();
        })
        .detach();
        cx.subscribe(&hub, |this, _, _: &ClonesChanged, cx| {
            this.clone_ready(cx);
            this.check_stack(cx)
        })
        .detach();
        let draft: String = hub.read(cx).store.setting(&draft_key(&subject)).ok().flatten().unwrap_or_default();
        let composer = cx.new(|cx| {
            let mut ed =
                MarkdownEditor::new(account, subject.repo.clone(), "Add a comment", draft, (4, 16), window, cx);
            ed.take_files(window, cx);
            ed
        });
        cx.subscribe(&composer, |this, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::Change) {
                this.keep_draft(cx);
                cx.notify();
            }
        })
        .detach();
        Self::follow_news(cx);
        let merge_method = merge::preferred(account, &subject.repo, cx);
        let mut this = Self {
            decided: None,
            subject,
            model: Arc::default(),
            keys: HashSet::new(),
            checked: String::new(),
            base_rules: String::new(),
            parent_pull_base: String::new(),
            stack_parent_asked: None,
            stack_expanded: false,
            restack: Default::default(),
            maybe_hidden: vec![],
            folded: HashSet::new(),
            shown: HashSet::new(),
            reacted: None,
            aim: Default::default(),
            marked: None,
            hidden: Default::default(),
            rows: vec![],
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            side_scroll: ScrollHandle::new(),
            unfolded_projects: HashSet::new(),
            field_edit: None,
            scroll: ScrollHandle::new(),
            top: top::USUAL,
            tab: tab.unwrap_or_default(),
            opened_commits: HashSet::new(),
            folds: HashSet::new(),
            unfolded: HashSet::new(),
            batch: vec![],
            checks_shown: false,
            composer,
            writing: None,
            homeless: None,
            new_title: None,
            merge_form: None,
            revert_form: None,
            reverting_id: None,
            merge_method,
            picker: None,
            subscribed: None,
            rebased_head: None,
            finder: links::Finder::default(),
            after_branch: None,
            left: None,
            sub_issue_mode: None,
            pending_sub_issue: None,
            creating_sub_issue: None,
            sub_issue_error: None,
            files: None,
            resolution: Default::default(),
            checking_out: false,
            checkout_error: None,
            focus: cx.focus_handle(),
            find: crate::find::Find::new("Find in conversation…", window, cx),
            find_hits: vec![],
            find_left: find::FindLeft::default(),
            live: live::Live::new(),
            reload: None,
            reload_again: false,
            save_draft: None,
            save_writing: None,
        };
        // Saved answers show in the first frame. Later changes load in the background.
        let model = Model::load(&hub.read(cx).store, &this.subject, &this.me(cx), None);
        this.set_model(model, cx);
        if this.tab == Tab::Files {
            this.open_files(window, cx);
        }
        this.ask(FRESH, cx);
        this
    }

    fn me(&self, cx: &App) -> User {
        let account = hub(cx).read(cx).account(self.subject.account).cloned();
        account
            .map(|a| User { id: a.id, login: a.login, avatar_url: a.avatar_url, ..Default::default() })
            .unwrap_or_default()
    }

    // Loading

    fn want(&mut self, want: Want, max_age: u64, cx: &App) {
        self.keys.insert(want.key());
        hub(cx).read(cx).engine.want(self.subject.account, want, Priority::Now, max_age);
    }

    /// Asks for everything the page shows that is older than `max_age` seconds.
    fn ask(&mut self, max_age: u64, cx: &App) {
        let Subject { repo, number, is_pull, .. } = self.subject.clone();
        // The one asked for last is fetched first.
        self.want(editing::templates(&repo), 300, cx);
        self.want(editing::assignees(&repo), 300, cx);
        self.want(wants::issue(&repo, number), max_age, cx);
        self.ask_reactions(Some(max_age), cx);
        self.ask_hidden(Some(max_age), cx);
        if is_pull {
            if self.files.is_some() {
                self.want(wants::files(&repo, number), max_age, cx);
                self.ask_file_rules(cx);
            }
            if self.tab == Tab::Commits || self.files.is_some() {
                self.want(wants::commits(&repo, number), max_age, cx);
            }
            self.ask_checks(max_age, cx);
            self.ask_merge_rules(max_age, cx);
            self.want(editing::branches(&repo), 120, cx);
            self.want(wants::review_comments(&repo, number), max_age, cx);
            self.want(wants::pull_extra(&repo, number), max_age, cx);
            self.keys.insert(sync::stacks::merge_state_key(&repo, number));
            self.want(sync::activity::pull_deployments(&repo, number), max_age, cx);
            self.want(agents::copilot(&repo), 24 * 3600, cx);
            self.ask_watched(max_age, cx);
        } else {
            let org = repo.split_once('/').map_or(repo.as_str(), |(o, _)| o);
            self.want(editing::issue_types(org), 300, cx);
            self.want(editing::parent_issue(&repo, number), max_age, cx);
            self.want(editing::sub_issues(&repo, number), max_age, cx);
            self.want(wants::issue_extra(&repo, number), max_age, cx);
            self.want(wants::issue_suggestions(&repo, number), max_age, cx);
            self.want(wants::issue_documents(&repo, number), max_age, cx);
            self.want(wants::issue_fields(&repo, number), max_age, cx);
        }
        self.ask_projects(max_age, cx);
        self.want(wants::timeline(&repo, number), max_age, cx);
        if is_pull {
            self.want(wants::pull(&repo, number), max_age, cx);
        }
    }

    /// Which reactions are the user's own is worth asking only where there are any, and again
    /// once their numbers change.
    fn ask_reactions(&mut self, again: Option<u64>, cx: &App) {
        let now = (self.model.reacted.clone(), self.model.refused.len());
        if now.0.is_empty() || (again.is_none() && self.reacted.as_ref() == Some(&now)) {
            return;
        }
        let nodes: Vec<String> = now.0.iter().map(|(node, _)| node.clone()).collect();
        let max_age = again.unwrap_or(if self.reacted.is_none() { FRESH } else { 0 });
        self.want(wants::my_reactions(&self.subject.repo, self.subject.number, &nodes), max_age, cx);
        self.reacted = Some(now);
    }

    /// Whether Copilot watches this only matters where it could.
    fn ask_watched(&mut self, max_age: u64, cx: &App) {
        if self.can_be_watched(cx) {
            self.want(agents::agent_merge(&self.subject.repo, self.subject.number), max_age, cx);
        }
    }

    fn ask_checks(&mut self, max_age: u64, cx: &App) {
        let sha = self.model.sha().to_string();
        if !sha.is_empty() {
            self.want(wants::statuses(&self.subject.repo, &sha), max_age, cx);
            self.want(wants::check_runs(&self.subject.repo, &sha), max_age, cx);
        }
        self.checked = sha;
    }

    fn ask_merge_rules(&mut self, max_age: u64, cx: &App) {
        let Some(pull) = self.model.pull.as_ref().filter(|p| p.is_open()) else { return };
        let base = pull.base.name.clone();
        if !base.is_empty() {
            self.want(sync::rulesets::branch_rules(&self.subject.repo, &base), max_age.max(60), cx);
            self.want(sync::rulesets::update_rule(&self.subject.repo, &base), max_age.max(60), cx);
            self.want(sync::rulesets::rulesets(&self.subject.repo), max_age.max(300), cx);
        }
        if self.model.blockers.wants_signatures && !self.model.blockers.commits_loaded {
            self.want(wants::commits(&self.subject.repo, self.subject.number), max_age, cx);
        }
        self.base_rules = base;
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.reload.is_some() {
            self.reload_again = true;
            return;
        }
        let (store, subject) = (hub(cx).read(cx).store.clone(), self.subject.clone());
        let (me, old, hidden) = (self.me(cx), self.model.clone(), self.hidden.clone());
        let load = cx.background_spawn(async move {
            let model = Model::load(&store, &subject, &me, Some(&old));
            model.read_ahead(hidden);
            model
        });
        self.reload = Some(cx.spawn(async move |this, cx| {
            let model = load.await;
            let _ = this.update(cx, |this, cx| {
                this.reload = None;
                this.set_model(model, cx);
                if std::mem::take(&mut this.reload_again) {
                    this.reload(cx);
                }
            });
        }));
    }

    fn set_model(&mut self, model: Model, cx: &mut Context<Self>) {
        // Links often call a pull request an issue, or the other way around.
        let is_pull = model.issue.as_ref().map(|i| i.is_pull_request());
        if is_pull.is_some_and(|is_pull| is_pull != self.subject.is_pull) {
            self.subject.is_pull = !self.subject.is_pull;
            self.tab = Tab::Conversation;
            self.ask(FRESH, cx);
            self.reload(cx);
            return;
        }
        self.keep_reading();
        let old = std::mem::replace(&mut self.model, Arc::new(model));
        self.check_stack(cx);
        self.follow_pending(&old, cx);
        self.check_left(cx);
        self.note_news(&old, cx);
        self.listen(cx);
        self.ask_reactions(None, cx);
        self.ask_hidden(None, cx);
        self.ask_fields(cx);
        if self.model.watched.is_none() {
            self.ask_watched(FRESH, cx);
        }
        let people = self.completion_people(cx);
        let about =
            (self.model.issue.as_ref().and_then(|i| i.user.as_ref()).map(|u| u.login.clone()), self.subject.number);
        self.composer.update(cx, |e, _| {
            e.set_people(people.clone());
            e.set_about(about.0, about.1);
        });
        if let Some(w) = &self.writing {
            w.editor.update(cx, |e, _| e.set_people(people));
        }
        if self.checked != self.model.sha() {
            self.ask_checks(FRESH, cx);
        }
        let base = self.model.pull.as_ref().filter(|p| p.is_open()).map_or("", |p| p.base.name.as_str());
        if self.base_rules != base || (self.model.blockers.wants_signatures && !self.model.blockers.commits_loaded) {
            self.ask_merge_rules(FRESH, cx);
        }
        if self.subject.is_pull
            && self.stack().is_none()
            && let Some(pull) = self.model.pull.clone()
            && pull.is_open()
        {
            let default_branch =
                self.model.templates.as_ref().and_then(|t| t.default_branch_ref.as_ref()).map(|b| b.name.as_str());
            let same_repo =
                pull.head.repo.as_ref().is_some_and(|r| r.full_name.eq_ignore_ascii_case(&self.subject.repo));
            if same_repo
                && let Some(def) = default_branch
                && !pull.base.name.is_empty()
                && pull.base.name != def
                && self.parent_pull_base != pull.base.name
            {
                let base_name = pull.base.name.clone();
                self.parent_pull_base = base_name.clone();
                self.want(sync::stacks::parent_pull(&self.subject.repo, &base_name), 60, cx);
            }
            if let Some(parent) = stack::unique_parent_pull(&self.subject.repo, &pull, &self.model.parent_candidates)
                && self.stack_parent_asked != Some(parent)
            {
                self.stack_parent_asked = Some(parent);
                self.want(sync::stacks::stacks_for(&self.subject.repo, parent), 60, cx);
            }
        }
        self.arrange(cx);
    }

    fn completion_people(&self, cx: &App) -> Vec<User> {
        let store = hub(cx).read(cx).store.clone();
        let assignees: Vec<User> = store
            .list(self.subject.account, &editing::assignees(&self.subject.repo).key())
            .ok()
            .flatten()
            .unwrap_or_default();
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for u in self.model.participants().into_iter().chain(assignees) {
            if !u.login.is_empty() && seen.insert(u.login.to_lowercase()) {
                out.push(u);
            }
        }
        out
    }

    /// Works out the rows, keeping the place the reader is at.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        let aimed = self.open_aimed();
        self.follow_gap();
        let entries = &self.model.entries;
        let mut rows = if entries.is_empty() { vec![] } else { vec![Row::Top] };
        if !rows.is_empty() && self.subject.is_pull && self.stack().is_some() {
            rows.push(Row::Stack);
        }
        let is_commit = |i: usize| matches!(entries.get(i), Some(Entry::Commit { .. })) && !self.is_in_gap(i);
        for (i, entry) in entries.iter().enumerate() {
            if self.is_in_gap(i) {
                rows.extend(self.gap_row(i));
                continue;
            }
            match entry {
                Entry::Post(post) => rows.extend(self.post_rows(At::Entry(i), post)),
                Entry::Note(_) => rows.push(Row::Note(i)),
                Entry::Commit { .. } => {
                    let count = (i..).take_while(|i| is_commit(*i)).count();
                    if count > 1 && (i == 0 || !is_commit(i - 1)) {
                        rows.push(Row::Commits(i, count));
                    }
                    rows.push(Row::Commit(i));
                }
                Entry::Thread(t) => rows.extend(self.thread_rows(*t, true)),
            }
            if i == 0 && !self.subject.is_pull && self.show_sub_issues(cx) {
                rows.push(Row::SubIssues);
            }
            if i == 0 {
                rows.extend(self.pinned_rows());
            }
        }
        if !rows.is_empty() {
            for i in (0..self.model.pending.len()).filter(|&i| self.is_apart(i)) {
                rows.extend(self.pending_rows(i));
            }
            rows.extend(self.model.reviewing.then_some(Row::Review));
            if self.subject.is_pull && self.model.pull.is_some() {
                rows.push(Row::Merge);
            }
            if self.can_write() && !self.model.suggestions.is_empty() {
                rows.push(Row::Suggestions);
            }
            rows.push(Row::Composer);
        }
        let same = self.rows.iter().zip(&rows).take_while(|(a, b)| a == b).count();
        let max = self.rows.len().min(rows.len()) - same;
        let tail = self.rows.iter().rev().zip(rows.iter().rev()).take(max).take_while(|(a, b)| a == b).count();
        self.list.splice(same..self.rows.len() - tail, rows.len() - tail - same);
        self.list.remeasure();
        self.rows = rows;
        if let Some(row) = aimed {
            self.go_to_aimed(row);
        }
        // The lines that can take comments depend on the newest commit, the owners on the base branch.
        let known = self.model.pull.as_ref().map(|p| (p.head.sha.clone(), p.base.name.clone()));
        if let Some(known) = known {
            self.follow_ends(known, cx);
        }
        self.arrange_files(cx);
        crate::find::refresh(self, cx);
        cx.notify();
    }

    fn post_rows(&self, at: At, post: &Post) -> Vec<Row> {
        let written = match self.writing.as_ref().map(|w| w.on) {
            Some(Target::Edit(on)) => post.on == Some(on),
            Some(Target::Pending(key)) => post.key == key,
            _ => false,
        };
        if written {
            return vec![Row::Head(at), Row::Editor(at)];
        }
        if self.is_closed(post) {
            return vec![Row::Head(at)];
        }
        let blocks = (0..post.blocks.len()).map(|b| Row::Block(at, b));
        std::iter::once(Row::Head(at)).chain(blocks).chain([Row::Foot(at)]).collect()
    }

    // Doing things

    fn act(&mut self, edit: Edit, cx: &mut Context<Self>) {
        let action = Action::edit(&self.subject.repo, self.subject.number, edit);
        let _ = hub(cx).read(cx).engine.act(self.subject.account, action);
    }

    /// Adds the user's reaction, or takes it back.
    fn react(&mut self, on: Remark, content: &'static str, cx: &mut Context<Self>) {
        if self.is_archived() {
            return;
        }
        let Some(post) = self.model.post(on) else { return };
        let (node, remove) = (post.node.clone(), post.mine.contains(&content));
        self.act(Edit::React { on, content: content.into(), node, remove }, cx);
    }

    fn tick(&mut self, on: Remark, index: usize, to: Option<usize>, cx: &mut Context<Self>) {
        let Some(post) = self.model.post(on).filter(|post| post.tickable()) else { return };
        let before = post.source.clone();
        let after = match to {
            Some(to) => render::tasks::move_task(&before, index, to),
            None => render::tasks::toggle_task(&before, index),
        };
        if let Some(after) = after {
            self.act(Edit::Tick(Tick { on, index, to, before, after }), cx);
        }
    }

    fn set_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        self.tab = tab;
        if tab == Tab::Files {
            self.open_files(window, cx);
        }
        self.ask(FRESH, cx);
        self.focus.clone().focus(window, cx);
        cx.notify();
    }

    fn cycle(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.subject.is_pull {
            return;
        }
        let at = Tab::ALL.iter().position(|t| *t == self.tab).unwrap_or(0);
        self.set_tab(Tab::ALL[(at + if forward { 1 } else { 3 }) % 4], window, cx);
    }

    fn keep_draft(&mut self, cx: &mut Context<Self>) {
        self.save_draft = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let _ = this.update(cx, |this, cx| {
                let text = this.composer.read(cx).value(cx).to_string();
                let _ = hub(cx).read(cx).store.set_setting(&draft_key(&this.subject), &text);
            });
        }));
    }

    /// Sends what is in the comment field, then closes or reopens if asked to.
    fn comment(&mut self, state: Option<Edit>, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.composer.read(cx).value(cx).trim().to_string();
        if !body.is_empty() {
            self.act(Edit::Comment { body }, cx);
            self.composer.update(cx, |text, cx| text.set_value("", window, cx));
            // Clear the stored draft immediately so closing the tab right after sending won't resurrect it.
            self.save_draft = None;
            let _ = hub(cx).read(cx).store.set_setting(&draft_key(&self.subject), &"");
        }
        if let Some(state) = state {
            self.act(state, cx);
        }
    }

    /// Starts a comment, with something quoted if there is something to quote.
    fn quote(&mut self, quote: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.set_tab(Tab::Conversation, window, cx);
        self.composer.update(cx, |text, cx| {
            if !quote.is_empty() {
                let before = text.value(cx).trim_end().to_string();
                let gap = if before.is_empty() { "" } else { "\n\n" };
                text.set_value(format!("{before}{gap}{quote}"), window, cx);
            }
            text.focus(window, cx);
        });
        self.list.scroll_to_end();
        cx.notify();
    }

    fn write(&mut self, on: Target, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_archived() && matches!(on, Target::Reply(_) | Target::Lines(_)) {
            return;
        }
        let hint = match on {
            Target::Reply(_) => "Reply",
            Target::Edit(Remark::Review(_)) => "Edit review",
            Target::Edit(_) | Target::Pending(_) => "Edit comment",
            Target::Lines(lines) if lines.whole => "Comment on this file",
            Target::Lines(_) => "Comment on this code",
        };
        let suggestion = match on {
            Target::Lines(lines) => self.picked_suggestion(lines),
            _ => None,
        };
        let people = self.completion_people(cx);
        let account = self.subject.account;
        let repo = self.subject.repo.clone();
        // Something else may be half written.
        self.keep_writing(cx);
        let source = text.to_string();
        let text = self.drafted(on, text, cx);
        let page = self.page_on_github(on);
        let (author, number) =
            (self.model.issue.as_ref().and_then(|i| i.user.as_ref()).map(|u| u.login.clone()), self.subject.number);
        let editor = cx.new(|cx| {
            let mut ed = MarkdownEditor::new(account, repo, hint, text, (3, 20), window, cx);
            match on {
                Target::Edit(Remark::Description) => ed.take_files(window, cx),
                Target::Edit(_) => ed.refuse_files("to a comment that is already there", page),
                Target::Reply(_) | Target::Lines(_) | Target::Pending(_) => {
                    ed.refuse_files("to comments on code", page)
                }
            }
            ed.set_people(people);
            ed.set_about(author, number);
            ed.set_suggestion(suggestion);
            ed
        });
        editor.update(cx, |ed, cx| ed.focus(window, cx));
        cx.observe(&editor, |this, _, cx| {
            // The field grows with its text.
            this.list.remeasure();
            this.remeasure_files();
            cx.notify();
        })
        .detach();
        cx.subscribe(&editor, |this, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::Change) {
                this.keep_writing_soon(cx);
            }
        })
        .detach();
        self.writing = Some(Writing { on, editor, source });
        self.arrange(cx);
    }

    /// Where the same can be written on github.com.
    fn page_on_github(&self, on: Target) -> String {
        let post = match on {
            Target::Edit(on) => self.model.post(on),
            _ => None,
        };
        let Subject { repo, number, is_pull, .. } = &self.subject;
        let page = format!("https://github.com/{repo}/{}/{number}", if *is_pull { "pull" } else { "issues" });
        match on {
            Target::Edit(_) => post.map(|post| post.url.clone()).filter(|url| !url.is_empty()).unwrap_or(page),
            Target::Reply(_) | Target::Lines(_) | Target::Pending(_) => page + "/files",
        }
    }

    fn finish_writing(&mut self, send: bool, window: &mut Window, cx: &mut Context<Self>) {
        if send && matches!(self.writing, Some(Writing { on: Target::Lines(_), .. })) {
            self.finish_line_comment(false, window, cx);
            return;
        }
        // Cancel gives up an edit, but keeps a reply for later.
        match self.writing.as_ref().map(|w| w.on) {
            Some(on @ (Target::Edit(_) | Target::Pending(_))) => self.forget_writing(on, cx),
            Some(on) if send => self.forget_writing(on, cx),
            _ => self.keep_writing(cx),
        }
        let Some(writing) = self.writing.take() else { return };
        let body = writing.editor.read(cx).value(cx).trim().to_string();
        if send && !body.is_empty() {
            match writing.on {
                // While a review is being written, GitHub takes comments on code only as part of it.
                Target::Reply(to) if self.has_review(cx) => self.reply_in_review(to, body, cx),
                Target::Reply(to) => self.act(Edit::Reply { to, body }, cx),
                Target::Edit(on) => self.act(Edit::ChangeComment { on, body, before: Some(writing.source) }, cx),
                Target::Pending(key) => self.change_pending(key, body, cx),
                Target::Lines(_) => return,
            }
        }
        self.focus.clone().focus(window, cx);
        self.arrange(cx);
    }

    /// Cmd-Enter sends whatever is being typed.
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing.as_ref().is_some_and(|w| w.editor.read(cx).is_focused(window, cx)) {
            self.finish_writing(true, window, cx);
        } else if self.composer.read(cx).is_focused(window, cx) {
            self.comment(None, window, cx);
        } else if self.is_reviewing(window, cx) {
            self.submit_review(window, cx);
        }
    }

    // Sub-issues

    fn show_sub_issues(&self, cx: &App) -> bool {
        !self.model.sub_issues.is_empty()
            || self.model.issue.as_ref().and_then(|i| i.sub_issues_summary.as_ref()).is_some_and(|s| s.total > 0)
            || self.can_edit_meta(cx)
    }

    fn start_add_sub_issue(&mut self, create: bool, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = if create { "New sub-issue title" } else { "#123 or GitHub issue URL" };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        input.update(cx, |i, cx| i.focus(window, cx));
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit_sub_issue(window, cx);
            }
        })
        .detach();
        self.sub_issue_error = None;
        self.sub_issue_mode =
            Some(if create { SubIssueMode::CreateNew(input) } else { SubIssueMode::AddExisting(input) });
        self.list.remeasure();
        cx.notify();
    }

    fn cancel_sub_issue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sub_issue_mode = None;
        self.sub_issue_error = None;
        self.focus.clone().focus(window, cx);
        self.list.remeasure();
        cx.notify();
    }

    fn submit_sub_issue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mode) = &self.sub_issue_mode else { return };
        match mode {
            SubIssueMode::AddExisting(input) => {
                let raw = input.read(cx).value().trim().to_string();
                let Some((repo, num)) = parse_issue_ref(&raw, &self.subject.repo) else {
                    self.sub_issue_error = Some("Enter an issue number like #42 or a GitHub issue URL.".into());
                    cx.notify();
                    return;
                };
                self.sub_issue_mode = None;
                self.sub_issue_error = None;
                self.pending_sub_issue = Some((repo.clone(), num));
                self.want(wants::issue(&repo, num), 60, cx);
                self.resolve_pending_sub_issue(cx);
                self.focus.clone().focus(window, cx);
                self.list.remeasure();
                cx.notify();
            }
            SubIssueMode::CreateNew(input) => {
                let title = input.read(cx).value().trim().to_string();
                if self.create_sub_issue(title, cx) {
                    self.sub_issue_mode = None;
                    self.sub_issue_error = None;
                    self.focus.clone().focus(window, cx);
                    self.list.remeasure();
                    cx.notify();
                }
            }
        }
    }

    /// One at a time: the page waits for the new issue before it ties it to this one.
    fn create_sub_issue(&mut self, title: String, cx: &mut Context<Self>) -> bool {
        if title.is_empty() || self.creating_sub_issue.is_some() {
            return false;
        }
        let action = Action::CreateIssue {
            repo: self.subject.repo.clone(),
            title,
            body: String::new(),
            labels: vec![],
            assignees: vec![],
            milestone: None,
            kind: None,
            projects: vec![],
        };
        self.creating_sub_issue = hub(cx).read(cx).engine.create(self.subject.account, action).ok();
        self.creating_sub_issue.is_some()
    }

    /// Makes a sub-issue of a task list item. One that only names an issue adds that one.
    /// The item stays in the text, so a second click leads to the sub-issue.
    fn convert_task(&mut self, on: Remark, index: usize, cx: &mut Context<Self>) {
        let Some(post) = self.model.post(on).filter(|post| post.tickable()) else { return };
        let Some(text) = render::tasks::task_text(&post.source, index) else { return };
        match parse_issue_ref(&text, &self.subject.repo) {
            Some((repo, number)) => self.tie_or_open(repo, number, cx),
            None => {
                let Subject { account, repo, number, .. } = self.subject.clone();
                let asked = hub(cx).read(cx).engine.convert_task(account, &repo, number, &text);
                if let Ok(Conversion::Done(made)) = asked {
                    self.tie_or_open(made.repo, made.number, cx);
                }
            }
        }
        cx.notify();
    }

    fn tie_or_open(&mut self, repo: String, number: u64, cx: &mut Context<Self>) {
        let is_it = |i: &Issue| i.number == number && repo_of(&i.repository_url).eq_ignore_ascii_case(&repo);
        if self.model.sub_issues.iter().any(is_it) {
            let (account, route) = (self.subject.account, Route::Issue { repo, number });
            return hub(cx).clone().update(cx, |hub, cx| hub.open(account, route, false, cx));
        }
        self.want(wants::issue(&repo, number), 60, cx);
        self.pending_sub_issue = Some((repo, number));
        self.resolve_pending_sub_issue(cx);
    }

    fn resolve_pending_sub_issue(&mut self, cx: &mut Context<Self>) {
        let Some((repo, num)) = self.pending_sub_issue.clone() else { return };
        let key = wants::issue(&repo, num).key();
        let issue: Option<Issue> = hub(cx).read(cx).store.page_as(self.subject.account, &key).ok().flatten();
        if let Some(issue) = issue
            && issue.id != 0
        {
            self.pending_sub_issue = None;
            self.act(Edit::AddSubIssue { id: issue.id }, cx);
        }
    }

    fn check_created_sub_issue(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.creating_sub_issue else { return };
        let store = hub(cx).read(cx).store.clone();
        if let Ok(Some(created)) = store.setting::<Created>(&format!("created:{id}")) {
            self.creating_sub_issue = None;
            self.pending_sub_issue = Some((created.repo.clone(), created.number));
            self.want(wants::issue(&created.repo, created.number), 0, cx);
            self.resolve_pending_sub_issue(cx);
        }
    }

    fn start_title(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.model.title().to_string();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(title));
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.finish_title(true, window, cx);
            }
        })
        .detach();
        self.new_title = Some(input);
        cx.notify();
    }

    fn finish_title(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.new_title.take() else { return };
        let title = input.read(cx).value().trim().to_string();
        if save && !title.is_empty() && title != self.model.title() {
            self.act(Edit::Title { title }, cx);
        }
        self.focus.clone().focus(window, cx);
        cx.notify();
    }

    fn retry(&mut self, entry: &OutboxEntry, cx: &mut Context<Self>) {
        if matches!(serde_json::from_str::<Action>(&entry.action), Ok(Action::Edit { edit: Edit::Revert { .. }, .. })) {
            self.reverting_id = Some(entry.id as u64);
        }
        let _ = hub(cx).read(cx).engine.retry(entry);
    }

    fn discard(&mut self, entry: &OutboxEntry, cx: &mut Context<Self>) {
        // Once the entry is gone, nothing says anymore that it was refused.
        self.subscribed = self.subscribed.map(|(id, on)| (id, on != (id == entry.id)));
        if self.rebased_head.as_ref().is_some_and(|(id, _)| *id == entry.id) {
            self.rebased_head = None;
        }
        let _ = hub(cx).read(cx).engine.discard(entry);
    }

    fn can_write(&self) -> bool {
        self.model.extra.can_write()
    }

    /// Whether the signed-in person can change the title, or close this.
    fn can_change(&self, cx: &App) -> bool {
        let mine = self.model.author().is_some_and(|a| a.id == self.subject.account);
        mine || self.can_write() || hub(cx).read(cx).account(self.subject.account).is_none()
    }

    pub(super) fn checkout_pull(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.subject.is_pull || self.checking_out {
            return;
        }
        let repo_slug = self.subject.repo.clone();
        let number = self.subject.number;
        let clone = hub(cx).read(cx).clone_of(&repo_slug).cloned();

        let Some(clone) = clone else {
            let repo_for_clone = repo_slug.clone();
            window.open_alert_dialog(cx, move |dialog, _, _| {
                let repo_for_clone = repo_for_clone.clone();
                dialog
                    .title(format!("Clone {repo_for_clone}?"))
                    .description("No local clone of this repository was found. Open the clone form to clone it now?")
                    .show_cancel(true)
                    .ok_text("Clone…")
                    .on_ok(move |_, _, cx| {
                        let url = format!("https://github.com/{repo_for_clone}.git");
                        hub(cx).clone().update(cx, |h, cx| {
                            h.clone_prefill = Some(url);
                            h.open(0, Route::Clones, false, cx);
                        });
                        true
                    })
            });
            return;
        };

        self.checking_out = true;
        self.checkout_error = None;
        cx.notify();

        let clone_path = clone.path.clone();
        let clone_name = clone.name.clone();
        let slug_bg = repo_slug.clone();
        let check = cx.background_spawn(async move {
            let repo = git::Repo::open(&clone_path)?;
            let status = repo.status()?;
            let remotes = repo.remotes().unwrap_or_default();
            let remote = remotes
                .iter()
                .find(|r| r.github.as_deref().is_some_and(|g| g.eq_ignore_ascii_case(&slug_bg)))
                .map(|r| r.name.clone())
                .unwrap_or_else(|| "origin".into());
            Ok::<_, git::GitError>((!status.files.is_empty(), remote))
        });

        cx.spawn_in(window, async move |this, cx| {
            let res = check.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok((dirty, remote)) => {
                    if dirty {
                        this.checking_out = false;
                        cx.notify();
                        let view = cx.weak_entity();
                        let path_for_ok = clone.path.clone();
                        window.open_alert_dialog(cx, move |dialog, _, _| {
                            let view = view.clone();
                            let path_for_ok = path_for_ok.clone();
                            let remote = remote.clone();
                            dialog
                                .title(format!("Uncommitted changes in {clone_name}"))
                                .description(format!(
                                    "Stash your uncommitted changes before checking out PR #{number}?"
                                ))
                                .show_cancel(true)
                                .ok_text("Stash & check out")
                                .on_ok(move |_, _, cx| {
                                    let path = path_for_ok.clone();
                                    let remote = remote.clone();
                                    let _ = view.update(cx, |this, cx| {
                                        this.run_checkout_pull(path, remote, number, true, cx);
                                    });
                                    true
                                })
                        });
                    } else {
                        this.run_checkout_pull(clone.path, remote, number, false, cx);
                    }
                }
                Err(err) => {
                    this.checking_out = false;
                    this.checkout_error = Some(describe_git_error(&err).0);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn run_checkout_pull(
        &mut self,
        path: std::path::PathBuf,
        remote: String,
        number: u64,
        stash_first: bool,
        cx: &mut Context<Self>,
    ) {
        self.checking_out = true;
        self.checkout_error = None;
        cx.notify();
        let open_path = path.clone();
        let head =
            self.model.pull.as_ref().map(|pull| &pull.head).filter(|head| {
                head.repo.as_ref().is_some_and(|r| r.full_name.eq_ignore_ascii_case(&self.subject.repo))
            });
        let head = head.map(|head| head.name.clone()).filter(|name| !name.is_empty());
        let work = cx.background_spawn(async move {
            let repo = git::Repo::open(&path)?;
            if stash_first {
                repo.stash(Some(&format!("Before checkout PR #{number}")), true)?;
            }
            repo.checkout_pull(&remote, number, head.as_deref())?;
            Ok::<_, git::GitError>(())
        });
        cx.spawn(async move |this, cx| {
            let res = work.await;
            let _ = this.update(cx, |this, cx| {
                this.checking_out = false;
                match res {
                    Ok(()) => {
                        hub(cx).clone().update(cx, |h, cx| {
                            h.open(0, Route::Local { path: open_path }, false, cx);
                        });
                    }
                    Err(err) => {
                        this.checkout_error = Some(describe_git_error(&err).0);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn draft_key(subject: &Subject) -> String {
    format!("draft:{}:{}#{}", subject.account, subject.repo, subject.number)
}

/// Parses `#42`, `42`, `owner/repo#42`, or a GitHub issue URL into `(repo, number)`.
fn parse_issue_ref(raw: &str, default_repo: &str) -> Option<(String, u64)> {
    let s = raw.trim();
    if let Some(Route::Issue { repo, number }) = Route::from_url(s).map(|r| r.split().0) {
        return Some((repo, number));
    }
    if let Ok(num) = s.strip_prefix('#').unwrap_or(s).parse::<u64>() {
        return Some((default_repo.to_string(), num));
    }
    if let Some((repo, n)) = s.split_once('#')
        && repo.split('/').count() == 2
        && let Ok(num) = n.parse::<u64>()
    {
        return Some((repo.to_string(), num));
    }
    None
}

impl Focusable for ThreadPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for ThreadPage {
    fn tab_hint(&self, cx: &App) -> SharedString {
        let state = match self.model.state() {
            ItemState::Unknown => return self.title(cx),
            ItemState::Open => "Open",
            ItemState::Closed => "Closed",
            ItemState::Draft => "Draft",
            ItemState::Merged => "Merged",
            ItemState::NotPlanned => "Closed as not planned",
        };
        format!("{} · {state}", self.title(cx)).into()
    }

    fn route(&self) -> Option<Route> {
        let Subject { repo, number, is_pull, .. } = self.subject.clone();
        Some(if is_pull { Route::Pull { repo, number, tab: self.tab } } else { Route::Issue { repo, number } })
    }

    fn go(&mut self, route: &Route, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match (route, self.route()) {
            (Route::Pull { tab, .. }, Some(here)) if route.same_page(&here) => {
                self.set_tab(*tab, window, cx);
                true
            }
            _ => false,
        }
    }

    fn actions(&self, cx: &mut Context<Self>) -> Vec<crate::PageAction> {
        self.page_actions(cx)
    }

    fn point(&mut self, mark: Mark, window: &mut Window, cx: &mut Context<Self>) {
        self.set_tab(Tab::Conversation, window, cx);
        self.aim_at(mark, cx);
    }

    fn scroll_top(&self, _: &App) -> Option<Pixels> {
        match self.tab {
            Tab::Conversation => Some(crate::bits::list_scroll_top(&self.list)),
            Tab::Commits | Tab::Checks => Some((-self.scroll.offset().y).max(px(0.))),
            Tab::Files => None,
        }
    }

    fn title(&self, _: &App) -> SharedString {
        match self.model.title() {
            "" => format!("{} #{}", self.subject.repo, self.subject.number).into(),
            title => format!("{title} #{}", self.subject.number).into(),
        }
    }

    fn pull_branch(&self) -> Option<&str> {
        let name = &self.model.pull.as_ref()?.head.name;
        (!name.is_empty()).then_some(name)
    }

    fn thread_subject(&self, _: &App) -> Option<SharedString> {
        match self.model.title() {
            "" => None,
            title => Some(title.into()),
        }
    }

    fn heading(&self, _: &App) -> SharedString {
        self.subject.repo.replace('/', " / ").into()
    }

    fn icon(&self, cx: &App) -> (Octicon, u32) {
        state_icon(self.subject.is_pull, self.model.state(), cx.palette())
    }
}

/// How an issue or pull request looks in lists and on tabs.
pub fn state_icon(is_pull: bool, state: ItemState, p: &ui::Palette) -> (Octicon, u32) {
    match (is_pull, state) {
        (true, ItemState::Merged) => (Octicon::GitMerge, p.fg_done),
        (true, ItemState::Closed) => (Octicon::GitPullRequestClosed, p.fg_closed),
        (true, ItemState::Draft) => (Octicon::GitPullRequestDraft, p.fg_muted),
        (true, ItemState::Unknown) => (Octicon::GitPullRequest, p.fg_muted),
        (true, _) => (Octicon::GitPullRequest, p.fg_open),
        (false, ItemState::Closed) => (Octicon::IssueClosed, p.fg_done),
        (false, ItemState::NotPlanned) => (Octicon::Skip, p.fg_muted),
        (false, ItemState::Unknown) => (Octicon::IssueOpened, p.fg_muted),
        (false, _) => (Octicon::IssueOpened, p.fg_open),
    }
}
