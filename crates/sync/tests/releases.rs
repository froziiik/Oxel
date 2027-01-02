//! Tests for releases and their files, against the demo GitHub.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use github::{
    auth::{Tokens, now},
    code::Release,
    models::User,
    vault::{MemoryVault, Vault},
};
use serde_json::{Value, json};
use store::{OutboxState, Store};
use sync::{
    Action, Config, Engine, Priority, code,
    releases::{NewFile, ReleaseChange, Save},
    transfers::{Direction, Stage, Transfer, Wanted},
};
use testkit::FakeGitHub;

const REPO: &str = "acme/rocket";

struct World {
    /// First, so it is dropped before the server it still asks things. `None` between two runs.
    engine: Option<Engine>,
    github: FakeGitHub,
    store: Arc<Store>,
    vault: Arc<MemoryVault>,
    dir: tempfile::TempDir,
}

#[track_caller]
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "waited too long for: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

impl World {
    fn new() -> Self {
        let github = FakeGitHub::start();
        testkit::demo::install(&github);
        let vault = Arc::new(MemoryVault::default());
        let tokens =
            Tokens { access: "demo-1".into(), refresh: None, expires_at: Some(now() + 9999), scopes: String::new() };
        vault.save(1, &tokens).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("oxel.db")).unwrap());
        store.save_account(&User { id: 1, login: "mona-dev".into(), ..Default::default() }).unwrap();
        let mut world = Self { engine: None, github, store, vault, dir };
        world.start();
        world.engine().want(1, code::releases(REPO), Priority::Now, 0);
        world.engine().want(1, code::tags(REPO), Priority::Now, 0);
        until("the lists", || world.releases().len() == 3 && world.tags().len() == 3);
        world
    }

    fn start(&mut self) {
        let mut config = Config::new(self.dir.path().into());
        config.web = self.github.url();
        config.api = self.github.url();
        config.downloads = self.dir.path().join("Downloads");
        config.gh = Some(concat!(env!("CARGO_MANIFEST_DIR"), "/../gh/tests/fake_gh.sh").into());
        self.engine = Some(Engine::start(self.store.clone(), self.vault.clone(), config));
    }

    fn engine(&self) -> &Engine {
        self.engine.as_ref().unwrap()
    }

    fn releases(&self) -> Vec<Release> {
        self.store.list(1, &code::releases(REPO).key()).unwrap().unwrap_or_default()
    }

    fn release(&self, tag: &str) -> Option<Release> {
        self.releases().into_iter().find(|r| r.tag_name == tag)
    }

    fn tags(&self) -> Vec<String> {
        let list: Vec<Value> = self.store.list(1, &code::tags(REPO).key()).unwrap().unwrap_or_default();
        list.iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
    }

    fn act(&self, change: ReleaseChange) {
        self.engine().act(1, Action::Release { repo: REPO.into(), change }).unwrap();
    }

    fn settled(&self) {
        until("the outbox", || {
            let list = self.store.outbox(Some(1)).unwrap();
            let failed = list.iter().find(|e| e.state == OutboxState::Failed);
            assert!(failed.is_none(), "{failed:?}");
            list.is_empty()
        });
    }

    fn file(&self, name: &str, bytes: &[u8]) -> NewFile {
        let path: PathBuf = self.dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        NewFile { path, name: name.into(), label: None }
    }

    /// What the page of transfers shows about a file.
    fn transfer(&self, name: &str) -> Transfer {
        self.engine().transfers().into_iter().find(|t| t.name == name).unwrap()
    }

    fn count(&self, method: &str, part: &str) -> usize {
        self.github.requests().iter().filter(|r| r.method == method && r.path.contains(part)).count()
    }
}

fn save(tag: &str) -> Save {
    Save { tag: tag.into(), name: format!("Version {tag}"), body: "**New**".into(), latest: true, ..Save::default() }
}

#[test]
fn a_draft_is_saved_published_and_deleted() {
    let world = World::new();
    world.act(ReleaseChange::Save(Box::new(save("v2.0.0"))));
    assert!(world.release("v2.0.0").unwrap().draft, "shown at once");
    world.settled();
    let draft = world.release("v2.0.0").unwrap();
    assert!(draft.id > 0 && draft.draft && draft.body_html.unwrap().contains("New"));
    assert!(!world.tags().contains(&"v2.0.0".into()), "a draft has no tag");

    let again = Save { release: Some(draft.id), old_tag: "v2.0.0".into(), publish: true, ..save("v2.0.1") };
    world.act(ReleaseChange::Save(Box::new(again)));
    world.settled();
    assert!(!world.release("v2.0.1").unwrap().draft && world.release("v2.0.0").is_none());
    assert_eq!(world.tags()[0], "v2.0.1");
    let sent: Vec<_> = world.github.requests().into_iter().filter(|r| r.method == "PATCH").collect();
    let body: Value = serde_json::from_str(&sent[0].body).unwrap();
    assert_eq!((&body["draft"], &body["make_latest"]), (&json!(false), &json!("true")));

    world.act(ReleaseChange::Delete { id: draft.id, tag: "v2.0.1".into(), with_tag: true });
    assert!(world.release("v2.0.1").is_none() && world.tags().len() == 3, "gone at once");
    world.settled();
    assert!(world.release("v2.0.1").is_none() && world.tags().len() == 3);
}

