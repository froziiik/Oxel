//! The settings file: read, checked, watched and edited.

pub use toml_edit::Value;
mod file;
pub mod portable;

use std::collections::BTreeMap;
use std::ops::Range;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use toml_edit::{ImDocument, Item, TableLike};

pub use file::SettingsFile;

/// Commented example settings file listing every option with its default.
pub const TEMPLATE: &str = "\
## Oxel settings — uncomment any option to override its default.
# density = \"comfortable\" # \"comfortable\" or \"compact\"
# dates = \"relative\" # \"relative\" (\"3 days ago\") or \"full\" (\"26 Dec 2026, 14:05\")
# time_format = \"24h\" # \"24h\" (\"14:05\") or \"12h\" (\"2:05 PM\")
# global_shortcut = \"\" # shows Oxel from any app, for example \"ctrl-alt-g\"
# [theme]
# mode = \"system\" # \"system\", \"light\" or \"dark\"
# light = \"light\" # or \"catppuccin-latte\", \"gruvbox-light\" and more, see the settings page
# dark = \"dark\" # or \"dark-dimmed\", \"catppuccin-mocha\", \"darcula\", \"nord\" and more
# accent = \"default\" # the theme's own, or \"blue\", \"purple\", \"pink\", \"red\", \"orange\", \"yellow\", \"teal\", \"gray\" or a color such as \"#8957e5\"
# accent_links = false # true gives links, unread dots, selection and the focus ring the accent too
# graph = \"github\" # the contribution graph on profiles as \"github\" or \"gitlab\" draws it
# [profile]
# readme = \"show\" # \"show\", \"collapsed\" or \"hide\"
# show_graph = true
# show_overview = true # activity breakdown chart below the contribution graph
# default_tab = \"overview\" # \"overview\" or \"repositories\"
# [code]
# wrap_lines = false # wrap long lines in file views by default
# file_tree = false # open the file tree sidebar by default when viewing a file
# readme = \"show\" # \"show\", \"collapsed\" or \"hide\" for repository READMEs
# [home]
# show_sidebar = true # show the Top repositories sidebar on Home
# show_feed = true # show the activity feed on Home
# show_recent = true # show the Recent items box on Home
# [merge]
# method = \"last\" # last, merge, squash or rebase
# [tabs]
# restore = \"all\" # all, pinned or none
# first = \"inbox\" # the tab that doesn't close: \"inbox\", \"home\", \"pull_requests\", \"issues\", \"profile\" or a repository such as \"rust-lang/rust\"
# first_opens = \"here\" # \"here\" (in the same tab, with Back/Forward) or \"tab\" (always opens a new tab)
# swipe = true # two-finger sideways swipe goes back or forward
# double_click_pin = true # double-click to pin or unpin a tab
# thread_title = \"title\" # \"title\" (\"Fix login #42\"), \"number\" (\"#42 · Fix login\") or \"repository\" (\"rocket#42 · Fix login\")
# new = \"home\" # what a new tab shows, one of the same
# [font]
# ui = \"SF Pro\"
# code = \"SF Mono\"
# size = 14.0 # 10..=24
# code_size = 12.0 # 9..=24
# ligatures = true # joins code pairs such as -> and != in fonts that have them
# [inbox]
# group_by = \"date\" # \"date\", \"repository\", \"reason\" or \"none\"
# mark_read_on_open = true
# opens = \"tab\" # \"tab\" (in a new tab) or \"here\" (in the same tab)
# [view]
# loading = \"placeholders\" # \"placeholders\" (show outline) or \"previous_page\" (stay on old page up to 1s)
# load_on_point = true # prefetch links you point at for 150 ms
# preload_lists = true # prefetch the first ten visible threads in a list after a short pause
# link_addresses = true # show where a link leads at the bottom of the window while pointing at it
# header = \"stays\" # \"stays\" (always visible) or \"scrolls\" (header moves away when scrolling)
# lists = \"page\" # \"page\" (lists scroll the whole page) or \"box\" (lists scroll inside their box)
# width = \"default\" # \"default\" (1216 px), \"wide\" (1536 px) or \"full\"
# animate_images = true # play animated GIF and WebP images
# [cards] # hover cards shown when resting the pointer on a link
# enabled = true
# people = true
# repositories = true
# issues_and_pulls = true
# commits = true
# teams = true
# labels = true
# milestones = true
# [reviews]
# keep_drafts_local = false
# [pulls]
# default_tab = \"conversation\" # \"conversation\" or \"files\"
# [history]
# record = true # save visited pages on this device
# [diff]
# view = \"unified\" # \"unified\", \"split\" or \"width\" (split when there is room)
# tab_width = 4 # 2, 4 or 8
# hide_whitespace = false # hides changes that are only in spaces or tabs
# context = 3 # 0..=20, lines around each change in local diffs
# file_tree = true # show the file tree sidebar by default in pull request diffs
# check_marks = true # show check annotations on diff lines
# collapse_generated = true # collapse generated and lock files by default in pull request diffs
# [alerts]
# enabled = true
# review_requests = true
# mentions = true
# failed_checks = true
# previews = true # show titles, repositories and search names in desktop alerts
# [updates]
# check = true
# [git]
# folders = []
# hidden = [] # clones left out of the list
# editor = \"\"
# message_command = \"\" # writes a commit message when you click for it. It gets the staged diff.
# pull = \"merge\" # \"merge\", \"rebase\" or \"ff\"
# initial_branch = \"\" # empty uses Git's init.defaultBranch, then main
# fetch_every = 10 # minutes between two fetches of open clones, 0 for never
# push_after_commit = false # pushes each commit at once
# [git.checks] # What to look for before committing
# conflict_marks = true
# secrets = true
# secret_files = true
# big_files = true
# line_ends = true
# todo = false
# [offline]
# ask = \"comments\" # what waits for your OK when it was made offline: \"comments\", \"everything\" or \"nothing\"
# [gh]
# enabled = true # lets Oxel use GitHub's own gh command for what only that may do
# events = false # subscribes to events of the pull request on screen through gh
# path = \"\" # where it is, if Oxel doesn't find it
# [keys]
# \"cmd-k\" = \"oxel::TogglePalette\" # space-separated actions, \"-action\" removes a default, \"\" unbinds everywhere
# [filters] # your own filters in the inbox
# \"Bots\" = \"author:*bot* is:open\"
# [searches] # your own searches in the pull request and issue lists
# \"Release blockers\" = \"is:open label:blocker\"
# \"Bugs\" = { query = \"is:open label:bug\", icon = \"bug\", color = \"red\", alert = true }
# [replies] # your own replies for the comment field, with {author}, {number} and {repo}
# \"Needs a test\" = \"Thanks @{author}! Could you add a test to #{number}?\"
# [[rules]]
# name = \"Mute bot PRs\"
# enabled = true
# then = \"mute\" # \"archive\", \"highlight\", \"alert\", \"mute\", { group = \"Releases\" } or { snooze = { hours = 4 } }
# [rules.when]
# repo = [\"rust-lang/*\"]
# reason = [\"subscribed\"]
# author = [\"dependabot*\"]
# title = \"bump\"
# kind = [\"pull_request\"]
# state = [\"open\"]
# label = [\"dependencies\"]
# checks = [\"failing\"] # \"passing\", \"failing\" or \"pending\"
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub line: usize,
    pub message: String,
}
#[derive(Debug, Error)]
pub enum SettingsError {
    #[error("key path cannot be empty")]
    EmptyKey,
    #[error("This rule was changed in the settings file. Look at it again.")]
    RuleChanged,
    #[error(r#"there is already a search named "{0}""#)]
    NameTaken(String),
    #[error("setting \"{0}\" is not a table")]
    NotATable(String),
    #[error("settings file has a syntax error on line {line}: {message}")]
    Syntax { line: usize, message: String },
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
macro_rules! cfg_enum {
    ($($e:ident { $d:ident $(, $v:ident)* })*) => {
        $(#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $e { #[default] $d, $($v),* })*
    };
}
macro_rules! cfg_struct {
    ($($(#[$d:meta])* $s:ident { $($(#[$fd:meta])* $f:ident: $t:ty),* $(,)? })*) => {
        $(#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        $(#[$d])*
        #[serde(default)]
        pub struct $s { $($(#[$fd])* pub $f: $t),* })*
    };
}
macro_rules! defaults {
    ($($t:ty => $e:expr),* $(,)?) => { $(impl Default for $t { fn default() -> Self { $e } })* };
}
cfg_enum! {
    Mode { System, Light, Dark }
    Graph { Github, Gitlab }
    Density { Comfortable, Compact }
    GroupBy { Date, Repository, Reason, None }
    Restore { All, Pinned, None }
    FirstOpens { Here, Tab }
    ThreadTitle { Title, Number, Repository }
    InboxOpens { Tab, Here }
    Loading { Placeholders, PreviousPage }
    Header { Stays, Scrolls }
    Lists { Page, Box }
    PageWidth { Default, Wide, Full }
    MergeMethod { Last, Merge, Squash, Rebase }
    PullMode { Merge, Rebase, Ff }
    DiffView { Unified, Split, Width }
    Dates { Relative, Full }
    ReadmeDisplay { Show, Collapsed, Hide }
    ProfileDefaultTab { Overview, Repositories }
    PullDefaultTab { Conversation, Files }
    // Which changes made offline wait for the user once GitHub is back.
    Hold { Comments, Nothing, Everything }
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeFormat {
    #[default]
    #[serde(rename = "24h")]
    TwentyFour,
    #[serde(rename = "12h")]
    Twelve,
}
cfg_struct! {
    #[derive(Default, Eq)] SavedSearch { query: String, icon: String, color: String, alert: bool }
    #[derive(Default)] Settings { merge: Merge, diff: Diff, dates: Dates, time_format: TimeFormat, theme: Theme, profile: Profile, code: Code, home: Home, tabs: Tabs, font: Font, density: Density, global_shortcut: String, inbox: Inbox, view: View, cards: Cards, reviews: Reviews, pulls: Pulls, history: History, alerts: Alerts, keys: BTreeMap<String, String>, rules: Vec<Rule>, updates: Updates, offline: Offline, git: Git, gh: Gh, filters: BTreeMap<String, String>, searches: Vec<(String, SavedSearch)>, replies: BTreeMap<String, String> }
    #[derive(Eq)] Home { show_sidebar: bool, show_feed: bool, show_recent: bool }
    #[derive(Default, Eq)] Pulls { default_tab: PullDefaultTab }
    #[derive(Default, Eq)] Code { wrap_lines: bool, file_tree: bool, readme: ReadmeDisplay }
    #[derive(Eq)] Cards { enabled: bool, people: bool, repositories: bool, issues_and_pulls: bool, commits: bool, teams: bool, labels: bool, milestones: bool }
    #[derive(Eq)] Profile { readme: ReadmeDisplay, show_graph: bool, show_overview: bool, default_tab: ProfileDefaultTab }
    #[derive(Eq)] View { loading: Loading, load_on_point: bool, preload_lists: bool, link_addresses: bool, header: Header, lists: Lists, width: PageWidth, animate_images: bool }
    #[derive(Eq)] Diff { view: DiffView, tab_width: u8, hide_whitespace: bool, context: u8, file_tree: bool, check_marks: bool, collapse_generated: bool }
    #[derive(Eq)] Theme { mode: Mode, light: String, dark: String, accent: String, accent_links: bool, graph: Graph }
    #[derive(Eq)] Tabs { first: Start, first_opens: FirstOpens, swipe: bool, double_click_pin: bool, thread_title: ThreadTitle, new: Start, restore: Restore }
    #[derive(Default,Eq)] Merge { method: MergeMethod }
    Font { ui: Option<String>, code: Option<String>, size: f32, code_size: f32, ligatures: bool }
    #[derive(Eq)] Inbox { group_by: GroupBy, mark_read_on_open: bool, opens: InboxOpens }
    #[derive(Eq)] Reviews {
        /// Whether line comments wait in Oxel alone until the review is sent, instead of in a pending review on GitHub.
        keep_drafts_local: bool,
    }
    #[derive(Eq)] History { record: bool }
    #[derive(Eq)] Alerts { enabled: bool, review_requests: bool, mentions: bool, failed_checks: bool, previews: bool }
    #[derive(Eq)] Updates { check: bool }
    #[derive(Default, Eq)] Offline { ask: Hold }
    #[derive(Eq)] Git { folders: Vec<String>, hidden: Vec<String>, initial_branch: String, editor: String, message_command: String, pull: PullMode, fetch_every: u32, push_after_commit: bool, checks: Checks }
    #[derive(Eq)] Checks { conflict_marks: bool, secrets: bool, secret_files: bool, big_files: bool, line_ends: bool, todo: bool }
    #[derive(Eq)] Gh { enabled: bool, events: bool, path: String }
    #[derive(Eq)] When { repo: Vec<String>, reason: Vec<String>, author: Vec<String>, title: Option<String>, kind: Vec<String>, state: Vec<String>, label: Vec<String>, checks: Vec<String> }
}
defaults!(
    Theme => Self { mode: Mode::System, light: "light".into(), dark: "dark".into(), accent: "default".into(), accent_links: false, graph: Graph::Github },
    Profile => Self { readme: ReadmeDisplay::Show, show_graph: true, show_overview: true, default_tab: ProfileDefaultTab::Overview },
    Home => Self { show_sidebar: true, show_feed: true, show_recent: true },
    Diff => Self { view: DiffView::Unified, tab_width: 4, hide_whitespace: false, context: 3, file_tree: true, check_marks: true, collapse_generated: true },
    Tabs => Self { restore: Restore::All, first: Start::Inbox, first_opens: FirstOpens::Here, swipe: true, double_click_pin: true, thread_title: ThreadTitle::Title, new: Start::Home },
    Font => Self { ui: None, code: None, size: 14.0, code_size: 12.0, ligatures: true },
    Inbox => Self { group_by: GroupBy::Date, mark_read_on_open: true, opens: InboxOpens::Tab },
    View => Self { loading: Loading::Placeholders, load_on_point: true, preload_lists: true, link_addresses: true, header: Header::Stays, lists: Lists::Page, width: PageWidth::Default, animate_images: true },
    Cards => Self { enabled: true, people: true, repositories: true, issues_and_pulls: true, commits: true, teams: true, labels: true, milestones: true },
    Reviews => Self { keep_drafts_local: false },
    History => Self { record: true },
    Alerts => Self { enabled: true, review_requests: true, mentions: true, failed_checks: true, previews: true },
    Updates => Self { check: true },
    Git => Self { folders: vec![], hidden: vec![], initial_branch: String::new(), editor: String::new(), message_command: String::new(), pull: PullMode::Merge, fetch_every: 10, push_after_commit: false, checks: Checks::default() },
    Checks => Self { conflict_marks: true, secrets: true, secret_files: true, big_files: true, line_ends: true, todo: false },
    Gh => Self { enabled: true, events: false, path: String::new() },
    When => Self { repo: vec![], reason: vec![], author: vec![], title: None, kind: vec![], state: vec![], label: vec![], checks: vec![] },
);
/// What a tab shows from the start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Start {
    Inbox,
    Home,
    PullRequests,
    Issues,
    /// The user's own.
    Profile,
    /// `owner/name`
    Repository(String),
}
impl Start {
    /// The ones that are the same for everybody.
    pub const PLACES: [Self; 5] = [Self::Inbox, Self::Home, Self::PullRequests, Self::Issues, Self::Profile];

    /// As the settings file has it.
    pub fn id(&self) -> &str {
        match self {
            Self::Inbox => "inbox",
            Self::Home => "home",
            Self::PullRequests => "pull_requests",
            Self::Issues => "issues",
            Self::Profile => "profile",
            Self::Repository(name) => name,
        }
    }
    pub fn parse(text: &str) -> Option<Self> {
        let place = text.replace('-', "_").to_lowercase();
        if let Some(place) = Self::PLACES.into_iter().find(|p| p.id() == place) {
            return Some(place);
        }
        let named = |part: &str, more: &str| {
            !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || more.contains(c))
        };
        let (owner, name) = text.split_once('/')?;
        (named(owner, "-_") && named(name, "-_.")).then(|| Self::Repository(text.into()))
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub when: When,
    pub then: Then,
}
fn default_true() -> bool {
    true
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Then {
    /// Skips the inbox.
    Archive,
    Group(String),
    Highlight,
    Alert,
    /// Stays in the inbox, but never counts as unread and never alerts.
    Mute,
    /// Skips the inbox for this long after each piece of news.
    Snooze {
        hours: u32,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Subject<'a> {
    pub repo: &'a str,
    pub reason: &'a str,
    pub author: &'a str,
    pub title: &'a str,
    pub kind: &'a str,
    pub state: &'a str,
    pub labels: &'a [String],
    /// "passing", "failing", "pending" or empty.
    pub checks: &'a str,
}
impl When {
    pub fn matches(&self, t: &Subject<'_>) -> bool {
        let g = |ps: &[String], s: &str| ps.is_empty() || ps.iter().any(|p| glob_match(p, s));
        let title = self.title.as_deref().is_none_or(|p| {
            p.is_empty() || t.title.as_bytes().windows(p.len()).any(|w| w.eq_ignore_ascii_case(p.as_bytes()))
        });
        g(&self.repo, t.repo)
            && g(&self.reason, t.reason)
            && g(&self.author, t.author)
            && title
            && g(&self.kind, t.kind)
            && g(&self.state, t.state)
            && g(&self.checks, t.checks)
            && (self.label.is_empty() || t.labels.iter().any(|l| g(&self.label, l)))
    }
}
pub fn glob_match(pat: &str, text: &str) -> bool {
    if pat.is_ascii() && text.is_ascii() {
        return glob_match_bytes(pat.as_bytes(), text.as_bytes());
    }
    glob_match_bytes(pat.to_lowercase().as_bytes(), text.to_lowercase().as_bytes())
}

fn glob_match_bytes(p: &[u8], t: &[u8]) -> bool {
    let (mut pi, mut ti, mut star, mut mt) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            (star, pi, mt) = (Some(pi), pi + 1, ti);
        } else if pi < p.len() && p[pi].eq_ignore_ascii_case(&t[ti]) {
            (pi, ti) = (pi + 1, ti + 1);
        } else if let Some(sp) = star {
            (pi, mt, ti) = (sp + 1, mt + 1, mt + 1);
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&b| b == b'*')
}

type Span = Option<Range<usize>>;
pub(crate) fn line_of(text: &str, off: usize) -> usize {
    text.as_bytes()[..off.min(text.len())].iter().filter(|&&b| b == b'\n').count() + 1
}

/// Line number (1-based) of each entry in the `[keys]` table of `text`.
pub fn key_lines(text: &str) -> BTreeMap<String, usize> {
    let mut lines = BTreeMap::new();
    let Ok(doc) = ImDocument::parse(text) else { return lines };
    let Some(table) = doc.get("keys").and_then(Item::as_table_like) else { return lines };
    for (k, v) in table.iter() {
        let span = table.key(k).and_then(|key| key.span()).or_else(|| v.span());
        lines.insert(k.to_string(), span.map_or(1, |s| line_of(text, s.start)));
    }
    lines
}
macro_rules! walk {
    ($ctx:expr, $pre:expr, $item:expr, $sp:expr, |$c:ident, $k:ident, $v:ident, $s:ident| $($pat:literal => $arm:expr),* $(,)?) => {
        $ctx.each($pre, $item, $sp, |$c, $k, $v, $s| match $k.replace('-', "_").as_str() { $($pat => $arm,)* _ => $c.unk($pre, $k, $s) })
    };
}
pub const SEARCH_ICONS: [&str; 12] =
    ["bookmark", "bug", "flame", "star", "eye", "rocket", "zap", "clock", "shield", "tag", "people", "heart"];
pub const SEARCH_COLORS: [&str; 7] = ["gray", "blue", "green", "yellow", "orange", "red", "purple"];

impl Settings {
    pub fn parse(text: &str) -> (Self, Vec<Problem>) {
        const MODES: &[(&str, Mode)] = &[("system", Mode::System), ("light", Mode::Light), ("dark", Mode::Dark)];
        const GRAPHS: &[(&str, Graph)] = &[("github", Graph::Github), ("gitlab", Graph::Gitlab)];
        const DENS: &[(&str, Density)] = &[("comfortable", Density::Comfortable), ("compact", Density::Compact)];
        const GRPS: &[(&str, GroupBy)] = &[
            ("date", GroupBy::Date),
            ("repository", GroupBy::Repository),
            ("reason", GroupBy::Reason),
            ("none", GroupBy::None),
        ];
        const HOLDS: &[(&str, Hold)] =
            &[("comments", Hold::Comments), ("everything", Hold::Everything), ("nothing", Hold::Nothing)];
        const PULLS: &[(&str, PullMode)] =
            &[("merge", PullMode::Merge), ("rebase", PullMode::Rebase), ("ff", PullMode::Ff)];
        const DIFF_VIEWS: &[(&str, DiffView)] =
            &[("unified", DiffView::Unified), ("split", DiffView::Split), ("width", DiffView::Width)];
        const DATE_STYLES: &[(&str, Dates)] = &[("relative", Dates::Relative), ("full", Dates::Full)];
        const TIME_FORMATS: &[(&str, TimeFormat)] = &[("24h", TimeFormat::TwentyFour), ("12h", TimeFormat::Twelve)];
        const README_DISPLAYS: &[(&str, ReadmeDisplay)] =
            &[("show", ReadmeDisplay::Show), ("collapsed", ReadmeDisplay::Collapsed), ("hide", ReadmeDisplay::Hide)];
        const PROFILE_TABS: &[(&str, ProfileDefaultTab)] =
            &[("overview", ProfileDefaultTab::Overview), ("repositories", ProfileDefaultTab::Repositories)];
        const PULL_TABS: &[(&str, PullDefaultTab)] =
            &[("conversation", PullDefaultTab::Conversation), ("files", PullDefaultTab::Files)];
        let doc = match ImDocument::parse(text) {
            Ok(d) => d,
            Err(e) => {
                return (
                    Self::default(),
                    vec![Problem { line: e.span().map_or(1, |s| line_of(text, s.start)), message: e.message().into() }],
                );
            }
        };
        let (mut c, mut s) = (Ctx { text, problems: Vec::new() }, Self::default());
        for (k, item) in doc.as_table().iter() {
            let sp = doc.as_table().key(k).and_then(|key| key.span()).or_else(|| item.span());
            match k.replace('-', "_").as_str() {
                "theme" => walk!(c, "theme", item, sp, |c, k, v, sp|
                    "mode" => c.en(&mut s.theme.mode, "theme.mode", v, sp, "\"system\", \"light\" or \"dark\"", MODES),
                    "light" => c.set(&mut s.theme.light, v, sp, v.as_str().map(Into::into), "theme.light must be a string."),
                    "dark" => c.set(&mut s.theme.dark, v, sp, v.as_str().map(Into::into), "theme.dark must be a string."),
                    "accent" => c.set(&mut s.theme.accent, v, sp, v.as_str().map(Into::into), "theme.accent must be a string."),
                    "accent_links" => c.bool(&mut s.theme.accent_links, "theme.accent_links", v, sp),
                    "graph" => c.en(&mut s.theme.graph, "theme.graph", v, sp, "\"github\" or \"gitlab\"", GRAPHS)),
                "profile" => walk!(c, "profile", item, sp, |c, k, v, sp|
                    "readme" => c.en(&mut s.profile.readme, "profile.readme", v, sp, "\"show\", \"collapsed\" or \"hide\"", README_DISPLAYS),
                    "show_graph" => c.bool(&mut s.profile.show_graph, "profile.show_graph", v, sp),
                    "show_overview" => c.bool(&mut s.profile.show_overview, "profile.show_overview", v, sp),
                    "default_tab" => c.en(&mut s.profile.default_tab, "profile.default_tab", v, sp, "\"overview\" or \"repositories\"", PROFILE_TABS)),
                "code" => walk!(c, "code", item, sp, |c, k, v, sp|
                    "wrap_lines" => c.bool(&mut s.code.wrap_lines, "code.wrap_lines", v, sp),
                    "file_tree" => c.bool(&mut s.code.file_tree, "code.file_tree", v, sp),
                    "readme" => c.en(&mut s.code.readme, "code.readme", v, sp, "\"show\", \"collapsed\" or \"hide\"", README_DISPLAYS)),
                "home" => walk!(c, "home", item, sp, |c, k, v, sp|
                    "show_sidebar" => c.bool(&mut s.home.show_sidebar, "home.show_sidebar", v, sp),
                    "show_feed" => c.bool(&mut s.home.show_feed, "home.show_feed", v, sp),
                    "show_recent" => c.bool(&mut s.home.show_recent, "home.show_recent", v, sp)),
                "merge" => walk!(c,"merge",item,sp,|c,k,v,sp|
                    "method" => c.en(&mut s.merge.method,"merge.method",v,sp,"last, merge, squash or rebase",&[("last",MergeMethod::Last),("merge",MergeMethod::Merge),("rebase",MergeMethod::Rebase),("squash",MergeMethod::Squash)])),
                "diff" => walk!(c, "diff", item, sp, |c, k, v, sp|
                    "view" => c.en(&mut s.diff.view, "diff.view", v, sp, "\"unified\", \"split\" or \"width\"", DIFF_VIEWS),
                    "tab_width" => c.set(&mut s.diff.tab_width, v, sp, v.as_integer().filter(|n| matches!(n, 2 | 4 | 8)).map(|n| n as u8), "diff.tab_width must be 2, 4 or 8."),
                    "hide_whitespace" => c.bool(&mut s.diff.hide_whitespace, "diff.hide_whitespace", v, sp),
                    "context" => c.set(&mut s.diff.context, v, sp, v.as_integer().filter(|n| (0..=20).contains(n)).map(|n| n as u8), "diff.context must be a number from 0 to 20."),
                    "file_tree" => c.bool(&mut s.diff.file_tree, "diff.file_tree", v, sp),
                    "check_marks" => c.bool(&mut s.diff.check_marks, "diff.check_marks", v, sp),
                    "collapse_generated" => c.bool(&mut s.diff.collapse_generated, "diff.collapse_generated", v, sp)),
                "dates" => c.en(&mut s.dates, "dates", item, sp, "\"relative\" or \"full\"", DATE_STYLES),
                "time_format" => c.en(&mut s.time_format, "time_format", item, sp, "\"24h\" or \"12h\"", TIME_FORMATS),
                "tabs" => walk!(c, "tabs", item, sp, |c, k, v, sp|
                    "restore" => c.en(&mut s.tabs.restore,"tabs.restore",v,sp,"all, pinned or none",&[("all",Restore::All),("pinned",Restore::Pinned),("none",Restore::None)]),
                    "first" => c.start(&mut s.tabs.first, "tabs.first", v, sp),
                    "first_opens" => c.en(&mut s.tabs.first_opens, "tabs.first_opens", v, sp, "\"here\" or \"tab\"", &[("here", FirstOpens::Here), ("tab", FirstOpens::Tab)]),
                    "swipe" => c.bool(&mut s.tabs.swipe, "tabs.swipe", v, sp),
                    "double_click_pin" => c.bool(&mut s.tabs.double_click_pin, "tabs.double_click_pin", v, sp),
                    "thread_title" => c.en(&mut s.tabs.thread_title, "tabs.thread_title", v, sp, "\"title\", \"number\" or \"repository\"", &[("title", ThreadTitle::Title), ("number", ThreadTitle::Number), ("repository", ThreadTitle::Repository)]),
                    "new" => c.start(&mut s.tabs.new, "tabs.new", v, sp)),
                "font" => walk!(c, "font", item, sp, |c, k, v, sp|
                    "ui" => c.set(&mut s.font.ui, v, sp, v.as_str().map(|x| Some(x.into())), "font.ui must be a string."),
                    "code" => c.set(&mut s.font.code, v, sp, v.as_str().map(|x| Some(x.into())), "font.code must be a string."),
                    "size" => c.num(&mut s.font.size, "font.size", v, sp, 10.0, 24.0),
                    "code_size" => c.num(&mut s.font.code_size, "font.code_size", v, sp, 9.0, 24.0),
                    "ligatures" => c.bool(&mut s.font.ligatures, "font.ligatures", v, sp)),
                "density" => c.en(&mut s.density, "density", item, sp, "\"comfortable\" or \"compact\"", DENS),
                "global_shortcut" => c.set(
                    &mut s.global_shortcut,
                    item,
                    sp,
                    item.as_str().map(Into::into),
                    "global_shortcut must be a string.",
                ),
                "inbox" => walk!(c, "inbox", item, sp, |c, k, v, sp|
                    "group_by" => c.en(&mut s.inbox.group_by, "inbox.group_by", v, sp, "\"date\", \"repository\", \"reason\" or \"none\"", GRPS),
                    "mark_read_on_open" => c.bool(&mut s.inbox.mark_read_on_open, "inbox.mark_read_on_open", v, sp),
                    "opens" => c.en(&mut s.inbox.opens, "inbox.opens", v, sp, "\"tab\" or \"here\"", &[("tab", InboxOpens::Tab), ("here", InboxOpens::Here)])),
                "view" => walk!(c, "view", item, sp, |c, k, v, sp|
                    "loading" => c.en(&mut s.view.loading, "view.loading", v, sp, "\"placeholders\" or \"previous_page\"", &[("placeholders", Loading::Placeholders), ("previous_page", Loading::PreviousPage)]),
                    "load_on_point" => c.bool(&mut s.view.load_on_point, "view.load_on_point", v, sp),
                    "preload_lists" => c.bool(&mut s.view.preload_lists, "view.preload_lists", v, sp),
                    "link_addresses" => c.bool(&mut s.view.link_addresses, "view.link_addresses", v, sp),
                    "header" => c.en(&mut s.view.header, "view.header", v, sp, "\"scrolls\" or \"stays\"", &[("scrolls", Header::Scrolls), ("stays", Header::Stays)]),
                    "lists" => c.en(&mut s.view.lists, "view.lists", v, sp, "\"page\" or \"box\"", &[("page", Lists::Page), ("box", Lists::Box)]),
                    "width" => c.en(&mut s.view.width, "view.width", v, sp, "\"default\", \"wide\" or \"full\"", &[("default", PageWidth::Default), ("wide", PageWidth::Wide), ("full", PageWidth::Full)]),
                    "animate_images" => c.bool(&mut s.view.animate_images, "view.animate_images", v, sp)),
                "cards" => walk!(c, "cards", item, sp, |c, k, v, sp|
                    "enabled" => c.bool(&mut s.cards.enabled, "cards.enabled", v, sp),
                    "people" => c.bool(&mut s.cards.people, "cards.people", v, sp),
                    "repositories" => c.bool(&mut s.cards.repositories, "cards.repositories", v, sp),
                    "issues_and_pulls" => c.bool(&mut s.cards.issues_and_pulls, "cards.issues_and_pulls", v, sp),
                    "commits" => c.bool(&mut s.cards.commits, "cards.commits", v, sp),
                    "teams" => c.bool(&mut s.cards.teams, "cards.teams", v, sp),
                    "labels" => c.bool(&mut s.cards.labels, "cards.labels", v, sp),
                    "milestones" => c.bool(&mut s.cards.milestones, "cards.milestones", v, sp)),
                "reviews" => walk!(c, "reviews", item, sp, |c, k, v, sp|
                    "keep_drafts_local" => c.bool(&mut s.reviews.keep_drafts_local, "reviews.keep_drafts_local", v, sp)),
                "pulls" => walk!(c, "pulls", item, sp, |c, k, v, sp|
                    "default_tab" => c.en(&mut s.pulls.default_tab, "pulls.default_tab", v, sp, "\"conversation\" or \"files\"", PULL_TABS)),
                "history" => {
                    if item.as_table_like().is_none() {
                        s.history.record = false;
                    }
                    walk!(c, "history", item, sp, |c, k, v, sp|
                        "record" => {
                            s.history.record = false;
                            c.bool(&mut s.history.record, "history.record", v, sp);
                        },
                    );
                }
                "alerts" => walk!(c, "alerts", item, sp, |c, k, v, sp|
                "enabled" => c.bool(&mut s.alerts.enabled, "alerts.enabled", v, sp),
                "review_requests" => c.bool(&mut s.alerts.review_requests, "alerts.review_requests", v, sp),
                "mentions" => c.bool(&mut s.alerts.mentions, "alerts.mentions", v, sp),
                "failed_checks" => c.bool(&mut s.alerts.failed_checks, "alerts.failed_checks", v, sp),
                "previews" => {
                    s.alerts.previews = false;
                    c.bool(&mut s.alerts.previews, "alerts.previews", v, sp);
                }),
                "updates" => walk!(c, "updates", item, sp, |c, k, v, sp|
                    "check" => c.bool(&mut s.updates.check, "updates.check", v, sp)),
                "offline" => walk!(c, "offline", item, sp, |c, k, v, sp|
                    "ask" => c.en(&mut s.offline.ask, "offline.ask", v, sp, "\"comments\", \"everything\" or \"nothing\"", HOLDS)),
                "git" => walk!(c, "git", item, sp, |c, k, v, sp|
                    "checks" => walk!(c, "git.checks", v, sp, |c, k, v, sp|
                        "conflict_marks" => c.bool(&mut s.git.checks.conflict_marks, "git.checks.conflict_marks", v, sp),
                        "secrets" => c.bool(&mut s.git.checks.secrets, "git.checks.secrets", v, sp),
                        "secret_files" => c.bool(&mut s.git.checks.secret_files, "git.checks.secret_files", v, sp),
                        "big_files" => c.bool(&mut s.git.checks.big_files, "git.checks.big_files", v, sp),
                        "line_ends" => c.bool(&mut s.git.checks.line_ends, "git.checks.line_ends", v, sp),
                        "todo" => c.bool(&mut s.git.checks.todo, "git.checks.todo", v, sp)),
                    "push_after_commit" => c.bool(&mut s.git.push_after_commit, "git.push_after_commit", v, sp),
                    "hidden" => c.list(&mut s.git.hidden, "git.hidden", v, sp),
                    "folders" => c.list(&mut s.git.folders, "git.folders", v, sp),
                    "initial_branch" => c.set(&mut s.git.initial_branch, v, sp, v.as_str().map(|name| name.trim().to_string()), "git.initial_branch must be a branch name in quotes."),
                    "editor" => c.set(&mut s.git.editor, v, sp, v.as_str().map(Into::into), "git.editor must be a string."),
                    "message_command" => c.set(&mut s.git.message_command, v, sp, v.as_str().map(Into::into), "git.message_command must be a string."),
                    "pull" => c.en(&mut s.git.pull, "git.pull", v, sp, "\"merge\", \"rebase\" or \"ff\"", PULLS),
                    "fetch_every" => c.set(&mut s.git.fetch_every, v, sp, v.as_integer().and_then(|n| u32::try_from(n).ok()), "git.fetch_every must be a number of minutes, or 0 for never.")),
                "gh" => walk!(c, "gh", item, sp, |c, k, v, sp|
                    "enabled" => c.bool(&mut s.gh.enabled, "gh.enabled", v, sp),
                    "events" => c.bool(&mut s.gh.events, "gh.events", v, sp),
                    "path" => c.set(&mut s.gh.path, v, sp, v.as_str().map(Into::into), "gh.path must be a string.")),
                "keys" => c.texts("keys", item, sp, &mut s.keys),
                "filters" => c.texts("filters", item, sp, &mut s.filters),
                "searches" => c.each("searches", item, sp, |c, name, v, span| {
                    let key = item.as_table_like().and_then(|t| t.key(name)).and_then(|k| k.span());
                    if let Some(search) = c.search(name, v, key.or(span)) {
                        s.searches.push((name.into(), search));
                    }
                }),
                "replies" => c.texts("replies", item, sp, &mut s.replies),
                "rules" => c.rules(item, sp, &mut s.rules),
                _ => c.unk("", k, sp),
            }
        }
        (s, c.problems)
    }
}
struct Ctx<'a> {
    text: &'a str,
    problems: Vec<Problem>,
}
impl Ctx<'_> {
    fn push(&mut self, sp: Span, message: String) {
        self.problems.push(Problem { line: sp.map_or(1, |s| line_of(self.text, s.start)), message });
    }
    fn unk(&mut self, pre: &str, k: &str, sp: Span) {
        self.push(sp, format!("Unknown setting \"{}\".", if pre.is_empty() { k.into() } else { format!("{pre}.{k}") }));
    }
    fn set<T>(&mut self, dst: &mut T, i: &Item, sp: Span, val: Option<T>, msg: &str) {
        match val {
            Some(v) => *dst = v,
            None => self.push(i.span().or(sp), msg.into()),
        }
    }
    fn each(&mut self, name: &str, item: &Item, sp: Span, mut f: impl FnMut(&mut Self, &str, &Item, Span)) {
        let Some(t) = item.as_table_like() else {
            return self.push(item.span().or(sp), format!("{name} must be a table."));
        };
        for (k, v) in t.iter() {
            f(self, k, v, v.span().or_else(|| item.span()).or_else(|| sp.clone()));
        }
    }
    fn search(&mut self, name: &str, item: &Item, sp: Span) -> Option<SavedSearch> {
        let mut search = SavedSearch::default();
        let path = format!("searches.{name}");
        if let Some(query) = item.as_str() {
            search.query = query.into();
            return Some(search);
        }
        let Some(table) = item.as_table_like() else {
            self.push(item.span().or(sp), format!("{path} must be a string or table."));
            return None;
        };
        for (k, v) in table.iter() {
            let at = v.span().or_else(|| sp.clone());
            match k {
                "query" => self.set(
                    &mut search.query,
                    v,
                    at,
                    v.as_str().map(String::from),
                    &format!("{path}.query must be a string."),
                ),
                "alert" => self.bool(&mut search.alert, &format!("{path}.alert"), v, at),
                "icon" | "color" => {
                    let (dst, choices) = if k == "icon" {
                        (&mut search.icon, SEARCH_ICONS.as_slice())
                    } else {
                        (&mut search.color, SEARCH_COLORS.as_slice())
                    };
                    match v.as_str() {
                        Some(s) if s.is_empty() || choices.contains(&s) => *dst = s.into(),
                        _ => self.push(at, format!("{path}.{k} must be one of {}.", choices.join(", "))),
                    }
                }
                _ => self.unk(&path, k, at),
            }
        }
        if !table.contains_key("query") {
            self.push(sp, format!("{path} needs a query."));
        }
        table.get("query")?.as_str()?;
        Some(search)
    }
    fn texts(&mut self, name: &str, item: &Item, sp: Span, out: &mut BTreeMap<String, String>) {
        self.each(name, item, sp, |c, k, v, sp| match v.as_str() {
            Some(text) => _ = out.insert(k.into(), text.into()),
            None => c.push(sp, format!("{name}.{k} must be a string.")),
        });
    }
    fn bool(&mut self, d: &mut bool, p: &str, i: &Item, s: Span) {
        self.set(d, i, s, i.as_bool(), &format!("{p} must be true or false."));
    }
    fn num(&mut self, d: &mut f32, p: &str, i: &Item, s: Span, lo: f32, hi: f32) {
        let v = i.as_float().or_else(|| i.as_integer().map(|n| n as f64)).filter(|x| x.is_finite());
        self.set(d, i, s, v.map(|x| (x as f32).clamp(lo, hi)), &format!("{p} must be a number between {lo} and {hi}."));
    }
    fn en<T: Clone>(&mut self, d: &mut T, p: &str, i: &Item, sp: Span, help: &str, ch: &[(&str, T)]) {
        let Some(v) = i.as_str() else {
            return self.push(i.span().or(sp), format!("{p} must be a string. Use {help}."));
        };
        let m = ch.iter().find(|(n, _)| *n == v.replace('-', "_")).map(|x| x.1.clone());
        self.set(d, i, sp, m, &format!("{p} is \"{v}\". Use {help}."));
    }
    fn start(&mut self, d: &mut Start, p: &str, i: &Item, sp: Span) {
        const HELP: &str = "\"inbox\", \"home\", \"pull_requests\", \"issues\", \"profile\" or a repository such as \"rust-lang/rust\"";
        self.set(d, i, sp, i.as_str().and_then(Start::parse), &format!("{p} must be {HELP}."));
    }
    fn list(&mut self, d: &mut Vec<String>, p: &str, i: &Item, sp: Span) {
        if let Some(s) = i.as_str() {
            *d = vec![s.into()];
        } else if let Some(a) = i.as_array() {
            d.clear();
            for e in a.iter() {
                match e.as_str() {
                    Some(s) => d.push(s.into()),
                    None => self.push(e.span().or_else(|| sp.clone()), format!("{p} entries must be strings.")),
                }
            }
        } else {
            self.push(i.span().or(sp), format!("{p} must be a string or list of strings."));
        }
    }
    fn rules(&mut self, item: &Item, sp: Span, out: &mut Vec<Rule>) {
        if let Some(a) = item.as_array_of_tables() {
            out.extend(a.iter().enumerate().filter_map(|(i, t)| self.rule(t, t.span().or_else(|| sp.clone()), i)));
        } else if let Some(a) = item.as_array() {
            for (i, v) in a.iter().enumerate() {
                let s = v.span().or_else(|| sp.clone());
                match v.as_inline_table() {
                    Some(t) => out.extend(self.rule(t, s, i)),
                    None => self.push(s, format!("rules[{}] must be a table.", i + 1)),
                }
            }
        } else {
            self.push(item.span().or(sp), "rules must be a list of tables.".into());
        }
    }
    fn rule(&mut self, t: &dyn TableLike, sp: Span, idx: usize) -> Option<Rule> {
        let pre = format!("rules[{}]", idx + 1);
        let (mut name, mut enabled, mut when, mut then, mut saw) = (String::new(), true, When::default(), None, false);
        for (k, v) in t.iter() {
            let s = v.span().or_else(|| sp.clone());
            match k.replace('-', "_").as_str() {
                "name" => {
                    self.set(&mut name, v, s, v.as_str().map(Into::into), &format!("{pre}.name must be a string."))
                }
                "enabled" => self.bool(&mut enabled, &format!("{pre}.enabled"), v, s),
                "when" => walk!(self, &format!("{pre}.when"), v, s, |c, wk, wv, ws|
                    "repo" => c.list(&mut when.repo, &format!("{pre}.when.{wk}"), wv, ws),
                    "reason" => c.list(&mut when.reason, &format!("{pre}.when.{wk}"), wv, ws),
                    "author" => c.list(&mut when.author, &format!("{pre}.when.{wk}"), wv, ws),
                    "title" => c.set(&mut when.title, wv, ws, wv.as_str().map(|x| Some(x.into())), &format!("{pre}.when.{wk} must be a string.")),
                    "kind" => c.list(&mut when.kind, &format!("{pre}.when.{wk}"), wv, ws),
                    "state" => c.list(&mut when.state, &format!("{pre}.when.{wk}"), wv, ws),
                    "label" => c.list(&mut when.label, &format!("{pre}.when.{wk}"), wv, ws),
                    "checks" => c.list(&mut when.checks, &format!("{pre}.when.{wk}"), wv, ws)),
                "then" => (saw, then) = (true, self.then(&format!("{pre}.then"), v, s)),
                _ => self.unk(&pre, k, s),
            }
        }
        if !saw {
            self.push(sp, format!("{pre} is missing \"then\"."));
        }
        then.map(|then| Rule { name, enabled, when, then })
    }
    fn then(&mut self, p: &str, item: &Item, sp: Span) -> Option<Then> {
        const H: &str =
            "\"archive\", \"highlight\", \"alert\", \"mute\", { group = \"Releases\" } or { snooze = { hours = N } }";
        let s = item.span().or(sp);
        if let Some(v) = item.as_str() {
            let mut out = None;
            let m = match v.replace('-', "_").as_str() {
                "archive" => Some(Some(Then::Archive)),
                "highlight" => Some(Some(Then::Highlight)),
                "alert" => Some(Some(Then::Alert)),
                "mute" => Some(Some(Then::Mute)),
                _ => None,
            };
            self.set(&mut out, item, s, m, &format!("{p} is \"{v}\". Use {H}."));
            return out;
        }
        let Some(t) = item.as_table_like() else {
            self.push(s, format!("{p} must be {H}."));
            return None;
        };
        if let Some(group) = t.get("group") {
            if let Some(name) = group.as_str().filter(|s| !s.trim().is_empty()) {
                return Some(Then::Group(name.into()));
            }
            self.push(group.span().or(s), format!("{p}.group must be a non-empty string."));
            return None;
        }
        let mut hours = None;
        walk!(self, p, item, s.clone(), |c, k, v, sp|
            "snooze" => walk!(c, &format!("{p}.snooze"), v, sp, |c, sk, sv, ss|
                "hours" => c.set(&mut hours, sv, ss, sv.as_integer().and_then(|n| u32::try_from(n).ok()).map(Some), &format!("{p}.snooze.hours must be a non-negative integer."))));
        if hours.is_none()
            && t.get("snooze").is_none_or(|v| v.as_table_like().is_some_and(|st| st.get("hours").is_none()))
        {
            self.push(s, format!("{p} must be {H}."));
        }
        hours.map(|hours| Then::Snooze { hours })
    }
}

#[test]
fn tab_and_merge_preferences() {
    let (s, problems) = Settings::parse("[tabs]\nrestore='pinned'\n[merge]\nmethod='squash'");
    assert!(problems.is_empty());
    assert_eq!(s.tabs.restore, Restore::Pinned);
    assert_eq!(s.merge.method, MergeMethod::Squash);
    let (s, problems) = Settings::parse("[tabs]\nrestore='wrong'\n[merge]\nmethod=false");
    assert_eq!(problems.len(), 2);
    assert_eq!(s.tabs.restore, Restore::All);
    assert_eq!(s.merge.method, MergeMethod::Last);
}

#[test]
fn an_initial_branch_can_be_set_or_left_to_git() {
    let (s, problems) = Settings::parse("[git]\ninitial_branch=' trunk '");
    assert!(problems.is_empty());
    assert_eq!(s.git.initial_branch, "trunk");
    let (s, problems) = Settings::parse("[git]\ninitial_branch=false");
    assert_eq!(problems.len(), 1);
    assert!(s.git.initial_branch.is_empty());
}

#[test]
fn history_defaults_to_recording_and_pauses_on_an_invalid_value() {
    assert!(Settings::parse("").0.history.record);
    let (settings, problems) = Settings::parse("history.record = 1");
    assert!(!settings.history.record);
    assert!(!problems.is_empty());
    let (settings, problems) = Settings::parse("history = false");
    assert!(!settings.history.record);
    assert!(!problems.is_empty());
    let (settings, problems) = Settings::parse("history.record = false");
    assert!(!settings.history.record);
    assert!(problems.is_empty());
}

#[test]
fn view_scrolling_settings_default_and_validate() {
    let defaults = Settings::parse("").0.view;
    assert_eq!(defaults.header, Header::Stays);
    assert_eq!(defaults.lists, Lists::Page);
    let (s, problems) = Settings::parse("[view]\nheader = 'scrolls'\nlists = 'box'");
    assert!(problems.is_empty());
    assert_eq!(s.view.header, Header::Scrolls);
    assert_eq!(s.view.lists, Lists::Box);
    let (s, problems) = Settings::parse("[view]\nheader = 'nope'\nlists = 'nope'");
    assert_eq!(problems.len(), 2);
    assert_eq!(s.view.header, Header::Stays);
    assert_eq!(s.view.lists, Lists::Page);
}

#[test]
fn alert_previews_defaults_on_and_fails_closed_on_wrong_type() {
    assert!(Settings::parse("").0.alerts.previews);
    let (s, problems) = Settings::parse("[alerts]\npreviews = false");
    assert!(problems.is_empty());
    assert!(!s.alerts.previews);
    let (s, problems) = Settings::parse("[alerts]\npreviews = 'yes'");
    assert_eq!(problems.len(), 1);
    assert!(!s.alerts.previews);
}

#[test]
fn tab_thread_title_parses_modes_and_falls_back_to_title_on_invalid_value() {
    assert_eq!(Settings::parse("").0.tabs.thread_title, ThreadTitle::Title);
    let (s, problems) = Settings::parse("[tabs]\nthread_title = 'number'");
    assert!(problems.is_empty());
    assert_eq!(s.tabs.thread_title, ThreadTitle::Number);
    let (s, problems) = Settings::parse("[tabs]\nthread_title = 'repository'");
    assert!(problems.is_empty());
    assert_eq!(s.tabs.thread_title, ThreadTitle::Repository);
    let (s, problems) = Settings::parse("[tabs]\nthread_title = 'bogus'");
    assert_eq!(problems.len(), 1);
    assert_eq!(s.tabs.thread_title, ThreadTitle::Title);
}
