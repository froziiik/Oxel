//! Cmd-K searches the local cache and opens repository pages.

#[cfg(test)]
mod checks;
mod entries;
mod find;
mod repository;
mod search;
mod uses;

use entries::{Entries, Entry, ranked};
use find::Query;
use std::rc::Rc;
use uses::Uses;

use gpui_kit::{component::IndexPath, prelude::*, *};
use store::{Item, ItemState};
use ui::{ActiveLook, Command, CommandGroup, CommandItem, CommandState, Octicon, color, octicon};
use views::{
    GistTab, HelpTopic, NamedSymbol, PageAction, Place, Route, best_symbols, hub, symbols_in_clone, symbols_in_file,
};

use crate::workspace::*;

/// What to create in a repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreateKind {
    Issue,
    Pull,
}

impl CreateKind {
    pub fn route(self, repo: String) -> Route {
        match self {
            Self::Issue => Route::NewIssue(repo),
            Self::Pull => Route::NewPull { repo, range: String::new() },
        }
    }
}

type Row = (CommandItem, Rc<Pick>, String);

/// What picking a row does.
enum Pick {
    Tab(u64),
    Go(Route),
    Run(Box<dyn Action>),
    ChooseRepo(CreateKind),
    FindSymbol,
    Sign(char),
    /// Something of the page below.
    Page(PageAction),
}

pub struct Palette {
    state: Entity<CommandState>,
    /// When set, the palette is picking a repository to create an issue or pull request in.
    creating: Option<CreateKind>,
    /// The page below the palette, whose symbols can be found.
    here: Option<Place>,
    local: Option<Task<()>>,
    symbols: Symbols,
    /// One list per group, in the order they are drawn.
    groups: Vec<(SharedString, Vec<Row>)>,
    account: u64,
    entries: Entries,
    tabs: Vec<Entry>,
    uses: Uses,
    level: Option<String>,
    previous: String,
    files: repository::List,
    branches: repository::List,
    empty: &'static str,
    _keys: Subscription,
}

/// Going to a symbol, which starts with `$`.
#[derive(Default)]
struct Symbols {
    /// Chosen from the actions, so that no `$` is needed.
    asked: bool,
    /// Whether symbols are listed right now.
    only: bool,
    typed: String,
    /// The symbols of the page's file, once they were asked for.
    file: Option<Vec<NamedSymbol>>,
    clone: Vec<NamedSymbol>,
    reading_file: Option<Task<()>>,
    searching: Option<Task<()>>,
}

pub enum PaletteEvent {
    Tab(u64),
    Close,
    Go(Route),
    Run(Box<dyn Action>),
    Page(PageAction),
}

impl EventEmitter<PaletteEvent> for Palette {}

