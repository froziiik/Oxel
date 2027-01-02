//! Committing while the hooks' output is read, and stopping it with everything that a hook started.

use crate::run::{base_command, classify_error, map_spawn_error};
use crate::{CommitOptions, GitError, Repo, Result};
use std::collections::HashSet;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime};

const LOOK: Duration = Duration::from_millis(50);
/// How long hooks may tidy up after they were asked to stop.
const GRACE: Duration = Duration::from_secs(2);
/// A program that a hook left running keeps the pipe open, so its end isn't waited for.
const LAST_WORDS: Duration = Duration::from_millis(300);
/// Git's own cleanup in the background can move HEAD's commit away for a moment.
const AGAIN: Duration = Duration::from_millis(400);
/// Of stdout.
const MOST_PRINTED: u64 = 1 << 20;
/// Hooks that run for a commit.
pub const COMMIT_HOOKS: [&str; 4] = ["pre-commit", "prepare-commit-msg", "commit-msg", "post-commit"];

/// Asks a running commit to stop. Clones ask the same commit.
#[derive(Debug, Clone, Default)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_asked(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Committed {
    /// Also when only `post-commit` was stopped: the commit was there by then.
    Done(String),
    /// There is no commit, and what is staged is as before. These files changed while the hooks ran and were put
    /// back. How they were is kept as a snapshot.
    Stopped { put_back: Vec<String> },
}

/// The files that `commit_group` commits, and the environment with their index.
pub(crate) type Only<'a> = (&'a HashSet<String>, &'a [(&'a str, OsString)]);

struct Before {
    head: Option<String>,
    index: Option<(Vec<u8>, SystemTime)>,
    staged: Vec<u8>,
    files: String,
}

/// Whether git didn't find HEAD's commit. It looks before any hook runs. If a hook said it, git ends with 1.
fn misses_head(status: ExitStatus, said: &str) -> bool {
    status.code() == Some(128)
        && said.contains("fatal: could not parse HEAD")
        && said
            .trim()
            .lines()
            .all(|line| ["fatal: ", "error: ", "warning: "].iter().any(|start| line.starts_with(start)))
}

impl Repo {
    /// Whether a hook runs when something is committed.
    pub fn has_commit_hooks(&self) -> bool {
        self.hooks().is_ok_and(|hooks| {
            hooks.list.iter().any(|h| h.state == crate::HookState::On && COMMIT_HOOKS.contains(&h.name.as_str()))
        })
    }

    /// Like `commit`, but `output` gets what the hooks write, as it comes, and `stop` ends it.
    pub fn commit_watched(
        &self,
        opts: &CommitOptions,
        without_hooks: bool,
        stop: &Stop,
        output: &mut dyn FnMut(&str),
    ) -> Result<Committed> {
        self.commit_with(opts, without_hooks, stop, output, None)
    }

    pub(crate) fn commit_with(
        &self,
        opts: &CommitOptions,
        without_hooks: bool,
        stop: &Stop,
        output: &mut dyn FnMut(&str),
        only: Option<Only<'_>>,
    ) -> Result<Committed> {
        let branch = self.branch_to_commit_on();
        let index = self.git_dir().join("index");
        let before = Before {
            head: self.head()?.oid,
            index: std::fs::read(&index).ok().zip(std::fs::metadata(&index).and_then(|m| m.modified()).ok()),
            staged: self.staged_entries()?,
            files: if without_hooks || !self.has_commit_hooks() { String::new() } else { self.tracked_files_tree()? },
        };
        let mut args: Vec<OsString> = vec![];
        if without_hooks {
            // `--no-verify` alone still runs `prepare-commit-msg` and `post-commit`.
            args.extend(["-c".into(), "core.hooksPath=/dev/null".into()]);
        }
        args.extend(opts.args());
        if without_hooks {
            args.push("--no-verify".into());
        }

        let env = only.map_or(&[][..], |(_, env)| env);
        let mut ended = self.run_group(&args, env, stop, output)?;
        let plain = !opts.amend && only.is_none();
        if plain && !stop.is_asked() && ended.as_ref().is_some_and(|(status, said)| misses_head(*status, said)) {
            std::thread::sleep(AGAIN);
            // Another branch can be on the same commit.
            if self.branch_to_commit_on() == branch
                && self.head()?.oid == before.head
                && self.staged_entries()? == before.staged
            {
                ended = self.run_group(&args, env, stop, output)?;
            }
        }
        let head = self.head()?.oid;
        if let Some(oid) = head.clone().filter(|_| head != before.head) {
            self.record_commit(opts.amend, branch);
            return Ok(Committed::Done(oid));
        }
        if stop.is_asked() {
            self.put_back_index(&before)?;
            return Ok(Committed::Stopped { put_back: self.put_back_files(&before, |_| true)? });
        }
        match ended {
            // An amend that changes nothing within the same second makes the same commit.
            Some((status, _)) if status.success() => {
                head.map(Committed::Done).ok_or_else(|| GitError::Gix("HEAD has no commit after commit".into()))
            }
            Some((_, mut said)) => {
                if let Some((paths, _)) = only {
                    let back = self.put_back_files(&before, |path| !paths.contains(path))?;
                    if !back.is_empty() {
                        said = format!(
                            "{}\nThe hooks also changed files outside of the changelist. They are back as they were: {}",
                            said.trim(),
                            back.join(", ")
                        );
                    }
                }
                Err(classify_error("commit".into(), said.trim(), ""))
            }
            None => Err(GitError::Gix("the commit didn't start".into())),
        }
    }

