//! Deleting an issue and moving it go out once, whatever happens on the way.

use std::{
    io::{Read, Write},
    net::TcpListener,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use github::{
    auth::{Tokens, now},
    models::User,
    vault::{MemoryVault, Vault},
};
use serde_json::{Value, json};
use store::{OutboxEntry, OutboxState, Store};
use sync::{
    Action, Config, Created, Edit, Engine, Priority,
    issue_fate::{self, IssueFate, UNKNOWN},
    wants,
};
use testkit::FakeGitHub;

const REPO: &str = "acme/rocket";
const NUMBER: u64 = 38;
const ID: &str = "I_acme_rocket_38";

#[track_caller]
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "waited too long: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn open(dir: &Path) -> Arc<Store> {
    let store = Arc::new(Store::open(&dir.join("oxel.db")).unwrap());
    store.save_account(&User { id: 1, login: "mona-dev".into(), ..Default::default() }).unwrap();
    store
}

fn engine(store: &Arc<Store>, dir: &Path, url: &str) -> Engine {
    let vault = Arc::new(MemoryVault::default());
    let tokens =
        Tokens { access: "demo-1".into(), refresh: None, expires_at: Some(now() + 9999), scopes: String::new() };
    vault.save(1, &tokens).unwrap();
    let mut config = Config::new(dir.into());
    (config.web, config.api) = (url.into(), url.into());
    config.poll_every = Duration::from_secs(60);
    Engine::start(store.clone(), vault, config)
}

/// What asks for a change, as GitHub got it.
fn changes(github: &FakeGitHub) -> Vec<Value> {
    let sent = github.requests().into_iter().filter(|r| r.method == "POST" && r.path == "/graphql");
    sent.filter_map(|r| serde_json::from_str::<Value>(&r.body).ok())
        .filter(|v| v["query"].as_str().is_some_and(|q| q.starts_with("mutation")))
        .collect()
}

fn delete() -> IssueFate {
    IssueFate::Delete { id: ID.into() }
}

fn failed(store: &Store) -> Option<OutboxEntry> {
    store.outbox(None).unwrap().into_iter().find(|e| e.state == OutboxState::Failed)
}

/// Whether GitHub agreed. A refusal ends the test at once.
#[track_caller]
fn answered(store: &Store) -> bool {
    assert_eq!(failed(store).and_then(|e| e.error), None);
    store.outbox(None).unwrap().is_empty()
}

fn queue(store: &Store, fate: IssueFate) -> i64 {
    let action = Action::edit(REPO, NUMBER, Edit::Fate(fate));
    store.queue(1, &serde_json::to_string(&action).unwrap()).unwrap()
}

/// Long enough for a second try, which comes a second after the first.
fn wait_for_more() {
    thread::sleep(Duration::from_millis(2500));
}

#[test]
fn a_deleted_issue_leaves_the_page_and_the_lists() {
    let (github, dir) = (testkit::demo::start_on(0), tempfile::tempdir().unwrap());
    let store = open(dir.path());
    let engine = engine(&store, dir.path(), &github.url());
    until("the start", || !github.requests().is_empty());
    let list = wants::search("repo:acme/rocket is:issue", "updated", 1);
    let pages = [wants::issue(REPO, NUMBER), wants::issue_extra(REPO, NUMBER), wants::timeline(REPO, NUMBER)];
    for want in pages.iter().chain([&list]) {
        engine.want(1, want.clone(), Priority::Now, 0);
        until("a page", || store.page(1, &want.key()).unwrap().is_some());
    }
    let listed = || store.page(1, &list.key()).unwrap().unwrap().body.contains(ID);
    assert!(listed());
    assert!(engine.decide_issue(1, REPO, NUMBER, delete()).is_some());
    // Pressed again, here or in another tab.
    assert!(engine.decide_issue(1, "Acme/Rocket", NUMBER, delete()).is_none());
    until("the answer", || answered(&store));
    assert!(engine.decide_issue(1, REPO, NUMBER, delete()).is_none());
    assert!(!listed());
    for want in &pages {
        assert!(store.page(1, &want.key()).unwrap().is_none(), "{}", want.key());
    }
    assert_eq!(issue_fate::left(&store, "ACME/rocket", NUMBER).unwrap().to, None);
    wait_for_more();
    let sent = changes(&github);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["variables"]["input"], json!({ "issueId": ID }));
}

