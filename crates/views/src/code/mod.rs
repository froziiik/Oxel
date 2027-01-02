//! Code browsing pages: repository home, folder/file browser, blame, commits, commit, compare, refs, and code search.

mod about;
mod about_form;
mod activity;
mod blame;
mod blame_ignored;
mod branch_tools;
mod cite;
mod clone_search;
mod code_query;
mod code_search;
mod commit;
mod commit_filter;
mod commit_marks;
mod commit_talk;
mod commits;
mod compare;
mod contributors;
mod default_branch;
mod deployments;
pub(crate) mod documents;
pub(crate) mod file;
mod folder;
mod fork_bar;
pub(crate) mod kinds;
mod license;
mod line_tools;
mod lines;
mod mac_results;
mod outline;
mod people;
mod refs;
mod save;
mod symbol_search;
#[cfg(test)]
pub(crate) mod testing;
mod title;
mod uses;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use github::{
    code::{
        BranchSummary, ContentEntry, Contributor, EntryCommit, GitTree, Languages, Release, TagItem,
        parse_commit_checks, parse_commit_count, parse_folder_commits,
    },
    insights::ContributorStats,
    models::{CommitItem, Repository},
};
use gpui_kit::{prelude::*, *};
use render::html::Block;
use store::Change;
use sync::{Action, Health, PageState, Priority, Want, code as wants, profile, transfers::Wanted};
use ui::{
    ActiveLook, Button, ButtonVariants, DropdownMenu, Input, InputEvent, InputState, Octicon, Scrollbar, Spinner,
    TextBetween, color, keep_selection, menu_item, octicon, time,
};

use crate::{
    Page, Route, autolink, avatar,
    bits::{
        author, folder_tint, gutter, hstack, leads_to, page_column, page_room, page_row, row_height, strong, vstack,
    },
    content::{Draw, FindMark, Fold, OnFold, OnJump, scan_block, text_between},
    find::{self, Find, Findable, LeftOut},
    hub, refused,
    repos::{Making, setup},
};

pub use activity::ActivityPage;
pub use blame::BlamePage;
pub use code_search::CodeSearchPage;
pub use commit::CommitPage;
pub use commits::CommitsPage;
pub use compare::ComparePage;
pub use deployments::DeploymentsPage;
pub(crate) use deployments::pull_line as deployed_line;
pub use people::PeoplePage;
pub use refs::{BranchesPage, TagsPage};
pub use symbol_search::{NamedSymbol, best_symbols, symbols_in_clone, symbols_in_file};
pub use title::page_heading;
#[cfg(test)]
pub(crate) use title::refused_repo_actions;
pub(crate) use title::releases_or_tags;
use title::repo_title;

use file::FileView;
pub use file::is_markdown;

gpui_kit::actions!(
    code,
    [Next, Previous, Open, GoToFile, CopyPermalink, OpenBlame, EditThis, JumpToLine, Leave, Refresh, SendComment]
);

pub(crate) fn keys() -> Vec<crate::keys::Key> {
    use crate::keys::key;
    let nav = Some("Code && !Input");
    let page = Some("Code");
    vec![
        key("cmd-enter", SendComment, Some("Code"), "Send comment", "Code"),
        key("cmd-enter", SendComment, Some("Discussion"), "Send comment", "Code"),
        key("home", crate::keys::FirstRow, Some("CodeSearchList && !Input"), "First row", "Code"),
        key("end", crate::keys::LastRow, Some("CodeSearchList && !Input"), "Last loaded row", "Code"),
        key("j", Next, nav, "Next item", "Code"),
        key("down", Next, nav, "Next item", "Code"),
        key("k", Previous, nav, "Previous item", "Code"),
        key("up", Previous, nav, "Previous item", "Code"),
        key("enter", Open, nav, "Open", "Code"),
        key("t", GoToFile, nav, "Go to file", "Code"),
        key("y", CopyPermalink, nav, "Copy permalink", "Code"),
        key("b", OpenBlame, nav, "Open blame", "Code"),
        key("l", JumpToLine, nav, "Jump to line", "Code"),
        key("e", EditThis, nav, "Edit file", "Code"),
        key("cmd-r", Refresh, page, "Refresh", "Code"),
        key("escape", Leave, Some("Code > Input"), "Go back", "Code"),
        key("escape", Leave, page, "Go back", "Code"),
    ]
}

/// Background refresh interval for mutable refs (60 seconds).
pub const FRESH: u64 = 60;
/// When to ask again for contributor statistics that GitHub still counts, in seconds.
const CONTRIBUTOR_AGAIN: [u64; 3] = [3, 10, 30];

/// Full commit SHAs are immutable and never need refreshing.
pub fn max_age_for(rev: &str) -> u64 {
    if wants::is_full_sha(rev) { u64::MAX } else { FRESH }
}

pub fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}m", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// A number in full, as in "12,851".
pub fn with_commas(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// What the button to the history says. As on github.com, only a repository's front page has the count.
fn history_label(commits: Option<u64>) -> String {
    match commits {
        Some(1) => "1 Commit".into(),
        Some(n) => format!("{} Commits", with_commas(n)),
        None => "History".into(),
    }
}

/// Linguist-inspired accent colors for the languages bar (0xRRGGBBAA).
pub fn language_color(lang: &str) -> u32 {
    match lang {
        "Rust" => 0xdea584ff,
        "TypeScript" => 0x3178c6ff,
        "JavaScript" => 0xf1e05aff,
        "Python" => 0x3572a5ff,
        "Go" => 0x00add8ff,
        "C" => 0x555555ff,
        "C++" => 0xf34b7dff,
        "C#" => 0x178600ff,
        "Java" => 0xb07219ff,
        "Swift" => 0xf05138ff,
        "Kotlin" => 0xa97bffff,
        "Ruby" => 0x701516ff,
        "HTML" => 0xe34c26ff,
        "CSS" | "SCSS" => 0x563d7cff,
        "Shell" | "Bash" => 0x89e051ff,
        "TOML" => 0x9c4221ff,
        "YAML" => 0xcb171eff,
        "JSON" => 0x292929ff,
        "Markdown" => 0x083fa1ff,
        _ => 0x8b949eff,
    }
}

/// Unified loading / offline / error / empty placeholder for all code pages.
pub fn state_box(
    account: u64,
    state: &PageState,
    empty_msg: &'static str,
    on_retry: Rc<dyn Fn(&mut App)>,
    cx: &App,
) -> AnyElement {
    state_box_with(account, state, empty_msg, on_retry, None, cx)
}

/// Same as [`state_box`], showing static gray placeholder bars of `(rows, row_height)` while loading.
pub fn state_box_outline(
    account: u64,
    state: &PageState,
    empty_msg: &'static str,
    on_retry: Rc<dyn Fn(&mut App)>,
    outline: (usize, f32),
    cx: &App,
) -> AnyElement {
    state_box_with(account, state, empty_msg, on_retry, Some(outline), cx)
}

fn state_box_with(
    account: u64,
    state: &PageState,
    empty_msg: &'static str,
    on_retry: Rc<dyn Fn(&mut App)>,
    outline: Option<(usize, f32)>,
    cx: &App,
) -> AnyElement {
    let p = cx.palette();
    let offline = hub(cx).read(cx).engine.status(account).health == Health::Offline;
    if let Some(error) = &state.error {
        return vstack(10.)
            .flex_1()
            .items_center()
            .justify_center()
            .p(px(24.))
            .child(if offline {
                refused::failed(account, "You're offline. Nothing saved for this page yet.", Octicon::CloudOffline, cx)
            } else {
                refused::failed(account, error, Octicon::Alert, cx)
            })
            .child(Button::new("retry-page").small().label("Try again").on_click(move |_, _, cx| on_retry(cx)))
            .into_any_element();
    }
    if state.loading {
        if let Some((rows, height)) = outline {
            return crate::bits::outline_rows(rows, height, p).flex_1().into_any_element();
        }
        return vstack(10.)
            .flex_1()
            .items_center()
            .justify_center()
            .p(px(24.))
            .child(Spinner::new())
            .child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child("Loading…"))
            .into_any_element();
    }
    if offline {
        return vstack(8.)
            .flex_1()
            .items_center()
            .justify_center()
            .p(px(24.))
            .child(octicon(Octicon::CloudOffline, p.fg_muted).size(px(24.)))
            .child(div().text_color(color(p.fg_muted)).child("You're offline. Showing what's saved."))
            .into_any_element();
    }
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.))
        .child(div().text_color(color(p.fg_muted)).child(empty_msg))
        .into_any_element()
}

/// Scores a fuzzy subsequence match of `query` against `path` (higher is better).
pub fn fuzzy_match(query: &str, path: &str) -> Option<i32> {
    let q: Vec<char> = query.trim().to_lowercase().chars().collect();
    if q.is_empty() {
        return Some(0);
    }
    let lower: Vec<char> = path.to_lowercase().chars().collect();
    let (folder, file_name) = path.split_at(path.rfind('/').map_or(0, |i| i + 1));
    let file_start = folder.to_lowercase().chars().count();
    let file_name = &file_name.to_lowercase();

    let mut qi = 0;
    let mut score = 0i32;
    let mut prev_matched = false;
    for (pi, &ch) in lower.iter().enumerate() {
        if qi < q.len() && ch == q[qi] {
            score += 10;
            if prev_matched {
                score += 15;
            }
            if pi == 0 || lower[pi - 1] == '/' || lower[pi - 1] == '_' || lower[pi - 1] == '-' || lower[pi - 1] == '.' {
                score += 12;
            }
            if pi >= file_start {
                score += 8;
            }
            prev_matched = true;
            qi += 1;
        } else {
            prev_matched = false;
        }
    }
    if qi < q.len() {
        return None;
    }
    if file_name == query.trim().to_lowercase().as_str() {
        score += 200;
    } else if file_name.starts_with(&query.trim().to_lowercase()) {
        score += 80;
    }
    score -= (path.len() as i32).min(120) / 4;
    Some(score)
}

/// Returns indices into `paths` sorted by descending fuzzy match score.
pub fn fuzzy_find_files(query: &str, paths: &[String]) -> Vec<usize> {
    let mut scored: Vec<(usize, i32)> =
        paths.iter().enumerate().filter_map(|(i, p)| fuzzy_match(query, p).map(|s| (i, s))).collect();
    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| paths[a.0].cmp(&paths[b.0])));
    scored.into_iter().map(|(i, _)| i).collect()
}

pub use folder::{FolderRow, build_folder_entries};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BrowseRow {
    /// The repository's name, across the page.
    Title,
    /// GitHub is still filling the repository.
    Making,
    /// Nobody pushed anything yet.
    Setup,
    /// The branch, and ways to a file.
    Controls,
    /// How far a fork is from where it came from.
    Fork,
    BranchComparison,
    /// Why there are no files to show.
    State,
    LatestCommit,
    ParentDir,
    Entry(usize),
    ShowAllEntries,
    ReadmeHead,
    ReadmeBlock(usize),
    /// Room below, for when what is about the repository is longer than its files.
    Rest,
}

/// Folders with more entries than this many batches show the rest without their last commits.
const MOST_BATCHES: usize = 10;

/// The user's forks rarely change, and making one asks again.
const MY_FORKS_FRESH: u64 = 10 * 60;
/// Where the column on the right starts: below the name, level with the branch.
const ABOUT_TOP: f32 = title::HEIGHT + 24.;
/// Room below the last thing on the page.
const REST: f32 = 32.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefPickerTab {
    Branches,
    Tags,
}

