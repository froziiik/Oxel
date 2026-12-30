//! What tabs start with, and newer versions of Oxel.

use gpui_kit::{prelude::*, *};
use settings::Start;
use sync::Priority;
use ui::{ActiveLook, Button, Octicon, color, octicon};

use super::rows::{
    HasMenus, OpenMenu, group, menu_row, page, segmented, set, setting_row, settings_file, toggle_row, with_reset,
};
use crate::{
    Route,
    bits::hstack,
    hub,
    picker::{Picker, PickerEvent, PickerItem, PickerVisual},
    updates::{HOME, VERSION},
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tab {
    First,
    New,
    ThreadTitle,
}

pub struct General {
    menu: OpenMenu<Tab>,
    focus: FocusHandle,
}

/// What a tab can start with, in words.
fn place(start: &Start) -> (Octicon, SharedString) {
    match start {
        Start::Inbox => (Octicon::Inbox, "Inbox".into()),
        Start::Home => (Octicon::Home, "Home".into()),
        Start::PullRequests => (Octicon::GitPullRequest, "Pull requests".into()),
        Start::Issues => (Octicon::IssueOpened, "Issues".into()),
        Start::Profile => (Octicon::Person, "Your profile".into()),
        Start::Repository(name) => (Octicon::Repo, name.clone().into()),
    }
}

/// The places that are always there, then the chosen repository and the others, each of them once.
fn starts(chosen: &Start, repos: impl Iterator<Item = String>) -> Vec<PickerItem> {
    let mut starts = Start::PLACES.to_vec();
    for start in std::iter::once(chosen.clone()).chain(repos.map(Start::Repository)) {
        if !starts.iter().any(|s| s.id().eq_ignore_ascii_case(start.id())) {
            starts.push(start);
        }
    }
    let item = |start: Start| {
        let (icon, title) = place(&start);
        PickerItem { id: start.id().into(), title: title.into(), detail: None, visual: PickerVisual::Icon(icon) }
    };
    starts.into_iter().map(item).collect()
}

impl General {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // The repositories to choose from, for when a menu opens.
        let hub = hub(cx).read(cx);
        if let Some(account) = hub.main_account() {
            hub.engine.want(account.id, sync::profile::my_repos(), Priority::Now, 3600);
        }
        Self { menu: OpenMenu::none(), focus: cx.focus_handle() }
    }

    fn tab_row(&self, tab: Tab, chosen: &Start, cx: &mut Context<Self>) -> Div {
        let (title, help, key): (&'static str, &'static str, &'static [&'static str]) = match tab {
            Tab::First => ("First tab", "It is always there and doesn't close.", &["tabs", "first"]),
            Tab::New => ("New tab", "What a new tab shows.", &["tabs", "new"]),
            Tab::ThreadTitle => unreachable!(),
        };
        let (icon, name) = place(chosen);
        let button = Button::new(title)
            .accessibility_label(format!("{title}: {name}"))
            .child(octicon(icon, cx.palette().fg_muted))
            .child(div().max_w(px(280.)).truncate().child(name));
        with_reset(key, menu_row(&self.menu, tab, title, help, button, cx), cx)
    }

    fn thread_title_label(mode: settings::ThreadTitle) -> (&'static str, &'static str, &'static str) {
        use settings::ThreadTitle;
        match mode {
            ThreadTitle::Title => ("title", "Title first", "Fix login #42"),
            ThreadTitle::Number => ("number", "Number first", "#42 · Fix login"),
            ThreadTitle::Repository => ("repository", "Repository first", "rocket#42 · Fix login"),
        }
    }

    fn thread_title_row(&self, mode: settings::ThreadTitle, cx: &mut Context<Self>) -> Div {
        let (_, name, example) = Self::thread_title_label(mode);
        let title = "Issue and pull request tabs";
        let help = "Show the title, number or repository first on issue and PR tabs.";
        let button = Button::new(title)
            .accessibility_label(format!("{title}: {name}, {example}"))
            .child(div().child(name))
            .child(div().text_color(color(cx.palette().fg_muted)).child(example));
        with_reset(&["tabs", "thread_title"], menu_row(&self.menu, Tab::ThreadTitle, title, help, button, cx), cx)
    }

    fn restore_row(&self, restore: settings::Restore, cx: &App) -> Div {
        use settings::Restore;
        setting_row(
            &["tabs", "restore"],
            "Reopen tabs",
            "Only the first tab is pinned. It always opens at startup.",
            false,
            segmented(
                &["tabs", "restore"],
                restore,
                &[("All", "all", Restore::All), ("Pinned", "pinned", Restore::Pinned), ("None", "none", Restore::None)],
                cx,
            ),
            cx,
        )
    }

    fn first_opens_row(&self, first_opens: settings::FirstOpens, cx: &App) -> Div {
        use settings::FirstOpens;
        setting_row(
            &["tabs", "first_opens"],
            "Links in the first tab",
            "Open clicked links in the same tab with history, or in a new tab.",
            false,
            segmented(
                &["tabs", "first_opens"],
                first_opens,
                &[("Open in the same tab", "here", FirstOpens::Here), ("Open in a new tab", "tab", FirstOpens::Tab)],
                cx,
            ),
            cx,
        )
    }

    fn swipe_row(&self, swipe: bool, cx: &App) -> Div {
        toggle_row(
            "Swipe between pages",
            "Swipe sideways with two fingers to go back or forward.",
            &["tabs", "swipe"],
            swipe,
            false,
            cx,
        )
    }
    fn double_click_pin_row(&self, double_click_pin: bool, cx: &App) -> Div {
        toggle_row(
            "Double-click to pin tabs",
            "Double-click a tab to pin or unpin it for this session.",
            &["tabs", "double_click_pin"],
            double_click_pin,
            false,
            cx,
        )
    }

    fn loading_row(&self, loading: settings::Loading, cx: &App) -> Div {
        use settings::Loading;
        setting_row(
            &["view", "loading"],
            "While a new page loads",
            "Show its outline or stay on the page before for up to a second.",
            false,
            segmented(
                &["view", "loading"],
                loading,
                &[
                    ("Show its outline", "placeholders", Loading::Placeholders),
                    ("Stay on the page before", "previous_page", Loading::PreviousPage),
                ],
                cx,
            ),
            cx,
        )
    }

    fn load_on_point_row(&self, on: bool, cx: &App) -> Div {
        toggle_row(
            "Load links I point at",
            "Start loading repositories, issues and pull requests after pointing at them briefly.",
            &["view", "load_on_point"],
            on,
            false,
            cx,
        )
    }

    fn preload_lists_row(&self, on: bool, cx: &App) -> Div {
        toggle_row(
            "Preload visible list threads",
            "Start loading the first ten visible issues and pull requests in a list after a short pause.",
            &["view", "preload_lists"],
            on,
            false,
            cx,
        )
    }

    fn link_addresses_row(&self, on: bool, cx: &App) -> Div {
        toggle_row(
            "Show link addresses",
            "Show where a link leads at the bottom of the window while you point at it.",
            &["view", "link_addresses"],
            on,
            false,
            cx,
        )
    }

    fn card_row(&self, file_key: &str, cards: &settings::Cards, cx: &App) -> Option<Div> {
        let off = !cards.enabled;
        Some(match file_key {
            "cards.enabled" => toggle_row(
                "Show hover cards",
                "Show a preview card when the pointer rests on a link or name.",
                &["cards", "enabled"],
                cards.enabled,
                false,
                cx,
            ),
            "cards.people" => toggle_row(
                "People and organizations",
                "Show hover cards when pointing at users and organizations.",
                &["cards", "people"],
                cards.people,
                off,
                cx,
            ),
            "cards.repositories" => toggle_row(
                "Repositories",
                "Show hover cards when pointing at repository names.",
                &["cards", "repositories"],
                cards.repositories,
                off,
                cx,
            ),
            "cards.issues_and_pulls" => toggle_row(
                "Issues and pull requests",
                "Show hover cards when pointing at issue and pull request links.",
                &["cards", "issues_and_pulls"],
                cards.issues_and_pulls,
                off,
                cx,
            ),
            "cards.commits" => toggle_row(
                "Commits",
                "Show hover cards when pointing at commit links.",
                &["cards", "commits"],
                cards.commits,
                off,
                cx,
            ),
            "cards.teams" => toggle_row(
                "Teams",
                "Show hover cards when pointing at organization team mentions.",
                &["cards", "teams"],
                cards.teams,
                off,
                cx,
            ),
            "cards.labels" => toggle_row(
                "Labels",
                "Show hover cards when pointing at label chips and links.",
                &["cards", "labels"],
                cards.labels,
                off,
                cx,
            ),
            "cards.milestones" => toggle_row(
                "Milestones",
                "Show hover cards when pointing at milestone links.",
                &["cards", "milestones"],
                cards.milestones,
                off,
                cx,
            ),
            _ => return None,
        })
    }

    fn header_scroll_row(&self, header: settings::Header, cx: &App) -> Div {
        use settings::Header;
        setting_row(
            &["view", "header"],
            "Header",
            "Scroll the header and repository tabs away as you read, or keep them visible.",
            false,
            segmented(
                &["view", "header"],
                header,
                &[("Always visible", "stays", Header::Stays), ("Scrolls away", "scrolls", Header::Scrolls)],
                cx,
            ),
            cx,
        )
    }

    fn lists_scroll_row(&self, lists: settings::Lists, cx: &App) -> Div {
        use settings::Lists;
        setting_row(
            &["view", "lists"],
            "Long lists",
            "Scroll the whole page including headings and filters, or keep lists inside their box.",
            false,
            segmented(
                &["view", "lists"],
                lists,
                &[("Scroll the page", "page", Lists::Page), ("Scroll inside their box", "box", Lists::Box)],
                cx,
            ),
            cx,
        )
    }

    fn code_wrap_lines_row(&self, on: bool, cx: &App) -> Div {
        toggle_row(
            "Wrap long lines in files",
            "Wrap long lines by default when viewing repository files.",
            &["code", "wrap_lines"],
            on,
            false,
            cx,
        )
    }

    fn code_file_tree_row(&self, on: bool, cx: &App) -> Div {
        toggle_row(
            "Show file tree sidebar in files",
            "Open the repository file tree sidebar by default when viewing a file.",
            &["code", "file_tree"],
            on,
            false,
            cx,
        )
    }

    fn code_readme_row(&self, mode: settings::ReadmeDisplay, cx: &App) -> Div {
        use settings::ReadmeDisplay;
        setting_row(
            &["code", "readme"],
            "Repository README",
            "Show, collapse or hide READMEs below repository file listings.",
            false,
            segmented(
                &["code", "readme"],
                mode,
                &[
                    ("Show", "show", ReadmeDisplay::Show),
                    ("Collapsed", "collapsed", ReadmeDisplay::Collapsed),
                    ("Hide", "hide", ReadmeDisplay::Hide),
                ],
                cx,
            ),
            cx,
        )
    }

    fn home_row(&self, file_key: &str, home: &settings::Home, cx: &App) -> Option<Div> {
        Some(match file_key {
            "home.show_sidebar" => toggle_row(
                "Show top repositories sidebar",
                "Show the list of your top repositories beside the Home page.",
                &["home", "show_sidebar"],
                home.show_sidebar,
                false,
                cx,
            ),
            "home.show_feed" => toggle_row(
                "Show activity feed",
                "Show the GitHub activity feed on the Home page.",
                &["home", "show_feed"],
                home.show_feed,
                false,
                cx,
            ),
            "home.show_recent" => toggle_row(
                "Show recent items",
                "Show the Recent box on the Home page.",
                &["home", "show_recent"],
                home.show_recent,
                false,
                cx,
            ),
            _ => return None,
        })
    }

    fn offline_row(&self, ask: settings::Hold, cx: &App) -> Div {
        use settings::Hold;
        setting_row(
            &["offline", "ask"],
            "Ask before sending",
            "What you do offline and still waits for your OK once GitHub is back.",
            false,
            segmented(
                &["offline", "ask"],
                ask,
                &[
                    ("Comments", "comments", Hold::Comments),
                    ("Everything", "everything", Hold::Everything),
                    ("Nothing", "nothing", Hold::Nothing),
                ],
                cx,
            ),
            cx,
        )
    }

    fn history_row(&self, record: bool, cx: &App) -> Div {
        toggle_row(
            "Record page history",
            "Save future page visits on this device.",
            &["history", "record"],
            record,
            false,
            cx,
        )
    }

    fn updates_row(&self, check: bool, cx: &App) -> Div {
        toggle_row(
            "Check for updates",
            "Look on GitHub once a day for a newer version.",
            &["updates", "check"],
            check,
            false,
            cx,
        )
    }

    pub(super) fn render_setting(&self, file_key: &str, cx: &mut Context<Self>) -> Option<Div> {
        let s = hub(cx).read(cx).settings.clone();
        Some(match file_key {
            "tabs.first" => self.tab_row(Tab::First, &s.tabs.first, cx),
            "tabs.new" => self.tab_row(Tab::New, &s.tabs.new, cx),
            "history.record" => self.history_row(s.history.record, cx),
            "tabs.restore" => self.restore_row(s.tabs.restore, cx),
            "tabs.thread_title" => self.thread_title_row(s.tabs.thread_title, cx),
            "tabs.first_opens" => self.first_opens_row(s.tabs.first_opens, cx),
            "tabs.swipe" => self.swipe_row(s.tabs.swipe, cx),
            "tabs.double_click_pin" => self.double_click_pin_row(s.tabs.double_click_pin, cx),
            "view.loading" => self.loading_row(s.view.loading, cx),
            "view.load_on_point" => self.load_on_point_row(s.view.load_on_point, cx),
            "view.preload_lists" => self.preload_lists_row(s.view.preload_lists, cx),
            "view.link_addresses" => self.link_addresses_row(s.view.link_addresses, cx),
            key if key.starts_with("cards.") => return self.card_row(key, &s.cards, cx),
            "view.header" => self.header_scroll_row(s.view.header, cx),
            "view.lists" => self.lists_scroll_row(s.view.lists, cx),
            "code.wrap_lines" => self.code_wrap_lines_row(s.code.wrap_lines, cx),
            "code.file_tree" => self.code_file_tree_row(s.code.file_tree, cx),
            "code.readme" => self.code_readme_row(s.code.readme, cx),
            key if key.starts_with("home.") => return self.home_row(key, &s.home, cx),
            "offline.ask" => self.offline_row(s.offline.ask, cx),
            "updates.check" => self.updates_row(s.updates.check, cx),
            _ => return None,
        })
    }

    fn updates(&self, check: bool, cx: &mut Context<Self>) -> Div {
        let newer = hub(cx).read(cx).update();
        let version = match &newer {
            Some(new) => format!("This is Oxel {VERSION}. Version {new} is out."),
            None => format!("This is Oxel {VERSION}."),
        };
        let releases =
            Button::new("releases").small().accessibility_label("See releases").label("See releases").on_click(
                cx.listener(|_, _, _, cx| {
                    hub(cx).clone().update(cx, |hub, cx| {
                        if let Some(account) = hub.main_account().map(|a| a.id) {
                            hub.open(account, Route::Releases(HOME.into()), false, cx);
                        }
                    });
                }),
            );
        group("Updates", cx).child(self.updates_row(check, cx)).child(
            hstack(12.)
                .child(div().flex_1().text_color(color(cx.palette().fg_muted)).child(version))
                .when(newer.is_some(), |d| d.child(releases))
                .children(crate::updates::button("update-now", cx)),
        )
    }
}

