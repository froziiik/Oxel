//! Activity feed section on the Home page: pure sentence builder, filters, and batched repo cards.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use github::feed::{Event, EventKind, FeedRepo, FeedReposAnswer};
use gpui_kit::{prelude::*, *};
use store::{OutboxEntry, OutboxState, Store};
use sync::{
    Action, Health, Priority, Want,
    feed::{self as wants, FeedFilter, Group, MAX_AGE, card_repos, group_events},
};
use ui::{ActiveLook, Button, ButtonVariants, Octicon, Spinner, color, octicon, time};

use crate::{
    Route, avatar,
    bits::{hstack, language_dot, leads_to, one_line, strong, vstack},
    cards::{self, Subject},
    code::{format_count, language_color},
    find_all::rows::send_star,
    hub, refused,
};

const PAGE_SIZE: usize = 15;

pub(super) type OnFilter = Rc<dyn Fn(FeedFilter, &mut App)>;
pub(super) type OnClick = Rc<dyn Fn(&mut App)>;
pub(super) type OnToggle = Rc<dyn Fn(String, &mut App)>;
pub(super) type OnStar = Rc<dyn Fn(String, bool, &mut App)>;

pub(super) struct FeedActions {
    pub on_filter: OnFilter,
    pub on_more: OnClick,
    pub on_toggle: OnToggle,
    pub on_star: OnStar,
    pub on_retry: OnClick,
}

fn filter_key(account: u64) -> String {
    format!("feed_filter:{account}")
}

/// One piece of a feed sentence: plain text or a clickable link with an optional hover card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Part {
    Text(String),
    Link { label: String, route: Route, card: Option<Subject> },
}

impl Part {
    fn text(s: impl Into<String>) -> Self {
        Self::Text(s.into())
    }

    fn person(login: &str) -> Self {
        Self::Link {
            label: login.to_string(),
            route: Route::profile(login),
            card: Some(Subject::Person { login: login.to_string() }),
        }
    }

    fn repo(name: &str) -> Self {
        Self::Link {
            label: name.to_string(),
            route: Route::Repo(name.to_string()),
            card: Some(Subject::Repo { repo: name.to_string() }),
        }
    }

    fn release(repo: &str, tag: &str, label: &str) -> Self {
        Self::Link {
            label: label.to_string(),
            route: Route::Release { repo: repo.to_string(), tag: tag.to_string() },
            card: None,
        }
    }

    fn pull(repo: &str, number: u64, title: Option<&str>) -> Self {
        let label = title.map(str::trim).filter(|s| !s.is_empty()).map_or_else(|| format!("#{number}"), str::to_string);
        Self::Link {
            label,
            route: Route::pull(repo, number),
            card: Some(Subject::Thread { repo: repo.to_string(), number }),
        }
    }

    fn issue(repo: &str, number: u64, title: Option<&str>) -> Self {
        let label = title.map(str::trim).filter(|s| !s.is_empty()).map_or_else(|| format!("#{number}"), str::to_string);
        Self::Link {
            label,
            route: Route::Issue { repo: repo.to_string(), number },
            card: Some(Subject::Thread { repo: repo.to_string(), number }),
        }
    }

    fn discussion(repo: &str, number: u64, title: Option<&str>) -> Self {
        let label = title.map(str::trim).filter(|s| !s.is_empty()).map_or_else(|| format!("#{number}"), str::to_string);
        Self::Link { label, route: Route::Discussion { repo: repo.to_string(), number }, card: None }
    }

    fn branch(repo: &str, name: &str) -> Self {
        Self::Link {
            label: name.to_string(),
            route: Route::Code { repo: repo.to_string(), rev: name.to_string(), path: String::new() },
            card: None,
        }
    }
}

fn actor_prefix(actors: &[&str], parts: &mut Vec<Part>) {
    match actors {
        [] => parts.push(Part::text("Someone")),
        [a] => parts.push(Part::person(a)),
        [a, b] => {
            parts.push(Part::person(a));
            parts.push(Part::text(" and "));
            parts.push(Part::person(b));
        }
        [a, rest @ ..] => {
            parts.push(Part::person(a));
            let n = rest.len();
            parts.push(Part::text(if n == 1 { " and 1 other".into() } else { format!(" and {n} others") }));
        }
    }
}

