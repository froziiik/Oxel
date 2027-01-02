//! The inbox, laid out like github.com/notifications.

use std::{collections::HashSet, rc::Rc, time::Duration};

use gpui_kit::{prelude::*, *};
use settings::{GroupBy, Rule, Then};
use store::{Change, ItemState, OutboxEntry, Thread};
use sync::{Action, Health};
use ui::{
    ActiveLook, Button, ButtonVariants, DropdownMenu, Input, InputEvent, InputState, Octicon, Palette, PopupMenu,
    PopupMenuItem, Scrollbar, Tooltip, color, octicon, time,
};

use crate::{
    Gap, Page, Route, SettingsChanged, avatar,
    bits::{EMPTY_LIST, icon_button, list_box},
    cards::{self, Subject},
    hub,
    query::Query,
    route::{Mark, SecurityTab},
    rules::{self, Effect, REASONS, reason},
    seek::Sought,
    thread::peek::{ClosePeek, PeekDown, PeekUp, Peeking, TogglePeek},
};

mod focus;
mod invitations;
mod offers;
mod read;
mod why;

pub use focus::{Done as FocusDone, Focusing, Next as FocusNext, Snooze as FocusSnooze, Step as FocusStep, focus_bar};

gpui_kit::actions!(
    inbox,
    [
        Next,
        Previous,
        OpenThread,
        Done,
        MarkRead,
        Save,
        Unsubscribe,
        Mute,
        Focus,
        Snooze,
        UndoSnooze,
        Check,
        CheckAll,
        Search,
        Refresh
    ]
);

pub(crate) fn keys() -> Vec<crate::keys::Key> {
    use crate::keys::key;

    let list = Some("InboxList");
    let mut keys = vec![
        key("home", crate::keys::FirstRow, list, "First row", "Inbox"),
        key("end", crate::keys::LastRow, list, "Last loaded row", "Inbox"),
        key("j", Next, list, "Next thread", "Inbox"),
        key("down", Next, list, "Next thread", "Inbox"),
        key("k", Previous, list, "Previous thread", "Inbox"),
        key("up", Previous, list, "Previous thread", "Inbox"),
        key("enter", OpenThread, list, "Open thread", "Inbox"),
        key("o", OpenThread, list, "Open thread", "Inbox"),
        key("e", Done, list, "Mark as done", "Inbox"),
        key("shift-i", MarkRead, list, "Mark read", "Inbox"),
        key("s", Save, list, "Save", "Inbox"),
        key("shift-m", Unsubscribe, list, "Unsubscribe", "Inbox"),
        key("m", Mute, list, "Mute", "Inbox"),
        key("f", Focus, list, "Focus", "Inbox"),
        key("h", Snooze, list, "Snooze", "Inbox"),
        key("z", UndoSnooze, list, "Undo snooze", "Inbox"),
        key("x", Check, list, "Select thread", "Inbox"),
        key("cmd-a", CheckAll, list, "Select all threads", "Inbox"),
        key("/", Search, list, "Search", "Inbox"),
        key("cmd-f", Search, Some("Inbox"), "Search", "Inbox"),
        key("cmd-r", Refresh, Some("Inbox"), "Refresh", "Inbox"),
    ];
    let mut all = focus::keys();
    all.append(&mut keys);
    all
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Unread,
    Saved,
    Snoozed,
    /// Kept out of the inbox by a rule.
    Skipped,
    /// Muted by hand.
    Muted,
    Assigned,
    Participating,
    Mentioned,
    TeamMentioned,
    ReviewRequested,
}

/// How many filters there are.
const FILTERS: usize = 11;

impl Filter {
    const MAIN: [Self; 6] = [Self::All, Self::Unread, Self::Saved, Self::Snoozed, Self::Skipped, Self::Muted];
    const REASONS: [Self; 5] =
        [Self::Assigned, Self::Participating, Self::Mentioned, Self::TeamMentioned, Self::ReviewRequested];

    fn label(self) -> &'static str {
        match self {
            Self::All => "Inbox",
            Self::Unread => "Unread",
            Self::Saved => "Saved",
            Self::Snoozed => "Snoozed",
            Self::Skipped => "Skipped by rules",
            Self::Muted => "Muted",
            Self::Assigned => "Assigned",
            Self::Participating => "Participating",
            Self::Mentioned => "Mentioned",
            Self::TeamMentioned => "Team mentioned",
            Self::ReviewRequested => "Review requested",
        }
    }

    fn icon(self) -> Octicon {
        match self {
            Self::All => Octicon::Inbox,
            Self::Unread => Octicon::DotFill,
            Self::Saved => Octicon::Bookmark,
            Self::Snoozed => Octicon::Clock,
            Self::Skipped => Octicon::Filter,
            Self::Muted => Octicon::Mute,
            Self::Assigned => Octicon::Person,
            Self::Participating => Octicon::Comment,
            Self::Mentioned => Octicon::Mention,
            Self::TeamMentioned => Octicon::People,
            Self::ReviewRequested => Octicon::Eye,
        }
    }

    fn keeps(self, e: &Entry) -> bool {
        let t = &e.thread;
        match self {
            Self::Saved => return t.saved,
            Self::Muted => return t.muted,
            _ if t.muted => return false,
            Self::Snoozed => return e.snoozed,
            _ if e.snoozed => return false,
            Self::Skipped => return e.effect.skipped_by.is_some(),
            _ if e.effect.skipped_by.is_some() => return false,
            _ => {}
        }
        match self {
            Self::All => true,
            Self::Unread => e.unread(),
            Self::Saved | Self::Snoozed | Self::Skipped | Self::Muted => unreachable!("handled above"),
            Self::Assigned => t.reason == "assign",
            Self::Participating => !matches!(&*t.reason, "subscribed" | "ci_activity"),
            Self::Mentioned => t.reason == "mention",
            Self::TeamMentioned => t.reason == "team_mention",
            Self::ReviewRequested => t.reason == "review_requested",
        }
    }
}

const GROUPS: [(&str, &str, GroupBy); 4] = [
    ("Date", "date", GroupBy::Date),
    ("Repository", "repository", GroupBy::Repository),
    ("Reason", "reason", GroupBy::Reason),
    ("None", "none", GroupBy::None),
];

