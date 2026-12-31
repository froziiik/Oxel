//! A wiki: a small repository that is read and changed without files on this Mac. macOS can't hold
//! two names that differ only in case, or one with a `:`, so everything goes through git's objects.

use std::{
    ffi::{OsStr, OsString},
    fmt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
};

use crate::{
    GitError, Result,
    run::{Output, base_command, classify_error, map_spawn_error, validate_name},
};

/// Bigger files, mostly pictures, are fetched when something asks for them.
const BIG_FILE: &str = "--filter=blob:limit=64k";
/// Where git's credential helper finds the token. It never becomes an argument, which every
/// program on this Mac could read, and never a line in a file.
const TOKEN: &str = "OXEL_GIT_TOKEN";

/// How to sign in to one server, for single commands.
#[derive(Clone)]
pub struct Login {
    /// Such as `https://github.com`. No other server gets the token.
    pub server: String,
    pub token: String,
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Login({})", self.server)
    }
}

/// One change of a wiki.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiCommit {
    pub oid: String,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiFile {
    pub path: String,
    pub blob: String,
}

/// Who a commit is by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Author {
    pub name: String,
    pub email: String,
}

#[derive(Debug, Clone)]
pub struct Wiki {
    dir: PathBuf,
    url: String,
    login: Option<Login>,
}

impl Wiki {
    /// Doesn't touch anything yet: [`Self::fetch`] makes the clone.
    pub fn new(dir: impl Into<PathBuf>, url: impl Into<String>, login: Option<Login>) -> Self {
        Self { dir: dir.into(), url: url.into(), login }
    }

    pub fn exists(&self) -> bool {
        self.dir.join("HEAD").is_file()
    }

    /// Brings the clone up to date, or makes it.
    pub fn fetch(&self) -> Result<()> {
        validate_name(&self.url, "address")?;
        if self.exists() {
            let all = "+refs/heads/*:refs/heads/*";
            return self.git(["fetch", "--quiet", "--prune", "--no-tags", &self.url, all]).map(drop);
        }
        let parent = self.dir.parent().ok_or_else(|| GitError::InvalidInput("no folder for the wiki".into()))?;
        std::fs::create_dir_all(parent)?;
        // Next to the real place first: a clone that was cut off must not look like a whole one.
        let mut part = self.dir.clone().into_os_string();
        part.push(".part");
        let part = PathBuf::from(part);
        let _ = std::fs::remove_dir_all(&part);
        let args: Vec<OsString> = ["clone", "--quiet", "--bare", "--no-tags", BIG_FILE, "--"]
            .into_iter()
            .map(OsString::from)
            .chain([OsString::from(&self.url), part.clone().into()])
            .collect();
        let done = self.run(parent, None, args, None, &[]).and_then(|_| {
            let _ = std::fs::remove_dir_all(&self.dir);
            Ok(std::fs::rename(&part, &self.dir)?)
        });
        if done.is_err() {
            let _ = std::fs::remove_dir_all(&part);
        }
        done
    }

