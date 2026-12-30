//! The activity overview below the squares: where someone contributed, and how much of it was
//! commits, issues, pull requests and reviews.

use std::{cmp::Reverse, collections::HashMap};

use github::profile::{ContribRepo, Contributions, Person};
use gpui_kit::{prelude::*, *};
use ui::{ActiveLook, Octicon, color, octicon};

use crate::{
    Route,
    bits::{hstack, leads_to, vstack},
};

/// As many repositories as GitHub names of each kind.
const MOST: usize = 100;
/// From the middle of the chart to the end of an axis.
const AXIS: f32 = 94.;
/// Room for the words beside the chart.
const WORDS: f32 = 76.;

/// Repositories with contributions, and how many of them there are of one kind.
fn by_repo(c: &Contributions) -> impl Iterator<Item = (&ContribRepo, u64)> {
    let commits = c.commit_contributions_by_repository.iter().map(|r| (&r.repository, r.contributions.total_count));
    let pulls = &c.pull_request_contributions_by_repository;
    let reviews = &c.pull_request_review_contributions_by_repository;
    commits
        .chain(pulls.iter().map(|r| (&r.repository, r.contributions.total_count)))
        .chain(c.issue_contributions_by_repository.iter().map(|r| (&r.repository, r.contributions.total_count)))
        .chain(reviews.iter().map(|r| (&r.repository, r.contributions.total_count)))
}

/// Adds up what has the same name, and puts the most first.
fn ranked<T>(all: impl Iterator<Item = (String, T, u64)>) -> Vec<T> {
    let mut places = HashMap::new();
    let mut found: Vec<(T, u64)> = vec![];
    for (name, thing, count) in all.filter(|(name, ..)| !name.is_empty()) {
        let place = *places.entry(name.to_ascii_lowercase()).or_insert(found.len());
        match found.get_mut(place) {
            Some(known) => known.1 = known.1.saturating_add(count),
            None => found.push((thing, count)),
        }
    }
    found.sort_by_key(|(_, count)| Reverse(*count));
    found.into_iter().map(|(thing, _)| thing).collect()
}

/// The organizations contributed to, most first. Being a member isn't needed, as on github.com.
pub(super) fn organizations(c: &Contributions) -> Vec<Person> {
    let owners = by_repo(c).filter(|(repo, _)| !repo.owner.id.is_empty());
    ranked(owners.map(|(repo, count)| (repo.owner.login.clone(), repo.owner.clone(), count)))
}

pub(super) struct Overview {
    /// Reviews, issues, pull requests and commits, in percent.
    shares: Option<[u64; 4]>,
    /// Most contributions first.
    repos: Vec<String>,
    /// Whether `repos` has all of them.
    complete: bool,
}

impl Overview {
    pub(super) fn new(c: &Contributions) -> Self {
        // Creating a repository counts as one contribution.
        let created = c.repository_contributions.nodes.iter().flatten().map(|r| (&r.repository.name_with_owner, 1));
        let all = by_repo(c).map(|(repo, count)| (&repo.name_with_owner, count)).chain(created);
        let repos = ranked(all.map(|(name, count)| (name.clone(), name.clone(), count)));
        let complete = [
            c.commit_contributions_by_repository.len(),
            c.issue_contributions_by_repository.len(),
            c.pull_request_contributions_by_repository.len(),
            c.pull_request_review_contributions_by_repository.len(),
            c.repository_contributions.nodes.len(),
        ]
        .into_iter()
        .all(|n| n < MOST);
        let shares = (|| {
            let counts = [
                c.total_pull_request_review_contributions?,
                c.total_issue_contributions?,
                c.total_pull_request_contributions?,
                c.total_commit_contributions?,
            ]
            .map(u128::from);
            let total = counts.iter().sum::<u128>();
            Some(counts.map(|n| ((100 * n + total / 2) / total.max(1)) as u64))
        })();
        Self { shares, repos, complete }
    }

    /// How many repositories there are besides the three with a link.
    fn others(&self) -> Option<String> {
        match self.repos.len().saturating_sub(3) {
            0 => None,
            _ if !self.complete => None,
            1 => Some("and 1 other repository".into()),
            n => Some(format!("and {n} other repositories")),
        }
    }

