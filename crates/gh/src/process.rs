//! One run of `gh`: started without a shell, read piece by piece, ended when it takes too long.

use std::{
    io::{Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, RecvTimeoutError, sync_channel},
    thread,
    time::{Duration, Instant},
};

use crate::GhError;

/// What would make gh act as someone else, somewhere else, or print more than we asked for.
const NOT_FROM_US: &[&str] = &[
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "GH_HOST",
    "GH_REPO",
    "GH_DEBUG",
    "DEBUG",
    "GH_FORCE_TTY",
    "CLICOLOR_FORCE",
];

/// How often to look whether the answer is still wanted.
const ASK_AGAIN: Duration = Duration::from_millis(200);

/// What a command printed.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Output {
    /// `None` if something ended it.
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

/// `gh auth token` prints a token, so only the length shows.
impl std::fmt::Debug for Output {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Output")
            .field("code", &self.code)
            .field("stdout", &format_args!("{} bytes", self.stdout.len()))
            .field("stderr", &self.stderr)
            .finish()
    }
}

impl Output {
    pub fn worked(&self) -> bool {
        self.code == Some(0)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// Why it failed, in gh's words.
    pub fn why(&self) -> GhError {
        let said = self.stderr.trim();
        // A file that didn't go up, and why.
        let upload = said.strip_prefix("failed to upload ").and_then(|rest| rest.split_once(": "));
        let said = upload.map_or(said, |(_, why)| why);
        // Go names the request, then what went wrong with it.
        let no_answer = ["Get \"", "Post \"", "Put \"", "Patch \"", "Delete \"", "error connecting to "];
        if no_answer.iter().any(|start| said.starts_with(start)) {
            let never_left =
                ["dial ", "no such host", "error connecting to ", "proxyconnect", "TLS handshake", "tls: ", "x509: "];
            // Without its files nothing was posted.
            let arrived = upload.is_none() && !never_left.iter().any(|words| said.contains(words));
            return GhError::Offline { arrived };
        }
        let line = said.lines().next().unwrap_or_default().trim_start_matches("gh: ");
        GhError::Failed(if line.is_empty() { "nothing about why it failed".into() } else { line.into() })
    }
}

pub(crate) struct Running {
    child: Child,
    #[cfg(windows)]
    job: crate::job::Job,
    stdout: Receiver<Vec<u8>>,
    stderr: Receiver<Vec<u8>>,
    token: Option<String>,
    /// What it complained about so far.
    said: Vec<u8>,
    /// It ended, and its exit code was read.
    over: bool,
}

pub(crate) fn start(
    program: &Path,
    dir: &Path,
    args: &[&str],
    stdin: Option<&[u8]>,
    token: Option<&str>,
) -> Result<Running, GhError> {
    let mut command = Command::new(program);
    // gh looks for a repository in the folder it is in.
    command.args(args).current_dir(dir).stdout(Stdio::piped()).stderr(Stdio::piped());
    command.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
    for name in NOT_FROM_US {
        command.env_remove(name);
    }
    command.env("GH_PROMPT_DISABLED", "1").env("NO_COLOR", "1").env("GH_NO_UPDATE_NOTIFIER", "1");
    // Some commands start git, which a short `PATH` may not have.
    let mut path: Vec<_> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    path.extend(program.parent().map(Path::to_path_buf));
    // On Windows these would be folders of the drive, which anybody can make.
    if cfg!(unix) {
        path.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"].map(Into::into));
    }
    if let Ok(path) = std::env::join_paths(path) {
        command.env("PATH", path);
    }
    if let Some(token) = token {
        command.env("GH_TOKEN", token);
    }
    // A group of its own, so that what it started ends with it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    // Nor a console, which would flash by.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
    #[cfg(windows)]
    let job = crate::job::Job::new().map_err(|e| GhError::Failed(format!("it didn't start: {e}")))?;
    let mut child = command.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => GhError::NotThere(program.into()),
        _ => GhError::Failed(format!("it didn't start: {e}")),
    })?;
    // It may have ended already. Then nothing is left to stop.
    #[cfg(windows)]
    let _ = job.take(&child);
    if let (Some(mut pipe), Some(bytes)) = (child.stdin.take(), stdin.map(<[u8]>::to_vec)) {
        // On its own thread: gh may print before it has read everything.
        thread::spawn(move || pipe.write_all(&bytes));
    }
    let stdout = child.stdout.take().map_or_else(nothing, pieces);
    let stderr = child.stderr.take().map_or_else(nothing, pieces);
    Ok(Running {
        child,
        #[cfg(windows)]
        job,
        stdout,
        stderr,
        token: token.map(String::from),
        said: vec![],
        over: false,
    })
}

fn nothing() -> Receiver<Vec<u8>> {
    sync_channel(0).1
}

/// Reads a pipe on a thread of its own, so that waiting for it can end.
fn pieces(mut pipe: impl Read + Send + 'static) -> Receiver<Vec<u8>> {
    let (tell, pieces) = sync_channel(16);
    thread::spawn(move || {
        let mut piece = vec![0; 64 << 10];
        while let Ok(n) = pipe.read(&mut piece) {
            if n == 0 || tell.send(piece[..n].to_vec()).is_err() {
                return;
            }
        }
    });
    pieces
}

