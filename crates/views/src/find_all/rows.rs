//! Result rows for repositories, people, commits, topics and discussions.

use std::collections::HashMap;

use github::find::{CommitHit, DiscussionHit, PersonHit, RepoHit, TopicHit};
use gpui_kit::{prelude::*, *};
use sync::Action;
use ui::{ActiveLook, Button, Octicon, color, octicon, time};

use crate::{
    Route, avatar,
    bits::{author, has_profile, hstack, language_dot, leads_to, one_line, tag, vstack},
    cards::{self, Subject},
    code::{format_count, language_color, short_sha},
    hub,
};

#[derive(Debug, Clone)]
pub(super) enum RowItem {
    Repo(RepoHit),
    Person(PersonHit),
    Commit(CommitHit),
    Topic(TopicHit),
    Discussion(DiscussionHit),
}

impl RowItem {
    /// Stable identity for deduplicating rows across pages.
    pub(super) fn dedup_key(&self) -> String {
        match self {
            Self::Repo(r) => format!("r:{}", r.card.name_with_owner.to_ascii_lowercase()),
            Self::Person(u) => format!("u:{}", u.login.to_ascii_lowercase()),
            Self::Commit(c) => format!("c:{}:{}", c.repository.full_name.to_ascii_lowercase(), c.sha),
            Self::Topic(t) => format!("t:{}", t.name.to_ascii_lowercase()),
            Self::Discussion(d) => format!("d:{}:{}", d.repository.name_with_owner.to_ascii_lowercase(), d.number),
        }
    }

    pub(super) fn route(&self) -> Option<Route> {
        match self {
            Self::Repo(r) => (!r.card.name_with_owner.is_empty()).then(|| Route::Repo(r.card.name_with_owner.clone())),
            Self::Person(u) => (!u.login.is_empty()).then(|| Route::profile(&u.login)),
            Self::Commit(c) => (!c.repository.full_name.is_empty() && !c.sha.is_empty())
                .then(|| Route::Commit { repo: c.repository.full_name.clone(), sha: c.sha.clone() }),
            Self::Topic(t) => (!t.name.is_empty()).then(|| Route::Topic(t.name.clone())),
            Self::Discussion(d) => (!d.repository.name_with_owner.is_empty() && d.number > 0)
                .then(|| Route::Discussion { repo: d.repository.name_with_owner.clone(), number: d.number }),
        }
    }
}

pub(crate) type OnOpen = Box<dyn Fn(usize, bool, &mut Window, &mut App)>;
pub(crate) type OnToggle = Box<dyn Fn(String, bool, &mut App)>;

pub(super) struct RowActions<'a> {
    pub account: u64,
    pub now: i64,
    pub starred: &'a HashMap<String, bool>,
    pub following: &'a HashMap<String, bool>,
    pub on_open: OnOpen,
    pub on_star: OnToggle,
    pub on_follow: OnToggle,
}

pub(super) fn render(
    index: usize,
    total: usize,
    selected: bool,
    item: &RowItem,
    actions: RowActions<'_>,
    cx: &App,
) -> AnyElement {
    let p = cx.palette();
    let aria = aria_label(item);
    let on_open = actions.on_open;
    let base = div()
        .id(("find-row", index))
        .role(Role::ListItem)
        .aria_label(aria)
        .aria_selected(selected)
        .relative()
        .w_full()
        .px(px(16.))
        .py(px(14.))
        .when(index + 1 < total, |d| d.border_b_1())
        .border_color(color(p.border_muted))
        .bg(color(if selected { p.control_transparent_bg_selected } else { p.bg_default }))
        .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
        .when(selected, |d| {
            d.child(div().absolute().left_0().top_0().bottom_0().w(px(2.)).bg(color(p.border_accent_emphasis)))
        })
        .cursor_pointer()
        .on_click(move |e, window, cx| on_open(index, e.modifiers().secondary(cx), window, cx));

    let inner = match item {
        RowItem::Repo(hit) => repo_row(index, hit, actions.account, actions.now, actions.starred, actions.on_star, cx),
        RowItem::Person(hit) => person_row(index, hit, actions.account, actions.following, actions.on_follow, cx),
        RowItem::Commit(hit) => commit_row(index, hit, actions.account, actions.now, cx),
        RowItem::Topic(hit) => topic_row(hit, cx),
        RowItem::Discussion(hit) => discussion_row(index, hit, actions.account, actions.now, cx),
    };

    base.child(inner).into_any_element()
}