pub struct CodePage {
    account: u64,
    repo: String,
    /// `""` means the repository's default branch.
    rev: String,
    path: String,
    /// The lines a link pointed at.
    lines: Option<(usize, usize)>,
    keys: HashSet<String>,
    repo_info: Option<Repository>,
    tree: Option<Arc<GitTree>>,
    /// Resolved rev used for fetching when `rev` is empty, kept stable so HEAD and default branch are never fetched twice.
    load_rev: String,
    /// True once folder contents/tree have settled (or failed), so README never renders above files and jumps down.
    files_settled: bool,
    entries: Vec<FolderRow>,
    entry_commits: Vec<Option<EntryCommit>>,
    submodules: BTreeMap<String, String>,
    symlink_targets: HashMap<String, String>,
    entries_unfolded: bool,
    latest_commit: Option<CommitItem>,
    latest_checks: Option<github::code::CommitChecks>,
    /// Who changed this file, from its last commits, and whether there are older ones.
    people: Vec<contributors::Person>,
    more_people: bool,
    /// Commits up to `rev`. Only known at the top of the repository.
    commit_count: Option<u64>,
    readme_blocks: Vec<Block>,
    /// `(store_key, path, body_hash)` of `readme_blocks`, to avoid re-parsing unchanged documents on unrelated page updates.
    readme_source: Option<(String, String, u64)>,
    readme_mode: settings::ReadmeDisplay,
    readme_expanded: bool,
    read_minutes: usize,
    /// README, license and the like of this folder, and which one shows.
    documents: Vec<documents::Document>,
    document: usize,
    license: Option<github::code::LicenseDetail>,
    citation: Option<cite::Citation>,
    folds: HashSet<Fold>,
    languages: Languages,
    contributors: Vec<Contributor>,
    contributor_tries: usize,
    contributor_retry: Option<Task<()>>,
    /// Where it runs now.
    packages: Vec<github::packages::Package>,
    package_requests: crate::packages::Requests,
    deployed: Option<github::activity::DeploymentsAnswer>,
    latest_release: Option<Release>,
    /// GitHub still fills this repository, which was just made.
    making: Option<Making>,
    look_again: Option<Task<()>>,
    /// Nothing was ever pushed here.
    empty: bool,
    /// Where this is a fork of, and how far this branch is from there.
    upstream: Option<String>,
    apart: Option<fork_bar::Apart>,
    comparison_key: Option<String>,
    comparison: Option<(String, String, fork_bar::Apart)>,
    syncing: bool,
    branches: Vec<BranchSummary>,
    on_branch: bool,
    tags: Vec<TagItem>,
    /// True once we know `path` points to a file (not a folder).
    is_file: bool,
    file_view: Option<Entity<FileView>>,
    /// A download of the whole repository.
    /// Branch names with slashes: attempted once when GitHub answers 404.
    branch_repair_tried: bool,
    rows: Vec<BrowseRow>,
    list: ListState,
    rest: Pixels,
    selected: Option<usize>,
    /// Branch / tag picker dropdown.
    picker_open: bool,
    picker_tab: RefPickerTab,
    picker_input: Entity<InputState>,
    /// "Go to file" fuzzy finder (`t`).
    finder_open: bool,
    finder_input: Entity<InputState>,
    finder_files: Vec<String>,
    finder_matches: Vec<usize>,
    finder_selected: usize,
    find: Find,
    find_hits: Vec<(usize, usize)>,
    closed_folds: Vec<Fold>,
    /// Focus handle for the Star button group, to prefetch star lists on keyboard focus.
    star_focus: FocusHandle,
    focus: FocusHandle,
}

impl CodePage {
    pub fn new(
        account: u64,
        repo: String,
        rev: String,
        path: String,
        lines: Option<(usize, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let picker_input = cx.new(|cx| InputState::new(window, cx).placeholder("Find a branch or tag…"));
        cx.subscribe(&picker_input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();

        let finder_input = cx.new(|cx| InputState::new(window, cx).placeholder("Go to file…"));
        cx.subscribe_in(&finder_input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                let q = this.finder_input.read(cx).value().to_string();
                this.finder_matches = fuzzy_find_files(&q, &this.finder_files);
                this.finder_selected = 0;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                if let Some(&idx) = this.finder_matches.get(this.finder_selected)
                    && let Some(path) = this.finder_files.get(idx).cloned()
                {
                    this.finder_open = false;
                    this.navigate(this.rev.clone(), path, window, cx);
                }
            }
            _ => {}
        })
        .detach();

        let hub = hub(cx).clone();
        cx.subscribe_in(&hub, window, |this, _, change: &Change, window, cx| match change {
            Change::Page(acc, key)
                if *acc == this.account && (this.keys.contains(key) || this.comparison_key.as_ref() == Some(key)) =>
            {
                this.reload(Some(key), window, cx);
                if *key == sync::insights::contributors(&this.repo).key() {
                    this.retry_contributors(cx);
                }
            }
            Change::Outbox(acc) if *acc == this.account => {
                if this.apart.is_some() {
                    this.follow_sync(cx);
                }
                cx.notify();
            }
            Change::Image(_) | Change::Transfers => cx.notify(),
            _ => {}
        })
        .detach();
        cx.subscribe(&hub, |this, hub, _: &crate::SettingsChanged, cx| {
            let mode = hub.read(cx).settings.code.readme;
            if this.readme_mode == mode {
                return;
            }
            this.readme_mode = mode;
            if mode != settings::ReadmeDisplay::Collapsed {
                this.readme_expanded = false;
            }
            if !this.is_file {
                let rev = this.effective_rev();
                if mode != settings::ReadmeDisplay::Hide && this.path.is_empty() {
                    this.want(wants::readme(&this.repo, &rev), max_age_for(&rev), cx);
                }
                let changed = this.reload_documents(&rev, cx);
                this.arrange_rows_with(changed);
                find::refresh(this, cx);
                cx.notify();
            }
        })
        .detach();

        let star_focus = cx.focus_handle();
        cx.on_focus(&star_focus, window, |this: &mut Self, _, cx| {
            if crate::hub(cx).read(cx).engine.has_scope(this.account, sync::me::SCOPE) == Some(true) {
                this.want(sync::star_lists::for_repo(&this.repo), 60, cx);
            }
        })
        .detach();
        let load_rev = if rev.is_empty() {
            hub.read(cx).default_branch(account, &repo).unwrap_or_else(|| "HEAD".into())
        } else {
            rev.clone()
        };
        let mut this = Self {
            account,
            repo,
            rev,
            load_rev,
            path,
            lines,
            keys: HashSet::new(),
            repo_info: None,
            tree: None,
            files_settled: false,
            entries: vec![],
            entry_commits: vec![],
            submodules: BTreeMap::new(),
            symlink_targets: HashMap::new(),
            entries_unfolded: false,
            latest_commit: None,
            latest_checks: None,
            people: vec![],
            more_people: false,
            commit_count: None,
            readme_blocks: vec![],
            readme_source: None,
            readme_mode: hub.read(cx).settings.code.readme,
            readme_expanded: false,
            read_minutes: 0,
            documents: vec![],
            document: 0,
            license: None,
            citation: None,
            folds: HashSet::new(),
            languages: Languages::new(),
            contributors: vec![],
            contributor_tries: 0,
            contributor_retry: None,
            packages: vec![],
            package_requests: Default::default(),
            deployed: None,
            latest_release: None,
            making: None,
            look_again: None,
            empty: false,
            upstream: None,
            apart: None,
            comparison_key: None,
            comparison: None,
            syncing: false,
            branches: vec![],
            on_branch: false,
            tags: vec![],
            is_file: false,
            file_view: None,
            branch_repair_tried: false,
            rows: vec![],
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            rest: px(REST),
            selected: None,
            picker_open: false,
            picker_tab: RefPickerTab::Branches,
            picker_input,
            finder_open: false,
            finder_input,
            finder_files: vec![],
            finder_matches: vec![],
            finder_selected: 0,
            find: Find::new("Find in document…", window, cx),
            find_hits: vec![],
            closed_folds: vec![],
            star_focus,
            focus: cx.focus_handle(),
        };
        this.keys.insert(profile::repo_head(&this.repo).key());
        this.keys.insert(sync::star_lists::for_repo(&this.repo).key());
        if this.path.is_empty() {
            this.want(sync::repos::my_forks(), MY_FORKS_FRESH, cx);
        }
        this.reload(None, window, cx);
        this.ask(max_age_for(&this.effective_rev()), cx);
        if this.empty {
            this.look_whether_filled(cx);
        }
        this
    }

    fn look_whether_filled(&mut self, cx: &App) {
        self.want(wants::repository(&self.repo), 0, cx);
        self.want(profile::repo_head(&self.repo), 0, cx);
    }

