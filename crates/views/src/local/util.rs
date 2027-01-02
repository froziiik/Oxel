//! Shared helpers for local git views: editor launching, default scan roots, error messages, and time formatting.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use git::GitError;

/// A number for a question, to know a late answer. It never comes twice, also not after the page was closed and opened.
pub(super) fn next_question() -> u64 {
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

pub const EDITOR_PRESETS: &[(&str, &str)] = &[
    ("Default text editor", ""),
    ("Zed", "zed {file}:{line}"),
    ("VS Code", "code -g {file}:{line}"),
    ("Cursor", "cursor -g {file}:{line}"),
    ("Sublime Text", "subl {file}:{line}"),
    #[cfg(target_os = "macos")]
    ("Xcode", "xed -l {line} {file}"),
];

/// Default folders to scan when `[git] folders` is empty.
/// Never scans `~` directly, Desktop, Documents, or Downloads to avoid macOS permission prompts.
pub fn scan_roots(configured: &[String]) -> Vec<PathBuf> {
    let home = std::env::home_dir();
    if !configured.is_empty() {
        return configured
            .iter()
            .filter_map(|raw| {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return None;
                }
                let path = expand_tilde(trimmed, home.as_deref());
                path.is_dir().then_some(path)
            })
            .collect();
    }
    let Some(home) = home else {
        return Vec::new();
    };
    // The last two are where Visual Studio and GitHub Desktop put clones on Windows, which asks nobody for permission.
    const CANDIDATES: &[&str] = &[
        "Code",
        "code",
        "Developer",
        "Projects",
        "projects",
        "src",
        "dev",
        "git",
        "repos",
        "work",
        #[cfg(windows)]
        "source\\repos",
        #[cfg(windows)]
        "Documents\\GitHub",
    ];
    let mut seen = std::collections::HashSet::new();
    let mut roots = Vec::new();
    for name in CANDIDATES {
        let path = home.join(name);
        if path.is_dir() {
            // Avoid scanning the same folder twice on case-insensitive macOS APFS/HFS+.
            let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if seen.insert(key) {
                roots.push(path);
            }
        }
    }
    roots
}

pub fn expand_tilde(raw: &str, home: Option<&Path>) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\").filter(|_| cfg!(windows)))
        && let Some(home) = home
    {
        return home.join(rest);
    }
    if raw == "~"
        && let Some(home) = home
    {
        return home.to_path_buf();
    }
    PathBuf::from(raw)
}

/// The text with full commit ids cut to the usual seven characters.
pub fn short_ids(text: &str) -> String {
    let short = |word: &str| match word.len() == 40 && word.bytes().all(|b| b.is_ascii_hexdigit()) {
        true => word[..7].to_string(),
        false => word.to_string(),
    };
    text.split(' ').map(short).collect::<Vec<_>>().join(" ")
}

/// Splits a command string into argv tokens without invoking a shell.
/// Supports single quotes, double quotes, and backslash escapes outside single quotes.
pub fn split_command(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut single_quote = false;
    let mut double_quote = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        if single_quote {
            if c == '\'' {
                single_quote = false;
            } else {
                current.push(c);
            }
        } else if double_quote {
            if c == '"' {
                double_quote = false;
            } else if c == '\\' {
                if let Some(&next) = chars.peek()
                    && matches!(next, '"' | '\\' | '$' | '`')
                {
                    current.push(next);
                    chars.next();
                } else {
                    current.push(c);
                }
            } else {
                current.push(c);
            }
        } else {
            match c {
                '\'' => {
                    single_quote = true;
                    in_token = true;
                }
                '"' => {
                    double_quote = true;
                    in_token = true;
                }
                // Windows has it in its paths.
                '\\' if !cfg!(windows) => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                        in_token = true;
                    }
                }
                c if c.is_whitespace() => {
                    if in_token {
                        tokens.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                _ => {
                    current.push(c);
                    in_token = true;
                }
            }
        }
    }
    if in_token {
        tokens.push(current);
    }
    tokens
}

/// Builds `(program, args)` from an editor template, substituting `{file}` and `{line}`.
/// When `line` is `None`, `:line` suffixes or `-l {line}` flags are omitted cleanly.
pub fn build_editor_command(template: &str, file: &Path, line: Option<usize>) -> Option<(String, Vec<String>)> {
    let parts = split_command(template.trim());
    let (program, rest) = parts.split_first()?;
    let file_str = file.to_string_lossy();
    let mut args = Vec::with_capacity(rest.len());
    let mut had_file = false;
    let mut skip_next = false;

    for (i, token) in rest.iter().enumerate() {
        if skip_next {
            skip_next = false;
            continue;
        }
        if line.is_none() && token == "-l" && rest.get(i + 1).is_some_and(|n| n == "{line}") {
            skip_next = true;
            continue;
        }
        let mut replaced = token.clone();
        if replaced.contains("{file}") {
            had_file = true;
            if line.is_none() {
                replaced = replaced.replace(":{line}", "");
            }
            replaced = replaced.replace("{file}", &file_str);
        }
        if replaced.contains("{line}") {
            match line {
                Some(n) => replaced = replaced.replace("{line}", &n.to_string()),
                None => {
                    replaced = replaced.replace("{line}", "");
                    if replaced.is_empty() {
                        continue;
                    }
                }
            }
        }
        args.push(replaced);
    }

    if !had_file {
        args.push(file_str.into_owned());
    }
    Some((program.clone(), args))
}

