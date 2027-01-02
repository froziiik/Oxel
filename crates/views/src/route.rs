//! Places in the app, and the github.com addresses they stand for.

use std::path::PathBuf;

use github::packages::PackageKind;
use serde::{Deserialize, Serialize};
use sync::{
    activity::ActivityFilter,
    code::{encode_path, is_full_sha},
    find::{Kind as SearchKind, Since},
    security::AlertKind,
    wants::encode,
};
use ui::Octicon;

use crate::{seek::Sought, terms};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Route {
    /// What a notification is about, while Oxel finds out its address. Then that page takes its place.
    Seek {
        repo: String,
        sought: Sought,
    },
    /// A comment in a conversation. Only a way to get there: the tab keeps `on` as its place.
    Comment {
        on: Box<Route>,
        mark: Mark,
    },
    Package {
        owner: String,
        repo: Option<String>,
        kind: PackageKind,
        name: String,
    },
    RepoPackages {
        repo: String,
    },
    /// What a new tab shows: repositories, and what waits for the user.
    Home,
    Codespaces,
    Inbox,
    /// A person or an organization.
    Profile {
        login: String,
        tab: ProfileTab,
    },
    /// A user's star list (`github.com/stars/LOGIN/lists/SLUG`).
    Team {
        org: String,
        slug: String,
        tab: TeamTab,
    },
    StarList {
        login: String,
        slug: String,
    },
    /// GitHub search text, such as `is:open author:@me`.
    Pulls(String),
    Issues(String),
    Milestones {
        repo: String,
        closed: bool,
    },
    Milestone {
        repo: String,
        number: u64,
    },
    Labels {
        repo: String,
    },
    Pull {
        repo: String,
        number: u64,
        #[serde(default)]
        tab: PullTab,
    },
    Issue {
        repo: String,
        number: u64,
    },
    IssueDocument {
        repo: String,
        number: u64,
        document: u64,
    },
    NewIssue(String),
    NewPull {
        repo: String,
        range: String,
    },
    /// The form for a new repository, maybe from a template such as `acme/starter`.
    NewRepo {
        template: Option<String>,
    },
    /// The form that copies a repository from another server.
    Import,
    /// Puts a folder of this Mac on GitHub: into `repo`, or into a new repository.
    Publish {
        path: PathBuf,
        repo: Option<String>,
    },
    /// What happened to a repository's branches.
    Activity {
        repo: String,
        filter: ActivityFilter,
    },
    /// The numbers of a repository.
    Insights {
        repo: String,
        page: InsightsTab,
        /// One of `PERIODS` for the pulse, else empty.
        period: String,
    },
    /// What GitHub found in a repository, and its policy.
    Security {
        repo: String,
        page: SecurityTab,
        /// Filters as on github.com, such as `is:open severity:high`.
        query: String,
    },
    /// What people who administer a repository can change about it.
    RepoSettings {
        repo: String,
        page: SettingsTab,
    },
    /// One ruleset, or with no id a new one.
    Ruleset {
        repo: String,
        id: Option<u64>,
    },
    /// One deployment environment's settings.
    Environment {
        repo: String,
        id: u64,
    },
    /// One webhook, or with no id a new one.
    Webhook {
        repo: String,
        id: Option<u64>,
    },
    Alert {
        repo: String,
        kind: AlertKind,
        number: u64,
    },
    Advisory {
        repo: String,
        ghsa: String,
    },
    NewAdvisory {
        repo: String,
    },
    Advisories {
        query: String,
    },
    KnownAdvisory {
        ghsa: String,
    },
    MyAlerts,
    /// Where a repository was deployed.
    Deployments {
        repo: String,
        /// The name of one environment.
        environment: Option<String>,
    },
    /// A repository's discussions. The text filters as on github.com, such as `is:open sort:top`.
    Discussions {
        repo: String,
        /// The short name of a category, or nothing.
        category: String,
        query: String,
    },
    Discussion {
        repo: String,
        number: u64,
    },
    NewDiscussion {
        repo: String,
        category: String,
    },
    /// A page of a repository's wiki (`page == ""` means Home).
    Wiki {
        repo: String,
        page: String,
        rev: Option<String>,
    },
    /// Revisions of a wiki page (or the whole wiki if `page` is empty), or a diff between two.
    WikiHistory {
        repo: String,
        page: String,
        compare: String,
    },
    /// Creating (`page == ""`) or editing a wiki page.
    WikiEdit {
        repo: String,
        page: String,
    },
    /// Who forked a repository.
    Forks(String),
    /// Who starred a repository.
    Stargazers(String),
    /// Who watches a repository.
    Watchers(String),
    Repo(String),
    /// A folder or file at a ref (`rev == ""` means the default branch).
    Code {
        repo: String,
        rev: String,
        path: String,
    },
    Blame {
        repo: String,
        rev: String,
        path: String,
    },
    /// The pages that change files with a commit. `rev` is a branch, or empty for the default one.
    EditFile {
        repo: String,
        rev: String,
        path: String,
    },
    NewFile {
        repo: String,
        rev: String,
        folder: String,
    },
    UploadFiles {
        repo: String,
        rev: String,
        folder: String,
    },
    /// A file, or a folder with everything in it.
    DeleteFile {
        repo: String,
        rev: String,
        path: String,
    },
    Commits {
        repo: String,
        rev: String,
        path: String,
    },
    /// Someone's commits on the default branch.
    CommitsBy {
        repo: String,
        author: String,
    },
    Commit {
        repo: String,
        sha: String,
    },
    Branches(String),
    MergeQueue {
        repo: String,
        branch: String,
    },
    Tags(String),
    Releases(String),
    Release {
        repo: String,
        tag: String,
    },
    /// The form for a release. Without a tag it makes a new one.
    EditRelease {
        repo: String,
        tag: Option<String>,
    },
    Compare {
        repo: String,
        range: String,
    },
    CodeSearch {
        repo: Option<String>,
        query: String,
    },
    /// General GitHub search for repositories, people, commits, topics and discussions.
    Search {
        #[serde(default)]
        kind: SearchKind,
        query: String,
    },
    /// Explore: new and popular, topics of your stars, and featured topics.
    Explore,
    /// One GitHub topic and its repositories.
    Topic(String),
    /// "New and popular" repositories, optionally filtered by language and time window.
    Trending {
        #[serde(default)]
        language: String,
        #[serde(default)]
        since: Since,
    },
    /// Lines of a file, counted from 1.
    Lines {
        repo: String,
        rev: String,
        path: String,
        from: usize,
        to: usize,
    },
    /// Workflow runs. `workflow` is a file name such as `ci.yml`, or empty for all of them.
    Actions {
        repo: String,
        workflow: String,
        /// GitHub's filter text, such as `branch:main is:failure`.
        query: String,
    },
    Run {
        repo: String,
        id: u64,
        /// An earlier attempt. `None` is the last one.
        attempt: Option<u64>,
        job: Option<u64>,
    },
    /// What a repository's workflows keep between runs.
    Caches(String),
    /// Starter workflows to add a new workflow file.
    NewWorkflow(String),
    /// Two runs of a workflow, side by side.
    CompareRuns {
        repo: String,
        before: u64,
        after: u64,
    },
    /// Inside an artifact of a run.
    Artifact {
        repo: String,
        run: u64,
        id: u64,
    },
    Projects {
        repo: String,
        closed: bool,
        words: String,
    },
    Project {
        owner: String,
        org: bool,
        number: u64,
        view: Option<u64>,
    },
    /// Where a project's fields are added and changed.
    ProjectFields {
        owner: String,
        org: bool,
        number: u64,
    },
    ProjectSettings {
        owner: String,
        org: bool,
        number: u64,
    },
    /// Archived items of a project.
    ProjectArchive {
        owner: String,
        org: bool,
        number: u64,
    },
    /// Tasks of Copilot's agent, the user's or those in a repository.
    Agents {
        repo: Option<String>,
    },
    /// What starts Copilot by itself in a repository.
    Automations(String),
    NewAutomation(String),
    Automation {
        repo: String,
        id: String,
    },
    /// What Copilot answers from, the user's and those of their organizations.
    Spaces,
    NewSpace,
    Space {
        owner: String,
        number: u64,
    },
    AgentTask {
        /// Empty if nothing said which one.
        repo: String,
        id: String,
    },
    /// The gists of someone, or of the user if `login` is empty.
    Gists {
        login: String,
        tab: GistTab,
    },
    Gist {
        /// Empty if nothing said whose it is.
        owner: String,
        id: String,
        /// An earlier revision. `None` is the last one.
        sha: Option<String>,
    },
    NewGist,
    EditGist {
        owner: String,
        id: String,
    },
    Drafts,
    /// Changes that GitHub doesn't have yet.
    Waiting,
    /// About Oxel itself.
    Help(crate::help::HelpTopic),
    History,
    InboxRules,
    Watching,
    InboxRule {
        index: Option<usize>,
        from: String,
    },
    Clones,
    Local {
        path: PathBuf,
    },
    /// Oxel's own settings. Those of a repository are `RepoSettings`.
    Settings(AppSettings),
}

/// What a link to a part of a conversation points to, by GitHub's number for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Mark {
    Comment(u64),
    /// On lines of a pull request.
    ReviewComment(u64),
    Review(u64),
    Discussion(u64),
}

impl Mark {
    /// From what follows the `#` in an address.
    fn from_fragment(text: &str) -> Option<Self> {
        let after = |prefix: &str| text.strip_prefix(prefix)?.parse().ok();
        after("issuecomment-")
            .map(Self::Comment)
            .or_else(|| after("discussion_r").or_else(|| after("r")).map(Self::ReviewComment))
            .or_else(|| after("pullrequestreview-").map(Self::Review))
            .or_else(|| after("discussioncomment-").map(Self::Discussion))
    }

    /// From where the API has a comment.
    pub fn from_api(url: &str) -> Option<Self> {
        let (before, id) = url.rsplit_once('/')?;
        let id = id.parse().ok()?;
        match before {
            _ if before.ends_with("/issues/comments") => Some(Self::Comment(id)),
            _ if before.ends_with("/pulls/comments") => Some(Self::ReviewComment(id)),
            _ => None,
        }
    }

    pub fn fragment(self) -> String {
        match self {
            Self::Comment(id) => format!("issuecomment-{id}"),
            Self::ReviewComment(id) => format!("discussion_r{id}"),
            Self::Review(id) => format!("pullrequestreview-{id}"),
            Self::Discussion(id) => format!("discussioncomment-{id}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ProfileTab {
    #[default]
    Overview,
    Repositories,
    Packages,
    Projects,
    Stars,
    Followers,
    Following,
    /// The members of an organization.
    People,
    /// The teams of an organization.
    Teams,
}

/// The parts of a team's page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TeamTab {
    #[default]
    Members,
    Repositories,
    Teams,
}

impl ProfileTab {
    /// As the address has it.
    fn name(self) -> &'static str {
        match self {
            Self::Overview => "",
            Self::Repositories => "repositories",
            Self::Packages => "packages",
            Self::Projects => "projects",
            Self::Stars => "stars",
            Self::Followers => "followers",
            Self::Following => "following",
            Self::People => "people",
            Self::Teams => "teams",
        }
    }

    fn from_name(name: &str) -> Self {
        if name == "packages" {
            return Self::Packages;
        }
        let all = [
            Self::Repositories,
            Self::Projects,
            Self::Stars,
            Self::Followers,
            Self::Following,
            Self::People,
            Self::Teams,
        ];
        all.into_iter().find(|t| t.name() == name).unwrap_or_default()
    }
}

/// The lists of gists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum GistTab {
    #[default]
    All,
    Starred,
    /// Everybody's.
    Public,
}

/// The parts of a pull request's page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PullTab {
    #[default]
    Conversation,
    Commits,
    Checks,
    Files,
}

impl PullTab {
    pub const ALL: [Self; 4] = [Self::Conversation, Self::Commits, Self::Checks, Self::Files];

    /// As the address has it, with a slash.
    fn path(self) -> &'static str {
        match self {
            Self::Conversation => "",
            Self::Commits => "/commits",
            Self::Checks => "/checks",
            Self::Files => "/files",
        }
    }

    fn from_path(name: &str) -> Self {
        match name {
            "commits" => Self::Commits,
            "checks" => Self::Checks,
            "files" | "changes" => Self::Files,
            _ => Self::Conversation,
        }
    }
}

/// The part of a repository a page belongs to: what is underlined below the header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Code,
    Issues,
    Pulls,
    Discussions,
    Actions,
    Projects,
    Security,
    Insights,
    Wiki,
    Agents,
    Settings,
}

/// The pages of the tab "Settings".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SettingsTab {
    #[default]
    General,
    Access,
    Limits,
    Rules,
    Branches,
    Secrets,
    Environments,
    Webhooks,
    Keys,
    Actions,
    Runners,
    Pages,
    Autolinks,
    Properties,
}

impl SettingsTab {
    pub const ALL: [Self; 14] = [
        Self::General,
        Self::Access,
        Self::Limits,
        Self::Rules,
        Self::Branches,
        Self::Secrets,
        Self::Environments,
        Self::Webhooks,
        Self::Keys,
        Self::Actions,
        Self::Runners,
        Self::Pages,
        Self::Autolinks,
        Self::Properties,
    ];

    fn path(self) -> &'static str {
        match self {
            Self::General => "",
            Self::Access => "/access",
            Self::Limits => "/interaction_limits",
            Self::Rules => "/rules",
            Self::Branches => "/branches",
            Self::Secrets => "/secrets/actions",
            Self::Environments => "/environments",
            Self::Webhooks => "/hooks",
            Self::Keys => "/keys",
            Self::Actions => "/actions",
            Self::Runners => "/actions/runners",
            Self::Pages => "/pages",
            Self::Autolinks => "/key_links",
            Self::Properties => "/custom-properties",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Access => "Collaborators and teams",
            Self::Limits => "Moderation limits",
            Self::Rules => "Rules",
            Self::Branches => "Branch protection",
            Self::Secrets => "Secrets and variables",
            Self::Environments => "Environments",
            Self::Webhooks => "Webhooks",
            Self::Keys => "Deploy keys",
            Self::Actions => "Actions",
            Self::Runners => "Runners",
            Self::Pages => "Pages",
            Self::Autolinks => "Autolinks",
            Self::Properties => "Custom properties",
        }
    }
}

/// The sections of Oxel's own settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum AppSettings {
    #[default]
    General,
    Account,
    Usage,
    Appearance,
    Shortcuts,
    Inbox,
    Alerts,
    PullRequests,
    Git,
    Access,
    Dependencies,
    Advanced,
    Storage,
    Diagnostics,
}