fn aria_label(item: &RowItem) -> String {
    match item {
        RowItem::Repo(r) => match r.card.description.as_deref().filter(|d| !d.trim().is_empty()) {
            Some(desc) => format!("{} — {}", r.card.name_with_owner, one_line(desc)),
            None => r.card.name_with_owner.clone(),
        },
        RowItem::Person(u) => match u.name.as_deref().filter(|n| !n.trim().is_empty()) {
            Some(name) => format!("{name} (@{})", u.login),
            None => u.login.clone(),
        },
        RowItem::Commit(c) => format!("{} {} ({})", c.repository.full_name, c.subject(), short_sha(&c.sha)),
        RowItem::Topic(t) => match t.summary() {
            Some(desc) => format!("{} — {}", t.title(), one_line(desc)),
            None => t.title().to_string(),
        },
        RowItem::Discussion(d) => format!("{} #{} {}", d.repository.name_with_owner, d.number, d.title),
    }
}

/// Reusable repository row with click-to-open, border, hover and star button.
#[allow(clippy::too_many_arguments)]
pub(crate) fn repo_list_row(
    index: usize,
    total: usize,
    selected: bool,
    hit: &RepoHit,
    account: u64,
    now: i64,
    overrides: &HashMap<String, bool>,
    on_open: OnOpen,
    on_star: OnToggle,
    cx: &App,
) -> AnyElement {
    let p = cx.palette();
    let aria = match hit.card.description.as_deref().filter(|d| !d.trim().is_empty()) {
        Some(desc) => format!("{} — {}", hit.card.name_with_owner, one_line(desc)),
        None => hit.card.name_with_owner.clone(),
    };
    div()
        .id(("repo-list-row", index))
        .role(Role::ListItem)
        .aria_label(aria)
        .aria_selected(selected)
        .relative()
        .w_full()
        .px(px(16.))
        .py(px(14.))
        .when(index + 1 < total, |d| d.border_b_1())
        .border_color(color(p.border_muted))
        .bg(color(if selected { p.control_transparent_bg_selected } else { p.bg_default }))
        .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
        .when(selected, |d| {
            d.child(div().absolute().left_0().top_0().bottom_0().w(px(2.)).bg(color(p.border_accent_emphasis)))
        })
        .cursor_pointer()
        .on_click(move |e, window, cx| on_open(index, e.modifiers().secondary(cx), window, cx))
        .child(repo_row(index, hit, account, now, overrides, on_star, cx))
        .into_any_element()
}

pub(crate) fn repo_row(
    index: usize,
    hit: &RepoHit,
    account: u64,
    now: i64,
    overrides: &HashMap<String, bool>,
    on_star: OnToggle,
    cx: &App,
) -> AnyElement {
    let p = cx.palette();
    let name = hit.card.name_with_owner.clone();
    let starred = overrides.get(&name).copied().unwrap_or(hit.viewer_has_starred);
    let stars = match (hit.viewer_has_starred, starred) {
        (false, true) => hit.card.stargazer_count + 1,
        (true, false) => hit.card.stargazer_count.saturating_sub(1),
        _ => hit.card.stargazer_count,
    };
    let icon = if hit.card.is_private {
        Octicon::Lock
    } else if hit.card.is_fork {
        Octicon::RepoForked
    } else {
        Octicon::Repo
    };

    let title = leads_to(
        div()
            .id(("find-repo-link", index))
            .aria_label(name.clone())
            .text_size(px(16.))
            .line_height(px(24.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color(p.fg_accent))
            .hover(|s| s.underline())
            .child(name.clone()),
        account,
        Route::Repo(name.clone()),
    );
    let title = cards::pointed(title, account, Subject::Repo { repo: name.clone() });

    let star_repo = name.clone();
    let star_btn = Button::new(("find-star", index))
        .small()
        .child(
            hstack(6.)
                .child(octicon(
                    if starred { Octicon::StarFill } else { Octicon::Star },
                    if starred { p.fg_attention } else { p.fg_muted },
                ))
                .child(if starred { "Starred" } else { "Star" }),
        )
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            on_star(star_repo.clone(), !starred, cx);
        });

    let topics: Vec<_> = hit
        .topics()
        .into_iter()
        .take(6)
        .enumerate()
        .map(|(ti, topic)| {
            let chip = div()
                .id(("find-topic-chip", index * 16 + ti))
                .aria_label(format!("Topic {topic}"))
                .px(px(8.))
                .py(px(1.))
                .rounded_full()
                .bg(color(p.bg_accent_muted))
                .text_color(color(p.fg_accent))
                .text_size(px(12.))
                .line_height(px(18.))
                .hover(|s| s.underline())
                .child(topic.to_string());
            leads_to(chip, account, Route::Topic(topic.to_string()))
        })
        .collect();

    let updated = hit.last_changed().map(|ts| time::ago(ts, now)).filter(|s| !s.is_empty());

    vstack(6.)
        .w_full()
        .child(
            hstack(8.)
                .w_full()
                .child(octicon(icon, p.fg_muted))
                .child(title)
                .when(hit.card.is_archived || hit.card.is_private, |d| {
                    d.child(tag(hit.card.visibility(), p.fg_muted, p.border_default))
                })
                .child(div().flex_1())
                .child(star_btn),
        )
        .children(hit.card.description.as_deref().map(one_line).filter(|d| !d.is_empty()).map(|desc| {
            div().text_size(px(14.)).line_height(px(20.)).text_color(color(p.fg_muted)).truncate().child(desc)
        }))
        .when(!topics.is_empty(), |d| d.child(div().flex().flex_wrap().gap(px(6.)).children(topics)))
        .child(
            hstack(14.)
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(color(p.fg_muted))
                .children(
                    hit.card
                        .primary_language
                        .as_ref()
                        .filter(|l| !l.name.is_empty())
                        .map(|lang| language_dot(&lang.name, lang.hex().unwrap_or_else(|| language_color(&lang.name)))),
                )
                .child(
                    leads_to(
                        hstack(4.)
                            .id(("find-repo-stars", index))
                            .aria_label(format!("{stars} stars"))
                            .child(octicon(Octicon::Star, p.fg_muted))
                            .child(format_count(stars)),
                        account,
                        Route::Stargazers(name.clone()),
                    )
                    .hover(|s| s.text_color(color(p.fg_link))),
                )
                .children(updated.map(|ago| div().child(format!("Updated {ago}")))),
        )
        .into_any_element()
}