/// Builds a GitHub-style sentence for one feed group. Works even when titles or push commits are omitted.
pub(crate) fn sentence(group: &Group) -> Vec<Part> {
    let Some(first) = group.events.first() else { return Vec::new() };
    let actors = group.actors();
    let repo = first.repo.name.as_str();
    let mut parts = Vec::new();

    match group.kind {
        EventKind::Watch => {
            if group.by_actor_stars {
                actor_prefix(&actors[..actors.len().min(1)], &mut parts);
                let n = group.repos().len();
                parts.push(Part::text(format!(" starred {n} repositories")));
            } else {
                actor_prefix(&actors, &mut parts);
                parts.push(Part::text(" starred "));
                parts.push(Part::repo(repo));
            }
        }
        EventKind::Fork => {
            if group.events.len() == 1 {
                actor_prefix(&actors, &mut parts);
                if let Some(forkee) =
                    first.payload.forkee.as_ref().map(|f| f.full_name.as_str()).filter(|s| !s.is_empty())
                {
                    parts.push(Part::text(" forked "));
                    parts.push(Part::repo(forkee));
                    parts.push(Part::text(" from "));
                    parts.push(Part::repo(repo));
                } else {
                    parts.push(Part::text(" forked "));
                    parts.push(Part::repo(repo));
                }
            } else {
                actor_prefix(&actors, &mut parts);
                parts.push(Part::text(" forked "));
                parts.push(Part::repo(repo));
            }
        }
        EventKind::CreateRepo => {
            actor_prefix(&actors, &mut parts);
            parts.push(Part::text(" created a repository "));
            parts.push(Part::repo(repo));
        }
        EventKind::Release => {
            actor_prefix(&actors, &mut parts);
            if let Some(rel) = &first.payload.release
                && let Some(label) = rel.label()
            {
                parts.push(Part::text(" released "));
                if !rel.tag_name.is_empty() {
                    parts.push(Part::release(repo, &rel.tag_name, label));
                } else {
                    parts.push(Part::text(label));
                }
                parts.push(Part::text(" of "));
                parts.push(Part::repo(repo));
            } else {
                parts.push(Part::text(" published a release of "));
                parts.push(Part::repo(repo));
            }
        }
        EventKind::Public => {
            actor_prefix(&actors, &mut parts);
            parts.push(Part::text(" made "));
            parts.push(Part::repo(repo));
            parts.push(Part::text(" public"));
        }
        EventKind::PullRequest => {
            actor_prefix(&actors, &mut parts);
            if group.events.len() == 1 {
                let merged = first.payload.pull_request.as_ref().and_then(|p| p.merged) == Some(true);
                let verb = match first.payload.action.as_deref() {
                    Some("merged") => "merged",
                    Some("closed") if merged => "merged",
                    Some("closed") => "closed",
                    Some("reopened") => "reopened",
                    _ => "opened",
                };
                if let Some(num) = first.pr_number() {
                    let title = first.payload.pull_request.as_ref().and_then(|p| p.title.as_deref());
                    parts.push(Part::text(format!(" {verb} a pull request ")));
                    parts.push(Part::pull(repo, num, title));
                    parts.push(Part::text(" in "));
                } else {
                    parts.push(Part::text(format!(" {verb} a pull request in ")));
                }
                parts.push(Part::repo(repo));
            } else {
                let n = group.events.len();
                parts.push(Part::text(format!(" worked on {n} pull requests in ")));
                parts.push(Part::repo(repo));
            }
        }
        EventKind::Issues => {
            actor_prefix(&actors, &mut parts);
            if group.events.len() == 1 {
                let verb = match first.payload.action.as_deref() {
                    Some("closed") => "closed",
                    Some("reopened") => "reopened",
                    _ => "opened",
                };
                if let Some(issue) = first.payload.issue.as_ref().filter(|i| i.number > 0) {
                    parts.push(Part::text(format!(" {verb} an issue ")));
                    parts.push(Part::issue(repo, issue.number, issue.title.as_deref()));
                    parts.push(Part::text(" in "));
                } else {
                    parts.push(Part::text(format!(" {verb} an issue in ")));
                }
                parts.push(Part::repo(repo));
            } else {
                let n = group.events.len();
                parts.push(Part::text(format!(" worked on {n} issues in ")));
                parts.push(Part::repo(repo));
            }
        }
        EventKind::Member => {
            actor_prefix(&actors, &mut parts);
            if let Some(member) = first.payload.member.as_ref().filter(|m| !m.login.is_empty()) {
                parts.push(Part::text(" added "));
                parts.push(Part::person(&member.login));
                parts.push(Part::text(" to "));
            } else {
                parts.push(Part::text(" added a collaborator to "));
            }
            parts.push(Part::repo(repo));
        }
        EventKind::Discussion => {
            actor_prefix(&actors, &mut parts);
            if group.events.len() == 1 {
                if let Some(disc) = first.payload.discussion.as_ref().filter(|d| d.number > 0) {
                    parts.push(Part::text(" started a discussion "));
                    parts.push(Part::discussion(repo, disc.number, disc.title.as_deref()));
                    parts.push(Part::text(" in "));
                } else {
                    parts.push(Part::text(" started a discussion in "));
                }
                parts.push(Part::repo(repo));
            } else {
                let n = group.events.len();
                parts.push(Part::text(format!(" started {n} discussions in ")));
                parts.push(Part::repo(repo));
            }
        }
        EventKind::Push => {
            actor_prefix(&actors, &mut parts);
            if let Some(branch) = first.branch() {
                let one_branch = group.events.iter().all(|e| e.branch() == Some(branch));
                if group.events.len() > 1 && actors.len() == 1 && one_branch {
                    parts.push(Part::text(format!(" pushed {} times to ", group.events.len())));
                } else {
                    parts.push(Part::text(" pushed to "));
                }
                parts.push(Part::branch(repo, branch));
                parts.push(Part::text(" of "));
            } else {
                parts.push(Part::text(" pushed to "));
            }
            parts.push(Part::repo(repo));
        }
    }
    parts
}

