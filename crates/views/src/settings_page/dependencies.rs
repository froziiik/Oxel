//! Checks whether Git, Git LFS and GitHub CLI are installed, and offers to install missing ones
//! with whatever package manager is available on this system.

use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use gpui_kit::{prelude::*, *};
use ui::{ActiveLook, Button, ButtonVariants, Disableable, Octicon, Spinner, color, octicon};

use super::rows::{card, group, page};
use crate::{
    Route,
    bits::{hstack, vstack},
    hub,
    route::AppSettings,
    terminal,
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const PROBE_CAP_BYTES: usize = 8 * 1024;
const INSTALL_CAP_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Tool {
    Git,
    GitLfs,
    Gh,
}

impl Tool {
    const ALL: [Self; 3] = [Self::Git, Self::GitLfs, Self::Gh];

    fn id(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::GitLfs => "git-lfs",
            Self::Gh => "gh",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Git => "Git",
            Self::GitLfs => "Git LFS",
            Self::Gh => "GitHub CLI (gh)",
        }
    }

    fn required(self) -> bool {
        matches!(self, Self::Git)
    }

    fn purpose(self) -> &'static str {
        match self {
            Self::Git => "Required for local repositories, cloning, committing, diffs and wikis.",
            Self::GitLfs => "Optional. Needed for repositories that store large files with Git LFS.",
            Self::Gh => {
                "Optional. Used for organizations that restrict OAuth apps, live pull request events and gh-backed features."
            }
        }
    }

    fn download_url(self) -> &'static str {
        match self {
            Self::Git => "https://git-scm.com/downloads",
            Self::GitLfs => "https://git-lfs.com",
            Self::Gh => "https://cli.github.com",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ToolStatus {
    Installed { version: String, path: PathBuf },
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PackageManagerKind {
    Brew,
    MacPorts,
    Apt,
    Dnf,
    Pacman,
    Zypper,
    Apk,
    Winget,
    Scoop,
    Choco,
}

impl PackageManagerKind {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Brew => "Homebrew",
            Self::MacPorts => "MacPorts",
            Self::Apt => "APT",
            Self::Dnf => "DNF",
            Self::Pacman => "Pacman",
            Self::Zypper => "Zypper",
            Self::Apk => "APK",
            Self::Winget => "winget",
            Self::Scoop => "Scoop",
            Self::Choco => "Chocolatey",
        }
    }

    fn binary(self) -> &'static str {
        match self {
            Self::Brew => "brew",
            Self::MacPorts => "port",
            Self::Apt => "apt-get",
            Self::Dnf => "dnf",
            Self::Pacman => "pacman",
            Self::Zypper => "zypper",
            Self::Apk => "apk",
            Self::Winget => "winget",
            Self::Scoop => "scoop",
            Self::Choco => "choco",
        }
    }

    /// Package managers that require `sudo` or interactive elevation open in the user's terminal
    /// so they can prompt for a password safely.
    pub(crate) fn needs_terminal(self) -> bool {
        matches!(self, Self::MacPorts | Self::Apt | Self::Dnf | Self::Pacman | Self::Zypper | Self::Apk | Self::Choco)
    }

    pub(crate) fn package_name(self, tool: Tool) -> &'static str {
        match (self, tool) {
            (Self::Winget, Tool::Git) => "Git.Git",
            (Self::Winget, Tool::GitLfs) => "GitHub.GitLFS",
            (Self::Winget, Tool::Gh) => "GitHub.cli",
            (Self::Pacman | Self::Apk, Tool::Gh) => "github-cli",
            (_, Tool::Git) => "git",
            (_, Tool::GitLfs) => "git-lfs",
            (_, Tool::Gh) => "gh",
        }
    }

    /// Arguments passed directly to the package manager binary (without `sudo`).
    pub(crate) fn direct_args(self, tool: Tool) -> Vec<&'static str> {
        let pkg = self.package_name(tool);
        match self {
            Self::Brew => vec!["install", pkg],
            Self::MacPorts => vec!["install", pkg],
            Self::Apt => vec!["install", "-y", pkg],
            Self::Dnf => vec!["install", "-y", pkg],
            Self::Pacman => vec!["-S", "--noconfirm", pkg],
            Self::Zypper => vec!["install", "-y", pkg],
            Self::Apk => vec!["add", pkg],
            Self::Winget => vec![
                "install",
                "--id",
                pkg,
                "-e",
                "--source",
                "winget",
                "--accept-package-agreements",
                "--accept-source-agreements",
            ],
            Self::Scoop => vec!["install", pkg],
            Self::Choco => vec!["install", pkg, "-y"],
        }
    }

    /// Full argv for launching inside the user's terminal.
    pub(crate) fn terminal_argv(self, tool: Tool) -> Vec<OsString> {
        let mut argv: Vec<OsString> = Vec::new();
        if matches!(self, Self::MacPorts | Self::Apt | Self::Dnf | Self::Pacman | Self::Zypper | Self::Apk) {
            argv.push(OsString::from("sudo"));
        }
        argv.push(OsString::from(self.binary()));
        argv.extend(self.direct_args(tool).into_iter().map(OsString::from));
        argv
    }

    /// Human-readable command shown in the UI and copied to the clipboard.
    pub(crate) fn display_command(self, tool: Tool) -> String {
        let pkg = self.package_name(tool);
        match self {
            Self::Brew => format!("brew install {pkg}"),
            Self::MacPorts => format!("sudo port install {pkg}"),
            Self::Apt => format!("sudo apt-get install -y {pkg}"),
            Self::Dnf => format!("sudo dnf install -y {pkg}"),
            Self::Pacman => format!("sudo pacman -S --noconfirm {pkg}"),
            Self::Zypper => format!("sudo zypper install -y {pkg}"),
            Self::Apk => format!("sudo apk add {pkg}"),
            Self::Winget => format!("winget install --id {pkg} -e --source winget"),
            Self::Scoop => format!("scoop install {pkg}"),
            Self::Choco => format!("choco install {pkg} -y"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PackageManager {
    pub kind: PackageManagerKind,
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
struct ProbeResult {
    tools: [(Tool, ToolStatus); 3],
    managers: Vec<PackageManager>,
}

#[derive(Debug, Clone)]
enum InstallState {
    Running { manager: PackageManagerKind },
    Done { message: String, ok: bool, detail: Option<String> },
}

pub struct Dependencies {
    checking: bool,
    generation: u64,
    statuses: HashMap<Tool, ToolStatus>,
    managers: Vec<PackageManager>,
    selected_manager: Option<PackageManagerKind>,
    installs: HashMap<Tool, InstallState>,
}

impl Dependencies {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            checking: false,
            generation: 0,
            statuses: HashMap::new(),
            managers: Vec::new(),
            selected_manager: None,
            installs: HashMap::new(),
        };
        this.check(cx);
        this
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.checking = true;
        let gh_path = hub(cx).read(cx).settings.gh.path.clone();
        let work = cx.background_spawn(async move { probe_all(&gh_path) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.checking = false;
                for (tool, status) in result.tools {
                    if matches!(status, ToolStatus::Installed { .. }) {
                        // Clear stale install notices once the tool is detected.
                        if matches!(this.installs.get(&tool), Some(InstallState::Done { ok: true, .. })) {
                            this.installs.remove(&tool);
                        }
                    }
                    this.statuses.insert(tool, status);
                }
                this.managers = result.managers;
                if !this.managers.iter().any(|m| Some(m.kind) == this.selected_manager) {
                    this.selected_manager = this.managers.first().map(|m| m.kind);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn active_manager(&self) -> Option<&PackageManager> {
        self.selected_manager
            .and_then(|kind| self.managers.iter().find(|m| m.kind == kind))
            .or_else(|| self.managers.first())
    }

    fn any_installing(&self) -> bool {
        self.installs.values().any(|s| matches!(s, InstallState::Running { .. }))
    }

    fn install(&mut self, tool: Tool, cx: &mut Context<Self>) {
        if self.any_installing() {
            return;
        }
        let Some(manager) = self.active_manager().cloned() else {
            return;
        };

        if manager.kind.needs_terminal() {
            let argv = manager.kind.terminal_argv(tool);
            let refs: Vec<&OsStr> = argv.iter().map(OsString::as_os_str).collect();
            let folder = std::env::home_dir().unwrap_or_else(|| PathBuf::from("."));
            match terminal::run(&folder, &refs) {
                Ok(()) => {
                    self.installs.insert(
                        tool,
                        InstallState::Done {
                            message: format!(
                                "Opened {} in your terminal. Click Check again once it finishes.",
                                manager.kind.name()
                            ),
                            ok: true,
                            detail: None,
                        },
                    );
                }
                Err(err) => {
                    self.installs.insert(
                        tool,
                        InstallState::Done {
                            message: format!("Could not open a terminal: {err}"),
                            ok: false,
                            detail: Some(manager.kind.display_command(tool)),
                        },
                    );
                }
            }
            cx.notify();
            return;
        }

        self.installs.insert(tool, InstallState::Running { manager: manager.kind });
        let gh_enabled = hub(cx).read(cx).settings.gh.enabled;
        let work = cx.background_spawn(async move { run_direct_install(&manager, tool) });
        cx.spawn(async move |this, cx| {
            let outcome = work.await;
            let _ = this.update(cx, |this, cx| match outcome {
                Ok(note) => {
                    this.installs.insert(
                        tool,
                        InstallState::Done {
                            message: note.unwrap_or_else(|| format!("Installed {}.", tool.name())),
                            ok: true,
                            detail: None,
                        },
                    );
                    if tool == Tool::Gh && gh_enabled {
                        hub(cx).read(cx).engine.look_for_gh();
                    }
                    this.check(cx);
                }
                Err((message, detail)) => {
                    this.installs.insert(tool, InstallState::Done { message, ok: false, detail });
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn render_manager_bar(&self, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let refresh = Button::new("check-dependencies")
            .small()
            .icon(Octicon::Sync)
            .accessibility_label("Check dependencies again")
            .label("Check again")
            .disabled(self.checking || self.any_installing())
            .on_click(cx.listener(|this, _, _, cx| this.check(cx)));

        let left: Div = if self.checking && self.statuses.is_empty() {
            hstack(8.)
                .child(Spinner::new())
                .child(div().text_color(color(p.fg_muted)).child("Checking installed tools…"))
        } else if self.managers.is_empty() {
            div()
                .text_color(color(p.fg_muted))
                .child("No supported package manager was found. Install missing tools manually, then check again.")
        } else if self.managers.len() == 1 {
            let m = &self.managers[0];
            div().text_color(color(p.fg_muted)).child(format!(
                "Package manager: {} ({})",
                m.kind.name(),
                m.path.display()
            ))
        } else {
            let selected = self.active_manager().map(|m| m.kind);
            let pills = self.managers.iter().enumerate().map(|(i, m)| {
                let active = Some(m.kind) == selected;
                let kind = m.kind;
                div()
                    .id(("dep-pm", i))
                    .role(Role::Button)
                    .aria_label(m.kind.name())
                    .aria_selected(active)
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color(if active { p.border_accent_emphasis } else { p.border_default }))
                    .bg(color(if active { p.bg_accent_muted } else { p.bg_default }))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.any_installing() {
                            this.selected_manager = Some(kind);
                            cx.notify();
                        }
                    }))
                    .child(m.kind.name())
            });
            hstack(8.).flex_wrap().child(div().text_color(color(p.fg_muted)).child("Package manager:")).children(pills)
        };

        hstack(12.).justify_between().child(left.flex_1().min_w_0()).child(refresh)
    }

    fn render_tool(&self, tool: Tool, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let status = self.statuses.get(&tool);
        let install_state = self.installs.get(&tool);
        let installing = matches!(install_state, Some(InstallState::Running { .. }));
        let manager = self.active_manager();

        let status_icon: AnyElement = if installing || (self.checking && status.is_none()) {
            Spinner::new().into_any_element()
        } else {
            match status {
                Some(ToolStatus::Installed { .. }) => {
                    octicon(Octicon::CheckCircle, p.fg_success).flex_none().into_any_element()
                }
                Some(ToolStatus::Missing) => {
                    let tone = if tool.required() { p.fg_danger } else { p.fg_attention };
                    octicon(Octicon::Alert, tone).flex_none().into_any_element()
                }
                None => Spinner::new().into_any_element(),
            }
        };

        let badge_text = if tool.required() { "Required" } else { "Optional" };
        let badge = div()
            .px(px(6.))
            .py(px(1.))
            .rounded(px(999.))
            .border_1()
            .border_color(color(p.border_muted))
            .text_size(px(12.))
            .text_color(color(p.fg_muted))
            .child(badge_text);

        let mut actions = hstack(6.).flex_none();

        if tool == Tool::Gh {
            let link = Button::new("dep-open-gh-access")
                .small()
                .accessibility_label("Open GitHub access settings")
                .label("GitHub access")
                .on_click(|_, _, cx| {
                    hub(cx).clone().update(cx, |h, cx| h.open(0, Route::Settings(AppSettings::Access), false, cx));
                });
            actions = actions.child(link);
        }

        if matches!(status, Some(ToolStatus::Missing)) && !installing {
            if let Some(pm) = manager {
                let cmd = pm.kind.display_command(tool);
                let install_label = if pm.kind.needs_terminal() {
                    format!("Install in Terminal ({})", pm.kind.name())
                } else {
                    format!("Install with {}", pm.kind.name())
                };
                let install_icon = if pm.kind.needs_terminal() { Octicon::Terminal } else { Octicon::Download };
                let install_btn = Button::new(SharedString::from(format!("install-{}", tool.id())))
                    .small()
                    .primary()
                    .icon(install_icon)
                    .accessibility_label(format!("Install {} with {}", tool.name(), pm.kind.name()))
                    .label(install_label)
                    .disabled(self.checking || self.any_installing())
                    .on_click(cx.listener(move |this, _, _, cx| this.install(tool, cx)));
                let copy_btn = Button::new(SharedString::from(format!("copy-install-{}", tool.id())))
                    .small()
                    .icon(Octicon::Copy)
                    .accessibility_label(format!("Copy install command for {}", tool.name()))
                    .label("Copy")
                    .tooltip(format!("Copy `{cmd}`"))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                    });
                actions = actions.child(install_btn).child(copy_btn);
            } else {
                let url = tool.download_url().to_string();
                let copy_url = Button::new(SharedString::from(format!("copy-url-{}", tool.id())))
                    .small()
                    .icon(Octicon::Copy)
                    .accessibility_label(format!("Copy download link for {}", tool.name()))
                    .label("Copy link")
                    .tooltip(url.clone())
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                    });
                actions = actions.child(copy_url);
            }
        }

        let head = hstack(8.)
            .justify_between()
            .child(
                hstack(8.)
                    .flex_1()
                    .min_w_0()
                    .child(status_icon)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(tool.name()))
                    .child(badge),
            )
            .child(actions);

        let detail_line: Option<Div> = match status {
            Some(ToolStatus::Installed { version, path }) => Some(
                div()
                    .font_family(cx.look().code_font.clone())
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .truncate()
                    .child(format!("Version {version} · {}", path.display())),
            ),
            Some(ToolStatus::Missing) => {
                let hint = if let Some(pm) = manager {
                    format!("Not installed · {}", pm.kind.display_command(tool))
                } else {
                    format!("Not installed · {}", tool.download_url())
                };
                Some(
                    div()
                        .font_family(cx.look().code_font.clone())
                        .text_size(px(12.))
                        .text_color(color(if tool.required() { p.fg_danger } else { p.fg_attention }))
                        .truncate()
                        .child(hint),
                )
            }
            None => None,
        };

        let feedback: Option<Div> = match install_state {
            Some(InstallState::Running { manager }) => {
                Some(hstack(8.).text_size(px(12.)).text_color(color(p.fg_muted)).child(Spinner::new()).child(format!(
                    "Installing {} via {}…",
                    tool.name(),
                    manager.name()
                )))
            }
            Some(InstallState::Done { message, ok, detail }) => {
                let tone = if *ok { p.fg_success } else { p.fg_danger };
                let mut box_div =
                    vstack(4.).text_size(px(12.)).child(div().text_color(color(tone)).child(message.clone()));
                if let Some(detail) = detail {
                    box_div = box_div.child(
                        div()
                            .p(px(8.))
                            .rounded(px(4.))
                            .bg(color(p.bg_default))
                            .border_1()
                            .border_color(color(p.border_muted))
                            .font_family(cx.look().code_font.clone())
                            .text_size(px(12.))
                            .text_color(color(p.fg_muted))
                            .child(detail.clone()),
                    );
                }
                Some(box_div)
            }
            None => None,
        };

        card(12., p.bg_muted, p.border_default, vstack(6.))
            .child(head)
            .child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(tool.purpose()))
            .children(detail_line)
            .children(feedback)
    }
}

impl Render for Dependencies {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let manager_bar = self.render_manager_bar(cx);
        let cards: Vec<Div> = Tool::ALL.into_iter().map(|tool| self.render_tool(tool, cx)).collect();
        let tools_group = group("Dependencies", cx).child(manager_bar).children(cards);
        page("dependencies-settings", [tools_group], cx)
    }
}

// ---------------------------------------------------------------------------
// Probing & installation (runs on background threads)
// ---------------------------------------------------------------------------

fn probe_all(gh_custom_path: &str) -> ProbeResult {
    let extra_path = augmented_path();
    let git_status = probe_git(extra_path.as_deref());
    let lfs_status = probe_git_lfs(extra_path.as_deref());
    let gh_status = probe_gh(gh_custom_path, extra_path.as_deref());
    let managers = detect_package_managers();
    ProbeResult { tools: [(Tool::Git, git_status), (Tool::GitLfs, lfs_status), (Tool::Gh, gh_status)], managers }
}

fn run_direct_install(manager: &PackageManager, tool: Tool) -> Result<Option<String>, (String, Option<String>)> {
    let extra_path = augmented_path();
    let args = manager.kind.direct_args(tool);
    let out = run_capped(&manager.path, &args, extra_path.as_deref(), INSTALL_TIMEOUT, INSTALL_CAP_BYTES)
        .map_err(|err| (format!("Could not run {}: {err}", manager.kind.name()), None))?;

    if !out.success {
        let combined = combine_output(&out.stdout, &out.stderr);
        let tail = last_lines(&combined, 12);
        return Err((
            format!("{} failed to install {}.", manager.kind.name(), tool.name()),
            (!tail.is_empty()).then_some(tail),
        ));
    }

    // After installing git-lfs, run `git lfs install` so global smudge/clean filters are configured.
    if tool == Tool::GitLfs
        && let Some(git_path) = find_git_binary()
    {
        let lfs_setup =
            run_capped(&git_path, &["lfs", "install"], extra_path.as_deref(), PROBE_TIMEOUT, PROBE_CAP_BYTES);
        if let Ok(setup) = lfs_setup
            && !setup.success
        {
            return Ok(Some(
                "Installed Git LFS. Run `git lfs install` in a terminal to enable global Git filters.".into(),
            ));
        }
    }

    Ok(None)
}

fn probe_git(extra_path: Option<&OsStr>) -> ToolStatus {
    let Some(path) = find_git_binary() else {
        return ToolStatus::Missing;
    };
    let Ok(out) = run_capped(&path, &["--version"], extra_path, PROBE_TIMEOUT, PROBE_CAP_BYTES) else {
        return ToolStatus::Missing;
    };
    if !out.success {
        return ToolStatus::Missing;
    }
    match parse_git_version(&out.stdout) {
        Some(version) => ToolStatus::Installed { version, path },
        None => ToolStatus::Missing,
    }
}

fn probe_git_lfs(extra_path: Option<&OsStr>) -> ToolStatus {
    let Some(path) = find_binary("git-lfs", &extra_search_dirs()) else {
        return ToolStatus::Missing;
    };
    let Ok(out) = run_capped(&path, &["version"], extra_path, PROBE_TIMEOUT, PROBE_CAP_BYTES) else {
        return ToolStatus::Missing;
    };
    if !out.success {
        return ToolStatus::Missing;
    }
    match parse_git_lfs_version(&out.stdout) {
        Some(version) => ToolStatus::Installed { version, path },
        None => ToolStatus::Missing,
    }
}

fn probe_gh(custom_path: &str, extra_path: Option<&OsStr>) -> ToolStatus {
    let path = match custom_path.trim() {
        "" => find_binary("gh", &extra_search_dirs()),
        raw => {
            let expanded = raw
                .strip_prefix("~/")
                .or_else(|| raw.strip_prefix("~\\").filter(|_| cfg!(windows)))
                .and_then(|rest| std::env::home_dir().map(|h| h.join(rest)))
                .unwrap_or_else(|| PathBuf::from(raw));
            is_program(&expanded).then_some(expanded)
        }
    };
    let Some(path) = path else {
        return ToolStatus::Missing;
    };
    let Ok(out) = run_capped(&path, &["--version"], extra_path, PROBE_TIMEOUT, PROBE_CAP_BYTES) else {
        return ToolStatus::Missing;
    };
    if !out.success {
        return ToolStatus::Missing;
    }
    match parse_gh_version(&out.stdout) {
        Some(version) => ToolStatus::Installed { version, path },
        None => ToolStatus::Missing,
    }
}

fn find_git_binary() -> Option<PathBuf> {
    let candidates = candidate_paths("git", &extra_search_dirs());
    for path in candidates {
        if !is_program(&path) {
            continue;
        }
        // On macOS, `/usr/bin/git` is an xcrun shim that opens a GUI install prompt when Command Line
        // Tools are missing. Check `xcode-select -p` first so we never trigger that dialog.
        #[cfg(target_os = "macos")]
        if path == Path::new("/usr/bin/git") && !macos_clt_installed() {
            continue;
        }
        return Some(path);
    }
    None
}

#[cfg(target_os = "macos")]
fn macos_clt_installed() -> bool {
    run_capped(Path::new("/usr/bin/xcode-select"), &["-p"], None, PROBE_TIMEOUT, 1024)
        .is_ok_and(|out| out.success && !out.stdout.trim().is_empty())
}

fn detect_package_managers() -> Vec<PackageManager> {
    let dirs = extra_search_dirs();
    let order: &[PackageManagerKind] = if cfg!(target_os = "macos") {
        &[PackageManagerKind::Brew, PackageManagerKind::MacPorts]
    } else if cfg!(windows) {
        &[PackageManagerKind::Winget, PackageManagerKind::Scoop, PackageManagerKind::Choco]
    } else {
        &[
            PackageManagerKind::Apt,
            PackageManagerKind::Dnf,
            PackageManagerKind::Pacman,
            PackageManagerKind::Zypper,
            PackageManagerKind::Apk,
            PackageManagerKind::Brew,
        ]
    };
    order
        .iter()
        .filter_map(|&kind| find_binary(kind.binary(), &dirs).map(|path| PackageManager { kind, path }))
        .collect()
}

fn extra_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
        dirs.push(PathBuf::from("/opt/local/bin"));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        dirs.push(PathBuf::from("/home/linuxbrew/.linuxbrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    if let Some(home) = std::env::home_dir() {
        dirs.push(home.join(".local/bin"));
        #[cfg(windows)]
        dirs.push(home.join("scoop").join("shims"));
    }
    // Windows tells only new programs of a changed `PATH`, so Oxel looks itself for what was just installed.
    #[cfg(windows)]
    for (variable, inner) in [
        ("ProgramFiles", r"Git\cmd"),
        ("ProgramFiles", r"Git\bin"),
        ("ProgramFiles", "Git LFS"),
        ("ProgramFiles", "GitHub CLI"),
        ("LOCALAPPDATA", r"Programs\Git\cmd"),
        ("LOCALAPPDATA", r"Microsoft\WinGet\Links"),
    ] {
        dirs.extend(std::env::var_os(variable).map(|base| PathBuf::from(base).join(inner)).filter(|d| d.is_absolute()));
    }
    dirs
}

/// Scoop is a PowerShell script, and the `scoop.cmd` beside it is what other programs can start.
fn file_name(binary: &str, windows: bool) -> String {
    match binary {
        _ if !windows => binary.to_string(),
        "scoop" => "scoop.cmd".into(),
        _ => format!("{binary}.exe"),
    }
}

fn candidate_paths(binary: &str, extra_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let name = file_name(binary, cfg!(windows));
    let mut out: Vec<PathBuf> = extra_dirs.iter().map(|d| d.join(&name)).collect();
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(&name);
            if !out.contains(&candidate) {
                out.push(candidate);
            }
        }
    }
    out
}

