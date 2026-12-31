//! Finding the commit that broke something. Git keeps the state, so it is still there after a restart. What git doesn't
//! know, the changes that were stashed first, is in `.git/oxel/bisect.json`.

use crate::check_out::NO_HOOKS;
use crate::hooks::watch;
use crate::run::validate_name;
use crate::under_way::once;
use crate::{GitError, Operation, Repo, Result, Stop};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

const STASH: &str = "Before the bisect";
/// While it exists, git moves it from commit to commit and leaves the files alone.
const BISECT_HEAD: &str = "BISECT_HEAD";
const ELSEWHERE: &str = "This bisect was started without checking anything out. Go on in the terminal.";
const LEFT_OVER: &str = "Changed during the bisect";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Good,
    Bad,
    Skip,
}

/// A commit and its subject.
type Named = (String, String);

/// How far a bisect is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bisect {
    /// The checked out commit, and its subject.
    pub at: (String, String),
    /// The branch or commit that it ends on.
    pub start: String,
    /// What git calls the two sides: "good" and "bad", unless it was started in a terminal with other words.
    pub good: String,
    pub bad: String,
    /// How many commits can still be the one, and about how many answers that takes. `None` until both sides are known.
    pub left: Option<(usize, usize)>,
    /// The commit that broke it, and its subject.
    pub found: Option<(String, String)>,
    /// If only skipped commits are left, it is one of these.
    pub maybe: Vec<(String, String)>,
    /// Started in a terminal with `--no-checkout`: git goes from commit to commit and leaves the files alone. What is on
    /// disk says nothing about `at`, so it goes on in the terminal.
    pub elsewhere: bool,
    /// Changes wait in a stash until the end.
    pub stashed: bool,
    log: String,
}

impl Bisect {
    pub fn is_over(&self) -> bool {
        self.found.is_some() || !self.maybe.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BisectRun {
    /// `Bisect` says what was found.
    Over,
    Stopped,
}

/// What git doesn't remember about a bisect.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    stash: Option<String>,
    /// Where the branch was, in case that it is deleted meanwhile.
    tip: String,
    /// The start of git's log. If it differs, this belongs to an earlier bisect that was ended elsewhere.
    log: String,
}

struct BisectState {
    log: Vec<u8>,
    refs: Vec<(String, String)>,
    expected: Option<String>,
}

impl Repo {
    fn bisect_file(&self) -> Result<PathBuf> {
        Ok(self.oxel_dir()?.join("bisect.json"))
    }

    fn bisect_log(&self) -> String {
        fs::read_to_string(self.git_dir().join("BISECT_LOG")).unwrap_or_default()
    }

    fn bisect_kept(&self) -> Option<Kept> {
        let kept: Kept = serde_json::from_str(&fs::read_to_string(self.bisect_file().ok()?).ok()?).ok()?;
        self.bisect_log().starts_with(&kept.log).then_some(kept)
    }

    fn keep_bisect(&self, kept: &Kept) -> Result<()> {
        let text = serde_json::to_string(kept).map_err(|e| GitError::Gix(e.to_string()))?;
        Ok(crate::run::atomic_write(&self.bisect_file()?, text.as_bytes())?)
    }