impl AppSettings {
    /// In the order of the list beside them.
    pub const ALL: [Self; 14] = [
        Self::General,
        Self::Account,
        Self::Usage,
        Self::Appearance,
        Self::Shortcuts,
        Self::Inbox,
        Self::Alerts,
        Self::PullRequests,
        Self::Git,
        Self::Access,
        Self::Dependencies,
        Self::Advanced,
        Self::Storage,
        Self::Diagnostics,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Account => "Account",
            Self::Usage => "Usage",
            Self::Appearance => "Appearance",
            Self::Shortcuts => "Shortcuts",
            Self::Inbox => "Inbox",
            Self::Alerts => "Alerts",
            Self::PullRequests => "Pull requests",
            Self::Git => "Git",
            Self::Access => "GitHub access",
            Self::Dependencies => "Dependencies",
            Self::Advanced => "Advanced",
            Self::Storage => "Storage",
            Self::Diagnostics => "Diagnostics",
        }
    }
}

/// The pages of the tab "Insights".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum InsightsTab {
    #[default]
    Pulse,
    Contributors,
    Community,
    Traffic,
    Commits,
    CodeFrequency,
    /// Only Oxel has this one.
    Stars,
    Dependencies,
    ActionsPerformance,
}

impl InsightsTab {
    pub const ALL: [Self; 9] = [
        Self::Pulse,
        Self::Contributors,
        Self::Community,
        Self::Traffic,
        Self::Commits,
        Self::CodeFrequency,
        Self::Stars,
        Self::Dependencies,
        Self::ActionsPerformance,
    ];

    fn path(self) -> &'static str {
        match self {
            Self::Pulse => "pulse",
            Self::Contributors => "graphs/contributors",
            Self::Community => "community",
            Self::Traffic => "graphs/traffic",
            Self::Commits => "graphs/commit-activity",
            Self::CodeFrequency => "graphs/code-frequency",
            Self::Stars => "graphs/stars",
            Self::Dependencies => "network/dependencies",
            Self::ActionsPerformance => "actions/metrics/performance",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Pulse => "Pulse",
            Self::Contributors => "Contributors",
            Self::Community => "Community standards",
            Self::Traffic => "Traffic",
            Self::Commits => "Commits",
            Self::CodeFrequency => "Code frequency",
            Self::Stars => "Stars",
            Self::Dependencies => "Dependencies",
            Self::ActionsPerformance => "Actions performance",
        }
    }
}

/// How far back the pulse goes: github.com's name in the address, days, and what people read.
pub const PERIODS: [(&str, i64, &str); 4] =
    [("daily", 1, "24 hours"), ("halfweekly", 3, "3 days"), ("weekly", 7, "1 week"), ("monthly", 30, "1 month")];

/// The pages of the tab "Security".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SecurityTab {
    #[default]
    Overview,
    Policy,
    Advisories,
    Dependabot,
    CodeScanning,
    SecretScanning,
    Quality,
}

impl SecurityTab {
    pub const ALL: [Self; 7] = [
        Self::Overview,
        Self::Policy,
        Self::Advisories,
        Self::Dependabot,
        Self::CodeScanning,
        Self::SecretScanning,
        Self::Quality,
    ];

    fn path(self) -> &'static str {
        match self {
            Self::Overview => "",
            Self::Policy => "/policy",
            Self::Advisories => "/advisories",
            Self::Dependabot => "/dependabot",
            Self::CodeScanning => "/code-scanning",
            Self::SecretScanning => "/secret-scanning",
            Self::Quality => "/quality",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Policy => "Policy",
            Self::Advisories => "Advisories",
            Self::Dependabot => "Dependabot",
            Self::CodeScanning => "Code scanning",
            Self::SecretScanning => "Secret scanning",
            Self::Quality => "Code quality",
        }
    }

    /// The alerts it lists.
    pub fn alerts(self) -> Option<AlertKind> {
        match self {
            Self::Dependabot => Some(AlertKind::Dependabot),
            Self::CodeScanning => Some(AlertKind::Code),
            Self::SecretScanning => Some(AlertKind::Secret),
            _ => None,
        }
    }

    pub fn of(kind: AlertKind) -> Self {
        match kind {
            AlertKind::Dependabot => Self::Dependabot,
            AlertKind::Code => Self::CodeScanning,
            AlertKind::Secret => Self::SecretScanning,
        }
    }
}

/// What a list of alerts starts with.
pub const OPEN_ALERTS: &str = "is:open";

/// First path segments reserved by github.com (not repository owners).
const RESERVED_OWNERS: &[&str] = &[
    "settings",
    "orgs",
    "notifications",
    "marketplace",
    "topics",
    "explore",
    "sponsors",
    "features",
    "login",
    "about",
    "collections",
    "trending",
    "stars",
    "new",
    "organizations",
    "users",
    "codespaces",
    "apps",
    "search",
    "enterprise",
    "pricing",
    "customer-stories",
    "security",
    "site",
    "contact",
    "account",
    "codespaces",
    "copilot",
    "customer-terms",
    "dashboard",
    "discussions",
    "events",
    "home",
    "join",
    "logout",
    "models",
    "partners",
    "projects",
    "readme",
    "repos",
    "resources",
    "signup",
    "solutions",
    "team",
    "watching",
];

fn is_reserved_owner(owner: &str) -> bool {
    RESERVED_OWNERS.iter().any(|r| r.eq_ignore_ascii_case(owner))
}

/// Returns the repository if `query` contains exactly one unique `repo:owner/name` qualifier.
pub fn single_repo(query: &str) -> Option<String> {
    let mut found: Option<String> = None;
    for repo in terms::values(query, "repo") {
        if repo.split('/').count() != 2 || repo.starts_with('/') || repo.ends_with('/') {
            return None;
        }
        match &found {
            None => found = Some(repo),
            Some(prev) if prev.eq_ignore_ascii_case(&repo) => {}
            Some(_) => return None,
        }
    }
    found
}

/// A page as seen by one account.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Place {
    pub account: u64,
    pub route: Route,
}

pub const MY_PULLS: &str = "is:open author:@me";
pub const MY_ISSUES: &str = "is:open assignee:@me";

/// In names a `+` is just a plus. It stands for a space only after the `?`.
pub(crate) fn decode_name(text: &str) -> String {
    decode(&text.replace('+', "%2B"))
}

/// Percent-encodes one path segment, including `/`, `:`, spaces, and non-ASCII bytes.
pub(crate) fn encode_name(text: &str) -> String {
    encode(text).replace('+', "%20")
}

fn is_wiki_page(raw: &str) -> bool {
    let name = decode_name(raw);
    if name.is_empty() || matches!(raw, "_pages" | "_history" | "_compare" | "_new" | "_edit") {
        return false;
    }
    let picture = name.rsplit_once('.').is_some_and(|(_, ext)| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "ico" | "bmp" | "avif"
        )
    });
    !picture
}

fn is_wiki_compare(text: &str) -> bool {
    let is_sha = |s: &str| (7..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit());
    match text.split_once("...") {
        Some((a, b)) => is_sha(a) && is_sha(b),
        None => is_sha(text),
    }
}

fn decode_path(parts: &[&str]) -> String {
    parts.iter().map(|s| decode_name(s)).collect::<Vec<_>>().join("/")
}

fn rev_and_path(rev: &str, path: &str) -> String {
    let rev = if rev.is_empty() { "HEAD" } else { rev };
    let slash = if path.is_empty() { "" } else { "/" };
    format!("{}{slash}{}", encode_path(rev), encode_path(path))
}

/// The lines in `L10`, `L10-L20` or `L10C3-L20C9`, counted from 1.
pub fn line_range(fragment: &str) -> Option<(usize, usize)> {
    let line = |text: &str| {
        let digits = text.trim_start_matches(['L', 'l']);
        let digits = digits.split(['C', 'c']).next().unwrap_or_default();
        digits.parse::<usize>().ok().filter(|n| *n > 0)
    };
    let fragment = fragment.trim_start_matches('#');
    if !fragment.starts_with(['L', 'l']) {
        return None;
    }
    let (from, to) = fragment.split_once('-').unwrap_or((fragment, fragment));
    let (from, to) = (line(from)?, line(to)?);
    Some((from.min(to), from.max(to)))
}