fn find_binary(binary: &str, extra_dirs: &[PathBuf]) -> Option<PathBuf> {
    candidate_paths(binary, extra_dirs).into_iter().find(|p| is_program(p))
}

fn augmented_path() -> Option<OsString> {
    let mut dirs: Vec<PathBuf> =
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    let mut changed = false;
    for extra in extra_search_dirs() {
        if !dirs.iter().any(|d| d == &extra) {
            dirs.push(extra);
            changed = true;
        }
    }
    if changed { std::env::join_paths(dirs).ok() } else { None }
}

fn is_program(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else { return false };
    #[cfg(unix)]
    let executable = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let executable = true;
    meta.is_file() && executable
}

pub(crate) fn parse_git_version(text: &str) -> Option<String> {
    let first = text.lines().next()?.trim();
    let rest = first.strip_prefix("git version ")?;
    let ver = rest.split_whitespace().next()?;
    (!ver.is_empty()).then(|| ver.to_string())
}

pub(crate) fn parse_git_lfs_version(text: &str) -> Option<String> {
    let first = text.lines().next()?.trim();
    let rest = first.strip_prefix("git-lfs/")?;
    let ver = rest.split_whitespace().next()?;
    (!ver.is_empty()).then(|| ver.to_string())
}

pub(crate) fn parse_gh_version(text: &str) -> Option<String> {
    let first = text.lines().next()?.trim();
    let rest = first.strip_prefix("gh version ")?;
    let ver = rest.split_whitespace().next()?;
    (!ver.is_empty()).then(|| ver.to_string())
}

