//! People and organizations: who they are, what they pinned, and what they did.

mod activity;
mod calendar;
mod edit;
pub mod graph;
mod lists;
mod overview;
mod readme;
mod star_lists;
mod status;

pub use star_lists::repo_star_menu;
pub use status::{active_status, open_status_dialog};

use std::{collections::HashSet, rc::Rc};

use github::{
    profile::{Calendar, Contributions, ContributionsAnswer, Person, Profile, ProfileAnswer, RepoCard},
    star_lists::{StarList, StarListsAnswer},
};
use gpui_kit::{prelude::*, *};
use render::html::Block;
use store::{Change, OutboxEntry, OutboxState};
use sync::{Action, Priority, Want, code, profile as wants};
use ui::{
    ActiveLook, Button, InputEvent, InputState, Octicon, Scrollbar, TextBetween, Tooltip, WindowExt, color,
    keep_selection, octicon, time,
};

use crate::{
    Page, Route, avatar,
    bits::{has_profile, hstack, language_dot, leads_to, one_line, strong, tag, vstack},
    cards::{self, Subject},
    code::{format_count, state_box_outline},
    content::{Draw, Fold, text_between},
    hub,
    org::{OrgPeople, OrgTeams},
    page::CloseTab,
    picture,
    project::ProjectList,
    refused,
    route::ProfileTab,
    sign_in::SignInAgain,
};
use activity::{Part, Period};
use calendar::{CalendarView, DaySelected, OrganizationSelected, OverviewShown};
use edit::{EditorEvent, ProfileEditor};
use lists::Kind;
use overview::Overview;

gpui_kit::actions!(profile, [Refresh, Filter, Leave]);

pub(crate) fn keys() -> Vec<crate::keys::Key> {
    use crate::keys::key;
    vec![
        key("cmd-r", Refresh, Some("Profile"), "Refresh", "Profile"),
        key("cmd-f", Filter, Some("Profile"), "Filter", "Profile"),
        key("escape", Leave, Some("Profile > Input"), "Go back", "Profile"),
    ]
}

/// How old a saved answer may be before it's fetched again, in seconds.
const FRESH: u64 = 60;
const SIDE: f32 = 296.;