    /// The newest commit, or `None` if nobody wrote anything.
    pub fn head(&self) -> Result<Option<String>> {
        match self.git(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]) {
            Ok(out) => Ok(Some(out.stdout_string().trim().into())),
            Err(GitError::Command { stderr, .. }) if stderr.is_empty() => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Whether the clone has this commit.
    pub fn has(&self, rev: &str) -> bool {
        is_id(rev) && self.git(["cat-file", "-e", &format!("{rev}^{{commit}}")]).is_ok()
    }

    /// All files of a commit, in folders too.
    pub fn files(&self, rev: &str) -> Result<Vec<WikiFile>> {
        check_id(rev)?;
        let listed = self.git(["ls-tree", "-r", "-z", "--full-tree", rev])?.stdout_string();
        Ok(listed
            .split('\0')
            .filter_map(|line| {
                let (about, path) = line.split_once('\t')?;
                let mut about = about.split(' ');
                let blob = (about.nth(1)? == "blob").then(|| about.next())??;
                Some(WikiFile { path: path.into(), blob: blob.into() })
            })
            .collect())
    }

    /// Which content a file has in a commit. `None` if it isn't there.
    pub fn blob_of(&self, rev: &str, path: &str) -> Result<Option<String>> {
        Ok(self.files(rev)?.into_iter().find(|f| f.path == path).map(|f| f.blob))
    }

    pub fn read(&self, blob: &str) -> Result<Vec<u8>> {
        check_id(blob)?;
        Ok(self.git(["cat-file", "blob", blob])?.stdout)
    }

    /// The newest changes, of one file or of all.
    pub fn log(&self, rev: &str, path: Option<&str>, limit: usize) -> Result<Vec<WikiCommit>> {
        check_id(rev)?;
        let limit = format!("-{limit}");
        // Looking for renames would fetch every big file that ever was in the wiki.
        let mut args = vec!["log", "-z", "--no-renames", "--format=%H%x1f%an%x1f%ae%x1f%at%x1f%B", &*limit, rev, "--"];
        args.extend(path);
        let listed = self.git(args)?.stdout_string();
        Ok(listed
            .split('\0')
            .filter_map(|line| {
                let mut parts = line.splitn(5, '\x1f');
                Some(WikiCommit {
                    oid: parts.next().filter(|oid| is_id(oid))?.into(),
                    author: parts.next()?.into(),
                    email: parts.next()?.into(),
                    time: parts.next()?.parse().ok()?,
                    message: parts.next()?.trim().into(),
                })
            })
            .collect())
    }

    /// What changed between two commits, as git writes it. From nothing if `from` is `None`.
    pub fn diff(&self, from: Option<&str>, to: &str, path: Option<&str>) -> Result<String> {
        check_id(to)?;
        let from = match from {
            Some(from) => from.to_string(),
            // Git knows the empty tree without having it.
            None => "4b825dc642cb6eb9a060e54bf8d69288fbee4904".into(),
        };
        check_id(&from)?;
        let mut args = vec!["diff", "--no-color", "--no-ext-diff", "--no-textconv", "--no-renames", &*from, to, "--"];
        args.extend(path);
        Ok(self.git(args)?.stdout_string())
    }

    fn git<S: AsRef<OsStr>>(&self, args: impl IntoIterator<Item = S>) -> Result<Output> {
        self.run(&self.dir, Some(&self.dir), args, None, &[])
    }

    /// Runs git with the login for this one command.
    fn run<S: AsRef<OsStr>>(
        &self,
        cwd: &Path,
        git_dir: Option<&Path>,
        args: impl IntoIterator<Item = S>,
        input: Option<&[u8]>,
        env: &[(&str, OsString)],
    ) -> Result<Output> {
        let mut cmd = base_command(cwd, false);
        for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", TOKEN] {
            cmd.env_remove(name);
        }
        // A server may not send git on to a file or a program.
        cmd.env("GIT_ALLOW_PROTOCOL", "http:https");
        // The user's own hooks have no business here, and must not see the token.
        cmd.args(["-c", "core.hooksPath=/dev/null", "-c", "core.quotePath=false"]);
        // Pages may have names that Windows has no files for, such as `a:b.md`. They only go into an index, never on disk.
        cmd.args(["-c", "core.protectNTFS=false"]);
        cmd.args(["-c", "http.lowSpeedLimit=500", "-c", "http.lowSpeedTime=30"]);
        // Forgets the helpers of the user's own git, so that nothing is saved or asked there.
        cmd.args(["-c", "credential.helper="]);
        if let Some(login) = &self.login {
            let server = login.server.trim_end_matches('/');
            let valid_server = (server.starts_with("https://") || server.starts_with("http://"))
                && !server.contains(['=', '*', ' ', '\t', '\n', '\r', '\0'])
                && server.split("://").nth(1).is_some_and(|host| !host.is_empty());
            if !valid_server {
                return Err(GitError::InvalidInput("wiki login server is not a valid HTTP(S) host".into()));
            }
            cmd.arg("-c").arg(format!(
                "credential.{server}.helper=!f() {{ test \"$1\" = get && echo username=x-access-token && \
                 echo \"password=${TOKEN}\"; }}; f",
            ));
            cmd.env(TOKEN, &login.token);
        }
        if let Some(dir) = git_dir {
            cmd.arg("--git-dir").arg(dir);
        }
        cmd.arg("--literal-pathspecs");
        let args: Vec<OsString> = args.into_iter().map(|a| a.as_ref().to_os_string()).collect();
        let what = args.first().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
        cmd.args(&args).envs(env.iter().map(|(k, v)| (k, v)));
        cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(map_spawn_error)?;
        let (out, written) = if let Some(input) = input {
            let mut stdin = child.stdin.take();
            std::thread::scope(|scope| {
                let writer = scope.spawn(move || {
                    if let Some(mut pipe) = stdin.take() { std::io::Write::write_all(&mut pipe, input) } else { Ok(()) }
                });
                let out = child.wait_with_output();
                let written = writer.join().unwrap_or(Ok(()));
                (out, written)
            })
        } else {
            (child.wait_with_output(), Ok(()))
        };
        let out = out?;
        let out = Output { stdout: out.stdout, stderr: out.stderr, status: out.status };
        if !out.status.success() {
            return Err(refusal(what, &out));
        }
        written?;
        Ok(out)
    }
}

/// Git tells what the server answered only in words.
fn refusal(what: String, out: &Output) -> GitError {
    let words = out.stderr_string();
    if words.contains("not found") && (words.contains("repository '") || words.contains("Repository")) {
        return GitError::NotFound("the wiki".into());
    }
    if words.contains("returned error: 401") {
        return GitError::Auth(words);
    }
    classify_error(what, &words, "")
}

