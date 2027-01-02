//! Searching the files of a clone, with `git grep`. Results come as git finds them.

use std::{
    io::{BufRead, BufReader, Read},
    ops::Range,
    path::PathBuf,
    process::{Child, ChildStdout, Stdio},
    sync::{Arc, Mutex},
};

use crate::{
    GitError, Repo, Result,
    process_group::Group,
    run::{base_command, validate_name},
};

/// What to look for, and where.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Search {
    pub text: String,
    /// `text` is a regular expression, as Perl writes them.
    pub regex: bool,
    /// Upper and lower case are different letters.
    pub case: bool,
    /// Only whole words.
    pub words: bool,
    /// A branch, tag or commit. `None` searches the files as they are on disk, new ones included.
    pub rev: Option<String>,
    /// Patterns of git for the files to look at, such as `*.rs`. A file has to fit one of them. None means all files.
    pub paths: Vec<String>,
    /// The same for files to leave out.
    pub without: Vec<String>,
    /// So many lines before and after each match.
    pub context: usize,
}

/// A line of a file, with a match in it or near one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundLine {
    pub path: String,
    /// Counted from 1.
    pub line: usize,
    pub text: String,
    /// The bytes of `text` that match. Empty for a line that's only there for context.
    pub hits: Vec<Range<usize>>,
}

/// Lines longer than this are cut around their first match.
const LONGEST: usize = 400;
/// Bigger files on disk are left out. Git reads them all the same.
const BIG_FILE: u64 = 5 << 20;
/// A color that no file has around its words, so matches can be told from the text.
const MARK: &str = "\x1b[38;2;1;2;3m";
const END: &str = "\x1b[m";
/// Text on screen has no tab stops.
const TAB: &str = "    ";

/// Git with the programs it starts. Git for Windows is one that only starts the real git, which would go on alone.
struct Running {
    child: Child,
    group: Group,
}

impl std::fmt::Debug for Running {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Running").field(&self.child.id()).finish()
    }
}

impl Running {
    fn end(&mut self) {
        // Once it is over and waited for, its number may belong to another program.
        if matches!(self.child.try_wait(), Ok(None)) {
            self.group.kill();
            let _ = self.child.wait();
        }
    }
}

/// Stops a search from another thread. Dropping it stops the search as well.
#[derive(Debug)]
pub struct StopSearch(Arc<Mutex<Running>>);

impl StopSearch {
    pub fn stop(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).end();
    }
}

impl Drop for StopSearch {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The lines found so far. Reading the next one waits for git.
pub struct FoundLines {
    running: Arc<Mutex<Running>>,
    out: Option<BufReader<ChildStdout>>,
    stderr: Option<std::thread::JoinHandle<String>>,
    prefix: String,
    line: Vec<u8>,
    /// Where the files are, if those on disk are searched.
    disk: Option<PathBuf>,
    /// The file of the last line, and whether it's too big.
    last: (String, bool),
}

impl Iterator for FoundLines {
    type Item = FoundLine;