    /// `width` is the room for all of it, `tint` the color of the chart.
    pub(super) fn draw(&self, account: u64, width: f32, tint: u32, cx: &App) -> Div {
        let p = cx.palette();
        let beside = width >= 600.;
        let others = self.others();
        let named = self.repos.len().min(3);
        let links = self.repos.iter().take(3).enumerate().map(|(i, name)| {
            let link = div().id(("overview-repo", i)).role(Role::Link).aria_label(name.clone());
            let link = leads_to(link, account, Route::Repo(name.clone()))
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(p.fg_link))
                .hover(|s| s.underline())
                .child(name.clone());
            let comma = i + 1 < named;
            div().flex().max_w_full().child(link).when(comma, |d| d.child(div().flex_none().child(",")))
        });
        let places = div()
            .flex()
            .gap(px(8.))
            .child(div().flex_none().pt(px(2.)).child(octicon(Octicon::Repo, p.fg_muted)))
            .child(
                hstack(4.)
                    .min_w_0()
                    .flex_1()
                    .flex_wrap()
                    .gap_y(px(0.))
                    .line_height(px(21.))
                    .child("Contributed to")
                    .children(links)
                    .children(others),
            );
        let left = vstack(16.).min_w_0().child("Activity overview").when(!self.repos.is_empty(), |d| d.child(places));
        let quiet = |text: &'static str| div().text_color(color(p.fg_muted)).child(text).into_any_element();
        let right = div().flex().justify_center();
        let right = right.child(match self.shares {
            None => quiet("Breakdown unavailable"),
            Some([0, 0, 0, 0]) => quiet("No activity in this period"),
            Some(shares) => chart(shares, tint, cx),
        });
        if beside {
            let line = color(p.border_default);
            div()
                .flex()
                .child(left.w(relative(0.5)).flex_none().pr(px(16.)))
                .child(right.w(relative(0.5)).flex_none().pl(px(16.)).py(px(8.)).border_l_1().border_color(line))
        } else {
            vstack(24.).child(left).child(right)
        }
    }
}

/// How far from the middle each point is. The largest share almost reaches the end of its axis.
fn reach(shares: [u64; 4]) -> [f32; 4] {
    let most = shares.into_iter().max().unwrap_or_default().max(1) as f32;
    // A small share still shows beside the middle.
    shares.map(|n| if n == 0 { 0. } else { (n as f32 / most * AXIS * 0.97).max(3.) })
}

