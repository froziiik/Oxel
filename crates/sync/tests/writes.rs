//! Outbox writes against a fake GitHub.

use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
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
use store::{OutboxState, Store};
use sync::{Action, Config, Edit, Engine, Health, LineComment, Priority, Verdict, wants};
use testkit::FakeGitHub;

const UNSURE: &str = "The connection broke while sending, so this may already be on GitHub. Check before trying again";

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
        world.github.set("/notifications", json!([]));
        world
    }

    fn store(&self) -> Arc<Store> {
        let store = Arc::new(Store::open(&self.dir.path().join("oxel.db")).unwrap());
        store.save_account(&User { id: 1, login: "ana".into(), ..Default::default() }).unwrap();
        store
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

#[track_caller]
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(5), "waited too long for: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn comment_posts_once_refetches_timeline_before_leaving_outbox() {
    let world = World::signed_in();
    let timeline_want = wants::timeline("o/r", 7);
    let timeline_key = timeline_want.key();
    world.github.set(&timeline_key, json!([]));
    world.github.on_write("POST", "/repos/o/r/issues/7/comments", 201, json!({ "id": 100 }));

    let store = world.store();
    let engine = world.engine(&store, |_| {});
    engine.want(1, timeline_want, Priority::Now, 0);
    until("initial timeline cached", || store.page(1, &timeline_key).unwrap().is_some());

    let posted = Arc::new(AtomicBool::new(false));
    let refetched_while_in_outbox = Arc::new(AtomicBool::new(false));
    {
        let store = store.clone();
        let timeline_key = timeline_key.clone();
        let posted = posted.clone();
        let refetched_while_in_outbox = refetched_while_in_outbox.clone();
        world.github.on_any(move |req| {
            if req.method == "POST" && req.path == "/repos/o/r/issues/7/comments" {
                posted.store(true, Ordering::SeqCst);
                return None;
            }
            if req.method == "GET" && req.path == timeline_key && posted.load(Ordering::SeqCst) {
                if !store.outbox(Some(1)).unwrap().is_empty() {
                    refetched_while_in_outbox.store(true, Ordering::SeqCst);
                }
                return Some((200, json!([{ "id": 100, "body": "hello" }])));
            }
            None
        });
    }

    engine.act(1, Action::edit("o/r", 7, Edit::Comment { body: "hello".into() })).unwrap();
    until("comment leaves outbox", || store.outbox(None).unwrap().is_empty());

    let posts: Vec<_> = world
        .github
        .requests()
        .into_iter()
        .filter(|r| r.method == "POST" && r.path == "/repos/o/r/issues/7/comments")
        .collect();
    assert_eq!(posts.len(), 1);
    assert_eq!(serde_json::from_str::<Value>(&posts[0].body).unwrap(), json!({ "body": "hello" }));
    assert!(refetched_while_in_outbox.load(Ordering::SeqCst), "timeline was not refetched before entry left outbox");
    assert!(store.page(1, &timeline_key).unwrap().unwrap().body.contains("\"hello\""));
}

#[test]
fn comment_502_is_not_retried_and_marks_unsure() {
    let world = World::signed_in();
    world.github.on_write("POST", "/repos/o/r/issues/7/comments", 502, json!({ "message": "Bad Gateway" }));
    let store = world.store();
    let engine = world.engine(&store, |_| {});

    engine.act(1, Action::edit("o/r", 7, Edit::Comment { body: "maybe sent".into() })).unwrap();
    until("comment marked failed", || {
        store.outbox(None).unwrap().first().is_some_and(|e| e.state == OutboxState::Failed)
    });

    // Let a couple of poll intervals pass to be sure it is not retried automatically.
    let polls = world.count("GET", "/notifications");
    until("two more polls", || world.count("GET", "/notifications") >= polls + 2);

    let outbox = store.outbox(None).unwrap();
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0].state, OutboxState::Failed);
    assert_eq!(outbox[0].error.as_deref(), Some(UNSURE));
    assert_eq!(world.count("POST", "/repos/o/r/issues/7/comments"), 1);
    drop(engine);
}

