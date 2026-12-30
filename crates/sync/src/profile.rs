//! API wants for profiles, repository headers and the home page.

use github::profile::Calendar;
use serde_json::{Value, json};

use crate::Want;

/// How often the running month or today's activity is re-fetched (5 minutes).
pub const RUNNING_MONTH_MAX_AGE: u64 = 5 * 60;
/// How often a completed past month or past day is re-fetched (1 day).
pub const PAST_MONTH_MAX_AGE: u64 = 24 * 60 * 60;

const PROFILE: &str = include_str!("profile.graphql");

const CARD: &str = "\
fragment Card on Repository {
  nameWithOwner description isPrivate isArchived isFork isTemplate parent { nameWithOwner }
  stargazerCount forkCount primaryLanguage { name color } pushedAt licenseInfo { name spdxId }
  repositoryTopics(first: 10) { nodes { topic { name } } }
}";

const REPO_HEAD: &str = "\
query RepoHead($owner: String!, $name: String!) {
  repository(owner: $owner, name: $name) {
    nameWithOwner isPrivate isArchived isFork parent { nameWithOwner }
    isTemplate isEmpty defaultBranchRef { name }
    viewerHasStarred viewerSubscription stargazerCount forkCount watchers { totalCount }
    issues(states: [OPEN]) { totalCount }
    pullRequests(states: [OPEN]) { totalCount }
    discussions(states: [OPEN]) { totalCount }
    hasIssuesEnabled hasDiscussionsEnabled hasWikiEnabled hasProjectsEnabled
    branches: refs(refPrefix: \"refs/heads/\") { totalCount }
    tags: refs(refPrefix: \"refs/tags/\") { totalCount }
    releases { totalCount }
    owner { login avatarUrl }
  }
}";

const CALENDAR: &str = "\
query Calendar($login: String!, $from: DateTime, $to: DateTime, $org: ID) {
  user(login: $login) {
    contributionsCollection(from: $from, to: $to, organizationID: $org) {
      restrictedContributionsCount
      totalCommitContributions totalIssueContributions totalPullRequestContributions totalPullRequestReviewContributions
      commitContributionsByRepository(maxRepositories: 100) { repository { ...In } contributions { totalCount } }
      issueContributionsByRepository(maxRepositories: 100) { repository { ...In } contributions { totalCount } }
      pullRequestContributionsByRepository(maxRepositories: 100) { repository { ...In } contributions { totalCount } }
      pullRequestReviewContributionsByRepository(maxRepositories: 100) { repository { ...In } contributions { totalCount } }
      repositoryContributions(first: 100) { totalCount nodes { repository { nameWithOwner } } }
      contributionCalendar {
        totalContributions
        weeks { contributionDays { date contributionCount contributionLevel weekday } }
      }
    }
  }
}
fragment In on Repository { nameWithOwner owner { login avatarUrl ... on Organization { id } } }";

const ACTIVITY: &str = "\
query Activity($login: String!, $from: DateTime!, $to: DateTime!, $org: ID) {
  user(login: $login) {
    contributionsCollection(from: $from, to: $to, organizationID: $org) {
      restrictedContributionsCount
      hasActivityInThePast
      commitContributionsByRepository(maxRepositories: 25) { ...In contributions(first: 1) { totalCount } }
      issueContributionsByRepository(maxRepositories: 25) {
        ...Issues
        contributions(first: 10) { totalCount nodes { occurredAt issue { number title state } } }
      }
      pullRequestContributionsByRepository(maxRepositories: 25) {
        ...Pulls
        contributions(first: 10) { totalCount nodes { occurredAt pullRequest { number title state isDraft } } }
      }
      pullRequestReviewContributionsByRepository(maxRepositories: 25) {
        ...Reviews
        contributions(first: 10) { totalCount nodes { occurredAt pullRequest { number title state isDraft } } }
      }
      repositoryContributions(first: 20) { totalCount nodes { occurredAt repository { ...Card } } }
    }
  }
}
fragment In on CommitContributionsByRepository { repository { nameWithOwner isPrivate } }
fragment Issues on IssueContributionsByRepository { repository { nameWithOwner isPrivate } }
fragment Pulls on PullRequestContributionsByRepository { repository { nameWithOwner isPrivate } }
fragment Reviews on PullRequestReviewContributionsByRepository { repository { nameWithOwner isPrivate } }
";

