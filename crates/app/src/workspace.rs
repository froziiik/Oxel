//! The window: tabs in the title bar, a header like github.com's, and the open page.

mod account_menu;
mod first;
mod header;
mod menu;
mod swipe;
pub(crate) mod tabs;
mod terminal;

use std::{
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use gpui_kit::{component::TitleBar, prelude::*, *};
use serde::{Deserialize, Serialize};
use settings::{Density, DiffView, Mode};
use store::Change;
use sync::Permissions;
use ui::{ActiveLook, Button, RecentImages, WindowExt, color, emblem};
use views::{
    ActionsPage, ActivityPage, AdvisoryDatabasePage, AdvisoryFormPage, AdvisoryPage, AgentsPage, AlertPage, AnyPage,
    AppSettings, ArtifactPage, AutomationPage, AutomationsPage, BlamePage, BranchesPage, CachesPage, CloneGone,
    ClonesPage, CodePage, CodeSearchPage, CommitPage, CommitsPage, ComparePage, CompareRunsPage, DeletePage,
    DeploymentsPage, DiscussionPage, DiscussionsPage, DraftsPage, EditPage, EditReleasePage, ExplorePage, FindOpen,
    FindPage, FocusStep, ForksPage, GistForm, GistPage, GistTab, GistsPage, HelpPage, HelpTopic, HistoryPage, HomePage,
    How, ImportPage, InboxView, InsightsPage, IssueMoved, KnownAdvisoryPage, LocalPage, Mark, MyAlertsPage,
    NewAutomationPage, NewDiscussionPage, NewIssuePage, NewPullPage, NewRepoPage, NewSpacePage, Open, Page, PeoplePage,
    Place, ProfilePage, ProfileTab, ProjectArchivePage, ProjectFieldsPage, ProjectList, ProjectPage,
    ProjectSettingsPage, PublishPage, ReleasesPage, RepoList, RepoMoved, RepoSettingsPage, Route, RunPage,
    SearchFromHome, SearchView, SecurityPage, SeekPage, SettingsChanged, SettingsPage, SignInAgain, SignInView,
    SignedIn, SpacePage, SpacesPage, StartersPage, TagsPage, TaskPage, TeamPage, ThreadPage, TopicPage, TrendingPage,
    UploadPage, WaitingPage, WikiEditPage, WikiHistoryPage, WikiPage, hub, new_gist_with, page_nav,
};

use crate::palette::{CreateKind, Palette, PaletteEvent};
use menu::{MenuEvent, SideMenu};

pub(crate) use menu::keys as menu_keys;

gpui_kit::actions!(
    oxel,
    [
        About,
        CheckForUpdates,
        Quit,
        Hide,
        PublishFolder,
        HideOthers,
        ShowAll,
        Minimize,
        ZoomWindow,
        BringAllToFront,
        ToggleFullScreen,
        NewTab,
        DuplicateTab,
        NewIssue,
        NewPullRequest,
        NewRepository,
        NewGist,
        ImportRepository,
        CloneRepository,
        CloseTab,
        CloseOtherTabs,
        CloseTabsToRight,
        CloseWindow,
        NextTab,
        PreviousTab,
        NextRecentTab,
        PreviousRecentTab,
        Back,
        Forward,
        ReloadPage,
        ToggleHideWhitespace,
        TextSizeLarger,
        TextSizeSmaller,
        TextSizeReset,
        SearchGitHub,
        SearchCode,
        GoToInbox,
        NextReview,
        GoHome,
        OpenPulls,
        OpenIssues,
        OpenReviewRequests,
        OpenExplore,
        OpenClones,
        OpenProfile,
        OpenStars,
        OpenAgents,
        OpenCodespaces,
        OpenGists,
        OpenDrafts,
        OpenWaiting,
        OpenInboxRules,
        OpenWatching,
        OpenSecurityAlerts,
        OpenAdvisories,
        OpenHistory,
        OpenHelp,
        OpenWelcome,
        ShowKeyboardShortcuts,
        OpenDiagnostics,
        OpenLibraries,
        OpenOxelRepo,
        KeyboardShortcuts,
        GoToCode,
        GoToIssues,
        GoToPulls,
        GoToActions,
        GoToProjects,
        GoToWiki,
        GoToDiscussions,
        GoToReleases,
        GoToSecurity,
        GoToInsights,
        GoToRepoSettings,
        ToggleMenu,
        ReopenTab,
        CopyLink,
        OpenInBrowser,
        OpenSettings,
        TogglePalette,
        AskInTerminal,
        GistFromClipboard,
        AddAccount,
        SetStatus
    ]
);

/// Shows the tab a number key stands for.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = oxel, no_json)]
pub struct ShowTab(pub usize);

/// Switches the active account scope (`None` for all accounts).
#[derive(Clone, PartialEq, Action)]
#[action(namespace = oxel, no_json)]
pub struct SwitchAccount(pub Option<u64>);

/// Switches the color appearance mode (`System`, `Light`, or `Dark`).
#[derive(Clone, PartialEq, Action)]
#[action(namespace = oxel, no_json)]
pub struct SetThemeMode(pub Mode);

/// Switches the layout density (`Comfortable` or `Compact`).
#[derive(Clone, PartialEq, Action)]
#[action(namespace = oxel, no_json)]
pub struct SetDensity(pub Density);

/// Switches the diff view layout (`Unified`, `Split`, or `Width`).
#[derive(Clone, PartialEq, Action)]
#[action(namespace = oxel, no_json)]
pub struct SetDiffView(pub DiffView);

/// Decoded pictures kept in memory.
const IMAGE_LIMIT: usize = 48 << 20;

const UI_FONT_RANGE: (f32, f32) = (10., 24.);
const CODE_FONT_RANGE: (f32, f32) = (9., 24.);

pub(crate) fn step_font_sizes(ui: f32, code: f32, delta: f32) -> (f32, f32) {
    ((ui + delta).clamp(UI_FONT_RANGE.0, UI_FONT_RANGE.1), (code + delta).clamp(CODE_FONT_RANGE.0, CODE_FONT_RANGE.1))
}

fn change_text_size(delta: Option<f32>, cx: &mut App) {
    let shared = hub(cx).clone();
    let (ui, code) = match delta {
        Some(delta) => {
            let font = &shared.read(cx).settings.font;
            step_font_sizes(font.size, font.code_size, delta)
        }
        None => {
            let defaults = settings::Font::default();
            (defaults.size, defaults.code_size)
        }
    };
    shared.update(cx, |hub, cx| {
        hub.change_settings(
            |file| {
                file.edit(&["font", "size"], f64::from(ui))?;
                file.edit(&["font", "code_size"], f64::from(code))
            },
            cx,
        );
    });
}

fn set_theme_mode(mode: Mode, cx: &mut App) {
    let value = match mode {
        Mode::System => "system",
        Mode::Light => "light",
        Mode::Dark => "dark",
    };
    hub(cx).clone().update(cx, |hub, cx| hub.set(&["theme", "mode"], value, cx));
}

fn set_density(density: Density, cx: &mut App) {
    let value = match density {
        Density::Comfortable => "comfortable",
        Density::Compact => "compact",
    };
    hub(cx).clone().update(cx, |hub, cx| hub.set(&["density"], value, cx));
}

fn set_diff_view(view: DiffView, cx: &mut App) {
    let value = match view {
        DiffView::Unified => "unified",
        DiffView::Split => "split",
        DiffView::Width => "width",
    };
    hub(cx).clone().update(cx, |hub, cx| hub.set(&["diff", "view"], value, cx));
}

fn toggle_hide_whitespace(cx: &mut App) {
    let next = !hub(cx).read(cx).settings.diff.hide_whitespace;
    hub(cx).clone().update(cx, |hub, cx| hub.set(&["diff", "hide_whitespace"], next, cx));
}

fn switch_account(scope: Option<u64>, cx: &mut App) {
    hub(cx).clone().update(cx, |hub, cx| {
        hub.scope = scope;
        cx.emit(store::Change::Accounts);
    });
}

fn show_about(window: &mut Window, cx: &mut App) {
    let commit = env!("OXEL_COMMIT");
    let short_commit = &commit[..commit.len().min(7)];
    let version = if short_commit.is_empty() {
        format!("Version {}", views::updates::VERSION)
    } else {
        format!("Version {} ({short_commit})", views::updates::VERSION)
    };
    window.open_dialog(cx, move |dialog, _, cx| {
        let p = *cx.palette();
        let body = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.))
            .py(px(8.))
            .child(emblem(56., cx))
            .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child("Oxel"))
            .child(div().text_size(px(13.)).text_color(color(p.fg_muted)).child(version.clone()))
            .child(div().text_size(px(13.)).child("GitHub as a native desktop app."))
            .child(div().pt(px(4.)).text_size(px(12.)).text_color(color(p.fg_muted)).text_center().child(
                "Free software under the GNU General Public License, version 3 or later. \
                         Not made by or affiliated with GitHub. Colors and icons come from GitHub's Primer (MIT).",
            ))
            .child(
                div()
                    .pt(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(Button::new("about-updates").small().label("Check for Updates…").on_click(
                        |_, window, cx| {
                            window.close_dialog(cx);
                            views::updates::check_now(window, cx);
                        },
                    ))
                    .child(Button::new("about-libraries").small().label("Libraries in Oxel").on_click(
                        |_, window, cx| {
                            window.close_dialog(cx);
                            let account = hub(cx).read(cx).main_account().map_or(0, |a| a.id);
                            hub(cx).clone().update(cx, |hub, cx| {
                                hub.open(account, Route::Help(HelpTopic::Libraries), false, cx);
                            });
                        },
                    )),
            );
        dialog.title("About Oxel").w(px(400.)).child(body)
    });
}

pub fn handle_actions(cx: &mut App) {
    cx.on_action(|_: &About, cx| in_workspace(cx, |_, window, cx| show_about(window, cx)));
    cx.on_action(|_: &CheckForUpdates, cx| in_workspace(cx, |_, window, cx| views::updates::check_now(window, cx)));
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &BringAllToFront, cx| {
        cx.activate(true);
        for window in cx.windows() {
            let _ = window.update(cx, |_, window, _| window.activate_window());
        }
    });
    cx.on_action(|action: &SwitchAccount, cx| switch_account(action.0, cx));
    cx.on_action(|action: &SetThemeMode, cx| set_theme_mode(action.0, cx));
    cx.on_action(|action: &SetDensity, cx| set_density(action.0, cx));
    cx.on_action(|action: &SetDiffView, cx| set_diff_view(action.0, cx));
    cx.on_action(|_: &ToggleHideWhitespace, cx| toggle_hide_whitespace(cx));
    cx.on_action(|_: &TextSizeLarger, cx| change_text_size(Some(1.), cx));
    cx.on_action(|_: &TextSizeSmaller, cx| change_text_size(Some(-1.), cx));
    cx.on_action(|_: &TextSizeReset, cx| change_text_size(None, cx));
    // The menus still work with the window closed. With a window, these never get here.
    // Straight to the workspace: an action the window doesn't handle would come back here.
    cx.on_action(|_: &NextReview, cx| in_workspace(cx, |this, _, cx| this.next_review(cx)));
    cx.on_action(|_: &GoToInbox, cx| in_workspace(cx, |this, window, cx| this.go(Route::Inbox, false, window, cx)));
    cx.on_action(|_: &GoHome, cx| in_workspace(cx, |this, window, cx| this.go(Route::Home, false, window, cx)));
    cx.on_action(|_: &OpenSettings, cx| in_workspace(cx, |this, window, cx| this.open_settings(window, cx)));
    cx.on_action(|_: &OpenHistory, cx| in_workspace(cx, |this, window, cx| this.open_history(window, cx)));
    cx.on_action(|_: &NewTab, cx| in_workspace(cx, |this, window, cx| this.new_tab(window, cx)));
    cx.on_action(|_: &TogglePalette, cx| in_workspace(cx, |this, window, cx| this.toggle_palette(window, cx)));
    cx.on_action(|_: &SetStatus, cx| in_workspace(cx, |this, window, cx| this.open_status(window, cx)));
    cx.on_action(|_: &AddAccount, cx| {
        in_workspace(cx, |this, window, cx| this.start_sign_in(Permissions::default(), window, cx))
    });
    cx.on_action(|_: &NewIssue, cx| in_workspace(cx, |this, window, cx| this.new_item(CreateKind::Issue, window, cx)));
    cx.on_action(|_: &NewPullRequest, cx| {
        in_workspace(cx, |this, window, cx| this.new_item(CreateKind::Pull, window, cx))
    });
    cx.on_action(|_: &NewRepository, cx| {
        in_workspace(cx, |this, window, cx| this.go(Route::NewRepo { template: None }, false, window, cx))
    });
    cx.on_action(|_: &NewGist, cx| in_workspace(cx, |this, window, cx| this.go(Route::NewGist, false, window, cx)));
    cx.on_action(|_: &GistFromClipboard, cx| in_workspace(cx, |this, _, cx| this.gist_from_clipboard(cx)));
    cx.on_action(|_: &ImportRepository, cx| {
        in_workspace(cx, |this, window, cx| this.go(Route::Import, false, window, cx))
    });
    cx.on_action(|_: &PublishFolder, cx| in_workspace(cx, |this, _, cx| this.publish_folder(cx)));
    cx.on_action(|_: &CloneRepository, cx| {
        in_workspace(cx, |this, window, cx| this.go(Route::Clones, false, window, cx))
    });
    cx.on_action(|_: &SearchGitHub, cx| {
        in_workspace(cx, |this, window, cx| {
            this.go(Route::Search { kind: sync::find::Kind::Repositories, query: String::new() }, false, window, cx)
        })
    });
    cx.on_action(|_: &SearchCode, cx| {
        in_workspace(cx, |this, window, cx| {
            let repo = this.repository(cx);
            this.go(Route::CodeSearch { repo, query: String::new() }, false, window, cx);
        })
    });
    cx.on_action(|_: &OpenPulls, cx| {
        in_workspace(cx, |this, window, cx| this.go(Route::Pulls(views::MY_PULLS.into()), false, window, cx))
    });
    cx.on_action(|_: &OpenIssues, cx| {
        in_workspace(cx, |this, window, cx| this.go(Route::Issues(views::MY_ISSUES.into()), false, window, cx))
    });
    cx.on_action(|_: &OpenReviewRequests, cx| {
        in_workspace(cx, |this, window, cx| this.go(Route::Pulls(views::review_queue::QUERY.into()), false, window, cx))
    });
    cx.on_action(|_: &OpenExplore, cx| in_workspace(cx, |this, window, cx| this.go(Route::Explore, false, window, cx)));
    cx.on_action(|_: &OpenClones, cx| in_workspace(cx, |this, window, cx| this.go(Route::Clones, false, window, cx)));
    cx.on_action(|_: &OpenProfile, cx| {
        in_workspace(cx, |this, window, cx| this.open_my_profile(ProfileTab::Overview, window, cx))
    });
    cx.on_action(|_: &OpenStars, cx| {
        in_workspace(cx, |this, window, cx| this.open_my_profile(ProfileTab::Stars, window, cx))
    });
    cx.on_action(|_: &OpenAgents, cx| {
        in_workspace(cx, |this, window, cx| this.go(Route::Agents { repo: None }, false, window, cx))
    });
    cx.on_action(|_: &OpenCodespaces, cx| {
        in_workspace(cx, |this, window, cx| this.go(Route::Codespaces, false, window, cx))
    });
    cx.on_action(|_: &OpenGists, cx| {
        in_workspace(cx, |this, window, cx| {
            this.go(Route::Gists { login: String::new(), tab: GistTab::All }, false, window, cx)
        })
    });
    cx.on_action(|_: &OpenDrafts, cx| in_workspace(cx, |this, window, cx| this.go(Route::Drafts, false, window, cx)));
    cx.on_action(|_: &OpenWaiting, cx| in_workspace(cx, |this, window, cx| this.go(Route::Waiting, false, window, cx)));
    cx.on_action(|_: &OpenInboxRules, cx| {
        in_workspace(cx, |this, window, cx| this.go(Route::InboxRules, false, window, cx))
    });
    cx.on_action(|_: &OpenWatching, cx| {
        in_workspace(cx, |this, window, cx| this.go(Route::Watching, false, window, cx))
    });
    cx.on_action(|_: &OpenSecurityAlerts, cx| {
        in_workspace(cx, |this, window, cx| this.go(Route::MyAlerts, false, window, cx))
    });
    cx.on_action(|_: &OpenAdvisories, cx| {
        in_workspace(cx, |this, window, cx| this.go(Route::Advisories { query: String::new() }, false, window, cx))
    });
    cx.on_action(|_: &OpenHelp, cx| {
        in_workspace(cx, |this, window, cx| this.go(Route::Help(HelpTopic::Help), false, window, cx))
    });
    cx.on_action(|_: &OpenWelcome, cx| {
        in_workspace(cx, |this, window, cx| this.go(Route::Help(HelpTopic::Welcome), false, window, cx))
    });
    cx.on_action(|_: &ShowKeyboardShortcuts, cx| {
        in_workspace(cx, |this, window, cx| crate::keys::show(this.repository(cx).is_some(), window, cx))
    });
    cx.on_action(|_: &OpenDiagnostics, cx| {
        in_workspace(cx, |this, window, cx| this.go(Route::Settings(AppSettings::Diagnostics), false, window, cx))
    });
    cx.on_action(|_: &OpenLibraries, cx| {
        in_workspace(cx, |this, window, cx| this.go(Route::Help(HelpTopic::Libraries), false, window, cx))
    });
    cx.on_action(|_: &OpenOxelRepo, cx| {
        in_workspace(cx, |this, window, cx| {
            if hub(cx).read(cx).accounts.is_empty() {
                views::leave(&format!("https://github.com/{}", views::updates::HOME), views::Gap::SamePage, cx);
            } else {
                this.go(Route::Repo(views::updates::HOME.into()), false, window, cx);
            }
        })
    });
    // A dialog is drawn outside of the workspace, so a button in one ends up here.
    cx.on_action(|ask: &SignInAgain, cx| {
        let ask = ask.clone();
        in_workspace(cx, move |this, window, cx| this.sign_in_again(&ask, window, cx))
    });
}

/// The workspace of the window, for actions from outside of it.
struct Shown(WeakEntity<Workspace>);

impl Global for Shown {}

fn in_workspace(cx: &mut App, then: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static) {
    come_back(cx, |window, cx| {
        let shown = cx.try_global::<Shown>().map(|shown| shown.0.clone());
        let _ = shown.map(|shown| shown.update(cx, |this, cx| then(this, window, cx)));
    });
}

/// Brings Oxel to the front, with its window even if that was closed, then does `then` there.
pub fn come_back(cx: &mut App, then: impl FnOnce(&mut Window, &mut App) + 'static) {
    cx.activate(true);
    let here = cx.windows().first().copied();
    let opening = here.is_none().then(|| open(cx));
    cx.spawn(async move |cx| {
        let window = match opening {
            Some(opening) => opening.await.ok().map(|(window, _)| window),
            None => here,
        };
        if let Some(window) = window {
            let _ = window.update(cx, |_, window, cx| {
                window.activate_window();
                then(window, cx);
            });
        }
    })
    .detach();
}

struct Tab {
    pinned: bool,
    /// Stays the same while tabs move around.
    id: u64,
    place: Place,
    /// Built when the tab is first shown, so restoring many tabs costs nothing.
    page: Option<Rc<dyn AnyPage>>,
    /// The comment to go to when the tab is shown.
    mark: Option<Mark>,
    /// Whether the current place has been recorded in browsing history.
    recorded: bool,
    history_generation: Option<u64>,
    /// Last title seen from `page`, so late-arriving titles update history once.
    last_title: SharedString,
    _observe: Option<Subscription>,
    back: Vec<Visit>,
    forward: Vec<Visit>,
}