    /// Runs git and gives its exit and what it said. `None` if it was stopped before it started.
    fn run_group(
        &self,
        args: &[OsString],
        env: &[(&str, OsString)],
        stop: &Stop,
        output: &mut dyn FnMut(&str),
    ) -> Result<Option<(ExitStatus, String)>> {
        let mut command = base_command(self.path(), false);
        command.envs(env.iter().map(|(k, v)| (k, v))).args(args);
        // Git sends what hooks print to stderr. Its own summary goes to stdout: "nothing to commit", for example.
        let ended = watch(command, None, None, stop, output)?;
        Ok(ended.map(|e| (e.status, if e.said.trim().is_empty() { e.printed } else { e.said })))
    }

    fn staged_entries(&self) -> Result<Vec<u8>> {
        Ok(self.git_read(["ls-files", "--stage", "-z"])?.stdout)
    }

    fn put_back_index(&self, before: &Before) -> Result<()> {
        if self.staged_entries()? != before.staged
            && let Some((index, time)) = &before.index
        {
            let lock = self.git_dir().join("index.lock");
            let mut file = std::fs::File::create_new(&lock)?;
            let written = std::io::Write::write_all(&mut file, index)
                .and_then(|()| file.set_modified(*time))
                .and_then(|()| file.sync_all());
            // Close the handle before renaming or removing (required on Windows).
            drop(file);
            let placed = written.and_then(|()| std::fs::rename(&lock, self.git_dir().join("index")));
            if let Err(e) = placed {
                let _ = std::fs::remove_file(&lock);
                return Err(e.into());
            }
        }
        Ok(())
    }

    /// Puts tracked files back that changed while the hooks ran, if `which` wants them.
    fn put_back_files(&self, before: &Before, which: impl Fn(&str) -> bool) -> Result<Vec<String>> {
        if before.files.is_empty() {
            return Ok(vec![]);
        }
        let now = self.tracked_files_tree()?;
        let changed = self
            .git_read(["diff-tree", "-r", "-z", "--name-only", "--no-renames", &before.files, &now])?
            .stdout_string();
        let changed: Vec<String> =
            changed.split('\0').filter(|p| !p.is_empty() && which(p)).map(str::to_owned).collect();
        if !changed.is_empty() {
            // Some of it may be what somebody wrote meanwhile.
            self.take_snapshot("before putting back files after a stopped hook")?;
            let source = format!("--source={}", before.files);
            let paths: Vec<&str> = changed.iter().map(String::as_str).collect();
            crate::check_out::whatever_the_hook_says(|first| {
                self.with_paths(&[first, &["restore", &source, "--worktree"]].concat(), &paths, &[])
            })?;
        }
        Ok(changed)
    }
}

/// How a program ended.
pub(crate) struct Ended {
    pub status: ExitStatus,
    /// On stderr.
    pub said: String,
    /// On stdout, without the end if it was very long.
    pub printed: String,
    /// It was ended because of the limit.
    pub too_long: bool,
}

