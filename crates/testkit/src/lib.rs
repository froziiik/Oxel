//! A fake GitHub server for tests.

pub mod demo;
pub mod wiki;

use base64::{Engine as _, prelude::BASE64_STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

type Headers = Vec<(String, String)>;
type Query = Vec<(String, String)>;
type Pattern = (String, Option<Query>);
type Reply = (u16, Headers, String);
type AnyHook = Arc<dyn Fn(&Recorded) -> Option<(u16, Headers, Value)> + Send + Sync>;

#[derive(Clone)]
pub struct Recorded {
    pub method: String,
    pub path: String,
    pub if_none_match: Option<String>,
    pub authorization: Option<String>,
    pub accept: Option<String>,
    pub body: String,
    pub status: u16,
}

/// Without the token, because a failed test prints the requests.
impl std::fmt::Debug for Recorded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recorded")
            .field("method", &self.method)
            .field("path", &self.path)
            .field("if_none_match", &self.if_none_match)
            .field("authorization", &self.authorization.as_ref().map(|_| "hidden"))
            .field("accept", &self.accept)
            .field("body", &self.body)
            .field("status", &self.status)
            .finish()
    }
}

/// An answer that waits until this is dropped, from `FakeGitHub::hold_answer`.
pub struct HeldAnswer {
    made: mpsc::Receiver<()>,
    _held: mpsc::Sender<()>,
}

impl HeldAnswer {
    /// Until the answer is made. What changes from here on isn't in it.
    pub fn wait_until_made(&self) {
        self.made.recv_timeout(std::time::Duration::from_secs(8)).expect("nobody asked");
    }
}

#[derive(Default)]
struct State {
    base_url: String,
    rate_remaining: u32,
    next_id: u64,
    users: HashMap<u64, String>,
    access_tokens: HashMap<String, u64>,
    refresh_tokens: HashMap<String, (u64, String)>,
    approval: Option<(u32, u64)>,
    /// What the last sign-in asked for.
    scope: String,
    gets: Vec<(Pattern, Value, Headers)>,
    fails: Vec<(String, Pattern, u16, Headers, Value)>,
    writes: Vec<(String, Pattern, u16, Value)>,
    graphql: Vec<(String, Value)>,
    on_any: Option<AnyHook>,
    /// Pictures and videos that came through `gh`, with their names.
    assets: Vec<(String, Vec<u8>)>,
    /// Files that were there from the start. Uploads are counted without them.
    fixtures: Vec<(String, Vec<u8>)>,
    /// Files of releases.
    stash: Vec<Vec<u8>>,
    on_upload: Option<Arc<dyn Fn() + Send + Sync>>,
    recorded: Vec<Recorded>,
    wikis: Arc<wiki::Wikis>,
}

impl State {
    fn mint(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}-{}", self.next_id)
    }
    fn issue_pair(&mut self, uid: u64) -> Value {
        let (access, refresh) = (self.mint("fake-access"), self.mint("fake-refresh"));
        self.access_tokens.insert(access.clone(), uid);
        self.refresh_tokens.insert(refresh.clone(), (uid, access.clone()));
        json!({
            "access_token": access, "refresh_token": refresh,
            "expires_in": 28800, "refresh_token_expires_in": 15897600,
            "scope": self.scope.replace(' ', ","), "token_type": "bearer",
        })
    }
}

pub struct FakeGitHub {
    state: Arc<Mutex<State>>,
    offline: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
    address: SocketAddr,
    accepting: Option<JoinHandle<()>>,
    url: String,
}

/// A port with nobody on it, for a server that comes later. The system hands out those above 32768 by itself, so
/// one of them could soon belong to another test's server. Tests that start together have ids close to each other,
/// so each process has twenty ports of its own.
pub fn quiet_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let first = 12_000 + (std::process::id() % 1_000) as u16 * 20;
    let mut ports = (0..20).map(|_| first + NEXT.fetch_add(1, Ordering::Relaxed) % 20);
    ports.find(|port| TcpListener::bind(("127.0.0.1", *port)).is_ok()).expect("a free port")
}

impl FakeGitHub {
    pub fn start() -> Self {
        Self::start_on(0)
    }

    pub fn start_on(port: u16) -> Self {
        Self::start_configured(port, |_| {})
    }

