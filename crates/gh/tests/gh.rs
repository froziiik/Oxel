//! Running the command, against a script that stands in for it.
#![cfg(unix)]

use std::{
    fs::OpenOptions,
    io::Write,
    path::PathBuf,
    time::{Duration, Instant},
};

use gh::{Answer, Call, Event, EventKind, Gh, GhError, Heard, Version};

const FAKE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_gh.sh");
const NEVER: Duration = Duration::from_millis(400);

/// A folder with a fake gh in it, and how it behaves.
struct Fake(tempfile::TempDir);

impl Fake {
    fn new(conf: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(FAKE, dir.path().join("gh")).unwrap();
        let conf = format!("server=\nlog='{}'\n{conf}\n", dir.path().join("log").display());
        std::fs::write(dir.path().join("fake_gh.conf"), conf).unwrap();
        Self(dir)
    }

    fn path(&self) -> String {
        self.0.path().join("gh").display().to_string()
    }

    fn gh(&self) -> Gh {
        Gh::find(&self.path(), false).unwrap()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.0.path().join("log")).unwrap_or_default()
    }
}

fn get(path: &str) -> Call<'_> {
    Call { method: "GET", path, headers: &[("Accept", "application/json")], body: None }
}

fn body(answer: &Answer) -> &str {
    std::str::from_utf8(&answer.body).unwrap()
}

#[test]
fn finds_it_and_who_is_signed_in() {
    let fake = Fake::new("");
    let gh = fake.gh();
    assert_eq!(gh.version(), Version(2, 106, 0));
    let accounts = gh.accounts().unwrap();
    let names: Vec<_> = accounts.iter().map(|a| (a.login.as_str(), a.active, a.works)).collect();
    assert_eq!(names, [("mona-dev", true, true), ("sam-work", false, true)]);
    assert_eq!(accounts[0].scopes, ["gist", "read:org", "repo", "workflow"]);

    assert_eq!(Gh::find("/nowhere/gh", false), Err(GhError::NotThere(PathBuf::from("/nowhere/gh"))));
    // Some other program.
    assert!(matches!(Gh::find("/bin/ls", false), Err(GhError::Failed(_))));
}

#[test]
fn an_old_one_says_what_it_lacks() {
    let fake = Fake::new("version=2.80.0");
    let gh = fake.gh();
    let old = gh.accounts().unwrap_err();
    assert_eq!(old.to_string(), format!("this needs gh 2.81.0, and yours is 2.80.0. {}", gh::UPGRADE));
    // It doesn't know a flag that is always tried. Requests work without it.
    assert_eq!(body(&gh.api(&get("/canned/list"), "mona-dev").unwrap()), "[1,2]");
}