#[test]
fn a_refused_release_goes_again() {
    let world = World::new();
    world.act(ReleaseChange::Save(Box::new(Save { publish: true, ..save("v1.4.0") })));
    until("the refusal", || world.store.outbox(Some(1)).unwrap().iter().any(|e| e.state == OutboxState::Failed));
    assert_eq!(world.releases().len(), 3);
    // A locked one stays as it is.
    let locked = world.release("v1.3.0").unwrap();
    assert!(locked.immutable);
    world.act(ReleaseChange::Delete { id: 9002, tag: "v1.5.0-rc.1".into(), with_tag: false });
    let edit = Save { release: Some(locked.id), old_tag: "v1.3.0".into(), was_public: true, ..save("v1.3.0") };
    world.act(ReleaseChange::Save(Box::new(edit)));
    until("both", || {
        world.store.outbox(Some(1)).unwrap().iter().filter(|e| e.state == OutboxState::Failed).count() == 2
    });
    until("the old name", || world.release("v1.3.0").unwrap().name.as_deref() == Some("v1.3.0"));
    assert!(world.release("v1.5.0-rc.1").is_none() && world.tags().contains(&"v1.5.0-rc.1".into()));
}

#[test]
fn files_go_up_before_anybody_sees_the_release() {
    let world = World::new();
    let files = vec![world.file("app.zip", b"the app"), world.file("My notes.txt", b"notes")];
    world.act(ReleaseChange::Save(Box::new(Save { publish: true, files, ..save("v2.0.0") })));
    until("it to be out", || world.release("v2.0.0").is_some_and(|r| r.id > 0 && !r.draft && r.assets.len() == 2));
    // The page shows it a moment before the change waits in the outbox.
    until("GitHub to hear of it", || world.published() == 1);
    world.settled();
    let requests = world.github.requests();
    let place =
        |method: &str, part: &str| requests.iter().rposition(|r| r.method == method && r.path.contains(part)).unwrap();
    assert!(place("POST", "/uploads/") < place("PATCH", "/releases/"), "published last");
    let release = world.release("v2.0.0").unwrap();
    assert_eq!(release.assets.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["app.zip", "My.notes.txt"]);
    assert_eq!(release.assets[0].size, 7);
    // The demo makes the checksum from the bytes it got.
    let id = world.engine().download(1, Wanted::file(REPO, "v2.0.0", &release.assets[0]));
    until("the download", || {
        let list = world.engine().transfers();
        matches!(list.iter().find(|t| t.id == id).unwrap().stage, Stage::Done { checked: true, .. })
    });
    assert_eq!(std::fs::read(world.dir.path().join("Downloads/app.zip")).unwrap(), b"the app");
}

#[test]
fn a_name_that_is_taken_can_be_replaced() {
    let world = World::new();
    let file = world.file("SHA256SUMS.txt", b"new sums");
    world.engine().upload_files(1, REPO, "v1.4.0", 9001, &[file]);
    until("the refusal", || matches!(world.transfer("SHA256SUMS.txt").stage, Stage::Failed { taken: true, .. }));
    assert_eq!(world.count("POST", "/uploads/"), 0, "nothing goes up in vain");
    world.engine().try_transfer_again(world.transfer("SHA256SUMS.txt").id, true);
    until("the new file", || matches!(world.transfer("SHA256SUMS.txt").stage, Stage::Done { .. }));
    let files = world.release("v1.4.0").unwrap().assets;
    assert_eq!(files.iter().filter(|a| a.name == "SHA256SUMS.txt").map(|a| a.size).collect::<Vec<_>>(), [8]);
}