fn actions() -> Vec<(&'static str, Octicon, Pick)> {
    vec![
        ("New issue…", Octicon::IssueOpened, Pick::ChooseRepo(CreateKind::Issue)),
        ("New pull request…", Octicon::GitPullRequest, Pick::ChooseRepo(CreateKind::Pull)),
        ("New repository", Octicon::Repo, Pick::Go(Route::NewRepo { template: None })),
        ("New gist", Octicon::CodeSquare, Pick::Go(Route::NewGist)),
        ("New gist from the clipboard", Octicon::Paste, Pick::Run(Box::new(GistFromClipboard))),
        ("Import a repository", Octicon::RepoPush, Pick::Go(Route::Import)),
        ("Publish a folder…", Octicon::FileDirectory, Pick::Run(Box::new(PublishFolder))),
        ("Go to symbol…", Octicon::CodeSquare, Pick::FindSymbol),
        ("New tab", Octicon::Plus, Pick::Run(Box::new(NewTab))),
        ("Go home", Octicon::Home, Pick::Run(Box::new(GoHome))),
        ("Go to inbox", Octicon::Inbox, Pick::Run(Box::new(GoToInbox))),
        ("Explore", Octicon::Telescope, Pick::Go(Route::Explore)),
        (
            "New and popular",
            Octicon::Flame,
            Pick::Go(Route::Trending { language: String::new(), since: sync::find::Since::Daily }),
        ),
        ("My pull requests", Octicon::GitPullRequest, Pick::Go(Route::Pulls(views::MY_PULLS.into()))),
        (
            "Pull requests waiting for my review",
            Octicon::Eye,
            Pick::Go(Route::Pulls(views::review_queue::QUERY.into())),
        ),
        ("Next review", Octicon::Eye, Pick::Run(Box::new(NextReview))),
        ("Issues assigned to me", Octicon::IssueOpened, Pick::Go(Route::Issues(views::MY_ISSUES.into()))),
        ("Agents", Octicon::Agent, Pick::Go(Route::Agents { repo: None })),
        ("Copilot spaces", Octicon::Stack, Pick::Go(Route::Spaces)),
        ("Gists", Octicon::CodeSquare, Pick::Go(Route::Gists { login: String::new(), tab: GistTab::All })),
        ("Inbox rules", Octicon::Filter, Pick::Go(Route::InboxRules)),
        ("Watched repositories", Octicon::Eye, Pick::Go(Route::Watching)),
        ("Drafts", Octicon::Pencil, Pick::Go(Route::Drafts)),
        ("Help", Octicon::Question, Pick::Go(Route::Help(HelpTopic::Help))),
        ("Waiting to be sent", Octicon::Clock, Pick::Go(Route::Waiting)),
        ("History", Octicon::History, Pick::Run(Box::new(OpenHistory))),
        ("Security alerts", Octicon::Shield, Pick::Go(Route::MyAlerts)),
        ("Advisory database", Octicon::Megaphone, Pick::Go(Route::Advisories { query: String::new() })),
        ("Ask Copilot in the terminal", Octicon::Terminal, Pick::Run(Box::new(AskInTerminal))),
        ("Local repositories", Octicon::DeviceDesktop, Pick::Go(Route::Clones)),
        ("Settings", Octicon::Gear, Pick::Run(Box::new(OpenSettings))),
        ("Copy link to this page", Octicon::Link, Pick::Run(Box::new(CopyLink))),
        ("Open this page in the browser", Octicon::LinkExternal, Pick::Run(Box::new(OpenInBrowser))),
        ("Reopen closed tab", Octicon::History, Pick::Run(Box::new(ReopenTab))),
        ("Set status", Octicon::Smiley, Pick::Run(Box::new(SetStatus))),
        ("Add account", Octicon::PersonAdd, Pick::Run(Box::new(AddAccount))),
    ]
}

fn icon(item: &Item, p: &ui::Palette) -> (Octicon, u32) {
    match (item.is_pr, item.state) {
        (true, ItemState::Merged) => (Octicon::GitMerge, p.fg_done),
        (true, ItemState::Closed) => (Octicon::GitPullRequestClosed, p.fg_closed),
        (true, ItemState::Draft) => (Octicon::GitPullRequestDraft, p.fg_muted),
        (true, _) => (Octicon::GitPullRequest, p.fg_open),
        (false, ItemState::Closed) => (Octicon::IssueClosed, p.fg_done),
        (false, ItemState::NotPlanned) => (Octicon::Skip, p.fg_muted),
        (false, _) => (Octicon::IssueOpened, p.fg_open),
    }
}