/// Runs a program in a process group of its own, so that whatever it starts can be stopped with it. `output` gets its
/// stderr while it runs. With a `limit`, what it leaves running ends with it too. `None` if it was stopped before it started.
pub(crate) fn watch(
    mut command: Command,
    input: Option<Vec<u8>>,
    limit: Option<Duration>,
    stop: &Stop,
    output: &mut dyn FnMut(&str),
) -> Result<Option<Ended>> {
    if stop.is_asked() {
        return Ok(None);
    }
    command.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let (mut child, group) = crate::process_group::Group::spawn(&mut command).map_err(map_spawn_error)?;
    let started = Instant::now();
    let mut too_long = false;
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    if let Some(mut pipe) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            while let Ok(n @ 1..) = pipe.read(&mut buf) {
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
    }
    if let (Some(input), Some(mut pipe)) = (input, child.stdin.take()) {
        // It may end without reading everything, which is fine.
        std::thread::spawn(move || pipe.write_all(&input));
    }
    let (summary_tx, summary) = mpsc::channel::<String>();
    if let Some(mut pipe) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = pipe.by_ref().take(MOST_PRINTED).read_to_end(&mut text);
            // Keep draining so a child writing > 1 MiB does not abort on SIGPIPE.
            let _ = std::io::copy(&mut pipe, &mut std::io::sink());
            let _ = summary_tx.send(String::from_utf8_lossy(&text).into_owned());
        });
    }

    struct Guard {
        child: std::process::Child,
        group: crate::process_group::Group,
        reaped: bool,
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            if !self.reaped {
                self.group.kill();
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }
    }
    let mut guard = Guard { child, group, reaped: false };

    let mut said = String::new();
    let mut rest = Vec::new();
    let max_said = MOST_PRINTED as usize;
    let mut hear = |bytes: Vec<u8>| {
        rest.extend(bytes);
        let text = take_text(&mut rest);
        if !text.is_empty() {
            if said.len() + text.len() > max_said {
                let keep = max_said.saturating_sub(text.len());
                let drop_to = said.ceil_char_boundary(said.len().saturating_sub(keep));
                said.drain(..drop_to);
            }
            if text.len() <= max_said {
                said.push_str(&text);
            } else {
                let start = text.ceil_char_boundary(text.len() - max_said);
                said.clear();
                said.push_str(&text[start..]);
            }
            output(&text);
        }
    };
    let mut status = None;
    let mut ended_at = None;
    let mut asked_at: Option<Instant> = None;
    let mut killed = false;
    loop {
        let open = match rx.recv_timeout(LOOK) {
            Ok(bytes) => {
                hear(bytes);
                true
            }
            Err(RecvTimeoutError::Timeout) => true,
            Err(RecvTimeoutError::Disconnected) => {
                std::thread::sleep(LOOK);
                false
            }
        };
        if status.is_none() {
            let exited = guard.child.try_wait()?;
            if let Some(s) = exited {
                guard.reaped = true;
                status = Some(s);
                ended_at = Some(Instant::now());
                if limit.is_some() {
                    guard.group.kill();
                }
            }
        }
        too_long |= status.is_none() && limit.is_some_and(|limit| started.elapsed() > limit);
        if (stop.is_asked() || too_long) && (status.is_none() || asked_at.is_some()) {
            match asked_at {
                None => {
                    guard.group.stop();
                    asked_at = Some(Instant::now());
                }
                Some(at) if at.elapsed() > GRACE && !killed => {
                    guard.group.kill();
                    killed = true;
                }
                _ => {}
            }
        }
        let Some(ended) = ended_at else { continue };
        // A hook may outlive git for a moment. What it changes then has to be seen.
        let alive = asked_at.is_some_and(|at| at.elapsed() < GRACE * 2) && guard.group.alive();
        if !alive && (!open || ended.elapsed() > LAST_WORDS) {
            break;
        }
    }
    let printed = summary.recv_timeout(LAST_WORDS).unwrap_or_default();
    Ok(status.map(|status| Ended { status, said, printed, too_long }))
}

/// Takes the text that is complete, and leaves the start of a character whose rest didn't come yet.
fn take_text(bytes: &mut Vec<u8>) -> String {
    let end = match std::str::from_utf8(bytes) {
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        _ => bytes.len(),
    };
    String::from_utf8_lossy(&bytes.drain(..end).collect::<Vec<_>>()).into_owned()
}

#[cfg(test)]
mod tests {
    use super::take_text;

    #[test]
    fn a_character_in_two_pieces_stays_whole() {
        let mut bytes = b"ok \xe2\x9c".to_vec();
        assert_eq!(take_text(&mut bytes), "ok ");
        bytes.push(0x93);
        assert_eq!(take_text(&mut bytes), "✓");
        bytes.extend(b"\xff!");
        assert_eq!(take_text(&mut bytes), "\u{fffd}!");
    }
}
