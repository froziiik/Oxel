//! The engine against a fake GitHub.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use github::{
    auth::{Tokens, now},
    vault::{MemoryVault, Vault, VaultError},
};
use serde_json::{Value, json};
use store::{Change, ItemState, OutboxState, Store};
use sync::{Action, Config, Engine, Health, Priority, SignIn, Want, actions::RunChange, releases::ReleaseChange};
use testkit::FakeGitHub;

struct World {
    github: FakeGitHub,
    vault: Arc<MemoryVault>,
    dir: tempfile::TempDir,
}

impl World {
    fn new() -> Self {
        let github = FakeGitHub::start();
        github.on_graphql("issueOrPullRequest", json!({ "data": {} }));
        Self { github, vault: Arc::default(), dir: tempfile::tempdir().unwrap() }
    }

    /// A world where account 1 already signed in.
    fn signed_in() -> Self {
        let world = Self::new();
        let access = world.github.add_user(1, "ana");
        world.vault.save(1, &tokens(&access)).unwrap();
        world
    }

    fn store(&self) -> Arc<Store> {
        Arc::new(Store::open(&self.dir.path().join("oxel.db")).unwrap())
    }

    fn engine(&self, store: &Arc<Store>, edit: impl FnOnce(&mut Config)) -> Arc<Engine> {
        let mut config = Config::new(self.dir.path().into());
        config.web = self.github.url();
        config.api = self.github.url();
        config.poll_every = Duration::from_millis(50);
        edit(&mut config);
        Arc::new(Engine::start(store.clone(), self.vault.clone(), config))
    }

    fn count(&self, method: &str, start: &str) -> usize {
        self.github.requests().iter().filter(|r| r.method == method && r.path.starts_with(start)).count()
    }
}

fn tokens(access: &str) -> Tokens {
    Tokens { access: access.into(), refresh: None, expires_at: Some(now() + 9999), scopes: String::new() }
}

fn note(id: u32, at: &str) -> Value {
    json!({
        "id": id.to_string(), "unread": true, "reason": "mention", "updated_at": at,
        "subject": { "title": format!("Change {id}"), "url": format!("https://api.github.com/repos/o/r/pulls/{id}"), "type": "PullRequest" },
        "repository": { "full_name": "o/r", "owner": { "login": "o" } }
    })
}

#[track_caller]
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(5), "waited too long for: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn signs_in_and_shows_the_inbox() {
    let world = World::new();
    world.github.add_user(1, "ana");
    world.github.set("/notifications", json!([note(7, "2026-02-01T00:00:00Z")]));
    world.github.on_graphql(
        "issueOrPullRequest",
        json!({ "data": { "r0": { "item": { "__typename": "PullRequest", "title": "Change 7", "state": "MERGED",
            "isDraft": false, "updatedAt": "2026-02-01T00:00:00Z", "author": { "login": "ben" } } } } }),
    );
    world.github.approve_sign_in_after(2, 1);
    let store = world.store();
    let engine = world.engine(&store, |_| {});

    let progress = engine.sign_in();
    assert!(matches!(progress.recv_blocking(), Ok(SignIn::Code { code, .. }) if code == "ABCD-1234"));
    assert_eq!(progress.recv_blocking(), Ok(SignIn::Done { account: 1, login: "ana".into() }));

    until("the merged pull request", || {
        store.inbox(None).unwrap().first().is_some_and(|t| t.state == ItemState::Merged && t.author == "ben")
    });
    assert!(world.vault.load(1).unwrap().unwrap().refresh.is_some());
    until("a healthy status", || engine.status(1).health == Health::Fine);
}

#[test]
fn signing_in_again_adds_a_permission_and_asks_anew() {
    let world = World::new();
    let access = world.github.add_user(1, "ana");
    let old = Tokens { scopes: "notifications,read:org,repo".into(), ..tokens(&access) };
    world.vault.save(1, &old).unwrap();
    let store = world.store();
    let engine = world.engine(&store, |_| {});
    // `has_scope` is `None` for a moment whenever a request holds the session, so wait for each answer.
    until("the old permission", || engine.has_scope(1, "repo") == Some(true));
    until("the missing permission", || engine.has_scope(1, "read:user") == Some(false));
    // A page needs its account, which is saved a moment later.
    until("the account", || !store.accounts().unwrap().is_empty());
    store.save_page(1, "k", "[1]", None, None).unwrap();

    world.github.approve_sign_in_after(0, 1);
    let progress = engine.sign_in();
    assert!(matches!(progress.recv_blocking(), Ok(SignIn::Code { .. })));
    assert_eq!(progress.recv_blocking(), Ok(SignIn::Done { account: 1, login: "ana".into() }));
    until("the new permission", || engine.has_scope(1, "read:user") == Some(true));
    assert_eq!(store.page(1, "k").unwrap().unwrap().fetched_at, 0);
}

