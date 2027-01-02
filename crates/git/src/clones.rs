use crate::remote::{Progress, Remote};
use crate::run::run_git;
use crate::{CloneOptions, GitError, Repo, Result};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher as NotifyWatcher};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

/// Active filesystem watcher. Stops watching when dropped.
pub struct Watcher {
    watcher: Option<RecommendedWatcher>,
    stop: Arc<AtomicBool>,
    /// `None` ends the thread.
    events: mpsc::Sender<Option<Vec<PathBuf>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// More changed files than this at once are taken for a real change without asking git.
const MANY: usize = 2000;

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.watcher.take();
        let _ = self.events.send(None);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Repo {
    /// Clones `url` into `dir` with progress reporting.
    pub fn clone(url: &str, dir: impl AsRef<Path>, progress: &mut dyn FnMut(Progress)) -> Result<Self> {
        Self::clone_with(url, dir, &CloneOptions::default(), progress)
    }

    /// Calls back after changes in the working tree or `.git`, at most every 200 ms. Says nothing
    /// about files git ignores, so a build doesn't count.
    pub fn watch(&self, callback: Box<dyn Fn() + Send + Sync>) -> Result<Watcher> {
        let (events, incoming) = mpsc::channel::<Option<Vec<PathBuf>>>();
        let sender = events.clone();
        // The system tells of files by their real names.
        let own = [self.git_dir().to_owned(), dunce::canonicalize(self.git_dir()).unwrap_or_default()];
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            // Linux also tells of files being opened. Looking at the change would then count as
            // the next change, without end.
            if let Ok(mut event) = res
                && !event.kind.is_access()
            {
                event.paths.retain(|p| !is_ignored_watch_path(p, &own));
                if !event.paths.is_empty() {
                    let _ = sender.send(Some(event.paths));
                }
            }
        })
        .map_err(|e| GitError::Gix(format!("watcher init failed: {e}")))?;

        watcher
            .watch(self.path(), RecursiveMode::Recursive)
            .map_err(|e| GitError::Gix(format!("watch workdir failed: {e}")))?;
        if !self.git_dir().starts_with(self.path()) {
            watcher
                .watch(self.git_dir(), RecursiveMode::Recursive)
                .map_err(|e| GitError::Gix(format!("watch git_dir failed: {e}")))?;
        }

        let repo = self.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let thread = std::thread::spawn(move || {
            while let Ok(Some(mut paths)) = incoming.recv() {
                let until = Instant::now() + Duration::from_millis(200);
                loop {
                    match incoming.recv_timeout(until.saturating_duration_since(Instant::now())) {
                        Ok(Some(more)) if paths.len() < MANY => paths.extend(more),
                        Ok(Some(_)) => {}
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                        Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
                if worker_stop.load(Ordering::Acquire) {
                    return;
                }
                if !repo.all_ignored(&mut paths) && !worker_stop.load(Ordering::Acquire) {
                    callback();
                }
            }
        });
        Ok(Watcher { watcher: Some(watcher), stop, events, thread: Some(thread) })
    }

    /// Whether git ignores all of these files. When in doubt, no.
    fn all_ignored(&self, paths: &mut Vec<PathBuf>) -> bool {
        paths.sort();
        paths.dedup();
        if paths.len() >= MANY || paths.iter().any(|p| p.components().any(|c| c.as_os_str() == ".git")) {
            return false;
        }
        let mut list = Vec::new();
        for path in paths.iter() {
            list.extend_from_slice(path.as_os_str().as_encoded_bytes());
            list.push(0);
        }
        let args = ["check-ignore", "-z", "--stdin"];
        let out = run_git(self.path(), args, Some(&list), &[], true, false);
        out.is_ok_and(|out| out.stdout.iter().filter(|b| **b == 0).count() == paths.len())
    }
}

/// Scans `roots` up to `max_depth` for git repositories without following symlinks.
/// Skips `node_modules`, `target`, `Library`, and hidden directories, and does not descend into repos.
pub fn find_clones(roots: &[PathBuf], max_depth: usize) -> Vec<(PathBuf, Vec<Remote>)> {
    let mut found = Vec::new();
    for root in roots {
        scan_dir(root, 0, max_depth, &mut found);
    }
    found
}

fn scan_dir(dir: &Path, depth: usize, max_depth: usize, found: &mut Vec<(PathBuf, Vec<Remote>)>) {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return;
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return;
    }

