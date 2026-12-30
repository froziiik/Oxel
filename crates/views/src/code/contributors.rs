//! Who contributed to a repository or a file.

use std::collections::HashMap;

use github::{code::Contributor, insights::ContributorStats, models::CommitItem};
use gpui_kit::{prelude::*, *};
use ui::{ActiveLook, Tooltip, color};

use crate::{
    Route, avatar,
    bits::{counter, grouped, hstack, leads_to, strong, subheading, vstack},
    cards::{self, Subject},
    route::InsightsTab,
};

/// How many avatars show in the About column before stopping.
const ABOUT_LIMIT: usize = 14;
/// Up to this many, the About column lists names beside the avatars.
const LIST_LIMIT: usize = 4;
/// How many small avatars show in a file's contributor row.
const FILE_LIMIT: usize = 8;

/// Bots and deleted accounts have no profile page to open.
fn has_profile(login: &str) -> bool {
    !login.is_empty() && !login.ends_with("[bot]") && login != "ghost" && !login.contains(' ')
}

/// The number beside "Contributors". One page holds at most 100, so 100 may mean more.
pub(super) fn count_label(count: usize) -> String {
    if count >= 100 { "100+".into() } else { count.to_string() }
}

fn commit_count(n: u64) -> String {
    format!("{} {}", grouped(n), if n == 1 { "commit" } else { "commits" })
}

fn person_tip(name: &str, commits: u64) -> String {
    format!("{name} · {}", commit_count(commits))
}

/// The people from `/stats/contributors`, which also counts co-authors, as github.com does.
/// GitHub returns them in an arbitrary order, so the most commits come first.
pub(super) fn from_stats(list: &[ContributorStats]) -> Vec<Contributor> {
    let mut people: Vec<Contributor> = list
        .iter()
        .filter_map(|person| {
            let user = person.author.as_ref().filter(|user| !user.login.is_empty())?;
            Some(Contributor {
                login: user.login.clone(),
                avatar_url: user.avatar_url.clone(),
                html_url: user.html_url.clone(),
                kind: user.kind.clone(),
                contributions: person.total,
            })
        })
        .collect();
    people.sort_by(|a, b| b.contributions.cmp(&a.contributions).then_with(|| a.login.cmp(&b.login)));
    people
}

/// The "Contributors" section of the About column. Hidden when fewer than two people contributed.
pub(super) fn section(account: u64, repo: &str, list: &[Contributor], section: Div, cx: &App) -> Option<Div> {
    if list.len() < 2 {
        return None;
    }
    let p = cx.palette();
    let route = Route::insights(repo, InsightsTab::Contributors);
    let heading = leads_to(
        hstack(8.)
            .id("about-contributors")
            .debug_selector(|| "about-contributors".into())
            .aria_label("Contributors")
            .child(subheading("Contributors"))
            .child(counter(count_label(list.len()), p)),
        account,
        route.clone(),
    )
    .hover(|s| s.text_color(color(p.fg_link)));
    let body = if list.len() <= LIST_LIMIT {
        vstack(8.)
            .children(list.iter().enumerate().map(|(i, person)| {
                let tip = person_tip(&person.login, person.contributions);
                let tip_for_box = tip.clone();
                let id = SharedString::from(format!("contributor-{i}"));
                let row = hstack(8.)
                    .id(id)
                    .tooltip(move |w, cx| Tooltip::new(tip_for_box.clone()).build(w, cx))
                    .child(avatar(account, &person.avatar_url, 32., cx))
                    .child(strong(person.login.clone()).min_w_0().truncate());
                if has_profile(&person.login) {
                    cards::pointed(
                        leads_to(row.aria_label(tip), account, Route::profile(&person.login))
                            .hover(|s| s.text_color(color(p.fg_link))),
                        account,
                        Subject::Person { login: person.login.clone() },
                    )
                    .into_any_element()
                } else {
                    row.into_any_element()
                }
            }))
            .into_any_element()
    } else {
        div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .children(list.iter().take(ABOUT_LIMIT).enumerate().map(|(i, person)| {
                let tip = person_tip(&person.login, person.contributions);
                let tip_for_box = tip.clone();
                let id = SharedString::from(format!("contributor-{i}"));
                let face = div()
                    .id(id)
                    .flex_none()
                    .tooltip(move |w, cx| Tooltip::new(tip_for_box.clone()).build(w, cx))
                    .child(avatar(account, &person.avatar_url, 32., cx));
                if has_profile(&person.login) {
                    cards::pointed(
                        leads_to(face.aria_label(tip), account, Route::profile(&person.login)),
                        account,
                        Subject::Person { login: person.login.clone() },
                    )
                    .into_any_element()
                } else {
                    face.into_any_element()
                }
            }))
            .into_any_element()
    };
    let more = (list.len() > ABOUT_LIMIT).then(|| {
        let extra = list.len() - ABOUT_LIMIT;
        let text = if list.len() >= 100 {
            format!("+ {extra}+ contributors")
        } else if extra == 1 {
            "+ 1 contributor".into()
        } else {
            format!("+ {extra} contributors")
        };
        leads_to(div().id("more-contributors").aria_label(text.clone()), account, route)
            .text_size(px(12.))
            .text_color(color(p.fg_link))
            .hover(|s| s.underline())
            .child(text)
    });
    Some(section.child(heading).child(body).children(more))
}