    /// The bisect in progress. With the last answer in `known`, nothing is counted again if nothing changed.
    pub fn bisect(&self, known: Option<&Bisect>) -> Result<Option<Bisect>> {
        if self.operation()? != Some(Operation::Bisect) {
            return Ok(None);
        }
        let read = |name: &str| fs::read_to_string(self.git_dir().join(name)).unwrap_or_default().trim().to_owned();
        let log = self.bisect_log();
        let oid = self.head()?.oid.unwrap_or_default();
        if let Some(known) = known.filter(|k| k.log == log && k.at.0 == oid) {
            return Ok(Some(known.clone()));
        }
        let elsewhere = if self.is_asking()? { None } else { self.bisect_head()? };
        let (oid, elsewhere) = elsewhere.map_or((oid, false), |at| (at, true));
        let terms = read("BISECT_TERMS");
        let mut terms = terms.lines().map(str::to_owned);
        let bad = terms.next().unwrap_or_else(|| "bad".into());
        let good = terms.next().unwrap_or_else(|| "good".into());
        for term in [&bad, &good] {
            if !Self::valid_bisect_term(term) {
                return Err(GitError::InvalidInput(format!("Invalid bisect term: {term}")));
            }
        }
        let subject = self.git_read(["log", "-1", "--no-show-signature", "--format=%s", &oid, "--"])?.stdout_string();
        let (found, maybe) = ending(&log, &bad);
        let refs = self.git_read(["for-each-ref", "--format=%(refname)", "refs/bisect/"])?.stdout_string();
        let (bad_ref, good_refs) = (format!("refs/bisect/{bad}"), format!("refs/bisect/{good}-"));
        let goods: Vec<&str> = refs.lines().filter(|r| r.starts_with(&good_refs)).collect();
        let left = if refs.lines().any(|r| r == bad_ref) && !goods.is_empty() {
            let mut args = vec!["rev-list", "--bisect-vars", &bad_ref, "--not"];
            args.extend(goods);
            args.push("--");
            count(&self.git_read(args)?.stdout_string())
        } else {
            None
        };
        Ok(Some(Bisect {
            at: (oid, subject.trim_end().to_owned()),
            start: read("BISECT_START"),
            left,
            found,
            maybe,
            elsewhere,
            stashed: self.bisect_kept().is_some_and(|k| k.stash.is_some()),
            good,
            bad,
            log,
        }))
    }

    /// The newest commit of the checked out branch that is older than `time`, for "It worked last week".
    pub fn commit_before(&self, time: i64) -> Result<Option<String>> {
        let args = ["rev-list", "-1", "--first-parent", &format!("--before={time}"), "HEAD", "--"];
        let oid = self.git_read(args)?.stdout_string().trim().to_owned();
        Ok(Some(oid).filter(|o| !o.is_empty()))
    }

    /// Checks out a commit in the middle between the two. Changes are stashed first, and `bisect_end` brings them back.
    /// Files that git doesn't track stay, since one of them may be the test.
    pub fn bisect_start(&self, bad: &str, good: &str) -> Result<()> {
        let refuse = |why: String| Err(GitError::InvalidInput(why));
        if self.operation()?.is_some() {
            return refuse("Finish or abort what is in progress first.".into());
        }
        let commit = |name: &str| -> Result<String> {
            let name = self.branch_first(name)?;
            let out = self.git_read_raw(["rev-parse", "-q", "--verify", &format!("{name}^{{commit}}")])?;
            if !out.status.success() {
                return Err(GitError::InvalidInput(format!("There is no commit “{name}”.")));
            }
            Ok(out.stdout_string().trim().to_owned())
        };
        let (bad, good) = (commit(bad)?, commit(good)?);
        if bad == good {
            return refuse("Both are the same commit.".into());
        }
        let older = |a: &str, b: &str| -> Result<bool> {
            Ok(self.git_read_raw(["merge-base", "--is-ancestor", a, b])?.status.success())
        };
        if older(&bad, &good)? {
            return refuse("The commit that worked is newer than the one that doesn't. Swap them.".into());
        }
        let base = self.git_read_raw(["merge-base", &good, &bad])?.stdout_string().trim().to_owned();
        if base.is_empty() {
            return refuse("These two commits have no history in common.".into());
        }
        if let Some(file) = self.replaced_between(&base, &bad)? {
            return refuse(format!("{file} would be overwritten, and git doesn't know this file. Move it first."));
        }

        let head = self.head()?;
        let mut kept = Kept { stash: None, tip: head.oid.clone().unwrap_or_default(), log: String::new() };
        if self.status()?.files.iter().any(|f| f.conflicted) {
            return refuse("Resolve the conflicts first.".into());
        }
        let newest = || -> Result<Option<String>> { Ok(self.stashes()?.into_iter().next().map(|s| s.oid)) };
        let before = newest()?;
        self.stash(Some(STASH), false)?;
        kept.stash = newest()?.filter(|now| Some(now) != before.as_ref());
        let started = self.keep_bisect(&kept).and_then(|()| {
            self.start_between(&bad, &good)?;
            // Everything after this is added at the end.
            kept.log = self.bisect_log();
            self.keep_bisect(&kept)
        });
        if let Err(err) = started {
            // As if it had never begun.
            if self.operation()? == Some(Operation::Bisect) {
                self.bisect_end()?;
            } else if self.head()?.oid == head.oid {
                self.bring_back(&kept)?;
            } else {
                // The changes belong to where it began, not to this commit.
                let _ = fs::remove_file(self.bisect_file()?);
                if kept.stash.is_some() {
                    return Err(GitError::InvalidInput(format!("{err} Your changes are in the stash “{STASH}”.")));
                }
            }
            return Err(err);
        }
        Ok(())
    }