    /// On reconnect a client may already be retrying. Install replies before serving its first request.
    pub fn start_configured(port: u16, configure: impl FnOnce(&Self)) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", port)).expect("a free port");
        let address = listener.local_addr().expect("its address");
        let url = format!("http://127.0.0.1:{}", address.port());
        let st = State { base_url: url.clone(), rate_remaining: 5000, ..State::default() };
        let state = Arc::new(Mutex::new(st));
        let (offline, shutdown) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (st, off, sd) = (Arc::clone(&state), Arc::clone(&offline), Arc::clone(&shutdown));
        let mut server = Self { state, offline, shutdown, address, accepting: None, url };
        configure(&server);
        server.accepting = Some(thread::spawn(move || accept(listener, st, off, sd)));
        server
    }

    pub fn url(&self) -> String {
        self.url.clone()
    }
    pub fn add_user(&self, id: u64, login: &str) -> String {
        let mut st = self.state.lock().unwrap();
        st.users.insert(id, login.into());
        let tok = st.mint("fake-access");
        st.access_tokens.insert(tok.clone(), id);
        tok
    }
    pub fn add_user_with_token(&self, id: u64, login: &str, token: &str) {
        let mut st = self.state.lock().unwrap();
        st.users.insert(id, login.into());
        st.access_tokens.insert(token.into(), id);
    }
    pub fn on_any<F>(&self, f: F)
    where
        F: Fn(&Recorded) -> Option<(u16, Value)> + Send + Sync + 'static,
    {
        self.on_any_with_headers(move |rec| f(rec).map(|(status, val)| (status, Vec::new(), val)));
    }
    pub(crate) fn on_any_with_headers<F>(&self, f: F)
    where
        F: Fn(&Recorded) -> Option<(u16, Headers, Value)> + Send + Sync + 'static,
    {
        self.state.lock().unwrap().on_any = Some(Arc::new(f));
    }
    /// Asked first. What it has no answer for goes to who answered until now, such as the demo.
    pub fn before<F>(&self, f: F)
    where
        F: Fn(&Recorded) -> Option<(u16, Value)> + Send + Sync + 'static,
    {
        let mut st = self.state.lock().unwrap();
        let rest = st.on_any.clone();
        st.on_any = Some(Arc::new(move |request| {
            let first = f(request).map(|(status, body)| (status, Vec::new(), body));
            first.or_else(|| rest.as_ref().and_then(|answer| answer(request)))
        }));
    }
    /// Answers nothing until the guard is dropped, so a test can look at what shows before the answer.
    #[must_use]
    pub fn hold(&self) -> mpsc::Sender<()> {
        let (held, dropped) = mpsc::channel();
        let dropped = Mutex::new(dropped);
        let mut st = self.state.lock().unwrap();
        let before = st.on_any.clone();
        st.on_any = Some(Arc::new(move |request| {
            let _ = dropped.lock().unwrap().recv();
            before.as_ref().and_then(|answer| answer(request))
        }));
        held
    }
    /// Makes the answer to the next request like this at once, but sends it only when the guard is dropped. So a
    /// test can change something while an answer from before is on its way.
    #[must_use]
    pub fn hold_answer(&self, method: &str, path: &str) -> HeldAnswer {
        let ((held, dropped), (asked, made)) = (mpsc::channel(), mpsc::channel());
        let hold = Mutex::new(Some((asked, dropped)));
        let (method, path) = (method.to_string(), path.to_string());
        let mut st = self.state.lock().unwrap();
        let before = st.on_any.clone();
        st.on_any = Some(Arc::new(move |request| {
            let answer = before.as_ref().and_then(|answer| answer(request));
            if request.method == method && request.path.split('?').next() == Some(path.as_str()) {
                let first = hold.lock().unwrap().take();
                if let Some((asked, dropped)) = first {
                    let _ = asked.send(());
                    let _ = dropped.recv();
                }
            }
            answer
        }));
        HeldAnswer { made, _held: held }
    }
    /// Runs when all of a release's file has arrived, before the answer.
    pub fn on_upload(&self, f: impl Fn() + Send + Sync + 'static) {
        self.state.lock().unwrap().on_upload = Some(Arc::new(f));
    }
    pub fn set(&self, path: &str, body: Value) {
        self.set_with_headers(path, body, &[]);
    }
    pub fn set_with_headers(&self, path: &str, body: Value, headers: &[(&str, &str)]) {
        let (mut st, pat, hdrs) = (self.state.lock().unwrap(), parse_pat(path), to_hdrs(headers));
        if let Some(r) = st.gets.iter_mut().find(|r| r.0 == pat) {
            (r.1, r.2) = (body, hdrs);
        } else {
            st.gets.push((pat, body, hdrs));
        }
    }
    pub fn fail_next(&self, method: &str, path: &str, status: u16, headers: &[(&str, &str)], body: Value) {
        let entry = (method.to_ascii_uppercase(), parse_pat(path), status, to_hdrs(headers), body);
        self.state.lock().unwrap().fails.push(entry);
    }
    /// Refuses the next GraphQL mutation. Queries go to the same address, so `fail_next` could hit one.
    pub fn refuse_next_change(&self, message: &str) {
        self.fail_next(MUTATION, "/graphql", 200, &[], json!({ "data": null, "errors": [{ "message": message }] }));
    }
    pub fn on_write(&self, method: &str, path: &str, status: u16, body: Value) {
        let (mut st, m, pat) = (self.state.lock().unwrap(), method.to_ascii_uppercase(), parse_pat(path));
        if let Some(r) = st.writes.iter_mut().find(|r| r.0 == m && r.1 == pat) {
            (r.2, r.3) = (status, body);
        } else {
            st.writes.push((m, pat, status, body));
        }
    }
    pub fn on_graphql(&self, needle: &str, body: Value) {
        let mut st = self.state.lock().unwrap();
        if let Some(r) = st.graphql.iter_mut().find(|(n, _)| n == needle) {
            r.1 = body;
        } else {
            st.graphql.push((needle.into(), body));
        }
    }
    pub fn set_offline(&self, offline: bool) {
        self.offline.store(offline, Ordering::SeqCst);
    }
    pub fn approve_sign_in_after(&self, pending_polls: u32, user_id: u64) {
        self.state.lock().unwrap().approval = Some((pending_polls, user_id));
    }
    pub fn expire(&self, access_token: &str) {
        self.state.lock().unwrap().access_tokens.remove(access_token);
    }
    pub fn requests(&self) -> Vec<Recorded> {
        self.state.lock().unwrap().recorded.clone()
    }
    /// Names of the files that were uploaded, and what is in them.
    pub fn assets(&self) -> Vec<(String, Vec<u8>)> {
        self.state.lock().unwrap().assets.clone()
    }
    /// Adds a file that was there before anything is uploaded, and returns the address it is served at.
    pub fn add_asset(&self, name: &str, bytes: Vec<u8>) -> String {
        let mut st = self.state.lock().unwrap();
        st.fixtures.push((name.into(), bytes));
        format!("{}/user-attachments/assets/demo-{}/{name}", st.base_url, st.fixtures.len())
    }
    pub fn clear_requests(&self) {
        self.state.lock().unwrap().recorded.clear();
    }
    pub fn wikis(&self) -> Arc<wiki::Wikis> {
        Arc::clone(&self.state.lock().unwrap().wikis)
    }
}

