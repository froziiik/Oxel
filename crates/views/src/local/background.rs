//! Fetching by itself for clones that are open in a tab. It never asks for a password and leaves files alone.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use git::{QuietFetch, Repo};
use gpui_kit::{prelude::*, *};

use super::{BusyOp, LocalPage};
use crate::hub;

/// How often a page looks whether it's time.
const LOOK: Duration = Duration::from_secs(60);
/// Below this share of the battery nothing is fetched.
const ENOUGH: u8 = 50;

struct Last {
    at: Instant,
    /// A server wanted a password. Trying again waits until the user has fetched.
    asks: bool,
}

/// When each repository was fetched last. Several tabs and worktrees of one share an entry.
#[derive(Default)]
struct Fetches(HashMap<PathBuf, Last>);

impl Global for Fetches {}

/// Where the branches of remotes are kept, the same folder for all worktrees of a repository.
fn shared_dir(git_dir: &Path) -> PathBuf {
    match git_dir.parent() {
        Some(trees) if trees.file_name().is_some_and(|n| n == "worktrees") => trees.parent().unwrap_or(trees).into(),
        _ => git_dir.into(),
    }
}

/// `every` is in minutes, and 0 is never.
fn due(last: Option<(Duration, bool)>, every: u32) -> bool {
    let long_ago = |(since, asks): (Duration, bool)| !asks && since >= Duration::from_secs(u64::from(every) * 60);
    every > 0 && last.is_none_or(long_ago)
}

impl LocalPage {
    /// Looks once a minute, as long as the page is there.
    pub(super) fn fetch_by_itself(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK).await;
                let Ok(repo) = this.update(cx, |this, cx| this.start_quiet_fetch(cx)) else { return };
                let Some(repo) = repo else { continue };
                let work = cx.background_spawn(async move { sync::power::lasts(ENOUGH).then(|| repo.fetch_quietly()) });
                let done = work.await;
                if this.update(cx, |this, cx| this.fetched_quietly(done, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// The repository, if it's time and nothing else is at work in it.
    fn start_quiet_fetch(&mut self, cx: &mut Context<Self>) -> Option<Repo> {
        let every = hub(cx).read(cx).settings.git.fetch_every;
        let repo = self.repo.as_deref()?;
        if self.busy.is_some() || self.operation.is_some() || self.remotes.is_empty() {
            return None;
        }
        let known = &mut cx.default_global::<Fetches>().0;
        let key = shared_dir(repo.git_dir());
        let last = known.get(&key).map(|last| (last.at.elapsed(), last.asks));
        if !due(last, every) {
            return None;
        }
        // Noted before it begins, so that another tab doesn't do it too.
        known.insert(key, Last { at: Instant::now(), asks: false });
        Some(repo.clone())
    }

    fn fetched_quietly(&mut self, done: Option<git::Result<QuietFetch>>, cx: &mut Context<Self>) {
        // Failing is no news: there may be no network, and nobody asked. The page's watcher sees new commits.
        let Some(Ok(done)) = done else { return };
        if !done.fetched.is_empty() {
            self.refs.tags.forget_remote_tags();
        }
        self.needs_password = done.needs_you.clone();
        if done.fetched.is_empty() && !done.needs_you.is_empty() {
            self.note_fetch(true, cx);
        }
        cx.notify();
    }

    fn note_fetch(&self, asks: bool, cx: &mut Context<Self>) {
        let Some(repo) = &self.repo else { return };
        let key = shared_dir(repo.git_dir());
        cx.default_global::<Fetches>().0.insert(key, Last { at: Instant::now(), asks });
    }

    /// The user reached the server, so the wait starts anew.
    pub(super) fn reached_server(&mut self, op: &BusyOp, cx: &mut Context<Self>) {
        if matches!(op, BusyOp::Fetch | BusyOp::Pull) {
            self.refs.tags.forget_remote_tags();
            self.needs_password.clear();
            self.note_fetch(false, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use std::process::Command;

    use super::*;

    #[test]
    fn it_waits_its_time() {
        let minutes = |m: u64| Duration::from_secs(m * 60);
        assert!(due(None, 10));
        assert!(!due(None, 0), "switched off");
        assert!(!due(Some((minutes(9), false)), 10));
        assert!(due(Some((minutes(10), false)), 10));
        assert!(!due(Some((minutes(600), true)), 10), "it would need a password");
    }

    #[test]
    fn worktrees_share_their_fetches() {
        assert_eq!(shared_dir(Path::new("/a/.git")), Path::new("/a/.git"));
        assert_eq!(shared_dir(Path::new("/a/.git/worktrees/b")), Path::new("/a/.git"));
    }

    #[gpui_kit::test]
    async fn an_open_clone_is_fetched_after_a_while(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        crate::code::testing::install(dir.path(), cx);
        let run = |folder: &Path, args: &[&str]| {
            let who = ["-c", "user.name=Test", "-c", "user.email=test@oxel.dev", "-c", "commit.gpgsign=false"];
            let out = Command::new("git").current_dir(folder).args(who).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        let server = dir.path().join("server");
        std::fs::create_dir(&server).unwrap();
        run(&server, &["init", "-q", "-b", "main"]);
        run(&server, &["commit", "-q", "--allow-empty", "-m", "one"]);
        run(dir.path(), &["clone", "-q", "server", "clone"]);
        run(&server, &["commit", "-q", "--allow-empty", "-m", "two"]);
        let clone = dir.path().join("clone");
        let behind = || Repo::open(&clone).unwrap().head().unwrap().behind;

        let window = cx.add_window(|window, cx| LocalPage::new(clone.clone(), window, cx));
        cx.executor().allow_parking();
        let ready = |cx: &mut TestAppContext| {
            window.update(cx, |page, _, _| page.repo.is_some() && !page.remotes.is_empty()).unwrap()
        };
        for _ in 0..500 {
            cx.run_until_parked();
            if ready(cx) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(ready(cx));
        // The answer doesn't depend on the battery of the Mac that runs this.
        let fetch = window.update(cx, |page, _, cx| page.start_quiet_fetch(cx)).unwrap().expect("it's time");
        assert_eq!(behind(), 0);
        let done = fetch.fetch_quietly();
        window.update(cx, |page, _, cx| page.fetched_quietly(Some(done), cx)).unwrap();
        assert_eq!(behind(), 1);
        assert!(window.update(cx, |page, _, cx| page.start_quiet_fetch(cx)).unwrap().is_none(), "just done");
    }
}