fn kind_icon(kind: EventKind, p: &ui::Palette) -> (Octicon, u32) {
    match kind {
        EventKind::Watch => (Octicon::Star, p.fg_attention),
        EventKind::Fork => (Octicon::RepoForked, p.fg_muted),
        EventKind::CreateRepo | EventKind::Public => (Octicon::Repo, p.fg_muted),
        EventKind::Release => (Octicon::Tag, p.fg_open),
        EventKind::PullRequest => (Octicon::GitPullRequest, p.fg_open),
        EventKind::Issues => (Octicon::IssueOpened, p.fg_open),
        EventKind::Member => (Octicon::PersonAdd, p.fg_muted),
        EventKind::Discussion => (Octicon::CommentDiscussion, p.fg_muted),
        EventKind::Push => (Octicon::GitCommit, p.fg_muted),
    }
}

pub(super) struct Feed {
    account: u64,
    login: String,
    pub(super) filter: FeedFilter,
    pub(super) shown: usize,
    expanded: HashSet<String>,
    pub(super) groups: Vec<Group>,
    pub(super) filtered: Vec<usize>,
    newest_at: Option<String>,
    events_key: Option<String>,
    cards_want: Option<Want>,
    cards_key: Option<String>,
    pub(super) repo_cards: HashMap<String, FeedRepo>,
    starred: HashMap<String, bool>,
    refused: Vec<(OutboxEntry, String)>,
}

impl Feed {
    pub(super) fn new(account: u64, cx: &App) -> Self {
        let h = hub(cx).read(cx);
        let login = h.account(account).map(|a| a.login.clone()).unwrap_or_default();
        let filter = h.store.setting::<FeedFilter>(&filter_key(account)).ok().flatten().unwrap_or_default();
        let events_key = (!login.is_empty()).then(|| wants::received_events(&login).key());
        Self {
            account,
            login,
            filter,
            shown: PAGE_SIZE,
            expanded: HashSet::new(),
            groups: Vec::new(),
            filtered: Vec::new(),
            newest_at: None,
            events_key,
            cards_want: None,
            cards_key: None,
            repo_cards: HashMap::new(),
            starred: HashMap::new(),
            refused: Vec::new(),
        }
    }