#[test]
fn comment_connection_drop_after_receive_is_not_retried_and_marks_unsure() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let posts = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let server = {
        let posts = posts.clone();
        let stop = stop.clone();
        thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.starts_with("POST /repos/o/r/issues/7/comments ") {
                    posts.fetch_add(1, Ordering::SeqCst);
                    // Drop the connection after receiving the comment without replying.
                    drop(stream);
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]",
                    );
                }
            }
        })
    };

    let dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(MemoryVault::default());
    vault.save(1, &tokens("fake-token")).unwrap();
    let store = Arc::new(Store::open(&dir.path().join("oxel.db")).unwrap());
    store.save_account(&User { id: 1, login: "ana".into(), ..Default::default() }).unwrap();

    let mut config = Config::new(dir.path().into());
    config.web = format!("http://{addr}");
    config.api = format!("http://{addr}");
    config.poll_every = Duration::from_millis(50);
    let engine = Arc::new(Engine::start(store.clone(), vault, config));

    engine.act(1, Action::edit("o/r", 7, Edit::Comment { body: "dropped".into() })).unwrap();
    until("comment marked failed", || {
        store.outbox(None).unwrap().first().is_some_and(|e| e.state == OutboxState::Failed)
    });

    let outbox = store.outbox(None).unwrap();
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0].state, OutboxState::Failed);
    assert_eq!(outbox[0].error.as_deref(), Some(UNSURE));
    assert_eq!(posts.load(Ordering::SeqCst), 1);

    drop(engine);
    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}

#[test]
fn comment_422_stays_failed_with_github_message() {
    let world = World::signed_in();
    world.github.on_write(
        "POST",
        "/repos/o/r/issues/7/comments",
        422,
        json!({ "message": "Validation Failed", "errors": [{ "message": "body is too long" }] }),
    );
    let store = world.store();
    let engine = world.engine(&store, |_| {});

    engine.act(1, Action::edit("o/r", 7, Edit::Comment { body: "x".into() })).unwrap();
    until("comment marked failed", || {
        store.outbox(None).unwrap().first().is_some_and(|e| e.state == OutboxState::Failed)
    });

    let outbox = store.outbox(None).unwrap();
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0].state, OutboxState::Failed);
    let error = outbox[0].error.as_deref().unwrap();
    assert!(error.contains("Validation Failed"), "unexpected error: {error}");
    assert!(error.contains("body is too long"), "unexpected error: {error}");
    assert_eq!(world.count("POST", "/repos/o/r/issues/7/comments"), 1);
    drop(engine);
}

#[test]
fn sending_entry_after_crash_becomes_failed_unsure_without_sending() {
    let world = World::signed_in();
    world.github.on_write("POST", "/repos/o/r/issues/7/comments", 201, json!({ "id": 1 }));
    let store = world.store();
    let action = serde_json::to_string(&Action::edit("o/r", 7, Edit::Comment { body: "mid-crash".into() })).unwrap();
    let id = store.queue(1, &action).unwrap();
    store.set_outbox_state(1, id, OutboxState::Sending).unwrap();

    let engine = world.engine(&store, |_| {});
    until("sending entry marked failed", || {
        store.outbox(None).unwrap().first().is_some_and(|e| e.state == OutboxState::Failed)
    });

    let outbox = store.outbox(None).unwrap();
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0].state, OutboxState::Failed);
    assert_eq!(outbox[0].error.as_deref(), Some(UNSURE));
    assert_eq!(world.count("POST", "/repos/o/r/issues/7/comments"), 0);
    drop(engine);
}