    /// Whether there is something in the repository, and whether GitHub is done with it.
    fn check_filled(&mut self, cx: &mut Context<Self>) {
        let head = hub(cx).read(cx).repo_head(self.account, &self.repo);
        let was_waiting = self.empty || self.making.is_some();
        let filled = head.as_ref().is_some_and(|h| !h.is_empty) && self.repo_info.is_some();
        self.empty = head.as_ref().is_some_and(|h| h.is_empty);
        self.making = Making::of(self.account, &self.repo, cx);
        // A template can be empty itself. Then there is nothing more to wait for.
        if self.making.as_ref().is_some_and(|m| filled || m.is_late() && head.is_some()) {
            Making::is_done(self.account, &self.repo, cx);
            self.making = None;
        }
        if was_waiting && self.making.is_none() && filled {
            self.ask(0, cx);
        }
        if self.making.is_some() && self.look_again.is_none() {
            self.look_again = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(3)).await;
                    let waits = this.update(cx, |this, cx| {
                        cx.notify();
                        let waits = this.making.as_ref().is_some_and(|m| !m.is_late());
                        if waits {
                            this.look_whether_filled(cx);
                        }
                        waits
                    });
                    if !matches!(waits, Ok(true)) {
                        return;
                    }
                }
            }));
        }
        self.upstream = head.filter(|h| h.is_fork).and_then(|h| h.parent).map(|p| p.name_with_owner);
    }

    /// How far this branch of a fork is from the same one upstream.
    fn compare_with_upstream(&mut self, cx: &App) {
        let rev = self.effective_rev();
        let upstream = self.upstream.clone().filter(|_| self.path.is_empty() && rev != "HEAD" && !self.empty);
        self.apart = None;
        if let Some(upstream) = upstream {
            let want = fork_bar::want(&self.repo, &upstream, &rev);
            if !self.keys.contains(&want.key()) {
                self.want(want.clone(), FRESH, cx);
            }
            self.apart = hub(cx).read(cx).saved::<fork_bar::Apart>(self.account, &want).map(|a| *a);
        }
    }

    /// Shows the new files once GitHub synced the fork.
    fn follow_sync(&mut self, cx: &mut Context<Self>) {
        let waits = hub(cx).read(cx).store.outbox(Some(self.account)).unwrap_or_default().iter().any(|entry| {
            let action = serde_json::from_str::<Action>(&entry.action);
            matches!(action, Ok(Action::SyncFork { repo, .. }) if repo == self.repo)
        });
        if std::mem::replace(&mut self.syncing, waits) && !waits {
            self.ask(0, cx);
        }
        self.list.remeasure();
        cx.notify();
    }

    fn effective_rev(&self) -> String {
        if !self.rev.is_empty() { self.rev.clone() } else { self.load_rev.clone() }
    }

    fn want(&mut self, want: Want, max_age: u64, cx: &App) {
        self.want_with(want, Priority::Now, max_age, cx);
    }

    /// Asks again a little later if GitHub still counts the contributors.
    fn retry_contributors(&mut self, cx: &mut Context<Self>) {
        if self.contributor_retry.is_some() {
            return;
        }
        let want = sync::insights::contributors(&self.repo);
        let state = hub(cx).read(cx).engine.page_state(self.account, &want.key());
        if state.loading || !sync::insights::is_counting(&state) {
            return;
        }
        let Some(&pause) = CONTRIBUTOR_AGAIN.get(self.contributor_tries) else { return };
        self.contributor_tries += 1;
        let (account, repo) = (self.account, self.repo.clone());
        self.contributor_retry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(pause)).await;
            let _ = this.update(cx, |this, cx| {
                this.contributor_retry = None;
                hub(cx).read(cx).engine.want(account, sync::insights::contributors(&repo), Priority::Background, 0);
                cx.notify();
            });
        }));
    }

    fn want_with(&mut self, want: Want, priority: Priority, max_age: u64, cx: &App) {
        self.keys.insert(want.key());
        hub(cx).read(cx).engine.want(self.account, want, priority, max_age);
    }

    fn ask(&mut self, max_age: u64, cx: &App) {
        let rev = self.effective_rev();
        if self.path.is_empty() {
            // Secondary metadata runs in the background so the 4 fetchers stay free for files and README.
            self.want_with(wants::latest_releases(&self.repo), Priority::Background, FRESH, cx);
            self.keys.insert(wants::releases(&self.repo).key());
            self.want_with(sync::activity::deployments(&self.repo, None, None), Priority::Background, FRESH, cx);
            self.want_with(wants::contributors(&self.repo), Priority::Background, FRESH, cx);
            self.want_with(sync::insights::contributors(&self.repo), Priority::Background, FRESH, cx);
            self.want_with(wants::languages(&self.repo), Priority::Background, FRESH, cx);
            self.want_with(wants::commit_count(&self.repo, &rev), Priority::Background, max_age, cx);
            if self.readme_mode != settings::ReadmeDisplay::Hide {
                self.want(wants::readme(&self.repo, &rev), max_age, cx);
            }
        }
        // Priority::Now is LIFO (push_front), so push in reverse of desired fetch order.
        self.want(wants::tree(&self.repo, &rev, true), max_age, cx);
        self.want(wants::commits(&self.repo, &rev, &self.path, 1), max_age, cx);
        if !self.is_file {
            self.want(wants::contents(&self.repo, &rev, &self.path), max_age, cx);
        }
        self.want(wants::repository(&self.repo), FRESH, cx);
    }

    fn navigate(&mut self, rev: String, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.rev = rev;
        self.load_rev = if self.rev.is_empty() {
            self.repo_info
                .as_ref()
                .map(|r| r.default_branch.clone())
                .filter(|b| !b.is_empty())
                .or_else(|| hub(cx).read(cx).default_branch(self.account, &self.repo))
                .unwrap_or_else(|| "HEAD".into())
        } else {
            self.rev.clone()
        };
        self.path = path.trim_matches('/').to_string();
        self.lines = None;
        self.is_file = false;
        self.document = 0;
        self.entries.clear();
        self.files_settled = false;
        self.entry_commits.clear();
        self.submodules.clear();
        self.symlink_targets.clear();
        self.latest_commit = None;
        self.latest_checks = None;
        self.commit_count = None;
        self.comparison = None;
        self.comparison_key = None;
        self.readme_source = None;
        self.readme_expanded = false;
        // Another place starts at its top.
        self.rows.clear();
        self.list.reset(0);
        self.selected = None;
        self.picker_open = false;
        self.finder_open = false;
        self.branch_repair_tried = false;
        self.reload(None, window, cx);
        self.ask(max_age_for(&self.effective_rev()), cx);
        self.focus.clone().focus(window, cx);
        cx.notify();
    }

    fn reload(&mut self, changed: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let store = hub(cx).read(cx).store.clone();
        let repo_key = wants::repository(&self.repo).key();
        if changed.is_none() || changed == Some(repo_key.as_str()) {
            self.repo_info = store.page_as(self.account, &repo_key).ok().flatten();
        }
        let new_default = self.repo_info.as_ref().map(|r| r.default_branch.clone()).unwrap_or_default();
        self.check_filled(cx);
        self.compare_with_upstream(cx);

        let rev = self.effective_rev();

        // Branches & tags (if fetched for picker or slash-branch repair).
        let br_key = wants::branches_rest(&self.repo).key();
        if (changed.is_none() || changed == Some(br_key.as_str()))
            && let Ok(Some(list)) = store.list::<BranchSummary>(self.account, &br_key)
        {
            self.branches = list;
        }
        // Deep links to a non-default branch need the branch list once to confirm it's a branch (not a tag/SHA).
        if !self.rev.is_empty()
            && !new_default.is_empty()
            && self.rev != new_default
            && !wants::is_full_sha(&self.rev)
            && self.path.is_empty()
            && self.branches.is_empty()
            && !self.keys.contains(&br_key)
        {
            self.want(wants::branches_rest(&self.repo), FRESH, cx);
        }
        self.on_branch = rev == new_default || self.branches.iter().any(|branch| branch.name == rev);
        self.comparison = None;
        if self.on_branch && !new_default.is_empty() && rev != new_default && self.path.is_empty() && !self.empty {
            let want = wants::compare(&self.repo, &format!("{new_default}...{rev}"));
            let key = want.key();
            if self.comparison_key.as_ref() != Some(&key) {
                self.comparison_key = Some(key);
                hub(cx).read(cx).engine.want(self.account, want.clone(), Priority::Now, FRESH);
            }
            let cached = hub(cx).read(cx).saved::<fork_bar::Apart>(self.account, &want).map(|a| *a).or_else(|| {
                // Reuse BranchesPage's GraphQL cache immediately (its compare counts are reversed).
                let gql_key = wants::branches(&self.repo, &new_default).key();
                let data = store.page_as::<github::code::GqlBranchesData>(self.account, &gql_key).ok()??;
                let nodes = data.repository?.refs.nodes;
                let node = nodes.into_iter().find(|n| n.name == rev)?;
                let c = node.compare?;
                Some(fork_bar::Apart { ahead_by: c.behind_by, behind_by: c.ahead_by })
            });
            self.comparison = cached.map(|a| (new_default, rev.clone(), a));
        } else {
            self.comparison_key = None;
        }
        let tg_key = wants::tags(&self.repo).key();
        if (changed.is_none() || changed == Some(tg_key.as_str()))
            && let Ok(Some(list)) = store.list::<TagItem>(self.account, &tg_key)
        {
            self.tags = list;
        }

        // Slash-branch 404 repair: if tree or contents failed with 404 and path is non-empty, try moving segments into rev.
        let tree_key = wants::tree(&self.repo, &rev, true).key();
        let contents_key = wants::contents(&self.repo, &rev, &self.path).key();
        let engine = hub(cx).read(cx).engine.clone();
        let is_404 = |k: &str| {
            engine
                .page_state(self.account, k)
                .error
                .is_some_and(|e| e.to_lowercase().contains("not found") || e.contains("404"))
        };
        if !self.branch_repair_tried && !self.path.is_empty() && (is_404(&tree_key) || is_404(&contents_key)) {
            if self.branches.is_empty() {
                self.want(wants::branches_rest(&self.repo), FRESH, cx);
            } else {
                self.branch_repair_tried = true;
                let combined = format!("{}/{}", self.rev, self.path);
                if let Some(matched) = self
                    .branches
                    .iter()
                    .filter(|b| combined == b.name || combined.starts_with(&format!("{}/", b.name)))
                    .max_by_key(|b| b.name.len())
                {
                    let new_rev = matched.name.clone();
                    let new_path = combined.strip_prefix(&new_rev).unwrap_or("").trim_start_matches('/').to_string();
                    self.rev = new_rev;
                    self.on_branch = true;
                    self.path = new_path;
                    self.ask(FRESH, cx);
                    return;
                }
            }
        }

        // Recursive tree (skip multi-MB JSON re-parse on unrelated updates).
        if (changed.is_none() || changed == Some(tree_key.as_str()) || self.tree.is_none())
            && let Ok(Some(tree)) = store.page_as::<GitTree>(self.account, &tree_key)
        {
            let tree = Arc::new(tree);
            self.finder_files = tree.tree.iter().filter(|e| e.kind == "blob").map(|e| e.path.clone()).collect();
            if self.finder_open {
                let q = self.finder_input.read(cx).value().to_string();
                self.finder_matches = fuzzy_find_files(&q, &self.finder_files);
            }
            if !self.path.is_empty()
                && let Some(entry) = tree.tree.iter().find(|e| e.path == self.path)
            {
                self.is_file = entry.kind == "blob";
            }
            self.tree = Some(tree);
        }

        // Folder contents (may also reveal single file when tree isn't loaded yet).
        if !self.is_file
            && (changed.is_none()
                || changed == Some(contents_key.as_str())
                || changed == Some(tree_key.as_str())
                || self.entries.is_empty())
        {
            if let Ok(Some(list)) = store.page_as::<Vec<ContentEntry>>(self.account, &contents_key) {
                self.entries = folder::entries_from_contents(&list, self.tree.as_deref());
            } else if let Ok(Some(single)) = store.page_as::<ContentEntry>(self.account, &contents_key)
                && matches!(single.kind.as_str(), "file" | "symlink")
            {
                self.is_file = true;
            } else if let Some(tree) = &self.tree {
                self.entries = build_folder_entries(tree, &self.path);
            }
        }
        self.reload_folder_extras(&rev, cx);

        // Latest commit for current path.
        let commits_key = wants::commits(&self.repo, &rev, &self.path, 1).key();
        if (changed.is_none() || changed == Some(commits_key.as_str()))
            && let Ok(Some(list)) = store.page_as::<Vec<CommitItem>>(self.account, &commits_key)
        {
            self.people = if self.is_file { contributors::file_people(&list) } else { vec![] };
            self.more_people = list.len() >= 30;
            self.latest_commit = list.into_iter().next();
        }
        if let Some(sha) = self.latest_commit.as_ref().map(|c| c.sha.clone()).filter(|sha| wants::is_full_sha(sha)) {
            let want = wants::commit_checks(&self.repo, std::slice::from_ref(&sha));
            let checks_key = want.key();
            if changed.is_none() || changed == Some(checks_key.as_str()) || changed == Some(commits_key.as_str()) {
                let saved = store.page_as::<serde_json::Value>(self.account, &checks_key).ok().flatten();
                self.latest_checks = saved.and_then(|answer| parse_commit_checks(&answer, 1).remove(&sha));
            }
            let running = self.latest_checks.is_some_and(|c| c.state == github::lists::CheckState::Running);
            if running || !self.keys.contains(&checks_key) {
                self.want(want, FRESH, cx);
            }
        }

        // Last commit per folder entry, a batch of them at a time.
        if !self.is_file && !self.entries.is_empty() {
            let need_commits = changed.is_none()
                || changed == Some(contents_key.as_str())
                || changed == Some(tree_key.as_str())
                || changed.is_some_and(|k| k.starts_with("graphql:FolderCommits:"))
                || self.entry_commits.len() != self.entries.len();
            if need_commits {
                let paths: Vec<String> = self.entries.iter().map(|e| e.path.clone()).collect();
                self.entry_commits = vec![None; paths.len()];
                for (n, batch) in paths.chunks(wants::MAX_FOLDER_COMMITS).take(MOST_BATCHES).enumerate() {
                    let want = wants::folder_commits(&self.repo, &rev, batch);
                    let key = want.key();
                    if let Ok(Some(val)) = store.page_as::<serde_json::Value>(self.account, &key) {
                        let from = n * wants::MAX_FOLDER_COMMITS;
                        let found = parse_folder_commits(&val, batch.len());
                        self.entry_commits.splice(from..from + batch.len(), found);
                    } else if !self.keys.contains(&key) {
                        self.want(want, max_age_for(&rev), cx);
                    }
                }
            }
        }

        // Repo home extras: commit count, README, languages, latest release.
        if self.path.is_empty() {
            let count_key = wants::commit_count(&self.repo, &rev).key();
            if (changed.is_none() || changed == Some(count_key.as_str()))
                && let Ok(Some(answer)) = store.page_as::<serde_json::Value>(self.account, &count_key)
            {
                self.commit_count = parse_commit_count(&answer);
            }
            let lang_key = wants::languages(&self.repo).key();
            if (changed.is_none() || changed == Some(lang_key.as_str()))
                && let Ok(Some(langs)) = store.page_as::<Languages>(self.account, &lang_key)
            {
                self.languages = langs;
            }
            let deployed = sync::activity::deployments(&self.repo, None, None).key();
            if changed.is_none() || changed == Some(deployed.as_str()) {
                self.deployed = store.page_as(self.account, &deployed).ok().flatten();
            }
            let stats_key = sync::insights::contributors(&self.repo).key();
            let contrib_key = wants::contributors(&self.repo).key();
            if changed.is_none() || changed == Some(stats_key.as_str()) || changed == Some(contrib_key.as_str()) {
                let stats = store
                    .page_as::<Vec<ContributorStats>>(self.account, &stats_key)
                    .ok()
                    .flatten()
                    .map(|list| contributors::from_stats(&list))
                    .filter(|list| !list.is_empty());
                if let Some(list) = stats {
                    self.contributors = list;
                } else if let Ok(Some(list)) = store.page_as::<Vec<Contributor>>(self.account, &contrib_key) {
                    self.contributors = list;
                }
            }
            if hub(cx).read(cx).engine.has_scope(self.account, "read:packages") == Some(true)
                && let Some((login, _)) = self.repo.split_once('/')
            {
                self.packages = self.package_requests.lists(self.account, login, None, Some(&self.repo), 3600, cx);
                self.keys.extend(self.package_requests.keys.iter().cloned());
            } else {
                self.packages.clear();
            }
            let rel_key = wants::releases(&self.repo).key();
            let latest_rel_key = wants::latest_releases(&self.repo).key();
            if changed.is_none() || changed == Some(rel_key.as_str()) || changed == Some(latest_rel_key.as_str()) {
                let rels = store
                    .page_as::<Vec<Release>>(self.account, &rel_key)
                    .ok()
                    .flatten()
                    .or_else(|| store.page_as::<Vec<Release>>(self.account, &latest_rel_key).ok().flatten());
                if let Some(rels) = rels {
                    self.latest_release = rels.into_iter().find(|r| !r.draft);
                }
            }
        }
        let readme_changed = if self.is_file {
            let had = !self.readme_blocks.is_empty();
            self.readme_blocks.clear();
            self.readme_source = None;
            self.readme_expanded = false;
            had
        } else {
            self.reload_documents(&rev, cx)
        };
        self.reload_citation(&rev, cx);

        // Ensure FileView exists when viewing a file.
        let sha = self.latest_commit.as_ref().map(|c| c.sha.clone()).unwrap_or_default();
        if self.is_file {
            let tree_data = self.tree.clone();
            match &self.file_view {
                Some(fv) => {
                    let path = self.path.clone();
                    fv.update(cx, |fv, cx| fv.set_target(rev.clone(), sha, path, tree_data, cx));
                }
                None => {
                    let view = cx.weak_entity();
                    let on_pick = Rc::new(move |new_path: String, window: &mut Window, cx: &mut App| {
                        let _ = view.update(cx, |this, cx| {
                            this.navigate(this.rev.clone(), new_path, window, cx);
                        });
                    });
                    let (account, repo, path) = (self.account, self.repo.clone(), self.path.clone());
                    let lines = self.lines;
                    let page_focus = self.focus.clone();
                    let fv = cx.new(|cx| {
                        let mut f =
                            FileView::new(account, repo, rev.clone(), path, lines, tree_data, on_pick, window, cx);
                        f.set_commit_sha(sha);
                        f.set_page_focus(page_focus);
                        f
                    });
                    self.file_view = Some(fv);
                }
            }
        }

        self.files_settled = !self.entries.is_empty()
            || !hub(cx)
                .read(cx)
                .engine
                .page_state(self.account, &wants::contents(&self.repo, &self.effective_rev(), &self.path).key())
                .loading;
        self.arrange_rows_with(readme_changed);
        if !self.is_file && readme_changed {
            find::refresh(self, cx);
        }
        cx.notify();
    }

    fn arrange_rows(&mut self) {
        self.arrange_rows_with(true);
    }

    fn arrange_rows_with(&mut self, remeasure_unchanged: bool) {
        let mut rows = Vec::new();
        if self.path.is_empty() {
            rows.push(BrowseRow::Title);
        }
        if self.making.is_some() {
            self.show_rows(vec![BrowseRow::Making], remeasure_unchanged);
            return;
        }
        if self.empty && self.path.is_empty() {
            rows.push(BrowseRow::Setup);
            self.show_rows(rows, remeasure_unchanged);
            return;
        }
        rows.push(BrowseRow::Controls);
        if self.comparison.is_some() {
            rows.push(BrowseRow::BranchComparison);
        }
        if self.apart.is_some() {
            rows.push(BrowseRow::Fork);
        }
        if self.latest_commit.is_some() {
            rows.push(BrowseRow::LatestCommit);
        }
        if !self.path.is_empty() {
            rows.push(BrowseRow::ParentDir);
        }
        let visible = self.visible_entry_count();
        if self.selected.is_some_and(|i| i >= visible) {
            self.selected = None;
        }
        rows.extend(folder::entry_rows(self.entries.len(), self.path.is_empty(), self.entries_unfolded));
        if self.entries.is_empty() {
            rows.push(BrowseRow::State);
        }
        if self.files_settled
            && self.readme_mode != settings::ReadmeDisplay::Hide
            && (!self.readme_blocks.is_empty() || self.document > 0)
        {
            rows.push(BrowseRow::ReadmeHead);
            if self.readme_mode == settings::ReadmeDisplay::Show || self.readme_expanded || self.document > 0 {
                rows.extend((0..self.readme_blocks.len()).map(BrowseRow::ReadmeBlock));
            }
        }
        rows.push(BrowseRow::Rest);
        self.show_rows(rows, remeasure_unchanged);
    }

    fn show_rows(&mut self, rows: Vec<BrowseRow>, remeasure_unchanged: bool) {
        if rows == self.rows {
            if remeasure_unchanged {
                self.list.remeasure();
            }
            return;
        }
        let same = self.rows.iter().zip(&rows).take_while(|(a, b)| a == b).count();
        let max_tail = self.rows.len().min(rows.len()) - same;
        let tail = self.rows.iter().rev().zip(rows.iter().rev()).take(max_tail).take_while(|(a, b)| a == b).count();
        let old_len = self.rows.len();
        let new_len = rows.len();
        self.rows = rows;
        self.list.splice(same..old_len - tail, new_len - same - tail);
    }

    fn toggle_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker_open = !self.picker_open;
        if self.picker_open {
            self.finder_open = false;
            self.want(wants::branches_rest(&self.repo), FRESH, cx);
            self.want(wants::tags(&self.repo), FRESH, cx);
            self.picker_input.update(cx, |i, cx| {
                i.set_value("", window, cx);
                i.focus(window, cx);
            });
        } else {
            self.focus.clone().focus(window, cx);
        }
        cx.notify();
    }

    fn open_finder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finder_open = true;
        self.picker_open = false;
        let rev = self.effective_rev();
        self.want(wants::tree(&self.repo, &rev, true), max_age_for(&rev), cx);
        self.finder_matches = fuzzy_find_files("", &self.finder_files);
        self.finder_selected = 0;
        self.finder_input.update(cx, |i, cx| {
            i.set_value("", window, cx);
            i.focus(window, cx);
        });
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.finder_open {
            let count = self.finder_matches.len().min(100);
            if count > 0 {
                self.finder_selected = self.finder_selected.saturating_add_signed(by).min(count - 1);
                cx.notify();
            }
            return;
        }
        let visible = self.visible_entry_count();
        if self.is_file || visible == 0 {
            return;
        }
        let next = match self.selected {
            Some(i) => i.min(visible - 1).saturating_add_signed(by).min(visible - 1),
            None => 0,
        };
        self.selected = Some(next);
        if let Some(row_idx) = self.rows.iter().position(|r| *r == BrowseRow::Entry(next)) {
            self.list.scroll_to_reveal_item(row_idx);
        }
        cx.notify();
    }

    /// The branch for a page that changes files. An empty one is the default branch there too.
    fn zip(&self) -> Wanted {
        Wanted::zip(&self.repo, &self.rev, &self.effective_rev())
    }

    fn upload_route(&self) -> Route {
        Route::UploadFiles { repo: self.repo.clone(), rev: self.rev.clone(), folder: self.path.clone() }
    }

    /// New files, and what else changes a folder.
    fn add_menu(&self) -> impl IntoElement + use<> {
        let account = self.account;
        let (repo, rev, folder) = (self.repo.clone(), self.rev.clone(), self.path.clone());
        let new = Route::NewFile { repo: repo.clone(), rev: rev.clone(), folder: folder.clone() };
        let upload = self.upload_route();
        let delete = (!folder.is_empty()).then_some(Route::DeleteFile { repo, rev, path: folder });
        let add = Button::new("add-file").icon(Octicon::Plus).dropdown_caret(true).tooltip("Add file");
        add.accessibility_label("Add file").flex_none().dropdown_menu(move |menu, _, _| {
            let to = |route: Route| {
                move |e: &ClickEvent, _: &mut Window, cx: &mut App| {
                    let (route, background) = (route.clone(), e.modifiers().secondary(cx));
                    hub(cx).clone().update(cx, |h, cx| h.open(account, route, background, cx));
                }
            };
            let menu = menu
                .item(menu_item("Create new file", Octicon::FileAdded).on_click(to(new.clone())))
                .item(menu_item("Upload files", Octicon::Upload).on_click(to(upload.clone())));
            match delete.clone() {
                Some(delete) => {
                    let item = menu_item("Delete this folder", Octicon::Trash);
                    menu.separator().item(item.on_click(to(delete)))
                }
                None => menu,
            }
        })
    }

    /// Files that were dropped on the list go to the page that uploads them.
    fn dropped(&mut self, files: &ExternalPaths, cx: &mut Context<Self>) {
        let (account, route, files) = (self.account, self.upload_route(), files.paths().to_vec());
        hub(cx).clone().update(cx, |hub, cx| {
            hub.dropped = files;
            hub.open(account, route, false, cx);
        });
    }

    fn controls_bar(&self, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let rev_label = if self.rev.is_empty() {
            self.repo_info
                .as_ref()
                .map(|r| r.default_branch.clone())
                .filter(|s| !s.is_empty())
                .or_else(|| (self.load_rev != "HEAD").then(|| self.load_rev.clone()))
                .unwrap_or_else(|| "…".into())
        } else {
            self.rev.clone()
        };
        let repo_name = self.repo.split('/').next_back().unwrap_or(&self.repo).to_string();
        let parts: Vec<&str> = self.path.split('/').filter(|s| !s.is_empty()).collect();

        let mut crumbs = hstack(4.).flex_1().min_w_0().overflow_hidden().text_size(px(16.));
        if !parts.is_empty() {
            crumbs = crumbs.child(
                crate::bits::link_menu(
                    div()
                        .id("crumb-root")
                        .role(Role::Link)
                        .aria_label(format!("Root of {repo_name}"))
                        .cursor_pointer()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(p.fg_link))
                        .hover(|s| s.underline()),
                    self.account,
                    Route::Code { repo: self.repo.clone(), rev: self.rev.clone(), path: String::new() },
                )
                .on_click(cx.listener(|this, _, window, cx| this.navigate(this.rev.clone(), String::new(), window, cx)))
                .child(repo_name),
            );
            let mut acc = String::new();
            for (i, part) in parts.iter().enumerate() {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(part);
                let is_last = i + 1 == parts.len();
                let target = acc.clone();
                crumbs = crumbs.child(div().text_color(color(p.fg_muted)).child("/")).child(
                    div()
                        .id(("crumb", i))
                        .role(Role::Link)
                        .aria_label((*part).to_string())
                        .when(!is_last, |d| {
                            let route =
                                Route::Code { repo: self.repo.clone(), rev: self.rev.clone(), path: target.clone() };
                            crate::bits::link_menu(
                                d.cursor_pointer().text_color(color(p.fg_link)).hover(|s| s.underline()),
                                self.account,
                                route,
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.navigate(this.rev.clone(), target.clone(), window, cx);
                            }))
                        })
                        .when(is_last, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child((*part).to_string()),
                );
            }
        }

        let account = self.account;
        let search_route = Route::CodeSearch { repo: Some(self.repo.clone()), query: String::new() };
        let compare_route = Route::Compare { repo: self.repo.clone(), range: String::new() };

        // "12 Branches" and "3 Tags", which are pages of their own.
        let head = hub(cx).read(cx).repo_head(account, &self.repo).filter(|_| parts.is_empty());
        let links = head.into_iter().flat_map(|head| {
            let link = |id: &'static str, icon, n: u64, one: &str, many: &str, route: Route| {
                let (count, word) = (format_count(n), if n == 1 { one } else { many });
                let link = hstack(4.).id(id).aria_label(format!("{count} {word}")).flex_none().h(px(32.)).px(px(8.));
                leads_to(link.rounded(px(6.)).text_color(color(p.fg_muted)), account, route)
                    .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                    .child(octicon(icon, p.fg_muted).mr(px(4.)))
                    .child(strong(count).text_color(color(p.fg_default)))
                    .child(div().font_weight(FontWeight::MEDIUM).child(word.to_string()))
            };
            let (branches, tags) = (head.branches.total_count, head.tags.total_count);
            [
                link(
                    "branches",
                    Octicon::GitBranch,
                    branches,
                    "Branch",
                    "Branches",
                    Route::Branches(self.repo.clone()),
                ),
                link("tags", Octicon::Tag, tags, "Tag", "Tags", Route::Tags(self.repo.clone())),
            ]
        });
        let links: Vec<_> = links.collect();

        let field = hstack(8.)
            .id("go-to-file")
            .role(Role::Button)
            .aria_label("Go to file")
            .flex_initial()
            .w(px(206.))
            .min_w(px(110.))
            .h(px(32.))
            .px(px(12.))
            .rounded(px(6.))
            .border_1()
            .border_color(color(p.control_border_rest))
            .text_color(color(p.fg_muted))
            .cursor_text()
            .hover(|s| s.border_color(color(p.border_emphasis)))
            .on_click(cx.listener(|this, _, window, cx| this.open_finder(window, cx)))
            .child(octicon(Octicon::Search, p.fg_muted))
            .child(div().flex_1().min_w_0().truncate().child("Go to file"))
            .child(title::key_hint("t", p));
        let more = Button::new("more").icon(Octicon::KebabHorizontal).accessibility_label("More").dropdown_menu(
            move |menu, _, _| {
                let to = |route: Route| {
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        let route = route.clone();
                        hub(cx).clone().update(cx, |h, cx| h.open(account, route, false, cx));
                    }
                };
                let compare = menu_item("Compare changes", Octicon::GitCompare);
                let search = menu_item("Search code", Octicon::Search);
                menu.item(compare.on_click(to(compare_route.clone()))).item(search.on_click(to(search_route.clone())))
            },
        );

        let archived = hub(cx).read(cx).repo_head(account, &self.repo).is_some_and(|head| head.is_archived);
        let can_add = !self.is_file && !archived && !wants::is_full_sha(&self.rev);
        let add = can_add.then(|| self.add_menu());

        hstack(8.)
            .w_full()
            .flex_none()
            .pt(px(if parts.is_empty() { 24. } else { 16. }))
            .pb(px(16.))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .child(ui::guard_menu_trigger(
                        Button::new("ref-picker")
                            .icon(Octicon::GitBranch)
                            .label(rev_label.clone())
                            .tooltip(rev_label.clone())
                            .max_w(px(240.))
                            .dropdown_caret(true)
                            .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                                if !ui::take_closed_trigger(e, window, cx) {
                                    this.toggle_picker(window, cx);
                                }
                            })),
                        self.picker_open,
                    ))
                    .when(self.picker_open, |d| {
                        let below = div().absolute().top(px(36.)).left_0();
                        let below = below.on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.picker_open = false;
                            cx.notify();
                        }));
                        d.child(deferred(below.child(self.picker_popover(cx))).with_priority(1))
                    }),
            )
            .when_some(
                self.repo_info.as_ref().filter(|info| {
                    self.on_branch
                        && !info.default_branch.is_empty()
                        && !self.rev.is_empty()
                        && self.rev != info.default_branch
                }),
                |row, info| {
                    row.child(
                        Button::new("default-branch-jump")
                            .ghost()
                            .icon(Octicon::Home)
                            .accessibility_label("Go to default branch")
                            .tooltip(format!("Go to {}", info.default_branch))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.navigate(String::new(), this.path.clone(), window, cx)
                            })),
                    )
                },
            )
            .when(self.on_branch, |row| row.child(ui::copy_branch_button("copy-current-branch", rev_label)))
            .child(hstack(0.).flex_none().children(links))
            .child(crumbs)
            .child(field)
            .children(add.map(|add| div().flex_none().child(add)))
            .child(more)
            .when(parts.is_empty(), |d| {
                let wanted = self.zip();
                let zip: Rc<dyn Fn(&mut App)> = Rc::new(move |cx| {
                    hub(cx).read(cx).engine.download(account, wanted.clone());
                });
                let head = hub(cx).read(cx).repo_head(account, &self.repo);
                let template = head.is_some_and(|h| h.is_template);
                d.when(template, |d| d.child(title::use_template(account, &self.repo))).child(title::code_button(
                    account,
                    &self.repo,
                    self.effective_rev().to_string(),
                    !template,
                    zip.clone(),
                    cx,
                ))
            })
    }

    fn picker_popover(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let needle = self.picker_input.read(cx).value().to_lowercase();
        let current = self.effective_rev();
        let names: Vec<String> = match self.picker_tab {
            RefPickerTab::Branches => self
                .branches
                .iter()
                .map(|b| b.name.clone())
                .filter(|n| needle.is_empty() || n.to_lowercase().contains(&needle))
                .take(50)
                .collect(),
            RefPickerTab::Tags => self
                .tags
                .iter()
                .map(|t| t.name.clone())
                .filter(|n| needle.is_empty() || n.to_lowercase().contains(&needle))
                .take(50)
                .collect(),
        };
        let tab_btn = |id: &'static str, label: &'static str, tab: RefPickerTab| {
            let on = self.picker_tab == tab;
            div()
                .id(id)
                .role(Role::Tab)
                .aria_label(label)
                .aria_selected(on)
                .px(px(10.))
                .py(px(4.))
                .rounded(px(4.))
                .text_size(px(12.))
                .cursor_pointer()
                .when(on, |d| d.bg(color(p.bg_neutral_muted)).font_weight(FontWeight::SEMIBOLD))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.picker_tab = tab;
                    cx.notify();
                }))
                .child(label)
        };
        let items: Vec<AnyElement> = names
            .into_iter()
            .enumerate()
            .map(|(i, name)| {
                let active = name == current;
                let pick = name.clone();
                hstack(8.)
                    .id(("ref-opt", i))
                    .role(Role::ListItem)
                    .aria_label(name.clone())
                    .aria_selected(active)
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.navigate(pick.clone(), this.path.clone(), window, cx);
                    }))
                    .child(
                        div().w(px(14.)).children(active.then(|| octicon(Octicon::Check, p.fg_default).size(px(13.)))),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .into_any_element()
            })
            .collect();

        vstack(6.)
            .id("ref-picker-popover")
            .occlude()
            .w(px(300.))
            .max_h(px(340.))
            .p(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(color(p.overlay_border))
            .bg(color(p.overlay_bg))
            .shadow_lg()
            .child(Input::new(&self.picker_input).aria_label("Filter branches or tags"))
            .child(hstack(4.).child(tab_btn("pick-branches", "Branches", RefPickerTab::Branches)).child(tab_btn(
                "pick-tags",
                "Tags",
                RefPickerTab::Tags,
            )))
            .child(
                div()
                    .id("ref-picker-scroll")
                    .flex_1()
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .when(items.is_empty(), |d| {
                        d.child(
                            div()
                                .p(px(12.))
                                .text_size(px(12.))
                                .text_color(color(p.fg_muted))
                                .child("No matches.")
                                .when(!needle.is_empty(), |d| {
                                    d.child(Button::new("clear-ref-filter").small().label("Clear filter").on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.picker_input.update(cx, |input, cx| {
                                                input.set_value("", window, cx);
                                                input.focus(window, cx);
                                            });
                                        }),
                                    ))
                                }),
                        )
                    })
                    .children(items),
            )
    }

    fn finder_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let rows: Vec<AnyElement> = self
            .finder_matches
            .iter()
            .take(40)
            .enumerate()
            .map(|(row_i, &file_i)| {
                let path = self.finder_files[file_i].clone();
                let selected = row_i == self.finder_selected;
                let pick = path.clone();
                hstack(8.)
                    .id(("finder-row", row_i))
                    .role(Role::ListItem)
                    .aria_label(path.clone())
                    .aria_selected(selected)
                    .px(px(12.))
                    .py(px(6.))
                    .cursor_pointer()
                    .bg(color(if selected { p.control_transparent_bg_selected } else { p.overlay_bg }))
                    .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.finder_open = false;
                        this.navigate(this.rev.clone(), pick.clone(), window, cx);
                    }))
                    .child(octicon(Octicon::File, p.fg_muted).size(px(14.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(cx.look().code_font.clone())
                            .text_size(px(12.))
                            .child(path),
                    )
                    .into_any_element()
            })
            .collect();

        vstack(0.)
            .id("file-finder")
            .occlude()
            .w(px(560.))
            .max_h(px(420.))
            .rounded(px(10.))
            .overflow_hidden()
            .border_1()
            .border_color(color(p.overlay_border))
            .bg(color(p.overlay_bg))
            .shadow_lg()
            .child(div().p(px(8.)).border_b_1().border_color(color(p.border_default)).child(
                Input::new(&self.finder_input).prefix(octicon(Octicon::Search, p.fg_muted)).aria_label("Go to file"),
            ))
            .child(
                div()
                    .id("file-finder-list")
                    .flex_1()
                    .max_h(px(340.))
                    .overflow_y_scroll()
                    .when(rows.is_empty(), |d| {
                        d.child(
                            div().p(px(16.)).text_center().text_color(color(p.fg_muted)).child("No matching files."),
                        )
                    })
                    .children(rows),
            )
    }

    fn latest_commit_row(&self, c: &CommitItem, now: i64, cx: &App) -> Div {
        let p = cx.palette();
        let account = self.account;
        let who = c
            .author
            .as_ref()
            .map(|u| u.login.clone())
            .or_else(|| c.commit.author.as_ref().map(|a| a.name.clone()))
            .unwrap_or_default();
        let pic = c.author.as_ref().map(|u| u.avatar_url.clone()).unwrap_or_default();
        let when = c.commit.committer.as_ref().map(|a| time::timestamp(&a.date, now));
        let commit_route = Route::Commit { repo: self.repo.clone(), sha: c.sha.clone() };
        let history = Route::Commits { repo: self.repo.clone(), rev: self.effective_rev(), path: self.path.clone() };
        let message = div().id("latest-commit-msg").aria_label(c.title().to_string()).flex_1().min_w_0().truncate();
        let small = || div().flex_none().text_size(px(12.)).text_color(color(p.fg_muted));
        let history = Button::new("folder-history")
            .small()
            .ghost()
            .icon(Octicon::History)
            .label(history_label(self.commit_count))
            .on_click(move |e, _, cx| {
                let r = history.clone();
                hub(cx).clone().update(cx, |h, cx| h.open(account, r, e.modifiers().secondary(cx), cx));
            });
        let checks = self.latest_checks.map(|ch| {
            commit_marks::checks_link("latest-commit-checks", ch, account, self.repo.clone(), c.sha.clone(), cx)
        });
        hstack(8.)
            .w_full()
            .bg(color(p.bg_muted))
            .child(avatar(account, &pic, 20., cx))
            .child(author(account, c.author.as_ref(), &who))
            .child(
                leads_to(message, account, commit_route)
                    .text_color(color(p.fg_muted))
                    .hover(|s| s.text_color(color(p.fg_link)))
                    .child(c.title().to_string()),
            )
            .children(contributors::faces(account, &self.people, self.more_people, cx))
            .children(checks)
            .child(crate::cards::pointed(
                small().font_family(cx.look().code_font.clone()).child(short_sha(&c.sha).to_string()),
                account,
                crate::cards::Subject::Commit { repo: self.repo.clone(), rev: c.sha.clone() },
            ))
            .child(small().children(when))
            // A file has this among its own buttons.
            .children((!self.is_file).then_some(history))
    }

    /// A line of the file table. The columns are GitHub's: 40% for the name, 136 for the time.
    fn file_line(&self, id: impl Into<ElementId>, icon: Octicon, tint: u32, cx: &App) -> Stateful<Div> {
        let p = cx.palette();
        hstack(8.)
            .id(id)
            .role(Role::ListItem)
            .w_full()
            .h(row_height(41., 32., cx))
            .px(px(16.))
            .border_l_1()
            .border_r_1()
            .border_b_1()
            .border_color(color(p.border_default))
            .cursor_pointer()
            .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
            .child(octicon(icon, tint))
    }

    fn browse_row(&self, index: usize, now: i64, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(index).copied() else { return div().into_any_element() };
        let p = cx.palette();
        let account = self.account;
        let first = !self.rows[..index].iter().any(|r| matches!(r, BrowseRow::LatestCommit | BrowseRow::ParentDir));
        let last = !matches!(self.rows.get(index + 1), Some(BrowseRow::Entry(_) | BrowseRow::ShowAllEntries));

        let inner = match row {
            BrowseRow::Title => {
                let about = (!self.has_about(window)).then(|| self.description()).flatten();
                let refused_strip = refused::banners(&title::refused_repo_actions(account, &self.repo, cx), cx)
                    .map(|strip| div().pt(px(12.)).child(strip));
                div()
                    .w_full()
                    .child(repo_title(account, &self.repo, Some(&self.star_focus), cx))
                    .children(refused_strip)
                    .children(about.map(|text| {
                        div()
                            .pt(px(16.))
                            .text_size(px(16.))
                            .line_height(px(24.))
                            .child(autolink::plain("about", text, account, &self.repo, cx))
                    }))
                    .into_any_element()
            }
            BrowseRow::Making => match &self.making {
                Some(making) => setup::being_made(making, &self.repo, cx).into_any_element(),
                None => div().into_any_element(),
            },
            BrowseRow::Setup => setup::quick_setup(account, &self.repo, cx).pb(px(REST)).into_any_element(),
            BrowseRow::BranchComparison => {
                let Some((base, rev, counts)) = &self.comparison else { return div().into_any_element() };
                if rev != &self.rev {
                    return div().into_any_element();
                }
                let text = format!("{} {base}.", counts.words());
                let route = Route::Compare { repo: self.repo.clone(), range: format!("{base}...{rev}") };
                let link = div()
                    .id("compare-default")
                    .aria_label(text.clone())
                    .text_color(color(p.fg_link))
                    .hover(|s| s.underline())
                    .child(format!("{base}."));
                hstack(4.)
                    .w_full()
                    .flex_wrap()
                    .mb(px(12.))
                    .p(px(12.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color(p.border_default))
                    .child(counts.words())
                    .child(leads_to(link, account, route))
                    .into_any_element()
            }
            BrowseRow::Fork => match (&self.upstream, self.apart) {
                (Some(upstream), Some(apart)) => {
                    let branch = &self.effective_rev();
                    fork_bar::ForkBar { account, repo: &self.repo, upstream, branch, apart }.draw(cx).into_any_element()
                }
                _ => div().into_any_element(),
            },
            BrowseRow::Controls => self.controls_bar(cx).into_any_element(),
            BrowseRow::Rest => div().h(self.rest).into_any_element(),
            BrowseRow::State => {
                let key = wants::contents(&self.repo, &self.effective_rev(), &self.path).key();
                let state = hub(cx).read(cx).engine.page_state(account, &key);
                let view = cx.weak_entity();
                let retry = move |cx: &mut App| {
                    let _ = view.update(cx, |this, cx| {
                        this.ask(0, cx);
                        cx.notify();
                    });
                };
                let state = state_box_outline(
                    account,
                    &state,
                    "This folder is empty.",
                    Rc::new(retry),
                    (6, f32::from(row_height(41., 32., cx))),
                    cx,
                );
                div().w_full().min_h(px(240.)).flex().child(state).into_any_element()
            }
            BrowseRow::LatestCommit => {
                let Some(c) = &self.latest_commit else { return div().into_any_element() };
                let row = self.latest_commit_row(c, now, cx).h(px(54.)).pl(px(16.)).pr(px(8.));
                row.border_1().border_color(color(p.border_default)).rounded_t(px(6.)).into_any_element()
            }
            BrowseRow::ParentDir => {
                let parent = self.path.rsplit_once('/').map_or(String::new(), |(p, _)| p.to_string());
                let route = Route::Code { repo: self.repo.clone(), rev: self.rev.clone(), path: parent.clone() };
                crate::bits::link_menu(
                    self.file_line("parent-dir", Octicon::FileDirectoryFill, folder_tint(p), cx)
                        .aria_label("Parent folder")
                        .when(self.latest_commit.is_none(), |d| d.border_t_1().rounded_t(px(6.)))
                        .when(last, |d| d.rounded_b(px(6.))),
                    self.account,
                    route,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.navigate(this.rev.clone(), parent.clone(), window, cx);
                }))
                .child(strong(".."))
                .into_any_element()
            }
            BrowseRow::Entry(i) => self.entry_row(i, first, last, now, cx),
            BrowseRow::ShowAllEntries => self.show_all_entries_row(cx),
            BrowseRow::ReadmeHead => self.document_tabs(cx),
            BrowseRow::ReadmeBlock(b) => {
                let Some(block) = self.readme_blocks.get(b) else { return div().into_any_element() };
                let last = b + 1 == self.readme_blocks.len();
                let view = cx.weak_entity();
                let on_fold: OnFold = Rc::new(move |fold, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if !this.folds.remove(&fold) {
                            this.folds.insert(fold);
                        }
                        this.list.remeasure();
                        find::refresh(this, cx);
                        cx.notify();
                    });
                });
                let side = gutter(window);
                let room = self.room(window) - 2. - 2. * f32::from(side);
                let view = cx.weak_entity();
                let on_jump: OnJump = Rc::new(move |place, cx| {
                    let _ = view.update(cx, |this, cx| {
                        let Some(block) = render::html::place_of(&this.readme_blocks, place) else { return };
                        let Some(row) = this.rows.iter().position(|row| *row == BrowseRow::ReadmeBlock(block)) else {
                            return;
                        };
                        this.list.scroll_to(ListOffset { item_ix: row, offset_in_item: px(0.) });
                        cx.notify();
                    });
                });
                let mark = self.find.active_needle().map(|needle| {
                    let current =
                        self.find_hits.get(self.find.current).filter(|(block, _)| *block == b).map(|(_, occ)| *occ);
                    FindMark { needle, current }
                });
                let mut draw = Draw::new(account, 2, &self.folds, on_fold, room)
                    .document()
                    .jumps(on_jump)
                    .find(mark)
                    .at(b, b as u64);
                // A heading brings its own room above it.
                let above = if matches!(block, Block::Heading { .. }) { px(8.) } else { px(0.) };
                div()
                    .id(("readme-block", b))
                    .w_full()
                    .px(side)
                    .when(b == 0, |d| d.pt(side - above))
                    .pb(if last { side } else { px(16.) })
                    .border_l_1()
                    .border_r_1()
                    .when(last, |d| d.border_b_1().rounded_b(px(6.)))
                    .border_color(color(p.border_default))
                    .flex()
                    .flex_col()
                    .child(draw.block(block, Some(window), cx))
                    .into_any_element()
            }
        };

        let beside = self.has_about(window) && row != BrowseRow::Title;
        let inner = div().w_full().flex().flex_col().when(beside, |d| d.pr(px(about::WIDTH + about::GAP))).child(inner);
        page_row(window, inner).id(("browse-row", index)).into_any_element()
    }

    /// Whether there is a column on the right.
    fn has_about(&self, window: &Window) -> bool {
        let files = !self.empty && self.making.is_none();
        self.path.is_empty() && files && window.viewport_size().width >= px(1012.)
    }

    /// How wide the files are.
    fn room(&self, window: &Window) -> f32 {
        page_room(window) - if self.has_about(window) { about::WIDTH + about::GAP } else { 0. }
    }

    /// The column on the right. It isn't in the list, but scrolls with it.
    fn about_beside(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let scrolled = self.list.scroll_px_offset_for_scrollbar().y;
        let (list, view) = (self.list.clone(), cx.weak_entity());
        let last = self.rows.len().saturating_sub(2);
        let measure = move |bounds: Vec<Bounds<Pixels>>, _: &mut Window, cx: &mut App| {
            // The page ends where the longer of the two sides does.
            let Some((about, files)) = bounds.first().zip(list.bounds_for_item(last)) else { return };
            let end = list.viewport_bounds().top() + list.scroll_px_offset_for_scrollbar().y + px(ABOUT_TOP);
            let rest = (end + about.size.height - files.bottom()).max(px(REST));
            let view = view.clone();
            cx.defer(move |cx| {
                let _ = view.update(cx, |this, cx| {
                    if (this.rest - rest).abs() > px(0.5) {
                        this.rest = rest;
                        cx.notify();
                    }
                });
            });
        };
        let column = page_column(window).flex().justify_end();
        div()
            .absolute()
            .top(px(ABOUT_TOP) + scrolled)
            .left_0()
            .right_0()
            .child(column.on_children_prepainted(measure).child(self.about(cx)))
    }
}

