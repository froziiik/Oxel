//! Oxel: GitHub as a native app.
// A program on Windows opens a console otherwise. A debug build keeps it, for what it prints.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod alerts;
mod frame;
mod keys;
mod palette;
mod run_alerts;
mod summon;
mod workspace;

use std::{path::PathBuf, sync::Arc, time::Duration};

use github::{
    auth::Tokens,
    vault::{MemoryVault, SystemVault, Vault},
};
use gpui_kit::*;
use settings::{Density, Mode, Settings, SettingsFile};
use store::Store;
use sync::{Config, Engine};
use ui::{Accent, Look};
use views::{Hub, SettingsChanged, hub};

fn default_home() -> PathBuf {
    let user = std::env::home_dir().unwrap_or_default();
    if cfg!(target_os = "macos") {
        user.join("Library/Application Support/Oxel")
    } else if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| user.join("AppData/Local"))
            .join("Oxel")
    } else {
        std::env::var_os("XDG_DATA_HOME").map_or(user.join(".local/share"), PathBuf::from).join("oxel")
    }
}

fn settings_path() -> PathBuf {
    settings_path_with(
        std::env::var_os("OXEL_HOME"),
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::home_dir().unwrap_or_default(),
        cfg!(target_os = "linux"),
    )
}

fn settings_path_with(
    oxel_home: Option<std::ffi::OsString>,
    xdg_config_home: Option<std::ffi::OsString>,
    home_dir: PathBuf,
    use_xdg: bool,
) -> PathBuf {
    if let Some(home) = oxel_home {
        return PathBuf::from(home).join("settings.toml");
    }
    if cfg!(windows) {
        return default_home().join("settings.toml");
    }
    if use_xdg {
        let base = xdg_config_home
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home_dir.join(".config"));
        return base.join("oxel/settings.toml");
    }
    home_dir.join(".config/oxel/settings.toml")
}

pub fn look(settings: &Settings, cx: &App) -> Look {
    let default = Look::default();
    Look {
        light: settings.theme.light.clone().into(),
        dark: settings.theme.dark.clone().into(),
        accent: Accent::parse(&settings.theme.accent).unwrap_or_default(),
        accent_links: settings.theme.accent_links,
        force_dark: match settings.theme.mode {
            Mode::System => None,
            Mode::Light => Some(false),
            Mode::Dark => Some(true),
        },
        ui_font: ui::fonts::resolve(settings.font.ui.as_deref(), default.ui_font, cx),
        code_font: ui::fonts::resolve(settings.font.code.as_deref(), ui::fonts::usual_code_font(cx), cx),
        text_size: px(settings.font.size),
        code_size: px(settings.font.code_size),
        code_ligatures: settings.font.ligatures,
        compact: settings.density == Density::Compact,
    }
}

/// Milliseconds since macOS started this process.
#[cfg(all(target_os = "macos", not(target_arch = "x86_64")))]
#[allow(deprecated)] // libc points to another crate for two small calls.
pub fn since_launch() -> f64 {
    // SAFETY: both calls fill in a plain struct of the size they are given.
    unsafe {
        let mut info: libc::rusage_info_v4 = std::mem::zeroed();
        let mut base: libc::mach_timebase_info = std::mem::zeroed();
        if libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V4, (&raw mut info).cast()) != 0
            || libc::mach_timebase_info(&raw mut base) != 0
        {
            return 0.;
        }
        let ticks = libc::mach_absolute_time().saturating_sub(info.ri_proc_start_abstime);
        ticks as f64 * f64::from(base.numer) / f64::from(base.denom) / 1e6
    }
}

// Under Rosetta the process start ticks and mach_absolute_time can have different timebases.
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
pub fn since_launch() -> f64 {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: read the fixed-size record only when the kernel filled the whole buffer.
    let info = unsafe {
        if libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size) != size {
            return 0.;
        }
        info.assume_init()
    };
    let start = Duration::from_secs(info.pbi_start_tvsec) + Duration::from_micros(info.pbi_start_tvusec);
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().saturating_sub(start).as_secs_f64() * 1000.
}

#[cfg(target_os = "linux")]
pub fn since_launch() -> f64 {
    let Ok(stat) = std::fs::read_to_string("/proc/self/stat") else { return 0. };
    let Ok(uptime) = std::fs::read_to_string("/proc/uptime") else { return 0. };
    // SAFETY: `sysconf(_SC_CLK_TCK)` is thread-safe and takes a constant selector.
    let ticks_per_sec = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    parse_linux_since_launch(&stat, &uptime, ticks_per_sec).unwrap_or(0.)
}

