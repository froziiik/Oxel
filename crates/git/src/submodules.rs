//! Repositories inside a clone. Their addresses come from `.gitmodules`, which strangers wrote: nothing is fetched
//! unless it was asked for, git's own rules for protocols stay, and what is inside a submodule is never overwritten.

use crate::hooks::watch;
use crate::run::{base_command, classify_error, parse_progress_line};
use crate::{GitError, OnlyHere, Progress, Repo, Result, Stop, Trash};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submodule {
    pub name: String,
    pub path: String,
    /// Where it comes from, with `../` already worked out. Once it's set up, what this clone uses.
    pub address: String,
    /// `.gitmodules` says something else by now.
    pub moved_to: Option<String>,
    /// On another server than this clone.
    pub elsewhere: bool,
    /// The commit that the index names.
    pub wanted: String,
    /// The one that the present commit names. `None` for a new submodule.
    pub committed: Option<String>,
    /// The one that is checked out. `None` if its folder is empty.
    pub present: Option<String>,
    pub branch: Option<String>,
    /// Changed files in it, without new ones.
    pub changed: usize,
    /// Commits from the wanted one to the present one: only there, only here. `None` if one of them isn't there.
    pub apart: Option<(usize, usize)>,
}

impl Submodule {
    pub fn is_behind(&self) -> bool {
        self.present.as_ref() != Some(&self.wanted)
    }
}

/// Reports of git while it fetches.
pub type Heard<'a> = &'a mut dyn FnMut(Progress);

impl Repo {
    pub fn submodules(&self) -> Result<Vec<Submodule>> {
        if !self.path().join(".gitmodules").is_file() {
            return Ok(Vec::new());
        }
        let file = ["config", "-z", "--file", ".gitmodules", "--get-regexp", r"^submodule\..*\.(path|url)$"];
        let said = self.git_read_raw(file)?;
        match said.status.code() {
            Some(0) => {}
            Some(1) => return Ok(Vec::new()),
            _ => return Err(classify_error("config .gitmodules".into(), &said.stderr_string(), "")),
        }
        let mut found: BTreeMap<String, (Option<String>, Option<String>)> = BTreeMap::new();
        for entry in said.stdout_string().split('\0') {
            let Some((key, value)) = entry.split_once('\n') else { continue };
            let Some((name, what)) = key.strip_prefix("submodule.").and_then(|k| k.rsplit_once('.')) else { continue };
            let both = found.entry(name.to_owned()).or_default();
            *(if what == "path" { &mut both.0 } else { &mut both.1 }) = Some(value.to_owned());
        }
        let base = self.address_of_this()?;
        let mut list = Vec::new();
        for (name, both) in found {
            let (Some(path), Some(url)) = both else { continue };
            // The index decides whether there is a submodule. `.gitmodules` can name any folder.
            let Some(wanted) = self.pointer(&["ls-files", "-s", "-z"], &path)? else { continue };
            let committed = match self.head()?.oid {
                Some(_) => self.pointer(&["ls-tree", "-z", "HEAD"], &path)?,
                None => None,
            };
            let address = resolve(&base, &url);
            let set = self.config(&format!("submodule.{name}.url"))?;
            let mut sub = Submodule {
                elsewhere: server(set.as_ref().unwrap_or(&address)) != server(&base),
                moved_to: set.as_ref().filter(|&set| *set != address).map(|_| address.clone()),
                address: set.unwrap_or(address),
                name,
                path,
                wanted,
                committed,
                present: None,
                branch: None,
                changed: 0,
                apart: None,
            };
            // One that is being fetched can't be read yet. The others still can.
            if let Some(there) = self.inside(&sub.path)
                && let (Ok(head), Ok(changed)) = (there.head(), there.changed_files())
            {
                sub.changed = changed.len();
                sub.apart = head.oid.as_ref().and_then(|now| there.apart(&sub.wanted, now));
                (sub.present, sub.branch) = (head.oid, head.branch);
            }
            list.push(sub);
        }
        Ok(list)
    }

