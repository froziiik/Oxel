//! Making, starting and deleting codespaces against the demo GitHub. Nothing that costs money may go out twice.

use std::{
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use github::{
    auth::{Tokens, now},
    codespaces::{Codespace, State},
    models::User,
    vault::{MemoryVault, Vault},
};
use serde_json::json;
use store::Store;
use sync::{
    Config, Engine, Priority,
    automation::Hidden,
    codespace_secrets::{self, UserSecret},
    codespace_work::{Making, NewCodespace, Outcome, Work, asked},
    codespaces,
};
use testkit::FakeGitHub;

const REPO: &str = "acme/rocket";
const MAKE: &str = "/repos/acme/rocket/codespaces";

struct World {
    /// First, so it is dropped before the server it still asks things.
    engine: Engine,
    github: FakeGitHub,
    store: Arc<Store>,
    dir: tempfile::TempDir,
}

fn engine(github: &FakeGitHub, store: &Arc<Store>, dir: &tempfile::TempDir) -> Engine {
    let vault = Arc::new(MemoryVault::default());
    let tok = Tokens { access: "demo-1".into(), refresh: None, expires_at: Some(now() + 9999), scopes: String::new() };
    vault.save(1, &tok).unwrap();
    let mut cfg = Config::new(dir.path().into());
    (cfg.web, cfg.api) = (github.url(), github.url());
    Engine::start(store.clone(), vault, cfg)
}

impl World {
    fn new() -> Self {
        let github = FakeGitHub::start();
        testkit::demo::install(&github);
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("oxel.db")).unwrap());
        store.save_account(&User { id: 1, login: "mona-dev".into(), ..Default::default() }).unwrap();
        Self { engine: engine(&github, &store, &dir), github, store, dir }
    }

    fn list(&self) -> Vec<Codespace> {
        let key = codespaces::list().key();
        self.engine.want(1, codespaces::list(), Priority::Now, 0);
        until("the list", || self.store.page(1, &key).unwrap().is_some());
        codespaces::saved(&self.store, 1).unwrap()
    }

    fn make(&self) -> Making {
        let new = NewCodespace {
            repo: REPO.into(),
            branch: Some("main".into()),
            machine: "basicLinux32gb".into(),
            idle_minutes: 30,
            ..Default::default()
        };
        self.engine.make_codespace(1, new).recv_blocking().unwrap()
    }

    fn work(&self, name: &str, work: Work) -> Outcome {
        self.engine.work_on_codespace(1, name, work).recv_blocking().unwrap()
    }

    /// Everything that was sent to change something.
    fn changes(&self) -> Vec<String> {
        let all = self.github.requests().into_iter().filter(|r| r.method != "GET" && r.path != "/graphql");
        all.map(|r| format!("{} {}", r.method, r.path)).collect()
    }
}

#[track_caller]
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(8), "waited too long for: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn one_is_made_with_what_was_chosen() {
    let w = World::new();
    let choices = w.engine.codespace_choices(1, REPO.into(), Some("main".into())).recv_blocking().unwrap().unwrap();
    assert_eq!(choices.machines[0].cpus, 2, "the smallest first");
    let Making::Done(one) = w.make() else { panic!() };
    assert_eq!((one.state, one.idle_timeout_minutes), (State::Provisioning, Some(30)));
    assert_eq!(w.changes(), [format!("POST {MAKE}")]);
    assert_eq!(asked(&w.store, 1), []);
    // A second one is another click, and fine.
    assert!(matches!(w.make(), Making::Done(_)));
}

#[test]
fn a_refusal_leaves_no_note() {
    let w = World::new();
    w.github.fail_next("POST", MAKE, 403, &[], json!({ "message": "Codespaces is off here" }));
    let Making::Refused(why) = w.make() else { panic!() };
    assert!(why.contains("off here"));
    assert_eq!(asked(&w.store, 1), []);
}

#[test]
fn a_lost_answer_holds_back_a_second_one_even_after_a_restart() {
    let mut w = World::new();
    w.github.fail_next("POST", MAKE, 502, &[], json!({ "message": "boom" }));
    assert_eq!(w.make(), Making::Unknown);
    assert_eq!(w.make(), Making::Unknown, "nothing more is sent");
    w.engine = engine(&w.github, &w.store, &w.dir);
    thread::sleep(Duration::from_millis(1000));
    assert_eq!(w.make(), Making::Unknown);
    assert_eq!(w.changes(), [format!("POST {MAKE}")]);

    let waits = asked(&w.store, 1);
    assert_eq!(waits.len(), 1);
    w.engine.forget_asked_codespace(1, &waits[0]).unwrap();
    assert!(matches!(w.make(), Making::Done(_)), "the person looked");
}

#[test]
fn one_that_was_made_without_an_answer_is_found() {
    let w = World::new();
    // GitHub made it, but what it says can't be read.
    w.github.fail_next("POST", MAKE, 201, &[], json!("what"));
    assert_eq!(w.make(), Making::Unknown);
    let old = asked(&w.store, 1);
    let mut list = w.list();
    let mut new = list[0].clone();
    (new.id, new.repository.full_name) = (99, REPO.into());
    list.push(new);
    let body = json!({ "total_count": list.len(), "codespaces": list }).to_string();
    w.store.save_page(1, &codespaces::list().key(), &body, None, None).unwrap();
    assert_eq!((old.len(), asked(&w.store, 1).len()), (1, 0), "it's in the list");
}