#[test]
fn asks_for_pages_and_only_for_news() {
    let gh = Fake::new("");
    let gh = gh.gh();
    let first = gh.api(&get("/canned/list"), "mona-dev").unwrap();
    assert_eq!((first.status, body(&first)), (200, "[1,2]"));
    let header = |name: &str| first.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
    assert_eq!(header("Link"), Some("<https://api.github.com/canned/list?page=2>; rel=\"next\""));
    let again = Call { headers: &[("If-None-Match", header("Etag").unwrap())], ..get("/canned/list") };
    assert_eq!(gh.api(&again, "mona-dev").unwrap().status, 304);
    assert_eq!(body(&gh.api(&get("/canned/list?page=2"), "mona-dev").unwrap()), "[3]");
    let missing = gh.api(&get("/canned/nothing"), "mona-dev").unwrap();
    assert_eq!((missing.status, body(&missing)), (404, r#"{"message":"Not Found"}"#));
    assert_eq!(body(&gh.api(&get("/canned/log"), "mona-dev").unwrap()), "a \u{1b}[31mred\u{1b}[0m word");
}

#[test]
fn a_body_goes_in_as_it_is() {
    let fake = Fake::new("");
    // Larger than a pipe holds, so writing it and reading the answer have to happen together.
    let long = format!("{{\"title\":\"--web $(id) `id`\",\"body\":\"{}\"}}", "x".repeat(300_000));
    let call = Call { method: "POST", body: Some(&long), ..get("/canned/echo") };
    assert_eq!(body(&fake.gh().api(&call, "mona-dev").unwrap()), long);
}

#[test]
fn another_login_gets_its_token_and_nobody_sees_it() {
    let fake = Fake::new("");
    let gh = fake.gh();
    let who = |login: &str| body(&gh.api(&get("/canned/who"), login).unwrap()).to_string();
    assert_eq!(who("Mona-Dev"), "\"fake-gh-mona-dev\"");
    assert!(!fake.log().contains("(token)"), "the active login needs none");
    assert_eq!(who("sam-work"), "\"fake-gh-sam-work\"");
    let log = fake.log();
    assert_eq!(log.matches("(token)").count(), 1, "only the request itself has it: {log}");
    assert!(!log.contains("fake-gh-"), "{log}");
    let stranger = gh.api(&get("/canned/who"), "ada").unwrap_err();
    assert_eq!(stranger.to_string(), "gh isn't signed in as ada. Run `gh auth login`");
}

#[test]
fn failures_say_whether_github_heard_of_it() {
    let gh = Fake::new("");
    let gh = gh.gh();
    let why = |path: &str| gh.api(&get(path), "mona-dev").unwrap_err();
    assert_eq!(why("/canned/away"), GhError::Offline { arrived: false });
    assert_eq!(why("/canned/broken"), GhError::Offline { arrived: true });
    assert_eq!(why("/canned/signed-out"), GhError::NotSignedIn("mona-dev".into()));
    assert_eq!(why("/canned/expired"), GhError::NotSignedIn("mona-dev".into()));
}

#[test]
fn one_that_hangs_is_ended() {
    let gh = Fake::new("");
    let gh = gh.gh();
    let start = Instant::now();
    let result = gh.api_into(&get("/canned/hang"), "mona-dev", NEVER, &mut |_| Ok(()));
    assert_eq!(result, Err(GhError::TimedOut(NEVER)));
    assert!(start.elapsed() < Duration::from_secs(10), "it waited {:?}", start.elapsed());
}

#[test]
fn listens_until_it_is_dropped() {
    let gh = Fake::new("");
    let gh = gh.gh();
    let mut lines = gh.lines(&["event", "listen"], "mona-dev").unwrap();
    let wait = Duration::from_secs(10);
    assert_eq!((lines.next(wait), lines.next(wait)), (Heard::Line("one".into()), Heard::Line("two".into())));
    assert_eq!(lines.next(Duration::from_millis(50)), Heard::Nothing);
    let start = Instant::now();
    drop(lines);
    assert!(start.elapsed() < Duration::from_secs(10));
    let mut lines = gh.lines(&["nonsense"], "mona-dev").unwrap();
    assert!(matches!(lines.next(wait), Heard::End(end) if end.code == Some(1) && end.stderr.contains("nonsense")));
}

#[test]
fn read_only_mode_starts_nothing_that_changes() {
    let fake = Fake::new("");
    let gh = Gh::find(&fake.path(), true).unwrap();
    let before = fake.log();
    let post = Call { method: "POST", body: Some("{}"), ..get("/canned/echo") };
    let mutation = Call { path: "graphql", body: Some(r#"{"query":"mutation { x }"}"#), ..post };
    assert_eq!(gh.api(&post, "mona-dev"), Err(GhError::ReadOnly));
    assert_eq!(gh.api(&mutation, "mona-dev"), Err(GhError::ReadOnly));
    assert_eq!(gh.run(&["issue", "comment", "1", "--body=x"], None, "mona-dev"), Err(GhError::ReadOnly));
    assert!(matches!(gh.lines(&["event", "listen"], "mona-dev"), Err(GhError::ReadOnly)));
    assert_eq!(fake.log(), before, "nothing was started");
    let query = Call { path: "graphql", body: Some(r#"{"query":"query { x }"}"#), ..post };
    assert!(gh.api(&query, "mona-dev").is_ok());
}

#[test]
fn follows_events_from_a_file_and_reports_when_off() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("events.jsonl");
    let fake = Fake::new(&format!("events='{}'", file.display()));
    let gh = fake.gh();
    let mut lines = gh.lines(&["event", "listen", "--follow"], "mona-dev").unwrap();
    let wait = Duration::from_secs(10);
    let append = |line: &str| {
        let mut out = OpenOptions::new().create(true).append(true).open(&file).unwrap();
        writeln!(out, "{line}").unwrap();
    };
    append(r#"{"id":"1","type":"com.github.pull_request.review.submitted.v1"}"#);
    let Heard::Line(first) = lines.next(wait) else { panic!("expected first event") };
    assert_eq!(Event::read(&first), Some(Event { kind: EventKind::Review, id: "1".into() }));
    assert!(lines.said().starts_with("Listening for events"));
    assert_eq!(lines.said(), "", "each word once");
    append(r#"{"id":"2","type":"com.github.pull_request.state.changed.v2"}"#);
    let Heard::Line(second) = lines.next(wait) else { panic!("expected second event") };
    assert_eq!(Event::read(&second), Some(Event { kind: EventKind::State, id: "2".into() }));
    drop(lines);

    let off = Fake::new("events=off");
    let mut lines = off.gh().lines(&["event", "listen", "--follow"], "mona-dev").unwrap();
    let Heard::End(end) = lines.next(wait) else { panic!("expected end") };
    assert!(!end.worked());
    assert!(end.why().to_string().contains("not enabled for this account"), "{}", end.why());
}

/// Run by hand with `cargo test -p gh -- --ignored`. It only reads, and prints nothing about the account.
#[test]
#[ignore = "uses the gh that is installed, and the network"]
fn the_installed_gh_answers() {
    let gh = Gh::find("", true).unwrap();
    let accounts = gh.accounts().unwrap();
    let active = accounts.iter().find(|a| a.active).expect("gh is signed in");
    let answer = gh.api(&get("/user"), &active.login).unwrap();
    assert_eq!(answer.status, 200);
    let user: serde_json::Value = serde_json::from_slice(&answer.body).unwrap();
    assert!(user["login"].as_str().is_some_and(|login| login.eq_ignore_ascii_case(&active.login)));

    // The second time GitHub says that nothing changed, if it's asked for the same type.
    let etag = answer.headers.iter().find(|(name, _)| name.as_str().eq_ignore_ascii_case("etag"));
    let etag = etag.expect("an etag").1.to_owned();
    let headers = [("Accept", "application/json"), ("If-None-Match", etag.as_str())];
    let again = gh.api(&Call { headers: &headers, ..get("/user") }, &active.login).unwrap();
    assert_eq!(again.status, 304);
    assert_eq!(gh.api(&get("/repos/oxel-nobody/nothing-here"), &active.login).unwrap().status, 404);
}
