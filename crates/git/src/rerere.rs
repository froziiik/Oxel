//! Git's memory of how conflicts were solved (`rerere`), for this clone only.
//!
//! `rerere.autoupdate` stays off for a memory that Oxel switched on: a solution that git fills in is to be looked at,
//! so its file stays marked as conflicted.

use crate::{GitError, Repo, Result};
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::time::UNIX_EPOCH;

/// Of a file with a remembered conflict.
const MOST_READ: usize = 1 << 20;
/// Lines around what differs, and at most.
const AROUND: usize = 3;
const MOST_LINES: usize = 200;

/// A conflict that git has seen. Git doesn't note in which file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remembered {
    pub id: String,
    /// When it was solved, or seen if it wasn't.
    pub time: i64,
    /// The place in the file with the conflict in it, and as it was solved. `None` if it was given up.
    pub conflict: String,
    pub solution: Option<String>,
}

impl Repo {
    /// Whether git remembers solutions here, wherever that is set.
    pub fn remembers_conflicts(&self) -> Result<bool> {
        let set = self.git_read_raw(["config", "--type=bool", "--get", "rerere.enabled"])?;
        match set.stdout_string().trim() {
            "true" => Ok(true),
            "false" => Ok(false),
            // Unset, git goes by its folder.
            _ => Ok(self.memory()?.is_dir()),
        }
    }

    /// Only for this clone. A conflict that is open right now is remembered too.
    pub fn remember_conflicts(&self, on: bool) -> Result<()> {
        if on {
            let auto = self.git_read_raw(["config", "--type=bool", "--get", "rerere.autoupdate"])?;
            if auto.stdout_string().trim() == "true" {
                self.git_write(["config", "--local", "rerere.autoupdate", "false"])?;
                let still = self.git_read_raw(["config", "--type=bool", "--get", "rerere.autoupdate"])?;
                if still.stdout_string().trim() == "true" {
                    let why = "This worktree has rerere.autoupdate on, which takes solutions without asking. \
                               Switch that off first";
                    return Err(GitError::InvalidInput(why.into()));
                }
            }
        }
        // Not unset to switch it off, because the folder alone switches it on.
        self.git_write(["config", "--local", "rerere.enabled", if on { "true" } else { "false" }])?;
        if on && !self.conflicts()?.is_empty() {
            self.git_write(["rerere"])?;
        }
        Ok(())
    }

    /// Newest first.
    pub fn remembered_conflicts(&self) -> Result<Vec<Remembered>> {
        let Ok(entries) = fs::read_dir(self.memory()?) else { return Ok(vec![]) };
        let mut all = Vec::new();
        for entry in entries.flatten() {
            let Some(id) = entry.file_name().to_str().filter(|id| is_id(id)).map(str::to_owned) else { continue };
            let Ok(files) = fs::read_dir(entry.path()) else { continue };
            // The same lines in other surroundings are kept as `preimage.1` and so on.
            for file in files.flatten() {
                let name = file.file_name();
                let Some(which) = name.to_str().and_then(|name| name.strip_prefix("preimage")) else { continue };
                if !is_variant(which) {
                    continue;
                }
                let read = |name: &str| {
                    let bytes = fs::read(entry.path().join(format!("{name}{which}"))).ok()?;
                    Some(String::from_utf8_lossy(&bytes[..bytes.len().min(MOST_READ)]).into_owned())
                };
                let Some(conflict) = read("preimage") else { continue };
                let solution = read("postimage");
                let dated = if solution.is_some() { "postimage" } else { "preimage" };
                let time = fs::metadata(entry.path().join(format!("{dated}{which}"))).and_then(|m| m.modified()).ok();
                let time = time.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
                let (conflict, solution) = place(&conflict, solution.as_deref());
                all.push(Remembered { id: format!("{id}{which}"), time, conflict, solution });
            }
        }
        all.sort_by(|a, b| b.time.cmp(&a.time).then_with(|| a.id.cmp(&b.id)));
        Ok(all)
    }