/// A page that was left inside a tab.
struct Visit {
    place: Place,
    page: Option<(Rc<dyn AnyPage>, Option<Subscription>)>,
}

/// Visits remembered per tab, and how many of them keep their page in memory.
const VISITS: usize = 50;
const PAGES_KEPT: usize = 3;

impl Tab {
    fn new(place: Place) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        Self {
            id,
            pinned: false,
            place,
            page: None,
            mark: None,
            recorded: false,
            history_generation: None,
            last_title: SharedString::default(),
            _observe: None,
            back: vec![],
            forward: vec![],
        }
    }

    fn visit(&mut self, place: Place, page: Option<(Rc<dyn AnyPage>, Option<Subscription>)>) -> Visit {
        let observe = self._observe.take();
        let left = self.page.take().map(|page| (page, observe));
        (self.page, self._observe) = page.map_or((None, None), |(page, observe)| (Some(page), observe));
        self.recorded = false;
        self.history_generation = None;
        self.last_title = SharedString::default();
        Visit { place: std::mem::replace(&mut self.place, place), page: left }
    }

    /// Goes to another place in the same tab.
    fn go(&mut self, place: Place) {
        let left = self.visit(place, None);
        self.remember(left);
    }

    fn remember(&mut self, left: Visit) {
        self.forward.clear();
        self.back.push(left);
        if self.back.len() > VISITS {
            self.back.remove(0);
        }
        let old = self.back.len().saturating_sub(PAGES_KEPT);
        self.back[..old].iter_mut().for_each(|v| v.page = None);
    }

    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut App) -> bool {
        let Some(next) = (if forward { &mut self.forward } else { &mut self.back }).pop() else { return false };
        // Another part of the page that is already here, which keeps what was typed there.
        let stays = next.page.is_none()
            && next.place.account == self.place.account
            && self.page.as_ref().is_some_and(|page| page.go(&next.place.route, window, cx));
        let left = if stays {
            self.recorded = false;
            self.history_generation = None;
            self.last_title = SharedString::default();
            Visit { place: std::mem::replace(&mut self.place, next.place), page: None }
        } else {
            self.visit(next.place, next.page)
        };
        let target = if forward { &mut self.back } else { &mut self.forward };
        target.push(left);
        let old = target.len().saturating_sub(PAGES_KEPT);
        target[..old].iter_mut().for_each(|v| v.page = None);
        true
    }
}

/// What comes back after a restart.
#[derive(Serialize, Deserialize, Default)]
struct Saved {
    #[serde(deserialize_with = "readable")]
    places: Vec<Place>,
    active: usize,
}

/// Another version may have saved a page this one doesn't know. That costs one tab, not all.
fn readable<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<Place>, D::Error> {
    let mut places = Vec::<serde_json::Value>::deserialize(from)?;
    // Before the settings had sections.
    for place in places.iter_mut().filter(|place| place["route"] == "Settings") {
        place["route"] = serde_json::json!({ "Settings": AppSettings::default() });
    }
    Ok(places.into_iter().filter_map(|place| serde_json::from_value(place).ok()).collect())
}

struct PendingNav {
    tab_id: u64,
    place: Place,
    mark: Option<Mark>,
    main_key: String,
    _timer: Task<()>,
}

/// A closed tab remembered so Cmd-Shift-T can put it back where it was.
struct Closed {
    id: u64,
    place: Place,
    index: usize,
}

pub struct Workspace {
    /// The first one is what the user chose for it, and doesn't close.
    tabs: Vec<Tab>,
    /// Where the first tab starts.
    first: Place,
    /// There is only one, and it counts what's unread also without a tab.
    inbox: Option<Entity<InboxView>>,
    active: usize,
    /// Tab ids ordered by most recent use (`recent[0]` is the current tab when not cycling).
    recent: Vec<u64>,
    /// Position inside `recent` while Ctrl stays down during Ctrl-Tab cycling.
    cycling: Option<usize>,
    /// Whether Ctrl was held when the current cycle started, to catch missed releases.
    cycling_with_ctrl: bool,
    closed: Vec<Closed>,
    images: Entity<RecentImages>,
    animate_images: bool,
    /// Shown instead of the page while signing in.
    sign_in: Option<Entity<SignInView>>,
    /// The user asked for another account, as opposed to having none.
    adding: bool,
    palette: Option<Entity<Palette>>,
    menu: Option<Entity<SideMenu>>,
    /// How far the tabs are scrolled, when there are too many to fit.
    strip: ScrollHandle,
    swipe: swipe::SwipeState,
    header_hide: f32,
    header_tab: u64,
    /// Has the keyboard when nothing on the page does, so shortcuts always work.
    focus: FocusHandle,
    measured: bool,
    link_preview: Option<SharedString>,
    link_menu: Option<(Entity<ui::PopupMenu>, Point<Pixels>, Subscription)>,
    pending_nav: Option<PendingNav>,
    crash_notice: bool,
    fullscreen: bool,
    /// Changes that wait for the user, because they were made offline.
    held: usize,
    offline_page_time: Option<u64>,
}

pub fn open(cx: &mut App) -> Task<Result<(AnyWindowHandle, Entity<Workspace>)>> {
    let (bounds, display_id) = crate::frame::restore(&hub(cx).read(cx).store, cx);
    let options = WindowOptions {
        app_id: Some("dev.oxel.Oxel".into()),
        window_bounds: Some(bounds),
        display_id,
        window_min_size: Some(size(px(crate::frame::SMALLEST.0), px(crate::frame::SMALLEST.1))),
        titlebar: Some(TitlebarOptions {
            title: Some("Oxel".into()),
            // In the middle of the row of tabs.
            traffic_light_position: Some(point(px(16.), px(tabs::HEIGHT / 2. - 7.))),
            ..TitleBar::title_bar_options()
        }),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Workspace::new(window, cx)))
}

impl Workspace {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        ui::theme::follow_system(window);
        cx.set_global(Shown(cx.weak_entity()));
        // The focused field went away, for example with its popover.
        cx.on_focus_lost(window, |this, window, cx| {
            let lost = window.focused(cx);
            if let (Some(page), None) = (&this.tabs[this.active].page, &this.sign_in) {
                page.focus(window, cx);
            }
            if window.focused(cx) == lost {
                this.focus.focus(window, cx);
            }
        })
        .detach();
        let hub = hub(cx).clone();
        let store = hub.read(cx).store.clone();
        crate::frame::remember(store.clone(), window, cx);
        let folder = hub.read(cx).engine.home().join("crashes");
        let newest = cx.background_spawn(async move {
            let report = report::crash::reports(&folder).into_iter().next()?;
            Some(report.path.file_name()?.to_str()?.to_owned())
        });
        cx.spawn(async move |this, cx| {
            if let Some(name) = newest.await {
                let _ = this.update(cx, |this, cx| this.note_crash(name, cx));
            }
        })
        .detach();
        let saved: Saved = if hub.read(cx).settings.tabs.restore == settings::Restore::All {
            store.setting("tabs").ok().flatten().unwrap_or_default()
        } else {
            Saved::default()
        };
        let first = first::start(&hub.read(cx).settings.tabs.first, cx);
        let (places, mut active) = first::restored(first.clone(), saved);
        let mut tabs: Vec<_> = places
            .into_iter()
            .map(|place| {
                let mut tab = Tab::new(place);
                // Restored tabs were visited in an earlier session.
                tab.recorded = true;
                tab.history_generation = views::history::capture(cx);
                tab
            })
            .collect();
        let forced_local = std::env::var_os("OXEL_LOCAL").filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
        if let Some(path) = forced_local.clone() {
            let place = Place { account: 0, route: Route::Local { path } };
            if let Some(ix) = tabs.iter().position(|t| t.place == place) {
                active = ix;
            } else {
                tabs.push(Tab::new(place));
                active = tabs.len() - 1;
            }
        }
        let mut recent: Vec<u64> = Vec::with_capacity(tabs.len());
        if let Some(tab) = tabs.get(active) {
            recent.push(tab.id);
        }
        for (i, tab) in tabs.iter().enumerate() {
            if i != active {
                recent.push(tab.id);
            }
        }