fn graph(name: &str, query: String, variables: &Value) -> Want {
    Want::Graph { name: name.into(), query, variables: variables.to_string() }
}

/// A person or an organization, with what they pinned.
pub fn profile(login: &str) -> Want {
    graph("Profile", format!("{PROFILE}{CARD}"), &json!({ "login": login }))
}

fn scoped(mut vars: Value, organization: Option<&str>) -> Value {
    if let Some(id) = organization {
        vars["org"] = json!(id);
    }
    vars
}

/// The squares of one year, or of the last twelve months.
pub fn calendar(login: &str, year: Option<i32>, organization: Option<&str>) -> Want {
    let variables = match year {
        Some(y) => {
            json!({ "login": login, "from": format!("{y}-01-01T00:00:00Z"), "to": format!("{y}-12-31T23:59:59Z") })
        }
        None => json!({ "login": login }),
    };
    graph("Calendar", CALENDAR.into(), &scoped(variables, organization))
}

/// Number of days in a calendar month (1..=12), accounting for leap years.
pub fn days_in_month(year: i32, month: u32) -> u32 {
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The month immediately before `(year, month)`.
pub fn prev_month(year: i32, month: u32) -> (i32, u32) {
    if month <= 1 { (year - 1, 12) } else { (year, month - 1) }
}

/// The newest `(year, month)` to show for `chosen_year`, given UTC `today = (year, month, day)`.
pub fn newest_month(chosen_year: Option<i32>, today: (i32, u32, u32)) -> (i32, u32) {
    match chosen_year {
        Some(y) if y != today.0 => (y, 12),
        _ => (today.0, today.1),
    }
}

/// How old a cached month's activity may be before re-fetching.
pub fn month_max_age(year: i32, month: u32, today: (i32, u32, u32)) -> u64 {
    if (year, month) >= (today.0, today.1) { RUNNING_MONTH_MAX_AGE } else { PAST_MONTH_MAX_AGE }
}

/// How old a cached single-day activity may be before re-fetching.
pub fn day_max_age(day: &str, today: (i32, u32, u32)) -> u64 {
    let today_iso = format!("{:04}-{:02}-{:02}", today.0, today.1, today.2);
    if day >= today_iso.as_str() { RUNNING_MONTH_MAX_AGE } else { PAST_MONTH_MAX_AGE }
}

/// Total contributions in `(year, month)` from a loaded calendar, or `None` if the calendar
/// contains no days in that month.
pub fn month_activity_in_calendar(calendar: &Calendar, year: i32, month: u32) -> Option<u64> {
    let prefix = format!("{year:04}-{month:02}-");
    let mut found = false;
    let mut total = 0u64;
    for week in &calendar.weeks {
        for day in &week.contribution_days {
            if day.date.starts_with(&prefix) {
                found = true;
                total = total.saturating_add(day.contribution_count);
            }
        }
    }
    found.then_some(total)
}

/// The next earlier month after `after` that has contributions (using `calendar` to skip empty
/// months so we never request them). Returns `None` once the chosen year or calendar ends.
pub fn next_active_month(
    after: (i32, u32),
    chosen_year: Option<i32>,
    calendar: Option<&Calendar>,
    today: (i32, u32, u32),
) -> Option<(i32, u32)> {
    // At most 12 months back in the rolling window when no calendar is loaded yet.
    let rolling_floor = {
        let m = today.0 * 12 + today.1 as i32 - 1 - 12;
        (m.div_euclid(12), m.rem_euclid(12) as u32 + 1)
    };
    let mut cur = prev_month(after.0, after.1);
    for _ in 0..14 {
        if let Some(y) = chosen_year
            && cur.0 < y
        {
            return None;
        }
        if let Some(cal) = calendar {
            match month_activity_in_calendar(cal, cur.0, cur.1) {
                Some(0) => {
                    cur = prev_month(cur.0, cur.1);
                    continue;
                }
                Some(_) => return Some(cur),
                None => return None,
            }
        }
        if chosen_year.is_none() && cur < rolling_floor {
            return None;
        }
        return Some(cur);
    }
    None
}

/// What someone did in one month, counted from 1.
pub fn activity(login: &str, year: i32, month: u32, organization: Option<&str>) -> Want {
    let days = days_in_month(year, month);
    let from = format!("{year:04}-{month:02}-01T00:00:00Z");
    let to = format!("{year:04}-{month:02}-{days:02}T23:59:59Z");
    graph(
        "Activity",
        format!("{ACTIVITY}{CARD}"),
        &scoped(json!({ "login": login, "from": from, "to": to }), organization),
    )
}

/// What someone did on a single UTC day (`YYYY-MM-DD`).
pub fn activity_day(login: &str, day: &str, organization: Option<&str>) -> Want {
    let from = format!("{day}T00:00:00Z");
    let to = format!("{day}T23:59:59Z");
    graph(
        "Activity",
        format!("{ACTIVITY}{CARD}"),
        &scoped(json!({ "login": login, "from": from, "to": to }), organization),
    )
}

/// A list on a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    Repositories,
    Stars,
    Followers,
    Following,
}

