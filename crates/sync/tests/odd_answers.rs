//! Odd GitHub answers: missing or null fields must never panic or empty a cached page.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use github::{
    actions::{Jobs, WorkflowRuns, Workflows},
    auth::{Tokens, now},
    code::{CommitFull, ContentEntry, GitTree, Release},
    discussions::{About as DiscussionsAbout, Discussion, List as DiscussionsList},
    graph::{IssueExtraAnswer, PullExtraAnswer},
    issue_fields::IssueFieldsAnswer,
    models::{CommitItem, Issue, Notification, PullFile, PullRequest, Repository, ReviewComment, TimelineEvent, User},
    profile::{ContributionsAnswer, ProfileAnswer, RepoHeadAnswer},
    projects::{ItemsAnswer, ProjectAnswer, ProjectsAnswer},
    vault::{MemoryVault, Vault},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use store::{Change, Store};
use sync::{
    Config, Engine, Priority, Want,
    actions::{self, RunFilter},
    code, discussions, profile, projects, wants,
};
use testkit::FakeGitHub;

#[derive(Clone)]
enum Override {
    Rest(Value),
    Graph(Value),
}

struct World {
    engine: Engine,
    github: FakeGitHub,
    store: Arc<Store>,
    overrides: Arc<Mutex<HashMap<String, Override>>>,
    _dir: tempfile::TempDir,
}

impl World {
    fn new() -> Self {
        let github = FakeGitHub::start();
        testkit::demo::install(&github);
        let overrides: Arc<Mutex<HashMap<String, Override>>> = Arc::new(Mutex::new(HashMap::new()));
        let hook = Arc::clone(&overrides);
        github.before(move |rec| {
            let guard = hook.lock().unwrap();
            if rec.method == "GET"
                && let Some(Override::Rest(body)) = guard.get(&rec.path)
            {
                return Some((200, body.clone()));
            }
            if rec.method == "POST" && rec.path == "/graphql" {
                for (name, ov) in guard.iter() {
                    if let Override::Graph(data) = ov {
                        let pat_paren = format!("query {name}(");
                        let pat_space = format!("query {name} ");
                        if rec.body.contains(&pat_paren) || rec.body.contains(&pat_space) {
                            return Some((200, json!({ "data": data })));
                        }
                    }
                }
            }
            None
        });
        let vault = Arc::new(MemoryVault::default());
        let tokens =
            Tokens { access: "demo-1".into(), refresh: None, expires_at: Some(now() + 9999), scopes: String::new() };
        vault.save(1, &tokens).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("oxel.db")).unwrap());
        store.save_account(&User { id: 1, login: "mona-dev".into(), ..Default::default() }).unwrap();
        let mut config = Config::new(dir.path().into());
        config.web = github.url();
        config.api = github.url();
        config.poll_every = Duration::from_secs(3600);
        let engine = Engine::start(store.clone(), vault, config);
        Self { engine, github, store, overrides, _dir: dir }
    }

    fn set_override(&self, key: String, ov: Override) {
        self.overrides.lock().unwrap().insert(key, ov);
    }

    fn clear_override(&self, key: &str) {
        self.overrides.lock().unwrap().remove(key);
    }

    fn fetch(&self, want: Want) {
        let key = want.key();
        let rx = self.store.changes();
        self.engine.want(1, want, Priority::Now, 0);
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            match rx.recv_blocking() {
                Ok(Change::Page(1, k)) if k == key && !self.engine.page_state(1, &key).loading => return,
                Ok(_) => {}
                Err(_) => panic!("store channel closed waiting for {key}"),
            }
            assert!(Instant::now() < deadline, "waited too long for page: {key}");
        }
    }

    fn raw_page(&self, want: &Want) -> Value {
        let saved = self.store.page(1, &want.key()).unwrap().expect("cached page");
        serde_json::from_str(&saved.body).expect("cached json")
    }

    fn notif_requests(&self) -> usize {
        self.github
            .requests()
            .iter()
            .filter(|r| r.method == "GET" && r.path == "/notifications?all=true&per_page=50")
            .count()
    }

    fn refresh_inbox(&self) {
        let before = self.notif_requests();
        self.engine.refresh(1);
        until("inbox poll", || self.notif_requests() > before && !self.engine.status(1).syncing);
    }
}