#[test]
fn a_moved_issue_says_where_it_is() {
    let (github, dir) = (testkit::demo::start_on(0), tempfile::tempdir().unwrap());
    let store = open(dir.path());
    let engine = engine(&store, dir.path(), &github.url());
    until("the start", || !github.requests().is_empty());
    let fate = IssueFate::Transfer { id: ID.into(), to: "acme/website".into(), to_id: "R_102".into() };
    engine.decide_issue(1, REPO, NUMBER, fate).unwrap();
    until("the answer", || answered(&store));
    let to = issue_fate::left(&store, REPO, NUMBER).unwrap().to;
    let to: Created = to.unwrap();
    assert_eq!((to.repo.as_str(), to.is_pr), ("acme/website", false));
    let there = wants::issue(&to.repo, to.number);
    engine.want(1, there.clone(), Priority::Now, 0);
    until("the issue at its new place", || store.page(1, &there.key()).unwrap().is_some());
    let sent = changes(&github);
    assert_eq!(sent.len(), 1);
    let input = json!({ "issueId": ID, "repositoryId": "R_102", "createLabelsIfMissing": true });
    assert_eq!(sent[0]["variables"]["input"], input);
}

#[test]
fn an_issue_that_somebody_else_moved_is_followed() {
    let github = testkit::demo::start_on(0);
    let (dir, elsewhere) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (store, theirs) = (open(dir.path()), open(elsewhere.path()));
    let (mine, other) = (engine(&store, dir.path(), &github.url()), engine(&theirs, elsewhere.path(), &github.url()));
    let old = wants::issue(REPO, NUMBER);
    mine.want(1, old.clone(), Priority::Now, 0);
    until("the issue", || store.page(1, &old.key()).unwrap().is_some());
    assert_eq!(issue_fate::left(&store, REPO, NUMBER), None);
    let fate = IssueFate::Transfer { id: ID.into(), to: "acme/website".into(), to_id: "R_102".into() };
    other.decide_issue(1, REPO, NUMBER, fate).unwrap();
    until("their move", || answered(&theirs));
    mine.want(1, old, Priority::Now, 0);
    until("the new place", || issue_fate::left(&store, REPO, NUMBER).is_some());
    let left = |store| issue_fate::left(store, REPO, NUMBER).unwrap().to;
    assert_eq!(left(&store), left(&theirs));
}

#[test]
fn a_repository_with_a_new_name_is_not_a_move() {
    let (github, dir) = (testkit::demo::start_on(0), tempfile::tempdir().unwrap());
    let store = open(dir.path());
    github.before(|request| {
        let api = "https://api.github.com/repos/acme/shuttle";
        match request.path.as_str() {
            "/repos/acme/rocket" => Some((200, json!({ "id": 101, "name": "shuttle", "full_name": "acme/shuttle" }))),
            "/repos/acme/rocket/issues/38" => {
                Some((200, json!({ "id": 38, "node_id": ID, "number": 38, "title": "T", "repository_url": api })))
            }
            _ => None,
        }
    });
    let engine = engine(&store, dir.path(), &github.url());
    let want = wants::issue(REPO, NUMBER);
    engine.want(1, want.clone(), Priority::Now, 0);
    until("the issue", || store.page(1, &want.key()).unwrap().is_some());
    assert!(github.requests().iter().any(|r| r.path == "/repos/acme/rocket"));
    assert_eq!(issue_fate::left(&store, REPO, NUMBER), None);
}

#[test]
fn a_refusal_changes_nothing_and_is_not_retried() {
    let (github, dir) = (testkit::demo::start_on(0), tempfile::tempdir().unwrap());
    let store = open(dir.path());
    let engine = engine(&store, dir.path(), &github.url());
    until("the start", || !github.requests().is_empty());
    let issue = wants::issue(REPO, NUMBER);
    engine.want(1, issue.clone(), Priority::Now, 0);
    until("the issue", || store.page(1, &issue.key()).unwrap().is_some());
    github.refuse_next_change("You can't delete this issue");
    engine.decide_issue(1, REPO, NUMBER, delete()).unwrap();
    until("the refusal", || failed(&store).is_some());
    let entry = failed(&store).unwrap();
    assert!(entry.error.as_deref().unwrap().contains("You can't delete this issue"));
    assert!(store.page(1, &issue.key()).unwrap().is_some());
    assert_eq!(issue_fate::left(&store, REPO, NUMBER), None);
    // The button of other changes does nothing for this one.
    engine.retry(&entry).unwrap();
    wait_for_more();
    assert_eq!(changes(&github).len(), 1);
    assert_eq!(failed(&store).unwrap().id, entry.id);
    // Asked again, the person may.
    engine.decide_issue(1, REPO, NUMBER, delete()).unwrap();
    until("the second answer", || answered(&store));
    assert_eq!(changes(&github).len(), 2);
}

