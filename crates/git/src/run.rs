use crate::remote::Progress;
use crate::{GitError, Repo, Result};
use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

/// Writes `bytes` to a unique sibling temp file, syncs it, and atomically renames it over `path`.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let stem = path.file_name().and_then(|n| n.to_str()).unwrap_or("tmp");
    let pid = std::process::id();
    let (tmp, mut file) = loop {
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{stem}.{pid}.{seq}.tmp"));
        match std::fs::File::create_new(&candidate) {
            Ok(file) => break (candidate, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    match written.and_then(|()| std::fs::rename(&tmp, path)) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Refuses user-supplied names that start with `-` to prevent option injection.
pub(crate) fn validate_name(name: &str, label: &str) -> Result<()> {
    if name.is_empty() {
        return Err(GitError::InvalidInput(format!("{label} cannot be empty")));
    }
    if name.starts_with('-') {
        return Err(GitError::InvalidInput(format!("{label} cannot start with '-': {name}")));
    }
    if name.contains('\0') {
        return Err(GitError::InvalidInput(format!("{label} cannot contain NUL bytes")));
    }
    Ok(())
}

pub(crate) struct Output {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub status: std::process::ExitStatus,
}

impl Output {
    pub(crate) fn stdout_string(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub(crate) fn stderr_string(&self) -> String {
        String::from_utf8_lossy(&self.stderr).trim().to_owned()
    }
}

/// A program without a window. Windows would show a console for each, if only for a moment.
pub(crate) fn quiet(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
    command
}

pub(crate) fn base_command(cwd: &Path, read_only: bool) -> Command {
    let mut cmd = quiet("git");
    cmd.current_dir(cwd).env("GIT_TERMINAL_PROMPT", "0").env("GIT_EDITOR", "true").env("LC_ALL", "C");
    if let Some(path) = extra_path() {
        cmd.env("PATH", path);
    }
    crate::signing::never_ask(&mut cmd);
    if read_only {
        cmd.env("GIT_OPTIONAL_LOCKS", "0");
    }
    cmd
}

/// An app from the Dock isn't told of these.
#[cfg(unix)]
fn more_places() -> Vec<std::path::PathBuf> {
    let mut places = vec!["/opt/homebrew/bin".into(), "/usr/local/bin".into()];
    places.extend(std::env::home_dir().map(|home| home.join(".local/bin")));
    places
}

/// Windows tells only new programs of a Git or Git LFS that was installed while Oxel runs.
#[cfg(windows)]
fn more_places() -> Vec<std::path::PathBuf> {
    let known = [
        ("ProgramFiles", r"Git\cmd"),
        ("ProgramFiles", "Git LFS"),
        ("LOCALAPPDATA", r"Programs\Git\cmd"),
        ("LOCALAPPDATA", r"Microsoft\WinGet\Links"),
        ("USERPROFILE", r"scoop\shims"),
    ];
    let folder = |(name, inner)| {
        let base = std::env::var_os(name).map(std::path::PathBuf::from).filter(|dir| dir.is_absolute())?;
        Some(base.join(inner)).filter(|dir| dir.is_dir())
    };
    known.into_iter().filter_map(folder).collect()
}

/// `PATH` with the places that this process may not have been told of. `None` if they are all in it.
fn extra_path() -> Option<OsString> {
    let mut dirs: Vec<std::path::PathBuf> =
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    let extras = more_places();
    let mut changed = false;
    for extra in extras {
        if !dirs.iter().any(|d| d == &extra) {
            dirs.push(extra);
            changed = true;
        }
    }
    if changed { std::env::join_paths(dirs).ok() } else { None }
}

impl Repo {
    pub(crate) fn git_read<I, S>(&self, args: I) -> Result<Output>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        run_git(self.path(), args, None, &[], true, true)
    }

    pub(crate) fn git_read_raw<I, S>(&self, args: I) -> Result<Output>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        run_git(self.path(), args, None, &[], true, false)
    }

    pub(crate) fn git_write<I, S>(&self, args: I) -> Result<Output>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        run_git(self.path(), args, None, &[], false, true)
    }

    /// Like `git_write`, but a refusal is no error.
    pub(crate) fn git_write_raw<I, S>(&self, args: I) -> Result<Output>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        run_git(self.path(), args, None, &[], false, false)
    }

    pub(crate) fn git_write_env<I, S>(&self, args: I, env: &[(&str, OsString)], stdin: Option<&[u8]>) -> Result<Output>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        run_git(self.path(), args, stdin, env, false, true)
    }

    pub(crate) fn git_write_progress<I, S>(&self, args: I, progress: &mut dyn FnMut(Progress)) -> Result<Output>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        run_git_progress(self.path(), args, progress)
    }
}