#[test]
fn offline_comment_waits_and_sends_once_when_github_comes_back() {
    let port = testkit::quiet_port();
    let dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(MemoryVault::default());
    vault.save(1, &tokens("offline-token")).unwrap();
    let store = Arc::new(Store::open(&dir.path().join("oxel.db")).unwrap());
    store.save_account(&User { id: 1, login: "ana".into(), ..Default::default() }).unwrap();

    let mut config = Config::new(dir.path().into());
    config.web = format!("http://127.0.0.1:{port}");
    config.api = format!("http://127.0.0.1:{port}");
    config.poll_every = Duration::from_millis(100);
    let engine = Arc::new(Engine::start(store.clone(), vault, config));

    engine.act(1, Action::edit("o/r", 7, Edit::Comment { body: "sent later".into() })).unwrap();
    until("engine notices offline", || engine.status(1).health == Health::Offline);

    let outbox = store.outbox(None).unwrap();
    assert_eq!(outbox.len(), 1);
    assert_ne!(outbox[0].state, OutboxState::Failed, "offline comment must stay waiting, not fail");

    let github = FakeGitHub::start_configured(port, |github| {
        github.add_user_with_token(1, "ana", "offline-token");
        github.set("/notifications", json!([]));
        github.on_write("POST", "/repos/o/r/issues/7/comments", 201, json!({ "id": 1 }));
    });

    until("comment sent after reconnect", || store.outbox(None).unwrap().is_empty());

    let posts: Vec<_> = github
        .requests()
        .into_iter()
        .filter(|r| r.method == "POST" && r.path == "/repos/o/r/issues/7/comments")
        .collect();
    assert_eq!(posts.len(), 1);
    assert_eq!(serde_json::from_str::<Value>(&posts[0].body).unwrap(), json!({ "body": "sent later" }));
    drop(engine);
}

#[test]
fn repeatable_edit_retries_after_502_and_succeeds() {
    let world = World::signed_in();
    world.github.fail_next("PATCH", "/repos/o/r/issues/7", 502, &[], json!({ "message": "Bad Gateway" }));
    world.github.on_write("PATCH", "/repos/o/r/issues/7", 200, json!({ "title": "Better title" }));
    let store = world.store();
    let engine = world.engine(&store, |_| {});

    engine.act(1, Action::edit("o/r", 7, Edit::Title { title: "Better title".into() })).unwrap();
    until("title edit succeeds after retry", || store.outbox(None).unwrap().is_empty());

    let patches: Vec<_> = world
        .github
        .requests()
        .into_iter()
        .filter(|r| r.method == "PATCH" && r.path == "/repos/o/r/issues/7")
        .collect();
    assert_eq!(patches.len(), 2);
    assert_eq!(patches[0].status, 502);
    assert_eq!(patches[1].status, 200);
    assert_eq!(serde_json::from_str::<Value>(&patches[1].body).unwrap(), json!({ "title": "Better title" }));
    drop(engine);
}

#[test]
fn retry_sends_failed_comment_again_and_discard_removes_without_sending() {
    let world = World::signed_in();
    world.github.fail_next("POST", "/repos/o/r/issues/7/comments", 502, &[], json!({ "message": "Bad Gateway" }));
    world.github.on_write("POST", "/repos/o/r/issues/7/comments", 201, json!({ "id": 1 }));
    world.github.on_write("POST", "/repos/o/r/issues/8/comments", 422, json!({ "message": "Locked" }));
    let store = world.store();
    let engine = world.engine(&store, |_| {});

    engine.act(1, Action::edit("o/r", 7, Edit::Comment { body: "try again".into() })).unwrap();
    until("first comment fails", || {
        store.outbox(None).unwrap().first().is_some_and(|e| e.state == OutboxState::Failed)
    });
    assert_eq!(world.count("POST", "/repos/o/r/issues/7/comments"), 1);

    let failed = store.outbox(None).unwrap().remove(0);
    engine.retry(&failed).unwrap();
    until("retried comment succeeds", || store.outbox(None).unwrap().is_empty());
    assert_eq!(world.count("POST", "/repos/o/r/issues/7/comments"), 2);

    engine.act(1, Action::edit("o/r", 8, Edit::Comment { body: "drop me".into() })).unwrap();
    until("second comment fails", || {
        store.outbox(None).unwrap().first().is_some_and(|e| e.state == OutboxState::Failed)
    });
    assert_eq!(world.count("POST", "/repos/o/r/issues/8/comments"), 1);

    let to_discard = store.outbox(None).unwrap().remove(0);
    store.set_outbox_state(1, to_discard.id, OutboxState::Sending).unwrap();
    assert!(engine.take_back(&to_discard).is_none());
    assert!(!engine.withdraw(&to_discard).unwrap());
    engine.discard(&to_discard).unwrap();
    assert_eq!(store.outbox(None).unwrap()[0].state, OutboxState::Sending);
    store.fail(1, to_discard.id, "refused").unwrap();
    let current = store.outbox(None).unwrap().remove(0);
    engine.discard(&current).unwrap();
    assert!(store.outbox(None).unwrap().is_empty());
    assert_eq!(world.count("POST", "/repos/o/r/issues/8/comments"), 1);
    drop(engine);
}