        cx.subscribe_in(&hub, window, |this, hub, event: &views::LinkPreview, window, cx| {
            if event.window != window.window_handle().window_id() {
                return;
            }
            if event.hovered {
                if !hub.read(cx).settings.view.link_addresses {
                    return;
                }
                this.link_preview = Some(event.url.chars().take(512).collect::<String>().into());
            } else if this.link_preview.as_deref().is_some_and(|current| event.url.starts_with(current)) {
                this.link_preview = None;
            } else {
                return;
            }
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&hub, window, |this, _, event: &views::LinkContextMenu, window, cx| {
            if event.window != window.window_handle().window_id() {
                return;
            }
            let (account, route) = (event.account, event.route.clone());
            let url = route_url(&route, cx);
            let menu = ui::PopupMenu::build(window, cx, move |menu, _, _| {
                let open_route = route.clone();
                let copy_url = url.clone();
                let web_url = url.clone();
                menu.item(ui::menu_item("Open in new tab", ui::Octicon::Plus).on_click(move |_, _, cx| {
                    let route = open_route.clone();
                    views::hub(cx).clone().update(cx, |hub, cx| hub.open(account, route, true, cx));
                }))
                .when(copy_url.starts_with("https://"), |menu| {
                    menu.item(ui::menu_item("Copy link", ui::Octicon::Link).on_click(move |_, window, cx| {
                        ui::copy_text(copy_url.clone(), window, cx);
                    }))
                    .item(ui::menu_item("Open in browser", ui::Octicon::LinkExternal).on_click(
                        move |_, _, cx| {
                            views::leave(&web_url, views::Gap::SamePage, cx);
                        },
                    ))
                })
            });
            let sub = cx.subscribe(&menu, |this, _, _: &DismissEvent, cx| {
                this.link_menu = None;
                cx.notify();
            });
            menu.focus_handle(cx).focus(window, cx);
            this.link_menu = Some((menu, event.position, sub));
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&hub, window, |this, _, open: &Open, window, cx| {
            this.open(open.place.clone(), open.how, window, cx);
        })
        .detach();
        cx.subscribe_in(&hub, window, |this, _, change: &Change, window, cx| match change {
            Change::Outbox(_) => {
                let held = held(cx);
                if std::mem::replace(&mut this.held, held) != held {
                    cx.notify();
                }
            }
            Change::Accounts => this.accounts_changed(window, cx),
            Change::Status(_) => {
                this.refresh_offline_time(cx);
                cx.notify();
            }
            Change::Image(url) => {
                let paths: Vec<_> = {
                    let hub = views::hub(cx).read(cx);
                    hub.accounts.iter().filter_map(|a| hub.engine.known_image(a.id, url)).collect()
                };
                if !paths.is_empty() {
                    this.images.update(cx, |images, cx| {
                        for path in paths {
                            images.forget(path, window, cx);
                        }
                    });
                }
                // Workspace chrome only renders the signed-in accounts' avatars.
                let base = url.split('?').next().unwrap_or(url);
                let is_account_avatar = views::hub(cx).read(cx).accounts.iter().any(|a| {
                    !a.avatar_url.is_empty() && a.avatar_url.split('?').next().unwrap_or(&a.avatar_url) == base
                });
                if is_account_avatar {
                    cx.notify();
                }
            }
            Change::Inbox(_) | Change::Transfers => cx.notify(),
            // The numbers next to "Issues" and the like, and the viewer's own status in the header.
            Change::Page(account, key) => {
                if let Some(tab) = this.tabs.get(this.active)
                    && tab.place.account == *account
                    && views::hub(cx).read(cx).engine.status(*account).health == sync::Health::Offline
                    && tab.place.route.main_answer().is_some_and(|w| w.key() == *key)
                {
                    this.refresh_offline_time(cx);
                    cx.notify();
                }
                if this.pending_nav.as_ref().is_some_and(|p| p.place.account == *account && p.main_key == *key) {
                    this.commit_pending_nav(window, cx);
                } else if this.shows(*account, key, cx) {
                    cx.notify();
                }
            }
            _ => {}
        })
        .detach();
        cx.subscribe_in(&hub, window, |this, _, moved: &RepoMoved, window, cx| this.repo_moved(moved, window, cx))
            .detach();
        cx.subscribe_in(&hub, window, |this, _, clone: &CloneGone, window, cx| {
            this.forget(|place| matches!(&place.route, Route::Local { path } if *path == clone.0), window, cx)
        })
        .detach();
        cx.subscribe_in(&hub, window, |this, _, moved: &IssueMoved, window, cx| this.issue_moved(moved, window, cx))
            .detach();
        cx.subscribe_in(&hub, window, |this, hub, _: &SettingsChanged, window, cx| {
            let settings = hub.read(cx).settings.clone();
            ui::theme::apply(crate::look(&settings, cx), window.appearance(), cx);
            this.follow_first(true, window, cx);
            if !settings.view.link_addresses {
                this.link_preview = None;
            }
            if this.animate_images != settings.view.animate_images {
                this.animate_images = settings.view.animate_images;
                this.images.update(cx, |cache, cx| cache.clear(window, cx));
            }
            window.refresh();
            cx.notify();
        })
        .detach();
        cx.observe_window_visibility(window, |_, _, window, cx| {
            // Drawing tells the pages, see `render`.
            window.refresh();
            cx.notify();
            if !window.is_visible() {
                views::pace::set_front(None, cx);
            }
        })
        .detach();
        cx.observe_window_activation(window, |this, window, _| {
            if !window.is_window_active() {
                this.finish_recent();
            }
        })
        .detach();
        let fullscreen = window.is_fullscreen();
        crate::keys::set_fullscreen(fullscreen, cx);
        cx.observe_window_bounds(window, |this, window, cx| {
            let fs = window.is_fullscreen();
            if this.fullscreen != fs {
                this.fullscreen = fs;
                crate::keys::set_fullscreen(fs, cx);
            }
        })
        .detach();
        // "3 minutes ago" has to keep moving.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(60)).await;
                if this.update(cx, |_, cx| cx.refresh_windows()).is_err() {
                    return;
                }
            }
        })
        .detach();

        let images = cx.new(|_| RecentImages::new(IMAGE_LIMIT));
        let mut this = Self {
            tabs,
            first,
            inbox: None,
            active,
            recent,
            cycling: None,
            cycling_with_ctrl: false,
            closed: vec![],
            images,
            animate_images: hub.read(cx).settings.view.animate_images,
            sign_in: None,
            adding: false,
            palette: None,
            menu: None,
            strip: ScrollHandle::new(),
            swipe: swipe::SwipeState::default(),
            header_hide: 0.,
            header_tab: 0,
            focus: cx.focus_handle(),
            measured: false,
            link_preview: None,
            link_menu: None,
            pending_nav: None,
            crash_notice: false,
            fullscreen,
            held: held(cx),
            offline_page_time: None,
        };
        if forced_local.is_none() {
            this.accounts_changed(window, cx);
        }
        this.show(active, window, cx);
        // The inbox counts what's unread, also before it's opened. After the first frame.
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.the_inbox(window, cx);
                this.build_tab(0, window, cx);
                cx.notify();
            });
        })
        .detach();
        this
    }

    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.take().is_some() {
            self.show(self.active, window, cx);
            return;
        }
        let place = self.tabs[self.active].place.clone();
        let mut actions = self.tabs[self.active].page.clone().map_or(vec![], |page| page.actions(cx));
        actions.push(views::history::palette_action(cx));
        let tabs = self
            .tabs
            .iter()
            .map(|t| {
                (
                    t.id,
                    t.page.as_ref().map_or_else(|| t.place.route.title(), |p| p.title(cx).to_string()),
                    t.place.route.clone(),
                )
            })
            .collect::<Vec<_>>();
        let palette =
            cx.new(|cx| Palette::new(window, cx).at(place).with_tabs(tabs.into_iter(), cx).offering(actions, cx));
        self.show_palette(palette, window, cx);
    }

    /// Asks which repository a new issue or pull request is for.
    fn choose_repo(&mut self, kind: CreateKind, window: &mut Window, cx: &mut Context<Self>) {
        let palette = cx.new(|cx| Palette::choosing(kind, window, cx));
        self.show_palette(palette, window, cx);
    }

    fn show_palette(&mut self, palette: Entity<Palette>, window: &mut Window, cx: &mut Context<Self>) {
        let below = self.tabs[self.active].page.clone();
        cx.subscribe_in(&palette, window, move |this, _, event: &PaletteEvent, window, cx| {
            this.palette = None;
            this.show(this.active, window, cx);
            match event {
                PaletteEvent::Close => {}
                PaletteEvent::Tab(id) => {
                    if let Some(i) = this.tabs.iter().position(|t| t.id == *id) {
                        this.show(i, window, cx);
                    }
                }
                PaletteEvent::Go(route) => this.go(route.clone(), false, window, cx),
                PaletteEvent::Page(action) => {
                    // Another page can have come to the front under it.
                    let front = this.tabs[this.active].page.as_ref();
                    if front.zip(below.as_ref()).is_some_and(|(front, below)| Rc::ptr_eq(front, below)) {
                        (action.run)(window, cx);
                    }
                }
                PaletteEvent::Run(action) => window.dispatch_action(action.boxed_clone(), cx),
            }
        })
        .detach();
        palette.update(cx, |palette, cx| palette.focus(window, cx));
        self.palette = Some(palette);
        cx.notify();
    }

    fn toggle_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some() || self.sign_in.is_some() {
            self.show(self.active, window, cx);
            return;
        }
        let hub_ref = hub(cx).read(cx);
        if let Some(account) = hub_ref.main_account() {
            hub_ref.engine.want(account.id, sync::profile::my_repos(), sync::Priority::Now, 60);
        }
        let unread = self.unread(cx);
        let menu = cx.new(|cx| SideMenu::new(unread, cx));
        cx.subscribe_in(&menu, window, |this, _, event: &MenuEvent, window, cx| {
            this.menu = None;
            this.show(this.active, window, cx);
            if let MenuEvent::Go(route, background) = event {
                this.go(route.clone(), *background, window, cx);
            }
        })
        .detach();
        menu.update(cx, |menu, cx| menu.focus(window, cx));
        self.menu = Some(menu);
        cx.notify();
    }

    fn focus_step(&self, step: FocusStep, cx: &mut Context<Self>) {
        let place = &self.tabs[self.active].place;
        if !hub(cx).clone().update(cx, |hub, cx| hub.focus_step(place, step, cx)) {
            cx.propagate();
        }
    }

    fn next_review(&self, cx: &mut Context<Self>) {
        let place = &self.tabs[self.active].place;
        hub(cx).clone().update(cx, |hub, cx| {
            let Some(account) = hub.main_account().map(|a| a.id) else { return };
            let current = match &place.route {
                Route::Pull { repo, number, .. }
                    if place.account == account && hub.reviews_left(account, repo, *number).is_some() =>
                {
                    Some((repo.clone(), *number))
                }
                _ => None,
            };
            hub.next_review(account, current, cx);
        });
    }

    /// Opens a page as the current account.
    fn repository_page(&mut self, destination: fn(String) -> Route, window: &mut Window, cx: &mut Context<Self>) {
        let tab = &self.tabs[self.active];
        let account = tab.place.account;
        if let Some(repo) = self.repository(cx) {
            self.open(Place { account, route: destination(repo) }, How::Here, window, cx);
        }
    }

    /// The repository that the page in front belongs to.
    fn repository(&self, cx: &App) -> Option<String> {
        let tab = &self.tabs[self.active];
        let route = tab.page.as_ref().and_then(|page| page.route(cx)).unwrap_or_else(|| tab.place.route.clone());
        route.section().map(|(repo, _)| repo)
    }

    fn go(&mut self, route: Route, background: bool, window: &mut Window, cx: &mut Context<Self>) {
        let account = if has_own_tab(&route) { 0 } else { hub(cx).read(cx).main_account().map_or(0, |a| a.id) };
        let how = if background { How::Background } else { How::Here };
        self.open(Place { account, route }, how, window, cx);
    }

    fn note_crash(&mut self, name: String, cx: &mut Context<Self>) {
        let store = &hub(cx).read(cx).store;
        if store.setting::<String>("crash_told").ok().flatten().is_none_or(|old| old < name) {
            self.crash_notice = true;
            let _ = store.set_setting("crash_told", &name);
            cx.notify();
        }
    }

    fn see_report(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.crash_notice = false;
        self.go(Route::Settings(AppSettings::Diagnostics), false, window, cx);
    }

    /// The settings as they were left, if they are open.
    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tabs.iter().position(|t| matches!(t.place.route, Route::Settings(_))) {
            Some(index) => self.show(index, window, cx),
            None => self.go(Route::Settings(AppSettings::default()), false, window, cx),
        }
    }

    /// Opens the history page in a tab, or switches to it if already open.
    fn open_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tabs.iter().position(|t| t.place.route == Route::History) {
            Some(index) => self.show(index, window, cx),
            None => self.open(Place { account: 0, route: Route::History }, How::Tab, window, cx),
        }
    }

    /// Whether a saved page is part of what the header shows.
    fn shows(&self, account: u64, key: &str, cx: &App) -> bool {
        if let Some(main) = hub(cx).read(cx).main_account()
            && main.id == account
            && sync::profile::profile(&main.login).key() == key
        {
            return true;
        }
        let place = &self.tabs[self.active].place;
        let want = match (&place.route, place.route.section()) {
            (Route::Profile { login, .. } | Route::StarList { login, .. } | Route::Team { org: login, .. }, _) => {
                sync::profile::profile(login)
            }
            (_, Some((repo, _))) => sync::profile::repo_head(&repo),
            _ => return false,
        };
        place.account == account && want.key() == key
    }

    fn open_status(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(main) = hub(cx).read(cx).main_account().cloned() {
            views::open_status_dialog(main.id, &main.login, window, cx);
        }
    }

    fn new_item(&mut self, kind: CreateKind, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(repo) = self.repository(cx) {
            let account = self.tabs[self.active].place.account;
            self.open(Place { account, route: kind.route(repo) }, How::Here, window, cx);
        } else {
            self.choose_repo(kind, window, cx);
        }
    }

    fn open_my_profile(&mut self, tab: ProfileTab, window: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = hub(cx).read(cx).main_account().cloned() else { return };
        self.open(Place { account: main.id, route: Route::Profile { login: main.login, tab } }, How::Here, window, cx);
    }

    fn publish_folder(&self, cx: &mut Context<Self>) {
        let here = Some(self.tabs[self.active].place.account).filter(|id| *id != 0);
        let account = here.or_else(|| hub(cx).read(cx).main_account().map(|a| a.id)).unwrap_or(0);
        views::repos::setup::choose_folder(account, None, cx);
    }

    fn gist_from_clipboard(&self, cx: &mut Context<Self>) {
        // Local pages belong to no account.
        let here = Some(self.tabs[self.active].place.account).filter(|id| *id != 0);
        let Some(account) = here.or(hub(cx).read(cx).main_account().map(|a| a.id)) else { return };
        // Without text it is just an empty form.
        let text = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
        new_gist_with(account, "", text, cx);
    }

    fn accounts_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let accounts = hub(cx).read(cx).accounts.clone();
        if let Some(main) = hub(cx).read(cx).main_account().cloned() {
            hub(cx).read(cx).engine.want(main.id, sync::profile::profile(&main.login), sync::Priority::Background, 300);
        }
        views::history::forget_signed_out(cx);
        match (&self.sign_in, accounts.is_empty()) {
            (None, true) => self.start_sign_in(Permissions::default(), window, cx),
            // Not asked for: it was only there because no account was.
            (Some(_), false) if !self.adding => {
                self.sign_in = None;
                self.show(self.active, window, cx);
            }
            _ => {}
        }
        self.follow_first(false, window, cx);
        // Home is about whoever is chosen in the account menu.
        if let Some(main) = hub(cx).read(cx).main_account().map(|a| a.id) {
            for tab in self.tabs.iter_mut().filter(|t| t.place.route == Route::Home && t.place.account != main) {
                tab.place.account = main;
                (tab.page, tab._observe) = (None, None);
            }
        }
        if self.sign_in.is_none() {
            self.build_tab(self.active, window, cx);
        }
        let mut i = 0;
        while i < self.tabs.len() {
            let account = self.tabs[i].place.account;
            if i > 0 && account != 0 && !accounts.iter().any(|a| a.id == account) {
                self.close_now(i, window, cx);
            } else {
                i += 1;
            }
        }
        // Nor may Cmd-Shift-T bring them back.
        self.closed.retain(|c| c.place.account == 0 || accounts.iter().any(|a| a.id == c.place.account));
        crate::keys::set_menus(cx);
        cx.notify();
    }

    fn sign_in_again(&mut self, ask: &SignInAgain, window: &mut Window, cx: &mut Context<Self>) {
        let here = Some(self.tabs[self.active].place.account).filter(|account| *account != 0);
        let account = ask.account.or(here).or_else(|| hub(cx).read(cx).main_account().map(|a| a.id));
        let ask = Permissions { account, add: ask.add.clone(), give_up: ask.give_up.clone() };
        self.start_sign_in(ask, window, cx);
    }

    fn start_sign_in(&mut self, ask: Permissions, window: &mut Window, cx: &mut Context<Self>) {
        let again = ask.account;
        let view = cx.new(|cx| SignInView::new(ask, cx));
        cx.subscribe_in(&view, window, move |this, _, &SignedIn(account), window, cx| {
            this.sign_in = None;
            if hub(cx).read(cx).engine.forgets_sign_ins() {
                let text = "This sign-in lasts until you close Oxel, because no keyring is running. \
                            GNOME Keyring or KWallet would keep it.";
                ui::WindowExt::push_notification(window, ui::Notification::warning(text), cx);
            }
            // The new sign-in may see more of a profile. Other pages can hold unsent words, so
            // they stay, and ask GitHub again the next time they look.
            let rebuild = |t: &&mut Tab| {
                matches!(
                    t.place.route,
                    Route::Profile { .. }
                        | Route::StarList { .. }
                        | Route::Team { .. }
                        | Route::Projects { .. }
                        | Route::Project { .. }
                        | Route::Package { .. }
                        | Route::RepoPackages { .. }
                )
            };
            for tab in this.tabs.iter_mut().filter(rebuild).filter(|t| t.place.account == account) {
                (tab.page, tab._observe) = (None, None);
            }
            // Signed in again from one of its pages: go on there.
            if again == Some(account) || this.adding && this.tabs[this.active].place.account == account {
                return this.show(this.active, window, cx);
            }
            // The first thing to see is what github.com shows first too.
            let home = this.tabs.iter().position(|t| t.place.route == Route::Home);
            let home = home.unwrap_or_else(|| {
                this.insert(this.tabs.len(), Place { account, route: Route::Home });
                this.tabs.len() - 1
            });
            // Only once, after the first sign-in there ever was. Home is in the tab before it.
            let store = hub(cx).read(cx).store.clone();
            let first = hub(cx).read(cx).accounts.len() == 1;
            if first && store.setting::<bool>("welcomed").ok().flatten().is_none() {
                let _ = store.set_setting("welcomed", &true);
                this.insert(home + 1, Place { account, route: Route::Help(HelpTopic::Welcome) });
                return this.show(home + 1, window, cx);
            }
            this.show(home, window, cx);
        })
        .detach();
        self.sign_in = Some(view);
        self.adding = !hub(cx).read(cx).accounts.is_empty();
        cx.notify();
    }

    // Tabs

    fn the_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InboxView> {
        let new = || {
            let inbox = cx.new(|cx| InboxView::new(window, cx));
            // Its number is in the header, whatever tab is open.
            cx.observe(&inbox, |_, _, cx| cx.notify()).detach();
            inbox
        };
        self.inbox.get_or_insert_with(new).clone()
    }

    /// How much is new in the inbox.
    fn unread(&self, cx: &App) -> usize {
        self.inbox.as_ref().map_or(0, |inbox| inbox.count(cx))
    }

    /// Makes the page of a tab, if it has none yet.
    fn build_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs[index].page.is_none() {
            let place = self.tabs[index].place.clone();
            let (page, observe) = self.build(&place, window, cx);
            let tab = &mut self.tabs[index];
            (tab.page, tab._observe) = (Some(page), Some(observe));
        }
    }

    fn build(&mut self, place: &Place, window: &mut Window, cx: &mut Context<Self>) -> (Rc<dyn AnyPage>, Subscription) {
        fn wrap<V: Page>(page: Entity<V>, cx: &mut Context<Workspace>) -> (Rc<dyn AnyPage>, Subscription) {
            let observe = cx.observe(&page, |this, _, cx| this.follow(cx));
            (Rc::new(page), observe)
        }
        report::crash::on_page(&place.route.kind());
        match &place.route {
            Route::Home => {
                let page = cx.new(|cx| HomePage::new(place.account, window, cx));
                cx.subscribe_in(&page, window, |this, _, _: &SearchFromHome, window, cx| {
                    this.toggle_palette(window, cx);
                })
                .detach();
                wrap(page, cx)
            }
            Route::Profile { login, tab } => {
                wrap(cx.new(|cx| ProfilePage::new(place.account, login.clone(), *tab, window, cx)), cx)
            }
            Route::Team { org, slug, tab } => {
                wrap(cx.new(|cx| TeamPage::new(place.account, org.clone(), slug.clone(), *tab, cx)), cx)
            }
            Route::StarList { login, slug } => wrap(
                cx.new(|cx| ProfilePage::new_star_list(place.account, login.clone(), slug.clone(), window, cx)),
                cx,
            ),
            Route::Settings(section) => wrap(cx.new(|cx| SettingsPage::new(*section, window, cx)), cx),
            Route::Seek { repo, sought } => {
                wrap(cx.new(|cx| SeekPage::new(place.account, repo.clone(), sought.clone(), cx)), cx)
            }
            // Never a tab's place: `open` takes the comment off.
            Route::Comment { on, .. } => {
                let place = Place { account: place.account, route: (**on).clone() };
                self.build(&place, window, cx)
            }
            Route::Pull { repo, number, tab } => {
                wrap(cx.new(|cx| ThreadPage::new(place.account, repo.clone(), *number, Some(*tab), window, cx)), cx)
            }
            Route::Issue { repo, number } => {
                wrap(cx.new(|cx| ThreadPage::new(place.account, repo.clone(), *number, None, window, cx)), cx)
            }
            Route::IssueDocument { repo, number, document } => wrap(
                cx.new(|cx| views::IssueDocumentPage::new(place.account, repo.clone(), *number, *document, cx)),
                cx,
            ),
            Route::Milestones { repo, closed } => {
                wrap(cx.new(|cx| views::MilestonesPage::new(place.account, repo.clone(), *closed, None, cx)), cx)
            }
            Route::Milestone { repo, number } => {
                wrap(cx.new(|cx| views::MilestonesPage::new(place.account, repo.clone(), false, Some(*number), cx)), cx)
            }
            Route::Labels { repo } => {
                wrap(cx.new(|cx| views::LabelsPage::new(place.account, repo.clone(), window, cx)), cx)
            }
            Route::NewIssue(repo) => wrap(cx.new(|cx| NewIssuePage::new(place.account, repo.clone(), window, cx)), cx),
            Route::NewPull { repo, range } => {
                wrap(cx.new(|cx| NewPullPage::new(place.account, repo.clone(), range.clone(), window, cx)), cx)
            }
            Route::Pulls(query) | Route::Issues(query) => {
                let pulls = matches!(place.route, Route::Pulls(_));
                match place.route.section() {
                    Some((repo, _)) => {
                        wrap(cx.new(|cx| RepoList::new(place.account, repo, query, pulls, window, cx)), cx)
                    }
                    None => wrap(cx.new(|cx| SearchView::new(place.account, query.clone(), pulls, window, cx)), cx),
                }
            }
            Route::Repo(repo) => wrap(
                cx.new(|cx| CodePage::new(place.account, repo.clone(), String::new(), String::new(), None, window, cx)),
                cx,
            ),
            Route::Code { repo, rev, path } => {
                let (repo, rev, path) = (repo.clone(), rev.clone(), path.clone());
                wrap(cx.new(|cx| CodePage::new(place.account, repo, rev, path, None, window, cx)), cx)
            }
            Route::Lines { repo, rev, path, from, to } => {
                let (repo, rev, path, lines) = (repo.clone(), rev.clone(), path.clone(), Some((*from, *to)));
                wrap(cx.new(|cx| CodePage::new(place.account, repo, rev, path, lines, window, cx)), cx)
            }
            Route::Blame { repo, rev, path } => {
                wrap(cx.new(|cx| BlamePage::new(place.account, repo.clone(), rev.clone(), path.clone(), cx)), cx)
            }
            Route::Commits { repo, rev, path } => {
                wrap(cx.new(|cx| CommitsPage::new(place.account, repo.clone(), rev.clone(), path.clone(), cx)), cx)
            }
            Route::Commit { repo, sha } => {
                wrap(cx.new(|cx| CommitPage::new(place.account, repo.clone(), sha.clone(), window, cx)), cx)
            }
            Route::MergeQueue { repo, branch } => wrap(
                cx.new(|cx| views::MergeQueuePage::new(place.account, repo.clone(), branch.clone(), window, cx)),
                cx,
            ),
            Route::Branches(repo) => wrap(cx.new(|cx| BranchesPage::new(place.account, repo.clone(), window, cx)), cx),
            Route::Tags(repo) => wrap(cx.new(|cx| TagsPage::new(place.account, repo.clone(), window, cx)), cx),
            Route::Releases(repo) => wrap(cx.new(|cx| ReleasesPage::new(place.account, repo.clone(), None, cx)), cx),
            Route::Release { repo, tag } => {
                wrap(cx.new(|cx| ReleasesPage::new(place.account, repo.clone(), Some(tag.clone()), cx)), cx)
            }
            Route::EditRelease { repo, tag } => {
                wrap(cx.new(|cx| EditReleasePage::new(place.account, repo.clone(), tag.clone(), window, cx)), cx)
            }
            Route::Compare { repo, range } => {
                wrap(cx.new(|cx| ComparePage::new(place.account, repo.clone(), range.clone(), cx)), cx)
            }
            Route::CodeSearch { repo, query } => {
                wrap(cx.new(|cx| CodeSearchPage::new(place.account, repo.clone(), query.clone(), window, cx)), cx)
            }
            Route::Search { kind, query } => {
                wrap(cx.new(|cx| FindPage::new(place.account, *kind, query.clone(), window, cx)), cx)
            }
            Route::Explore => wrap(cx.new(|cx| ExplorePage::new(place.account, cx)), cx),
            Route::Topic(name) => wrap(cx.new(|cx| TopicPage::new(place.account, name.clone(), cx)), cx),
            Route::Trending { language, since } => {
                wrap(cx.new(|cx| TrendingPage::new(place.account, language.clone(), *since, cx)), cx)
            }
            Route::Actions { repo, workflow, query } => {
                let (repo, workflow, query) = (repo.clone(), workflow.clone(), query.clone());
                wrap(cx.new(|cx| ActionsPage::new(place.account, repo, workflow, query, window, cx)), cx)
            }
            Route::Run { repo, id, attempt, job } => {
                wrap(cx.new(|cx| RunPage::new(place.account, repo.clone(), *id, *attempt, *job, window, cx)), cx)
            }
            Route::Caches(repo) => wrap(cx.new(|cx| CachesPage::new(place.account, repo.clone(), window, cx)), cx),
            Route::NewWorkflow(repo) => {
                wrap(cx.new(|cx| StartersPage::new(place.account, repo.clone(), window, cx)), cx)
            }
            Route::CompareRuns { repo, before, after } => {
                wrap(cx.new(|cx| CompareRunsPage::new(place.account, repo.clone(), *before, *after, cx)), cx)
            }
            Route::Artifact { repo, run, id } => {
                wrap(cx.new(|cx| ArtifactPage::new(place.account, repo.clone(), *run, *id, cx)), cx)
            }
            Route::RepoPackages { repo } => {
                let owner = repo.split('/').next().unwrap_or_default().to_owned();
                wrap(
                    cx.new(|cx| views::PackageList::new(place.account, owner, Some(repo.clone()), None, window, cx)),
                    cx,
                )
            }
            Route::Package { owner, repo, kind, name } => wrap(
                cx.new(|cx| {
                    views::PackagePage::new(place.account, owner.clone(), repo.clone(), *kind, name.clone(), cx)
                }),
                cx,
            ),
            Route::Projects { repo, closed, words } => {
                let (repo, closed, words) = (repo.clone(), *closed, words.clone());
                wrap(cx.new(|cx| ProjectList::new_repo(place.account, repo, closed, words, window, cx)), cx)
            }
            Route::Project { owner, org, number, view } => {
                let (owner, org, number, view) = (owner.clone(), *org, *number, *view);
                wrap(cx.new(|cx| ProjectPage::new(place.account, owner, org, number, view, window, cx)), cx)
            }
            Route::ProjectFields { owner, org, number } => {
                let (owner, org, number) = (owner.clone(), *org, *number);
                wrap(cx.new(|cx| ProjectFieldsPage::new(place.account, owner, org, number, window, cx)), cx)
            }
            Route::ProjectSettings { owner, org, number } => {
                let (owner, org, number) = (owner.clone(), *org, *number);
                wrap(cx.new(|cx| ProjectSettingsPage::new(place.account, owner, org, number, window, cx)), cx)
            }
            Route::ProjectArchive { owner, org, number } => {
                let (owner, org, number) = (owner.clone(), *org, *number);
                wrap(cx.new(|cx| ProjectArchivePage::new(place.account, owner, org, number, window, cx)), cx)
            }
            Route::Agents { repo } => wrap(cx.new(|cx| AgentsPage::new(place.account, repo.clone(), window, cx)), cx),
            Route::AgentTask { repo, id } => {
                wrap(cx.new(|cx| TaskPage::new(place.account, repo.clone(), id.clone(), window, cx)), cx)
            }
            Route::Spaces => wrap(cx.new(|cx| SpacesPage::new(place.account, cx)), cx),
            Route::NewSpace => wrap(cx.new(|cx| NewSpacePage::new(place.account, window, cx)), cx),
            Route::Space { owner, number } => {
                wrap(cx.new(|cx| SpacePage::new(place.account, owner.clone(), *number, window, cx)), cx)
            }
            Route::Automations(repo) => wrap(cx.new(|cx| AutomationsPage::new(place.account, repo.clone(), cx)), cx),
            Route::NewAutomation(repo) => {
                wrap(cx.new(|cx| NewAutomationPage::new(place.account, repo.clone(), window, cx)), cx)
            }
            Route::Automation { repo, id } => {
                wrap(cx.new(|cx| AutomationPage::new(place.account, repo.clone(), id.clone(), window, cx)), cx)
            }
            Route::NewRepo { template } => {
                wrap(cx.new(|cx| NewRepoPage::new(place.account, template.clone(), window, cx)), cx)
            }
            Route::Import => wrap(cx.new(|cx| ImportPage::new(place.account, window, cx)), cx),
            Route::Publish { path, repo } => {
                wrap(cx.new(|cx| PublishPage::new(place.account, path.clone(), repo.clone(), window, cx)), cx)
            }
            Route::EditFile { repo, rev, path } => {
                let (repo, rev, path) = (repo.clone(), rev.clone(), path.clone());
                wrap(cx.new(|cx| EditPage::new(place.account, repo, rev, path, String::new(), window, cx)), cx)
            }
            Route::NewFile { repo, rev, folder } => {
                let (repo, rev, folder) = (repo.clone(), rev.clone(), folder.clone());
                wrap(cx.new(|cx| EditPage::new(place.account, repo, rev, String::new(), folder, window, cx)), cx)
            }
            Route::UploadFiles { repo, rev, folder } => {
                let (repo, rev, folder) = (repo.clone(), rev.clone(), folder.clone());
                wrap(cx.new(|cx| UploadPage::new(place.account, repo, rev, folder, window, cx)), cx)
            }
            Route::DeleteFile { repo, rev, path } => {
                let (repo, rev, path) = (repo.clone(), rev.clone(), path.clone());
                wrap(cx.new(|cx| DeletePage::new(place.account, repo, rev, path, window, cx)), cx)
            }
            Route::Forks(repo) => wrap(cx.new(|cx| ForksPage::new(place.account, repo.clone(), cx)), cx),
            Route::Drafts => wrap(cx.new(DraftsPage::new), cx),
            Route::Waiting => wrap(cx.new(WaitingPage::new), cx),
            Route::Help(topic) => wrap(cx.new(|cx| HelpPage::new(*topic, cx)), cx),
            Route::History => wrap(cx.new(|cx| HistoryPage::new(window, cx)), cx),
            Route::InboxRules => wrap(cx.new(views::RulesPage::new), cx),
            Route::Watching => wrap(cx.new(|cx| views::WatchingPage::new(place.account, window, cx)), cx),
            Route::InboxRule { index, from } => {
                wrap(cx.new(|cx| views::RuleForm::new(*index, from.clone(), window, cx)), cx)
            }
            Route::Codespaces => wrap(cx.new(|cx| views::CodespacesPage::new(place.account, cx)), cx),
            Route::Gists { login, tab } => {
                wrap(cx.new(|cx| GistsPage::new(place.account, login.clone(), *tab, window, cx)), cx)
            }
            Route::Gist { owner, id, sha } => {
                let (owner, id, sha) = (owner.clone(), id.clone(), sha.clone());
                wrap(cx.new(|cx| GistPage::new(place.account, owner, id, sha, window, cx)), cx)
            }
            Route::NewGist => wrap(cx.new(|cx| GistForm::new(place.account, None, window, cx)), cx),
            Route::EditGist { owner, id } => {
                let of = Some((owner.clone(), id.clone()));
                wrap(cx.new(|cx| GistForm::new(place.account, of, window, cx)), cx)
            }
            Route::Activity { repo, filter } => {
                wrap(cx.new(|cx| ActivityPage::new(place.account, repo.clone(), filter.clone(), cx)), cx)
            }
            Route::Insights { repo, page, period } => {
                let (repo, period) = (repo.clone(), period.clone());
                wrap(cx.new(|cx| InsightsPage::new(place.account, repo, *page, period, window, cx)), cx)
            }
            Route::CommitsBy { repo, author } => {
                wrap(cx.new(|cx| CommitsPage::by(place.account, repo.clone(), author.clone(), cx)), cx)
            }
            Route::Security { repo, page, query } => {
                let (repo, query) = (repo.clone(), query.clone());
                wrap(cx.new(|cx| SecurityPage::new(place.account, repo, *page, query, window, cx)), cx)
            }
            Route::Ruleset { repo, id } => {
                wrap(cx.new(|cx| RepoSettingsPage::ruleset(place.account, repo.clone(), *id, cx)), cx)
            }
            Route::Environment { repo, id } => {
                wrap(cx.new(|cx| RepoSettingsPage::environment(place.account, repo.clone(), *id, window, cx)), cx)
            }
            Route::Webhook { repo, id } => {
                wrap(cx.new(|cx| RepoSettingsPage::webhook(place.account, repo.clone(), *id, window, cx)), cx)
            }
            Route::RepoSettings { repo, page } => {
                wrap(cx.new(|cx| RepoSettingsPage::new(place.account, repo.clone(), *page, window, cx)), cx)
            }
            Route::Alert { repo, kind, number } => {
                wrap(cx.new(|cx| AlertPage::new(place.account, repo.clone(), *kind, *number, cx)), cx)
            }
            Route::Advisory { repo, ghsa } => {
                let (repo, ghsa) = (repo.clone(), ghsa.clone());
                wrap(cx.new(|cx| AdvisoryPage::new(place.account, repo, ghsa, window, cx)), cx)
            }
            Route::NewAdvisory { repo } => {
                wrap(cx.new(|cx| AdvisoryFormPage::new(place.account, repo.clone(), None, window, cx)), cx)
            }
            Route::Advisories { query } => {
                wrap(cx.new(|cx| AdvisoryDatabasePage::new(place.account, query.clone(), window, cx)), cx)
            }
            Route::KnownAdvisory { ghsa } => {
                wrap(cx.new(|cx| KnownAdvisoryPage::new(place.account, ghsa.clone(), cx)), cx)
            }
            Route::MyAlerts => wrap(cx.new(|cx| MyAlertsPage::new(place.account, cx)), cx),
            Route::Deployments { repo, environment } => {
                wrap(cx.new(|cx| DeploymentsPage::new(place.account, repo.clone(), environment.clone(), cx)), cx)
            }
            Route::Discussions { repo, category, query } => {
                let (repo, category, query) = (repo.clone(), category.clone(), query.clone());
                wrap(cx.new(|cx| DiscussionsPage::new(place.account, repo, category, query, window, cx)), cx)
            }
            Route::Discussion { repo, number } => {
                wrap(cx.new(|cx| DiscussionPage::new(place.account, repo.clone(), *number, window, cx)), cx)
            }
            Route::NewDiscussion { repo, category } => {
                let (repo, category) = (repo.clone(), category.clone());
                wrap(cx.new(|cx| NewDiscussionPage::new(place.account, repo, category, window, cx)), cx)
            }
            Route::Wiki { repo, page, rev } => {
                let (repo, page, rev) = (repo.clone(), page.clone(), rev.clone());
                wrap(cx.new(|cx| WikiPage::new(place.account, repo, page, rev, window, cx)), cx)
            }
            Route::WikiHistory { repo, page, compare } => {
                let (repo, page, compare) = (repo.clone(), page.clone(), compare.clone());
                wrap(cx.new(|cx| WikiHistoryPage::new(place.account, repo, page, compare, window, cx)), cx)
            }
            Route::WikiEdit { repo, page } => {
                let (repo, page) = (repo.clone(), page.clone());
                wrap(cx.new(|cx| WikiEditPage::new(place.account, repo, page, window, cx)), cx)
            }
            Route::Stargazers(repo) => wrap(cx.new(|cx| PeoplePage::new(place.account, repo.clone(), false, cx)), cx),
            Route::Watchers(repo) => wrap(cx.new(|cx| PeoplePage::new(place.account, repo.clone(), true, cx)), cx),
            Route::Clones => wrap(cx.new(|cx| ClonesPage::new(window, cx)), cx),
            Route::Local { path } => wrap(cx.new(|cx| LocalPage::new(path.clone(), window, cx)), cx),
            Route::Inbox => wrap(self.the_inbox(window, cx), cx),
        }
    }

    /// A page can move in place, for example to other search results, or learn its title later.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let mut moved = false;
        let mut visits = vec![];
        let mut titles = vec![];
        for tab in &mut self.tabs {
            if let Some(route) = tab.page.as_ref().and_then(|p| p.route(cx)).filter(|r| *r != tab.place.route) {
                let old = std::mem::replace(&mut tab.place.route, route);
                let before = Place { account: tab.place.account, route: old.clone() };
                hub(cx).clone().update(cx, |hub, _| hub.focus_moved(&before, &tab.place));
                // A branch name with slashes is worked out later, at the same address. The sections of
                // the settings have no addresses of their own.
                if old.url() != tab.place.route.url() || matches!(old, Route::Settings(_)) {
                    let place = Place { account: tab.place.account, route: old };
                    tab.remember(Visit { place, page: None });
                }
                let title = tab.page.as_ref().map_or_else(|| tab.place.route.title().into(), |p| p.title(cx));
                tab.recorded = true;
                tab.history_generation = views::history::capture(cx);
                tab.last_title = title.clone();
                visits.push((tab.place.clone(), title));
                moved = true;
            } else if let Some(page) = &tab.page {
                let title = page.title(cx);
                if title != tab.last_title && !title.is_empty() {
                    tab.last_title = title.clone();
                    if tab.recorded
                        && tab.history_generation.is_some()
                        && tab.history_generation == views::history::capture(cx)
                    {
                        titles.push((tab.history_generation, tab.place.clone(), title));
                    }
                }
            }
        }
        if self.sign_in.is_none() {
            for (place, title) in visits {
                views::history::record(place, title.to_string(), cx);
            }
            for (generation, place, title) in titles {
                views::history::update_title(generation, &place, &title, cx);
            }
        }
        if moved {
            hub(cx).read(cx).ask_around(&self.tabs[self.active].place);
            self.save(cx);
        }
        cx.notify();
    }

    /// For `tools/measure.py`: shows every open tab, `rounds` times, and prints how long each took to draw. With
    /// `scroll` it then scrolls each and prints how its frames went.
    fn tour(rounds: usize, scroll: bool, window: &mut Window, cx: &mut Context<Self>) {
        // A page that is only passed by needs less time than one that is measured.
        let pause = Duration::from_millis(if rounds > 1 { 120 } else { 1200 });
        cx.spawn_in(window, async move |this, cx| {
            let tabs = this.update(cx, |this, _| this.tabs.len()).unwrap_or(0);
            for index in (0..rounds).flat_map(|_| 1..tabs) {
                cx.background_executor().timer(pause).await;
                let shown = this.update_in(cx, |this, window, cx| {
                    let start = std::time::Instant::now();
                    this.show(index, window, cx);
                    // The first of these runs before the page is drawn, the second after.
                    window.on_next_frame(move |window, _| {
                        window.on_next_frame(move |_, _| {
                            if rounds == 1 {
                                println!("tab {index} after {} ms", start.elapsed().as_millis())
                            }
                        });
                    });
                });
                if shown.is_err() {
                    return;
                }
                if scroll {
                    // Until what it shows has been loaded and laid out.
                    cx.background_executor().timer(Duration::from_secs(4)).await;
                    let (done, wait) = async_channel::bounded(1);
                    let start = std::time::Instant::now();
                    let begun = cx.update(|window, _| scroll_on(SCROLLED, start, vec![], done, window));
                    let Some(mut frames) = (if begun.is_ok() { wait.recv().await.ok() } else { None }) else { return };
                    frames.sort_by(f32::total_cmp);
                    let late = frames.iter().filter(|ms| **ms > 17.).count();
                    let (middle, slowest) = (frames[frames.len() / 2], frames[frames.len() - 1]);
                    println!("scrolled {index}: median {middle:.1} ms, slowest {slowest:.1} ms, {late} late");
                }
            }
            // The last page still has to be drawn.
            cx.background_executor().timer(Duration::from_millis(1200)).await;
            println!("tabs done");
        })
        .detach();
    }

    fn promote(&mut self, id: u64) {
        self.recent.retain(|&other| other != id);
        self.recent.insert(0, id);
    }

    fn show(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.link_preview = None;
        let index = index.min(self.tabs.len() - 1);
        self.cycling = None;
        self.cycling_with_ctrl = false;
        let id = self.tabs[index].id;
        self.promote(id);
        self.activate(index, window, cx);
    }

    fn refresh_offline_time(&mut self, cx: &App) {
        let hub = hub(cx).read(cx);
        self.offline_page_time = self.tabs.get(self.active).and_then(|tab| {
            let place = &tab.place;
            let status = hub.engine.status(place.account);
            if status.health != sync::Health::Offline {
                return None;
            }
            hub.store.page_time(place.account, &place.route.main_answer()?.key()).ok().flatten()
        });
    }
    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let index = index.min(self.tabs.len() - 1);
        if index != self.active {
            // It lists what can be done on the page it was opened over.
            self.palette = None;
        }
        self.active = index;
        self.refresh_offline_time(cx);
        self.build_tab(self.active, window, cx);
        let mark = self.tabs[self.active].mark.take();
        if let Some(page) = &self.tabs[self.active].page {
            page.focus(window, cx);
            if let Some(mark) = mark {
                page.point(mark, window, cx);
            }
        }
        if self.sign_in.is_none() && !self.tabs[self.active].recorded {
            let tab = &mut self.tabs[self.active];
            let title = tab.page.as_ref().map_or_else(|| tab.place.route.title().into(), |page| page.title(cx));
            tab.recorded = true;
            tab.history_generation = views::history::capture(cx);
            tab.last_title = title.clone();
            let place = tab.place.clone();
            views::history::record(place, title.to_string(), cx);
        }
        self.strip.scroll_to_item(self.active);
        hub(cx).read(cx).ask_around(&self.tabs[self.active].place);
        self.save(cx);
        cx.notify();
    }

    /// Steps through tabs in order of last use while Ctrl stays held down.
    fn cycle_recent(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.cycling.is_some() && self.cycling_with_ctrl && !window.modifiers().control {
            self.finish_recent();
        }
        self.recent.retain(|id| self.tabs.iter().any(|tab| tab.id == *id));
        // A new first tab comes from the settings, not from `insert`.
        let missing: Vec<_> = self.tabs.iter().map(|tab| tab.id).filter(|id| !self.recent.contains(id)).collect();
        self.recent.extend(missing);
        let len = self.recent.len();
        if len <= 1 {
            return;
        }
        if self.cycling.is_none() {
            self.cycling_with_ctrl = window.modifiers().control;
        }
        let pos = match self.cycling {
            Some(pos) if forward => (pos + 1) % len,
            Some(pos) => (pos + len - 1) % len,
            None if forward => 1,
            None => len - 1,
        };
        self.cycling = Some(pos);
        if let Some(index) = self.tabs.iter().position(|tab| tab.id == self.recent[pos]) {
            self.activate(index, window, cx);
        }
    }

    /// Commits the tab chosen by Ctrl-Tab to the front of the MRU order when Ctrl is released.
    fn finish_recent(&mut self) {
        self.cycling_with_ctrl = false;
        if self.cycling.take().is_some()
            && let Some(tab) = self.tabs.get(self.active)
        {
            let id = tab.id;
            self.promote(id);
        }
    }

    /// What was about something that is gone goes from the tabs and from the way back.
    fn forget(&mut self, gone: impl Fn(&Place) -> bool, window: &mut Window, cx: &mut Context<Self>) {
        self.closed.retain(|closed| !gone(&closed.place));
        let here = self.tabs[self.active].id;
        for tab in &mut self.tabs {
            tab.back.retain(|visit| !gone(&visit.place));
            tab.forward.retain(|visit| !gone(&visit.place));
            if gone(&tab.place) {
                tab.place.route = Route::Home;
                (tab.page, tab._observe) = (None, None);
            }
        }
        // One page that says "Home" is enough.
        let mut index = 0;
        self.tabs.retain(|tab| {
            index += 1;
            index == 1 || tab.id == here || tab.page.is_some() || tab.place.route != Route::Home
        });
        self.recent.retain(|id| self.tabs.iter().any(|tab| tab.id == *id));
        if gone(&self.first) {
            self.first.route = Route::Home;
        }
        let active = self.tabs.iter().position(|tab| tab.id == here).unwrap_or(0);
        self.show(active, window, cx);
    }

    /// Tabs and the way back follow a repository to its new name. What was about one that is gone goes too.
    fn repo_moved(&mut self, moved: &RepoMoved, window: &mut Window, cx: &mut Context<Self>) {
        let hub = hub(cx).clone();
        // The first tab may be this repository because the settings say so.
        let named = matches!(&hub.read(cx).settings.tabs.first,
            settings::Start::Repository(name) if name.eq_ignore_ascii_case(&moved.from));
        let Some(to) = &moved.to else {
            let gone =
                |place: &Place| place.route.section().is_some_and(|(repo, _)| repo.eq_ignore_ascii_case(&moved.from));
            if named {
                hub.update(cx, |hub, cx| hub.set(&["tabs", "first"], "home", cx));
            }
            return self.forget(gone, window, cx);
        };
        let follow = |place: &mut Place| match place.route.moved(&moved.from, to) {
            Some(route) => {
                place.route = route;
                true
            }
            None => false,
        };
        follow(&mut self.first);
        for closed in &mut self.closed {
            follow(&mut closed.place);
        }
        for tab in &mut self.tabs {
            for visit in tab.back.iter_mut().chain(&mut tab.forward) {
                if follow(&mut visit.place) {
                    visit.page = None;
                }
            }
            if follow(&mut tab.place) {
                (tab.page, tab._observe) = (None, None);
            }
        }
        if named {
            hub.update(cx, |hub, cx| hub.set(&["tabs", "first"], to.as_str(), cx));
        }
        self.show(self.active, window, cx);
    }

    /// Tabs and the way back follow an issue to its new repository.
    fn issue_moved(&mut self, moved: &IssueMoved, window: &mut Window, cx: &mut Context<Self>) {
        let (from, to) = (&moved.from, &moved.to);
        let follow = |place: &mut Place| {
            let here = matches!(&place.route,
                Route::Issue { repo, number } if *number == from.1 && repo.eq_ignore_ascii_case(&from.0));
            if here {
                place.route = Route::Issue { repo: to.0.clone(), number: to.1 };
            }
            here
        };
        follow(&mut self.first);
        for closed in &mut self.closed {
            follow(&mut closed.place);
        }
        let mut any = false;
        for tab in &mut self.tabs {
            for visit in tab.back.iter_mut().chain(&mut tab.forward) {
                if follow(&mut visit.place) {
                    visit.page = None;
                }
            }
            if follow(&mut tab.place) {
                (tab.page, tab._observe) = (None, None);
                any = true;
            }
        }
        if any {
            self.show(self.active, window, cx);
        }
    }

    fn insert(&mut self, at: usize, place: Place) {
        let tab = Tab::new(place);
        // New background tabs sit at the end of MRU order; foreground ones are promoted by `show`.
        self.recent.push(tab.id);
        self.tabs.insert(at, tab);
        self.active += usize::from(self.active >= at);
    }

    fn find_inbox_in_history(&self) -> Option<(usize, bool, usize)> {
        for (i, tab) in self.tabs.iter().enumerate() {
            if let Some(pos) = tab.back.iter().rposition(|v| v.place.route == Route::Inbox) {
                return Some((i, false, tab.back.len() - pos));
            }
            if let Some(pos) = tab.forward.iter().rposition(|v| v.place.route == Route::Inbox) {
                return Some((i, true, tab.forward.len() - pos));
            }
        }
        None
    }

    fn overlays_open(&self, window: &mut Window, cx: &mut App) -> bool {
        self.sign_in.is_some()
            || self.palette.is_some()
            || self.menu.is_some()
            || self.link_menu.is_some()
            || window.has_active_dialog(cx)
            || window.has_active_sheet(cx)
    }

    fn step_many(
        &mut self,
        tab_index: usize,
        forward: bool,
        steps: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stays = false;
        if !stays && let Some(page) = self.tabs[tab_index].page.clone() {
            let id = self.tabs[tab_index].id;
            let view = cx.weak_entity();
            let proceed = Rc::new(move |window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    if let Some(index) = this.tabs.iter().position(|t| t.id == id) {
                        for _ in 0..steps {
                            if !this.tabs[index].step(forward, window, cx) {
                                break;
                            }
                        }
                        this.show(index, window, cx);
                    }
                });
            });
            if page.ask_before_closing(window, cx, proceed) {
                return;
            }
        }
        for _ in 0..steps {
            if !self.tabs[tab_index].step(forward, window, cx) {
                break;
            }
        }
        self.show(tab_index, window, cx);
    }

    /// Applies the user's preferred landing tab when navigating to a profile or pull request from another page.
    fn apply_default_tab(route: Route, current: &Route, has_mark: bool, settings: &settings::Settings) -> Route {
        if has_mark {
            return route;
        }
        match route {
            Route::Profile { login, tab: ProfileTab::Overview }
                if settings.profile.default_tab == settings::ProfileDefaultTab::Repositories =>
            {
                let on_same_profile =
                    matches!(current, Route::Profile { login: cur, .. } if cur.eq_ignore_ascii_case(&login));
                let tab = if on_same_profile { ProfileTab::Overview } else { ProfileTab::Repositories };
                Route::Profile { login, tab }
            }
            Route::Pull { repo, number, tab: views::PullTab::Conversation }
                if settings.pulls.default_tab == settings::PullDefaultTab::Files =>
            {
                let on_same_pull = matches!(
                    current,
                    Route::Pull { repo: cur_repo, number: cur_num, .. }
                        if cur_repo.eq_ignore_ascii_case(&repo) && *cur_num == number
                );
                let tab = if on_same_pull { views::PullTab::Conversation } else { views::PullTab::Files };
                Route::Pull { repo, number, tab }
            }
            other => other,
        }
    }

    /// Goes somewhere the way a browser does: in this tab, with a way back.
    fn open(&mut self, place: Place, how: How, window: &mut Window, cx: &mut Context<Self>) {
        // A link to a comment is a link to its page, and something to do there.
        let (route, mark) = place.route.split();
        let mut place = Place { account: place.account, route };
        if place.route == Route::Inbox {
            place = first::inbox();
            if let Some(index) = self.tabs.iter().position(|t| t.place.route == Route::Inbox) {
                let left = self.active;
                self.show(index, window, cx);
                // Focus is through, and its tab was only for it.
                if how == How::Replace && left != index {
                    self.close(left, window, cx);
                }
                return;
            }
            if let Some((index, forward, steps)) = self.find_inbox_in_history() {
                let left = self.active;
                self.show(index, window, cx);
                self.step_many(index, forward, steps, window, cx);
                if how == How::Replace && left != index {
                    self.close(left, window, cx);
                }
                return;
            }
        }
        // Home as the first tab is where "Home" leads.
        if place.route == Route::Home && how == How::Here && self.first.route == Route::Home {
            if self.tabs[0].place == place {
                self.show(0, window, cx);
                return;
            }
            self.show(0, window, cx);
        }
        let s = &hub(cx).read(cx).settings;
        let (first_opens, inbox_opens) = (s.tabs.first_opens, s.inbox.opens);
        place.route = Self::apply_default_tab(place.route, &self.tabs[self.active].place.route, mark.is_some(), s);
        let pinned = (self.active == 0).then_some(&self.first.route);
        let how_now =
            how_to_get(how, pinned, &self.tabs[self.active].place.route, &place.route, first_opens, inbox_opens);
        if matches!(how_now, How::Here | How::Replace)
            && self.tabs[self.active].place != place
            && !self.tabs[self.active].place.route.same_page(&place.route)
            && let Some(page) = self.tabs[self.active].page.clone()
        {
            let id = self.tabs[self.active].id;
            let view = cx.weak_entity();
            let place_next = place.clone();
            let proceed = Rc::new(move |window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    if let Some(index) = this.tabs.iter().position(|t| t.id == id) {
                        this.active = index;
                        this.open_here(how_now, place_next.clone(), mark, window, cx);
                    }
                });
            });
            if page.ask_before_closing(window, cx, proceed) {
                return;
            }
        }
        self.open_here(how_now, place, mark, window, cx);
    }

    fn commit_pending_nav(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_nav.take() else { return };
        if let Some(index) = self.tabs.iter().position(|t| t.id == pending.tab_id) {
            let tab = &mut self.tabs[index];
            if tab.place != pending.place {
                tab.go(pending.place);
            }
            tab.mark = pending.mark;
            if self.active == index {
                self.show(index, window, cx);
            } else {
                self.save(cx);
                cx.notify();
            }
        }
    }

    fn open_here(&mut self, how: How, place: Place, mark: Option<Mark>, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_nav = None;
        let here_id = self.tabs[self.active].id;
        if how == How::Here && self.tabs[self.active].place != place && self.tabs[self.active].page.is_some() {
            let (hold, main_want, online) = {
                let h = hub(cx).read(cx);
                let hold = h.settings.view.loading == settings::Loading::PreviousPage;
                let main_want = place.route.main_answer();
                let online =
                    matches!(h.engine.status(place.account).health, sync::Health::Fine | sync::Health::Starting);
                let cached =
                    main_want.as_ref().is_some_and(|w| h.store.page(place.account, &w.key()).ok().flatten().is_some());
                (hold && !cached, main_want, online)
            };
            if hold
                && online
                && let Some(main_want) = main_want
            {
                let main_key = main_want.key();
                let wait_key = main_key.clone();
                {
                    let h = hub(cx).read(cx);
                    h.engine.want(place.account, main_want, sync::Priority::Now, 60);
                    h.ask_around(&place);
                }
                let weak = cx.weak_entity();
                let timer = cx.spawn_in(window, async move |_, cx| {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    let _ = cx.update(|window, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            if this.pending_nav.as_ref().is_some_and(|p| p.main_key == wait_key) {
                                this.commit_pending_nav(window, cx);
                            }
                        });
                    });
                });
                self.pending_nav = Some(PendingNav { tab_id: here_id, place, mark, main_key, _timer: timer });
                cx.notify();
                return;
            }
        }
        let here = &mut self.tabs[self.active];
        match how {
            How::Here => {
                if here.place != place {
                    here.go(place);
                }
                here.mark = mark;
                self.show(self.active, window, cx);
            }
            How::Replace => {
                hub(cx).clone().update(cx, |hub, _| hub.focus_moved(&here.place, &place));
                here.place = place;
                (here.page, here._observe) = (None, None);
                here.recorded = false;
                here.history_generation = None;
                here.last_title = SharedString::default();
                here.mark = mark;
                self.show(self.active, window, cx);
            }
            How::Tab => {
                let same = |t: &Tab| t.place.account == place.account && t.place.route.same_page(&place.route);
                // The one in front, if there are several.
                let open =
                    Some(self.active).filter(|i| same(&self.tabs[*i])).or_else(|| self.tabs.iter().position(same));
                // The settings go from section to section in their tab.
                if let (Some(index), Route::Settings(_)) = (open, &place.route) {
                    let tab = &mut self.tabs[index];
                    match &tab.page {
                        Some(page) => _ = page.go(&place.route, window, cx),
                        None => tab.place.route = place.route.clone(),
                    }
                }
                let index = open.unwrap_or_else(|| {
                    // Next to where it came from, like a browser.
                    self.insert(self.active + 1, place);
                    self.active + 1
                });
                self.tabs[index].recorded = false;
                self.tabs[index].history_generation = None;
                self.tabs[index].mark = mark;
                self.show(index, window, cx);
            }
            How::Background => {
                self.insert(self.tabs.len(), place);
                self.tabs.last_mut().expect("just added").mark = mark;
                self.save(cx);
                cx.notify();
            }
        }
    }

    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let tab = &self.tabs[self.active];
        let next = if forward { tab.forward.last() } else { tab.back.last() };
        let Some(next) = next else { return };
        let stays = next.page.is_none()
            && next.place.account == tab.place.account
            && tab.place.route.same_page(&next.place.route);
        if !stays && let Some(page) = tab.page.clone() {
            let id = tab.id;
            let view = cx.weak_entity();
            let proceed = Rc::new(move |window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    if let Some(index) = this.tabs.iter().position(|t| t.id == id)
                        && this.tabs[index].step(forward, window, cx)
                    {
                        this.show(index, window, cx);
                    }
                });
            });
            if page.ask_before_closing(window, cx, proceed) {
                return;
            }
        }
        if self.tabs[self.active].step(forward, window, cx) {
            self.show(self.active, window, cx);
        }
    }

    /// Closes a tab, after a question if there is something in it that would be lost.
    fn close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tabs.get(index).filter(|_| index > 0);
        if let Some((page, id)) = tab.and_then(|tab| Some((tab.page.clone()?, tab.id))) {
            let view = cx.weak_entity();
            let close = Rc::new(move |window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    // Other tabs may have moved while the question was open.
                    if let Some(index) = this.tabs.iter().position(|tab| tab.id == id) {
                        this.close_now(index, window, cx);
                    }
                });
            });
            if page.ask_before_closing(window, cx, close) {
                return;
            }
        }
        self.close_now(index, window, cx);
    }

    fn close_now(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // The first tab stays, but closing the last one closes the window, as everywhere on a Mac.
        if index == 0 && self.tabs.len() == 1 {
            window.remove_window();
        }
        if index == 0 || index >= self.tabs.len() {
            return;
        }
        let closed = self.tabs.remove(index);
        self.recent.retain(|&id| id != closed.id);
        self.cycling = None;
        self.closed.push(Closed { id: closed.id, place: closed.place, index });
        if self.closed.len() > VISITS {
            self.closed.remove(0);
        }
        if self.active >= index {
            self.show(self.active - 1, window, cx);
        } else {
            self.save(cx);
            cx.notify();
        }
    }

    fn reopen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(last) = self.closed.last() {
            self.reopen_id(last.id, window, cx);
        }
    }

    fn reopen_id(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.closed.iter().position(|c| c.id == id) else { return };
        let closed = self.closed.remove(i);
        if closed.place.route == Route::Inbox
            && let Some(existing) = self.tabs.iter().position(|t| t.place.route == Route::Inbox)
        {
            self.show(existing, window, cx);
            return;
        }
        let at = closed.index.clamp(1, self.tabs.len());
        self.insert(at, closed.place);
        self.show(at, window, cx);
    }

    fn cycle(&mut self, by: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.show((self.active + by) % self.tabs.len(), window, cx);
    }

    fn save(&self, cx: &App) {
        // Session pins do not change the permanent first tab. It is recreated from tabs.first.
        let restore = hub(cx).read(cx).settings.tabs.restore;
        let places = if restore == settings::Restore::All {
            self.tabs.iter().skip(1).map(|t| t.place.clone()).collect()
        } else {
            vec![]
        };
        let _ = hub(cx).read(cx).store.set_places("tabs", &Saved { places, active: self.active });
    }
}

