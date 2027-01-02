//! Changes the user makes. They show at once, are sent one at a time, and are undone if
//! GitHub refuses them.

use std::{
    collections::HashSet,
    sync::{Arc, MutexGuard, PoisonError},
    time::Duration,
};

use base64::prelude::{BASE64_STANDARD, Engine as _};
use github::{
    ApiError, Client, Method,
    editing::OrgIssueType,
    graph::PullExtraAnswer,
    models::{Issue, Label, Milestone, PullRequest, Team, User},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use store::{OutboxEntry, OutboxState, Store};

use crate::{
    Engine, Inner, Want,
    about::AboutChange,
    actions::RunChange,
    advisories::AdvisoryChange,
    agents::{self, AgentChange},
    attachments::{Attachment, SCHEME, attachments},
    branches::{self, BranchChange},
    bulk, cards, comment_tools,
    commit::Commit,
    commit_talk::CommitTalk,
    discussions::DiscussionChange,
    editing,
    gists::GistChange,
    issue_fate::{self, IssueFate},
    labels::{LabelChange, MilestoneChange},
    me::MeChange,
    patch::Pages,
    profile,
    projects::{InTo, ProjectChange},
    releases::ReleaseChange,
    repo_settings::SettingChange,
    repos,
    repos::{NewFork, NewRepo},
    security::{AlertChange, AlertKind},
    spaces::{self, SpaceChange},
    stacks::StackChange,
    task_issue,
    tasks::Tick,
    wants,
    wiki::WikiChange,
};

/// GitHub asks for at least a second between changes.
pub(crate) const PAUSE: Duration = Duration::from_secs(1);

const UNSURE: &str = "The connection broke while sending, so this may already be on GitHub. Check before trying again";

/// Saved under store setting `created:<entry id>` once a new issue or pull request lands. For a new
/// repository or fork, `number` is 0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Created {
    pub number: u64,
    pub repo: String,
    pub is_pr: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Action {
    MarkRead {
        thread: String,
    },
    /// Everything in the inbox, or in one repository, up to a time.
    MarkAllRead {
        repo: Option<String>,
        /// GitHub leaves out what is newer.
        up_to: String,
        /// What was unread here before, so that a refusal brings back exactly that.
        threads: Vec<String>,
    },
    MarkDone {
        thread: String,
    },
    Unsubscribe {
        thread: String,
    },
    /// Something on an issue or pull request.
    Edit {
        repo: String,
        number: u64,
        edit: Edit,
    },
    /// Something in GitHub Actions.
    Run {
        repo: String,
        change: RunChange,
    },
    /// Something for Copilot's agent.
    Agent {
        repo: String,
        change: AgentChange,
    },
    /// Something in Copilot's spaces.
    Space {
        owner: spaces::Owner,
        change: SpaceChange,
    },
    Gist {
        change: GistChange,
    },
    /// Something in a repository's wiki.
    Wiki {
        repo: String,
        change: WikiChange,
    },
    /// Something in GitHub Projects (v2).
    Project {
        owner: String,
        number: u64,
        /// GraphQL node id of the project.
        project: String,
        change: ProjectChange,
    },
    Star {
        repo: String,
        starred: bool,
    },
    Watch {
        repo: String,
        watching: Watching,
    },
    Follow {
        login: String,
        on: bool,
    },
    CreateIssue {
        repo: String,
        title: String,
        body: String,
        labels: Vec<String>,
        assignees: Vec<String>,
        milestone: Option<u64>,
        kind: Option<String>,
        /// Added to these once GitHub made it.
        #[serde(default)]
        projects: Vec<InTo>,
    },
    CreatePull {
        /// Parent pull and its stack, when this was requested in the form.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on_top: Option<(u64, Option<u64>)>,
        repo: String,
        head: String,
        base: String,
        title: String,
        body: String,
        draft: bool,
        reviewers: Vec<String>,
        #[serde(default)]
        projects: Vec<InTo>,
    },
    /// A branch on GitHub. `base` is the default one.
    Branch {
        repo: String,
        base: String,
        change: BranchChange,
    },
    /// The description, link and topics of a repository.
    About {
        repo: String,
        change: AboutChange,
    },
    /// A comment on a commit.
    CommitTalk {
        repo: String,
        sha: String,
        change: CommitTalk,
    },
    /// Something about a security alert.
    Alert {
        repo: String,
        kind: AlertKind,
        number: u64,
        change: AlertChange,
    },
    /// A security advisory of a repository. A new one has no `ghsa` yet.
    Advisory {
        repo: String,
        ghsa: String,
        change: AdvisoryChange,
    },
    /// A repository's settings.
    RepoSetting {
        repo: String,
        change: SettingChange,
    },
    /// Something in a repository's discussions.
    Discussion {
        repo: String,
        number: u64,
        change: DiscussionChange,
    },
    /// Changes files on a branch, without a clone.
    Commit(Box<Commit>),
    CreateRepo(NewRepo),
    CreateProject(crate::projects::NewProject),
    Fork(NewFork),
    /// Brings a branch of a fork up to date with `upstream`.
    SyncFork {
        repo: String,
        upstream: String,
        branch: String,
    },
    Release {
        repo: String,
        change: ReleaseChange,
    },
    /// A label of a repository, not which ones an issue has.
    Label {
        repo: String,
        change: LabelChange,
    },
    /// A milestone of a repository.
    Milestone {
        repo: String,
        change: MilestoneChange,
    },
    /// Something on the signed-in person's own account.
    Me {
        change: MeChange,
    },
    /// Something about a pull request stack.
    Stack {
        repo: String,
        change: StackChange,
    },
}

/// Which news of a repository reach the user's inbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Watching {
    /// Only what they take part in.
    Unsubscribed,
    Subscribed,
    Ignored,
}