impl HasMenus for General {
    type Setting = Tab;

    fn menu(&mut self) -> &mut OpenMenu<Tab> {
        &mut self.menu
    }

    fn open_menu(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        let hub = hub(cx).read(cx);
        let tabs = hub.settings.tabs.clone();
        if tab == Tab::ThreadTitle {
            use settings::ThreadTitle;
            let (chosen, _, _) = Self::thread_title_label(tabs.thread_title);
            let items = [ThreadTitle::Title, ThreadTitle::Number, ThreadTitle::Repository]
                .into_iter()
                .map(|mode| {
                    let (id, name, example) = Self::thread_title_label(mode);
                    PickerItem {
                        id: id.into(),
                        title: name.into(),
                        detail: Some(example.into()),
                        visual: PickerVisual::Icon(Octicon::Tag),
                    }
                })
                .collect();
            let selected = vec![chosen.to_string()];
            let before = selected.clone();
            let menu = cx.new(|cx| {
                Picker::new("Issue and pull request tabs", "Choose a format", false, items, selected, window, cx)
            });
            cx.subscribe_in(&menu, window, move |this, _, event: &PickerEvent, window, cx| {
                this.menu.close();
                this.focus.focus(window, cx);
                cx.notify();
                if let PickerEvent::Close(chosen) = event
                    && *chosen != before
                    && let Some(id) = chosen.first()
                {
                    set(&["tabs", "thread_title"], id.as_str(), cx);
                }
            })
            .detach();
            self.menu.show(tab, menu.into());
            cx.notify();
            return;
        }
        let (key, chosen, title) = match tab {
            Tab::First => ("first", tabs.first, "First tab"),
            Tab::New => ("new", tabs.new, "New tab"),
            Tab::ThreadTitle => unreachable!(),
        };
        let account = hub.main_account().map_or(0, |a| a.id);
        let own = hub.my_repos(account).unwrap_or_default();
        // Those the user has, then those they have been to.
        let known = hub.store.known_repos(account).unwrap_or_default();
        let items = starts(&chosen, own.iter().map(|repo| repo.full_name.clone()).chain(known));
        let selected = vec![chosen.id().to_string()];
        let before = selected.clone();
        let menu = cx.new(|cx| Picker::new(title, "Find a place", false, items, selected, window, cx));
        cx.subscribe_in(&menu, window, move |this, _, event: &PickerEvent, window, cx| {
            this.menu.close();
            this.focus.focus(window, cx);
            cx.notify();
            if let PickerEvent::Close(chosen) = event
                && *chosen != before
                && let Some(id) = chosen.first()
            {
                set(&["tabs", key], id.as_str(), cx);
            }
        })
        .detach();
        self.menu.show(tab, menu.into());
        cx.notify();
    }
}

