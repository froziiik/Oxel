//! Fetching the API answers that views ask for.

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

use github::{
    ApiError, Client, Fetched,
    http::{COUNTING, FULL, blocking_owner},
};
use serde::{Deserialize, Serialize};
use store::now;

use crate::{Engine, Health, Inner, inbox::local, wants, wiki};

/// How many pages of a long list to load: 3,000 rows, which is also where GitHub stops
/// listing a pull request's files.
const MAX_PAGES: usize = 30;

/// Something a view needs from GitHub. Its key is where the answer lands in the store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Want {
    /// A REST path. Lists are followed to their last page.
    Rest(String),
    /// A REST path where the first page is enough.
    One(String),
    /// A single REST GET with a specific Accept header and optional byte cap.
    Accept { path: String, accept: String, max_bytes: Option<usize> },
    /// Text such as a log. Of a very long one only the last `keep` bytes.
    Tail { path: String, keep: usize },
    /// A GraphQL query under a name, with variables as JSON text.
    Graph { name: String, query: String, variables: String },
    /// Text that nobody saved yet, as GitHub would show it in a file of `repo`.
    Markdown { repo: String, text: String },
    /// Something from a wiki, which git answers.
    Wiki { repo: String, ask: wiki::Ask },
}

impl Want {
    pub fn rest(path: impl Into<String>) -> Self {
        Self::Rest(path.into())
    }

