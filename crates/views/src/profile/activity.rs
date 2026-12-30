//! Contribution activity below the graph on a person's Overview tab: month by month
//! (skipping empty months from the loaded calendar) or filtered to a single clicked day.

use github::graph::RepoName;
use github::profile::{Contributions, ContributionsAnswer, InRepo, NewRepo};
use gpui_kit::{prelude::*, *};
use sync::profile as wants;
use ui::{ActiveLook, Button, ButtonVariants, Octicon, color, octicon, time};

use super::{ProfilePage, Row, private_mark};
use crate::{
    Route,
    bits::{hstack, language_dot, leads_to, strong, vstack},
    cards::{self, Subject},
    hub,
    sign_in::SignInAgain,
};

/// Current UTC date `(year, month, day)`.
pub(super) fn today_utc() -> (i32, u32, u32) {
    let iso = time::iso_day(time::now());
    let y = iso.get(0..4).and_then(|s| s.parse().ok()).unwrap_or(2026);
    let m = iso.get(5..7).and_then(|s| s.parse().ok()).unwrap_or(1);
    let d = iso.get(8..10).and_then(|s| s.parse().ok()).unwrap_or(1);
    (y, m, d)
}

/// `"Contributions on 3 December 2026"` for `"2026-12-03"`.
pub(super) fn format_day_title(day: &str) -> String {
    let y = day.get(0..4).and_then(|s| s.parse::<i32>().ok()).unwrap_or(2026);
    let m = day.get(5..7).and_then(|s| s.parse::<u32>().ok()).unwrap_or(1);
    let d = day.get(8..10).and_then(|s| s.parse::<u32>().ok()).unwrap_or(1);
    format!("Contributions on {d} {}", time::month_name(y, m))
}