#[cfg(any(target_os = "linux", test))]
fn parse_linux_since_launch(stat: &str, uptime: &str, ticks_per_sec: i64) -> Option<f64> {
    if ticks_per_sec <= 0 {
        return None;
    }
    // Field 2 is `(comm)` and may contain spaces or parentheses, so split after the last `)`.
    let (_, rest) = stat.rsplit_once(')')?;
    // Field 3 is index 0 after `)`, so field 22 (`starttime`) is index 19.
    let start_ticks: u64 = rest.split_ascii_whitespace().nth(19)?.parse().ok()?;
    let uptime_secs: f64 = uptime.split_ascii_whitespace().next()?.parse().ok()?;
    if !uptime_secs.is_finite() {
        return None;
    }
    let elapsed_secs = (uptime_secs - (start_ticks as f64 / ticks_per_sec as f64)).max(0.);
    Some(elapsed_secs * 1000.)
}

#[cfg(windows)]
pub fn since_launch() -> f64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    let mut created = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let mut exit = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let mut kernel = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let mut user = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let mut now = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    // SAFETY: all pointers reference stack `FILETIME` structs; `GetCurrentProcess` returns a pseudo-handle.
    let ok = unsafe {
        let ok = GetProcessTimes(GetCurrentProcess(), &raw mut created, &raw mut exit, &raw mut kernel, &raw mut user);
        GetSystemTimeAsFileTime(&raw mut now);
        ok
    };
    if ok == 0 {
        return 0.;
    }
    filetime_elapsed_ms(created.dwLowDateTime, created.dwHighDateTime, now.dwLowDateTime, now.dwHighDateTime)
}