#[test]
fn starting_is_sent_once_whatever_comes_back() {
    let mut w = World::new();
    let stopped = w.list().into_iter().find(|one| one.state == State::Shutdown).unwrap();
    let start = format!("/user/codespaces/{}/start", stopped.name);
    w.github.fail_next("POST", &start, 502, &[], json!({ "message": "boom" }));
    assert_eq!(w.work(&stopped.name, Work::Start), Outcome::Unknown);
    w.engine = engine(&w.github, &w.store, &w.dir);
    thread::sleep(Duration::from_millis(1000));
    assert_eq!(w.changes(), [format!("POST {start}")]);
}

#[test]
fn unsaved_work_that_was_not_shown_keeps_it() {
    let w = World::new();
    let dirty = w.list().into_iter().find(|one| !one.unsaved().is_empty()).unwrap();
    let kept = w.work(&dirty.name, Work::Delete { seen: vec![] });
    assert_eq!(kept, Outcome::Unsaved(dirty.unsaved()));
    assert!(w.changes().is_empty());
    assert_eq!(w.work(&dirty.name, Work::Delete { seen: dirty.unsaved() }), Outcome::Done);
    assert_eq!(w.changes(), [format!("DELETE /user/codespaces/{}", dirty.name)]);
}

#[test]
fn an_export_ends_with_the_name_of_its_branch() {
    let w = World::new();
    let dirty = w.list().into_iter().find(|one| !one.unsaved().is_empty()).unwrap();
    let export = w.engine.export_codespace(1, &dirty.name, Duration::from_millis(10)).recv_blocking().unwrap();
    assert_eq!(export.unwrap().branch, Some(format!("codespace-{}", dirty.name)));
}

#[test]
fn a_secret_leaves_sealed_and_keeps_its_repositories() {
    let w = World::new();
    let save = |value: Option<&str>, repos: &[&str]| {
        let repos = repos.iter().map(|repo| repo.to_string()).collect();
        w.engine.save_codespace_secret(1, "API_KEY".into(), value.map(Hidden::new), repos).recv_blocking().unwrap()
    };
    let repos = || w.engine.codespace_secret_repositories(1, "API_KEY".into()).recv_blocking().unwrap().unwrap();
    assert!(save(Some("hush-hush"), &["acme/nothing-here"]).unwrap_err().contains("acme/nothing-here"));
    assert!(w.changes().is_empty(), "one wrong name stops everything");
    save(Some("hush-hush"), &[REPO]).unwrap();
    assert_eq!(repos(), [REPO]);
    save(None, &[REPO, "moonbase/cli"]).unwrap();
    assert_eq!(repos(), [REPO, "moonbase/cli"]);
    assert!(w.github.requests().iter().all(|r| !r.body.contains("hush-hush")), "it left in the clear");
    let list = codespace_secrets::list();
    let saved = || sync::automation::saved::<UserSecret>(&w.store, 1, &list, "secrets").unwrap_or_default();
    until("the secret", || saved().iter().any(|secret| secret.name == "API_KEY"));
    w.engine.delete_codespace_secret(1, "API_KEY".into()).recv_blocking().unwrap().unwrap();
    until("it to be gone", || saved().is_empty());
}

#[cfg(unix)]
#[test]
fn ports_come_from_gh() {
    use sync::codespace_ports::Audience;
    let w = World::new();
    let dir = tempfile::tempdir().unwrap();
    let fake = concat!(env!("CARGO_MANIFEST_DIR"), "/../gh/tests/fake_gh.sh");
    std::os::unix::fs::symlink(fake, dir.path().join("gh")).unwrap();
    let log = dir.path().join("log");
    std::fs::write(dir.path().join("fake_gh.conf"), format!("server=\nlog='{}'\n", log.display())).unwrap();
    w.engine.set_gh(true, dir.path().join("gh").to_str().unwrap());
    let ports = w.engine.codespace_ports(1, "bright-orbit").recv_blocking().unwrap().unwrap();
    assert_eq!(
        ports.iter().map(|p| (p.source_port, p.visibility)).collect::<Vec<_>>(),
        [(3000, Audience::Private), (8080, Audience::Org)]
    );
    w.engine.show_port_to(1, "bright-orbit", 3000, Audience::Public).recv_blocking().unwrap().unwrap();
    w.engine.rebuild_codespace(1, "bright-orbit").recv_blocking().unwrap().unwrap();
    let why = w.engine.codespace_ports(1, "no-scope").recv_blocking().unwrap().unwrap_err();
    assert!(why.contains("gh auth refresh -s codespace"), "{why}");
    let log = std::fs::read_to_string(log).unwrap();
    assert!(log.contains("codespace ports visibility 3000:public -c bright-orbit"));
    assert_eq!(log.matches("codespace rebuild -c bright-orbit").count(), 1);
}
