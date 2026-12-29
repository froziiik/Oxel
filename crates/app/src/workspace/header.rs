//! The bar above every page, with everything where github.com has it: menu, mark, where you
//! are, search, and what's new. Below it, the tabs of a repository or profile.

use gpui_kit::{prelude::*, *};
use sync::Health;
use ui::{
    ActiveLook, Button, ButtonVariants, DropdownMenu, Octicon, Tooltip, WindowExt, color, emblem, menu_item, octicon,
};
use views::{How, ProfileTab, Route, avatar, hub, repos::setup::choose_folder};

use super::{AddAccount, NewTab, OpenSettings, ToggleMenu, Workspace};
use crate::palette::CreateKind;

fn refresh_time(place: &views::Place, account: u64, inbox: Option<u64>, page: Option<u64>) -> Option<u64> {
    if place.route == Route::Inbox { inbox } else { page.filter(|_| place.account == account) }
}

fn open(how: How, account: u64, route: Route, cx: &mut App) {
    hub(cx).clone().update(cx, |hub, cx| hub.open_as(how, account, route, cx));
}

fn set_scope(scope: Option<u64>, cx: &mut App) {
    hub(cx).clone().update(cx, |hub, cx| {
        hub.scope = scope;
        cx.emit(store::Change::Accounts);
    });
}

fn confirm_sign_out(account: u64, login: &str, window: &mut Window, cx: &mut App) {
    let title = format!("Sign out of {login}?");
    window.open_alert_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title.clone())
            .description(ui::mac!(
                "This deletes what Oxel saved for this account on this Mac. Drafts stay. Nothing changes on GitHub."
            ))
            .show_cancel(true)
            .ok_text("Sign out")
            .on_ok(move |_, _, cx| {
                hub(cx).read(cx).engine.clone().sign_out(account);
                true
            })
    });
}

/// "14:05" in local time, with the day if it wasn't today.
fn clock(unix: i64) -> String {
    let full = ui::time::full_unix(unix);
    let today = ui::time::full_unix(ui::time::now());
    match (full.split_once(", "), today.split_once(", ")) {
        (Some((day, clock)), Some((now, _))) if day == now => clock.into(),
        _ => full,
    }
}

