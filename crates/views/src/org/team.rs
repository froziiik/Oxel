//! One team: who is in it, what it can reach, and the teams below it.

use std::rc::Rc;

use github::orgs::{Member, OrgAnswer, Team, TeamRepo};
use gpui_kit::{prelude::*, *};
use store::Change;
use sync::{PageState, Priority, orgs as wants, wants::my_teams as my_teams_want};
use ui::{ActiveLook, Octicon, Scrollbar, color, octicon, time};

use super::{FRESH, Paged, end_row, face_row, line, my_teams, permission_word, some, team_marks, team_text};
use crate::{
    Page, Route,
    bits::{counter, heading, hstack, leads_to, page_column, strong, tag, vstack},
    cards::{self, Subject},
    code::state_box,
    hub, picture,
    route::TeamTab,
};

pub struct TeamPage {
    account: u64,
    org: String,
    slug: String,
    tab: TeamTab,
    pub(super) team: Option<Team>,
    /// GitHub answered without a team.
    pub(super) hidden: bool,
    pub(super) members: Paged<Member>,
    pub(super) repos: Paged<TeamRepo>,
    below: Paged<Team>,
    mine: Vec<String>,
    list: ListState,
    focus: FocusHandle,
}

impl TeamPage {
    pub fn new(account: u64, org: String, slug: String, tab: TeamTab, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&hub(cx).clone(), |this, _, change: &Change, cx| match change {
            Change::Page(account, key) if *account == this.account && this.owns(key) => this.reload(cx),
            Change::Image(_) | Change::Status(..) => cx.notify(),
            _ => {}
        })
        .detach();
        let at = (org.clone(), slug.clone());
        let members = Paged::new(
            account,
            |a| a.team().map(|t| &t.members),
            move |after| wants::team_members(&at.0, &at.1, after),
        );
        let at = (org.clone(), slug.clone());
        let repos = Paged::new(
            account,
            |a| a.team().map(|t| &t.repositories),
            move |after| wants::team_repositories(&at.0, &at.1, after),
        );
        let at = (org.clone(), slug.clone());
        let below = Paged::new(
            account,
            |a| a.team().map(|t| &t.child_teams),
            move |after| wants::child_teams(&at.0, &at.1, after),
        );
        let mut this = Self {
            account,
            org,
            slug,
            tab,
            team: None,
            hidden: false,
            members,
            repos,
            below,
            mine: vec![],
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            focus: cx.focus_handle(),
        };
        this.ask(FRESH, cx);
        this.reload(cx);
        this
    }

    fn ask(&self, max_age: u64, cx: &App) {
        let engine = &hub(cx).read(cx).engine;
        engine.want(self.account, wants::team(&self.org, &self.slug), Priority::Now, max_age);
        engine.want(self.account, my_teams_want(), Priority::Now, max_age);
        // For the counts in the tabs above the page.
        engine.want(self.account, sync::profile::profile(&self.org), Priority::Now, max_age);
        match self.tab {
            TeamTab::Members => self.members.ask(max_age, cx),
            TeamTab::Repositories => self.repos.ask(max_age, cx),
            TeamTab::Teams => self.below.ask(max_age, cx),
        }
    }

    fn owns(&self, key: &str) -> bool {
        key == wants::team(&self.org, &self.slug).key()
            || key.split('#').next() == Some(my_teams_want().key().as_str())
            || self.members.owns(key)
            || self.repos.owns(key)
            || self.below.owns(key)
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let saved = hub(cx).read(cx).saved::<OrgAnswer>(self.account, &wants::team(&self.org, &self.slug));
        self.hidden = saved.as_ref().is_some_and(|a| a.team().is_none());
        self.team = saved.and_then(|a| a.team().cloned());
        self.mine = my_teams(self.account, &self.org, cx);
        self.members.read(cx);
        self.repos.read(cx);
        self.below.read(cx);
        self.arrange(cx);
    }

    /// How many rows the tab has, whether more are coming, and whether the first ones are here.
    fn shape(&self) -> (usize, bool, bool) {
        match self.tab {
            TeamTab::Members => (self.members.items.len(), self.members.next.is_some(), self.members.loaded),
            TeamTab::Repositories => (self.repos.items.len(), self.repos.next.is_some(), self.repos.loaded),
            TeamTab::Teams => (self.below.items.len(), self.below.next.is_some(), self.below.loaded),
        }
    }

    fn state(&self, cx: &App) -> PageState {
        match self.tab {
            TeamTab::Members => self.members.state(cx),
            TeamTab::Repositories => self.repos.state(cx),
            TeamTab::Teams => self.below.state(cx),
        }
    }

    fn arrange(&mut self, cx: &mut Context<Self>) {
        let (rows, more, _) = self.shape();
        let count = rows + usize::from(more);
        if count != self.list.item_count() {
            self.list.splice(0..self.list.item_count(), count);
        }
        self.list.remeasure();
        cx.notify();
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        let asked = match self.tab {
            TeamTab::Members => self.members.more(cx),
            TeamTab::Repositories => self.repos.more(cx),
            TeamTab::Teams => self.below.more(cx),
        };
        if asked {
            self.arrange(cx);
        }
    }

    fn row(&mut self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        if i >= self.shape().0 {
            let view = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = view.update(cx, |this, cx| this.load_more(cx));
            });
            return end_row(self.account, &self.state(cx), cx);
        }
        match self.tab {
            TeamTab::Members => {
                let member = &self.members.items[i];
                let keeper = member.role.as_deref() == Some("MAINTAINER");
                let end = keeper.then(|| tag("Maintainer", p.fg_muted, p.border_default).into_any_element());
                face_row(self.account, ("member", i).into(), &member.node, end.into_iter().collect(), cx)
            }
            TeamTab::Repositories => {
                let TeamRepo { permission, node: repo } = &self.repos.items[i];
                let title = div()
                    .id(("repo", i))
                    .aria_label(repo.name_with_owner.clone())
                    .hover(|s| s.text_color(color(p.fg_link)))
                    .child(strong(repo.name_with_owner.clone()));
                let title = cards::pointed(
                    leads_to(title, self.account, Route::Repo(repo.name_with_owner.clone())),
                    self.account,
                    Subject::Repo { repo: repo.name_with_owner.clone() },
                );
                let small = || div().text_size(px(12.)).text_color(color(p.fg_muted));
                let when = Some(&repo.updated_at).filter(|t| !t.is_empty());
                line(cx)
                    .child(octicon(if repo.is_private { Octicon::Lock } else { Octicon::Repo }, p.fg_muted))
                    .child(
                        vstack(2.)
                            .flex_1()
                            .min_w_0()
                            .child(
                                hstack(8.)
                                    .child(title)
                                    .when(repo.is_private, |d| d.child(tag("Private", p.fg_muted, p.border_default)))
                                    .when(repo.is_archived, |d| {
                                        d.child(tag("Archived", p.fg_attention, p.border_default))
                                    }),
                            )
                            .children(some(&repo.description).map(|t| small().truncate().child(t))),
                    )
                    .children(when.map(|t| small().child(format!("Updated {}", time::ago(t, time::now())))))
                    .child(small().w(px(64.)).child(permission_word(permission).to_string()))
                    .into_any_element()
            }
            TeamTab::Teams => {
                let team = &self.below.items[i];
                let mine = self.mine.contains(&team.slug.to_lowercase());
                line(cx).child(team_text(self.account, &self.org, team, mine, cx)).into_any_element()
            }
        }
    }

    fn head(&self, team: &Team, cx: &App) -> Div {
        let p = cx.palette();
        let route = |tab| Route::Team { org: self.org.clone(), slug: self.slug.clone(), tab };
        let above = team.parent_team.as_ref().filter(|t| !t.slug.is_empty()).map(|above| {
            let name = if above.name.is_empty() { &above.slug } else { &above.name };
            let link = div().id("above").aria_label(name.clone()).text_color(color(p.fg_link)).child(name.clone());
            let route = Route::Team { org: self.org.clone(), slug: above.slug.clone(), tab: TeamTab::default() };
            hstack(4.).text_size(px(12.)).text_color(color(p.fg_muted)).child("Part of").child(cards::pointed(
                leads_to(link, self.account, route),
                self.account,
                Subject::Team { org: self.org.clone(), slug: above.slug.clone() },
            ))
        });
        let tabs = [
            (TeamTab::Members, "Members", team.members.total_count),
            (TeamTab::Repositories, "Repositories", team.repositories.total_count),
            (TeamTab::Teams, "Teams", team.child_teams.total_count),
        ];
        let tabs = tabs.map(|(tab, name, count)| {
            let here = tab == self.tab;
            let el = hstack(6.)
                .id(name)
                .role(Role::Tab)
                .aria_label(name)
                .aria_selected(here)
                .px(px(12.))
                .py(px(8.))
                .border_b_2()
                .border_color(if here { color(p.fg_accent) } else { transparent_black() })
                .child(if here { strong(name) } else { div().child(name) })
                .children(count.map(|n| counter(n, p)));
            leads_to(el, self.account, route(tab))
        });
        vstack(12.)
            .flex_none()
            .child(
                hstack(12.).child(picture(self.account, &team.avatar_url, 48., 6., cx)).child(
                    vstack(4.)
                        .child(hstack(8.).child(heading(team.name.clone())).children(team_marks(
                            team,
                            self.mine.contains(&team.slug.to_lowercase()),
                            cx,
                        )))
                        .children(above),
                ),
            )
            .children(some(&team.description))
            .child(
                hstack(0.)
                    .id("team-tabs")
                    .role(Role::TabList)
                    .border_b_1()
                    .border_color(color(p.border_default))
                    .children(tabs),
            )
    }
}