#[test]
fn every_account_comes_back_after_the_cache_is_deleted() {
    let world = World::signed_in();
    let access = world.github.add_user(2, "ben");
    world.vault.save(2, &tokens(&access)).unwrap();
    world.github.set("/notifications", json!([note(7, "2026-02-01T00:00:00Z")]));
    let store = world.store();
    let engine = world.engine(&store, |_| {});
    until("both accounts", || store.accounts().unwrap().len() == 2);
    until("both inboxes", || (1..=2).all(|account| engine.status(account).health == Health::Fine));
    assert_eq!(store.inbox(None).unwrap().len(), 2);
}

#[test]
fn opens_offline_after_a_restart_and_recovers() {
    let world = World::signed_in();
    world.github.set("/notifications", json!([note(1, "2026-01-01T00:00:00Z")]));
    let store = world.store();
    let engine = world.engine(&store, |_| {});
    until("the first inbox", || store.inbox(None).unwrap().len() == 1);
    drop(engine);
    drop(store);

    world.github.set_offline(true);
    let store = world.store();
    assert_eq!(store.inbox(None).unwrap().len(), 1, "readable before any thread has run");
    let engine = world.engine(&store, |_| {});
    until("noticing the outage", || engine.status(1).health == Health::Offline);
    assert_eq!(store.inbox(None).unwrap().len(), 1);

    world.github.set("/notifications", json!([note(2, "2026-02-01T00:00:00Z"), note(1, "2026-01-01T00:00:00Z")]));
    world.github.set_offline(false);
    until("the news", || store.inbox(None).unwrap().len() == 2);
}

#[test]
fn polling_without_news_is_free_and_silent() {
    let world = World::signed_in();
    world.github.set("/notifications", json!([note(1, "2026-01-01T00:00:00Z")]));
    let store = world.store();
    let engine = world.engine(&store, |_| {});
    until("a few polls", || world.count("GET", "/notifications") > 3);
    let polls: Vec<_> = world.github.requests().into_iter().filter(|r| r.path.starts_with("/notifications")).collect();
    assert_eq!(polls[0].status, 200);
    assert!(polls[1..].iter().all(|r| r.status == 304));
    // The unread pull request is fetched ahead, once.
    until("everything ahead", || world.count("GET", "/repos/o/r/issues/1/timeline") == 1);
    std::thread::sleep(Duration::from_millis(50));
    let changes = store.changes();
    let seen = world.count("GET", "/notifications");
    until("another poll", || world.count("GET", "/notifications") > seen + 1);
    while let Ok(change) = changes.try_recv() {
        assert_eq!(change, Change::Status(1));
    }
    assert_eq!(world.count("GET", "/repos/o/r/issues/1/timeline"), 1);
    let looked_up = world.github.requests().iter().filter(|r| r.body.contains("issueOrPullRequest")).count();
    assert_eq!(looked_up, 1, "an unreadable pull request is asked for once");
    drop(engine);
}

#[test]
fn a_token_that_ran_out_is_renewed_once_for_everyone() {
    let world = World::signed_in();
    // Sign in for real to get a refresh token.
    world.github.approve_sign_in_after(0, 1);
    world.github.set("/notifications", json!([]));
    let store = world.store();
    let engine = world.engine(&store, |c| c.poll_every = Duration::from_secs(60));
    let progress = engine.sign_in();
    while !matches!(progress.recv_blocking().unwrap(), SignIn::Done { .. }) {}
    let old = world.vault.load(1).unwrap().unwrap();
    until("the first poll", || engine.status(1).synced_at.is_some());

    world.github.expire(&old.access);
    world.github.clear_requests();
    for n in 0..12 {
        world.github.set(&format!("/thing/{n}"), json!({ "n": n }));
        engine.want(1, Want::rest(format!("/thing/{n}")), Priority::Now, 0);
    }
    until("every page", || (0..12).all(|n| store.page(1, &format!("/thing/{n}")).unwrap().is_some()));
    assert_eq!(world.count("POST", "/login/oauth/access_token"), 1);
    assert_ne!(world.vault.load(1).unwrap().unwrap().access, old.access, "saved for the next start");
}