#[track_caller]
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(8), "waited too long for: {what}");
        thread::sleep(Duration::from_millis(2));
    }
}

/// Generates one variant per field omitted and one per non-null field set to null.
/// For arrays of objects, descends into the first object element.
fn variants(value: &Value) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    collect_variants(value, "", &mut out);
    out
}

fn collect_variants(value: &Value, prefix: &str, out: &mut Vec<(String, Value)>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let path = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                let mut without = map.clone();
                without.remove(k);
                out.push((format!("{path} omitted"), Value::Object(without)));

                if !v.is_null() {
                    let mut nulled = map.clone();
                    nulled.insert(k.clone(), Value::Null);
                    out.push((format!("{path} = null"), Value::Object(nulled)));
                }

                if v.is_object() || v.is_array() {
                    let mut child_variants = Vec::new();
                    collect_variants(v, &path, &mut child_variants);
                    for (label, mutated) in child_variants {
                        let mut next = map.clone();
                        next.insert(k.clone(), mutated);
                        out.push((label, Value::Object(next)));
                    }
                }
            }
        }
        Value::Array(items) => {
            if let Some((idx, first)) = items.iter().enumerate().find(|(_, v)| v.is_object()) {
                let path = format!("{prefix}[{idx}]");
                let mut child_variants = Vec::new();
                collect_variants(first, &path, &mut child_variants);
                for (label, mutated) in child_variants {
                    let mut next = items.clone();
                    next[idx] = mutated;
                    out.push((label, Value::Array(next)));
                }
            }
        }
        _ => {}
    }
}

type Parser = Box<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

fn json_ok<T: DeserializeOwned>() -> Parser {
    Box::new(|body| serde_json::from_str::<T>(body).map(|_| ()).map_err(|e| e.to_string()))
}

fn json_check<T: DeserializeOwned + 'static>(ok: fn(&T) -> bool) -> Parser {
    Box::new(move |body| {
        let v: T = serde_json::from_str(body).map_err(|e| e.to_string())?;
        if ok(&v) { Ok(()) } else { Err("page emptied".into()) }
    })
}

fn read_ok<T: 'static>(f: fn(&Value) -> Option<T>) -> Parser {
    Box::new(move |body| {
        let v: Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
        f(&v).map(|_| ()).ok_or_else(|| "read returned None".into())
    })
}

fn override_for(want: &Want, body: Value) -> (String, Override) {
    match want {
        Want::Rest(path) | Want::One(path) => (path.clone(), Override::Rest(body)),
        Want::Graph { name, .. } => (name.clone(), Override::Graph(body)),
        other => panic!("unexpected want: {other:?}"),
    }
}