    /// After a failed `post-checkout` hook git forgets the bisect, but stays on the commit in the middle.
    fn start_between(&self, bad: &str, good: &str) -> Result<()> {
        let args = ["bisect", "start", bad, good, "--"];
        let before = self.head()?;
        let Err(err) = self.git_write(args) else { return Ok(()) };
        if self.operation()?.is_some() {
            return Err(err);
        }
        let now = self.head()?;
        if (&now.branch, &now.oid) != (&before.branch, &before.oid) {
            // The hook may have made a file that git ignores here and would replace on the way back.
            if let Some(file) = self.replaced_from_index(before.oid.as_deref().unwrap_or("HEAD"))?.first() {
                let to = before.branch.as_deref().or(before.oid.as_deref()).unwrap_or_default();
                return Err(GitError::InvalidInput(format!(
                    "The bisect didn’t begin, because a hook failed. {file} would be overwritten on the way back to {to}. \
                     Move it, then switch back."
                )));
            }
            let back = match (&before.branch, &before.oid) {
                (Some(branch), _) => vec!["switch", "-q", branch],
                (None, Some(oid)) => vec!["switch", "-q", "--detach", oid],
                (None, None) => return Err(err),
            };
            self.git_write([&NO_HOOKS[..], &back].concat())?;
        }
        // The hook had its turn for this commit. If it was something else, git fails again.
        self.git_write([&NO_HOOKS[..], &args].concat()).map(drop)
    }

    /// A file on disk that git doesn't track, ignored ones too, and that some commit after `base` up to `bad` replaces.
    fn replaced_between(&self, base: &str, bad: &str) -> Result<Option<String>> {
        let tree = self.git_read(["ls-tree", "-r", "-z", "--name-only", "--full-tree", bad])?.stdout_string();
        if let Some(file) = self.untracked_among(tree.split('\0'))?.into_iter().next() {
            return Ok(Some(file));
        }
        Ok(self.in_the_way_of(&format!("{base}..{bad}"))?.into_iter().next())
    }

    /// Answers for the commit `seen`, and checks out the next one. Refuses if another one is checked out by now.
    pub fn bisect_mark(&self, verdict: Verdict, seen: &str) -> Result<()> {
        let refuse = |why: &str| Err(GitError::InvalidInput(why.into()));
        let Some(now) = self.bisect(None)? else {
            return refuse("The bisect has ended.");
        };
        if now.elsewhere {
            return refuse(ELSEWHERE);
        }
        if now.at.0 != seen {
            return refuse("Another commit is checked out by now. Look at it again.");
        }
        if now.is_over() {
            return refuse("The bisect has its answer already.");
        }
        let word = match verdict {
            Verdict::Good => &now.good,
            Verdict::Bad => &now.bad,
            Verdict::Skip => "skip",
        };
        // Left by a crash in the middle of what follows. The answer is given again.
        self.stop_asking()?;
        let before = self.bisect_state()?;
        // Git doesn't say which commit comes next before it checks it out, and replaces ignored files on the way. With
        // this ref it only moves the ref, so that the files can be looked at first.
        let asking = self.asking_file()?;
        crate::run::atomic_write(&asking, self.bisect_log().as_bytes())?;
        if let Err(e) = self.git_write(["update-ref", BISECT_HEAD, seen]) {
            let _ = fs::remove_file(&asking);
            return Err(e);
        }
        let next = self.bisect_answer(word).and_then(|()| self.bisect_head());
        let gone = self.git_write(["update-ref", "-d", BISECT_HEAD]).and_then(|_| Ok(fs::remove_file(&asking)?));
        let moved = next.and_then(|next| {
            gone?;
            let Some(next) = next.filter(|next| next != seen) else { return Ok(()) };
            self.none_in_the_way(self.replaced_from_index(&next)?)?;
            self.check_out(&["checkout", "-q", &next, "--"], |head| head.oid.as_ref() == Some(&next))
        });
        if moved.is_err() {
            // Without the commit it would be an answer for nothing. It can be given again.
            self.bisect_put_back(&before)?;
        }
        moved
    }

