//! The row below the header that says where in a repository or profile the page is, and gets
//! to the rest of it. The same tabs as on github.com, in the same order.

use github::profile::ProfileAnswer;
use gpui_kit::{prelude::*, *};
use sync::profile as wants;
use ui::{ActiveLook, Octicon, color, octicon};

use crate::{
    Place, Route,
    bits::{counter, hstack, link_menu},
    hub,
    route::{ProfileTab, Section},
};

struct Item {
    icon: Octicon,
    label: &'static str,
    count: Option<u64>,
    active: bool,
    route: Route,
}

impl Item {
    fn draw(self, account: u64, cx: &App) -> AnyElement {
        let p = cx.palette();
        let Self { icon, label, count, active, route } = self;
        // The underline sits on the border of the bar, as wide as what it is under.
        let link_route = route.clone();
        let group = SharedString::from(format!("nav-{label}"));
        let pill_id = SharedString::from(format!("nav-pill-{label}"));
        link_menu(
            div()
                .id(label)
                .group(group.clone())
                .role(Role::Tab)
                .aria_label(label)
                .aria_selected(active)
                .relative()
                .flex_none()
                .h_full()
                .flex()
                .items_center()
                .cursor_pointer()
                .child(
                    hstack(8.)
                        .id(pill_id)
                        .h(px(32.))
                        .px(px(8.))
                        .rounded(px(6.))
                        .text_size(px(14.))
                        .group_hover(group, |s| s.bg(color(p.control_transparent_bg_hover)))
                        .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(octicon(icon, p.fg_muted))
                        .child(label)
                        .children(count.filter(|n| *n > 0).map(|n| counter(crate::code::format_count(n), p))),
                )
                .when(active, |d| {
                    let line = div().absolute().left_0().right_0().bottom(px(-1.)).h(px(2.)).rounded_full();
                    d.child(line.bg(color(p.underline_nav_border_active)))
                }),
            account,
            link_route,
        )
        .on_click(move |e, _, cx| {
            let (route, background) = (route.clone(), e.modifiers().secondary(cx));
            hub(cx).clone().update(cx, |hub, cx| hub.open(account, route, background, cx));
        })
        .into_any_element()
    }
}

fn repo_items(account: u64, repo: &str, at: Section, cx: &App) -> Vec<Item> {
    let head = hub(cx).read(cx).repo_head(account, repo);
    let count = |n: fn(&github::profile::RepoHead) -> u64| head.as_ref().map(n);
    let item = |icon, label, count, section, route| Item { icon, label, count, active: at == section, route };
    let mut items = vec![item(Octicon::Code, "Code", None, Section::Code, Route::Repo(repo.into()))];
    if head.as_ref().is_none_or(|h| h.has_issues_enabled) {
        let issues = count(|h| h.issues.total_count);
        items.push(item(Octicon::IssueOpened, "Issues", issues, Section::Issues, Route::list_of(repo, false)));
    }
    let pulls = count(|h| h.pull_requests.total_count);
    items.push(item(Octicon::GitPullRequest, "Pull requests", pulls, Section::Pulls, Route::list_of(repo, true)));
    if at == Section::Discussions || head.as_ref().is_none_or(|h| h.has_discussions_enabled) {
        let talks = count(|h| h.discussions.total_count);
        let route = Route::discussions(repo);
        items.push(item(Octicon::CommentDiscussion, "Discussions", talks, Section::Discussions, route));
    }
    let actions = Route::Actions { repo: repo.into(), workflow: String::new(), query: String::new() };
    items.push(item(Octicon::Play, "Actions", None, Section::Actions, actions));
    if head.as_ref().is_none_or(|h| h.has_projects_enabled) {
        let projects = Route::Projects { repo: repo.into(), closed: false, words: String::new() };
        items.push(item(Octicon::Table, "Projects", None, Section::Projects, projects));
    }
    if at == Section::Wiki || head.as_ref().is_none_or(|h| h.has_wiki_enabled) {
        let wiki = Route::Wiki { repo: repo.into(), page: String::new(), rev: None };
        items.push(item(Octicon::Book, "Wiki", None, Section::Wiki, wiki));
    }
    items.push(item(Octicon::Graph, "Insights", None, Section::Insights, Route::insights(repo, Default::default())));
    items.push(item(Octicon::Shield, "Security", None, Section::Security, Route::security(repo, Default::default())));
    // Asked for beside the rest, because it may not be there.
    let copilot = hub(cx).read(cx).saved::<serde_json::Value>(account, &sync::agents::copilot(repo));
    if at == Section::Agents || copilot.is_some_and(|answer| sync::agents::has_copilot(&answer)) {
        let agents = Route::Agents { repo: Some(repo.into()) };
        items.push(item(Octicon::Agent, "Agents", None, Section::Agents, agents));
    }
    let meta = hub(cx).read(cx).saved::<github::models::Repository>(account, &sync::code::repository(repo));
    if at == Section::Settings || meta.is_some_and(|meta| meta.permissions.admin) {
        let settings = Route::RepoSettings { repo: repo.into(), page: Default::default() };
        items.push(item(Octicon::Gear, "Settings", None, Section::Settings, settings));
    }
    items
}

