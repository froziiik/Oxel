mod account;
mod actions;
mod activity;
mod agents;
pub(crate) mod artifacts;
mod automation;
mod automations;
mod caches;
mod cards;
pub mod changes;
mod code;
mod code_pages;
mod codespaces;
mod comment_tools;
mod completions;
mod data;
mod discussions;
mod feed;
mod files;
mod find;
mod gists;
mod hooks;
mod inbox;
mod insights;
mod issue_links;
mod issue_suggestions;
mod labels;
mod lists;
pub mod long;
mod many;
mod merge_queue;
mod orgs;
mod packages;
mod profile;
mod projects;
mod properties;
mod releases;
mod repos;
mod reviews;
mod rich;
pub mod rich_changes;
mod rules;
mod samples;
mod security;
mod settings;
mod site;
mod spaces;
mod stacks;
mod star_lists;
mod starters;
mod task_issue;
mod usage;
mod walled;
mod watching;
mod wiki;

pub use data::now_iso;

pub use agents::{Copilot, Plan};

use crate::{FakeGitHub, Recorded};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

pub struct DemoState {
    update: Option<String>,
    queue: Vec<(u64, bool)>,
    /// Reviews that aren't submitted yet, by their pull request.
    pub(crate) pending: HashMap<(String, u64), Value>,
    pub(crate) next_id: u64,
    pub(crate) next_number: HashMap<String, u64>,
    pub(crate) users: HashMap<String, Value>,
    pub(crate) repos: HashMap<String, Value>,
    pub(crate) issues: HashMap<(String, u64), IssueData>,
    pub(crate) notifications: HashMap<u64, Vec<Value>>,
    /// Invitations of the first account, to repositories and to organizations.
    pub(crate) invited: (Vec<Value>, Vec<Value>),
    pub(crate) inbox_items: HashMap<(String, u64), Value>,
    pub(crate) labels: HashMap<String, Vec<Value>>,
    pub(crate) milestones: HashMap<String, Vec<Value>>,
    pub(crate) people: HashMap<String, Vec<Value>>,
    pub(crate) teams: HashMap<String, Vec<Value>>,
    pub(crate) issue_types: HashMap<String, Vec<Value>>,
    pub(crate) templates: HashMap<String, Value>,
    pub(crate) sub_issues: HashMap<(String, u64), Vec<u64>>,
    pub(crate) issue_links: issue_links::IssueLinks,
    pub(crate) code: code::DemoCode,
    pub(crate) actions: actions::DemoActions,
    pub(crate) automation: automation::DemoAutomation,
    pub(crate) hooks: hooks::DemoHooks,
    pub(crate) properties: HashMap<String, Value>,
    pub(crate) sites: site::DemoSites,
    pub(crate) projects: projects::DemoProjects,
    pub(crate) agents: agents::DemoAgents,
    pub(crate) gists: gists::DemoGists,
    codespaces: codespaces::Spaces,
    pub(crate) packages: Vec<packages::Entry>,
    pub(crate) discussions: discussions::DemoDiscussions,
    pub(crate) new_repos: repos::DemoRepos,
    pub(crate) files: files::DemoFiles,
    pub(crate) new_releases: releases::DemoReleases,
    pub(crate) insights: insights::DemoInsights,
    pub(crate) security: security::DemoSecurity,
    pub(crate) settings: settings::DemoSettings,
    pub(crate) rules: rules::DemoRules,
    /// What the user reacted to, and how.
    pub(crate) my_reactions: HashSet<(String, String)>,
    /// Logins the user blocked.
    pub(crate) blocked: HashSet<String>,
    pub(crate) starred: HashSet<String>,
    /// How the user watches repositories, in GraphQL's words.
    pub(crate) watching: HashMap<String, String>,
    pub(crate) following: HashSet<String>,
    /// User statuses changed in this demo session, by login (`None` = cleared).
    pub(crate) statuses: HashMap<String, Option<Value>>,
    /// Profile fields edited in this demo session, by login.
    pub(crate) profile_edits: HashMap<String, Value>,
    /// Social account URLs edited in this demo session, by login.
    pub(crate) social_accounts: HashMap<String, Vec<String>>,
    /// Star lists of demo users.
    pub(crate) star_lists: Vec<star_lists::DemoStarList>,
    /// Account settings: emails, SSH keys, signing keys, GPG keys.
    pub(crate) account: account::DemoAccount,
    /// Stacked pull requests and in-progress async merges.
    pub(crate) stacks: stacks::DemoStacks,
}

/// REST's and GraphQL's name for each reaction.
/// Fits every clone, because it only adds a file.
const SAMPLE_PATCH: &str = "From 0123456789012345678901234567890123456789 Mon Sep 17 00:00:00 2001
From: Mina Solberg <mina@example.invalid>
Date: Fri, 25 Dec 2026 10:00:00 +0000
Subject: [PATCH] Say where the parts came from

---
diff --git a/SOURCES.txt b/SOURCES.txt
new file mode 100644
--- /dev/null
+++ b/SOURCES.txt
@@ -0,0 +1 @@
+The nozzle is from the attic.
-- 
2.54.0

";

const REACTIONS: [(&str, &str); 8] = [
    ("+1", "THUMBS_UP"),
    ("-1", "THUMBS_DOWN"),
    ("laugh", "LAUGH"),
    ("hooray", "HOORAY"),
    ("confused", "CONFUSED"),
    ("heart", "HEART"),
    ("rocket", "ROCKET"),
    ("eyes", "EYES"),
];

pub(crate) struct IssueData {
    pub issue: Value,
    pub pr: Option<Value>,
    pub timeline: Vec<Value>,
    pub review_comments: Vec<Value>,
    pub files: Vec<Value>,
    pub commits: Vec<Value>,
    pub check_runs: Value,
    pub status: Value,
    pub extra: Option<PullExtraState>,
}

pub(crate) struct PullExtraState {
    pub node_id: String,
    pub review_decision: String,
    pub subscription: String,
    pub latest_reviews: Vec<Value>,
    pub latest_opinionated_reviews: Vec<Value>,
    /// Logins or team slugs whose review requests carry `asCodeOwner: true`.
    pub code_owners: Vec<String>,
    pub suggested_reviewers: Vec<Value>,
    pub threads: Vec<ThreadState>,
    pub viewed: HashMap<String, String>,
    pub closing_issues: Vec<Value>,
    pub queued: bool,
    pub auto_merge: Option<String>,
    pub archived: bool,
}

pub(crate) struct ThreadState {
    pub id: String,
    pub resolved: bool,
    pub comment_ids: Vec<u64>,
}

impl DemoState {
    fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
    fn next_number(&mut self, repo: &str) -> u64 {
        let n = self.next_number.entry(repo.into()).or_insert(1);
        let cur = *n;
        *n += 1;
        cur
    }
    fn user_for(&self, auth: Option<&str>) -> Option<Value> {
        let tok = auth?.strip_prefix("Bearer ")?;
        // The fake GitHub knows the token, so it's from a new sign-in: always the first user's.
        self.users.get(tok).or_else(|| self.users.get("demo-1")).cloned()
    }
}

pub fn start_on(port: u16) -> FakeGitHub {
    let gh = FakeGitHub::start_on(port);
    install(&gh);
    gh
}

/// With another Copilot than the usual one.
pub fn start_with(port: u16, copilot: Copilot) -> FakeGitHub {
    let gh = FakeGitHub::start_on(port);
    install_with(&gh, copilot);
    gh
}

pub fn install(gh: &FakeGitHub) {
    install_with(gh, Copilot::default());
}

fn install_with(gh: &FakeGitHub, copilot: Copilot) {
    // Whoever asks early waits. A "not found" would keep Oxel from asking again for a minute.
    let delay = std::env::var("DEMO_DELAY")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&ms| ms > 0)
        .map(std::time::Duration::from_millis);
    let content = Arc::new(OnceLock::<(Mutex<DemoState>, Mutex<activity::DemoActivity>)>::new());
    let (ready, base_url) = (content.clone(), gh.url());
    let suggestions = Mutex::new(issue_suggestions::pending());
    gh.on_any_with_headers(move |rec| {
        if let Some(delay) = delay {
            // Sleep outside the DemoState lock so parallel requests from the sync engine stay parallel.
            std::thread::sleep(delay);
        }
        let (state, act) = ready.wait();
        if let Some(answer) = codespaces::handle(state, rec) {
            return Some(answer);
        }
        if let Some(answer) = packages::handle(state, rec) {
            return Some(answer);
        }
        if let Some(answer) = issue_suggestions::graphql(state, &suggestions, rec) {
            return Some((200, Vec::new(), answer));
        }
        if let Some(answer) = changes::handle_paged(state, &base_url, rec) {
            return Some(answer);
        }
        if let Some(answer) = handle_timeline(state, &base_url, rec) {
            return Some(answer);
        }
        handle_request(state, act, rec).map(|(status, val)| (status, Vec::new(), val))
    });
    gh.add_user_with_token(1, "mona-dev", "demo-1");
    gh.add_user_with_token(2, "sam-work", "demo-2");
    // The same people through GitHub's own `gh`.
    gh.add_user_with_token(1, "mona-dev", "fake-gh-mona-dev");
    gh.add_user_with_token(2, "sam-work", "fake-gh-sam-work");
    let mut state = data::build_state();
    repos::add_repos(&mut state);
    merge_queue::seed(&mut state);
    watching::seed(&mut state);
    labels::seed(&mut state);
    settings::fill_all(&mut state);
    files::add_files(&mut state.code.files);
    rich::attach_media(gh, &mut state);
    state.new_releases.base = gh.url();
    code_pages::add_files(&mut state.code.files);
    security::add_files(&mut state.code.files);
    state.agents.copilot = copilot;
    wiki::install(gh, &mut state);
    changes::install(&mut state);
    rich_changes::install(&mut state);
    long::install(&mut state);
    issue_links::install(&mut state);
    inbox::install(&mut state);
    let _ = content.set((Mutex::new(state), Mutex::new(activity::build_activity())));
}

/// Status, headers and body.
type Paged = (u16, Vec<(String, String)>, Value);

/// Pages an issue timeline with `per_page`, `page`, and a `Link` header when more pages remain.
fn handle_timeline(state: &Mutex<DemoState>, base_url: &str, rec: &Recorded) -> Option<Paged> {
    if rec.method != "GET" {
        return None;
    }
    let (base, query) = rec.path.split_once('?').unwrap_or((&rec.path, ""));
    let segs: Vec<&str> = base.trim_matches('/').split('/').filter(|s| !s.is_empty()).collect();
    if walled::refuse(rec, &segs, query).is_some() {
        return None;
    }
    let ["repos", owner, name, "issues", num, "timeline"] = segs.as_slice() else { return None };
    let n: u64 = num.parse().ok()?;
    let st = state.lock().unwrap();
    let _ = st.user_for(rec.authorization.as_deref())?;
    let timeline = &st.issues.get(&(format!("{owner}/{name}"), n))?.timeline;

    let param = |key: &str| {
        query.split('&').find_map(|p| p.strip_prefix(key)?.strip_prefix('=')).and_then(|v| v.parse::<usize>().ok())
    };
    let per_page = param("per_page").unwrap_or(30).clamp(1, 100);
    let page = param("page").unwrap_or(1).max(1);
    let start = (page - 1).saturating_mul(per_page);
    let end = start.saturating_add(per_page).min(timeline.len());
    let slice = if start < timeline.len() { timeline[start..end].to_vec() } else { Vec::new() };

    let mut headers = Vec::new();
    if end < timeline.len() {
        let next = page + 1;
        let last = timeline.len().div_ceil(per_page);
        let link = format!(
            "<{base_url}/repos/{owner}/{name}/issues/{n}/timeline?per_page={per_page}&page={next}>; rel=\"next\", \
             <{base_url}/repos/{owner}/{name}/issues/{n}/timeline?per_page={per_page}&page={last}>; rel=\"last\""
        );
        headers.push(("Link".into(), link));
    }
    Some((200, headers, Value::Array(slice)))
}