#[test]
fn a_dead_sign_in_says_so_and_keeps_the_cache() {
    let world = World::signed_in();
    world.github.set("/notifications", json!([note(1, "2026-01-01T00:00:00Z")]));
    let store = world.store();
    let engine = world.engine(&store, |_| {});
    until("the first inbox", || store.inbox(None).unwrap().len() == 1);
    world.github.expire(&world.vault.load(1).unwrap().unwrap().access);
    until("signed out", || engine.status(1).health == Health::SignedOut);
    assert_eq!(store.inbox(None).unwrap().len(), 1);
}

#[test]
fn changes_show_at_once_and_a_refusal_undoes_them() {
    let world = World::signed_in();
    world.github.set("/notifications", json!([note(2, "2026-02-01T00:00:00Z"), note(1, "2026-01-01T00:00:00Z")]));
    world.github.on_write("PATCH", "/notifications/threads/1", 403, json!({ "message": "No." }));
    world.github.on_write("PATCH", "/notifications/threads/2", 205, json!(null));
    let store = world.store();
    let engine = world.engine(&store, |_| {});
    until("the inbox", || store.inbox(None).unwrap().len() == 2);
    let unread = |id: &str| store.inbox(None).unwrap().iter().find(|t| t.id == id).unwrap().unread;

    engine.act(1, Action::MarkRead { thread: "1".into() }).unwrap();
    until("the refusal", || store.outbox(None).unwrap().first().is_some_and(|e| e.state == OutboxState::Failed));
    assert!(unread("1"), "rolled back");
    assert!(store.outbox(None).unwrap()[0].error.as_deref().unwrap().contains("No."));

    engine.act(1, Action::MarkRead { thread: "2".into() }).unwrap();
    assert!(!unread("2"), "visible before GitHub answers");
    until("sent", || store.outbox(None).unwrap().len() == 1);
    assert_eq!(world.count("PATCH", "/notifications/threads/2"), 1);
}

#[test]
fn everything_is_read_at_once_and_a_refusal_brings_back_what_was_unread() {
    let world = World::signed_in();
    let mut read = note(1, "2026-01-01T00:00:00Z");
    read["unread"] = json!(false);
    let (old, new) = (note(2, "2026-02-01T00:00:00Z"), note(3, "2026-03-01T00:00:00Z"));
    world.github.set("/notifications", json!([new, old, read]));
    world.github.on_write("PUT", "/notifications", 403, json!({ "message": "No." }));
    world.github.on_write("PUT", "/repos/o/r/notifications", 202, json!({ "message": "Later." }));
    let store = world.store();
    let engine = world.engine(&store, |_| {});
    until("the inbox", || store.inbox(None).unwrap().len() == 3);
    let unread =
        || -> Vec<String> { store.inbox(None).unwrap().into_iter().filter(|t| t.unread).map(|t| t.id).collect() };
    // 3 has news from after the list was shown.
    let all = |repo: Option<&str>| Action::MarkAllRead {
        repo: repo.map(Into::into),
        up_to: "2026-02-15T00:00:00Z".into(),
        threads: vec!["2".into(), "3".into()],
    };
    engine.act(1, all(None)).unwrap();
    until("the refusal", || store.outbox(None).unwrap().first().is_some_and(|e| e.state == OutboxState::Failed));
    assert_eq!(unread(), ["3", "2"], "1 was read before");

    engine.act(1, all(Some("o/r"))).unwrap();
    assert_eq!(unread(), ["3"], "visible before GitHub answers");
    until("sent", || store.outbox(None).unwrap().len() == 1);
    assert_eq!(unread(), ["3"]);
    let sent = world.github.requests().into_iter().find(|r| r.path == "/repos/o/r/notifications").unwrap();
    assert!(sent.body.contains("2026-02-15T00:00:00Z"));
}

#[test]
fn read_only_mode_never_writes() {
    let world = World::signed_in();
    world.github.set("/notifications", json!([note(1, "2026-01-01T00:00:00Z")]));
    let store = world.store();
    let engine = world.engine(&store, |c| c.read_only = true);
    until("the inbox", || store.inbox(None).unwrap().len() == 1);
    engine.act(1, Action::MarkDone { thread: "1".into() }).unwrap();
    until("the refusal", || store.outbox(None).unwrap().first().is_some_and(|e| e.state == OutboxState::Failed));
    let writes =
        world.github.requests().iter().any(|r| !matches!((&*r.method, &*r.path), ("GET", _) | (_, "/graphql")));
    assert!(!writes);
}