#[test]
fn no_clear_answer_is_unknown_and_never_sent_again() {
    let fates = [delete(), IssueFate::Transfer { id: ID.into(), to: "acme/website".into(), to_id: "R_102".into() }];
    let timeout =
        json!({ "data": null, "errors": [{ "message": "Something went wrong while executing your query." }] });
    for (fate, (status, body)) in fates.into_iter().zip([(502, json!({})), (200, timeout)]) {
        let (github, dir) = (testkit::demo::start_on(0), tempfile::tempdir().unwrap());
        let store = open(dir.path());
        let first = engine(&store, dir.path(), &github.url());
        until("the start", || !github.requests().is_empty());
        github.on_any(move |request| {
            (request.path == "/graphql" && request.body.contains("mutation")).then(|| (status, body.clone()))
        });
        first.decide_issue(1, REPO, NUMBER, fate).unwrap();
        until("the failure", || failed(&store).is_some());
        assert_eq!(failed(&store).unwrap().error.as_deref(), Some(UNKNOWN));
        first.retry(&failed(&store).unwrap()).unwrap();
        wait_for_more();
        drop(first);
        let _second = engine(&store, dir.path(), &github.url());
        wait_for_more();
        assert_eq!(changes(&github).len(), 1);
        assert_eq!(failed(&store).unwrap().error.as_deref(), Some(UNKNOWN));
    }
}

/// Takes every request and hangs up on changes without a word.
#[test]
fn a_lost_connection_is_unknown_and_never_sent_again() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
            let (mut text, mut part) = (vec![], [0; 4096]);
            while let Ok(n @ 1..) = stream.read(&mut part) {
                text.extend_from_slice(&part[..n]);
            }
            if String::from_utf8_lossy(&text).contains("deleteIssue") {
                seen.fetch_add(1, Ordering::SeqCst);
                continue;
            }
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let first = engine(&store, dir.path(), &url);
    thread::sleep(Duration::from_millis(300));
    first.decide_issue(1, REPO, NUMBER, delete()).unwrap();
    until("the failure", || failed(&store).is_some());
    assert_eq!(failed(&store).unwrap().error.as_deref(), Some(UNKNOWN));
    wait_for_more();
    drop(first);
    let _second = engine(&store, dir.path(), &url);
    wait_for_more();
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

#[test]
fn without_a_connection_it_does_not_wait_for_one() {
    let port = testkit::quiet_port();
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let engine = engine(&store, dir.path(), &format!("http://127.0.0.1:{port}"));
    thread::sleep(Duration::from_millis(300));
    engine.decide_issue(1, REPO, NUMBER, delete()).unwrap();
    until("the failure", || failed(&store).is_some());
    assert_ne!(failed(&store).unwrap().error.as_deref(), Some(UNKNOWN));
    let github = testkit::demo::start_on(port);
    wait_for_more();
    assert!(changes(&github).is_empty());
}

#[test]
fn nothing_left_over_goes_out_after_a_restart() {
    for (state, unknown) in [(OutboxState::Sending, true), (OutboxState::Waiting, false)] {
        let (github, dir) = (testkit::demo::start_on(0), tempfile::tempdir().unwrap());
        let store = open(dir.path());
        let id = queue(&store, delete());
        store.set_outbox_state(1, id, state).unwrap();
        let _engine = engine(&store, dir.path(), &github.url());
        until("it to fail", || failed(&store).is_some());
        wait_for_more();
        assert!(changes(&github).is_empty());
        assert_eq!(failed(&store).unwrap().error.as_deref() == Some(UNKNOWN), unknown);
    }
}