    if dir.join(".git").exists() {
        if let Ok(repo) = Repo::open(dir) {
            let remotes = repo.remotes().unwrap_or_default();
            found.push((dir.to_path_buf(), remotes));
        }
        return;
    }

    if depth >= max_depth {
        return;
    }

    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if should_skip_dir(&name_str) {
            continue;
        }
        let path = entry.path();
        if let Ok(m) = fs::symlink_metadata(&path)
            && m.is_dir()
            && !m.file_type().is_symlink()
        {
            scan_dir(&path, depth + 1, max_depth, found);
        }
    }
}

fn should_skip_dir(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "node_modules" | "target" | "Library")
}

/// What git and Oxel write for themselves in a git folder. `own` is the clone's, whose name can be anything.
fn is_ignored_watch_path(path: &Path, own: &[PathBuf]) -> bool {
    let root = own.iter().find(|dir| !dir.as_os_str().is_empty() && path.starts_with(dir)).cloned();
    // Another clone inside this one.
    let nested = || Some(path.ancestors().filter(|dir| dir.ends_with(".git")).last()?.to_owned());
    let Some(mut folder) = root.or_else(nested) else { return false };
    // Ignore git's own `.lock` files inside `.git`, without ignoring working-tree lockfiles like `Cargo.lock`.
    if path.extension().and_then(|e| e.to_str()) == Some("lock") {
        return true;
    }
    let Ok(inside) = path.strip_prefix(&folder) else { return false };
    let mut parts = inside.components().map(Component::as_os_str);
    // Linked working copies and submodules have a git folder of their own in it, and may be called `oxel` themselves.
    while let Some(part) = parts.next() {
        match part.to_str() {
            Some("objects" | "oxel") => return true,
            Some("worktrees") => {
                let Some(name) = parts.next() else { return false };
                folder.extend([part, name]);
            }
            Some("modules") => {
                folder.push(part);
                // The name of a submodule can have slashes.
                loop {
                    let Some(name) = parts.next() else { return false };
                    folder.push(name);
                    if folder.join("HEAD").is_file() {
                        break;
                    }
                }
            }
            _ => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_files_are_not_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let clone = dir.path().join("a");
        // Two submodules, one with a slash and a tricky name.
        for module in ["m", "libs/objects"] {
            let folder = clone.join(".git/modules").join(module);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("HEAD"), "").unwrap();
        }
        let ignored = |path: &str, own: &str| is_ignored_watch_path(&dir.path().join(path), &[dir.path().join(own)]);
        for path in [
            "a/.git/oxel/undo.json",
            "a/.git/worktrees/x/oxel/i",
            "a/.git/worktrees/logs/oxel/i",
            "a/.git/worktrees/oxel/oxel/i",
            "a/.git/modules/m/objects/1",
            "a/.git/modules/libs/objects/objects/1",
            "a/.git/index.lock",
            "a/nested/.git/objects/1",
        ] {
            assert!(ignored(path, "a/.git"), "{path}");
        }
        for path in [
            "a/Cargo.lock",
            "a/oxel/objects",
            "a/.git/refs/heads/oxel",
            "a/.git/refs/remotes/origin/oxel",
            "a/.git/logs/refs/oxel",
            "a/.git/worktrees/x/HEAD",
            "a/.git/worktrees/oxel/HEAD",
            "a/.git/worktrees/objects/index",
            "a/.git/modules/libs/objects/HEAD",
        ] {
            assert!(!ignored(path, "a/.git"), "{path}");
        }
        // A linked working copy of a bare repository.
        assert!(ignored("b.git/worktrees/wt/oxel/snap-index-1", "b.git/worktrees/wt"));
        assert!(!ignored("b.git/worktrees/wt/HEAD", "b.git/worktrees/wt"));
    }
}