/// With a capital letter.
fn sentence(words: &str) -> String {
    let words = words.replace('_', " ");
    let mut letters = words.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// The icon and color github.com shows for a thread.
fn icon(t: &Thread, p: &Palette) -> (Octicon, u32) {
    match (&*t.kind, t.state) {
        ("PullRequest", ItemState::Merged) => (Octicon::GitMerge, p.fg_done),
        ("PullRequest", ItemState::Closed) => (Octicon::GitPullRequestClosed, p.fg_closed),
        ("PullRequest", ItemState::Draft) => (Octicon::GitPullRequestDraft, p.fg_muted),
        ("PullRequest", ItemState::Open) => (Octicon::GitPullRequest, p.fg_open),
        ("PullRequest", _) => (Octicon::GitPullRequest, p.fg_muted),
        ("Issue", ItemState::Closed) => (Octicon::IssueClosed, p.fg_done),
        ("Issue", ItemState::NotPlanned) => (Octicon::Skip, p.fg_muted),
        ("Issue", ItemState::Open) => (Octicon::IssueOpened, p.fg_open),
        ("Issue", _) => (Octicon::IssueOpened, p.fg_muted),
        // GitHub only says how a run ended in the title.
        ("CheckSuite", _) if t.title.contains("failed") => (Octicon::X, p.fg_danger),
        ("CheckSuite", _) if t.title.contains("succeeded") => (Octicon::Check, p.fg_success),
        ("CheckSuite", _) if t.title.contains("cancelled") => (Octicon::Stop, p.fg_muted),
        ("CheckSuite", _) => (Octicon::Play, p.fg_muted),
        ("Release", _) => (Octicon::Tag, p.fg_muted),
        ("Discussion", _) => (Octicon::CommentDiscussion, p.fg_muted),
        ("Commit", _) => (Octicon::GitCommit, p.fg_muted),
        ("RepositoryInvitation", _) => (Octicon::Mail, p.fg_muted),
        (kind, _) if kind.contains("Vulnerability") || kind.contains("Dependabot") => (Octicon::Alert, p.fg_attention),
        _ => (Octicon::Bell, p.fg_muted),
    }
}

/// Where a thread leads: a page in Oxel, or an address for the browser.
fn target(t: &Thread) -> Result<Route, (String, Gap)> {
    let repo = t.repo.clone();
    let id = || t.subject_url.rsplit('/').next().unwrap_or_default().to_string();
    let seek = |repo, sought| Ok(Route::Seek { repo, sought });
    match (&*t.kind, t.number) {
        ("PullRequest", Some(number)) => Ok(at_newest(Route::pull(repo, number), t)),
        ("Issue", Some(number)) => Ok(at_newest(Route::Issue { repo, number }, t)),
        ("CheckSuite" | "WorkflowRun", _) => {
            seek(repo, Sought::Run { title: t.title.clone(), at: t.updated_at.clone() })
        }
        ("Release", _) => match id().parse() {
            Ok(id) => seek(repo, Sought::Release(id)),
            Err(_) => Ok(Route::Releases(repo)),
        },
        ("Commit", _) if t.subject_url.contains("/commits/") => Ok(Route::Commit { repo, sha: id() }),
        ("Discussion", Some(number)) => Ok(Route::Discussion { repo, number }),
        // GitHub only tells the title.
        ("Discussion", None) => seek(repo, Sought::Discussion(t.title.clone())),
        ("Gist", _) if t.subject_url.contains("/gists/") => {
            Ok(Route::Gist { owner: String::new(), id: id(), sha: None })
        }
        ("RepositoryInvitation", _) => Err((format!("https://github.com/{repo}/invitations"), Gap::Invitations)),
        (kind, _) if kind.contains("Vulnerability") || kind.contains("Dependabot") => {
            Ok(Route::security(repo, SecurityTab::Dependabot))
        }
        // The API has none of these any more.
        ("TeamDiscussion", _) => Err((format!("https://github.com/{repo}"), Gap::Notification)),
        _ => Ok(Route::Repo(repo)),
    }
}

/// The page of a thread, or the inbox if Oxel has none for it.
pub fn page_of(t: &Thread) -> Route {
    target(t).unwrap_or(Route::Inbox)
}

/// The conversation at its newest comment. It has none while only the description is there.
fn at_newest(page: Route, t: &Thread) -> Route {
    match Mark::from_api(&t.comment_url) {
        Some(mark) => page.at(mark),
        None => page,
    }
}

type Id = (u64, String);

/// A thread and what the user's rules do with it.
struct Entry {
    thread: Thread,
    effect: Effect,
    snoozed: bool,
}

impl Entry {
    fn unread(&self) -> bool {
        self.thread.unread && !self.effect.muted
    }
}

/// The actions offered for a rule made from a search.
const ACTIONS: [Then; 5] = [Then::Archive, Then::Highlight, Then::Alert, Then::Mute, Then::Snooze { hours: 24 }];

const TOOLBAR_HEIGHT: f32 = 48.;

fn row_height(compact: bool) -> f32 {
    if compact { 36. } else { 57. }
}

/// The first heading is right below the toolbar, so it needs less room above it.
fn heading_height(first: bool) -> f32 {
    if first { 42. } else { 54. }
}

#[derive(PartialEq, Eq)]
enum Row {
    Heading(SharedString),
    /// Index into `entries`.
    Thread(usize),
}

pub struct InboxView {
    entries: Vec<Entry>,
    rows: Rc<Vec<Row>>,
    /// Repositories with their thread counts, most threads first.
    repos: Vec<(String, usize)>,
    counts: [usize; FILTERS],
    filter: Filter,
    repo: Option<String>,
    search: Entity<InputState>,
    selected: Option<Id>,
    peek: Peeking,
    checked: HashSet<Id>,
    list: ListState,
    has_list_head: bool,
    focus: FocusHandle,
    undo: Option<Undo>,
    snooze_popup: Option<Entity<PopupMenu>>,
    /// Changes that GitHub refused, and what they were.
    refused: Vec<(OutboxEntry, String)>,
    invitations: invitations::Invitations,
}

/// What a thread was before it was snoozed or muted.
#[derive(Debug, Clone, Copy)]
enum Before {
    Snoozed(Option<u64>),
    Muted(bool),
}

/// What was just snoozed or muted, so that it can be taken back.
struct Undo {
    icon: Octicon,
    text: SharedString,
    before: Vec<(Id, Before)>,
    /// Takes the offer away again.
    _timer: Task<()>,
}

impl InboxView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Filter notifications"));
        cx.subscribe_in(&search, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => this.arrange(cx),
            InputEvent::PressEnter { .. } => this.focus.clone().focus(window, cx),
            _ => {}
        })
        .detach();
        let hub = hub(cx).clone();
        cx.subscribe(&hub, |this, _, change: &Change, cx| match change {
            Change::Inbox(_) | Change::Items(_) | Change::Accounts | Change::Outbox(_) => this.reload(cx),
            Change::Image(_) | Change::Status(_) => cx.notify(),
            Change::Page(_, key) if Self::is_invitations(key) => this.load_invitations(cx),
            _ => {}
        })
        .detach();
        cx.subscribe(&hub, |this, _, change: &Change, cx| match change {
            Change::Inbox(_) => this.fetch_invitations(true, false, cx),
            Change::Accounts => {
                this.load_invitations(cx);
                this.fetch_invitations(false, false, cx);
            }
            _ => {}
        })
        .detach();
        cx.subscribe(&hub, |this, _, _: &SettingsChanged, cx| this.reload(cx)).detach();
        // Snoozed threads come back by themselves.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(30)).await;
                let wake = |this: &mut Self, cx: &mut Context<Self>| {
                    if this.entries.iter().any(|e| e.snoozed || e.effect.skipped_by.is_some()) {
                        this.reload(cx);
                    }
                };
                if this.update(cx, wake).is_err() {
                    return;
                }
            }
        })
        .detach();
        let mut this = Self {
            entries: vec![],
            rows: Rc::default(),
            repos: vec![],
            counts: [0; FILTERS],
            filter: Filter::All,
            repo: None,
            search,
            selected: None,
            peek: Default::default(),
            checked: HashSet::new(),
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            has_list_head: false,
            focus: cx.focus_handle(),
            undo: None,
            snooze_popup: None,
            refused: vec![],
            invitations: Default::default(),
        };
        this.reload(cx);
        this.load_invitations(cx);
        this.fetch_invitations(false, false, cx);
        this.settle_invitations(cx);
        this
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let hub = hub(cx).read(cx);
        let now = time::now();
        let entry = |thread: Thread| Entry {
            effect: rules::effect(&hub.settings.rules, &thread, now),
            snoozed: thread.snoozed_until.is_some_and(|until| until as i64 > now),
            thread,
        };
        self.entries = hub.store.inbox(hub.scope).unwrap_or_default().into_iter().map(entry).collect();
        self.refused = read::refused(&hub.store, hub.scope, &self.entries);
        // The next ones show when these are put away.
        self.refused.truncate(3);
        self.arrange(cx);
    }

    /// Works out the rows from the threads, the filters and the grouping.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        let query = Query::parse(&self.search.read(cx).value());
        let all = Filter::MAIN.into_iter().chain(Filter::REASONS);
        self.counts = [0; FILTERS];
        for (slot, filter) in all.enumerate() {
            self.counts[slot] = self.entries.iter().filter(|e| filter.keeps(e)).count();
        }
        let mut repos: Vec<(String, usize)> = vec![];
        for t in self.entries.iter().filter(|e| self.filter.keeps(e)).map(|e| &e.thread) {
            match repos.iter_mut().find(|(r, _)| *r == t.repo) {
                Some((_, n)) => *n += 1,
                None => repos.push((t.repo.clone(), 1)),
            }
        }
        repos.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        self.repos = repos;

        let mut shown: Vec<usize> = (0..self.entries.len())
            .filter(|&i| {
                let e = &self.entries[i];
                self.filter.keeps(e)
                    && self.repo.as_ref().is_none_or(|r| *r == e.thread.repo)
                    && query.matches(&e.thread, &e.effect)
            })
            .collect();
        let group = hub(cx).read(cx).settings.inbox.group_by;
        let (now, offset) = (time::now(), time::local_offset());
        // A rule's own groups come first, however the rest is grouped.
        let own: Vec<&str> = hub(cx)
            .read(cx)
            .settings
            .rules
            .iter()
            .filter_map(|r| if let Then::Group(name) = &r.then { Some(&**name) } else { None })
            .collect();
        let grouped = shown.iter().any(|&i| self.entries[i].effect.group.is_some());
        let heading = |e: &Entry| -> SharedString {
            let t = &e.thread;
            match group {
                _ if e.effect.group.is_some() => e.effect.group.clone().unwrap_or_default().into(),
                GroupBy::Reason => sentence(reason(&t.reason)).into(),
                GroupBy::None if grouped => "Everything else".into(),
                GroupBy::Date => time::day_group(&t.updated_at, now, offset).into(),
                GroupBy::Repository => t.repo.clone().into(),
                GroupBy::None => SharedString::default(),
            }
        };
        if group == GroupBy::Repository {
            let place = |repo: &str| self.entries.iter().position(|e| e.thread.repo == repo);
            shown.sort_by_key(|&i| (place(&self.entries[i].thread.repo), i));
        }
        if group == GroupBy::Reason {
            let place = |why: &str| REASONS.iter().position(|r| r.0 == why).unwrap_or(REASONS.len());
            shown.sort_by_key(|&i| {
                let why = &*self.entries[i].thread.reason;
                (place(why), why, i)
            });
        }
        shown.sort_by_key(|&i| match &self.entries[i].effect.group {
            Some(name) => own.iter().position(|o| o == name).unwrap_or(own.len()),
            None => own.len() + 1,
        });
        let mut rows = Vec::with_capacity(shown.len() + 8);
        let mut last = (false, SharedString::default());
        for i in shown {
            // A group may have the name of a day or a repository.
            let next = (self.entries[i].effect.group.is_some(), heading(&self.entries[i]));
            if next != last {
                rows.push(Row::Heading(next.1.clone()));
                last = next;
            }
            rows.push(Row::Thread(i));
        }
        let head = usize::from(self.has_list_head);
        if *self.rows != rows {
            let same = self.rows.iter().zip(&rows).take_while(|(a, b)| a == b).count();
            let max_tail = self.rows.len().min(rows.len()) - same;
            let tail = self.rows.iter().rev().zip(rows.iter().rev()).take(max_tail).take_while(|(a, b)| a == b).count();
            let old_len = self.rows.len();
            let new_len = rows.len();
            self.rows = Rc::new(rows);
            self.list.splice(head + same..head + old_len - tail, new_len - same - tail);
        }
        let entries = &self.entries;
        self.checked.retain(|id| entries.iter().any(|e| e.thread.account == id.0 && e.thread.id == id.1));
        cx.notify();
    }

    fn shown(&self) -> impl Iterator<Item = (usize, &Thread)> {
        self.rows.iter().enumerate().filter_map(|(row, r)| match r {
            Row::Thread(i) => Some((row, &self.entries[*i].thread)),
            Row::Heading(_) => None,
        })
    }

    fn selected_position(&self) -> Option<usize> {
        let id = self.selected.as_ref()?;
        self.shown().position(|(_, t)| t.account == id.0 && t.id == id.1)
    }

    /// The account and the page of the selected thread. No page for what only the browser shows.
    fn selected_place(&self) -> Option<(u64, Option<Route>)> {
        let (_, thread) = self.shown().nth(self.selected_position()?)?;
        Some((thread.account, target(thread).ok()))
    }

    fn step(&mut self, by: crate::keys::Movement, cx: &mut Context<Self>) {
        let shown: Vec<(usize, Id)> = self.shown().map(|(row, t)| (row, (t.account, t.id.clone()))).collect();
        let Some(next) = by.index(self.selected_position(), shown.len()) else { return };
        let (row, id) = shown[next].clone();
        if let Some(Ok(route)) = self.shown().nth(next).map(|(_, t)| target(t)) {
            hub(cx).clone().update(cx, |hub, cx| hub.preload(id.0, &route, cx));
        }
        self.selected = Some(id);
        if let Some((account, route)) = self.selected_place() {
            self.peek.follow(account, route, cx);
        }
        // Keep the heading above the first thread in view.
        let off = usize::from(self.has_list_head);
        self.list.scroll_to_reveal_item(if next == 0 { 0 } else { row + off });
        cx.notify();
    }

    fn set_filter(&mut self, filter: Filter, repo: Option<String>, cx: &mut Context<Self>) {
        self.filter = filter;
        self.repo = repo;
        self.selected = None;
        self.checked.clear();
        self.list.scroll_to(ListOffset::default());
        self.arrange(cx);
    }

    /// The checked threads, or the selected one when none are.
    fn targets(&self) -> Vec<Thread> {
        let is = |t: &Thread, id: &Id| t.account == id.0 && t.id == id.1;
        let shown = self.shown().map(|(_, t)| t);
        if self.checked.is_empty() {
            shown.filter(|t| self.selected.as_ref().is_some_and(|id| is(t, id))).cloned().collect()
        } else {
            shown.filter(|t| self.checked.iter().any(|id| is(t, id))).cloned().collect()
        }
    }

    fn act(&mut self, threads: &[Thread], action: impl Fn(&Thread) -> Option<Action>, cx: &mut Context<Self>) {
        let engine = hub(cx).read(cx).engine.clone();
        for t in threads {
            if let Some(action) = action(t) {
                let _ = engine.act(t.account, action);
            }
        }
        self.checked.clear();
    }

    /// Lands on a neighbor of threads that are about to leave the list, so the same key can be
    /// pressed again.
    fn step_off(&mut self, threads: &[Thread]) {
        let Some(at) = self.selected_position() else { return };
        let stays = |t: &&Thread| !threads.iter().any(|gone| gone.account == t.account && gone.id == t.id);
        let shown: Vec<&Thread> = self.shown().map(|(_, t)| t).collect();
        let (above, below) = shown.split_at(at);
        let next = below.iter().copied().find(stays).or(above.iter().rev().copied().find(stays));
        self.selected = next.map(|t| (t.account, t.id.clone()));
    }

    fn mark_done(&mut self, threads: &[Thread], cx: &mut Context<Self>) {
        self.step_off(threads);
        self.act(threads, |t| Some(Action::MarkDone { thread: t.id.clone() }), cx);
    }

    fn mark_read(&mut self, threads: &[Thread], cx: &mut Context<Self>) {
        self.act(threads, |t| t.unread.then(|| Action::MarkRead { thread: t.id.clone() }), cx);
    }

    fn save(&mut self, threads: &[Thread], cx: &mut Context<Self>) {
        let store = hub(cx).read(cx).store.clone();
        for t in threads {
            let _ = store.set_saved(t.account, &t.id, !t.saved);
        }
    }

    fn snooze(&mut self, threads: &[Thread], until: Option<i64>, cx: &mut Context<Self>) {
        if threads.is_empty() {
            return;
        }
        self.step_off(threads);
        let store = hub(cx).read(cx).store.clone();
        for t in threads {
            let _ = store.snooze(t.account, &t.id, until.map(|t| t as u64));
        }
        self.checked.clear();
        let Some(at) = until else {
            self.undo = None;
            return cx.notify();
        };
        let when = time::until(at, time::now(), time::local_offset());
        let text = match threads {
            [_] => format!("Snoozed until {when}"),
            _ => format!("{} threads snoozed until {when}", threads.len()),
        };
        let before = threads.iter().map(|t| ((t.account, t.id.clone()), Before::Snoozed(t.snoozed_until))).collect();
        self.offer_undo(text, before, cx);
    }

    /// Says what was just done, and takes it back on request.
    fn offer_undo(&mut self, text: String, before: Vec<(Id, Before)>, cx: &mut Context<Self>) {
        let icon = match before.first() {
            Some((_, Before::Muted(_))) => Octicon::Mute,
            _ => Octicon::Clock,
        };
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            let _ = this.update(cx, |this, cx| {
                this.undo = None;
                cx.notify();
            });
        });
        self.undo = Some(Undo { icon, text: text.into(), before, _timer: timer });
        cx.notify();
    }

    fn take_back(&mut self, cx: &mut Context<Self>) {
        let Some(undo) = self.undo.take() else { return };
        let store = hub(cx).read(cx).store.clone();
        for ((account, id), before) in &undo.before {
            let _ = match before {
                Before::Snoozed(until) => store.snooze(*account, id, *until),
                Before::Muted(muted) => store.set_muted(*account, id, *muted),
            };
        }
        self.selected = undo.before.into_iter().next().map(|(id, _)| id);
        cx.notify();
    }

    /// Says what was snoozed or muted, for a moment.
    fn undo_note(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = cx.palette();
        let Undo { icon, text, .. } = self.undo.as_ref()?;
        let undo = Button::new("undo-snooze").small().label("Undo").tooltip("Undo (z)");
        let note = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .pl(px(16.))
            .pr(px(8.))
            .py(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(color(p.overlay_border))
            .bg(color(p.overlay_bg))
            .shadow_lg()
            .occlude()
            .child(octicon(*icon, p.fg_muted))
            .child(text.clone())
            .child(undo.on_click(cx.listener(|this, _, _, cx| this.take_back(cx))));
        Some(div().absolute().bottom(px(32.)).left_0().right_0().flex().justify_center().child(note))
    }

    /// The times a thread can be put off until.
    fn snooze_menu(view: &WeakEntity<Self>, threads: &[Thread], mut menu: PopupMenu) -> PopupMenu {
        let (now, offset) = (time::now(), time::local_offset());
        let mut times = vec![
            ("In 3 hours", Some(now + 3 * 3600)),
            ("Tomorrow", Some(time::next_morning(now, offset, false))),
            ("Next week", Some(time::next_morning(now, offset, true))),
        ];
        if threads.iter().any(|t| t.snoozed_until.is_some_and(|until| until as i64 > now)) {
            times.push(("Bring back now", None));
        }
        for (name, at) in times {
            let (view, threads) = (view.clone(), threads.to_vec());
            let label = at.map_or(name.to_string(), |at| format!("{name} ({})", time::until(at, now, offset)));
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                let _ = view.update(cx, |this, cx| this.snooze(&threads, at, cx));
            }));
        }
        menu
    }

    /// Keeps the search as a filter, or turns it into a rule.
    fn keep_search(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let text = self.search.read(cx).value().trim().to_string();
        if text.is_empty() {
            return None;
        }
        let saved = hub(cx).read(cx).settings.filters.values().any(|q| *q == text);
        let when = Query::parse(&text).to_when();
        let caught = when.as_ref().map_or(0, |when| {
            let rule = Rule { name: String::new(), enabled: true, when: when.clone(), then: Then::Mute };
            self.entries.iter().filter(|e| rules::matches(&rule, &e.thread)).count()
        });
        let button = Button::new("keep-search").label("Save").dropdown_caret(true);
        Some(button.dropdown_menu(move |mut menu, _, _| {
            let (name, query) = (text.clone(), text.clone());
            menu = menu.item(PopupMenuItem::new("Save as a filter").disabled(saved).on_click(move |_, _, cx| {
                hub(cx).clone().update(cx, |hub, cx| hub.set(&["filters", &name], &*query, cx));
            }));
            menu = menu.separator();
            match &when {
                Err(why) => menu.item(PopupMenuItem::new(*why).disabled(true)),
                Ok(when) => {
                    let news = if caught == 1 { "notification" } else { "notifications" };
                    menu = menu.label(format!("Always, for these {caught} {news} and new ones:"));
                    for then in ACTIONS {
                        let rule = Rule { name: text.clone(), enabled: true, when: when.clone(), then };
                        menu = menu.item(PopupMenuItem::new(rules::action(&rule.then)).on_click(move |_, _, cx| {
                            hub(cx).clone().update(cx, |hub, cx| hub.change_settings(|file| file.add_rule(&rule), cx));
                        }));
                    }
                    menu
                }
            }
        }))
    }

    fn open(&mut self, t: &Thread, background: bool, cx: &mut Context<Self>) {
        self.selected = Some((t.account, t.id.clone()));
        match target(t) {
            _ if t.kind == "RepositoryInvitation" && self.point_at_invitation(t.account, &t.repo, &t.title) => {}
            Ok(route) => hub(cx).clone().update(cx, |hub, cx| hub.open(t.account, route, background, cx)),
            Err((url, gap)) => crate::leave(&url, gap, cx),
        }
        if hub(cx).read(cx).settings.inbox.mark_read_on_open {
            self.mark_read(std::slice::from_ref(t), cx);
        }
        cx.notify();
    }

    // Drawing

    fn nav_item(
        &self,
        id: impl Into<ElementId>,
        icon: Option<Octicon>,
        label: SharedString,
        count: usize,
        active: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let p = cx.palette();
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_selected(active)
            .relative()
            .h(px(32.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
            .when(active, |d| {
                d.bg(color(p.control_transparent_bg_selected)).font_weight(FontWeight::SEMIBOLD).child(
                    div()
                        .absolute()
                        .left(px(-8.))
                        .top(px(4.))
                        .w(px(4.))
                        .h(px(24.))
                        .rounded(px(6.))
                        .bg(color(p.border_accent_emphasis)),
                )
            })
            .children(icon.map(|i| octicon(i, if active { p.fg_default } else { p.fg_muted })))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .when(count > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(color(p.fg_muted))
                        .child(count.to_string()),
                )
            })
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let heading = |text: &'static str| {
            div()
                .px(px(8.))
                .pt(px(16.))
                .pb(px(4.))
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(p.fg_muted))
                .child(text)
        };
        let item = |slot: usize, filter: Filter, cx: &mut Context<Self>| {
            let active = self.filter == filter && self.repo.is_none();
            self.nav_item(("filter", slot), Some(filter.icon()), filter.label().into(), self.counts[slot], active, cx)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.clone().focus(window, cx);
                    this.set_filter(filter, None, cx);
                }))
        };
        // These only show up when there is something in them.
        let shows = |f: Filter, n: usize| {
            !matches!(f, Filter::Snoozed | Filter::Skipped | Filter::Muted) || n > 0 || self.filter == f
        };
        let mut main = vec![];
        for (i, f) in Filter::MAIN.into_iter().enumerate().filter(|&(i, f)| shows(f, self.counts[i])) {
            main.push(item(i, f, cx));
        }
        let first = Filter::MAIN.len();
        let reasons: Vec<_> = Filter::REASONS.into_iter().enumerate().map(|(i, f)| item(i + first, f, cx)).collect();
        let searched = self.search.read(cx).value();
        let filters = hub(cx).read(cx).settings.filters.clone();
        let own: Vec<_> = filters
            .into_iter()
            .enumerate()
            .map(|(i, (name, query))| {
                let active = *searched == *query;
                let parsed = Query::parse(&query);
                let n = self.entries.iter().filter(|e| Filter::All.keeps(e) && parsed.matches(&e.thread, &e.effect));
                let (n, tip) = (n.count(), query.clone());
                let row = self.nav_item(("own", i), Some(Octicon::Filter), name.clone().into(), n, active, cx);
                row.group("own-filter")
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let text = if active { String::new() } else { query.clone() };
                        this.search.update(cx, |s, cx| s.set_value(text, window, cx));
                        this.set_filter(Filter::All, None, cx);
                    }))
                    .child(
                        icon_button(("remove-own", i), Octicon::X, "Remove filter", cx.palette())
                            .size(px(20.))
                            .invisible()
                            .group_hover("own-filter", |s| s.visible())
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                hub(cx).clone().update(cx, |hub, cx| {
                                    hub.change_settings(|file| file.remove(&["filters", &name]), cx);
                                });
                            }),
                    )
            })
            .collect();
        let repos: Vec<_> = self
            .repos
            .iter()
            .enumerate()
            .map(|(i, (repo, n))| {
                let active = self.repo.as_ref() == Some(repo);
                let pick = (!active).then(|| repo.clone());
                self.nav_item(("repo", i), None, repo.clone().into(), *n, active, cx).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.focus.clone().focus(window, cx);
                        this.set_filter(this.filter, pick.clone(), cx);
                    },
                ))
            })
            .collect();
        div()
            .id("inbox-filters")
            .w(px(256.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .p(px(16.))
            .border_r_1()
            .border_color(color(p.border_default))
            .children(main)
            .child(heading("Filters"))
            .children(own)
            .children(reasons)
            .when(!repos.is_empty(), |d| d.child(heading("Repositories")))
            .children(repos)
    }

    fn checkbox(&self, id: impl Into<ElementId>, on: bool, label: &'static str, cx: &App) -> Stateful<Div> {
        let p = cx.palette();
        div()
            .id(id)
            .role(Role::CheckBox)
            .aria_label(label)
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .size(px(14.))
            .flex_none()
            .rounded(px(3.))
            .border_1()
            .cursor_pointer()
            .map(|d| match on {
                true => d
                    .bg(color(p.bg_accent_emphasis))
                    .border_color(color(p.border_accent_emphasis))
                    .child(octicon(Octicon::Check, p.fg_on_emphasis).size(px(12.))),
                false => d.bg(color(p.control_bg_rest)).border_color(color(p.border_emphasis)),
            })
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let total = self.shown().count();
        let picked = self.targets();
        let all = total > 0 && self.checked.len() == total;
        let bar = div()
            .h(px(TOOLBAR_HEIGHT))
            .flex_none()
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(12.))
            .bg(color(p.bg_muted))
            .border_b_1()
            .border_color(color(p.border_default))
            .child(
                self.checkbox("check-all", all, "Select all", cx)
                    .on_click(cx.listener(|this, _, _, cx| this.check_all(cx))),
            );
        if self.checked.is_empty() {
            let label = if self.repo.is_some() || self.filter != Filter::All || total != self.counts[0] {
                format!("{total} of {} notifications", self.counts[0].max(total))
            } else {
                if total == 1 { "1 notification".into() } else { format!("{total} notifications") }
            };
            return bar
                .child(div().flex_1().min_w_0().truncate().text_color(color(p.fg_muted)).child(label))
                .child(self.read_menu(cx));
        }
        bar.child(div().font_weight(FontWeight::SEMIBOLD).child(format!("{} selected", picked.len()))).children(
            Self::offers(&picked).into_iter().filter_map(|o| {
                use offers::What::*;
                let id = match o.what {
                    Done => "done-all",
                    Read => "read-all",
                    Save => "save-all",
                    Snooze => "snooze-all",
                    Mute => "mute-all",
                    Unsubscribe => return None,
                };
                let button = Button::new(id).small().label(o.name).icon(o.icon);
                let threads = picked.clone();
                if o.what == Snooze {
                    let view = cx.weak_entity();
                    return Some(
                        button
                            .dropdown_menu(move |menu, _, _| Self::snooze_menu(&view, &threads, menu))
                            .into_any_element(),
                    );
                }
                Some(
                    button
                        .on_click(cx.listener(move |this, _, w, cx| this.take(o, &threads, w, cx)))
                        .into_any_element(),
                )
            }),
        )
    }

    fn check_all(&mut self, cx: &mut Context<Self>) {
        let all: HashSet<Id> = self.shown().map(|(_, t)| (t.account, t.id.clone())).collect();
        self.checked = if self.checked.len() == all.len() { HashSet::new() } else { all };
        cx.notify();
    }

    fn toggle_check(&mut self, id: Id, cx: &mut Context<Self>) {
        if !self.checked.remove(&id) {
            self.checked.insert(id);
        }
        cx.notify();
    }

    fn thread_row(&self, index: usize, last: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let Entry { thread: t, effect, snoozed } = &self.entries[index];
        let unread = self.entries[index].unread();
        let id: Id = (t.account, t.id.clone());
        let selected = self.selected.as_ref() == Some(&id);
        let checked = self.checked.contains(&id);
        let (glyph, tint) = icon(t, p);
        let group = SharedString::from(format!("thread-{}-{}", t.account, t.id));
        let compact = cx.look().compact;
        let several = hub(cx).read(cx).accounts.len() > 1 && hub(cx).read(cx).scope.is_none();
        let owner = hub(cx).read(cx).account(t.account).map(|a| a.login.clone()).filter(|_| several);
        let place = match t.number {
            Some(n) => format!("{} #{n}", t.repo),
            None => t.repo.clone(),
        };
        let weight = if unread { FontWeight::SEMIBOLD } else { FontWeight::NORMAL };
        let place = div().text_size(px(12.)).line_height(px(18.)).text_color(color(p.fg_muted)).truncate().child(place);
        let hovered = target(t).ok();
        let title = div().truncate().font_weight(weight).child(ui::RichText::plain(
            ("inbox-title", t.id.parse::<usize>().unwrap_or(0)),
            0,
            t.title.clone(),
        ));
        let title = match hovered.as_ref().and_then(cards::of) {
            Some(subject @ Subject::Thread { .. }) => cards::pointed(title, t.account, subject),
            _ => title,
        };
        let said = format!(
            "{}{}, {}, {}, {}",
            if unread { "Unread: " } else { "" },
            t.title,
            t.repo,
            reason(&t.reason),
            time::ago(&t.updated_at, time::now())
        );
        let button = |name: &'static str, icon: Octicon, tip: &'static str| {
            div()
                .id(name)
                .role(Role::Button)
                .aria_label(tip)
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(color(p.control_transparent_bg_active)))
                .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                .child(octicon(icon, p.fg_muted))
        };
        let view = cx.weak_entity();
        let on = |act: fn(&mut Self, &[Thread], &mut Context<Self>)| {
            let (t, view) = (t.clone(), view.clone());
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                let _ = view.update(cx, |this, cx| act(this, std::slice::from_ref(&t), cx));
            }
        };
        let actions = div()
            .absolute()
            .right(px(12.))
            .top_0()
            .bottom_0()
            .flex()
            .items_center()
            .gap(px(2.))
            .invisible()
            .group_hover(group.clone(), |s| s.visible())
            .when(selected, |d| d.visible())
            .children(Self::offers(std::slice::from_ref(t)).into_iter().filter_map(|o| {
                use offers::What::*;
                let act: fn(&mut Self, &[Thread], &mut Context<Self>) = match o.what {
                    Done => Self::mark_done,
                    Read => Self::mark_read,
                    Save => Self::save,
                    Unsubscribe => Self::unsubscribe,
                    Mute => return None,
                    Snooze => {
                        let (t, view) = (t.clone(), view.clone());
                        return Some(
                            div()
                                .id("snooze")
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .child(
                                    Button::new("snooze-menu")
                                        .ghost()
                                        .small()
                                        .icon(o.icon)
                                        .tooltip(o.name)
                                        .dropdown_menu(move |menu, _, _| {
                                            Self::snooze_menu(&view, std::slice::from_ref(&t), menu)
                                        }),
                                )
                                .into_any_element(),
                        );
                    }
                };
                Some(button(o.id, o.icon, o.name).on_click(on(act)).into_any_element())
            }))
            .child(self.more_menu(t, cx));
        // Why it is in this list, in one or two words.
        let why = match (&effect.skipped_by, t.snoozed_until) {
            _ if t.muted => "muted".into(),
            (_, Some(until)) if *snoozed => time::until(until as i64, time::now(), time::local_offset()),
            (Some(rule), _) => rule.clone(),
            _ if effect.muted => "muted".into(),
            _ => reason(&t.reason).into(),
        };
        let meta = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(16.))
            .text_size(px(12.))
            .text_color(color(p.fg_muted))
            .group_hover(group.clone(), |s| s.invisible())
            .when(selected, |d| d.invisible())
            .when(t.saved, |d| d.child(octicon(Octicon::BookmarkFill, p.fg_accent)))
            .children(owner.map(|o| div().child(o)))
            .child(avatar(t.account, &t.avatar_url, 20., cx))
            .child(div().w(px(110.)).truncate().child(why))
            .child(
                div()
                    .w(px(time::column(90.)))
                    .truncate()
                    .text_right()
                    .child(time::timestamp(&t.updated_at, time::now())),
            );
        let (open, check) = (t.clone(), id.clone());
        let account = t.account;
        div()
            .id(group.clone())
            .group(group)
            .role(Role::ListItem)
            .aria_label(said)
            .aria_selected(selected)
            .relative()
            .w_full()
            .h(px(row_height(compact)))
            .pl(px(16.))
            .pr(px(16.))
            .flex()
            .items_center()
            .gap(px(12.))
            .when(!last, |d| d.border_b_1().border_color(color(p.border_muted)))
            .bg(color(if unread { p.bg_default } else { p.bg_muted }))
            .when(effect.highlighted, |d| {
                let bar = div().absolute().left_0().top_0().bottom_0().w(px(4.));
                d.bg(color(p.bg_attention_muted)).child(bar.bg(color(p.border_attention_emphasis)))
            })
            .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
            .when(checked, |d| d.bg(color(p.bg_accent_muted)))
            .when(selected, |d| {
                d.child(div().absolute().left_0().top_0().bottom_0().w(px(2.)).bg(color(p.border_accent_emphasis)))
            })
            .cursor_pointer()
            .on_hover(move |over, _, cx| {
                if let (true, Some(route)) = (*over, &hovered) {
                    hub(cx).clone().update(cx, |hub, cx| hub.preload(account, route, cx));
                }
            })
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                this.focus.clone().focus(window, cx);
                this.open(&open, e.modifiers().secondary(cx), cx);
            }))
            .child(self.checkbox("check", checked, "Select", cx).on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_check(check.clone(), cx);
            })))
            .child(div().size(px(8.)).flex_none().rounded_full().when(unread, |d| d.bg(color(p.bg_accent_emphasis))))
            .child(octicon(glyph, tint))
            .child(if compact {
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(place.flex_none().max_w(px(240.)))
                    .child(title)
            } else {
                div().flex_1().min_w_0().flex().flex_col().child(place).child(title)
            })
            .child(meta)
            .child(actions)
            .into_any_element()
    }

    fn unsubscribe(&mut self, threads: &[Thread], cx: &mut Context<Self>) {
        self.act(threads, |t| Some(Action::Unsubscribe { thread: t.id.clone() }), cx);
        self.mark_done(threads, cx);
    }

    fn row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        match self.rows.get(index) {
            Some(Row::Thread(i)) => self.thread_row(*i, index + 1 == self.rows.len(), cx),
            Some(Row::Heading(name)) => div()
                .w_full()
                .h(px(heading_height(index == 0)))
                .px(px(16.))
                .pb(px(8.))
                .flex()
                .items_end()
                .border_b_1()
                .border_color(color(p.border_default))
                .font_weight(FontWeight::SEMIBOLD)
                .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                .children(self.read_group(index, name, cx))
                .into_any_element(),
            None => Empty.into_any_element(),
        }
    }

    /// How tall the toolbar and everything below it is.
    fn height(&self, cx: &App) -> f32 {
        let thread = row_height(cx.look().compact);
        let rows = self.rows.iter().enumerate().map(|(index, row)| match row {
            Row::Thread(_) => thread,
            Row::Heading(_) => heading_height(index == 0),
        });
        TOOLBAR_HEIGHT + if self.rows.is_empty() { EMPTY_LIST } else { rows.sum() }
    }

    fn empty(&self, cx: &App) -> impl IntoElement {
        let p = cx.palette();
        let hub = hub(cx).read(cx);
        let status = hub.main_account().map(|a| hub.engine.status(a.id)).unwrap_or_default();
        let (title, detail) = if !self.entries.is_empty() {
            ("No matches", "No notification fits these filters.")
        } else if status.synced_at.is_some() {
            ("All caught up!", "New notifications will show up here.")
        } else if status.health == Health::Offline {
            ("You're offline", "Your inbox will load once you're back online.")
        } else {
            ("Loading your inbox", "This only takes a moment the first time.")
        };
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .child(div().text_size(px(20.)).line_height(px(28.)).font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().text_color(color(p.fg_muted)).child(detail))
    }
}