/// Beside the name of a repository that not everyone can see.
pub(super) fn private_mark(cx: &App) -> Stateful<Div> {
    let lock = octicon(Octicon::Lock, cx.palette().fg_muted).size(px(12.));
    div().id("private").role(Role::Image).aria_label("Private").flex_none().child(lock)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Row {
    ReadmeHead,
    ReadmeBlock(usize),
    /// The boxes of the first six repositories.
    Pinned,
    Calendar,
    /// A line of what happened in a month or on the picked day. `last` ends an event.
    Activity {
        period: Period,
        part: Part,
        last: bool,
    },
    MoreMonths,
    /// A heading above the list of an organization's repositories.
    ReposHead,
    /// The user's star lists shown as cards above starred repositories.
    StarLists,
    Repo(usize),
    Person(usize),
    /// Fetches the rest of a list once it comes into view.
    More,
}

pub struct ProfilePage {
    account: u64,
    login: String,
    tab: ProfileTab,
    keys: HashSet<String>,
    profile: Option<Profile>,
    readme: Vec<Block>,
    readme_expanded: bool,
    folds: HashSet<Fold>,
    /// `None` is the last twelve months.
    year: Option<i32>,
    /// Only what was done for this organization is shown.
    organization: Option<Person>,
    calendar: Entity<CalendarView>,
    calendar_data: Option<Calendar>,
    /// Months currently shown, newest first.
    shown_months: Vec<(i32, u32)>,
    months: Vec<Option<Contributions>>,
    /// Selected UTC day (`YYYY-MM-DD`) when filtering activity from the graph.
    selected_day: Option<String>,
    day_activity: Option<Contributions>,
    /// Folded activity sections, keyed by `"{period}:{kind}"`.
    collapsed: HashSet<String>,
    /// The pages of the list asked for so far, by what they start after.
    cursors: Vec<Option<String>>,
    /// Where the list goes on. `None` once all of it is here.
    next: Option<String>,
    loaded: bool,
    repos: Vec<RepoCard>,
    people: Vec<Person>,
    filter: Entity<InputState>,
    kind: Kind,
    language: Option<String>,
    rows: Vec<Row>,
    list: ListState,
    /// When set, the Stars tab shows only this star list (`Route::StarList`).
    star_list_slug: Option<String>,
    star_lists: Vec<StarList>,
    star_lists_loaded: bool,
    star_list_id: Option<String>,
    packages: Option<Entity<crate::PackageList>>,
    projects: Option<Entity<ProjectList>>,
    /// The People and the Teams tab of an organization.
    org_people: Option<Entity<OrgPeople>>,
    org_teams: Option<Entity<OrgTeams>>,
    editing: Option<Entity<ProfileEditor>>,
    /// Outbox entry id of a profile edit submitted from this page, to reopen the form if refused.
    pending_profile_edit: Option<u64>,
    focus: FocusHandle,
}

impl ProfilePage {
    pub fn new(account: u64, login: String, tab: ProfileTab, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_inner(account, login, tab, None, window, cx)
    }

    pub fn new_star_list(
        account: u64,
        login: String,
        slug: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_inner(account, login, ProfileTab::Stars, Some(slug), window, cx)
    }

    fn new_inner(
        account: u64,
        login: String,
        tab: ProfileTab,
        star_list_slug: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Find a repository…"));
        cx.subscribe(&filter, |this: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.arrange(cx);
            }
        })
        .detach();
        let hub = hub(cx).clone();
        cx.subscribe_in(&hub, window, |this, _, change: &Change, window, cx| match change {
            Change::Page(account, key) if *account == this.account && this.keys.contains(key) => this.reload(cx),
            Change::Outbox(account) if *account == this.account => {
                this.check_refused_edit(window, cx);
                cx.notify();
            }
            Change::Image(_) => cx.notify(),
            _ => {}
        })
        .detach();
        cx.subscribe(&hub, |this, _, _: &crate::SettingsChanged, cx| {
            let profile = crate::hub(cx).read(cx).settings.profile.clone();
            if profile.readme != settings::ReadmeDisplay::Collapsed {
                this.readme_expanded = false;
            }
            let hide_overview = !profile.show_overview;
            this.calendar.update(cx, |view, _| view.hide_overview = hide_overview);
            if hide_overview && this.organization.is_some() {
                this.set_organization(None, cx);
                return;
            }
            if this.tab == ProfileTab::Overview {
                if profile.readme == settings::ReadmeDisplay::Hide {
                    this.readme.clear();
                } else if this.readme.is_empty() {
                    this.ask_readme(FRESH, cx);
                    this.reload_readme(cx);
                }
                if profile.show_graph && !this.is_org() && this.calendar_data.is_none() {
                    this.ask_graph(FRESH, cx);
                    this.reload(cx);
                    return;
                }
            }
            this.arrange(cx);
        })
        .detach();
        let hidden = !hub.read(cx).settings.profile.show_overview;
        let calendar = cx.new(|_| CalendarView::default());
        calendar.update(cx, |view, _| {
            view.hide_overview = hidden;
            view.account = account;
        });
        cx.subscribe(&calendar, |this: &mut Self, _, event: &DaySelected, cx| {
            this.select_day(event.0.clone(), cx);
        })
        .detach();
        cx.subscribe(&calendar, |this: &mut Self, _, event: &OrganizationSelected, cx| {
            this.set_organization(event.0.clone(), cx);
        })
        .detach();
        cx.subscribe(&calendar, |this: &mut Self, calendar, event: &OverviewShown, cx| {
            let hidden = !event.0;
            calendar.update(cx, |view, _| view.hide_overview = hidden);
            crate::hub(cx).clone().update(cx, |hub, cx| hub.set(&["profile", "show_overview"], event.0, cx));
            // The buttons to leave an organization again are hidden too.
            if hidden && this.organization.is_some() {
                this.set_organization(None, cx);
            }
            this.arrange(cx);
        })
        .detach();
        let projects = (tab == ProfileTab::Projects)
            .then(|| cx.new(|cx| ProjectList::new_owner(account, login.clone(), false, window, cx)));
        let first_month = wants::newest_month(None, activity::today_utc());
        let mut this = Self {
            account,
            login,
            tab,
            keys: HashSet::new(),
            profile: None,
            readme: vec![],
            readme_expanded: false,
            folds: HashSet::new(),
            year: None,
            organization: None,
            calendar,
            calendar_data: None,
            shown_months: vec![first_month],
            months: vec![None],
            selected_day: None,
            day_activity: None,
            collapsed: HashSet::new(),
            cursors: vec![None],
            next: None,
            loaded: false,
            repos: vec![],
            people: vec![],
            filter,
            kind: Kind::All,
            language: None,
            rows: vec![],
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            star_list_slug,
            star_lists: vec![],
            star_lists_loaded: false,
            star_list_id: None,
            packages: None,
            projects,
            org_people: None,
            org_teams: None,
            editing: None,
            pending_profile_edit: None,
            focus: cx.focus_handle(),
        };
        this.ask(FRESH, cx);
        this.reload(cx);
        this
    }

    pub(super) fn want(&mut self, want: Want, max_age: u64, cx: &App) {
        self.keys.insert(want.key());
        hub(cx).read(cx).engine.want(self.account, want, Priority::Now, max_age);
    }

    /// Which list this tab shows, if it shows one.
    fn listed(&self) -> Option<wants::List> {
        Some(match self.tab {
            ProfileTab::Repositories => wants::List::Repositories,
            ProfileTab::Stars => wants::List::Stars,
            ProfileTab::Followers => wants::List::Followers,
            ProfileTab::Following => wants::List::Following,
            ProfileTab::Overview if self.is_org() => wants::List::Repositories,
            ProfileTab::Overview
            | ProfileTab::Packages
            | ProfileTab::Projects
            | ProfileTab::People
            | ProfileTab::Teams => return None,
        })
    }

    pub(super) fn is_org(&self) -> bool {
        self.profile.as_ref().is_some_and(Profile::is_org)
    }

    fn org_id(&self) -> Option<&str> {
        self.organization.as_ref().map(|o| o.id.as_str())
    }

    /// Shows only what was done for one organization, or everything again.
    fn set_organization(&mut self, organization: Option<Person>, cx: &mut Context<Self>) {
        self.organization = organization;
        self.set_year(self.year, cx);
    }

    fn ask_readme(&mut self, max_age: u64, cx: &App) {
        if hub(cx).read(cx).settings.profile.readme == settings::ReadmeDisplay::Hide {
            return;
        }
        let login = self.login.clone();
        let org = self.profile.as_ref().map(Profile::is_org);
        if org != Some(true) {
            self.want(code::readme(&format!("{login}/{login}"), ""), max_age, cx);
        }
        if org == Some(true) {
            self.want(wants::org_readme(&login), max_age, cx);
        }
    }

    fn ask_graph(&mut self, max_age: u64, cx: &App) {
        if !hub(cx).read(cx).settings.profile.show_graph {
            return;
        }
        let login = self.login.clone();
        self.want(wants::calendar(&login, self.year, self.org_id()), max_age, cx);
        if self.organization.is_some() {
            // Which organizations there are to choose from.
            self.want(wants::calendar(&login, self.year, None), max_age, cx);
        }
        self.ask_activity(max_age == 0, cx);
    }

    fn ask(&mut self, max_age: u64, cx: &App) {
        let login = self.login.clone();
        self.want(wants::profile(&login), max_age, cx);
        if self.tab == ProfileTab::Overview {
            // Until it's known which of the two this is, person wants are asked; org switches once loaded.
            let org = self.profile.as_ref().map(Profile::is_org);
            self.ask_readme(max_age, cx);
            if org != Some(true) {
                self.ask_graph(max_age, cx);
            }
        }
        if self.tab == ProfileTab::Stars {
            self.want(sync::star_lists::lists(&login), max_age, cx);
            if let Some(id) = self.star_list_id.clone() {
                for cursor in self.cursors.clone() {
                    self.want(sync::star_lists::list_items(&id, cursor.as_deref()), max_age, cx);
                }
            }
        }
        if self.star_list_slug.is_none()
            && let Some(list) = self.listed()
        {
            for cursor in self.cursors.clone() {
                self.want(wants::list(&login, list, cursor.as_deref()), max_age, cx);
            }
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let hub = hub(cx).clone();
        let (account, login) = (self.account, self.login.clone());
        let was_org = self.profile.as_ref().map(Profile::is_org);
        let saved = hub.read(cx).saved::<ProfileAnswer>(account, &wants::profile(&login));
        self.profile = saved.and_then(|answer| answer.repository_owner.clone());
        if let Some(projects) = &self.projects {
            let is_org = self.is_org();
            projects.update(cx, |list, _| list.set_is_org(is_org));
        }
        if was_org != Some(true) && self.is_org() {
            self.ask(FRESH, cx);
        }
        if self.tab == ProfileTab::Overview {
            self.reload_readme(cx);
            self.reload_activity(cx);
            let days =
                hub.read(cx).saved::<ContributionsAnswer>(account, &wants::calendar(&login, self.year, self.org_id()));
            let overview =
                days.as_ref().and_then(|a| a.user.as_ref()).map(|u| Overview::new(&u.contributions_collection));
            let days =
                days.and_then(|a| a.user.as_ref().map(|u| u.contributions_collection.contribution_calendar.clone()));
            self.calendar_data.clone_from(&days);
            let year = self.year;
            let whole = hub.read(cx).saved::<ContributionsAnswer>(account, &wants::calendar(&login, self.year, None));
            let mut orgs = whole
                .and_then(|a| a.user.as_ref().map(|u| overview::organizations(&u.contributions_collection)))
                .unwrap_or_default();
            // It stays, or there would be no way back, in a year without anything for it too.
            if let Some(chosen) = &self.organization
                && !orgs.iter().any(|o| o.id == chosen.id)
            {
                orgs.insert(0, chosen.clone());
            }
            let chosen = self.org_id().map(str::to_owned);
            self.calendar.clone().update(cx, |view, cx| {
                view.overview = overview;
                view.orgs = orgs;
                view.organization = chosen;
                view.set(days, year, cx)
            });
        }
        if self.tab == ProfileTab::Stars {
            let want = sync::star_lists::lists(&login);
            let saved = hub.read(cx).saved::<StarListsAnswer>(account, &want);
            self.star_lists_loaded = saved.is_some();
            self.star_lists = saved
                .and_then(|a| a.user.as_ref().map(|u| u.lists.nodes.iter().flatten().cloned().collect()))
                .unwrap_or_default();
            if let Some(slug) = &self.star_list_slug {
                // Follow a renamed list by id once known, updating the slug so route and title stay valid.
                let found = self
                    .star_list_id
                    .as_deref()
                    .and_then(|id| self.star_lists.iter().find(|l| l.id == id))
                    .or_else(|| self.star_lists.iter().find(|l| l.slug.eq_ignore_ascii_case(slug)));
                let matched = found.map(|l| (l.id.clone(), l.slug.clone()));
                match matched {
                    Some((id, new_slug)) => {
                        if !new_slug.is_empty() {
                            self.star_list_slug = Some(new_slug);
                        }
                        if self.star_list_id.as_deref() != Some(id.as_str()) {
                            self.star_list_id = Some(id.clone());
                            for cursor in self.cursors.clone() {
                                self.want(sync::star_lists::list_items(&id, cursor.as_deref()), FRESH, cx);
                            }
                        }
                    }
                    None => {
                        self.star_list_id = None;
                    }
                }
            }
        }
        self.read_list(cx);
        self.arrange(cx);
    }

    /// Shows the squares and activity of another year, clearing any selected day filter.
    fn set_year(&mut self, year: Option<i32>, cx: &mut Context<Self>) {
        self.keys.retain(|key| !key.starts_with("graphql:Calendar:") && !key.starts_with("graphql:Activity:"));
        self.year = year;
        self.selected_day = None;
        self.day_activity = None;
        self.calendar_data = None;
        self.calendar.update(cx, |view, cx| view.set_selected(None, cx));
        self.shown_months = vec![wants::newest_month(year, activity::today_utc())];
        self.months = vec![None];
        self.ask(FRESH, cx);
        self.reload(cx);
    }

    fn arrange(&mut self, cx: &mut Context<Self>) {
        let mut rows = vec![];
        if self.tab == ProfileTab::Overview
            && let Some(profile) = &self.profile
        {
            let readme_mode = hub(cx).read(cx).settings.profile.readme;
            if !self.readme.is_empty() && readme_mode != settings::ReadmeDisplay::Hide {
                rows.push(Row::ReadmeHead);
                if readme_mode == settings::ReadmeDisplay::Show || self.readme_expanded {
                    rows.extend((0..self.readme.len()).map(Row::ReadmeBlock));
                }
            }
            if profile.item_showcase.items.iter().any(|r| !r.name_with_owner.is_empty()) {
                rows.push(Row::Pinned);
            }
            if profile.is_org() {
                rows.push(Row::ReposHead);
            } else if hub(cx).read(cx).settings.profile.show_graph {
                rows.push(Row::Calendar);
                if self.selected_day.is_some() {
                    rows.extend(self.activity_rows(Period::Day));
                } else {
                    rows.extend((0..self.shown_months.len()).flat_map(|i| self.activity_rows(Period::Month(i))));
                    if self.can_show_more_activity() {
                        rows.push(Row::MoreMonths);
                    }
                }
            }
        }
        if self.tab == ProfileTab::Stars && self.star_list_slug.is_none() && !self.is_org() {
            rows.push(Row::StarLists);
        }
        if self.listed().is_some_and(wants::List::is_people) {
            rows.extend((0..self.people.len()).map(Row::Person));
        } else if self.listed().is_some() {
            rows.extend(self.shown_repos(cx).into_iter().map(Row::Repo));
        }
        if self.next.is_some() {
            rows.push(Row::More);
        }
        // Something further down can change without moving what is being read.
        if rows != self.rows {
            let same = rows.iter().zip(&self.rows).take_while(|(a, b)| a == b).count();
            // Nor does something further up, such as a folded month.
            let after =
                rows[same..].iter().rev().zip(self.rows[same..].iter().rev()).take_while(|(a, b)| a == b).count();
            self.list.splice(same..self.rows.len() - after, rows.len() - same - after);
            self.rows = rows;
        }
        self.list.remeasure();
        cx.notify();
    }

    // Drawing

    pub(super) fn box_label(text: impl Into<SharedString>) -> Div {
        div().text_size(px(16.)).child(text.into())
    }

    /// One line in the column about someone: an icon and what it says.
    fn fact(icon: Octicon, text: impl IntoElement, cx: &App) -> Div {
        let p = cx.palette();
        hstack(8.)
            .text_size(px(14.))
            .child(octicon(icon, p.fg_muted))
            .child(div().min_w_0().flex_1().truncate().child(text))
    }

    /// A web address someone put on their profile. Some write it without `https://`.
    fn link(&self, id: impl Into<ElementId>, icon: Octicon, text: String, url: String, cx: &App) -> AnyElement {
        let p = cx.palette();
        let url = if url.contains(':') { url } else { format!("https://{url}") };
        let account = self.account;
        Self::fact(icon, text.clone(), cx)
            .id(id)
            .role(Role::Link)
            .aria_label(text)
            .cursor_pointer()
            .hover(|s| s.text_color(color(p.fg_link)))
            .on_click(move |e, _, cx| {
                crate::open_link(account, &url, e.modifiers().secondary(cx), cx);
            })
            .into_any_element()
    }

    fn facts(&self, profile: &Profile, cx: &App) -> Vec<AnyElement> {
        let some = |text: &Option<String>| text.clone().filter(|t| !t.trim().is_empty());
        let mut out: Vec<AnyElement> = vec![];
        if let Some(company) = some(&profile.company) {
            // `@acme` is a link, as on github.com.
            let org = company.strip_prefix('@').filter(|rest| !rest.contains([' ', '@', '/']));
            out.push(match org {
                Some(org) => {
                    let line = Self::fact(Octicon::Organization, strong(company.clone()), cx)
                        .id("company")
                        .debug_selector(|| "profile-company".into());
                    let link = leads_to(line.aria_label(company.clone()), self.account, Route::profile(org));
                    if has_profile(org) {
                        cards::pointed(link, self.account, Subject::Person { login: org.to_owned() }).into_any_element()
                    } else {
                        link.into_any_element()
                    }
                }
                None => Self::fact(Octicon::Organization, company.clone(), cx).into_any_element(),
            });
        }
        if let Some(location) = some(&profile.location) {
            out.push(Self::fact(Octicon::Location, location, cx).into_any_element());
        }
        if let Some(email) = some(&profile.email) {
            out.push(self.link("email", Octicon::Mail, email.clone(), format!("mailto:{email}"), cx));
        }
        if let Some(url) = some(&profile.website_url) {
            let short = url.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/');
            out.push(self.link("website", Octicon::Link, short.into(), url.clone(), cx));
        }
        if let Some(name) = some(&profile.twitter_username) {
            out.push(self.link("x", Octicon::Mention, format!("@{name}"), format!("https://x.com/{name}"), cx));
        }
        for (i, social) in profile.social_accounts.iter().enumerate().filter(|(_, s)| s.provider != "TWITTER") {
            let text = if social.display_name.is_empty() { &social.url } else { &social.display_name };
            out.push(self.link(("social", i), Octicon::Link, text.clone(), social.url.clone(), cx));
        }
        out
    }

    fn follow_button(&self, profile: &Profile, full_width: bool, cx: &App) -> Button {
        let can_follow = hub(cx).read(cx).engine.has_scope(self.account, "user:follow") == Some(true);
        let button = Button::new("follow").when(full_width, |b| b.w_full());
        if can_follow {
            let following = profile.viewer_is_following;
            let (account, login) = (self.account, self.login.clone());
            button.label(if following { "Unfollow" } else { "Follow" }).on_click(move |_, _, cx| {
                let _ = hub(cx).read(cx).engine.act(account, Action::Follow { login: login.clone(), on: !following });
            })
        } else {
            button
                .label("Follow")
                .tooltip("Sign in again to give Oxel permission to follow")
                .on_click(|_, window, cx| window.dispatch_action(Box::new(SignInAgain::default()), cx))
        }
    }

    pub(super) fn start_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone().filter(|p| p.is_viewer) else {
            return;
        };
        let editor = cx.new(|cx| ProfileEditor::new(self.account, &profile, window, cx));
        cx.subscribe(&editor, |this: &mut Self, _, event: &EditorEvent, cx| match event {
            EditorEvent::Saved(id) => {
                this.editing = None;
                this.pending_profile_edit = Some(*id);
                cx.notify();
            }
            EditorEvent::Cancelled => {
                this.editing = None;
                cx.notify();
            }
        })
        .detach();
        self.editing = Some(editor);
        cx.notify();
    }

    fn check_refused_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.pending_profile_edit else {
            return;
        };
        let entries = hub(cx).read(cx).store.outbox(Some(self.account)).unwrap_or_default();
        match entries.iter().find(|e| e.id as u64 == id) {
            Some(entry) if entry.state == OutboxState::Failed => {
                self.pending_profile_edit = None;
                if self.editing.is_none() {
                    self.start_editing(window, cx);
                }
            }
            None => {
                self.pending_profile_edit = None;
            }
            Some(_) => {}
        }
    }

    /// The column on the left of a person's profile.
    fn side(&self, profile: &Profile, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let small = self.tab != ProfileTab::Overview;
        let size = if small { 96. } else { SIDE - 36. };
        let avatar_box = div()
            .size(px(size))
            .flex_none()
            .rounded_full()
            .border_1()
            .border_color(color(p.border_default))
            .child(avatar(self.account, &profile.avatar_url, size - 2., cx));
        if let Some(editor) = &self.editing {
            return vstack(16.)
                .id("about")
                .w(px(SIDE))
                .h_full()
                .flex_none()
                .overflow_y_scroll()
                .pt(px(24.))
                .pb(px(32.))
                .child(avatar_box)
                .child(editor.clone())
                .into_any_element();
        }
        let route = |tab| Route::Profile { login: self.login.clone(), tab };
        let people = |id: &'static str, count: u64, label: &'static str, tab| {
            let text = hstack(4.)
                .id(id)
                .aria_label(format!("{count} {label}"))
                .child(strong(format_count(count)))
                .child(div().text_color(color(p.fg_muted)).child(label))
                .hover(|s| s.text_color(color(p.fg_link)));
            leads_to(text, self.account, route(tab))
        };
        let status = status::profile_box(self.account, profile, cx);
        let action = if profile.is_viewer {
            Button::new("edit-profile")
                .label("Edit profile")
                .w_full()
                .on_click(cx.listener(|this, _, window, cx| this.start_editing(window, cx)))
        } else {
            self.follow_button(profile, true, cx)
        };
        let orgs: Vec<_> = profile
            .organizations
            .iter()
            .enumerate()
            .map(|(i, org)| {
                let name = org.name.clone().unwrap_or_else(|| org.login.clone());
                let tip = name.clone();
                let square = div()
                    .id(("org", i))
                    .debug_selector(move || format!("profile-org-{i}"))
                    .aria_label(name)
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
                let square = leads_to(square, self.account, Route::profile(&org.login)).child(picture(
                    self.account,
                    &org.avatar_url,
                    32.,
                    6.,
                    cx,
                ));
                if has_profile(&org.login) {
                    cards::pointed(square, self.account, Subject::Person { login: org.login.clone() })
                } else {
                    square
                }
            })
            .collect();
        vstack(16.)
            .id("about")
            .w(px(SIDE))
            .h_full()
            .flex_none()
            .overflow_y_scroll()
            .pt(px(24.))
            .pb(px(32.))
            .child(avatar_box)
            .child(
                vstack(0.)
                    .child(
                        div()
                            .text_size(px(24.))
                            .line_height(px(30.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(ui::RichText::plain("profile-name", 1, profile.shown_name().to_string())),
                    )
                    .child(
                        hstack(6.)
                            .flex_wrap()
                            .text_size(px(20.))
                            .line_height(px(26.))
                            .font_weight(FontWeight::LIGHT)
                            .text_color(color(p.fg_muted))
                            .child(ui::RichText::plain("profile-login", 2, profile.login.clone()))
                            .children(
                                profile
                                    .pronouns
                                    .clone()
                                    .filter(|t| !t.is_empty())
                                    .map(|t| ui::RichText::plain("profile-pronouns", 3, format!("· {t}"))),
                            ),
                    ),
            )
            .children(status)
            .children(profile.bio.clone().filter(|b| !b.trim().is_empty()).map(|bio| div().child(bio)))
            .child(action)
            .child(
                hstack(4.)
                    .text_size(px(14.))
                    .child(octicon(Octicon::People, p.fg_muted))
                    .child(people("followers", profile.followers.total_count, "followers", ProfileTab::Followers))
                    .child(div().text_color(color(p.fg_muted)).child("·"))
                    .child(people("following", profile.following.total_count, "following", ProfileTab::Following)),
            )
            .child(
                leads_to(
                    hstack(4.).id("gists").aria_label("Gists").hover(|s| s.text_color(color(p.fg_link))),
                    self.account,
                    Route::Gists {
                        // The user's own list has the secret ones too.
                        login: if profile.is_viewer { String::new() } else { self.login.clone() },
                        tab: Default::default(),
                    },
                )
                .child(octicon(Octicon::CodeSquare, p.fg_muted))
                .child("Gists"),
            )
            .child(vstack(4.).children(self.facts(profile, cx)).when(profile.is_following_viewer, |d| {
                d.child(div().pt(px(4.)).flex().child(tag("Follows you", p.fg_muted, p.border_default)))
            }))
            .when(!orgs.is_empty(), |d| {
                d.child(
                    vstack(8.)
                        .pt(px(16.))
                        .border_t_1()
                        .border_color(color(p.border_muted))
                        .child(strong("Organizations"))
                        .child(hstack(6.).flex_wrap().children(orgs)),
                )
            })
            .into_any_element()
    }

    /// What is above an organization's page.
    fn org_head(&self, profile: &Profile, cx: &App) -> AnyElement {
        let p = cx.palette();
        let facts = self.facts(profile, cx).into_iter().map(|fact| div().max_w(px(280.)).flex_none().child(fact));
        hstack(20.)
            .flex_none()
            .py(px(24.))
            .child(picture(self.account, &profile.avatar_url, 88., 8., cx))
            .child(
                vstack(4.)
                    .min_w_0()
                    .flex_1()
                    .child(
                        hstack(8.)
                            .child(
                                div()
                                    .text_size(px(24.))
                                    .line_height(px(30.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(profile.shown_name().to_string()),
                            )
                            .when(profile.is_verified, |d| {
                                d.child(tag("Verified", p.fg_success, p.border_success_muted))
                            })
                            .child(div().flex_1())
                            .child(self.follow_button(profile, false, cx)),
                    )
                    .children(
                        profile
                            .description
                            .clone()
                            .filter(|t| !t.is_empty())
                            .map(|t| div().text_color(color(p.fg_muted)).child(t)),
                    )
                    .child(hstack(16.).flex_wrap().pt(px(4.)).children(facts)),
            )
            .into_any_element()
    }

    /// Who works there, and in which languages.
    fn org_side(&self, profile: &Profile, cx: &App) -> AnyElement {
        let p = cx.palette();
        let faces = profile.members_with_role.nodes.iter().flatten().enumerate().map(|(i, person)| {
            let tip = person.login.clone();
            let face = div().id(("member", i)).aria_label(person.login.clone());
            let face = face.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
            let face = leads_to(face, self.account, Route::profile(&person.login)).child(avatar(
                self.account,
                &person.avatar_url,
                35.,
                cx,
            ));
            if has_profile(&person.login) {
                cards::pointed(face, self.account, Subject::Person { login: person.login.clone() })
            } else {
                face
            }
        });
        let mut languages: Vec<(String, u32, usize)> = vec![];
        for language in self.repos.iter().filter_map(|r| r.primary_language.as_ref()) {
            match languages.iter_mut().find(|l| l.0 == language.name) {
                Some(known) => known.2 += 1,
                None => languages.push((language.name.clone(), language.hex().unwrap_or(p.fg_muted), 1)),
            }
        }
        languages.sort_by_key(|l| std::cmp::Reverse(l.2));
        let people = hstack(6.).id("all-people").aria_label("People").child(strong("People"));
        let people =
            leads_to(people, self.account, Route::Profile { login: self.login.clone(), tab: ProfileTab::People })
                .child(crate::bits::counter(profile.members_with_role.total_count, p))
                .hover(|s| s.text_color(color(p.fg_link)));
        let any = profile.members_with_role.total_count > 0;
        vstack(20.)
            .w(px(SIDE))
            .flex_none()
            .pt(px(4.))
            .when(any, |d| {
                d.child(
                    vstack(12.)
                        .pb(px(20.))
                        .border_b_1()
                        .border_color(color(p.border_muted))
                        .child(people)
                        .child(hstack(6.).flex_wrap().children(faces)),
                )
            })
            .when(!languages.is_empty(), |d| {
                let names = languages.into_iter().take(6).map(|(name, hex, _)| language_dot(&name, hex));
                d.child(
                    vstack(12.)
                        .child(strong("Top languages"))
                        .child(hstack(12.).flex_wrap().text_size(px(12.)).children(names)),
                )
            })
            .into_any_element()
    }

    /// The little boxes of pinned or popular repositories.
    fn pinned(&self, profile: &Profile, width: f32, cx: &App) -> AnyElement {
        let p = cx.palette();
        let showcase = &profile.item_showcase;
        let boxes = showcase.items.iter().filter(|r| !r.name_with_owner.is_empty()).enumerate().map(|(i, repo)| {
            let own = repo.name_with_owner.split('/').next() == Some(&*self.login);
            let name = if own { repo.name().to_string() } else { repo.name_with_owner.clone() };
            let link = div().id(("pin", i)).aria_label(repo.name_with_owner.clone()).min_w_0().truncate();
            let link = cards::pointed(
                leads_to(link, self.account, Route::Repo(repo.name_with_owner.clone()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(p.fg_link))
                    .hover(|s| s.underline())
                    .child(name),
                self.account,
                Subject::Repo { repo: repo.name_with_owner.clone() },
            );
            vstack(8.)
                .min_w_0()
                .h(px(128.))
                .p(px(16.))
                .rounded(px(6.))
                .border_1()
                .border_color(color(p.border_default))
                .child(hstack(8.).child(octicon(Octicon::Repo, p.fg_muted)).child(link).child(tag(
                    repo.visibility(),
                    p.fg_muted,
                    p.border_default,
                )))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .line_clamp(2)
                        .text_ellipsis()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(color(p.fg_muted))
                        .child(one_line(repo.description.as_deref().unwrap_or_default())),
                )
                .child(lists::numbers(self.account, repo, format!("pinned-{i}"), cx))
        });
        let heading = if showcase.has_pinned_items { "Pinned" } else { "Popular repositories" };
        vstack(8.)
            .pb(px(24.))
            .child(Self::box_label(heading))
            .child(div().grid().grid_cols(if width < 520. { 1 } else { 2 }).gap(px(16.)).children(boxes))
            .into_any_element()
    }

    fn calendar_row(&self, profile: &Profile, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let this_year = time::month_of(time::now()).0;
        let years: Vec<_> = profile
            .contributions_collection
            .contribution_years
            .iter()
            .map(|&year| {
                let on = self.year.unwrap_or(this_year) == year;
                div()
                    .id(("year", year as usize))
                    .role(Role::Button)
                    .aria_label(year.to_string())
                    .aria_selected(on)
                    .w(px(96.))
                    .px(px(16.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .map(|d| match on {
                        true => d.bg(color(p.bg_accent_emphasis)).text_color(color(p.fg_on_emphasis)),
                        false => d.text_color(color(p.fg_muted)).hover(|s| s.bg(color(p.control_transparent_bg_hover))),
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_year((year != this_year).then_some(year), cx);
                    }))
                    .child(year.to_string())
            })
            .collect();
        let beside = width > 700. && !years.is_empty();
        let room = if beside { width - 120. } else { width };
        self.calendar.update(cx, |view, _| view.width = room);
        let card = div().w(px(room)).flex_none().child(self.calendar.clone());
        if beside {
            div().flex().gap(px(24.)).pb(px(24.)).child(card).child(vstack(4.).children(years)).into_any_element()
        } else {
            vstack(8.)
                .pb(px(24.))
                .child(card)
                .when(!years.is_empty(), |d| d.child(hstack(4.).flex_wrap().children(years)))
                .into_any_element()
        }
    }

    pub(super) fn repo_link(&self, id: impl Into<ElementId>, repo: &str, cx: &App) -> Stateful<Div> {
        let p = cx.palette();
        let link = div().id(id).aria_label(repo.to_string()).min_w_0().truncate();
        cards::pointed(
            leads_to(link, self.account, Route::Repo(repo.into()))
                .text_color(color(p.fg_link))
                .hover(|s| s.underline())
                .child(repo.to_string()),
            self.account,
            Subject::Repo { repo: repo.into() },
        )
    }

    /// Whether to offer a new sign-in in this month: GitHub names the viewer's private repositories
    /// only with a permission that Oxel didn't ask for at first. Said once, in the newest month.
    pub(super) fn names_need_sign_in(&self, back: usize, cx: &App) -> bool {
        let hides = |m: &Option<Contributions>| m.as_ref().is_some_and(|m| m.restricted_contributions_count > 0);
        self.profile.as_ref().is_some_and(|p| p.is_viewer)
            && self.months.iter().position(hides) == Some(back)
            && hub(cx).read(cx).engine.has_scope(self.account, "read:user") == Some(false)
    }

    fn row(&mut self, index: usize, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        // There are many of these, so they do without a copy of the profile.
        if let Some(&Row::Activity { period, part, last }) = self.rows.get(index) {
            return self.activity_row(period, part, last, cx);
        }
        let (Some(row), Some(profile)) = (self.rows.get(index).copied(), self.profile.clone()) else {
            return div().into_any_element();
        };
        match row {
            Row::ReadmeHead => self.readme_head(&profile, cx),
            Row::ReadmeBlock(b) => self.readme_block(b, width, window, cx),
            Row::Pinned => self.pinned(&profile, width, cx),
            Row::Calendar => self.calendar_row(&profile, width, cx),
            Row::Activity { period, part, last } => self.activity_row(period, part, last, cx),
            Row::MoreMonths => div()
                .pb(px(32.))
                .child(
                    Button::new("more-months")
                        .w_full()
                        .label("Show more activity")
                        .on_click(cx.listener(|this, _, _, cx| this.show_more_activity(cx))),
                )
                .into_any_element(),
            Row::ReposHead => {
                let all = Route::Profile { login: self.login.clone(), tab: ProfileTab::Repositories };
                let link = hstack(6.).id("all-repos").aria_label("All repositories").text_color(color(p.fg_link));
                hstack(8.)
                    .pb(px(4.))
                    .child(Self::box_label("Repositories"))
                    .child(div().flex_1())
                    .child(leads_to(link, self.account, all).hover(|s| s.underline()).child("View all"))
                    .into_any_element()
            }
            Row::StarLists => {
                let want = sync::star_lists::lists(&self.login);
                let state = hub(cx).read(cx).engine.page_state(self.account, &want.key());
                let view = cx.weak_entity();
                let retry = Rc::new(move |cx: &mut App| {
                    let _ = view.update(cx, |this, cx| {
                        this.ask(0, cx);
                        cx.notify();
                    });
                });
                star_lists::cards_section(
                    self.account,
                    &self.login,
                    profile.is_viewer,
                    &self.star_lists,
                    self.star_lists_loaded,
                    &state,
                    retry,
                    cx,
                )
            }
            Row::Repo(i) => self.repo_row(i, cx),
            Row::Person(i) => self.person_row(i, cx),
            Row::More => {
                self.load_more(cx);
                div().py(px(20.)).flex().justify_center().child(ui::Spinner::new()).into_any_element()
            }
        }
    }

    fn refused_changes(&self, cx: &App) -> Vec<(OutboxEntry, String)> {
        let store = &hub(cx).read(cx).store;
        let is_viewer = self.profile.as_ref().is_some_and(|p| p.is_viewer);
        let entries = store.outbox(Some(self.account)).unwrap_or_default();
        entries
            .into_iter()
            .filter(|e| e.state == OutboxState::Failed)
            .filter_map(|entry| match serde_json::from_str::<Action>(&entry.action).ok()? {
                Action::Follow { login, on } if login.eq_ignore_ascii_case(&self.login) => {
                    let label = if on {
                        format!("Couldn't follow {}", self.login)
                    } else {
                        format!("Couldn't unfollow {}", self.login)
                    };
                    Some((entry, label))
                }
                Action::Me { change: sync::me::MeChange::Status(input) } if is_viewer => {
                    let label = if input.is_clear() { "Couldn't clear status" } else { "Couldn't set status" };
                    Some((entry, label.into()))
                }
                Action::Me { change: sync::me::MeChange::Profile(_) } if is_viewer => {
                    Some((entry, "Couldn't update profile".into()))
                }
                Action::Me {
                    change:
                        sync::me::MeChange::StarList(
                            sync::star_lists::StarListChange::Create { .. }
                            | sync::star_lists::StarListChange::Update { .. }
                            | sync::star_lists::StarListChange::Delete { .. },
                        ),
                } if is_viewer => Some((entry, "Couldn't update star list".into())),
                _ => None,
            })
            .collect()
    }

    fn nothing_yet(&self, cx: &mut Context<Self>) -> AnyElement {
        let hub = hub(cx).read(cx);
        let key = wants::profile(&self.login).key();
        let answered = hub.saved::<ProfileAnswer>(self.account, &wants::profile(&self.login)).is_some();
        let state = hub.engine.page_state(self.account, &key);
        let empty = if answered { "There is nobody with this name on GitHub." } else { "Nothing here yet." };
        let view = cx.weak_entity();
        let again = Rc::new(move |cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                this.ask(0, cx);
                cx.notify();
            });
        });
        state_box_outline(self.account, &state, empty, again, (6, 60.), cx)
    }
}

impl Focusable for ProfilePage {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.profile.is_some()
            && let Some(projects) = &self.projects
        {
            return projects.focus_handle(cx);
        }
        self.focus.clone()
    }
}