impl Drop for FakeGitHub {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let Some(thread) = self.accepting.take() else { return };
        // Only a connection wakes the thread that waits for the next one, and the first may not get
        // through. A thread that never wakes is left behind: waiting for it would hang the test.
        for _ in 0..20 {
            let _ = TcpStream::connect_timeout(&self.address, Duration::from_millis(250));
            for _ in 0..50 {
                if thread.is_finished() {
                    let _ = thread.join();
                    return;
                }
                thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

/// Every connection gets a thread and carries one request. A pool or a connection that stays
/// open could keep a request waiting, and tests start many at once.
fn accept(listener: TcpListener, state: Arc<Mutex<State>>, offline: Arc<AtomicBool>, shutdown: Arc<AtomicBool>) {
    for stream in listener.incoming() {
        // A connection that broke off wakes this too, so look before anything else.
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        let Ok(stream) = stream else { continue };
        if !offline.load(Ordering::SeqCst) {
            let state = Arc::clone(&state);
            thread::spawn(move || serve(stream, &state));
        }
    }
}

struct Request {
    method: String,
    path: String,
    /// Names in lower case.
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

/// `None` for anything but a complete request.
fn read_request(stream: &TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut words = line.split_whitespace();
    let (method, path) = (words.next()?.to_ascii_uppercase(), words.next()?.to_string());
    let mut headers = HashMap::new();
    loop {
        line.clear();
        reader.read_line(&mut line).ok().filter(|n| *n > 0)?;
        let Some((name, value)) = line.trim_end().split_once(':') else { break };
        headers.insert(name.to_ascii_lowercase(), value.trim().to_string());
    }
    let mut body = vec![];
    if headers.contains_key("transfer-encoding") {
        // Pieces, each after its length in hexadecimal. An empty one is the last.
        loop {
            line.clear();
            reader.read_line(&mut line).ok()?;
            let length = u64::from_str_radix(line.trim_end(), 16).ok()?;
            reader.by_ref().take(length).read_to_end(&mut body).ok()?;
            reader.read_line(&mut line).ok()?;
            if length == 0 {
                break;
            }
        }
    } else if let Some(length) = headers.get("content-length") {
        body = vec![0; length.parse().ok()?];
        reader.read_exact(&mut body).ok()?;
    }
    Some(Request { method, path, headers, body })
}

fn serve(mut stream: TcpStream, state: &Mutex<State>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let mut request = read_request(&stream);
    if let Some(at) = request.as_ref().and_then(|r| r.path.strip_prefix("/stash/")) {
        return send_file(&mut stream, at, state);
    }
    if let Some(req) = request.as_ref().filter(|r| wiki::is_wiki_path(&r.path)) {
        return wiki::serve(&mut stream, req, state);
    }
    if let Some(request) = request.as_mut().filter(|r| r.path.starts_with("/uploads/")) {
        keep_file(request, state);
        let hook = state.lock().unwrap().on_upload.clone();
        if let Some(hook) = hook {
            hook();
        }
    }
    if let Some((status, headers, bytes)) = request.as_ref().and_then(|r| asset(r, state)) {
        let mut head = format!("HTTP/1.1 {status} \r\nConnection: close\r\nContent-Length: {}\r\n", bytes.len());
        for (name, value) in headers {
            head += &format!("{name}: {value}\r\n");
        }
        head += "\r\n";
        let _ = stream.write_all(head.as_bytes());
        if request.as_ref().is_some_and(|r| r.method != "HEAD") {
            let _ = stream.write_all(&bytes);
        }
        return;
    }
    let (status, headers, body) = match request {
        Some(request) => answer(request, state),
        None => reply(400, json!({"message": "Bad Request"})),
    };
    // Text can't hold every byte, so a file comes from the demo as base64.
    let body = match body.strip_prefix(RAW_BYTES) {
        Some(text) => BASE64_STANDARD.decode(text).unwrap_or_default(),
        None => body.into_bytes(),
    };
    let mut head = format!("HTTP/1.1 {status} \r\nConnection: close\r\n");
    if status != 304 && status != 204 {
        head += &format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len());
    }
    for (name, value) in headers {
        head += &format!("{name}: {value}\r\n");
    }
    let _ = stream.write_all(format!("{head}\r\n").as_bytes());
    let _ = stream.write_all(&body);
}

/// Before an answer that isn't text, in base64.
pub(crate) const RAW_BYTES: &str = "\0base64:";

/// Keeps a release's file. Whoever answers only sees its size, its checksum and where it is.
fn keep_file(request: &mut Request, state: &Mutex<State>) {
    let sum: String = Sha256::digest(&request.body).iter().map(|b| format!("{b:02x}")).collect();
    let mut st = state.lock().unwrap();
    let about = json!({ "size": request.body.len(), "sha256": sum, "stash": st.stash.len() });
    st.stash.push(std::mem::replace(&mut request.body, about.to_string().into_bytes()));
}

/// GitHub keeps files on other servers and links there: anyone can load them. `made/500` is a file
/// of 500 bytes nobody put there. It comes slowly enough to see.
fn send_file(stream: &mut TcpStream, at: &str, state: &Mutex<State>) {
    let made = at.strip_prefix("made/").and_then(|size| size.parse().ok());
    let kept = at.parse::<usize>().ok().and_then(|i| state.lock().unwrap().stash.get(i).cloned());
    let Some(bytes) = made.map(|size| vec![b'x'; size]).or(kept) else { return };
    let head = format!("HTTP/1.1 200 \r\nConnection: close\r\nContent-Length: {}\r\n\r\n", bytes.len());
    let _ = stream.write_all(head.as_bytes());
    for piece in bytes.chunks(100_000) {
        if stream.write_all(piece).is_err() {
            return;
        }
        if made.is_some() {
            thread::sleep(Duration::from_millis(30));
        }
    }
}

/// `fake_gh.sh` puts a file here and gets its address. Anyone can load it from there.
fn asset(request: &Request, state: &Mutex<State>) -> Option<(u16, Headers, Vec<u8>)> {
    const AT: &str = "/user-attachments/assets/";
    let mut st = state.lock().unwrap();
    if let Some(zip) = st.on_any.as_ref().and_then(|_| demo::artifacts::zip(&request.path)) {
        return Some((200, Vec::new(), zip));
    }
    if let Some(name) = request.path.strip_prefix("/upload?name=").filter(|_| request.method == "POST") {
        st.assets.push((name.into(), request.body.clone()));
        return Some((200, Vec::new(), format!("{}{AT}{}/{name}", st.base_url, st.assets.len()).into_bytes()));
    }
    let (number, _) = request.path.strip_prefix(AT)?.split_once('/')?;
    let (files, number) = number.strip_prefix("demo-").map_or((&st.assets, number), |n| (&st.fixtures, n));
    let (name, bytes) = files.get(number.parse::<usize>().ok()?.checked_sub(1)?)?;
    let mut headers = vec![("Accept-Ranges".into(), "bytes".into())];
    if name.ends_with(".mp4") {
        headers.push(("Content-Type".into(), "video/mp4".into()));
    } else if name.ends_with(".png") {
        headers.push(("Content-Type".into(), "image/png".into()));
    }
    if let Some(range) = request.headers.get("range") {
        let total = bytes.len();
        return match parse_range(range, total) {
            Some((start, end)) => {
                headers.push(("Content-Range".into(), format!("bytes {start}-{end}/{total}")));
                Some((206, headers, bytes[start..=end].to_vec()))
            }
            None => {
                headers.push(("Content-Range".into(), format!("bytes */{total}")));
                Some((416, headers, Vec::new()))
            }
        };
    }
    Some((200, headers, bytes.clone()))
}

fn parse_range(header: &str, total: usize) -> Option<(usize, usize)> {
    if total == 0 {
        return None;
    }
    let (a, b) = header.trim().strip_prefix("bytes=")?.split_once('-')?;
    if a.is_empty() {
        let n: usize = b.parse().ok()?;
        (n > 0).then(|| (total.saturating_sub(n), total - 1))
    } else if b.is_empty() {
        let start: usize = a.parse().ok()?;
        (start < total).then_some((start, total - 1))
    } else {
        let (start, end): (usize, usize) = (a.parse().ok()?, b.parse().ok()?);
        (start < total && start <= end).then(|| (start, end.min(total - 1)))
    }
}

fn answer(request: Request, state: &Mutex<State>) -> Reply {
    let Request { method, path, headers, body } = request;
    let Ok(body) = String::from_utf8(body) else { return reply(400, json!({"message": "Bad Request"})) };
    let header = |name: &str| headers.get(name).cloned();
    let (inm, auth, accept) = (header("if-none-match"), header("authorization"), header("accept"));
    let hook = {
        let st = state.lock().unwrap();
        let (base, query) = path.split_once('?').map_or((path.as_str(), Vec::new()), |(b, q)| (b, parse_query(q)));
        let has_fail = st.fails.iter().any(|f| fails(&f.0, &method, &body) && pat_matches(&f.1, base, &query));
        let authed =
            auth.as_deref().and_then(|v| v.strip_prefix("Bearer ")).is_some_and(|t| st.access_tokens.contains_key(t));
        if !has_fail && !base.starts_with("/login/") && authed { st.on_any.clone() } else { None }
    };
    // GitHub takes a `+` for a space only after the `?`, and finds no name with one.
    let plus = path.split('?').next().is_some_and(|base| base.contains('+'));
    let hook_reply = hook.and_then(|h| {
        if plus {
            return Some((404, vec![], json!({"message": "Not Found"})));
        }
        let rec = Recorded {
            method: method.clone(),
            path: path.clone(),
            if_none_match: inm.clone(),
            authorization: auth.clone(),
            accept: accept.clone(),
            body: body.clone(),
            status: 0,
        };
        h(&rec)
    });
    let is_file = path.ends_with("/logs") || path.ends_with("/zip");
    let raw_accept = is_file
        || accept
            .as_deref()
            .is_some_and(|a| a.contains(".html+json") || a.contains(".raw+json") || a.contains("github.patch"));
    let mut st = state.lock().unwrap();
    let (status, hdrs, resp_body) = match hook_reply {
        Some((200, hdrs, Value::String(raw))) if method == "GET" && raw_accept => etag_reply(raw, hdrs, inm.as_deref()),
        // The one write that is answered with a text.
        Some((200, hdrs, Value::String(raw))) if path == "/markdown" => (200, hdrs, raw),
        Some((200, hdrs, val)) if method == "GET" => etag_reply(val.to_string(), hdrs, inm.as_deref()),
        Some((204, hdrs, _)) => (204, hdrs, String::new()),
        Some((302, mut hdrs, Value::String(to))) => {
            hdrs.push(("Location".into(), to));
            (302, hdrs, String::new())
        }
        Some((status, hdrs, val)) => (status, hdrs, val.to_string()),
        None => route(&mut st, &method, &path, inm.as_deref(), auth.as_deref(), &body),
    };
    finalize(&mut st, method, path, inm, auth, accept, body, status, hdrs, resp_body)
}

#[allow(clippy::too_many_arguments)]
fn finalize(
    st: &mut State,
    method: String,
    path: String,
    inm: Option<String>,
    auth: Option<String>,
    accept: Option<String>,
    body: String,
    status: u16,
    mut hdrs: Headers,
    resp_body: String,
) -> Reply {
    if !path.starts_with("/login/") {
        if status != 304 {
            st.rate_remaining = st.rate_remaining.saturating_sub(1);
        }
        let reset = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() + 3600;
        hdrs.extend([
            ("X-RateLimit-Limit".into(), "5000".into()),
            ("X-RateLimit-Remaining".into(), st.rate_remaining.to_string()),
            ("X-RateLimit-Reset".into(), reset.to_string()),
            ("X-RateLimit-Resource".into(), "core".into()),
        ]);
    }
    st.recorded.push(Recorded { method, path, if_none_match: inm, authorization: auth, accept, body, status });
    (status, hdrs, resp_body)
}

fn etag_reply(resp_body: String, mut hdrs: Headers, inm: Option<&str>) -> Reply {
    let etag = format!("\"{:016x}\"", fnv1a(resp_body.as_bytes()));
    hdrs.push(("ETag".into(), etag.clone()));
    if inm.is_some_and(|v| v.split(',').any(|t| t.trim() == etag)) {
        return (304, hdrs, String::new());
    }
    (200, hdrs, resp_body)
}

fn route(st: &mut State, method: &str, path: &str, inm: Option<&str>, auth: Option<&str>, body: &str) -> Reply {
    let (base, query) = path.split_once('?').map_or((path, Vec::new()), |(b, q)| (b, parse_query(q)));
    if let Some(i) = st.fails.iter().position(|f| fails(&f.0, method, body) && pat_matches(&f.1, base, &query)) {
        let (_, _, status, hdrs, val) = st.fails.remove(i);
        return (status, hdrs, val.to_string());
    }
    if base.starts_with("/login/") {
        return handle_login(st, method, base, body);
    }
    let Some(uid) = auth.and_then(|v| v.strip_prefix("Bearer ")).and_then(|t| st.access_tokens.get(t).copied()) else {
        return reply(401, json!({"message": "Bad credentials"}));
    };
    if method == "GET" {
        let hit = st
            .gets
            .iter()
            .find(|r| r.0.0 == base && r.0.1.as_deref() == Some(&query))
            .or_else(|| st.gets.iter().find(|r| r.0.0 == base && r.0.1.is_none()));
        let (resp_body, hdrs) = if let Some((_, val, h)) = hit {
            (val.to_string(), h.clone())
        } else if base == "/user" {
            let login = st.users.get(&uid).cloned().unwrap_or_default();
            let avatar = format!("{}/avatars/{uid}", st.base_url);
            (
                json!({"id": uid, "login": login, "name": login, "avatar_url": avatar, "type": "User"}).to_string(),
                Vec::new(),
            )
        } else {
            return reply(404, json!({"message": "Not Found"}));
        };
        return etag_reply(resp_body, hdrs, inm);
    }
    if method == "POST" && base == "/graphql" {
        let Ok(val) = serde_json::from_str::<Value>(body) else {
            return reply(400, json!({"message": "Invalid JSON"}));
        };
        let Some(q) = val.get("query").and_then(Value::as_str) else {
            return reply(400, json!({"message": "Missing query"}));
        };
        return match st.graphql.iter().find(|(n, _)| q.contains(n.as_str())) {
            Some((_, resp)) => reply(200, resp.clone()),
            None => reply(404, json!({"message": "Not Found"})),
        };
    }
    let hit = st
        .writes
        .iter()
        .find(|r| r.0 == method && r.1.0 == base && r.1.1.as_deref() == Some(&query))
        .or_else(|| st.writes.iter().find(|r| r.0 == method && r.1.0 == base && r.1.1.is_none()));
    match hit {
        Some((_, _, status, val)) => reply(*status, val.clone()),
        None => reply(404, json!({"message": "Not Found"})),
    }
}

fn handle_login(st: &mut State, method: &str, base: &str, body: &str) -> Reply {
    if method != "POST" {
        return reply(404, json!({"message": "Not Found"}));
    }
    let Ok(form) = parse_form(body) else {
        return reply(400, json!({"error": "invalid_request"}));
    };
    match base {
        "/login/device/code" => {
            let code = st.mint("fake-device");
            st.scope = form.get("scope").cloned().unwrap_or_default();
            let uri = format!("{}/login/device", st.base_url);
            reply(
                200,
                json!({"device_code": code, "user_code": "ABCD-1234", "verification_uri": uri, "expires_in": 900, "interval": 0}),
            )
        }
        "/login/oauth/access_token" => match form.get("grant_type").map(String::as_str) {
            Some("urn:ietf:params:oauth:grant-type:device_code") if form.contains_key("device_code") => {
                match st.approval {
                    Some((0, uid)) => reply(200, st.issue_pair(uid)),
                    Some((rem, uid)) => {
                        st.approval = Some((rem - 1, uid));
                        reply(200, json!({"error": "authorization_pending", "interval": 0}))
                    }
                    None => reply(200, json!({"error": "authorization_pending", "interval": 0})),
                }
            }
            Some("refresh_token") => match form.get("refresh_token") {
                None => reply(400, json!({"error": "invalid_request"})),
                Some(rt) => match st.refresh_tokens.remove(rt) {
                    Some((uid, old_access)) => {
                        st.access_tokens.remove(&old_access);
                        reply(200, st.issue_pair(uid))
                    }
                    None => reply(
                        200,
                        json!({
                            "error": "bad_refresh_token",
                            "error_description": "The refresh token passed is incorrect or expired.",
                        }),
                    ),
                },
            },
            _ => reply(400, json!({"error": "invalid_request"})),
        },
        _ => reply(404, json!({"message": "Not Found"})),
    }
}

fn reply(status: u16, body: Value) -> Reply {
    (status, Vec::new(), body.to_string())
}
fn to_hdrs(h: &[(&str, &str)]) -> Headers {
    h.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect()
}
fn parse_pat(raw: &str) -> Pattern {
    raw.split_once('?').map_or((raw.into(), None), |(b, q)| (b.into(), Some(parse_query(q))))
}
/// The method of a refusal that only takes GraphQL's mutations.
const MUTATION: &str = "MUTATION";

fn fails(wanted: &str, method: &str, body: &str) -> bool {
    wanted == method || (wanted == MUTATION && method == "POST" && body.contains("\"mutation"))
}

fn pat_matches(pat: &Pattern, base: &str, query: &[(String, String)]) -> bool {
    pat.0 == base && pat.1.as_deref().is_none_or(|q| q == query)
}
fn parse_query(q: &str) -> Query {
    let mut pairs: Query = q
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| p.split_once('=').map_or((p.into(), String::new()), |(k, v)| (k.into(), v.into())))
        .collect();
    pairs.sort();
    pairs
}
fn parse_form(body: &str) -> Result<HashMap<String, String>, ()> {
    body.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            Ok((pct_decode(k)?, pct_decode(v)?))
        })
        .collect()
}
fn pct_decode(s: &str) -> Result<String, ()> {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::with_capacity(s.len()), 0);
    while i < b.len() {
        match b[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < b.len() => {
                let hi = (b[i + 1] as char).to_digit(16).ok_or(())?;
                let lo = (b[i + 2] as char).to_digit(16).ok_or(())?;
                out.push(((hi << 4) | lo) as u8);
                i += 3;
            }
            b'%' => return Err(()),
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| ())
}
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325u64, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3))
}

