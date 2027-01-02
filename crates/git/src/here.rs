//! What is set for one clone on this Mac: who commits, hooks, and what git ignores.

use crate::run::validate_name;
use crate::{GitError, Repo, Result};
use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Who a commit is by. `own` is set in this clone, `usual` everywhere else.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Identity {
    pub own_name: Option<String>,
    pub own_email: Option<String>,
    pub usual_name: Option<String>,
    pub usual_email: Option<String>,
}

/// How `git pull` in the terminal brings two histories together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullWay {
    Merge,
    Rebase,
    /// Refuses when both sides have commits.
    FastForward,
}

/// Programs that git runs at certain moments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hooks {
    pub folder: PathBuf,
    /// The folder belongs to other repositories too, so nothing is changed there.
    pub shared: bool,
    pub list: Vec<Hook>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hook {
    pub name: String,
    pub state: HookState,
    /// The hook, or the example.
    pub path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookState {
    On,
    Off,
    /// Only the example that git puts there.
    Example,
}

/// What git runs, from `githooks(5)`, without those for servers and for Perforce.
pub const HOOKS: [&str; 17] = [
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "post-rewrite",
    "pre-auto-gc",
    "post-index-change",
    "reference-transaction",
    "sendemail-validate",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ignore {
    File(String),
    /// All files with the ending of this one.
    Ending(String),
    Folder(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IgnoreFor {
    /// In `.gitignore`, which is committed.
    Everyone,
    /// In `.git/info/exclude`.
    Me,
}

impl Ignore {
    /// The line for `.gitignore`.
    pub fn line(&self) -> Result<String> {
        let line = match self {
            Self::File(path) => format!("/{}", escaped(path)),
            Self::Folder(path) => format!("/{}/", escaped(path.trim_end_matches('/'))),
            Self::Ending(path) => {
                let name = path.rsplit('/').next().unwrap_or(path);
                match name.rsplit_once('.') {
                    Some((start, ending)) if !start.is_empty() && !ending.is_empty() => {
                        format!("*.{}", escaped(ending))
                    }
                    _ => return Err(GitError::InvalidInput(format!("{name} has no ending"))),
                }
            }
        };
        if line.contains(['\n', '\r', '\0']) || line.trim_matches('/').is_empty() {
            return Err(GitError::InvalidInput("a name with a line break can't be ignored".into()));
        }
        Ok(line)
    }
}

impl Repo {
    pub fn identity(&self) -> Result<Identity> {
        let get = |scope: &[&str], key: &str| -> Result<Option<String>> {
            let found = self.git_read_raw([&["config"], scope, &["--get", key]].concat())?;
            Ok(found.status.success().then(|| found.stdout_string().trim().to_owned()).filter(|v| !v.is_empty()))
        };
        // What a clone would have without its own, so also from files that the global one includes.
        let usual = |key| match get(&["--global", "--includes"], key)? {
            Some(value) => Ok(Some(value)),
            None => get(&["--system"], key),
        };
        Ok(Identity {
            own_name: get(&["--local"], "user.name")?,
            own_email: get(&["--local"], "user.email")?,
            usual_name: usual("user.name")?,
            usual_email: usual("user.email")?,
        })
    }

    /// Sets who commits in this clone. `None` goes back to what holds everywhere.
    pub fn set_identity(&self, name: Option<&str>, email: Option<&str>) -> Result<()> {
        for (key, value) in [("user.name", name), ("user.email", email)] {
            if value.is_some_and(|v| v.contains(['\n', '\0', '<', '>'])) {
                return Err(GitError::InvalidInput(format!("{key} can't have < or > or a line break")));
            }
            self.set_own(key, value.map(str::trim).filter(|v| !v.is_empty()))?;
        }
        Ok(())
    }

    /// `None` when nothing is set for this clone.
    pub fn pull_way(&self) -> Result<Option<PullWay>> {
        let own = |key| -> Result<Option<String>> {
            let found = self.git_read_raw(["config", "--local", "--get", key])?;
            Ok(found.status.success().then(|| found.stdout_string().trim().to_owned()))
        };
        if own("pull.ff")?.as_deref() == Some("only") {
            return Ok(Some(PullWay::FastForward));
        }
        Ok(own("pull.rebase")?.map(|way| match way.as_str() {
            "false" | "no" | "off" | "0" => PullWay::Merge,
            _ => PullWay::Rebase,
        }))
    }

    pub fn set_pull_way(&self, way: Option<PullWay>) -> Result<()> {
        let rebase = match way {
            Some(PullWay::Merge) => Some("false"),
            Some(PullWay::Rebase) => Some("true"),
            Some(PullWay::FastForward) | None => None,
        };
        self.set_own("pull.ff", (way == Some(PullWay::FastForward)).then_some("only"))?;
        self.set_own("pull.rebase", rebase)
    }

    pub(crate) fn set_own(&self, key: &str, value: Option<&str>) -> Result<()> {
        if let Some(value) = value {
            return self.git_write(["config", "--local", "--replace-all", key, value]).map(drop);
        }
        let there = self.git_read_raw(["config", "--local", "--get-all", key])?.status.success();
        if there { self.git_write(["config", "--local", "--unset-all", key]).map(drop) } else { Ok(()) }
    }

    pub fn hooks(&self) -> Result<Hooks> {
        let folder = self.git_path("hooks")?;
        let common = self.common_dir()?;
        // A folder that isn't there yet has no real path, but the one it would be in has.
        let real = |path: &Path| {
            let found =
                path.ancestors().find_map(|dir| Some(dir.canonicalize().ok()?.join(path.strip_prefix(dir).ok()?)));
            found.unwrap_or_else(|| path.to_path_buf())
        };
        let shared = !real(&folder).starts_with(real(&common)) && !real(&folder).starts_with(real(self.path()));
        let mut list = Vec::new();
        for name in HOOKS {
            let (path, example) = (folder.join(name), folder.join(format!("{name}.sample")));
            let (state, path) = match fs::metadata(&path) {
                Ok(about) if about.is_file() => {
                    #[cfg(windows)]
                    let on = true;
                    #[cfg(unix)]
                    let on = about.permissions().mode() & 0o111 != 0;
                    (if on { HookState::On } else { HookState::Off }, path)
                }
                #[cfg(windows)]
                _ if disabled_hook(&folder, name).is_file() => (HookState::Off, disabled_hook(&folder, name)),
                _ if example.is_file() => (HookState::Example, example),
                _ => continue,
            };
            list.push(Hook { name: name.into(), state, path });
        }
        Ok(Hooks { folder, shared, list })
    }

    /// Writes a hook to start from, from git's example if there is one, and returns its path. It stays off.
    #[cfg(unix)]
    pub fn new_hook(&self, name: &str) -> Result<PathBuf> {
        let hooks = self.own_hooks(name)?;
        let path = hooks.folder.join(name);
        let text = fs::read(hooks.folder.join(format!("{name}.sample"))).unwrap_or_else(|_| b"#!/bin/sh\n\n".to_vec());
        fs::create_dir_all(&hooks.folder)?;
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
        file.set_permissions(fs::Permissions::from_mode(0o644))?;
        file.write_all(&text)?;
        Ok(path)
    }

    /// Lets git run a hook. `seen` is what the user was shown: if the file changed since, it stays off.
    #[cfg(unix)]
    pub fn switch_hook_on(&self, name: &str, seen: &[u8]) -> Result<()> {
        let path = self.own_hook(name)?;
        if fs::read(&path)? != seen {
            return Err(GitError::InvalidInput(format!("{name} changed meanwhile. Look at it again")));
        }
        let mode = fs::metadata(&path)?.permissions().mode();
        // Whoever may read it may run it, as chmod +x does.
        fs::set_permissions(&path, fs::Permissions::from_mode(mode | 0o100 | ((mode & 0o044) >> 2)))?;
        Ok(())
    }

    #[cfg(unix)]
    pub fn switch_hook_off(&self, name: &str) -> Result<()> {
        let path = self.own_hook(name)?;
        let mode = fs::metadata(&path)?.permissions().mode();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode & !0o111))?;
        Ok(())
    }

    fn own_hooks(&self, name: &str) -> Result<Hooks> {
        if !HOOKS.contains(&name) {
            return Err(GitError::InvalidInput(format!("git knows no hook {name}")));
        }
        let hooks = self.hooks()?;
        if hooks.shared {
            let folder = hooks.folder.display();
            return Err(GitError::InvalidInput(format!("other repositories use the hooks in {folder} too")));
        }
        Ok(hooks)
    }

    #[cfg(unix)]
    fn own_hook(&self, name: &str) -> Result<PathBuf> {
        let path = self.own_hooks(name)?.folder.join(name);
        let about = fs::symlink_metadata(&path).map_err(|_| GitError::NotFound(format!("hook {name}")))?;
        if !about.is_file() {
            return Err(GitError::InvalidInput(format!("{name} is a link to another file. Change that one")));
        }
        Ok(path)
    }

    /// The file for what only this clone ignores. It may not exist yet.
    pub fn exclude_file(&self) -> Result<PathBuf> {
        self.git_path("info/exclude")
    }

    /// Adds a line to `.gitignore` or the clone's own list, and returns it. One that is there isn't added again.
    pub fn ignore(&self, what: &Ignore, who: IgnoreFor) -> Result<String> {
        let line = what.line()?;
        if let Ignore::File(path) = what {
            let tracked = self.git_read(["--literal-pathspecs", "ls-files", "-z", "--", path])?;
            if !tracked.stdout.is_empty() {
                return Err(GitError::InvalidInput(format!(
                    "{path} is in the repository, so ignoring it does nothing"
                )));
            }
        }
        let file = match who {
            IgnoreFor::Everyone => self.path().join(".gitignore"),
            IgnoreFor::Me => self.exclude_file()?,
        };
        if fs::symlink_metadata(&file).is_ok_and(|about| !about.is_file()) {
            return Err(GitError::InvalidInput(format!("{} is not a plain file", file.display())));
        }
        let before = match fs::read(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        if before.split(|b| *b == b'\n').any(|l| l.strip_suffix(b"\r").unwrap_or(l) == line.as_bytes()) {
            return Ok(line);
        }
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        let ending = if before.windows(2).any(|two| two == b"\r\n") { "\r\n" } else { "\n" };
        let start = if before.is_empty() || before.ends_with(b"\n") { "" } else { ending };
        let mut open = fs::OpenOptions::new().append(true).create(true).open(&file)?;
        open.write_all(format!("{start}{line}{ending}").as_bytes())?;
        Ok(line)
    }

    /// A path inside `.git`, wherever git keeps it for this worktree.
    fn git_path(&self, inner: &str) -> Result<PathBuf> {
        validate_name(inner, "path")?;
        let path = self.git_read(["rev-parse", "--git-path", inner])?.stdout_string();
        Ok(self.path().join(path.trim_end_matches('\n')))
    }

    pub(crate) fn common_dir(&self) -> Result<PathBuf> {
        let path = self.git_read(["rev-parse", "--git-common-dir"])?.stdout_string();
        Ok(self.path().join(path.trim_end_matches('\n')))
    }
}

/// A name as it stands in `.gitignore`.
fn escaped(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if matches!(c, '\\' | '*' | '?' | '[' | ']') {
            out.push('\\');
        }
        out.push(c);
    }
    // Spaces at the end don't count without this.
    let kept = out.trim_end_matches(' ').len();
    let spaces = out.len() - kept;
    out.truncate(kept);
    out + &"\\ ".repeat(spaces)
}

// Git for Windows runs files by name. A draft must never appear at the live path.
#[cfg(windows)]
fn disabled_hook(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}.oxel-disabled"))
}

#[cfg(windows)]
impl Repo {
    pub fn new_hook(&self, name: &str) -> Result<PathBuf> {
        let hooks = self.own_hooks(name)?;
        if hooks.folder.join(name).try_exists()? {
            return Err(GitError::InvalidInput(format!("{name} is already on")));
        }
        let path = disabled_hook(&hooks.folder, name);
        let text = fs::read(hooks.folder.join(format!("{name}.sample"))).unwrap_or_else(|_| b"#!/bin/sh\n\n".to_vec());
        fs::create_dir_all(&hooks.folder)?;
        fs::File::create_new(&path)?.write_all(&text)?;
        Ok(path)
    }

    pub fn switch_hook_on(&self, name: &str, seen: &[u8]) -> Result<()> {
        self.move_hook(name, Some(seen))
    }

    pub fn switch_hook_off(&self, name: &str) -> Result<()> {
        self.move_hook(name, None)
    }

    fn move_hook(&self, name: &str, seen: Option<&[u8]>) -> Result<()> {
        use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
        use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, MoveFileW};

        let folder = self.own_hooks(name)?.folder;
        let active = folder.join(name);
        let draft = disabled_hook(&folder, name);
        let (from, to) = if seen.is_some() { (draft, active) } else { (active, draft) };
        let meta = fs::symlink_metadata(&from)?;
        if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(GitError::InvalidInput(format!("{name} is not a regular file")));
        }
        if let Some(expected) = seen
            && fs::read(&from)? != expected
        {
            return Err(GitError::InvalidInput(format!("{name} changed meanwhile. Look at it again")));
        }
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        // SAFETY: the two NUL-terminated buffers live through the call. Unlike
        // std::fs::rename, MoveFileW never replaces an existing destination.
        if unsafe { MoveFileW(wide(&from).as_ptr(), wide(&to).as_ptr()) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }
}

#[cfg(windows)]
#[test]
fn windows_hooks_start_disabled_and_never_replace_another_file() {
    let dir = tempfile::tempdir().unwrap();
    assert!(std::process::Command::new("git").arg("init").arg(dir.path()).output().unwrap().status.success());
    let repo = Repo::open(dir.path()).unwrap();
    repo.set_own("core.hooksPath", Some(".git/hooks")).unwrap();
    let draft = repo.new_hook("pre-commit").unwrap();
    let active = draft.with_file_name("pre-commit");
    let seen = b"#!/bin/sh\nexit 0\n";
    fs::write(&draft, seen).unwrap();
    assert!(!active.exists());
    assert!(repo.switch_hook_on("pre-commit", b"old").is_err());
    fs::write(&active, b"existing").unwrap();
    assert!(repo.switch_hook_on("pre-commit", seen).is_err());
    assert_eq!(fs::read(&active).unwrap(), b"existing");
    fs::remove_file(&active).unwrap();
    repo.switch_hook_on("pre-commit", seen).unwrap();
    assert!(!draft.exists());
    repo.switch_hook_off("pre-commit").unwrap();
    assert_eq!(fs::read(draft).unwrap(), seen);
    assert!(!active.exists());
}