impl List {
    pub fn is_people(self) -> bool {
        matches!(self, Self::Followers | Self::Following)
    }
}

/// Fifty rows of a list, after the row that `after` stands for.
pub fn list(login: &str, list: List, after: Option<&str>) -> Want {
    let (name, owner, field) = match list {
        List::Repositories => (
            "OwnedRepos",
            "repositoryOwner",
            "repositories(first: 50, after: $after, ownerAffiliations: [OWNER], \
             orderBy: { field: PUSHED_AT, direction: DESC })",
        ),
        List::Stars => (
            "StarredRepos",
            "user",
            "starredRepositories(first: 50, after: $after, orderBy: { field: STARRED_AT, direction: DESC })",
        ),
        List::Followers => ("Followers", "user", "followers(first: 50, after: $after)"),
        List::Following => ("Following", "user", "following(first: 50, after: $after)"),
    };
    let (rows, card) =
        if list.is_people() { ("login name avatarUrl bio company location", "") } else { ("...Card", CARD) };
    let query = format!(
        "query {name}($login: String!, $after: String) {{ {owner}(login: $login) {{ {field} {{ \
         totalCount pageInfo {{ hasNextPage endCursor }} nodes {{ {rows} }} }} }} }}\n{card}"
    );
    graph(name, query, &json!({ "login": login, "after": after }))
}

/// Stars, counts and what the user follows, for the bar above every page of a repository.
pub fn repo_head(repo: &str) -> Want {
    let (owner, name) = repo.split_once('/').unwrap_or((repo, ""));
    graph("RepoHead", REPO_HEAD.into(), &json!({ "owner": owner, "name": name }))
}

/// Repositories the user works in, the latest first.
pub fn my_repos() -> Want {
    Want::One("/user/repos?sort=pushed&per_page=100".into())
}

/// The page an organization shows about itself.
pub fn org_readme(login: &str) -> Want {
    crate::code::blob_html(&format!("{login}/.github"), "", "profile/README.md")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_month_ends_on_its_last_day() {
        let to = |y, m| match activity("mona", y, m, None) {
            Want::Graph { variables, .. } => {
                serde_json::from_str::<Value>(&variables).unwrap()["to"].as_str().unwrap().to_string()
            }
            _ => unreachable!(),
        };
        assert_eq!(to(2026, 2), "2026-02-28T23:59:59Z");
        assert_eq!(to(2024, 2), "2024-02-29T23:59:59Z");
        assert_eq!(to(2026, 11), "2026-11-30T23:59:59Z");
    }

    #[test]
    fn pages_of_a_list_are_saved_apart() {
        let first = list("mona", List::Stars, None).key();
        assert_ne!(first, list("mona", List::Stars, Some("abc")).key());
        assert_ne!(first, list("mona", List::Repositories, None).key());
        assert_ne!(calendar("mona", None, Some("org")).key(), calendar("mona", None, None).key());
        assert_ne!(calendar("mona", None, None).key(), calendar("mona", Some(2025), None).key());
    }
}
