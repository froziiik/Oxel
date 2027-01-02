//! Applying patches that somebody else wrote, as commits (`git am`) or as changes (`git apply`).
//!
//! A patch is a stranger's. Git itself refuses paths outside the clone, into `.git` and through links. On top of that,
//! no hook runs, and attributes that the patch brings along don't count until it is applied to its end.

use crate::check_out::whatever_the_hook_says;
use crate::{GitError, Operation, Repo, Result};
use std::collections::{BTreeSet, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;

/// More than this is refused before git sees it.
pub const LARGEST_PATCH: usize = 50 << 20;
const MOST_COMMITS: usize = 500;
/// Lies in git's own folder for `git am`, so it goes away with it. Holds the commit before the first patch.
const STARTED_AT: &str = "oxel-started-at";

/// What is in a patch, for a look at it before it is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patch {
    pub commits: Vec<PatchCommit>,
    /// Only a diff without author and message can't become a commit.
    pub can_commit: bool,
    bytes: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PatchCommit {
    /// Empty for a diff without a message.
    pub subject: String,
    pub body: String,
    pub author: String,
    pub email: String,
    /// As it stands in the patch.
    pub date: String,
    pub files: Vec<PatchFile>,
    /// The diff of all files together.
    pub diff: String,
    raw: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PatchFile {
    pub path: String,
    /// `None` for a binary file.
    pub lines: Option<(usize, usize)>,
    pub new: bool,
    pub deleted: bool,
    /// It becomes a program, a link or a submodule. Worth a second look.
    pub becomes: Option<Becomes>,
    /// Its part of the diff. Empty if the diff can't be split.
    pub diff: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Becomes {
    Program,
    Link,
    Submodule,
}

/// Changes that were applied without a commit, to take them back.
#[derive(Debug, Clone)]
pub struct AppliedChanges {
    /// Some files have conflicts now.
    pub conflicts: bool,
    head: Option<String>,
    patch: Vec<u8>,
    /// Set if git merged. Otherwise the patch itself goes back.
    before: Option<Before>,
    paths: Vec<String>,
}

/// The trees of the index, to put the files of a merged patch back.
#[derive(Debug, Clone)]
struct Before {
    /// Where attributes came from: the commit then, or nothing before the first commit.
    base: String,
    index: String,
    /// The files right after, to see whether they were changed since.
    after: String,
}

impl Patch {
    /// Every file once, sorted.
    pub fn paths(&self) -> BTreeSet<&str> {
        self.commits.iter().flat_map(|c| &c.files).map(|f| f.path.as_str()).collect()
    }

    /// The diffs of all commits, one after the other.
    fn diffs(&self) -> Vec<u8> {
        let mut all = Vec::new();
        for commit in &self.commits {
            all.extend_from_slice(&commit.raw);
            if !commit.raw.ends_with(b"\n") {
                all.push(b'\n');
            }
        }
        all
    }
}

impl Repo {
    /// Reads a patch: mails as `git format-patch` writes them, or a plain diff. Changes nothing.
    pub fn read_patch(&self, bytes: &[u8]) -> Result<Patch> {
        let nothing = || GitError::InvalidInput("There is no patch in this.".into());
        if bytes.len() > LARGEST_PATCH {
            return Err(GitError::InvalidInput("This patch is larger than 50 MB.".into()));
        }
        let start = bytes.iter().position(|b| !b.is_ascii_whitespace()).ok_or_else(nothing)?;
        let bytes = &bytes[start..];
        let mail = [&b"From "[..], b"From: ", b"Subject: ", b"Date: "].iter().any(|head| bytes.starts_with(head));
        let mut commits = Vec::new();
        if mail {
            let folder = Scratch::new(self)?;
            let mut split = vec!["mailsplit".to_owned(), "-b".into()];
            split.extend(keep_cr(bytes).map(str::to_owned));
            split.push(format!("-o{}", folder.0.display()));
            self.git_write_env(split, &[], Some(bytes))?;
            let mut mails: Vec<PathBuf> = fs::read_dir(&folder.0)?.flatten().map(|e| e.path()).collect();
            mails.sort();
            if mails.len() > MOST_COMMITS {
                return Err(GitError::InvalidInput(format!("This patch has more than {MOST_COMMITS} commits.")));
            }
            for mail in mails {
                commits.push(self.read_mail(&folder, &fs::read(mail)?)?);
            }
        } else {
            commits.push(self.read_diff(bytes.to_vec())?);
        }
        if commits.iter().all(|c| c.files.is_empty()) {
            return Err(nothing());
        }
        let can_commit = mail && commits.iter().all(|c| c.files.is_empty() || !c.email.is_empty());
        let patch = Patch { commits, can_commit, bytes: bytes.to_vec() };
        if let Some(bad) = patch.paths().into_iter().find(|path| !is_inside(path)) {
            return Err(GitError::InvalidInput(format!(
                "This patch wants to write to {bad:?}, outside the files of this repository. It isn't applied."
            )));
        }
        Ok(patch)
    }

    fn read_mail(&self, folder: &Scratch, mail: &[u8]) -> Result<PatchCommit> {
        let (message, diff) = (folder.0.join("message"), folder.0.join("diff"));
        let args = ["mailinfo".into(), "--no-scissors".into(), message.clone().into_os_string(), diff.clone().into()];
        let info = self.git_write_env::<_, OsString>(args, &[], Some(mail))?.stdout_string();
        let field = |name: &str| {
            let line = info.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(": "));
            line.unwrap_or_default().trim().to_owned()
        };
        let body = String::from_utf8_lossy(&fs::read(&message)?).trim().to_owned();
        let read = self.read_diff(fs::read(&diff)?)?;
        let _ = (fs::remove_file(message), fs::remove_file(diff));
        Ok(PatchCommit {
            subject: field("Subject"),
            body,
            author: field("Author"),
            email: field("Email"),
            date: field("Date"),
            ..read
        })
    }

    /// Asks git which files a diff changes, so that Oxel shows what git would do.
    fn read_diff(&self, raw: Vec<u8>) -> Result<PatchCommit> {
        // A cover letter has none.
        if !raw.starts_with(b"diff ") && !contains(&raw, b"\ndiff ") && !contains(&raw, b"\n@@ ") {
            return Ok(PatchCommit { raw: Vec::new(), ..PatchCommit::default() });
        }
        let ask = |how: &str| {
            let args = ["-c", "core.quotePath=false", "apply", "--whitespace=nowarn", how, "-z"];
            let out = self.git_write_env(args, &[], Some(&raw)).map_err(not_readable)?;
            Ok::<_, GitError>(out.stdout_string())
        };
        let mut files = Vec::new();
        for record in ask("--numstat")?.split('\0').filter(|r| !r.is_empty()) {
            let mut parts = record.splitn(3, '\t');
            let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
            let lines = added.parse().ok().zip(removed.parse().ok());
            files.push(PatchFile { path: path.to_owned(), lines, ..PatchFile::default() });
        }
        let diff = String::from_utf8_lossy(&raw).into_owned();
        let parts = split_diff(&diff);
        if parts.len() == files.len() {
            for (file, part) in files.iter_mut().zip(parts) {
                // Only the lines above the first change say what happens to the file.
                let head = part.lines().take_while(|l| !l.starts_with("@@ ") && !l.starts_with("GIT binary"));
                for line in head {
                    file.new |= line.starts_with("new file mode ");
                    file.deleted |= line.starts_with("deleted file mode ");
                    if let Some(mode) = line.strip_prefix("new file mode ").or(line.strip_prefix("new mode ")) {
                        file.becomes = match mode.trim() {
                            "100755" => Some(Becomes::Program),
                            "120000" => Some(Becomes::Link),
                            "160000" => Some(Becomes::Submodule),
                            _ => None,
                        };
                    }
                }
                file.diff = part.to_owned();
            }
        }
        Ok(PatchCommit { files, diff, raw, ..PatchCommit::default() })
    }

    /// Makes the commits of a patch on the current branch, with their authors and messages. Stops at a conflict, and
    /// then the operation under way is `Operation::Patches`.
    pub fn apply_as_commits(&self, patch: &Patch) -> Result<()> {
        if !patch.can_commit {
            return Err(GitError::InvalidInput("This patch names no author. Apply it as changes.".into()));
        }
        let Some((branch, start)) = self.current_branch_oid() else {
            return Err(GitError::InvalidInput(
                "Switch to a branch with a commit first, or apply it as changes.".into(),
            ));
        };
        self.ready_for(patch)?;
        if self.status()?.files.iter().any(|f| f.staged.is_some()) {
            return Err(GitError::InvalidInput(
                "Something is staged, and it would get into these commits. Commit or unstage it first.".into(),
            ));
        }
        self.take_snapshot("before applying patches")?;
        let mut args = vec!["am", "--3way", "--no-scissors", "--whitespace=nowarn", "--empty=drop"];
        args.push("--patch-format=mbox");
        args.push(keep_cr(&patch.bytes).unwrap_or("--no-keep-cr"));
        let result = self.am(&args, Some(&start), Some(&patch.bytes));
        if self.patches_under_way() {
            crate::run::atomic_write(
                &self.git_dir().join("rebase-apply").join(STARTED_AT),
                format!("{branch}\n{start}\n").as_bytes(),
            )?;
        }
        self.after_am(result, Some((branch, start)))
    }

    /// Goes on with `git am`, or leaves out the patch that it stopped at. The undo entry comes with the last one.
    pub(crate) fn am_step(&self, flag: &str) -> Result<()> {
        if flag == "--skip" {
            self.take_snapshot("before leaving out a patch")?;
        }
        let before = self.am_started_at();
        let start = before.as_ref().map(|(_, oid)| oid.clone());
        let result = self.am(&["am", flag], start.as_deref(), None);
        self.after_am(result, before)
    }

    /// Puts the branch back to where it was before the first patch. The caller took a snapshot.
    pub(crate) fn am_abort(&self) -> Result<()> {
        let start = self.am_started_at().map(|(_, oid)| oid);
        let said = self.am(&["am", "--abort"], start.as_deref(), None)?.stderr_string();
        if said.contains("Not rewinding") {
            return Err(GitError::InvalidInput(
                "The branch was moved meanwhile, so it stays where it is. The patches that were left are given up."
                    .into(),
            ));
        }
        Ok(())
    }

    /// For settling a conflict. While patches are applied, no hook runs that one of them brought along.
    pub(crate) fn git_settle(&self, args: &[&str]) -> Result<()> {
        if !self.patches_under_way() {
            return self.git_write(args).map(|_| ());
        }
        let start = self.am_started_at().map(|(_, oid)| oid);
        self.am(args, start.as_deref(), None).map(|_| ())
    }

    /// `git am` is under way, and not a rebase, which uses the same folder.
    pub(crate) fn patches_under_way(&self) -> bool {
        self.git_dir().join("rebase-apply/applying").exists()
    }

    /// The branch and its commit before the first patch. One started in a terminal left it in ORIG_HEAD.
    fn am_started_at(&self) -> Option<(String, String)> {
        let (branch, now) = self.current_branch_oid()?;
        let noted = fs::read_to_string(self.git_dir().join("rebase-apply").join(STARTED_AT)).ok();
        if let Some((on, oid)) = noted.as_deref().and_then(|text| text.trim().split_once('\n')) {
            return (on == branch).then(|| (branch, oid.to_owned()));
        }
        let said = self.git_read(["rev-parse", "-q", "--verify", "ORIG_HEAD^{commit}"]).ok()?.stdout_string();
        let start = said.trim().to_owned();
        let above = self.git_read_raw(["merge-base", "--is-ancestor", &start, &now]).ok()?.status.success();
        above.then_some((branch, start))
    }

    fn am(&self, args: &[&str], start: Option<&str>, mails: Option<&[u8]>) -> Result<crate::run::Output> {
        let mut all = SAFELY.to_vec();
        all.extend(args);
        self.git_write_env(all, &attributes_of(start), mails)
    }

    fn after_am(&self, result: Result<crate::run::Output>, before: Option<(String, String)>) -> Result<()> {
        if !self.patches_under_way() {
            // It can also end with an error after some commits were made, and those can be undone too.
            self.record_branch_move("applying patches", before);
            return result.map(|_| ());
        }
        let Err(err) = result else { return Ok(()) };
        let said = match err {
            GitError::Command { stderr, .. } | GitError::Conflict(stderr) => stderr,
            err => return Err(err),
        };
        if !self.conflicts()?.is_empty() {
            return Err(GitError::Conflict(said));
        }
        Err(GitError::InvalidInput(format!("This patch doesn't fit here. Skip it or abort.\n{said}")))
    }

    /// Changes only the files. Where they differ from what the patch expects, git merges, stages the result, and
    /// leaves conflicts in the files.
    pub fn apply_as_changes(&self, patch: &Patch) -> Result<AppliedChanges> {
        self.ready_for(patch)?;
        let diff = patch.diffs();
        let head = self.head().ok().and_then(|h| h.oid);
        let base = match &head {
            Some(oid) => oid.clone(),
            None => self.git_write_env(["hash-object", "-t", "tree", "--stdin"], &[], Some(b""))?.stdout_string(),
        };
        let run = |extra: &[&str], env: &[(&str, OsString)]| {
            let mut args = SAFELY.to_vec();
            args.extend(["apply", "--whitespace=nowarn"]);
            args.extend(extra);
            self.git_write_env(args, env, Some(&diff))
        };
        let paths: Vec<String> = patch.paths().into_iter().map(str::to_owned).collect();
        self.take_snapshot("before applying a patch")?;
        // Without the index, git 2.54 crashes when attributes come from a commit. So a patch with attributes of its own
        // always takes the second way.
        let attributes =
            |path: &String| path.rsplit('/').next().is_some_and(|name| name.eq_ignore_ascii_case(".gitattributes"));
        let simple = match paths.iter().any(attributes) {
            true => None,
            false => match run(&[], &[]) {
                Ok(_) => return Ok(AppliedChanges { conflicts: false, head, patch: diff, before: None, paths }),
                Err(err) => Some(err),
            },
        };
        // It needs files that are the same on disk and in the index, so the index alone can bring them back.
        let index = self.git_write(["write-tree"])?.stdout_string().trim().to_owned();
        let env = attributes_of(Some(base.trim()));
        let result = run(&["--3way"], &env);
        let conflicts = !self.conflicts()?.is_empty();
        if let (Err(err), false) = (result, conflicts) {
            let changed = matches!(&err, GitError::Command { stderr, .. } if stderr.contains("does not match index"));
            return Err(if changed {
                GitError::InvalidInput(
                    "The patch changes files that you changed too. Commit or stash them first.".into(),
                )
            } else {
                does_not_fit(simple.unwrap_or(err))
            });
        }
        let after = self.files_now(&env)?;
        let base = base.trim().to_owned();
        // A renamed file is in the patch with its new name only.
        let mut paths = paths;
        paths.extend(renamed_from(&String::from_utf8_lossy(&diff)));
        Ok(AppliedChanges { conflicts, head, patch: diff, before: Some(Before { base, index, after }), paths })
    }

    /// The tree of the files that git knows, with attributes from elsewhere.
    fn files_now(&self, attributes: &[(&'static str, OsString)]) -> Result<String> {
        self.with_own_index(true, |own| {
            let env: Vec<(&str, OsString)> = own.iter().cloned().chain(attributes.iter().cloned()).collect();
            self.git_write_env(["add", "-u"], &env, None)?;
            Ok(self.git_write_env(["write-tree"], &env, None)?.stdout_string().trim().to_owned())
        })
    }

    /// Takes back what `apply_as_changes` did. Refuses if the files were changed again since.
    pub fn take_back_changes(&self, applied: &AppliedChanges) -> Result<()> {
        // It may have been committed in a terminal.
        if self.head().ok().and_then(|h| h.oid) != applied.head || self.operation()?.is_some() {
            return Err(GitError::UndoBlocked("The branch moved since. Nothing was taken back.".into()));
        }
        self.take_snapshot("before taking a patch back")?;
        let Some(Before { base, index, after }) = &applied.before else {
            let mut args = SAFELY.to_vec();
            args.extend(["apply", "--whitespace=nowarn", "-R"]);
            return self.git_write_env(args, &[], Some(&applied.patch)).map(|_| ()).map_err(|_| {
                GitError::UndoBlocked("The files were changed again since. Nothing was taken back.".into())
            });
        };
        // A path that is in neither would make git refuse all of them.
        let known = |args: &[&str]| -> Result<HashSet<String>> {
            let out = self.git_read(args)?.stdout_string();
            Ok(out.split('\0').filter(|p| !p.is_empty()).map(str::to_owned).collect())
        };
        let mut there = known(&["ls-files", "-z"])?;
        there.extend(known(&["ls-tree", "-r", "-z", "--name-only", index])?);
        let env = attributes_of(Some(base));
        let paths = applied.paths.iter().map(String::as_str);
        // There can be more names than a command line takes, so git lists all files. One of the patch may be a folder now.
        let names: HashSet<&str> = paths.clone().collect();
        let in_patch =
            |file: &str| names.contains(file) || file.match_indices('/').any(|(at, _)| names.contains(&file[..at]));
        let changed = |args: &[&str]| -> Result<HashSet<String>> {
            let out = self.git_read([args, &["--name-only", "-z", "--no-renames"]].concat())?.stdout_string();
            Ok(out.split('\0').filter(|p| !p.is_empty() && in_patch(p)).map(str::to_owned).collect())
        };
        let now = self.files_now(&env)?;
        let same = changed(&["diff-tree", "-r", after, &now])?.is_empty();
        if !same || !self.untracked_among(paths.clone())?.is_empty() {
            return Err(GitError::UndoBlocked("The files were changed again since. Nothing was taken back.".into()));
        }
        // Something else may be staged than what is on disk, and the snapshot has only the files.
        let staged = |tree: &str| changed(&["diff-index", "--cached", tree]);
        let open: HashSet<String> = self.conflicts()?.into_iter().map(|c| c.path).collect();
        let before = staged(index)?;
        if let Some(file) = staged(after)?.iter().find(|file| before.contains(*file) && !open.contains(*file)) {
            return Err(GitError::UndoBlocked(format!(
                "Something else is staged for {file} since. Unstage it first. Nothing was taken back."
            )));
        }
        let restore_paths: Vec<&str> = paths.filter(|p| there.contains(*p)).collect();
        if restore_paths.is_empty() {
            return Ok(());
        }
        let source = format!("--source={index}");
        let mut args = SAFELY.to_vec();
        args.extend(["--literal-pathspecs", "restore", &source, "--staged", "--worktree"]);
        args.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
        let listed = restore_paths.join("\0");
        let listed = Some(listed.as_bytes());
        whatever_the_hook_says(|first| self.git_write_env([first, &args].concat(), &env, listed).map(drop))
    }

    /// What has to be so before git touches anything.
    fn ready_for(&self, patch: &Patch) -> Result<()> {
        let refuse = |why: String| Err(GitError::InvalidInput(why));
        if !matches!(self.operation()?, None | Some(Operation::Bisect)) || !self.conflicts()?.is_empty() {
            return refuse("Finish or abort what is under way first.".into());
        }
        if self.operation()?.is_some() && patch.can_commit {
            return refuse("End the search for the broken commit first.".into());
        }
        let paths = patch.paths();
        // Git replaces ignored files without a word when it merges.
        if let Some(first) = self.untracked_among(paths.iter().copied())?.first() {
            return refuse(format!("{first} would be overwritten, and git doesn't know this file. Move it first."));
        }
        // The person's own filter could be a script in the repository, and the patch could rewrite it.
        let programs = r"^(filter\..*\.(clean|smudge|process)|merge\..*\.driver|diff\..*\.(textconv|command)|core\.fsmonitor|gpg\..*program)$";
        let said = self.git_read_raw(["config", "-z", "--get-regexp", programs])?.stdout_string();
        for setting in said.split('\0') {
            let Some((name, command)) = setting.split_once('\n') else { continue };
            if let Some(path) = paths.iter().find(|path| command.contains(**path)) {
                return refuse(format!(
                    "The patch changes {path}, which your git setting {name} runs. Apply it by hand."
                ));
            }
        }
        Ok(())
    }
}

/// Before the command, for everything that touches files because of a patch.
const SAFELY: [&str; 8] = [
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.protectHFS=true",
    "-c",
    "core.protectNTFS=true",
    "-c",
    "submodule.recurse=false",
];

/// Attributes are read from the commit before the patch, so that it can't choose a filter or a merge driver.
fn attributes_of(commit: Option<&str>) -> Vec<(&'static str, OsString)> {
    commit.map(|oid| ("GIT_ATTR_SOURCE", OsString::from(oid))).into_iter().collect()
}

/// A mail that came with CRLF everywhere got it on its way. Otherwise the CR belongs to the files.
fn keep_cr(bytes: &[u8]) -> Option<&'static str> {
    let ends = bytes.iter().filter(|b| **b == b'\n').count();
    let with_cr = bytes.windows(2).filter(|w| w == b"\r\n").count();
    (with_cr > 0 && with_cr < ends).then_some("--keep-cr")
}

fn is_inside(path: &str) -> bool {
    let whole = !path.is_empty() && !path.starts_with('/');
    whole
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != ".." && !part.eq_ignore_ascii_case(".git"))
}

/// A line that starts with "diff --git " is always a header: lines of a change start with a sign or a space.
fn split_diff(diff: &str) -> Vec<&str> {
    let mut starts: Vec<usize> = diff.match_indices("\ndiff --git ").map(|(i, _)| i + 1).collect();
    if diff.starts_with("diff --git ") {
        starts.insert(0, 0);
    }
    let ends = starts.iter().skip(1).copied().chain([diff.len()]);
    starts.iter().zip(ends).map(|(from, to)| &diff[*from..to]).collect()
}

fn renamed_from(diff: &str) -> Vec<String> {
    diff.lines().filter_map(|line| line.strip_prefix("rename from ")).map(str::to_owned).collect()
}

fn contains(all: &[u8], part: &[u8]) -> bool {
    all.windows(part.len()).any(|w| w == part)
}

fn not_readable(err: GitError) -> GitError {
    match err {
        GitError::Command { stderr, .. } => GitError::InvalidInput(format!("Git can't read this patch.\n{stderr}")),
        err => err,
    }
}

fn does_not_fit(err: GitError) -> GitError {
    match err {
        GitError::Command { stderr, .. } | GitError::Conflict(stderr) => {
            GitError::InvalidInput(format!("The patch doesn't fit here. Nothing was changed.\n{stderr}"))
        }
        err => err,
    }
}

/// A folder of its own in Oxel's, removed at the end.
struct Scratch(PathBuf);

impl Scratch {
    fn new(repo: &Repo) -> Result<Self> {
        static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let folder = repo.oxel_dir()?.join(format!("mails-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder)?;
        Ok(Self(folder))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