#[cfg(test)]
mod tests {
    use super::*;
    type Resp = ureq::http::Response<ureq::Body>;

    fn agent() -> ureq::Agent {
        ureq::Agent::config_builder().http_status_as_error(false).proxy(None).build().into()
    }
    fn get(a: &ureq::Agent, url: &str, tok: Option<&str>, inm: Option<&str>) -> Resp {
        let mut r = a.get(url);
        if let Some(t) = tok {
            r = r.header("Authorization", format!("Bearer {t}"));
        }
        if let Some(e) = inm {
            r = r.header("If-None-Match", e);
        }
        r.call().unwrap()
    }
    fn form(a: &ureq::Agent, url: &str, kv: &[(&str, &str)]) -> Value {
        let mut r = a.post(url).send_form(kv.iter().copied()).unwrap();
        assert_eq!(r.status(), 200);
        json_of(&mut r)
    }
    fn json_of(r: &mut Resp) -> Value {
        serde_json::from_str(&r.body_mut().read_to_string().unwrap()).unwrap()
    }

    #[test]
    fn etag_304_and_rate_limits() {
        let (gh, a) = (FakeGitHub::start(), agent());
        let tok = gh.add_user(1, "octocat");
        gh.set("/repos/a/b", json!({"id": 42}));
        let url = format!("{}/repos/a/b", gh.url());
        let mut r1 = get(&a, &url, Some(&tok), None);
        assert_eq!(r1.status(), 200);
        let etag = r1.headers().get("ETag").unwrap().to_str().unwrap().to_string();
        assert!(etag.starts_with('"') && etag.ends_with('"'));
        assert_eq!(r1.headers().get("X-RateLimit-Limit").unwrap(), "5000");
        assert_eq!(r1.headers().get("X-RateLimit-Remaining").unwrap(), "4999");
        assert_eq!(r1.headers().get("X-RateLimit-Resource").unwrap(), "core");
        assert!(r1.headers().get("X-RateLimit-Reset").is_some());
        assert_eq!(json_of(&mut r1), json!({"id": 42}));

        let mut r2 = get(&a, &url, Some(&tok), Some(&etag));
        assert_eq!(r2.status(), 304);
        assert_eq!(r2.headers().get("ETag").unwrap().to_str().unwrap(), etag);
        assert_eq!(r2.headers().get("X-RateLimit-Remaining").unwrap(), "4999");
        assert!(r2.body_mut().read_to_string().unwrap().is_empty());
    }