    /// Brings submodules to the commit that this one names, or to the newest of their branch. All are looked at first:
    /// if one holds something that could get lost, none is touched. `seen` is what the user saw, address included.
    /// `false` if it was stopped.
    pub fn update_submodules(&self, seen: &[Submodule], newest: bool, stop: &Stop, heard: Heard) -> Result<bool> {
        let now = self.submodules()?;
        for sub in seen {
            let same = now.iter().any(|n| (&n.name, &n.path, &n.address) == (&sub.name, &sub.path, &sub.address));
            if !same {
                return Err(GitError::Changed(sub.path.clone()));
            }
            if let Some(there) = self.inside(&sub.path) {
                there.refuse_to_leave(&sub.path)?;
            }
        }
        for sub in now.iter().filter(|n| seen.iter().any(|s| s.name == n.name)) {
            if self.inside(&sub.path).is_none() {
                // What is inside of it has addresses of its own, so those wait for a click of their own.
                let args =
                    ["-c", "submodule.recurse=false", "submodule", "update", "--init", "--checkout", "--progress"];
                if !self.fetching(&[&args[..], &["--", &sub.path]].concat(), stop, heard)? {
                    return Ok(false);
                }
            }
            let Some(there) = self.inside(&sub.path) else {
                return Err(GitError::NotFound(format!("{} after it was fetched", sub.path)));
            };
            let has = |oid: &str| there.commit_of(oid).is_some();
            if newest || !has(&sub.wanted) {
                let remote = there.first_remote()?;
                let fetch = ["fetch", "--no-recurse-submodules", "--progress", "--", &remote];
                if !there.fetching(&fetch, stop, heard)? {
                    return Ok(false);
                }
                if !newest
                    && !has(&sub.wanted)
                    && !there.fetching(&[&fetch[..], &[&sub.wanted]].concat(), stop, heard)?
                {
                    return Ok(false);
                }
            }
            let to = if newest { self.newest(sub, &there)? } else { sub.wanted.clone() };
            if there.head()?.oid.as_ref() == Some(&to) {
                continue;
            }
            // Something may have changed there while git fetched.
            there.refuse_to_leave(&sub.path)?;
            let args = ["-c", "submodule.recurse=false", "checkout", "-q", "--detach", "--no-overwrite-ignore", &to];
            there.check_out(&[&args[..], &["--"]].concat(), |head| head.oid.as_ref() == Some(&to))?;
        }
        Ok(true)
    }

    /// Takes the address from `.gitmodules`, which the user saw as `moved_to`. Fetches nothing.
    pub fn sync_submodule(&self, seen: &Submodule) -> Result<()> {
        let now = self.submodules()?.into_iter().find(|n| n.name == seen.name);
        if now.is_none_or(|now| (now.path, now.moved_to) != (seen.path.clone(), seen.moved_to.clone())) {
            return Err(GitError::Changed(seen.path.clone()));
        }
        self.git_write(["submodule", "sync", "--", &seen.path]).map(drop)
    }

    /// Fetches a repository into `path` and stages it. `false` if it was stopped.
    pub fn add_submodule(&self, url: &str, path: &str, stop: &Stop, heard: Heard) -> Result<bool> {
        if url.is_empty() || path.is_empty() || url.starts_with('-') || path.starts_with('-') {
            return Err(GitError::InvalidInput("Say where it comes from, and the folder for it.".into()));
        }
        self.fetching(
            &["-c", "submodule.recurse=false", "submodule", "add", "--progress", "--", url, path],
            stop,
            heard,
        )
    }

    /// What exists only in a submodule. `None` if its folder is empty.
    pub fn only_in_submodule(&self, path: &str) -> Result<Option<OnlyHere>> {
        self.inside(path).map(|there| there.only_here()).transpose()
    }

    /// Stages its removal and moves its folder to the Trash. Its commits stay in `.git/modules`. `seen` is what the
    /// user was told about it: if there is something else now, this refuses.
    pub fn remove_submodule(&self, sub: &Submodule, seen: Option<&OnlyHere>, trash: Trash) -> Result<Option<PathBuf>> {
        if !self.submodules()?.iter().any(|n| (&n.name, &n.path) == (&sub.name, &sub.path)) {
            return Err(GitError::Changed(sub.path.clone()));
        }
        if self.only_in_submodule(&sub.path)?.as_ref() != seen {
            return Err(GitError::InvalidInput("Something changed in this submodule meanwhile. Look again.".into()));
        }
        if !self.git_read_raw(["diff", "--quiet", "--", ".gitmodules"])?.status.success() {
            return Err(GitError::InvalidInput("Stage or discard the changes in .gitmodules first.".into()));
        }
        let folder = self.path().join(&sub.path);
        // An old one holds its repository itself, so its commits would go with the folder.
        if folder.join(".git").is_dir() {
            return Err(GitError::InvalidInput(
                "This submodule keeps its history in its own folder. Run `git submodule absorbgitdirs` first.".into(),
            ));
        }
        let gone = match seen {
            Some(_) => Some(trash(&folder)?),
            None => None,
        };
        // Also takes its part out of `.gitmodules`. The folder is gone by now, or empty.
        self.git_write(["--literal-pathspecs", "rm", "-q", "-f", "--", &sub.path])?;
        let section = format!("submodule.{}", sub.name);
        if self.config(&format!("{section}.url"))?.is_some() {
            self.git_write(["config", "--local", "--remove-section", &section])?;
        }
        Ok(gone)
    }