impl Page for ProfilePage {
    fn route(&self) -> Option<Route> {
        match &self.star_list_slug {
            Some(slug) => Some(Route::StarList { login: self.login.clone(), slug: slug.clone() }),
            None => Some(Route::Profile { login: self.login.clone(), tab: self.tab }),
        }
    }

    fn scroll_top(&self, _: &App) -> Option<Pixels> {
        Some(crate::bits::list_scroll_top(&self.list))
    }

    fn title(&self, _: &App) -> SharedString {
        if let Some(slug) = &self.star_list_slug {
            let matched = self
                .star_list_id
                .as_deref()
                .and_then(|id| self.star_lists.iter().find(|l| l.id == id))
                .or_else(|| self.star_lists.iter().find(|l| l.slug.eq_ignore_ascii_case(slug)));
            if let Some(list) = matched {
                return list.name.clone().into();
            }
            return slug.clone().into();
        }
        match &self.profile {
            Some(profile) if profile.shown_name() != self.login => {
                format!("{} ({})", self.login, profile.shown_name()).into()
            }
            _ => self.login.clone().into(),
        }
    }

    fn icon(&self, cx: &App) -> (Octicon, u32) {
        let icon = if self.is_org() { Octicon::Organization } else { Octicon::Person };
        (icon, cx.palette().fg_muted)
    }