#[test]
fn long_lists_are_put_back_together() {
    let world = World::signed_in();
    world.github.set("/notifications", json!([]));
    let next = format!("<{}/files?page=2>; rel=\"next\"", world.github.url());
    world.github.set("/files?page=2", json!([3]));
    world.github.set_with_headers("/files?per_page=2", json!([1, 2]), &[("Link", &next)]);
    let store = world.store();
    let engine = world.engine(&store, |_| {});
    let key = "/files?per_page=2";
    until("the account", || engine.status(1).synced_at.is_some());
    engine.want(1, Want::rest(key), Priority::Now, 0);
    until("both pages", || store.list::<u8>(1, key).unwrap() == Some(vec![1, 2, 3]));

    engine.want(1, Want::rest("/missing"), Priority::Now, 0);
    until("the error", || engine.page_state(1, "/missing").error.is_some());
}

#[test]
fn a_reaction_far_down_the_list_is_found_again() {
    let world = World::signed_in();
    world.github.set("/notifications", json!([]));
    let at = "/repos/o/r/releases/5/reactions";
    let by = |id: u64, login: &str| json!({ "id": id, "content": "rocket", "user": { "login": login } });
    let first: Vec<Value> = (1..=100).map(|n| by(n, &format!("user{n}"))).collect();
    let next = format!("<{}{at}?per_page=100&page=2>; rel=\"next\"", world.github.url());
    world.github.set_with_headers(&format!("{at}?per_page=100"), json!(first), &[("Link", &next)]);
    world.github.set(&format!("{at}?per_page=100&page=2"), json!([by(101, "ana"), by(102, "ben")]));
    world.github.on_write("DELETE", &format!("{at}/101"), 204, Value::Null);
    let store = world.store();
    let engine = world.engine(&store, |_| {});
    until("the account", || engine.status(1).synced_at.is_some());
    let want = sync::releases::reactions("o/r", 5);
    engine.want(1, want.clone(), Priority::Now, 0);
    let who = || store.list::<Value>(1, &want.key()).unwrap().unwrap_or_default();
    until("everybody", || who().len() == 102);

    let change = ReleaseChange::React { id: 5, content: "rocket".into(), login: "ana".into(), on: false };
    engine.act(1, Action::Release { repo: "o/r".into(), change }).unwrap();
    assert!(!who().iter().any(|r| r["user"]["login"] == "ana"), "gone at once");
    until("the outbox", || store.outbox(None).unwrap().is_empty());
    assert_eq!(world.count("DELETE", &format!("{at}/101")), 1);
}

#[test]
fn artifacts_beyond_the_first_hundred_show_and_can_go() {
    let world = World::signed_in();
    world.github.set("/notifications", json!([]));
    let at = "/repos/o/r/actions/runs/7/artifacts?per_page=100";
    let page = |ids: std::ops::RangeInclusive<u64>| {
        let list: Vec<Value> = ids.map(|id| json!({ "id": id, "name": format!("file-{id}") })).collect();
        json!({ "total_count": 101, "artifacts": list })
    };
    let next = format!("<{}{at}&page=2>; rel=\"next\"", world.github.url());
    world.github.set_with_headers(at, page(1..=100), &[("Link", &next)]);
    world.github.set(&format!("{at}&page=2"), page(101..=101));
    world.github.on_write("DELETE", "/repos/o/r/actions/artifacts/101", 204, Value::Null);
    let store = world.store();
    let engine = world.engine(&store, |_| {});
    until("the account", || engine.status(1).synced_at.is_some());
    let want = sync::actions::artifacts("o/r", 7);
    engine.want(1, want.clone(), Priority::Now, 0);
    let list = || sync::automation::saved::<Value>(&store, 1, &want, "artifacts").unwrap_or_default();
    until("all artifacts", || list().len() == 101);

    let change = RunChange::DeleteArtifact { run: 7, artifact: 101 };
    engine.act(1, Action::Run { repo: "o/r".into(), change }).unwrap();
    assert!(!list().iter().any(|a| a["id"] == 101), "gone at once");
}