    pub(super) fn watches_key(&self, key: &str) -> bool {
        self.events_key.as_deref() == Some(key) || self.cards_key.as_deref() == Some(key)
    }

    pub(super) fn ask(&self, max_age: u64, cx: &App) {
        if self.login.is_empty() {
            return;
        }
        let engine = &hub(cx).read(cx).engine;
        let want = wants::received_events(&self.login);
        match max_age {
            0 => engine.renew(self.account, want),
            _ => engine.want(self.account, want, Priority::Now, max_age),
        }
        if let Some(cards) = &self.cards_want {
            match max_age {
                0 => engine.renew(self.account, cards.clone()),
                _ => engine.want(self.account, cards.clone(), Priority::Now, max_age),
            }
        }
    }

    pub(super) fn set_filter(&mut self, filter: FeedFilter, cx: &App) {
        if self.filter == filter {
            return;
        }
        self.filter = filter;
        self.shown = PAGE_SIZE;
        let store = hub(cx).read(cx).store.clone();
        let _ = store.set_account_setting(self.account, &filter_key(self.account), &filter);
        self.rebuild_filtered(cx);
    }

    pub(super) fn show_more(&mut self, cx: &App) {
        self.shown = self.shown.saturating_add(PAGE_SIZE);
        self.request_visible_cards(cx);
    }

    pub(super) fn toggle_expand(&mut self, group_id: String, cx: &App) {
        if !self.expanded.remove(&group_id) {
            self.expanded.insert(group_id);
        }
        self.request_visible_cards(cx);
    }

    pub(super) fn reload(&mut self, cx: &App) {
        let store = hub(cx).read(cx).store.clone();
        if let Some(key) = &self.events_key
            && let Ok(Some(events)) = store.page_as::<Vec<Event>>(self.account, key)
        {
            self.groups = group_events(&events);
            self.newest_at = self.groups.first().map(|g| g.newest_at.clone()).filter(|s| !s.is_empty());
        }
        self.rebuild_filtered(cx);
        self.read_cards(&store);
        self.sync_outbox(&store);
    }

    pub(super) fn sync_outbox(&mut self, store: &Store) {
        let entries = store.outbox(Some(self.account)).unwrap_or_default();
        let mut refused_list = Vec::new();
        for entry in entries.into_iter().filter(|e| e.state == OutboxState::Failed) {
            let Ok(Action::Star { repo, starred }) = serde_json::from_str::<Action>(&entry.action) else { continue };
            let lower = repo.to_ascii_lowercase();
            let shown = self.repo_cards.contains_key(&lower);
            let had = self.starred.keys().any(|k| k.eq_ignore_ascii_case(&repo));
            if shown || had {
                self.starred.retain(|k, _| !k.eq_ignore_ascii_case(&repo));
                let verb = if starred { "star" } else { "unstar" };
                refused_list.push((entry, format!("Couldn't {verb} {repo}")));
            }
        }
        self.refused = refused_list;
    }

    fn rebuild_filtered(&mut self, cx: &App) {
        self.filtered =
            self.groups.iter().enumerate().filter(|(_, g)| self.filter.matches(g.kind)).map(|(i, _)| i).collect();
        self.request_visible_cards(cx);
    }

    fn request_visible_cards(&mut self, cx: &App) {
        let visible: Vec<Group> =
            self.filtered.iter().take(self.shown).filter_map(|&i| self.groups.get(i).cloned()).collect();
        let repos = card_repos(&visible);
        let next = wants::repo_cards(&repos);
        let next_key = next.as_ref().map(Want::key);
        if next_key != self.cards_key {
            self.cards_want = next.clone();
            self.cards_key = next_key;
            if let Some(want) = next {
                let store = hub(cx).read(cx).store.clone();
                self.read_cards(&store);
                hub(cx).read(cx).engine.want(self.account, want, Priority::Now, MAX_AGE);
            }
        }
    }