#[cfg(any(windows, test))]
fn filetime_elapsed_ms(created_lo: u32, created_hi: u32, now_lo: u32, now_hi: u32) -> f64 {
    let created = (u64::from(created_hi) << 32) | u64::from(created_lo);
    let now = (u64::from(now_hi) << 32) | u64::from(now_lo);
    // FILETIME ticks are 100-nanosecond intervals (10,000 ticks per millisecond).
    now.saturating_sub(created) as f64 / 10_000.
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn since_launch() -> f64 {
    0.
}

/// Names in the settings that stand for nothing. The look falls back to GitHub's then.
fn unknown_looks(theme: &settings::Theme) -> Vec<String> {
    let known = |id: &str| ui::theme::palette(id).is_some();
    let themes = [&theme.light, &theme.dark].into_iter().filter(|id| !known(id));
    let themes = themes.map(|id| format!("There is no theme called \"{id}\"."));
    let accent = Accent::parse(&theme.accent).is_none();
    let accent =
        accent.then(|| format!("\"{}\" is not a color. Use a name such as \"blue\", or \"#8957e5\".", theme.accent));
    themes.chain(accent).collect()
}

/// Binds the shortcuts from the settings, and collects what didn't work.
fn follow_settings(hub: &Entity<Hub>, cx: &mut App) {
    let settings = hub.read(cx).settings.clone();
    let key_lines = hub.read(cx).settings_file.key_lines();
    hub.read(cx).engine.set_gh(settings.gh.enabled, &settings.gh.path);
    hub.read(cx).engine.set_live(settings.gh.enabled && settings.gh.events);
    hub.read(cx).engine.hold_offline(match settings.offline.ask {
        settings::Hold::Comments => sync::Hold::Words,
        settings::Hold::Everything => sync::Hold::Everything,
        settings::Hold::Nothing => sync::Hold::Nothing,
    });
    let mut problems = unknown_looks(&settings.theme);
    problems.extend(keys::apply(&settings, &key_lines, cx));
    keys::set_menus(cx);
    problems.extend(summon::apply(&settings.global_shortcut, cx));
    hub.update(cx, |hub, _| hub.settings_problems.extend(problems));
}

/// `OXEL_GITHUB` points the app at a fake GitHub on this machine, with the tokens
/// `id:token` in `OXEL_FAKE_TOKENS`, which allow `OXEL_FAKE_SCOPES`. The real sign-ins are
/// never touched then.
fn fake_github() -> Option<(String, Arc<dyn Vault>)> {
    let url = std::env::var("OXEL_GITHUB").ok().filter(|url| url.starts_with("http://127.0.0.1:"))?;
    let vault = MemoryVault::default();
    let scopes = std::env::var("OXEL_FAKE_SCOPES").unwrap_or_default();
    for pair in std::env::var("OXEL_FAKE_TOKENS").unwrap_or_default().split(',') {
        if let Some((id, token)) = pair.split_once(':')
            && let Ok(id) = id.parse()
        {
            let tokens = Tokens { access: token.into(), refresh: None, expires_at: None, scopes: scopes.clone() };
            let _ = vault.save(id, &tokens);
        }
    }
    Some((url, Arc::new(vault)))
}

/// Re-saves Keychain items under this build's own `cdhash` Partition ID during a macOS self-update.
/// Tokens arrive on stdin from the running version and are never read from disk, env, or argv.
#[cfg(target_os = "macos")]
fn adopt_keychain() -> bool {
    use std::io::Read;

    if std::env::args_os().len() != 2 {
        return false;
    }
    const MAX_BYTES: u64 = 1 << 20;
    let mut bytes = Vec::new();
    if std::io::stdin().take(MAX_BYTES + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > MAX_BYTES {
        bytes.fill(0);
        return false;
    }
    let parsed: Result<Vec<(u64, Tokens)>, _> = serde_json::from_slice(&bytes);
    bytes.fill(0);
    let Ok(entries) = parsed else {
        return false;
    };
    for (account, tokens) in entries {
        if SystemVault.adopt(account, &tokens).is_err() {
            return false;
        }
    }
    true
}

fn main() {
    #[cfg(target_os = "macos")]
    if std::env::args_os().nth(1).is_some_and(|arg| arg == sync::self_update::ADOPT_KEYCHAIN_ARG) {
        std::process::exit(if adopt_keychain() { 0 } else { 1 });
    }

    // `OXEL_HOME` moves the cache, for tests.
    let home = std::env::var_os("OXEL_HOME").map_or_else(default_home, PathBuf::from);
    report::crash::install(&home.join("crashes"), env!("CARGO_PKG_VERSION"), env!("OXEL_COMMIT"));
    report::set_commit(env!("OXEL_COMMIT"));
    report::log::install(&home.join("logs"));
    report::log::line("Oxel started", &[]);
    let store = match Store::open(&home.join("oxel.db")) {
        Ok(store) => Arc::new(store),
        Err(e) => {
            eprintln!("Oxel can't open its cache in {}: {e}", home.display());
            std::process::exit(1);
        }
    };
    let scratch = views::repos::clean_scratch(&home);
    let mut config = Config::new(home);
    config.locks = default_home().join("locks");
    let vault = match fake_github() {
        Some((url, vault)) => {
            config.locks = config.home.join("locks");
            (config.web, config.api) = (url.clone(), url);
            config.poll_every = Duration::from_secs(1);
            config.update_key = std::env::var("OXEL_UPDATE_KEY").ok();
            vault
        }
        None => Arc::new(SystemVault) as Arc<dyn Vault>,
    };
    config.read_only = std::env::var_os("OXEL_READ_ONLY").is_some();
    let settings = SettingsFile::open(settings_path());

    let app = gpui_kit::application().with_assets(ui::Assets);
    // The Dock icon was clicked while no window was open.
    app.on_reopen(|cx| workspace::come_back(cx, |_, _| {}));
    app.run(move |cx| {
        gpui_kit::init(cx);
        cx.set_app_identity("dev.oxel.Oxel", "Oxel");
        #[cfg(feature = "driver")]
        if std::env::var_os("OXEL_CRASH").as_deref() == Some(std::ffi::OsStr::new("1")) {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                std::panic::panic_any(String::from("Private issue title: Project Cedar launch"));
            })
            .detach();
        }
        let (current, _) = settings.current();
        ui::theme::apply(look(&current, cx), cx.window_appearance(), cx);
        ui::fonts::load(cx, |cx| {
            let settings = hub(cx).read(cx).settings.clone();
            if ui::fonts::usual_code_font(cx) != ui::fonts::default_code_font()
                || ui::fonts::missing(settings.font.ui.as_deref(), cx).is_some()
                || ui::fonts::missing(settings.font.code.as_deref(), cx).is_some()
            {
                ui::theme::apply(look(&settings, cx), cx.window_appearance(), cx);
            }
        });
        workspace::handle_actions(cx);
        config.gh = current.gh.enabled.then(|| current.gh.path.clone());
        let engine = Arc::new(Engine::start(store.clone(), vault, config));
        let changes = settings.changes();
        let shared = Hub::install(store, engine, settings, cx);
        shared.update(cx, |hub, _| hub.scratch = scratch);
        let engine = shared.read(cx).engine.clone();
        cx.on_app_quit(move |cx| {
            report::log::line("Oxel ended", &[]);
            report::crash::ended();
            engine.stop_live();
            let saved = views::history::flush(cx);
            async move {
                saved.await;
            }
        })
        .detach();
        follow_settings(&shared, cx);
        cx.subscribe(&shared, |hub, _: &SettingsChanged, cx| follow_settings(&hub, cx)).detach();
        cx.spawn(async move |cx| {
            while changes.recv().await.is_ok() {
                shared.update(cx, |hub, cx| {
                    hub.reload_settings();
                    cx.emit(SettingsChanged);
                });
            }
        })
        .detach();
        let opening = workspace::open(cx);
        cx.spawn(async move |cx| {
            if let Err(error) = opening.await {
                // Without a first window there is no way to close the app from the desktop.
                report::log::line("Could not open the first window", &[]);
                eprintln!("Oxel could not open the first window: {error:#}");
                cx.update(|cx| cx.quit());
            } else {
                let engine = cx.update(|cx| hub(cx).read(cx).engine.clone());
                cx.background_spawn(async move {
                    sync::self_update::say_started(engine.home());
                    sync::self_update::tidy(engine.home());
                    engine.finish_migration();
                })
                .await;
            }
        })
        .detach();
        run_alerts::watch(cx);
        views::saved_news::watch(cx);
        alerts::watch(cx, |place, cx| {
            workspace::come_back(cx, move |_, cx| {
                hub(cx).clone().update(cx, |hub, cx| hub.open(place.account, place.route, false, cx));
            });
        });
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[gpui_kit::test]
    fn a_wrong_look_is_githubs_and_says_so(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let (mut settings, _) = Settings::parse("[theme]\nlight = \"lihgt\"\ndark = \"nord\"\naccent = \"mauve\"");
            assert_eq!(unknown_looks(&settings.theme).len(), 2);
            assert_eq!(look(&settings, cx).accent, Accent::Theme);
            assert_eq!(ui::theme::choose(&settings.theme.light, false).id, "light");
            settings.theme = settings::Theme::default();
            assert!(unknown_looks(&settings.theme).is_empty());
            assert_eq!(look(&settings, cx), Look::default());
        });
    }

    #[cfg(unix)]
    #[test]
    fn xdg_config_home_is_respected_only_when_absolute() {
        let home = PathBuf::from("/home/mona");
        assert_eq!(
            settings_path_with(None, Some("/etc/xdg-custom".into()), home.clone(), true),
            PathBuf::from("/etc/xdg-custom/oxel/settings.toml")
        );
        assert_eq!(
            settings_path_with(None, Some("relative/dir".into()), home.clone(), true),
            PathBuf::from("/home/mona/.config/oxel/settings.toml")
        );
        assert_eq!(
            settings_path_with(None, Some("".into()), home.clone(), true),
            PathBuf::from("/home/mona/.config/oxel/settings.toml")
        );
        assert_eq!(
            settings_path_with(Some("/tmp/oxel-test".into()), Some("/etc/xdg-custom".into()), home, true),
            PathBuf::from("/tmp/oxel-test/settings.toml")
        );
    }

    #[test]
    fn linux_and_windows_launch_timing_helpers_handle_edge_cases() {
        // Process name with spaces and nested parentheses; field 22 (`starttime`) is 1250 ticks at 100 Hz = 12.5 s.
        let stat = "42 (my (oxel) app) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 1250 19";
        let elapsed = parse_linux_since_launch(stat, "13.00 50.00", 100).unwrap();
        assert!((elapsed - 500.).abs() < 1e-6, "{elapsed}");
        assert_eq!(parse_linux_since_launch(stat, "10.00 50.00", 100), Some(0.));
        assert_eq!(parse_linux_since_launch(stat, "13.00 50.00", 0), None);
        assert_eq!(parse_linux_since_launch("bad", "13.00 50.00", 100), None);

        // 250 ms = 2,500,000 ticks of 100 ns.
        assert!((filetime_elapsed_ms(1_000, 0, 2_501_000, 0) - 250.).abs() < 1e-6);
        assert_eq!(filetime_elapsed_ms(5_000, 1, 4_000, 1), 0.);
    }
}