impl Focusable for InboxView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for InboxView {
    fn actions(&self, cx: &mut Context<Self>) -> Vec<crate::PageAction> {
        self.page_actions(cx)
    }

    fn heading(&self, _: &App) -> SharedString {
        "Notifications".into()
    }
    fn scroll_top(&self, _: &App) -> Option<Pixels> {
        Some(crate::bits::list_scroll_top(&self.list))
    }

    fn title(&self, _: &App) -> SharedString {
        "Inbox".into()
    }
    fn count(&self, _: &App) -> usize {
        self.entries.iter().filter(|e| Filter::Unread.keeps(e)).count()
    }
    fn icon(&self, cx: &App) -> (Octicon, u32) {
        (Octicon::Inbox, cx.palette().fg_muted)
    }
}

impl Render for InboxView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // GUI builds on Windows may have no stdout. Signal only after a populated frame.
        static SMOKE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
            std::env::var("OXEL_TIMING").as_deref() == Ok("smoke")
                && std::env::var("OXEL_GITHUB").as_deref() == Ok("http://127.0.0.1:4810")
                && std::env::var_os("OXEL_HOME").is_some()
        });
        if *SMOKE && self.rows.iter().any(|row| matches!(row, Row::Thread(_))) {
            let marker = hub(cx).read(cx).engine.home().join("inbox.ready");
            window.on_next_frame(move |_, _| {
                let _ = std::fs::File::create_new(marker);
            });
        }
        let p = cx.palette();
        let page_mode = crate::bits::lists_as_page(cx) && !self.rows.is_empty() && self.checked.is_empty();
        crate::bits::sync_list_head(&self.list, &mut self.has_list_head, page_mode);
        let view = cx.entity();
        let head_flag = self.has_list_head;
        let total_rows = self.rows.len();
        let group = hub(cx).read(cx).settings.inbox.group_by;
        let search_bar = move |this: &Self, cx: &mut Context<Self>| {
            let p = cx.palette();
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div().flex_1().child(
                        Input::new(&this.search)
                            .prefix(octicon(Octicon::Search, p.fg_muted))
                            .aria_label("Filter notifications")
                            .cleanable(true),
                    ),
                )
                .when(
                    this.repo.is_some() || this.filter != Filter::All || !this.search.read(cx).value().is_empty(),
                    |d| {
                        d.child(
                            Button::new("clear-all-filters")
                                .ghost()
                                .icon(Octicon::FilterRemove)
                                .accessibility_label("Clear all filters")
                                .tooltip("Clear all filters")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.search.update(cx, |s, cx| s.set_value("", window, cx));
                                    this.set_filter(Filter::All, None, cx);
                                })),
                        )
                    },
                )
                .children(this.keep_search(cx))
                .child(
                    Button::new("group")
                        .label(format!("Group by: {}", GROUPS.iter().find(|g| g.2 == group).map_or("", |g| g.0)))
                        .dropdown_caret(true)
                        .dropdown_menu(move |menu, _, _| {
                            GROUPS.iter().fold(menu, |menu, (label, key, it)| {
                                menu.item(PopupMenuItem::new(*label).checked(*it == group).on_click(move |_, _, cx| {
                                    let hub = hub(cx).clone();
                                    hub.update(cx, |hub, cx| hub.set(&["inbox", "group_by"], *key, cx));
                                }))
                            })
                        }),
                )
                .child(this.focus_button(cx))
        };
        let rows = list(self.list.clone(), move |i, _, cx| {
            view.update(cx, |this, cx| {
                if head_flag {
                    if i == 0 {
                        let p = cx.palette();
                        return div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .p(px(16.))
                            .pb(px(0.))
                            .gap(px(16.))
                            .child(search_bar(this, cx))
                            .children(crate::refused::banners(&this.refused, cx).map(|b| b.flex_none()))
                            .children(this.invitation_cards(cx))
                            .child(
                                div()
                                    .w_full()
                                    .rounded_t(px(6.))
                                    .border_t_1()
                                    .border_x_1()
                                    .border_color(color(p.border_default))
                                    .overflow_hidden()
                                    .child(this.toolbar(cx)),
                            )
                            .into_any_element();
                    }
                    let idx = i - 1;
                    let last = idx + 1 == total_rows;
                    let p = cx.palette();
                    let row = this.row(idx, cx);
                    return div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .px(px(16.))
                        .when(last, |d| d.pb(px(16.)))
                        .child(crate::bits::list_frame_row(false, last, p).overflow_hidden().child(row))
                        .into_any_element();
                }
                this.row(i, cx)
            })
        })
        .size_full();
        div()
            .relative()
            .size_full()
            .flex()
            .key_context("Inbox")
            .on_action(cx.listener(|this, _: &Search, window, cx| {
                this.search.read(cx).focus_handle(cx).focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                this.fetch_invitations(true, true, cx);
                let hub = hub(cx).read(cx);
                hub.accounts.iter().for_each(|a| hub.engine.refresh(a.id));
            }))
            .child(self.sidebar(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .when(!page_mode, |d| d.p(px(16.)).gap(px(16.)))
                    .flex()
                    .flex_col()
                    .when(!page_mode, |d| {
                        d.child(search_bar(self, cx))
                            .children(crate::refused::banners(&self.refused, cx).map(|b| b.flex_none()))
                            .children(self.invitation_cards(cx))
                    })
                    .child(
                        if page_mode {
                            div().flex_1().min_h_0().flex().flex_col()
                        } else {
                            list_box(self.height(cx), p).child(self.toolbar(cx))
                        }
                        .child(
                            div()
                                .id("inbox-list")
                                .role(Role::List)
                                .aria_label("Notifications")
                                .key_context("InboxList")
                                .track_focus(&self.focus)
                                .on_action(cx.listener(|this, _: &TogglePeek, window, cx| {
                                    if !this.focus.is_focused(window) {
                                        return cx.propagate();
                                    }
                                    if this.selected_position().is_none() && !this.peek.is_open() {
                                        this.step(crate::keys::Movement::Step(1), cx);
                                    }
                                    let at = this.selected_place();
                                    this.peek.toggle(at, cx);
                                    cx.notify();
                                }))
                                .on_action(cx.listener(|this, _: &ClosePeek, _, cx| match this.peek.close() {
                                    true => cx.notify(),
                                    false => cx.propagate(),
                                }))
                                .on_action(cx.listener(|this, _: &PeekDown, _, cx| {
                                    if !this.peek.scroll(true, cx) {
                                        cx.propagate();
                                    }
                                }))
                                .on_action(cx.listener(|this, _: &PeekUp, _, cx| {
                                    if !this.peek.scroll(false, cx) {
                                        cx.propagate();
                                    }
                                }))
                                .on_action(cx.listener(|this, _: &crate::keys::FirstRow, _, cx| {
                                    this.step(crate::keys::Movement::First, cx)
                                }))
                                .on_action(cx.listener(|this, _: &crate::keys::LastRow, _, cx| {
                                    this.step(crate::keys::Movement::Last, cx)
                                }))
                                .on_action(
                                    cx.listener(|this, _: &Next, _, cx| this.step(crate::keys::Movement::Step(1), cx)),
                                )
                                .on_action(cx.listener(|this, _: &Previous, _, cx| {
                                    this.step(crate::keys::Movement::Step(-1), cx)
                                }))
                                .on_action(cx.listener(|this, _: &OpenThread, _, cx| {
                                    let id = this.selected.clone();
                                    let found = this
                                        .entries
                                        .iter()
                                        .map(|e| &e.thread)
                                        .find(|t| id.as_ref().is_some_and(|id| t.account == id.0 && t.id == id.1))
                                        .cloned();
                                    if let Some(t) = found {
                                        this.open(&t, false, cx);
                                    }
                                }))
                                .on_action(cx.listener(|this, _: &Done, _, cx| {
                                    let threads = this.targets();
                                    this.mark_done(&threads, cx);
                                }))
                                .on_action(cx.listener(|this, _: &MarkRead, _, cx| {
                                    let threads = this.targets();
                                    this.mark_read(&threads, cx);
                                }))
                                .on_action(cx.listener(|this, _: &Save, _, cx| {
                                    let threads = this.targets();
                                    this.save(&threads, cx);
                                }))
                                .on_action(cx.listener(|this, _: &Unsubscribe, _, cx| {
                                    let threads = this.targets();
                                    this.unsubscribe(&threads, cx);
                                }))
                                .on_action(cx.listener(|this, _: &Focus, _, cx| this.start_focus(cx)))
                                .on_action(cx.listener(|this, _: &Mute, _, cx| {
                                    let threads = this.targets();
                                    this.toggle_mute(&threads, cx);
                                }))
                                .on_action(cx.listener(|this, _: &Snooze, _, cx| {
                                    let threads = this.targets();
                                    let at = time::next_morning(time::now(), time::local_offset(), false);
                                    this.snooze(&threads, Some(at), cx);
                                }))
                                .on_action(cx.listener(|this, _: &UndoSnooze, _, cx| this.take_back(cx)))
                                .on_action(cx.listener(|this, _: &Check, _, cx| {
                                    if let Some(id) = this.selected.clone() {
                                        this.toggle_check(id, cx);
                                    }
                                }))
                                .on_action(cx.listener(|this, _: &CheckAll, _, cx| this.check_all(cx)))
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .flex()
                                .flex_col()
                                .map(|d| {
                                    if self.rows.is_empty() {
                                        d.child(self.empty(cx))
                                    } else {
                                        d.child(rows).child(Scrollbar::vertical(&self.list))
                                    }
                                }),
                        ),
                    )
                    .children(self.undo_note(cx)),
            )
            .children(self.peek.view())
            .children(
                self.snooze_popup.clone().map(|menu| {
                    deferred(div().absolute().top(px(72.)).left(relative(0.4)).child(menu)).with_priority(2)
                }),
            )
    }
}