impl Focusable for CodePage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for CodePage {
    fn window_title(&self, _: &App) -> SharedString {
        if self.on_branch
            && !self.rev.is_empty()
            && self
                .repo_info
                .as_ref()
                .is_some_and(|info| !info.default_branch.is_empty() && self.rev != info.default_branch)
        {
            format!("{} · {} — Oxel", self.repo, self.rev).into()
        } else {
            "Oxel".into()
        }
    }

    fn actions(&self, cx: &mut Context<Self>) -> Vec<crate::PageAction> {
        title::repo_actions(self.account, &self.repo, cx)
    }

    fn scroll_top(&self, _: &App) -> Option<Pixels> {
        if self.is_file {
            return None;
        }
        Some(crate::bits::list_scroll_top(&self.list))
    }

    fn title(&self, _: &App) -> SharedString {
        if self.path.is_empty() {
            self.repo.clone().into()
        } else {
            let leaf = self.path.rsplit('/').next().unwrap_or(&self.path);
            let short = self.repo.split('/').next_back().unwrap_or(&self.repo);
            format!("{leaf} · {short}").into()
        }
    }

    fn heading(&self, _: &App) -> SharedString {
        self.repo.replace('/', " / ").into()
    }

    fn icon(&self, cx: &App) -> (Octicon, u32) {
        let icon = if self.path.is_empty() { Octicon::Repo } else { Octicon::Code };
        (icon, cx.palette().fg_muted)
    }