impl Focusable for TeamPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for TeamPage {
    fn title(&self, _: &App) -> SharedString {
        let name = self.team.as_ref().map(|t| t.name.clone()).filter(|n| !n.is_empty());
        format!("{} · {}", name.unwrap_or_else(|| self.slug.clone()), self.org).into()
    }
    fn icon(&self, cx: &App) -> (Octicon, u32) {
        (Octicon::People, cx.palette().fg_muted)
    }
    fn route(&self) -> Option<Route> {
        Some(Route::Team { org: self.org.clone(), slug: self.slug.clone(), tab: self.tab })
    }
}

impl Render for TeamPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let page = div()
            .id("team")
            .key_context("Profile")
            .track_focus(&self.focus)
            .size_full()
            .bg(color(p.bg_default))
            .on_action(cx.listener(|this, _: &crate::profile::Refresh, _, cx| {
                this.ask(0, cx);
                cx.notify();
            }));
        let body = page_column(window).h_full().min_h_0().flex().flex_col().gap(px(12.)).pt(px(24.));
        let view = cx.weak_entity();
        let again = Rc::new(move |cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                this.ask(0, cx);
                cx.notify();
            });
        });
        let Some(team) = self.team.clone() else {
            let key = wants::team(&self.org, &self.slug).key();
            let mut state = hub(cx).read(cx).engine.page_state(self.account, &key);
            state.loading |= state.error.is_none() && !self.hidden;
            let says = "This team isn't visible to you. GitHub shows teams only to members of the organization.";
            return page.child(body.child(state_box(self.account, &state, says, again, cx)));
        };
        let body = body.child(self.head(&team, cx));
        if self.list.item_count() == 0 {
            let mut state = self.state(cx);
            if self.shape().2 {
                state = PageState::default();
            } else {
                state.loading |= state.error.is_none();
            }
            let says = match self.tab {
                TeamTab::Members => "Nobody is in this team.",
                TeamTab::Repositories => "This team has no repositories.",
                TeamTab::Teams => "No teams below this one.",
            };
            return page.child(body.child(state_box(self.account, &state, says, again, cx)));
        }
        let view = cx.entity();
        let rows = list(self.list.clone(), move |i, _, cx| view.update(cx, |this, cx| this.row(i, cx))).size_full();
        page.child(body.child(div().relative().flex_1().min_h_0().child(rows).child(Scrollbar::vertical(&self.list))))
    }
}