#[test]
fn every_review_thread_and_viewed_file_is_read() {
    let world = World::signed_in();
    world.github.set("/notifications", json!([]));
    let threads = |ids: std::ops::Range<u32>, next: Option<&str>| {
        let nodes: Vec<Value> = ids.map(|n| json!({ "id": format!("T{n}"), "isResolved": true })).collect();
        json!({ "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next }, "nodes": nodes })
    };
    let files = |ids: std::ops::Range<u32>, next: Option<&str>| {
        let nodes: Vec<Value> =
            ids.map(|n| json!({ "path": format!("{n}.rs"), "viewerViewedState": "VIEWED" })).collect();
        json!({ "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next }, "nodes": nodes })
    };
    let first = json!({ "id": "PR", "reviewThreads": threads(0..100, Some("t1")), "files": files(0..100, Some("f1")) });
    let second = json!({ "reviewThreads": threads(100..105, None), "files": files(100..200, Some("f2")) });
    let third = json!({ "files": files(200..230, None) });
    world.github.on_any(move |request| {
        let sent: Value = serde_json::from_str(&request.body).ok()?;
        let (query, with) = (sent["query"].as_str()?, &sent["variables"]);
        let data = if query.contains("query PullExtra") {
            json!({ "repository": { "pullRequest": first } })
        } else if query.contains("query PullMore") && with["files"] == "f1" && with["threads"] == "t1" {
            json!({ "node": second })
        } else if query.contains("query PullMore") && with["files"] == "f2" && with["moreThreads"] == false {
            json!({ "node": third })
        } else {
            return None;
        };
        Some((200, json!({ "data": data })))
    });
    let store = world.store();
    let engine = world.engine(&store, |_| {});
    until("the account", || engine.status(1).synced_at.is_some());
    let want = sync::wants::pull_extra("o/r", 5);
    engine.want(1, want.clone(), Priority::Now, 0);
    let saved = || store.page_as::<github::graph::PullExtraAnswer>(1, &want.key()).unwrap();
    until("the answer", || saved().is_some());
    let pull = saved().unwrap().repository.unwrap().pull_request.unwrap();
    assert_eq!(pull.review_threads.iter().filter(|t| t.is_resolved).count(), 105);
    assert_eq!(pull.files.iter().filter(|f| f.viewer_viewed_state == "VIEWED").count(), 230);
}

#[test]
fn the_token_never_goes_to_another_server() {
    let world = World::signed_in();
    world.github.set("/notifications", json!([]));
    let other = FakeGitHub::start();
    let store = world.store();
    let engine = world.engine(&store, |_| {});
    until("the account", || engine.status(1).synced_at.is_some());
    let wrong = format!("{}/user", other.url());
    engine.want(1, Want::rest(&wrong), Priority::Now, 0);
    until("the refusal", || engine.page_state(1, &wrong).error.is_some());
    assert!(other.requests().is_empty());
}

/// A Keychain that won't let go of anything.
struct Stubborn(Arc<MemoryVault>);

impl Vault for Stubborn {
    fn load(&self, account: u64) -> Result<Option<Tokens>, VaultError> {
        self.0.load(account)
    }
    fn save(&self, account: u64, tokens: &Tokens) -> Result<(), VaultError> {
        self.0.save(account, tokens)
    }
    fn delete(&self, _: u64) -> Result<(), VaultError> {
        Err(VaultError::Keychain("not yours".into()))
    }
    fn accounts(&self) -> Result<Vec<u64>, VaultError> {
        self.0.accounts()
    }
}

#[test]
fn a_failed_sign_out_says_so_and_keeps_the_account() {
    let world = World::signed_in();
    let store = world.store();
    let mut config = Config::new(world.dir.path().into());
    (config.web, config.api) = (world.github.url(), world.github.url());
    let engine = Arc::new(Engine::start(store.clone(), Arc::new(Stubborn(world.vault.clone())), config));
    until("the account", || !store.accounts().unwrap().is_empty());
    engine.sign_out(1);
    let why = VaultError::Keychain("not yours".into()).to_string();
    until("the reason", || engine.status(1).health == Health::StillSignedIn(why.clone()));
    assert_eq!(store.accounts().unwrap().len(), 1);
}

#[test]
fn signing_out_forgets_everything() {
    let world = World::signed_in();
    world.github.set("/notifications", json!([note(1, "2026-01-01T00:00:00Z")]));
    let store = world.store();
    let engine = world.engine(&store, |_| {});
    until("the inbox", || store.inbox(None).unwrap().len() == 1);
    engine.sign_out(1);
    until("an empty store", || store.accounts().unwrap().is_empty());
    assert!(store.inbox(None).unwrap().is_empty());
    assert!(world.vault.load(1).unwrap().is_none());
}

#[test]
fn an_invitation_is_answered_once_also_without_a_clear_reply_or_after_a_restart() {
    use sync::invitations::{Answer, Outcome, Sent};
    let world = World::signed_in();
    world.github.set("/notifications", json!([]));
    let list =
        json!([{ "id": 7, "repository": { "full_name": "o/r" } }, { "id": 8, "repository": { "full_name": "o/s" } }]);
    let at = |id: u64| format!("/user/repository_invitations/{id}");
    world.github.on_write("PATCH", &at(7), 502, json!({ "message": "Oops." }));
    world.github.on_write("DELETE", &at(8), 204, json!(null));
    world.github.on_write("PATCH", &at(9), 403, json!({ "message": "No." }));
    let store = world.store();
    let engine = world.engine(&store, |_| {});
    let answer = |engine: &Engine, answer| engine.answer_invitation(1, answer).recv_blocking().unwrap();
    let sent = |method: &str, id| world.count(method, &at(id));
    until("the account", || engine.status(1).synced_at.is_some());

    // No clear reply, and the list can't be read: it stays unsure, and nothing is sent again.
    assert_eq!(answer(&engine, Answer::AcceptRepo(7)), Outcome::Unknown);
    assert_eq!(answer(&engine, Answer::AcceptRepo(7)), Outcome::Already);
    assert_eq!(answer(&engine, Answer::DeclineRepo(7)), Outcome::Already);
    drop(engine);
    let engine = world.engine(&store, |_| {});
    // Looking right after the start waits for the account. The list still can't be read.
    engine.settle_invitations(1).recv_blocking().unwrap();
    assert_eq!(engine.answered_invitations(1).get("repo:7"), Some(&Sent::Unsure));
    assert_eq!(answer(&engine, Answer::AcceptRepo(7)), Outcome::Already);
    assert_eq!((sent("PATCH", 7), sent("DELETE", 7)), (1, 0));

    // GitHub still lists it, so it may be answered again. Looking sends nothing.
    world.github.set("/user/repository_invitations", list);
    engine.settle_invitations(1).recv_blocking().unwrap();
    assert!(engine.answered_invitations(1).is_empty());
    assert_eq!(sent("PATCH", 7), 1);
    assert_eq!(answer(&engine, Answer::AcceptRepo(7)), Outcome::NotDone);

    // It left the list although the reply was unclear: it was done.
    world.github.set("/user/repository_invitations", json!([]));
    assert_eq!(answer(&engine, Answer::AcceptRepo(7)), Outcome::Done);
    assert_eq!(sent("PATCH", 7), 3);

    assert_eq!(answer(&engine, Answer::DeclineRepo(8)), Outcome::Done);
    assert_eq!(answer(&engine, Answer::DeclineRepo(8)), Outcome::Already);
    assert_eq!(sent("DELETE", 8), 1);
    assert!(matches!(answer(&engine, Answer::AcceptRepo(9)), Outcome::Refused(why) if why.contains("No.")));
    assert!(!engine.answered_invitations(1).contains_key("repo:9"), "a refusal may be tried again");
}

#[test]
fn page_state_refused_for_422_only() {
    let world = World::signed_in();
    world.github.set("/notifications", json!([]));
    world.github.fail_next("GET", "/err/422", 422, &[], json!({"message": "Unprocessable"}));
    world.github.fail_next("GET", "/err/429", 429, &[("Retry-After", "60")], json!({"message": "Too many"}));
    world.github.fail_next("GET", "/err/500", 500, &[], json!({"message": "Boom"}));
    let store = world.store();
    let engine = world.engine(&store, |_| {});
    until("the account", || engine.status(1).synced_at.is_some());

    for path in ["/err/422", "/err/429", "/err/500"] {
        engine.want(1, Want::One(path.into()), Priority::Now, 0);
        until(path, || {
            let s = engine.page_state(1, path);
            !s.loading && s.error.is_some()
        });
    }
    assert!(engine.page_state(1, "/err/422").refused);
    assert!(!engine.page_state(1, "/err/429").refused);
    assert!(!engine.page_state(1, "/err/500").refused);
    drop(engine);

    let offline = world.engine(&store, |c| {
        c.api = "http://127.0.0.1:1".into();
        c.web = "http://127.0.0.1:1".into();
    });
    offline.want(1, Want::One("/err/offline".into()), Priority::Now, 0);
    until("offline error", || {
        let s = offline.page_state(1, "/err/offline");
        !s.loading && s.error.is_some()
    });
    assert!(!offline.page_state(1, "/err/offline").refused);
}
