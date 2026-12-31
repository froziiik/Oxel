//! Local bare wiki repositories served over git's smart HTTP protocol.

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use base64::prelude::{BASE64_STANDARD, Engine as _};

use crate::{Request, State};

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);
static NEXT_INDEX: AtomicU64 = AtomicU64::new(1);

const DEFAULT_DATE: &str = "2026-01-10T09:00:00Z";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiRequest {
    pub method: String,
    pub path: String,
    pub signed_in: bool,
}

#[derive(Default)]
struct WikiState {
    private: HashSet<String>,
    refused_push: HashSet<String>,
    requests: Vec<WikiRequest>,
}

/// Bare git repositories under a temporary folder, removed on drop.
pub struct Wikis {
    root: PathBuf,
    inner: Mutex<WikiState>,
}

impl Default for Wikis {
    fn default() -> Self {
        Self::new()
    }
}

impl Wikis {
    pub fn new() -> Self {
        let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("oxel-testkit-wikis-{}-{id}", std::process::id()));
        fs::create_dir_all(&root).expect("create temp wiki root");
        Self { root, inner: Mutex::new(WikiState::default()) }
    }

    /// Creates a bare wiki repository with branch `master` and one initial commit.
    pub fn add(&self, repo: &str, files: &[(&str, &[u8])]) -> String {
        let dir = self.repo_dir(repo);
        if let Some(parent) = dir.parent() {
            fs::create_dir_all(parent).expect("create wiki owner dir");
        }
        git_ok(&["init", "-q", "--bare", "-b", "master", dir.to_str().expect("utf8 path")]);
        // Enable partial clone filtering and HTTP pushes for smart HTTP tests.
        for (key, val) in [
            ("uploadpack.allowFilter", "true"),
            ("uploadpack.allowAnySHA1InWant", "true"),
            ("http.receivepack", "true"),
            // GitHub has pages that Windows has no file names for, such as `a:b.md`.
            ("core.protectNTFS", "false"),
        ] {
            git_in(&dir, &["config", key, val]);
        }
        let entries: Vec<(&str, Option<&[u8]>)> = files.iter().map(|(p, b)| (*p, Some(*b))).collect();
        self.commit_at(repo, "Mona Dev", DEFAULT_DATE, "Initial wiki", &entries)
    }

    /// Adds a commit on top of `master`. `None` removes a file. Returns the commit sha.
    pub fn commit(&self, repo: &str, author_name: &str, message: &str, files: &[(&str, Option<&[u8]>)]) -> String {
        self.commit_at(repo, author_name, DEFAULT_DATE, message, files)
    }

    /// Like `commit`, with an explicit git timestamp (e.g. `"2026-02-04T14:22:00Z"`).
    pub fn commit_at(
        &self,
        repo: &str,
        author_name: &str,
        date: &str,
        message: &str,
        files: &[(&str, Option<&[u8]>)],
    ) -> String {
        let _guard = self.inner.lock().unwrap();
        let dir = self.repo_dir(repo);
        let idx = TempIndex(dir.join(format!("tmp-index-{}", NEXT_INDEX.fetch_add(1, Ordering::Relaxed))));
        let idx_str = idx.0.to_str().expect("utf8 index path");

        let parent = rev_parse_master(&dir);
        if let Some(parent_sha) = &parent {
            git_with_env(&dir, &["read-tree", parent_sha], &[("GIT_INDEX_FILE", idx_str)]);
        }

        for (path, content) in files {
            match content {
                Some(bytes) => {
                    let blob = git_stdin(&dir, &["hash-object", "-w", "--stdin"], bytes);
                    let spec = format!("100644,{blob},{path}");
                    git_with_env(
                        &dir,
                        &["update-index", "--add", "--cacheinfo", &spec],
                        &[("GIT_INDEX_FILE", idx_str)],
                    );
                }
                None => {
                    // Mode 0 via `--index-info` removes an entry without needing a work tree.
                    let line = format!("0 0000000000000000000000000000000000000000\t{path}\n");
                    git_stdin_env(
                        &dir,
                        &["update-index", "--index-info"],
                        &[("GIT_INDEX_FILE", idx_str)],
                        line.as_bytes(),
                    );
                }
            }
        }

        let tree = git_with_env(&dir, &["write-tree"], &[("GIT_INDEX_FILE", idx_str)]);
        let email = author_email(author_name);
        let mut args = vec!["commit-tree", &tree];
        if let Some(parent_sha) = &parent {
            args.push("-p");
            args.push(parent_sha);
        }
        args.push("-m");
        args.push(message);
        let sha = git_with_env(
            &dir,
            &args,
            &[
                ("GIT_AUTHOR_NAME", author_name),
                ("GIT_AUTHOR_EMAIL", &email),
                ("GIT_AUTHOR_DATE", date),
                ("GIT_COMMITTER_NAME", author_name),
                ("GIT_COMMITTER_EMAIL", &email),
                ("GIT_COMMITTER_DATE", date),
            ],
        );
        git_in(&dir, &["update-ref", "refs/heads/master", &sha]);
        sha
    }

    /// Reads a UTF-8 file at the tip of `master`.
    pub fn text(&self, repo: &str, path: &str) -> Option<String> {
        let dir = self.repo_dir(repo);
        if !dir.exists() {
            return None;
        }
        let spec = format!("refs/heads/master:{path}");
        let out = clean_git().arg("--git-dir").arg(&dir).args(["show", &spec]).output().ok()?;
        out.status.success().then(|| String::from_utf8(out.stdout).ok()).flatten()
    }

    /// Commit subjects from newest to oldest.
    pub fn log(&self, repo: &str) -> Vec<String> {
        let dir = self.repo_dir(repo);
        if !dir.exists() {
            return Vec::new();
        }
        let Ok(out) = clean_git().arg("--git-dir").arg(&dir).args(["log", "--format=%s", "refs/heads/master"]).output()
        else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect()
    }

    /// Requires HTTP Basic login for reads as well as pushes.
    pub fn private(&self, repo: &str) {
        self.inner.lock().unwrap().private.insert(repo.into());
    }

    /// Makes `git-receive-pack` answer 403 even when signed in.
    pub fn refuse_push(&self, repo: &str) {
        self.inner.lock().unwrap().refused_push.insert(repo.into());
    }

    pub fn requests(&self) -> Vec<WikiRequest> {
        self.inner.lock().unwrap().requests.clone()
    }

    pub fn clear_requests(&self) {
        self.inner.lock().unwrap().requests.clear();
    }

    fn repo_dir(&self, repo: &str) -> PathBuf {
        self.root.join(format!("{repo}.wiki.git"))
    }
}