fn plural(n: u64, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

fn several(n: u64, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

fn pr_icon(state: &str, is_draft: bool, cx: &App) -> (Octicon, u32) {
    let p = cx.palette();
    if is_draft {
        (Octicon::GitPullRequestDraft, p.fg_muted)
    } else {
        match state {
            "MERGED" => (Octicon::GitMerge, p.fg_done),
            "CLOSED" => (Octicon::GitPullRequestClosed, p.fg_closed),
            _ => (Octicon::GitPullRequest, p.fg_open),
        }
    }
}

fn issue_icon(state: &str, cx: &App) -> (Octicon, u32) {
    let p = cx.palette();
    match state {
        "CLOSED" => (Octicon::IssueClosed, p.fg_done),
        _ => (Octicon::IssueOpened, p.fg_open),
    }
}

/// What a stretch of activity is about.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Period {
    /// Indexed into `shown_months`.
    Month(usize),
    /// The day picked in the graph.
    Day,
}

/// One row of a period. A busy month has hundreds of lines, and a list draws a row whole as soon as
/// any of it shows, so every line is a row of its own.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Part {
    Title,
    /// Still loading, an error, or no activity.
    Nothing,
    Head(Event),
    /// The place of a repository, and of a pull request or issue in it.
    Line(Event, usize, Option<usize>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Event {
    Commits,
    Repos,
    Pulls,
    Reviews,
    Issues,
    /// In private repositories that GitHub doesn't name.
    Hidden,
}

impl Event {
    const ALL: [Event; 6] = [Event::Commits, Event::Repos, Event::Pulls, Event::Reviews, Event::Issues, Event::Hidden];

    fn happened(self, did: &Contributions) -> bool {
        match self {
            Event::Commits => !did.commit_contributions_by_repository.is_empty(),
            Event::Repos => did.repository_contributions.total_count > 0,
            Event::Pulls => !did.pull_request_contributions_by_repository.is_empty(),
            Event::Reviews => !did.pull_request_review_contributions_by_repository.is_empty(),
            Event::Issues => !did.issue_contributions_by_repository.is_empty(),
            Event::Hidden => did.restricted_contributions_count > 0,
        }
    }

    fn icon(self) -> Octicon {
        match self {
            Event::Commits => Octicon::RepoPush,
            Event::Repos => Octicon::Repo,
            Event::Pulls => Octicon::GitPullRequest,
            Event::Reviews => Octicon::Eye,
            Event::Issues => Octicon::IssueOpened,
            Event::Hidden => Octicon::Lock,
        }
    }

    fn fold_key(self, period_id: &str) -> Option<String> {
        let kind = match self {
            Event::Commits => "commits",
            Event::Repos => "repos",
            Event::Pulls => "prs",
            Event::Reviews => "reviews",
            Event::Issues => "issues",
            Event::Hidden => return None,
        };
        Some(format!("{period_id}:{kind}"))
    }

    fn says(self, did: &Contributions) -> String {
        let places = |n: usize| several(n as u64, "repository", "repositories");
        match self {
            Event::Commits => {
                let repos = &did.commit_contributions_by_repository;
                let total = repos.iter().map(|r| r.contributions.total_count).sum();
                format!("Created {} in {}", plural(total, "commit"), places(repos.len()))
            }
            Event::Repos => {
                let total = did.repository_contributions.total_count;
                format!("Created {}", several(total, "repository", "repositories"))
            }
            Event::Pulls => {
                let repos = &did.pull_request_contributions_by_repository;
                let total = repos.iter().map(|r| r.contributions.total_count).sum();
                format!("Opened {} in {}", plural(total, "pull request"), places(repos.len()))
            }
            Event::Reviews => {
                let repos = &did.pull_request_review_contributions_by_repository;
                let total = repos.iter().map(|r| r.contributions.total_count).sum();
                format!("Reviewed {} in {}", plural(total, "pull request"), places(repos.len()))
            }
            Event::Issues => {
                let repos = &did.issue_contributions_by_repository;
                let total = repos.iter().map(|r| r.contributions.total_count).sum();
                format!("Opened {} in {}", plural(total, "issue"), places(repos.len()))
            }
            Event::Hidden => {
                format!("{} in private repositories", plural(did.restricted_contributions_count, "contribution"))
            }
        }
    }

    /// The lines below its head. GitHub leaves out what the viewer may not see.
    fn lines(self, did: &Contributions) -> Vec<Part> {
        let grouped = |group: usize, known: Vec<bool>| {
            let items = known.into_iter().enumerate().filter(|(_, known)| *known);
            std::iter::once(Part::Line(self, group, None))
                .chain(items.map(move |(item, _)| Part::Line(self, group, Some(item))))
        };
        let pulls = |repos: &[github::profile::PrInRepo]| {
            let known = |r: &github::profile::PrInRepo| {
                let nodes = r.contributions.nodes.iter().map(|n| n.as_ref().map(|n| &n.pull_request));
                nodes.map(|pr| pr.is_some_and(|pr| pr.number > 0 || !pr.title.is_empty())).collect()
            };
            repos.iter().enumerate().flat_map(|(i, r)| grouped(i, known(r))).collect()
        };
        match self {
            Event::Commits => {
                (0..did.commit_contributions_by_repository.len()).map(|i| Part::Line(self, i, None)).collect()
            }
            Event::Repos => {
                let nodes = did.repository_contributions.nodes.iter().enumerate();
                nodes.filter(|(_, node)| node.is_some()).map(|(i, _)| Part::Line(self, i, None)).collect()
            }
            Event::Pulls => pulls(&did.pull_request_contributions_by_repository),
            Event::Reviews => pulls(&did.pull_request_review_contributions_by_repository),
            Event::Issues => {
                let repos = did.issue_contributions_by_repository.iter().enumerate();
                let known = |r: &github::profile::IssueInRepo| {
                    let nodes = r.contributions.nodes.iter().map(|n| n.as_ref().map(|n| &n.issue));
                    nodes.map(|issue| issue.is_some_and(|i| i.number > 0 || !i.title.is_empty())).collect()
                };
                repos.flat_map(|(i, r)| grouped(i, known(r))).collect()
            }
            Event::Hidden => vec![],
        }
    }
}

impl ProfilePage {
    pub(super) fn ask_activity(&mut self, force: bool, cx: &App) {
        if self.is_org() {
            return;
        }
        let login = self.login.clone();
        let today = today_utc();
        if let Some(day) = self.selected_day.clone() {
            let max_age = if force { 0 } else { wants::day_max_age(&day, today) };
            self.want(wants::activity_day(&login, &day, self.organization.as_deref()), max_age, cx);
        } else {
            for &(year, month) in &self.shown_months.clone() {
                let max_age = if force { 0 } else { wants::month_max_age(year, month, today) };
                self.want(wants::activity(&login, year, month, self.organization.as_deref()), max_age, cx);
            }
        }
    }

    pub(super) fn reload_activity(&mut self, cx: &App) {
        if self.is_org() {
            self.day_activity = None;
            self.months.clear();
            return;
        }
        let hub = hub(cx).read(cx);
        let (account, login) = (self.account, &self.login);
        if let Some(day) = &self.selected_day {
            // Read strictly for the currently selected day so no other period can leak under this title.
            let answer = hub
                .saved::<ContributionsAnswer>(account, &wants::activity_day(login, day, self.organization.as_deref()));
            self.day_activity = answer.and_then(|a| a.user.as_ref().map(|u| u.contributions_collection.clone()));
        } else {
            self.day_activity = None;
            self.months = self
                .shown_months
                .iter()
                .map(|&(year, month)| {
                    let answer = hub.saved::<ContributionsAnswer>(
                        account,
                        &wants::activity(login, year, month, self.organization.as_deref()),
                    )?;
                    answer.user.as_ref().map(|u| u.contributions_collection.clone())
                })
                .collect();
        }
    }

    pub(super) fn select_day(&mut self, day: Option<String>, cx: &mut Context<Self>) {
        self.selected_day = day.clone();
        self.day_activity = None;
        self.calendar.update(cx, |view, cx| view.set_selected(day, cx));
        self.ask_activity(false, cx);
        self.reload(cx);
    }

    pub(super) fn can_show_more_activity(&self) -> bool {
        if self.is_org() || self.selected_day.is_some() {
            return false;
        }
        let Some(&last) = self.shown_months.last() else {
            return false;
        };
        if self.calendar_data.is_none()
            && self.months.last().and_then(Option::as_ref).is_some_and(|c| !c.has_activity_in_the_past)
        {
            return false;
        }
        wants::next_active_month(last, self.year, self.calendar_data.as_ref(), today_utc()).is_some()
    }

    pub(super) fn show_more_activity(&mut self, cx: &mut Context<Self>) {
        let Some(&last) = self.shown_months.last() else {
            return;
        };
        let today = today_utc();
        let Some(next) = wants::next_active_month(last, self.year, self.calendar_data.as_ref(), today) else {
            return;
        };
        self.shown_months.push(next);
        self.months.push(None);
        // Only ask for the newly appended month so "Show more activity" makes one request.
        let want = wants::activity(&self.login, next.0, next.1, self.organization.as_deref());
        self.want(want, wants::month_max_age(next.0, next.1, today), cx);
        self.reload(cx);
    }

    fn toggle_activity_fold(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&key) {
            self.collapsed.insert(key);
        }
        self.arrange(cx);
    }

    fn activity_in(&self, period: Period) -> Option<&Contributions> {
        match period {
            Period::Month(index) => self.months.get(index)?.as_ref(),
            Period::Day => self.day_activity.as_ref(),
        }
    }

    /// `2026-12` or `2026-12-03`, for ids and folds.
    fn period_id(&self, period: Period) -> Option<String> {
        match period {
            Period::Month(index) => self.shown_months.get(index).map(|(year, month)| format!("{year:04}-{month:02}")),
            Period::Day => self.selected_day.clone(),
        }
    }

    /// The rows of one month or day.
    pub(super) fn activity_rows(&self, period: Period) -> Vec<Row> {
        let row = |part, last| Row::Activity { period, part, last };
        let mut rows = vec![row(Part::Title, false)];
        if let (Some(did), Some(id)) = (self.activity_in(period), self.period_id(period)) {
            for event in Event::ALL.into_iter().filter(|event| event.happened(did)) {
                let folded = event.fold_key(&id).is_some_and(|key| self.collapsed.contains(&key));
                let lines = if folded { vec![] } else { event.lines(did) };
                rows.push(row(Part::Head(event), lines.is_empty()));
                let last = lines.len().saturating_sub(1);
                rows.extend(lines.into_iter().enumerate().map(|(i, line)| row(line, i == last)));
            }
        }
        if rows.len() == 1 {
            rows.push(row(Part::Nothing, true));
        }
        rows
    }

    pub(super) fn activity_row(&self, period: Period, part: Part, last: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(id) = self.period_id(period) else { return div().into_any_element() };
        match (part, self.activity_in(period)) {
            (Part::Title, _) => self.period_title(period, cx),
            (Part::Nothing, did) => self.period_nothing(period, &id, did.is_some(), cx),
            (Part::Head(event), Some(did)) => self.event_head(period, &id, event, did, last, cx),
            (Part::Line(event, group, item), Some(did)) => {
                let line = self.event_line(&id, event, group, item, did, cx);
                let content = div().flex_1().min_w_0().pb(px(if last { 20. } else { 8. })).children(line);
                timeline(cx).child(div().w(px(32.)).flex_none()).child(content).into_any_element()
            }
            _ => div().into_any_element(),
        }
    }

    /// What someone did, foldable by a click if there are lines below it.
    fn event_head(
        &self,
        period: Period,
        period_id: &str,
        event: Event,
        did: &Contributions,
        last: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = cx.palette();
        let text = event.says(did);
        let key = event.fold_key(period_id);
        let folded = key.as_ref().is_some_and(|key| self.collapsed.contains(key));
        let heading: AnyElement = match key {
            Some(key) if folded || !last => {
                let chevron = if folded { Octicon::ChevronRight } else { Octicon::ChevronDown };
                hstack(6.)
                    .id(SharedString::from(format!("fold-{key}")))
                    .role(Role::Button)
                    .aria_label(text.clone())
                    .cursor_pointer()
                    .text_size(px(16.))
                    .hover(|s| s.text_color(color(p.fg_link)))
                    .child(div().flex_1().min_w_0().child(text))
                    .child(octicon(chevron, p.fg_muted))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_activity_fold(key.clone(), cx)))
                    .into_any_element()
            }
            _ => div().text_size(px(16.)).child(text).into_any_element(),
        };
        let hint = (event == Event::Hidden && self.offers_sign_in(period, did, cx)).then(|| {
            div()
                .id("sign-in-again")
                .role(Role::Button)
                .aria_label("Sign in again")
                .cursor_pointer()
                .text_color(color(p.fg_link))
                .hover(|s| s.underline())
                .on_click(|_, window, cx| window.dispatch_action(Box::new(SignInAgain::default()), cx))
                .child("Sign in again to see which ones")
        });
        let badge = div()
            .size(px(32.))
            .flex_none()
            .rounded_full()
            .border_2()
            .border_color(color(p.bg_default))
            .bg(color(p.timeline_badge_bg))
            .flex()
            .items_center()
            .justify_center()
            .child(octicon(event.icon(), p.fg_muted));
        let content = vstack(8.).flex_1().min_w_0().pt(px(4.)).child(heading).children(hint);
        timeline(cx)
            .when(last, |d| d.pb(px(20.)))
            .child(badge)
            .child(content.when(!last, |d| d.pb(px(8.))))
            .into_any_element()
    }

    fn offers_sign_in(&self, period: Period, did: &Contributions, cx: &App) -> bool {
        match period {
            Period::Month(index) => self.names_need_sign_in(index, cx),
            Period::Day => {
                self.profile.as_ref().is_some_and(|pr| pr.is_viewer)
                    && did.restricted_contributions_count > 0
                    && hub(cx).read(cx).engine.has_scope(self.account, "read:user") == Some(false)
            }
        }
    }

    fn commit_repo_link(&self, id: impl Into<ElementId>, repo: &str, cx: &App) -> Stateful<Div> {
        let p = cx.palette();
        let route = Route::CommitsBy { repo: repo.into(), author: self.login.clone() };
        let link = div().id(id).aria_label(format!("Commits in {repo}")).min_w_0().truncate();
        cards::pointed(
            leads_to(link, self.account, route)
                .text_color(color(p.fg_link))
                .hover(|s| s.underline())
                .child(repo.to_string()),
            self.account,
            Subject::Repo { repo: repo.into() },
        )
    }

    /// One line below the head of an event. `item` is a pull request or an issue in the repository `group`.
    fn event_line(
        &self,
        period_id: &str,
        event: Event,
        group: usize,
        item: Option<usize>,
        did: &Contributions,
        cx: &App,
    ) -> Option<Div> {
        match event {
            Event::Commits => self.commit_line(period_id, group, &did.commit_contributions_by_repository, cx),
            Event::Repos => {
                let new = did.repository_contributions.nodes.get(group)?.as_ref()?;
                Some(self.new_repo_line(&format!("{period_id}-made-{group}"), new, cx))
            }
            Event::Pulls | Event::Reviews => {
                let (groups, kind) = match event {
                    Event::Pulls => (&did.pull_request_contributions_by_repository, "pr"),
                    _ => (&did.pull_request_review_contributions_by_repository, "rev"),
                };
                let (prefix, found) = (format!("{period_id}-{kind}"), groups.get(group)?);
                let Some(item) = item else {
                    let count = plural(found.contributions.total_count, "pull request");
                    return Some(self.group_line(&format!("{prefix}-repo-{group}"), &found.repository, count, cx));
                };
                let node = found.contributions.nodes.get(item)?.as_ref()?;
                let (pr, repo) = (&node.pull_request, &found.repository.name_with_owner);
                let route = Route::Pull { repo: repo.clone(), number: pr.number, tab: Default::default() };
                let icon = pr_icon(&pr.state, pr.is_draft, cx);
                let id = format!("{prefix}-pr-{group}-{item}");
                Some(self.thread_line(id, icon, &pr.title, pr.number, route, &node.occurred_at, cx))
            }
            Event::Issues => {
                let (prefix, found) = (format!("{period_id}-iss"), did.issue_contributions_by_repository.get(group)?);
                let Some(item) = item else {
                    let count = plural(found.contributions.total_count, "issue");
                    return Some(self.group_line(&format!("{prefix}-repo-{group}"), &found.repository, count, cx));
                };
                let node = found.contributions.nodes.get(item)?.as_ref()?;
                let (issue, repo) = (&node.issue, &found.repository.name_with_owner);
                let route = Route::Issue { repo: repo.clone(), number: issue.number };
                let id = format!("{prefix}-issue-{group}-{item}");
                let icon = issue_icon(&issue.state, cx);
                Some(self.thread_line(id, icon, &issue.title, issue.number, route, &node.occurred_at, cx))
            }
            Event::Hidden => None,
        }
    }

    fn commit_line(&self, period_id: &str, index: usize, commits: &[InRepo], cx: &App) -> Option<Div> {
        let p = cx.palette();
        let row = commits.get(index)?;
        let most = commits.iter().map(|r| r.contributions.total_count).max().unwrap_or(1).max(1);
        let n = row.contributions.total_count;
        let id = SharedString::from(format!("{period_id}-commit-{index}"));
        let share = (n as f32 / most as f32).max(0.03);
        let bar = div().h(px(8.)).rounded(px(2.)).w(px(160. * share)).bg(color(p.button_primary_bg_rest));
        Some(
            hstack(8.)
                .text_size(px(14.))
                .child(self.commit_repo_link(id, &row.repository.name_with_owner, cx))
                .when(row.repository.is_private, |d| d.child(private_mark(cx)))
                .child(quiet(plural(n, "commit"), cx))
                .child(div().flex_1())
                .child(div().flex_none().w(px(160.)).child(bar)),
        )
    }

    fn new_repo_line(&self, id: &str, new: &NewRepo, cx: &App) -> Div {
        let p = cx.palette();
        let repo = &new.repository;
        let language = repo.primary_language.as_ref();
        hstack(8.)
            .text_size(px(14.))
            .child(octicon(if repo.is_fork { Octicon::RepoForked } else { Octicon::Repo }, p.fg_muted))
            .child(self.repo_link(SharedString::from(id.to_owned()), &repo.name_with_owner, cx))
            .when(repo.is_private, |d| d.child(private_mark(cx)))
            .child(div().flex_1())
            .children(language.map(|l| language_dot(&l.name, l.hex().unwrap_or(p.fg_muted)).text_size(px(12.))))
            .child(quiet(time::day(&new.occurred_at).unwrap_or_default(), cx))
    }

    /// The repository above its pull requests or issues.
    fn group_line(&self, id: &str, repo: &RepoName, count: String, cx: &App) -> Div {
        hstack(8.)
            .text_size(px(14.))
            .child(self.repo_link(SharedString::from(id.to_owned()), &repo.name_with_owner, cx))
            .when(repo.is_private, |d| d.child(private_mark(cx)))
            .child(quiet(count, cx))
    }

    #[allow(clippy::too_many_arguments)]
    fn thread_line(
        &self,
        id: String,
        (icon, tone): (Octicon, u32),
        title: &str,
        number: u64,
        route: Route,
        occurred_at: &str,
        cx: &App,
    ) -> Div {
        let p = cx.palette();
        let title = if title.is_empty() { format!("#{number}") } else { title.to_owned() };
        let link = div().id(SharedString::from(id)).aria_label(title.clone()).min_w_0().flex_1().truncate();
        let link = leads_to(link, self.account, route).hover(|s| s.text_color(color(p.fg_link)).underline());
        hstack(8.)
            .pl(px(12.))
            .text_size(px(13.))
            .child(octicon(icon, tone))
            .child(link.child(title))
            .child(quiet(time::day(occurred_at).unwrap_or_default(), cx))
    }

    /// What is below the title of a period without anything to show.
    fn period_nothing(&self, period: Period, period_id: &str, answered: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let words = |text: SharedString| div().pb(px(20.)).text_center().text_color(color(p.fg_muted)).child(text);
        if answered {
            return words(format!("{} had no activity in this period.", self.login).into()).into_any_element();
        }
        let want = match period {
            Period::Month(index) => {
                let Some(&(year, month)) = self.shown_months.get(index) else { return div().into_any_element() };
                wants::activity(&self.login, year, month, self.organization.as_deref())
            }
            Period::Day => wants::activity_day(&self.login, period_id, self.organization.as_deref()),
        };
        let state = hub(cx).read(cx).engine.page_state(self.account, &want.key());
        let Some(err) = state.error else {
            // Nothing saved and no error: it's on its way. Saying "no activity" here would be a guess.
            return words("Loading…".into()).into_any_element();
        };
        let retry_id = SharedString::from(format!("retry-{period_id}"));
        let retry = Button::new(retry_id).small().label("Try again").on_click(cx.listener(move |this, _, _, cx| {
            this.want(want.clone(), 0, cx);
            cx.notify();
        }));
        vstack(8.)
            .pb(px(20.))
            .items_center()
            .child(div().text_size(px(13.)).text_color(color(p.fg_muted)).child(err))
            .child(retry)
            .into_any_element()
    }

    fn period_title(&self, period: Period, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let line = div().flex_1().h(px(1.)).bg(color(p.border_muted));
        match period {
            Period::Month(index) => {
                let Some(&(year, month)) = self.shown_months.get(index) else { return div().into_any_element() };
                let first = (index == 0).then(|| div().pb(px(12.)).child(Self::box_label("Contribution activity")));
                let title =
                    hstack(8.).pb(px(16.)).text_size(px(12.)).child(strong(time::month_name(year, month))).child(line);
                vstack(0.).children(first).child(title).into_any_element()
            }
            Period::Day => {
                let clear = Button::new("clear-day")
                    .xsmall()
                    .ghost()
                    .icon(Octicon::X)
                    .accessibility_label("Clear day filter")
                    .tooltip("Clear day filter")
                    .on_click(cx.listener(|this, _, _, cx| this.select_day(None, cx)));
                let day = self.selected_day.as_deref().unwrap_or_default();
                hstack(8.)
                    .pb(px(16.))
                    .child(Self::box_label(format_day_title(day)))
                    .child(clear)
                    .child(line)
                    .into_any_element()
            }
        }
    }
}