/// Someone who touched a file, counted across its commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Person {
    /// GitHub login, if the commit has one.
    pub login: Option<String>,
    /// Login when known, else the commit author's name.
    pub name: String,
    pub avatar_url: String,
    pub commits: usize,
}

#[derive(Hash, PartialEq, Eq)]
enum AuthorKey {
    Login(String),
    Name(String),
}

/// The distinct authors of a file's commits (by login, else by name), most commits first.
pub(super) fn file_people(commits: &[CommitItem]) -> Vec<Person> {
    let mut index: HashMap<AuthorKey, usize> = HashMap::new();
    let mut people: Vec<(usize, Person)> = Vec::new();
    for (seen, item) in commits.iter().enumerate() {
        let entry = match item.author.as_ref().filter(|u| !u.login.is_empty()) {
            Some(user) => (
                AuthorKey::Login(user.login.to_ascii_lowercase()),
                Some(user.login.clone()),
                user.login.clone(),
                user.avatar_url.clone(),
            ),
            None => {
                let name = item.commit.author.as_ref().map(|a| a.name.trim()).unwrap_or("");
                if name.is_empty() {
                    continue;
                }
                (AuthorKey::Name(name.to_string()), None, name.to_string(), String::new())
            }
        };
        let (key, login, name, avatar_url) = entry;
        if let Some(&pos) = index.get(&key) {
            people[pos].1.commits += 1;
            if people[pos].1.avatar_url.is_empty() && !avatar_url.is_empty() {
                people[pos].1.avatar_url = avatar_url;
            }
        } else {
            index.insert(key, people.len());
            people.push((seen, Person { login, name, avatar_url, commits: 1 }));
        }
    }
    people.sort_by(|a, b| b.1.commits.cmp(&a.1.commits).then_with(|| a.0.cmp(&b.0)));
    people.into_iter().map(|(_, person)| person).collect()
}

