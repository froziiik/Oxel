//! What a clone takes on the disk, tidying it up, and commits that nothing names any more.

use crate::hooks::{Ended, watch};
use crate::run::{base_command, classify_error};
use crate::{GitError, Repo, Result, Stop};

/// How long git waits before it lets go of something, unless a clone or the Mac says otherwise. A shorter time from the
/// settings doesn't count here: Undo and bringing back lost commits live from this.
const WAITS: [(&str, &str, i64); 4] = [
    ("gc.pruneExpire", "2.weeks.ago", 14),
    ("gc.reflogExpire", "90.days.ago", 90),
    ("gc.reflogExpireUnreachable", "30.days.ago", 30),
    ("gc.worktreePruneExpire", "3.months.ago", 90),
];
const DAY: i64 = 24 * 60 * 60;

/// What git keeps in `.git/objects`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Space {
    /// Objects in files of their own.
    pub loose: u64,
    pub packed: u64,
    pub packs: u64,
    /// Files that git doesn't know, such as those of an interrupted download.
    pub leftovers: u64,
    /// All of it.
    pub bytes: u64,
    /// Objects cached in `.git/lfs/objects`.
    pub lfs_objects: u64,
    /// Total bytes cached in `.git/lfs/objects`.
    pub lfs_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upkeep {
    /// Packs loose objects and names, and writes the graph of commits. Lets go of nothing.
    Quick,
    /// `git gc`: packs everything anew, and lets go of what nothing has named for a long time.
    Full,
}

/// A commit that no branch, tag, stash or reflog leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LostCommit {
    pub oid: String,
    pub author: String,
    pub time: i64,
    pub subject: String,
    pub stash: bool,
}

impl Repo {
    pub fn space(&self) -> Result<Space> {
        let mut space = parse_space(&self.git_read(["count-objects", "-v"])?.stdout_string());
        let (lfs_objects, lfs_bytes) = self.lfs_cache_space();
        space.lfs_objects = lfs_objects;
        space.lfs_bytes = lfs_bytes;
        Ok(space)
    }

    /// `false` if it was stopped, which harms nothing. Nothing is fetched, and no setting is changed.
    pub fn tidy_up(&self, how: Upkeep, stop: &Stop) -> Result<bool> {
        let mut args: Vec<String> = Vec::new();
        match how {
            // Every task is named: without that git would take those of the settings, and one of them fetches.
            Upkeep::Quick => {
                args.extend(["maintenance", "run"].map(Into::into));
                args.extend(["commit-graph", "loose-objects", "pack-refs"].map(|task| format!("--task={task}")));
            }
            Upkeep::Full => {
                for (key, least, days) in WAITS {
                    if self.waits_less(key, days)? {
                        args.extend(["-c".into(), format!("{key}={least}")]);
                    }
                }
                args.push("gc".into());
            }
        }
        if self.run_until(&args, false, stop)?.is_none() {
            return Ok(false);
        }
        if how == Upkeep::Full {
            return Ok(true);
        }
        // Git would leave the loose copies of what it just packed until the next run. This takes only those.
        Ok(self.run_until(&["prune-packed".into(), "-q".into()], false, stop)?.is_some())
    }

    /// Whether the settings make git wait less than these days.
    fn waits_less(&self, key: &str, days: i64) -> Result<bool> {
        let set = self.git_read_raw(["config", "--type=expiry-date", "--get", key])?;
        match set.status.code() {
            Some(0) => {}
            Some(1) => return Ok(false),
            // Not a time. Git would refuse it too.
            _ => return Err(classify_error(format!("config {key}"), &set.stderr_string(), "")),
        }
        let until: i64 = set.stdout_string().trim().parse().unwrap_or(i64::MAX);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |t| i64::try_from(t.as_secs()).unwrap_or(i64::MAX));
        // The hour is for time that passes in between.
        Ok(until > now - days * DAY + 60 * 60)
    }

    /// The newest first, `most` at the most. `None` if it was stopped. Reads the whole history, which can take long.
    pub fn lost_commits(&self, most: usize, stop: &Stop) -> Result<Option<Vec<LostCommit>>> {
        let args = ["fsck", "--connectivity-only", "--dangling", "--no-progress"].map(String::from);
        let Some(ended) = self.run_until(&args, true, stop)? else { return Ok(None) };
        let oids: String = ended
            .printed
            .lines()
            .filter_map(|line| line.strip_prefix("dangling commit "))
            .flat_map(|oid| [oid.trim(), "\n"])
            .collect();
        if oids.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let args =
            ["log", "--no-walk=sorted", "--no-show-signature", "--format=%H%x00%an%x00%ct%x00%P%x00%s", "--stdin"];
        let log = self.git_write_env(args, &[], Some(oids.as_bytes()))?.stdout_string();
        let repo = self.open_gix()?;
        Ok(Some(log.lines().filter_map(|line| parse_lost(&repo, line)).take(most).collect()))
    }

    /// Runs git until it ends or is stopped, with everything it starts.
    fn run_until(&self, args: &[String], read_only: bool, stop: &Stop) -> Result<Option<Ended>> {
        let mut command = base_command(self.path(), read_only);
        command.args(args);
        let Some(ended) = watch(command, None, None, stop, &mut |_| {})? else { return Ok(None) };
        if ended.status.success() {
            return Ok(Some(ended));
        }
        if stop.is_asked() {
            return Ok(None);
        }
        let what = args.iter().find(|a| ["gc", "maintenance", "prune-packed", "fsck"].contains(&a.as_str())).cloned();
        Err(match classify_error(what.unwrap_or_default(), &ended.said, &ended.printed) {
            // "gc is already running on machine … pid … (use --force if not)": nobody should.
            GitError::Command { stderr, .. } if stderr.contains("already running") => {
                GitError::InvalidInput("Git is already tidying up this clone. Try again later.".into())
            }
            e => e,
        })
    }
}

fn parse_space(text: &str) -> Space {
    let value = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(": ")?.trim().parse::<u64>().ok())
            .unwrap_or(0)
    };
    Space {
        loose: value("count"),
        packed: value("in-pack"),
        packs: value("packs"),
        leftovers: value("garbage"),
        // In KiB.
        bytes: (value("size") + value("size-pack") + value("size-garbage")) * 1024,
        lfs_objects: 0,
        lfs_bytes: 0,
    }
}

fn parse_lost(repo: &gix::Repository, line: &str) -> Option<LostCommit> {
    let mut parts = line.splitn(5, '\0');
    Some(LostCommit {
        oid: parts.next()?.to_owned(),
        author: parts.next()?.to_owned(),
        time: parts.next()?.parse().ok()?,
        stash: match parts.next()?.split_whitespace().collect::<Vec<_>>().as_slice() {
            [_, index] | [_, index, _] => index
                .parse::<gix::ObjectId>()
                .ok()
                .and_then(|id| repo.find_commit(id).ok())
                .is_some_and(|commit| commit.message_raw().is_ok_and(|msg| msg.starts_with(b"index on "))),
            _ => false,
        },
        subject: parts.next()?.to_owned(),
    })
}