impl Palette {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| CommandState::new(window, cx));
        let h = hub(cx).clone();
        let account = h.read(cx).main_account().map_or(0, |a| a.id);
        let uses = h.read(cx).store.setting(&format!("palette.{account}")).ok().flatten().unwrap_or_default();
        cx.subscribe(&h, |this, _, change: &store::Change, cx| {
            if let store::Change::Page(a, key) = change
                && *a == this.account
            {
                if key == &this.files.key {
                    this.files.changed = true;
                } else if key == &this.branches.key {
                    this.branches.changed = true;
                } else {
                    return;
                }
                let text = this.state.read(cx).query(cx);
                this.search(&text, cx);
            }
        })
        .detach();
        // Tab would otherwise move focus before the command input sees it.
        let weak = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let k = &event.keystroke;
            if matches!(k.key.as_str(), "tab" | "backspace" | "escape")
                && !k.modifiers.platform
                && !k.modifiers.alt
                && !k.modifiers.control
            {
                let _ = weak.update(cx, |this, cx| this.navigate(k, window, cx));
            }
        });
        let mut this = Self {
            state,
            account,
            uses,
            tabs: vec![],
            entries: Entries::read(account, cx),
            creating: None,
            here: None,
            local: None,
            symbols: Symbols::default(),
            groups: vec![],
            level: None,
            previous: String::new(),
            files: Default::default(),
            branches: Default::default(),
            empty: "",
            _keys: keys,
        };
        this.search("", cx);
        this
    }

    /// Says which page is below the palette.
    pub fn at(self, place: Place) -> Self {
        Self { here: Some(place), ..self }
    }

    pub fn with_tabs(mut self, tabs: impl Iterator<Item = (u64, String, Route)>, cx: &App) -> Self {
        self.tabs = tabs
            .map(|(id, name, route)| {
                let detail = crate::workspace::tabs::tab_reference(&route)
                    .or_else(|| route.section().map(|s| s.0))
                    .unwrap_or_default();
                Entry::new(name, route.icon(), cx.palette().fg_muted, Pick::Tab(id)).also(&detail).detail(detail)
            })
            .collect();
        self
    }

    /// Lists what can be done on the page below.
    pub fn offering(mut self, actions: Vec<PageAction>, cx: &mut Context<Self>) -> Self {
        self.entries.offer(actions, cx);
        self.search("", cx);
        self
    }

    /// Only asks for a repository, to create something in it.
    pub fn choosing(kind: CreateKind, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self { creating: Some(kind), ..Self::new(window, cx) };
        this.search("", cx);
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.state.clone().update(cx, |state, cx| state.focus(window, cx));
    }

    /// Where symbols are looked for: the page below, or the repository that Tab went into.
    fn symbols_of(&self) -> Option<Place> {
        let level = self.level.clone().map(|repo| Place { account: self.account, route: Route::Repo(repo) });
        level.or_else(|| self.here.clone())
    }

    fn search_symbols(&mut self, typed: &str, cx: &mut Context<Self>) {
        self.symbols.typed = typed.trim().to_string();
        let Some(here) = self.symbols_of() else { return self.list_symbols(cx) };
        if self.level.is_none() && self.symbols.file.is_none() && self.symbols.reading_file.is_none() {
            self.symbols.reading_file = symbols_in_file(here.account, &here.route, cx).map(|found| {
                cx.spawn(async move |this, cx| {
                    let found = found.await;
                    let _ = this.update(cx, |this, cx| {
                        this.symbols.file = Some(found);
                        this.list_symbols(cx);
                    });
                })
            });
        }
        // A new search ends the one before. What that one found stays until there is something new.
        self.symbols.searching = symbols_in_clone(&here.route, &self.symbols.typed, cx).map(|found| {
            cx.spawn(async move |this, cx| {
                let found = found.await;
                let _ = this.update(cx, |this, cx| {
                    this.symbols.clone = found;
                    this.symbols.searching = None;
                    this.list_symbols(cx);
                });
            })
        });
        self.list_symbols(cx);
    }

    fn list_symbols(&mut self, cx: &mut Context<Self>) {
        if !self.symbols.only {
            return;
        }
        let p = cx.palette();
        let typed = &self.symbols.typed;
        let in_file = self.symbols.file.as_deref().filter(|_| self.level.is_none());
        let file = best_symbols(in_file.unwrap_or_default(), typed);
        let mut clone = if typed.is_empty() { vec![] } else { best_symbols(&self.symbols.clone, typed) };
        clone.retain(|symbol| !file.iter().any(|f| f.path == symbol.path));
        let rows = |symbols: Vec<NamedSymbol>, in_file: bool| -> Vec<_> {
            let row = |s: NamedSymbol| {
                let place = if in_file { format!("line {}", s.line) } else { format!("{}:{}", s.path, s.line) };
                let detail = format!("{}  {place}", s.kind.word());
                let glyph = if s.kind.word().is_empty() { Octicon::Hash } else { Octicon::Code };
                let tint = s.tint(p);
                Entry::new(s.name, glyph, tint, Pick::Go(s.route)).detail(detail.trim().into()).plain()
            };
            symbols.into_iter().take(100).map(row).collect()
        };
        self.groups =
            vec![("In this file".into(), rows(file, true)), ("In this repository".into(), rows(clone, false))];
        self.groups.retain(|(_, rows)| !rows.is_empty());
        cx.notify();
    }

    /// What the palette says when it has no rows.
    fn nothing(&self) -> &'static str {
        let has_repo = self.symbols_of().is_some_and(|here| here.route.section().is_some());
        match () {
            _ if !self.symbols.only => self.empty,
            _ if !has_repo => "Open a file or a repository to go to its symbols.",
            _ if self.symbols.searching.is_some() => "Searching…",
            _ if self.symbols.typed.chars().count() < 2 => "Type at least two letters of a symbol's name.",
            _ => "No symbol here has that name. Others are only found in clones on this Mac.",
        }
    }

    fn navigate(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if !state.focus_handle(cx).contains_focused(window, cx) {
            return;
        }
        let text = state.query(cx);
        if k.key == "backspace" && (self.level.is_none() || !text.is_empty()) {
            return;
        }
        cx.stop_propagation();
        if k.key == "escape" {
            cx.emit(PaletteEvent::Close);
            return;
        }
        if k.key == "backspace" || k.modifiers.shift {
            if self.level.take().is_none() {
                return;
            }
            self.symbols.asked = false;
            self.creating = None;
        } else {
            if self.level.is_some() {
                return;
            }
            let Some(at) = self.state.read(cx).selected_index() else { return };
            let Some(row) = self.groups.get(at.section).and_then(|g| g.1.get(at.row)) else { return };
            let Pick::Go(Route::Repo(repo)) = &*row.1 else { return };
            self.level = Some(repo.clone());
            self.previous = text.to_string();
        }
        self.files = Default::default();
        self.branches = Default::default();
        self.symbols.clone.clear();
        let query = if self.level.is_some() { String::new() } else { std::mem::take(&mut self.previous) };
        self.state.update(cx, |s, cx| s.set_query(query.clone(), window, cx));
        self.search(&query, cx);
    }

    fn confirm(&mut self, at: IndexPath, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, rows)) = self.groups.get(at.section) else { return };
        let Some((_, pick, key)) = rows.get(at.row) else { return };
        if !matches!(**pick, Pick::Tab(_)) {
            self.uses.record(key.clone(), store::now());
            let _ = hub(cx).read(cx).store.set_account_setting(
                self.account,
                &format!("palette.{}", self.account),
                &self.uses,
            );
        }
        match &**pick {
            Pick::Tab(id) => cx.emit(PaletteEvent::Tab(*id)),
            Pick::Sign(c) => {
                let sign = c.to_string();
                self.state.update(cx, |s, cx| s.set_query(sign, window, cx));
            }
            Pick::Go(route) => cx.emit(PaletteEvent::Go(route.clone())),
            Pick::Page(action) => cx.emit(PaletteEvent::Page(action.clone())),
            Pick::Run(action) => cx.emit(PaletteEvent::Run(action.boxed_clone())),
            Pick::FindSymbol => {
                self.symbols.asked = true;
                self.state = cx.new(|cx| CommandState::new(window, cx));
                self.state.clone().update(cx, |s, cx| s.focus(window, cx));
                self.search("", cx);
            }
            Pick::ChooseRepo(kind) => {
                self.creating = Some(*kind);
                self.state = cx.new(|cx| CommandState::new(window, cx));
                self.state.clone().update(cx, |s, cx| s.focus(window, cx));
                self.search("", cx);
            }
        }
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let view = cx.weak_entity();
        let (query, confirm, cancel) = (view.clone(), view.clone(), view);
        let nothing = self.nothing();
        let placeholder = match self.creating {
            Some(CreateKind::Issue) => "Choose a repository for the new issue…",
            Some(CreateKind::Pull) => "Choose a repository for the new pull request…",
            None if self.symbols.asked => "Go to a symbol of this file or repository",
            None if self.level.is_some() => "Search the pages, files and branches of this repository",
            None => "Search pull requests, issues, repositories and actions",
        };
        let mut command = Command::new(&self.state)
            .filterable(false)
            .bordered(false)
            .placeholder(placeholder)
            .aria_label("Command palette")
            .rounded(px(11.))
            .max_h(px(440.))
            .on_query(move |text, _, cx| {
                let _ = query.update(cx, |this, cx| this.search(text, cx));
            })
            .on_confirm(move |at, window, cx| {
                let _ = confirm.update(cx, |this, cx| this.confirm(at, window, cx));
            })
            .on_cancel(move |_, cx| {
                let _ = cancel.update(cx, |_, cx| cx.emit(PaletteEvent::Close));
            })
            .empty(move |_, _, _| div().p(px(24.)).text_center().child(nothing));
        for (name, rows) in &self.groups {
            command = command
                .group(CommandGroup::new().label(name.clone()).items(rows.iter().map(|(item, ..)| item.clone())));
        }
        div()
            .id("palette")
            .occlude()
            .w(px(640.))
            .rounded(px(12.))
            .overflow_hidden()
            .border_1()
            .border_color(color(p.overlay_border))
            .bg(color(p.overlay_bg))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|_, event: &MouseDownEvent, _, cx| {
                if !matches!(event.button, MouseButton::Navigate(_)) {
                    cx.emit(PaletteEvent::Close);
                }
            }))
            .when_some(self.level.clone(), |d, repo| {
                d.child(div().px(px(12.)).pt(px(8.)).text_color(color(p.fg_muted)).child(repo))
            })
            .child(command)
    }
}
