//! People, organizations and what a repository's header shows, from GraphQL.

use serde::{Deserialize, Deserializer, Serialize};

use crate::graph::{Actor, Nodes, RepoName};

/// GitHub answers null where a list or text is empty.
pub(crate) fn or_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(from: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(from)?.unwrap_or_default())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Total {
    #[serde(deserialize_with = "or_default")]
    pub total_count: u64,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProfileAnswer {
    pub repository_owner: Option<Profile>,
}

/// A person or an organization.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Profile {
    /// `User` or `Organization`.
    #[serde(rename = "__typename", deserialize_with = "or_default")]
    pub kind: String,
    #[serde(deserialize_with = "or_default")]
    pub login: String,
    pub name: Option<String>,
    #[serde(deserialize_with = "or_default")]
    pub avatar_url: String,
    /// What a person says about themselves.
    pub bio: Option<String>,
    /// What an organization says about itself.
    pub description: Option<String>,
    pub pronouns: Option<String>,
    pub company: Option<String>,
    pub location: Option<String>,
    pub website_url: Option<String>,
    pub twitter_username: Option<String>,
    pub email: Option<String>,
    #[serde(deserialize_with = "or_default")]
    pub created_at: String,
    #[serde(deserialize_with = "or_default")]
    pub is_viewer: bool,
    #[serde(deserialize_with = "or_default")]
    pub is_following_viewer: bool,
    #[serde(deserialize_with = "or_default")]
    pub viewer_is_following: bool,
    #[serde(deserialize_with = "or_default")]
    pub is_verified: bool,
    pub status: Option<Status>,
    #[serde(deserialize_with = "or_default")]
    pub followers: Total,
    #[serde(deserialize_with = "or_default")]
    pub following: Total,
    #[serde(deserialize_with = "or_default")]
    pub starred_repositories: Total,
    #[serde(deserialize_with = "or_default")]
    pub repositories: Total,
    #[serde(deserialize_with = "or_default")]
    pub organizations: Nodes<Person>,
    #[serde(deserialize_with = "or_default")]
    pub social_accounts: Nodes<Social>,
    #[serde(deserialize_with = "or_default")]
    pub members_with_role: People,
    #[serde(deserialize_with = "or_default")]
    pub item_showcase: Showcase,
    #[serde(deserialize_with = "or_default")]
    pub contributions_collection: Years,
}

impl Profile {
    pub fn is_org(&self) -> bool {
        self.kind == "Organization"
    }