#[cfg(test)]
impl InboxView {
    pub(crate) fn peek(&self) -> Option<Entity<crate::thread::peek::Peek>> {
        self.peek.view()
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    #[test]
    fn a_comment_on_a_commit_leads_to_the_commit() {
        let about = |url: &str| super::Thread {
            repo: "acme/rocket".into(),
            kind: "Commit".into(),
            subject_url: url.into(),
            ..Default::default()
        };
        let there = super::target(&about("https://api.github.com/repos/acme/rocket/commits/a1b2c3d"));
        assert_eq!(there.ok(), Some(super::Route::Commit { repo: "acme/rocket".into(), sha: "a1b2c3d".into() }));
        assert_eq!(super::target(&about("")).ok(), Some(super::Route::Repo("acme/rocket".into())));
    }

    #[test]
    fn every_kind_has_a_page() {
        use super::{Mark, Route, Sought};
        let there = |kind: &str, number, url: &str, comment: &str| {
            let api = |path: &str| format!("https://api.github.com/{path}");
            super::target(&super::Thread {
                repo: "o/r".into(),
                kind: kind.into(),
                number,
                title: "Words".into(),
                subject_url: api(url),
                comment_url: api(comment),
                ..Default::default()
            })
            .ok()
        };
        let pull = Route::pull("o/r", 5);
        assert_eq!(there("PullRequest", Some(5), "repos/o/r/pulls/5", "repos/o/r/pulls/5"), Some(pull.clone()));
        let newest = there("PullRequest", Some(5), "repos/o/r/pulls/5", "repos/o/r/issues/comments/8");
        assert_eq!(newest, Some(pull.at(Mark::Comment(8))));
        let seek = |sought| Some(Route::Seek { repo: "o/r".into(), sought });
        assert_eq!(there("Discussion", None, "", ""), seek(Sought::Discussion("Words".into())));
        assert_eq!(there("Release", None, "repos/o/r/releases/9", ""), seek(Sought::Release(9)));
        let gist = Route::Gist { owner: String::new(), id: "ab12".into(), sha: None };
        assert_eq!(there("Gist", None, "gists/ab12", ""), Some(gist));
        for kind in ["RepositoryVulnerabilityAlert", "RepositoryDependabotAlertsThread", "WorkflowRun", "NewKind"] {
            assert!(there(kind, None, "", "").is_some(), "{kind}");
        }
        assert_eq!(there("TeamDiscussion", None, "", ""), None);
    }
}
