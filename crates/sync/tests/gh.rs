//! An organization that keeps Oxel out, and the user's `gh` that gets in anyway. The demo server
//! plays GitHub, and `fake_gh.sh` plays `gh`.
#![cfg(unix)]

use std::{
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use github::{
    auth::{Tokens, now},
    models::{PullRequest, TimelineEvent, User},
    vault::{MemoryVault, Vault},
};
use store::{OutboxState, Store};
use sync::{Action, Config, Edit, Engine, GhInfo, Permissions, Priority, SignIn, Want, wants};
use testkit::FakeGitHub;

const FAKE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../gh/tests/fake_gh.sh");
const REPO: &str = "walled/vault";

struct World {
    /// First, so it is dropped before the server it still asks things.
    engine: Arc<Engine>,
    github: FakeGitHub,
    store: Arc<Store>,
    dir: tempfile::TempDir,
}

impl World {
    fn new(conf: &str) -> Self {
        let github = testkit::demo::start_on(0);
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(FAKE, dir.path().join("gh")).unwrap();
        let conf = format!("server={}\nlog='{}'\n{conf}\n", github.url(), dir.path().join("log").display());
        std::fs::write(dir.path().join("fake_gh.conf"), conf).unwrap();
        let store = Arc::new(Store::open(&dir.path().join("oxel.db")).unwrap());
        store.save_account(&User { id: 1, login: "mona-dev".into(), ..Default::default() }).unwrap();
        let engine = start(&github, dir.path(), &store, false);
        Self { github, store, engine, dir }
    }

    /// Asks for a page and waits for it, or for why there is none.
    fn ask(&self, want: &Want) -> Option<String> {
        self.engine.want(1, want.clone(), Priority::Now, 0);
        self.answer(want)
    }

    fn answer(&self, want: &Want) -> Option<String> {
        let key = want.key();
        until("an answer", || {
            let state = self.engine.page_state(1, &key);
            !state.loading && (state.error.is_some() || self.store.page(1, &key).unwrap().is_some())
        });
        self.engine.page_state(1, &key).error
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("log")).unwrap_or_default()
    }

    fn comments(&self) -> Vec<String> {
        let events: Vec<TimelineEvent> = self.store.list(1, &wants::timeline(REPO, 12).key()).unwrap().unwrap();
        events.into_iter().filter_map(|e| e.body).collect()
    }
}

fn start(github: &FakeGitHub, dir: &Path, store: &Arc<Store>, read_only: bool) -> Arc<Engine> {
    let vault = Arc::new(MemoryVault::default());
    let tokens =
        Tokens { access: "demo-1".into(), refresh: None, expires_at: Some(now() + 9999), scopes: "repo".into() };
    vault.save(1, &tokens).unwrap();
    let mut config = Config::new(dir.into());
    (config.web, config.api) = (github.url(), github.url());
    config.poll_every = Duration::from_secs(60);
    config.read_only = read_only;
    let engine = Arc::new(Engine::start(store.clone(), vault, config));
    engine.set_gh(true, &dir.join("gh").display().to_string());
    engine
}

#[track_caller]
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "waited too long: {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn comment(text: &str) -> Action {
    Action::edit(REPO, 12, Edit::Comment { body: text.into() })
}

#[test]
fn a_blocked_page_opens_once_the_user_allows_gh() {
    let mut world = World::new("");
    let (pull, extra) = (wants::pull(REPO, 12), wants::pull_extra(REPO, 12));
    for want in [&pull, &extra, &wants::timeline(REPO, 12)] {
        assert!(world.ask(want).unwrap().contains("`walled` organization has enabled OAuth App access"));
    }
    until("gh", || world.engine.gh_for(1).is_some());
    assert_eq!(world.engine.gh_for(1), Some(Ok(())));
    assert!(!world.log().contains("api "), "nothing goes there unasked: {}", world.log());

    world.engine.use_gh(1, "walled", true).unwrap();
    // What was refused comes by itself.
    until("the pull request", || world.store.page(1, &pull.key()).unwrap().is_some());
    until("its other half", || world.store.page(1, &extra.key()).unwrap().is_some());
    let page: PullRequest = world.store.page_as(1, &pull.key()).unwrap().unwrap();
    assert_eq!(page.title, "Rotate the signing keys every month");
    assert_eq!(world.engine.page_state(1, &pull.key()).error, None);

    // A change goes the same way, and what it changed is asked for there again.
    world.answer(&wants::timeline(REPO, 12));
    world.engine.act(1, comment("Looks right to me")).unwrap();
    until("sent", || world.store.outbox(None).unwrap().is_empty());
    assert!(world.comments().contains(&"Looks right to me".to_string()));
    // This one only says an id, and GitHub refuses Oxel first.
    let id = page.node_id.clone();
    world.engine.act(1, Action::edit(REPO, 12, Edit::Draft { pull: id, draft: true })).unwrap();
    until("sent", || world.store.outbox(None).unwrap().is_empty());
    assert!(world.store.page_as::<PullRequest>(1, &pull.key()).unwrap().unwrap().draft);

    // An unchanged page is asked for with its tag, there too.
    world.github.clear_requests();
    assert_eq!(world.ask(&pull), None);
    let asked = |w: &World| w.github.requests().into_iter().find(|r| r.path == "/repos/walled/vault/pulls/12");
    until("asked again", || asked(&world).is_some());
    let again = asked(&world).unwrap();
    assert_eq!((again.status, again.authorization.as_deref()), (304, Some("Bearer fake-gh-mona-dev")));
    // Others still go with Oxel's own login.
    assert_eq!(world.ask(&wants::pull("acme/rocket", 42)), None);
    let other = world.github.requests().into_iter().find(|r| r.path == "/repos/acme/rocket/pulls/42").unwrap();
    assert_eq!(other.authorization.as_deref(), Some("Bearer demo-1"));
    assert!(!world.log().contains("fake-gh-"), "no token is an argument");

    // A restart keeps the choice, and stopping ends it.
    world.engine = start(&world.github, world.dir.path(), &world.store, false);
    assert_eq!(world.engine.gh_owners(1), ["walled"]);
    assert_eq!(world.ask(&wants::issue(REPO, 11)), None);
    world.engine.use_gh(1, "Walled", false).unwrap();
    assert!(world.ask(&wants::files(REPO, 12)).unwrap().contains("access restrictions"));
}