impl Watching {
    /// What GraphQL calls it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Unsubscribed => "UNSUBSCRIBED",
            Self::Subscribed => "SUBSCRIBED",
            Self::Ignored => "IGNORED",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Edit {
    Comment {
        body: String,
    },
    ChangeComment {
        on: Remark,
        body: String,
        /// The text the user saw. If GitHub has another one by now, nothing is sent. `None` in changes from
        /// before Oxel compared them, and after the user decided.
        #[serde(default)]
        before: Option<String>,
    },
    /// Hides a comment for one of `comment_tools::REASONS`, or shows it again.
    Hide {
        on: Remark,
        node: String,
        reason: Option<String>,
    },
    /// Blocks someone for the user's own account. Part of the conversation where it was chosen, which shows a refusal.
    Block {
        login: String,
    },
    /// Keeps a comment above the others of an issue, or no longer.
    PinComment {
        comment: u64,
        pinned: bool,
    },
    /// Ticks a box of a task list, or takes the tick back.
    Tick(Tick),
    DeleteComment {
        on: Remark,
    },
    /// Answers the review thread that starts with comment `to`.
    Reply {
        to: u64,
        body: String,
    },
    /// A comment on a file as a whole. GitHub takes none of these in a review.
    FileComment {
        path: String,
        commit: String,
        body: String,
    },
    Review {
        verdict: Verdict,
        body: String,
        commit: String,
        comments: Vec<LineComment>,
    },
    /// Changes the review that github.com also shows as pending.
    Pending(crate::reviews::PendingChange),
    /// Closes or reopens. The reason is `completed` or `not_planned`, for issues.
    State {
        open: bool,
        reason: Option<String>,
    },
    Title {
        title: String,
    },
    /// `sha` is the commit the user saw, so nothing newer gets merged by accident.
    Merge {
        method: String,
        title: String,
        message: String,
        sha: String,
        #[serde(default)]
        bypass: bool,
    },
    /// Asynchronous merge used for stacked pull requests (and as a fallback on uncertain ordinary merges).
    MergeAsync {
        method: String,
        action: String,
        title: String,
        message: String,
        sha: String,
        #[serde(default)]
        below: Vec<u64>,
        #[serde(default)]
        bypass: bool,
    },
    Resolve {
        thread: String,
        resolved: bool,
    },
    Viewed {
        pull: String,
        path: String,
        viewed: bool,
    },
    Draft {
        pull: String,
        draft: bool,
    },
    /// Merge once everything passes. `None` turns it off.
    AutoMerge {
        pull: String,
        method: Option<String>,
    },
    /// Puts it in the merge queue, or takes it out. `sha` is the commit the user saw.
    Queue {
        pull: String,
        queued: bool,
        sha: String,
        #[serde(default)]
        branch: String,
        #[serde(default)]
        jump: bool,
    },
    React {
        on: Remark,
        content: String,
        /// GraphQL's id of what it is on. Only needed to take a reaction back.
        #[serde(default)]
        node: String,
        #[serde(default)]
        remove: bool,
    },
    /// Commits what a review comment suggests to the branch of the pull request.
    Suggest(Box<Suggestion>),
    /// Commits several suggestions in one commit. `head` is the commit the user saw.
    SuggestAll {
        items: Vec<Suggestion>,
        head: String,
    },
    /// Takes the verdict of a review away for good.
    Dismiss {
        review: u64,
        message: String,
    },
    /// Replaces the whole label list.
    Labels {
        names: Vec<String>,
    },
    /// Adds and takes away single labels, whatever else somebody changed meanwhile.
    Relabel {
        add: Vec<String>,
        remove: Vec<String>,
    },
    Assignees {
        add: Vec<String>,
        remove: Vec<String>,
    },
    Milestone {
        number: Option<u64>,
    },
    Reviewers {
        add_users: Vec<String>,
        add_teams: Vec<String>,
        remove_users: Vec<String>,
        remove_teams: Vec<String>,
    },
    /// Asks Copilot for a review. Without an effort GitHub decides.
    AskCopilot {
        effort: Option<String>,
    },
    /// Lets Copilot fix what keeps a pull request from merging. Without anything it may do, this
    /// turns it off.
    AgentMerge {
        actions: Vec<String>,
    },
    Type {
        name: Option<String>,
    },
    Lock {
        locked: bool,
        reason: Option<String>,
    },
    Subscribe {
        subscribed: bool,
    },
    AddSubIssue {
        id: u64,
    },
    RemoveSubIssue {
        id: u64,
    },
    ChangeBase {
        branch: String,
    },
    UpdateBranch {
        expected_head: String,
    },
    /// Updates a pull request branch by rebasing it onto the base branch.
    RebaseBranch {
        pull: String,
        expected_head: String,
    },
    /// Whether repository maintainers may push to a fork's pull request branch.
    MaintainerCanModify {
        allowed: bool,
    },
    /// Archives or unarchives a pull request.
    Archive {
        pull: String,
        archived: bool,
    },
    /// Only deletes the branch if it still points at `sha`.
    DeleteBranch {
        name: String,
        sha: String,
    },
    RestoreBranch {
        name: String,
        sha: String,
    },
    Pin {
        pinned: bool,
    },
    /// Changes what an issue is tied to.
    Link(crate::issue_links::LinkChange),
    /// Deletes an issue or moves it. Goes through [`Engine::decide_issue`], and never out twice.
    Fate(IssueFate),
    /// Makes a sub-issue of a task list item. Goes through [`Engine::convert_task`].
    Task {
        title: String,
    },
    /// Opens a pull request that reverts a merged one.
    Revert {
        pull: String,
        title: String,
        body: String,
        draft: bool,
    },
}

/// Something with text and reactions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Remark {
    /// The issue or pull request itself.
    Description,
    Comment(u64),
    ReviewComment(u64),
    /// The text of a submitted review.
    Review(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Verdict {
    Comment,
    Approve,
    RequestChanges,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    /// The comment that suggests it.
    pub comment: u64,
    /// Its thread, which this resolves.
    pub thread: Option<String>,
    /// Where the branch is, which can be a fork.
    pub repo: String,
    pub branch: String,
    pub path: String,
    /// The commit that the line numbers are about.
    pub commit: String,
    pub from: u32,
    pub to: u32,
    /// `None` if the lines should go.
    pub text: Option<String>,
    pub message: String,
}

impl Suggestion {
    fn send(&self, client: &Client) -> Result<(), ApiError> {
        use crate::suggest::refuse;
        let address = format!("/repos/{}/contents/{}", self.repo, crate::code::encode_path(&self.path));
        let file: Value = client.get(&format!("{address}?ref={}", self.commit))?;
        let text = crate::suggest::text_of(&file).ok_or_else(|| refuse("this file can't be edited here"))?;
        let new = crate::suggest::replace_lines(&text, self.from, self.to, self.text.as_deref())
            .ok_or_else(|| refuse("the lines of this suggestion are gone"))?;
        // GitHub refuses if the file is no longer the one with this `sha`.
        let change = json!({
            "message": self.message,
            "content": BASE64_STANDARD.encode(new),
            "sha": file["sha"],
            "branch": self.branch,
        });
        client.write(Method::PUT, &address, Some(&change)).map(drop)
    }
}

/// A comment on lines of a diff, sent as part of a review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineComment {
    pub path: String,
    pub line: u32,
    /// `RIGHT` for the new version, `LEFT` for the old one.
    pub side: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub start_line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub start_side: Option<String>,
    pub body: String,
}

impl Edit {
    fn apply(&self, pages: &mut Pages, repo: &str, number: u64) -> store::Result<()> {
        let (account, store) = (pages.account, pages.store);
        let issue = wants::issue(repo, number);
        let pull = wants::pull(repo, number);
        let extra = wants::pull_extra(repo, number);
        match self {
            Self::Queue { branch, pull, queued, jump, .. } => pages
                .patch(&crate::merge_queue::queue(repo, branch), |doc| {
                    crate::merge_queue::patch(doc, pull, *queued, *jump)
                })?,
            Self::Labels { names } => {
                let known: Vec<Label> = store.list(account, &editing::labels(repo).key())?.unwrap_or_default();
                let labels: Vec<Label> = names
                    .iter()
                    .map(|name| {
                        known
                            .iter()
                            .find(|l| l.name.eq_ignore_ascii_case(name))
                            .cloned()
                            .unwrap_or_else(|| Label { name: name.clone(), ..Default::default() })
                    })
                    .collect();
                let val = serde_json::to_value(labels)?;
                pages.patch(&issue, |doc| doc["labels"] = val.clone())?;
                pages.patch(&pull, |doc| doc["labels"] = val)?;
            }
            Self::Relabel { add, remove } => {
                let known: Vec<Label> = store.list(account, &editing::labels(repo).key())?.unwrap_or_default();
                let update = |doc: &mut Value| {
                    let mut list: Vec<Label> = serde_json::from_value(doc["labels"].clone()).unwrap_or_default();
                    list.retain(|l| !remove.iter().any(|name| name.eq_ignore_ascii_case(&l.name)));
                    for name in add {
                        if !list.iter().any(|l| l.name.eq_ignore_ascii_case(name)) {
                            let label = known.iter().find(|l| l.name.eq_ignore_ascii_case(name)).cloned();
                            list.push(label.unwrap_or_else(|| Label { name: name.clone(), ..Default::default() }));
                        }
                    }
                    if let Ok(v) = serde_json::to_value(list) {
                        doc["labels"] = v;
                    }
                };
                pages.patch(&issue, update)?;
                pages.patch(&pull, update)?;
            }
            Self::Assignees { add, remove } => {
                let known = known_users(account, store, repo);
                let update = |doc: &mut Value| {
                    let mut list: Vec<User> = serde_json::from_value(doc["assignees"].clone()).unwrap_or_default();
                    list.retain(|u| !remove.iter().any(|r| r.eq_ignore_ascii_case(&u.login)));
                    for login in add {
                        if !list.iter().any(|u| u.login.eq_ignore_ascii_case(login)) {
                            list.push(find_user(&known, login));
                        }
                    }
                    if let Ok(v) = serde_json::to_value(list) {
                        doc["assignees"] = v;
                    }
                };
                pages.patch(&issue, update)?;
                pages.patch(&pull, update)?;
            }
            Self::Milestone { number: ms_num } => {
                let val = match ms_num {
                    None => Value::Null,
                    Some(n) => {
                        let known: Vec<Milestone> =
                            store.list(account, &editing::milestones(repo).key())?.unwrap_or_default();
                        let ms = known.into_iter().find(|m| m.number == *n).unwrap_or_else(|| Milestone {
                            number: *n,
                            state: "open".into(),
                            ..Default::default()
                        });
                        serde_json::to_value(ms)?
                    }
                };
                pages.patch(&issue, |doc| doc["milestone"] = val.clone())?;
                pages.patch(&pull, |doc| doc["milestone"] = val)?;
            }
            Self::Reviewers { add_users, add_teams, remove_users, remove_teams } => {
                let known_u = known_users(account, store, repo);
                let known_t: Vec<Team> = store.list(account, &editing::teams(repo).key())?.unwrap_or_default();
                pages.patch(&pull, |doc| {
                    let mut users: Vec<User> =
                        serde_json::from_value(doc["requested_reviewers"].clone()).unwrap_or_default();
                    users.retain(|u| !remove_users.iter().any(|r| r.eq_ignore_ascii_case(&u.login)));
                    for login in add_users {
                        if !users.iter().any(|u| u.login.eq_ignore_ascii_case(login)) {
                            users.push(find_user(&known_u, login));
                        }
                    }
                    if let Ok(v) = serde_json::to_value(users) {
                        doc["requested_reviewers"] = v;
                    }
                    let mut teams: Vec<Team> =
                        serde_json::from_value(doc["requested_teams"].clone()).unwrap_or_default();
                    teams.retain(|t| !remove_teams.iter().any(|r| r.eq_ignore_ascii_case(&t.slug)));
                    for slug in add_teams {
                        if !teams.iter().any(|t| t.slug.eq_ignore_ascii_case(slug)) {
                            let team =
                                known_t.iter().find(|t| t.slug.eq_ignore_ascii_case(slug)).cloned().unwrap_or_else(
                                    || Team { slug: slug.clone(), name: slug.clone(), ..Default::default() },
                                );
                            teams.push(team);
                        }
                    }
                    if let Ok(v) = serde_json::to_value(teams) {
                        doc["requested_teams"] = v;
                    }
                })?;
            }
            Self::Pending(change) => change.apply(pages, repo, number)?,
            Self::Dismiss { review, .. } => crate::reviews::dismissed(pages, repo, number, *review)?,
            Self::AskCopilot { .. } => pages.patch(&pull, |doc| {
                if let Some(list) = doc["requested_reviewers"].as_array_mut()
                    && let Ok(copilot) = serde_json::to_value(agents::as_user())
                {
                    list.push(copilot);
                }
            })?,
            Self::AgentMerge { actions } => pages.patch(&agents::agent_merge(repo, number), |doc| {
                if actions.is_empty() {
                    *doc = Value::Null;
                } else if doc.is_object() {
                    doc["allowed_actions"] = json!(actions);
                } else {
                    *doc = json!({ "allowed_actions": actions, "user": { "id": account } });
                }
            })?,
            Self::Type { name } => {
                let val = match name {
                    None => Value::Null,
                    Some(name) => {
                        let org = repo.split_once('/').map_or(repo, |(o, _)| o);
                        let known: Vec<OrgIssueType> =
                            store.page_as(account, &editing::issue_types(org).key())?.unwrap_or_default();
                        let color =
                            known.iter().find(|t| t.name.eq_ignore_ascii_case(name)).and_then(|t| t.color.clone());
                        json!({ "name": name, "color": color })
                    }
                };
                pages.patch(&issue, |doc| doc["type"] = val)?;
            }
            Self::Lock { locked, .. } => {
                pages.patch(&issue, |doc| doc["locked"] = json!(locked))?;
                pages.patch(&pull, |doc| doc["locked"] = json!(locked))?;
            }
            Self::Subscribe { subscribed } => {
                let state = if *subscribed { "SUBSCRIBED" } else { "UNSUBSCRIBED" };
                pages.patch(&extra, |doc| {
                    if let Some(pr) = doc.pointer_mut("/repository/pullRequest")
                        && pr.is_object()
                    {
                        pr["viewerSubscription"] = json!(state);
                    }
                })?;
                pages.patch(&wants::issue_extra(repo, number), |doc| {
                    if let Some(issue) = doc.pointer_mut("/repository/issue").filter(|issue| issue.is_object()) {
                        issue["viewerSubscription"] = json!(state);
                    }
                })?;
            }
            Self::AddSubIssue { id } => {
                pages.patch(&editing::sub_issues(repo, number), |doc| {
                    if let Some(arr) = doc.as_array_mut()
                        && !arr.iter().any(|i| i["id"].as_u64() == Some(*id))
                    {
                        arr.push(json!({ "id": id, "state": "open" }));
                    }
                })?;
                pages.patch(&issue, |doc| {
                    let total = doc["sub_issues_summary"]["total"].as_u64().unwrap_or(0) + 1;
                    let completed = doc["sub_issues_summary"]["completed"].as_u64().unwrap_or(0);
                    let pct = (completed * 100).checked_div(total).unwrap_or(0);
                    doc["sub_issues_summary"] =
                        json!({ "total": total, "completed": completed, "percent_completed": pct });
                })?;
            }
            Self::RemoveSubIssue { id } => {
                pages.patch(&editing::sub_issues(repo, number), |doc| {
                    if let Some(arr) = doc.as_array_mut() {
                        arr.retain(|i| i["id"].as_u64() != Some(*id));
                    }
                })?;
                pages.patch(&issue, |doc| {
                    if doc["sub_issues_summary"].is_object() {
                        let total = doc["sub_issues_summary"]["total"].as_u64().unwrap_or(0).saturating_sub(1);
                        let completed = doc["sub_issues_summary"]["completed"].as_u64().unwrap_or(0).min(total);
                        let pct = (completed * 100).checked_div(total).unwrap_or(0);
                        doc["sub_issues_summary"] =
                            json!({ "total": total, "completed": completed, "percent_completed": pct });
                    }
                })?;
            }
            Self::ChangeBase { branch } => {
                pages.patch(&pull, |doc| {
                    if let Some(base) = doc.get_mut("base").and_then(Value::as_object_mut) {
                        base.insert("ref".into(), json!(branch));
                    }
                })?;
            }
            Self::UpdateBranch { .. } | Self::RebaseBranch { .. } => {
                pages.patch(&extra, |doc| {
                    if let Some(pr) = doc.pointer_mut("/repository/pullRequest")
                        && pr.is_object()
                        && pr["mergeStateStatus"] == "BEHIND"
                    {
                        pr["mergeStateStatus"] = json!("UNKNOWN");
                    }
                })?;
            }
            Self::MaintainerCanModify { allowed } => {
                pages.patch(&pull, |doc| doc["maintainer_can_modify"] = json!(allowed))?;
            }
            Self::Archive { archived, .. } => {
                pages.patch(&extra, |doc| {
                    if let Some(pr) = doc.pointer_mut("/repository/pullRequest")
                        && pr.is_object()
                    {
                        pr["isArchived"] = json!(archived);
                    }
                })?;
                if *archived {
                    let close = |doc: &mut Value| {
                        if doc["state"] == "open" {
                            doc["state"] = json!("closed");
                        }
                    };
                    pages.patch(&pull, close)?;
                    pages.patch(&issue, close)?;
                }
            }
            Self::DeleteBranch { name, .. } => {
                pages.patch(&editing::branches(repo), |doc| {
                    if let Some(arr) = doc.as_array_mut() {
                        arr.retain(|b| b["name"].as_str() != Some(name.as_str()));
                    }
                })?;
            }
            Self::RestoreBranch { name, sha } => {
                pages.patch(&editing::branches(repo), |doc| {
                    if let Some(arr) = doc.as_array_mut()
                        && !arr.iter().any(|b| b["name"].as_str() == Some(name.as_str()))
                    {
                        arr.push(json!({ "name": name, "commit": { "sha": sha }, "protected": false }));
                    }
                })?;
            }
            Self::Link(change) => change.apply(pages, repo, number)?,
            // Shows only once GitHub said yes.
            Self::Fate(_) | Self::Task { .. } => {}
            Self::Pin { pinned } => {
                pages.patch(&issue, |doc| doc["pinned"] = json!(pinned))?;
            }
            Self::React { content, node, remove, .. } => {
                let content = wants::reaction_enum(content);
                pages.patch(&wants::my_reactions(repo, number, &[]), |doc| {
                    let lists = doc.as_object_mut().into_iter().flat_map(|doc| doc.values_mut());
                    let posts = lists.filter_map(Value::as_array_mut).flatten();
                    for post in posts.filter(|post| post["id"].as_str() == Some(node)) {
                        let groups = post["reactionGroups"].as_array_mut().into_iter().flatten();
                        for group in groups.filter(|group| group["content"].as_str() == content) {
                            group["viewerHasReacted"] = json!(!remove);
                        }
                    }
                })?;
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn send(
        &self,
        account: u64,
        store: &Store,
        repo: &str,
        number: u64,
        client: &Client,
    ) -> Result<(), ApiError> {
        let issue = format!("/repos/{repo}/issues/{number}");
        let pull = format!("/repos/{repo}/pulls/{number}");
        let at = |on: &Remark| match on {
            Remark::Description => issue.clone(),
            Remark::Comment(id) => format!("/repos/{repo}/issues/comments/{id}"),
            Remark::ReviewComment(id) => format!("/repos/{repo}/pulls/comments/{id}"),
            Remark::Review(id) => format!("{pull}/reviews/{id}"),
        };
        let rest = |method, path: &str, body: Value| client.write(method, path, Some(&body)).map(drop);
        let graph = |mutation: &str, input: &str, variables: Value| {
            let query = format!("mutation($input: {input}!) {{ {mutation}(input: $input) {{ clientMutationId }} }}");
            client.graphql::<Value>(&query, json!({ "input": variables })).map(drop)
        };
        match self {
            Self::Comment { body } => rest(Method::POST, &format!("{issue}/comments"), json!({ "body": body })),
            Self::ChangeComment { on, body, before: Some(before) }
                if !comment_tools::may_replace(client, &at(on), before, body)? =>
            {
                Ok(())
            }
            Self::Hide { node, reason, .. } => comment_tools::send_hide(client, node, reason.as_deref()),
            Self::Block { login } => client.write(Method::PUT, &format!("/user/blocks/{login}"), None).map(drop),
            Self::PinComment { comment, pinned } => {
                let method = if *pinned { Method::PUT } else { Method::DELETE };
                client.write(method, &format!("/repos/{repo}/issues/comments/{comment}/pin"), None).map(drop)
            }
            Self::ChangeComment { on: on @ Remark::Review(_), body, .. } => {
                rest(Method::PUT, &at(on), json!({ "body": body }))
            }
            Self::ChangeComment { on, body, .. } => rest(Method::PATCH, &at(on), json!({ "body": body })),
            Self::Tick(tick) => tick.send(client, &at(&tick.on)),
            Self::DeleteComment { on } => client.write(Method::DELETE, &at(on), None).map(drop),
            Self::Reply { to, body } => {
                rest(Method::POST, &format!("{pull}/comments/{to}/replies"), json!({ "body": body }))
            }
            Self::FileComment { path, commit, body } => rest(
                Method::POST,
                &format!("{pull}/comments"),
                json!({ "body": body, "commit_id": commit, "path": path, "subject_type": "file" }),
            ),
            Self::Review { verdict, body, commit, comments } => rest(
                Method::POST,
                &format!("{pull}/reviews"),
                json!({ "event": verdict, "body": body, "commit_id": commit, "comments": comments }),
            ),
            Self::State { open, reason } => {
                let mut change = json!({ "state": if *open { "open" } else { "closed" } });
                if let Some(reason) = reason {
                    change["state_reason"] = json!(reason);
                }
                rest(Method::PATCH, &issue, change)
            }
            Self::Title { title } => rest(Method::PATCH, &issue, json!({ "title": title })),
            Self::Merge { method, title, message, sha, .. } => {
                let mut merge = json!({ "merge_method": method, "sha": sha });
                // A rebase has no commit of its own.
                if method != "rebase" {
                    merge["commit_title"] = json!(title);
                    merge["commit_message"] = json!(message);
                }
                rest(Method::PUT, &format!("{pull}/merge"), merge)
            }
            Self::Resolve { thread, resolved: true } => {
                graph("resolveReviewThread", "ResolveReviewThreadInput", json!({ "threadId": thread }))
            }
            Self::Resolve { thread, resolved: false } => {
                graph("unresolveReviewThread", "UnresolveReviewThreadInput", json!({ "threadId": thread }))
            }
            Self::Viewed { pull, path, viewed } => {
                let input = json!({ "pullRequestId": pull, "path": path });
                match viewed {
                    true => graph("markFileAsViewed", "MarkFileAsViewedInput", input),
                    false => graph("unmarkFileAsViewed", "UnmarkFileAsViewedInput", input),
                }
            }
            Self::Draft { pull, draft } => {
                let input = json!({ "pullRequestId": pull });
                match draft {
                    true => graph("convertPullRequestToDraft", "ConvertPullRequestToDraftInput", input),
                    false => graph("markPullRequestReadyForReview", "MarkPullRequestReadyForReviewInput", input),
                }
            }
            Self::AutoMerge { pull, method: Some(method) } => graph(
                "enablePullRequestAutoMerge",
                "EnablePullRequestAutoMergeInput",
                json!({ "pullRequestId": pull, "mergeMethod": method }),
            ),
            Self::AutoMerge { pull, method: None } => graph(
                "disablePullRequestAutoMerge",
                "DisablePullRequestAutoMergeInput",
                json!({ "pullRequestId": pull }),
            ),
            Self::Queue { pull, queued: true, sha, jump: true, .. } => graph(
                "enqueuePullRequest",
                "EnqueuePullRequestInput",
                json!({"pullRequestId":pull,"expectedHeadOid":sha,"jump":true}),
            ),
            Self::Queue { pull, queued: true, sha, .. } => graph(
                "enqueuePullRequest",
                "EnqueuePullRequestInput",
                json!({ "pullRequestId": pull, "expectedHeadOid": sha }),
            ),
            Self::Queue { pull, queued: false, .. } => {
                graph("dequeuePullRequest", "DequeuePullRequestInput", json!({ "id": pull }))
            }
            Self::React { on, content, remove: false, .. } => {
                rest(Method::POST, &format!("{}/reactions", at(on)), json!({ "content": content }))
            }
            Self::React { content, node, remove: true, .. } => {
                let content = wants::reaction_enum(content);
                graph("removeReaction", "RemoveReactionInput", json!({ "subjectId": node, "content": content }))
            }
            Self::Suggest(suggestion) => {
                suggestion.send(client)?;
                // The commit is there, whatever happens to the thread.
                if let Some(thread) = &suggestion.thread {
                    let _ = graph("resolveReviewThread", "ResolveReviewThreadInput", json!({ "threadId": thread }));
                }
                Ok(())
            }
            Self::SuggestAll { items, head } => {
                let input = crate::suggest::commit_input(client, items, head)?;
                graph("createCommitOnBranch", "CreateCommitOnBranchInput", input)?;
                for thread in items.iter().filter_map(|item| item.thread.as_ref()) {
                    let _ = graph("resolveReviewThread", "ResolveReviewThreadInput", json!({ "threadId": thread }));
                }
                Ok(())
            }
            Self::Dismiss { review, message } => {
                crate::reviews::dismiss(client, &format!("{pull}/reviews/{review}"), message)
            }
            Self::Labels { names } => rest(Method::PUT, &format!("{issue}/labels"), json!({ "labels": names })),
            Self::Relabel { add, remove } => {
                if !add.is_empty() {
                    rest(Method::POST, &format!("{issue}/labels"), json!({ "labels": add }))?;
                }
                for name in remove {
                    match client.write(Method::DELETE, &format!("{issue}/labels/{}", wants::encode_name(name)), None) {
                        // It doesn't have the label any more.
                        Ok(_) | Err(ApiError::NotFound) => {}
                        Err(e) => return Err(e),
                    }
                }
                Ok(())
            }
            Self::Assignees { add, remove } => {
                if !add.is_empty() {
                    rest(Method::POST, &format!("{issue}/assignees"), json!({ "assignees": agents::assignees(add) }))?;
                }
                if !remove.is_empty() {
                    let names = agents::assignees(remove);
                    rest(Method::DELETE, &format!("{issue}/assignees"), json!({ "assignees": names }))?;
                }
                Ok(())
            }
            Self::Milestone { number } => rest(Method::PATCH, &issue, json!({ "milestone": number })),
            Self::Reviewers { add_users, add_teams, remove_users, remove_teams } => {
                let path = format!("{pull}/requested_reviewers");
                if !add_users.is_empty() || !add_teams.is_empty() {
                    rest(
                        Method::POST,
                        &path,
                        json!({ "reviewers": agents::reviewers(add_users), "team_reviewers": add_teams }),
                    )?;
                }
                if !remove_users.is_empty() || !remove_teams.is_empty() {
                    rest(
                        Method::DELETE,
                        &path,
                        json!({ "reviewers": agents::reviewers(remove_users), "team_reviewers": remove_teams }),
                    )?;
                }
                Ok(())
            }
            // `send_to_copilot` does this.
            Self::Pending(change) => change.send(account, store, repo, number, client),
            Self::AskCopilot { .. } => Ok(()),
            Self::AgentMerge { actions } => {
                let at = format!("/agents{pull}/agent-merge");
                match actions.is_empty() {
                    true => client.write(Method::DELETE, &at, None).map(drop),
                    false => rest(Method::PUT, &at, json!({ "allowed_actions": actions })),
                }
            }
            Self::Type { name } => rest(Method::PATCH, &issue, json!({ "type": name })),
            Self::Lock { locked: true, reason } => {
                let body = reason.as_ref().map(|r| json!({ "lock_reason": r }));
                client.write(Method::PUT, &format!("{issue}/lock"), body.as_ref()).map(drop)
            }
            Self::Lock { locked: false, .. } => client.write(Method::DELETE, &format!("{issue}/lock"), None).map(drop),
            Self::Subscribe { subscribed } => {
                let id = resolve_node_id(account, store, repo, number, client)?;
                let state = if *subscribed { "SUBSCRIBED" } else { "UNSUBSCRIBED" };
                graph("updateSubscription", "UpdateSubscriptionInput", json!({ "subscribableId": id, "state": state }))
            }
            Self::AddSubIssue { id } => {
                rest(Method::POST, &format!("{issue}/sub_issues"), json!({ "sub_issue_id": id }))
            }
            Self::RemoveSubIssue { id } => {
                rest(Method::DELETE, &format!("{issue}/sub_issue"), json!({ "sub_issue_id": id }))
            }
            Self::ChangeBase { branch } => rest(Method::PATCH, &pull, json!({ "base": branch })),
            Self::UpdateBranch { expected_head } => {
                rest(Method::PUT, &format!("{pull}/update-branch"), json!({ "expected_head_sha": expected_head }))
            }
            Self::RebaseBranch { pull, expected_head } => graph(
                "updatePullRequestBranch",
                "UpdatePullRequestBranchInput",
                json!({ "pullRequestId": pull, "expectedHeadOid": expected_head, "updateMethod": "REBASE" }),
            ),
            Self::MaintainerCanModify { allowed } => {
                rest(Method::PATCH, &pull, json!({ "maintainer_can_modify": allowed }))
            }
            Self::Archive { pull, archived: true } => {
                graph("archivePullRequest", "ArchivePullRequestInput", json!({ "pullRequestId": pull }))
            }
            Self::Archive { pull, archived: false } => {
                graph("unarchivePullRequest", "UnarchivePullRequestInput", json!({ "pullRequestId": pull }))
            }
            Self::DeleteBranch { name, sha } => branches::delete(client, repo, name, sha),
            Self::RestoreBranch { name, sha } => rest(
                Method::POST,
                &format!("/repos/{repo}/git/refs"),
                json!({ "ref": format!("refs/heads/{name}"), "sha": sha }),
            ),
            Self::Link(change) => change.send(account, store, repo, number, client),
            // `send_fate`, `send_task`, `send_merge` and `Action::send` do these.
            Self::Fate(_) | Self::Task { .. } | Self::Revert { .. } | Self::MergeAsync { .. } => {
                Err(ApiError::NotFound)
            }
            Self::Pin { pinned } => {
                let id = resolve_node_id(account, store, repo, number, client)?;
                let input = json!({ "issueId": id });
                match pinned {
                    true => graph("pinIssue", "PinIssueInput", input),
                    false => graph("unpinIssue", "UnpinIssueInput", input),
                }
            }
        }
    }

    /// Saved answers that are out of date once this is done.
    fn touches(&self, repo: &str, number: u64) -> Vec<Want> {
        let (pull, issue) = (wants::pull(repo, number), wants::issue(repo, number));
        let (timeline, extra) = (wants::timeline(repo, number), wants::pull_extra(repo, number));
        let lines = wants::review_comments(repo, number);
        match self {
            Self::Comment { .. } => vec![timeline],
            Self::ChangeComment { on, .. }
            | Self::Tick(Tick { on, .. })
            | Self::DeleteComment { on }
            | Self::Hide { on, .. }
            | Self::React { on, .. } => match on {
                Remark::Description => vec![pull, issue],
                Remark::Comment(_) => vec![timeline],
                Remark::ReviewComment(_) => vec![lines],
                Remark::Review(_) => vec![timeline],
            },
            Self::PinComment { .. } => vec![timeline],
            Self::Block { .. } => vec![],
            Self::Reply { .. } => vec![lines, timeline],
            Self::Suggest(_) | Self::SuggestAll { .. } => {
                vec![extra, pull, lines, timeline, wants::commits(repo, number), wants::files(repo, number)]
            }
            Self::Pending(change) if change.repeatable() => vec![extra],
            Self::Pending(crate::reviews::PendingChange::Add { .. }) => vec![extra],
            Self::Review { .. } | Self::FileComment { .. } | Self::Pending(_) => vec![lines, extra, pull, timeline],
            Self::Resolve { .. } | Self::Viewed { .. } => vec![extra],
            Self::Link(change) => change.touches(repo, number),
            Self::Queue { branch, .. } => vec![
                extra,
                pull,
                issue,
                wants::issue_extra(repo, number),
                timeline,
                crate::merge_queue::queue(repo, branch),
            ],
            Self::Fate(_) => vec![issue, wants::issue_extra(repo, number)],
            Self::State { .. }
            | Self::Title { .. }
            | Self::Merge { .. }
            | Self::MergeAsync { .. }
            | Self::Draft { .. }
            | Self::AutoMerge { .. }
            | Self::Archive { .. } => vec![extra, pull, issue, wants::issue_extra(repo, number), timeline],
            Self::Labels { .. }
            | Self::Relabel { .. }
            | Self::Assignees { .. }
            | Self::Milestone { .. }
            | Self::Lock { .. } => {
                vec![issue, pull, timeline]
            }
            Self::Reviewers { .. } | Self::Dismiss { .. } | Self::AskCopilot { .. } | Self::ChangeBase { .. } => {
                vec![pull, extra, timeline]
            }
            Self::AgentMerge { .. } => vec![agents::agent_merge(repo, number)],
            Self::Type { .. } | Self::Pin { .. } => vec![issue, timeline],
            Self::Subscribe { .. } => vec![extra, issue, pull, wants::issue_extra(repo, number)],
            Self::AddSubIssue { .. } | Self::RemoveSubIssue { .. } | Self::Task { .. } => {
                vec![issue, editing::sub_issues(repo, number), timeline]
            }
            Self::UpdateBranch { .. } | Self::RebaseBranch { .. } => {
                vec![pull, extra, wants::commits(repo, number), timeline]
            }
            Self::MaintainerCanModify { .. } => vec![pull],
            Self::DeleteBranch { .. } | Self::RestoreBranch { .. } => vec![pull, extra, editing::branches(repo)],
            Self::Revert { .. } => vec![timeline, editing::branches(repo)],
        }
    }
}

impl Action {
    pub fn edit(repo: impl Into<String>, number: u64, edit: Edit) -> Self {
        Self::Edit { repo: repo.into(), number, edit }
    }

    /// Shows the change before GitHub has heard of it.
    pub(crate) fn apply(&self, account: u64, store: &Store) -> store::Result<()> {
        match self {
            Self::MarkRead { thread } => store.set_unread(account, thread, false),
            Self::MarkAllRead { threads, up_to, .. } => store.set_read_up_to(account, threads, up_to),
            Self::MarkDone { thread } => store.set_archived(account, thread, true),
            _ => self.patch(&mut Pages::saved(account, store)),
        }
    }

    /// Shows the change in GitHub's answers. The inbox isn't one of them.
    fn patch(&self, pages: &mut Pages) -> store::Result<()> {
        match self {
            Self::Edit { repo, number, edit } => edit.apply(pages, repo, *number),
            Self::Run { repo, change } => change.apply(pages, repo),
            Self::Agent { repo, change: AgentChange::Automation(change) } => change.apply(pages, repo),
            Self::Space { owner, change } => change.apply(pages, owner),
            Self::Gist { change } => change.apply(pages),
            Self::Branch { repo, base, change } => change.apply(pages, repo, base),
            Self::About { repo, change } => change.apply(pages, repo),
            Self::CommitTalk { repo, sha, change } => change.apply(pages, repo, sha),
            Self::Alert { repo, kind, number, change } => change.apply(pages, repo, *kind, *number),
            Self::Advisory { repo, ghsa, change } => change.apply(pages, repo, ghsa),
            Self::RepoSetting { repo, change } => change.apply(pages, repo),
            Self::Discussion { repo, number, change } => change.apply(pages, repo, *number),
            Self::Project { owner, number, change, project } => change.apply(pages, owner, *number, project),
            Self::Star { repo, starred } => {
                let show = |doc: &mut Value| {
                    let head = &mut doc["repository"];
                    if head.is_object() && head["viewerHasStarred"].as_bool() != Some(*starred) {
                        let stars = head["stargazerCount"].as_u64().unwrap_or(0);
                        head["stargazerCount"] = json!(if *starred { stars + 1 } else { stars.saturating_sub(1) });
                        head["viewerHasStarred"] = json!(starred);
                    }
                };
                pages.patch(&profile::repo_head(repo), show)?;
                pages.patch(&cards::card(&cards::Subject::Repo { repo: repo.clone() }), show)
            }
            Self::Watch { repo, watching } => pages.patch(&profile::repo_head(repo), |doc| {
                if doc["repository"].is_object() {
                    doc["repository"]["viewerSubscription"] = json!(watching.name());
                }
            }),
            Self::Follow { login, on } => {
                let show = |doc: &mut Value| {
                    let owner = &mut doc["repositoryOwner"];
                    if owner.is_object() && owner["viewerIsFollowing"].as_bool() != Some(*on) {
                        owner["viewerIsFollowing"] = json!(on);
                        if owner["followers"].is_object() {
                            let count = owner["followers"]["totalCount"].as_u64().unwrap_or(0);
                            owner["followers"]["totalCount"] =
                                json!(if *on { count + 1 } else { count.saturating_sub(1) });
                        }
                    }
                };
                pages.patch(&profile::profile(login), show)?;
                pages.patch(&cards::card(&cards::Subject::Person { login: login.clone() }), show)
            }
            // What it changes is fetched again: only GitHub knows the new names of things.
            Self::Commit(_) | Self::CreateProject(_) => Ok(()),
            Self::CreateRepo(new) => new.apply(pages),
            Self::Fork(new) => new.apply(pages),
            Self::SyncFork { repo, upstream, branch } => repos::show_synced(pages, repo, upstream, branch),
            Self::Release { repo, change } => change.apply(pages, repo),
            Self::Label { repo, change } => change.apply(pages, repo),
            Self::Milestone { repo, change } => change.apply(pages, repo),
            Self::Me { change } => change.apply(pages),
            Self::MarkRead { .. }
            | Self::MarkAllRead { .. }
            | Self::MarkDone { .. }
            | Self::Unsubscribe { .. }
            | Self::Agent { .. }
            | Self::Wiki { .. }
            | Self::CreateIssue { .. }
            | Self::CreatePull { .. }
            | Self::Stack { .. } => Ok(()),
        }
    }

    pub(crate) fn undo(&self, account: u64, store: &Store) -> store::Result<()> {
        match self {
            Self::MarkRead { thread } => store.set_unread(account, thread, true),
            Self::MarkAllRead { threads, .. } => store.set_all_unread(account, threads),
            Self::MarkDone { thread } => store.set_archived(account, thread, false),
            Self::Unsubscribe { .. }
            | Self::Edit { .. }
            | Self::Run { .. }
            | Self::Agent { .. }
            | Self::Space { .. }
            | Self::Gist { .. }
            | Self::Wiki { .. }
            | Self::Branch { .. }
            | Self::About { .. }
            | Self::CommitTalk { .. }
            | Self::Alert { .. }
            | Self::Advisory { .. }
            | Self::RepoSetting { .. }
            | Self::Discussion { .. }
            | Self::Project { .. }
            | Self::Star { .. }
            | Self::Watch { .. }
            | Self::Follow { .. }
            | Self::CreateIssue { .. }
            | Self::CreatePull { .. }
            | Self::Commit(_)
            | Self::CreateProject(_)
            | Self::CreateRepo(_)
            | Self::Fork(_)
            | Self::SyncFork { .. }
            | Self::Release { .. }
            | Self::Label { .. }
            | Self::Milestone { .. }
            | Self::Me { .. }
            | Self::Stack { .. } => Ok(()),
        }
    }

    fn send(&self, account: u64, store: &Store, client: &Client) -> Result<Option<Created>, ApiError> {
        if client.is_read_only() {
            return Err(ApiError::ReadOnly);
        }
        let thread = |method, thread: &str, rest: &str, body: Option<&Value>| {
            client.write(method, &format!("/notifications/threads/{thread}{rest}"), body).map(|_| None)
        };
        match self {
            Self::MarkRead { thread: id } => thread(Method::PATCH, id, "", None),
            Self::MarkAllRead { repo, up_to, .. } => {
                let path = repo.as_ref().map_or("/notifications".into(), |r| format!("/repos/{r}/notifications"));
                client.write(Method::PUT, &path, Some(&json!({ "last_read_at": up_to, "read": true }))).map(|_| None)
            }
            Self::MarkDone { thread: id } => thread(Method::DELETE, id, "", None),
            Self::Unsubscribe { thread: id } => {
                thread(Method::PUT, id, "/subscription", Some(&json!({ "ignored": true })))
            }
            Self::Edit { repo, edit: Edit::Revert { pull, title, body, draft }, .. } => {
                let query = "mutation($input: RevertPullRequestInput!) { revertPullRequest(input: $input) { revertPullRequest { number } } }";
                let input = json!({ "pullRequestId": pull, "title": title, "body": body, "draft": draft });
                let data: Value = client.graphql(query, json!({ "input": input }))?;
                let number = data.pointer("/revertPullRequest/revertPullRequest/number").and_then(Value::as_u64);
                Ok(number.filter(|&n| n > 0).map(|number| Created { number, repo: repo.clone(), is_pr: true }))
            }
            Self::Edit { repo, number, edit } => edit.send(account, store, repo, *number, client).map(|()| None),
            Self::Run { repo, change } => change.send(repo, client).map(|()| None),
            Self::Agent { repo, change: AgentChange::Automation(change) } => change.send(repo, client).map(|()| None),
            Self::Space { owner, change } => change.send(owner, client).map(|()| None),
            Self::Gist { change } => change.send(client),
            // `write_wiki` does this.
            Self::Wiki { .. } => Ok(None),
            Self::Branch { repo, change, .. } => change.send(repo, client).map(|()| None),
            Self::About { repo, change } => change.send(repo, client).map(|()| None),
            Self::CommitTalk { repo, sha, change } => change.send(client, repo, sha).map(|()| None),
            Self::Alert { repo, kind, number, change } => change.send(client, repo, *kind, *number).map(|()| None),
            Self::Advisory { repo, ghsa, change } => change.send(client, repo, ghsa),
            Self::RepoSetting { repo, change } => change.send(client, repo).map(|()| None),
            Self::Discussion { repo, change, .. } => change.send(client, repo),
            // `send_to_copilot` does this.
            Self::Agent { .. } => Ok(None),
            Self::Project { project, change, .. } => change.send(account, store, project, client).map(|_| None),
            Self::Star { repo, starred } => {
                let method = if *starred { Method::PUT } else { Method::DELETE };
                client.write(method, &format!("/user/starred/{repo}"), None).map(|_| None)
            }
            Self::Watch { repo, watching } => {
                let path = format!("/repos/{repo}/subscription");
                match watching {
                    Watching::Unsubscribed => client.write(Method::DELETE, &path, None),
                    Watching::Subscribed => client.write(Method::PUT, &path, Some(&json!({ "subscribed": true }))),
                    Watching::Ignored => client.write(Method::PUT, &path, Some(&json!({ "ignored": true }))),
                }
                .map(|_| None)
            }
            Self::Follow { login, on } => {
                let method = if *on { Method::PUT } else { Method::DELETE };
                client.write(method, &format!("/user/following/{login}"), None).map(|_| None)
            }
            Self::Commit(commit) => commit.send(client),
            Self::CreateRepo(new) => new.send(client),
            Self::CreateProject(new) => new.send(client),
            Self::Fork(new) => new.send(client),
            Self::SyncFork { repo, branch, .. } => repos::sync_fork(client, repo, branch).map(|()| None),
            Self::Release { repo, change } => change.send(repo, client),
            Self::Label { repo, change } => change.send(repo, client).map(|()| None),
            Self::Milestone { repo, change } => change.send(repo, client),
            Self::Me { change } => change.send(client).map(|()| None),
            Self::Stack { repo, change } => change.send(repo, client).map(|()| None),
            Self::CreateIssue { repo, title, body, labels, assignees, milestone, kind, .. } => {
                let mut payload = json!({ "title": title, "body": body });
                if !labels.is_empty() {
                    payload["labels"] = json!(labels);
                }
                if !assignees.is_empty() {
                    payload["assignees"] = json!(assignees);
                }
                if let Some(m) = milestone {
                    payload["milestone"] = json!(m);
                }
                if let Some(k) = kind {
                    payload["type"] = json!(k);
                }
                let raw = client.write(Method::POST, &format!("/repos/{repo}/issues"), Some(&payload))?;
                let issue: Issue = serde_json::from_str(&raw)?;
                Ok(Some(Created { number: issue.number, repo: repo.clone(), is_pr: false }))
            }
            Self::CreatePull { repo, head, base, title, body, draft, reviewers, .. } => {
                let payload = json!({
                    "title": title,
                    "body": body,
                    "head": head,
                    "base": base,
                    "draft": draft,
                });
                let raw = client.write(Method::POST, &format!("/repos/{repo}/pulls"), Some(&payload))?;
                let pr: PullRequest = serde_json::from_str(&raw)?;
                if !reviewers.is_empty() {
                    let _ = client.write(
                        Method::POST,
                        &format!("/repos/{repo}/pulls/{}/requested_reviewers", pr.number),
                        Some(&json!({ "reviewers": reviewers })),
                    );
                }
                Ok(Some(Created { number: pr.number, repo: repo.clone(), is_pr: true }))
            }
        }
    }

    /// What `gh` didn't get when it made a new issue or pull request. It wants names where Oxel has
    /// numbers, and would do nothing at all if one of them was wrong.
    fn rest_of_new(&self) -> Vec<Edit> {
        let mut rest = vec![];
        match self {
            Self::CreateIssue { labels, assignees, milestone, kind, .. } => {
                if !labels.is_empty() {
                    rest.push(Edit::Labels { names: labels.clone() });
                }
                if !assignees.is_empty() {
                    rest.push(Edit::Assignees { add: assignees.clone(), remove: vec![] });
                }
                rest.extend(milestone.map(|number| Edit::Milestone { number: Some(number) }));
                rest.extend(kind.clone().map(|name| Edit::Type { name: Some(name) }));
            }
            Self::CreatePull { reviewers, .. } if !reviewers.is_empty() => rest.push(Edit::Reviewers {
                add_users: reviewers.clone(),
                add_teams: vec![],
                remove_users: vec![],
                remove_teams: vec![],
            }),
            _ => {}
        }
        rest
    }

    /// Saved answers that are out of date once this is done.
    fn touches(&self) -> Vec<Want> {
        match self {
            Self::Edit { repo, number, edit } => edit.touches(repo, *number),
            Self::Run { repo, change } => change.touches(repo),
            Self::Agent { repo, change: AgentChange::Automation(change) } => change.touches(repo),
            Self::Space { owner, change } => change.touches(owner),
            Self::Gist { change } => change.touches(),
            Self::Wiki { repo, change } => change.touches(repo),
            Self::Branch { repo, base, change } => change.touches(repo, base),
            Self::About { repo, .. } => vec![crate::code::repository(repo)],
            Self::CommitTalk { repo, sha, .. } => vec![crate::commit_talk::comments(repo, sha)],
            Self::Alert { repo, kind, number, change } => change.touches(repo, *kind, *number),
            Self::Advisory { repo, ghsa, change } => change.touches(repo, ghsa),
            Self::RepoSetting { repo, change } => change.touches(repo),
            Self::Agent { repo, .. } => vec![agents::tasks(None, ""), agents::tasks(Some(repo), "")],
            Self::Star { repo, .. } | Self::Watch { repo, .. } => vec![profile::repo_head(repo)],
            Self::Follow { login, .. } => vec![profile::profile(login)],
            Self::Commit(commit) => commit.touches(),
            Self::CreateRepo(_) => vec![profile::my_repos()],
            Self::CreateProject(new) => new.touches(),
            Self::Fork(new) => vec![profile::my_repos(), repos::my_forks(), profile::repo_head(&new.from)],
            Self::SyncFork { repo, upstream, branch } => repos::touched_by_sync(repo, upstream, branch),
            Self::Release { repo, change } => change.touches(repo),
            Self::Milestone { repo, change } => change.touches(repo),
            Self::Stack { repo, change } => change.touches(repo),
            _ => vec![],
        }
    }

    pub(crate) fn touches_in(&self, account: u64, store: &Store) -> Vec<Want> {
        match self {
            Self::Project { owner, number, change, project } => {
                change.touches_in(account, store, owner, *number, project)
            }
            // Which lists the run was in depends on what was looked at. The newest ones are enough.
            Self::Run { repo, change: RunChange::DeleteRun { .. } } => {
                let mut lists = store.pages_under(account, &format!("/repos/{repo}/actions/")).unwrap_or_default();
                lists.retain(|l| l.key.contains("/runs?"));
                lists.sort_by_key(|l| std::cmp::Reverse(l.page.fetched_at));
                lists.into_iter().take(3).map(|l| Want::One(l.key)).collect()
            }
            Self::Edit { edit: Edit::Link(crate::issue_links::LinkChange::Field { id, .. }), .. } => {
                let mut wants = self.touches();
                wants.extend(crate::projects::touched_by_issue(account, store, id));
                wants
            }
            Self::Discussion { repo, number, change } => change.touches(account, store, repo, *number),
            Self::Label { repo, change } => change.touches(account, store, repo),
            Self::Me { change } => change.touches_in(account, store),
            Self::Star { .. } | Self::Follow { .. } => {
                let card = match self {
                    Self::Star { repo, .. } => cards::Subject::Repo { repo: repo.clone() },
                    Self::Follow { login, .. } => cards::Subject::Person { login: login.clone() },
                    _ => return self.touches(),
                };
                self.touches().into_iter().chain([cards::card(&card)]).collect()
            }
            _ => self.touches(),
        }
    }

    /// Whether this hands something to Copilot.
    fn is_for_copilot(&self) -> bool {
        match self {
            Self::Agent { change: AgentChange::Automation(_), .. } => false,
            Self::Agent { .. } | Self::Edit { edit: Edit::AskCopilot { .. }, .. } => true,
            Self::Edit { edit: Edit::Assignees { add, .. }, .. } => add.iter().any(|login| agents::is_copilot(login)),
            _ => false,
        }
    }

    /// Files in the text that `gh` has to upload.
    fn files(&self) -> Vec<Attachment> {
        let text = match self {
            Self::Edit { edit: Edit::Comment { body } | Edit::ChangeComment { body, .. }, .. }
            | Self::CreateIssue { body, .. }
            | Self::CreatePull { body, .. } => body,
            Self::Edit { edit: Edit::Reply { body, .. } | Edit::FileComment { body, .. }, .. } => body,
            Self::Discussion { change, .. } => change.text().unwrap_or_default(),
            Self::Edit { edit: Edit::Review { body, comments, .. }, .. } => {
                let all = std::iter::once(body).chain(comments.iter().map(|c| &c.body));
                return all.flat_map(|text| attachments(text)).collect();
            }
            _ => return vec![],
        };
        attachments(text)
    }

    /// Sending it twice does the same as sending it once.
    fn repeatable(&self) -> bool {
        // A second time would upload the files again.
        if !self.files().is_empty() {
            return false;
        }
        if let Self::Run { change, .. } = self {
            return change.repeatable();
        }
        if let Self::Project { change, .. } = self {
            return change.repeatable();
        }
        if let Self::Agent { change: AgentChange::Automation(change), .. } = self {
            return change.repeatable();
        }
        if let Self::Release { change, .. } = self {
            return change.repeatable();
        }
        if let Self::Space { change, .. } = self {
            return change.repeatable();
        }
        if let Self::Gist { change } = self {
            return change.repeatable();
        }
        if let Self::CommitTalk { change, .. } = self {
            return change.repeatable();
        }
        if let Self::Alert { change, .. } = self {
            return change.repeatable();
        }
        // A second time would make a second ruleset.
        if let Self::RepoSetting { change: SettingChange::Ruleset { before: None, .. }, .. } = self {
            return false;
        }
        if let Self::Advisory { change, .. } = self {
            return change.repeatable();
        }
        if let Self::Discussion { change, .. } = self {
            return change.repeatable();
        }
        if let Self::Edit { edit: Edit::Pending(change), .. } = self {
            return change.repeatable();
        }
        if let Self::Edit { edit: Edit::Link(change), .. } = self {
            return change.repeatable();
        }
        if let Self::Me { change } = self {
            return change.repeatable();
        }
        if let Self::Stack { change, .. } = self {
            return change.repeatable();
        }
        !matches!(
            self,
            Self::Edit {
                edit: Edit::Queue { .. }
                    | Edit::Comment { .. }
                    | Edit::Reply { .. }
                    | Edit::Review { .. }
                    | Edit::FileComment { .. }
                    | Edit::Suggest(_)
                    | Edit::SuggestAll { .. }
                    | Edit::AskCopilot { .. }
                    | Edit::Fate(_)
                    | Edit::Block { .. }
                    | Edit::Task { .. }
                    | Edit::Revert { .. }
                    | Edit::RebaseBranch { .. }
                    | Edit::Archive { .. }
                    | Edit::Merge { .. }
                    | Edit::MergeAsync { .. },
                ..
            } | Self::Agent { .. }
                | Self::CreateIssue { .. }
                | Self::CreatePull { .. }
                | Self::Commit(_)
                | Self::CreateProject(_)
                | Self::CreateRepo(_)
                | Self::Fork(_)
        )
    }

    pub(crate) fn may_be_bulk(&self) -> bool {
        matches!(self, Self::MarkRead { .. } | Self::Edit { .. }) && self.repeatable()
    }

    /// "Not found" means there is nothing left to do.
    fn fine_if_gone(&self) -> bool {
        if let Self::Project { change, .. } = self {
            return change.fine_if_gone();
        }
        if let Self::Agent { change: AgentChange::Automation(change), .. } = self {
            return change.fine_if_gone();
        }
        if let Self::Release { change, .. } = self {
            return change.fine_if_gone();
        }
        if let Self::Label { change, .. } = self {
            return change.fine_if_gone();
        }
        if let Self::Milestone { change, .. } = self {
            return change.fine_if_gone();
        }
        if let Self::Gist { change } = self {
            return change.fine_if_gone();
        }
        if let Self::CommitTalk { change, .. } = self {
            return change.fine_if_gone();
        }
        if let Self::Discussion { change, .. } = self {
            return change.fine_if_gone();
        }
        if let Self::Edit { edit: Edit::Pending(change), .. } = self {
            return change.fine_if_gone();
        }
        if let Self::Edit { edit: Edit::Link(change), .. } = self {
            return change.fine_if_gone();
        }
        if let Self::Me { change } = self {
            return change.fine_if_gone();
        }
        if let Self::Stack { change, .. } = self {
            return change.fine_if_gone();
        }
        matches!(
            self,
            Self::MarkRead { .. }
                | Self::MarkDone { .. }
                | Self::Unsubscribe { .. }
                | Self::Star { starred: false, .. }
                | Self::Watch { watching: Watching::Unsubscribed, .. }
                | Self::Follow { on: false, .. }
                | Self::Run {
                    change: RunChange::DeleteArtifact { .. }
                        | RunChange::DeleteRun { .. }
                        | RunChange::DeleteCache { .. },
                    ..
                }
                | Self::Branch { change: BranchChange::Delete { .. }, .. }
                | Self::Edit {
                    edit: Edit::DeleteComment { .. }
                        | Edit::PinComment { pinned: false, .. }
                        | Edit::RemoveSubIssue { .. }
                        | Edit::DeleteBranch { .. },
                    ..
                }
        ) || matches!(self, Self::Edit { edit: Edit::AgentMerge { actions }, .. } if actions.is_empty())
    }
}

impl Engine {
    /// Makes a change: visible now, sent as soon as possible.
    pub fn act(&self, account: u64, action: Action) -> store::Result<()> {
        let _ = self.create(account, action)?;
        Ok(())
    }

    /// Queues a change and returns its outbox entry id, so the caller can watch for `created:<id>`.
    pub fn create(&self, account: u64, mut action: Action) -> store::Result<u64> {
        self.inner.mind_uploads(account, &mut action);
        self.inner.queue(account, &action)
    }

    /// Removes a failed outbox entry and returns its action so the user can edit and resubmit it.
    pub fn take_back(&self, entry: &OutboxEntry) -> Option<Action> {
        if entry.state != OutboxState::Failed {
            return None;
        }
        let action: Action = serde_json::from_str(&entry.action).ok()?;
        self.remove_unsent(entry).ok()?.then_some(action)
    }

    pub(crate) fn remove_unsent(&self, entry: &OutboxEntry) -> store::Result<bool> {
        let _still = self.inner.hold_pages();
        if !self.inner.store.replace_unsent(entry, None)? {
            return Ok(false);
        }
        self.inner.set_cut(entry.account, entry.id, true)?;
        Ok(true)
    }

    pub fn retry(&self, entry: &OutboxEntry) -> store::Result<()> {
        // The person is asked again instead.
        if entry.state != OutboxState::Failed || issue_fate::of(entry).is_some() {
            return Ok(());
        }
        let still = self.inner.hold_pages();
        if !self.inner.store.retry_failed(entry)? {
            return Ok(());
        }
        if self.inner.is_bulk(entry.account, entry.id) {
            self.inner.set_cut(entry.account, entry.id, false)?;
        } else if let Ok(action) = serde_json::from_str::<Action>(&entry.action) {
            action.apply(entry.account, &self.inner.store)?;
        }
        drop(still);
        self.inner.outbox_changed();
        Ok(())
    }

    pub fn discard(&self, entry: &OutboxEntry) -> store::Result<()> {
        self.discard_if_current(entry).map(|_| ())
    }

    pub(crate) fn discard_if_current(&self, entry: &OutboxEntry) -> store::Result<bool> {
        let removed = self.remove_unsent(entry)?;
        if removed && entry.action.contains(SCHEME) {
            self.spawn(|inner| inner.sweep_attachments());
        }
        Ok(removed)
    }
}

impl Inner {
    pub(crate) fn queue(&self, account: u64, action: &Action) -> store::Result<u64> {
        let id = {
            let _still = self.hold_pages();
            action.apply(account, &self.store)?;
            if let Action::Edit { edit: Edit::Pending(change), .. } = action
                && let Some(id) = change.settle_unsent(account, &self.store)
            {
                return Ok(id as u64);
            }
            let mut to_queue = action.clone();
            if let Action::Me { change } = &mut to_queue {
                for prev in self.store.outbox(Some(account))? {
                    if prev.state == OutboxState::Waiting
                        && let Ok(Action::Me { change: older }) = serde_json::from_str::<Action>(&prev.action)
                        && let Some(merged) = change.merge_into(&older)
                    {
                        // Queue the merged change under a new id so an in-flight repeatable send
                        // of `prev` can never unqueue the newer change.
                        if self.store.replace_unsent(&prev, None)? {
                            *change = merged;
                        }
                    }
                }
            }
            let text = serde_json::to_string(&to_queue)?;
            match self.holds(account, &to_queue) {
                true => self.store.queue_held(account, &text)?,
                false => self.store.queue(account, &text)?,
            }
        };
        self.outbox_changed();
        Ok(id as u64)
    }

    /// Keeps answers from being saved between showing a change and writing down that it waits.
    /// That answer wouldn't have the change, and nothing would put it back.
    pub(crate) fn hold_pages(&self) -> MutexGuard<'_, ()> {
        self.pages.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Merges waiting `Action::Me` entries that couldn't coalesce earlier because the older entry was
    /// temporarily `Sending` when the newer one was queued.
    fn coalesce_waiting_me(&self, account: u64) -> store::Result<()> {
        let _still = self.hold_pages();
        let mut groups: Vec<(Vec<OutboxEntry>, crate::me::MeChange)> = Vec::new();
        for entry in self.store.outbox(Some(account))? {
            if entry.state != OutboxState::Waiting {
                continue;
            }
            let Ok(Action::Me { change }) = serde_json::from_str::<Action>(&entry.action) else {
                continue;
            };
            if let Some((entries, older)) =
                groups.iter_mut().find_map(|(entries, older)| change.merge_into(older).map(|m| (entries, (older, m))))
            {
                *older.0 = older.1;
                entries.push(entry);
            } else {
                groups.push((vec![entry], change));
            }
        }
        for (entries, merged) in groups {
            if entries.len() < 2 {
                continue;
            }
            let text = serde_json::to_string(&Action::Me { change: merged })?;
            let (earlier, last) = entries.split_at(entries.len() - 1);
            // Update the newest entry first so a crash before removing earlier ones loses nothing.
            if self.store.replace_unsent(&last[0], Some(&text))? {
                for old in earlier {
                    let _ = self.store.replace_unsent(old, None);
                }
            }
        }
        Ok(())
    }

    /// Saves an answer to `key`, with the changes in it that GitHub hasn't heard of yet. They go in
    /// together and in order, so one that was taken back never shows. `sent` is a change that the
    /// answer has already.
    pub(crate) fn save_answer(
        &self,
        account: u64,
        key: &str,
        body: &str,
        (etag, next): (Option<&str>, Option<&str>),
        refreshing: bool,
        sent: Option<i64>,
    ) -> store::Result<()> {
        let _still = self.hold_pages();
        // A deletion or rename can remove the cached page while its refresh is in flight.
        if refreshing && self.store.page_time(account, key)?.is_none() {
            return Ok(());
        }
        let mut pages = Pages::arriving(account, &self.store, key, body);
        for entry in self.shown_changes(account)? {
            if Some(entry.id) != sent
                && let Ok(action) = serde_json::from_str::<Action>(&entry.action)
            {
                action.patch(&mut pages)?;
            }
        }
        match pages.changed() {
            // Without the tag, GitHub sends its own state again next time, also if it refuses the change.
            Some(body) => self.store.save_page(account, key, &body, None, next),
            None => self.store.save_page(account, key, body, etag, next),
        }
    }

    /// The changes that pages show although GitHub doesn't have them yet.
    fn shown_changes(&self, account: u64) -> store::Result<Vec<OutboxEntry>> {
        let mut entries = self.store.outbox(Some(account))?;
        entries.retain(|entry| entry.state != OutboxState::Failed);
        if !entries.is_empty() {
            let bulks = bulk::records(&self.store, account)?;
            entries.retain(|entry| !bulk::has(&bulks, entry.id));
        }
        Ok(entries)
    }

    /// News from before a change was sent would bring the old state of the inbox back. Pages don't
    /// need this: `save_answer` does it for them.
    pub(crate) fn reapply_to_inbox(&self, account: u64) -> store::Result<()> {
        for entry in self.shown_changes(account)? {
            if let Ok(action @ (Action::MarkRead { .. } | Action::MarkAllRead { .. } | Action::MarkDone { .. })) =
                serde_json::from_str(&entry.action)
            {
                action.apply(account, &self.store)?;
            }
        }
        Ok(())
    }

    /// `left_over` is what was waiting when Oxel started.
    pub(crate) fn send_outbox(self: &Arc<Self>, left_over: HashSet<i64>) {
        self.resume_bulks();
        // Oxel stopped in the middle of these.
        let mut entries = self.store.outbox(None).unwrap_or_default();
        entries.retain(|entry| left_over.contains(&entry.id));
        for entry in entries {
            if let Some(words) = issue_fate::found_at_start(&entry) {
                let _ = self.store.fail(entry.account, entry.id, words);
                continue;
            }
            // Repeatable actions and task-issue actions may safely be sent again after a crash.
            if entry.state == OutboxState::Sending
                && (task_issue::of(&entry).is_some()
                    || serde_json::from_str::<Action>(&entry.action).is_ok_and(|a| a.repeatable()))
            {
                let _ = self.store.set_outbox_state(entry.account, entry.id, OutboxState::Waiting);
                continue;
            }
            if entry.state == OutboxState::Sending && !self.arrived_before(&entry) {
                let _ = self.store.fail(entry.account, entry.id, UNSURE);
            }
        }
        loop {
            // Read before looking, so a change queued in between isn't missed.
            let seen = self.state().outbox_version;
            let entries = self.store.outbox(None).unwrap_or_default();
            let next = self.next_to_send(entries);
            let stop = match next {
                Some(entry) => {
                    let pause = self.send_one(&entry);
                    self.wait(Some(pause), |s| s.stop.then_some(())).is_some()
                }
                None => self.wait(None, |s| (s.stop || s.outbox_version != seen).then_some(s.stop)) == Some(true),
            };
            if stop {
                return;
            }
        }
    }

    pub(crate) fn outbox_changed(&self) {
        self.state().outbox_version += 1;
        self.wake.notify_all();
    }

    /// Returns how long to wait before the next one.
    fn send_one(self: &Arc<Self>, entry: &OutboxEntry) -> Duration {
        let (account, id) = (entry.account, entry.id);
        let Ok(action) = serde_json::from_str::<Action>(&entry.action) else {
            let _ = self.store.fail(account, id, "This change was saved by a newer version of Oxel");
            return Duration::ZERO;
        };
        let Some(client) = self.client(account) else {
            let _ = self.store.fail(account, id, &ApiError::SignedOut.to_string());
            return Duration::ZERO;
        };
        // Claim every entry before sending so withdraw/rewrite/coalescing and other windows see it as in-flight.
        let bulk = self.is_bulk(account, id);
        match if bulk { self.claim_bulk(entry) } else { self.store.claim(entry) } {
            Ok(true) => {}
            // It was changed or taken back a moment ago.
            Ok(false) => return Duration::ZERO,
            Err(_) => return self.config.pause,
        }
        if let Action::Edit { repo, number, edit: Edit::Fate(fate) } = &action {
            return self.send_fate(&client, entry, (repo, *number), fate);
        }
        if let Action::Edit { repo, number, edit: Edit::Task { title } } = &action {
            return self.send_task(&client, entry, &action, ((repo, *number), title));
        }
        if matches!(&action, Action::Edit { edit: Edit::Merge { .. } | Edit::MergeAsync { .. }, .. }) {
            return self.send_merge(&client, entry, &action, UNSURE);
        }
        let wait = |pause| {
            if bulk {
                let _ = self.release_bulk(account, id);
            } else {
                let _ = self.store.set_outbox_state(account, id, OutboxState::Waiting);
                let _ = self.coalesce_waiting_me(account);
            }
            pause
        };
        let since = entry.created_at.min(store::now()).saturating_sub(5);
        let files = action.files();
        let result = if action.is_for_copilot() && !client.is_read_only() {
            self.send_to_copilot(account, &action, &client).map(|()| None)
        } else if let (Action::Wiki { repo, change }, false) = (&action, client.is_read_only()) {
            self.write_wiki(account, repo, change).map(|()| None)
        } else if let Action::Project { owner, number, project, change } = &action {
            change.send(account, &self.store, project, &client).map(|follow_ups| {
                for next in follow_ups {
                    let _ = self.queue(
                        account,
                        &Action::Project {
                            owner: owner.clone(),
                            number: *number,
                            project: project.clone(),
                            change: next,
                        },
                    );
                }
                None
            })
        } else if files.is_empty() || client.is_read_only() {
            action.send(account, &self.store, &client)
        } else {
            self.send_with_files(account, &action, &files)
        };
        if !files.is_empty() && result.as_ref().is_err_and(ApiError::may_have_arrived) && self.state().stop {
            // Oxel ends. The next start finds out what became of it.
            return Duration::ZERO;
        }
        let failed = |e: &ApiError| !(matches!(e, ApiError::NotFound) && action.fine_if_gone());
        if let Err(e) = &result
            && failed(e)
        {
            crate::pages::log_failure(e, true);
        }
        match result {
            Err(e) if failed(&e) => match e {
                ApiError::RateLimited { until } => wait(Duration::from_secs(until.saturating_sub(store::now()).max(1))),
                e if e.may_have_arrived() && !files.is_empty() => {
                    match self.arrived(&client, account, &action, since) {
                        Some(created) => self.landed(&client, entry, &action, created),
                        None => drop(self.store.fail(account, id, UNSURE)),
                    }
                    self.config.pause
                }
                e if e.may_have_arrived() && !action.repeatable() => {
                    if let Some(created) = self.recover_created(&client, account, &action, since) {
                        if let Action::CreatePull { repo, reviewers, .. } = &action
                            && !reviewers.is_empty()
                        {
                            let _ = client.write(
                                Method::POST,
                                &format!("/repos/{repo}/pulls/{}/requested_reviewers", created.number),
                                Some(&json!({ "reviewers": reviewers })),
                            );
                        }
                        self.send_files_of(account, &action, &created);
                        self.after_creation(account, &action, &created);
                        for want in action.touches_in(account, &self.store) {
                            if self.store.page(account, &want.key()).is_ok_and(|p| p.is_some()) {
                                self.renew(account, want);
                            }
                        }
                        let _ = self.store.set_setting(&format!("created:{id}"), &created);
                        let _ = self.store.unqueue(account, id);
                        return self.config.pause;
                    }
                    let _ = self.store.fail(account, id, UNSURE);
                    self.config.pause
                }
                e if !bulk && self.holds_after(&action, &e) => {
                    let _ = self.store.set_outbox_state(account, id, OutboxState::Held);
                    Duration::ZERO
                }
                e if e.is_temporary() => wait(Duration::from_secs(10).min(self.config.poll_every)),
                e => {
                    if bulk {
                        let _ = self.keep_bulk(account, id);
                    } else {
                        let _ = action.undo(account, &self.store);
                    }
                    let _ = self.store.fail(account, id, &e.to_string());
                    // The pages already show it as done.
                    for want in action.touches_in(account, &self.store) {
                        if self.store.page(account, &want.key()).is_ok_and(|p| p.is_some()) {
                            self.refetch(&client, account, want, None);
                        }
                    }
                    if matches!(e, ApiError::ReadOnly) { Duration::ZERO } else { self.config.pause }
                }
            },
            result => {
                self.landed(&client, entry, &action, result.ok().flatten());
                self.config.pause
            }
        }
    }

    /// A change is on GitHub.
    pub(crate) fn landed(
        self: &Arc<Self>,
        client: &Client,
        entry: &OutboxEntry,
        action: &Action,
        created: Option<Created>,
    ) {
        let (account, id) = (entry.account, entry.id);
        let files = !action.files().is_empty();
        if self.is_bulk(account, id) {
            let _ = self.show_bulk(account, action);
            let _ = self.keep_bulk(account, id);
        }
        if let Some(created) = created {
            if files {
                for edit in action.rest_of_new() {
                    let _ = self.queue(account, &Action::edit(&created.repo, created.number, edit));
                }
            }
            self.send_files_of(account, action, &created);
            self.after_creation(account, action, &created);
            let _ = self.store.set_setting(&format!("created:{id}"), &created);
        }
        // Only now, because there is no way back in the pages of all those issues.
        let _ = {
            let _still = self.hold_pages();
            let mut pages = Pages::saved(account, &self.store);
            match action {
                Action::Label { repo, change } => change.landed(&mut pages, repo),
                Action::Milestone { repo, change } => change.landed(&mut pages, repo),
                Action::Edit { repo, number, edit: Edit::Hide { node, reason, .. } } => {
                    comment_tools::hide_landed(&mut pages, repo, *number, node, reason.as_deref())
                }
                _ => Ok(()),
            }
        };
        // Fetch the new state before forgetting the change, or it would flicker.
        for want in action.touches_in(account, &self.store) {
            // One that nobody has yet may be on its way too.
            self.outdate(account, &want);
            if self.store.page(account, &want.key()).is_ok_and(|p| p.is_some()) {
                self.refetch(client, account, want, Some(id));
            }
        }
        let _ = self.store.unqueue(account, id);
        if files {
            self.sweep_attachments();
        }
    }

    /// These changes need the new number, even if the form has closed.
    fn after_creation(&self, account: u64, action: &Action, created: &Created) {
        if let Action::CreatePull { on_top: Some((parent, stack)), repo, .. } = action
            && created.number != 0
        {
            let change = match stack {
                Some(stack) => StackChange::Add { stack: *stack, pull_requests: vec![created.number] },
                None => StackChange::Create { pull_requests: vec![*parent, created.number] },
            };
            let _ = self.queue(account, &Action::Stack { repo: repo.clone(), change });
        }
        let (Action::CreateIssue { projects, .. } | Action::CreatePull { projects, .. }) = action else { return };
        for InTo { id, owner, number } in projects {
            let change = ProjectChange::Add { repo: created.repo.clone(), item_number: created.number, set: vec![] };
            let add = Action::Project { project: id.clone(), owner: owner.clone(), number: *number, change };
            let _ = self.queue(account, &add);
        }
    }

    /// Whether a change with files that Oxel was sending when it stopped is on GitHub. For others
    /// the user has to look: they are quick, so this is rare.
    fn arrived_before(self: &Arc<Self>, entry: &OutboxEntry) -> bool {
        let Ok(action) = serde_json::from_str::<Action>(&entry.action) else { return false };
        if action.files().is_empty() {
            return false;
        }
        // Accounts are only just being opened.
        self.wait(Some(Duration::from_secs(5)), |s| (s.stop || s.accounts.contains_key(&entry.account)).then_some(()));
        let Some(client) = self.client(entry.account) else { return false };
        let since = entry.created_at.min(store::now()).saturating_sub(5);
        let Some(created) = self.arrived(&client, entry.account, &action, since) else { return false };
        self.landed(&client, entry, &action, created);
        true
    }

    /// After an unknown outcome on create, checks if exactly one matching open item appeared.
    pub(crate) fn recover_created(
        &self,
        client: &Client,
        account: u64,
        action: &Action,
        since: u64,
    ) -> Option<Created> {
        let login = self
            .store
            .accounts()
            .ok()
            .and_then(|list| list.into_iter().find(|a| a.id == account).map(|a| a.login))
            .or_else(|| client.get::<User>("/user").ok().map(|u| u.login))?;
        match action {
            Action::CreateIssue { repo, title, .. } => {
                let path = format!(
                    "/repos/{repo}/issues?state=open&creator={}&sort=created&direction=desc&per_page=30",
                    wants::encode(&login)
                );
                let items: Vec<Issue> = client.get(&path).ok()?;
                let mut matches = items.into_iter().filter(|i| {
                    !i.is_pull_request()
                        && i.is_open()
                        && i.title == *title
                        && i.user.as_ref().is_some_and(|u| u.login.eq_ignore_ascii_case(&login))
                        && parse_iso_unix(&i.created_at).is_some_and(|t| t >= since)
                });
                let found = matches.next()?;
                if matches.next().is_some() {
                    return None;
                }
                Some(Created { number: found.number, repo: repo.clone(), is_pr: false })
            }
            Action::CreatePull { repo, title, head, base, .. } => {
                let path = format!("/repos/{repo}/pulls?state=open&sort=created&direction=desc&per_page=30");
                let items: Vec<PullRequest> = client.get(&path).ok()?;
                let mut matches = items.into_iter().filter(|p| {
                    p.is_open()
                        && (p.head.name.is_empty() || p.head.name == *head)
                        && (p.base.name.is_empty() || p.base.name == *base)
                        && p.title == *title
                        && p.user.as_ref().is_some_and(|u| u.login.eq_ignore_ascii_case(&login))
                        && parse_iso_unix(&p.created_at).is_some_and(|t| t >= since)
                });
                let found = matches.next()?;
                if matches.next().is_some() {
                    return None;
                }
                Some(Created { number: found.number, repo: repo.clone(), is_pr: true })
            }
            Action::Edit { repo, number, edit: Edit::Revert { title, .. } } => {
                let prefix = format!("revert-{number}-");
                let path = format!("/repos/{repo}/pulls?state=open&sort=created&direction=desc&per_page=30");
                let items: Vec<PullRequest> = client.get(&path).ok()?;
                let mut matches = items.into_iter().filter(|p| {
                    p.is_open()
                        && p.title == *title
                        && p.head.name.starts_with(&prefix)
                        && p.user.as_ref().is_some_and(|u| u.login.eq_ignore_ascii_case(&login))
                        && parse_iso_unix(&p.created_at).is_some_and(|t| t >= since)
                });
                let found = matches.next()?;
                if matches.next().is_some() {
                    return None;
                }
                Some(Created { number: found.number, repo: repo.clone(), is_pr: true })
            }
            Action::Gist { change } => change.recover(client, &login, since),
            Action::CommitTalk { repo, sha, change } => change
                .arrived(client, repo, sha, &login, since)
                .then(|| Created { number: 0, repo: repo.clone(), is_pr: false }),
            Action::Discussion { repo, number, change } => change.recover(client, repo, *number, &login, since),
            Action::Commit(commit) => commit.recover(client, since),
            Action::CreateRepo(new) => new.recover(client, since),
            Action::Fork(new) => new.recover(client, since),
            Action::Release { repo, change } => change.recover(repo, client, since),
            _ => None,
        }
    }
}

fn known_users(account: u64, store: &Store, repo: &str) -> Vec<User> {
    let mut users: Vec<User> = store.list(account, &editing::assignees(repo).key()).ok().flatten().unwrap_or_default();
    if let Ok(Some(collabs)) = store.list::<User>(account, &editing::collaborators(repo).key()) {
        users.extend(collabs);
    }
    users
}

fn find_user(known: &[User], login: &str) -> User {
    known
        .iter()
        .find(|u| u.login.eq_ignore_ascii_case(login))
        .cloned()
        .unwrap_or_else(|| User { login: login.into(), ..Default::default() })
}

pub(crate) fn resolve_node_id(
    account: u64,
    store: &Store,
    repo: &str,
    number: u64,
    client: &Client,
) -> Result<String, ApiError> {
    if let Ok(Some(issue)) = store.page_as::<Issue>(account, &wants::issue(repo, number).key())
        && !issue.node_id.is_empty()
    {
        return Ok(issue.node_id);
    }
    if let Ok(Some(pr)) = store.page_as::<PullRequest>(account, &wants::pull(repo, number).key())
        && !pr.node_id.is_empty()
    {
        return Ok(pr.node_id);
    }
    if let Ok(Some(extra)) = store.page_as::<PullExtraAnswer>(account, &wants::pull_extra(repo, number).key())
        && let Some(id) = extra.repository.and_then(|r| r.pull_request).map(|p| p.id)
        && !id.is_empty()
    {
        return Ok(id);
    }
    let issue: Issue = client.get(&format!("/repos/{repo}/issues/{number}"))?;
    if issue.node_id.is_empty() { Err(ApiError::NotFound) } else { Ok(issue.node_id) }
}

pub(crate) fn parse_iso_unix(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if b.len() < 19
        || !b[..19].is_ascii()
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let y: i64 = s[0..4].parse().ok()?;
    let m: u64 = s[5..7].parse().ok()?;
    let d: u64 = s[8..10].parse().ok()?;
    let hh: u64 = s[11..13].parse().ok()?;
    let mm: u64 = s[14..16].parse().ok()?;
    let ss: u64 = s[17..19].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    let secs = days.checked_mul(86_400)? + (hh * 3600 + mm * 60 + ss) as i64;
    u64::try_from(secs).ok()
}