fn profile_items(account: u64, login: &str, at: ProfileTab, cx: &App) -> Vec<Item> {
    let saved = hub(cx).read(cx).saved::<ProfileAnswer>(account, &wants::profile(login));
    let profile = saved.as_ref().and_then(|a| a.repository_owner.as_ref());
    let item = |icon, label, count, tab| Item {
        icon,
        label,
        count,
        active: at == tab
            || (tab == ProfileTab::Overview && matches!(at, ProfileTab::Followers | ProfileTab::Following)),
        route: Route::Profile { login: login.into(), tab },
    };
    let repos = profile.map(|p| p.repositories.total_count);
    let mut items = vec![
        item(Octicon::Book, "Overview", None, ProfileTab::Overview),
        item(Octicon::Repo, "Repositories", repos, ProfileTab::Repositories),
        item(Octicon::Table, "Projects", None, ProfileTab::Projects),
        item(Octicon::Package, "Packages", None, ProfileTab::Packages),
    ];
    // Only an organization has these two, also while its profile is still on its way.
    if matches!(at, ProfileTab::People | ProfileTab::Teams) || profile.is_some_and(|p| p.is_org()) {
        let people = profile.map(|p| p.members_with_role.total_count);
        items.push(item(Octicon::Person, "People", people, ProfileTab::People));
        items.push(item(Octicon::People, "Teams", None, ProfileTab::Teams));
    } else {
        let stars = profile.map(|p| p.starred_repositories.total_count);
        items.push(item(Octicon::Star, "Stars", stars, ProfileTab::Stars));
    }
    items
}

/// The tabs for a page in a repository or profile. Other pages have none.
pub fn page_nav(place: &Place, cx: &App) -> Option<AnyElement> {
    let items = match (&place.route, place.route.section()) {
        (Route::Profile { login, tab }, _) => profile_items(place.account, login, *tab, cx),
        (Route::Team { org, .. }, _) => profile_items(place.account, org, ProfileTab::Teams, cx),
        (Route::StarList { login, .. }, _) => profile_items(place.account, login, ProfileTab::Stars, cx),
        (_, Some((repo, section))) => repo_items(place.account, &repo, section, cx),
        _ => return None,
    };
    let row = ui::guards_horizontal_scroll(
        hstack(8.)
            .id("page-nav")
            .role(Role::TabList)
            .w_full()
            .h(px(44.))
            .flex_none()
            .px(px(16.))
            .overflow_x_scroll()
            .restrict_scroll_to_axis(),
    );
    Some(row.children(items.into_iter().map(|i| i.draw(place.account, cx))).into_any_element())
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use std::cell::Cell;
    use std::rc::Rc;

    use crate::code::testing;

    use super::*;

    struct Bar {
        place: Place,
        renders: Rc<Cell<usize>>,
    }

    impl Render for Bar {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.renders.set(self.renders.get() + 1);
            div().size_full().flex().flex_col().children(page_nav(&self.place, cx))
        }
    }

    #[gpui_kit::test]
    fn hovering_a_nav_tab_redraws_the_view_from_anywhere_in_the_tab(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let _github = testing::demo(dir.path(), cx);
        let renders = Rc::new(Cell::new(0));
        let place = Place { account: 1, route: Route::Repo("acme/rocket".into()) };
        let (_, vcx) = cx.add_window_view({
            let renders = renders.clone();
            move |_, _| Bar { place: place.clone(), renders }
        });
        vcx.run_until_parked();

        // Point into the top margin of the first tab ("Code") — outside the 32px inner pill
        // but inside the 44px tab hit area. The keyed pill's group_hover must trigger a redraw.
        let before = renders.get();
        vcx.simulate_mouse_move(point(px(40.), px(2.)), None, Modifiers::none());
        vcx.run_until_parked();
        let after_enter = renders.get();
        assert!(after_enter > before, "entering nav tab should trigger hover redraw");

        // Moving away clears hover and triggers a redraw.
        vcx.simulate_mouse_move(point(px(40.), px(100.)), None, Modifiers::none());
        vcx.run_until_parked();
        assert!(renders.get() > after_enter, "leaving nav tab should trigger hover redraw");
    }
}