fn person_row(
    index: usize,
    hit: &PersonHit,
    account: u64,
    overrides: &HashMap<String, bool>,
    on_follow: OnToggle,
    cx: &App,
) -> AnyElement {
    let p = cx.palette();
    let login = hit.login.clone();
    let following = overrides.get(&login).copied().unwrap_or(hit.viewer_is_following);
    let can_follow = !hit.is_org() && !hit.is_viewer && has_profile(&login);

    let pic = div().id(("find-person-pic", index)).flex_none().child(avatar(account, &hit.avatar_url, 36., cx));
    let pic = if has_profile(&login) {
        cards::pointed(
            leads_to(pic.aria_label(login.clone()), account, Route::profile(&login)),
            account,
            Subject::Person { login: login.clone() },
        )
        .into_any_element()
    } else {
        pic.into_any_element()
    };

    let display = hit.name.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let name_line = hstack(6.)
        .id(("find-person-name", index))
        .aria_label(login.clone())
        .children(display.map(|n| {
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(p.fg_accent))
                .hover(|s| s.underline())
                .child(n.to_string())
        }))
        .child(
            div()
                .text_size(px(if display.is_some() { 13. } else { 15. }))
                .when(display.is_none(), |d| d.font_weight(FontWeight::SEMIBOLD).text_color(color(p.fg_accent)))
                .when(display.is_some(), |d| d.text_color(color(p.fg_muted)))
                .child(login.clone()),
        );
    let name_el = if has_profile(&login) {
        cards::pointed(
            leads_to(name_line, account, Route::profile(&login)),
            account,
            Subject::Person { login: login.clone() },
        )
        .into_any_element()
    } else {
        name_line.into_any_element()
    };

    let follow_login = login.clone();
    let follow_btn = can_follow.then(|| {
        Button::new(("find-follow", index)).small().label(if following { "Unfollow" } else { "Follow" }).on_click(
            move |_, _, cx| {
                cx.stop_propagation();
                on_follow(follow_login.clone(), !following, cx);
            },
        )
    });

    hstack(12.)
        .w_full()
        .items_start()
        .child(pic)
        .child(
            vstack(4.)
                .flex_1()
                .min_w_0()
                .child(
                    hstack(8.)
                        .child(name_el)
                        .when(hit.is_org(), |d| d.child(tag("Organization", p.fg_muted, p.border_default))),
                )
                .children(hit.summary().map(|bio| {
                    div()
                        .text_size(px(13.))
                        .line_height(px(19.))
                        .text_color(color(p.fg_default))
                        .truncate()
                        .child(one_line(bio))
                }))
                .children(hit.location.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|place| {
                    hstack(4.)
                        .text_size(px(12.))
                        .text_color(color(p.fg_muted))
                        .child(octicon(Octicon::Location, p.fg_muted))
                        .child(place.to_string())
                })),
        )
        .children(follow_btn)
        .into_any_element()
}