/// Cap buffered stderr bytes so long-running streaming commands don't leak memory.
const MAX_SAID: usize = 256 << 10;

impl Running {
    fn push_said(&mut self, piece: &[u8]) -> usize {
        self.said.extend_from_slice(piece);
        if self.said.len() > MAX_SAID {
            let drop = self.said.len() - MAX_SAID;
            self.said.drain(..drop);
            drop
        } else {
            0
        }
    }

    fn drain_stderr(&mut self) -> usize {
        let mut dropped = 0;
        while let Ok(piece) = self.stderr.try_recv() {
            dropped += self.push_said(&piece);
        }
        dropped
    }

    fn scrub(&self, mut text: String) -> String {
        // gh doesn't print it. This is for the day it does.
        if let Some(token) = &self.token
            && !token.is_empty()
        {
            text = text.replace(token.as_str(), "…");
        }
        text
    }

    /// Hands over what it prints until it ends. The output that comes back has no `stdout`.
    /// Ends it early when `go_on` says no.
    pub(crate) fn each(
        mut self,
        patience: Duration,
        go_on: &dyn Fn() -> bool,
        each: &mut dyn FnMut(&[u8]) -> std::io::Result<()>,
    ) -> Result<Output, GhError> {
        let end = Instant::now() + patience;
        loop {
            self.drain_stderr();
            if !go_on() {
                return Err(GhError::TimedOut(patience));
            }
            let now = Instant::now();
            if now >= end {
                return Err(GhError::TimedOut(patience));
            }
            let left = end.saturating_duration_since(now);
            match self.stdout.recv_timeout(left.min(ASK_AGAIN)) {
                Ok(piece) => each(&piece).map_err(|e| GhError::Disk(e.to_string()))?,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return self.finish(end).ok_or(GhError::TimedOut(patience)),
            }
        }
    }

    /// Its exit code and what it complained about. `None` if it still runs at `end`.
    fn finish(&mut self, end: Instant) -> Option<Output> {
        loop {
            match self.stderr.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(piece) => {
                    self.push_said(&piece);
                }
                Err(RecvTimeoutError::Timeout) => return None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        // Both pipes are closed, so it is about to end.
        let status = loop {
            match self.child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < end => thread::sleep(Duration::from_millis(2)),
                Ok(None) => return None,
                Err(_) => break None,
            }
        };
        self.over = true;
        let stderr = self.scrub(String::from_utf8_lossy(&self.said).into_owned());
        Some(Output { code: status.and_then(|s| s.code()), stdout: vec![], stderr })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.over {
            return;
        }
        #[cfg(unix)]
        // SAFETY: the group has the number of our own child, which wasn't waited for yet, so no
        // other process can have it.
        unsafe {
            libc::killpg(self.child.id() as libc::pid_t, libc::SIGKILL);
        }
        #[cfg(windows)]
        self.job.stop();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What a command that keeps printing did since the last time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    Line(String),
    /// It still runs, and printed nothing.
    Nothing,
    /// It ended. `stdout` is empty.
    End(Output),
}

/// A command that keeps printing. It ends when this is dropped.
pub struct Lines {
    running: Running,
    rest: Vec<u8>,
    /// How much of its messages was handed over.
    told: usize,
}

impl Lines {
    pub(crate) fn new(running: Running) -> Self {
        Self { running, rest: vec![], told: 0 }
    }

    /// Messages beside its output, since the last time.
    pub fn said(&mut self) -> String {
        let dropped = self.running.drain_stderr();
        self.told = self.told.saturating_sub(dropped).min(self.running.said.len());
        let new = String::from_utf8_lossy(&self.running.said[self.told..]).into_owned();
        self.told = self.running.said.len();
        self.running.scrub(new)
    }

    /// The next line, waiting for it no longer than `patience`.
    pub fn next(&mut self, patience: Duration) -> Heard {
        let end = Instant::now() + patience;
        loop {
            let dropped = self.running.drain_stderr();
            self.told = self.told.saturating_sub(dropped);
            if let Some(at) = self.rest.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.rest.drain(..=at).collect();
                return Heard::Line(String::from_utf8_lossy(&line).trim_end().to_string());
            }
            let left = end.saturating_duration_since(Instant::now());
            match self.running.stdout.recv_timeout(left.min(ASK_AGAIN)) {
                Ok(piece) => self.rest.extend(piece),
                Err(RecvTimeoutError::Timeout) if Instant::now() < end => {}
                Err(RecvTimeoutError::Timeout) => return Heard::Nothing,
                Err(RecvTimeoutError::Disconnected) if !self.rest.is_empty() => self.rest.push(b'\n'),
                Err(RecvTimeoutError::Disconnected) => {
                    let end = end.max(Instant::now() + Duration::from_secs(1));
                    return self.running.finish(end).map_or(Heard::Nothing, Heard::End);
                }
            }
        }
    }
}

#[test]
fn debug_keeps_auth_token_output_private() {
    let output = Output { stdout: b"ghp_private".to_vec(), ..Default::default() };
    for shown in [format!("{output:?}"), format!("{output:#?}")] {
        assert!(!shown.contains("ghp_private"));
        let compact = shown.split_whitespace().collect::<String>();
        assert!(!compact.contains("103,104,112,95,112,114,105,118,97,116,101"));
    }
}