fn decode(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        rest = tail;
        match (first, tail) {
            (b'+', _) => bytes.push(b' '),
            (b'%', [a, b, after @ ..]) => {
                match std::str::from_utf8(&[*a, *b]).ok().and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                    Some(byte) => (bytes.push(byte), rest = after).0,
                    None => bytes.push(b'%'),
                }
            }
            (b, _) => bytes.push(*b),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// What a repository's lists show at first.
pub const OPEN: &str = "state:open";
/// What github.com's list of discussions starts with.
pub const OPEN_DISCUSSIONS: &str = "is:open";

/// A repository's own list has its own address.
fn list_url(query: &str, page: &str, kind: &str) -> String {
    let Some(repo) = single_repo(query) else { return format!("https://github.com/{page}?q={}", encode(query)) };
    match terms::without_repo(query) {
        rest if rest == OPEN => format!("https://github.com/{repo}/{page}"),
        rest => format!("https://github.com/{repo}/{page}?q={}", encode(format!("{kind} {rest}").trim())),
    }
}

const GIST: &str = "https://gist.github.com";

impl Route {
    /// The answer that a page is mostly made of, to say from when it is. `None` where no single one says it.
    pub fn main_answer(&self) -> Option<sync::Want> {
        use sync::{actions, code, discussions, profile, releases, wants, wiki};
        Some(match self {
            Self::Issue { repo, number } | Self::Pull { repo, number, .. } => wants::timeline(repo, *number),
            Self::Discussion { repo, number } => discussions::discussion(repo, *number),
            Self::Repo(repo) | Self::Code { repo, .. } => code::repository(repo),
            Self::Profile { login, .. } => profile::profile(login),
            Self::Actions { repo, .. } => actions::runs(repo, &actions::RunFilter::default(), 1),
            Self::Commit { repo, sha } => code::commit(repo, sha),
            Self::Releases(repo) => code::releases(repo),
            Self::Release { repo, tag } => releases::release(repo, tag),
            Self::Wiki { repo, .. } => wiki::index(repo),
            _ => return None,
        })
    }

    /// This page, at a comment in it.
    pub fn at(self, mark: Mark) -> Self {
        let on = match self {
            Self::Pull { repo, number, .. } => Self::pull(repo, number),
            on @ (Self::Issue { .. } | Self::Discussion { .. }) => on,
            other => return other,
        };
        Self::Comment { on: on.into(), mark }
    }

    /// The page, and the place in it to go to.
    pub fn split(self) -> (Self, Option<Mark>) {
        match self {
            Self::Comment { on, mark } => (*on, Some(mark)),
            page => (page, None),
        }
    }

    pub fn url(&self) -> String {
        let at = "https://github.com";
        match self {
            Self::Codespaces => format!("{at}/codespaces"),
            Self::Home => at.into(),
            Self::Inbox => format!("{at}/notifications"),
            Self::Watching => format!("{at}/watching"),
            Self::Profile { login, tab } => match tab {
                ProfileTab::Overview => format!("{at}/{login}"),
                tab @ (ProfileTab::People | ProfileTab::Teams) => format!("{at}/orgs/{login}/{}", tab.name()),
                tab => format!("{at}/{login}?tab={}", tab.name()),
            },
            Self::Team { org, slug, tab } => {
                let tab = match tab {
                    TeamTab::Members => "",
                    TeamTab::Repositories => "/repositories",
                    TeamTab::Teams => "/teams",
                };
                format!("{at}/orgs/{org}/teams/{slug}{tab}")
            }
            Self::StarList { login, slug } => format!("{at}/stars/{login}/lists/{slug}"),
            Self::Pulls(q) => list_url(q, "pulls", "is:pr"),
            Self::Issues(q) => list_url(q, "issues", "is:issue"),
            Self::Seek { repo, sought } => sought.list(repo, None).url(),
            Self::Comment { on, mark } => format!("{}#{}", on.url(), mark.fragment()),
            Self::Pull { repo, number, tab } => format!("{at}/{repo}/pull/{number}{}", tab.path()),
            Self::Issue { repo, number } => format!("{at}/{repo}/issues/{number}"),
            Self::IssueDocument { repo, number, document } => {
                format!("{at}/{repo}/issues/{number}/artifacts/{document}")
            }
            Self::Milestones { repo, closed } => {
                format!("{at}/{repo}/milestones{}", if *closed { "?state=closed" } else { "" })
            }
            Self::Milestone { repo, number } => format!("{at}/{repo}/milestone/{number}"),
            Self::Labels { repo } => format!("{at}/{repo}/labels"),
            Self::NewIssue(repo) => format!("{at}/{repo}/issues/new"),
            Self::NewPull { repo, range } => {
                if range.is_empty() {
                    format!("{at}/{repo}/compare?expand=1")
                } else {
                    format!("{at}/{repo}/compare/{}?expand=1", encode_path(range))
                }
            }
            Self::NewRepo { template: None } => format!("{at}/new"),
            Self::NewRepo { template: Some(template) } => {
                let (owner, name) = template.split_once('/').unwrap_or_default();
                format!("{at}/new?template_name={}&template_owner={}", encode(name), encode(owner))
            }
            Self::Import => format!("{at}/new/import"),
            Self::Forks(repo) => format!("{at}/{repo}/forks"),
            Self::Stargazers(repo) => format!("{at}/{repo}/stargazers"),
            Self::Activity { repo, filter } => match filter.query() {
                query if query.is_empty() => format!("{at}/{repo}/activity"),
                query => format!("{at}/{repo}/activity?{query}"),
            },
            Self::Insights { repo, page, period } => {
                let period = if period.is_empty() { String::new() } else { format!("/{period}") };
                format!("{at}/{repo}/{}{period}", page.path())
            }
            Self::Security { repo, page, query } => {
                let plain = query.is_empty() || (query == OPEN_ALERTS && page.alerts().is_some());
                let filter = if plain { String::new() } else { format!("?q={}", encode(query)) };
                format!("{at}/{repo}/security{}{filter}", page.path())
            }
            // This address works for everyone, the one below the settings only for admins.
            Self::RepoSettings { repo, page: SettingsTab::Rules } => format!("{at}/{repo}/rules"),
            Self::Ruleset { repo, id: Some(id) } => format!("{at}/{repo}/rules/{id}"),
            Self::Ruleset { repo, id: None } => format!("{at}/{repo}/settings/rules/new"),
            Self::Environment { repo, id } => format!("{at}/{repo}/settings/environments/{id}/edit"),
            Self::Webhook { repo, id: Some(id) } => format!("{at}/{repo}/settings/hooks/{id}"),
            Self::Webhook { repo, id: None } => format!("{at}/{repo}/settings/hooks/new"),
            Self::RepoSettings { repo, page } => format!("{at}/{repo}/settings{}", page.path()),
            Self::Alert { repo, kind, number } => format!("{at}/{repo}/security/{}/{number}", kind.path()),
            Self::Advisory { repo, ghsa } => format!("{at}/{repo}/security/advisories/{ghsa}"),
            Self::NewAdvisory { repo } => format!("{at}/{repo}/security/advisories/new"),
            Self::Advisories { query } if query.is_empty() => format!("{at}/advisories"),
            Self::Advisories { query } => format!("{at}/advisories?query={}", encode(query)),
            Self::KnownAdvisory { ghsa } => format!("{at}/advisories/{ghsa}"),
            Self::MyAlerts => at.into(),
            Self::Deployments { repo, environment: None } => format!("{at}/{repo}/deployments"),
            Self::Deployments { repo, environment: Some(name) } => {
                format!("{at}/{repo}/deployments/{}", encode(name).replace('+', "%20"))
            }
            Self::Discussions { repo, category, query } => {
                let place = if category.is_empty() { String::new() } else { format!("/categories/{category}") };
                let filter =
                    if query == OPEN_DISCUSSIONS { String::new() } else { format!("?discussions_q={}", encode(query)) };
                format!("{at}/{repo}/discussions{place}{filter}")
            }
            Self::Discussion { repo, number } => format!("{at}/{repo}/discussions/{number}"),
            Self::NewDiscussion { repo, category } if category.is_empty() => {
                format!("{at}/{repo}/discussions/new/choose")
            }
            Self::NewDiscussion { repo, category } => {
                format!("{at}/{repo}/discussions/new?category={}", encode(category))
            }
            Self::Wiki { repo, page, rev: None } if page.is_empty() => format!("{at}/{repo}/wiki"),
            Self::Wiki { repo, page, rev: None } => format!("{at}/{repo}/wiki/{}", encode_name(page)),
            Self::Wiki { repo, page, rev: Some(sha) } => {
                let page = if page.is_empty() { "Home" } else { page };
                format!("{at}/{repo}/wiki/{}/{sha}", encode_name(page))
            }
            Self::WikiHistory { repo, page, compare } => {
                let who = if page.is_empty() { String::new() } else { format!("/{}", encode_name(page)) };
                if compare.is_empty() {
                    format!("{at}/{repo}/wiki{who}/_history")
                } else {
                    format!("{at}/{repo}/wiki{who}/_compare/{compare}")
                }
            }
            Self::WikiEdit { repo, page } if page.is_empty() => format!("{at}/{repo}/wiki/_new"),
            Self::WikiEdit { repo, page } => format!("{at}/{repo}/wiki/{}/_edit", encode_name(page)),
            Self::Watchers(repo) => format!("{at}/{repo}/watchers"),
            Self::Repo(repo) => format!("{at}/{repo}"),
            Self::Code { repo, rev, path } => match (rev.is_empty(), path.is_empty()) {
                (true, true) => format!("{at}/{repo}"),
                (_, _) => format!("{at}/{repo}/tree/{}", rev_and_path(rev, path)),
            },
            Self::Lines { repo, rev, path, from, to } => {
                let end = if from == to { String::new() } else { format!("-L{to}") };
                format!("{at}/{repo}/blob/{}#L{from}{end}", rev_and_path(rev, path))
            }
            Self::Blame { repo, rev, path } => format!("{at}/{repo}/blame/{}", rev_and_path(rev, path)),
            Self::EditFile { repo, rev, path } => format!("{at}/{repo}/edit/{}", rev_and_path(rev, path)),
            Self::NewFile { repo, rev, folder } => format!("{at}/{repo}/new/{}", rev_and_path(rev, folder)),
            Self::UploadFiles { repo, rev, folder } => format!("{at}/{repo}/upload/{}", rev_and_path(rev, folder)),
            Self::DeleteFile { repo, rev, path } => format!("{at}/{repo}/delete/{}", rev_and_path(rev, path)),
            Self::CommitsBy { repo, author } => format!("{at}/{repo}/commits?author={}", encode(author)),
            Self::Commits { repo, rev, path } => match (rev.is_empty(), path.is_empty()) {
                (true, true) => format!("{at}/{repo}/commits"),
                (_, _) => format!("{at}/{repo}/commits/{}", rev_and_path(rev, path)),
            },
            Self::Commit { repo, sha } => format!("{at}/{repo}/commit/{sha}"),
            Self::MergeQueue { repo, branch } => format!("{at}/{repo}/queue/{}", encode_name(branch)),
            Self::Branches(repo) => format!("{at}/{repo}/branches"),
            Self::Tags(repo) => format!("{at}/{repo}/tags"),
            Self::Releases(repo) => format!("{at}/{repo}/releases"),
            Self::Release { repo, tag } => format!("{at}/{repo}/releases/tag/{}", encode_path(tag)),
            Self::EditRelease { repo, tag: None } => format!("{at}/{repo}/releases/new"),
            Self::EditRelease { repo, tag: Some(tag) } => {
                format!("{at}/{repo}/releases/edit/{}", encode_path(tag))
            }
            Self::Compare { repo, range } => {
                if range.is_empty() {
                    format!("{at}/{repo}/compare")
                } else {
                    format!("{at}/{repo}/compare/{}", encode_path(range))
                }
            }
            Self::CodeSearch { repo: None, query } => format!("{at}/search?type=code&q={}", encode(query)),
            Self::CodeSearch { repo: Some(repo), query } => format!("{at}/{repo}/search?type=code&q={}", encode(query)),
            Self::Search { kind, query } => format!("{at}/search?q={}&type={}", encode(query), kind.slug()),
            Self::Explore => format!("{at}/explore"),
            Self::Topic(name) => format!("{at}/topics/{}", encode_name(name)),
            Self::Trending { language, since } => {
                let lang = if language.is_empty() {
                    String::new()
                } else {
                    format!("/{}", encode_name(&language.to_ascii_lowercase()))
                };
                let qs = match since {
                    Since::Daily => String::new(),
                    other => format!("?since={}", other.slug()),
                };
                format!("{at}/trending{lang}{qs}")
            }
            Self::Actions { repo, workflow, query } => {
                let mut url = format!("{at}/{repo}/actions");
                if !workflow.is_empty() {
                    url.push_str(&format!("/workflows/{}", encode_path(workflow)));
                }
                if !query.is_empty() {
                    url.push_str(&format!("?query={}", encode(query)));
                }
                url
            }
            // The address of a job doesn't name the attempt it belongs to.
            Self::Run { repo, id, job: Some(job), .. } => format!("{at}/{repo}/actions/runs/{id}/job/{job}"),
            Self::Run { repo, id, attempt: Some(n), .. } => format!("{at}/{repo}/actions/runs/{id}/attempts/{n}"),
            Self::Run { repo, id, .. } => format!("{at}/{repo}/actions/runs/{id}"),
            Self::Caches(repo) => format!("{at}/{repo}/actions/caches"),
            Self::NewWorkflow(repo) => format!("{at}/{repo}/actions/new"),
            Self::CompareRuns { repo, before, after } => format!("{at}/{repo}/actions/runs/{after}?compare={before}"),
            Self::Artifact { repo, run, id } => format!("{at}/{repo}/actions/runs/{run}/artifacts/{id}"),
            Self::RepoPackages { repo } => format!("{at}/{repo}/packages"),
            Self::Package { owner, repo, kind, name } => {
                let (kind, name) = (kind.slug(), encode_name(name));
                match repo {
                    Some(repo) => format!("{at}/{owner}/{repo}/pkgs/{kind}/{name}"),
                    None => format!("{at}/users/{owner}/packages/{kind}/package/{name}"),
                }
            }
            Self::Projects { repo, closed, words } => {
                let words = words.trim();
                if !closed && words.is_empty() {
                    format!("{at}/{repo}/projects")
                } else {
                    let state = if *closed { "is:closed" } else { "is:open" };
                    let q = if words.is_empty() { state.to_string() } else { format!("{state} {words}") };
                    format!("{at}/{repo}/projects?query={}", encode(&q))
                }
            }
            Self::Project { owner, org, number, view } => {
                let kind = if *org { "orgs" } else { "users" };
                match view {
                    Some(v) => format!("{at}/{kind}/{owner}/projects/{number}/views/{v}"),
                    None => format!("{at}/{kind}/{owner}/projects/{number}"),
                }
            }
            Self::ProjectFields { owner, org, number } => {
                let kind = if *org { "orgs" } else { "users" };
                format!("{at}/{kind}/{owner}/projects/{number}/settings/fields")
            }
            Self::ProjectSettings { owner, org, number } => {
                let kind = if *org { "orgs" } else { "users" };
                format!("{at}/{kind}/{owner}/projects/{number}/settings")
            }
            Self::ProjectArchive { owner, org, number } => {
                let kind = if *org { "orgs" } else { "users" };
                format!("{at}/{kind}/{owner}/projects/{number}/archive")
            }
            Self::Agents { repo: None } => format!("{at}/copilot/agents"),
            Self::Agents { repo: Some(repo) } => format!("{at}/{repo}/agents"),
            Self::AgentTask { repo, id } if repo.is_empty() => format!("{at}/copilot/tasks/{id}"),
            Self::AgentTask { repo, id } => format!("{at}/{repo}/copilot/tasks/{id}"),
            Self::Automations(repo) => format!("{at}/{repo}/agents/automations"),
            Self::NewAutomation(repo) => format!("{at}/{repo}/agents/automations/new"),
            Self::Automation { repo, id } => format!("{at}/{repo}/agents/automations/{id}"),
            Self::Spaces => format!("{at}/copilot/spaces"),
            Self::NewSpace => format!("{at}/copilot/spaces/new"),
            Self::Space { owner, number } => format!("{at}/copilot/spaces/{owner}/{number}"),
            Self::Gists { tab: GistTab::Starred, .. } => format!("{GIST}/starred"),
            Self::Gists { tab: GistTab::Public, .. } => format!("{GIST}/discover"),
            Self::Gists { login, .. } if login.is_empty() => format!("{GIST}/mine"),
            Self::Gists { login, .. } => format!("{GIST}/{login}"),
            Self::Gist { owner, id, sha } => {
                let parts = [owner, id, sha.as_ref().unwrap_or(owner)];
                let parts = &parts[usize::from(owner.is_empty())..if sha.is_some() { 3 } else { 2 }];
                parts.iter().fold(GIST.to_string(), |url, part| format!("{url}/{part}"))
            }
            Self::NewGist => format!("{GIST}/"),
            Self::EditGist { owner, id } => format!("{GIST}/{owner}/{id}/edit"),
            Self::Drafts | Self::Waiting | Self::Help(_) => at.into(),
            Self::History => at.into(),
            Self::InboxRules | Self::InboxRule { .. } => at.into(),
            Self::Clones | Self::Local { .. } | Self::Publish { .. } => at.into(),
            Self::Settings(_) => format!("{at}/settings"),
        }
    }

    /// The repository this page is in, and where in it.
    pub fn section(&self) -> Option<(String, Section)> {
        let (repo, section) = match self {
            Self::Comment { on, .. } => return on.section(),
            Self::Seek { repo, sought } => return sought.list(repo, None).section(),
            Self::MergeQueue { repo, .. } | Self::Pull { repo, .. } | Self::NewPull { repo, .. } => {
                (repo.clone(), Section::Pulls)
            }
            Self::IssueDocument { repo, .. } => (repo.clone(), Section::Issues),
            Self::Milestones { repo, .. } | Self::Milestone { repo, .. } => (repo.clone(), Section::Issues),
            Self::Labels { repo } => (repo.clone(), Section::Issues),
            Self::Issue { repo, .. } | Self::NewIssue(repo) => (repo.clone(), Section::Issues),
            Self::Pulls(query) => (single_repo(query)?, Section::Pulls),
            Self::Issues(query) => (single_repo(query)?, Section::Issues),
            Self::Actions { repo, .. }
            | Self::Run { repo, .. }
            | Self::Caches(repo)
            | Self::NewWorkflow(repo)
            | Self::CompareRuns { repo, .. }
            | Self::Artifact { repo, .. } => (repo.clone(), Section::Actions),
            Self::Discussions { repo, .. } | Self::Discussion { repo, .. } | Self::NewDiscussion { repo, .. } => {
                (repo.clone(), Section::Discussions)
            }
            Self::Wiki { repo, .. } | Self::WikiHistory { repo, .. } | Self::WikiEdit { repo, .. } => {
                (repo.clone(), Section::Wiki)
            }
            Self::Package { owner, repo, .. } => (format!("{owner}/{}", repo.as_ref()?), Section::Code),
            Self::RepoPackages { repo } => (repo.clone(), Section::Code),
            Self::Projects { repo, .. } => (repo.clone(), Section::Projects),
            Self::Insights { repo, .. } => (repo.clone(), Section::Insights),
            Self::Security { repo, .. }
            | Self::Alert { repo, .. }
            | Self::Advisory { repo, .. }
            | Self::NewAdvisory { repo } => (repo.clone(), Section::Security),
            Self::RepoSettings { repo, .. }
            | Self::Ruleset { repo, .. }
            | Self::Environment { repo, .. }
            | Self::Webhook { repo, .. } => (repo.clone(), Section::Settings),
            Self::Agents { repo } => (repo.clone()?, Section::Agents),
            Self::AgentTask { repo, .. } if !repo.is_empty() => (repo.clone(), Section::Agents),
            Self::Automations(repo) | Self::NewAutomation(repo) | Self::Automation { repo, .. } => {
                (repo.clone(), Section::Agents)
            }
            Self::Repo(repo) | Self::Forks(repo) | Self::Branches(repo) | Self::Tags(repo) | Self::Releases(repo) => {
                (repo.clone(), Section::Code)
            }
            Self::Release { repo, .. } | Self::EditRelease { repo, .. } => (repo.clone(), Section::Code),
            Self::Stargazers(repo) | Self::Watchers(repo) => (repo.clone(), Section::Code),
            Self::Activity { repo, .. } | Self::Deployments { repo, .. } => (repo.clone(), Section::Code),
            Self::Code { repo, .. }
            | Self::Lines { repo, .. }
            | Self::Blame { repo, .. }
            | Self::EditFile { repo, .. }
            | Self::NewFile { repo, .. }
            | Self::UploadFiles { repo, .. }
            | Self::DeleteFile { repo, .. }
            | Self::Commits { repo, .. }
            | Self::CommitsBy { repo, .. }
            | Self::Commit { repo, .. }
            | Self::Compare { repo, .. } => (repo.clone(), Section::Code),
            Self::CodeSearch { repo, .. } => (repo.clone()?, Section::Code),
            _ => return None,
        };
        Some((repo, section))
    }

    pub fn pull(repo: impl Into<String>, number: u64) -> Self {
        Self::Pull { repo: repo.into(), number, tab: PullTab::Conversation }
    }

    /// The list for a search as github.com writes it. `is:pr` and `is:issue` say which one,
    /// else it is the one the text was typed into.
    pub fn list(text: &str, pulls: bool) -> Self {
        let (text, kind) = terms::split_kind(text);
        if kind.unwrap_or(pulls) { Self::Pulls(text) } else { Self::Issues(text) }
    }

    /// What is open in a repository.
    pub fn list_of(repo: &str, pulls: bool) -> Self {
        Self::list(&format!("repo:{repo} {OPEN}"), pulls)
    }

    /// The open discussions of a repository.
    pub fn discussions(repo: impl Into<String>) -> Self {
        Self::Discussions { repo: repo.into(), category: String::new(), query: OPEN_DISCUSSIONS.into() }
    }

    pub fn insights(repo: impl Into<String>, page: InsightsTab) -> Self {
        let period = if page == InsightsTab::Pulse { "weekly" } else { "" };
        Self::Insights { repo: repo.into(), page, period: period.into() }
    }

    pub fn security(repo: impl Into<String>, page: SecurityTab) -> Self {
        let query = if page.alerts().is_some() { OPEN_ALERTS } else { "" };
        Self::Security { repo: repo.into(), page, query: query.into() }
    }

    /// The same page after a repository got another name or owner, if it's about that repository.
    pub fn moved(&self, from: &str, to: &str) -> Option<Self> {
        fn walk(value: &mut serde_json::Value, from: &str, to: &str) -> bool {
            use serde_json::Value;
            match value {
                Value::String(text) if text.eq_ignore_ascii_case(from) => {
                    *text = to.into();
                    true
                }
                Value::String(text) => {
                    let mut found = false;
                    let words = text.split(' ').map(|word| match word.split_once("repo:") {
                        Some((before @ ("" | "-"), name)) if name.eq_ignore_ascii_case(from) => {
                            found = true;
                            format!("{before}repo:{to}")
                        }
                        _ => word.to_string(),
                    });
                    let words = words.collect::<Vec<_>>().join(" ");
                    if found {
                        *text = words;
                    }
                    found
                }
                Value::Array(all) => all.iter_mut().filter_map(|v| walk(v, from, to).then_some(())).count() > 0,
                Value::Object(all) => all.values_mut().filter_map(|v| walk(v, from, to).then_some(())).count() > 0,
                _ => false,
            }
        }
        // A folder on this Mac isn't a repository's name.
        if matches!(self, Self::Local { .. }) {
            return None;
        }
        let mut value = serde_json::to_value(self).ok()?;
        walk(&mut value, from, to).then(|| serde_json::from_value(value).ok()).flatten()
    }

    /// Whether both are the same page, maybe with another tab of it in front.
    pub fn same_page(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Pull { repo, number, .. }, Self::Pull { repo: other, number: n, .. }) => {
                (repo, number) == (other, n)
            }
            (
                Self::Project { owner, org, number, .. },
                Self::Project { owner: other_owner, org: other_org, number: other_number, .. },
            ) => (owner, org, number) == (other_owner, other_org, other_number),
            (Self::Settings(_), Self::Settings(_)) => true,
            (Self::Search { .. }, Self::Search { .. }) => true,
            (Self::Trending { .. }, Self::Trending { .. }) => true,
            _ => self == other,
        }
    }

    pub fn profile(login: impl Into<String>) -> Self {
        Self::Profile { login: login.into(), tab: ProfileTab::Overview }
    }

    /// The page for what comes after `gist.github.com`.
    fn from_gist_path(path: &str) -> Option<Self> {
        // Another host, such as `gist.github.com.example.org`.
        if !path.is_empty() && !path.starts_with(['/', '?', '#']) {
            return None;
        }
        let path = path.split(['?', '#']).next().unwrap_or_default();
        let parts: Vec<_> = path.split('/').filter(|p| !p.is_empty()).collect();
        let is_hash = |text: &str| text.len() >= 20 && text.bytes().all(|b| b.is_ascii_hexdigit());
        // Old gists have a number.
        let is_id = |text: &str| is_hash(text) || (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()));
        let gist = |owner: &str, id: &str, sha: Option<&str>| {
            Some(Self::Gist { owner: owner.into(), id: id.into(), sha: sha.map(Into::into) })
        };
        match parts[..] {
            [] => Some(Self::NewGist),
            ["mine"] => Some(Self::Gists { login: String::new(), tab: GistTab::All }),
            ["starred"] => Some(Self::Gists { login: String::new(), tab: GistTab::Starred }),
            ["discover"] => Some(Self::Gists { login: String::new(), tab: GistTab::Public }),
            ["forked" | "search" | "login" | "join" | "auth" | "stars"] => None,
            [id] if is_id(id) => gist("", id, None),
            [login] if !login.contains('.') => Some(Self::Gists { login: login.into(), tab: GistTab::All }),
            [id, sha] if is_id(id) && is_hash(sha) => gist("", id, Some(sha)),
            [owner, id] if is_id(id) => gist(owner, id, None),
            [owner, id, "edit"] if is_id(id) => Some(Self::EditGist { owner: owner.into(), id: id.into() }),
            [owner, id, "revisions" | "forks" | "stargazers"] if is_id(id) => gist(owner, id, None),
            [owner, id, sha] if is_id(id) && is_hash(sha) => gist(owner, id, Some(sha)),
            _ => None,
        }
    }

    /// The page for a github.com address, if Oxel can show it.
    pub fn from_url(url: &str) -> Option<Self> {
        let page = Self::page_from_url(url)?;
        Some(match url.trim().split_once('#').and_then(|(_, fragment)| Mark::from_fragment(fragment)) {
            Some(mark) => page.at(mark),
            None => page,
        })
    }

    fn page_from_url(url: &str) -> Option<Self> {
        let rest = url.trim().strip_prefix("https://").or(url.trim().strip_prefix("http://")).unwrap_or(url.trim());
        if let Some(rest) = rest.strip_prefix("gist.github.com") {
            return Self::from_gist_path(rest);
        }
        let rest = rest.strip_prefix("www.").unwrap_or(rest).strip_prefix("github.com")?;
        // `github.com.example.org` is somewhere else.
        if !rest.is_empty() && !rest.starts_with(['/', '?', '#']) {
            return None;
        }
        let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let param = |name: &str| {
            let prefix = format!("{name}=");
            query.split('&').find_map(|p| p.strip_prefix(&prefix)).map(decode)
        };
        let q = param("q");
        let kind_param = param("type");
        let expand = param("expand").as_deref() == Some("1");
        let compare_run = param("compare").and_then(|v| v.parse::<u64>().ok());
        let parts: Vec<_> = path.split('/').filter(|p| !p.is_empty()).collect();
        match parts[..] {
            ["codespaces"] => Some(Self::Codespaces),
            ["codespaces", ..] => None,
            [] | ["dashboard"] => Some(Self::Home),
            ["notifications"] => Some(Self::Inbox),
            ["watching"] => Some(Self::Watching),
            ["stars", login, "lists", slug] => Some(Self::StarList { login: login.into(), slug: slug.into() }),
            ["orgs", login, "packages"] => Some(Self::Profile { login: login.into(), tab: ProfileTab::Packages }),
            ["users" | "orgs", owner, "packages", kind, "package", name, ref tail @ ..]
                if tail.is_empty() || matches!(tail, [id] if id.parse::<u64>().is_ok()) =>
            {
                Some(Self::Package {
                    owner: owner.into(),
                    repo: None,
                    kind: PackageKind::parse(kind)?,
                    name: decode_name(name),
                })
            }
            [owner, repo, "pkgs", kind, name, ref tail @ ..]
                if tail.is_empty() || matches!(tail, [id] if id.parse::<u64>().is_ok()) =>
            {
                Some(Self::Package {
                    owner: owner.into(),
                    repo: Some(repo.into()),
                    kind: PackageKind::parse(kind)?,
                    name: decode_name(name),
                })
            }
            [owner, repo, "packages"] => Some(Self::RepoPackages { repo: format!("{owner}/{repo}") }),
            ["orgs", login] => Some(Self::profile(login)),
            ["orgs", org, "teams", slug, ref tail @ ..] => {
                let tab = match tail {
                    [] | ["members"] => TeamTab::Members,
                    ["repositories"] => TeamTab::Repositories,
                    ["teams"] => TeamTab::Teams,
                    _ => return None,
                };
                Some(Self::Team { org: org.into(), slug: slug.into(), tab })
            }
            ["orgs", login, tab @ ("repositories" | "people" | "projects" | "teams")] => {
                Some(Self::Profile { login: login.into(), tab: ProfileTab::from_name(tab) })
            }
            [kind @ ("orgs" | "users"), owner, "projects", number, "settings", "fields", ..] => {
                Some(Self::ProjectFields { owner: owner.into(), org: kind == "orgs", number: number.parse().ok()? })
            }
            [kind @ ("orgs" | "users"), owner, "projects", number, "settings"] => {
                Some(Self::ProjectSettings { owner: owner.into(), org: kind == "orgs", number: number.parse().ok()? })
            }
            [kind @ ("orgs" | "users"), owner, "projects", number, "archive"] => {
                Some(Self::ProjectArchive { owner: owner.into(), org: kind == "orgs", number: number.parse().ok()? })
            }
            [kind @ ("orgs" | "users"), owner, "projects", number, ref rest @ ..] => {
                let view = match rest {
                    ["views", v, ..] => v.parse().ok(),
                    _ => None,
                };
                Some(Self::Project { owner: (*owner).into(), org: kind == "orgs", number: number.parse().ok()?, view })
            }
            ["pulls"] => Some(Self::Pulls(q.unwrap_or(MY_PULLS.into()))),
            ["issues"] => Some(Self::Issues(q.unwrap_or(MY_ISSUES.into()))),
            ["search"] => match kind_param.as_deref() {
                Some("code") => Some(Self::CodeSearch { repo: None, query: q.unwrap_or_default() }),
                Some("issues") => Some(Self::Issues(q.unwrap_or_default())),
                Some("pullrequests") => Some(Self::Pulls(q.unwrap_or_default())),
                None | Some("") => Some(Self::Search { kind: SearchKind::Repositories, query: q.unwrap_or_default() }),
                Some(other) => {
                    SearchKind::from_slug(other).map(|kind| Self::Search { kind, query: q.unwrap_or_default() })
                }
            },
            ["copilot", "agents"] => Some(Self::Agents { repo: None }),
            ["copilot", "spaces"] => Some(Self::Spaces),
            ["copilot", "spaces", "new"] => Some(Self::NewSpace),
            ["copilot", "spaces", owner, number] => {
                Some(Self::Space { owner: (*owner).into(), number: number.parse().ok()? })
            }
            ["copilot", "tasks", id] => Some(Self::AgentTask { repo: String::new(), id: decode_name(id) }),
            ["new"] => {
                let template = param("template_owner").zip(param("template_name"));
                Some(Self::NewRepo { template: template.map(|(owner, name)| format!("{owner}/{name}")) })
            }
            ["new", "import"] => Some(Self::Import),
            ["advisories"] => Some(Self::Advisories { query: param("query").unwrap_or_default() }),
            ["advisories", ghsa] => Some(Self::KnownAdvisory { ghsa: decode_name(ghsa) }),
            ["explore"] | ["topics"] => Some(Self::Explore),
            ["topics", name] => {
                let name = decode_name(name).to_ascii_lowercase();
                (!name.is_empty()).then_some(Self::Topic(name))
            }
            ["trending"] => Some(Self::Trending {
                language: String::new(),
                since: param("since").as_deref().and_then(Since::from_slug).unwrap_or_default(),
            }),
            ["trending", lang] => Some(Self::Trending {
                language: decode_name(lang).to_ascii_lowercase(),
                since: param("since").as_deref().and_then(Since::from_slug).unwrap_or_default(),
            }),
            [owner, ..] if is_reserved_owner(owner) => None,
            // Apps have a page of another kind.
            [login] if !login.contains(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_') => {
                let tab = param("tab").map_or(ProfileTab::Overview, |t| ProfileTab::from_name(&t));
                Some(Self::Profile { login: login.into(), tab })
            }
            [owner, repo] => Some(Self::Repo(format!("{owner}/{repo}"))),
            [owner, repo, "pull", number, ref rest @ ..] => Some(Self::Pull {
                repo: format!("{owner}/{repo}"),
                number: number.parse().ok()?,
                tab: rest.first().map_or(PullTab::Conversation, |name| PullTab::from_path(name)),
            }),
            [owner, repo, "issues", number, "artifacts", document] => Some(Self::IssueDocument {
                repo: format!("{owner}/{repo}"),
                number: number.parse().ok()?,
                document: document.parse().ok()?,
            }),
            [owner, repo, "issues", "new"] => Some(Self::NewIssue(format!("{owner}/{repo}"))),
            [owner, repo, "issues", number] => {
                Some(Self::Issue { repo: format!("{owner}/{repo}"), number: number.parse().ok()? })
            }
            [owner, repo, kind @ ("pulls" | "issues")] => {
                let text = terms::without_repo(&q.unwrap_or(OPEN.into()));
                Some(Self::list(format!("repo:{owner}/{repo} {text}").trim(), kind == "pulls"))
            }
            [owner, repo, "pulls", author] => {
                Some(Self::Pulls(format!("repo:{owner}/{repo} {OPEN} {}", terms::term("author", &decode_name(author)))))
            }
            [owner, repo, "milestones"] => Some(Self::Milestones {
                repo: format!("{owner}/{repo}"),
                closed: param("state").as_deref() == Some("closed"),
            }),
            [owner, repo, "milestone", number] => {
                Some(Self::Milestone { repo: format!("{owner}/{repo}"), number: number.parse().ok()? })
            }
            [owner, repo, "labels"] => Some(Self::Labels { repo: format!("{owner}/{repo}") }),
            [owner, repo, "labels", label] => {
                Some(Self::Issues(format!("repo:{owner}/{repo} {OPEN} {}", terms::term("label", &decode_name(label)))))
            }
            [owner, repo, "tree" | "blob", rev, ref rest @ ..] => {
                let (repo, rev, path) = (format!("{owner}/{repo}"), decode_name(rev), decode_path(rest));
                Some(match line_range(fragment).filter(|_| !rest.is_empty()) {
                    Some((from, to)) => Self::Lines { repo, rev, path, from, to },
                    None => Self::Code { repo, rev, path },
                })
            }
            [owner, repo, "blame", rev, ref rest @ ..] if !rest.is_empty() => {
                Some(Self::Blame { repo: format!("{owner}/{repo}"), rev: decode_name(rev), path: decode_path(rest) })
            }
            [owner, repo, kind @ ("edit" | "new" | "upload" | "delete"), rev, ref rest @ ..] => {
                let (repo, rev, path) = (format!("{owner}/{repo}"), decode_name(rev), decode_path(rest));
                match kind {
                    "new" => Some(Self::NewFile { repo, rev, folder: path }),
                    "upload" => Some(Self::UploadFiles { repo, rev, folder: path }),
                    // The repository itself is neither edited nor deleted here.
                    _ if path.is_empty() => None,
                    "edit" => Some(Self::EditFile { repo, rev, path }),
                    _ => Some(Self::DeleteFile { repo, rev, path }),
                }
            }
            [owner, repo, "commits"] if param("author").is_some() => {
                Some(Self::CommitsBy { repo: format!("{owner}/{repo}"), author: param("author")? })
            }
            [owner, repo, "commits"] => {
                Some(Self::Commits { repo: format!("{owner}/{repo}"), rev: String::new(), path: String::new() })
            }
            [owner, repo, "commits", rev, ref rest @ ..] => {
                Some(Self::Commits { repo: format!("{owner}/{repo}"), rev: decode_name(rev), path: decode_path(rest) })
            }
            [owner, repo, "commit", sha] => Some(Self::Commit { repo: format!("{owner}/{repo}"), sha: (*sha).into() }),
            [owner, repo, "actions"] => Some(Self::Actions {
                repo: format!("{owner}/{repo}"),
                workflow: String::new(),
                query: param("query").unwrap_or_default(),
            }),
            [owner, repo, "projects"] => {
                let raw = param("query").unwrap_or_default();
                let closed = terms::state(&raw) == Some("closed");
                let words = terms::replace(
                    &raw,
                    |t| {
                        matches!(
                            t.to_ascii_lowercase().as_str(),
                            "is:open" | "is:closed" | "state:open" | "state:closed"
                        )
                    },
                    &[],
                );
                Some(Self::Projects { repo: format!("{owner}/{repo}"), closed, words })
            }
            [owner, repo, "actions", "workflows", file] => Some(Self::Actions {
                repo: format!("{owner}/{repo}"),
                workflow: decode_name(file),
                query: param("query").unwrap_or_default(),
            }),
            [owner, repo, "actions", "caches"] => Some(Self::Caches(format!("{owner}/{repo}"))),
            [owner, repo, "actions", "new"] => Some(Self::NewWorkflow(format!("{owner}/{repo}"))),
            [owner, repo, "actions", "runs", run, "artifacts", id] => {
                Some(Self::Artifact { repo: format!("{owner}/{repo}"), run: run.parse().ok()?, id: id.parse().ok()? })
            }
            [owner, repo, "actions", "runs", after] if compare_run.is_some() => Some(Self::CompareRuns {
                repo: format!("{owner}/{repo}"),
                before: compare_run?,
                after: after.parse().ok()?,
            }),
            [owner, repo, "actions", "runs", id, ref rest @ ..] => {
                let (attempt, job) = match rest {
                    ["job", job, ..] => (None, Some(job.parse().ok()?)),
                    ["attempts", n, ..] => (Some(n.parse().ok()?), None),
                    _ => (None, None),
                };
                Some(Self::Run { repo: format!("{owner}/{repo}"), id: id.parse().ok()?, attempt, job })
            }
            [owner, repo, "agents"] => Some(Self::Agents { repo: Some(format!("{owner}/{repo}")) }),
            [owner, repo, "agents", "automations"] => Some(Self::Automations(format!("{owner}/{repo}"))),
            [owner, repo, "agents", "automations", "new"] => Some(Self::NewAutomation(format!("{owner}/{repo}"))),
            [owner, repo, "agents", "automations", id] => {
                Some(Self::Automation { repo: format!("{owner}/{repo}"), id: decode_name(id) })
            }
            [owner, repo, "copilot", "tasks", id] => {
                Some(Self::AgentTask { repo: format!("{owner}/{repo}"), id: decode_name(id) })
            }
            [owner, repo, "generate"] => Some(Self::NewRepo { template: Some(format!("{owner}/{repo}")) }),
            [owner, repo, "activity"] => Some(Self::Activity {
                repo: format!("{owner}/{repo}"),
                filter: ActivityFilter {
                    branch: param("ref").map(|r| r.trim_start_matches("refs/heads/").into()).unwrap_or_default(),
                    actor: param("actor").unwrap_or_default(),
                    kind: param("activity_type").unwrap_or_default(),
                    period: param("time_period").unwrap_or_default(),
                },
            }),
            [owner, repo, "pulse", ref rest @ ..] => {
                let period = PERIODS.iter().map(|p| p.0).find(|name| rest.first() == Some(name));
                let (page, period) = (InsightsTab::Pulse, period.unwrap_or("weekly").into());
                Some(Self::Insights { repo: format!("{owner}/{repo}"), page, period })
            }
            [owner, repo, "community" | "graphs" | "network", ..] | [owner, repo, "actions", "metrics", ..]
                if parts.get(2..4) != Some(&["network", "members"]) =>
            {
                let path = parts[2..].join("/");
                let page = InsightsTab::ALL.into_iter().find(|t| t.path() == path)?;
                Some(Self::insights(format!("{owner}/{repo}"), page))
            }
            [owner, repo, "security", "advisories", "new"] => {
                Some(Self::NewAdvisory { repo: format!("{owner}/{repo}") })
            }
            [owner, repo, "security", "advisories", ghsa] if ghsa.to_ascii_uppercase().starts_with("GHSA-") => {
                Some(Self::Advisory { repo: format!("{owner}/{repo}"), ghsa: (*ghsa).into() })
            }
            [owner, repo, "security", kind, number] if AlertKind::from_path(kind).is_some() => {
                let kind = AlertKind::from_path(kind)?;
                Some(Self::Alert { repo: format!("{owner}/{repo}"), kind, number: number.parse().ok()? })
            }
            // Pages that Oxel doesn't have, such as one advisory, stay with the browser.
            [owner, repo, "security", ref rest @ ..] if rest.len() < 2 => {
                let path = rest.first().map(|p| format!("/{p}")).unwrap_or_default();
                let page = SecurityTab::ALL.into_iter().find(|t| t.path() == path)?;
                let usual = if page.alerts().is_some() { OPEN_ALERTS } else { "" };
                let query = param("q").unwrap_or_else(|| usual.into());
                Some(Self::Security { repo: format!("{owner}/{repo}"), page, query })
            }
            [owner, repo, "rules"] => {
                Some(Self::RepoSettings { repo: format!("{owner}/{repo}"), page: SettingsTab::Rules })
            }
            [owner, repo, "settings", "rules", "new"] => {
                Some(Self::Ruleset { repo: format!("{owner}/{repo}"), id: None })
            }
            [owner, repo, "rules", id] | [owner, repo, "settings", "rules", id] => {
                Some(Self::Ruleset { repo: format!("{owner}/{repo}"), id: Some(id.parse().ok()?) })
            }
            [owner, repo, "settings", "secrets" | "variables"]
            | [owner, repo, "settings", "secrets" | "variables", _] => {
                Some(Self::RepoSettings { repo: format!("{owner}/{repo}"), page: SettingsTab::Secrets })
            }
            [owner, repo, "settings", "environments", id] | [owner, repo, "settings", "environments", id, "edit"] => {
                Some(Self::Environment { repo: format!("{owner}/{repo}"), id: id.parse().ok()? })
            }
            [owner, repo, "settings", "actions", "runners"]
            | [owner, repo, "settings", "actions", "runners", "new"] => {
                Some(Self::RepoSettings { repo: format!("{owner}/{repo}"), page: SettingsTab::Runners })
            }
            [owner, repo, "settings", "hooks", "new"] => {
                Some(Self::Webhook { repo: format!("{owner}/{repo}"), id: None })
            }
            [owner, repo, "settings", "hooks", id] => {
                Some(Self::Webhook { repo: format!("{owner}/{repo}"), id: Some(id.parse().ok()?) })
            }
            // Settings that Oxel doesn't have stay with the browser.
            [owner, repo, "settings", ref rest @ ..] if rest.len() < 2 => {
                let path = rest.first().map(|p| format!("/{p}")).unwrap_or_default();
                let page = SettingsTab::ALL.into_iter().find(|t| t.path() == path)?;
                Some(Self::RepoSettings { repo: format!("{owner}/{repo}"), page })
            }
            [owner, repo, "deployments", ref rest @ ..] => Some(Self::Deployments {
                repo: format!("{owner}/{repo}"),
                environment: match rest {
                    [] | ["activity_log"] => param("environments_filter"),
                    _ => Some(decode_name(&rest.join("/"))),
                },
            }),
            [owner, repo, "discussions", "new"] | [owner, repo, "discussions", "new", "choose"] => {
                Some(Self::NewDiscussion {
                    repo: format!("{owner}/{repo}"),
                    category: param("category").unwrap_or_default(),
                })
            }
            [owner, repo, "discussions", number] if number.bytes().all(|b| b.is_ascii_digit()) => {
                Some(Self::Discussion { repo: format!("{owner}/{repo}"), number: number.parse().ok()? })
            }
            [owner, repo, "discussions"] | [owner, repo, "discussions", "categories", _] => Some(Self::Discussions {
                repo: format!("{owner}/{repo}"),
                category: parts.get(4).map(|slug| decode_name(slug)).unwrap_or_default(),
                query: param("discussions_q").unwrap_or(OPEN_DISCUSSIONS.into()),
            }),
            [owner, repo, "wiki"] | [owner, repo, "wiki", "_pages"] => {
                Some(Self::Wiki { repo: format!("{owner}/{repo}"), page: String::new(), rev: None })
            }
            [owner, repo, "wiki", "_history"] => {
                Some(Self::WikiHistory { repo: format!("{owner}/{repo}"), page: String::new(), compare: String::new() })
            }
            [owner, repo, "wiki", "_compare", compare] if is_wiki_compare(compare) => Some(Self::WikiHistory {
                repo: format!("{owner}/{repo}"),
                page: String::new(),
                compare: (*compare).into(),
            }),
            [owner, repo, "wiki", "_new"] => {
                Some(Self::WikiEdit { repo: format!("{owner}/{repo}"), page: String::new() })
            }
            [owner, repo, "wiki", page, "_history"] if is_wiki_page(page) => Some(Self::WikiHistory {
                repo: format!("{owner}/{repo}"),
                page: decode_name(page),
                compare: String::new(),
            }),
            [owner, repo, "wiki", page, "_compare", compare] if is_wiki_page(page) && is_wiki_compare(compare) => {
                Some(Self::WikiHistory {
                    repo: format!("{owner}/{repo}"),
                    page: decode_name(page),
                    compare: (*compare).into(),
                })
            }
            [owner, repo, "wiki", page, "_edit"] if is_wiki_page(page) => {
                Some(Self::WikiEdit { repo: format!("{owner}/{repo}"), page: decode_name(page) })
            }
            [owner, repo, "wiki", page, sha] if is_wiki_page(page) && is_full_sha(sha) => {
                Some(Self::Wiki { repo: format!("{owner}/{repo}"), page: decode_name(page), rev: Some((*sha).into()) })
            }
            [owner, repo, "wiki", page] if is_wiki_page(page) => {
                Some(Self::Wiki { repo: format!("{owner}/{repo}"), page: decode_name(page), rev: None })
            }
            [owner, repo, "stargazers"] => Some(Self::Stargazers(format!("{owner}/{repo}"))),
            [owner, repo, "watchers"] => Some(Self::Watchers(format!("{owner}/{repo}"))),
            [owner, repo, "forks"] | [owner, repo, "network", "members"] => {
                Some(Self::Forks(format!("{owner}/{repo}")))
            }
            [owner, repo, "queue", ref branch @ ..] if !branch.is_empty() => {
                Some(Self::MergeQueue { repo: format!("{owner}/{repo}"), branch: decode_path(branch) })
            }
            [owner, repo, "branches"] => Some(Self::Branches(format!("{owner}/{repo}"))),
            [owner, repo, "tags"] => Some(Self::Tags(format!("{owner}/{repo}"))),
            [owner, repo, "releases", "new"] => Some(Self::EditRelease { repo: format!("{owner}/{repo}"), tag: None }),
            [owner, repo, "releases", "tag", ref rest @ ..] if !rest.is_empty() => {
                Some(Self::Release { repo: format!("{owner}/{repo}"), tag: decode_name(&rest.join("/")) })
            }
            [owner, repo, "releases", "edit", ref rest @ ..] if !rest.is_empty() => {
                Some(Self::EditRelease { repo: format!("{owner}/{repo}"), tag: Some(decode_name(&rest.join("/"))) })
            }
            [owner, repo, "releases", ..] => Some(Self::Releases(format!("{owner}/{repo}"))),
            [owner, repo, "compare"] if expand => {
                Some(Self::NewPull { repo: format!("{owner}/{repo}"), range: String::new() })
            }
            [owner, repo, "compare"] => Some(Self::Compare { repo: format!("{owner}/{repo}"), range: String::new() }),
            [owner, repo, "compare", ref rest @ ..] => {
                let range = decode_path(rest);
                let repo = format!("{owner}/{repo}");
                if expand { Some(Self::NewPull { repo, range }) } else { Some(Self::Compare { repo, range }) }
            }
            [owner, repo, "search"] if kind_param.as_deref() == Some("code") => {
                Some(Self::CodeSearch { repo: Some(format!("{owner}/{repo}")), query: q.unwrap_or_default() })
            }
            _ => None,
        }
    }

    /// The name of the variant, such as "Issue", with nothing of what is in it.
    pub fn kind(&self) -> String {
        struct Name(String);
        impl std::fmt::Write for Name {
            fn write_str(&mut self, text: &str) -> std::fmt::Result {
                for c in text.chars() {
                    if !c.is_ascii_alphanumeric() {
                        // Enough.
                        return Err(std::fmt::Error);
                    }
                    self.0.push(c);
                }
                Ok(())
            }
        }
        let mut name = Name(String::new());
        let _ = std::fmt::Write::write_fmt(&mut name, format_args!("{self:?}"));
        name.0
    }

    pub fn icon(&self) -> Octicon {
        match self {
            Self::Codespaces => Octicon::Codespaces,
            Self::Home => Octicon::Home,
            Self::Profile { .. } => Octicon::Person,
            Self::StarList { .. } => Octicon::Star,
            Self::Team { .. } => Octicon::People,
            Self::Inbox => Octicon::Inbox,
            Self::Comment { on, .. } => on.icon(),
            Self::Seek { repo, sought } => sought.list(repo, None).icon(),
            Self::Pulls(_) | Self::Pull { .. } | Self::NewPull { .. } => Octicon::GitPullRequest,
            Self::IssueDocument { .. } => Octicon::File,
            Self::Issues(_) | Self::Issue { .. } | Self::NewIssue(_) => Octicon::IssueOpened,
            Self::Repo(_) | Self::NewRepo { .. } | Self::Import | Self::Publish { .. } => Octicon::Repo,
            Self::Forks(_) => Octicon::RepoForked,
            Self::Activity { .. } => Octicon::Pulse,
            Self::Insights { .. } => Octicon::Graph,
            Self::Security { .. } | Self::Alert { .. } | Self::MyAlerts => Octicon::Shield,
            Self::Advisory { .. } | Self::NewAdvisory { .. } | Self::Advisories { .. } | Self::KnownAdvisory { .. } => {
                Octicon::Megaphone
            }
            Self::RepoSettings { .. } => Octicon::Gear,
            Self::Ruleset { .. } => Octicon::Law,
            Self::Environment { .. } => Octicon::Server,
            Self::Webhook { .. } => Octicon::Webhook,
            Self::Deployments { .. } => Octicon::Rocket,
            Self::Discussions { .. } | Self::Discussion { .. } | Self::NewDiscussion { .. } => {
                Octicon::CommentDiscussion
            }
            Self::Wiki { .. } | Self::WikiHistory { .. } | Self::WikiEdit { .. } => Octicon::Book,
            Self::Milestones { .. } | Self::Milestone { .. } => Octicon::Milestone,
            Self::Labels { .. } => Octicon::Tag,
            Self::Stargazers(_) => Octicon::Star,
            Self::Watchers(_) => Octicon::Eye,
            Self::Code { .. } | Self::Lines { .. } => Octicon::Code,
            Self::Blame { .. } => Octicon::FileCode,
            Self::EditFile { .. } => Octicon::Pencil,
            Self::NewFile { .. } => Octicon::FileAdded,
            Self::UploadFiles { .. } => Octicon::Upload,
            Self::DeleteFile { .. } => Octicon::Trash,
            Self::Commits { .. } | Self::CommitsBy { .. } | Self::Commit { .. } => Octicon::GitCommit,
            Self::MergeQueue { .. } => Octicon::GitMergeQueue,
            Self::Branches(_) => Octicon::GitBranch,
            Self::Tags(_) | Self::Releases(_) | Self::Release { .. } | Self::EditRelease { .. } => Octicon::Tag,
            Self::Compare { .. } => Octicon::GitCompare,
            Self::CodeSearch { .. } | Self::Search { .. } => Octicon::Search,
            Self::Explore => Octicon::Telescope,
            Self::Topic(_) => Octicon::Tag,
            Self::Trending { .. } => Octicon::Flame,
            Self::Actions { .. } | Self::Run { .. } | Self::NewWorkflow(_) => Octicon::Play,
            Self::Artifact { .. } => Octicon::Package,
            Self::Caches(_) => Octicon::Cache,
            Self::CompareRuns { .. } => Octicon::GitCompare,
            Self::Package { .. } | Self::RepoPackages { .. } => Octicon::Package,
            Self::Projects { .. } => Octicon::Table,
            Self::Project { .. } | Self::ProjectFields { .. } | Self::ProjectSettings { .. } => Octicon::Project,
            Self::ProjectArchive { .. } => Octicon::Archive,
            Self::Agents { .. } | Self::AgentTask { .. } => Octicon::Agent,
            Self::Automations(_) | Self::NewAutomation(_) | Self::Automation { .. } => Octicon::Zap,
            Self::Spaces | Self::NewSpace | Self::Space { .. } => Octicon::Stack,
            Self::Gists { .. } | Self::Gist { .. } | Self::NewGist | Self::EditGist { .. } => Octicon::CodeSquare,
            Self::Drafts => Octicon::Pencil,
            Self::Waiting => Octicon::Clock,
            Self::Help(_) => Octicon::Question,
            Self::History => Octicon::History,
            Self::InboxRules | Self::InboxRule { .. } => Octicon::Filter,
            Self::Watching => Octicon::Eye,
            Self::Clones => Octicon::DeviceDesktop,
            Self::Local { .. } => Octicon::Repo,
            Self::Settings(_) => Octicon::Gear,
        }
    }

    /// Shown on the tab until the page knows better.
    pub fn title(&self) -> String {
        fn short_repo(repo: &str) -> &str {
            repo.split('/').next_back().unwrap_or(repo)
        }
        let list = |what: &str, query: &str| match single_repo(query) {
            Some(repo) => format!("{what} · {}", short_repo(&repo)),
            None => what.into(),
        };
        match self {
            Self::Codespaces => "Codespaces".into(),
            Self::Home => "Home".into(),
            Self::Profile { login, .. } => login.clone(),
            Self::StarList { slug, .. } => slug.clone(),
            Self::Team { org, slug, .. } => format!("{slug} · {org}"),
            Self::Inbox => "Inbox".into(),
            Self::Pulls(query) => list("Pull requests", query),
            Self::Issues(query) => list("Issues", query),
            Self::Settings(_) => "Settings".into(),
            Self::Comment { on, .. } => on.title(),
            Self::Seek { repo, sought } => sought.list(repo, None).title(),
            Self::Pull { repo, number, .. } | Self::Issue { repo, number } => {
                format!("{} #{number}", short_repo(repo))
            }
            Self::IssueDocument { repo, number, document } => {
                format!("Document {document} · {} #{number}", short_repo(repo))
            }
            Self::Milestones { repo, .. } => format!("Milestones · {}", short_repo(repo)),
            Self::Milestone { repo, number } => format!("Milestone #{number} · {}", short_repo(repo)),
            Self::Labels { repo } => format!("Labels · {}", short_repo(repo)),
            Self::NewIssue(repo) => format!("New issue · {}", short_repo(repo)),
            Self::NewPull { repo, .. } => format!("New pull request · {}", short_repo(repo)),
            Self::NewRepo { .. } => "New repository".into(),
            Self::Import => "Import a repository".into(),
            Self::Publish { path, .. } => {
                format!("Publish {}", path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default())
            }
            Self::Forks(repo) => format!("Forks · {}", short_repo(repo)),
            Self::Activity { repo, .. } => format!("Activity · {}", short_repo(repo)),
            Self::Insights { repo, page, .. } => format!("{} · {}", page.name(), short_repo(repo)),
            Self::Security { repo, page: SecurityTab::Overview, .. } => format!("Security · {}", short_repo(repo)),
            Self::Security { repo, page, .. } => format!("{} · {}", page.name(), short_repo(repo)),
            Self::RepoSettings { repo, page: SettingsTab::General } => format!("Settings · {}", short_repo(repo)),
            Self::Ruleset { repo, id: None } => format!("New ruleset · {}", short_repo(repo)),
            Self::Ruleset { repo, .. } => format!("Ruleset · {}", short_repo(repo)),
            Self::Environment { repo, .. } => format!("Environment · {}", short_repo(repo)),
            Self::Webhook { repo, id: None } => format!("New webhook · {}", short_repo(repo)),
            Self::Webhook { repo, .. } => format!("Webhook · {}", short_repo(repo)),
            Self::RepoSettings { repo, page } => format!("{} · {}", page.name(), short_repo(repo)),
            Self::Alert { repo, kind, number } => {
                format!("{} alert {number} · {}", SecurityTab::of(*kind).name(), short_repo(repo))
            }
            Self::Advisory { repo, ghsa } => format!("{ghsa} · {}", short_repo(repo)),
            Self::NewAdvisory { repo } => format!("New advisory · {}", short_repo(repo)),
            Self::Advisories { .. } => "Advisory database".into(),
            Self::KnownAdvisory { ghsa } => ghsa.clone(),
            Self::MyAlerts => "Security alerts".into(),
            Self::Deployments { repo, environment: None } => format!("Deployments · {}", short_repo(repo)),
            Self::Deployments { repo, environment: Some(name) } => format!("{name} · {}", short_repo(repo)),
            Self::Discussions { repo, .. } => format!("Discussions · {}", short_repo(repo)),
            Self::Discussion { repo, number } => format!("{} #{number}", short_repo(repo)),
            Self::NewDiscussion { repo, .. } => format!("New discussion · {}", short_repo(repo)),
            Self::Wiki { repo, page, .. } if page.is_empty() => format!("Wiki · {}", short_repo(repo)),
            Self::Wiki { repo, page, .. } => format!("{} · {}", page.replace('-', " "), short_repo(repo)),
            Self::WikiHistory { repo, page, .. } if page.is_empty() => {
                format!("History of Wiki · {}", short_repo(repo))
            }
            Self::WikiHistory { repo, page, .. } => {
                format!("History of {} · {}", page.replace('-', " "), short_repo(repo))
            }
            Self::WikiEdit { repo, page } if page.is_empty() => format!("New page · {}", short_repo(repo)),
            Self::WikiEdit { repo, page } => format!("Edit {} · {}", page.replace('-', " "), short_repo(repo)),
            Self::Stargazers(repo) => format!("Stargazers · {}", short_repo(repo)),
            Self::Watchers(repo) => format!("Watchers · {}", short_repo(repo)),
            Self::Repo(repo) => repo.clone(),
            Self::Code { repo, path, .. } | Self::Lines { repo, path, .. } => {
                if path.is_empty() {
                    repo.clone()
                } else {
                    format!("{} · {}", path.rsplit('/').next().unwrap_or(path), short_repo(repo))
                }
            }
            Self::Blame { repo, path, .. } => {
                format!("Blame {} · {}", path.rsplit('/').next().unwrap_or(path), short_repo(repo))
            }
            Self::EditFile { repo, path, .. } => {
                format!("Edit {} · {}", path.rsplit('/').next().unwrap_or(path), short_repo(repo))
            }
            Self::NewFile { repo, .. } => format!("New file · {}", short_repo(repo)),
            Self::UploadFiles { repo, .. } => format!("Upload · {}", short_repo(repo)),
            Self::DeleteFile { repo, path, .. } => {
                format!("Delete {} · {}", path.rsplit('/').next().unwrap_or(path), short_repo(repo))
            }
            Self::Commits { repo, .. } => format!("Commits · {}", short_repo(repo)),
            Self::CommitsBy { repo, author } => format!("Commits by {author} · {}", short_repo(repo)),
            Self::Commit { repo, sha } => {
                let s = &sha[..sha.len().min(7)];
                format!("{s} · {}", short_repo(repo))
            }
            Self::MergeQueue { repo, branch } => format!("Merge queue · {} · {branch}", short_repo(repo)),
            Self::Branches(repo) => format!("Branches · {}", short_repo(repo)),
            Self::Tags(repo) => format!("Tags · {}", short_repo(repo)),
            Self::Releases(repo) => format!("Releases · {}", short_repo(repo)),
            Self::Release { repo, tag } => format!("{tag} · {}", short_repo(repo)),
            Self::EditRelease { repo, tag: None } => format!("New release · {}", short_repo(repo)),
            Self::EditRelease { repo, tag: Some(tag) } => format!("Edit {tag} · {}", short_repo(repo)),
            Self::Compare { repo, .. } => format!("Compare · {}", short_repo(repo)),
            Self::CodeSearch { query, .. } => {
                if query.is_empty() {
                    "Code search".into()
                } else {
                    format!("Search: {query}")
                }
            }
            Self::Search { kind, query } => {
                let query = query.trim();
                if query.is_empty() { format!("Search · {}", kind.label()) } else { format!("Search: {query}") }
            }
            Self::Explore => "Explore".into(),
            Self::Topic(name) => format!("Topic · {name}"),
            Self::Trending { language, .. } => {
                if language.is_empty() {
                    "New and popular".into()
                } else {
                    format!("New and popular · {language}")
                }
            }
            Self::Actions { repo, .. } => format!("Actions · {}", short_repo(repo)),
            Self::Caches(repo) => format!("Caches · {}", short_repo(repo)),
            Self::NewWorkflow(repo) => format!("New workflow · {}", short_repo(repo)),
            Self::CompareRuns { repo, .. } => format!("Compare runs · {}", short_repo(repo)),
            Self::Artifact { repo, .. } => format!("Artifact · {}", short_repo(repo)),
            Self::Run { repo, id, .. } => format!("Run {id} · {}", short_repo(repo)),
            Self::Package { name, .. } => name.clone(),
            Self::RepoPackages { repo } => format!("Packages · {}", short_repo(repo)),
            Self::Projects { repo, .. } => format!("Projects · {}", short_repo(repo)),
            Self::Project { owner, number, .. } => format!("{owner}/#{number}"),
            Self::ProjectFields { owner, number, .. } => format!("Fields · {owner}/#{number}"),
            Self::ProjectSettings { owner, number, .. } => format!("Settings · {owner}/#{number}"),
            Self::ProjectArchive { owner, number, .. } => format!("Archive · {owner}/#{number}"),
            Self::Agents { repo: None } => "Agents".into(),
            Self::Agents { repo: Some(repo) } => format!("Agents · {}", short_repo(repo)),
            Self::AgentTask { repo, .. } if repo.is_empty() => "Task".into(),
            Self::AgentTask { repo, .. } => format!("Task · {}", short_repo(repo)),
            Self::Automations(repo) => format!("Automations · {}", short_repo(repo)),
            Self::NewAutomation(repo) => format!("New automation · {}", short_repo(repo)),
            Self::Automation { repo, .. } => format!("Automation · {}", short_repo(repo)),
            Self::Spaces => "Spaces".into(),
            Self::NewSpace => "New space".into(),
            Self::Space { owner, .. } => format!("Space · {owner}"),
            Self::Gists { login, .. } if login.is_empty() => "Gists".into(),
            Self::Gists { login, .. } => format!("Gists · {login}"),
            Self::Gist { owner, .. } if owner.is_empty() => "Gist".into(),
            Self::Gist { owner, .. } => format!("Gist · {owner}"),
            Self::NewGist => "New gist".into(),
            Self::EditGist { .. } => "Edit gist".into(),
            Self::Drafts => "Drafts".into(),
            Self::Waiting => "Waiting to be sent".into(),
            Self::Help(topic) => topic.title().into(),
            Self::History => "History".into(),
            Self::InboxRules => "Inbox rules".into(),
            Self::Watching => "Watched repositories".into(),
            Self::InboxRule { index: None, .. } => "New rule".into(),
            Self::InboxRule { index: Some(_), .. } => "Edit rule".into(),
            Self::Clones => "Local repositories".into(),
            Self::Local { path } => path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| path.display().to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_follow_a_repository_to_its_new_name() {
        let moved = |route: Route| route.moved("acme/rocket", "acme/ship");
        let page = |repo: &str| Route::RepoSettings { repo: repo.into(), page: SettingsTab::General };
        assert_eq!(moved(page("Acme/Rocket")), Some(page("acme/ship")));
        assert_eq!(moved(page("acme/rocket-2")), None);
        let list = |repo: &str| Route::Issues(format!("is:open repo:{repo} label:bug"));
        assert_eq!(moved(list("acme/rocket")), Some(list("acme/ship")));
        assert_eq!(moved(list("acme/rocket-2")), None);
        assert_eq!(moved(Route::Home), None);
    }

    #[test]
    fn settings_that_oxel_lacks_open_in_the_browser() {
        assert_eq!(Route::from_url("https://github.com/acme/rocket/settings/installations"), None);
        assert_eq!(Route::from_url("https://github.com/acme/rocket/settings/installations/3"), None);
    }

    #[test]
    fn package_addresses_ignore_the_version_and_keep_the_slash() {
        for path in ["orgs/o/packages/container/package", "users/o/packages/container/package", "o/r/pkgs/container"] {
            let url = format!("https://github.com/{path}/cli%2Fbase");
            let route = Route::from_url(&format!("{url}/42")).unwrap();
            assert_eq!(route.title(), "cli/base");
            assert_eq!(route.url(), url.replace("/orgs/", "/users/"));
        }
        assert_eq!(
            Route::from_url("https://github.com/orgs/o/packages").unwrap().url(),
            "https://github.com/o?tab=packages"
        );
    }

    #[test]
    fn rule_pages_are_local() {
        for route in [
            Route::InboxRules,
            Route::InboxRule { index: None, from: "reason:mention".into() },
            Route::InboxRule { index: Some(2), from: String::new() },
        ] {
            assert_eq!(route.url(), "https://github.com");
        }
    }

    #[test]
    fn the_kind_of_a_page_has_nothing_of_it() {
        assert_eq!(Route::Issues("acme/rocket".into()).kind(), "Issues");
        assert_eq!(
            Route::pull("acme/rocket", 7).kind(),
            format!("{:?}", Route::pull("acme/rocket", 7)).split(' ').next().unwrap()
        );
        assert_eq!(Route::Settings(AppSettings::General).kind(), "Settings");
        assert_eq!(Route::Home.kind(), "Home");
    }

    #[test]
    fn addresses_round_trip() {
        let repo = || "rust-lang/rust".to_string();
        for route in [
            Route::Codespaces,
            Route::Home,
            Route::profile("mona-dev"),
            Route::Profile { login: "mona-dev".into(), tab: ProfileTab::Repositories },
            Route::Profile { login: "mona-dev".into(), tab: ProfileTab::Packages },
            Route::RepoPackages { repo: repo() },
            Route::Package {
                owner: "moonbase".into(),
                repo: Some("cli".into()),
                kind: PackageKind::Container,
                name: "cli/base".into(),
            },
            Route::Package {
                owner: "moonbase".into(),
                repo: None,
                kind: PackageKind::Container,
                name: "cli/base".into(),
            },
            Route::Profile { login: "mona-dev".into(), tab: ProfileTab::Projects },
            Route::Profile { login: "mona-dev".into(), tab: ProfileTab::Followers },
            Route::StarList { login: "mona-dev".into(), slug: "rust-tools".into() },
            Route::Profile { login: "acme".into(), tab: ProfileTab::People },
            Route::Profile { login: "acme".into(), tab: ProfileTab::Teams },
            Route::Team { org: "acme".into(), slug: "core".into(), tab: TeamTab::Members },
            Route::Team { org: "acme".into(), slug: "core".into(), tab: TeamTab::Repositories },
            Route::Team { org: "acme".into(), slug: "core".into(), tab: TeamTab::Teams },
            Route::Inbox,
            Route::Watching,
            Route::NewRepo { template: None },
            Route::NewRepo { template: Some("acme/starter.kit".into()) },
            Route::Import,
            Route::Forks(repo()),
            Route::Activity { repo: repo(), filter: Default::default() },
            Route::security(repo(), SecurityTab::Overview),
            Route::security(repo(), SecurityTab::Dependabot),
            Route::Security { repo: repo(), page: SecurityTab::CodeScanning, query: "is:closed rule:a/b".into() },
            Route::RepoSettings { repo: repo(), page: SettingsTab::General },
            Route::RepoSettings { repo: repo(), page: SettingsTab::Access },
            Route::RepoSettings { repo: repo(), page: SettingsTab::Limits },
            Route::RepoSettings { repo: repo(), page: SettingsTab::Rules },
            Route::RepoSettings { repo: repo(), page: SettingsTab::Branches },
            Route::RepoSettings { repo: repo(), page: SettingsTab::Secrets },
            Route::RepoSettings { repo: repo(), page: SettingsTab::Environments },
            Route::RepoSettings { repo: repo(), page: SettingsTab::Webhooks },
            Route::RepoSettings { repo: repo(), page: SettingsTab::Keys },
            Route::RepoSettings { repo: repo(), page: SettingsTab::Actions },
            Route::RepoSettings { repo: repo(), page: SettingsTab::Runners },
            Route::RepoSettings { repo: repo(), page: SettingsTab::Pages },
            Route::RepoSettings { repo: repo(), page: SettingsTab::Autolinks },
            Route::RepoSettings { repo: repo(), page: SettingsTab::Properties },
            Route::Ruleset { repo: repo(), id: Some(7) },
            Route::Ruleset { repo: repo(), id: None },
            Route::Environment { repo: repo(), id: 42 },
            Route::Webhook { repo: repo(), id: Some(7) },
            Route::Webhook { repo: repo(), id: None },
            Route::Alert { repo: repo(), kind: AlertKind::Secret, number: 3 },
            Route::Advisory { repo: repo(), ghsa: "GHSA-35jh-r3h4-6jhm".into() },
            Route::NewAdvisory { repo: repo() },
            Route::Advisories { query: String::new() },
            Route::Advisories { query: "ecosystem:rust severity:high".into() },
            Route::KnownAdvisory { ghsa: "GHSA-35jh-r3h4-6jhm".into() },
            Route::insights(repo(), InsightsTab::Pulse),
            Route::Insights { repo: repo(), page: InsightsTab::Pulse, period: "monthly".into() },
            Route::insights(repo(), InsightsTab::Traffic),
            Route::insights(repo(), InsightsTab::Dependencies),
            Route::insights(repo(), InsightsTab::ActionsPerformance),
            Route::Activity {
                repo: repo(),
                filter: ActivityFilter {
                    branch: "feat/a b".into(),
                    actor: "mona-dev".into(),
                    kind: "force_push".into(),
                    period: "week".into(),
                },
            },
            Route::Deployments { repo: repo(), environment: None },
            Route::Deployments { repo: repo(), environment: Some("Preview / web".into()) },
            Route::discussions(repo()),
            Route::Discussions { repo: repo(), category: "q-a".into(), query: "is:answered sort:top a b".into() },
            Route::Discussions { repo: repo(), category: String::new(), query: String::new() },
            Route::Discussion { repo: repo(), number: 86 },
            Route::NewDiscussion { repo: repo(), category: String::new() },
            Route::NewDiscussion { repo: repo(), category: "q-a".into() },
            Route::Wiki { repo: repo(), page: String::new(), rev: None },
            Route::Wiki { repo: repo(), page: "Getting-started".into(), rev: None },
            Route::Wiki { repo: repo(), page: "API: v2 / Übersicht".into(), rev: None },
            Route::Wiki {
                repo: repo(),
                page: "Home".into(),
                rev: Some("57a7f021a713b1c5a6a199b54cc514735d2d462f".into()),
            },
            Route::WikiHistory { repo: repo(), page: String::new(), compare: String::new() },
            Route::WikiHistory { repo: repo(), page: "Getting-started".into(), compare: String::new() },
            Route::WikiHistory {
                repo: repo(),
                page: String::new(),
                compare: "57a7f021a713b1c5a6a199b54cc514735d2d462f".into(),
            },
            Route::WikiHistory {
                repo: repo(),
                page: "API: v2 / Übersicht".into(),
                compare: "57a7f021a713b1c5a6a199b54cc514735d2d462f...aa5a315d61ae9438b18d1234567890abcdef1234".into(),
            },
            Route::WikiEdit { repo: repo(), page: String::new() },
            Route::WikiEdit { repo: repo(), page: "Getting-started".into() },
            Route::Stargazers(repo()),
            Route::Watchers(repo()),
            Route::Pulls("is:open label:\"good first\" ä".into()),
            Route::Issues("a+b 100%".into()),
            Route::pull(repo(), 5),
            Route::Pull { repo: repo(), number: 5, tab: PullTab::Commits },
            Route::Pull { repo: repo(), number: 5, tab: PullTab::Checks },
            Route::Pull { repo: repo(), number: 5, tab: PullTab::Files },
            Route::list_of("rust-lang/rust", true),
            Route::list_of("rust-lang/rust", false),
            Route::Pulls("repo:rust-lang/rust".into()),
            Route::Issues("repo:rust-lang/rust state:closed label:\"good first\" sort:updated-desc".into()),
            Route::Issue { repo: repo(), number: 6 },
            Route::IssueDocument { repo: repo(), number: 38, document: 2 },
            Route::Milestones { repo: repo(), closed: false },
            Route::Milestones { repo: repo(), closed: true },
            Route::Milestone { repo: repo(), number: 5 },
            Route::Labels { repo: repo() },
            Route::NewIssue(repo()),
            Route::NewPull { repo: repo(), range: String::new() },
            Route::NewPull { repo: repo(), range: "main...feat/x".into() },
            Route::Repo(repo()),
            Route::Code { repo: repo(), rev: "main".into(), path: String::new() },
            Route::Code { repo: repo(), rev: "main".into(), path: "src/lib.rs".into() },
            Route::Code { repo: repo(), rev: "a+b".into(), path: "c++/50% off #1?.txt".into() },
            Route::Lines { repo: repo(), rev: "main".into(), path: "src/a b.rs".into(), from: 3, to: 3 },
            Route::Lines { repo: repo(), rev: "main".into(), path: "src/lib.rs".into(), from: 3, to: 9 },
            Route::Blame { repo: repo(), rev: "main".into(), path: "src/lib.rs".into() },
            Route::EditFile { repo: repo(), rev: "main".into(), path: "src/a b.rs".into() },
            Route::NewFile { repo: repo(), rev: "main".into(), folder: String::new() },
            Route::NewFile { repo: repo(), rev: "main".into(), folder: "src/bin".into() },
            Route::UploadFiles { repo: repo(), rev: "main".into(), folder: "docs".into() },
            Route::DeleteFile { repo: repo(), rev: "main".into(), path: "docs/old.md".into() },
            Route::Commits { repo: repo(), rev: String::new(), path: String::new() },
            Route::CommitsBy { repo: repo(), author: "ada".into() },
            Route::Commits { repo: repo(), rev: "main".into(), path: String::new() },
            Route::Commits { repo: repo(), rev: "main".into(), path: "src/lib.rs".into() },
            Route::Commit { repo: repo(), sha: "abc1234def5678".into() },
            Route::Branches(repo()),
            Route::MergeQueue { repo: repo(), branch: "release/a+b".into() },
            Route::Tags(repo()),
            Route::Releases(repo()),
            Route::Release { repo: repo(), tag: "v1.0.0".into() },
            Route::Release { repo: repo(), tag: "cli/v1.0 50%".into() },
            Route::EditRelease { repo: repo(), tag: None },
            Route::EditRelease { repo: repo(), tag: Some("cli/v1".into()) },
            Route::Compare { repo: repo(), range: "main...feat/x".into() },
            Route::Actions { repo: repo(), workflow: String::new(), query: String::new() },
            Route::Actions { repo: repo(), workflow: "ci.yml".into(), query: "branch:feat/x is:failure".into() },
            Route::Run { repo: repo(), id: 7, attempt: None, job: None },
            Route::Run { repo: repo(), id: 7, attempt: Some(2), job: None },
            Route::Run { repo: repo(), id: 7, attempt: None, job: Some(9) },
            Route::Caches(repo()),
            Route::NewWorkflow(repo()),
            Route::CompareRuns { repo: repo(), before: 6, after: 7 },
            Route::Artifact { repo: repo(), run: 7, id: 12 },
            Route::CodeSearch { repo: None, query: "fn main".into() },
            Route::CodeSearch { repo: Some(repo()), query: "Vec<u8>".into() },
            Route::Search { kind: SearchKind::Repositories, query: "rocket language:rust".into() },
            Route::Search { kind: SearchKind::People, query: "mona".into() },
            Route::Search { kind: SearchKind::Commits, query: "fix crash".into() },
            Route::Search { kind: SearchKind::Topics, query: "rust".into() },
            Route::Search { kind: SearchKind::Discussions, query: "roadmap".into() },
            Route::Explore,
            Route::Topic("rust".into()),
            Route::Topic("rocket-science".into()),
            Route::Trending { language: String::new(), since: Since::Daily },
            Route::Trending { language: String::new(), since: Since::Weekly },
            Route::Trending { language: "rust".into(), since: Since::Monthly },
            Route::Trending { language: "c++".into(), since: Since::Weekly },
            Route::Trending { language: "jupyter-notebook".into(), since: Since::Daily },
            Route::Projects { repo: repo(), closed: false, words: String::new() },
            Route::Projects { repo: repo(), closed: true, words: String::new() },
            Route::Projects { repo: repo(), closed: true, words: "launch plan".into() },
            Route::Projects { repo: repo(), closed: false, words: "roadmap".into() },
            Route::Project { owner: "acme".into(), org: true, number: 1, view: None },
            Route::Project { owner: "acme".into(), org: true, number: 1, view: Some(3) },
            Route::ProjectFields { owner: "acme".into(), org: true, number: 1 },
            Route::ProjectFields { owner: "mona-dev".into(), org: false, number: 2 },
            Route::ProjectSettings { owner: "acme".into(), org: true, number: 1 },
            Route::ProjectSettings { owner: "mona-dev".into(), org: false, number: 2 },
            Route::ProjectArchive { owner: "acme".into(), org: true, number: 1 },
            Route::ProjectArchive { owner: "mona-dev".into(), org: false, number: 2 },
            Route::Project { owner: "mona-dev".into(), org: false, number: 2, view: None },
            Route::Project { owner: "mona-dev".into(), org: false, number: 2, view: Some(5) },
            Route::Agents { repo: None },
            Route::Agents { repo: Some(repo()) },
            Route::AgentTask { repo: repo(), id: "5f0c-41d2".into() },
            Route::AgentTask { repo: String::new(), id: "5f0c-41d2".into() },
            Route::Spaces,
            Route::NewSpace,
            Route::Space { owner: "acme".into(), number: 3 },
            Route::Automations(repo()),
            Route::NewAutomation(repo()),
            Route::Automation { repo: repo(), id: "a017e-11aa".into() },
            Route::Gists { login: String::new(), tab: GistTab::All },
            Route::Gists { login: String::new(), tab: GistTab::Starred },
            Route::Gists { login: String::new(), tab: GistTab::Public },
            Route::Gists { login: "mona-dev".into(), tab: GistTab::All },
            Route::Gist { owner: "mona-dev".into(), id: "aa5a315d61ae9438b18d".into(), sha: None },
            Route::Gist { owner: String::new(), id: "aa5a315d61ae9438b18d".into(), sha: None },
            Route::Gist {
                owner: "mona-dev".into(),
                id: "aa5a315d61ae9438b18d".into(),
                sha: Some("57a7f021a713b1c5a6a199b54cc514735d2d462f".into()),
            },
            Route::NewGist,
            Route::EditGist { owner: "mona-dev".into(), id: "aa5a315d61ae9438b18d".into() },
        ] {
            assert_eq!(Route::from_url(&route.url()), Some(route));
        }
    }

    #[test]
    fn codespaces_only_opens_the_list() {
        assert_eq!(Route::from_url("https://github.com/codespaces/"), Some(Route::Codespaces));
        assert_eq!(Route::from_url("https://github.com/codespaces/new"), None);
        assert_eq!(Route::from_url("https://github.com/codespaces/one/settings"), None);
    }

    #[test]
    fn only_gists_live_on_the_gist_host() {
        let id = "aa5a315d61ae9438b18d";
        let gist = |owner: &str| Some(Route::Gist { owner: owner.into(), id: id.into(), sha: None });
        assert_eq!(Route::from_url(&format!("https://gist.github.com/ana/{id}#file-a-rs-L3")), gist("ana"));
        assert_eq!(Route::from_url(&format!("https://gist.github.com/ana/{id}/revisions")), gist("ana"));
        assert_eq!(Route::from_url(&format!("https://gist.github.com/{id}.git")), None);
        assert_eq!(Route::from_url("https://gist.github.com.example.org/ana"), None);
    }

    #[test]
    fn knows_where_in_a_repository_a_page_is() {
        let at = |route: Route| route.section();
        let rocket = || "acme/rocket".to_string();
        assert_eq!(at(Route::Issue { repo: rocket(), number: 3 }), Some((rocket(), Section::Issues)));
        assert_eq!(at(Route::Pulls("repo:acme/rocket is:open".into())), Some((rocket(), Section::Pulls)));
        assert_eq!(at(Route::Tags(rocket())), Some((rocket(), Section::Code)));
        assert_eq!(
            at(Route::Projects { repo: rocket(), closed: false, words: String::new() }),
            Some((rocket(), Section::Projects))
        );
        assert_eq!(at(Route::Wiki { repo: rocket(), page: "Home".into(), rev: None }), Some((rocket(), Section::Wiki)));
        assert_eq!(at(Route::Project { owner: "acme".into(), org: true, number: 1, view: None }), None);
        assert_eq!(at(Route::Issues(MY_ISSUES.into())), None);
        assert_eq!(at(Route::Agents { repo: Some(rocket()) }), Some((rocket(), Section::Agents)));
        assert_eq!(at(Route::Agents { repo: None }), None);
        assert_eq!(at(Route::NewAutomation(rocket())), Some((rocket(), Section::Agents)));
        assert_eq!(at(Route::Issues("repo:a/b repo:c/d".into())), None);
        assert_eq!(at(Route::profile("acme")), None);
    }

    #[test]
    fn extracts_single_repo_from_query() {
        assert_eq!(single_repo("repo:acme/oxel is:open"), Some("acme/oxel".into()));
        assert_eq!(single_repo("is:open author:@me"), None);
        assert_eq!(single_repo("repo:acme/a repo:acme/b"), None);
        assert_eq!(single_repo("repo:acme/a repo:acme/a"), Some("acme/a".into()));
    }

    #[test]
    fn reads_line_ranges() {
        assert_eq!(line_range("L10-L20"), Some((10, 20)));
        assert_eq!(line_range("#L20-10"), Some((10, 20)));
        assert_eq!(line_range("L42"), Some((42, 42)));
        assert_eq!(line_range("L4C2-L6C10"), Some((4, 6)));
        for none in ["", "L", "L0", "readme", "Lists", "L5-x"] {
            assert_eq!(line_range(none), None, "{none}");
        }
    }

    #[test]
    fn understands_what_people_paste() {
        for (url, tab) in [
            ("github.com/o/r/pull/5", PullTab::Conversation),
            ("https://www.github.com/o/r/pull/5/files#diff-1", PullTab::Files),
            ("https://github.com/o/r/pull/5/changes", PullTab::Files),
            ("https://github.com/o/r/pull/5/commits/abc123", PullTab::Commits),
            (" http://github.com/o/r/pull/5?w=1 ", PullTab::Conversation),
        ] {
            assert_eq!(Route::from_url(url), Some(Route::Pull { repo: "o/r".into(), number: 5, tab }), "{url}");
        }
        for (url, text) in [
            ("https://github.com/o/r/issues", "repo:o/r state:open"),
            ("https://github.com/o/r/issues?q=is%3Aissue+is%3Aclosed+crash", "repo:o/r is:closed crash"),
            ("https://github.com/o/r/pulls?q=is%3Aissue", "repo:o/r"),
            ("https://github.com/o/r/labels/good%20first%20issue", "repo:o/r state:open label:\"good first issue\""),
        ] {
            assert_eq!(Route::from_url(url), Some(Route::Issues(text.into())), "{url}");
        }
        let ada = Route::Pulls("repo:o/r state:open author:ada".into());
        assert_eq!(Route::from_url("https://github.com/o/r/pulls/ada"), Some(ada));
        assert_eq!(
            Route::from_url("https://github.com/o/r/blob/main/src/a.rs#L10-L20"),
            Some(Route::Lines { repo: "o/r".into(), rev: "main".into(), path: "src/a.rs".into(), from: 10, to: 20 })
        );
        assert_eq!(
            Route::from_url("https://github.com/o/r/blob/main/c++/my%20file.cc?plain=1#readme"),
            Some(Route::Code { repo: "o/r".into(), rev: "main".into(), path: "c++/my file.cc".into() })
        );
        assert_eq!(
            Route::from_url("https://github.com/o/r/tree/feat/bar/src/a.rs"),
            Some(Route::Code { repo: "o/r".into(), rev: "feat".into(), path: "bar/src/a.rs".into() })
        );
        assert_eq!(
            Route::from_url("https://github.com/o/r/actions/runs/7/job/9?pr=5#step:4:12"),
            Some(Route::Run { repo: "o/r".into(), id: 7, attempt: None, job: Some(9) })
        );
        assert_eq!(Route::from_url("https://github.com/o/r"), Some(Route::Repo("o/r".into())));
        assert_eq!(Route::from_url("https://github.com/orgs/acme"), Some(Route::profile("acme")));
        assert_eq!(Route::from_url("https://github.com/"), Some(Route::Home));
        let stars = Route::Profile { login: "ada".into(), tab: ProfileTab::Stars };
        assert_eq!(Route::from_url("https://github.com/ada?tab=stars&q=x"), Some(stars));
        assert_eq!(
            Route::from_url("https://github.com/orgs/acme/projects"),
            Some(Route::Profile { login: "acme".into(), tab: ProfileTab::Projects })
        );
        assert_eq!(
            Route::from_url("https://github.com/orgs/acme/projects/1/views/2?filterQuery=status%3ADone"),
            Some(Route::Project { owner: "acme".into(), org: true, number: 1, view: Some(2) })
        );
        assert_eq!(
            Route::from_url("https://github.com/users/mona/projects/4/settings"),
            Some(Route::ProjectSettings { owner: "mona".into(), org: false, number: 4 })
        );
        assert_eq!(
            Route::from_url("https://github.com/o/r/projects?query=is%3Aclosed+launch"),
            Some(Route::Projects { repo: "o/r".into(), closed: true, words: "launch".into() })
        );
        assert_eq!(
            Route::from_url("https://github.com/o/r/wiki/_pages"),
            Some(Route::Wiki { repo: "o/r".into(), page: String::new(), rev: None })
        );
        assert_eq!(
            Route::from_url("https://github.com/o/r/wiki/Getting-started#install"),
            Some(Route::Wiki { repo: "o/r".into(), page: "Getting-started".into(), rev: None })
        );
        assert_eq!(
            Route::from_url("https://github.com/o/r/settings/variables/actions"),
            Some(Route::RepoSettings { repo: "o/r".into(), page: SettingsTab::Secrets })
        );
        assert_eq!(
            Route::from_url("https://github.com/o/r/settings/environments/42"),
            Some(Route::Environment { repo: "o/r".into(), id: 42 })
        );
        assert_eq!(
            Route::from_url("https://github.com/o/r/settings/hooks/7?tab=deliveries"),
            Some(Route::Webhook { repo: "o/r".into(), id: Some(7) })
        );
        for url in [
            "https://github.com/o/r/wiki/images/a.png",
            "https://github.com/o/r/wiki/diagram.png",
            "https://github.com/o/r/wiki/nested/page",
            "https://github.com/o/r/wiki/Home/notasha",
            "https://github.com/o/r/wiki/_compare",
            "https://example.com/o/r/pull/5",
            "https://github.com.evil.io/o/r/pull/5",
            "github.com/o/r/pull/x",
            "https://github.com/settings/profile",
            "https://github.com/orgs/acme/teams/core/edit",
            "https://github.com/orgs/acme/discussions",
            "https://github.com/dependabot[bot]",
            "https://github.com/marketplace/actions",
            "https://github.com/explore/email",
            "https://github.com/sponsors/mona",
            "https://github.com/features/actions",
            "https://github.com/login/oauth",
            "https://github.com/about/team",
            "https://github.com/collections/made-in-india",
            "https://github.com/stars/mona",
            "https://github.com/organizations/new",
            "https://github.com/users/mona",
            "https://github.com/codespaces/new",
            "https://github.com/copilot/spaces/acme/launch",
            "https://github.com/apps/dependabot",
            "https://github.com/search/advanced",
            "https://github.com/enterprise/startups",
            "https://github.com/pricing/calculator",
            "https://github.com/customer-stories/acme",
            "https://github.com/security/advisories",
            "https://github.com/site/terms",
            "https://github.com/contact/report",
            "",
            "%",
        ] {
            assert_eq!(Route::from_url(url), None, "{url}");
        }
    }

    #[test]
    fn tabs_saved_before_pull_requests_had_parts_still_open() {
        let saved = r#"{"Pull": {"repo": "o/r", "number": 5}}"#;
        assert_eq!(serde_json::from_str::<Route>(saved).unwrap(), Route::pull("o/r", 5));
        let files = Route::Pull { repo: "o/r".into(), number: 5, tab: PullTab::Files };
        assert!(files.same_page(&Route::pull("o/r", 5)) && !files.same_page(&Route::pull("o/r", 6)));
        let p1 = Route::Project { owner: "acme".into(), org: true, number: 1, view: Some(1) };
        let p2 = Route::Project { owner: "acme".into(), org: true, number: 1, view: Some(2) };
        let p3 = Route::Project { owner: "acme".into(), org: true, number: 2, view: Some(1) };
        assert!(p1.same_page(&p2) && !p1.same_page(&p3));
    }

    #[test]
    fn links_lead_to_one_comment() {
        let (issue, pull) = (Route::Issue { repo: "o/r".into(), number: 5 }, Route::pull("o/r", 5));
        let talk = Route::Discussion { repo: "o/r".into(), number: 5 };
        for (path, page, mark) in [
            ("issues/5#issuecomment-12", &issue, Mark::Comment(12)),
            ("pull/5#issuecomment-12", &pull, Mark::Comment(12)),
            ("pull/5#discussion_r12", &pull, Mark::ReviewComment(12)),
            ("pull/5/files#r12", &pull, Mark::ReviewComment(12)),
            ("pull/5#pullrequestreview-12", &pull, Mark::Review(12)),
            ("discussions/5#discussioncomment-12", &talk, Mark::Discussion(12)),
        ] {
            let route = Route::from_url(&format!("https://github.com/o/r/{path}")).unwrap();
            assert_eq!(route, page.clone().at(mark), "{path}");
            assert_eq!(Route::from_url(&route.url()), Some(route.clone()), "{path}");
            assert_eq!(route.split(), (page.clone(), Some(mark)));
        }
        for other in ["issues/5#", "issues/5#issuecomment-", "issues/5#event-3", "issues/5#issuecomment-new"] {
            assert_eq!(Route::from_url(&format!("https://github.com/o/r/{other}")), Some(issue.clone()), "{other}");
        }
        let api = |path: &str| Mark::from_api(&format!("https://api.github.com/repos/o/r/{path}"));
        assert_eq!(api("issues/comments/7"), Some(Mark::Comment(7)));
        assert_eq!(api("pulls/comments/7"), Some(Mark::ReviewComment(7)));
        assert_eq!(api("issues/7"), None);
    }

    #[test]
    fn search_addresses_pick_the_right_page() {
        assert_eq!(
            Route::from_url("https://github.com/search"),
            Some(Route::Search { kind: SearchKind::Repositories, query: String::new() })
        );
        assert_eq!(
            Route::from_url("https://github.com/search?q=rocket"),
            Some(Route::Search { kind: SearchKind::Repositories, query: "rocket".into() })
        );
        assert_eq!(
            Route::from_url("https://github.com/search?q=mona&type=users"),
            Some(Route::Search { kind: SearchKind::People, query: "mona".into() })
        );
        assert_eq!(
            Route::from_url("https://github.com/search?q=fix&type=commits"),
            Some(Route::Search { kind: SearchKind::Commits, query: "fix".into() })
        );
        assert_eq!(
            Route::from_url("https://github.com/search?q=rust&type=topics"),
            Some(Route::Search { kind: SearchKind::Topics, query: "rust".into() })
        );
        assert_eq!(
            Route::from_url("https://github.com/search?q=rfc&type=discussions"),
            Some(Route::Search { kind: SearchKind::Discussions, query: "rfc".into() })
        );
        assert_eq!(
            Route::from_url("https://github.com/search?q=fn+main&type=code"),
            Some(Route::CodeSearch { repo: None, query: "fn main".into() })
        );
        assert_eq!(
            Route::from_url("https://github.com/search?q=crash&type=issues"),
            Some(Route::Issues("crash".into()))
        );
        assert_eq!(
            Route::from_url("https://github.com/search?q=wip&type=pullrequests"),
            Some(Route::Pulls("wip".into()))
        );
        assert_eq!(Route::from_url("https://github.com/search?q=x&type=marketplace"), None);
        assert!(
            Route::Search { kind: SearchKind::Repositories, query: "a".into() }
                .same_page(&Route::Search { kind: SearchKind::People, query: "b".into() })
        );
    }

    #[test]
    fn a_list_says_whose_it_is() {
        assert_eq!(Route::Issues("repo:acme/rocket is:open".into()).title(), "Issues · rocket");
        assert_eq!(Route::Pulls("is:open author:@me".into()).title(), "Pull requests");
    }

    #[test]
    fn explore_topic_and_trending_addresses_parse() {
        assert_eq!(Route::from_url("https://github.com/explore"), Some(Route::Explore));
        assert_eq!(Route::from_url("https://github.com/topics"), Some(Route::Explore));
        assert_eq!(Route::from_url("https://github.com/topics/Rust"), Some(Route::Topic("rust".into())));
        assert_eq!(
            Route::from_url("https://github.com/trending"),
            Some(Route::Trending { language: String::new(), since: Since::Daily })
        );
        assert_eq!(
            Route::from_url("https://github.com/trending/c%2B%2B?since=monthly"),
            Some(Route::Trending { language: "c++".into(), since: Since::Monthly })
        );
        assert_eq!(
            Route::from_url("https://github.com/trending/jupyter-notebook?since=weekly"),
            Some(Route::Trending { language: "jupyter-notebook".into(), since: Since::Weekly })
        );
        assert_eq!(
            Route::Trending { language: "c++".into(), since: Since::Monthly }.url(),
            "https://github.com/trending/c%2B%2B?since=monthly"
        );
        assert_eq!(
            Route::Trending { language: "jupyter-notebook".into(), since: Since::Daily }.url(),
            "https://github.com/trending/jupyter-notebook"
        );
    }
}