/// A compact row of up to 8 small avatars and a contributor count for a file page.
/// `more` says that older commits weren't looked at.
pub(super) fn faces(account: u64, people: &[Person], more: bool, cx: &App) -> Option<impl IntoElement> {
    if people.is_empty() {
        return None;
    }
    let p = cx.palette();
    let avatars = hstack(4.).children(people.iter().take(FILE_LIMIT).enumerate().map(|(i, person)| {
        let tip = person_tip(&person.name, person.commits as u64);
        let tip_for_box = tip.clone();
        let id = SharedString::from(format!("file-contributor-{i}"));
        let face = div()
            .id(id)
            .flex_none()
            .tooltip(move |w, cx| Tooltip::new(tip_for_box.clone()).build(w, cx))
            .child(avatar(account, &person.avatar_url, 20., cx));
        match person.login.as_deref().filter(|l| has_profile(l)) {
            Some(login) => cards::pointed(
                leads_to(face.aria_label(tip), account, Route::profile(login)),
                account,
                Subject::Person { login: login.into() },
            )
            .into_any_element(),
            None => face.into_any_element(),
        }
    }));
    let label = match people.len() {
        n if more => format!("{n}+ contributors"),
        1 => "1 contributor".into(),
        n => format!("{n} contributors"),
    };
    Some(hstack(8.).child(avatars).child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(label)))
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use github::models::{CommitDetail, GitActor, User};

    use super::*;

    fn commit_by_user(login: &str, avatar: &str) -> CommitItem {
        CommitItem {
            author: Some(User { login: login.into(), avatar_url: avatar.into(), ..Default::default() }),
            ..Default::default()
        }
    }

    fn commit_by_name(name: &str) -> CommitItem {
        CommitItem {
            commit: CommitDetail {
                author: Some(GitActor { name: name.into(), ..Default::default() }),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn counter_shows_plus_at_page_limit() {
        assert_eq!(count_label(0), "0");
        assert_eq!(count_label(9), "9");
        assert_eq!(count_label(99), "99");
        assert_eq!(count_label(100), "100+");
        assert_eq!(count_label(140), "100+");
    }

    #[test]
    fn file_people_counts_and_orders_most_commits_first() {
        let commits = vec![
            commit_by_user("ada", "https://a"),
            commit_by_user("mona-dev", "https://m"),
            commit_by_name("Grace Hopper"),
            commit_by_user("mona-dev", "https://m"),
            commit_by_user("Mona-Dev", "https://m"),
            commit_by_name("Grace Hopper"),
            CommitItem::default(),
        ];
        let people = file_people(&commits);
        assert_eq!(
            people,
            vec![
                Person {
                    login: Some("mona-dev".into()),
                    name: "mona-dev".into(),
                    avatar_url: "https://m".into(),
                    commits: 3,
                },
                Person { login: None, name: "Grace Hopper".into(), avatar_url: String::new(), commits: 2 },
                Person { login: Some("ada".into()), name: "ada".into(), avatar_url: "https://a".into(), commits: 1 },
            ]
        );
    }

    #[test]
    fn file_people_breaks_ties_by_first_seen() {
        let commits = vec![commit_by_user("sam", ""), commit_by_user("ada", "")];
        let names: Vec<_> = file_people(&commits).into_iter().map(|p| p.name).collect();
        assert_eq!(names, vec!["sam", "ada"]);
    }

    #[test]
    fn file_people_empty_list() {
        assert!(file_people(&[]).is_empty());
    }

    #[test]
    fn stats_keep_coauthors_and_sort_by_commits() {
        let user = |login: &str| Some(User { login: login.into(), ..Default::default() });
        let stats = vec![
            ContributorStats { author: user("coauthor"), total: 1, ..Default::default() },
            ContributorStats { author: None, total: 9, ..Default::default() },
            ContributorStats { author: user("ada"), total: 42, ..Default::default() },
            ContributorStats { author: user("mona"), total: 17, ..Default::default() },
        ];
        let people = from_stats(&stats);
        assert_eq!(
            people.iter().map(|p| (p.login.as_str(), p.contributions)).collect::<Vec<_>>(),
            [("ada", 42), ("mona", 17), ("coauthor", 1)]
        );
    }

    struct ContributorsBox(Vec<Contributor>);

    impl Render for ContributorsBox {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().children(section(1, "acme/rocket", &self.0, vstack(12.), cx))
        }
    }

    #[gpui_kit::test]
    fn contributors_heading_redirects_to_insights_contributors(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        crate::code::testing::install(dir.path(), cx);
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Route>::new()));
        cx.update(|cx| {
            let shared = crate::hub(cx).clone();
            let opened = opened.clone();
            cx.subscribe(&shared, move |_, open: &crate::Open, _| {
                opened.borrow_mut().push(open.place.route.clone());
            })
            .detach();
        });
        let people = vec![
            Contributor { login: "ada".into(), contributions: 12, ..Default::default() },
            Contributor { login: "mona".into(), contributions: 5, ..Default::default() },
        ];
        let (_, vcx) = cx.add_window_view(move |_, _| ContributorsBox(people));
        vcx.run_until_parked();

        let bounds = vcx.debug_bounds("about-contributors").unwrap();
        vcx.simulate_click(bounds.center(), Modifiers::none());
        vcx.run_until_parked();
        assert_eq!(opened.borrow().as_slice(), &[Route::insights("acme/rocket", InsightsTab::Contributors)]);
    }
}