/// Four axes with reviews above, issues right, pull requests below and commits left.
fn chart(shares: [u64; 4], tint: u32, cx: &App) -> AnyElement {
    let p = cx.palette();
    let (line, middle) = (color(tint), color(p.bg_default));
    let [reviews, issues, pulls, commits] = shares;
    let plot = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let center = bounds.center();
            let [up, right, down, left] = reach(shares);
            let points = [(0., -up), (right, 0.), (0., down), (-left, 0.)];
            let at = |(x, y): (f32, f32)| center + point(px(x), px(y));
            let mut area = PathBuilder::fill();
            area.move_to(at(points[0]));
            points[1..].iter().for_each(|to| area.line_to(at(*to)));
            area.close();
            if let Ok(area) = area.build() {
                window.paint_path(area, line.opacity(0.6));
            }
            let across = size(px(2. * AXIS), px(2.));
            let along = size(px(2.), px(2. * AXIS));
            window.paint_quad(fill(Bounds::centered_at(center, across), line));
            window.paint_quad(fill(Bounds::centered_at(center, along), line));
            for (to, share) in points.into_iter().zip(shares) {
                if share > 0 {
                    let dot = Bounds::centered_at(at(to), size(px(8.), px(8.)));
                    window.paint_quad(fill(dot, line).corner_radii(px(4.)));
                    let hole = Bounds::centered_at(at(to), size(px(4.), px(4.)));
                    window.paint_quad(fill(hole, middle).corner_radii(px(2.)));
                }
            }
        },
    )
    .size(px(2. * AXIS + 8.))
    .flex_none();
    // GitHub leaves out the number where there is nothing.
    let words = |share: u64, name: &'static str| {
        vstack(0.)
            .items_center()
            .flex_none()
            .when(share > 0, |d| d.child(format!("{share}%")))
            .child(div().whitespace_nowrap().child(name))
    };
    vstack(4.)
        .id("activity-chart")
        .role(Role::Image)
        .aria_label(format!("Code review {reviews}%, issues {issues}%, pull requests {pulls}%, commits {commits}%"))
        .items_center()
        .flex_none()
        .text_size(px(12.))
        .line_height(px(15.))
        .text_color(color(p.fg_muted))
        .child(words(reviews, "Code review"))
        .child(
            hstack(4.)
                .child(words(commits, "Commits").w(px(WORDS)))
                .child(plot)
                .child(words(issues, "Issues").w(px(WORDS))),
        )
        .child(words(pulls, "Pull requests"))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use crate::{
        code::testing::{self, until},
        profile::{
            ProfilePage,
            calendar::{OrganizationSelected, OverviewShown},
        },
        route::ProfileTab,
    };

    use super::*;

    #[gpui_kit::test]
    fn choosing_an_organization_scopes_the_page_and_keeps_the_others_in_reach(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let _github = testing::demo(dir.path(), cx);
        let (view, vcx) =
            cx.add_window_view(|window, cx| ProfilePage::new(1, "mona-dev".into(), ProfileTab::Overview, window, cx));
        let calendar = view.read_with(vcx, |page, _| page.calendar.clone());
        let repos = |vcx: &TestAppContext| {
            calendar.read_with(vcx, |c, _| c.overview.as_ref().map(|o| o.repos.clone()).unwrap_or_default())
        };
        let orgs = |vcx: &TestAppContext| {
            calendar.read_with(vcx, |c, _| c.orgs.iter().map(|o| o.login.clone()).collect::<Vec<_>>())
        };
        until(vcx, "the overview", |vcx| repos(vcx).len() > 3);
        // Mona is no member of the last two.
        let all = ["acme", "moonbase", "orbital-labs", "deep-space-network"];
        assert_eq!(orgs(vcx), all);

        let last = calendar.read_with(vcx, |c, _| c.orgs[3].clone());
        calendar.update(vcx, |_, cx| cx.emit(OrganizationSelected(Some(last))));
        until(vcx, "one organization", |vcx| repos(vcx) == ["deep-space-network/antenna"]);
        assert_eq!(orgs(vcx), all);

        // Hiding the overview hides the buttons, so everything is shown again.
        calendar.update(vcx, |_, cx| cx.emit(OverviewShown(false)));
        until(vcx, "everything", |vcx| repos(vcx).len() > 3);
        assert!(calendar.read_with(vcx, |c, _| c.hide_overview && c.organization.is_none()));
    }

    #[test]
    fn overview_uses_totals_excludes_restricted_counts_and_deduplicates_repos() {
        let mut c = Contributions::default();
        assert_eq!(Overview::new(&c).shares, None);
        c = serde_json::from_str(
            r#"{"totalCommitContributions":89,"totalPullRequestContributions":10,"totalPullRequestReviewContributions":0,"totalIssueContributions":1,"restrictedContributionsCount":90,"commitContributionsByRepository":[{"repository":{"nameWithOwner":"a/b"}}],"issueContributionsByRepository":[{"repository":{"nameWithOwner":"A/B"}}]}"#,
        )
        .unwrap();
        let overview = Overview::new(&c);
        assert_eq!(overview.shares, Some([0, 1, 10, 89]));
        assert_eq!(overview.repos, ["a/b"]);
        c.total_commit_contributions = Some(0);
        c.total_issue_contributions = Some(0);
        c.total_pull_request_contributions = Some(0);
        assert_eq!(Overview::new(&c).shares, Some([0; 4]));
    }

    #[test]
    fn repositories_and_organizations_are_sorted_by_all_contributions() {
        let c: Contributions = serde_json::from_str(
            r#"{"commitContributionsByRepository":[
                {"repository":{"nameWithOwner":"me/big","owner":{"login":"me"}},"contributions":{"totalCount":90}},
                {"repository":{"nameWithOwner":"me/mid","owner":{"login":"me"}},"contributions":{"totalCount":50}},
                {"repository":{"nameWithOwner":"zoo/a","owner":{"login":"zoo","id":"O_zoo"}},"contributions":{"totalCount":3}},
                {"repository":{"nameWithOwner":"ape/b","owner":{"login":"ape","id":"O_ape"}},"contributions":{"totalCount":30}},
                {"repository":{"nameWithOwner":"gone/c","owner":null},"contributions":null}],
              "pullRequestContributionsByRepository":[
                {"repository":{"nameWithOwner":"ape/b","owner":{"login":"ape","id":"O_ape"}},"contributions":{"totalCount":30}}],
              "repositoryContributions":{"totalCount":2,"nodes":[null,{"repository":{"nameWithOwner":"me/new"}},{"repository":{"nameWithOwner":"me/big"}}]}}"#,
        )
        .unwrap();
        let overview = Overview::new(&c);
        assert_eq!(overview.repos, ["me/big", "ape/b", "me/mid", "zoo/a", "me/new", "gone/c"]);
        assert_eq!(overview.others().as_deref(), Some("and 3 other repositories"));
        // People aren't organizations, and the user's memberships don't matter.
        assert_eq!(organizations(&c).iter().map(|o| &*o.login).collect::<Vec<_>>(), ["ape", "zoo"]);
        assert_eq!(Overview { complete: false, ..overview }.others(), None);
    }

    #[test]
    fn small_shares_stay_visible_and_none_leaves_its_axis() {
        let [reviews, issues, pulls, commits] = reach([0, 1, 9, 90]);
        assert_eq!(reviews, 0.);
        assert!(issues >= 3. && pulls > issues && commits > pulls && commits < AXIS);
        assert_eq!(reach([0; 4]), [0.; 4]);
    }
}