pub(crate) fn run_git<I, S>(
    cwd: &Path,
    args: I,
    stdin_data: Option<&[u8]>,
    extra_env: &[(&str, OsString)],
    read_only: bool,
    check_status: bool,
) -> Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let arg_list: Vec<OsString> = args.into_iter().map(|s| s.as_ref().to_os_string()).collect();
    let what = describe_args(&arg_list);
    let mut cmd = base_command(cwd, read_only);
    cmd.args(&arg_list);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }

    let mut child = cmd.spawn().map_err(map_spawn_error)?;
    // Git may produce output before it finishes reading a patch. Drain both
    // output pipes while feeding stdin, and reap Git even after a broken pipe.
    let (out, written) = if let (Some(data), Some(mut stdin)) = (stdin_data, child.stdin.take()) {
        std::thread::scope(|scope| {
            let writer = scope.spawn(move || stdin.write_all(data));
            let out = child.wait_with_output();
            let written = writer.join().map_err(|_| std::io::Error::other("Git input worker stopped"))?;
            Ok::<_, std::io::Error>((out?, written))
        })?
    } else {
        (child.wait_with_output()?, Ok(()))
    };
    let output = Output { stdout: out.stdout, stderr: out.stderr, status: out.status };
    if check_status && !output.status.success() {
        return Err(classify_error(what, &output.stderr_string(), &output.stdout_string()));
    }
    written?;
    Ok(output)
}

pub(crate) fn run_git_progress<I, S>(cwd: &Path, args: I, progress: &mut dyn FnMut(Progress)) -> Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run_git_progress_env(cwd, args, &[], progress)
}

pub(crate) fn run_git_progress_env<I, S>(
    cwd: &Path,
    args: I,
    extra_env: &[(&str, OsString)],
    progress: &mut dyn FnMut(Progress),
) -> Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let arg_list: Vec<OsString> = args.into_iter().map(|s| s.as_ref().to_os_string()).collect();
    let what = describe_args(&arg_list);
    let mut cmd = base_command(cwd, false);
    cmd.args(&arg_list);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(map_spawn_error)?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    struct Reap(Option<std::process::Child>);
    impl Drop for Reap {
        fn drop(&mut self) {
            if let Some(mut child) = self.0.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
    let mut reap = Reap(Some(child));

    let (stdout, stderr_result) = std::thread::scope(|scope| {
        let stdout_thread = scope.spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut pipe) = stdout_pipe {
                let _ = pipe.read_to_end(&mut buf);
            }
            buf
        });

        let mut stderr_all = Vec::new();
        let read_res: std::io::Result<()> = (|| {
            if let Some(pipe) = stderr_pipe {
                let mut reader = BufReader::new(pipe);
                let mut line_buf = Vec::new();
                loop {
                    line_buf.clear();
                    let n = read_until_cr_or_lf(&mut reader, &mut line_buf)?;
                    if n == 0 {
                        break;
                    }
                    stderr_all.extend_from_slice(&line_buf);
                    let text = String::from_utf8_lossy(&line_buf);
                    if let Some(p) = parse_progress_line(&text) {
                        progress(p);
                    }
                }
            }
            Ok(())
        })();
        if read_res.is_err()
            && let Some(child) = reap.0.as_mut()
        {
            let _ = child.kill();
        }
        let stdout = stdout_thread.join().unwrap_or_default();
        (stdout, read_res.map(|()| stderr_all))
    });
    let stderr_all = stderr_result?;
    let status = reap.0.take().expect("child present").wait()?;
    let output = Output { stdout, stderr: stderr_all, status };
    if !output.status.success() {
        return Err(classify_error(what, &output.stderr_string(), &output.stdout_string()));
    }
    Ok(output)
}

