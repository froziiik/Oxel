//! People and teams of an organization: two tabs of its profile, and a page for each team.

mod people;
mod team;
mod teams;

pub use people::OrgPeople;
pub use team::TeamPage;
pub use teams::OrgTeams;

use github::orgs::{Face, OrgAnswer, Part, Team};
use gpui_kit::{prelude::*, *};
use sync::{PageState, Priority, Want};
use ui::{ActiveLook, Octicon, color, octicon};

use crate::{
    Route, avatar,
    bits::{hstack, leads_to, strong, tag, vstack},
    cards::{self, Subject},
    hub, picture,
    route::TeamTab,
};

/// How old a saved answer may be before it's fetched again, in seconds.
const FRESH: u64 = 60;

type Make = Box<dyn Fn(Option<&str>) -> Want>;

/// A list that comes in pages, read from the cache.
struct Paged<T> {
    account: u64,
    make: Make,
    pick: fn(&OrgAnswer) -> Option<&Part<T>>,
    /// The pages asked for so far, by what they start after.
    cursors: Vec<Option<String>>,
    items: Vec<T>,
    total: Option<u64>,
    /// Where the list goes on. `None` once all of it is here.
    next: Option<String>,
    /// The first page is here.
    loaded: bool,
    /// GitHub answered, and doesn't show this list.
    hidden: bool,
}

impl<T: Clone> Paged<T> {
    fn new(
        account: u64,
        pick: fn(&OrgAnswer) -> Option<&Part<T>>,
        make: impl Fn(Option<&str>) -> Want + 'static,
    ) -> Self {
        Self {
            account,
            make: Box::new(make),
            pick,
            cursors: vec![None],
            items: vec![],
            total: None,
            next: None,
            loaded: false,
            hidden: false,
        }
    }

    fn ask(&self, max_age: u64, cx: &App) {
        for cursor in &self.cursors {
            hub(cx).read(cx).engine.want(self.account, (self.make)(cursor.as_deref()), Priority::Now, max_age);
        }
    }

    fn owns(&self, key: &str) -> bool {
        self.cursors.iter().any(|cursor| (self.make)(cursor.as_deref()).key() == key)
    }

    fn read(&mut self, cx: &App) {
        (self.items, self.next, self.loaded, self.hidden) = (vec![], None, false, false);
        for cursor in &self.cursors {
            let Some(answer) = hub(cx).read(cx).saved::<OrgAnswer>(self.account, &(self.make)(cursor.as_deref()))
            else {
                // The rest comes after a page that is still on its way.
                self.next.clone_from(cursor);
                return;
            };
            let Some(part) = (self.pick)(&answer) else {
                self.hidden = !self.loaded;
                return;
            };
            self.loaded = true;
            self.total = part.total_count;
            self.items.extend(part.nodes.iter().flatten().cloned());
            self.next = part.page_info.end_cursor.clone().filter(|_| part.page_info.has_next_page);
        }
    }

    /// Asks for the next page, once. Says whether it did: a row that draws itself again for
    /// nothing would never stop.
    fn more(&mut self, cx: &App) -> bool {
        let ask = self.next.is_some() && self.cursors.last() != Some(&self.next);
        if ask {
            self.cursors.push(self.next.clone());
            self.ask(FRESH, cx);
            self.read(cx);
        }
        ask
    }

    /// How the page that was asked for last is doing.
    fn state(&self, cx: &App) -> PageState {
        let last = self.cursors.last().and_then(Option::as_deref);
        hub(cx).read(cx).engine.page_state(self.account, &(self.make)(last).key())
    }
}

fn some(text: &Option<String>) -> Option<String> {
    text.clone().filter(|t| !t.trim().is_empty())
}

/// What a team may do in a repository, in GitHub's words.
fn permission_word(permission: &str) -> &str {
    match permission {
        "READ" => "Read",
        "TRIAGE" => "Triage",
        "WRITE" => "Write",
        "MAINTAIN" => "Maintain",
        "ADMIN" => "Admin",
        // An organization can make roles of its own.
        other => other,
    }
}

fn line(cx: &App) -> Div {
    hstack(12.).w_full().py(px(12.)).px(px(16.)).border_b_1().border_color(color(cx.palette().border_muted))
}

