//! One change to many issues against the demo.

use std::{
    path::Path,
    sync::Arc,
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
use sync::{
    Action, Config, Edit, Engine, Priority, Want,
    bulk::{Bulk, BulkItem, Step},
    lists::{self, Search},
    wants,
};
use testkit::FakeGitHub;

const REPO: &str = "acme/rocket";
/// The first page of the demo's open issues has these.
const FIRST: u64 = 400;

#[track_caller]
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "waited too long for: {what}");
        thread::sleep(Duration::from_millis(2));
    }
}

/// The demo, where every issue can be changed except the one in `refused`.
fn github(refused: Option<u64>) -> FakeGitHub {
    let github = FakeGitHub::start();
    testkit::demo::install(&github);
    github.before(move |r| {
        let number: u64 = r.path.strip_prefix("/repos/acme/rocket/issues/")?.split('/').next()?.parse().ok()?;
        match r.method.as_str() {
            "PATCH" | "POST" | "DELETE" if Some(number) == refused => {
                Some((403, json!({ "message": "This issue is locked by its owner" })))
            }
            "PATCH" | "POST" | "DELETE" => Some((200, json!({}))),
            _ => None,
        }
    });
    github
}

fn start(github: &FakeGitHub, dir: &Path, pause: u64) -> (Engine, Arc<Store>) {
    let vault = Arc::new(MemoryVault::default());
    let tokens =
        Tokens { access: "demo-1".into(), refresh: None, expires_at: Some(now() + 9999), scopes: String::new() };
    vault.save(1, &tokens).unwrap();
    let store = Arc::new(Store::open(&dir.join("oxel.db")).unwrap());
    store.save_account(&User { id: 1, login: "mona-dev".into(), ..Default::default() }).unwrap();
    let mut config = Config::new(dir.into());
    config.web = github.url();
    config.api = github.url();
    config.poll_every = Duration::from_millis(50);
    config.pause = Duration::from_millis(pause);
    config.gh = Some(concat!(env!("CARGO_MANIFEST_DIR"), "/../gh/tests/fake_gh.sh").into());
    (Engine::start(store.clone(), vault, config), store)
}

fn each(numbers: impl IntoIterator<Item = u64>, edit: &Edit) -> Vec<BulkItem> {
    let item = |number| BulkItem { repo: REPO.into(), number, action: Action::edit(REPO, number, edit.clone()) };
    numbers.into_iter().map(item).collect()
}

fn close() -> Edit {
    Edit::State { open: false, reason: Some("not_planned".into()) }
}

fn changed(github: &FakeGitHub) -> Vec<u64> {
    let number = |path: &str| path.strip_prefix("/repos/acme/rocket/issues/")?.split('/').next()?.parse().ok();
    github.requests().iter().filter(|r| r.method != "GET").filter_map(|r| number(&r.path)).collect()
}

fn only(engine: &Engine) -> Bulk {
    let mut bulks = engine.bulks(1).unwrap();
    assert_eq!(bulks.len(), 1);
    bulks.remove(0)
}

fn open_issues() -> Want {
    let about = |state: &str| format!("repo:{REPO} is:issue {state}");
    let search = Search {
        text: about("is:open sort:created-desc"),
        open: about("is:open"),
        closed: about("is:closed"),
        ..Default::default()
    };
    lists::page(REPO, false, &search, None)
}

#[test]
fn forty_are_closed_but_the_one_github_refuses() {
    let (github, dir) = (github(Some(396)), tempfile::tempdir().unwrap());
    let (engine, store) = start(&github, dir.path(), 1);
    let list = open_issues();
    engine.want(1, list.clone(), Priority::Now, 0);
    until("the list", || store.page(1, &list.key()).unwrap().is_some());

    let numbers: Vec<u64> = (0..40).map(|i| FIRST - i * 2).collect();
    engine.bulk(1, "Close", each(numbers.clone(), &close())).unwrap().unwrap();
    until("all of them", || !only(&engine).is_running());
    assert_eq!(changed(&github), numbers);

    let bulk = only(&engine);
    assert_eq!(bulk.count(|step| *step == Step::Sent), 39);
    let refused = bulk.parts.iter().find(|part| part.number == 396).unwrap();
    assert!(matches!(&refused.step, Step::Refused(words) if words.contains("locked by its owner")), "{refused:?}");

    // The list shows what happened, and nothing for the one that was refused.
    let rows: Value = store.page_as(1, &list.key()).unwrap().unwrap();
    let row = |number: u64| rows["list"]["nodes"].as_array().unwrap().iter().find(|i| i["number"] == number).unwrap();
    assert_eq!((&row(398)["state"], &row(398)["stateReason"]), (&json!("CLOSED"), &json!("NOT_PLANNED")));
    assert_eq!(row(396)["state"], "OPEN");

    // Its error goes with it.
    engine.close_bulk(1, bulk.id).unwrap();
    assert!(engine.bulks(1).unwrap().is_empty() && store.outbox(None).unwrap().is_empty());
}

