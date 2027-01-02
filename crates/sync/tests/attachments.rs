//! Pictures in comments. The demo server plays GitHub, and `fake_gh.sh` plays `gh`, the only one
//! that may upload them.
#![cfg(unix)]

use std::{
    cell::RefCell,
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use github::{
    auth::{Tokens, now},
    models::{Issue, TimelineEvent, User},
    vault::{MemoryVault, Vault},
};
use store::{OutboxEntry, OutboxState, Store};
use sync::{
    Action, Config, Created, Edit, Engine, Priority, Remark, Want,
    attachments::{CanAttach, Shelf, attachments, reference},
    wants,
};
use testkit::FakeGitHub;

const FAKE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../gh/tests/fake_gh.sh");
const REPO: &str = "acme/rocket";
const PULL: u64 = 42;
const ISSUE: u64 = 38;

struct World {
    /// First, so it is dropped before the server it still asks things.
    engine: Option<Arc<Engine>>,
    /// Text fields that are still open. Files of a text that isn't queued yet are only safe with one.
    fields: RefCell<Vec<Shelf>>,
    github: FakeGitHub,
    store: Arc<Store>,
    /// Whether Oxel may use `gh`.
    gh: bool,
    dir: tempfile::TempDir,
}

impl World {
    fn new(conf: &str) -> Self {
        let github = testkit::demo::start_on(0);
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(FAKE, dir.path().join("gh")).unwrap();
        let store = Arc::new(Store::open(&dir.path().join("oxel.db")).unwrap());
        store.save_account(&User { id: 1, login: "mona-dev".into(), ..Default::default() }).unwrap();
        let mut world = Self { github, store, engine: None, fields: RefCell::default(), gh: true, dir };
        world.gh_does(conf);
        world.start();
        world
    }

    /// Starts Oxel, again if it runs already.
    fn start(&mut self) {
        self.engine = None;
        self.fields.borrow_mut().clear();
        let vault = Arc::new(MemoryVault::default());
        let tokens =
            Tokens { access: "demo-1".into(), refresh: None, expires_at: Some(now() + 9999), scopes: "repo".into() };
        vault.save(1, &tokens).unwrap();
        let mut config = Config::new(self.dir.path().into());
        (config.web, config.api) = (self.github.url(), self.github.url());
        config.poll_every = Duration::from_millis(300);
        config.gh = self.gh.then(|| self.dir.path().join("gh").display().to_string());
        self.engine = Some(Arc::new(Engine::start(self.store.clone(), vault, config)));
    }

    fn engine(&self) -> &Engine {
        self.engine.as_ref().unwrap()
    }

    fn gh_does(&self, conf: &str) {
        let log = self.dir.path().join("log");
        let conf = format!("server={}\nlog='{}'\n{conf}\n", self.github.url(), log.display());
        std::fs::write(self.dir.path().join("fake_gh.conf"), conf).unwrap();
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("log")).unwrap_or_default()
    }

    fn get(&self, want: &Want) {
        self.engine().want(1, want.clone(), Priority::Now, 0);
        until("the page", || {
            !self.engine().page_state(1, &want.key()).loading && self.store.page(1, &want.key()).unwrap().is_some()
        });
    }

    /// Comments as they are on GitHub now.
    fn comments(&self, number: u64) -> Vec<TimelineEvent> {
        let want = wants::timeline(REPO, number);
        self.get(&want);
        let events: Vec<TimelineEvent> = self.store.list(1, &want.key()).unwrap().unwrap();
        events.into_iter().filter(|e| e.event == "commented").collect()
    }

    fn issue(&self, number: u64) -> Issue {
        self.get(&wants::issue(REPO, number));
        self.store.page_as(1, &wants::issue(REPO, number).key()).unwrap().unwrap()
    }

    /// A text with a new picture in it.
    fn text(&self, before: &str) -> String {
        let shelf = self.engine().shelf();
        let url = shelf.add_picture("png", &picture()).unwrap();
        self.fields.borrow_mut().push(shelf);
        format!("{before}\n\n{}", reference("The [login] page", &url))
    }

    fn act(&self, action: Action) {
        self.engine().act(1, action).unwrap();
        self.fields.borrow_mut().clear();
    }

    fn entry(&self) -> OutboxEntry {
        self.store.outbox(None).unwrap().remove(0)
    }

    fn sent(&self) {
        until("an empty outbox", || self.store.outbox(None).unwrap().is_empty());
    }

    fn refused(&self) -> String {
        until("a refusal", || self.store.outbox(None).unwrap().iter().any(|e| e.state == OutboxState::Failed));
        self.entry().error.unwrap()
    }

    fn files(&self) -> usize {
        std::fs::read_dir(self.dir.path().join("attachments")).map_or(0, Iterator::count)
    }
}

fn picture() -> Vec<u8> {
    let mut png = std::io::Cursor::new(vec![]);
    let picture = image::RgbImage::from_fn(40, 20, |x, y| image::Rgb([x as u8 * 6, y as u8 * 12, 90]));
    picture.write_to(&mut png, image::ImageFormat::Png).unwrap();
    png.into_inner()
}