    fn inside(&self, path: &str) -> Option<Repo> {
        let folder = self.path().join(path);
        // Without this a link could lead out of the clone.
        let real = folder.canonicalize().ok()?;
        if !real.starts_with(self.path().canonicalize().ok()?) || !real.join(".git").exists() {
            return None;
        }
        // Git doesn't take the prefix `\\?\` of a real path on Windows.
        Repo::open(dunce::simplified(&real)).ok()
    }

    fn pointer(&self, list: &[&str], path: &str) -> Result<Option<String>> {
        let args = [&["--literal-pathspecs"], list, &["--", path]].concat();
        let out = self.git_read(args)?.stdout_string();
        // "160000 OID 0\tPATH" of ls-files, "160000 commit OID\tPATH" of ls-tree.
        Ok(out.split('\0').find_map(|line| {
            let (facts, name) = line.split_once('\t')?;
            let rest = facts.strip_prefix("160000 ").filter(|_| name == path)?;
            rest.split(' ').find(|word| word.len() >= 40).map(str::to_owned)
        }))
    }

    fn commit_of(&self, name: &str) -> Option<String> {
        let args = ["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")];
        let out = self.git_read_raw(args).ok().filter(|o| o.status.success())?;
        Some(out.stdout_string().trim().to_owned())
    }

    fn apart(&self, wanted: &str, now: &str) -> Option<(usize, usize)> {
        self.commit_of(wanted)?;
        let range = format!("{wanted}...{now}");
        let out = self.git_read(["rev-list", "--left-right", "--count", &range, "--"]).ok()?.stdout_string();
        let (there, here) = out.trim().split_once('\t')?;
        Some((there.parse().ok()?, here.parse().ok()?))
    }

    fn changed_files(&self) -> Result<Vec<String>> {
        let args = ["status", "--porcelain", "-z", "--no-renames", "--untracked-files=no", "--ignore-submodules=none"];
        let out = self.git_read(args)?.stdout_string();
        Ok(out.split('\0').filter_map(|line| line.get(3..)).map(str::to_owned).collect())
    }

    /// New files are no reason: git leaves them, and refuses by itself if one is in the way.
    fn refuse_to_leave(&self, path: &str) -> Result<()> {
        let refuse = |why: String| Err(GitError::InvalidInput(format!("{path} {why}. Nothing was changed there.")));
        if self.operation()?.is_some() {
            return refuse("is in the middle of a merge or rebase".into());
        }
        if let [first, rest @ ..] = &self.changed_files()?[..] {
            let more = if rest.is_empty() { String::new() } else { format!(" and {} more", rest.len()) };
            return refuse(format!("has changes that aren't committed: {first}{more}"));
        }
        let head = self.head()?;
        if let (None, Some(oid)) = (&head.branch, &head.oid) {
            let args = ["rev-list", "--count", oid, "--not", "--branches", "--remotes", "--tags"];
            let count = self.git_read(args)?.stdout_string();
            // One that was fetched by its name alone is on no branch either, but the parent names it.
            if count.trim() != "0" && !self.was_checked_out_for_parent(oid)? {
                return refuse(format!("has commits on no branch ({}). Make a branch for them first", count.trim()));
            }
        }
        Ok(())
    }

    /// Whether HEAD came to this commit by a checkout, and not by committing.
    fn was_checked_out_for_parent(&self, oid: &str) -> Result<bool> {
        let log = self.git_read_raw(["reflog", "-1", "--format=%H %gs", "HEAD"])?.stdout_string();
        Ok(log.strip_prefix(oid).is_some_and(|why| why.starts_with(" checkout: ")))
    }

    fn first_remote(&self) -> Result<String> {
        let names: Vec<_> = self.git_read(["remote"])?.stdout_string().lines().map(str::to_owned).collect();
        let origin = names.iter().find(|n| *n == "origin").or(names.first());
        origin.cloned().ok_or_else(|| GitError::InvalidInput("This submodule has no remote.".into()))
    }

    fn newest(&self, sub: &Submodule, there: &Repo) -> Result<String> {
        let key = format!("submodule.{}.branch", sub.name);
        let named = match self.config(&key)? {
            Some(branch) => Some(branch),
            None => {
                let found = self.git_read_raw(["config", "--file", ".gitmodules", "--get", &key])?;
                found.status.success().then(|| found.stdout_string().trim().to_owned())
            }
        };
        let remote = there.first_remote()?;
        let branch = match named.as_deref() {
            Some(".") => self.head()?.branch,
            Some(branch) => Some(branch.to_owned()),
            None => there.default_branch(&remote),
        };
        branch
            .and_then(|branch| there.commit_of(&format!("refs/remotes/{remote}/{branch}")))
            .ok_or_else(|| GitError::NotFound(format!("the newest commit of {}", sub.path)))
    }

    /// Runs git for an address that somebody else may have written: `protocol.file.allow` and the like count as for
    /// `git submodule` itself.
    fn fetching(&self, args: &[&str], stop: &Stop, heard: Heard) -> Result<bool> {
        let mut command = base_command(self.path(), false);
        command.args(args).env("GIT_PROTOCOL_FROM_USER", "0");
        let mut hear = |text: &str| {
            if let Some(progress) = text.split(['\r', '\n']).filter_map(parse_progress_line).next_back() {
                heard(progress);
            }
        };
        let Some(ended) = watch(command, None, None, stop, &mut hear)? else { return Ok(false) };
        match ended.status.success() {
            true => Ok(true),
            false if stop.is_asked() => Ok(false),
            false => Err(classify_error("submodule".into(), &ended.said, &ended.printed)),
        }
    }

    /// What `../` in `.gitmodules` starts from: the remote of the branch, or else this folder.
    fn address_of_this(&self) -> Result<String> {
        let remote = match self.head()?.branch {
            Some(branch) => self.config(&format!("branch.{branch}.remote"))?.filter(|r| r != "."),
            None => None,
        };
        let url = self.config(&format!("remote.{}.url", remote.as_deref().unwrap_or("origin")))?;
        Ok(url.unwrap_or_else(|| {
            let folder = self.path().display().to_string();
            // Git writes its own folder this way on Windows too.
            if cfg!(windows) { folder.replace('\\', "/") } else { folder }
        }))
    }
}