impl Drop for Wikis {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Removes the temporary index file even if a git command panics.
struct TempIndex(PathBuf);

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// True when `path` targets `/{owner}/{name}.wiki.git/...`.
pub(crate) fn is_wiki_path(path: &str) -> bool {
    parse_wiki_repo(path).is_some()
}

fn parse_wiki_repo(path: &str) -> Option<(String, &str, &str)> {
    let (path_info, query) = path.split_once('?').unwrap_or((path, ""));
    let rest = path_info.strip_prefix('/')?;
    let (owner, after_owner) = rest.split_once('/')?;
    let (repo_git, _) = after_owner.split_once('/').unwrap_or((after_owner, ""));
    let name = repo_git.strip_suffix(".wiki.git")?;
    if owner.is_empty() || name.is_empty() || owner == "." || owner == ".." || name == "." || name == ".." {
        return None;
    }
    Some((format!("{owner}/{name}"), path_info, query))
}

pub(crate) fn serve(stream: &mut TcpStream, request: &Request, state: &Mutex<State>) {
    let Some((repo, path_info, query)) = parse_wiki_repo(&request.path) else {
        write_response(stream, 404, "Not Found", &[], &[], request.method == "HEAD");
        return;
    };

    let (wikis, remote_user) = {
        let st = state.lock().unwrap();
        let user = basic_auth_user(request.headers.get("authorization").map(String::as_str), &st);
        (Arc::clone(&st.wikis), user)
    };
    let signed_in = remote_user.is_some();

    let (is_private, is_refused) = {
        let mut inner = wikis.inner.lock().unwrap();
        inner.requests.push(WikiRequest { method: request.method.clone(), path: request.path.clone(), signed_in });
        (inner.private.contains(&repo), inner.refused_push.contains(&repo))
    };

    if !wikis.repo_dir(&repo).exists() {
        write_response(stream, 404, "Not Found", &[], b"Not Found", request.method == "HEAD");
        return;
    }

    let is_push = path_info.ends_with("/git-receive-pack")
        || (path_info.ends_with("/info/refs") && query.split('&').any(|p| p == "service=git-receive-pack"));

    if (is_private || is_push) && !signed_in {
        let headers = [("WWW-Authenticate".to_string(), "Basic realm=\"GitHub\"".to_string())];
        write_response(stream, 401, "Unauthorized", &headers, b"Unauthorized", request.method == "HEAD");
        return;
    }

    if is_push && is_refused {
        write_response(stream, 403, "Forbidden", &[], b"Forbidden", request.method == "HEAD");
        return;
    }

    let Some(cgi_out) = run_http_backend(&wikis.root, request, path_info, query, remote_user.as_deref()) else {
        write_response(stream, 500, "Internal Server Error", &[], &[], request.method == "HEAD");
        return;
    };

    let (status, reason, headers, body) = parse_cgi_response(&cgi_out);
    write_response(stream, status, &reason, &headers, body, request.method == "HEAD");
}

fn basic_auth_user(header: Option<&str>, st: &State) -> Option<String> {
    let raw = header?;
    let (scheme, encoded) = raw.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decoded = BASE64_STANDARD.decode(encoded.trim()).ok()?;
    let text = String::from_utf8(decoded).ok()?;
    let (user, pass) = text.split_once(':')?;
    let uid = st.access_tokens.get(pass)?;
    Some(st.users.get(uid).cloned().unwrap_or_else(|| user.to_string()))
}

fn run_http_backend(
    project_root: &Path,
    request: &Request,
    path_info: &str,
    query: &str,
    remote_user: Option<&str>,
) -> Option<Vec<u8>> {
    let mut cmd = clean_git();
    cmd.arg("http-backend")
        .env("GIT_PROJECT_ROOT", project_root)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("PATH_INFO", path_info)
        .env("QUERY_STRING", query)
        .env("REQUEST_METHOD", &request.method)
        .env("CONTENT_LENGTH", request.body.len().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    if let Some(ct) = request.headers.get("content-type") {
        cmd.env("CONTENT_TYPE", ct);
    }
    if let Some(enc) = request.headers.get("content-encoding") {
        cmd.env("HTTP_CONTENT_ENCODING", enc);
    }
    if let Some(proto) = request.headers.get("git-protocol") {
        cmd.env("GIT_PROTOCOL", proto);
    }
    if let Some(user) = remote_user {
        cmd.env("REMOTE_USER", user);
    }

    let mut child = cmd.spawn().ok()?;
    let mut stdin = child.stdin.take()?;
    let body = &request.body;
    // Feed stdin on a scoped thread so large packfiles cannot deadlock against stdout.
    thread::scope(|scope| {
        scope.spawn(move || {
            let _ = stdin.write_all(body);
        });
        child.wait_with_output().ok().map(|out| out.stdout)
    })
}

fn parse_cgi_response(raw: &[u8]) -> (u16, String, Vec<(String, String)>, &[u8]) {
    let (head_end, body_start) = find_header_end(raw).unwrap_or((raw.len(), raw.len()));
    let head = String::from_utf8_lossy(&raw[..head_end]);
    let mut status = 200u16;
    let mut reason = "OK".to_string();
    let mut headers = Vec::new();
    for line in head.lines() {
        let Some((name, value)) = line.split_once(':') else { continue };
        let (name, value) = (name.trim(), value.trim());
        if name.eq_ignore_ascii_case("status") {
            let mut parts = value.splitn(2, ' ');
            if let Some(code) = parts.next().and_then(|c| c.parse::<u16>().ok()) {
                status = code;
                reason = parts.next().unwrap_or("").trim().to_string();
            }
        } else if !name.eq_ignore_ascii_case("content-length") {
            headers.push((name.to_string(), value.to_string()));
        }
    }
    (status, reason, headers, &raw[body_start..])
}

fn find_header_end(raw: &[u8]) -> Option<(usize, usize)> {
    let crlf = raw.windows(4).position(|w| w == b"\r\n\r\n").map(|i| (i, i + 4));
    let lf = raw.windows(2).position(|w| w == b"\n\n").map(|i| (i, i + 2));
    match (crlf, lf) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (a, b) => a.or(b),
    }
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    headers: &[(String, String)],
    body: &[u8],
    head_only: bool,
) {
    let mut head = format!("HTTP/1.1 {status} {reason}\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
    for (name, value) in headers {
        head += &format!("{name}: {value}\r\n");
    }
    head += "\r\n";
    let _ = stream.write_all(head.as_bytes());
    if !head_only && !body.is_empty() {
        let _ = stream.write_all(body);
    }
}

fn clean_git() -> Command {
    let mut cmd = Command::new("git");
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1");
    cmd
}

fn git_ok(args: &[&str]) -> String {
    let out = clean_git().args(args).output().expect("run git");
    assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = clean_git().arg("--git-dir").arg(dir).args(args).output().expect("run git");
    assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn git_with_env(dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> String {
    let mut cmd = clean_git();
    cmd.arg("--git-dir").arg(dir).args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run git");
    assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn git_stdin(dir: &Path, args: &[&str], input: &[u8]) -> String {
    git_stdin_env(dir, args, &[], input)
}

fn git_stdin_env(dir: &Path, args: &[&str], envs: &[(&str, &str)], input: &[u8]) -> String {
    let mut cmd = clean_git();
    cmd.arg("--git-dir").arg(dir).args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("spawn git");
    child.stdin.take().unwrap().write_all(input).expect("write git stdin");
    let out = child.wait_with_output().expect("wait git");
    assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn rev_parse_master(dir: &Path) -> Option<String> {
    let out = clean_git()
        .arg("--git-dir")
        .arg(dir)
        .args(["rev-parse", "--verify", "-q", "refs/heads/master"])
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn author_email(name: &str) -> String {
    let slug: String =
        name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    format!("{}@example.com", slug.trim_matches('-'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FakeGitHub;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("oxel-wiki-test-{label}-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn client_git() -> Command {
        let mut cmd = clean_git();
        cmd.env("GIT_TERMINAL_PROMPT", "0");
        cmd
    }

    fn auth_url(base: &str, token: &str, repo: &str) -> String {
        let host = base.strip_prefix("http://").unwrap();
        format!("http://x-access-token:{token}@{host}/{repo}.wiki.git")
    }

    #[test]
    fn bare_partial_clone_and_missing_repo() {
        let gh = FakeGitHub::start();
        let big = vec![b'a'; 4096];
        gh.wikis().add("acme/rocket", &[("Home.md", b"# Rocket\n"), ("big.bin", &big)]);
        gh.wikis().commit("acme/rocket", "Ada Lin", "Update home", &[("Home.md", Some(b"# Rocket v2\n"))]);

        assert_eq!(gh.wikis().text("acme/rocket", "Home.md").as_deref(), Some("# Rocket v2\n"));
        assert_eq!(gh.wikis().log("acme/rocket"), vec!["Update home", "Initial wiki"]);

        let tmp = TempDir::new("partial");
        let dst = tmp.0.join("rocket.wiki.git");
        let url = format!("{}/acme/rocket.wiki.git", gh.url());
        let out = client_git()
            .args(["clone", "--bare", "--filter=blob:limit=1k", &url, dst.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(out.status.success(), "clone failed: {}", String::from_utf8_lossy(&out.stderr));

        let home = client_git().arg("--git-dir").arg(&dst).args(["show", "master:Home.md"]).output().unwrap();
        assert_eq!(String::from_utf8(home.stdout).unwrap(), "# Rocket v2\n");

        // Missing wiki repository answers 404.
        let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).proxy(None).build().into();
        let resp =
            agent.get(format!("{}/acme/missing.wiki.git/info/refs?service=git-upload-pack", gh.url())).call().unwrap();
        assert_eq!(resp.status(), 404);
        assert!(gh.wikis().requests().iter().any(|r| r.path.contains("/acme/rocket.wiki.git/") && !r.signed_in));
    }

    #[test]
    fn private_clone_refused_without_login_and_allowed_with_login() {
        let gh = FakeGitHub::start();
        let tok = gh.add_user(1, "mona-dev");
        gh.wikis().add("acme/secret", &[("Home.md", b"# Secret\n")]);
        gh.wikis().private("acme/secret");

        let tmp = TempDir::new("private");
        let anon_dst = tmp.0.join("anon.git");
        let url = format!("{}/acme/secret.wiki.git", gh.url());
        let out = client_git().args(["clone", "--bare", &url, anon_dst.to_str().unwrap()]).output().unwrap();
        assert!(!out.status.success(), "private clone without login should fail");

        let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).proxy(None).build().into();
        let resp = agent.get(format!("{url}/info/refs?service=git-upload-pack")).call().unwrap();
        assert_eq!(resp.status(), 401);
        assert_eq!(resp.headers().get("WWW-Authenticate").unwrap(), "Basic realm=\"GitHub\"");

        let authed_dst = tmp.0.join("authed.git");
        let out = client_git()
            .args(["clone", "--bare", &auth_url(&gh.url(), &tok, "acme/secret"), authed_dst.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(out.status.success(), "private clone with login failed: {}", String::from_utf8_lossy(&out.stderr));
        assert!(gh.wikis().requests().iter().any(|r| r.path.contains("/acme/secret.wiki.git/") && r.signed_in));
    }

    #[test]
    fn push_with_login_and_refused_push() {
        let gh = FakeGitHub::start();
        let tok = gh.add_user(1, "mona-dev");
        gh.wikis().add("acme/docs", &[("Home.md", b"# Docs\n"), ("Old.md", b"old\n")]);
        gh.wikis().commit("acme/docs", "Mona Dev", "Remove old", &[("Old.md", None)]);
        assert_eq!(gh.wikis().text("acme/docs", "Old.md"), None);

        let tmp = TempDir::new("push");
        let work = tmp.0.join("work");
        let authed = auth_url(&gh.url(), &tok, "acme/docs");
        let out = client_git().args(["clone", &authed, work.to_str().unwrap()]).output().unwrap();
        assert!(out.status.success(), "clone failed: {}", String::from_utf8_lossy(&out.stderr));

        fs::write(work.join("Home.md"), "# Docs updated\n").unwrap();
        let commit = client_git()
            .current_dir(&work)
            .env("GIT_AUTHOR_NAME", "Mona Dev")
            .env("GIT_AUTHOR_EMAIL", "mona@example.com")
            .env("GIT_COMMITTER_NAME", "Mona Dev")
            .env("GIT_COMMITTER_EMAIL", "mona@example.com")
            .args(["commit", "-am", "Push from client"])
            .output()
            .unwrap();
        assert!(commit.status.success(), "commit failed: {}", String::from_utf8_lossy(&commit.stderr));

        // Anonymous push is refused with 401.
        let anon_push = client_git()
            .current_dir(&work)
            .args(["push", &format!("{}/acme/docs.wiki.git", gh.url()), "master"])
            .output()
            .unwrap();
        assert!(!anon_push.status.success(), "anonymous push should fail");

        // Signed-in push succeeds.
        let push = client_git().current_dir(&work).args(["push", "origin", "master"]).output().unwrap();
        assert!(push.status.success(), "push failed: {}", String::from_utf8_lossy(&push.stderr));
        assert_eq!(gh.wikis().text("acme/docs", "Home.md").as_deref(), Some("# Docs updated\n"));
        assert_eq!(gh.wikis().log("acme/docs")[0], "Push from client");

        // Refused push fails with 403 even when signed in.
        gh.wikis().refuse_push("acme/docs");
        fs::write(work.join("Home.md"), "# Blocked\n").unwrap();
        let commit2 = client_git()
            .current_dir(&work)
            .env("GIT_AUTHOR_NAME", "Mona Dev")
            .env("GIT_AUTHOR_EMAIL", "mona@example.com")
            .env("GIT_COMMITTER_NAME", "Mona Dev")
            .env("GIT_COMMITTER_EMAIL", "mona@example.com")
            .args(["commit", "-am", "Should be refused"])
            .output()
            .unwrap();
        assert!(commit2.status.success());

        let refused = client_git().current_dir(&work).args(["push", "origin", "master"]).output().unwrap();
        assert!(!refused.status.success(), "refused push should fail");
        assert_eq!(gh.wikis().text("acme/docs", "Home.md").as_deref(), Some("# Docs updated\n"));
    }

    #[test]
    fn demo_wiki_is_served_and_second_repo_is_404() {
        let gh = crate::demo::start_on(0);
        assert!(gh.wikis().text("acme/rocket", "Home.md").is_some());
        assert!(gh.wikis().log("acme/rocket").len() >= 4);

        let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).proxy(None).build().into();
        let ok =
            agent.get(format!("{}/acme/rocket.wiki.git/info/refs?service=git-upload-pack", gh.url())).call().unwrap();
        assert_eq!(ok.status(), 200);
        let missing =
            agent.get(format!("{}/acme/website.wiki.git/info/refs?service=git-upload-pack", gh.url())).call().unwrap();
        assert_eq!(missing.status(), 404);
    }
}