fn handle_request(
    state: &Mutex<DemoState>,
    act: &Mutex<activity::DemoActivity>,
    rec: &Recorded,
) -> Option<(u16, Value)> {
    // Check special body triggers before acquiring the state lock so "slow" doesn't block other requests.
    if (rec.method == "POST" || rec.method == "PATCH")
        && let Ok(v) = serde_json::from_str::<Value>(&rec.body)
        && let Some(body) = v.get("body").and_then(Value::as_str)
    {
        if body.contains("fail422") {
            return Some((422, json!({"message": "Validation Failed"})));
        }
        if body.contains("slow") {
            thread::sleep(Duration::from_secs(5));
        }
    }

    let mut st = state.lock().unwrap();
    let mut act = act.lock().unwrap();
    let user = st.user_for(rec.authorization.as_deref())?;
    let (base, query) = rec.path.split_once('?').unwrap_or((&rec.path, ""));
    let segs: Vec<&str> = base.trim_matches('/').split('/').filter(|s| !s.is_empty()).collect();
    if rec.method == "GET" && segs == ["user", "subscriptions"] {
        return Some((200, watching::list(&st, &user, query)));
    }

    if let Some(refusal) = walled::refuse(rec, &segs, query) {
        return Some(refusal);
    }
    if let Some(answer) = orgs::rest(&rec.method, &segs, &user) {
        return Some(answer);
    }
    if let Some(answer) = many::handle(&mut st, &rec.method, &segs, &rec.body) {
        return Some(answer);
    }
    if let Some(answer) = labels::handle(&mut st, rec, &segs, query) {
        return Some(answer);
    }
    if let ("GET", ["users", login]) = (rec.method.as_str(), segs.as_slice())
        && let Some(entry) = st
            .packages
            .iter()
            .find(|entry| entry.package["owner"]["login"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(login)))
    {
        return Some((200, entry.package["owner"].clone()));
    }
    if let Some(answer) = gists::handle(&mut st, &rec.method, &segs, &rec.body, &user) {
        return Some(answer);
    }
    if let Some(answer) = agents::handle(&mut st, rec, &segs, query, &user) {
        return Some(answer);
    }
    let request = (rec.method.as_str(), segs.as_slice(), query, rec.body.as_str());
    if let Some(answer) = automation::handle(&mut st, request) {
        return Some(answer);
    }
    if let Some(answer) = hooks::handle(&mut st, request) {
        return Some(answer);
    }
    if let Some(answer) = properties::handle(&mut st, request) {
        return Some(answer);
    }
    if let Some(answer) = site::handle(&mut st, request) {
        return Some(answer);
    }
    if let Some(answer) = st.actions.handle(rec, &segs, query, &user) {
        return Some(answer);
    }
    if let Some(answer) = starters::handle(&rec.method, &segs, rec.accept.as_deref()) {
        return Some(answer);
    }
    if let Some(answer) = releases::handle(&mut st, &rec.method, &segs, query, &rec.body, &user) {
        return Some(answer);
    }
    if let Some(answer) = activity::handle(&mut st, &mut act, request, &user) {
        return Some(answer);
    }
    if let Some(answer) = settings::handle(&mut st, request, &user) {
        return Some(answer);
    }
    if let Some(answer) = rules::handle(&mut st, request, &user) {
        return Some(answer);
    }
    if let Some(answer) = security::handle(&mut st, request, &user) {
        return Some(answer);
    }
    if let Some(answer) = rich_changes::handle(&st, request, rec.accept.as_deref()) {
        return Some(answer);
    }
    if let Some(answer) = insights::handle(&mut st, request, rec.accept.as_deref()) {
        return Some(answer);
    }
    if let Some(answer) = feed::handle_rest(rec.method.as_str(), &segs) {
        return Some(answer);
    }
    if let Some(answer) = find::handle_rest(rec.method.as_str(), &segs, query) {
        return Some(answer);
    }
    if let Some(answer) = code_pages::handle(&mut st, request) {
        return Some(answer);
    }
    if let Some(answer) = changes::handle(&st, request, rec.accept.as_deref()) {
        return Some(answer);
    }
    if let Some(answer) = files::handle(&mut st, request, rec.accept.as_deref(), &user) {
        return Some(answer);
    }
    if let Some(answer) = repos::handle(&mut st, rec.method.as_str(), &segs, &rec.body) {
        return Some(answer);
    }
    if let Some(answer) = profile::handle_rest(&mut st, rec.method.as_str(), &segs, &rec.body, &user) {
        return Some(answer);
    }
    if let ("GET", ["repos", owner, name]) = (rec.method.as_str(), segs.as_slice()) {
        return security::get_repo(&st, &format!("{owner}/{name}")).map(|(s, mut v)| {
            settings::fill_defaults(&mut v);
            (s, v)
        });
    }
    if let Some(answer) = account::handle(&mut st, rec.method.as_str(), &segs, &rec.body) {
        return Some(answer);
    }
    if let Some(answer) = usage::handle(rec.method.as_str(), &segs, query) {
        return Some(answer);
    }
    if let Some(answer) = stacks::handle(&mut st, rec.method.as_str(), &segs, query, &rec.body) {
        return Some(answer);
    }
    match (rec.method.as_str(), segs.as_slice()) {
        ("GET", ["rate_limit"]) => {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
            Some((
                200,
                json!({"resources": {
                    "core": {"remaining": 4800, "limit": 5000, "reset": now + 1800},
                    "search": {"remaining": 24, "limit": 30, "reset": now + 45},
                    "graphql": {"remaining": 4900, "limit": 5000, "reset": now + 2700}
                }}),
            ))
        }
        ("GET", ["user"]) => Some((200, user)),
        ("GET", ["notifications"]) => {
            let uid = user["id"].as_u64().unwrap_or(1);
            let list = st.notifications.get(&uid).cloned().unwrap_or_default();
            Some((200, Value::Array(list)))
        }
        (method, ["user", "repository_invitations" | "memberships", ..]) => {
            inbox::invitations(&mut st, method, &segs[1..], &user)
        }
        ("PUT", ["notifications"]) => Some(inbox::mark_all(&mut st, &user, None, &rec.body)),
        ("PUT", ["repos", owner, name, "notifications"]) => {
            Some(inbox::mark_all(&mut st, &user, Some(&format!("{owner}/{name}")), &rec.body))
        }
        ("PATCH", ["notifications", "threads", tid]) => {
            let uid = user["id"].as_u64().unwrap_or(1);
            if let Some(list) = st.notifications.get_mut(&uid)
                && let Some(n) = list.iter_mut().find(|n| n["id"].as_str() == Some(*tid))
            {
                n["unread"] = json!(false);
                n["last_read_at"] = json!(data::now_iso());
            }
            Some((205, json!({})))
        }
        ("DELETE", ["notifications", "threads", tid]) => {
            let uid = user["id"].as_u64().unwrap_or(1);
            if let Some(list) = st.notifications.get_mut(&uid) {
                list.retain(|n| n["id"].as_str() != Some(*tid));
            }
            Some((204, json!({})))
        }
        ("PUT", ["notifications", "threads", _, "subscription"]) => {
            Some((200, json!({"subscribed": false, "ignored": true})))
        }
        ("GET", ["search", "issues"]) => Some(handle_search(&st, query)),
        ("POST", ["graphql"]) => pending_review(&mut st, &rec.body, &user)
            .or_else(|| projects::handle_graphql(&mut st, &rec.body, &user))
            .or_else(|| star_lists::handle_graphql(&mut st, &rec.body, &user))
            .or_else(|| profile::handle_graphql(&mut st, &rec.body, &user))
            .or_else(|| files::handle_graphql(&mut st, &rec.body, &user))
            .or_else(|| activity::handle_graphql(&st, &act, &rec.body))
            .or_else(|| insights::handle_graphql(&st, &rec.body))
            .or_else(|| handle_graphql(&mut st, &rec.body, &user)),
        ("GET", ["orgs", org, "issue-types"]) => st.issue_types.get(*org).cloned().map(|v| (200, Value::Array(v))),
        ("GET", ["orgs", org, "teams"]) => completions::teams(org),
        ("GET", ["repos", owner, name]) => {
            let repo = format!("{owner}/{name}");
            st.repos.get(&repo).cloned().map(|v| (200, v))
        }
        ("GET", ["repos", owner, name, "labels"]) => {
            st.labels.get(&format!("{owner}/{name}")).cloned().map(|v| (200, Value::Array(v)))
        }
        ("GET", ["repos", owner, name, "milestones"]) => {
            st.milestones.get(&format!("{owner}/{name}")).cloned().map(|v| (200, Value::Array(v)))
        }
        ("GET", ["repos", owner, name, "assignees" | "collaborators"]) => {
            st.people.get(&format!("{owner}/{name}")).cloned().map(|v| (200, Value::Array(v)))
        }
        ("GET", ["repos", owner, name, "teams"]) => {
            st.teams.get(&format!("{owner}/{name}")).cloned().map(|v| (200, Value::Array(v)))
        }
        ("GET", ["repos", owner, name, "issues"]) => Some((200, list_issues(&st, &format!("{owner}/{name}"), query))),
        ("GET", ["repos", owner, name, "pulls"]) => Some((200, list_pulls(&st, &format!("{owner}/{name}"), query))),
        // `DEMO_PATCH` names a file, to try any patch in a clone.
        ("GET", ["repos", _, _, "pulls", _]) if rec.accept.as_deref().is_some_and(|a| a.contains("github.patch")) => {
            let file = std::env::var_os("DEMO_PATCH").and_then(|file| std::fs::read_to_string(file).ok());
            Some((200, serde_json::Value::String(file.unwrap_or_else(|| SAMPLE_PATCH.into()))))
        }
        ("GET", ["repos", owner, name, "pulls", num]) => {
            let n: u64 = num.parse().ok()?;
            st.issues.get(&(format!("{owner}/{name}"), n)).and_then(|d| d.pr.clone()).map(|v| (200, v))
        }
        ("GET", ["repos", owner, name, "issues", "comments"]) => {
            let repo = format!("{owner}/{name}");
            let of = st.issues.iter().filter(|((r, _), _)| *r == repo).flat_map(|(_, d)| &d.timeline);
            let mut list: Vec<Value> = of.filter(|e| e["event"] == "commented").cloned().collect();
            list.sort_by_key(|c| std::cmp::Reverse(c["created_at"].as_str().unwrap_or_default().to_string()));
            Some((200, Value::Array(list)))
        }
        ("GET", ["repos", owner, name, "issues", num]) => {
            let n: u64 = num.parse().ok()?;
            let at = (format!("{owner}/{name}"), n);
            // GitHub redirects, and the client ends up with this.
            let at = st.issue_links.moved.get(&at).unwrap_or(&at);
            st.issues.get(at).map(|d| (200, d.issue.clone()))
        }
        ("GET", ["repos", owner, name, "issues", num, "artifacts"]) => {
            Some((200, issue_suggestions::documents(owner, name, num)))
        }
        ("GET", ["repos", owner, name, "issues", num, "sub_issues"]) => {
            get_sub_issues(&st, &format!("{owner}/{name}"), num.parse().ok()?)
        }
        ("GET", ["repos", owner, name, "issues", num, "parent"]) => {
            get_parent_issue(&st, &format!("{owner}/{name}"), num.parse().ok()?)
        }
        ("GET", ["repos", owner, name, "pulls", num, "comments"]) => {
            let n: u64 = num.parse().ok()?;
            st.issues.get(&(format!("{owner}/{name}"), n)).map(|d| (200, Value::Array(d.review_comments.clone())))
        }
        // Not GitHub's: a force push while someone reads. See `force_push`.
        ("POST", ["demo", "push", owner, name, num]) => {
            force_push(&mut st, &format!("{owner}/{name}"), num.parse().ok()?)
        }
        ("GET", ["repos", owner, name, "pulls", num, "files"]) => {
            let n: u64 = num.parse().ok()?;
            st.issues.get(&(format!("{owner}/{name}"), n)).map(|d| (200, Value::Array(d.files.clone())))
        }
        ("GET", ["repos", owner, name, "pulls", num, "commits"]) => {
            let n: u64 = num.parse().ok()?;
            st.issues.get(&(format!("{owner}/{name}"), n)).map(|d| (200, Value::Array(d.commits.clone())))
        }
        ("GET", ["repos", owner, name, "commits", sha, "check-runs"]) => {
            let repo = format!("{owner}/{name}");
            let hit = st
                .issues
                .iter()
                .find(|((r, _), d)| r == &repo && d.pr.as_ref().and_then(|p| p["head"]["sha"].as_str()) == Some(*sha));
            Some((200, hit.map_or_else(|| json!({"total_count": 0, "check_runs": []}), |(_, d)| d.check_runs.clone())))
        }
        ("POST", ["repos", owner, name, "check-runs", id, "rerequest"]) => {
            let repo = format!("{owner}/{name}");
            let check_id: u64 = id.parse().ok()?;
            for ((r, _), d) in &mut st.issues {
                if r != &repo {
                    continue;
                }
                if let Some(runs) = d.check_runs["check_runs"].as_array_mut()
                    && let Some(run) = runs.iter_mut().find(|c| c["id"].as_u64() == Some(check_id))
                {
                    run["status"] = json!("queued");
                    run["conclusion"] = Value::Null;
                    run["completed_at"] = Value::Null;
                    return Some((201, json!({})));
                }
            }
            Some((404, json!({"message": "Not Found"})))
        }
        ("GET", ["repos", owner, name, "commits", sha, "status"]) => {
            let repo = format!("{owner}/{name}");
            let hit = st
                .issues
                .iter()
                .find(|((r, _), d)| r == &repo && d.pr.as_ref().and_then(|p| p["head"]["sha"].as_str()) == Some(*sha));
            Some((
                200,
                hit.map_or_else(
                    || json!({"state": "success", "total_count": 0, "statuses": []}),
                    |(_, d)| d.status.clone(),
                ),
            ))
        }
        ("POST", ["repos", owner, name, "issues"]) => {
            create_issue(&mut st, &format!("{owner}/{name}"), &user, &rec.body)
        }
        ("POST", ["repos", owner, name, "pulls"]) => create_pull(&mut st, &format!("{owner}/{name}"), &user, &rec.body),
        ("PUT", ["repos", owner, name, "issues", num, "labels"]) => {
            put_labels(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, &rec.body)
        }
        ("POST", ["repos", owner, name, "issues", num, "assignees"]) => {
            edit_assignees(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, &rec.body, true)
        }
        ("DELETE", ["repos", owner, name, "issues", num, "assignees"]) => {
            edit_assignees(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, &rec.body, false)
        }
        ("POST", ["repos", owner, name, "pulls", num, "requested_reviewers"]) => {
            edit_reviewers(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, &rec.body, true)
        }
        ("DELETE", ["repos", owner, name, "pulls", num, "requested_reviewers"]) => {
            edit_reviewers(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, &rec.body, false)
        }
        ("PUT", ["repos", owner, name, "issues", num, "lock"]) => {
            set_lock(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, &user, true, &rec.body)
        }
        ("DELETE", ["repos", owner, name, "issues", num, "lock"]) => {
            set_lock(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, &user, false, "")
        }
        ("POST", ["repos", owner, name, "issues", num, "sub_issues"]) => {
            add_sub_issue(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, &rec.body)
        }
        ("DELETE", ["repos", owner, name, "issues", num, "sub_issue"]) => {
            remove_sub_issue(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, &rec.body)
        }
        ("PATCH", ["repos", owner, name, "pulls", num]) => {
            patch_pull(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, &rec.body)
        }
        ("PUT", ["repos", owner, name, "pulls", num, "update-branch"]) => {
            update_branch(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, &rec.body)
        }
        ("DELETE", ["repos", owner, name, "git", "refs", "heads", rest @ ..]) => {
            let repo = format!("{owner}/{name}");
            if st.code.delete_branch(&repo, &rest.join("/")) {
                Some((204, json!({})))
            } else {
                Some((404, json!({"message": "Reference does not exist"})))
            }
        }
        ("POST", ["repos", owner, name, "git", "refs"]) => {
            restore_branch(&mut st, &format!("{owner}/{name}"), &rec.body)
        }
        ("POST", ["repos", owner, name, "issues", num, "comments"]) => {
            post_issue_comment(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, &user, &rec.body)
        }
        ("GET", ["repos", owner, name, "issues", "comments", cid]) => {
            rich::issue_comment(&st, &format!("{owner}/{name}"), cid.parse().ok()?)
        }
        (method @ ("GET" | "PATCH"), ["repos", owner, name, "pulls", "comments", cid]) => {
            let body = (method == "PATCH").then_some(rec.body.as_str());
            rich::review_comment(&mut st, &format!("{owner}/{name}"), cid.parse().ok()?, body)
        }
        (method @ ("PUT" | "DELETE"), ["repos", owner, name, "issues", "comments", cid, "pin"]) => comment_tools::pin(
            &mut st,
            &format!("{owner}/{name}"),
            cid.parse().ok()?,
            (method == "PUT").then_some(&user),
        ),
        (method @ ("PUT" | "DELETE"), ["user", "blocks", login]) => {
            comment_tools::block(&mut st, login, method == "PUT")
        }
        ("PATCH", ["repos", owner, name, "issues", "comments", cid]) => {
            patch_issue_comment(&mut st, &format!("{owner}/{name}"), cid.parse().ok()?, &rec.body)
        }
        ("DELETE", ["repos", owner, name, "issues", "comments", cid]) => {
            delete_issue_comment(&mut st, &format!("{owner}/{name}"), cid.parse().ok()?)
        }
        ("POST", ["repos", owner, name, "pulls", num, "reviews"]) => {
            post_review(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, &user, &rec.body)
        }
        ("PUT", ["repos", owner, name, "pulls", num, "reviews", rid, "dismissals"]) => {
            dismiss_review(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, rid.parse().ok()?, &user, &rec.body)
        }
        ("GET", ["repos", owner, name, "pulls", num, "reviews", rid]) => {
            let events = &st.issues.get(&(format!("{owner}/{name}"), num.parse().ok()?))?.timeline;
            let id: u64 = rid.parse().ok()?;
            events.iter().find(|e| e["event"] == "reviewed" && e["id"] == id).map(|e| (200, e.clone()))
        }
        ("PUT", ["repos", owner, name, "pulls", num, "reviews", rid]) => {
            update_review(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, rid.parse().ok()?, &rec.body)
        }
        ("POST", ["repos", owner, name, "pulls", num, "comments"]) => {
            post_review_comment(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, &user, &rec.body)
        }
        ("POST", ["repos", owner, name, "pulls", num, "comments", cid, "replies"]) => post_review_reply(
            &mut st,
            &format!("{owner}/{name}"),
            num.parse().ok()?,
            cid.parse().ok()?,
            &user,
            &rec.body,
        ),
        ("PATCH", ["repos", owner, name, "issues", num]) => {
            patch_issue(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, &user, &rec.body)
        }
        ("PUT", ["repos", owner, name, "pulls", num, "merge"]) => {
            merge_pr(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, &user)
        }
        ("POST", ["repos", owner, name, "issues", num, "reactions"]) => {
            post_issue_reaction(&mut st, &format!("{owner}/{name}"), num.parse().ok()?, &user, &rec.body)
        }
        ("POST", ["repos", owner, name, "issues", "comments", cid, "reactions"]) => {
            post_comment_reaction(&mut st, &format!("{owner}/{name}"), cid.parse().ok()?, false, &user, &rec.body)
        }
        ("POST", ["repos", owner, name, "pulls", "comments", cid, "reactions"]) => {
            post_comment_reaction(&mut st, &format!("{owner}/{name}"), cid.parse().ok()?, true, &user, &rec.body)
        }
        ("GET", ["repos", "froziiik", "Oxel", "releases", tail @ ..]) if tail.is_empty() || tail == ["latest"] => {
            st.update.as_deref().map(|version| {
                let release = json!({"id":1,"tag_name":version,"name":version,"created_at":data::now_iso()});
                (200, if tail.is_empty() { json!([release]) } else { release })
            })
        }
        ("PUT", ["repos", "acme", "rocket", "contents", rest @ ..]) => {
            let path = rest.iter().map(|s| pct_decode_lossy(s)).collect::<Vec<_>>().join("/");
            put_file(&mut st, &path, &user, &rec.body)
        }
        ("GET", ["repos", owner, name, ..]) if repos::code_of(&st, &format!("{owner}/{name}")).is_some() => {
            let mut segs = segs.clone();
            (segs[1], segs[2]) = ("acme", "rocket");
            code::handle_rest(&st.code, &segs, query, rec.accept.as_deref())
        }
        ("GET", _) => code::handle_rest(&st.code, &segs, query, rec.accept.as_deref()),
        _ => None,
    }
}