fn is_id(text: &str) -> bool {
    (7..=64).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn check_id(text: &str) -> Result<()> {
    if is_id(text) { Ok(()) } else { Err(GitError::InvalidInput(format!("not a commit: {text}"))) }
}

static NEXT: AtomicU64 = AtomicU64::new(0);

impl Wiki {
    /// Stores content that no commit has yet, and says what git calls it.
    pub fn keep(&self, content: &[u8]) -> Result<String> {
        let out = self.run(&self.dir, Some(&self.dir), ["hash-object", "-w", "--stdin"], Some(content), &[])?;
        Ok(out.stdout_string().trim().to_string())
    }

    /// Puts what changed from `base` to `theirs` into `ours`. All three are contents that git
    /// knows. `None` if both changed the same lines.
    pub fn merge(&self, ours: &str, base: &str, theirs: &str) -> Result<Option<Vec<u8>>> {
        let dir = self.dir.join(format!("oxel-merge-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir)?;
        let run = || {
            let mut args: Vec<OsString> = ["merge-file", "-p", "--quiet"].into_iter().map(OsString::from).collect();
            for (name, blob) in [("ours", ours), ("base", base), ("theirs", theirs)] {
                let path = dir.join(name);
                std::fs::write(&path, self.read(blob)?)?;
                args.push(path.into());
            }
            match self.run(&self.dir, Some(&self.dir), args, None, &[]) {
                Ok(out) => Ok(Some(out.stdout)),
                // The number of places where both changed something, or 255 for files that are no text.
                Err(GitError::Command { stderr, .. }) if stderr.trim().is_empty() => Ok(None),
                Err(_) if [ours, base, theirs].iter().any(|b| self.read(b).is_ok_and(|b| b.contains(&0))) => Ok(None),
                Err(e) => Err(e),
            }
        };
        let merged = run();
        let _ = std::fs::remove_dir_all(&dir);
        merged
    }

    /// Makes a commit on top of `parent`: each file gets new content, or goes if there is none.
    /// Nothing points to the commit until [`Self::push`].
    pub fn commit(
        &self,
        parent: &str,
        changes: &[(String, Option<Vec<u8>>)],
        message: &str,
        author: &Author,
    ) -> Result<String> {
        check_id(parent)?;
        let index =
            self.dir.join(format!("oxel-index-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let made = self.commit_with(&index, parent, changes, message, author);
        let _ = std::fs::remove_file(&index);
        made
    }

    fn commit_with(
        &self,
        index: &Path,
        parent: &str,
        changes: &[(String, Option<Vec<u8>>)],
        message: &str,
        author: &Author,
    ) -> Result<String> {
        let env = [("GIT_INDEX_FILE", OsString::from(dunce::simplified(index)))];
        let run = |args: &[&str], input: Option<&[u8]>, env: &[(&str, OsString)]| {
            self.run(&self.dir, Some(&self.dir), args, input, env).map(|out| out.stdout_string().trim().to_string())
        };
        // Names that differ only in case are different files here.
        run(&["-c", "core.ignoreCase=false", "read-tree", parent], None, &env)?;
        let mut lines = Vec::new();
        for (path, content) in changes {
            let bad = |part: &str| part.is_empty() || part == "." || part == ".." || part.eq_ignore_ascii_case(".git");
            if path.contains('\0') || path.split('/').any(bad) {
                return Err(GitError::InvalidInput(format!("a file can't be called {path}")));
            }
            let line = match content {
                Some(content) => {
                    let blob = run(&["hash-object", "-w", "--stdin"], Some(content), &[])?;
                    format!("100644 {blob}\t{path}\0")
                }
                None => format!("0 {}\t{path}\0", "0".repeat(40)),
            };
            lines.extend_from_slice(line.as_bytes());
        }
        run(&["-c", "core.ignoreCase=false", "update-index", "-z", "--index-info"], Some(&lines), &env)?;
        // The big files that were never fetched are missing here, and stay as they are.
        let tree = run(&["write-tree", "--missing-ok"], None, &env)?;
        let who = [
            ("GIT_AUTHOR_NAME", OsString::from(&author.name)),
            ("GIT_AUTHOR_EMAIL", OsString::from(&author.email)),
            ("GIT_COMMITTER_NAME", OsString::from(&author.name)),
            ("GIT_COMMITTER_EMAIL", OsString::from(&author.email)),
        ];
        run(&["commit-tree", &tree, "-p", parent, "-F", "-"], Some(message.as_bytes()), &who)
    }

    /// Sends a commit. Refused with [`GitError::Rejected`] if somebody else was faster.
    pub fn push(&self, commit: &str) -> Result<()> {
        validate_name(&self.url, "address")?;
        check_id(commit)?;
        let head = self.git(["symbolic-ref", "HEAD"])?.stdout_string().trim().to_string();
        self.git(["push", "--quiet", "--no-verify", "--", &self.url, &format!("{commit}:{head}")])?;
        self.git(["update-ref", &head, commit]).map(drop)
    }
}

#[test]
fn debug_keeps_the_login_token_private() {
    let login = Login { server: "github.com".into(), token: "private-token".into() };
    let wiki = Wiki::new("dir", "url", Some(login.clone()));
    for shown in [format!("{login:?}"), format!("{login:#?}"), format!("{wiki:?}"), format!("{wiki:#?}")] {
        assert!(!shown.contains("private-token"));
    }
}