fn comment(number: u64, body: String) -> Action {
    Action::edit(REPO, number, Edit::Comment { body })
}

#[track_caller]
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "waited too long: {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_comment_keeps_its_picture_until_it_is_sent() {
    let mut world = World::new("");
    world.github.set_offline(true);
    let text = world.text("Look:");
    let url = attachments(&text)[0].url();
    // It shows at once.
    let shown = world.engine().image(1, &url).unwrap();
    assert_eq!(std::fs::read(&shown.file).unwrap(), picture());
    world.act(comment(PULL, text));

    // Without a connection it waits, also through a restart that removes what nobody needs.
    let lost = world.engine().shelf().add_picture("png", &picture()).unwrap();
    let waits = |world: &World| world.entry().state == OutboxState::Waiting;
    until("a pause", || waits(&world));
    world.engine = None;
    // It may have stopped in the middle of another try. This is about the pause between them.
    world.store.set_outbox_state(1, world.entry().id, OutboxState::Waiting).unwrap();
    world.start();
    until("a clean folder", || world.engine().attached_file(&lost).is_none());
    assert!(world.engine().image(1, &url).is_some());
    until("a pause", || waits(&world));

    world.github.set_offline(false);
    world.sent();
    let new = world.comments(PULL).pop().unwrap();
    let there = format!("Look:\n\n![The \\[login\\] page]({}/user-attachments/assets/1/image.png)", world.github.url());
    assert_eq!(new.body.as_deref(), Some(there.as_str()));
    assert_eq!(world.github.assets(), [("image.png".to_string(), picture())]);
    until("a clean folder", || world.files() == 0);
    // Which address the command gets, and no more than that.
    let folder = url.trim_start_matches("oxel-attachment:");
    assert!(
        world.log().contains(&format!("comment 42 --repo={REPO} --body-file=- --attach=./{folder}")),
        "{}",
        world.log()
    );
}

#[test]
fn new_issues_pull_requests_and_descriptions_take_files() {
    let world = World::new("");
    let created = |action: Action| {
        let id = world.engine().create(1, action).unwrap();
        world.fields.borrow_mut().clear();
        world.sent();
        world.store.setting::<Created>(&format!("created:{id}")).unwrap().unwrap()
    };
    let issue = created(Action::CreateIssue {
        repo: REPO.into(),
        title: "It \"breaks\"".into(),
        body: world.text("See"),
        labels: vec!["bug".into()],
        assignees: vec!["mona-dev".into()],
        milestone: None,
        kind: None,
        projects: vec![],
    });
    assert!(!issue.is_pr);
    let saved = world.issue(issue.number);
    assert_eq!(saved.title, "It \"breaks\"");
    assert!(saved.body.unwrap().contains("/user-attachments/assets/1/image.png)"));
    // `gh` didn't get these, they follow.
    assert_eq!((saved.labels[0].name.as_str(), saved.assignees[0].login.as_str()), ("bug", "mona-dev"));

    let pull = created(Action::CreatePull {
        on_top: None,
        repo: REPO.into(),
        head: "feature".into(),
        base: "main".into(),
        title: "New".into(),
        body: world.text("See"),
        draft: true,
        reviewers: vec![],
        projects: vec![],
    });
    assert!(pull.is_pr);
    assert!(world.issue(pull.number).body.unwrap().contains("/assets/2/image.png)"));

    world.get(&wants::pull(REPO, PULL));
    for (nth, number) in [(3, PULL), (4, ISSUE)] {
        let edit = Edit::ChangeComment { on: Remark::Description, body: world.text("Changed"), before: None };
        world.act(Action::edit(REPO, number, edit));
        world.sent();
        let body = world.issue(number).body.unwrap();
        assert!(body.starts_with("Changed") && body.contains(&format!("/assets/{nth}/image.png)")), "{body}");
    }
    let log = world.log();
    for command in ["issue create", "pr create", "pr edit 42", "issue edit 38"] {
        assert!(log.contains(command), "{command} is missing in {log}");
    }
}

#[test]
fn a_refused_upload_posts_nothing_and_keeps_the_file() {
    let world = World::new("upload=none");
    let before = world.comments(PULL).len();
    world.act(comment(PULL, world.text("Look:")));
    let why = world.refused();
    assert_eq!(why, "gh said: could not upload image.png: attaching files requires write access to the repository");
    assert_eq!((world.comments(PULL).len(), world.files()), (before, 1));

    // The user tries again after getting access, and then a file goes missing.
    world.gh_does("");
    world.engine().retry(&world.entry()).unwrap();
    world.sent();
    assert_eq!(world.comments(PULL).len(), before + 1);

    let text = world.text("Gone");
    std::fs::remove_file(world.engine().attached_file(&attachments(&text)[0].url()).unwrap()).unwrap();
    world.act(comment(PULL, text));
    assert_eq!(world.refused(), "image.png is no longer there. Add it again");
    world.engine().discard(&world.entry()).unwrap();
    until("a clean folder", || world.files() == 0);
}