#[test]
fn a_refused_comment_is_taken_back_and_can_go_through_gh() {
    let world = World::new("");
    world.engine.act(1, comment("Hello")).unwrap();
    let failed = |w: &World| w.store.outbox(None).unwrap().into_iter().find(|e| e.state == OutboxState::Failed);
    until("the refusal", || failed(&world).is_some());
    let entry = failed(&world).unwrap();
    assert!(entry.error.as_deref().unwrap().contains("`walled` organization"));
    world.engine.use_gh(1, "walled", true).unwrap();
    world.engine.retry(&entry).unwrap();
    until("sent", || world.store.outbox(None).unwrap().is_empty());
    let sent = world.github.requests().into_iter().filter(|r| r.path.ends_with("/issues/12/comments"));
    assert_eq!(sent.map(|r| r.status).collect::<Vec<_>>(), [403, 201]);
}

#[test]
fn an_inactive_login_is_used_by_name() {
    let world = World::new("active=sam-work others=mona-dev");
    world.engine.use_gh(1, "walled", true).unwrap();
    assert_eq!(world.ask(&wants::issue(REPO, 11)), None);
    let asked = world.github.requests().into_iter().find(|r| r.path == "/repos/walled/vault/issues/11").unwrap();
    assert_eq!(asked.authorization.as_deref(), Some("Bearer fake-gh-mona-dev"));
    assert!(world.log().contains("(token) api"));
    assert!(!world.log().contains("fake-gh-"));
}

#[test]
fn a_gh_that_cannot_help_says_why() {
    let world = World::new("active=sam-work others=");
    until("gh", || world.engine.gh_for(1).is_some());
    let help = "gh isn't signed in as mona-dev. Run `gh auth login`";
    assert_eq!(world.engine.gh_for(1), Some(Err(help.into())));
    world.engine.use_gh(1, "walled", true).unwrap();
    assert_eq!(world.ask(&wants::issue(REPO, 11)).as_deref(), Some(help));

    // Taken away: the pages it opened say so, and everything else is as before.
    world.engine.set_gh(true, "/nowhere/gh");
    until("no gh", || matches!(world.engine.gh(), GhInfo::Trouble(_)));
    assert_eq!(world.ask(&wants::issue(REPO, 11)).as_deref(), Some("there is no gh at /nowhere/gh"));
    assert_eq!(world.ask(&wants::pull("acme/rocket", 42)), None);
    // Switched off: the organization's own answer again.
    world.engine.set_gh(false, "");
    assert_eq!(world.engine.gh(), GhInfo::Off);
    assert!(world.ask(&wants::issue(REPO, 11)).unwrap().contains("access restrictions"));
    // On a fake GitHub, the user's real gh is never looked for.
    world.engine.set_gh(true, "");
    assert_eq!(world.engine.gh(), GhInfo::Off);
}

#[test]
fn read_only_mode_holds_for_gh_too() {
    let mut world = World::new("");
    world.engine = start(&world.github, world.dir.path(), &world.store, true);
    world.engine.use_gh(1, "walled", true).unwrap();
    assert_eq!(world.ask(&wants::pull(REPO, 12)), None);
    assert_eq!(world.ask(&wants::pull_extra(REPO, 12)), None);
    world.engine.act(1, comment("Hello")).unwrap();
    until("the refusal", || world.store.outbox(None).unwrap().iter().any(|e| e.state == OutboxState::Failed));
    assert!(!world.github.requests().iter().any(|r| r.method != "GET" && r.path != "/graphql"));
}

#[test]
fn extra_permissions_are_asked_for_and_kept() {
    let world = World::new("");
    let sign_in = |ask: Permissions| {
        world.github.approve_sign_in_after(0, 1);
        let progress = world.engine.sign_in_for(ask);
        while !matches!(progress.recv_blocking().unwrap(), SignIn::Done { account: 1, .. }) {}
        until("the new sign-in", || world.engine.has_scope(1, "gist") == Some(true));
        world.engine.extra_scopes(1)
    };
    // `has_scope` is `None` for a moment whenever a request holds the session.
    let has = |scope: &str| {
        let mut known = None;
        until("the permissions", || {
            known = world.engine.has_scope(1, scope);
            known.is_some()
        });
        known == Some(true)
    };
    let ask = |add: &[&str]| Permissions {
        account: Some(1),
        add: add.iter().map(|s| s.to_string()).collect(),
        give_up: vec![],
    };
    // What can delete a repository isn't kept, and what every sign-in has isn't extra.
    assert_eq!(sign_in(ask(&["codespace", "delete_repo", "repo"])), ["codespace"]);
    assert!(has("codespace") && has("delete_repo"));
    assert_eq!(sign_in(ask(&["user"])), ["codespace", "user"]);
    assert!(has("codespace") && has("user") && !has("delete_repo"));
    let give_up = Permissions { give_up: vec!["user".into()], ..ask(&[]) };
    assert_eq!(sign_in(give_up), ["codespace"]);
    assert!(has("codespace") && !has("user"));
}