#[test]
fn half_a_file_is_cleared_away() {
    let world = World::new();
    let file = world.file("break.bin", &[7; 1000]);
    world.engine().upload_files(1, REPO, "v1.4.0", 9001, &[file]);
    until("the failure", || matches!(world.transfer("break.bin").stage, Stage::Failed { taken: false, .. }));
    assert_eq!(world.count("DELETE", "/releases/assets/"), 1);
    world.engine().try_transfer_again(world.transfer("break.bin").id, false);
    until("the file", || matches!(world.transfer("break.bin").stage, Stage::Done { .. }));
    let file = world.release("v1.4.0").unwrap().assets.pop().unwrap();
    assert_eq!((file.state.as_str(), file.size), ("uploaded", 1000));
}

#[test]
fn a_file_whose_answer_got_lost_shows_in_its_release() {
    let world = World::new();
    let file = world.file("lost.bin", b"all of it");
    world.engine().upload_files(1, REPO, "v1.4.0", 9001, &[file]);
    until("the failure", || matches!(world.transfer("lost.bin").stage, Stage::Failed { taken: false, .. }));
    // The release is fetched before the row changes.
    let release = world.release("v1.4.0").unwrap();
    assert!(release.assets.iter().any(|a| a.name == "lost.bin"), "{:?}", release.assets);
}

#[test]
fn a_canceled_upload_leaves_a_draft_alone() {
    let world = World::new();
    let missing = NewFile { path: world.dir.path().join("gone.zip"), name: "gone.zip".into(), label: None };
    let files = vec![world.file("app.zip", b"the app"), missing];
    world.act(ReleaseChange::Save(Box::new(Save { publish: true, files, ..save("v2.0.0") })));
    let failed = || {
        let list = world.engine().transfers();
        list.iter().any(|t| t.name == "gone.zip" && matches!(t.stage, Stage::Failed { taken: false, .. }))
    };
    until("the failure", failed);
    world.settled();
    assert!(world.release("v2.0.0").unwrap().draft, "it waits for the file that is missing");
    // Without that file the release is complete.
    world.engine().drop_transfer(world.transfer("gone.zip").id);
    until("it to be out", || !world.release("v2.0.0").unwrap().draft);
}

impl World {
    /// A draft whose file can't be read, so that it waits. With `publish` it goes out once the file is up.
    fn waiting_draft(&self, publish: bool) -> (u64, PathBuf) {
        let path = self.dir.path().join("late.zip");
        let files = vec![NewFile { path: path.clone(), name: "late.zip".into(), label: None }];
        self.act(ReleaseChange::Save(Box::new(Save { publish, files, ..save("v2.0.0") })));
        until("the failure", || {
            let list = self.engine().transfers();
            list.iter().any(|t| t.name == "late.zip" && matches!(t.stage, Stage::Failed { .. }))
        });
        self.settled();
        (self.release("v2.0.0").unwrap().id, path)
    }

    /// The file is there now.
    fn send_late(&self, path: &PathBuf) {
        std::fs::write(path, b"late").unwrap();
        self.engine().try_transfer_again(self.transfer("late.zip").id, false);
        until("the file", || matches!(self.transfer("late.zip").stage, Stage::Done { .. }));
    }