    /// Forgets these for good. Refuses while one belongs to a conflict that is open, because git still writes there.
    pub fn forget_conflicts(&self, ids: &[String]) -> Result<()> {
        if let Some(odd) = ids.iter().find(|id| !is_id(split(id).0) || !is_variant(split(id).1)) {
            return Err(GitError::InvalidInput(format!("not a remembered conflict: {odd}")));
        }
        // Every working copy of the clone has conflicts of its own, and one memory for all.
        let common = self.common_dir()?;
        let others = fs::read_dir(common.join("worktrees")).into_iter().flatten().flatten().map(|entry| entry.path());
        let mut open = String::new();
        for dir in others.chain([common.clone(), self.git_dir().to_owned()]) {
            open.push_str(&String::from_utf8_lossy(&fs::read(dir.join("MERGE_RR")).unwrap_or_default()));
            open.push('\0');
        }
        // `ID TAB PATH NUL`, the ID with a number behind it if there are several.
        let open: HashSet<&str> = open.split('\0').filter_map(|e| e.split(['\t', '.']).next()).collect();
        if ids.iter().any(|id| open.contains(split(id).0)) {
            return Err(GitError::InvalidInput("Finish or abort the conflict that is open first".into()));
        }
        let memory = self.memory()?;
        for id in ids {
            let (id, which) = split(id);
            let path = memory.join(id);
            if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir()) {
                continue;
            }
            for name in ["preimage", "postimage", "thisimage"] {
                match fs::remove_file(path.join(format!("{name}{which}"))) {
                    Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err.into()),
                    _ => {}
                }
            }
            // Only if nothing else is in it.
            let _ = fs::remove_dir(&path);
        }
        Ok(())
    }

    /// Conflicted files that git filled in from memory and that nobody has marked as resolved yet.
    pub fn solved_from_memory(&self) -> Result<Vec<String>> {
        // Without this file, git didn't look into its memory for this conflict.
        if !self.git_dir().join("MERGE_RR").is_file() || !self.remembers_conflicts()? {
            return Ok(vec![]);
        }
        let conflicts = self.conflicts()?;
        if conflicts.is_empty() {
            return Ok(vec![]);
        }
        let left = self.git_read(["rerere", "remaining"])?.stdout_string();
        let left: HashSet<&str> = left.lines().collect();
        Ok(conflicts
            .into_iter()
            .filter(|c| c.ours.is_some() && c.theirs.is_some() && !left.contains(c.path.as_str()))
            .map(|c| c.path)
            .filter(|path| {
                fs::read(self.path().join(path))
                    .is_ok_and(|text| !text.split(|b| *b == b'\n').any(|line| line.starts_with(b"<<<<<<<")))
            })
            .collect())
    }

    /// What such a file has now, compared with our side of the conflict: the lines of a diff.
    pub fn filled_in(&self, path: &str) -> Result<String> {
        let file = format!(":(top,literal){path}");
        let args = ["diff", "--no-color", "--no-ext-diff", "--no-textconv", "--text", "--ours", "--", &file];
        let diff = self.git_read(args)?.stdout_string();
        Ok(diff.find("\n@@").map(|at| diff[at + 1..].to_owned()).unwrap_or_default())
    }

    /// Marks a file that git filled in as resolved, as it is on disk.
    pub fn accept_solution(&self, path: &str) -> Result<()> {
        if !self.solved_from_memory()?.iter().any(|p| p == path) {
            return Err(GitError::NotFound(format!("a remembered solution in {path}")));
        }
        self.git_write(["add", "--", &format!(":(top,literal){path}")])?;
        Ok(())
    }

    /// Forgets the solution that git filled into this file, and puts the conflict back. Keeps a snapshot, since the
    /// file may have been edited after that.
    pub fn forget_solution(&self, path: &str) -> Result<()> {
        if !self.solved_from_memory()?.iter().any(|p| p == path) {
            return Err(GitError::NotFound(format!("a remembered solution in {path}")));
        }
        let file = format!(":(top,literal){path}");
        self.take_snapshot("before forgetting a solution")?;
        let forgot = self.git_write(["rerere", "forget", "--", &file])?;
        self.write_files(&["checkout", "--conflict=merge", "--", &file])?;
        // Git looks for the lines as it stores them, and finds nothing if the files on disk end their lines with CRLF.
        if forgot.stderr_string().contains("no remembered resolution") {
            self.forget_solution_on_disk(path)?;
        }
        Ok(())
    }

    /// Does what `rerere forget` does, from the conflict as it is in the file.
    fn forget_solution_on_disk(&self, path: &str) -> Result<()> {
        let conflict = sides(&fs::read(self.path().join(path))?);
        let mut found = false;
        for entry in fs::read_dir(self.memory()?)?.flatten() {
            if conflict.is_empty() || !entry.file_name().to_str().is_some_and(is_id) {
                continue;
            }
            let dir = entry.path();
            let names = fs::read_dir(&dir)?.flatten().filter_map(|file| file.file_name().into_string().ok());
            let names: Vec<String> = names.collect();
            // The file as git last saw it with this conflict.
            let Some(now) = names.iter().find(|name| name.strip_prefix("thisimage").is_some_and(is_variant)) else {
                continue;
            };
            for which in names.iter().filter_map(|name| name.strip_prefix("postimage")).filter(|w| is_variant(w)) {
                let (before, solution) = (dir.join(format!("preimage{which}")), dir.join(format!("postimage{which}")));
                if !fs::read(&before).is_ok_and(|text| sides(&text) == conflict) {
                    continue;
                }
                // The same lines may have been solved another way in other surroundings. Only what fits here goes.
                let mut args: Vec<OsString> = ["merge-file", "-p", "--quiet"].map(OsString::from).into();
                args.extend([dir.join(now), before, solution.clone()].map(OsString::from));
                if self.git_read_raw(args)?.status.success() {
                    fs::remove_file(solution)?;
                    found = true;
                }
            }
        }
        if !found {
            return Err(GitError::NotFound(format!("the remembered solution of {path}")));
        }
        // Now git waits for a new solution of this file.
        self.git_write(["rerere"])?;
        Ok(())
    }

    fn memory(&self) -> Result<PathBuf> {
        Ok(self.common_dir()?.join("rr-cache"))
    }
}