    fn bisect_answer(&self, word: &str) -> Result<()> {
        match self.git_write(["bisect", word]) {
            Ok(_) => Ok(()),
            // Git also fails when only skipped commits are left, which is an answer too.
            Err(err) => match self.bisect(None)? {
                Some(b) if b.is_over() => Ok(()),
                _ => Err(err),
            },
        }
    }

    /// Rejects bisect terms that could inject flags or built-in `git bisect` subcommands.
    fn valid_bisect_term(term: &str) -> bool {
        !term.is_empty()
            && !term.starts_with('-')
            && !term.chars().any(|c| c.is_whitespace() || c == '\0' || c == '/' || c == ':')
            && !matches!(
                term,
                "help"
                    | "start"
                    | "terms"
                    | "skip"
                    | "next"
                    | "reset"
                    | "visualize"
                    | "view"
                    | "replay"
                    | "log"
                    | "run"
            )
    }

    /// Exists while `bisect_mark` lets git choose the next commit. In it is git's log from before.
    fn asking_file(&self) -> Result<PathBuf> {
        Ok(self.oxel_dir()?.join("bisect-asking"))
    }

    /// Whether `BISECT_HEAD` is Oxel's own, and not from a bisect that was started with `--no-checkout`.
    fn is_asking(&self) -> Result<bool> {
        let before = fs::read_to_string(self.asking_file()?).ok();
        Ok(before.is_some_and(|before| self.bisect_log().starts_with(&before)))
    }