    fn picture(&self, cx: &App) -> Option<(u64, String, bool)> {
        // Only the repository itself. The icon of a file says more than its owner.
        let head = hub(cx).read(cx).repo_head(self.account, &self.repo).filter(|_| self.path.is_empty())?;
        Some((self.account, head.owner.avatar_url, true))
    }

    fn route(&self) -> Option<Route> {
        if self.rev.is_empty() && self.path.is_empty() {
            Some(Route::Repo(self.repo.clone()))
        } else {
            let (repo, rev, path) = (self.repo.clone(), self.rev.clone(), self.path.clone());
            Some(match self.lines {
                Some((from, to)) => Route::Lines { repo, rev, path, from, to },
                None => Route::Code { repo, rev, path },
            })
        }
    }
}

impl Findable for CodePage {
    fn find(&mut self) -> &mut Find {
        &mut self.find
    }

    fn look(&mut self, needle: &str, _cx: &mut Context<Self>) -> usize {
        let prev = self.find_hits.get(self.find.current).copied();
        self.find_hits.clear();
        self.closed_folds.clear();
        if needle.is_empty() {
            return 0;
        }
        for (b, block) in self.readme_blocks.iter().enumerate() {
            let scan = scan_block(2, b, block, &self.folds, needle);
            for occ in 0..scan.matches {
                self.find_hits.push((b, occ));
            }
            self.closed_folds.extend(scan.closed_folds);
        }
        self.find.current = find::keep_current(prev.as_ref(), &self.find_hits);
        self.find_hits.len()
    }