impl Render for General {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = hub(cx).read(cx).settings.clone();
        let tabs = [self.tab_row(Tab::First, &s.tabs.first, cx), self.tab_row(Tab::New, &s.tabs.new, cx)];
        let restore = self.restore_row(s.tabs.restore, cx);
        let thread_title = self.thread_title_row(s.tabs.thread_title, cx);
        let first_opens = self.first_opens_row(s.tabs.first_opens, cx);
        let swipe = self.swipe_row(s.tabs.swipe, cx);
        let double_click_pin = self.double_click_pin_row(s.tabs.double_click_pin, cx);
        let actions = hstack(8.)
            .child(
                Button::new("export-settings")
                    .small()
                    .accessibility_label("Export settings to file")
                    .label("Export…")
                    .on_click(|_, window, cx| super::portable::open_export(window, cx)),
            )
            .child(
                Button::new("import-settings")
                    .small()
                    .accessibility_label("Import settings from file")
                    .label("Import…")
                    .on_click(|_, window, cx| super::portable::open_import(window, cx)),
            );
        let file = group("Settings file", cx).child(settings_file(cx)).child(actions);
        let offline = group("Offline", cx).child(self.offline_row(s.offline.ask, cx));
        let loading = group("Loading", cx)
            .child(self.loading_row(s.view.loading, cx))
            .child(self.load_on_point_row(s.view.load_on_point, cx))
            .child(self.preload_lists_row(s.view.preload_lists, cx));
        let links = group("Links", cx).child(self.link_addresses_row(s.view.link_addresses, cx));
        let card_keys = [
            "cards.enabled",
            "cards.people",
            "cards.repositories",
            "cards.issues_and_pulls",
            "cards.commits",
            "cards.teams",
            "cards.labels",
            "cards.milestones",
        ];
        let cards =
            group("Hover cards", cx).children(card_keys.into_iter().filter_map(|k| self.card_row(k, &s.cards, cx)));
        let scrolling = group("Scrolling", cx)
            .child(self.header_scroll_row(s.view.header, cx))
            .child(self.lists_scroll_row(s.view.lists, cx));
        let code = group("Code", cx)
            .child(self.code_wrap_lines_row(s.code.wrap_lines, cx))
            .child(self.code_file_tree_row(s.code.file_tree, cx))
            .child(self.code_readme_row(s.code.readme, cx));
        let home_keys = ["home.show_sidebar", "home.show_feed", "home.show_recent"];
        let home = group("Home", cx).children(home_keys.into_iter().filter_map(|k| self.home_row(k, &s.home, cx)));
        let groups = [
            group("Tabs", cx)
                .children(tabs)
                .child(restore)
                .child(thread_title)
                .child(first_opens)
                .child(swipe)
                .child(double_click_pin),
            loading,
            links,
            cards,
            scrolling,
            code,
            home,
            group("History", cx).child(self.history_row(s.history.record, cx)),
            offline,
            self.updates(s.updates.check, cx),
            file,
        ];
        page("general-settings", groups, cx).track_focus(&self.focus)
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn a_repository_is_offered_once() {
        let repos = ["acme/rocket", "Acme/Rocket", "acme/moon"].map(String::from);
        let chosen = Start::Repository("rust-lang/rust".into());
        let ids: Vec<_> = starts(&chosen, repos.into_iter()).into_iter().map(|item| item.id).collect();
        let places = ["inbox", "home", "pull_requests", "issues", "profile"];
        assert_eq!(ids[..5], places);
        assert_eq!(ids[5..], ["rust-lang/rust", "acme/rocket", "acme/moon"]);
        assert_eq!(starts(&Start::Home, std::iter::empty()).len(), 5);
    }
}