    #[test]
    fn auth_401_and_expire() {
        let (gh, a) = (FakeGitHub::start(), agent());
        let tok = gh.add_user(7, "alice");
        let url = format!("{}/user", gh.url());
        let mut r = get(&a, &url, None, None);
        assert_eq!(r.status(), 401);
        assert_eq!(json_of(&mut r)["message"], "Bad credentials");
        let mut ok = get(&a, &url, Some(&tok), None);
        assert_eq!(ok.status(), 200);
        assert_eq!(json_of(&mut ok)["login"], "alice");
        gh.expire(&tok);
        assert_eq!(get(&a, &url, Some(&tok), None).status(), 401);
    }

    #[test]
    fn pending_then_approved_and_refresh_rotation() {
        let (gh, a) = (FakeGitHub::start(), agent());
        gh.add_user(9, "bob");
        gh.approve_sign_in_after(2, 9);
        let tok_url = format!("{}/login/oauth/access_token", gh.url());
        let dc = form(&a, &format!("{}/login/device/code", gh.url()), &[("client_id", "cid")]);
        assert_eq!(dc["user_code"], "ABCD-1234");
        let code = dc["device_code"].as_str().unwrap();
        let poll = [("grant_type", "urn:ietf:params:oauth:grant-type:device_code"), ("device_code", code)];
        assert_eq!(form(&a, &tok_url, &poll)["error"], "authorization_pending");
        assert_eq!(form(&a, &tok_url, &poll)["error"], "authorization_pending");
        let t1 = form(&a, &tok_url, &poll);
        let (a1, r1) = (t1["access_token"].as_str().unwrap(), t1["refresh_token"].as_str().unwrap());

        let t2 = form(&a, &tok_url, &[("grant_type", "refresh_token"), ("refresh_token", r1)]);
        let a2 = t2["access_token"].as_str().unwrap();
        assert_ne!(a1, a2);
        assert_eq!(get(&a, &format!("{}/user", gh.url()), Some(a1), None).status(), 401);
        assert_eq!(
            form(&a, &tok_url, &[("grant_type", "refresh_token"), ("refresh_token", r1)])["error"],
            "bad_refresh_token"
        );
        let mut me = get(&a, &format!("{}/user", gh.url()), Some(a2), None);
        assert_eq!(json_of(&mut me)["login"], "bob");
    }