    fn stop_asking(&self) -> Result<()> {
        if self.is_asking()? {
            self.git_write_raw(["update-ref", "-d", BISECT_HEAD])?;
        }
        match fs::remove_file(self.asking_file()?) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err.into()),
            _ => Ok(()),
        }
    }

    fn bisect_head(&self) -> Result<Option<String>> {
        let out = self.git_read_raw(["rev-parse", "-q", "--verify", BISECT_HEAD])?;
        Ok(out.status.success().then(|| out.stdout_string().trim().to_owned()))
    }

    fn bisect_refs(&self) -> Result<Vec<(String, String)>> {
        let refs = self.git_read(["for-each-ref", "--format=%(refname) %(objectname)", "refs/bisect/"])?;
        let refs = refs.stdout_string();
        Ok(refs.lines().filter_map(|l| l.split_once(' ')).map(|(a, b)| (a.to_owned(), b.to_owned())).collect())
    }

    /// What an answer changes: git's log, its refs, and the commit that it expects to be checked out.
    fn bisect_state(&self) -> Result<BisectState> {
        let expected = self.git_read_raw(["rev-parse", "-q", "--verify", "BISECT_EXPECTED_REV"])?;
        Ok(BisectState {
            log: fs::read(self.git_dir().join("BISECT_LOG"))?,
            refs: self.bisect_refs()?,
            expected: expected.status.success().then(|| expected.stdout_string().trim().to_owned()),
        })
    }

    fn bisect_put_back(&self, before: &BisectState) -> Result<()> {
        for (name, _) in self.bisect_refs()?.iter().filter(|(name, _)| before.refs.iter().all(|(b, _)| b != name)) {
            self.git_write(["update-ref", "-d", name])?;
        }
        let expected = before.expected.iter().map(|oid| ("BISECT_EXPECTED_REV", oid));
        for (name, oid) in before.refs.iter().map(|(name, oid)| (&name[..], oid)).chain(expected) {
            self.git_write(["update-ref", name, oid])?;
        }
        Ok(crate::run::atomic_write(&self.git_dir().join("BISECT_LOG"), &before.log)?)
    }

    /// Lets a command answer until the commit is found, as `git bisect run` does: 0 is good, 125 skips, anything else up
    /// to 127 is bad. It isn't git's own loop, so a quit or a Stop leaves the clone on the commit it is at.
    pub fn bisect_run(&self, command: &str, stop: &Stop, output: &mut dyn FnMut(&str)) -> Result<BisectRun> {
        if command.trim().is_empty() {
            return Err(GitError::InvalidInput("Write a command first.".into()));
        }
        loop {
            let Some(now) = self.bisect(None)? else {
                return Err(GitError::InvalidInput("The bisect has ended.".into()));
            };
            if now.is_over() {
                return Ok(BisectRun::Over);
            }
            if now.elsewhere {
                return Err(GitError::InvalidInput(ELSEWHERE.into()));
            }
            let (oid, subject) = &now.at;
            output(&format!("▸ {} {subject}\n", &oid[..oid.len().min(7)]));
            // The user's shell, because an app has no `PATH` of a terminal. Its output goes where it is read at once.
            let shell = crate::shell::login()?;
            let run = if cfg!(windows) {
                // A shell around it would lose a crash: Windows gives its number in the upper byte, and the shell reads
                // the lower one, which is 0 and means "good".
                let mut run = crate::run::quiet(shell);
                run.args(["-l", "-c", r#"exec 1>&2; eval "$1""#, "sh"]).arg(command).current_dir(self.path());
                run
            } else {
                let mut run = crate::run::quiet(crate::shell::sh()?);
                run.args(["-c", r#"exec "$0" -l -c "$1" 1>&2"#]).arg(shell).arg(command).current_dir(self.path());
                run
            };
            let ended = watch(run, None, None, stop, output)?;
            if stop.is_asked() {
                return Ok(BisectRun::Stopped);
            }
            let failed = |what: String, said: String| Err(GitError::Program { what, said });
            let Some(ended) = ended else { return Ok(BisectRun::Stopped) };
            let (verdict, word) = match ended.status.code() {
                Some(0) => (Verdict::Good, &now.good),
                Some(125) => (Verdict::Skip, &"skipped".to_owned()),
                // The shell's own answers. Taken as "bad", they would blame a commit for a typing mistake.
                Some(126 | 127) => return failed("Starting the command".into(), ended.said),
                Some(1..=127) => (Verdict::Bad, &now.bad),
                _ => return failed("The command crashed, so it gave no answer. It".into(), ended.said),
            };
            output(&format!("{word}\n\n"));
            self.bisect_mark(verdict, oid)?;
        }
    }

    /// Ends it, found or not: checks out the branch as it was before, and brings the stashed changes back.
    pub fn bisect_end(&self) -> Result<()> {
        if self.operation()? != Some(Operation::Bisect) {
            return Err(GitError::InvalidInput("The bisect has ended.".into()));
        }
        let kept = self.bisect_kept().unwrap_or_default();
        self.stop_asking()?;
        if self.bisect_head()?.is_some() {
            // It never touched the files, so there is nothing to put back.
            self.git_write(["bisect", "reset"])?;
            return self.bring_back(&kept);
        }
        let start = fs::read_to_string(self.git_dir().join("BISECT_START")).unwrap_or_default().trim().to_owned();
        let there = |name: &str| -> Result<Option<String>> {
            if name.is_empty() {
                return Ok(None);
            }
            validate_name(name, "branch")?;
            let out = self.git_read_raw(["rev-parse", "-q", "--verify", &format!("{name}^{{commit}}")])?;
            Ok(out.status.success().then(|| out.stdout_string().trim().to_owned()))
        };
        // A branch named like a tag is still the branch.
        let to = match there(&format!("refs/heads/{start}"))? {
            Some(oid) => Some(oid),
            None => there(&start)?,
        };
        let gone = to.is_none();
        let to = to.unwrap_or_else(|| kept.tip.clone());
        let now = self.head()?.oid.unwrap_or_default();
        if !to.is_empty() {
            let mut files = self.in_the_way(&now, &to)?;
            if let Some(stash) = kept.stash.as_ref().filter(|oid| self.stash_selector(oid).is_ok()) {
                files.extend(self.replaced_by_stash(stash)?);
            }
            self.none_in_the_way(once(files))?;
        }
        // A test may have changed files. They would stop the way back, or mix with the changes from before.
        if self
            .status()?
            .files
            .iter()
            .any(|f| f.staged.is_some() || f.unstaged.is_some_and(|k| k != crate::Kind::Untracked))
        {
            self.stash(Some(LEFT_OVER), false)?;
        }
        let mut reset = vec!["bisect", "reset"];
        if gone && !to.is_empty() {
            reset.push(&to);
        }
        if let Err(err) = self.git_write(&reset) {
            // After a failed `post-checkout` hook the branch is back, but git still has the bisect.
            if to.is_empty() || self.head()?.oid.as_ref() != Some(&to) {
                return Err(err);
            }
            self.git_write([&NO_HOOKS[..], &reset].concat())?;
        }
        self.bring_back(&kept)
    }

    fn bring_back(&self, kept: &Kept) -> Result<()> {
        let _ = fs::remove_file(self.bisect_file()?);
        let Some(oid) = &kept.stash else { return Ok(()) };
        // Somebody may have applied it by hand.
        let Ok(stash) = self.stash_selector(oid) else { return Ok(()) };
        self.git_write(["stash", "pop", "--index", &stash]).map(|_| ()).map_err(|err| GitError::Program {
            what: format!("The branch is back, but bringing your changes back from the stash “{STASH}”"),
            said: err.to_string(),
        })
    }
}

/// What the end of git's log says: the commit, or the skipped ones that it can be. Newer versions of git (seen in 2.56)
/// put the word in quotes: `# first 'bad' commit`.
fn ending(log: &str, bad: &str) -> (Option<Named>, Vec<Named>) {
    let (mut found, mut maybe) = (None, vec![]);
    let forms = |start: &str| [format!("# {start} {bad} commit: ["), format!("# {start} '{bad}' commit: [")];
    let (first, possible) = (forms("first"), forms("possible first"));
    let after = |line: &str, forms: &[String; 2]| forms.iter().find_map(|f| line.strip_prefix(f)).map(str::to_owned);
    let commit = |text: &str| text.split_once("] ").map(|(oid, subject)| (oid.to_owned(), subject.to_owned()));
    for line in log.lines() {
        if let Some(rest) = after(line, &first) {
            found = commit(&rest);
        } else if let Some(rest) = after(line, &possible) {
            maybe.extend(commit(&rest));
        } else if line.starts_with("git bisect ") {
            (found, maybe) = (None, vec![]);
        }
    }
    (found, maybe)
}

/// Reads `git rev-list --bisect-vars`.
fn count(vars: &str) -> Option<(usize, usize)> {
    let value = |name: &str| vars.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix('=')?.trim().parse().ok());
    Some((value("bisect_all")?, value("bisect_steps")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_of_the_log_says_what_was_found() {
        let log = "# bad: [b] two\n# good: [a] one\ngit bisect start 'b' 'a'\n# first bad commit: [b] two] x\n";
        assert_eq!(ending(log, "bad").0, Some(("b".into(), "two] x".into())));
        assert_eq!(ending(log, "new"), (None, vec![]));
        let more = format!(
            "{log}git bisect skip c\n# only skipped commits left to test\n# possible first bad commit: [c] three\n"
        );
        assert_eq!(ending(&more, "bad"), (None, vec![("c".into(), "three".into())]));
        let quoted = |log: &str| log.replace("first bad commit", "first 'bad' commit");
        assert_eq!(ending(&quoted(log), "bad"), ending(log, "bad"));
        assert_eq!(ending(&quoted(&more), "bad"), ending(&more, "bad"));
        assert_eq!(ending(&quoted(log), "new"), (None, vec![]));
    }

    #[test]
    fn the_count_is_read() {
        let vars = "bisect_rev='abc'\nbisect_nr=49\nbisect_good=49\nbisect_bad=49\nbisect_all=99\nbisect_steps=6\n";
        assert_eq!(count(vars), Some((99, 6)));
        assert_eq!(count(""), None);
    }
}