#[test]
fn a_comment_on_a_file_is_sent_once_without_lines() {
    let world = World::signed_in();
    world.github.on_write("POST", "/repos/o/r/pulls/7/comments", 201, json!({ "id": 1 }));
    let store = world.store();
    let engine = world.engine(&store, |_| {});
    let edit = Edit::FileComment { path: "src/lib.rs".into(), commit: "abc123".into(), body: "all of it".into() };
    engine.act(1, Action::edit("o/r", 7, edit)).unwrap();
    until("comment leaves outbox", || store.outbox(None).unwrap().is_empty());
    let sent = world.github.requests();
    let sent: Vec<_> = sent.iter().filter(|r| r.method == "POST" && r.path.ends_with("/pulls/7/comments")).collect();
    assert_eq!(sent.len(), 1);
    let body: Value = serde_json::from_str(&sent[0].body).unwrap();
    let want = json!({ "path": "src/lib.rs", "commit_id": "abc123", "subject_type": "file", "body": "all of it" });
    assert_eq!(body, want);
}

#[test]
fn review_posts_event_commit_and_line_comments_omitting_unset_start_fields() {
    let world = World::signed_in();
    world.github.on_write("POST", "/repos/o/r/pulls/7/reviews", 200, json!({ "id": 1 }));
    let store = world.store();
    let engine = world.engine(&store, |_| {});

    let review = Edit::Review {
        verdict: Verdict::Approve,
        body: "Looks good".into(),
        commit: "abc123".into(),
        comments: vec![
            LineComment {
                path: "src/lib.rs".into(),
                line: 10,
                side: "RIGHT".into(),
                start_line: None,
                start_side: None,
                body: "single line".into(),
            },
            LineComment {
                path: "src/main.rs".into(),
                line: 25,
                side: "RIGHT".into(),
                start_line: Some(20),
                start_side: Some("RIGHT".into()),
                body: "multi line".into(),
            },
        ],
    };
    engine.act(1, Action::edit("o/r", 7, review)).unwrap();
    until("review leaves outbox", || store.outbox(None).unwrap().is_empty());

    let posts: Vec<_> = world
        .github
        .requests()
        .into_iter()
        .filter(|r| r.method == "POST" && r.path == "/repos/o/r/pulls/7/reviews")
        .collect();
    assert_eq!(posts.len(), 1);
    let body: Value = serde_json::from_str(&posts[0].body).unwrap();
    assert_eq!(body["event"], "APPROVE");
    assert_eq!(body["body"], "Looks good");
    assert_eq!(body["commit_id"], "abc123");
    let comments = body["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 2);
    assert_eq!(comments[0], json!({ "path": "src/lib.rs", "line": 10, "side": "RIGHT", "body": "single line" }));
    assert!(comments[0].get("start_line").is_none());
    assert!(comments[0].get("start_side").is_none());
    assert_eq!(
        comments[1],
        json!({
            "path": "src/main.rs",
            "line": 25,
            "side": "RIGHT",
            "start_line": 20,
            "start_side": "RIGHT",
            "body": "multi line"
        })
    );
    drop(engine);
}

#[test]
fn merge_puts_method_title_message_and_sha() {
    let world = World::signed_in();
    world.github.on_write("PUT", "/repos/o/r/pulls/7/merge", 200, json!({ "merged": true }));
    let store = world.store();
    let engine = world.engine(&store, |_| {});

    let merge = Edit::Merge {
        method: "squash".into(),
        title: "Fix thing (#7)".into(),
        message: "Details here".into(),
        sha: "deadbeef".into(),
        bypass: false,
    };
    engine.act(1, Action::edit("o/r", 7, merge)).unwrap();
    until("merge leaves outbox", || store.outbox(None).unwrap().is_empty());

    let puts: Vec<_> = world
        .github
        .requests()
        .into_iter()
        .filter(|r| r.method == "PUT" && r.path == "/repos/o/r/pulls/7/merge")
        .collect();
    assert_eq!(puts.len(), 1);
    assert_eq!(
        serde_json::from_str::<Value>(&puts[0].body).unwrap(),
        json!({
            "merge_method": "squash",
            "commit_title": "Fix thing (#7)",
            "commit_message": "Details here",
            "sha": "deadbeef"
        })
    );
    drop(engine);
}

#[test]
fn read_only_mode_sends_none_of_these_edits() {
    let world = World::signed_in();
    let store = world.store();
    let engine = world.engine(&store, |c| c.read_only = true);

    let edits = [
        Edit::Comment { body: "hi".into() },
        Edit::Title { title: "New".into() },
        Edit::Review { verdict: Verdict::Approve, body: "ok".into(), commit: "abc".into(), comments: vec![] },
        Edit::Merge {
            method: "squash".into(),
            title: "t".into(),
            message: "m".into(),
            sha: "abc".into(),
            bypass: false,
        },
    ];
    for edit in edits {
        engine.act(1, Action::edit("o/r", 7, edit)).unwrap();
    }
    until("all edits fail in read-only mode", || {
        let outbox = store.outbox(None).unwrap();
        outbox.len() == 4 && outbox.iter().all(|e| e.state == OutboxState::Failed)
    });

    let writes = world.github.requests().iter().any(|r| r.method != "GET");
    assert!(!writes, "read-only mode sent a write request: {:?}", world.github.requests());
    drop(engine);
}

#[test]
fn a_comment_written_offline_waits_for_the_user_and_can_change_first() {
    let port = testkit::quiet_port();
    let dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(MemoryVault::default());
    vault.save(1, &tokens("held-token")).unwrap();
    let store = Arc::new(Store::open(&dir.path().join("oxel.db")).unwrap());
    store.save_account(&User { id: 1, login: "ana".into(), ..Default::default() }).unwrap();
    let mut config = Config::new(dir.path().into());
    config.web = format!("http://127.0.0.1:{port}");
    config.api = format!("http://127.0.0.1:{port}");
    config.poll_every = Duration::from_millis(100);
    config.pause = Duration::from_millis(5);
    let engine = Arc::new(Engine::start(store.clone(), vault, config));
    engine.hold_offline(sync::Hold::Words);

    let comment = |body: &str| Action::edit("o/r", 7, Edit::Comment { body: body.into() });
    // The first one finds out that there is no connection.
    engine.act(1, comment("first")).unwrap();
    until("offline", || engine.status(1).health == Health::Offline && engine.status(1).offline_since.is_some());
    until("the first waits", || store.outbox(None).unwrap()[0].state == OutboxState::Held);
    engine.act(1, comment("second")).unwrap();
    engine.act(1, comment("third")).unwrap();
    engine.act(1, Action::edit("o/r", 7, Edit::Title { title: "Better".into() })).unwrap();
    let all = store.outbox(None).unwrap();
    assert_eq!(all.iter().filter(|e| e.state == OutboxState::Held).count(), 3);

    let github = FakeGitHub::start_configured(port, |github| {
        github.add_user_with_token(1, "ana", "held-token");
        github.set("/notifications", json!([]));
        github.on_write("POST", "/repos/o/r/issues/7/comments", 201, json!({ "id": 1 }));
        github.on_write("PATCH", "/repos/o/r/issues/7", 200, json!({ "title": "Better" }));
    });
    until("the title goes out by itself", || store.outbox(None).unwrap().len() == 3);
    until("back online", || engine.status(1).health == Health::Fine && engine.status(1).offline_since.is_none());
    let posts = || {
        let all = github.requests();
        all.into_iter()
            .filter(|r| r.method == "POST" && r.path.ends_with("/comments"))
            .map(|r| r.body)
            .collect::<Vec<_>>()
    };
    assert!(posts().is_empty(), "nothing goes out unasked");

    assert!(engine.rewrite(&all[0], "first, but better").unwrap());
    assert!(!engine.rewrite(&all[0], "too late").unwrap(), "it says something else by now");
    assert!(engine.withdraw(&all[1]).unwrap());
    engine.release(&store.outbox(None).unwrap()[0]).unwrap();
    until("one is left", || store.outbox(None).unwrap().len() == 1);
    assert_eq!(posts(), [r#"{"body":"first, but better"}"#]);
    assert_eq!(store.outbox(None).unwrap()[0].id, all[2].id);
}