/// As git does it for `./` and `../`.
fn resolve(base: &str, url: &str) -> String {
    if !url.starts_with("./") && !url.starts_with("../") {
        return url.to_owned();
    }
    let between = |c: char| c == '/' || cfg!(windows) && c == '\\';
    let mut base = base.trim_end_matches(between).to_owned();
    let mut rest = url;
    let mut colon = false;
    loop {
        if let Some(after) = rest.strip_prefix("../") {
            rest = after;
            match base.rfind(between).or_else(|| base.rfind(':')) {
                Some(at) => {
                    colon = !base[at..].starts_with(between);
                    base.truncate(at);
                }
                None => base = ".".into(),
            }
        } else if let Some(after) = rest.strip_prefix("./") {
            rest = after;
        } else {
            break;
        }
    }
    format!("{base}{}{}", if colon { ':' } else { '/' }, rest.trim_end_matches('/'))
}

/// The server of an address in small letters, without user and port. Empty for a folder.
fn server(url: &str) -> String {
    let host = match url.split_once("://") {
        Some(("file", _)) => return String::new(),
        Some((_, rest)) => rest.split('/').next().unwrap_or_default(),
        // "git@host:path", unless a slash comes first or it is a drive of Windows.
        None => match url.split_once(':') {
            Some((host, _)) if !host.contains('/') && !(cfg!(windows) && host.len() == 1) => host,
            _ => return String::new(),
        },
    };
    let host = host.rsplit('@').next().unwrap_or_default();
    host.split(':').next().unwrap_or_default().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::{resolve, server};

    #[test]
    fn addresses_like_git_does_it() {
        for (base, url, whole) in [
            ("https://github.com/acme/rocket", "../engine.git", "https://github.com/acme/engine.git"),
            ("https://github.com/acme/rocket/", "../../moon/base", "https://github.com/moon/base"),
            ("git@github.com:acme/rocket.git", "../engine", "git@github.com:acme/engine"),
            ("git@github.com:rocket.git", "../engine", "git@github.com:engine"),
            ("https://github.com/acme/rocket", "./inside", "https://github.com/acme/rocket/inside"),
            ("https://github.com/acme/rocket", "https://example.com/x", "https://example.com/x"),
        ] {
            assert_eq!(resolve(base, url), whole);
        }
    }

    #[test]
    fn the_server_of_an_address() {
        for (url, host) in [
            ("https://me@GitHub.com:443/a/b", "github.com"),
            ("git@github.com:a/b", "github.com"),
            ("ssh://git@github.com/a/b", "github.com"),
            ("https://github.com@evil.example/a", "evil.example"),
            ("/Users/ann/a:b", ""),
            ("file:///srv/a", ""),
        ] {
            assert_eq!(server(url), host, "{url}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_drive_is_a_folder_and_not_a_server() {
        for url in [r"C:\src\lib", "D:/src/lib"] {
            assert_eq!(server(url), "", "{url}");
        }
        assert_eq!(resolve(r"C:\src\app\", "../lib"), r"C:\src/lib");
        assert_eq!(resolve("C:/src/app", "../lib"), "C:/src/lib");
    }
}