    /// The name if there is one, else the login.
    pub fn shown_name(&self) -> &str {
        self.name.as_deref().filter(|n| !n.trim().is_empty()).unwrap_or(&self.login)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StatusOrg {
    #[serde(deserialize_with = "or_default")]
    pub id: String,
    #[serde(deserialize_with = "or_default")]
    pub login: String,
    pub name: Option<String>,
}

impl StatusOrg {
    /// The display name if present, else the login.
    pub fn shown_name(&self) -> &str {
        self.name.as_deref().filter(|n| !n.trim().is_empty()).unwrap_or(&self.login)
    }
}

/// Parses an ISO-8601 UTC timestamp such as `2026-12-23T01:02:03Z` into Unix seconds.
pub fn parse_iso_unix(text: &str) -> Option<i64> {
    let number = |r: std::ops::Range<usize>| text.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (h, min, s) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1..=12).contains(&m)
        || !(1..=31).contains(&d)
        || !(0..=23).contains(&h)
        || !(0..=59).contains(&min)
        || !(0..=60).contains(&s)
    {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let of_era = y - era * 400;
    let of_year = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    Some(days * 86_400 + h * 3600 + min * 60 + s)
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Status {
    /// Shortcode such as `:rocket:`, or the character itself.
    pub emoji: Option<String>,
    /// `<div><g-emoji>🚀</g-emoji></div>`, or a picture for GitHub's own ones.
    #[serde(rename = "emojiHTML")]
    pub emoji_html: Option<String>,
    pub message: Option<String>,
    #[serde(deserialize_with = "or_default")]
    pub indicates_limited_availability: bool,
    /// ISO-8601 UTC timestamp when GitHub clears the status.
    pub expires_at: Option<String>,
    /// Organization this status is limited to, if any.
    pub organization: Option<StatusOrg>,
}

impl Status {
    /// Only the character, or nothing if it is a picture.
    pub fn emoji(&self) -> String {
        status_emoji(self.emoji.as_deref(), self.emoji_html.as_deref())
    }

    /// Whether `expires_at` is at or before `now_unix`.
    pub fn is_expired(&self, now_unix: i64) -> bool {
        self.expires_at.as_deref().and_then(parse_iso_unix).is_some_and(|at| at <= now_unix)
    }

    /// Whether this status should be shown at `now_unix`.
    pub fn is_active(&self, now_unix: i64) -> bool {
        !self.is_expired(now_unix)
            && (self.message.as_deref().is_some_and(|m| !m.is_empty())
                || !self.emoji().is_empty()
                || self.indicates_limited_availability)
    }
}

/// Extracts a native Unicode emoji from GitHub's `emojiHTML` or literal `emoji`,
/// returning an empty string for custom image-only emojis or `:shortcode:` values.
pub(crate) fn status_emoji(emoji: Option<&str>, emoji_html: Option<&str>) -> String {
    let html = emoji_html.unwrap_or_default();
    let text = html.split('<').map(|part| part.split_once('>').map_or(part, |(_, text)| text));
    let from_html = text.collect::<String>().trim().to_string();
    if !from_html.is_empty() {
        return from_html;
    }
    emoji
        .map(str::trim)
        .filter(|e| !e.is_empty() && !(e.starts_with(':') && e.ends_with(':')))
        .unwrap_or_default()
        .to_string()
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Social {
    #[serde(deserialize_with = "or_default")]
    pub provider: String,
    #[serde(deserialize_with = "or_default")]
    pub display_name: String,
    #[serde(deserialize_with = "or_default")]
    pub url: String,
}

/// One entry returned by `GET /user/social_accounts`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SocialAccount {
    #[serde(deserialize_with = "or_default")]
    pub provider: String,
    #[serde(deserialize_with = "or_default")]
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Years {
    #[serde(deserialize_with = "or_default")]
    pub contribution_years: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Showcase {
    /// Otherwise these are just the most popular ones.
    #[serde(deserialize_with = "or_default")]
    pub has_pinned_items: bool,
    #[serde(deserialize_with = "or_default")]
    pub items: Nodes<RepoCard>,
}

/// A topic attached to a repository.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct RepoTopic {
    #[serde(deserialize_with = "or_default")]
    pub topic: TopicName,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct TopicName {
    #[serde(deserialize_with = "or_default")]
    pub name: String,
}

/// What a list or a pinned box shows of a repository.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RepoCard {
    #[serde(deserialize_with = "or_default")]
    pub name_with_owner: String,
    pub description: Option<String>,
    #[serde(deserialize_with = "or_default")]
    pub is_private: bool,
    #[serde(deserialize_with = "or_default")]
    pub is_archived: bool,
    #[serde(deserialize_with = "or_default")]
    pub is_fork: bool,
    #[serde(deserialize_with = "or_default")]
    pub is_template: bool,
    pub parent: Option<RepoName>,
    #[serde(deserialize_with = "or_default")]
    pub stargazer_count: u64,
    #[serde(deserialize_with = "or_default")]
    pub fork_count: u64,
    pub primary_language: Option<Language>,
    pub license_info: Option<LicenseName>,
    pub pushed_at: Option<String>,
    #[serde(deserialize_with = "or_default")]
    pub repository_topics: Nodes<RepoTopic>,
}

impl RepoCard {
    pub fn name(&self) -> &str {
        self.name_with_owner.split_once('/').map_or(&self.name_with_owner, |(_, name)| name)
    }

    pub fn topics(&self) -> Vec<&str> {
        self.repository_topics.iter().map(|t| t.topic.name.as_str()).filter(|name| !name.is_empty()).collect()
    }

    /// The word in the little outlined tag, as github.com writes it.
    pub fn visibility(&self) -> String {
        let base = if self.is_private { "Private" } else { "Public" };
        match () {
            _ if self.is_template => format!("{base} template"),
            _ if self.is_archived => format!("{base} archive"),
            _ => base.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct Language {
    #[serde(deserialize_with = "or_default")]
    pub name: String,
    /// Such as `#dea584`.
    pub color: Option<String>,
}

impl Language {
    /// As 0xRRGGBBAA.
    pub fn hex(&self) -> Option<u32> {
        let digits = self.color.as_deref()?.strip_prefix('#')?;
        u32::from_str_radix(digits, 16).ok().filter(|_| digits.len() == 6).map(|rgb| rgb << 8 | 0xff)
    }
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LicenseName {
    #[serde(deserialize_with = "or_default")]
    pub name: String,
    pub spdx_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Person {
    #[serde(deserialize_with = "or_default")]
    pub id: String,
    #[serde(deserialize_with = "or_default")]
    pub login: String,
    pub name: Option<String>,
    #[serde(deserialize_with = "or_default")]
    pub avatar_url: String,
    pub bio: Option<String>,
    pub company: Option<String>,
    pub location: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PageInfo {
    #[serde(deserialize_with = "or_default")]
    pub has_next_page: bool,
    pub end_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct People {
    #[serde(deserialize_with = "or_default")]
    pub total_count: u64,
    #[serde(deserialize_with = "or_default")]
    pub page_info: PageInfo,
    #[serde(deserialize_with = "or_default")]
    pub nodes: Vec<Option<Person>>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Repos {
    #[serde(deserialize_with = "or_default")]
    pub total_count: u64,
    #[serde(deserialize_with = "or_default")]
    pub page_info: PageInfo,
    #[serde(deserialize_with = "or_default")]
    pub nodes: Vec<Option<RepoCard>>,
}

/// One page of a list on a profile: whatever was asked for is there, the rest is empty.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct ListAnswer {
    #[serde(alias = "repositoryOwner", alias = "user", alias = "organization")]
    pub owner: Option<Lists>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct Lists {
    #[serde(alias = "repositories", alias = "starredRepositories")]
    pub repos: Option<Repos>,
    #[serde(alias = "followers", alias = "following", alias = "membersWithRole")]
    pub people: Option<People>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct ContributionsAnswer {
    pub user: Option<Contributor>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Contributor {
    #[serde(deserialize_with = "or_default")]
    pub contributions_collection: Contributions,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Contributions {
    pub total_commit_contributions: Option<u64>,
    pub total_issue_contributions: Option<u64>,
    pub total_pull_request_contributions: Option<u64>,
    pub total_pull_request_review_contributions: Option<u64>,
    #[serde(deserialize_with = "or_default")]
    pub contribution_calendar: Calendar,
    /// In repositories this sign-in can't see, which GitHub only counts.
    #[serde(deserialize_with = "or_default")]
    pub restricted_contributions_count: u64,
    #[serde(deserialize_with = "or_default")]
    pub has_activity_in_the_past: bool,
    #[serde(deserialize_with = "or_default")]
    pub commit_contributions_by_repository: Vec<InRepo>,
    #[serde(deserialize_with = "or_default")]
    pub issue_contributions_by_repository: Vec<IssueInRepo>,
    #[serde(deserialize_with = "or_default")]
    pub pull_request_contributions_by_repository: Vec<PrInRepo>,
    #[serde(deserialize_with = "or_default")]
    pub pull_request_review_contributions_by_repository: Vec<PrInRepo>,
    #[serde(deserialize_with = "or_default")]
    pub repository_contributions: NewRepos,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Calendar {
    #[serde(deserialize_with = "or_default")]
    pub total_contributions: u64,
    #[serde(deserialize_with = "or_default")]
    pub weeks: Vec<Week>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Week {
    #[serde(deserialize_with = "or_default")]
    pub contribution_days: Vec<Day>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Day {
    /// `2026-12-23`
    #[serde(deserialize_with = "or_default")]
    pub date: String,
    #[serde(deserialize_with = "or_default")]
    pub contribution_count: u64,
    /// `NONE`, or `FIRST_QUARTILE` to `FOURTH_QUARTILE`.
    #[serde(deserialize_with = "or_default")]
    pub contribution_level: String,
    /// From 0 for Sunday.
    #[serde(deserialize_with = "or_default")]
    pub weekday: u8,
}

impl Day {
    /// From 0 for nothing to 4 for a lot.
    pub fn level(&self) -> usize {
        match self.contribution_level.as_str() {
            "FIRST_QUARTILE" => 1,
            "SECOND_QUARTILE" => 2,
            "THIRD_QUARTILE" => 3,
            "FOURTH_QUARTILE" => 4,
            _ => 0,
        }
    }
}

/// A repository someone contributed to.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContribRepo {
    #[serde(deserialize_with = "or_default")]
    pub name_with_owner: String,
    #[serde(deserialize_with = "or_default")]
    pub is_private: bool,
    /// Only organizations have an `id` here. The calendar asks for it, the timeline doesn't.
    #[serde(deserialize_with = "or_default")]
    pub owner: Person,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct InRepo {
    #[serde(deserialize_with = "or_default")]
    pub repository: ContribRepo,
    #[serde(deserialize_with = "or_default")]
    pub contributions: Total,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PrInRepo {
    #[serde(deserialize_with = "or_default")]
    pub repository: ContribRepo,
    #[serde(deserialize_with = "or_default")]
    pub contributions: PrContribs,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PrContribs {
    #[serde(deserialize_with = "or_default")]
    pub total_count: u64,
    #[serde(deserialize_with = "or_default")]
    pub nodes: Vec<Option<PrContrib>>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PrContrib {
    #[serde(deserialize_with = "or_default")]
    pub occurred_at: String,
    #[serde(deserialize_with = "or_default")]
    pub pull_request: ContribPr,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContribPr {
    #[serde(deserialize_with = "or_default")]
    pub number: u64,
    #[serde(deserialize_with = "or_default")]
    pub title: String,
    /// `OPEN`, `CLOSED` or `MERGED`.
    #[serde(deserialize_with = "or_default")]
    pub state: String,
    #[serde(deserialize_with = "or_default")]
    pub is_draft: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IssueInRepo {
    #[serde(deserialize_with = "or_default")]
    pub repository: ContribRepo,
    #[serde(deserialize_with = "or_default")]
    pub contributions: IssueContribs,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IssueContribs {
    #[serde(deserialize_with = "or_default")]
    pub total_count: u64,
    #[serde(deserialize_with = "or_default")]
    pub nodes: Vec<Option<IssueContrib>>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IssueContrib {
    #[serde(deserialize_with = "or_default")]
    pub occurred_at: String,
    #[serde(deserialize_with = "or_default")]
    pub issue: ContribIssue,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContribIssue {
    #[serde(deserialize_with = "or_default")]
    pub number: u64,
    #[serde(deserialize_with = "or_default")]
    pub title: String,
    /// `OPEN` or `CLOSED`.
    #[serde(deserialize_with = "or_default")]
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NewRepos {
    #[serde(deserialize_with = "or_default")]
    pub total_count: u64,
    #[serde(deserialize_with = "or_default")]
    pub nodes: Vec<Option<NewRepo>>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NewRepo {
    #[serde(deserialize_with = "or_default")]
    pub occurred_at: String,
    #[serde(deserialize_with = "or_default")]
    pub repository: RepoCard,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct RepoHeadAnswer {
    pub repository: Option<RepoHead>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct BranchName {
    #[serde(deserialize_with = "or_default")]
    pub name: String,
}

/// The answer to `MyForks`.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct MyForks {
    #[serde(deserialize_with = "or_default")]
    pub viewer: ForkOwner,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct ForkOwner {
    #[serde(deserialize_with = "or_default")]
    pub repositories: ForkList,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct ForkList {
    #[serde(deserialize_with = "or_default")]
    pub nodes: Vec<Fork>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Fork {
    #[serde(deserialize_with = "or_default")]
    pub name_with_owner: String,
    /// GitHub leaves it out if the user can't see it any more.
    pub parent: Option<RepoName>,
}

impl MyForks {
    /// The user's fork of this repository.
    pub fn of(&self, repo: &str) -> Option<&str> {
        let from = |f: &&Fork| f.parent.as_ref().is_some_and(|p| p.name_with_owner.eq_ignore_ascii_case(repo));
        self.viewer.repositories.nodes.iter().find(from).map(|f| &*f.name_with_owner)
    }
}

/// The numbers and buttons around a repository's name.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RepoHead {
    #[serde(deserialize_with = "or_default")]
    pub name_with_owner: String,
    #[serde(deserialize_with = "or_default")]
    pub is_private: bool,
    #[serde(deserialize_with = "or_default")]
    pub is_archived: bool,
    #[serde(deserialize_with = "or_default")]
    pub is_fork: bool,
    pub parent: Option<RepoName>,
    #[serde(deserialize_with = "or_default")]
    pub is_template: bool,
    /// Nobody has pushed a commit yet.
    #[serde(deserialize_with = "or_default")]
    pub is_empty: bool,
    #[serde(rename = "defaultBranchRef")]
    pub default_branch: Option<BranchName>,
    #[serde(deserialize_with = "or_default")]
    pub viewer_has_starred: bool,
    /// `SUBSCRIBED`, `UNSUBSCRIBED` or `IGNORED`.
    pub viewer_subscription: Option<String>,
    #[serde(deserialize_with = "or_default")]
    pub stargazer_count: u64,
    #[serde(deserialize_with = "or_default")]
    pub fork_count: u64,
    #[serde(deserialize_with = "or_default")]
    pub watchers: Total,
    #[serde(deserialize_with = "or_default")]
    pub issues: Total,
    #[serde(deserialize_with = "or_default")]
    pub pull_requests: Total,
    #[serde(deserialize_with = "or_default")]
    pub discussions: Total,
    #[serde(deserialize_with = "or_default")]
    pub has_issues_enabled: bool,
    #[serde(deserialize_with = "or_default")]
    pub has_discussions_enabled: bool,
    #[serde(deserialize_with = "or_default")]
    pub has_wiki_enabled: bool,
    #[serde(deserialize_with = "or_default")]
    pub has_projects_enabled: bool,
    #[serde(deserialize_with = "or_default")]
    pub branches: Total,
    #[serde(deserialize_with = "or_default")]
    pub tags: Total,
    #[serde(deserialize_with = "or_default")]
    pub releases: Total,
    #[serde(deserialize_with = "or_default")]
    pub owner: Actor,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_people_and_organizations() {
        let person = r#"{"repositoryOwner": {"__typename": "User", "login": "mona", "name": "", "bio": null,
            "status": null, "followers": {"totalCount": 3}, "organizations": {"nodes": [null, {"login": "acme"}]},
            "itemShowcase": {"hasPinnedItems": true, "items": {"nodes": [{}, {"nameWithOwner": "mona/x"}]}}}}"#;
        let person = serde_json::from_str::<ProfileAnswer>(person).unwrap().repository_owner.unwrap();
        assert!(!person.is_org());
        assert_eq!(person.shown_name(), "mona");
        assert_eq!((person.followers.total_count, person.organizations.iter().count()), (3, 1));

        let org = r#"{"repositoryOwner": {"__typename": "Organization", "login": "acme", "name": "Acme",
            "membersWithRole": {"totalCount": 9, "nodes": [{"login": "ada"}]}}}"#;
        let org = serde_json::from_str::<ProfileAnswer>(org).unwrap().repository_owner.unwrap();
        assert!(org.is_org());
        assert_eq!((org.shown_name(), org.members_with_role.total_count), ("Acme", 9));

        let nobody = serde_json::from_str::<ProfileAnswer>(r#"{"repositoryOwner": null}"#).unwrap();
        assert_eq!(nobody.repository_owner, None);
    }

    #[test]
    fn reads_every_kind_of_list() {
        let page =
            |list: &str| format!(r#"{{"totalCount": 2, "pageInfo": {{"hasNextPage": true}}, "nodes": [{list}]}}"#);
        let repo = page(r#"{"nameWithOwner": "a/b"}, null"#);
        for (owner, list) in [("repositoryOwner", "repositories"), ("user", "starredRepositories")] {
            let answer =
                serde_json::from_str::<ListAnswer>(&format!(r#"{{"{owner}": {{"{list}": {repo}}}}}"#)).unwrap();
            let repos = answer.owner.unwrap().repos.unwrap();
            assert_eq!((repos.nodes.iter().flatten().count(), repos.page_info.has_next_page), (1, true));
        }
        let people = page(r#"{"login": "ada"}"#);
        for (owner, list) in [("user", "followers"), ("user", "following"), ("organization", "membersWithRole")] {
            let answer =
                serde_json::from_str::<ListAnswer>(&format!(r#"{{"{owner}": {{"{list}": {people}}}}}"#)).unwrap();
            assert_eq!(answer.owner.unwrap().people.unwrap().total_count, 2);
        }
    }

    #[test]
    fn finds_the_emoji_of_a_status() {
        let emoji = |html: &str| Status { emoji_html: Some(html.into()), ..Default::default() }.emoji();
        assert_eq!(emoji(r#"<div><g-emoji class="g-emoji">🚀</g-emoji></div>"#), "🚀");
        assert_eq!(emoji(r#"<div><img src="octocat.png"></div>"#), "");
        let raw = Status { emoji: Some("🎯".into()), ..Default::default() };
        assert_eq!(raw.emoji(), "🎯");
        let code = Status { emoji: Some(":rocket:".into()), ..Default::default() };
        assert_eq!(code.emoji(), "");
    }

    #[test]
    fn expired_status_is_never_active() {
        let now = parse_iso_unix("2026-12-26T12:00:00Z").unwrap();
        let past = Status {
            message: Some("Old".into()),
            expires_at: Some("2026-12-26T11:59:59Z".into()),
            ..Default::default()
        };
        assert!(past.is_expired(now));
        assert!(!past.is_active(now));

        let future = Status {
            message: Some("Active".into()),
            expires_at: Some("2026-12-26T12:00:01Z".into()),
            ..Default::default()
        };
        assert!(!future.is_expired(now));
        assert!(future.is_active(now));

        let forever = Status { indicates_limited_availability: true, ..Default::default() };
        assert!(!forever.is_expired(now));
        assert!(forever.is_active(now));
    }

    #[test]
    fn reads_colors_and_names() {
        let rust = Language { name: "Rust".into(), color: Some("#dea584".into()) };
        assert_eq!(rust.hex(), Some(0xdea5_84ff));
        assert_eq!(Language { name: "?".into(), color: Some("#fff".into()) }.hex(), None);
        let repo = RepoCard { name_with_owner: "mona/tool".into(), is_archived: true, ..Default::default() };
        assert_eq!((repo.name(), repo.visibility().as_str()), ("tool", "Public archive"));
    }

    #[test]
    fn nulls_default_in_profile_and_calendar() {
        let profile: ProfileAnswer = serde_json::from_str(
            r#"{"repositoryOwner":{"__typename":null,"login":null,"avatarUrl":null,"isViewer":null,"contributionsCollection":{"contributionYears":null}}}"#,
        )
        .unwrap();
        assert!(profile.repository_owner.is_some());

        let cal: ContributionsAnswer = serde_json::from_str(
            r#"{"user":{"contributionsCollection":{"hasActivityInThePast":null,"contributionCalendar":{"totalContributions":null,"weeks":null},"pullRequestContributionsByRepository":[{"repository":null,"contributions":{"totalCount":null,"nodes":[null,{"occurredAt":null,"pullRequest":{"number":null,"title":null,"state":null,"isDraft":null}}]}}],"issueContributionsByRepository":[{"repository":{"nameWithOwner":"a/b"},"contributions":{"totalCount":1,"nodes":[{"occurredAt":"2026-12-03T10:00:00Z","issue":{"number":7,"title":"Fix","state":"OPEN"}}]}}]}}}"#,
        )
        .unwrap();
        let cc = &cal.user.unwrap().contributions_collection;
        assert!(!cc.has_activity_in_the_past);
        assert_eq!(cc.issue_contributions_by_repository[0].contributions.nodes[0].as_ref().unwrap().issue.number, 7);
    }
}