/// An outlined square button, as at the top right of github.com.
fn square(id: &'static str, icon: Octicon, tip: &'static str, cx: &App) -> Stateful<Div> {
    let p = cx.palette();
    div()
        .id(id)
        .role(Role::Link)
        .aria_label(tip)
        .relative()
        .size(px(32.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_color(color(p.border_default))
        .cursor_pointer()
        .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
        .child(octicon(icon, p.fg_muted))
}

impl Workspace {
    /// One line about the connection, only when there is something to say.
    fn trouble(&self, cx: &App) -> Option<(Octicon, u32, String)> {
        let p = cx.palette();
        let hub = hub(cx).read(cx);
        hub.accounts.iter().find_map(|a| {
            let status = hub.engine.status(a.id);
            let text = match status.health {
                Health::Starting | Health::Fine => return None,
                Health::Offline => {
                    let since = status.offline_since.map(|at| at as i64).unwrap_or_else(ui::time::now);
                    // From when the page is that is on screen, if it's from before the connection broke.
                    let place = &self.tabs[self.active].place;
                    let at = refresh_time(place, a.id, status.synced_at, self.offline_page_time);
                    let mut text = match ui::time::now() - since {
                        ..60 => "Offline. Showing what's saved".into(),
                        _ => format!("Offline since {}", clock(since)),
                    };
                    if let Some(at) = at.filter(|at| *at > 0) {
                        let now = ui::time::now();
                        let at = i64::try_from(at).unwrap_or(now).min(now);
                        text += &format!(" · refreshed {} ({})", ui::time::relative_unix(at, now), clock(at));
                    }
                    return Some((Octicon::CloudOffline, p.fg_muted, text));
                }
                Health::RateLimited { until } => {
                    let minutes = until.saturating_sub(store::now()).div_ceil(60);
                    format!("GitHub's hourly limit is used up. Back in {minutes} min")
                }
                Health::SignedOut => format!("{} is signed out. Sign in again from the account menu", a.login),
                Health::StillSignedIn(why) => format!("Couldn't sign out of {}: {why}", a.login),
                Health::Trouble(why) => format!("Couldn't sync: {why}"),
            };
            Some((Octicon::Alert, p.fg_attention, text))
        })
    }

    fn link(
        &self,
        id: &'static str,
        icon: Octicon,
        tip: &'static str,
        route: Route,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let link_route = route.clone();
        let account = self.tabs[self.active].place.account;
        let button = square(id, icon, tip, cx).tooltip(move |window, cx| Tooltip::new(tip).build(window, cx));
        views::link_menu(button, account, link_route).on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
            this.go(route.clone(), e.modifiers().secondary(cx), window, cx);
        }))
    }

    /// `owner / repository`, or the name of the page.
    fn crumbs(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let tab = &self.tabs[self.active];
        let account = tab.place.account;
        let crumb = |id: &'static str, text: String, route: Route, last: bool, cx: &mut Context<Self>| {
            let menu_route = route.clone();
            views::link_menu(
                div()
                    .id(id)
                    .role(Role::Link)
                    .aria_label(text.clone())
                    .min_w_0()
                    .px(px(6.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .truncate()
                    .cursor_pointer()
                    .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                    .when(last, |d| d.font_weight(FontWeight::SEMIBOLD)),
                account,
                menu_route,
            )
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                let place = views::Place { account: this.tabs[this.active].place.account, route: route.clone() };
                let how = if e.modifiers().secondary(cx) { How::Background } else { How::Here };
                this.open(place, how, window, cx);
            }))
            .child(text)
        };
        let row = div().flex().items_center().min_w_0().text_size(px(14.));
        if let Some((repo, _)) = tab.place.route.section() {
            let (owner, name) = repo.split_once('/').unwrap_or(("", &repo));
            let (owner, name) = (owner.to_string(), name.to_string());
            return row
                .child(crumb("owner", owner.clone(), Route::profile(owner), false, cx))
                .child(div().flex_none().text_color(color(p.fg_muted)).child("/"))
                .child(crumb("repo", name, Route::Repo(repo), true, cx))
                .into_any_element();
        }
        if let Route::Project { owner, number, .. } = &tab.place.route {
            let owner = owner.clone();
            let title = tab.page.as_ref().map_or_else(|| format!("#{number}").into(), |page| page.heading(cx));
            let slash = || div().flex_none().text_color(color(p.fg_muted)).child("/");
            return row
                .child(crumb("owner", owner.clone(), Route::profile(owner.clone()), false, cx))
                .child(slash())
                .child(crumb(
                    "projects",
                    "Projects".into(),
                    Route::Profile { login: owner, tab: ProfileTab::Projects },
                    false,
                    cx,
                ))
                .child(slash())
                .child(div().min_w_0().px(px(6.)).truncate().font_weight(FontWeight::SEMIBOLD).child(title))
                .into_any_element();
        }
        let text = match (&tab.place.route, &tab.page) {
            (Route::Profile { login, .. } | Route::StarList { login, .. }, _) => login.clone().into(),
            (_, Some(page)) => page.heading(cx),
            (route, None) => route.title().into(),
        };
        row.child(div().px(px(6.)).truncate().font_weight(FontWeight::SEMIBOLD).child(text)).into_any_element()
    }

    /// What `+` offers. In a repository, it means that one.
    fn create_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = cx.palette();
        let place = self.tabs[self.active].place.clone();
        let repo = place.route.section().map(|(repo, _)| repo);
        let view = cx.weak_entity();
        Button::new("create")
            .accessibility_label("Create new…")
            .ghost()
            .border_1()
            .border_color(color(p.border_default))
            .h(px(32.))
            .px(px(8.))
            .child(octicon(Octicon::Plus, p.fg_muted))
            .child(octicon(Octicon::TriangleDown, p.fg_muted).size(px(12.)))
            .dropdown_menu(move |menu, _, _| {
                let make = |label: &'static str, icon, kind: CreateKind| {
                    let (view, repo, account) = (view.clone(), repo.clone(), place.account);
                    menu_item(label, icon).on_click(move |_, window, cx| {
                        let Some(repo) = repo.clone() else {
                            let _ = view.update(cx, |this, cx| this.choose_repo(kind, window, cx));
                            return;
                        };
                        open(How::Here, account, kind.route(repo), cx);
                    })
                };
                menu.min_w(px(220.))
                    .item(make("New issue", Octicon::IssueOpened, CreateKind::Issue))
                    .item(make("New pull request", Octicon::GitPullRequest, CreateKind::Pull))
                    .separator()
                    .item(menu_item("New repository", Octicon::Repo).on_click(move |_, _, cx| {
                        open(How::Here, place.account, Route::NewRepo { template: None }, cx);
                    }))
                    .item(
                        menu_item("Import a repository", Octicon::RepoPush)
                            .on_click(move |_, _, cx| open(How::Here, place.account, Route::Import, cx)),
                    )
                    .item(
                        menu_item("Publish a folder…", Octicon::FileDirectory)
                            .on_click(move |_, _, cx| choose_folder(place.account, None, cx)),
                    )
                    .item(
                        menu_item("Clone a repository…", Octicon::RepoClone)
                            .on_click(|_, _, cx| open(How::Tab, 0, Route::Clones, cx)),
                    )
                    .separator()
                    .item(menu_item("New tab", Octicon::Plus).action(Box::new(NewTab)))
            })
    }

    fn account_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let hub_ref = hub(cx).read(cx);
        let (scope, accounts, main) = (hub_ref.scope, hub_ref.accounts.clone(), hub_ref.main_account().cloned());
        let picture = match &main {
            Some(a) => avatar(a.id, &a.avatar_url, 32., cx),
            None => div().size(px(32.)).into_any_element(),
        };
        let (account, login) = main.map(|a| (a.id, a.login)).unwrap_or_default();
        let status = (!login.is_empty()).then(|| views::active_status(account, &login, cx)).flatten();
        Button::new("account")
            .accessibility_label(format!("Account: {login}"))
            .ghost()
            .size(px(32.))
            .p_0()
            .rounded(px(999.))
            .child(picture)
            .dropdown_menu(move |menu, _, _| {
                let to = |label: &'static str, icon, tab| {
                    let route = Route::Profile { login: login.clone(), tab };
                    menu_item(label, icon).on_click(move |_, _, cx| open(How::Here, account, route.clone(), cx))
                };
                let status_login = login.clone();
                let status_item = match &status {
                    Some(st) => {
                        let emoji = st.emoji();
                        let msg = st.message.as_deref().map(str::trim).filter(|m| !m.is_empty());
                        let text = match (!emoji.is_empty(), msg, st.indicates_limited_availability) {
                            (true, Some(msg), _) => format!("{emoji} {msg}"),
                            (true, None, true) => format!("{emoji} Busy"),
                            (true, None, false) => emoji.clone(),
                            (false, Some(msg), _) => msg.to_string(),
                            (false, None, true) => "Busy".to_string(),
                            (false, None, false) => "Set status".to_string(),
                        };
                        let icon = emoji.is_empty().then_some(Octicon::Smiley);
                        menu_item(text, icon)
                    }
                    None => menu_item("Set status", Octicon::Smiley),
                };
                let status_item = status_item
                    .on_click(move |_, window, cx| views::open_status_dialog(account, &status_login, window, cx));
                let mut menu = menu
                    .min_w(px(260.))
                    .label(login.clone())
                    .item(status_item)
                    .separator()
                    .item(to("Your profile", Octicon::Person, ProfileTab::Overview))
                    .item(to("Your repositories", Octicon::Repo, ProfileTab::Repositories))
                    .item(to("Your stars", Octicon::Star, ProfileTab::Stars))
                    .item(
                        menu_item("Local repositories", Octicon::DeviceDesktop)
                            .on_click(|_, _, cx| open(How::Tab, 0, Route::Clones, cx)),
                    )
                    .separator()
                    .item(menu_item("Settings", Octicon::Gear).action(Box::new(OpenSettings)))
                    .separator();
                if accounts.len() > 1 {
                    let all = menu_item("All accounts", scope.is_none().then_some(Octicon::Check));
                    menu = menu.label("Switch account").item(all.on_click(|_, _, cx| set_scope(None, cx)));
                    for a in &accounts {
                        let id = a.id;
                        let item = menu_item(a.login.clone(), (scope == Some(id)).then_some(Octicon::Check));
                        menu = menu.item(item.on_click(move |_, _, cx| set_scope(Some(id), cx)));
                    }
                }
                menu = menu.item(menu_item("Add account…", Octicon::PersonAdd).action(Box::new(AddAccount)));
                for a in &accounts {
                    let (id, login) = (a.id, a.login.clone());
                    let label =
                        if accounts.len() > 1 { format!("Sign out of {login}…") } else { "Sign out…".into() };
                    menu = menu.item(
                        menu_item(label, Octicon::SignOut)
                            .on_click(move |_, window, cx| confirm_sign_out(id, &login, window, cx)),
                    );
                }
                menu
            })
    }

    pub(super) fn crash_bar(&self, cx: &Context<Self>) -> Div {
        div()
            .h(px(48.))
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child("Oxel closed unexpectedly last time.")
            .child(Button::new("see-crash").small().label("See the report").on_click(cx.listener(
                |this, _, window, cx| {
                    this.see_report(window, cx);
                },
            )))
            .child(Button::new("dismiss-crash").small().label("Dismiss").on_click(cx.listener(|this, _, _, cx| {
                this.crash_notice = false;
                cx.notify();
            })))
    }

    pub(super) fn header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = cx.palette();
        let wide = window.viewport_size().width > px(960.);
        let trouble = self.trouble(cx).map(|(icon, tint, text)| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(color(p.fg_muted))
                .child(octicon(icon, tint))
                .child(text)
        });
        let held = (self.held > 0).then(|| {
            let label = if self.held == 1 { "1 to send".into() } else { format!("{} to send", self.held) };
            Button::new("held")
                .small()
                .icon(Octicon::Clock)
                .label(label)
                .tooltip("Written offline. Waits for your OK")
                .on_click(cx.listener(|this, _, window, cx| this.go(Route::Waiting, false, window, cx)))
        });
        let on_the_way = views::releases::on_the_way(cx);
        let update = views::updates::button("update", cx);
        let search = ui::guard_menu_trigger(
            div()
                .id("search")
                .role(Role::Button)
                .aria_label("Search or jump to")
                .w(px(if wide { 280. } else { 160. }))
                .h(px(32.))
                .px(px(8.))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(color(p.border_default))
                .text_color(color(p.fg_muted))
                .cursor_pointer()
                .hover(|s| s.border_color(color(p.border_emphasis)))
                .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                    if !ui::take_closed_trigger(e, window, cx) {
                        this.toggle_palette(window, cx);
                    }
                })),
            self.palette.is_some(),
        )
        .child(octicon(Octicon::Search, p.fg_muted))
        .child(div().flex_1().min_w_0().truncate().child(if wide { "Search or jump to…" } else { "Search…" }))
        .children(
            views::keys::shortcut_for("oxel::TogglePalette", cx).map(|keys| div().text_size(px(12.)).child(keys)),
        );
        let unread = self.unread(cx);
        // The blue dot of github.com. It isn't part of the button, or its border would be drawn
        // over the dot.
        let dot = div().absolute().top(px(-4.)).right(px(-4.)).size(px(12.)).rounded_full().bg(color(p.bg_inset));
        let dot = dot.flex().items_center().justify_center();
        let dot = dot.child(div().size(px(8.)).rounded_full().bg(color(p.bg_accent_emphasis)));
        let inbox = div().relative().flex_none().child(self.link("inbox", Octicon::Inbox, "Inbox", Route::Inbox, cx));
        let inbox = inbox.when(unread > 0, |d| d.child(dot));
        let menu = ui::guard_menu_trigger(square("menu", Octicon::ThreeBars, "Open menu", cx), self.menu.is_some())
            .on_click(cx.listener(|_, e: &ClickEvent, window, cx| {
                if !ui::take_closed_trigger(e, window, cx) {
                    window.dispatch_action(Box::new(ToggleMenu), cx);
                }
            }));
        let home_account = self.tabs[self.active].place.account;
        let home = views::link_menu(
            div()
                .id("home-link")
                .role(Role::Link)
                .aria_label("Home")
                .flex_none()
                .cursor_pointer()
                .hover(|s| s.opacity(0.8))
                .tooltip(|window, cx| Tooltip::new("Home").build(window, cx)),
            home_account,
            Route::Home,
        )
        .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
            this.go(Route::Home, e.modifiers().secondary(cx), window, cx);
        }))
        .child(emblem(32., cx));
        div()
            .h(px(48.))
            .flex_none()
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(menu)
            .child(home)
            .child(self.crumbs(cx))
            .child(div().flex_1())
            .children(trouble)
            .children(held)
            .children(on_the_way)
            .children(update)
            .child(search)
            .child(div().flex_none().w(px(1.)).h(px(20.)).mx(px(4.)).bg(color(p.border_default)))
            .child(self.create_menu(cx))
            .child(self.link("issues", Octicon::IssueOpened, "Your issues", Route::Issues(views::MY_ISSUES.into()), cx))
            .child(self.link(
                "pulls",
                Octicon::GitPullRequest,
                "Your pull requests",
                Route::Pulls(views::MY_PULLS.into()),
                cx,
            ))
            .child(inbox)
            .child(self.account_menu(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn shared_inbox_uses_the_offline_accounts_sync_time() {
        let inbox = super::super::first::inbox();
        assert_eq!(refresh_time(&inbox, 1, Some(12), Some(24)), Some(12));
        let page = views::Place { account: 2, route: Route::Home };
        assert_eq!(refresh_time(&page, 1, Some(12), Some(24)), None);
        assert_eq!(refresh_time(&page, 2, Some(12), Some(24)), Some(24));
    }
}