    fn next(&mut self) -> Option<FoundLine> {
        loop {
            self.line.clear();
            let out = self.out.as_mut()?;
            if out.read_until(b'\n', &mut self.line).ok()? == 0 {
                return None;
            }
            let Some(found) = parse(&String::from_utf8_lossy(&self.line), &self.prefix) else { continue };
            if self.last.0 != found.path {
                let file = self.disk.as_ref().and_then(|disk| disk.join(&found.path).metadata().ok());
                self.last = (found.path.clone(), file.is_some_and(|file| file.len() > BIG_FILE));
            }
            if !self.last.1 {
                return Some(found);
            }
        }
    }
}

impl FoundLines {
    /// What git complained about once all lines are read, such as a wrong regular expression.
    pub fn problem(mut self) -> Option<GitError> {
        // Git waits forever for someone to read what is left.
        self.out.take();
        let status = self.running.lock().ok()?.child.wait().ok()?;
        let stderr = self.stderr.take().and_then(|h| h.join().ok()).unwrap_or_default();
        // 1 means nothing was found, and no code that something stopped it.
        let failed = status.code().is_some_and(|code| code > 1);
        let says = stderr.trim().trim_start_matches("fatal: ").to_string();
        failed.then_some(GitError::InvalidInput(says))
    }
}

impl Drop for FoundLines {
    fn drop(&mut self) {
        self.out.take();
        if let Ok(mut running) = self.running.lock() {
            running.end();
        }
        if let Some(handle) = self.stderr.take() {
            let _ = handle.join();
        }
    }
}

fn parse(line: &str, prefix: &str) -> Option<FoundLine> {
    // `--` between two places of a file has no parts.
    let mut parts = line.splitn(3, '\0');
    let (path, number, text) = (parts.next()?, parts.next()?, parts.next()?);
    let path = path.strip_prefix(prefix).unwrap_or(path);
    let mut rest = text.trim_end_matches(['\n', '\r']);
    let (mut text, mut hits) = (String::with_capacity(rest.len()), vec![]);
    while let Some((before, after)) = rest.split_once(MARK) {
        text.push_str(&before.replace('\t', TAB));
        let (hit, after) = after.split_once(END).unwrap_or((after, ""));
        let hit = hit.replace('\t', TAB);
        hits.push(text.len()..text.len() + hit.len());
        text.push_str(&hit);
        rest = after;
    }
    text.push_str(&rest.replace('\t', TAB));
    let (text, hits) = cut(text, hits);
    Some(FoundLine { path: path.into(), line: number.parse().ok()?, text, hits })
}

/// Keeps a part of a long line, with its first match.
fn cut(text: String, hits: Vec<Range<usize>>) -> (String, Vec<Range<usize>>) {
    if text.len() <= LONGEST {
        return (text, hits);
    }
    let first = hits.first().map_or(0, |hit| hit.start);
    let from = text.floor_char_boundary(if first > LONGEST / 2 { first - LONGEST / 4 } else { 0 });
    let to = text.floor_char_boundary((from + LONGEST).min(text.len()));
    let inside = hits.into_iter().filter(|hit| hit.start < to).map(|hit| hit.start - from..hit.end.min(to) - from);
    (text[from..to].to_string(), inside.collect())
}

impl Repo {
    /// Starts looking. The lines come in the order of the files' names.
    pub fn search(&self, search: &Search) -> Result<(FoundLines, StopSearch)> {
        if search.text.is_empty() {
            return Err(GitError::InvalidInput("nothing to search for".into()));
        }
        let mut cmd = base_command(self.path(), true);
        cmd.args(["-c", "color.grep.match=#010203"]);
        for part in ["filename", "linenumber", "separator", "column", "selected", "context", "function"] {
            cmd.args(["-c", &format!("color.grep.{part}=normal")]);
        }
        // `--full-name` with paths from the top, whatever the user has set.
        cmd.args(["-c", "grep.column=false", "-c", "grep.fullName=true", "-c", "submodule.recurse=false"]);
        cmd.args(["grep", "--color=always", "-z", "-n", "-I", if search.regex { "-P" } else { "-F" }]);
        if !search.case {
            cmd.arg("-i");
        }
        if search.words {
            cmd.arg("-w");
        }
        if search.context > 0 {
            cmd.arg(format!("-C{}", search.context));
        }
        if search.rev.is_none() {
            cmd.arg("--untracked");
        }
        cmd.args(["-e", &search.text]);
        let mut prefix = String::new();
        if let Some(rev) = &search.rev {
            validate_name(rev, "revision")?;
            cmd.arg(rev);
            prefix = format!("{rev}:");
        }
        cmd.arg("--").args(&search.paths);
        cmd.args(search.without.iter().map(|path| format!(":(exclude){path}")));
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let (mut child, group) = Group::spawn(&mut cmd)?;
        let out = child.stdout.take().ok_or_else(|| GitError::InvalidInput("git has no output".into()))?;
        let stderr_pipe = child.stderr.take();
        let stderr = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut pipe) = stderr_pipe {
                let _ = pipe.by_ref().take(256 << 10).read_to_end(&mut buf);
                let _ = std::io::copy(&mut pipe, &mut std::io::sink());
            }
            String::from_utf8_lossy(&buf).into_owned()
        });
        let running = Arc::new(Mutex::new(Running { child, group }));
        let lines = FoundLines {
            running: running.clone(),
            out: BufReader::new(out).into(),
            stderr: Some(stderr),
            prefix,
            line: vec![],
            disk: search.rev.is_none().then(|| self.path().to_path_buf()),
            last: Default::default(),
        };
        Ok((lines, StopSearch(running)))
    }
}

#[cfg(test)]
mod tests;
