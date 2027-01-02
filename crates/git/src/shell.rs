//! Shells used for commands supplied by the user.
use std::path::PathBuf;

#[cfg(unix)]
pub(crate) fn sh() -> crate::Result<PathBuf> {
    Ok("/bin/sh".into())
}

#[cfg(windows)]
pub(crate) fn sh() -> crate::Result<PathBuf> {
    use std::os::windows::process::CommandExt;

    // Git for Windows normally puts only Git/cmd on PATH. Avoid resolving
    // a bare sh.exe relative to the repository that the command will run in.
    let path = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path).filter(|dir| dir.is_absolute()) {
        if !dir.join("git.exe").is_file() {
            continue;
        }
        for root in dir.ancestors().skip(1).take(2) {
            let shell = root.join("bin/sh.exe");
            if shell.is_file() {
                return Ok(shell);
            }
        }
    }
    // Scoop and Chocolatey install shim `git.exe` binaries away from the Git root.
    // Ask `git --exec-path` for the real installation directory.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if let Ok(output) = std::process::Command::new("git").arg("--exec-path").creation_flags(CREATE_NO_WINDOW).output()
        && output.status.success()
        && let Ok(exec_path) = std::str::from_utf8(&output.stdout)
    {
        let trimmed = exec_path.trim();
        if !trimmed.is_empty()
            && let Some(shell) = sh_from_exec_path(std::path::Path::new(trimmed))
        {
            return Ok(shell);
        }
    }
    let program_files: Vec<PathBuf> =
        ["ProgramFiles", "ProgramFiles(x86)"].into_iter().filter_map(std::env::var_os).map(PathBuf::from).collect();
    if let Some(shell) = sh_from_program_files(&program_files) {
        return Ok(shell);
    }
    Err(crate::GitError::NotFound("Cannot find sh.exe alongside Git for Windows".into()))
}

#[cfg(any(windows, test))]
fn sh_from_exec_path(exec_path: &std::path::Path) -> Option<PathBuf> {
    if !exec_path.is_absolute() {
        return None;
    }
    for root in exec_path.ancestors().take(4) {
        for rel in ["bin/sh.exe", "usr/bin/sh.exe"] {
            let shell = root.join(rel);
            if shell.is_file() {
                return Some(shell);
            }
        }
    }
    None
}

#[cfg(any(windows, test))]
fn sh_from_program_files(roots: &[PathBuf]) -> Option<PathBuf> {
    for root in roots.iter().filter(|dir| dir.is_absolute()) {
        for rel in ["Git/bin/sh.exe", "Git/usr/bin/sh.exe"] {
            let shell = root.join(rel);
            if shell.is_file() {
                return Some(shell);
            }
        }
    }
    None
}

/// The `ssh-keygen` that git signs with. Git for Windows brings its own and leaves it out of `PATH`, where Windows'
/// may be missing.
pub(crate) fn ssh_keygen() -> PathBuf {
    #[cfg(windows)]
    {
        // Finding it can start git, and every key that is shown asks.
        static FOUND: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        if let Some(found) = FOUND.get() {
            return found.clone();
        }
        if let Some(program) = sh().ok().and_then(|shell| ssh_keygen_beside(&shell)) {
            return FOUND.get_or_init(|| program).clone();
        }
    }
    "ssh-keygen".into()
}

/// The shell is in `bin` or `usr/bin` of the Git folder, and the program only in the latter.
#[cfg(any(windows, test))]
fn ssh_keygen_beside(shell: &std::path::Path) -> Option<PathBuf> {
    let folder = shell.parent()?;
    let places = [folder.join("ssh-keygen.exe"), folder.parent()?.join("usr/bin/ssh-keygen.exe")];
    places.into_iter().find(|program| program.is_file())
}

pub(crate) fn login() -> crate::Result<PathBuf> {
    #[cfg(unix)]
    if let Some(shell) = std::env::var_os("SHELL").filter(|s| !s.is_empty()) {
        return Ok(shell.into());
    }
    #[cfg(target_os = "macos")]
    return Ok("/bin/zsh".into());
    #[cfg(not(target_os = "macos"))]
    sh()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn the_program_for_keys_is_the_one_that_came_with_git() {
        let git = tempfile::tempdir().unwrap();
        let program = git.path().join("usr/bin/ssh-keygen.exe");
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        let (outer, inner) = (git.path().join("bin/sh.exe"), git.path().join("usr/bin/sh.exe"));
        assert_eq!(ssh_keygen_beside(&outer), None);
        fs::write(&program, b"").unwrap();
        assert_eq!(ssh_keygen_beside(&outer).as_ref(), Some(&program));
        assert_eq!(ssh_keygen_beside(&inner).as_ref(), Some(&program));
    }

    #[test]
    fn windows_sh_fallbacks_find_shell_from_exec_path_and_program_files() {
        let dir = tempfile::tempdir().unwrap();
        let exec = dir.path().join("scoop/apps/git/current/mingw64/libexec/git-core");
        let sh = dir.path().join("scoop/apps/git/current/bin/sh.exe");
        fs::create_dir_all(&exec).unwrap();
        fs::create_dir_all(sh.parent().unwrap()).unwrap();
        fs::write(&sh, b"").unwrap();
        assert_eq!(sh_from_exec_path(&exec), Some(sh));
        assert_eq!(sh_from_exec_path(std::path::Path::new("relative/git-core")), None);

        let pf = tempfile::tempdir().unwrap();
        let pf_sh = pf.path().join("Git/bin/sh.exe");
        fs::create_dir_all(pf_sh.parent().unwrap()).unwrap();
        fs::write(&pf_sh, b"").unwrap();
        assert_eq!(sh_from_program_files(&[PathBuf::from("relative"), pf.path().to_path_buf()]), Some(pf_sh));
    }
}