#[test]
fn a_comment_that_lacks_one_of_its_files_says_so() {
    let world = World::new("upload=second");
    let shelf = world.engine().shelf();
    let urls = [shelf.add_picture("png", &picture()).unwrap(), shelf.add_picture("png", &picture()).unwrap()];
    assert!(urls[1].ends_with("/image-2.png"));
    let text = urls.map(|url| reference("x", &url)).join("\n\n");
    world.act(comment(ISSUE, text));
    let why = world.refused();
    assert!(
        why.starts_with("this is on GitHub now, but not with all of its files: could not upload image-2.png"),
        "{why}"
    );
}

#[test]
fn nothing_is_uploaded_twice_when_the_answer_gets_lost() {
    let mut world = World::new("upload=lost");
    let before = world.comments(PULL).len();
    let text = world.text("Look:");
    world.act(comment(PULL, text.clone()));
    world.sent();
    assert_eq!((world.comments(PULL).len(), world.github.assets().len()), (before + 1, 1));

    // Oxel stops after GitHub got it and before it could write that down.
    let again = world.text("Look:");
    world.engine = None;
    let action = serde_json::to_string(&comment(PULL, text)).unwrap();
    let id = world.store.queue(1, &action).unwrap();
    world.store.set_outbox_state(1, id, OutboxState::Sending).unwrap();
    // This one never got there.
    let action = serde_json::to_string(&comment(PULL, again.replace("Look", "Listen"))).unwrap();
    let id = world.store.queue(1, &action).unwrap();
    world.store.set_outbox_state(1, id, OutboxState::Sending).unwrap();
    world.start();
    assert!(world.refused().contains("may already be on GitHub"));
    assert!(world.entry().action.contains("Listen"));
    assert_eq!((world.comments(PULL).len(), world.github.assets().len()), (before + 1, 1));
}

#[test]
fn a_waiting_comment_uses_only_the_gh_that_the_settings_name() {
    let mut world = World::new("");
    let text = world.text("Look:");
    world.engine = None;
    world.store.queue(1, &serde_json::to_string(&comment(PULL, text)).unwrap()).unwrap();
    // The outbox is looked at right after the start, so nothing can come later.
    world.gh = false;
    world.start();
    assert_eq!(world.refused(), "GitHub's gh command is off in the settings");
    assert_eq!(world.log(), "");
    world.gh = true;
    world.start();
    world.engine().retry(&world.entry()).unwrap();
    world.sent();
    assert!(world.log().contains("comment 42"));
}

#[test]
fn says_what_is_missing() {
    let world = World::new("version=2.98.0");
    until("a look at gh", || world.engine().can_attach(1) != CanAttach::Looking);
    let CanAttach::No(why) = world.engine().can_attach(1) else { panic!("too old") };
    assert_eq!(why, format!("this needs gh 2.99.0, and yours is 2.98.0. {}", gh::UPGRADE));
    world.act(comment(PULL, world.text("Look:")));
    assert_eq!(world.refused(), why);
    world.engine().discard(&world.entry()).unwrap();

    let reply = Edit::Reply { to: 9001, body: world.text("Look:") };
    world.act(Action::edit(REPO, PULL, reply));
    assert!(world.refused().contains("can only add files to new comments"));
    assert!(world.github.assets().is_empty());
}

#[test]
fn files_are_checked_named_and_made_smaller() {
    let world = World::new("");
    let shelf = world.engine().shelf();
    let from = tempfile::tempdir().unwrap();
    let put = |name: &str, bytes: &[u8]| {
        let path: &Path = from.path();
        std::fs::write(path.join(name), bytes).unwrap();
        shelf.add_file(&path.join(name))
    };
    assert!(put("notes.txt", b"x").unwrap_err().contains("doesn't take notes.txt"));
    assert!(shelf.add_file(from.path()).unwrap_err().contains("is a folder"));
    let url = put("Screen Shot (1).PNG", &picture()).unwrap();
    assert!(url.ends_with("/Screen-Shot-1.png"));
    assert!(put("clip.mov", b"x").unwrap().ends_with("/clip.mov"));

    let file = |url: &str| attachments(&reference("", url)).remove(0);
    let half = world.engine().halve(&file(&url)).unwrap();
    let facts = world.engine().file_facts(&file(&half)).unwrap();
    assert_eq!((facts.size, facts.can_be_half, file(&half).is_half()), (Some((20, 10)), true, true));
    assert_eq!(world.engine().halve(&file(&half)).unwrap(), url);

    // Something that GitHub doesn't take becomes something that it does.
    let mut tiff = std::io::Cursor::new(vec![]);
    image::RgbImage::new(3, 3).write_to(&mut tiff, image::ImageFormat::Tiff).unwrap();
    assert!(shelf.add_picture("tiff", tiff.get_ref()).unwrap().ends_with("/image.png"));
    assert!(shelf.add_picture("ico", b"nonsense").is_err());
}