    fn read_cards(&mut self, store: &Store) {
        let Some(key) = &self.cards_key else { return };
        if let Ok(Some(ans)) = store.page_as::<FeedReposAnswer>(self.account, key) {
            for repo in ans.into_values().flatten() {
                if !repo.name_with_owner.is_empty() {
                    self.repo_cards.insert(repo.name_with_owner.to_ascii_lowercase(), repo);
                }
            }
        }
    }

    pub(super) fn star(&mut self, repo: String, starred: bool, cx: &App) {
        self.starred.insert(repo.clone(), starred);
        send_star(self.account, repo, starred, cx);
    }

    pub(super) fn render<V: 'static>(&self, actions: FeedActions, cx: &Context<V>) -> AnyElement {
        let FeedActions { on_filter, on_more, on_toggle, on_star, on_retry } = actions;
        let p = cx.palette();
        let now = time::now();
        let h = hub(cx).read(cx);
        let state = self.events_key.as_deref().map(|k| h.engine.page_state(self.account, k)).unwrap_or_default();
        let offline = !self.groups.is_empty() && h.engine.status(self.account).health == Health::Offline;

        let filters = hstack(4.).flex_wrap().children(FeedFilter::ALL.into_iter().map(|opt| {
            let active = opt == self.filter;
            let cb = on_filter.clone();
            let btn =
                Button::new(SharedString::from(format!("feed-filter-{}", opt.label()))).xsmall().label(opt.label());
            let btn = if active { btn.primary() } else { btn.ghost() };
            btn.on_click(move |_, _, cx| cb(opt, cx))
        }));

        let newest = self
            .newest_at
            .as_deref()
            .map(|ts| time::ago(ts, now))
            .filter(|s| !s.is_empty())
            .map(|ago| format!("Newest {ago} · GitHub sends activity with up to six hours of delay."))
            .unwrap_or_else(|| "GitHub sends activity with up to six hours of delay.".into());