/// Without a folder it's looked for in `PATH`, and where Homebrew has it, which an app from the Dock isn't told.
fn resolve_program(program: &str) -> PathBuf {
    let p = Path::new(program);
    if p.components().count() > 1 {
        return p.to_path_buf();
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let extra = if cfg!(windows) { &[][..] } else { &["/opt/homebrew/bin", "/usr/local/bin"] };
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).chain(extra.iter().map(PathBuf::from)).collect();
    program_in(&dirs, program, cfg!(windows)).unwrap_or_else(|| p.to_path_buf())
}

/// On Windows the ending says what can run. VS Code has a `code` for other shells beside its `code.cmd`.
fn program_in(dirs: &[PathBuf], program: &str, windows: bool) -> Option<PathBuf> {
    let endings: &[&str] = match Path::new(program).extension() {
        None if windows => &[".exe", ".cmd", ".bat", ".com"],
        _ => &[""],
    };
    dirs.iter()
        .flat_map(|dir| endings.iter().map(move |ending| dir.join(format!("{program}{ending}"))))
        .find(|p| p.is_file())
}

/// Starts a program without waiting for it.
fn start(command: &mut Command) -> std::io::Result<()> {
    let mut child = command.spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Opens a file or folder in the chosen editor. Without one, files open in the default text editor:
/// plain `open` would run scripts that came with a repository.
pub fn open_in_editor(editor: &str, target: &Path, line: Option<usize>) -> Result<(), String> {
    if editor.trim().is_empty() {
        let mut open = if target.is_dir() { open_folder(target) } else { open_text(target) };
        return start(&mut open).map_err(|e| format!("Could not open {}: {e}", target.display()));
    }
    let Some((program, args)) = build_editor_command(editor, target, line) else {
        return Err("Editor command is empty.".into());
    };
    let mut command = Command::new(resolve_program(&program));
    command.args(&args);
    // A script such as `code.cmd` would show a console until the editor is there. An editor in a console needs it.
    #[cfg(windows)]
    if Path::new(command.get_program())
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
    {
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
    }
    start(&mut command).map_err(|e| format!("Could not start editor \"{program}\": {e}"))
}

fn open_folder(folder: &Path) -> Command {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer.exe"
    } else {
        "xdg-open"
    };
    let mut open = Command::new(program);
    open.arg(folder);
    open
}

/// Always in a text editor, also what the system would run.
fn open_text(file: &Path) -> Command {
    let mut open;
    if cfg!(target_os = "macos") {
        open = Command::new("open");
        open.args(["-t", "--"]);
    } else if cfg!(windows) {
        open = Command::new("notepad.exe");
    } else {
        // The desktop knows its text editor by the name of a `.desktop` file.
        open = Command::new("/bin/sh");
        open.args([
            "-c",
            r#"app="$(xdg-mime query default text/plain)"; [ -n "$app" ] && exec gtk-launch "$app" -- "$1" || exec xdg-open "$1""#,
            "sh",
        ]);
    }
    open.arg(file);
    open
}

/// Plain-English error message and raw git details (when available) for the error bar.
pub fn describe_git_error(err: &GitError) -> (String, Option<String>) {
    match err {
        GitError::NoGit => ("Git is not installed or could not be found in PATH.".into(), None),
        GitError::NoGitLfs => ("Git LFS (git-lfs) is not installed or could not be found in PATH.".into(), None),
        GitError::NotFound(detail) => ("Repository or file could not be found.".into(), Some(detail.clone())),
        GitError::Conflict(detail) => (
            "Git stopped because of conflicts. Resolve the conflicted files, then continue or abort.".into(),
            Some(detail.clone()),
        ),
        GitError::Rejected(detail) => {
            ("Push was rejected because the remote has newer commits.".into(), Some(detail.clone()))
        }
        GitError::Rewritten(detail) => (
            "The remote still has the commits you replaced here. Force push to replace them there too.".into(),
            Some(detail.clone()),
        ),
        GitError::Auth(detail) => {
            ("Git authentication failed. Check your SSH keys or credentials.".into(), Some(detail.clone()))
        }
        GitError::HookFailed(detail) => ("A git hook stopped this operation.".into(), Some(detail.clone())),
        GitError::Signing { why, said } => {
            (format!("Nothing was committed, because signing failed. {why}"), Some(said.clone()))
        }
        GitError::Program { what, said } => (format!("{what} failed."), Some(said.clone())),
        GitError::InvalidInput(detail) => (detail.clone(), None),
        GitError::Changed(_) => {
            ("This file changed since it was shown, so nothing was done. Look at it again.".into(), None)
        }
        GitError::UndoBlocked(detail) => (format!("Cannot undo: {detail}"), None),
        GitError::Command { stderr, .. } if stderr.contains("Your local changes to the following files would be") => {
            let files: Vec<&str> = stderr.lines().filter_map(|l| l.strip_prefix(['\t', ' '])).map(str::trim).collect();
            let what = match &files[..] {
                [file] => format!("Your changes to {file} are"),
                [file, rest @ ..] => format!("Your changes to {file} and {} more are", rest.len()),
                [] => "Your changes are".into(),
            };
            (format!("{what} in the way. Commit or stash them first."), Some(stderr.clone()))
        }
        GitError::Command { what, stderr } => {
            (format!("Git {what} failed."), (!stderr.is_empty()).then(|| stderr.clone()))
        }
        GitError::Io(io) => (format!("File error: {io}"), None),
        GitError::Gix(detail) => ("Could not read repository data.".into(), Some(detail.clone())),
    }
}