    #[test]
    fn fail_next_query_order_offline_writes_and_graphql() {
        let (gh, a) = (FakeGitHub::start(), agent());
        let tok = gh.add_user(3, "carol");
        gh.set("/items?a=1&b=2", json!({"ok": true}));
        gh.set("/any", json!({"wild": true}));
        gh.fail_next("GET", "/items?b=2&a=1", 503, &[("Retry-After", "5")], json!({"message": "down"}));
        gh.on_write("POST", "/repos/a/b/issues", 201, json!({"number": 1}));
        gh.on_graphql("viewer", json!({"data": {"viewer": {"login": "carol"}}}));

        let r1 = get(&a, &format!("{}/items?b=2&a=1", gh.url()), Some(&tok), None);
        assert_eq!(r1.status(), 503);
        assert_eq!(r1.headers().get("Retry-After").unwrap(), "5");
        assert_eq!(
            json_of(&mut get(&a, &format!("{}/items?b=2&a=1", gh.url()), Some(&tok), None)),
            json!({"ok": true})
        );
        assert_eq!(json_of(&mut get(&a, &format!("{}/any?x=9", gh.url()), Some(&tok), None)), json!({"wild": true}));

        let auth = format!("Bearer {tok}");
        let mut w = a.post(format!("{}/repos/a/b/issues", gh.url())).header("Authorization", &auth).send("{}").unwrap();
        assert_eq!(w.status(), 201);
        assert_eq!(json_of(&mut w)["number"], 1);
        assert_eq!(a.delete(format!("{}/nope", gh.url())).header("Authorization", &auth).call().unwrap().status(), 404);
        let mut g = a
            .post(format!("{}/graphql", gh.url()))
            .header("Authorization", &auth)
            .send(r#"{"query":"{ viewer }"}"#)
            .unwrap();
        assert_eq!(json_of(&mut g)["data"]["viewer"]["login"], "carol");
        assert_eq!(
            a.post(format!("{}/graphql", gh.url())).header("Authorization", &auth).send("bad").unwrap().status(),
            400
        );

        gh.set_offline(true);
        assert!(a.get(format!("{}/any", gh.url())).header("Authorization", &auth).call().is_err());
        gh.set_offline(false);
        assert_eq!(get(&a, &format!("{}/any", gh.url()), Some(&tok), None).status(), 200);
        assert!(!gh.requests().is_empty());
        gh.clear_requests();
        assert!(gh.requests().is_empty());
    }

    #[test]
    fn asset_content_type_and_ranges() {
        let (gh, a) = (FakeGitHub::start(), agent());
        let url = gh.add_asset("clip.mp4", b"0123456789".to_vec());

        let mut full = a.get(&url).call().unwrap();
        assert_eq!(full.status(), 200);
        assert_eq!(full.headers().get("Content-Type").unwrap(), "video/mp4");
        assert_eq!(full.headers().get("Accept-Ranges").unwrap(), "bytes");
        assert_eq!(full.body_mut().read_to_vec().unwrap(), b"0123456789");

        let mut part = a.get(&url).header("Range", "bytes=2-5").call().unwrap();
        assert_eq!(part.status(), 206);
        assert_eq!(part.headers().get("Content-Type").unwrap(), "video/mp4");
        assert_eq!(part.headers().get("Content-Range").unwrap(), "bytes 2-5/10");
        assert_eq!(part.body_mut().read_to_vec().unwrap(), b"2345");

        let mut open = a.get(&url).header("Range", "bytes=7-").call().unwrap();
        assert_eq!(open.status(), 206);
        assert_eq!(open.headers().get("Content-Range").unwrap(), "bytes 7-9/10");
        assert_eq!(open.body_mut().read_to_vec().unwrap(), b"789");

        let mut tail = a.get(&url).header("Range", "bytes=-3").call().unwrap();
        assert_eq!(tail.status(), 206);
        assert_eq!(tail.headers().get("Content-Range").unwrap(), "bytes 7-9/10");
        assert_eq!(tail.body_mut().read_to_vec().unwrap(), b"789");

        let oob = a.get(&url).header("Range", "bytes=10-12").call().unwrap();
        assert_eq!(oob.status(), 416);
        assert_eq!(oob.headers().get("Content-Range").unwrap(), "bytes */10");
    }
}

#[test]
fn debug_keeps_the_authorization_private() {
    let request = Recorded {
        method: "GET".into(),
        path: "/user".into(),
        if_none_match: None,
        authorization: Some("Bearer private-token".into()),
        accept: None,
        body: String::new(),
        status: 200,
    };
    for shown in [format!("{request:?}"), format!("{request:#?}")] {
        assert!(!shown.contains("private-token"));
    }
}