#[test]
fn a_refused_one_can_be_sent_again() {
    let (github, dir) = (github(None), tempfile::tempdir().unwrap());
    github.fail_next("PATCH", "/repos/acme/rocket/issues/398", 403, &[], json!({ "message": "Not now" }));
    let (engine, store) = start(&github, dir.path(), 1);
    engine.bulk(1, "Close", each([400, 398], &close())).unwrap();
    until("both", || !only(&engine).is_running());
    let entry = store.outbox(None).unwrap().remove(0);
    assert_eq!(entry.state, OutboxState::Failed);
    engine.stop_bulk(1, only(&engine).id).unwrap();
    engine.retry(&entry).unwrap();
    until("the second try", || store.outbox(None).unwrap().is_empty());
    assert_eq!(only(&engine).count(|step| *step == Step::Sent), 2);
    assert_eq!(changed(&github), [400, 398, 398]);
}

#[test]
fn stopping_leaves_the_rest_alone_also_after_a_restart() {
    let (github, dir) = (github(None), tempfile::tempdir().unwrap());
    let (engine, _store) = start(&github, dir.path(), 1);
    let third = github.hold_answer("PATCH", &format!("/repos/{REPO}/issues/{}", FIRST - 4));
    engine.bulk(1, "Close", each((0..30).map(|i| FIRST - i * 2), &close())).unwrap();
    third.wait_until_made();
    engine.stop_bulk(1, only(&engine).id).unwrap();
    let bulk = only(&engine);
    assert_eq!(bulk.parts[2].step, Step::Sending);
    assert_eq!(bulk.count(|step| *step == Step::TakenBack), 27);
    drop(third);
    until("the one on its way", || !only(&engine).is_running());
    let bulk = only(&engine);
    let sent = changed(&github);
    assert_eq!(sent, [FIRST, FIRST - 2, FIRST - 4]);
    assert_eq!(bulk.count(|step| *step == Step::Sent), 3);
    assert_eq!(bulk.count(|step| *step == Step::TakenBack), 27);
    drop(engine);
    let (_engine, _) = start(&github, dir.path(), 1);
    thread::sleep(Duration::from_millis(300));
    assert_eq!(changed(&github), sent);
}

#[test]
fn what_was_stopped_without_a_connection_never_goes_out() {
    let (github, dir) = (github(None), tempfile::tempdir().unwrap());
    let (engine, store) = start(&github, dir.path(), 1);
    github.set_offline(true);
    engine.bulk(1, "Close", each([400, 398, 396], &close())).unwrap();
    until("a try", || store.outbox(None).unwrap()[0].state == OutboxState::Sending);
    engine.stop_bulk(1, only(&engine).id).unwrap();
    until("the one on its way", || store.outbox(None).unwrap().is_empty());
    github.set_offline(false);
    thread::sleep(Duration::from_millis(300));
    assert!(changed(&github).is_empty(), "{:?}", changed(&github));
    assert_eq!(only(&engine).count(|step| *step == Step::TakenBack), 3);
}

#[test]
fn what_nobody_stopped_goes_on_after_a_restart() {
    let (github, dir) = (github(None), tempfile::tempdir().unwrap());
    let (engine, store) = start(&github, dir.path(), 1);
    github.set_offline(true);
    engine.bulk(1, "Close", each([400, 398, 396], &close())).unwrap();
    // As if Oxel had ended in the middle of the first.
    drop(engine);
    let first = store.outbox(None).unwrap()[0].id;
    store.set_outbox_state(1, first, OutboxState::Sending).unwrap();
    github.set_offline(false);
    let (engine, _) = start(&github, dir.path(), 1);
    until("all three", || !only(&engine).is_running());
    assert_eq!(changed(&github), [400, 398, 396]);
}

#[test]
fn other_changes_need_not_wait_for_all_of_them() {
    let (github, dir) = (github(None), tempfile::tempdir().unwrap());
    let (engine, store) = start(&github, dir.path(), 60);
    let label = Edit::Relabel { add: vec!["bug".into()], remove: vec!["needs a/review".into()] };
    engine.bulk(1, "Label", each((0..8).map(|i| FIRST - i * 2), &label)).unwrap();
    engine.act(1, Action::edit(REPO, 38, Edit::Title { title: "Mine".into() })).unwrap();
    // This one is about an issue of the many, so it keeps its place.
    engine.act(1, Action::edit(REPO, 386, Edit::Title { title: "Last".into() })).unwrap();
    until("all of them", || store.outbox(None).unwrap().is_empty());
    let sent = changed(&github);
    assert!(sent.iter().position(|n| *n == 38) < Some(6), "{sent:?}");
    assert_eq!(sent.last(), Some(&386));
    let requests = github.requests();
    let about = |method: &str| requests.iter().find(|r| r.method == method && r.path.contains("/issues/400/")).unwrap();
    assert_eq!(about("POST").body, r#"{"labels":["bug"]}"#);
    assert!(about("DELETE").path.ends_with("/labels/needs%20a%2Freview"), "{}", about("DELETE").path);
}

#[test]
fn waiting_ones_do_not_show_in_pages_yet() {
    let (github, dir) = (github(None), tempfile::tempdir().unwrap());
    let (engine, store) = start(&github, dir.path(), 60_000);
    engine.bulk(1, "Close", each([400, 38], &close())).unwrap();
    until("the first", || only(&engine).parts[0].step == Step::Sent);
    let issue = wants::issue(REPO, 38);
    engine.want(1, issue.clone(), Priority::Now, 0);
    until("the issue", || store.page(1, &issue.key()).unwrap().is_some());
    assert_eq!(store.page_as::<Value>(1, &issue.key()).unwrap().unwrap()["state"], "open");
    assert_eq!(only(&engine).parts[1].step, Step::Waiting);
}