    pub fn key(&self) -> String {
        match self {
            Self::Rest(path) | Self::One(path) => path.clone(),
            Self::Accept { path, accept, .. } => format!("{accept}:{path}"),
            Self::Tail { path, .. } => format!("text:{path}"),
            Self::Graph { name, variables, .. } => format!("graphql:{name}:{variables}"),
            Self::Markdown { repo, text } => {
                let mut hash = DefaultHasher::new();
                text.hash(&mut hash);
                format!("markdown:{repo}:{:x}", hash.finish())
            }
            Self::Wiki { repo, ask } => ask.key(repo),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    /// Prefetching. Skipped once half the hourly budget is gone.
    Background,
    /// The user is looking at it.
    Now,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PageState {
    pub loading: bool,
    pub error: Option<String>,
    /// True when the error is a missing OAuth scope and signing in again will fix it.
    pub needs_scope: bool,
    /// True when GitHub said no to this request itself. Not when it was unreachable, broken or out of requests.
    pub refused: bool,
    /// True when the answer was longer than what was asked for.
    pub too_large: bool,
}

/// Why a page couldn't be fetched.
#[derive(Default, Clone)]
pub(crate) struct PageError {
    message: String,
    needs_scope: bool,
    refused: bool,
}

impl From<&ApiError> for PageError {
    fn from(e: &ApiError) -> Self {
        Self {
            message: e.to_string(),
            needs_scope: matches!(e, ApiError::NeedsScope(_)),
            // GraphQL answers 200 also when it broke, and only its words say so.
            refused: matches!(e, ApiError::Status { status, message }
                if !matches!(status, 408 | 429 | 500..) && !message.starts_with("Something went wrong")),
        }
    }
}

pub(crate) struct Job {
    pub account: u64,
    pub want: Want,
    pub priority: Priority,
    /// The change in the outbox that this is the answer to.
    pub sent: Option<i64>,
    /// Asked right after a change, so it can't be outdated by that change.
    pub after_change: bool,
}

impl Engine {
    /// Asks for a page. Does nothing if the saved one is younger than `max_age` seconds
    /// or it's already on its way. The answer shows up as a store change.
    pub fn want(&self, account: u64, want: Want, priority: Priority, max_age: u64) {
        self.inner.want(account, want, priority, max_age);
    }

    /// Asks for a page that was just changed on GitHub. Unlike `want`, it also asks when the page is on its
    /// way, once that answer is here, because it may be from before the change. Only for after a change:
    /// a page that called this on every draw would never stop asking.
    pub fn renew(&self, account: u64, want: Want) {
        self.inner.renew(account, want);
    }

    /// Fetches everything the page of an issue or pull request shows, if there is time.
    pub fn prefetch(&self, account: u64, repo: &str, number: u64, is_pull: bool) {
        self.inner.prefetch(account, repo, number, is_pull, 5 * 60);
    }

    /// Prefetches a link the user rested the pointer on for 150 ms.
    ///
    /// Runs in the background budget, one target at a time, never offline, never on battery,
    /// and skips answers younger than five minutes. Call off the UI thread.
    pub fn prefetch_point(&self, account: u64, wants: Vec<Want>) {
        if !matches!(self.status(account).health, Health::Fine | Health::Starting) {
            return;
        }
        if !crate::power::plugged_in_cached() {
            return;
        }
        self.inner.prefetch_point(account, wants, 5 * 60);
    }

    pub fn page_state(&self, account: u64, key: &str) -> PageState {
        let state = self.inner.state();
        let id = (account, key.to_string());
        let failed = state.page_errors.get(&id).cloned();
        PageState {
            loading: state.busy.contains(&id)
                || state.wants.iter().any(|j| j.account == account && j.want.key() == key),
            needs_scope: failed.as_ref().is_some_and(|e| e.needs_scope),
            refused: failed.as_ref().is_some_and(|e| e.refused),
            too_large: failed.as_ref().is_some_and(|e| e.message.contains(TOO_LARGE)),
            error: failed.map(|e| e.message),
        }
    }
}

/// Why a page isn't kept that was asked for with a limit.
const TOO_LARGE: &str = "This file is larger than 1 MB";

impl Inner {
    pub(crate) fn want(&self, account: u64, want: Want, priority: Priority, max_age: u64) {
        let key = want.key();
        if max_age > 0
            && self
                .store
                .page_time(account, &key)
                .ok()
                .flatten()
                .is_some_and(|fetched_at| now().saturating_sub(fetched_at) < max_age)
        {
            return;
        }
        let mut state = self.state();
        if state.busy.contains(&(account, key.clone())) {
            return;
        }
        if let Some(i) = state.wants.iter().position(|j| j.account == account && j.want.key() == key) {
            if state.wants[i].priority >= priority {
                return;
            }
            state.wants.remove(i);
        }
        let job = Job { account, want, priority, sent: None, after_change: false };
        match priority {
            Priority::Now => state.wants.push_front(job),
            Priority::Background => state.wants.push_back(job),
        }
        let id = (account, key);
        state.page_errors.remove(&id);
        state.blocked.remove(&id);
        drop(state);
        self.wake.notify_all();
    }

    pub(crate) fn renew(&self, account: u64, want: Want) {
        // If it leaves between these two, it leaves after the change, which is fine.
        if !self.outdate(account, &want) {
            self.want(account, want, Priority::Now, 0);
        }
    }

    /// After a change: true if the page is on its way, and so will be asked for once more.
    pub(crate) fn outdate(&self, account: u64, want: &Want) -> bool {
        let id = (account, want.key());
        let mut state = self.state();
        let busy = state.busy.contains(&id);
        if busy {
            state.outdated.insert(id, want.clone());
        }
        busy
    }

    pub(crate) fn prefetch(&self, account: u64, repo: &str, number: u64, is_pull: bool, max_age: u64) {
        for want in wants::thread(repo, number, is_pull) {
            self.want(account, want, Priority::Background, max_age);
        }
    }

    pub(crate) fn prefetch_point(&self, account: u64, wants: Vec<Want>, max_age: u64) {
        let mut fresh = Vec::new();
        for want in wants {
            let key = want.key();
            let stale = max_age == 0
                || self
                    .store
                    .page_time(account, &key)
                    .ok()
                    .flatten()
                    .is_none_or(|fetched_at| now().saturating_sub(fetched_at) >= max_age);
            if stale {
                fresh.push((key, want));
            }
        }
        if fresh.is_empty() {
            return;
        }
        let mut state = self.state();
        if !state.point_prefetch.is_empty() {
            return;
        }
        let mut queued = 0usize;
        for (key, want) in fresh {
            let id = (account, key);
            if state.busy.contains(&id) || state.wants.iter().any(|j| j.account == account && j.want.key() == id.1) {
                continue;
            }
            state.point_prefetch.insert(id.clone());
            state.wants.push_back(Job {
                account,
                want,
                priority: Priority::Background,
                sent: None,
                after_change: false,
            });
            state.page_errors.remove(&id);
            state.blocked.remove(&id);
            queued += 1;
        }
        drop(state);
        if queued > 0 {
            self.wake.notify_all();
        }
    }

    pub(crate) fn fetch_pages(self: &Arc<Self>) {
        loop {
            let job = self.wait(None, |state| {
                if state.stop {
                    return Some(None);
                }
                let idx = state.wants.iter().position(|j| !state.busy.contains(&(j.account, j.want.key())))?;
                let job = state.wants.remove(idx)?;
                state.busy.insert((job.account, job.want.key()));
                Some(Some(job))
            });
            let Some(Some(job)) = job else { return };
            let id = (job.account, job.want.key());
            let result = match self.client(job.account) {
                Some(client) => self.fetch_page(&client, &job),
                None => Ok(()),
            };
            let mut state = self.state();
            state.busy.remove(&id);
            state.point_prefetch.remove(&id);
            let again = state.outdated.remove(&id);
            if let Some(want) = again {
                // What went wrong before the change says nothing about the page now.
                state.wants.retain(|j| j.account != id.0 || j.want != want);
                let (account, priority) = (id.0, Priority::Now);
                state.wants.push_front(Job { account, want, priority, sent: None, after_change: false });
                self.wake.notify_all();
            } else if let Err(e) = &result {
                if state.page_errors.len() > 500 {
                    state.page_errors.clear();
                }
                state.page_errors.insert(id.clone(), e.into());
                if let ApiError::AppBlocked(message) = e
                    && let Some(owner) = blocking_owner(message)
                {
                    if state.blocked.len() > 500 {
                        state.blocked.clear();
                    }
                    state.blocked.insert(id.clone(), (job.want.clone(), owner.to_lowercase()));
                }
            }
            drop(state);
            if let Err(e) = &result {
                log_failure(e, false);
            }
            // Views also need to hear that loading ended without news.
            self.store.announce(store::Change::Page(id.0, id.1));
            match &result {
                Err(e @ (ApiError::Offline(_) | ApiError::SignedOut)) => {
                    self.set_status(job.account, |s| s.health = e.into());
                }
                Ok(()) => self.set_status(job.account, |s| {
                    if s.health == Health::Offline {
                        s.health = Health::Fine;
                    }
                }),
                _ => {}
            }
        }
    }

    /// Brings a page up to date right now, on the thread that asks. `sent` is the change in the
    /// outbox that GitHub just accepted.
    pub(crate) fn refetch(&self, client: &Client, account: u64, want: Want, sent: Option<i64>) {
        self.outdate(account, &want);
        let _ = self.fetch_page(client, &Job { account, want, priority: Priority::Now, sent, after_change: true });
    }

    /// Saves an answer, unless the page changed on GitHub since it was asked for.
    fn keep(
        &self,
        job: &Job,
        refreshing: bool,
        key: &str,
        body: &str,
        about: (Option<&str>, Option<&str>),
    ) -> Result<(), ApiError> {
        if !job.after_change && self.state().outdated.contains_key(&(job.account, job.want.key())) {
            return Ok(());
        }
        self.save_answer(job.account, key, body, about, refreshing, job.sent).map_err(local)
    }

    pub(crate) fn fetch_page(&self, client: &Client, job: &Job) -> Result<(), ApiError> {
        let budgets = client.budgets();
        let key = job.want.key();
        match &job.want {
            // Searches have a small budget of their own.
            Want::One(path)
                if job.priority == Priority::Background
                    && path.starts_with("/search/")
                    && !budgets.search.allows_background() =>
            {
                Ok(())
            }
            Want::Rest(_) | Want::One(_) | Want::Accept { .. } | Want::Tail { .. } | Want::Markdown { .. }
                if job.priority == Priority::Background && !budgets.rest.allows_background() =>
            {
                Ok(())
            }
            Want::Graph { .. } if job.priority == Priority::Background && !budgets.graphql.allows_background() => {
                Ok(())
            }
            Want::Graph { name, query, variables } => {
                let mut data: serde_json::Value = client.graphql(query, serde_json::from_str(variables)?)?;
                if name == wants::PULL_EXTRA {
                    wants::finish_pull_extra(client, &mut data)?;
                }
                if self
                    .store
                    .page(job.account, &key)
                    .map_err(local)?
                    .and_then(|p| serde_json::from_str::<serde_json::Value>(&p.body).ok())
                    .is_some_and(|old| lost_cached_graph(&old, &data))
                {
                    return Err(ApiError::Status { status: 0, message: "GitHub returned an empty answer".into() });
                }
                self.keep(job, false, &key, &data.to_string(), (None, None))
            }
            Want::Markdown { repo, text } => {
                let html = client.markdown(text, repo)?;
                self.store.save_page(job.account, &key, &html, None, None).map_err(local)
            }
            Want::Wiki { repo, ask } => self.fetch_wiki(client, job.account, repo, ask, job.sent),
            Want::Tail { path, keep } => {
                let (mut text, cut) = client.tail(path, *keep)?;
                // Nothing at all is how it says that the list isn't made yet.
                if text.is_empty() && path.contains("/sbom/fetch-report/") {
                    return Err(ApiError::NotReady(COUNTING.into()));
                }
                if cut {
                    let note = format!("##[warning]This log is very long. Here are its last {} MB.\n", keep >> 20);
                    text.insert_str(0, &note);
                }
                self.store.save_page(job.account, &key, &text, None, None).map_err(local)
            }
            Want::Accept { path, accept, max_bytes } => {
                let saved = self.store.page(job.account, &key).map_err(local)?;
                let etag = saved.as_ref().and_then(|p| p.etag.as_deref());
                match client.fetch(path, accept, etag) {
                    Err(ApiError::NotFound) => match empty_on_404(path) {
                        Some(empty) => self.store.save_page(job.account, &key, empty, None, None).map_err(local),
                        None => Err(ApiError::NotFound),
                    },
                    Err(e) => Err(e),
                    Ok(Fetched::Unchanged { .. }) => self.store.touch_page(job.account, &key).map_err(local),
                    Ok(Fetched::New(page)) => {
                        if max_bytes.is_some_and(|cap| page.body.len() > cap) {
                            return Err(ApiError::Status { status: 413, message: TOO_LARGE.into() });
                        }
                        self.store
                            .save_page(job.account, &key, &page.body, page.etag.as_deref(), page.next.as_deref())
                            .map_err(local)
                    }
                }
            }
            Want::Rest(path) | Want::One(path) => {
                let mut path = path.clone();
                let pages = if matches!(job.want, Want::One(_)) { 1 } else { MAX_PAGES };
                for n in 1..=pages {
                    let page_key = if n == 1 { key.clone() } else { format!("{key}#{n}") };
                    let saved = self.store.page(job.account, &page_key).map_err(local)?;
                    let etag = saved.as_ref().and_then(|p| p.etag.as_deref());
                    let next = match client.fetch(&path, FULL, etag) {
                        Err(ApiError::NotFound) if n == 1 => {
                            if let Some(empty) = empty_on_404(&path) {
                                return self.keep(job, saved.is_some(), &page_key, empty, (None, None));
                            }
                            return Err(ApiError::NotFound);
                        }
                        Err(e) => return Err(e),
                        Ok(Fetched::Unchanged { .. }) => {
                            self.store.touch_page(job.account, &page_key).map_err(local)?;
                            saved.and_then(|p| p.next)
                        }
                        Ok(Fetched::New(page)) => {
                            let about = (page.etag.as_deref(), page.next.as_deref());
                            // A repository without commits has no numbers, and no list either.
                            let empty = page.body.is_empty() && path.contains("/stats/");
                            let on = page.body.is_empty() && path.ends_with("/vulnerability-alerts");
                            let body = if empty { "[]" } else { &page.body };
                            let body = if on { "true" } else { body };
                            self.follow_issue(client, job.account, &path, body);
                            self.keep(job, saved.is_some(), &page_key, body, about)?;
                            self.keep_traffic(job.account, &path, body);
                            page.next
                        }
                    };
                    match next {
                        Some(next) => path = next,
                        None => {
                            if matches!(job.want, Want::Rest(_)) {
                                let _ = self.store.forget_pages_after(job.account, &key, n);
                            }
                            break;
                        }
                    }
                }
                Ok(())
            }
        }
    }
}

/// True when a new GraphQL answer lost the root, the main entity or the rows of a list that a cached answer had.
fn lost_cached_graph(old: &serde_json::Value, new: &serde_json::Value) -> bool {
    let (Some(old_map), Some(new_map)) = (old.as_object(), new.as_object()) else {
        return old.is_object();
    };
    // What was asked for by its ID is gone, such as a deleted comment.
    if new_map.get("node").is_some_and(serde_json::Value::is_null) {
        return false;
    }
    if new_map.is_empty() || new_map.values().all(serde_json::Value::is_null) {
        return !old_map.is_empty() && !old_map.values().all(serde_json::Value::is_null);
    }
    for key in ["repository", "repositoryOwner", "user"] {
        if let Some(old_inner) = old_map.get(key).and_then(serde_json::Value::as_object) {
            let Some(new_inner) = new_map.get(key).and_then(serde_json::Value::as_object) else {
                return true;
            };
            if new_inner.is_empty() || new_inner.values().all(serde_json::Value::is_null) {
                return true;
            }
            for entity in ["discussion", "discussions", "pullRequest", "issue", "projectV2", "contributionsCollection"]
            {
                if old_inner.get(entity).is_some_and(serde_json::Value::is_object)
                    && !new_inner.get(entity).is_some_and(serde_json::Value::is_object)
                {
                    return true;
                }
            }
        }
    }
    lost_rows(&[old], &[new], false)
}

/// True when a list that had its rows, at any depth, is there without them now. It would look as if there were none.
/// `old` and `new` are everything at one place of the answers. The rows of a list count as one place, since they move.
/// `in_row` is true for everything below a list.
fn lost_rows(old: &[&serde_json::Value], new: &[&serde_json::Value], in_row: bool) -> bool {
    fn below<'a>(all: &[&'a serde_json::Value], key: &str) -> Vec<&'a serde_json::Value> {
        let found = all.iter().filter_map(|value| value.get(key));
        found.flat_map(|value| value.as_array().map_or_else(|| vec![value], |rows| rows.iter().collect())).collect()
    }
    let has_rows = |value: &&serde_json::Value| value.get("nodes").is_some_and(serde_json::Value::is_array);
    if old.iter().any(has_rows) && new.iter().any(|value| value.is_object() && !has_rows(value)) {
        return true;
    }
    let keys: std::collections::BTreeSet<&String> =
        old.iter().filter_map(|value| value.as_object()).flat_map(|map| map.keys()).collect();
    keys.into_iter().any(|key| {
        // A whole list can't be missed in a row, which may be of another kind than the one before.
        if !in_row
            && let ([old], [new]) = (old, new)
            && new.is_object()
            && new.get(key).is_none_or(serde_json::Value::is_null)
            && old[key.as_str()]["nodes"].as_array().is_some_and(|rows| !rows.is_empty())
        {
            return true;
        }
        let list = old.iter().any(|value| value.get(key).is_some_and(serde_json::Value::is_array));
        lost_rows(&below(old, key), &below(new, key), in_row || list)
    })
}