    fn go(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(&(block, _)) = self.find_hits.get(index)
            && let Some(row) = self.rows.iter().position(|r| *r == BrowseRow::ReadmeBlock(block))
        {
            self.list.scroll_to(ListOffset { item_ix: row, offset_in_item: px(0.) });
            cx.notify();
        }
    }

    fn left_out(&self, cx: &Context<Self>) -> Option<LeftOut> {
        let count = self.closed_folds.len();
        if count == 0 {
            return None;
        }
        let text = if count == 1 {
            "1 folded section isn't searched".into()
        } else {
            format!("{count} folded sections aren't searched").into()
        };
        let view = cx.weak_entity();
        Some(LeftOut {
            text,
            action: "Unfold".into(),
            open: Rc::new(move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    for fold in std::mem::take(&mut this.closed_folds) {
                        if !this.folds.remove(&fold) {
                            this.folds.insert(fold);
                        }
                    }
                    this.list.remeasure();
                    find::refresh(this, cx);
                    cx.notify();
                });
            }),
        })
    }

    fn give_back_focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.clone().focus(window, cx);
    }
}

impl Render for CodePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let body: AnyElement = if self.is_file
            && let Some(fv) = &self.file_view
        {
            let bar = page_column(window).max_w_full().child(self.controls_bar(cx));
            let file = div().flex_1().min_h_0().w_full().child(fv.clone());
            let latest = self.latest_commit.as_ref().map(|c| {
                let row = self.latest_commit_row(c, time::now(), cx).h(px(40.)).px(crate::bits::gutter(window));
                row.flex_none().border_t_1().border_color(color(p.border_default))
            });
            div().size_full().flex().flex_col().child(bar).children(latest).child(file).into_any_element()
        } else {
            let now = time::now();
            let view = cx.entity();
            let rows = list(self.list.clone(), move |i, window, cx| {
                view.update(cx, |this, cx| this.browse_row(i, now, window, cx))
            })
            .size_full();
            let view = cx.entity();
            let between: TextBetween = Rc::new(move |from, to, cx| {
                let this = view.read(cx);
                let account = this.account;
                text_between(from, to, cx, |b| {
                    let draw = Draw::new(account, 2, &this.folds, Rc::new(|_, _, _| {}), 0.).document();
                    Some((draw.at(b as usize, b), this.readme_blocks.get(b as usize)?))
                })
            });
            let rows = keep_selection(format!("readme {}", self.path), between, rows);
            div()
                .relative()
                .size_full()
                .overflow_hidden()
                .child(rows)
                .when(self.has_about(window), |d| d.child(self.about_beside(window, cx)))
                .child(Scrollbar::vertical(&self.list))
                .into_any_element()
        };

        div()
            .id("code-page")
            .key_context("Code Findable")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(color(p.bg_default))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Open, window, cx| {
                if this.finder_open {
                    if let Some(&idx) = this.finder_matches.get(this.finder_selected)
                        && let Some(path) = this.finder_files.get(idx).cloned()
                    {
                        this.finder_open = false;
                        this.navigate(this.rev.clone(), path, window, cx);
                    }
                } else if let Some(sel) = this.selected
                    && sel < this.visible_entry_count()
                {
                    this.open_entry(sel, false, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &GoToFile, window, cx| this.open_finder(window, cx)))
            .on_action(cx.listener(|this, _: &CopyPermalink, _, cx| {
                let url = if let Some(fv) = &this.file_view
                    && this.is_file
                {
                    fv.read(cx).permalink()
                } else {
                    let rev = this.latest_commit.as_ref().map_or_else(|| this.effective_rev(), |c| c.sha.clone());
                    Route::Code { repo: this.repo.clone(), rev, path: this.path.clone() }.url()
                };
                cx.write_to_clipboard(ClipboardItem::new_string(url));
            }))
            .on_action(cx.listener(|this, _: &EditThis, _, cx| {
                if this.is_file {
                    let (repo, rev, path) = (this.repo.clone(), this.rev.clone(), this.path.clone());
                    let (account, route) = (this.account, Route::EditFile { repo, rev, path });
                    hub(cx).clone().update(cx, |h, cx| h.open(account, route, false, cx));
                }
            }))
            .when(!self.is_file, |d| {
                d.drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(color(p.bg_accent_muted)))
                    .on_drop(cx.listener(|this, files: &ExternalPaths, _, cx| this.dropped(files, cx)))
            })
            .on_action(cx.listener(|this, _: &OpenBlame, _, cx| {
                if this.is_file {
                    let route =
                        Route::Blame { repo: this.repo.clone(), rev: this.effective_rev(), path: this.path.clone() };
                    let account = this.account;
                    hub(cx).clone().update(cx, |h, cx| h.open(account, route, false, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &find::Open, window, cx| {
                if this.is_file {
                    if let Some(fv) = &this.file_view {
                        fv.update(cx, |fv, cx| fv.open_find(window, cx));
                    }
                } else if !this.readme_blocks.is_empty() {
                    find::open(this, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &find::Next, _, cx| {
                if this.is_file {
                    if let Some(fv) = &this.file_view {
                        fv.update(cx, |fv, cx| find::step(fv, true, cx));
                    }
                } else {
                    find::step(this, true, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &find::Previous, _, cx| {
                if this.is_file {
                    if let Some(fv) = &this.file_view {
                        fv.update(cx, |fv, cx| find::step(fv, false, cx));
                    }
                } else {
                    find::step(this, false, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &find::Close, window, cx| {
                if this.is_file {
                    if let Some(fv) = &this.file_view {
                        fv.update(cx, |fv, cx| {
                            find::close(fv, window, cx);
                        });
                    }
                } else {
                    find::close(this, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &JumpToLine, window, cx| {
                if this.is_file
                    && let Some(fv) = &this.file_view
                {
                    fv.update(cx, |fv, cx| fv.open_jump(window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &Leave, window, cx| {
                if this.finder_open || this.picker_open {
                    this.finder_open = false;
                    this.picker_open = false;
                    this.focus.focus(window, cx);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                let mut handled = false;
                if !this.is_file && this.find.open {
                    this.find.open = false;
                    handled = true;
                }
                if let Some(fv) = &this.file_view {
                    handled |= fv.update(cx, |fv, cx| fv.close_find(cx));
                }
                if handled {
                    this.focus.clone().focus(window, cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                this.ask(0, cx);
                hub(cx).read(cx).engine.refresh_images(this.account);
                if this.comparison_key.is_some()
                    && let Some(info) = &this.repo_info
                {
                    let want = wants::compare(&this.repo, &format!("{}...{}", info.default_branch, this.rev));
                    hub(cx).read(cx).engine.want(this.account, want, Priority::Now, 0);
                }
                if let Some(fv) = &this.file_view
                    && this.is_file
                {
                    fv.update(cx, |fv, cx| fv.refresh(cx));
                }
                cx.notify();
            }))
            .children(save::bar(self.account, &self.zip(), cx))
            .when(!self.is_file && self.find.open, |d| d.child(find::bar(self, "Find in document", cx)))
            .child(body)
            .when(!self.entries.is_empty() && !self.is_file, |d| {
                let key = wants::contents(&self.repo, &self.effective_rev(), &self.path).key();
                d.when(hub(cx).read(cx).engine.page_state(self.account, &key).loading, |d| {
                    d.child(div().absolute().top_0().left_0().w_full().h(px(2.)).bg(color(p.fg_link)))
                })
            })
            .when(self.finder_open, |d| {
                d.child(
                    deferred(
                        div()
                            .absolute()
                            .inset_0()
                            .bg(color(p.overlay_backdrop_bg))
                            .flex()
                            .justify_center()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.finder_open = false;
                                    this.focus.clone().focus(window, cx);
                                    cx.notify();
                                }),
                            )
                            .child(div().mt(px(72.)).child(self.finder_overlay(cx))),
                    )
                    .with_priority(2),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use github::code::TreeEntry;

    use super::*;

    #[test]
    fn builds_folder_entries_dirs_first() {
        let tree = GitTree {
            sha: "abc".into(),
            truncated: false,
            tree: vec![
                TreeEntry { path: "README.md".into(), kind: "blob".into(), ..Default::default() },
                TreeEntry { path: "src".into(), kind: "tree".into(), ..Default::default() },
                TreeEntry { path: "src/main.rs".into(), kind: "blob".into(), ..Default::default() },
                TreeEntry { path: "src/net/http.rs".into(), kind: "blob".into(), ..Default::default() },
                TreeEntry { path: "Cargo.toml".into(), kind: "blob".into(), ..Default::default() },
            ],
        };
        let root = build_folder_entries(&tree, "");
        assert_eq!(root.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), vec!["src", "Cargo.toml", "README.md"]);
        assert!(root[0].is_dir);

        let src = build_folder_entries(&tree, "src");
        assert_eq!(src.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), vec!["net", "main.rs"]);
        assert!(src[0].is_dir);
    }

    #[test]
    fn history_button_counts_commits() {
        assert_eq!(history_label(None), "History");
        assert_eq!(history_label(Some(1)), "1 Commit");
        assert_eq!(history_label(Some(999)), "999 Commits");
        assert_eq!(history_label(Some(12_851)), "12,851 Commits");
        assert_eq!(history_label(Some(1_528_142)), "1,528,142 Commits");
    }

    #[test]
    fn fuzzy_file_finding_ranks_best_matches_first() {
        // Both paths are equally long, so the folder's alphabet makes no difference.
        assert_eq!(fuzzy_match("main", "文/main"), fuzzy_match("main", "abc/main"));
        let paths = vec![
            "crates/render/src/diff.rs".into(),
            "crates/views/src/code/file.rs".into(),
            "docs/file_format.md".into(),
            "src/file.rs".into(),
            "README.md".into(),
        ];
        let hits = fuzzy_find_files("file.rs", &paths);
        assert_eq!(paths[hits[0]], "src/file.rs");
        assert_eq!(paths[hits[1]], "crates/views/src/code/file.rs");
        assert!(!hits.contains(&4));
    }

    #[gpui_kit::test]
    fn first_visit_does_not_fetch_head_and_default_branch_twice(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let github = testing::demo(dir.path(), cx);
        let window = cx.add_window(|window, cx| {
            CodePage::new(1, "acme/rocket".into(), String::new(), String::new(), None, window, cx)
        });
        testing::until(cx, "folder entries loaded", |cx| {
            window.read_with(cx, |p, _| !p.entries.is_empty() && p.repo_info.is_some()).unwrap_or(false)
        });
        let paths: Vec<String> = github.requests().into_iter().map(|r| r.path).collect();
        let head_contents = paths.iter().any(|p| p.contains("/contents?ref=HEAD"));
        let main_contents = paths.iter().any(|p| p.contains("/contents?ref=main"));
        assert!(!(head_contents && main_contents), "fetched contents under both HEAD and main: {paths:?}");
        let head_tree = paths.iter().any(|p| p.contains("/git/trees/HEAD"));
        let main_tree = paths.iter().any(|p| p.contains("/git/trees/main"));
        assert!(!(head_tree && main_tree), "fetched tree under both HEAD and main: {paths:?}");
    }

    #[gpui_kit::test]
    fn about_contributors_use_stats_including_coauthors(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        crate::code::testing::install(dir.path(), cx);
        let stats = serde_json::json!([
            {"author": {"login": "coauthor", "avatar_url": "https://a"}, "total": 1, "weeks": []},
            {"author": {"login": "ada", "avatar_url": "https://b"}, "total": 42, "weeks": []},
            {"author": {"login": "mona", "avatar_url": "https://c"}, "total": 17, "weeks": []}
        ]);
        cx.update(|cx| {
            hub(cx)
                .read(cx)
                .store
                .save_page(1, &sync::insights::contributors("acme/rocket").key(), &stats.to_string(), None, None)
                .unwrap();
        });
        let page = cx.add_window(|window, cx| {
            CodePage::new(1, "acme/rocket".into(), String::new(), String::new(), None, window, cx)
        });
        page.update(cx, |page, _, _| {
            assert_eq!(
                page.contributors.iter().map(|p| (p.login.as_str(), p.contributions)).collect::<Vec<_>>(),
                [("ada", 42), ("mona", 17), ("coauthor", 1)]
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn deep_linked_branch_loads_its_own_ahead_and_behind_counts(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let _github = testing::demo(dir.path(), cx);
        let window = cx.add_window(|window, cx| {
            CodePage::new(1, "acme/rocket".into(), "docs/release-notes".into(), String::new(), None, window, cx)
        });
        testing::until(cx, "behind-only branch comparison loaded", |cx| {
            window
                .read_with(cx, |p, _| {
                    p.comparison.as_ref().is_some_and(|(base, rev, a)| {
                        base == "main" && rev == "docs/release-notes" && a.ahead_by == 0 && a.behind_by == 5
                    })
                })
                .unwrap_or(false)
        });
        // Switching to an equal branch clears stale counts and loads 0/0 (immediately if branches are cached).
        let _ = window.update(cx, |p, window, cx| {
            p.navigate("sync/main".into(), String::new(), window, cx);
            assert!(
                p.comparison.as_ref().is_none_or(|(_, rev, _)| rev == "sync/main"),
                "stale comparison must be cleared on navigate"
            );
        });
        testing::until(cx, "equal branch comparison loaded", |cx| {
            window
                .read_with(cx, |p, _| {
                    p.comparison.as_ref().is_some_and(|(base, rev, a)| {
                        base == "main" && rev == "sync/main" && a.ahead_by == 0 && a.behind_by == 0
                    })
                })
                .unwrap_or(false)
        });
        // Switching to an uncached branch clears the previous comparison immediately.
        let _ = window.update(cx, |p, window, cx| {
            p.navigate("uncached/branch".into(), String::new(), window, cx);
            assert!(p.comparison.is_none(), "stale comparison must be cleared on navigate");
        });
        // Switching to the default branch hides the bar.
        let _ = window.update(cx, |p, window, cx| {
            p.navigate("main".into(), String::new(), window, cx);
            assert!(p.comparison.is_none());
        });
    }

    #[gpui_kit::test]
    fn repo_home_uses_single_page_latest_releases_and_keeps_scroll_on_sidebar_updates(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let github = testing::demo(dir.path(), cx);
        let window = cx.add_window(|window, cx| {
            CodePage::new(1, "acme/rocket".into(), String::new(), String::new(), None, window, cx)
        });
        testing::until(cx, "readme, files, latest commit, and latest release loaded", |cx| {
            window
                .read_with(cx, |p, _| {
                    p.files_settled
                        && !p.entries.is_empty()
                        && p.latest_commit.is_some()
                        && !p.readme_blocks.is_empty()
                        && p.latest_release.is_some()
                        && p.list.item_count() > 4
                })
                .unwrap_or(false)
        });
        let reqs = github.requests();
        assert!(
            reqs.iter().any(|r| r.path == "/repos/acme/rocket/releases?per_page=10"),
            "CodePage should fetch single-page latest_releases"
        );
        assert!(
            !reqs.iter().any(|r| r.path == "/repos/acme/rocket/releases?per_page=30"),
            "CodePage should not trigger full paginated Want::Rest releases fetch"
        );

        let _ = window.update(cx, |p, _, _| {
            p.list.scroll_to(ListOffset { item_ix: 4, offset_in_item: px(10.) });
        });
        let store = cx.update(|cx| crate::hub(cx).read(cx).store.clone());
        store.save_page(1, &wants::languages("acme/rocket").key(), r#"{"Rust": 99999}"#, None, None).unwrap();
        cx.run_until_parked();
        window
            .read_with(cx, |p, _| {
                assert_eq!(
                    p.list.logical_scroll_top(),
                    ListOffset { item_ix: 4, offset_in_item: px(10.) },
                    "sidebar metadata updates must not reset scroll position"
                );
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn repo_readme_respects_show_collapsed_and_hide(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let github = testing::demo(dir.path(), cx);
        let window = cx.add_window(|window, cx| {
            CodePage::new(1, "acme/rocket".into(), String::new(), String::new(), None, window, cx)
        });
        testing::until(cx, "repo readme loaded", |cx| {
            window
                .read_with(cx, |p, _| {
                    p.rows.contains(&BrowseRow::ReadmeHead)
                        && p.rows.iter().any(|r| matches!(r, BrowseRow::ReadmeBlock(_)))
                })
                .unwrap_or(false)
        });

        // Collapsed shows only the header bar until expanded.
        cx.update(|cx| crate::hub(cx).clone().update(cx, |hub, cx| hub.set(&["code", "readme"], "collapsed", cx)));
        cx.run_until_parked();
        window
            .read_with(cx, |p, _| {
                assert!(p.rows.contains(&BrowseRow::ReadmeHead));
                assert!(!p.rows.iter().any(|r| matches!(r, BrowseRow::ReadmeBlock(_))));
            })
            .unwrap();

        let _ = window.update(cx, |p, _, cx| p.toggle_readme(cx));
        cx.run_until_parked();
        window
            .read_with(cx, |p, _| {
                assert!(p.rows.iter().any(|r| matches!(r, BrowseRow::ReadmeBlock(_))));
            })
            .unwrap();

        // Hide removes README rows and skips fetching /readme on fresh opens.
        cx.update(|cx| crate::hub(cx).clone().update(cx, |hub, cx| hub.set(&["code", "readme"], "hide", cx)));
        cx.run_until_parked();
        window
            .read_with(cx, |p, _| {
                assert!(!p.rows.contains(&BrowseRow::ReadmeHead));
            })
            .unwrap();

        github.clear_requests();
        let hidden = cx.add_window(|window, cx| {
            CodePage::new(1, "acme/rocket".into(), String::new(), String::new(), None, window, cx)
        });
        testing::until(cx, "hidden repo files loaded", |cx| {
            hidden.read_with(cx, |p, _| p.files_settled).unwrap_or(false)
        });
        hidden
            .read_with(cx, |p, _| {
                assert!(!p.rows.contains(&BrowseRow::ReadmeHead));
            })
            .unwrap();
        assert!(
            !github.requests().iter().any(|r| r.path.contains("/readme")),
            "expected no /readme request when code.readme = hide"
        );
    }
}