fn read_until_cr_or_lf<R: BufRead>(reader: &mut R, buf: &mut Vec<u8>) -> std::io::Result<usize> {
    let mut total = 0;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(total);
        }
        let pos = available.iter().position(|&b| b == b'\r' || b == b'\n');
        let take = match pos {
            Some(i) => i + 1,
            None => available.len(),
        };
        buf.extend_from_slice(&available[..take]);
        reader.consume(take);
        total += take;
        if pos.is_some() {
            return Ok(total);
        }
    }
}

pub(crate) fn parse_progress_line(line: &str) -> Option<Progress> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let trimmed = trimmed.strip_prefix("remote:").map(str::trim).unwrap_or(trimmed);
    let (phase_raw, rest) = trimmed.split_once(':')?;
    let phase = phase_raw.trim();
    if phase.is_empty() || phase.starts_with("fatal") || phase.starts_with("error") {
        return None;
    }
    let percent = rest
        .split('%')
        .next()
        .and_then(|before_pct| before_pct.split_whitespace().last())
        .and_then(|num| num.parse::<u8>().ok())
        .filter(|&p| p <= 100);
    if percent.is_some() || rest.contains("done") { Some(Progress { phase: phase.to_owned(), percent }) } else { None }
}

pub(crate) fn map_spawn_error(err: std::io::Error) -> GitError {
    if err.kind() == std::io::ErrorKind::NotFound { GitError::NoGit } else { GitError::Io(err) }
}

fn describe_args(args: &[OsString]) -> String {
    let mut args = args.iter().filter_map(|a| a.to_str());
    while let Some(arg) = args.next() {
        if arg == "-c" {
            args.next();
        } else if !arg.starts_with('-') {
            return arg.to_owned();
        }
    }
    "command".to_owned()
}

pub(crate) fn classify_error(what: String, stderr: &str, stdout: &str) -> GitError {
    let combined = if stderr.is_empty() { stdout } else { stderr };
    let lower = combined.to_lowercase();
    if lower.contains("'lfs' is not a git command")
        || lower.contains("git-lfs: command not found")
        || lower.contains("git-lfs was not found")
        || lower.contains("git-lfs: not found")
    {
        return GitError::NoGitLfs;
    }
    if let Some(why) = crate::signing::signing_problem(combined) {
        return GitError::Signing { why: why.into(), said: combined.to_owned() };
    }
    if lower.contains("authentication failed")
        || lower.contains("could not read username")
        || lower.contains("permission denied (publickey)")
        || lower.contains("invalid username or password")
    {
        return GitError::Auth(combined.to_owned());
    }
    if lower.contains("hook declined")
        || lower.contains("pre-commit hook")
        || lower.contains("commit-msg hook")
        || lower.contains("pre-push hook")
        || lower.contains("remote rejected")
    {
        return GitError::HookFailed(combined.to_owned());
    }
    if lower.contains("[rejected]")
        || lower.contains("non-fast-forward")
        || lower.contains("stale info")
        || lower.contains("fetch first")
    {
        return GitError::Rejected(combined.to_owned());
    }
    // Git's memory of conflicts writes to stderr, and the conflict itself stands in stdout.
    if lower.contains("conflict")
        || stdout.contains("CONFLICT (")
        || lower.contains("could not apply")
        || lower.contains("merge failed")
        || lower.contains("fix conflicts")
    {
        return GitError::Conflict(combined.to_owned());
    }
    GitError::Command { what, stderr: combined.to_owned() }
}

#[test]
fn git_can_write_output_while_still_reading_input() {
    let dir = tempfile::tempdir().unwrap();
    assert!(quiet("git").current_dir(dir.path()).arg("init").output().unwrap().status.success());
    let input = "unknown-path\n".repeat(32_768);
    let out = run_git(dir.path(), ["check-attr", "--stdin", "text"], Some(input.as_bytes()), &[], true, true).unwrap();
    assert_eq!(out.stdout_string().lines().count(), 32_768);
}