/// Endpoints where 404 means "none configured" rather than an error.
fn empty_on_404(path: &str) -> Option<&'static str> {
    let base = path.split('?').next().unwrap_or(path);
    if base.starts_with("/orgs/") && base.ends_with("/issue-types") {
        Some("[]")
    } else if (base.contains("/issues/") && base.ends_with("/parent")) || base.ends_with("/agent-merge")
        // No website is published.
        || (base.starts_with("/repos/") && base.ends_with("/pages") && base.split('/').count() == 5)
    {
        Some("null")
    } else if base.ends_with("/vulnerability-alerts") {
        // On is 204, off is 404.
        Some("false")
    } else if base.starts_with("/repos/")
        && ((base.ends_with("/readme") && base.split('/').count() == 5)
            || base.ends_with("/.github/contents/profile/README.md"))
    {
        // A repository or profile without a README returns 404.
        Some("")
    } else if base.starts_with("/repos/") && base.ends_with("/contents/.github/ISSUE_TEMPLATE") {
        // A repository without issue forms has no template folder.
        Some("[]")
    } else {
        None
    }
}

pub(crate) fn log_failure(error: &ApiError, outbox: bool) {
    use ApiError::*;
    let (kind, status) = match error {
        Offline(_) => ("offline", 0),
        SignedOut => ("signed_out", 0),
        RateLimited { .. } => ("rate_limited", 0),
        AppBlocked(_) => ("blocked", 0),
        NeedsSso { .. } => ("sso", 0),
        NeedsScope(_) => ("scope", 0),
        ReadOnly => ("read_only", 0),
        Gh(_) => ("gh", 0),
        NotFound => ("not_found", 404),
        NotReady(_) => ("not_ready", 0),
        Status { status, .. } => ("refused", *status),
        Disk(_) | Unreadable(_) => ("file", 0),
        Canceled => ("canceled", 0),
        Decode(_) => ("decode", 0),
        Session(_) => ("session", 0),
    };
    let what = if outbox { "Outbox change failed" } else { "GitHub request failed" };
    report::log::line(what, &[(kind, 1), ("status", status.into())]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_answer_is_no_refusal() {
        let refused =
            |status, message: &str| PageError::from(&ApiError::Status { status, message: message.into() }).refused;
        assert!(refused(200, "Semantic search is not available"));
        assert!(!refused(200, "Something went wrong while executing your query. Please include `A1` when reporting."));
        assert!(!refused(502, "Bad gateway"));
    }

    #[test]
    fn empty_graph_answer_is_detected_against_cached_page() {
        let old = serde_json::json!({ "repository": { "viewerPermission": "WRITE", "discussion": { "number": 1 } } });
        assert!(lost_cached_graph(&old, &serde_json::json!({})));
        assert!(lost_cached_graph(&old, &serde_json::json!({ "repository": null })));
        assert!(lost_cached_graph(
            &old,
            &serde_json::json!({ "repository": { "viewerPermission": "WRITE", "discussion": null } })
        ));
        assert!(!lost_cached_graph(&old, &old));
        let list = |nodes| serde_json::json!({ "repository": { "discussions": { "totalCount": 1, "nodes": nodes } } });
        assert!(lost_cached_graph(&list(serde_json::json!([1])), &list(serde_json::Value::Null)));
        assert!(!lost_cached_graph(&list(serde_json::json!([1])), &list(serde_json::json!([]))));
    }

    #[test]
    fn rows_are_missed_at_any_depth() {
        use serde_json::{Value, json};
        let issues = |list: Value| json!({ "list": list, "repository": { "viewerPermission": "READ" } });
        let project = |items: Value| json!({ "repositoryOwner": { "projectV2": { "title": "Plan", "items": items } } });
        let talk = |replies: Value| json!({ "repository": { "discussion": { "comments": { "nodes": [{ "id": 1 }, { "id": 2, "replies": replies }] } } } });
        let places: [&dyn Fn(Value) -> Value; 3] = [&issues, &project, &talk];
        for (i, at) in places.into_iter().enumerate() {
            let old = at(json!({ "totalCount": 2, "nodes": [{ "id": 1 }, { "id": 2 }] }));
            for broken in [json!({ "totalCount": 2 }), json!({ "totalCount": 2, "nodes": null }), json!({})] {
                assert!(lost_cached_graph(&old, &at(broken.clone())), "{i} {broken}");
            }
            for fine in [json!({ "totalCount": 0, "nodes": [] }), json!({ "totalCount": 1, "nodes": [{ "id": 9 }] })] {
                assert!(!lost_cached_graph(&old, &at(fine.clone())), "{i} {fine}");
            }
            // A whole list doesn't vanish from its page. A row may be of another kind, without one.
            assert_eq!(lost_cached_graph(&old, &at(Value::Null)), i < 2, "{i}");
        }
        // The only card was an issue with labels, and is a draft now.
        let card = |card: Value| project(json!({ "nodes": [{ "content": card }] }));
        assert!(!lost_cached_graph(&card(json!({ "labels": { "nodes": [1] } })), &card(json!({ "title": "Draft" }))));
        // The last row may go, and the last of its replies too.
        let none = json!({ "repository": { "discussion": { "comments": { "nodes": [] } } } });
        assert!(!lost_cached_graph(&talk(json!({ "nodes": [1] })), &none));
    }

    #[test]
    fn a_deleted_comment_loses_its_versions() {
        let old = serde_json::json!({ "node": { "userContentEdits": { "nodes": [{ "id": "a" }] } } });
        assert!(!lost_cached_graph(&old, &serde_json::json!({ "node": null })));
        assert!(lost_cached_graph(&old, &serde_json::json!({})));
        assert!(lost_cached_graph(&old, &serde_json::json!({ "node": { "userContentEdits": {} } })));
    }

    #[test]
    fn prefetch_point_runs_one_at_a_time_and_skips_fresh_entries() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(store::Store::open(&dir.path().join("oxel.db")).unwrap());
        let user: github::models::User =
            serde_json::from_value(serde_json::json!({ "id": 1, "login": "mona", "avatar_url": "" })).unwrap();
        store.save_account(&user).unwrap();
        let vault = Arc::new(github::vault::MemoryVault::default());
        let mut config = crate::Config::new(dir.path().into());
        config.api = "http://127.0.0.1:1".into();
        let desk = Arc::new(crate::gh::Desk::new(store.clone(), &config));
        let inner = crate::Inner {
            handed_off: Default::default(),
            store: store.clone(),
            desk,
            vault,
            config,
            state: std::sync::Mutex::default(),
            pages: std::sync::Mutex::default(),
            wake: std::sync::Condvar::new(),
            drawings: crate::drawings::Drawings::default(),
            wikis: crate::wiki::Clones::default(),
        };
        let first = Want::One("/repos/acme/one".into());
        let second = Want::One("/repos/acme/two".into());
        let fresh = Want::One("/repos/acme/fresh".into());
        store.save_page(1, &fresh.key(), "{}", None, None).unwrap();

        inner.prefetch_point(1, vec![fresh, first], 300);
        inner.prefetch_point(1, vec![second.clone()], 300);
        {
            let state = inner.state();
            let tracked: Vec<_> = state.point_prefetch.iter().map(|(_, k)| k.as_str()).collect();
            assert_eq!(tracked, vec!["/repos/acme/one"]);
        }

        // Once the first target finishes, a new link may be queued.
        inner.state().point_prefetch.clear();
        inner.prefetch_point(1, vec![second], 300);
        let state = inner.state();
        let tracked: Vec<_> = state.point_prefetch.iter().map(|(_, k)| k.as_str()).collect();
        assert_eq!(tracked, vec!["/repos/acme/two"]);
    }

    #[test]
    fn rest_pagination_prunes_stale_tail_pages_after_page_two() {
        use github::{
            auth::{Tokens, now},
            models::User,
            vault::{MemoryVault, Vault},
        };

        let github = testkit::FakeGitHub::start();
        let access = github.add_user(1, "ana");
        let vault = Arc::new(MemoryVault::default());
        vault
            .save(1, &Tokens { access, refresh: None, expires_at: Some(now() + 9999), scopes: String::new() })
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(store::Store::open(&dir.path().join("oxel.db")).unwrap());
        store.save_account(&User { id: 1, login: "ana".into(), ..Default::default() }).unwrap();

        let p1 = "/repos/acme/one/tags?per_page=100";
        let p2 = "/repos/acme/one/tags?per_page=100&page=2";
        // Pre-seed a stale 3rd page as if the list previously had 3 pages.
        store.save_page(1, &format!("{p1}#3"), r#"[{"name":"old"}]"#, None, None).unwrap();
        let link = format!("<{}{p2}>; rel=\"next\"", github.url());
        github.set_with_headers(p1, serde_json::json!([{"name":"v2"}]), &[("link", &link)]);
        github.set(p2, serde_json::json!([{"name":"v1"}]));

        let mut config = crate::Config::new(dir.path().into());
        config.api = github.url();
        config.web = github.url();
        let engine = crate::Engine::start(store.clone(), vault, config);
        let changes = store.changes();
        engine.want(1, Want::Rest(p1.into()), Priority::Now, 0);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while store.page(1, &format!("{p1}#3")).unwrap().is_some() {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(!left.is_zero(), "stale #3 tail page was not pruned");
            let _ = changes.recv_blocking();
        }
        assert!(store.page(1, &format!("{p1}#2")).unwrap().is_some());
    }
}