fn held(cx: &App) -> usize {
    let entries = hub(cx).read(cx).store.outbox(None).unwrap_or_default();
    entries.iter().filter(|entry| entry.state == store::OutboxState::Held).count()
}

/// Pages that aren't places on github.com. They keep to their own tab.
fn has_own_tab(route: &Route) -> bool {
    matches!(
        route,
        Route::Inbox
            | Route::Settings(_)
            | Route::Clones
            | Route::Local { .. }
            | Route::Drafts
            | Route::Waiting
            | Route::InboxRules
            | Route::InboxRule { .. }
    )
}

/// Which tab a number key stands for.
fn numbered(key: usize, tabs: usize) -> Option<usize> {
    if key == 9 { tabs.checked_sub(1) } else { (1..=tabs).contains(&key).then(|| key - 1) }
}

/// A click stays in the tab, unless one of the two pages has a tab of its own.
/// `pinned` is where the first tab starts, if that's the one.
fn how_to_get(
    how: How,
    pinned: Option<&Route>,
    from: &Route,
    to: &Route,
    first_opens: settings::FirstOpens,
    inbox_opens: settings::InboxOpens,
) -> How {
    if how == How::Here
        && matches!(
            (from, to),
            (Route::InboxRules, Route::InboxRule { .. }) | (Route::InboxRule { .. }, Route::InboxRules)
        )
    {
        return How::Replace;
    }
    let from_keeps = if *from == Route::Inbox { inbox_opens == settings::InboxOpens::Tab } else { has_own_tab(from) };
    let pinned_keeps = first_opens == settings::FirstOpens::Tab && pinned.is_some_and(|first| !first::stays(first, to));
    let keeps = from_keeps || pinned_keeps;
    let apart = has_own_tab(to);
    match how {
        How::Here if keeps || apart => How::Tab,
        How::Replace if keeps => How::Tab,
        how => how,
    }
}