/// "3 hours ago" for a time from git.
pub fn ago_unix(unix: i64) -> String {
    if unix <= 0 { String::new() } else { ui::time::ago_unix(unix, ui::time::now()) }
}

/// Shortens a path by replacing the home directory prefix with `~`.
pub fn display_path(path: &Path) -> String {
    if let Some(home) = std::env::home_dir()
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return if rest.as_os_str().is_empty() {
            "~".into()
        } else {
            format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display())
        };
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_never_has_the_number_of_another() {
        let first = next_question();
        assert!(next_question() > first);
    }

    #[test]
    fn splits_commands_with_quotes_and_escapes() {
        assert_eq!(split_command("zed {file}:{line}"), vec!["zed", "{file}:{line}"]);
        assert_eq!(split_command("code -g \"{file}:{line}\""), vec!["code", "-g", "{file}:{line}"]);
        assert_eq!(
            split_command("'/Applications/Sublime Text.app/Contents/SharedSupport/bin/subl' {file}:{line}"),
            vec!["/Applications/Sublime Text.app/Contents/SharedSupport/bin/subl", "{file}:{line}"]
        );
        if cfg!(windows) {
            assert_eq!(
                split_command(r"C:\bin\editor.exe -l {line} {file}"),
                [r"C:\bin\editor.exe", "-l", "{line}", "{file}"]
            );
            assert_eq!(split_command(r#""my editor" -l {line} {file}"#), ["my editor", "-l", "{line}", "{file}"]);
        } else {
            assert_eq!(split_command("my\\ editor  -l   {line} {file}"), vec!["my editor", "-l", "{line}", "{file}"]);
        }
    }

    #[test]
    fn windows_starts_the_script_with_an_ending_that_it_can_run() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["code", "code.cmd", "zed.exe"] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        let dirs = [PathBuf::from("nowhere"), dir.path().to_path_buf()];
        let found = |program: &str, windows| {
            program_in(&dirs, program, windows).map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        };
        assert_eq!(found("code", true).as_deref(), Some("code.cmd"));
        assert_eq!(found("code", false).as_deref(), Some("code"));
        assert_eq!(found("zed", true).as_deref(), Some("zed.exe"));
        assert_eq!(found("code.cmd", true).as_deref(), Some("code.cmd"));
        assert_eq!(found("subl", true), None);
    }

    #[test]
    fn builds_editor_command_with_and_without_line() {
        let path = Path::new("/tmp/my repo/src/main.rs");
        assert_eq!(
            build_editor_command("zed {file}:{line}", path, Some(42)),
            Some(("zed".into(), vec!["/tmp/my repo/src/main.rs:42".into()]))
        );
        assert_eq!(
            build_editor_command("zed {file}:{line}", path, None),
            Some(("zed".into(), vec!["/tmp/my repo/src/main.rs".into()]))
        );
        assert_eq!(
            build_editor_command("xed -l {line} {file}", path, Some(7)),
            Some(("xed".into(), vec!["-l".into(), "7".into(), "/tmp/my repo/src/main.rs".into()]))
        );
        assert_eq!(
            build_editor_command("xed -l {line} {file}", path, None),
            Some(("xed".into(), vec!["/tmp/my repo/src/main.rs".into()]))
        );
        assert_eq!(
            build_editor_command("code", path, None),
            Some(("code".into(), vec!["/tmp/my repo/src/main.rs".into()]))
        );
    }

    #[test]
    fn commit_ids_are_short_in_sentences() {
        assert_eq!(short_ids(&format!("rebase onto {}", "a6fe8295fc".repeat(4))), "rebase onto a6fe829");
        assert_eq!(short_ids(&"ø".repeat(20)), "ø".repeat(20));
        assert_eq!(short_ids("merge feat/ø"), "merge feat/ø");
    }

    #[test]
    fn changes_in_the_way_of_a_merge_are_named() {
        let said = |files: &str| {
            let stderr = format!(
                "error: Your local changes to the following files would be overwritten by merge:\n{files}Merge with strategy ort failed."
            );
            describe_git_error(&GitError::Command { what: "merge".into(), stderr }).0
        };
        assert_eq!(said("  staged.txt\n"), "Your changes to staged.txt are in the way. Commit or stash them first.");
        assert_eq!(
            said("\ta b\n\tc\n\td\n"),
            "Your changes to a b and 2 more are in the way. Commit or stash them first."
        );
    }
}