/// A row beside the line that joins the events of a period.
fn timeline(cx: &App) -> Div {
    let line = div().absolute().left(px(15.)).top_0().bottom_0().w(px(2.)).bg(color(cx.palette().border_muted));
    div().relative().flex().gap(px(12.)).child(line)
}

/// A count or a date beside what it belongs to.
fn quiet(text: String, cx: &App) -> Div {
    div().flex_none().text_size(px(12.)).text_color(color(cx.palette().fg_muted)).child(text)
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use std::time::Duration;

    use crate::{
        code::testing::{self, until},
        profile::ProfilePage,
        route::ProfileTab,
    };

    use super::*;

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    #[test]
    fn formats_day_title_without_leading_zero() {
        assert_eq!(format_day_title("2026-12-03"), "Contributions on 3 December 2026");
        assert_eq!(format_day_title("2024-02-29"), "Contributions on 29 February 2024");
    }

    #[gpui_kit::test]
    fn clicking_a_day_shows_only_that_day_and_show_more_makes_one_request(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let github = testing::demo(dir.path(), cx);
        until(cx, "first contact", |_| !github.requests().is_empty());

        let (view, vcx) =
            cx.add_window_view(|window, cx| ProfilePage::new(1, "mona-dev".into(), ProfileTab::Overview, window, cx));
        for _ in 0..200 {
            draw(vcx);
            let ready = vcx.update(|_, cx| {
                let page = view.read(cx);
                page.profile.is_some()
                    && page.calendar_data.is_some()
                    && page.months.first().and_then(Option::as_ref).is_some()
            });
            if ready {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        draw(vcx);

        let ready = vcx.update(|_, cx| {
            let page = view.read(cx);
            page.calendar_data.is_some() && page.months.first().and_then(Option::as_ref).is_some()
        });
        assert!(ready, "profile overview loaded with calendar and newest month");

        // 1. Clicking "Show more activity" makes exactly one Activity request.
        github.clear_requests();
        vcx.update(|_, cx| view.update(cx, |this, cx| this.show_more_activity(cx)));
        for _ in 0..200 {
            draw(vcx);
            let loaded_two = vcx.update(|_, cx| {
                let page = view.read(cx);
                page.months.len() == 2 && page.months[1].is_some()
            });
            if loaded_two {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let activity_reqs = github.requests().into_iter().filter(|r| r.body.contains("query Activity")).count();
        assert_eq!(activity_reqs, 1, "Show more activity makes exactly one Activity request");

        // 2. Clicking a day in the graph filters to only that day.
        github.clear_requests();
        let day_pos = vcx.update(|_, cx| {
            let bounds = view.read(cx).calendar.read(cx).drawn_bounds();
            point(bounds.origin.x + px(4.), bounds.origin.y + px(4.))
        });
        vcx.simulate_mouse_down(day_pos, MouseButton::Left, Modifiers::none());
        vcx.simulate_mouse_up(day_pos, MouseButton::Left, Modifiers::none());
        for _ in 0..200 {
            draw(vcx);
            let has_day = vcx.update(|_, cx| {
                let page = view.read(cx);
                page.selected_day.is_some() && page.day_activity.is_some()
            });
            if has_day {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let (selected, only_day_row) = vcx.update(|_, cx| {
            let page = view.read(cx);
            let has_day = page.rows.iter().any(|r| matches!(r, Row::Activity { period: Period::Day, .. }));
            let has_months =
                page.rows.iter().any(|r| matches!(r, Row::Activity { period: Period::Month(_), .. } | Row::MoreMonths));
            (page.selected_day.clone(), has_day && !has_months)
        });
        assert!(selected.is_some(), "clicking a square selects that day");
        assert!(only_day_row, "only the selected day's activity row is shown, not month rows");

        // Second click on the same day clears the filter.
        vcx.simulate_mouse_down(day_pos, MouseButton::Left, Modifiers::none());
        vcx.simulate_mouse_up(day_pos, MouseButton::Left, Modifiers::none());
        draw(vcx);
        let cleared = vcx.update(|_, cx| view.read(cx).selected_day.is_none());
        assert!(cleared, "clicking the selected day again clears the filter");
    }

    #[gpui_kit::test]
    fn a_busy_month_is_drawn_line_by_line_and_folds(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let _github = testing::demo(dir.path(), cx);
        let (view, vcx) =
            cx.add_window_view(|window, cx| ProfilePage::new(1, "priya-ops".into(), ProfileTab::Overview, window, cx));
        let lines = |vcx: &TestAppContext| {
            view.read_with(vcx, |page, _| {
                page.rows.iter().filter(|r| matches!(r, Row::Activity { part: Part::Line(..), .. })).count()
            })
        };
        // 25 repositories with commits, and twice 25 with ten pull requests each.
        until(vcx, "the busy month", |vcx| lines(vcx) == 25 + 2 * 25 * 11);

        // Whatever is in view, no row is much higher than a line of text.
        let list = view.read_with(vcx, |page, _| page.list.clone());
        let first = view.read_with(vcx, |page, _| {
            page.rows.iter().position(|r| matches!(r, Row::Activity { part: Part::Line(..), .. })).unwrap()
        });
        list.scroll_to(ListOffset { item_ix: first, offset_in_item: px(0.) });
        view.update(vcx, |_, cx| cx.notify());
        draw(vcx);
        let heights: Vec<_> =
            (first..first + 10).filter_map(|i| list.bounds_for_item(i)).map(|b| b.size.height).collect();
        assert!(heights.len() > 5 && heights.iter().all(|h| *h > px(0.) && *h < px(60.)), "{heights:?}");

        // Folding the commits takes only their lines, and keeps the place.
        let month = view.read_with(vcx, |page, _| page.period_id(Period::Month(0)).unwrap());
        let key = Event::Commits.fold_key(&month).unwrap();
        list.scroll_to(ListOffset { item_ix: first + 100, offset_in_item: px(5.) });
        view.update(vcx, |page, cx| page.toggle_activity_fold(key.clone(), cx));
        assert_eq!(lines(vcx), 2 * 25 * 11);
        assert_eq!(list.logical_scroll_top().item_ix, first + 75);
        view.update(vcx, |page, cx| page.toggle_activity_fold(key, cx));
        assert_eq!(lines(vcx), 25 + 2 * 25 * 11);
        assert_eq!(list.logical_scroll_top().item_ix, first + 100);
    }
}