fn handle_search(st: &DemoState, query: &str) -> (u16, Value) {
    let params = query_map(query);
    let asked = |name: &str| params.get(name).map(String::as_str);
    let q = asked("q").unwrap_or_default();
    let sort = asked("sort");
    let up = asked("order") == Some("asc");
    let hybrid = asked("search_type") == Some("hybrid");
    if hybrid && lists::refused_text(q) {
        return (422, json!({"message": lists::REFUSAL}));
    }
    let size = asked("per_page").and_then(|s| s.parse::<usize>().ok()).unwrap_or(30).clamp(1, 100);
    let page = asked("page").and_then(|s| s.parse::<usize>().ok()).unwrap_or(1);
    if hybrid {
        let (items, no_text_terms) = lists::rest_search_hybrid(st, q);
        let start = page.saturating_sub(1).saturating_mul(size).min(items.len());
        let end = (start + size).min(items.len());
        return (
            200,
            json!({
                "total_count": items.len(),
                "incomplete_results": false,
                "items": items[start..end],
                "search_type": if no_text_terms { "lexical" } else { "hybrid" },
                "lexical_fallback_reason": if no_text_terms { json!(["no_text_terms"]) } else { json!([]) },
            }),
        );
    }
    // The plain search below knows only the kind, the state and the repository.
    let fields = ["label:", "-label:", "no:", "milestone:", "type:", "repo:moonbase/api"];
    let by_field = q.split_whitespace().any(|word| fields.iter().any(|f| word.starts_with(f)));
    let items = if asked("advanced_search") == Some("true") || (by_field && !lists::advanced(q)) {
        lists::rest_search(st, q, sort, up)
    } else if lists::advanced(q) {
        Vec::new()
    } else {
        simple_search(st, q, sort.unwrap_or("updated"), up)
    };
    let start = page.saturating_sub(1).saturating_mul(size).min(items.len());
    let end = (start + size).min(items.len());
    (200, json!({"total_count": items.len(), "incomplete_results": false, "items": items[start..end]}))
}

fn simple_search(st: &DemoState, q: &str, sort: &str, up: bool) -> Vec<Value> {
    let tokens: Vec<&str> = q.split_whitespace().collect();
    let want_pr = tokens.contains(&"is:pr");
    let want_issue = tokens.contains(&"is:issue");
    let want_open = tokens.contains(&"is:open");
    let want_closed = tokens.contains(&"is:closed");
    let want_repo = tokens.iter().find_map(|t| t.strip_prefix("repo:"));
    let terms: Vec<String> = tokens.iter().filter(|t| !t.contains(':')).map(|t| t.to_lowercase()).collect();

    let mut items: Vec<Value> = st
        .issues
        .iter()
        .filter(|((repo, _), d)| {
            let i = &d.issue;
            let is_pr = !i["pull_request"].is_null();
            let state = i["state"].as_str().unwrap_or("");
            let title = i["title"].as_str().unwrap_or("").to_lowercase();
            let body = i["body"].as_str().unwrap_or("").to_lowercase();
            (!want_pr || is_pr)
                && (!want_issue || !is_pr)
                && (!want_open || state == "open")
                && (!want_closed || state == "closed")
                && want_repo.map_or(repo != walled::REPO, |r| r.eq_ignore_ascii_case(repo))
                && terms.iter().all(|t| title.contains(t) || body.contains(t))
        })
        .map(|(_, d)| d.issue.clone())
        .collect();
    items.sort_by(|a, b| {
        let order = match sort {
            "comments" => a["comments"].as_u64().cmp(&b["comments"].as_u64()),
            "created" => a["created_at"].as_str().cmp(&b["created_at"].as_str()),
            _ => a["updated_at"].as_str().cmp(&b["updated_at"].as_str()),
        };
        if up { order } else { order.reverse() }
    });
    items
}

fn pending_review(st: &mut DemoState, body: &str, user: &Value) -> Option<(u16, Value)> {
    let req: Value = serde_json::from_str(body).ok()?;
    reviews::handle(st, req["query"].as_str()?, &req["variables"], user)
}

fn handle_graphql(st: &mut DemoState, body: &str, user: &Value) -> Option<(u16, Value)> {
    let req: Value = serde_json::from_str(body).ok()?;
    let query = req.get("query").and_then(Value::as_str)?;
    let vars = req.get("variables").cloned().unwrap_or_else(|| json!({}));

    if let Some(answer) = orgs::graphql(query, &vars, user) {
        return Some((200, answer));
    }
    if query.contains("query MergeQueue(") {
        return Some((200, merge_queue::answer(st, &vars)));
    }
    if let Some(answer) = comment_tools::graphql(st, query, &vars) {
        return Some(answer);
    }
    if let Some(answer) = cards::handle_graphql(st, query, &vars, user) {
        return Some((200, answer));
    }
    if let Some(answer) = labels::graphql(st, query, &vars) {
        return Some((200, answer));
    }
    if let Some(answer) = task_issue::handle(st, query, &vars, user) {
        return Some(answer);
    }
    if let Some(answer) = issue_links::handle(st, query, &vars) {
        return Some(answer);
    }
    if let Some(answer) = automation::handle_graphql(st, query, &vars) {
        return Some((200, answer));
    }
    if let Some(answer) = rules::handle_graphql(st, query, &vars) {
        return Some((200, answer));
    }
    if let Some(answer) = settings::handle_graphql(st, query, &vars) {
        return Some((200, answer));
    }
    if let Some(answer) = feed::handle_graphql(st, query, &vars) {
        return Some((200, answer));
    }
    if let Some(answer) = find::handle_graphql(st, query, &vars) {
        return Some((200, answer));
    }
    if let Some(answer) = lists::handle_graphql(st, query, &vars) {
        let answer = labels::follow(st, answer);
        return Some((200, answer));
    }
    if let Some(answer) = discussions::handle_graphql(st, query, &vars) {
        return Some((200, answer));
    }
    if let Some(answer) = completions::handle_graphql(st, query, &vars) {
        return Some((200, answer));
    }

    if query.contains("MyReactions") {
        let mut lists = serde_json::Map::new();
        for (i, part) in query.split("nodes(ids: ").skip(1).enumerate() {
            let ids: Vec<String> =
                serde_json::from_str(part.split(']').next().map(|s| format!("{s}]")).as_deref()?).ok()?;
            let node = |id: &String| {
                let groups = REACTIONS.map(|(content, name)| {
                    let own = st.my_reactions.contains(&(id.clone(), content.to_string()));
                    json!({"content": name, "viewerHasReacted": own})
                });
                json!({"id": id, "reactionGroups": groups})
            };
            lists.insert(format!("n{i}"), ids.iter().map(node).collect());
        }
        return Some((200, json!({"data": lists})));
    }
    if query.contains("removeReaction") {
        let id = var_str(&vars, "subjectId").unwrap_or_default();
        let name = var_str(&vars, "content").unwrap_or_default();
        let content = REACTIONS.iter().find(|(_, n)| *n == name)?.0;
        if st.my_reactions.remove(&(id.clone(), content.into())) {
            for d in st.issues.values_mut() {
                let posts = d.review_comments.iter_mut().chain(&mut d.timeline).chain([&mut d.issue]);
                for post in posts.filter(|p| p["node_id"].as_str() == Some(&id)) {
                    dec_u64(&mut post["reactions"][content]);
                    dec_u64(&mut post["reactions"]["total_count"]);
                }
            }
        }
        return Some((200, json!({"data": {"removeReaction": {"clientMutationId": null}}})));
    }
    if query.contains("queuePullRequest") || query.contains("PullRequestAutoMerge") {
        let id = var_str(&vars, "pullRequestId").or_else(|| var_str(&vars, "id")).unwrap_or_default();
        if query.contains("queuePullRequest") {
            merge_queue::change(st, &id, query.contains("enqueue"), vars["input"]["jump"] == true);
            return Some((200, json!({"data":{}})));
        }
        let ex = st.issues.values_mut().filter_map(|d| d.extra.as_mut()).find(|ex| ex.node_id == id)?;
        match () {
            _ if query.contains("enable") => {
                ex.auto_merge = Some(var_str(&vars, "mergeMethod").unwrap_or_else(|| "MERGE".into()));
            }
            _ => ex.auto_merge = None,
        }
        return Some((200, json!({"data": {}})));
    }
    if query.contains("PullExtra") {
        let owner = vars["owner"].as_str().unwrap_or("");
        let name = vars["name"].as_str().unwrap_or("");
        let num = vars["number"].as_u64().unwrap_or(0);
        return Some((200, pull_extra_reply(st, &format!("{owner}/{name}"), num)));
    }
    if query.contains("issueOrPullRequest") {
        return Some((200, inbox_graphql_reply(st, query, &vars)));
    }
    if query.contains("resolveReviewThread") || query.contains("unresolveReviewThread") {
        let resolve = !query.contains("unresolveReviewThread");
        let tid = var_str(&vars, "threadId").or_else(|| var_str(&vars, "id")).unwrap_or_default();
        for d in st.issues.values_mut() {
            if let Some(ex) = &mut d.extra
                && let Some(t) = ex.threads.iter_mut().find(|t| t.id == tid)
            {
                t.resolved = resolve;
            }
        }
        let key = if resolve { "resolveReviewThread" } else { "unresolveReviewThread" };
        return Some((200, json!({"data": {key: {"thread": {"id": tid, "isResolved": resolve}}}})));
    }
    if query.contains("markFileAsViewed") || query.contains("unmarkFileAsViewed") {
        let viewed = !query.contains("unmarkFileAsViewed");
        let pr_id = var_str(&vars, "pullRequestId").or_else(|| var_str(&vars, "id")).unwrap_or_default();
        let path = var_str(&vars, "path").unwrap_or_default();
        let state_str = if viewed { "VIEWED" } else { "UNVIEWED" };
        for d in st.issues.values_mut() {
            if let Some(ex) = &mut d.extra
                && (pr_id.is_empty() || ex.node_id == pr_id)
            {
                ex.viewed.insert(path.clone(), state_str.into());
            }
        }
        let key = if viewed { "markFileAsViewed" } else { "unmarkFileAsViewed" };
        return Some((200, json!({"data": {key: {"pullRequest": {"id": pr_id}}}})));
    }
    if query.contains("markPullRequestReadyForReview") || query.contains("convertPullRequestToDraft") {
        let draft = query.contains("convertPullRequestToDraft");
        let pr_id = var_str(&vars, "pullRequestId").or_else(|| var_str(&vars, "id")).unwrap_or_default();
        for d in st.issues.values_mut() {
            if d.extra.as_ref().is_some_and(|e| e.node_id == pr_id) {
                d.issue["draft"] = json!(draft);
                if let Some(pr) = &mut d.pr {
                    pr["draft"] = json!(draft);
                }
            }
        }
        let key = if draft { "convertPullRequestToDraft" } else { "markPullRequestReadyForReview" };
        return Some((200, json!({"data": {key: {"pullRequest": {"id": pr_id, "isDraft": draft}}}})));
    }
    if query.contains("updatePullRequestBranch") {
        let pr_id = var_str(&vars, "pullRequestId").unwrap_or_default();
        let expected = var_str(&vars, "expectedHeadOid");
        let next_id = st.next_id();
        let Some(d) = st.issues.values_mut().find(|d| {
            d.extra.as_ref().is_some_and(|e| e.node_id == pr_id)
                || d.pr.as_ref().and_then(|p| p["node_id"].as_str()) == Some(pr_id.as_str())
        }) else {
            return Some((
                200,
                json!({"data": null, "errors": [{"type": "NOT_FOUND", "message": "Pull request not found"}]}),
            ));
        };
        let Some(pr) = d.pr.as_mut() else {
            return Some((
                200,
                json!({"data": null, "errors": [{"type": "NOT_FOUND", "message": "Pull request not found"}]}),
            ));
        };
        if let Some(exp) = expected
            && pr["head"]["sha"].as_str() != Some(exp.as_str())
        {
            return Some((200, json!({"data": null, "errors": [{"message": "expected head oid does not match"}]})));
        }
        pr["head"]["sha"] = json!(format!("rebased{next_id:033}"));
        return Some((200, json!({"data": {"updatePullRequestBranch": {"pullRequest": {"id": pr_id}}}})));
    }
    if query.contains("archivePullRequest") || query.contains("unarchivePullRequest") {
        let unarchive = query.contains("unarchivePullRequest");
        let pr_id = var_str(&vars, "pullRequestId").unwrap_or_default();
        let Some(d) = st.issues.values_mut().find(|d| {
            d.extra.as_ref().is_some_and(|e| e.node_id == pr_id)
                || d.pr.as_ref().and_then(|p| p["node_id"].as_str()) == Some(pr_id.as_str())
        }) else {
            return Some((
                200,
                json!({"data": null, "errors": [{"type": "NOT_FOUND", "message": "Pull request not found"}]}),
            ));
        };
        if let Some(ex) = &mut d.extra {
            ex.archived = !unarchive;
        }
        if !unarchive {
            if let Some(pr) = &mut d.pr
                && pr["state"] == "open"
            {
                pr["state"] = json!("closed");
            }
            if d.issue["state"] == "open" {
                d.issue["state"] = json!("closed");
            }
        }
        let key = if unarchive { "unarchivePullRequest" } else { "archivePullRequest" };
        return Some((200, json!({"data": {key: {"clientMutationId": null}}})));
    }
    if query.contains("revertPullRequest") {
        return Some(revert_pull_request(st, &vars, user));
    }
    if query.contains("RepoTemplates") {
        let owner = vars["owner"].as_str().unwrap_or("");
        let name = vars["name"].as_str().unwrap_or("");
        let repo = format!("{owner}/{name}");
        let mut body = st.templates.get(&repo).cloned().unwrap_or(Value::Null);
        if let (Some(obj), Some(r)) = (body.as_object_mut(), st.repos.get(&repo)) {
            obj.insert("hasIssuesEnabled".into(), json!(r["has_issues"].as_bool().unwrap_or(true)));
        }
        return Some((200, json!({"data": {"repository": body}})));
    }
    if query.contains("updateSubscription") {
        let id = var_str(&vars, "subscribableId").unwrap_or_default();
        if let Some(number) = id.strip_prefix("list-").and_then(|n| n.parse().ok()) {
            return many::subscribe(st, number, &vars);
        }
        let state = var_str(&vars, "state").unwrap_or_else(|| "SUBSCRIBED".into());
        for d in st.issues.values_mut() {
            if let Some(ex) = &mut d.extra
                && ex.node_id == id
            {
                ex.subscription = state.clone();
            }
        }
        return Some((200, json!({"data": {"updateSubscription": {"clientMutationId": null}}})));
    }
    if query.contains("pinIssue") || query.contains("unpinIssue") {
        let pin = !query.contains("unpinIssue");
        let id = var_str(&vars, "issueId").unwrap_or_default();
        for d in st.issues.values_mut() {
            if d.issue["node_id"].as_str() == Some(id.as_str()) {
                d.issue["pinned"] = json!(pin);
            }
        }
        let key = if pin { "pinIssue" } else { "unpinIssue" };
        return Some((200, json!({"data": {key: {"clientMutationId": null}}})));
    }
    if query.contains("createCommitOnBranch") {
        return create_commit_on_branch(st, &vars, user);
    }
    code::handle_graphql(&st.code, query, &vars)
}