fn commit_row(index: usize, hit: &CommitHit, account: u64, now: i64, cx: &App) -> AnyElement {
    let p = cx.palette();
    let repo = hit.repository.full_name.clone();
    let sha = hit.sha.clone();
    let short = short_sha(&sha).to_string();
    let ago = time::ago(hit.when(), now);

    let repo_link = if repo.is_empty() {
        Empty.into_any_element()
    } else {
        let el = leads_to(
            div()
                .id(("find-commit-repo", index))
                .aria_label(repo.clone())
                .text_color(color(p.fg_muted))
                .hover(|s| s.underline())
                .child(repo.clone()),
            account,
            Route::Repo(repo.clone()),
        );
        cards::pointed(el, account, Subject::Repo { repo: repo.clone() }).into_any_element()
    };

    let browse_route = Route::Code { repo: repo.clone(), rev: sha.clone(), path: String::new() };
    let browse = Button::new(("find-browse", index)).xsmall().label("Browse files").on_click(move |e, _, cx| {
        cx.stop_propagation();
        let route = browse_route.clone();
        let bg = e.modifiers().secondary(cx);
        hub(cx).clone().update(cx, |h, cx| h.open(account, route, bg, cx));
    });

    vstack(6.)
        .w_full()
        .child(
            hstack(8.)
                .w_full()
                .child(octicon(Octicon::GitCommit, p.fg_muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(p.fg_default))
                        .child(hit.subject().to_string()),
                )
                .child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(color(p.bg_neutral_muted))
                        .font_family(cx.look().code_font.clone())
                        .text_size(px(12.))
                        .text_color(color(p.fg_muted))
                        .child(short),
                )
                .when(!repo.is_empty() && !sha.is_empty(), |d| d.child(browse)),
        )
        .child(
            hstack(8.)
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(color(p.fg_muted))
                .child(repo_link)
                .child(author(account, hit.author.as_ref(), &hit.commit.author.name))
                .when(!ago.is_empty(), |d| d.child(format!("committed {ago}"))),
        )
        .into_any_element()
}

fn topic_row(hit: &TopicHit, cx: &App) -> AnyElement {
    let p = cx.palette();
    let title = hit.title();
    vstack(4.)
        .w_full()
        .child(
            hstack(8.)
                .child(octicon(Octicon::Tag, p.fg_accent))
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(p.fg_accent))
                        .child(title.to_string()),
                )
                .when(title != hit.name && !hit.name.is_empty(), |d| {
                    d.child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(format!("#{}", hit.name)))
                })
                .when(hit.featured, |d| d.child(tag("Featured", p.fg_accent, p.border_accent_muted)))
                .when(hit.curated, |d| d.child(tag("Curated", p.fg_muted, p.border_default))),
        )
        .children(hit.summary().map(|desc| {
            div().text_size(px(13.)).line_height(px(19.)).text_color(color(p.fg_muted)).truncate().child(one_line(desc))
        }))
        .into_any_element()
}

fn discussion_row(index: usize, hit: &DiscussionHit, account: u64, now: i64, cx: &App) -> AnyElement {
    let p = cx.palette();
    let answered = hit.is_answered == Some(true);
    let repo = hit.repository.name_with_owner.clone();
    let ago = time::ago(if hit.updated_at.is_empty() { &hit.created_at } else { &hit.updated_at }, now);

    let repo_el = if repo.is_empty() {
        Empty.into_any_element()
    } else {
        let link = leads_to(
            div()
                .id(("find-disc-repo", index))
                .aria_label(repo.clone())
                .flex_none()
                .text_color(color(p.fg_muted))
                .hover(|s| s.underline())
                .child(repo.clone()),
            account,
            Route::Repo(repo.clone()),
        );
        cards::pointed(link, account, Subject::Repo { repo }).into_any_element()
    };

    let author_name = hit.author.as_ref().map(|a| a.login.as_str()).filter(|s| !s.is_empty());

    vstack(6.)
        .w_full()
        .child(
            hstack(8.)
                .w_full()
                .child(octicon(
                    if answered { Octicon::CheckCircleFill } else { Octicon::CommentDiscussion },
                    if answered { p.fg_success } else { p.fg_muted },
                ))
                .child(repo_el)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(p.fg_default))
                        .child(hit.title.clone()),
                )
                .when(hit.comments.total_count > 0, |d| {
                    d.child(
                        hstack(4.)
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(color(p.fg_muted))
                            .child(octicon(Octicon::Comment, p.fg_muted))
                            .child(format_count(hit.comments.total_count)),
                    )
                }),
        )
        .child(
            hstack(8.)
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(color(p.fg_muted))
                .when(!hit.category.name.is_empty(), |d| {
                    d.child(tag(hit.category.name.clone(), p.fg_muted, p.border_default))
                })
                .when(answered, |d| d.child(tag("Answered", p.fg_success, p.border_success_muted)))
                .child(format!("#{}", hit.number))
                .children(author_name.map(|login| format!("by {login}")))
                .when(!ago.is_empty(), |d| d.child(ago)),
        )
        .into_any_element()
}

pub(crate) fn send_star(account: u64, repo: String, starred: bool, cx: &App) {
    let _ = hub(cx).read(cx).engine.act(account, Action::Star { repo, starred });
}

pub(super) fn send_follow(account: u64, login: String, on: bool, cx: &App) {
    let _ = hub(cx).read(cx).engine.act(account, Action::Follow { login, on });
}
