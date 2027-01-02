//! Runs GitHub's own `gh` command, for what only it may do.
//!
//! `gh` keeps its tokens and renews them. So none is kept here: a command for a login that isn't
//! the active one asks for that token, hands it to the one process and forgets it. It is never an
//! argument, never in an error and never logged.

mod api;
mod event;
#[cfg(windows)]
mod job;
mod process;

use std::{
    fmt,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::Deserialize;

pub use api::{Answer, Call, changes};
pub use event::{EVENTS, Event, EventKind};
pub use process::{Heard, Lines, Output};
use process::{Running, start};

const HOST: &str = "github.com";
/// How long an ordinary command may take.
pub const PATIENCE: Duration = Duration::from_secs(30);
/// How long one may take that moves a file.
pub const LONG: Duration = Duration::from_secs(10 * 60);
/// `gh auth status` prints JSON since this one.
const JSON_STATUS: Version = Version(2, 81, 0);
/// Comments, issues and pull requests take `--attach` since this one.
pub const ATTACH: Version = Version(2, 99, 0);
/// The first version that hands work to Copilot.
pub const AGENTS: Version = Version(2, 80, 0);

/// What to do without it, or with an old one.
const INSTALL: &str = if cfg!(target_os = "macos") {
    "Run `brew install gh`"
} else if cfg!(windows) {
    "Run `winget install GitHub.cli`"
} else {
    "Install it with your package manager"
};
pub const UPGRADE: &str = if cfg!(target_os = "macos") {
    "Run `brew upgrade gh`"
} else if cfg!(windows) {
    "Run `winget upgrade GitHub.cli`"
} else {
    "Update it with your package manager"
};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GhError {
    #[error("gh isn't installed. {INSTALL}")]
    Missing,
    #[error("there is no gh at {}", .0.display())]
    NotThere(PathBuf),
    #[error("GitHub's gh command is off in the settings")]
    Off,
    #[error("gh isn't signed in as {0}. Run `gh auth login`")]
    NotSignedIn(String),
    #[error("this needs gh {needs}, and yours is {has}. {UPGRADE}")]
    TooOld { has: Version, needs: Version },
    #[error("your gh login lacks the permission {0}. Run `gh auth refresh -s {0}`")]
    NeedsScope(String),
    #[error("Oxel is in read-only mode, so gh wasn't started")]
    ReadOnly,
    #[error("gh didn't finish within {} seconds", .0.as_secs())]
    TimedOut(Duration),
    /// `arrived` is true if GitHub may have acted on the request all the same.
    #[error("gh could not reach GitHub")]
    Offline { arrived: bool },
    #[error("gh said: {0}")]
    Failed(String),
    #[error("could not write the file: {0}")]
    Disk(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    /// From `gh version 2.106.0 (2026-11-25)`.
    fn read(text: &str) -> Option<Self> {
        let number = text.lines().next()?.strip_prefix("gh version ")?.split(' ').next()?;
        // Builds of its own have more after the numbers, such as `2.106.0-12-gabc`.
        let mut parts = number.split(['.', '-']).map(|n| n.parse().ok());
        Some(Self(parts.next()??, parts.next()??, parts.next().flatten().unwrap_or(0)))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// Someone who is signed in to `gh` on github.com.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Account {
    pub login: String,
    /// The one `gh` uses when nobody says which.
    pub active: bool,
    pub scopes: Vec<String>,
    /// The sign-in still works.
    pub works: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gh {
    path: PathBuf,
    version: Version,
    read_only: bool,
}

impl Gh {
    /// Looks where Homebrew and others put it. An app that was started from the Dock has a short
    /// `PATH`, so that comes last, except on Windows. `path` is the user's own choice and may be empty.
    pub fn find(path: &str, read_only: bool) -> Result<Self, GhError> {
        let home = std::env::home_dir().unwrap_or_default();
        let path = match path.trim() {
            "" => places(&home).into_iter().find(|p| is_program(p)).ok_or(GhError::Missing)?,
            path => {
                let inside = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\").filter(|_| cfg!(windows)));
                let path = inside.map_or_else(|| PathBuf::from(path), |rest| home.join(rest));
                if is_program(&path) { path } else { return Err(GhError::NotThere(path)) }
            }
        };
        let gh = Self { path, version: Version::default(), read_only };
        let said = gh.run_as(&["--version"], None, None, PATIENCE)?;
        let version = Version::read(&said.text()).ok_or_else(|| GhError::Failed("something else than gh".into()))?;
        Ok(Self { version, ..gh })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn version(&self) -> Version {
        self.version
    }

    pub fn at_least(&self, needs: Version) -> Result<(), GhError> {
        if self.version >= needs { Ok(()) } else { Err(GhError::TooOld { has: self.version, needs }) }
    }

    /// Who is signed in. Asks GitHub whether each sign-in still works, so it takes a moment.
    pub fn accounts(&self) -> Result<Vec<Account>, GhError> {
        #[derive(Deserialize)]
        struct Status {
            #[serde(default)]
            hosts: std::collections::HashMap<String, Vec<One>>,
        }
        #[derive(Deserialize)]
        struct One {
            login: String,
            #[serde(default)]
            active: bool,
            #[serde(default)]
            state: String,
            #[serde(default)]
            scopes: String,
        }
        self.at_least(JSON_STATUS)?;
        let said = self.run_as(&["auth", "status", "--json", "hosts"], None, None, PATIENCE)?;
        if !said.worked() {
            return Err(said.why());
        }
        let status: Status =
            serde_json::from_slice(&said.stdout).map_err(|_| GhError::Failed("a status Oxel can't read".into()))?;
        let list = status.hosts.into_iter().filter(|(host, _)| host == HOST).flat_map(|(_, list)| list);
        let scopes = |text: &str| text.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        Ok(list
            .map(|one| Account {
                scopes: scopes(&one.scopes),
                works: one.state == "success",
                login: one.login,
                active: one.active,
            })
            .collect())
    }

    /// Runs a command as `login`, whichever login is active in gh.
    pub fn run(&self, args: &[&str], stdin: Option<&[u8]>, login: &str) -> Result<Output, GhError> {
        self.run_for(PATIENCE, args, stdin, login)
    }

    /// The same for a command that may take longer, such as an upload.
    pub fn run_for(
        &self,
        patience: Duration,
        args: &[&str],
        stdin: Option<&[u8]>,
        login: &str,
    ) -> Result<Output, GhError> {
        self.check(args, stdin)?;
        let token = self.token(login)?;
        self.run_as(args, stdin, token.as_deref(), patience)
    }

    /// Uploads the files that `args` name, seen from the folder `dir`. Ends early when `go_on` says no.
    pub fn upload(
        &self,
        dir: &Path,
        args: &[&str],
        text: &str,
        login: &str,
        go_on: &dyn Fn() -> bool,
    ) -> Result<Output, GhError> {
        self.at_least(ATTACH)?;
        self.check(args, Some(text.as_bytes()))?;
        let token = self.token(login)?;
        collect(start(&self.path, dir, args, Some(text.as_bytes()), token.as_deref())?, LONG, go_on)
    }

    /// Starts a command that keeps printing. Dropping what this returns ends it.
    pub fn lines(&self, args: &[&str], login: &str) -> Result<Lines, GhError> {
        self.check(args, None)?;
        let token = self.token(login)?;
        Ok(Lines::new(self.start(args, None, token.as_deref())?))
    }

    fn check(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<(), GhError> {
        if self.read_only && changes(args, stdin) { Err(GhError::ReadOnly) } else { Ok(()) }
    }

    /// `None` if gh uses `login` by itself. The environment of a process can be read by the user's
    /// other programs, so a token only goes there when there is no other way.
    fn token(&self, login: &str) -> Result<Option<String>, GhError> {
        let active = self.run_as(&["config", "get", "user", "-h", HOST], None, None, PATIENCE)?;
        if active.worked() && active.text().trim().eq_ignore_ascii_case(login) {
            return Ok(None);
        }
        let user = format!("--user={login}");
        let said = self.run_as(&["auth", "token", "--hostname", HOST, &user], None, None, PATIENCE)?;
        let token = said.text().trim().to_string();
        if said.worked() && !token.is_empty() { Ok(Some(token)) } else { Err(GhError::NotSignedIn(login.into())) }
    }

    fn run_as(
        &self,
        args: &[&str],
        stdin: Option<&[u8]>,
        token: Option<&str>,
        patience: Duration,
    ) -> Result<Output, GhError> {
        collect(self.start(args, stdin, token)?, patience, &|| true)
    }

    fn start(&self, args: &[&str], stdin: Option<&[u8]>, token: Option<&str>) -> Result<Running, GhError> {
        start(&self.path, Path::new("/"), args, stdin, token)
    }
}

fn collect(running: Running, patience: Duration, go_on: &dyn Fn() -> bool) -> Result<Output, GhError> {
    let mut stdout = vec![];
    let end = running.each(patience, go_on, &mut |piece| {
        stdout.extend_from_slice(piece);
        Ok(())
    })?;
    Ok(Output { stdout, ..end })
}

#[cfg(not(windows))]
fn places(home: &Path) -> Vec<PathBuf> {
    let mut places: Vec<PathBuf> =
        vec!["/opt/homebrew/bin/gh".into(), "/usr/local/bin/gh".into(), home.join(".local/bin/gh")];
    places.extend(in_path("gh"));
    places.push("/home/linuxbrew/.linuxbrew/bin/gh".into());
    places
}

/// `PATH` first. The others are for a `gh` that was installed while Oxel runs: Windows only tells new programs.
#[cfg(windows)]
fn places(home: &Path) -> Vec<PathBuf> {
    let known = |name: &str, inner: &str| {
        std::env::var_os(name).map(PathBuf::from).filter(|dir| dir.is_absolute()).map(|dir| dir.join(inner))
    };
    let mut places: Vec<PathBuf> = in_path("gh.exe").filter(|path| path.is_absolute()).collect();
    places.extend(known("ProgramFiles", r"GitHub CLI\gh.exe"));
    places.extend(known("LOCALAPPDATA", r"Microsoft\WinGet\Links\gh.exe"));
    places.push(home.join(r"scoop\shims\gh.exe"));
    places
}

fn in_path(name: &'static str) -> impl Iterator<Item = PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).map(|dir| dir.join(name)).collect::<Vec<_>>().into_iter()
}

fn is_program(path: &Path) -> bool {
    let Ok(about) = path.metadata() else { return false };
    #[cfg(unix)]
    let runs = std::os::unix::fs::PermissionsExt::mode(&about.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let runs = true;
    about.is_file() && runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_versions() {
        let read = |text| Version::read(text);
        assert_eq!(read("gh version 2.106.0 (2026-11-25)\nhttps://…"), Some(Version(2, 106, 0)));
        assert_eq!(read("gh version 2.106.0-12-gabc"), Some(Version(2, 106, 0)));
        assert_eq!(read("git version 2.50.1"), None);
        assert!(Version(2, 9, 0) < JSON_STATUS);
    }

    #[test]
    fn errors_name_the_command_that_helps() {
        let old = GhError::TooOld { has: Version(2, 40, 0), needs: JSON_STATUS };
        assert_eq!(old.to_string(), format!("this needs gh 2.81.0, and yours is 2.40.0. {UPGRADE}"));
        assert!(GhError::NeedsScope("gist".into()).to_string().ends_with("Run `gh auth refresh -s gist`"));
    }
}