fn pull_extra_reply(st: &DemoState, repo: &str, num: u64) -> Value {
    let Some(d) = st.issues.get(&(repo.into(), num)) else {
        return json!({"data": {"repository": null}});
    };
    let Some(pr) = &d.pr else {
        return json!({"data": {"repository": null}});
    };
    let Some(ex) = &d.extra else {
        return json!({"data": {"repository": null}});
    };
    // The website has a merge queue. Asking to merge when ready makes it ready there.
    let queue = repo == "acme/website";
    let state = match (queue, &ex.auto_merge) {
        (true, None) => "BLOCKED",
        (true, Some(_)) => "CLEAN",
        _ => "UNSTABLE",
    };
    let threads: Vec<Value> = ex
        .threads
        .iter()
        .map(|t| {
            let comments: Vec<Value> = t.comment_ids.iter().map(|id| json!({"databaseId": id})).collect();
            let outdated = t.comment_ids.first().is_some_and(|cid| {
                d.review_comments.iter().any(|c| {
                    c["id"].as_u64() == Some(*cid) && c["line"].is_null() && c["subject_type"].as_str() != Some("file")
                })
            });
            json!({
                "id": t.id, "isResolved": t.resolved, "isOutdated": outdated,
                "viewerCanResolve": true, "viewerCanUnresolve": true, "viewerCanReply": true,
                "comments": {"nodes": comments},
            })
        })
        .collect();
    let files: Vec<Value> = d
        .files
        .iter()
        .filter_map(|f| f["filename"].as_str())
        .map(|p| {
            let v = ex.viewed.get(p).map(String::as_str).unwrap_or("UNVIEWED");
            json!({"path": p, "viewerViewedState": v})
        })
        .collect();
    let last = d.commits.len().saturating_sub(1);
    let commits = d.commits.iter().enumerate().map(|(i, c)| {
        let state = if i == last { "FAILURE" } else { "SUCCESS" };
        let user = &c["author"];
        json!({"commit": {
            "oid": c["sha"], "statusCheckRollup": {"state": state},
            "author": {"user": {"login": user["login"], "avatarUrl": user["avatar_url"], "databaseId": user["id"]}},
        }})
    });
    let commits: Vec<Value> = commits.collect();
    let mut review_requests: Vec<Value> = pr["requested_reviewers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|u| u["login"].as_str())
        .map(|login| {
            json!({
                "asCodeOwner": ex.code_owners.iter().any(|c| c == login),
                "requestedReviewer": {"__typename": "User", "login": login},
            })
        })
        .collect();
    review_requests.extend(
        pr["requested_teams"].as_array().into_iter().flatten().filter_map(|t| t["slug"].as_str()).map(|slug| {
            json!({
                "asCodeOwner": ex.code_owners.iter().any(|c| c == slug),
                "requestedReviewer": {"__typename": "Team", "slug": slug},
            })
        }),
    );
    json!({
        "data": {
            "repository": {
                "viewerPermission": "WRITE",
                "mergeCommitAllowed": true,
                "squashMergeAllowed": true,
                "rebaseMergeAllowed": true,
                "autoMergeAllowed": true,
                "viewerDefaultMergeMethod": "SQUASH",
                "pullRequest": {
                    "id": ex.node_id,
                    "headRefOid": pr["head"]["sha"],
                    "squashTitle": "Combine the changes",
                    "squashBody": "Suggested by the repository",
                    "mergeable": "MERGEABLE",
                    "mergeStateStatus": state,
                    "reviewDecision": ex.review_decision,
                    "isMergeQueueEnabled": queue,
                    "isInMergeQueue": ex.queued,
                    "mergeQueueEntry": st.queue.iter().position(|(n,_)|*n==num && queue).map(|i| json!({"position": i+1, "estimatedTimeToMerge": (i+1)*360})),
                    "viewerCanMergeAsAdmin": state == "BLOCKED",
                    "isDraft": pr["draft"],
                    "isArchived": ex.archived,
                    "viewerCanUpdate": true,
                    "viewerCanApplySuggestion": true,
                    "viewerDidAuthor": pr["user"]["login"].as_str() == Some("mona-dev"),
                    "viewerCanEnableAutoMerge": true,
                    "viewerCanDisableAutoMerge": ex.auto_merge.is_some(),
                    "viewerSubscription": ex.subscription,
                    "viewerCanReact": true,
                    "autoMergeRequest": ex.auto_merge.as_ref().map(|m| json!({"mergeMethod": m, "enabledBy": null})),
                    "latestReviews": {"nodes": ex.latest_reviews},
                    "latestOpinionatedReviews": {"nodes": ex.latest_opinionated_reviews},
                    "reviewRequests": {"nodes": review_requests},
                    "suggestedReviewers": ex.suggested_reviewers,
                    "reviewThreads": {"nodes": threads},
                    "pending": {"nodes": st.pending.get(&(repo.to_string(), num)).into_iter().collect::<Vec<_>>()},
                    "files": {"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": files},
                    "closingIssuesReferences": {"nodes": ex.closing_issues},
                    "commits": {"nodes": commits},
                    "stack": stacks::graphql_stack(st, repo, num),
                }
            }
        }
    })
}

fn inbox_graphql_reply(st: &DemoState, query: &str, vars: &Value) -> Value {
    let mut out = serde_json::Map::new();
    let mut rest = query;
    while let Some(pos) = rest.find("issueOrPullRequest(number:") {
        let prefix = &rest[..pos];
        let alias = prefix
            .rfind(":repository(")
            .and_then(|i| prefix[..i].rsplit(|c: char| !c.is_ascii_alphanumeric()).next())
            .map(str::to_string);
        let after = &rest[pos + "issueOrPullRequest(number:".len()..];
        let num_str: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let (Some(alias), Ok(num)) = (alias, num_str.parse::<u64>()) {
            let idx = alias.trim_start_matches('r');
            let owner = vars[format!("o{idx}")].as_str().unwrap_or("");
            let name = vars[format!("n{idx}")].as_str().unwrap_or("");
            let repo = format!("{owner}/{name}");
            let item = lookup_inbox_item(st, &repo, num);
            out.insert(alias, json!({"item": item}));
        }
        rest = after;
    }
    json!({"data": Value::Object(out)})
}

fn lookup_inbox_item(st: &DemoState, repo: &str, num: u64) -> Value {
    if let Some(d) = st.issues.get(&(repo.into(), num)) {
        if let Some(pr) = &d.pr {
            let state = if pr["merged"] == true {
                "MERGED"
            } else if pr["state"] == "closed" {
                "CLOSED"
            } else {
                "OPEN"
            };
            return json!({
                "__typename": "PullRequest",
                "title": pr["title"],
                "state": state,
                "isDraft": pr["draft"],
                "updatedAt": pr["updated_at"],
                "author": {"login": pr["user"]["login"]},
            });
        }
        let state = if d.issue["state"] == "closed" { "CLOSED" } else { "OPEN" };
        let reason = d.issue["state_reason"].as_str().map(|s| s.to_ascii_uppercase());
        return json!({
            "__typename": "Issue",
            "title": d.issue["title"],
            "state": state,
            "stateReason": reason,
            "updatedAt": d.issue["updated_at"],
            "author": {"login": d.issue["user"]["login"]},
        });
    }
    st.inbox_items.get(&(repo.into(), num)).cloned().unwrap_or(Value::Null)
}

fn post_issue_comment(st: &mut DemoState, repo: &str, num: u64, user: &Value, body: &str) -> Option<(u16, Value)> {
    let payload: Value = serde_json::from_str(body).ok()?;
    let text = payload["body"].as_str()?.to_string();
    let id = st.next_id();
    let now = data::now_iso();
    let html = to_html(&text);
    let comment = json!({
        "event": "commented", "id": id, "node_id": format!("IC_{id}"),
        "actor": user, "user": user, "body": text, "body_html": html,
        "created_at": now, "updated_at": now,
        "html_url": format!("https://github.com/{repo}/issues/{num}#issuecomment-{id}"),
        "author_association": "MEMBER", "reactions": data::empty_reactions(),
    });
    let d = st.issues.get_mut(&(repo.into(), num))?;
    d.timeline.push(comment.clone());
    bump_u64(&mut d.issue["comments"], 1);
    d.issue["updated_at"] = json!(now);
    if let Some(pr) = &mut d.pr {
        bump_u64(&mut pr["comments"], 1);
        pr["updated_at"] = json!(now);
    }
    Some((201, comment))
}

fn patch_issue_comment(st: &mut DemoState, repo: &str, cid: u64, body: &str) -> Option<(u16, Value)> {
    let payload: Value = serde_json::from_str(body).ok()?;
    let text = payload["body"].as_str()?.to_string();
    let html = to_html(&text);
    let now = data::now_iso();
    for ((r, _), d) in &mut st.issues {
        if r == repo
            && let Some(ev) = d.timeline.iter_mut().find(|e| e["event"] == "commented" && e["id"].as_u64() == Some(cid))
        {
            ev["body"] = json!(text);
            ev["body_html"] = json!(html);
            ev["updated_at"] = json!(now);
            return Some((200, ev.clone()));
        }
    }
    None
}

fn delete_issue_comment(st: &mut DemoState, repo: &str, cid: u64) -> Option<(u16, Value)> {
    for ((r, _), d) in &mut st.issues {
        if r == repo {
            let before = d.timeline.len();
            d.timeline.retain(|e| !(e["event"] == "commented" && e["id"].as_u64() == Some(cid)));
            if d.timeline.len() < before {
                dec_u64(&mut d.issue["comments"]);
                if let Some(pr) = &mut d.pr {
                    dec_u64(&mut pr["comments"]);
                }
                return Some((204, json!({})));
            }
        }
    }
    None
}

/// Gives a pull request a new head, on which everything in its first changed file stands three lines lower.
fn force_push(st: &mut DemoState, repo: &str, num: u64) -> Option<(u16, Value)> {
    const DOWN: u64 = 3;
    let id = st.next_id();
    let d = st.issues.get_mut(&(repo.into(), num))?;
    let pr = d.pr.as_mut()?;
    let old = pr["head"]["sha"].as_str()?.to_string();
    let new = format!("{id:040x}");
    pr["head"]["sha"] = json!(new);
    for item in d.files.iter_mut().chain(d.commits.iter_mut()) {
        *item = serde_json::from_str(&item.to_string().replace(&old, &new)).ok()?;
    }
    let file = d.files.iter_mut().find(|f| f["status"] == "modified" && f["patch"].is_string())?;
    let lower = |line: &str| {
        let moved = line.strip_prefix("@@ ").and_then(|rest| {
            let (before, after) = rest.split_once('+')?;
            let digits = after.find(|c: char| !c.is_ascii_digit())?;
            let start: u64 = after[..digits].parse().ok()?;
            Some(format!("@@ {before}+{}{}", start + DOWN, &after[digits..]))
        });
        moved.unwrap_or_else(|| line.to_string())
    };
    let patch: Vec<String> = file["patch"].as_str()?.split('\n').map(lower).collect();
    file["patch"] = json!(patch.join("\n"));
    let path = file["filename"].clone();
    for comment in d.review_comments.iter_mut().filter(|c| c["path"] == path && c["side"] == "RIGHT") {
        if let Some(line) = comment["line"].as_u64() {
            comment["line"] = json!(line + DOWN);
        }
    }
    Some((200, json!({ "before": old, "after": new })))
}

fn post_review(st: &mut DemoState, repo: &str, num: u64, user: &Value, body: &str) -> Option<(u16, Value)> {
    if st.pending.contains_key(&(repo.into(), num)) {
        let message = "User can only have one pending review per pull request";
        return Some((422, json!({ "message": message })));
    }
    let asked: Value = serde_json::from_str(body).unwrap_or_default();
    // GitHub's documentation of reviews has no comments on whole files.
    if asked["comments"].as_array().is_some_and(|all| all.iter().any(|c| c["line"].is_null())) {
        return Some((422, json!({"message": "Unprocessable Entity"})));
    }
    submit(st, repo, num, user, &asked)
}

/// Makes a review with its comments, among them ones on files and answers to threads.
fn submit(st: &mut DemoState, repo: &str, num: u64, user: &Value, payload: &Value) -> Option<(u16, Value)> {
    let event = payload["event"].as_str().unwrap_or("COMMENT");
    let text = payload["body"].as_str().unwrap_or("");
    let state = match event {
        "APPROVE" => "approved",
        "REQUEST_CHANGES" => "changes_requested",
        _ => "commented",
    };
    let gql_state = match event {
        "APPROVE" => "APPROVED",
        "REQUEST_CHANGES" => "CHANGES_REQUESTED",
        _ => "COMMENTED",
    };
    let review_id = st.next_id();
    let now = data::now_iso();
    let html = if text.is_empty() { String::new() } else { to_html(text) };
    let pr = st.issues.get_mut(&(repo.into(), num))?.pr.as_mut()?;
    let head_sha = pr["head"]["sha"].as_str().unwrap_or("").to_string();
    // A review answers the request for it.
    if let Some(asked) = pr["requested_reviewers"].as_array_mut() {
        asked.retain(|u| u["login"] != user["login"]);
    }
    let review = json!({
        "event": "reviewed", "id": review_id, "node_id": format!("PRR_{review_id}"),
        "user": user, "actor": user, "state": state, "body": text, "body_html": html,
        "submitted_at": now, "created_at": now, "commit_id": head_sha,
        "html_url": format!("https://github.com/{repo}/pull/{num}#pullrequestreview-{review_id}"),
        "author_association": "MEMBER",
    });

    let mut new_comments = Vec::new();
    let mut new_threads = Vec::new();
    let mut replies = Vec::new();
    if let Some(arr) = payload["comments"].as_array() {
        for c in arr {
            let cid = st.next_id();
            let cbody = c["body"].as_str().unwrap_or("");
            let root = c["in_reply_to_id"].as_u64();
            let of_root = |d: &IssueData| d.review_comments.iter().find(|c| c["id"].as_u64() == root).cloned();
            let at = root.and_then(|_| of_root(st.issues.get(&(repo.into(), num))?));
            // An answer is about what its thread is about.
            let place = at.as_ref().unwrap_or(c);
            let path = place["path"].as_str().unwrap_or("");
            let line = place["line"].as_u64();
            let side = place["side"].as_str().unwrap_or("RIGHT");
            let start = place["start_line"].as_u64();
            let about = if c["whole"] == true { "file" } else { "line" };
            new_comments.push(json!({
                "id": cid, "node_id": format!("PRRC_{cid}"),
                "pull_request_review_id": review_id, "in_reply_to_id": root, "start_line": start,
                "user": user, "body": cbody, "body_html": to_html(cbody),
                "path": path, "line": line, "original_line": line, "side": side,
                "diff_hunk": "", "commit_id": head_sha, "original_commit_id": head_sha,
                "created_at": now, "updated_at": now,
                "html_url": format!("https://github.com/{repo}/pull/{num}#discussion_r{cid}"),
                "author_association": "MEMBER", "reactions": data::empty_reactions(), "subject_type": about,
            }));
            match root {
                Some(root) => replies.push((root, cid)),
                None => {
                    new_threads.push(ThreadState { id: format!("PRRT_{cid}"), resolved: false, comment_ids: vec![cid] })
                }
            }
        }
    }

    let d = st.issues.get_mut(&(repo.into(), num))?;
    d.timeline.push(review.clone());
    let added = new_comments.len() as u64;
    d.review_comments.extend(new_comments);
    if let Some(pr) = &mut d.pr {
        bump_u64(&mut pr["review_comments"], added);
    }
    if let Some(ex) = &mut d.extra {
        let login = user["login"].as_str().unwrap_or("");
        let entry = json!({"databaseId": review_id, "state": gql_state, "author": {"login": login, "avatarUrl": ""}});
        ex.latest_reviews.retain(|r| r["author"]["login"].as_str() != Some(login));
        ex.latest_reviews.push(entry.clone());
        if matches!(gql_state, "APPROVED" | "CHANGES_REQUESTED") {
            ex.review_decision = gql_state.into();
            ex.latest_opinionated_reviews.retain(|r| r["author"]["login"].as_str() != Some(login));
            ex.latest_opinionated_reviews.push(entry);
        }
        ex.threads.extend(new_threads);
        for (root, id) in replies {
            if let Some(thread) = ex.threads.iter_mut().find(|t| t.comment_ids.first() == Some(&root)) {
                thread.comment_ids.push(id);
            }
        }
    }
    Some((200, review))
}

fn dismiss_review(
    st: &mut DemoState,
    repo: &str,
    num: u64,
    rid: u64,
    user: &Value,
    body: &str,
) -> Option<(u16, Value)> {
    let payload: Value = serde_json::from_str(body).unwrap_or_default();
    let message = payload["message"].as_str().unwrap_or("").trim();
    if message.is_empty() {
        return Some((422, json!({"message": "Validation Failed: message can't be blank"})));
    }
    let key = (repo.into(), num);
    let d = st.issues.get_mut(&key)?;
    let Some(review) = d.timeline.iter_mut().find(|e| e["event"] == "reviewed" && e["id"].as_u64() == Some(rid)) else {
        return Some((422, json!({"message": "Review cannot be dismissed"})));
    };
    let old_state = review["state"].as_str().unwrap_or("").to_string();
    if !matches!(old_state.as_str(), "approved" | "changes_requested") {
        return Some((422, json!({"message": "Review cannot be dismissed"})));
    }
    review["state"] = json!("dismissed");
    let updated = review.clone();
    let event_id = st.next_id();
    let now = data::now_iso();
    let d = st.issues.get_mut(&key)?;
    d.timeline.push(json!({
        "event": "review_dismissed", "id": event_id, "actor": user, "created_at": now,
        "dismissed_review": {"state": old_state, "review_id": rid, "dismissal_message": message},
    }));
    if let Some(ex) = &mut d.extra {
        for list in [&mut ex.latest_reviews, &mut ex.latest_opinionated_reviews] {
            for r in list.iter_mut().filter(|r| r["databaseId"].as_u64() == Some(rid)) {
                r["state"] = json!("DISMISSED");
            }
        }
        if ex.review_decision == "CHANGES_REQUESTED"
            && !ex.latest_opinionated_reviews.iter().any(|r| r["state"] == "CHANGES_REQUESTED")
        {
            ex.review_decision = "REVIEW_REQUIRED".into();
        }
    }
    Some((200, updated))
}

fn update_review(st: &mut DemoState, repo: &str, num: u64, rid: u64, body: &str) -> Option<(u16, Value)> {
    let payload: Value = serde_json::from_str(body).ok()?;
    let text = payload["body"].as_str()?;
    let html = if text.is_empty() { String::new() } else { to_html(text) };
    let d = st.issues.get_mut(&(repo.into(), num))?;
    let review = d.timeline.iter_mut().find(|e| e["event"] == "reviewed" && e["id"].as_u64() == Some(rid))?;
    review["body"] = json!(text);
    review["body_html"] = json!(html);
    Some((200, review.clone()))
}

fn post_review_comment(st: &mut DemoState, repo: &str, num: u64, user: &Value, body: &str) -> Option<(u16, Value)> {
    let payload: Value = serde_json::from_str(body).ok()?;
    let text = payload["body"].as_str()?.to_string();
    let path = payload["path"].as_str()?.to_string();
    let is_file = payload["subject_type"].as_str() == Some("file");
    let subject_type = if is_file { "file" } else { "line" };
    let line = if is_file { None } else { payload["line"].as_u64() };
    let side = if is_file { Value::Null } else { json!(payload["side"].as_str().unwrap_or("RIGHT")) };
    let cid = st.next_id();
    let now = data::now_iso();
    let d = st.issues.get_mut(&(repo.into(), num))?;
    let head_sha = d.pr.as_ref().and_then(|p| p["head"]["sha"].as_str()).unwrap_or("").to_string();
    let commit_id = payload["commit_id"].as_str().unwrap_or(&head_sha).to_string();
    let comment = json!({
        "id": cid, "node_id": format!("PRRC_{cid}"),
        "pull_request_review_id": null, "in_reply_to_id": null,
        "user": user, "body": text, "body_html": to_html(&text),
        "path": path, "line": line, "original_line": line, "side": side,
        "diff_hunk": "", "commit_id": commit_id, "original_commit_id": commit_id,
        "created_at": now, "updated_at": now,
        "html_url": format!("https://github.com/{repo}/pull/{num}#discussion_r{cid}"),
        "author_association": "MEMBER", "reactions": data::empty_reactions(), "subject_type": subject_type,
    });
    d.review_comments.push(comment.clone());
    if let Some(pr) = &mut d.pr {
        bump_u64(&mut pr["review_comments"], 1);
    }
    if let Some(ex) = &mut d.extra {
        ex.threads.push(ThreadState { id: format!("PRRT_{cid}"), resolved: false, comment_ids: vec![cid] });
    }
    Some((201, comment))
}

fn post_review_reply(
    st: &mut DemoState,
    repo: &str,
    num: u64,
    parent_id: u64,
    user: &Value,
    body: &str,
) -> Option<(u16, Value)> {
    let payload: Value = serde_json::from_str(body).ok()?;
    let text = payload["body"].as_str()?.to_string();
    let cid = st.next_id();
    let now = data::now_iso();
    let d = st.issues.get_mut(&(repo.into(), num))?;
    let parent = d.review_comments.iter().find(|c| c["id"].as_u64() == Some(parent_id))?.clone();
    let root_id = parent["in_reply_to_id"].as_u64().unwrap_or(parent_id);
    let reply = json!({
        "id": cid, "node_id": format!("PRRC_{cid}"),
        "pull_request_review_id": parent["pull_request_review_id"],
        "in_reply_to_id": root_id,
        "user": user, "body": text, "body_html": to_html(&text),
        "path": parent["path"], "line": parent["line"], "original_line": parent["original_line"],
        "side": parent["side"], "diff_hunk": parent["diff_hunk"],
        "commit_id": parent["commit_id"], "original_commit_id": parent["original_commit_id"],
        "created_at": now, "updated_at": now,
        "html_url": format!("https://github.com/{repo}/pull/{num}#discussion_r{cid}"),
        "author_association": "MEMBER", "reactions": data::empty_reactions(),
        "subject_type": parent.get("subject_type").filter(|v| !v.is_null()).cloned().unwrap_or_else(|| json!("line")),
    });
    d.review_comments.push(reply.clone());
    if let Some(pr) = &mut d.pr {
        bump_u64(&mut pr["review_comments"], 1);
    }
    if let Some(ex) = &mut d.extra
        && let Some(t) = ex.threads.iter_mut().find(|t| t.comment_ids.contains(&root_id))
    {
        t.comment_ids.push(cid);
    }
    Some((201, reply))
}

fn patch_issue(st: &mut DemoState, repo: &str, num: u64, user: &Value, body: &str) -> Option<(u16, Value)> {
    let payload: Value = serde_json::from_str(body).ok()?;
    let now = data::now_iso();
    let ev_id = st.next_id();
    let milestone_val = payload.get("milestone").map(|m| match m.as_u64() {
        Some(n) => st
            .milestones
            .get(repo)
            .and_then(|list| list.iter().find(|ms| ms["number"].as_u64() == Some(n)))
            .cloned()
            .unwrap_or_else(|| json!({"number": n, "title": format!("v{n}"), "state": "open"})),
        None => Value::Null,
    });
    let type_val = payload.get("type").map(|t| match t.as_str() {
        Some(name) => {
            let org = repo.split_once('/').map_or(repo, |(o, _)| o);
            let color = st
                .issue_types
                .get(org)
                .and_then(|list| {
                    list.iter().find(|it| it["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))
                })
                .and_then(|it| it["color"].clone().as_str().map(String::from));
            json!({"name": name, "color": color})
        }
        None => Value::Null,
    });
    let d = st.issues.get_mut(&(repo.into(), num))?;
    if let Some(title) = payload.get("title").and_then(Value::as_str) {
        let old = d.issue["title"].as_str().unwrap_or("").to_string();
        d.issue["title"] = json!(title);
        if let Some(pr) = &mut d.pr {
            pr["title"] = json!(title);
        }
        d.timeline.push(json!({"event": "renamed", "id": ev_id, "actor": user, "rename": {"from": old, "to": title}, "created_at": now}));
    }
    if let Some(text) = payload.get("body").and_then(Value::as_str) {
        let html = to_html(text);
        d.issue["body"] = json!(text);
        d.issue["body_html"] = json!(html);
        if let Some(pr) = &mut d.pr {
            pr["body"] = json!(text);
            pr["body_html"] = json!(html);
        }
    }
    if let Some(ms) = milestone_val {
        d.issue["milestone"] = ms.clone();
        if let Some(pr) = &mut d.pr {
            pr["milestone"] = ms;
        }
    }
    if let Some(kind) = type_val {
        d.issue["type"] = kind;
    }
    if let Some(state) = payload.get("state").and_then(Value::as_str) {
        d.issue["state"] = json!(state);
        if state == "closed" {
            d.issue["closed_at"] = json!(now);
            d.issue["closed_by"] = user.clone();
        } else {
            d.issue["closed_at"] = Value::Null;
            d.issue["closed_by"] = Value::Null;
        }
        if let Some(pr) = &mut d.pr {
            pr["state"] = json!(state);
            pr["closed_at"] = d.issue["closed_at"].clone();
        }
        let ev_name = if state == "closed" { "closed" } else { "reopened" };
        d.timeline.push(json!({"event": ev_name, "id": ev_id, "actor": user, "state_reason": payload.get("state_reason"), "created_at": now}));
    }
    if let Some(reason) = payload.get("state_reason") {
        d.issue["state_reason"] = reason.clone();
    }
    d.issue["updated_at"] = json!(now);
    Some((200, d.issue.clone()))
}

fn list_issues(st: &DemoState, repo: &str, query: &str) -> Value {
    let params = query_map(query);
    let state_filter = params.get("state").map(String::as_str).unwrap_or("open");
    let creator_filter = params.get("creator").map(String::as_str);
    let mut items: Vec<Value> = st
        .issues
        .iter()
        .filter(|((r, _), d)| {
            r == repo
                && (state_filter == "all" || d.issue["state"].as_str() == Some(state_filter))
                && creator_filter
                    .is_none_or(|c| d.issue["user"]["login"].as_str().is_some_and(|l| l.eq_ignore_ascii_case(c)))
        })
        .map(|(_, d)| d.issue.clone())
        .collect();
    items.sort_by(|a, b| b["created_at"].as_str().cmp(&a["created_at"].as_str()));
    Value::Array(items)
}

fn list_pulls(st: &DemoState, repo: &str, query: &str) -> Value {
    let params = query_map(query);
    let state_filter = params.get("state").map(String::as_str).unwrap_or("open");
    let head_filter = params.get("head").map(String::as_str);
    let base_filter = params.get("base").map(String::as_str);
    let per_page = params.get("per_page").and_then(|v| v.parse::<usize>().ok());
    let mut items: Vec<Value> = st
        .issues
        .iter()
        .filter_map(|((r, _), d)| {
            if r != repo {
                return None;
            }
            let pr = d.pr.as_ref()?;
            if state_filter != "all" && pr["state"].as_str() != Some(state_filter) {
                return None;
            }
            if let Some(head) = head_filter {
                let label = pr["head"]["label"].as_str().unwrap_or_default();
                let name = pr["head"]["ref"].as_str().unwrap_or_default();
                if label != head && name != head {
                    return None;
                }
            }
            if let Some(base) = base_filter
                && pr["base"]["ref"].as_str() != Some(base)
            {
                return None;
            }
            Some(pr.clone())
        })
        .collect();
    items.sort_by(|a, b| b["created_at"].as_str().cmp(&a["created_at"].as_str()));
    if let Some(limit) = per_page {
        items.truncate(limit);
    }
    Value::Array(items)
}

fn query_map(query: &str) -> HashMap<String, String> {
    query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| p.split_once('=').map_or((p.into(), String::new()), |(k, v)| (k.into(), pct_decode_lossy(v))))
        .collect()
}

fn lookup_label(st: &DemoState, repo: &str, name: &str) -> Value {
    st.labels
        .get(repo)
        .and_then(|list| list.iter().find(|l| l["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name))))
        .cloned()
        .unwrap_or_else(|| json!({"name": name, "color": "ededed", "description": null}))
}

fn lookup_person(st: &DemoState, repo: &str, login: &str) -> Value {
    st.people
        .get(repo)
        .and_then(|list| list.iter().find(|u| u["login"].as_str().is_some_and(|l| l.eq_ignore_ascii_case(login))))
        .cloned()
        .unwrap_or_else(|| data::user(0, login, login, "User"))
}

fn lookup_team(st: &DemoState, repo: &str, slug: &str) -> Value {
    st.teams
        .get(repo)
        .and_then(|list| list.iter().find(|t| t["slug"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(slug))))
        .cloned()
        .unwrap_or_else(|| json!({"id": 0, "name": slug, "slug": slug}))
}

fn create_issue(st: &mut DemoState, repo: &str, user: &Value, body: &str) -> Option<(u16, Value)> {
    let payload: Value = serde_json::from_str(body).ok()?;
    let title = payload["title"].as_str()?.to_string();
    if title.trim().is_empty() {
        return Some((422, json!({"message": "Validation Failed", "errors": [{"message": "title can't be blank"}]})));
    }
    let text = payload["body"].as_str().unwrap_or("").to_string();
    let html = to_html(&text);
    let number = st.next_number(repo);
    let id = st.next_id();
    let now = data::now_iso();
    let labels: Vec<Value> = payload["labels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|n| lookup_label(st, repo, n))
        .collect();
    let assignees: Vec<Value> = payload["assignees"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|l| lookup_person(st, repo, l))
        .collect();
    let milestone = payload["milestone"].as_u64().map(|n| {
        st.milestones
            .get(repo)
            .and_then(|list| list.iter().find(|m| m["number"].as_u64() == Some(n)))
            .cloned()
            .unwrap_or_else(|| json!({"number": n, "title": format!("v{n}"), "state": "open"}))
    });
    let kind = payload["type"].as_str().map(|name| {
        let org = repo.split_once('/').map_or(repo, |(o, _)| o);
        let color = st
            .issue_types
            .get(org)
            .and_then(|list| list.iter().find(|it| it["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name))))
            .and_then(|it| it["color"].as_str().map(String::from));
        json!({"name": name, "color": color})
    });
    let issue = json!({
        "id": id, "node_id": format!("I_{id}"), "number": number,
        "title": title, "state": "open", "state_reason": null,
        "html_url": format!("https://github.com/{repo}/issues/{number}"),
        "user": user, "labels": labels, "assignees": assignees,
        "milestone": milestone, "comments": 0,
        "created_at": now, "updated_at": now, "closed_at": null,
        "body": text, "body_html": html,
        "author_association": "MEMBER", "draft": false, "locked": false, "pinned": false,
        "pull_request": null,
        "repository_url": format!("https://api.github.com/repos/{repo}"),
        "reactions": data::empty_reactions(), "closed_by": null,
        "type": kind,
    });
    st.issues.insert(
        (repo.into(), number),
        IssueData {
            issue: issue.clone(),
            pr: None,
            timeline: vec![],
            review_comments: vec![],
            files: vec![],
            commits: vec![],
            check_runs: json!({"total_count": 0, "check_runs": []}),
            status: json!({"state": "success", "total_count": 0, "statuses": []}),
            extra: None,
        },
    );
    Some((201, issue))
}

fn create_pull(st: &mut DemoState, repo: &str, user: &Value, body: &str) -> Option<(u16, Value)> {
    let payload: Value = serde_json::from_str(body).ok()?;
    let title = payload["title"].as_str()?.to_string();
    let head = payload["head"].as_str()?.to_string();
    let base = payload["base"].as_str()?.to_string();
    if title.trim().is_empty() || head == base {
        return Some((
            422,
            json!({"message": "Validation Failed", "errors": [{"message": "head and base must differ"}]}),
        ));
    }
    let text = payload["body"].as_str().unwrap_or("").to_string();
    let html = to_html(&text);
    let draft = payload["draft"].as_bool().unwrap_or(false);
    let number = st.next_number(repo);
    let id = st.next_id();
    let now = data::now_iso();
    let owner = repo.split_once('/').map_or(repo, |(o, _)| o);
    let head_sha = st.code.branch(repo, &head).map(|b| b.sha.clone()).unwrap_or_else(|| format!("head{id:036}"));
    let base_sha = st.code.branch(repo, &base).map(|b| b.sha.clone()).unwrap_or_else(|| format!("base{id:036}"));
    let repo_val = st.repos.get(repo).cloned().unwrap_or_else(|| json!({"full_name": repo}));
    let node_id = format!("PR_{id}");
    let pr = json!({
        "id": id, "node_id": node_id, "number": number,
        "title": title, "state": "open", "draft": draft, "merged": false,
        "merged_at": null, "merged_by": null, "merge_commit_sha": null,
        "mergeable": true, "mergeable_state": "clean", "rebaseable": true,
        "html_url": format!("https://github.com/{repo}/pull/{number}"),
        "user": user, "body": text, "body_html": html,
        "author_association": "MEMBER", "labels": [], "assignees": [],
        "requested_reviewers": [], "requested_teams": [],
        "milestone": null, "created_at": now, "updated_at": now, "closed_at": null,
        "comments": 0, "review_comments": 0, "commits": 1, "additions": 4, "deletions": 1, "changed_files": 1,
        "head": {"label": format!("{owner}:{head}"), "ref": head, "sha": head_sha, "user": user, "repo": repo_val},
        "base": {"label": format!("{owner}:{base}"), "ref": base, "sha": base_sha, "user": repo_val["owner"], "repo": repo_val},
        "auto_merge": null, "locked": false, "maintainer_can_modify": true,
    });
    let issue = json!({
        "id": id, "node_id": node_id, "number": number,
        "title": title, "state": "open", "state_reason": null,
        "html_url": format!("https://github.com/{repo}/pull/{number}"),
        "user": user, "labels": [], "assignees": [],
        "milestone": null, "comments": 0,
        "created_at": now, "updated_at": now, "closed_at": null,
        "body": text, "body_html": html,
        "author_association": "MEMBER", "draft": draft, "locked": false, "pinned": false,
        "pull_request": {"html_url": format!("https://github.com/{repo}/pull/{number}"), "merged_at": null},
        "repository_url": format!("https://api.github.com/repos/{repo}"),
        "reactions": data::empty_reactions(), "closed_by": null,
    });
    let extra = PullExtraState {
        node_id,
        review_decision: "REVIEW_REQUIRED".into(),
        subscription: "SUBSCRIBED".into(),
        latest_reviews: vec![],
        latest_opinionated_reviews: vec![],
        code_owners: vec![],
        suggested_reviewers: vec![],
        threads: vec![],
        viewed: HashMap::new(),
        closing_issues: vec![],
        queued: false,
        auto_merge: None,
        archived: false,
    };
    let files = files::between(st, repo, &base, &head);
    st.issues.insert(
        (repo.into(), number),
        IssueData {
            issue,
            pr: Some(pr.clone()),
            timeline: vec![],
            review_comments: vec![],
            files,
            commits: vec![],
            check_runs: json!({"total_count": 0, "check_runs": []}),
            status: json!({"state": "success", "total_count": 0, "statuses": []}),
            extra: Some(extra),
        },
    );
    Some((201, pr))
}

fn revert_pull_request(st: &mut DemoState, vars: &Value, user: &Value) -> (u16, Value) {
    let pr_id = var_str(vars, "pullRequestId").unwrap_or_default();
    let found = st.issues.iter().find_map(|((repo, num), d)| {
        let matches = d.extra.as_ref().is_some_and(|e| e.node_id == pr_id)
            || d.pr.as_ref().and_then(|p| p["node_id"].as_str()) == Some(pr_id.as_str());
        if !matches {
            return None;
        }
        let pr = d.pr.as_ref()?;
        Some((
            repo.clone(),
            *num,
            pr["merged"].as_bool().unwrap_or(false),
            pr["title"].as_str().unwrap_or_default().to_string(),
            pr["head"]["ref"].as_str().unwrap_or("branch").to_string(),
            pr["base"]["ref"].as_str().unwrap_or("main").to_string(),
        ))
    });
    let Some((repo, orig_num, merged, orig_title, orig_head, orig_base)) = found else {
        return (
            200,
            json!({"data": {"revertPullRequest": null}, "errors": [{"type": "NOT_FOUND", "message": "Pull request not found"}]}),
        );
    };
    if !merged {
        return (
            200,
            json!({"data": {"revertPullRequest": null}, "errors": [{"message": "Pull request is not merged"}]}),
        );
    }
    let title =
        var_str(vars, "title").filter(|s| !s.trim().is_empty()).unwrap_or_else(|| format!("Revert \"{orig_title}\""));
    let body = var_str(vars, "body").unwrap_or_else(|| format!("Reverts {repo}#{orig_num}"));
    let draft = vars
        .get("draft")
        .or_else(|| vars.get("input").and_then(|i| i.get("draft")))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let payload = json!({
        "title": title,
        "body": body,
        "head": format!("revert-{orig_num}-{orig_head}"),
        "base": orig_base,
        "draft": draft,
    });
    match create_pull(st, &repo, user, &payload.to_string()) {
        Some((201, pr)) => {
            let new_num = pr["number"].as_u64().unwrap_or(0);
            (
                200,
                json!({
                    "data": {
                        "revertPullRequest": {
                            "pullRequest": { "number": orig_num },
                            "revertPullRequest": { "number": new_num }
                        }
                    }
                }),
            )
        }
        _ => (
            200,
            json!({"data": {"revertPullRequest": null}, "errors": [{"message": "Could not revert pull request"}]}),
        ),
    }
}

fn put_labels(st: &mut DemoState, repo: &str, num: u64, body: &str) -> Option<(u16, Value)> {
    let payload: Value = serde_json::from_str(body).ok()?;
    let names: Vec<String> = payload["labels"].as_array()?.iter().filter_map(Value::as_str).map(String::from).collect();
    let labels: Vec<Value> = names.iter().map(|n| lookup_label(st, repo, n)).collect();
    let d = st.issues.get_mut(&(repo.into(), num))?;
    d.issue["labels"] = Value::Array(labels.clone());
    if let Some(pr) = &mut d.pr {
        pr["labels"] = Value::Array(labels.clone());
    }
    Some((200, Value::Array(labels)))
}

fn edit_assignees(st: &mut DemoState, repo: &str, num: u64, body: &str, add: bool) -> Option<(u16, Value)> {
    let payload: Value = serde_json::from_str(body).ok()?;
    let logins: Vec<String> =
        payload["assignees"].as_array()?.iter().filter_map(Value::as_str).map(String::from).collect();
    let people: Vec<Value> = logins.iter().map(|l| lookup_person(st, repo, l)).collect();
    let d = st.issues.get_mut(&(repo.into(), num))?;
    let mut list = d.issue["assignees"].as_array().cloned().unwrap_or_default();
    if add {
        for p in people {
            let login = p["login"].as_str().unwrap_or("");
            if !list.iter().any(|u| u["login"].as_str().is_some_and(|l| l.eq_ignore_ascii_case(login))) {
                list.push(p);
            }
        }
    } else {
        list.retain(|u| !logins.iter().any(|r| u["login"].as_str().is_some_and(|l| l.eq_ignore_ascii_case(r))));
    }
    d.issue["assignees"] = Value::Array(list.clone());
    if let Some(pr) = &mut d.pr {
        pr["assignees"] = Value::Array(list);
    }
    Some((if add { 201 } else { 200 }, d.issue.clone()))
}

fn edit_reviewers(st: &mut DemoState, repo: &str, num: u64, body: &str, add: bool) -> Option<(u16, Value)> {
    let payload: Value = serde_json::from_str(body).ok()?;
    let user_logins: Vec<String> =
        payload["reviewers"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
    let team_slugs: Vec<String> = payload["team_reviewers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect();
    let users: Vec<Value> = user_logins.iter().map(|l| lookup_person(st, repo, l)).collect();
    let teams: Vec<Value> = team_slugs.iter().map(|s| lookup_team(st, repo, s)).collect();
    let d = st.issues.get_mut(&(repo.into(), num))?;
    let pr = d.pr.as_mut()?;
    let mut req_u = pr["requested_reviewers"].as_array().cloned().unwrap_or_default();
    let mut req_t = pr["requested_teams"].as_array().cloned().unwrap_or_default();
    if add {
        for u in users {
            let login = u["login"].as_str().unwrap_or("");
            if !req_u.iter().any(|e| e["login"].as_str().is_some_and(|l| l.eq_ignore_ascii_case(login))) {
                req_u.push(u);
            }
        }
        for t in teams {
            let slug = t["slug"].as_str().unwrap_or("");
            if !req_t.iter().any(|e| e["slug"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(slug))) {
                req_t.push(t);
            }
        }
    } else {
        req_u.retain(|e| !user_logins.iter().any(|r| e["login"].as_str().is_some_and(|l| l.eq_ignore_ascii_case(r))));
        req_t.retain(|e| !team_slugs.iter().any(|r| e["slug"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(r))));
    }
    pr["requested_reviewers"] = Value::Array(req_u);
    pr["requested_teams"] = Value::Array(req_t);
    Some((if add { 201 } else { 200 }, pr.clone()))
}

fn set_lock(st: &mut DemoState, repo: &str, num: u64, user: &Value, locked: bool, body: &str) -> Option<(u16, Value)> {
    let reason = serde_json::from_str::<Value>(body).ok().and_then(|v| v["lock_reason"].as_str().map(String::from));
    let ev_id = st.next_id();
    let now = data::now_iso();
    let d = st.issues.get_mut(&(repo.into(), num))?;
    d.issue["locked"] = json!(locked);
    if let Some(pr) = &mut d.pr {
        pr["locked"] = json!(locked);
    }
    let ev_name = if locked { "locked" } else { "unlocked" };
    d.timeline.push(json!({"event": ev_name, "id": ev_id, "actor": user, "lock_reason": reason, "created_at": now}));
    Some((204, json!({})))
}

fn get_sub_issues(st: &DemoState, repo: &str, num: u64) -> Option<(u16, Value)> {
    if !st.issues.contains_key(&(repo.into(), num)) {
        return None;
    }
    let ids = st.sub_issues.get(&(repo.into(), num)).cloned().unwrap_or_default();
    let list: Vec<Value> = ids
        .iter()
        .filter_map(|id| st.issues.values().find(|d| d.issue["id"].as_u64() == Some(*id)).map(|d| d.issue.clone()))
        .collect();
    Some((200, Value::Array(list)))
}

fn get_parent_issue(st: &DemoState, repo: &str, num: u64) -> Option<(u16, Value)> {
    let id = st.issues.get(&(repo.into(), num))?.issue["id"].as_u64()?;
    let parent_key = st.sub_issues.iter().find_map(|(k, kids)| kids.contains(&id).then(|| k.clone()))?;
    st.issues.get(&parent_key).map(|d| (200, d.issue.clone()))
}

fn update_sub_summary(st: &mut DemoState, repo: &str, num: u64) {
    let ids = st.sub_issues.get(&(repo.into(), num)).cloned().unwrap_or_default();
    let total = ids.len() as u64;
    let completed = ids
        .iter()
        .filter(|id| st.issues.values().any(|d| d.issue["id"].as_u64() == Some(**id) && d.issue["state"] == "closed"))
        .count() as u64;
    let pct = (completed * 100).checked_div(total).unwrap_or(0);
    if let Some(d) = st.issues.get_mut(&(repo.into(), num)) {
        d.issue["sub_issues_summary"] = json!({"total": total, "completed": completed, "percent_completed": pct});
    }
}

fn add_sub_issue(st: &mut DemoState, repo: &str, num: u64, body: &str) -> Option<(u16, Value)> {
    let sub_id = serde_json::from_str::<Value>(body).ok()?["sub_issue_id"].as_u64()?;
    if !st.issues.contains_key(&(repo.into(), num)) {
        return None;
    }
    let kids = st.sub_issues.entry((repo.into(), num)).or_default();
    if !kids.contains(&sub_id) {
        kids.push(sub_id);
    }
    update_sub_summary(st, repo, num);
    let sub = st
        .issues
        .values()
        .find(|d| d.issue["id"].as_u64() == Some(sub_id))
        .map(|d| d.issue.clone())
        .unwrap_or_else(|| json!({"id": sub_id}));
    Some((201, sub))
}

fn remove_sub_issue(st: &mut DemoState, repo: &str, num: u64, body: &str) -> Option<(u16, Value)> {
    let sub_id = serde_json::from_str::<Value>(body).ok()?["sub_issue_id"].as_u64()?;
    let kids = st.sub_issues.get_mut(&(repo.into(), num))?;
    let before = kids.len();
    kids.retain(|id| *id != sub_id);
    if kids.len() == before {
        return Some((404, json!({"message": "Sub-issue not found"})));
    }
    update_sub_summary(st, repo, num);
    Some((200, json!({"id": sub_id})))
}

fn patch_pull(st: &mut DemoState, repo: &str, num: u64, body: &str) -> Option<(u16, Value)> {
    let payload: Value = serde_json::from_str(body).ok()?;
    let d = st.issues.get_mut(&(repo.into(), num))?;
    let pr = d.pr.as_mut()?;
    if let Some(base) = payload.get("base").and_then(Value::as_str) {
        let owner = repo.split_once('/').map_or(repo, |(o, _)| o);
        pr["base"]["ref"] = json!(base);
        pr["base"]["label"] = json!(format!("{owner}:{base}"));
    }
    if let Some(allowed) = payload.get("maintainer_can_modify").and_then(Value::as_bool) {
        pr["maintainer_can_modify"] = json!(allowed);
    }
    Some((200, pr.clone()))
}

fn update_branch(st: &mut DemoState, repo: &str, num: u64, body: &str) -> Option<(u16, Value)> {
    let payload: Value = serde_json::from_str(body).ok()?;
    let expected = payload.get("expected_head_sha").and_then(Value::as_str);
    let next_id = st.next_id();
    let d = st.issues.get_mut(&(repo.into(), num))?;
    let pr = d.pr.as_mut()?;
    if let Some(exp) = expected
        && pr["head"]["sha"].as_str() != Some(exp)
    {
        return Some((422, json!({"message": "expected head sha does not match"})));
    }
    let new_sha = format!("updated{next_id:033}");
    pr["head"]["sha"] = json!(new_sha);
    Some((202, json!({"message": "Updating pull request branch.", "url": pr["html_url"]})))
}

fn restore_branch(st: &mut DemoState, repo: &str, body: &str) -> Option<(u16, Value)> {
    let payload: Value = serde_json::from_str(body).ok()?;
    let full_ref = payload["ref"].as_str()?;
    let sha = payload["sha"].as_str()?.to_string();
    let name = full_ref.strip_prefix("refs/heads/").unwrap_or(full_ref).to_string();
    st.code.restore_branch(repo, name, sha.clone());
    Some((201, json!({"ref": full_ref, "object": {"sha": sha}})))
}

fn merge_pr(st: &mut DemoState, repo: &str, num: u64, user: &Value) -> Option<(u16, Value)> {
    let now = data::now_iso();
    let ev_id = st.next_id();
    let sha = format!("merged{ev_id:034}");
    let d = st.issues.get_mut(&(repo.into(), num))?;
    let pr = d.pr.as_mut()?;
    pr["merged"] = json!(true);
    pr["state"] = json!("closed");
    pr["merged_at"] = json!(now);
    pr["closed_at"] = json!(now);
    pr["merged_by"] = user.clone();
    pr["merge_commit_sha"] = json!(sha);
    pr["updated_at"] = json!(now);
    d.issue["state"] = json!("closed");
    d.issue["closed_at"] = json!(now);
    d.issue["pull_request"]["merged_at"] = json!(now);
    d.issue["updated_at"] = json!(now);
    d.timeline.push(json!({"event": "merged", "id": ev_id, "actor": user, "commit_id": sha, "created_at": now}));
    Some((200, json!({"sha": sha, "merged": true, "message": "Pull Request successfully merged"})))
}

/// Writes file changes to a pull request's branch, advances its head sha, and records a commit event.
fn commit_to_pr(
    st: &mut DemoState,
    repo: &str,
    num: u64,
    user: &Value,
    message: &str,
    additions: &[(String, String)],
) -> Option<String> {
    let mut seed = String::new();
    for (path, content) in additions {
        st.code.files.insert(path.clone(), content.clone());
        seed.push_str(path);
        seed.push('\0');
        seed.push_str(content);
        seed.push('\0');
    }
    let d = st.issues.get_mut(&(repo.into(), num))?;
    let old_head = d.pr.as_ref().and_then(|p| p["head"]["sha"].as_str()).unwrap_or("");
    let sha = code::blob_sha(&format!("{old_head}\0{message}\0{seed}"));
    if let Some(pr) = &mut d.pr {
        pr["head"]["sha"] = json!(sha);
    }
    let now = data::now_iso();
    let author = json!({"name": user["login"], "email": "demo@example.invalid", "date": now});
    d.timeline.push(json!({
        "event": "committed", "sha": sha, "message": message, "author": author, "committer": author,
    }));
    Some(sha)
}

/// Commits a new version of a file to the branch of pull request 42.
fn put_file(st: &mut DemoState, path: &str, user: &Value, body: &str) -> Option<(u16, Value)> {
    let change: Value = serde_json::from_str(body).ok()?;
    let old = st.code.files.get(path)?;
    if change["sha"].as_str() != Some(&code::blob_sha(old)) {
        return Some((409, json!({"message": format!("{path} does not match {}", change["sha"])})));
    }
    let new = String::from_utf8(BASE64_STANDARD.decode(change["content"].as_str()?).ok()?).ok()?;
    let blob_sha = code::blob_sha(&new);
    let message = change["message"].as_str().unwrap_or("");
    let commit_sha = commit_to_pr(st, "acme/rocket", 42, user, message, &[(path.into(), new)])?;
    Some((
        200,
        json!({"content": {"path": path, "sha": blob_sha}, "commit": {"sha": commit_sha, "message": change["message"]}}),
    ))
}

fn create_commit_on_branch(st: &mut DemoState, vars: &Value, user: &Value) -> Option<(u16, Value)> {
    let input = &vars["input"];
    let repo = input["branch"]["repositoryNameWithOwner"].as_str()?;
    let branch = input["branch"]["branchName"].as_str()?;
    let expected = input["expectedHeadOid"].as_str()?;
    let found = st.issues.iter().find_map(|((r, num), d)| {
        let pr = d.pr.as_ref()?;
        (r == repo && pr["head"]["ref"].as_str() == Some(branch))
            .then(|| (*num, pr["head"]["sha"].as_str().unwrap_or("").to_string()))
    });
    let Some((num, _)) = found.filter(|(_, head)| head == expected) else {
        let msg = format!("Expected branch to point to {expected} but it did not");
        return Some((200, json!({"data": null, "errors": [{"message": msg}]})));
    };
    let mut additions = Vec::new();
    for added in input["fileChanges"]["additions"].as_array().into_iter().flatten() {
        let path = added["path"].as_str()?.to_string();
        let bytes = BASE64_STANDARD.decode(added["contents"].as_str()?).ok()?;
        additions.push((path, String::from_utf8(bytes).ok()?));
    }
    let headline = input["message"]["headline"].as_str().unwrap_or("");
    let body = input["message"]["body"].as_str().unwrap_or("");
    let message = if body.is_empty() { headline.to_string() } else { format!("{headline}\n\n{body}") };
    let sha = commit_to_pr(st, repo, num, user, &message, &additions)?;
    Some((200, json!({"data": {"createCommitOnBranch": {"commit": {"oid": sha}}}})))
}

fn post_issue_reaction(st: &mut DemoState, repo: &str, num: u64, user: &Value, body: &str) -> Option<(u16, Value)> {
    let content = serde_json::from_str::<Value>(body).ok()?["content"].as_str()?.to_string();
    let id = st.next_id();
    let d = st.issues.get_mut(&(repo.into(), num))?;
    if st.my_reactions.insert((d.issue["node_id"].as_str().unwrap_or_default().into(), content.clone())) {
        bump_reaction(&mut d.issue["reactions"], &content);
    }
    Some((201, json!({"id": id, "content": content, "user": user})))
}

fn post_comment_reaction(
    st: &mut DemoState,
    repo: &str,
    cid: u64,
    is_review: bool,
    user: &Value,
    body: &str,
) -> Option<(u16, Value)> {
    let content = serde_json::from_str::<Value>(body).ok()?["content"].as_str()?.to_string();
    let id = st.next_id();
    for ((r, _), d) in &mut st.issues {
        if r != repo {
            continue;
        }
        let target = if is_review {
            d.review_comments.iter_mut().find(|c| c["id"].as_u64() == Some(cid))
        } else {
            d.timeline.iter_mut().find(|e| e["event"] == "commented" && e["id"].as_u64() == Some(cid))
        };
        if let Some(c) = target {
            if st.my_reactions.insert((c["node_id"].as_str().unwrap_or_default().into(), content.clone())) {
                bump_reaction(&mut c["reactions"], &content);
            }
            return Some((201, json!({"id": id, "content": content, "user": user})));
        }
    }
    None
}

fn bump_reaction(reactions: &mut Value, content: &str) {
    if let Some(obj) = reactions.as_object_mut()
        && let Some(v) = obj.get_mut(content)
    {
        bump_u64(v, 1);
        if let Some(tot) = obj.get_mut("total_count") {
            bump_u64(tot, 1);
        }
    }
}

fn bump_u64(v: &mut Value, by: u64) {
    *v = json!(v.as_u64().unwrap_or(0).saturating_add(by));
}
fn dec_u64(v: &mut Value) {
    *v = json!(v.as_u64().unwrap_or(0).saturating_sub(1));
}
fn var_str(vars: &Value, key: &str) -> Option<String> {
    vars.get(key).or_else(|| vars.get("input").and_then(|i| i.get(key))).and_then(Value::as_str).map(String::from)
}

/// Paragraphs and pictures. A picture's address is the only one that gets this far.
fn to_html(text: &str) -> String {
    if rich::is_rich(text) {
        return rich::to_html(text);
    }
    let mut out = String::new();
    for para in text.replace("\r\n", "\n").split("\n\n").filter(|p| !p.trim().is_empty()) {
        let mut rest = para;
        out.push_str("<p>");
        while let Some((before, (alt, (url, after)))) = rest.split_once("![").and_then(|(before, image)| {
            let (alt, link) = image.split_once("](")?;
            Some((before, (alt, link.split_once(')')?)))
        }) {
            let alt = escape_html(&alt.replace('\\', ""));
            let url = escape_html(url);
            out += &format!("{}<a href=\"{url}\"><img src=\"{url}\" alt=\"{alt}\"></a>", escape_html(before));
            rest = after;
        }
        out += &format!("{}</p>", escape_html(rest).replace('\n', "<br>"));
    }
    out
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

pub(crate) fn pct_decode_lossy(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::with_capacity(s.len()), 0);
    while i < b.len() {
        match b[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < b.len() => {
                if let (Some(hi), Some(lo)) = ((b[i + 1] as char).to_digit(16), (b[i + 2] as char).to_digit(16)) {
                    out.push(((hi << 4) | lo) as u8);
                    i += 3;
                } else {
                    out.push(b[i]);
                    i += 1;
                }
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent() -> ureq::Agent {
        ureq::Agent::config_builder().http_status_as_error(false).proxy(None).build().into()
    }
    fn get_json(a: &ureq::Agent, url: &str, tok: &str) -> (u16, Value) {
        let mut r = a.get(url).header("Authorization", format!("Bearer {tok}")).call().unwrap();
        let status = r.status().as_u16();
        let val = serde_json::from_str(&r.body_mut().read_to_string().unwrap()).unwrap();
        (status, val)
    }

    #[test]
    fn whoever_asks_early_waits_for_the_content() {
        let gh = FakeGitHub::start();
        let url = format!("{}/notifications", gh.url());
        let early = std::thread::spawn(move || {
            let a = agent();
            // Until the sign-in is known.
            std::iter::repeat_with(|| get_json(&a, &url, "demo-1").0).find(|status| *status != 401)
        });
        install(&gh);
        assert_eq!(early.join().unwrap(), Some(200));
    }

    #[test]
    fn demo_gets_and_comment_post_visible_on_refetch() {
        let gh = start_on(0);
        let a = agent();
        let base = gh.url();

        let (s1, notifs) = get_json(&a, &format!("{base}/notifications?all=true&per_page=50"), "demo-1");
        assert_eq!(s1, 200);
        assert_eq!(notifs.as_array().unwrap().len(), 25 + inbox::OTHER_KINDS);

        let (s2, pr) = get_json(&a, &format!("{base}/repos/acme/rocket/pulls/42"), "demo-1");
        assert_eq!(s2, 200);
        assert_eq!(pr["number"], 42);
        assert!(pr["body_html"].as_str().unwrap().contains("markdown-alert-note"));

        let (s3, search) = get_json(&a, &format!("{base}/search/issues?q=is%3Apr+is%3Aopen"), "demo-1");
        assert_eq!(s3, 200);
        assert_eq!(search["total_count"], 12);

        let post = a
            .post(format!("{base}/repos/acme/rocket/issues/42/comments"))
            .header("Authorization", "Bearer demo-1")
            .send(r#"{"body":"Hello <world>!"}"#)
            .unwrap();
        assert_eq!(post.status(), 201);

        let (s4, timeline) =
            get_json(&a, &format!("{base}/repos/acme/rocket/issues/42/timeline?per_page=100"), "demo-1");
        assert_eq!(s4, 200);
        let last = timeline.as_array().unwrap().last().unwrap();
        assert_eq!(last["event"], "commented");
        assert_eq!(last["user"]["login"], "mona-dev");
        assert_eq!(last["body_html"], "<p>Hello &lt;world&gt;!</p>");

        let mut gql = a
            .post(format!("{base}/graphql"))
            .header("Authorization", "Bearer demo-1")
            .send(r#"{"query":"query($o0:String!,$n0:String!,){r0:repository(owner:$o0,name:$n0){item:issueOrPullRequest(number:42){...I ...P}}}","variables":{"o0":"acme","n0":"rocket"}}"#)
            .unwrap();
        assert_eq!(gql.status(), 200);
        let gql_val: Value = serde_json::from_str(&gql.body_mut().read_to_string().unwrap()).unwrap();
        assert_eq!(gql_val["data"]["r0"]["item"]["__typename"], "PullRequest");
        assert_eq!(gql_val["data"]["r0"]["item"]["state"], "OPEN");
    }

    #[test]
    fn update_checks_get_a_list_including_the_demo_preview() {
        let request = Recorded {
            method: "GET".into(),
            path: "/repos/froziiik/Oxel/releases?per_page=20".into(),
            authorization: Some("Bearer demo-1".into()),
            if_none_match: None,
            accept: None,
            body: String::new(),
            status: 0,
        };
        let mut state = data::build_state();
        state.update = Some("v9.0.0".into());
        let (status, items) =
            handle_request(&Mutex::new(state), &Mutex::new(activity::build_activity()), &request).unwrap();
        assert_eq!(status, 200);
        assert_eq!(items[0]["tag_name"], "v9.0.0");
    }

    #[test]
    fn demo_code_browsing_endpoints() {
        let gh = start_on(0);
        let a = agent();
        let base = gh.url();

        let (s, tree) = get_json(&a, &format!("{base}/repos/acme/rocket/git/trees/main?recursive=1"), "demo-1");
        assert_eq!(s, 200);
        assert!(tree["tree"].as_array().unwrap().len() >= 30);

        let mut raw = a
            .get(format!("{base}/repos/acme/rocket/contents/src/telemetry/generated_table.rs?ref=main"))
            .header("Authorization", "Bearer demo-1")
            .header("Accept", "application/vnd.github.raw+json")
            .call()
            .unwrap();
        assert_eq!(raw.status(), 200);
        let text = raw.body_mut().read_to_string().unwrap();
        assert_eq!(text.lines().count(), 3000);

        let mut readme = a
            .get(format!("{base}/repos/acme/rocket/readme"))
            .header("Authorization", "Bearer demo-1")
            .header("Accept", "application/vnd.github.html+json")
            .call()
            .unwrap();
        assert_eq!(readme.status(), 200);
        assert!(readme.body_mut().read_to_string().unwrap().contains("<table>"));

        let (s, langs) = get_json(&a, &format!("{base}/repos/acme/rocket/languages"), "demo-1");
        assert_eq!(s, 200);
        assert!(langs["Rust"].as_u64().unwrap() > 0);

        let (s, rels) = get_json(&a, &format!("{base}/repos/acme/rocket/releases"), "demo-1");
        assert_eq!(s, 200);
        assert_eq!(rels.as_array().unwrap().len(), 3);

        let (s, search) = get_json(&a, &format!("{base}/search/code?q=repo:acme/rocket+PidController"), "demo-1");
        assert_eq!(s, 200);
        assert!(search["total_count"].as_u64().unwrap() >= 1);
    }

    fn post_gql(a: &ureq::Agent, base: &str, body: &Value) -> Value {
        let mut resp =
            a.post(format!("{base}/graphql")).header("Authorization", "Bearer demo-1").send(body.to_string()).unwrap();
        assert_eq!(resp.status(), 200);
        serde_json::from_str(&resp.body_mut().read_to_string().unwrap()).unwrap()
    }

    #[test]
    fn demo_review_dismiss_edit_and_extra() {
        let gh = start_on(0);
        let a = agent();
        let base = gh.url();

        // PR #42 starts with changes_requested (900), approved (901), code owner request, and 2 suggested reviewers.
        let extra = post_gql(
            &a,
            &base,
            &json!({"query": "query PullExtra", "variables": {"owner": "acme", "name": "rocket", "number": 42}}),
        );
        let pr = &extra["data"]["repository"]["pullRequest"];
        assert_eq!(pr["reviewDecision"], "CHANGES_REQUESTED");
        assert_eq!(pr["latestReviews"]["nodes"].as_array().unwrap().len(), 2);
        assert_eq!(pr["latestOpinionatedReviews"]["nodes"][0]["databaseId"], 900);
        assert_eq!(pr["reviewRequests"]["nodes"][0]["asCodeOwner"], true);
        assert_eq!(pr["suggestedReviewers"].as_array().unwrap().len(), 2);

        // Editing a sent review updates its text in the timeline.
        let mut edit = a
            .put(format!("{base}/repos/acme/rocket/pulls/42/reviews/900"))
            .header("Authorization", "Bearer demo-1")
            .send(r#"{"body":"Updated review <text>."}"#)
            .unwrap();
        assert_eq!(edit.status(), 200);
        let edit_val: Value = serde_json::from_str(&edit.body_mut().read_to_string().unwrap()).unwrap();
        assert_eq!(edit_val["body"], "Updated review <text>.");
        assert_eq!(edit_val["body_html"], "<p>Updated review &lt;text&gt;.</p>");
        let (_, tl) = get_json(&a, &format!("{base}/repos/acme/rocket/issues/42/timeline?per_page=100"), "demo-1");
        let r900 = tl.as_array().unwrap().iter().find(|e| e["event"] == "reviewed" && e["id"] == 900).unwrap();
        assert_eq!(r900["body"], "Updated review <text>.");

        // Dismissing with an empty message or on a COMMENTED review (PR #43 review 943) returns 422.
        let empty = a
            .put(format!("{base}/repos/acme/rocket/pulls/42/reviews/900/dismissals"))
            .header("Authorization", "Bearer demo-1")
            .send(r#"{"message":"  ","event":"DISMISS"}"#)
            .unwrap();
        assert_eq!(empty.status(), 422);
        let commented = a
            .put(format!("{base}/repos/acme/rocket/pulls/43/reviews/943/dismissals"))
            .header("Authorization", "Bearer demo-1")
            .send(r#"{"message":"stale","event":"DISMISS"}"#)
            .unwrap();
        assert_eq!(commented.status(), 422);

        // Dismissing review 900 updates timeline, latestReviews, latestOpinionatedReviews, and reviewDecision.
        let ok = a
            .put(format!("{base}/repos/acme/rocket/pulls/42/reviews/900/dismissals"))
            .header("Authorization", "Bearer demo-1")
            .send(r#"{"message":"Addressed in latest push","event":"DISMISS"}"#)
            .unwrap();
        assert_eq!(ok.status(), 200);

        let (_, tl) = get_json(&a, &format!("{base}/repos/acme/rocket/issues/42/timeline?per_page=100"), "demo-1");
        let events = tl.as_array().unwrap();
        let r900 = events.iter().find(|e| e["event"] == "reviewed" && e["id"] == 900).unwrap();
        assert_eq!(r900["state"], "dismissed");
        let dismissed = events.last().unwrap();
        assert_eq!(dismissed["event"], "review_dismissed");
        assert_eq!(dismissed["actor"]["login"], "mona-dev");
        assert_eq!(dismissed["dismissed_review"]["review_id"], 900);
        assert_eq!(dismissed["dismissed_review"]["state"], "changes_requested");
        assert_eq!(dismissed["dismissed_review"]["dismissal_message"], "Addressed in latest push");

        let extra = post_gql(
            &a,
            &base,
            &json!({"query": "query PullExtra", "variables": {"owner": "acme", "name": "rocket", "number": 42}}),
        );
        let pr = &extra["data"]["repository"]["pullRequest"];
        assert_eq!(pr["reviewDecision"], "REVIEW_REQUIRED");
        assert_eq!(pr["latestReviews"]["nodes"][0]["state"], "DISMISSED");
        assert_eq!(pr["latestOpinionatedReviews"]["nodes"][0]["state"], "DISMISSED");

        // A submitted comment enters latestReviews, not latestOpinionatedReviews.
        let post = a
            .post(format!("{base}/repos/acme/rocket/pulls/42/reviews"))
            .header("Authorization", "Bearer demo-1")
            .send(r#"{"event":"COMMENT","body":"Just a note"}"#)
            .unwrap();
        assert_eq!(post.status(), 200);
        let extra = post_gql(
            &a,
            &base,
            &json!({"query": "query PullExtra", "variables": {"owner": "acme", "name": "rocket", "number": 42}}),
        );
        let pr = &extra["data"]["repository"]["pullRequest"];
        let latest = pr["latestReviews"]["nodes"].as_array().unwrap();
        assert!(latest.iter().any(|r| r["author"]["login"] == "mona-dev" && r["state"] == "COMMENTED"));
        let opinionated = pr["latestOpinionatedReviews"]["nodes"].as_array().unwrap();
        assert!(opinionated.iter().any(|r| r["author"]["login"] == "mona-dev" && r["state"] == "DISMISSED"));
    }

    #[test]
    fn demo_create_commit_on_branch_checks_head_and_updates_files() {
        let gh = start_on(0);
        let a = agent();
        let base = gh.url();

        let (_, pr) = get_json(&a, &format!("{base}/repos/acme/rocket/pulls/42"), "demo-1");
        let head = pr["head"]["sha"].as_str().unwrap().to_string();
        let branch = pr["head"]["ref"].as_str().unwrap().to_string();
        let encoded = BASE64_STANDARD.encode("pub const UPDATED: bool = true;\n");

        // Wrong expectedHeadOid is refused with a GraphQL error.
        let refused = post_gql(
            &a,
            &base,
            &json!({
                "query": "mutation($input: CreateCommitOnBranchInput!) { createCommitOnBranch(input: $input) { commit { oid } } }",
                "variables": { "input": {
                    "branch": { "repositoryNameWithOwner": "acme/rocket", "branchName": branch },
                    "message": { "headline": "Apply suggestion", "body": "" },
                    "expectedHeadOid": "0000000000000000000000000000000000000000",
                    "fileChanges": { "additions": [{ "path": "src/engine.rs", "contents": encoded }] }
                } }
            }),
        );
        assert!(refused["errors"].as_array().is_some_and(|e| !e.is_empty()));

        // Matching expectedHeadOid advances head and makes the new file content readable.
        let ok = post_gql(
            &a,
            &base,
            &json!({
                "query": "mutation($input: CreateCommitOnBranchInput!) { createCommitOnBranch(input: $input) { commit { oid } } }",
                "variables": { "input": {
                    "branch": { "repositoryNameWithOwner": "acme/rocket", "branchName": branch },
                    "message": { "headline": "Apply suggestion", "body": "Co-authored-by: linus-k" },
                    "expectedHeadOid": head,
                    "fileChanges": { "additions": [{ "path": "src/engine.rs", "contents": encoded }] }
                } }
            }),
        );
        assert!(ok["errors"].is_null());
        let new_sha = ok["data"]["createCommitOnBranch"]["commit"]["oid"].as_str().unwrap();
        assert_ne!(new_sha, head);

        let (_, pr_after) = get_json(&a, &format!("{base}/repos/acme/rocket/pulls/42"), "demo-1");
        assert_eq!(pr_after["head"]["sha"], new_sha);

        let mut raw = a
            .get(format!("{base}/repos/acme/rocket/contents/src/engine.rs?ref={new_sha}"))
            .header("Authorization", "Bearer demo-1")
            .header("Accept", "application/vnd.github.raw+json")
            .call()
            .unwrap();
        assert_eq!(raw.status(), 200);
        assert_eq!(raw.body_mut().read_to_string().unwrap(), "pub const UPDATED: bool = true;\n");
    }
}