fn route_can_refresh(route: &Route) -> bool {
    !matches!(
        route,
        Route::Settings(_)
            | Route::Help(_)
            | Route::History
            | Route::Clones
            | Route::Waiting
            | Route::InboxRules
            | Route::InboxRule { .. }
            | Route::NewIssue(_)
            | Route::NewPull { .. }
            | Route::NewRepo { .. }
            | Route::NewGist
            | Route::EditGist { .. }
            | Route::Import
            | Route::Publish { .. }
            | Route::NewAdvisory { .. }
            | Route::NewDiscussion { .. }
            | Route::WikiEdit { .. }
            | Route::EditFile { .. }
            | Route::NewFile { .. }
            | Route::UploadFiles { .. }
            | Route::DeleteFile { .. }
            | Route::EditRelease { .. }
            | Route::NewAutomation(_)
            | Route::NewSpace
            | Route::Seek { .. }
            | Route::Ruleset { .. }
            | Route::Environment { .. }
            | Route::Webhook { .. }
            | Route::ProjectFields { .. }
            | Route::ProjectSettings { .. }
            | Route::Explore
            | Route::Topic(_)
            | Route::Trending { .. }
            | Route::MergeQueue { .. }
    )
}

fn route_can_filter(route: &Route) -> bool {
    matches!(
        route,
        Route::Inbox
            | Route::Pulls(_)
            | Route::Issues(_)
            | Route::Milestone { .. }
            | Route::Search { .. }
            | Route::Profile { .. }
            | Route::StarList { .. }
            | Route::Team { .. }
            | Route::Project { .. }
            | Route::Projects { .. }
            | Route::History
            | Route::Settings(_)
            | Route::Discussions { .. }
            | Route::Gists { .. }
            | Route::Releases(_)
            | Route::Milestones { .. }
            | Route::Labels { .. }
            | Route::Advisories { .. }
            | Route::Codespaces
            | Route::RepoPackages { .. }
            | Route::Watching
            | Route::Forks(_)
    )
}

fn route_url(route: &Route, cx: &App) -> String {
    if let Route::Local { path } = route
        && let Some(repo) = hub(cx).read(cx).clone_at(path).and_then(|c| c.github.as_deref())
    {
        return format!("https://github.com/{repo}");
    }
    route.url()
}

/// Frames of one measured scroll.
const SCROLLED: usize = 240;