#[test]
fn odd_answers_never_panic_or_empty_cached_pages() {
    let world = World::new();

    // Wait for initial inbox sync so inbox is cached.
    until("initial inbox", || !world.store.inbox(Some(1)).unwrap().is_empty() && !world.engine.status(1).syncing);

    // Fetch seed commits and runs so we know concrete demo IDs.
    let commits_want = code::commits("acme/rocket", "main", "", 1);
    world.fetch(commits_want.clone());
    let first_sha = world
        .store
        .list::<CommitItem>(1, &commits_want.key())
        .unwrap()
        .unwrap()
        .first()
        .expect("demo commit")
        .sha
        .clone();

    let runs_want = actions::runs("acme/rocket", &RunFilter::default(), 1);
    world.fetch(runs_want.clone());
    let first_run_id = world
        .store
        .page_as::<WorkflowRuns>(1, &runs_want.key())
        .unwrap()
        .unwrap()
        .workflow_runs
        .first()
        .expect("demo run")
        .id;

    let pages: Vec<(&str, Want, Parser)> = vec![
        ("pull", wants::pull("acme/rocket", 42), json_ok::<PullRequest>()),
        (
            "pull_extra",
            wants::pull_extra("acme/rocket", 42),
            json_check::<PullExtraAnswer>(|a| a.repository.as_ref().and_then(|r| r.pull_request.as_ref()).is_some()),
        ),
        ("pull_timeline", wants::timeline("acme/rocket", 42), json_ok::<Vec<TimelineEvent>>()),
        ("pull_files", wants::files("acme/rocket", 42), json_ok::<Vec<PullFile>>()),
        ("pull_review_comments", wants::review_comments("acme/rocket", 42), json_ok::<Vec<ReviewComment>>()),
        ("issue", wants::issue("acme/rocket", 38), json_ok::<Issue>()),
        ("issue_timeline", wants::timeline("acme/rocket", 38), json_ok::<Vec<TimelineEvent>>()),
        (
            "issue_extra",
            wants::issue_extra("acme/rocket", 38),
            json_check::<IssueExtraAnswer>(|a| a.repository.as_ref().and_then(|r| r.issue.as_ref()).is_some()),
        ),
        (
            "issue_fields",
            wants::issue_fields("acme/rocket", 38),
            json_check::<IssueFieldsAnswer>(|a| a.repository.is_some()),
        ),
        ("repository", code::repository("acme/rocket"), json_ok::<Repository>()),
        ("repo_head", profile::repo_head("acme/rocket"), json_check::<RepoHeadAnswer>(|a| a.repository.is_some())),
        ("code_tree", code::tree("acme/rocket", "main", true), json_ok::<GitTree>()),
        ("code_contents", code::contents("acme/rocket", "main", ""), json_ok::<Vec<ContentEntry>>()),
        ("commits", commits_want, json_ok::<Vec<CommitItem>>()),
        ("commit", code::commit("acme/rocket", &first_sha), json_ok::<CommitFull>()),
        ("workflows", actions::workflows("acme/rocket"), json_ok::<Workflows>()),
        ("actions_runs", runs_want, json_ok::<WorkflowRuns>()),
        ("actions_jobs", actions::jobs("acme/rocket", first_run_id, None), json_ok::<Jobs>()),
        ("releases", code::releases("acme/rocket"), json_ok::<Vec<Release>>()),
        (
            "projects_list",
            projects::of_repo("acme/rocket", false, "", None),
            json_check::<ProjectsAnswer>(|a| a.owner.is_some()),
        ),
        ("project", projects::project("acme", 1), json_check::<ProjectAnswer>(|a| a.project().is_some())),
        ("project_items", projects::items("acme", 1, "", None), json_check::<ItemsAnswer>(|a| a.items().is_some())),
        ("discussions_about", discussions::about("acme/rocket"), read_ok(DiscussionsAbout::read)),
        (
            "discussions_list",
            discussions::list("acme/rocket", &discussions::Filter::default(), None),
            read_ok(DiscussionsList::read),
        ),
        ("discussion", discussions::discussion("acme/rocket", 82), read_ok(Discussion::read)),
        ("profile", profile::profile("mona-dev"), json_check::<ProfileAnswer>(|a| a.repository_owner.is_some())),
        (
            "profile_calendar",
            profile::calendar("mona-dev", None, None),
            json_check::<ContributionsAnswer>(|a| a.user.is_some()),
        ),
    ];

    let mut total_variants = 0usize;
    let mut failures: Vec<String> = Vec::new();

    // 1. Inbox notifications
    let inbox_path = "/notifications?all=true&per_page=50";
    let inbox_want = Want::One(inbox_path.into());
    world.fetch(inbox_want.clone());
    let inbox_json = world.raw_page(&inbox_want);
    let inbox_variants = variants(&inbox_json);
    for (label, mutated) in &inbox_variants {
        total_variants += 1;
        let text = mutated.to_string();
        let _ = serde_json::from_str::<Vec<Notification>>(&text);
        world.set_override(inbox_path.into(), Override::Rest(mutated.clone()));
        world.refresh_inbox();
        if world.store.inbox(Some(1)).unwrap().is_empty() {
            failures.push(format!("inbox [{label}]: inbox emptied"));
            world.clear_override(inbox_path);
            world.refresh_inbox();
        }
    }
    world.clear_override(inbox_path);

    // 2. All main pages (REST and GraphQL), run across 4 worker threads sharing the engine.
    let next_page = AtomicUsize::new(0);
    let page_variants_total = AtomicUsize::new(0);
    let page_failures: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let workers = 4;
    thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                while let Some((name, want, parse)) = pages.get(next_page.fetch_add(1, Ordering::Relaxed)) {
                    world.fetch(want.clone());
                    let clean = world.raw_page(want);
                    let key = want.key();
                    let clean_body = clean.to_string();
                    assert!(parse(&clean_body).is_ok(), "{name}: clean demo answer failed to parse");

                    let page_variants = variants(&clean);
                    page_variants_total.fetch_add(page_variants.len(), Ordering::Relaxed);
                    let mut ov_key = None;
                    for (label, mutated) in page_variants {
                        let text = mutated.to_string();
                        // Direct parse in crates/github must never panic.
                        let _ = parse(&text);

                        // Feed through the sync engine over a cached page.
                        let (k, ov) = override_for(want, mutated);
                        ov_key = Some(k.clone());
                        world.set_override(k, ov);
                        world.fetch(want.clone());
                        let stored = world.store.page(1, &key).unwrap();
                        let ok = stored.as_ref().is_some_and(|p| parse(&p.body).is_ok());
                        if !ok {
                            let err = stored
                                .as_ref()
                                .map(|p| parse(&p.body).unwrap_err())
                                .unwrap_or_else(|| "missing".into());
                            page_failures.lock().unwrap().push(format!("{name} [{label}]: cached page broken ({err})"));
                            world.store.save_page(1, &key, &clean_body, None, None).unwrap();
                        }
                    }
                    if let Some(k) = ov_key {
                        world.clear_override(&k);
                    }
                }
            });
        }
    });
    total_variants += page_variants_total.load(Ordering::Relaxed);
    failures.extend(page_failures.into_inner().unwrap());

    assert!(total_variants > 2_000, "expected thousands of variants, got {total_variants}");
    if !failures.is_empty() {
        let mut by_page: std::collections::BTreeMap<&str, Vec<&str>> = std::collections::BTreeMap::new();
        for f in &failures {
            let page = f.split(' ').next().unwrap_or("");
            by_page.entry(page).or_default().push(f.as_str());
        }
        for (page, items) in &by_page {
            eprintln!("  {page}: {} failures (e.g. {})", items.len(), items[0]);
            for item in items.iter().skip(1).take(3) {
                eprintln!("    {item}");
            }
        }
        panic!("{} odd-answer failures out of {total_variants} variants", failures.len());
    }
}

#[test]
fn cached_graph_page_survives_empty_answer() {
    let world = World::new();
    let want = discussions::discussion("acme/rocket", 82);
    world.fetch(want.clone());
    let before = world.raw_page(&want);
    assert!(Discussion::read(&before).is_some());

    let (k, ov) = override_for(&want, json!({ "repository": { "discussion": null } }));
    world.set_override(k.clone(), ov);
    world.fetch(want.clone());
    assert!(world.engine.page_state(1, &want.key()).error.is_some());
    assert_eq!(world.raw_page(&want), before);
    world.clear_override(&k);
}