        let head = vstack(8.)
            .px(px(16.))
            .py(px(12.))
            .bg(color(p.bg_muted))
            .child(
                hstack(8.)
                    .flex_wrap()
                    .child(octicon(Octicon::Rss, p.fg_muted))
                    .child(strong("Activity"))
                    .child(div().flex_1())
                    .child(filters),
            )
            .child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(newest));

        let body: AnyElement = if self.groups.is_empty() {
            if state.loading {
                hstack(8.)
                    .px(px(16.))
                    .py(px(20.))
                    .border_t_1()
                    .border_color(color(p.border_muted))
                    .text_size(px(13.))
                    .text_color(color(p.fg_muted))
                    .child(Spinner::new())
                    .child("Loading activity…")
                    .into_any_element()
            } else if let Some(err) = state.error {
                hstack(10.)
                    .px(px(16.))
                    .py(px(16.))
                    .border_t_1()
                    .border_color(color(p.border_muted))
                    .child(div().flex_1().text_size(px(13.)).text_color(color(p.fg_danger)).child(err.to_string()))
                    .child(Button::new("feed-retry").small().label("Try again").on_click(move |_, _, cx| on_retry(cx)))
                    .into_any_element()
            } else {
                let explore = leads_to(
                    div()
                        .id("feed-empty-explore")
                        .aria_label("Explore repositories")
                        .text_size(px(13.))
                        .text_color(color(p.fg_accent))
                        .hover(|s| s.underline())
                        .child("Explore"),
                    self.account,
                    Route::Explore,
                );
                hstack(8.)
                    .px(px(16.))
                    .py(px(16.))
                    .border_t_1()
                    .border_color(color(p.border_muted))
                    .text_size(px(13.))
                    .text_color(color(p.fg_muted))
                    .child("Follow people and watch repositories to see what they do.")
                    .child(explore)
                    .into_any_element()
            }
        } else if self.filtered.is_empty() {
            div()
                .px(px(16.))
                .py(px(16.))
                .border_t_1()
                .border_color(color(p.border_muted))
                .text_size(px(13.))
                .text_color(color(p.fg_muted))
                .child("No matching activity.")
                .into_any_element()
        } else {
            let visible_count = self.filtered.len().min(self.shown);
            // A repository has its card once, where it comes first.
            let mut carded = HashSet::new();
            let rows = self.filtered.iter().take(visible_count).enumerate().map(|(row_i, &gi)| {
                let group = &self.groups[gi];
                let card = group.shows_card()
                    && !group.by_actor_stars
                    && group.events.first().is_some_and(|e| carded.insert(e.repo.name.to_ascii_lowercase()));
                self.render_row(row_i, group, card, on_toggle.clone(), on_star.clone(), cx)
            });
            let remaining = self.filtered.len().saturating_sub(visible_count);
            vstack(0.)
                .children(refused::banners(&self.refused, cx).map(|b| div().px(px(16.)).pt(px(10.)).child(b)))
                .when(offline, |d| {
                    d.child(
                        div()
                            .px(px(16.))
                            .py(px(8.))
                            .border_t_1()
                            .border_color(color(p.border_muted))
                            .text_size(px(12.))
                            .text_color(color(p.fg_muted))
                            .child("Offline — showing saved activity."),
                    )
                })
                .children(rows)
                .when(remaining > 0, |d| {
                    let cb = on_more.clone();
                    d.child(
                        div()
                            .px(px(16.))
                            .py(px(10.))
                            .border_t_1()
                            .border_color(color(p.border_muted))
                            .flex()
                            .justify_center()
                            .child(
                                Button::new("feed-show-more")
                                    .small()
                                    .ghost()
                                    .label(format!("Show more ({remaining} left)"))
                                    .on_click(move |_, _, cx| cb(cx)),
                            ),
                    )
                })
                .into_any_element()
        };

        vstack(0.)
            .rounded(px(8.))
            .border_1()
            .border_color(color(p.border_default))
            .overflow_hidden()
            .child(head)
            .child(body)
            .into_any_element()
    }

    fn render_row(
        &self,
        row_i: usize,
        group: &Group,
        with_card: bool,
        on_toggle: OnToggle,
        on_star: OnStar,
        cx: &App,
    ) -> AnyElement {
        let p = cx.palette();
        let Some(first) = group.events.first() else { return Empty.into_any_element() };
        let (icon, tint) = kind_icon(group.kind, p);
        let when = time::ago(&group.newest_at, time::now());

        let parts = sentence(group);
        let line = div().flex().flex_wrap().items_center().text_size(px(14.)).line_height(px(20.)).children(
            parts.into_iter().enumerate().map(|(pi, part)| match part {
                Part::Text(text) => div().text_color(color(p.fg_muted)).child(text).into_any_element(),
                Part::Link { label, route, card } => {
                    let el = div()
                        .id(("feed-link", row_i * 32 + pi))
                        .aria_label(label.clone())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(p.fg_default))
                        .hover(|s| s.text_color(color(p.fg_accent)).underline())
                        .child(label);
                    let linked = leads_to(el, self.account, route);
                    match card {
                        Some(subject) => cards::pointed(linked, self.account, subject).into_any_element(),
                        None => linked.into_any_element(),
                    }
                }
            }),
        );

        let expanded = self.expanded.contains(&group.id);
        let fold_btn = group.by_actor_stars.then(|| {
            let gid = group.id.clone();
            Button::new(("feed-fold", row_i))
                .xsmall()
                .ghost()
                .label(if expanded { "Hide" } else { "Show" })
                .on_click(move |_, _, cx| on_toggle(gid.clone(), cx))
        });

        // Single-repo card for Watch (not actor-grouped), CreateRepo, Public, or Release.
        let single_card = with_card
            .then(|| self.repo_cards.get(&first.repo.name.to_ascii_lowercase()))
            .flatten()
            .map(|card| self.render_card(row_i * 16, card, on_star.clone(), cx));

        // Folded-out cards (or links if card not loaded yet) when an actor-stars group is expanded.
        let multi_cards = (group.by_actor_stars && expanded).then(|| {
            let repos = group.repos();
            vstack(8.).children(repos.into_iter().enumerate().map(|(ci, name)| {
                if let Some(card) = self.repo_cards.get(&name.to_ascii_lowercase()) {
                    self.render_card(row_i * 16 + ci + 1, card, on_star.clone(), cx)
                } else {
                    let link = div()
                        .id(("feed-star-repo", row_i * 16 + ci))
                        .aria_label(name.to_string())
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(p.fg_accent))
                        .hover(|s| s.underline())
                        .child(name.to_string());
                    cards::pointed(
                        leads_to(link, self.account, Route::Repo(name.to_string())),
                        self.account,
                        Subject::Repo { repo: name.to_string() },
                    )
                    .into_any_element()
                }
            }))
        });

        let pic = avatar(self.account, &first.actor.avatar_url, 24., cx);

        vstack(8.)
            .w_full()
            .px(px(16.))
            .py(px(12.))
            .border_t_1()
            .border_color(color(p.border_muted))
            .child(
                hstack(10.)
                    .items_start()
                    .child(div().pt(px(2.)).flex_none().child(pic))
                    .child(
                        vstack(2.)
                            .flex_1()
                            .min_w_0()
                            .child(hstack(6.).items_center().child(octicon(icon, tint)).child(line))
                            .when(!when.is_empty(), |d| {
                                d.child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(when))
                            }),
                    )
                    .children(fold_btn),
            )
            .children(single_card.map(|c| div().pl(px(34.)).child(c)))
            .children(multi_cards.map(|c| div().pl(px(34.)).child(c)))
            .into_any_element()
    }

    fn render_card(&self, id_seed: usize, card: &FeedRepo, on_star: OnStar, cx: &App) -> AnyElement {
        let p = cx.palette();
        let name = card.name_with_owner.clone();
        let starred = self
            .starred
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&name))
            .map(|(_, &v)| v)
            .unwrap_or(card.viewer_has_starred);
        let stars = match (card.viewer_has_starred, starred) {
            (false, true) => card.stargazer_count + 1,
            (true, false) => card.stargazer_count.saturating_sub(1),
            _ => card.stargazer_count,
        };

        let title = leads_to(
            div()
                .id(("feed-card-title", id_seed))
                .aria_label(name.clone())
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(p.fg_accent))
                .hover(|s| s.underline())
                .child(name.clone()),
            self.account,
            Route::Repo(name.clone()),
        );
        let title = cards::pointed(title, self.account, Subject::Repo { repo: name.clone() });

        let star_repo = name.clone();
        let star_btn = Button::new(("feed-card-star", id_seed))
            .xsmall()
            .child(
                hstack(4.)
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

        vstack(6.)
            .w_full()
            .p(px(12.))
            .rounded(px(6.))
            .border_1()
            .border_color(color(p.border_muted))
            .bg(color(p.bg_muted))
            .child(hstack(8.).w_full().child(title).child(div().flex_1()).child(star_btn))
            .children(card.description.as_deref().map(one_line).filter(|s| !s.is_empty()).map(|desc| {
                div().text_size(px(13.)).line_height(px(18.)).text_color(color(p.fg_muted)).truncate().child(desc)
            }))
            .child(
                hstack(12.)
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .children(
                        card.primary_language.as_ref().filter(|l| !l.name.is_empty()).map(|lang| {
                            language_dot(&lang.name, lang.hex().unwrap_or_else(|| language_color(&lang.name)))
                        }),
                    )
                    .child(
                        leads_to(
                            hstack(4.)
                                .id(("feed-card-stars", id_seed))
                                .aria_label(format!("{stars} stars"))
                                .child(octicon(Octicon::Star, p.fg_muted))
                                .child(format_count(stars)),
                            self.account,
                            Route::Stargazers(name.clone()),
                        )
                        .hover(|s| s.text_color(color(p.fg_link))),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use github::feed::{
        EventActor, EventDiscussion, EventForkee, EventIssue, EventPull, EventRelease, EventRepo, Payload,
    };

    use super::*;

    fn plain(parts: &[Part]) -> String {
        parts
            .iter()
            .map(|p| match p {
                Part::Text(t) | Part::Link { label: t, .. } => t.as_str(),
            })
            .collect()
    }

    fn make(id: &str, kind: &str, actor: &str, repo: &str, payload: Payload) -> Event {
        Event {
            id: id.into(),
            kind: kind.into(),
            actor: EventActor { login: actor.into(), avatar_url: String::new() },
            repo: EventRepo { name: repo.into() },
            created_at: "2026-12-26T12:00:00Z".into(),
            payload,
            ..Default::default()
        }
    }

    #[test]
    fn sentences_cover_all_ten_kinds_and_omitted_titles() {
        let cases = [
            (vec![make("1", "WatchEvent", "mona", "acme/rocket", Payload::default())], "mona starred acme/rocket"),
            (
                vec![
                    make("1", "WatchEvent", "mona", "acme/rocket", Payload::default()),
                    make("2", "WatchEvent", "ada", "acme/rocket", Payload::default()),
                    make("3", "WatchEvent", "linus", "acme/rocket", Payload::default()),
                    make("4", "WatchEvent", "priya", "acme/rocket", Payload::default()),
                ],
                "mona and 3 others starred acme/rocket",
            ),
            (
                vec![
                    make("1", "WatchEvent", "ada", "acme/a", Payload::default()),
                    make("2", "WatchEvent", "ada", "acme/b", Payload::default()),
                    make("3", "WatchEvent", "ada", "acme/c", Payload::default()),
                ],
                "ada starred 3 repositories",
            ),
            (
                vec![make(
                    "1",
                    "ForkEvent",
                    "mina",
                    "acme/rocket",
                    Payload { forkee: Some(EventForkee { full_name: "mina/rocket".into() }), ..Default::default() },
                )],
                "mina forked mina/rocket from acme/rocket",
            ),
            (
                vec![make(
                    "1",
                    "CreateEvent",
                    "linus",
                    "linus/bench",
                    Payload { ref_type: Some("repository".into()), ..Default::default() },
                )],
                "linus created a repository linus/bench",
            ),
            (
                vec![make(
                    "1",
                    "ReleaseEvent",
                    "priya",
                    "acme/rocket",
                    Payload {
                        release: Some(EventRelease { tag_name: "v2.0".into(), name: Some("v2.0".into()) }),
                        ..Default::default()
                    },
                )],
                "priya released v2.0 of acme/rocket",
            ),
            (
                vec![make("1", "PublicEvent", "priya", "acme/ground", Payload::default())],
                "priya made acme/ground public",
            ),
            // PullRequestEvent without title still works using #number.
            (
                vec![make(
                    "1",
                    "PullRequestEvent",
                    "linus",
                    "acme/rocket",
                    Payload {
                        action: Some("opened".into()),
                        number: Some(42),
                        pull_request: Some(EventPull { number: 42, title: None, merged: None }),
                        ..Default::default()
                    },
                )],
                "linus opened a pull request #42 in acme/rocket",
            ),
            (
                vec![make(
                    "1",
                    "IssuesEvent",
                    "mina",
                    "acme/rocket",
                    Payload {
                        action: Some("closed".into()),
                        issue: Some(EventIssue { number: 7, title: None }),
                        ..Default::default()
                    },
                )],
                "mina closed an issue #7 in acme/rocket",
            ),
            (
                vec![make(
                    "1",
                    "MemberEvent",
                    "mona",
                    "acme/rocket",
                    Payload {
                        member: Some(EventActor { login: "mina".into(), avatar_url: String::new() }),
                        ..Default::default()
                    },
                )],
                "mona added mina to acme/rocket",
            ),
            (
                vec![make(
                    "1",
                    "DiscussionEvent",
                    "ada",
                    "acme/rocket",
                    Payload { discussion: Some(EventDiscussion { number: 101, title: None }), ..Default::default() },
                )],
                "ada started a discussion #101 in acme/rocket",
            ),
            // PushEvent without commits or size still works.
            (
                vec![make(
                    "1",
                    "PushEvent",
                    "ada",
                    "acme/rocket",
                    Payload { r#ref: Some("refs/heads/main".into()), ..Default::default() },
                )],
                "ada pushed to main of acme/rocket",
            ),
        ];

        for (events, expected) in cases {
            let groups = group_events(&events);
            assert_eq!(groups.len(), 1);
            assert_eq!(plain(&sentence(&groups[0])), expected);
        }
    }
}
