//! Exercise the demo API alongside a file-only Git remote.
use github::{
    auth::Tokens,
    models::{PullRequest, User},
    vault::{MemoryVault, Vault},
};
use std::{
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};
use store::Store;
use sync::{
    Action, Config, Created, Edit, Engine, Priority,
    stacks::{MergeTrack, MergeTrackStatus, StackChange, parent_pull},
};
use testkit::FakeGitHub;

fn until(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(12));
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn publish_resume_rebase_and_merge() {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    if std::env::var_os("OXEL_STACK_DEMO_CHILD").is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", &root)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_ALLOW_PROTOCOL", "file")
            .env("OXEL_STACK_DEMO_CHILD", "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
        return;
    }
    let work = root.join("work");
    let remote = root.join("bare");
    let slug = remote.to_str().unwrap();
    std::fs::create_dir(&work).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new("git").current_dir(&work).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    run(&["init", "--bare", slug]);
    run(&["init", "-b", "main"]);
    run(&["config", "user.name", "Example"]);
    run(&["config", "user.email", "author@oxel.example"]);
    run(&["remote", "add", "origin", slug]);
    run(&["commit", "--allow-empty", "-m", "base"]);
    run(&["push", "origin", "main"]);
    let names = ["first", "middle", "last"].map(String::from);
    for name in &names {
        run(&["switch", "-c", name]);
        std::fs::write(work.join(name), name).unwrap();
        run(&["add", name]);
        run(&["commit", "-m", name]);
    }
    let local = git::Repo::open(&work).unwrap();
    let mut from = "refs/remotes/origin/main".to_owned();
    for name in &names {
        let choices = local.stack_choices(&from).unwrap();
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].name, *name);
        local.push_layer("origin", slug, &choices[0]).unwrap();
        from = choices[0].oid.clone();
    }
    let github = FakeGitHub::start();
    testkit::demo::install(&github);
    let vault = Arc::new(MemoryVault::default());
    vault.save(1, &Tokens { access: "demo-1".into(), refresh: None, expires_at: None, scopes: String::new() }).unwrap();
    let store = Arc::new(Store::open(&root.join("db")).unwrap());
    store.save_account(&User { id: 1, login: "mona-dev".into(), ..Default::default() }).unwrap();
    let mut config = Config::new(root.clone());
    config.web = github.url();
    config.api = github.url();
    config.poll_every = Duration::from_millis(40);
    let engine = Engine::start(store.clone(), vault, config);
    let repo = "acme/rocket";
    let mut pulls = vec![];
    // Lose the form after the first pull and resume from a fresh head lookup.
    for i in [0, 0, 1, 2] {
        let head = &names[i];
        let base = if i == 0 { "main" } else { &names[i - 1] };
        let lookup = parent_pull(repo, head);
        let key = lookup.key();
        engine.want(1, lookup, Priority::Now, 0);
        until(|| !engine.page_state(1, &key).loading);
        let found = store.page_as::<Vec<PullRequest>>(1, &key).unwrap().unwrap();
        if let [pr] = found.as_slice() {
            assert_eq!(pr.base.name, base);
            pulls.push(pr.number);
            continue;
        }
        let id = engine
            .create(
                1,
                Action::CreatePull {
                    repo: repo.into(),
                    head: head.clone(),
                    base: base.into(),
                    title: head.clone(),
                    body: String::new(),
                    reviewers: vec![],
                    projects: vec![],
                    draft: false,
                    on_top: None,
                },
            )
            .unwrap();
        until(|| store.outbox(Some(1)).unwrap().is_empty());
        let created = store.setting::<Created>(&format!("created:{id}")).unwrap().unwrap();
        if i != 0 {
            pulls.push(created.number)
        }
    }
    assert_eq!(
        github.requests().iter().filter(|r| r.method == "POST" && r.path == "/repos/acme/rocket/pulls").count(),
        3
    );
    engine
        .act(1, Action::Stack { repo: repo.into(), change: StackChange::Create { pull_requests: pulls.clone() } })
        .unwrap();
    until(|| store.outbox(Some(1)).unwrap().is_empty());
    run(&["switch", "middle"]);
    std::fs::write(work.join("middle"), "new middle").unwrap();
    run(&["commit", "-am", "change middle"]);
    run(&["push", "origin", "middle"]);
    let beside = root.join("beside");
    local.rebase_stack(slug, "main", &names, &beside).unwrap();
    git::Repo::open(beside).unwrap().push_stack().unwrap();
    assert_eq!(run(&["show", "refs/remotes/origin/last:middle"]), "new middle");
    let top = pulls.pop().unwrap();
    let edit = Edit::MergeAsync {
        method: "squash".into(),
        action: "default".into(),
        title: "Merge stack".into(),
        message: String::new(),
        sha: run(&["rev-parse", "refs/remotes/origin/last"]),
        below: pulls,
        bypass: false,
    };
    engine.act(1, Action::edit(repo, top, edit)).unwrap();
    until(|| MergeTrack::load(&store, 1, repo, top).is_some_and(|t| t.status == MergeTrackStatus::Merged));
}