    /// How often a release was shown to everybody.
    fn published(&self) -> usize {
        let all = self.github.requests();
        all.iter().filter(|r| r.method == "PATCH" && r.body.contains(r#""draft":false"#)).count()
    }
}

#[test]
fn canceling_the_last_moment_publishes_nothing() {
    let world = World::new();
    let (cancel, canceled) = mpsc::channel::<()>();
    let (arrive, arrived) = mpsc::channel::<()>();
    let (canceled, arrive) = (Mutex::new(canceled), Mutex::new(arrive));
    world.github.on_upload(move || {
        arrive.lock().unwrap().send(()).unwrap();
        let _ = canceled.lock().unwrap().recv_timeout(Duration::from_secs(10));
    });
    let files = vec![world.file("app.zip", b"the app")];
    world.act(ReleaseChange::Save(Box::new(Save { publish: true, files, ..save("v2.0.0") })));
    // GitHub has all of the file, and its answer is on the way.
    arrived.recv_timeout(Duration::from_secs(10)).unwrap();
    world.engine().drop_transfer(world.transfer("app.zip").id);
    cancel.send(()).unwrap();
    until("the file", || world.release("v2.0.0").is_some_and(|r| r.assets.len() == 1));
    // Whatever goes up next comes after what the canceled one would have done.
    let other = world.file("other.txt", b"other");
    world.engine().upload_files(1, REPO, "v1.4.0", 9001, &[other]);
    arrived.recv_timeout(Duration::from_secs(10)).unwrap();
    cancel.send(()).unwrap();
    until("the other", || matches!(world.transfer("other.txt").stage, Stage::Done { .. }));
    world.settled();
    assert_eq!(world.published(), 0);
    assert!(world.release("v2.0.0").unwrap().draft);
}

#[test]
fn publishing_later_waits_for_files_of_an_earlier_save() {
    let world = World::new();
    let (id, path) = world.waiting_draft(false);
    let publish = Save { release: Some(id), old_tag: "v2.0.0".into(), publish: true, ..save("v2.0.0") };
    world.act(ReleaseChange::Save(Box::new(publish)));
    world.settled();
    assert_eq!((world.published(), world.release("v2.0.0").unwrap().draft), (0, true), "a file is missing");
    world.send_late(&path);
    until("it to be out", || world.published() == 1);
    world.settled();
    assert_eq!((world.published(), world.release("v2.0.0").unwrap().draft), (1, false));
}

#[test]
fn a_draft_stays_one_if_the_user_changed_their_mind() {
    let world = World::new();
    let (id, path) = world.waiting_draft(true);
    let draft = Save { release: Some(id), old_tag: "v2.0.0".into(), ..save("v2.0.0") };
    world.act(ReleaseChange::Save(Box::new(draft)));
    world.settled();
    world.send_late(&path);
    world.settled();
    assert_eq!((world.published(), world.release("v2.0.0").unwrap().draft), (0, true));
}

#[test]
fn a_file_that_arrived_before_the_restart_is_fine() {
    let mut world = World::new();
    let (_, path) = world.waiting_draft(true);
    let mut saved: Vec<Transfer> = world.store.setting("uploads").unwrap().unwrap();
    world.engine = None;
    // GitHub took it, and Oxel ended before the answer.
    std::fs::write(&path, b"late").unwrap();
    let release = world.release("v2.0.0").unwrap().id;
    let to = format!("{}/uploads/repos/acme/rocket/releases/{release}/assets?name=late.zip", world.github.url());
    let agent = github::ureq::agent();
    agent.post(to).header("Authorization", "Bearer demo-1").send(b"late".as_slice()).unwrap();
    saved[0].stage = Stage::Running;
    world.store.set_setting("uploads", &saved).unwrap();
    world.start();
    until("it to be out", || !world.release("v2.0.0").unwrap().draft);
    assert_eq!(world.count("POST", "/uploads/"), 1, "it doesn't go up again");
}

#[test]
fn a_file_is_only_replaced_by_one_that_can_be_read() {
    let world = World::new();
    let gone = NewFile { path: world.dir.path().join("moved.txt"), name: "SHA256SUMS.txt".into(), label: None };
    world.engine().upload_files(1, REPO, "v1.4.0", 9001, &[gone]);
    let failed = || matches!(world.transfer("SHA256SUMS.txt").stage, Stage::Failed { .. });
    until("the failure", failed);
    world.engine().try_transfer_again(world.transfer("SHA256SUMS.txt").id, true);
    until("the next failure", failed);
    assert_eq!(world.count("DELETE", "/assets/"), 0);
}

#[test]
fn a_release_that_is_not_there_yet_keeps_its_tag() {
    let world = World::new();
    world.act(ReleaseChange::Delete { id: 0, tag: "v1.4.0".into(), with_tag: true });
    until("the refusal", || world.store.outbox(Some(1)).unwrap().iter().any(|e| e.state == OutboxState::Failed));
    assert_eq!(world.count("DELETE", "/"), 0);
    let why = world.store.outbox(Some(1)).unwrap()[0].error.clone().unwrap();
    assert_eq!(why, "this release isn't on GitHub yet");
    until("the tag", || world.tags().contains(&"v1.4.0".into()));
}

#[test]
fn signing_out_ends_its_uploads() {
    let world = World::new();
    world.waiting_draft(true);
    world.engine().sign_out(1);
    assert!(world.engine().transfers().is_empty());
    assert!(world.store.setting::<Vec<Transfer>>("uploads").unwrap().unwrap().is_empty());
}

#[test]
fn uploads_go_on_after_a_restart() {
    let mut world = World::new();
    // Offline, so that it can't get through before the end.
    world.github.set_offline(true);
    let file = world.file("app.zip", b"the app");
    world.engine().upload_files(1, REPO, "v1.4.0", 9001, &[file]);
    until("it to be given up", || matches!(world.transfer("app.zip").stage, Stage::Failed { .. }));
    let mut saved: Vec<Transfer> = world.store.setting("uploads").unwrap().unwrap();
    world.engine = None;
    // As if Oxel had ended in the middle.
    saved[0].stage = Stage::Running;
    assert!(matches!(saved[0].way, Direction::Up { release: 9001, .. }));
    world.store.set_setting("uploads", &saved).unwrap();
    world.github.set_offline(false);
    world.start();
    until("the file", || world.release("v1.4.0").unwrap().assets.iter().any(|a| a.name == "app.zip"));
    until("a clean list", || world.store.setting::<Vec<Transfer>>("uploads").unwrap().unwrap().is_empty());
}

#[test]
fn downloads_are_checked_and_can_be_canceled() {
    let world = World::new();
    let folder = world.dir.path().join("Downloads");
    let ended = |id: u64| {
        until("the end", || !world.engine().transfers().iter().any(|t| t.id == id && t.is_open()));
        world.engine().transfers().into_iter().find(|t| t.id == id).map(|t| t.stage)
    };
    // The demo has a wrong checksum for this one.
    let wrong = &world.release("v1.5.0-rc.1").unwrap().assets[0];
    let id = world.engine().download(1, Wanted::file(REPO, "v1.5.0-rc.1", wrong));
    let Some(Stage::Failed { why, .. }) = ended(id) else { panic!("it was kept") };
    assert_eq!(why, "the file has another checksum than on GitHub");

    let big = &world.release("v1.4.0").unwrap().assets[0];
    let id = world.engine().download(1, Wanted::file(REPO, "v1.4.0", big));
    until("a part of it", || world.engine().transfers().iter().any(|t| t.id == id && t.done > 0));
    world.engine().drop_transfer(id);
    until("an empty folder", || std::fs::read_dir(&folder).unwrap().count() == 0);

    // The same twice: neither replaces the other.
    for name in ["rocket-v1.4.0.zip", "rocket-v1.4.0 (2).zip"] {
        let id = world.engine().download(1, Wanted::code(REPO, "v1.4.0", true));
        assert_eq!(ended(id), Some(Stage::Done { at: Some(folder.join(name)), checked: false }));
        assert_eq!(folder.join(name).metadata().unwrap().len(), 300_000);
    }

    // A branch as a zip, and one file of it.
    let id = world.engine().download(1, Wanted::zip(REPO, "", "main"));
    assert_eq!(ended(id), Some(Stage::Done { at: Some(folder.join("rocket-main.zip")), checked: false }));
    world.engine().want(1, code::tree(REPO, "main", true), Priority::Now, 0);
    let tree = || world.store.page_as::<Value>(1, &code::tree(REPO, "main", true).key()).unwrap();
    until("the tree", || tree().is_some());
    let tree = tree().unwrap();
    let file = tree["tree"].as_array().unwrap().iter().find(|e| e["path"] == "SECURITY.md").unwrap();
    let id = world.engine().download(1, Wanted::blob(REPO, "main", "SECURITY.md", file["sha"].as_str().unwrap(), 0));
    assert_eq!(ended(id), Some(Stage::Done { at: Some(folder.join("SECURITY.md")), checked: false }));
    assert!(std::fs::read_to_string(folder.join("SECURITY.md")).unwrap().starts_with("# Security"));
}

// The stand-in for `gh` is a shell script.
#[cfg(unix)]
#[test]
fn gh_says_who_built_a_file() {
    use sync::transfers::Origin;

    let world = World::new();
    let id = world.engine().download(1, Wanted::code(REPO, "v1.4.0", true));
    let now = || world.engine().transfers().into_iter().find(|t| t.id == id).unwrap();
    until("the file", || !now().is_open());
    world.engine().verify(id);
    until("an answer", || !matches!(now().origin, None | Some(Origin::Asking)));
    let origin = Origin::Known { workflow: ".github/workflows/release.yml".into(), commit: "abc123".into() };
    assert_eq!(now().origin, Some(origin));
}

#[test]
fn tags_and_notes() {
    let world = World::new();
    let new = ReleaseChange::CreateTag { tag: "v9".into(), target: "main".into(), message: "Nine".into() };
    world.act(new);
    assert_eq!(world.tags()[0], "v9");
    world.settled();
    assert_eq!((world.tags().len(), world.count("POST", "/git/tags")), (4, 1));
    world.act(ReleaseChange::DeleteTag { tag: "v9".into() });
    assert_eq!(world.tags().len(), 3);
    world.settled();
    assert_eq!(world.tags().len(), 3);
    // The tag of a locked release stays.
    world.act(ReleaseChange::DeleteTag { tag: "v1.3.0".into() });
    until("the refusal", || !world.store.outbox(Some(1)).unwrap().is_empty() && world.tags().len() == 3);

    let notes = world.engine().generate_notes(1, REPO, "v9", Some("main"), Some("v1.3.0"));
    let notes = notes.recv_blocking().unwrap().unwrap();
    assert!(notes.body.contains("compare/v1.3.0...v9"), "{}", notes.body);
}