/// Someone with their picture. `end` stands at the right.
fn face_row(account: u64, id: ElementId, face: &Face, end: Vec<AnyElement>, cx: &App) -> AnyElement {
    let p = cx.palette();
    let name = some(&face.name).unwrap_or_else(|| face.login.clone());
    let title = hstack(6.)
        .id(id)
        .aria_label(face.login.clone())
        .hover(|s| s.text_color(color(p.fg_link)))
        .child(strong(name))
        .child(div().text_color(color(p.fg_muted)).child(face.login.clone()));
    let title = leads_to(title, account, Route::profile(&face.login));
    let title = cards::pointed(title, account, Subject::Person { login: face.login.clone() });
    line(cx)
        .child(avatar(account, &face.avatar_url, 32., cx))
        .child(div().flex_1().min_w_0().flex().child(title))
        .children(end)
        .into_any_element()
}

fn many(n: u64, one: &str, more: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {more}") }
}

/// What a row says about a team, without what stands before and after it.
fn team_text(account: u64, org: &str, team: &Team, mine: bool, cx: &App) -> Div {
    let p = cx.palette();
    let title = div()
        .id(SharedString::from(format!("team-{}", team.slug)))
        .aria_label(team.name.clone())
        .hover(|s| s.text_color(color(p.fg_link)))
        .child(strong(team.name.clone()));
    let route = Route::Team { org: org.into(), slug: team.slug.clone(), tab: TeamTab::default() };
    let counts = [
        team.members.total_count.map(|n| many(n, "member", "members")),
        team.child_teams.total_count.filter(|n| *n > 0).map(|n| many(n, "team", "teams")),
    ];
    let counts: Vec<String> = counts.into_iter().flatten().collect();
    hstack(12.)
        .flex_1()
        .min_w_0()
        .child(picture(account, &team.avatar_url, 32., 6., cx))
        .child(
            vstack(2.)
                .flex_1()
                .min_w_0()
                .child(
                    hstack(8.)
                        .child(cards::pointed(
                            leads_to(title, account, route),
                            account,
                            Subject::Team { org: org.into(), slug: team.slug.clone() },
                        ))
                        .children(team_marks(team, mine, cx)),
                )
                .children(
                    some(&team.description)
                        .map(|text| div().text_size(px(12.)).text_color(color(p.fg_muted)).truncate().child(text)),
                ),
        )
        .child(div().flex_none().text_size(px(12.)).text_color(color(p.fg_muted)).child(counts.join(" · ")))
}

fn team_marks(team: &Team, mine: bool, cx: &App) -> Vec<Div> {
    let p = cx.palette();
    let mut marks = vec![];
    if team.privacy.as_deref() == Some("SECRET") {
        marks.push(tag("Secret", p.fg_muted, p.border_default));
    }
    if mine {
        marks.push(tag("You're a member", p.fg_accent, p.border_default));
    }
    marks
}

/// The end of a list whose rest is still coming, or didn't come.
fn end_row(account: u64, state: &PageState, cx: &App) -> AnyElement {
    let row = line(cx).justify_center();
    match &state.error {
        Some(error) => row.child(crate::refused::failed(account, error, Octicon::Alert, cx)).into_any_element(),
        None => row.child(ui::Spinner::new()).into_any_element(),
    }
}

/// Teams the signed-in user is in, as lowercase slugs.
fn my_teams(account: u64, org: &str, cx: &App) -> Vec<String> {
    let key = sync::wants::my_teams().key();
    let all = hub(cx).read(cx).store.list::<github::orgs::MyTeam>(account, &key).ok().flatten().unwrap_or_default();
    all.into_iter().filter(|t| t.organization.login.eq_ignore_ascii_case(org)).map(|t| t.slug.to_lowercase()).collect()
}

/// A muted line with an icon, for what a list can't say.
fn note(icon: Octicon, text: impl Into<SharedString>, cx: &App) -> Div {
    let p = cx.palette();
    hstack(8.)
        .py(px(8.))
        .text_size(px(12.))
        .text_color(color(p.fg_muted))
        .child(octicon(icon, p.fg_muted))
        .child(text.into())
}

#[cfg(test)]
mod checks;
