//! Contribution activity below the graph on a person's Overview tab: month by month
//! (skipping empty months from the loaded calendar) or filtered to a single clicked day.

use github::profile::{Contributions, ContributionsAnswer, InRepo, IssueInRepo, NewRepo, PrInRepo};
use gpui_kit::{prelude::*, *};
use sync::{Want, profile as wants};
use ui::{ActiveLook, Button, ButtonVariants, Octicon, color, octicon, time};

use super::{ProfilePage, private_mark};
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
        self.list.remeasure();
        cx.notify();
    }

    /// A timeline entry, optionally foldable by clicking its summary line.
    fn activity_event(
        &self,
        icon: Octicon,
        text: String,
        fold_key: Option<String>,
        details: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = cx.palette();
        let folded = fold_key.as_ref().is_some_and(|k| self.collapsed.contains(k));
        let heading: AnyElement = match fold_key {
            Some(key) if !details.is_empty() => {
                let id = SharedString::from(format!("fold-{key}"));
                let label = text.clone();
                let chevron = if folded { Octicon::ChevronRight } else { Octicon::ChevronDown };
                hstack(6.)
                    .id(id)
                    .role(Role::Button)
                    .aria_label(label)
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
        div()
            .relative()
            .flex()
            .gap(px(12.))
            .pb(px(20.))
            .child(div().absolute().left(px(15.)).top_0().bottom_0().w(px(2.)).bg(color(p.border_muted)))
            .child(
                div()
                    .size(px(32.))
                    .flex_none()
                    .rounded_full()
                    .border_2()
                    .border_color(color(p.bg_default))
                    .bg(color(p.timeline_badge_bg))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(octicon(icon, p.fg_muted)),
            )
            .child(vstack(8.).flex_1().min_w_0().pt(px(4.)).child(heading).when(!folded, |d| d.children(details)))
            .into_any_element()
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

    fn pr_group_rows(&self, prefix: &str, groups: &[PrInRepo], cx: &App) -> Vec<AnyElement> {
        let p = cx.palette();
        let mut out = vec![];
        for (gi, group) in groups.iter().enumerate() {
            let repo = &group.repository.name_with_owner;
            let count = group.contributions.total_count;
            let repo_id = SharedString::from(format!("{prefix}-repo-{gi}"));
            out.push(
                hstack(8.)
                    .text_size(px(14.))
                    .child(self.repo_link(repo_id, repo, cx))
                    .when(group.repository.is_private, |d| d.child(private_mark(cx)))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(color(p.fg_muted))
                            .child(plural(count, "pull request")),
                    )
                    .into_any_element(),
            );
            for (ni, node) in group.contributions.nodes.iter().flatten().enumerate() {
                let pr = &node.pull_request;
                if pr.number == 0 && pr.title.is_empty() {
                    continue;
                }
                let (icon, tone) = pr_icon(&pr.state, pr.is_draft, cx);
                let route = Route::Pull { repo: repo.clone(), number: pr.number, tab: Default::default() };
                let title = if pr.title.is_empty() { format!("#{}", pr.number) } else { pr.title.clone() };
                let link_id = SharedString::from(format!("{prefix}-pr-{gi}-{ni}"));
                let link = leads_to(
                    div().id(link_id).aria_label(title.clone()).min_w_0().flex_1().truncate(),
                    self.account,
                    route,
                )
                .hover(|s| s.text_color(color(p.fg_link)).underline())
                .child(title);
                let when = time::day(&node.occurred_at).unwrap_or_default();
                out.push(
                    hstack(8.)
                        .pl(px(12.))
                        .text_size(px(13.))
                        .child(octicon(icon, tone))
                        .child(link)
                        .child(div().flex_none().text_size(px(12.)).text_color(color(p.fg_muted)).child(when))
                        .into_any_element(),
                );
            }
        }
        out
    }

    fn issue_group_rows(&self, prefix: &str, groups: &[IssueInRepo], cx: &App) -> Vec<AnyElement> {
        let p = cx.palette();
        let mut out = vec![];
        for (gi, group) in groups.iter().enumerate() {
            let repo = &group.repository.name_with_owner;
            let count = group.contributions.total_count;
            let repo_id = SharedString::from(format!("{prefix}-repo-{gi}"));
            out.push(
                hstack(8.)
                    .text_size(px(14.))
                    .child(self.repo_link(repo_id, repo, cx))
                    .when(group.repository.is_private, |d| d.child(private_mark(cx)))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(color(p.fg_muted))
                            .child(plural(count, "issue")),
                    )
                    .into_any_element(),
            );
            for (ni, node) in group.contributions.nodes.iter().flatten().enumerate() {
                let issue = &node.issue;
                if issue.number == 0 && issue.title.is_empty() {
                    continue;
                }
                let (icon, tone) = issue_icon(&issue.state, cx);
                let route = Route::Issue { repo: repo.clone(), number: issue.number };
                let title = if issue.title.is_empty() { format!("#{}", issue.number) } else { issue.title.clone() };
                let link_id = SharedString::from(format!("{prefix}-issue-{gi}-{ni}"));
                let link = leads_to(
                    div().id(link_id).aria_label(title.clone()).min_w_0().flex_1().truncate(),
                    self.account,
                    route,
                )
                .hover(|s| s.text_color(color(p.fg_link)).underline())
                .child(title);
                let when = time::day(&node.occurred_at).unwrap_or_default();
                out.push(
                    hstack(8.)
                        .pl(px(12.))
                        .text_size(px(13.))
                        .child(octicon(icon, tone))
                        .child(link)
                        .child(div().flex_none().text_size(px(12.)).text_color(color(p.fg_muted)).child(when))
                        .into_any_element(),
                );
            }
        }
        out
    }

    fn activity_events(
        &self,
        period_id: &str,
        did: &Contributions,
        offer_sign_in: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let p = cx.palette();
        let mut events = vec![];
        let commits = &did.commit_contributions_by_repository;
        if !commits.is_empty() {
            let total: u64 = commits.iter().map(|r| r.contributions.total_count).sum();
            let most = commits.iter().map(|r| r.contributions.total_count).max().unwrap_or(1).max(1);
            let lines: Vec<AnyElement> = commits
                .iter()
                .enumerate()
                .map(|(i, row): (usize, &InRepo)| {
                    let n = row.contributions.total_count;
                    let id = SharedString::from(format!("{period_id}-commit-{i}"));
                    let share = (n as f32 / most as f32).max(0.03);
                    let bar = div().h(px(8.)).rounded(px(2.)).w(px(160. * share)).bg(color(p.button_primary_bg_rest));
                    hstack(8.)
                        .text_size(px(14.))
                        .child(self.commit_repo_link(id, &row.repository.name_with_owner, cx))
                        .when(row.repository.is_private, |d| d.child(private_mark(cx)))
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(12.))
                                .text_color(color(p.fg_muted))
                                .child(plural(n, "commit")),
                        )
                        .child(div().flex_1())
                        .child(div().flex_none().w(px(160.)).child(bar))
                        .into_any_element()
                })
                .collect();
            let text = format!(
                "Created {} in {}",
                plural(total, "commit"),
                several(commits.len() as u64, "repository", "repositories")
            );
            events.push(self.activity_event(Octicon::RepoPush, text, Some(format!("{period_id}:commits")), lines, cx));
        }

        let made = &did.repository_contributions;
        if made.total_count > 0 {
            let lines: Vec<AnyElement> = made
                .nodes
                .iter()
                .flatten()
                .enumerate()
                .map(|(i, new): (usize, &NewRepo)| {
                    let repo = &new.repository;
                    let id = SharedString::from(format!("{period_id}-made-{i}"));
                    let language = repo.primary_language.as_ref();
                    let when = time::day(&new.occurred_at).unwrap_or_default();
                    hstack(8.)
                        .text_size(px(14.))
                        .child(octicon(if repo.is_fork { Octicon::RepoForked } else { Octicon::Repo }, p.fg_muted))
                        .child(self.repo_link(id, &repo.name_with_owner, cx))
                        .when(repo.is_private, |d| d.child(private_mark(cx)))
                        .child(div().flex_1())
                        .children(
                            language.map(|l| language_dot(&l.name, l.hex().unwrap_or(p.fg_muted)).text_size(px(12.))),
                        )
                        .child(div().flex_none().text_size(px(12.)).text_color(color(p.fg_muted)).child(when))
                        .into_any_element()
                })
                .collect();
            let text = format!("Created {}", several(made.total_count, "repository", "repositories"));
            events.push(self.activity_event(Octicon::Repo, text, Some(format!("{period_id}:repos")), lines, cx));
        }

        let prs = &did.pull_request_contributions_by_repository;
        if !prs.is_empty() {
            let total: u64 = prs.iter().map(|r| r.contributions.total_count).sum();
            let text = format!(
                "Opened {} in {}",
                plural(total, "pull request"),
                several(prs.len() as u64, "repository", "repositories")
            );
            let details = self.pr_group_rows(&format!("{period_id}-pr"), prs, cx);
            events.push(self.activity_event(
                Octicon::GitPullRequest,
                text,
                Some(format!("{period_id}:prs")),
                details,
                cx,
            ));
        }

        let reviews = &did.pull_request_review_contributions_by_repository;
        if !reviews.is_empty() {
            let total: u64 = reviews.iter().map(|r| r.contributions.total_count).sum();
            let text = format!(
                "Reviewed {} in {}",
                plural(total, "pull request"),
                several(reviews.len() as u64, "repository", "repositories")
            );
            let details = self.pr_group_rows(&format!("{period_id}-rev"), reviews, cx);
            events.push(self.activity_event(Octicon::Eye, text, Some(format!("{period_id}:reviews")), details, cx));
        }

        let issues = &did.issue_contributions_by_repository;
        if !issues.is_empty() {
            let total: u64 = issues.iter().map(|r| r.contributions.total_count).sum();
            let text = format!(
                "Opened {} in {}",
                plural(total, "issue"),
                several(issues.len() as u64, "repository", "repositories")
            );
            let details = self.issue_group_rows(&format!("{period_id}-iss"), issues, cx);
            events.push(self.activity_event(
                Octicon::IssueOpened,
                text,
                Some(format!("{period_id}:issues")),
                details,
                cx,
            ));
        }

        let hidden = did.restricted_contributions_count;
        if hidden > 0 {
            let text = format!("{} in private repositories", plural(hidden, "contribution"));
            let hint = offer_sign_in.then(|| {
                div()
                    .id("sign-in-again")
                    .role(Role::Button)
                    .aria_label("Sign in again")
                    .cursor_pointer()
                    .text_color(color(p.fg_link))
                    .hover(|s| s.underline())
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(SignInAgain::default()), cx))
                    .child("Sign in again to see which ones")
                    .into_any_element()
            });
            events.push(self.activity_event(Octicon::Lock, text, None, hint.into_iter().collect(), cx));
        }
        events
    }

    fn period_body(
        &self,
        period_id: &str,
        want: Want,
        did: Option<&Contributions>,
        offer_sign_in: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let p = cx.palette();
        if let Some(did) = did {
            let events = self.activity_events(period_id, did, offer_sign_in, cx);
            if !events.is_empty() {
                return events;
            }
            let text = format!("{} had no activity in this period.", self.login);
            return vec![div().pb(px(20.)).text_center().text_color(color(p.fg_muted)).child(text).into_any_element()];
        }
        let state = hub(cx).read(cx).engine.page_state(self.account, &want.key());
        if let Some(err) = state.error {
            let retry_id = SharedString::from(format!("retry-{period_id}"));
            let retry =
                Button::new(retry_id).small().label("Try again").on_click(cx.listener(move |this, _, _, cx| {
                    this.want(want.clone(), 0, cx);
                    cx.notify();
                }));
            return vec![
                vstack(8.)
                    .pb(px(20.))
                    .items_center()
                    .child(div().text_size(px(13.)).text_color(color(p.fg_muted)).child(err))
                    .child(retry)
                    .into_any_element(),
            ];
        }
        // Nothing saved and no error: it's on its way. Saying "no activity" here would be a guess.
        vec![div().pb(px(20.)).text_center().text_color(color(p.fg_muted)).child("Loading…").into_any_element()]
    }

    pub(super) fn month_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let Some(&(year, month)) = self.shown_months.get(index) else {
            return div().into_any_element();
        };
        let period_id = format!("{year:04}-{month:02}");
        let want = wants::activity(&self.login, year, month, self.organization.as_deref());
        let did = self.months.get(index).and_then(Option::as_ref);
        let offer_sign_in = self.names_need_sign_in(index, cx);
        let title = hstack(8.)
            .pb(px(16.))
            .text_size(px(12.))
            .child(strong(time::month_name(year, month)))
            .child(div().flex_1().h(px(1.)).bg(color(p.border_muted)));
        let first = (index == 0).then(|| div().pb(px(12.)).child(Self::box_label("Contribution activity")));
        let body = self.period_body(&period_id, want, did, offer_sign_in, cx);
        vstack(0.).children(first).child(title).children(body).into_any_element()
    }

    pub(super) fn day_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let Some(day) = self.selected_day.clone() else {
            return div().into_any_element();
        };
        let want = wants::activity_day(&self.login, &day, self.organization.as_deref());
        let did = self.day_activity.as_ref();
        let clear = Button::new("clear-day")
            .xsmall()
            .ghost()
            .icon(Octicon::X)
            .accessibility_label("Clear day filter")
            .tooltip("Clear day filter")
            .on_click(cx.listener(|this, _, _, cx| this.select_day(None, cx)));
        let title = hstack(8.)
            .pb(px(16.))
            .child(Self::box_label(format_day_title(&day)))
            .child(clear)
            .child(div().flex_1().h(px(1.)).bg(color(p.border_muted)));
        let offer_sign_in = self.profile.as_ref().is_some_and(|pr| pr.is_viewer)
            && did.is_some_and(|d| d.restricted_contributions_count > 0)
            && hub(cx).read(cx).engine.has_scope(self.account, "read:user") == Some(false);
        let body = self.period_body(&day, want, did, offer_sign_in, cx);
        vstack(0.).child(title).children(body).into_any_element()
    }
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
            let has_day = page.rows.contains(&super::super::Row::Day);
            let has_months =
                page.rows.iter().any(|r| matches!(r, super::super::Row::Month(_) | super::super::Row::MoreMonths));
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
}