fn combine_output(stdout: &str, stderr: &str) -> String {
    match (stdout.trim().is_empty(), stderr.trim().is_empty()) {
        (true, true) => String::new(),
        (false, true) => stdout.trim().to_string(),
        (true, false) => stderr.trim().to_string(),
        (false, false) => format!("{}\n{}", stdout.trim(), stderr.trim()),
    }
}

fn last_lines(text: &str, limit: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = lines.len().saturating_sub(limit);
    lines[start..].join("\n")
}

struct CmdOutput {
    success: bool,
    stdout: String,
    stderr: String,
}

/// Ensures a spawned child process is always killed and reaped on drop, error, or panic.
struct ChildGuard {
    child: Option<Child>,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child: Some(child) }
    }

    fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        match &mut self.child {
            Some(c) => {
                let status = c.try_wait()?;
                if status.is_some() {
                    self.child = None;
                }
                Ok(status)
            }
            None => Ok(None),
        }
    }

    fn kill_and_reap(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill_and_reap();
    }
}

fn read_capped<R: Read>(mut reader: R, limit: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let remaining = limit.saturating_sub(out.len());
                if remaining > 0 {
                    out.extend_from_slice(&buf[..n.min(remaining)]);
                }
            }
        }
    }
    out
}

fn run_capped(
    program: &Path,
    args: &[&str],
    extra_path: Option<&OsStr>,
    timeout: Duration,
    max_bytes: usize,
) -> Result<CmdOutput, String> {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000); // CREATE_NO_WINDOW
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).env("LC_ALL", "C");
    if let Some(path) = extra_path {
        cmd.env("PATH", path);
    }

    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let mut guard = ChildGuard::new(child);

    let out_handle = thread::spawn(move || stdout_pipe.map(|p| read_capped(p, max_bytes)).unwrap_or_default());
    let err_handle = thread::spawn(move || stderr_pipe.map(|p| read_capped(p, max_bytes)).unwrap_or_default());

    let deadline = Instant::now() + timeout;
    let status = loop {
        match guard.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    guard.kill_and_reap();
                    break Err(format!("timed out after {} seconds", timeout.as_secs()));
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(err) => {
                guard.kill_and_reap();
                break Err(err.to_string());
            }
        }
    };

    // What the stopped program started can keep its output open for long, so don't wait for that.
    let status = status?;
    let stdout_bytes = out_handle.join().unwrap_or_default();
    let stderr_bytes = err_handle.join().unwrap_or_default();
    Ok(CmdOutput {
        success: status.success(),
        stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;
    use crate::{Page, Route, route::AppSettings, settings_page::SettingsPage};

    #[test]
    fn parses_git_git_lfs_and_gh_versions() {
        assert_eq!(parse_git_version("git version 2.49.0 (Apple Git-154)\n"), Some("2.49.0".into()));
        assert_eq!(parse_git_version("git version 2.47.1.windows.1"), Some("2.47.1.windows.1".into()));
        assert_eq!(parse_git_version("not git"), None);

        assert_eq!(parse_git_lfs_version("git-lfs/3.5.1 (GitHub; darwin arm64; go 1.22.1)\n"), Some("3.5.1".into()));
        assert_eq!(parse_git_lfs_version("git-lfs/"), None);

        assert_eq!(
            parse_gh_version("gh version 2.67.0 (2025-02-11)\nhttps://github.com/cli/cli/releases/tag/v2.67.0"),
            Some("2.67.0".into())
        );
        assert_eq!(parse_gh_version("git version 2.49.0"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_timeout_counts_for_what_the_program_started_too() {
        let start = Instant::now();
        let args = ["-c", "sleep 4; true"];
        let out = run_capped(Path::new("/bin/sh"), &args, None, Duration::from_millis(200), PROBE_CAP_BYTES);
        assert!(out.is_err_and(|e| e.starts_with("timed out")));
        assert!(start.elapsed() < Duration::from_secs(3), "waited for {:?}", start.elapsed());
    }

    #[test]
    fn package_manager_commands_match_each_tool_and_elevation_rule() {
        assert_eq!(PackageManagerKind::Brew.display_command(Tool::Git), "brew install git");
        assert_eq!(PackageManagerKind::Brew.display_command(Tool::GitLfs), "brew install git-lfs");
        assert_eq!(PackageManagerKind::Brew.display_command(Tool::Gh), "brew install gh");
        assert!(!PackageManagerKind::Brew.needs_terminal());

        assert_eq!(PackageManagerKind::Apt.display_command(Tool::Git), "sudo apt-get install -y git");
        assert_eq!(PackageManagerKind::Apt.display_command(Tool::GitLfs), "sudo apt-get install -y git-lfs");
        assert_eq!(PackageManagerKind::Apt.display_command(Tool::Gh), "sudo apt-get install -y gh");
        assert!(PackageManagerKind::Apt.needs_terminal());
        assert_eq!(
            PackageManagerKind::Apt.terminal_argv(Tool::GitLfs),
            vec![
                OsString::from("sudo"),
                OsString::from("apt-get"),
                OsString::from("install"),
                OsString::from("-y"),
                OsString::from("git-lfs"),
            ]
        );

        assert_eq!(PackageManagerKind::Pacman.display_command(Tool::Gh), "sudo pacman -S --noconfirm github-cli");
        assert_eq!(
            PackageManagerKind::Winget.display_command(Tool::GitLfs),
            "winget install --id GitHub.GitLFS -e --source winget"
        );
        assert!(!PackageManagerKind::Winget.needs_terminal());
    }

    #[test]
    fn last_lines_keeps_only_the_trailing_non_empty_lines() {
        let text = "\nline 1\n\nline 2\nline 3\nline 4\n";
        assert_eq!(last_lines(text, 2), "line 3\nline 4");
        assert_eq!(last_lines(text, 10), "line 1\nline 2\nline 3\nline 4");
    }

    #[cfg(windows)]
    #[test]
    fn a_tool_is_looked_for_where_its_installer_puts_it() {
        let programs = PathBuf::from(std::env::var_os("ProgramFiles").unwrap());
        let dirs = extra_search_dirs();
        for folder in [r"Git\cmd", "Git LFS", "GitHub CLI"] {
            assert!(dirs.contains(&programs.join(folder)), "{folder}");
        }
    }

    #[test]
    fn scoop_is_a_script_and_other_programs_are_not() {
        assert_eq!(file_name("scoop", true), "scoop.cmd");
        assert_eq!(file_name("winget", true), "winget.exe");
        assert_eq!(file_name("choco", true), "choco.exe");
        assert_eq!(file_name("brew", false), "brew");
    }

    /// The same files that Scoop's installer leaves, with a stand-in for what they start.
    #[cfg(windows)]
    #[test]
    fn scoop_is_found_and_installs_through_its_script() {
        let shims = tempfile::Builder::new().prefix("scoop shims").tempdir().unwrap();
        for script in ["scoop", "scoop.ps1"] {
            std::fs::write(shims.path().join(script), "").unwrap();
        }
        let dirs = [shims.path().to_path_buf()];
        let script = shims.path().join("scoop.cmd");
        std::fs::write(&script, "@echo off\r\necho got %*\r\nexit /b 0\r\n").unwrap();

        let path = find_binary(PackageManagerKind::Scoop.binary(), &dirs).unwrap();
        assert_eq!(path, script);
        let args = PackageManagerKind::Scoop.direct_args(Tool::GitLfs);
        let out = run_capped(&path, &args, None, PROBE_TIMEOUT, PROBE_CAP_BYTES).unwrap();
        assert!(out.success, "{}", out.stderr);
        assert_eq!(out.stdout.trim(), "got install git-lfs");

        std::fs::write(&script, "@exit /b 1\r\n").unwrap();
        assert!(!run_capped(&path, &args, None, PROBE_TIMEOUT, PROBE_CAP_BYTES).unwrap().success);
    }

    #[gpui_kit::test]
    fn dependencies_settings_section_opens_and_completes_initial_probe(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        crate::code::testing::install(dir.path(), cx);
        let page = cx.add_window(|window, cx| SettingsPage::new(AppSettings::Dependencies, window, cx));

        assert_eq!(page.update(cx, |p, _, _| p.route()).unwrap(), Some(Route::Settings(AppSettings::Dependencies)));

        crate::code::testing::until(cx, "dependency probe completes", |cx| {
            page.update(cx, |p, _, cx| {
                let view = p.made[0].1.clone().downcast::<Dependencies>().unwrap();
                let deps = view.read(cx);
                !deps.checking && deps.statuses.len() == Tool::ALL.len()
            })
            .unwrap()
        });
    }

    #[gpui_kit::test]
    fn dependencies_renders_missing_and_installed_states_with_package_managers(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        crate::code::testing::install(dir.path(), cx);
        let page = cx.add_window(|window, cx| SettingsPage::new(AppSettings::Dependencies, window, cx));

        crate::code::testing::until(cx, "initial probe completes", |cx| {
            page.update(cx, |p, _, cx| {
                let view = p.made[0].1.clone().downcast::<Dependencies>().unwrap();
                !view.read(cx).checking
            })
            .unwrap()
        });

        page.update(cx, |p, _, cx| {
            let view = p.made[0].1.clone().downcast::<Dependencies>().unwrap();
            view.update(cx, |deps, cx| {
                deps.statuses.insert(
                    Tool::Git,
                    ToolStatus::Installed { version: "2.49.0".into(), path: PathBuf::from("/usr/bin/git") },
                );
                deps.statuses.insert(Tool::GitLfs, ToolStatus::Missing);
                deps.statuses.insert(Tool::Gh, ToolStatus::Missing);
                deps.managers = vec![
                    PackageManager { kind: PackageManagerKind::Brew, path: PathBuf::from("/opt/homebrew/bin/brew") },
                    PackageManager { kind: PackageManagerKind::Apt, path: PathBuf::from("/usr/bin/apt-get") },
                ];
                deps.selected_manager = Some(PackageManagerKind::Brew);
                cx.notify();
            });
        })
        .unwrap();
        cx.run_until_parked();

        // Switch active package manager to APT and re-render cleanly.
        page.update(cx, |p, _, cx| {
            let view = p.made[0].1.clone().downcast::<Dependencies>().unwrap();
            view.update(cx, |deps, cx| {
                deps.selected_manager = Some(PackageManagerKind::Apt);
                cx.notify();
            });
        })
        .unwrap();
        cx.run_until_parked();
    }
}