/// Both sides of each conflict in a file, in the order in which git remembers them.
fn sides(text: &[u8]) -> Vec<[Vec<u8>; 2]> {
    let (mut all, mut open) = (Vec::new(), None::<(usize, [Vec<u8>; 2])>);
    for line in text.split_inclusive(|b| *b == b'\n') {
        let is =
            |mark: &[u8]| line.strip_prefix(mark).is_some_and(|rest| rest.first().is_none_or(u8::is_ascii_whitespace));
        match &mut open {
            _ if is(b"<<<<<<<") => open = Some((0, Default::default())),
            Some((side @ 0, _)) if is(b"=======") => *side = 1,
            Some((1, both)) if is(b">>>>>>>") => {
                both.sort();
                all.push(std::mem::take(both));
                open = None;
            }
            Some((side, both)) => both[*side].extend_from_slice(line),
            None => {}
        }
    }
    all
}

/// Only the lines that matter, with a few around them.
fn place(conflict: &str, solution: Option<&str>) -> (String, Option<String>) {
    let before: Vec<&str> = conflict.lines().collect();
    let first = before.iter().position(|l| l.starts_with("<<<<<<<")).unwrap_or(0);
    let last = before.iter().rposition(|l| l.starts_with(">>>>>>>")).map_or(before.len(), |i| i + 1);
    let part = |lines: &[&str], from: usize, to: usize| {
        let (from, to) = (from.saturating_sub(AROUND), (to + AROUND).min(lines.len()));
        let mut text: String = lines[from..to].iter().take(MOST_LINES).flat_map(|l| [l, "\n"]).collect();
        if to - from > MOST_LINES {
            text.push_str("…\n");
        }
        text
    };
    let solution = solution.map(|solution| {
        let after: Vec<&str> = solution.lines().collect();
        // What is behind the last conflict is the same in both, unless more was changed.
        let to = after.len().saturating_sub(before.len() - last).max(first.min(after.len()));
        part(&after, first.min(after.len()), to)
    });
    (part(&before, first, last), solution)
}

/// `.1` of `ID.1`, or nothing.
fn split(id: &str) -> (&str, &str) {
    id.split_at(id.find('.').unwrap_or(id.len()))
}

fn is_variant(which: &str) -> bool {
    which.is_empty()
        || which
            .strip_prefix('.')
            .is_some_and(|n| !n.is_empty() && n.len() < 10 && n.bytes().all(|b| b.is_ascii_digit()))
}

fn is_id(name: &str) -> bool {
    matches!(name.len(), 40 | 64) && name.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_place_of_the_conflict_shows() {
        let around = |middle: &str| {
            let lines = |from: usize| (from..from + 50).map(|i| format!("{i}\n")).collect::<String>();
            format!("{}{middle}{}", lines(0), lines(100))
        };
        let conflict = around("<<<<<<<\na\n=======\nb\n>>>>>>>\n");
        let (shown, solved) = place(&conflict, Some(&around("ab\n")));
        assert_eq!(shown, "47\n48\n49\n<<<<<<<\na\n=======\nb\n>>>>>>>\n100\n101\n102\n");
        assert_eq!(solved.unwrap(), "47\n48\n49\nab\n100\n101\n102\n");
        let (_, solved) = place(&conflict, Some(&around("")));
        assert_eq!(solved.unwrap(), "47\n48\n49\n100\n101\n102\n");
        assert_eq!(place(&conflict, Some("")).1.unwrap(), "");
        assert_eq!(place("", None), (String::new(), None));
        let long = "x\n".repeat(1000);
        assert_eq!(place(&around(&long), None).0.lines().count(), MOST_LINES + 1);
    }
}