    fn picture(&self, _: &App) -> Option<(u64, String, bool)> {
        self.profile.as_ref().map(|p| (self.account, p.avatar_url.clone(), p.is_org()))
    }

    fn ask_before_closing(&self, window: &mut Window, cx: &mut Context<Self>, close: CloseTab) -> bool {
        if !self.editing.as_ref().is_some_and(|e| e.read(cx).is_dirty(cx)) {
            return false;
        }
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let close = close.clone();
            dialog
                .title("Discard profile changes?")
                .description("Your unsaved changes to your profile will be lost.")
                .show_cancel(true)
                .ok_text("Discard")
                .on_ok(move |_, window, cx| {
                    close(window, cx);
                    true
                })
        });
        true
    }
}

impl Render for ProfilePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let page = div()
            .id("profile")
            .key_context("Profile")
            .track_focus(&self.focus)
            .size_full()
            .bg(color(p.bg_default))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                this.ask(0, cx);
                hub(cx).read(cx).engine.refresh_images(this.account);
                if let Some(people) = &this.org_people {
                    people.read(cx).refresh(0, cx);
                }
                if let Some(teams) = &this.org_teams {
                    teams.read(cx).refresh(0, cx);
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Filter, window, cx| {
                if let Some(people) = this.org_people.clone() {
                    people.update(cx, |people, cx| people.focus_words(window, cx));
                }
                if let Some(teams) = this.org_teams.clone() {
                    teams.update(cx, |teams, cx| teams.focus_words(window, cx));
                }
                if this.has_filter() {
                    this.filter.read(cx).focus_handle(cx).focus(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Leave, window, cx| {
                if let Some(editor) = &this.editing {
                    if !editor.read(cx).is_dirty(cx) {
                        this.editing = None;
                        this.focus.clone().focus(window, cx);
                        cx.notify();
                    }
                    return;
                }
                this.focus.clone().focus(window, cx);
            }));
        let Some(profile) = self.profile.clone() else {
            return page.flex().flex_col().child(self.nothing_yet(cx));
        };
        // The same sizes as github.com by default, or wider when configured in settings.
        let avail = (f32::from(window.viewport_size().width) - 64.).max(320.);
        let whole = match crate::bits::page_max_width_for(hub(cx).read(cx).settings.view.width) {
            Some(max) => avail.min(max),
            None => avail,
        };
        let org = profile.is_org();
        let side = if org { self.tab == ProfileTab::Overview && whole > 900. } else { whole > 640. };
        let width = if side { whole - SIDE - 24. } else { whole };
        let view = cx.entity();
        let rows = list(self.list.clone(), move |i, window, cx| {
            view.update(cx, |this, cx| div().w(px(width)).child(this.row(i, width, window, cx)).into_any_element())
        })
        .size_full();
        let view = cx.entity();
        let between: TextBetween = Rc::new(move |from, to, cx| {
            let this = view.read(cx);
            text_between(from, to, cx, |b| {
                let draw = Draw::new(this.account, 2, &this.folds, Rc::new(|_, _, _| {}), 0.).document();
                Some((draw.at(b as usize, b), this.readme.get(b as usize)?))
            })
        });
        let rows = keep_selection(format!("profile {}", self.login), between, rows);
        let main = if self.tab == ProfileTab::Packages {
            let packages = self.packages.get_or_insert_with(|| {
                cx.new(|cx| crate::PackageList::new(self.account, self.login.clone(), None, Some(org), window, cx))
            });
            vstack(0.).w(px(width)).flex_none().h_full().min_h_0().pt(px(24.)).child(packages.clone())
        } else if org && self.tab == ProfileTab::People {
            let people = self
                .org_people
                .get_or_insert_with(|| cx.new(|cx| OrgPeople::new(self.account, self.login.clone(), window, cx)));
            vstack(0.).w(px(width)).flex_none().h_full().min_h_0().child(people.clone())
        } else if org && self.tab == ProfileTab::Teams {
            let teams = self
                .org_teams
                .get_or_insert_with(|| cx.new(|cx| OrgTeams::new(self.account, self.login.clone(), window, cx)));
            vstack(0.).w(px(width)).flex_none().h_full().min_h_0().child(teams.clone())
        } else if let Some(projects) = &self.projects {
            vstack(0.).w(px(width)).flex_none().h_full().min_h_0().pt(px(24.)).child(projects.clone())
        } else {
            let list_head = self.star_list_slug.as_deref().map(|slug| {
                let matched = self
                    .star_list_id
                    .as_deref()
                    .and_then(|id| self.star_lists.iter().find(|l| l.id == id))
                    .or_else(|| self.star_lists.iter().find(|l| l.slug.eq_ignore_ascii_case(slug)));
                star_lists::detail_header(self.account, &self.login, profile.is_viewer, matched, slug, cx)
            });
            vstack(0.)
                .w(px(width))
                .flex_none()
                .h_full()
                .min_h_0()
                .children(list_head)
                .when(self.tab != ProfileTab::Overview, |d| d.child(self.list_bar(cx)))
                .child(match self.empty_list(cx) {
                    Some(empty) => empty,
                    None => div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .when(self.tab == ProfileTab::Overview && !org, |d| d.pt(px(24.)))
                        .child(rows)
                        .into_any_element(),
                })
        };
        let shows_list = self.tab != ProfileTab::Packages
            && !(org && matches!(self.tab, ProfileTab::People | ProfileTab::Teams))
            && self.projects.is_none()
            && self.empty_list(cx).is_none();
        let refused_strip = refused::banners(&self.refused_changes(cx), cx)
            .map(|strip| div().flex_none().w(px(whole)).pt(px(16.)).child(strip));
        let body = div()
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .w(px(whole))
                    .h_full()
                    .flex()
                    .gap(px(24.))
                    .when(org && self.tab == ProfileTab::Overview, |d| d.pt(px(20.)))
                    .when(side && !org, |d| d.child(self.side(&profile, cx)))
                    .child(main)
                    .when(side && org, |d| d.child(self.org_side(&profile, cx))),
            )
            // The list lives inside the centered column, so the scrollbar needs the full-width
            // overlay's bounds to sit at the window edge instead of floating over the content.
            .when(shows_list, |d| {
                d.child(div().absolute().inset_0().child(Scrollbar::vertical(&self.list).viewport_from_layout()))
            });
        page.flex()
            .flex_col()
            .items_center()
            .relative()
            .when(org, |d| {
                let head = div().w_full().flex().justify_center().border_b_1().border_color(color(p.border_muted));
                d.child(head.child(div().w(px(whole)).child(self.org_head(&profile, cx))))
            })
            .children(refused_strip)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use crate::code::testing;

    use super::*;

    #[gpui_kit::test]
    fn vertical_scrollbar_sits_at_window_right_edge_outside_centered_column(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let _github = testing::demo(dir.path(), cx);
        let handle = cx.open_window(size(px(1600.), px(600.)), |window, cx| {
            ProfilePage::new(1, "mona-dev".into(), ProfileTab::Overview, window, cx)
        });
        let mut vcx = VisualTestContext::from_window(handle.into(), cx);
        testing::until(&mut vcx, "profile overview loaded", |cx| {
            handle
                .read_with(cx, |page, _| {
                    page.profile.is_some()
                        && page.calendar_data.is_some()
                        && page.months.first().and_then(Option::as_ref).is_some()
                })
                .unwrap()
        });
        vcx.run_until_parked();

        // Confirm the list viewport ends well inside the 1600px window (centered column).
        let list_right = handle.read_with(&vcx, |page, _| page.list.viewport_bounds().right()).unwrap();
        assert!(list_right < px(1500.), "expected centered column inside 1600px window, got {list_right:?}");

        // Scroll slightly so the scrollbar becomes visible (default mode is Scrolling).
        vcx.simulate_event(ScrollEvent {
            position: point(list_right - px(100.), px(300.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-20.))),
            ..Default::default()
        });
        vcx.run_until_parked();

        let before = handle.read_with(&vcx, |page, _| page.list.scroll_px_offset_for_scrollbar().y).unwrap();
        // Click near the bottom of the scrollbar track at the window's right edge (x = 1594),
        // well past `list_right`. Only a viewport_from_layout scrollbar handles clicks here.
        let edge = point(px(1594.), px(520.));
        vcx.simulate_mouse_move(edge, None, Modifiers::none());
        vcx.simulate_mouse_down(edge, MouseButton::Left, Modifiers::none());
        vcx.simulate_mouse_up(edge, MouseButton::Left, Modifiers::none());
        vcx.run_until_parked();

        let after = handle.read_with(&vcx, |page, _| page.list.scroll_px_offset_for_scrollbar().y).unwrap();
        assert!(
            after < before,
            "clicking scrollbar at window right edge should scroll list: before={before:?} after={after:?}"
        );
    }

    #[gpui_kit::test]
    fn profile_readme_respects_show_collapsed_and_hide(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let github = testing::demo(dir.path(), cx);
        let (view, vcx) =
            cx.add_window_view(|window, cx| ProfilePage::new(1, "mona-dev".into(), ProfileTab::Overview, window, cx));
        testing::until(vcx, "profile readme loaded", |vcx| {
            view.read_with(vcx, |page, _| page.rows.contains(&Row::ReadmeHead) && !page.readme.is_empty())
        });
        assert!(view.read_with(vcx, |page, _| page.rows.iter().any(|r| matches!(r, Row::ReadmeBlock(_)))));

        // Collapsed keeps only the header row until expanded.
        vcx.update(|_, cx| {
            crate::hub(cx).clone().update(cx, |hub, cx| hub.set(&["profile", "readme"], "collapsed", cx))
        });
        vcx.run_until_parked();
        assert!(view.read_with(vcx, |page, _| page.rows.contains(&Row::ReadmeHead)));
        assert!(!view.read_with(vcx, |page, _| page.rows.iter().any(|r| matches!(r, Row::ReadmeBlock(_)))));

        view.update(vcx, |page, cx| page.toggle_readme(cx));
        vcx.run_until_parked();
        assert!(view.read_with(vcx, |page, _| page.rows.iter().any(|r| matches!(r, Row::ReadmeBlock(_)))));

        // Hide removes the README completely and skips fetching it on a fresh profile page.
        vcx.update(|_, cx| crate::hub(cx).clone().update(cx, |hub, cx| hub.set(&["profile", "readme"], "hide", cx)));
        vcx.run_until_parked();
        assert!(!view.read_with(vcx, |page, _| page.rows.contains(&Row::ReadmeHead)));

        github.clear_requests();
        let (hidden_view, hidden_vcx) =
            cx.add_window_view(|window, cx| ProfilePage::new(1, "mona-dev".into(), ProfileTab::Overview, window, cx));
        testing::until(hidden_vcx, "hidden profile loaded", |vcx| {
            hidden_view.read_with(vcx, |page, _| page.profile.is_some())
        });
        assert!(!hidden_view.read_with(hidden_vcx, |page, _| page.rows.contains(&Row::ReadmeHead)));
        assert!(
            !github.requests().iter().any(|r| r.path.contains("/readme")),
            "expected no profile README request when profile.readme = hide"
        );
    }

    #[gpui_kit::test]
    fn profile_contribution_graph_can_be_hidden(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let github = testing::demo(dir.path(), cx);
        let (view, vcx) =
            cx.add_window_view(|window, cx| ProfilePage::new(1, "mona-dev".into(), ProfileTab::Overview, window, cx));
        testing::until(vcx, "calendar loaded", |vcx| view.read_with(vcx, |p, _| p.rows.contains(&Row::Calendar)));

        vcx.update(|_, cx| crate::hub(cx).clone().update(cx, |hub, cx| hub.set(&["profile", "show_graph"], false, cx)));
        vcx.run_until_parked();
        assert!(!view.read_with(vcx, |p, _| p.rows.contains(&Row::Calendar)));
        assert!(!view.read_with(vcx, |p, _| p.rows.iter().any(|r| matches!(r, Row::Activity { .. }))));

        github.clear_requests();
        let (hidden_view, hidden_vcx) =
            cx.add_window_view(|window, cx| ProfilePage::new(1, "mona-dev".into(), ProfileTab::Overview, window, cx));
        testing::until(hidden_vcx, "profile loaded", |vcx| hidden_view.read_with(vcx, |p, _| p.profile.is_some()));
        assert!(!hidden_view.read_with(hidden_vcx, |p, _| p.rows.contains(&Row::Calendar)));
        assert!(
            !github.requests().iter().any(|r| r.body.contains("Calendar") || r.body.contains("Activity")),
            "expected no calendar/activity requests when profile.show_graph = false"
        );
    }
}