/// Turns the wheel once each frame, `left` times, and sends how many milliseconds were between the frames.
fn scroll_on(
    left: usize,
    last: std::time::Instant,
    mut frames: Vec<f32>,
    done: async_channel::Sender<Vec<f32>>,
    window: &mut Window,
) {
    window.on_next_frame(move |window, cx| {
        let now = std::time::Instant::now();
        frames.push(now.duration_since(last).as_secs_f32() * 1000.);
        if left == 0 {
            let _ = done.try_send(frames);
            return;
        }
        let size = window.viewport_size();
        let wheel = ScrollEvent {
            position: point(size.width * 0.6, size.height * 0.7),
            delta: ScrollDelta::Pixels(point(px(0.), px(-180.))),
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::Scroll(wheel), cx);
        // Without anything to draw there would be no next frame, such as at the end of a page.
        window.refresh();
        scroll_on(left - 1, now, frames, done, window);
    });
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self
            .tabs
            .get(self.active)
            .and_then(|tab| tab.page.as_ref())
            .filter(|_| self.sign_in.is_none())
            .map_or_else(|| SharedString::from("Oxel"), |page| page.window_title(cx));
        if window.window_title() != title.as_ref() {
            window.set_window_title(&title);
        }
        if !std::mem::replace(&mut self.measured, true) && std::env::var_os("OXEL_TIMING").is_some() {
            let threads = hub(cx).read(cx).store.inbox(None).map_or(0, |t| t.len());
            window.on_next_frame(move |_, _| {
                println!("first frame after {:.0} ms with {threads} threads", crate::since_launch());
            });
            let how = std::env::var("OXEL_TIMING").unwrap_or_default();
            match how.strip_prefix("rounds:").and_then(|n| n.parse().ok()) {
                Some(rounds) => Self::tour(rounds, false, window, cx),
                None if how == "tabs" || how == "scroll" => Self::tour(1, how == "scroll", window, cx),
                None => {}
            }
        }
        report::crash::on_page(&self.tabs[self.active].place.route.kind());
        let page = self.tabs[self.active].page.as_ref().filter(|_| self.sign_in.is_none() && window.is_visible());
        views::pace::set_front(page.map(|page| page.view().entity_id()), cx);
        let p = cx.palette();
        let look = cx.look().clone();
        // The report is available even before the first sign-in.
        let reading_report = self.sign_in.is_some()
            && !self.adding
            && matches!(self.tabs[self.active].place.route, Route::Settings(AppSettings::Diagnostics));
        let content = match self.sign_in.as_ref().filter(|_| !reading_report) {
            Some(view) => div()
                .relative()
                .size_full()
                .child(view.clone())
                .when(!hub(cx).read(cx).accounts.is_empty(), |d| {
                    d.child(div().absolute().top(px(16.)).right(px(16.)).child(
                        ui::Button::new("cancel").label("Cancel").on_click(cx.listener(|this, _, window, cx| {
                            this.sign_in = None;
                            this.show(this.active, window, cx);
                        })),
                    ))
                })
                .into_any_element(),
            None => {
                let page = self.tabs[self.active].page.as_ref().map(|page| page.view());
                div().size_full().children(page).into_any_element()
            }
        };
        let signing_in = self.sign_in.is_some();
        let active_tab_id = self.tabs[self.active].id;
        let active_page = self.tabs[self.active].page.as_ref();
        let nav = (!signing_in).then(|| page_nav(&self.tabs[self.active].place, cx)).flatten();
        let header_scrolls = hub(cx).read(cx).settings.view.header == settings::Header::Scrolls;
        let scroll_top = active_page.and_then(|p| p.scroll_top(cx));
        let max_hide = 48. + if nav.is_some() { 44. } else { 0. };
        if self.header_tab != active_tab_id || !header_scrolls || scroll_top.is_none_or(|t| t <= px(1.)) {
            self.header_hide = 0.;
            self.header_tab = active_tab_id;
        }
        let hide = if header_scrolls { self.header_hide.clamp(0., max_hide) } else { 0. };
        // Everything above the page is one surface, down to the only line there is.
        let top =
            div().flex_none().w_full().flex().flex_col().child(self.title_bar(window, cx)).when(!signing_in, |d| {
                d.bg(color(p.bg_inset))
                    .border_b_1()
                    .border_color(color(p.border_default))
                    .child(div().w_full().h(px((max_hide - hide).max(0.))).overflow_hidden().child(
                        div().w_full().flex().flex_col().mt(px(-hide)).child(self.header(window, cx)).children(nav),
                    ))
                    .children(views::focus_bar(&self.tabs[self.active].place, cx))
            });
        let top = top.when(self.crash_notice, |d| d.child(self.crash_bar(cx))).when(reading_report, |d| {
            d.child(
                ui::Button::new("back-to-sign-in")
                    .label("Back to sign in")
                    .on_click(cx.listener(|this, _, window, cx| this.close(this.active, window, cx))),
            )
        });
        let active_tab = &self.tabs[self.active];
        let active_id = active_tab.id;
        let active_route =
            active_tab.page.as_ref().and_then(|page| page.route(cx)).unwrap_or_else(|| active_tab.place.route.clone());
        let can_back = !signing_in && !active_tab.back.is_empty();
        let can_forward = !signing_in && !active_tab.forward.is_empty();
        let can_reopen = !signing_in && !self.closed.is_empty();
        let can_duplicate = !signing_in && active_route != Route::Inbox;
        let can_close_tab = self.active > 0 || self.tabs.len() == 1;
        let can_close_others = !signing_in && (self.tabs.len() > 2 || (self.tabs.len() == 2 && self.active == 0));
        let can_close_right = !signing_in && self.active + 1 < self.tabs.len();
        let has_multiple_tabs = !signing_in && self.tabs.len() > 1;
        let in_repo = !signing_in && self.repository(cx).is_some();
        let can_refresh = !signing_in && route_can_refresh(&active_route);
        let can_filter = !signing_in && route_can_filter(&active_route);
        div()
            .size_full()
            .flex()
            .flex_col()
            .key_context("Oxel")
            .track_focus(&self.focus)
            .bg(color(p.bg_default))
            .text_color(color(p.fg_default))
            .font_family(look.ui_font)
            .text_size(look.text_size)
            .line_height(relative(1.5))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, _| {
                if !event.modifiers.control {
                    this.finish_recent();
                }
            }))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, window, cx| {
                    if !this.overlays_open(window, cx) && !this.tabs[this.active].back.is_empty() {
                        cx.stop_propagation();
                        this.step(false, window, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| {
                    if !this.overlays_open(window, cx) && !this.tabs[this.active].forward.is_empty() {
                        cx.stop_propagation();
                        this.step(true, window, cx);
                    }
                }),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                let horizontal_child = ui::take_horizontal_scroll(window, cx);
                let (tabs_swipe, header_mode) = {
                    let s = &hub(cx).read(cx).settings;
                    (s.tabs.swipe, s.view.header)
                };
                let enabled = tabs_swipe && swipe::system_swipe_enabled() && !this.overlays_open(window, cx);
                let (can_back, can_forward) =
                    (!this.tabs[this.active].back.is_empty(), !this.tabs[this.active].forward.is_empty());
                let prev = this.swipe.indicator();
                let committed = this.swipe.handle(
                    event,
                    std::time::Instant::now(),
                    enabled,
                    can_back,
                    can_forward,
                    horizontal_child,
                );
                let mut changed = this.swipe.indicator() != prev;
                if let Some(dir) = committed {
                    this.step(matches!(dir, swipe::SwipeStep::Forward), window, cx);
                    return;
                }
                if header_mode == settings::Header::Scrolls
                    && this.sign_in.is_none()
                    && !this.overlays_open(window, cx)
                    && let Some(top) = this.tabs[this.active].page.as_ref().and_then(|p| p.scroll_top(cx))
                {
                    let has_nav = page_nav(&this.tabs[this.active].place, cx).is_some();
                    let max_hide = 48. + if has_nav { 44. } else { 0. };
                    let dy = f32::from(event.delta.pixel_delta(window.line_height()).y);
                    let next = if top <= px(1.) {
                        0.
                    } else if dy < 0. {
                        (this.header_hide - dy).min(max_hide).min(f32::from(top))
                    } else if dy > 0. {
                        (this.header_hide - dy).max(0.)
                    } else {
                        this.header_hide
                    };
                    if (next - this.header_hide).abs() > 0.5 {
                        this.header_hide = next;
                        this.header_tab = this.tabs[this.active].id;
                        changed = true;
                    }
                }
                if changed {
                    cx.notify();
                }
            }))
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &ZoomWindow, window, _| window.zoom_window())
            .on_action(|_: &ToggleFullScreen, window, _| window.toggle_fullscreen())
            .when(can_close_tab, |d| {
                d.on_action(cx.listener(|this, _: &CloseTab, window, cx| this.close(this.active, window, cx)))
            })
            .when(can_close_others, |d| {
                d.on_action(cx.listener(move |this, _: &CloseOtherTabs, window, cx| {
                    this.close_others(active_id, window, cx);
                }))
            })
            .when(can_close_right, |d| {
                d.on_action(cx.listener(move |this, _: &CloseTabsToRight, window, cx| {
                    this.close_right(active_id, window, cx);
                }))
            })
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .on_action(cx.listener(|this, tab: &ShowTab, window, cx| {
                if let Some(index) = numbered(tab.0, this.tabs.len()) {
                    this.show(index, window, cx);
                }
            }))
            .when(has_multiple_tabs, |d| {
                d.on_action(cx.listener(|this, _: &NextTab, window, cx| this.cycle(1, window, cx)))
                    .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                        this.cycle(this.tabs.len() - 1, window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &NextRecentTab, window, cx| this.cycle_recent(true, window, cx)))
                    .on_action(
                        cx.listener(|this, _: &PreviousRecentTab, window, cx| this.cycle_recent(false, window, cx)),
                    )
            })
            .when(can_back, |d| d.on_action(cx.listener(|this, _: &Back, window, cx| this.step(false, window, cx))))
            .when(can_forward, |d| {
                d.on_action(cx.listener(|this, _: &Forward, window, cx| this.step(true, window, cx)))
            })
            .when(can_refresh, |d| {
                d.on_action(|_: &ReloadPage, window, cx| {
                    if let Some(action) = views::keys::page_refresh_action(window, cx) {
                        window.dispatch_action(action, cx);
                    }
                })
            })
            .when(can_filter, |d| {
                d.on_action(|_: &FindOpen, window, cx| {
                    if let Some(action) = views::keys::page_find_action(window, cx) {
                        window.dispatch_action(action, cx);
                    }
                })
            })
            .on_action(cx.listener(|this, _: &NewTab, window, cx| this.new_tab(window, cx)))
            .when(can_duplicate, |d| {
                d.on_action(cx.listener(move |this, _: &DuplicateTab, window, cx| {
                    this.duplicate(active_id, window, cx);
                }))
            })
            .when(!signing_in, |d| {
                d.on_action(cx.listener(|this, _: &ToggleMenu, window, cx| this.toggle_menu(window, cx)))
            })
            .on_action(cx.listener(|this, _: &KeyboardShortcuts, window, cx| {
                crate::keys::show(this.repository(cx).is_some(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowKeyboardShortcuts, window, cx| {
                crate::keys::show(this.repository(cx).is_some(), window, cx);
            }))
            .when(in_repo, |d| {
                d.on_action(cx.listener(|this, _: &GoToCode, window, cx| this.repository_page(Route::Repo, window, cx)))
                    .on_action(cx.listener(|this, _: &GoToIssues, window, cx| {
                        this.repository_page(|repo| Route::list_of(&repo, false), window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &GoToPulls, window, cx| {
                        this.repository_page(|repo| Route::list_of(&repo, true), window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &GoToActions, window, cx| {
                        this.repository_page(
                            |repo| Route::Actions { repo, workflow: String::new(), query: String::new() },
                            window,
                            cx,
                        )
                    }))
                    .on_action(cx.listener(|this, _: &GoToProjects, window, cx| {
                        this.repository_page(
                            |repo| Route::Projects { repo, closed: false, words: String::new() },
                            window,
                            cx,
                        )
                    }))
                    .on_action(cx.listener(|this, _: &GoToWiki, window, cx| {
                        this.repository_page(|repo| Route::Wiki { repo, page: String::new(), rev: None }, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &GoToDiscussions, window, cx| {
                        this.repository_page(Route::discussions, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &GoToReleases, window, cx| {
                        this.repository_page(Route::Releases, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &GoToSecurity, window, cx| {
                        this.repository_page(|repo| Route::security(&repo, Default::default()), window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &GoToInsights, window, cx| {
                        this.repository_page(|repo| Route::insights(&repo, Default::default()), window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &GoToRepoSettings, window, cx| {
                        this.repository_page(|repo| Route::RepoSettings { repo, page: Default::default() }, window, cx)
                    }))
            })
            .on_action(cx.listener(|this, _: &GoHome, window, cx| this.go(Route::Home, false, window, cx)))
            .on_action(cx.listener(|this, _: &PublishFolder, _, cx| this.publish_folder(cx)))
            .on_action(cx.listener(|this, _: &views::FocusDone, _, cx| this.focus_step(FocusStep::Done, cx)))
            .on_action(cx.listener(|this, _: &views::FocusSnooze, _, cx| this.focus_step(FocusStep::Snooze, cx)))
            .on_action(cx.listener(|this, _: &views::FocusNext, _, cx| this.focus_step(FocusStep::Next, cx)))
            .on_action(cx.listener(|this, _: &NextReview, _, cx| this.next_review(cx)))
            .on_action(cx.listener(|this, _: &GoToInbox, window, cx| this.go(Route::Inbox, false, window, cx)))
            .when(can_reopen, |d| d.on_action(cx.listener(|this, _: &ReopenTab, window, cx| this.reopen(window, cx))))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)))
            .on_action(cx.listener(|this, _: &OpenHistory, window, cx| this.open_history(window, cx)))
            .on_action(cx.listener(|this, _: &AddAccount, window, cx| {
                this.start_sign_in(Permissions::default(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &SetStatus, window, cx| this.open_status(window, cx)))
            .on_action(cx.listener(|this, ask: &SignInAgain, window, cx| this.sign_in_again(ask, window, cx)))
            .on_action(cx.listener(|this, _: &TogglePalette, window, cx| this.toggle_palette(window, cx)))
            .on_action(cx.listener(|this, _: &GistFromClipboard, _, cx| this.gist_from_clipboard(cx)))
            .on_action(cx.listener(|this, _: &AskInTerminal, window, cx| this.ask_in_terminal(window, cx)))
            .when(!signing_in, |d| {
                d.on_action(cx.listener(|this, _: &CopyLink, window, cx| {
                    let url = route_url(&this.tabs[this.active].place.route, cx);
                    ui::copy_text(url, window, cx);
                }))
                .on_action(cx.listener(|this, _: &OpenInBrowser, _, cx| {
                    views::leave(&route_url(&this.tabs[this.active].place.route, cx), views::Gap::SamePage, cx);
                }))
            })
            .child(
                image_cache(self.images.clone())
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(top)
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(content)
                            .when(self.pending_nav.is_some(), |d| {
                                d.child(div().absolute().top_0().left_0().right_0().h(px(2.)).bg(color(p.fg_link)))
                            }),
                    )
                    .children(self.menu.clone().map(|menu| deferred(menu).with_priority(1))),
            )
            .when_some(self.link_preview.clone(), |d, url| {
                d.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .max_w_full()
                        .truncate()
                        .px(px(8.))
                        .py(px(3.))
                        .bg(color(p.bg_default))
                        .text_color(color(p.fg_muted))
                        .border_1()
                        .border_color(color(p.border_default))
                        .text_size(px(12.))
                        .child(url),
                )
            })
            .child(views::cards(cx))
            .children(self.link_menu.as_ref().map(|(menu, pos, _)| {
                let menu = menu.clone();
                let pos = *pos;
                deferred(
                    anchored().position(pos).snap_to_window_with_margin(px(8.)).child(
                        div()
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.link_menu = None;
                                cx.notify();
                            }))
                            .child(menu),
                    ),
                )
                .with_priority(1)
            }))
            .when_some(self.swipe.indicator(), |d, indicator| {
                let back = indicator.direction == swipe::SwipeStep::Back;
                let slide = px((1. - indicator.progress) * 18. * if back { -1. } else { 1. });
                let pill = div()
                    .absolute()
                    .top(window.viewport_size().height * 0.5 - px(20.))
                    .map(|d| if back { d.left(px(16.) + slide) } else { d.right(px(16.) - slide) })
                    .size(px(40.))
                    .rounded_full()
                    .bg(color(if indicator.progress >= 1. { p.bg_accent_emphasis } else { p.bg_muted }))
                    .border_1()
                    .border_color(color(p.border_default))
                    .opacity(0.45 + 0.55 * indicator.progress)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui::octicon(
                        if back { ui::Octicon::ArrowLeft } else { ui::Octicon::ArrowRight },
                        if indicator.progress >= 1. { p.fg_on_emphasis } else { p.fg_default },
                    ));
                d.child(pill)
            })
            .children(self.palette.clone().map(|palette| {
                deferred(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(color(p.overlay_backdrop_bg))
                        .flex()
                        .justify_center()
                        .child(div().mt(px(96.)).child(palette)),
                )
                .with_priority(1)
            }))
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use std::sync::Arc;

    use super::*;

    #[test]
    fn number_keys_show_tabs_and_nine_the_last() {
        assert_eq!((numbered(1, 3), numbered(3, 3), numbered(4, 3)), (Some(0), Some(2), None));
        assert_eq!((numbered(9, 3), numbered(9, 12), numbered(8, 12)), (Some(2), Some(11), Some(7)));
    }

    #[test]
    fn a_click_stays_in_the_tab_like_in_a_browser() {
        use settings::{FirstOpens, InboxOpens};
        let repo = Route::Repo("acme/rocket".into());
        let pull = Route::pull("acme/rocket", 1);
        assert_eq!(how_to_get(How::Here, None, &repo, &pull, FirstOpens::Here, InboxOpens::Tab), How::Here);
        assert_eq!(how_to_get(How::Background, None, &repo, &pull, FirstOpens::Here, InboxOpens::Tab), How::Background);
        // The inbox stays open behind what is opened from it by default.
        assert_eq!(how_to_get(How::Here, None, &Route::Inbox, &pull, FirstOpens::Here, InboxOpens::Tab), How::Tab);
        assert_eq!(
            how_to_get(
                How::Here,
                None,
                &pull,
                &Route::Settings(AppSettings::General),
                FirstOpens::Here,
                InboxOpens::Tab
            ),
            How::Tab
        );
        assert_eq!(
            how_to_get(
                How::Here,
                None,
                &Route::Home,
                &Route::Settings(AppSettings::General),
                FirstOpens::Here,
                InboxOpens::Tab
            ),
            How::Tab
        );
    }

    #[test]
    fn the_first_tab_keeps_its_page() {
        use settings::{FirstOpens, InboxOpens};
        let (rocket, moon) = (Route::Repo("acme/rocket".into()), Route::Repo("acme/moon".into()));
        let pull = Route::pull("acme/rocket", 1);
        let settings = Route::Settings(AppSettings::General);
        let cases = [
            // (first_opens, inbox_opens, how, pinned, from, to, expected)
            (FirstOpens::Tab, InboxOpens::Tab, How::Here, Some(&Route::Home), &Route::Home, &rocket, How::Tab),
            (FirstOpens::Tab, InboxOpens::Tab, How::Here, Some(&Route::Home), &Route::Home, &settings, How::Tab),
            (FirstOpens::Tab, InboxOpens::Tab, How::Here, Some(&rocket), &rocket, &pull, How::Here),
            (FirstOpens::Tab, InboxOpens::Tab, How::Replace, Some(&rocket), &pull, &rocket, How::Replace),
            (FirstOpens::Tab, InboxOpens::Tab, How::Here, Some(&rocket), &pull, &moon, How::Tab),
            (FirstOpens::Tab, InboxOpens::Tab, How::Background, Some(&rocket), &rocket, &moon, How::Background),
            (FirstOpens::Here, InboxOpens::Tab, How::Here, Some(&Route::Home), &Route::Home, &rocket, How::Here),
            (FirstOpens::Here, InboxOpens::Tab, How::Here, Some(&Route::Home), &Route::Home, &settings, How::Tab),
            (FirstOpens::Here, InboxOpens::Tab, How::Here, Some(&rocket), &pull, &moon, How::Here),
            (FirstOpens::Here, InboxOpens::Tab, How::Replace, Some(&Route::Home), &Route::Home, &moon, How::Replace),
            (FirstOpens::Here, InboxOpens::Tab, How::Here, Some(&Route::Inbox), &Route::Inbox, &pull, How::Tab),
            (FirstOpens::Here, InboxOpens::Here, How::Here, Some(&Route::Inbox), &Route::Inbox, &pull, How::Here),
            (FirstOpens::Here, InboxOpens::Here, How::Here, Some(&Route::Inbox), &Route::Inbox, &settings, How::Tab),
            (FirstOpens::Tab, InboxOpens::Here, How::Here, Some(&Route::Inbox), &Route::Inbox, &pull, How::Tab),
            (FirstOpens::Tab, InboxOpens::Here, How::Here, None, &Route::Inbox, &pull, How::Here),
        ];
        for (first_opens, inbox_opens, how, pinned, from, to, expected) in cases {
            assert_eq!(
                how_to_get(how, pinned, from, to, first_opens, inbox_opens),
                expected,
                "{first_opens:?} {inbox_opens:?} {how:?} {pinned:?} {from:?} -> {to:?}"
            );
        }
    }

    #[test]
    fn an_unknown_page_costs_only_its_own_tab() {
        let saved = r#"{"places": [
            {"account": 1, "route": {"Repo": "acme/rocket"}},
            {"account": 1, "route": {"Hologram": "acme/rocket"}},
            {"account": 1, "route": "Clones"},
            {"account": 0, "route": "Settings"}
        ], "active": 2}"#;
        let saved: Saved = serde_json::from_str(saved).unwrap();
        let routes: Vec<_> = saved.places.into_iter().map(|p| p.route).collect();
        let settings = Route::Settings(AppSettings::General);
        assert_eq!(routes, [Route::Repo("acme/rocket".into()), Route::Clones, settings]);
    }

    /// A window with these tabs after the first one, which is `acme/rocket` by the settings.
    fn with_tabs(cx: &mut TestAppContext, dir: &std::path::Path, tabs: &[Route]) -> WindowHandle<Workspace> {
        // The engine wakes the window from its own threads, as in `testing::start` of `views`.
        cx.executor().allow_parking();
        let store = Arc::new(store::Store::open(&dir.join("oxel.db")).unwrap());
        let user = serde_json::json!({ "id": 1, "login": "mona", "avatar_url": "" });
        store.save_account(&serde_json::from_value(user).unwrap()).unwrap();
        let places = tabs.iter().map(|route| Place { account: 1, route: route.clone() }).collect();
        store.set_setting("tabs", &Saved { places, active: 1 }).unwrap();
        std::fs::write(dir.join("settings.toml"), "[tabs]\nfirst = \"acme/rocket\"\n").unwrap();
        let mut config = sync::Config::new(dir.into());
        (config.web, config.api) = ("http://127.0.0.1:1".into(), "http://127.0.0.1:1".into());
        config.gh = Some("/nowhere/gh".into());
        let vault = Arc::new(github::vault::MemoryVault::default());
        let engine = Arc::new(sync::Engine::start(store.clone(), vault, config));
        cx.update(|cx| {
            gpui_kit::init(cx);
            ui::theme::apply(ui::Look::default(), WindowAppearance::Light, cx);
            views::Hub::install(store, engine, settings::SettingsFile::open(dir.join("settings.toml")), cx);
        });
        cx.add_window(Workspace::new)
    }

    #[gpui_kit::test]
    fn only_a_newer_crash_is_shown(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("crashes");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("2000-42-1.txt"), "second").unwrap();
        let window = with_tabs(cx, dir.path(), &[Route::Home]);
        cx.run_until_parked();
        window
            .update(cx, |this, window, cx| {
                assert!(this.crash_notice);
                this.crash_notice = false;
                this.note_crash("2000-42-1.txt".into(), cx);
                this.note_crash("1000-42-0.txt".into(), cx);
                assert!(!this.crash_notice);
                this.note_crash("3000-42-2.txt".into(), cx);
                assert!(this.crash_notice);
                this.see_report(window, cx);
                assert_eq!(this.tabs[this.active].place.route, Route::Settings(AppSettings::Diagnostics));
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn the_palette_belongs_to_the_page_below(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = with_tabs(cx, dir.path(), &[Route::Home, Route::Repo("o/r".into())]);
        let ran = Rc::new(std::cell::Cell::new(0));
        let count = ran.clone();
        let action =
            views::PageAction::new("count", "Count", ui::Octicon::Plus, move |_, _| count.set(count.get() + 1));
        window
            .update(cx, |this, window, cx| {
                this.toggle_palette(window, cx);
                let palette = this.palette.clone().unwrap();
                palette.update(cx, |_, cx| cx.emit(PaletteEvent::Page(action.clone())));
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(ran.get(), 1);
        window
            .update(cx, |this, window, cx| {
                this.toggle_palette(window, cx);
                let palette = this.palette.clone().unwrap();
                let other = (this.active + 1) % this.tabs.len();
                this.show(other, window, cx);
                assert!(this.palette.is_none());
                palette.update(cx, |_, cx| cx.emit(PaletteEvent::Page(action.clone())));
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(ran.get(), 1);
    }

    #[gpui_kit::test]
    fn go_to_issues(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let repo = Route::Repo("o/r".into());
        let window = with_tabs(cx, dir.path(), &[Route::Home, repo.clone()]);
        cx.update(|cx| {
            crate::keys::apply(&settings::Settings::default(), &std::collections::BTreeMap::new(), cx);
        });
        cx.run_until_parked();
        let current = |cx: &mut TestAppContext| {
            window.update(cx, |this, _, _| (this.active, this.tabs[this.active].place.route.clone())).unwrap()
        };
        cx.simulate_keystrokes(window.into(), "g i");
        assert_eq!(current(cx).1, Route::Home);
        window
            .update(cx, |this, window, cx| {
                let index = this.tabs.iter().position(|tab| tab.place.route == repo).unwrap();
                this.show(index, window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        let initial = current(cx);
        assert_eq!(initial.1, repo);
        cx.simulate_keystrokes(window.into(), "g");
        cx.executor().advance_clock(Duration::from_millis(1100));
        cx.run_until_parked();
        cx.simulate_keystrokes(window.into(), "i");
        assert_eq!(current(cx), initial);
        cx.simulate_keystrokes(window.into(), "g i");
        assert_eq!(current(cx), (initial.0, Route::list_of("o/r", false)));
    }

    fn move_to(window: WindowHandle<Workspace>, to: Option<&str>, cx: &mut TestAppContext) -> (Vec<Route>, String) {
        let moved = RepoMoved { from: "Acme/Rocket".into(), to: to.map(Into::into) };
        window.update(cx, |this, window, cx| this.repo_moved(&moved, window, cx)).unwrap();
        cx.run_until_parked();
        let routes = window.update(cx, |this, _, _| this.tabs.iter().map(|tab| tab.place.route.clone()).collect());
        let first = cx.read(|cx| format!("{:?}", hub(cx).read(cx).settings.tabs.first));
        (routes.unwrap(), first)
    }

    #[gpui_kit::test]
    fn tabs_follow_a_repository_that_moves(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let other = Route::pull("acme/rocket-2", 1);
        let window = with_tabs(cx, dir.path(), &[Route::pull("acme/rocket", 7), other.clone()]);
        window
            .update(cx, |this, _, _| {
                this.closed.push(Closed {
                    id: 99,
                    place: Place { account: 1, route: Route::pull("acme/rocket", 9) },
                    index: 1,
                })
            })
            .unwrap();
        let (routes, first) = move_to(window, Some("moon/ship"), cx);
        assert_eq!(routes, [routes[0].clone(), Route::pull("moon/ship", 7), other]);
        assert!(first.contains("moon/ship"), "{first}");
        let closed = window.update(cx, |this, _, _| this.closed[0].place.route.clone()).unwrap();
        assert_eq!(closed, Route::pull("moon/ship", 9));
    }

    #[gpui_kit::test]
    fn the_tab_of_focus_closes_at_its_end(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = with_tabs(cx, dir.path(), &[Route::Inbox, Route::pull("acme/rocket", 7)]);
        let mut back = |how| {
            let inbox = Place { account: 1, route: Route::Inbox };
            window.update(cx, |this, window, cx| this.show(2, window, cx)).unwrap();
            window.update(cx, |this, window, cx| this.open(inbox, how, window, cx)).unwrap();
            cx.run_until_parked();
            window.update(cx, |this, _, _| (this.active, this.tabs.len())).unwrap()
        };
        assert_eq!(back(How::Here), (1, 3));
        assert_eq!(back(How::Replace), (1, 2));
    }

    #[gpui_kit::test]
    fn the_settings_go_from_section_to_section_in_their_tab(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let settings = Route::Settings;
        let window = with_tabs(cx, dir.path(), &[settings(AppSettings::Git), Route::pull("acme/rocket", 7)]);
        let mut then = |change: &dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)| {
            window.update(cx, |this, window, cx| change(this, window, cx)).unwrap();
            cx.run_until_parked();
            let seen = |this: &mut Workspace, _: &mut Window, _: &mut Context<Workspace>| {
                (this.active, this.tabs[1..].iter().map(|tab| tab.place.route.clone()).collect::<Vec<_>>())
            };
            window.update(cx, seen).unwrap()
        };
        let pull = Route::pull("acme/rocket", 7);
        let open = |section| {
            move |this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
                this.open(Place { account: 1, route: settings(section) }, How::Here, window, cx)
            }
        };
        let at = |section| (1, vec![settings(section), pull.clone()]);

        assert_eq!(then(&open(AppSettings::Alerts)), at(AppSettings::Alerts));
        assert_eq!(then(&open(AppSettings::Inbox)), at(AppSettings::Inbox));
        assert_eq!(then(&|this, window, cx| this.step(false, window, cx)), at(AppSettings::Alerts));
        assert_eq!(then(&|this, window, cx| this.step(false, window, cx)), at(AppSettings::Git));
        assert_eq!(then(&|this, window, cx| this.step(true, window, cx)), at(AppSettings::Alerts));
        // From another tab, to one section or to where they were left.
        assert_eq!(then(&|this, window, cx| this.show(2, window, cx)).0, 2);
        assert_eq!(then(&open(AppSettings::General)), at(AppSettings::General));
        assert_eq!(then(&|this, window, cx| this.show(2, window, cx)).0, 2);
        assert_eq!(then(&|this, window, cx| this.open_settings(window, cx)), at(AppSettings::General));
    }

    #[gpui_kit::test]
    fn tabs_follow_an_issue_that_moves(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let issue = |repo: &str, number| Route::Issue { repo: repo.into(), number };
        let window = with_tabs(cx, dir.path(), &[issue("acme/rocket", 7), issue("acme/rocket", 8)]);
        let moved = IssueMoved { from: ("Acme/Rocket".into(), 7), to: ("acme/api".into(), 3) };
        window.update(cx, |this, window, cx| this.issue_moved(&moved, window, cx)).unwrap();
        cx.run_until_parked();
        let routes: Vec<Route> =
            window.update(cx, |this, _, _| this.tabs.iter().map(|tab| tab.place.route.clone()).collect()).unwrap();
        assert_eq!(routes[1..], [issue("acme/api", 3), issue("acme/rocket", 8)]);
    }

    #[gpui_kit::test]
    fn tabs_of_a_deleted_repository_go(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let other = Route::pull("acme/rocket-2", 1);
        let window = with_tabs(cx, dir.path(), &[other.clone(), Route::pull("acme/rocket", 7)]);
        window
            .update(cx, |this, _, _| {
                this.closed.push(Closed {
                    id: 99,
                    place: Place { account: 1, route: Route::pull("acme/rocket", 9) },
                    index: 1,
                })
            })
            .unwrap();
        let (routes, first) = move_to(window, None, cx);
        // Nothing is left that leads to it, also not after a restart.
        assert_eq!(routes[1..], [other]);
        assert_eq!(first, "Home");
        assert!(window.update(cx, |this, _, _| this.closed.is_empty()).unwrap());
    }

    #[gpui_kit::test]
    fn ctrl_tab_cycles_by_recent_use_and_commits_on_release(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            Route::Issue { repo: "acme/rocket".into(), number: 1 },
            Route::Issue { repo: "acme/rocket".into(), number: 2 },
            Route::Issue { repo: "acme/rocket".into(), number: 3 },
        );
        // Tabs: 0 = first (acme/rocket), 1 = a, 2 = b, 3 = c.
        let window = with_tabs(cx, dir.path(), &[a.clone(), b.clone(), c.clone()]);
        let active = |cx: &mut TestAppContext| window.update(cx, |this, _, _| this.active).unwrap();

        // Visit 1, then 2, then 3 -> MRU order is [3, 2, 1, 0].
        window
            .update(cx, |this, window, cx| {
                this.show(1, window, cx);
                this.show(2, window, cx);
                this.show(3, window, cx);
            })
            .unwrap();
        assert_eq!(active(cx), 3);

        // Ctrl-Tab, release, Ctrl-Tab, release toggles back and forth between 3 and 2.
        window.update(cx, |this, window, cx| this.cycle_recent(true, window, cx)).unwrap();
        assert_eq!(active(cx), 2);
        window.update(cx, |this, _, _| this.finish_recent()).unwrap();
        window.update(cx, |this, window, cx| this.cycle_recent(true, window, cx)).unwrap();
        assert_eq!(active(cx), 3);
        window.update(cx, |this, _, _| this.finish_recent()).unwrap();

        // While Ctrl stays down, further Tab goes further back (3 -> 2 -> 1), Shift-Tab goes the other way (1 -> 2).
        window.update(cx, |this, window, cx| this.cycle_recent(true, window, cx)).unwrap();
        assert_eq!(active(cx), 2);
        window.update(cx, |this, window, cx| this.cycle_recent(true, window, cx)).unwrap();
        assert_eq!(active(cx), 1);
        window.update(cx, |this, window, cx| this.cycle_recent(false, window, cx)).unwrap();
        assert_eq!(active(cx), 2);
        // Releasing Ctrl commits tab 2 to the front: [2, 3, 1, 0].
        window.update(cx, |this, _, _| this.finish_recent()).unwrap();
        window.update(cx, |this, window, cx| this.cycle_recent(true, window, cx)).unwrap();
        assert_eq!(active(cx), 3);
        window.update(cx, |this, _, _| this.finish_recent()).unwrap();

        // A new background tab goes to the end of MRU order, and closing a tab removes it from order.
        let bg = Place { account: 1, route: Route::Issue { repo: "acme/rocket".into(), number: 4 } };
        window.update(cx, |this, window, cx| this.open(bg, How::Background, window, cx)).unwrap();
        let (bg_id, last_recent) =
            window.update(cx, |this, _, _| (this.tabs.last().unwrap().id, *this.recent.last().unwrap())).unwrap();
        assert_eq!(bg_id, last_recent);

        let closed_id = window.update(cx, |this, _, _| this.tabs[2].id).unwrap();
        window.update(cx, |this, window, cx| this.close_now(2, window, cx)).unwrap();
        let still_in_order = window.update(cx, |this, _, _| this.recent.contains(&closed_id)).unwrap();
        assert!(!still_in_order);

        // NextTab / PreviousTab still move by position.
        let before = active(cx);
        let len = window.update(cx, |this, _, _| this.tabs.len()).unwrap();
        window.update(cx, |this, window, cx| this.cycle(1, window, cx)).unwrap();
        assert_eq!(active(cx), (before + 1) % len);
    }

    #[gpui_kit::test]
    fn closed_tabs_go_with_their_account(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = with_tabs(cx, dir.path(), &[Route::pull("acme/rocket", 7), Route::pull("acme/rocket", 8)]);
        window.update(cx, |this, window, cx| this.close_now(2, window, cx)).unwrap();
        assert_eq!(window.update(cx, |this, _, _| this.closed.len()).unwrap(), 1);
        cx.update(|cx| hub(cx).clone().update(cx, |hub, _| hub.accounts.retain(|a| a.id != 1)));
        window.update(cx, |this, window, cx| this.accounts_changed(window, cx)).unwrap();
        assert!(window.update(cx, |this, _, _| this.closed.is_empty() && this.tabs.len() == 1).unwrap());
    }

    #[gpui_kit::test]
    fn ctrl_tab_reaches_a_first_tab_from_the_settings(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = with_tabs(cx, dir.path(), &[Route::pull("acme/rocket", 7)]);
        window.update(cx, |this, window, cx| this.show(1, window, cx)).unwrap();
        cx.update(|cx| hub(cx).clone().update(cx, |hub, cx| hub.set(&["tabs", "first"], "home", cx)));
        cx.run_until_parked();
        let (first, active) = window.update(cx, |this, _, _| (this.tabs[0].place.route.clone(), this.active)).unwrap();
        assert_eq!((first, active), (Route::Home, 1));
        window.update(cx, |this, _, _| assert!(!this.recent.contains(&this.tabs[0].id))).unwrap();
        window.update(cx, |this, window, cx| this.cycle_recent(true, window, cx)).unwrap();
        assert_eq!(window.update(cx, |this, _, _| this.active).unwrap(), 0);
    }

    #[gpui_kit::test]
    fn close_left_keeps_the_first_tab_and_the_target_even_after_a_stale_click(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let routes: Vec<_> = (1..=4).map(|number| Route::Issue { repo: "acme/rocket".into(), number }).collect();
        let window = with_tabs(cx, dir.path(), &routes);
        window
            .update(cx, |this, window, cx| {
                let first = this.tabs[0].id;
                let removed = this.tabs[1].id;
                let target = this.tabs[3].id;
                this.close_left(target, window, cx);
                this.close_left(removed, window, cx);
                assert_eq!(this.tabs.len(), 3);
                assert_eq!(this.tabs[0].id, first);
                assert_eq!(this.tabs[1].id, target);
                assert_eq!(this.tabs[2].place.route, routes[3]);
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn close_others_ignores_a_menu_from_a_closed_tab(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = with_tabs(cx, dir.path(), &[Route::pull("acme/rocket", 1), Route::pull("acme/rocket", 2)]);
        window
            .update(cx, |this, window, cx| {
                let id = this.tabs[2].id;
                this.close_now(2, window, cx);
                this.close_others(id, window, cx);
                assert_eq!(this.tabs.len(), 2);
            })
            .unwrap();
    }
    #[gpui_kit::test]
    fn closing_to_the_right_skips_pins(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = with_tabs(cx, dir.path(), &[Route::pull("acme/rocket", 1), Route::pull("acme/rocket", 2)]);
        window
            .update(cx, |this, window, cx| {
                this.tabs[2].pinned = true;
                this.close_right(this.tabs[0].id, window, cx);
                assert_eq!(this.tabs.len(), 2);
                assert!(this.tabs[1].pinned);
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn palette_tracks_a_tab_by_id_after_another_tab_closes(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = with_tabs(cx, dir.path(), &[Route::pull("acme/rocket", 1), Route::pull("acme/rocket", 2)]);
        window
            .update(cx, |this, window, cx| {
                let id = this.tabs[2].id;
                this.show(0, window, cx);
                this.close_now(1, window, cx);
                this.toggle_palette(window, cx);
                this.palette.clone().unwrap().update(cx, |_, cx| cx.emit(PaletteEvent::Tab(id)));
            })
            .unwrap();
        assert_eq!(window.update(cx, |this, _, _| this.active).unwrap(), 1);
    }

    #[gpui_kit::test]
    fn recently_closed_restores_only_the_selected_tab_once(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let a = Route::pull("acme/rocket", 1);
        let b = Route::pull("acme/rocket", 2);
        let window = with_tabs(cx, dir.path(), &[a.clone(), b.clone()]);
        window
            .update(cx, |this, window, cx| {
                let id = this.tabs[2].id;
                this.close_now(2, window, cx);
                this.close_now(1, window, cx);
                this.reopen_id(id, window, cx);
                this.reopen_id(id, window, cx);
                assert_eq!(this.tabs.len(), 2);
                assert_eq!(this.tabs[this.active].place.route, b);
                assert_eq!(this.closed.len(), 1);
                assert_eq!(this.closed[0].place.route, a);
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn reopen_restores_closed_tabs_at_their_old_positions(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            Route::Issue { repo: "acme/rocket".into(), number: 1 },
            Route::Issue { repo: "acme/rocket".into(), number: 2 },
            Route::Issue { repo: "acme/rocket".into(), number: 3 },
        );
        let window = with_tabs(cx, dir.path(), &[a.clone(), b.clone(), c.clone()]);
        let routes = |cx: &mut TestAppContext| {
            window
                .update(cx, |this, _, _| this.tabs[1..].iter().map(|t| t.place.route.clone()).collect::<Vec<_>>())
                .unwrap()
        };

        // Reopen with nothing closed is a no-op.
        window.update(cx, |this, window, cx| this.reopen(window, cx)).unwrap();
        assert_eq!(routes(cx), [a.clone(), b.clone(), c.clone()]);

        // Close middle tab (index 2 = b) while active tab is 3 (c), then close index 1 (a).
        window
            .update(cx, |this, window, cx| {
                this.show(3, window, cx);
                this.close_now(2, window, cx);
                this.close_now(1, window, cx);
            })
            .unwrap();
        assert_eq!(routes(cx), std::slice::from_ref(&c));

        // Reopen twice in a row: a returns to index 1, then b returns to index 2.
        window.update(cx, |this, window, cx| this.reopen(window, cx)).unwrap();
        assert_eq!(routes(cx), [a.clone(), c.clone()]);
        assert_eq!(window.update(cx, |this, _, _| this.active).unwrap(), 1);

        window.update(cx, |this, window, cx| this.reopen(window, cx)).unwrap();
        assert_eq!(routes(cx), [a.clone(), b.clone(), c.clone()]);
        assert_eq!(window.update(cx, |this, _, _| this.active).unwrap(), 2);
    }

    #[gpui_kit::test]
    fn menu_actions_track_workspace_context(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        // Tab 0 is acme/rocket (repo); Tab 1 is Home (non-repo).
        let window = with_tabs(cx, dir.path(), &[Route::Home]);
        cx.update(handle_actions);
        cx.run_until_parked();

        // Active tab is Home: repo navigation, Back, Forward, and ReopenTab are unavailable.
        window
            .update(cx, |_, window, cx| {
                assert!(!window.is_action_available(&GoToCode, cx));
                assert!(!window.is_action_available(&GoToReleases, cx));
                assert!(!window.is_action_available(&Back, cx));
                assert!(!window.is_action_available(&Forward, cx));
                assert!(!window.is_action_available(&ReopenTab, cx));
                assert!(window.is_action_available(&DuplicateTab, cx));
                assert!(window.is_action_available(&ZoomWindow, cx));
                assert!(window.is_action_available(&ToggleFullScreen, cx));
                assert!(window.is_action_available(&About, cx));
                assert!(window.is_action_available(&CheckForUpdates, cx));
                assert!(window.is_action_available(&ReloadPage, cx));
            })
            .unwrap();

        // Navigate inside the tab so Back becomes available, then step Back so Forward becomes available.
        window
            .update(cx, |this, window, cx| {
                this.open(Place { account: 1, route: Route::pull("acme/rocket", 42) }, How::Here, window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |_, window, cx| {
                assert!(window.is_action_available(&GoToCode, cx));
                assert!(window.is_action_available(&GoToReleases, cx));
                assert!(window.is_action_available(&GoToSecurity, cx));
                assert!(window.is_action_available(&GoToInsights, cx));
                assert!(window.is_action_available(&GoToRepoSettings, cx));
                assert!(window.is_action_available(&Back, cx));
                assert!(!window.is_action_available(&Forward, cx));
            })
            .unwrap();

        window.update(cx, |this, window, cx| this.step(false, window, cx)).unwrap();
        cx.run_until_parked();
        window
            .update(cx, |_, window, cx| {
                assert!(!window.is_action_available(&Back, cx));
                assert!(window.is_action_available(&Forward, cx));
            })
            .unwrap();

        // Closing the active tab makes ReopenTab available.
        window.update(cx, |this, window, cx| this.close_now(1, window, cx)).unwrap();
        cx.run_until_parked();
        window
            .update(cx, |_, window, cx| {
                assert!(window.is_action_available(&ReopenTab, cx));
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn link_addresses_can_be_turned_off(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = with_tabs(cx, dir.path(), &[]);
        let point = |cx: &mut TestAppContext| {
            window
                .update(cx, |_, window, cx| {
                    let window = window.window_handle().window_id();
                    let url = "https://github.com/acme/rocket".into();
                    hub(cx).clone().update(cx, |_, cx| cx.emit(views::LinkPreview { window, url, hovered: true }));
                })
                .unwrap();
            cx.run_until_parked();
            window.update(cx, |this, _, _| this.link_preview.is_some()).unwrap()
        };
        assert!(point(cx));
        cx.update(|cx| {
            hub(cx).clone().update(cx, |h, cx| {
                h.settings.view.link_addresses = false;
                cx.emit(SettingsChanged);
            });
        });
        cx.run_until_parked();
        // The one on screen goes, and no new one comes.
        assert!(window.update(cx, |this, _, _| this.link_preview.is_none()).unwrap());
        assert!(!point(cx));
    }

    #[gpui_kit::test]
    fn home_repo_issue_and_back_stay_in_one_tab(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = with_tabs(cx, dir.path(), &[]);
        cx.update(|cx| {
            let mut s = settings::Settings::default();
            s.tabs.first = settings::Start::Home;
            hub(cx).clone().update(cx, |h, cx| {
                h.settings = s;
                cx.emit(SettingsChanged);
            });
        });
        cx.run_until_parked();
        let repo = Route::Repo("acme/rocket".into());
        let issue = Route::Issue { repo: "acme/rocket".into(), number: 42 };
        window
            .update(cx, |this, window, cx| {
                this.first = Place { account: 1, route: Route::Home };
                this.tabs = vec![Tab::new(this.first.clone())];
                this.active = 0;
                this.show(0, window, cx);
                this.open(Place { account: 1, route: repo.clone() }, How::Here, window, cx);
                this.open(Place { account: 1, route: issue.clone() }, How::Here, window, cx);
                assert_eq!(this.tabs.len(), 1);
                assert_eq!(this.tabs[0].place.route, issue);
                this.step(false, window, cx);
                assert_eq!(this.tabs[0].place.route, repo);
                this.step(false, window, cx);
                assert_eq!(this.tabs[0].place.route, Route::Home);
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn navigate_mouse_buttons_step_history_unless_overlay_is_open(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(store::Store::open(&dir.path().join("oxel.db")).unwrap());
        let user = serde_json::json!({ "id": 1, "login": "mona", "avatar_url": "" });
        store.save_account(&serde_json::from_value(user).unwrap()).unwrap();
        let places = vec![Place { account: 1, route: Route::Home }];
        store.set_setting("tabs", &Saved { places, active: 1 }).unwrap();
        std::fs::write(dir.path().join("settings.toml"), "[tabs]\nfirst = \"acme/rocket\"\n").unwrap();
        cx.executor().allow_parking();
        let mut config = sync::Config::new(dir.path().into());
        (config.web, config.api) = ("http://127.0.0.1:1".into(), "http://127.0.0.1:1".into());
        config.gh = Some("/nowhere/gh".into());
        let vault = Arc::new(github::vault::MemoryVault::default());
        let engine = Arc::new(sync::Engine::start(store.clone(), vault, config));
        cx.update(|cx| {
            gpui_kit::init(cx);
            ui::theme::apply(ui::Look::default(), WindowAppearance::Light, cx);
            views::Hub::install(store, engine, settings::SettingsFile::open(dir.path().join("settings.toml")), cx);
        });
        let slot = Rc::new(std::cell::RefCell::new(None));
        let slot_in = slot.clone();
        let window = cx.add_window(move |window, cx| {
            let ws = cx.new(|cx| Workspace::new(window, cx));
            *slot_in.borrow_mut() = Some(ws.clone());
            gpui_kit::component::Root::new(ws, window, cx)
        });
        let workspace = slot.borrow().clone().unwrap();
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();
        let repo = Route::Repo("acme/rocket".into());
        workspace.update(&mut vcx, |this, cx| {
            let _ = window;
            let _ = cx;
            assert_eq!(this.tabs[this.active].place.route, Route::Home);
        });
        let _ = vcx.update_window(window.into(), |_, window, cx| {
            workspace.update(cx, |this, cx| {
                this.open(Place { account: 1, route: repo.clone() }, How::Here, window, cx);
                assert_eq!(this.tabs[this.active].place.route, repo);
                assert_eq!(this.tabs[this.active].back.len(), 1);
            });
        });
        vcx.simulate_event(MouseDownEvent {
            button: MouseButton::Navigate(NavigationDirection::Back),
            position: point(px(200.), px(200.)),
            ..Default::default()
        });
        vcx.run_until_parked();
        let _ = vcx.update_window(window.into(), |_, window, cx| {
            workspace.update(cx, |this, cx| {
                assert_eq!(this.tabs[this.active].place.route, Route::Home);
                this.toggle_palette(window, cx);
                assert!(this.palette.is_some());
            });
        });
        vcx.run_until_parked();
        vcx.simulate_event(MouseDownEvent {
            button: MouseButton::Navigate(NavigationDirection::Forward),
            position: point(px(200.), px(200.)),
            ..Default::default()
        });
        vcx.run_until_parked();
        let _ = vcx.update_window(window.into(), |_, window, cx| {
            workspace.update(cx, |this, cx| {
                assert_eq!(this.tabs[this.active].place.route, Route::Home);
                this.palette = None;
                this.show(this.active, window, cx);
                assert!(this.palette.is_none());
            });
        });
        vcx.run_until_parked();
        vcx.simulate_event(MouseDownEvent {
            button: MouseButton::Navigate(NavigationDirection::Forward),
            position: point(px(200.), px(200.)),
            ..Default::default()
        });
        vcx.run_until_parked();
        let _ = vcx.update_window(window.into(), |_, _, cx| {
            workspace.update(cx, |this, _| {
                assert_eq!(this.tabs[this.active].place.route, repo);
            });
        });
    }

    #[gpui_kit::test]
    fn opening_inbox_returns_to_inbox_in_tab_history(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = with_tabs(cx, dir.path(), &[Route::Inbox]);
        cx.update(|cx| {
            let mut s = settings::Settings::default();
            s.inbox.opens = settings::InboxOpens::Here;
            hub(cx).clone().update(cx, |h, _| h.settings = s);
        });
        cx.run_until_parked();
        let pull = Route::pull("acme/rocket", 7);
        window
            .update(cx, |this, window, cx| {
                let inbox_ix = this.tabs.iter().position(|t| t.place.route == Route::Inbox).unwrap();
                this.show(inbox_ix, window, cx);
                this.open(Place { account: 1, route: pull.clone() }, How::Here, window, cx);
                assert_eq!(this.tabs[inbox_ix].place.route, pull);
                assert_eq!(this.tabs.len(), 2);
                this.open(first::inbox(), How::Here, window, cx);
                assert_eq!(this.tabs.len(), 2, "must not open a second inbox tab");
                assert_eq!(this.tabs[this.active].place.route, Route::Inbox);
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn background_open_adds_tab_and_keeps_current_page(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = with_tabs(cx, dir.path(), &[Route::Home]);
        cx.run_until_parked();
        let pull = Route::pull("acme/rocket", 7);
        window
            .update(cx, |this, window, cx| {
                let before = (this.active, this.tabs.len(), this.tabs[this.active].place.route.clone());
                this.open(Place { account: 1, route: pull.clone() }, How::Background, window, cx);
                assert_eq!(this.active, before.0);
                assert_eq!(this.tabs.len(), before.1 + 1);
                assert_eq!(this.tabs[this.active].place.route, before.2);
                assert_eq!(this.tabs.last().unwrap().place.route, pull);
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn fork_tabs_keep_owners_ids_and_session_across_title_modes(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let alice = Route::Issue { repo: "alice/rocket".into(), number: 42 };
        let octo = Route::Issue { repo: "octo/rocket".into(), number: 42 };
        let window = with_tabs(cx, dir.path(), &[alice.clone(), octo.clone()]);
        cx.run_until_parked();
        let (alice_id, octo_id) = window
            .update(cx, |this, window, cx| {
                let a = this.tabs[1].id;
                let o = this.tabs[2].id;
                this.show(1, window, cx);
                this.show(2, window, cx);
                let active_before = this.active;
                let recent_before = this.recent.clone();

                // Switch modes without disturbing selection, IDs, or MRU.
                for mode in
                    [settings::ThreadTitle::Repository, settings::ThreadTitle::Number, settings::ThreadTitle::Title]
                {
                    hub(cx).clone().update(cx, |h, _| h.settings.tabs.thread_title = mode);
                    assert_eq!(this.active, active_before);
                    assert_eq!(this.tabs[1].id, a);
                    assert_eq!(this.tabs[2].id, o);
                    assert_eq!(this.recent, recent_before);
                }

                // Custom modes reveal distinct owners even when short repo name and number match.
                let unloaded =
                    tabs::format_tab_title(settings::ThreadTitle::Repository, &alice, "alice/rocket #42", None);
                let loaded = tabs::format_tab_title(
                    settings::ThreadTitle::Repository,
                    &octo,
                    "Fix login #42",
                    Some("Fix login"),
                );
                assert_eq!(unloaded.label, "rocket#42");
                assert_eq!(unloaded.expanded, "alice/rocket#42");
                assert_eq!(loaded.label, "rocket#42 · Fix login");
                assert_eq!(loaded.expanded, "octo/rocket#42 · Fix login");
                assert_ne!(unloaded.expanded, loaded.expanded);

                // Once the first tab loads, its formatted title upgrades in place.
                let alice_loaded =
                    tabs::format_tab_title(settings::ThreadTitle::Number, &alice, "Fix login #42", Some("Fix login"));
                assert_eq!(alice_loaded.label, "#42 · Fix login");
                assert_eq!(alice_loaded.expanded, "alice/rocket#42 · Fix login");

                // Save persists the original Place routes unchanged.
                this.save(cx);
                let saved: Saved = hub(cx).read(cx).store.setting("tabs").unwrap().unwrap();
                assert_eq!(saved.places[0].route, alice);
                assert_eq!(saved.places[1].route, octo);

                // Closing by original ID removes only that tab.
                this.close_tab(a, window, cx);
                assert!(this.tabs.iter().all(|t| t.id != a));
                assert!(this.tabs.iter().any(|t| t.id == o));
                (a, o)
            })
            .unwrap();
        assert_ne!(alice_id, octo_id);
    }

    #[gpui_kit::test]
    fn copy_reference_validates_tab_account_and_route_without_mutating_state(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let pr_files = Route::from_url("https://github.com/octo/rocket/pull/42/files").unwrap();
        let issue = Route::Issue { repo: "octo/rocket".into(), number: 9 };
        let store = Arc::new(store::Store::open(&dir.path().join("oxel.db")).unwrap());
        let user = serde_json::json!({ "id": 1, "login": "mona", "avatar_url": "" });
        store.save_account(&serde_json::from_value(user).unwrap()).unwrap();
        let places = vec![Place { account: 1, route: pr_files }, Place { account: 1, route: issue.clone() }];
        store.set_setting("tabs", &Saved { places, active: 1 }).unwrap();
        std::fs::write(dir.path().join("settings.toml"), "[tabs]\nfirst = \"acme/rocket\"\n").unwrap();
        cx.executor().allow_parking();
        let mut config = sync::Config::new(dir.path().into());
        (config.web, config.api) = ("http://127.0.0.1:1".into(), "http://127.0.0.1:1".into());
        config.gh = Some("/nowhere/gh".into());
        let vault = Arc::new(github::vault::MemoryVault::default());
        let engine = Arc::new(sync::Engine::start(store.clone(), vault, config));
        cx.update(|cx| {
            gpui_kit::init(cx);
            ui::theme::apply(ui::Look::default(), WindowAppearance::Light, cx);
            views::Hub::install(store, engine, settings::SettingsFile::open(dir.path().join("settings.toml")), cx);
            let second = store::Account { id: 2, login: "bob".into(), name: None, avatar_url: String::new() };
            hub(cx).clone().update(cx, |h, _| h.accounts.push(second));
            cx.write_to_clipboard(ClipboardItem::new_string("sentinel".into()));
        });
        let slot = Rc::new(std::cell::RefCell::new(None));
        let slot_in = slot.clone();
        let window = cx.add_window(move |window, cx| {
            let ws = cx.new(|cx| Workspace::new(window, cx));
            *slot_in.borrow_mut() = Some(ws.clone());
            gpui_kit::component::Root::new(ws, window, cx)
        });
        let workspace = slot.borrow().clone().unwrap();
        cx.run_until_parked();

        cx.update_window(window.into(), |_, window, cx| {
            workspace.update(cx, |this, cx| {
                // Add a background tab for account 2 on the same issue route.
                this.insert(this.tabs.len(), Place { account: 2, route: issue.clone() });
                let (pr_id, issue_id, second_id) = (this.tabs[1].id, this.tabs[2].id, this.tabs[3].id);
                let active_before = this.active;
                let recent_before = this.recent.clone();
                let back_before: Vec<Place> = this.tabs[active_before].back.iter().map(|v| v.place.clone()).collect();

                // Before explicit activation, clipboard is untouched.
                assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()), Some("sentinel".into()));

                // Unloaded PR Files tab copies exact reference in every thread_title mode.
                for mode in
                    [settings::ThreadTitle::Title, settings::ThreadTitle::Number, settings::ThreadTitle::Repository]
                {
                    hub(cx).clone().update(cx, |h, _| h.settings.tabs.thread_title = mode);
                    cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
                    this.copy_tab_reference(pr_id, 1, "octo/rocket#42", window, cx);
                    assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()), Some("octo/rocket#42".into()));
                }

                // Restored issue tab copies without switching active tab, history, or MRU.
                this.copy_tab_reference(issue_id, 1, "octo/rocket#9", window, cx);
                assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()), Some("octo/rocket#9".into()));
                assert_eq!(this.active, active_before);
                assert_eq!(this.recent, recent_before);
                let back_after: Vec<Place> = this.tabs[active_before].back.iter().map(|v| v.place.clone()).collect();
                assert_eq!(back_after, back_before);

                // Wrong account or changed route cancels without touching clipboard.
                cx.write_to_clipboard(ClipboardItem::new_string("keep".into()));
                this.copy_tab_reference(second_id, 1, "octo/rocket#9", window, cx);
                assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()), Some("keep".into()));
                this.copy_tab_reference(pr_id, 1, "octo/rocket#99", window, cx);
                assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()), Some("keep".into()));

                // Account 2 works while signed in, then cancels once signed out.
                this.copy_tab_reference(second_id, 2, "octo/rocket#9", window, cx);
                assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()), Some("octo/rocket#9".into()));
                hub(cx).clone().update(cx, |h, _| h.accounts.retain(|a| a.id != 2));
                cx.write_to_clipboard(ClipboardItem::new_string("keep-signed-out".into()));
                this.copy_tab_reference(second_id, 2, "octo/rocket#9", window, cx);
                assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()), Some("keep-signed-out".into()));

                // Closing tab under an open menu cancels cleanly.
                this.close_tab(pr_id, window, cx);
                cx.write_to_clipboard(ClipboardItem::new_string("keep-closed".into()));
                this.copy_tab_reference(pr_id, 1, "octo/rocket#42", window, cx);
                assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()), Some("keep-closed".into()));
            });
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn header_scroll_mode_toggles_hide_and_stays_cleanly(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = with_tabs(cx, dir.path(), &[Route::Home]);
        cx.run_until_parked();
        window
            .update(cx, |this, _, cx| {
                assert_eq!(hub(cx).read(cx).settings.view.header, settings::Header::Stays);
                hub(cx).clone().update(cx, |h, _| h.settings.view.header = settings::Header::Scrolls);
                this.header_hide = 40.;
                this.header_tab = this.tabs[this.active].id;
                hub(cx).clone().update(cx, |h, _| h.settings.view.header = settings::Header::Stays);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |this, window, cx| {
                let _ = this.render(window, cx);
                assert_eq!(this.header_hide, 0., "stays mode resets hidden header");
            })
            .unwrap();
    }

    #[test]
    fn profile_default_tab_applies_on_entry_but_allows_switching_back_to_overview() {
        let mut settings = settings::Settings::default();
        assert_eq!(
            Workspace::apply_default_tab(Route::profile("mona"), &Route::Home, false, &settings),
            Route::Profile { login: "mona".into(), tab: ProfileTab::Overview }
        );
        settings.profile.default_tab = settings::ProfileDefaultTab::Repositories;
        assert_eq!(
            Workspace::apply_default_tab(Route::profile("mona"), &Route::Home, false, &settings),
            Route::Profile { login: "mona".into(), tab: ProfileTab::Repositories }
        );
        // Switching back to Overview while already on that profile stays on Overview.
        let on_repos = Route::Profile { login: "Mona".into(), tab: ProfileTab::Repositories };
        assert_eq!(
            Workspace::apply_default_tab(Route::profile("mona"), &on_repos, false, &settings),
            Route::Profile { login: "mona".into(), tab: ProfileTab::Overview }
        );
        // Explicit non-overview tabs are preserved.
        let stars = Route::Profile { login: "mona".into(), tab: ProfileTab::Stars };
        assert_eq!(Workspace::apply_default_tab(stars.clone(), &Route::Home, false, &settings), stars);
    }

    #[test]
    fn pulls_default_tab_applies_on_entry_and_preserves_marks_and_switches() {
        let mut settings = settings::Settings::default();
        let pr = Route::pull("acme/rocket", 42);
        assert_eq!(
            Workspace::apply_default_tab(pr.clone(), &Route::Home, false, &settings),
            Route::Pull { repo: "acme/rocket".into(), number: 42, tab: views::PullTab::Conversation }
        );
        settings.pulls.default_tab = settings::PullDefaultTab::Files;
        assert_eq!(
            Workspace::apply_default_tab(pr.clone(), &Route::Home, false, &settings),
            Route::Pull { repo: "acme/rocket".into(), number: 42, tab: views::PullTab::Files }
        );
        // Comment marks keep Conversation so jumping to a comment lands on it.
        assert_eq!(
            Workspace::apply_default_tab(pr.clone(), &Route::Home, true, &settings),
            Route::Pull { repo: "acme/rocket".into(), number: 42, tab: views::PullTab::Conversation }
        );
        // Switching back to Conversation on the same PR stays on Conversation.
        let on_files = Route::Pull { repo: "Acme/Rocket".into(), number: 42, tab: views::PullTab::Files };
        assert_eq!(
            Workspace::apply_default_tab(pr, &on_files, false, &settings),
            Route::Pull { repo: "acme/rocket".into(), number: 42, tab: views::PullTab::Conversation }
        );
    }
}
