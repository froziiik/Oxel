//! Looks for a newer Oxel among its releases on GitHub, about once a day.
//!
//! On macOS, Windows, and Linux AppImage it can also replace itself with one, once the user clicks: see
//! `sync::self_update`. Elsewhere (such as `.deb` installs), and where that doesn't work, it leads to the release.

use std::time::Duration;

use github::code::Release;
use gpui_kit::*;
use sync::{
    Priority, Want,
    self_update::{self, Update},
};
use ui::{Button, ButtonVariant, Disableable, Notification, Octicon, WindowExt};

use crate::{Hub, Route, hub};

/// Where Oxel is developed.
pub const HOME: &str = "froziiik/Oxel";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const DAY: u64 = 86_400;

/// The newest releases. `releases/latest` would leave out previews.
fn latest() -> Want {
    Want::One(format!("/repos/{HOME}/releases?per_page=20"))
}

/// A part of what comes after the `-` of a preview. Numbers come before words, as semantic versions have it.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Number(u64),
    Word(String),
}

/// `v1.2.3`, `1.2` or `1.3.0-rc.2`, so that they compare.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    numbers: [u64; 3],
    /// A preview comes before its release.
    released: bool,
    preview: Vec<Part>,
}

fn parse(version: &str) -> Option<Version> {
    let version = version.trim().trim_start_matches('v');
    let version = version.split_once('+').map_or(version, |(version, _)| version);
    let (plain, preview) = version.split_once('-').map_or((version, None), |(plain, preview)| (plain, Some(preview)));
    let mut numbers = [0; 3];
    let mut parts = plain.split('.');
    for (i, slot) in numbers.iter_mut().enumerate() {
        match parts.next() {
            Some(part) => *slot = part.parse().ok()?,
            None if i == 0 => return None,
            None => {}
        }
    }
    if parts.next().is_some() {
        return None;
    }
    let mut all = vec![];
    // "rc10" is a word and a number, or it would come before "rc2".
    for part in preview.unwrap_or_default().split('.') {
        let digits = part.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        let (word, number) = part.split_at(digits);
        if !word.is_empty() {
            all.push(Part::Word(word.into()));
        }
        all.extend(number.parse().ok().map(Part::Number));
    }
    Some(Version { numbers, released: preview.is_none(), preview: all })
}

/// The newest of `releases` that is newer than this version. Previews are only for who has one.
fn newest<'a>(releases: &'a [Release], than: &str) -> Option<&'a Release> {
    let than = parse(than)?;
    let fits = |release: &&Release| !release.draft && (!release.prerelease || !than.released);
    let versions = releases.iter().filter(fits).filter_map(|release| {
        let version = parse(&release.tag_name)?;
        (version > than && (version.released || !than.released)).then_some((version, release))
    });
    versions.max_by(|(a, _), (b, _)| a.cmp(b)).map(|(_, release)| release)
}

impl Hub {
    /// The version to update to, if there is a newer one.
    pub fn update(&self) -> Option<String> {
        self.newer_release().map(|(_, _, version)| version)
    }

    /// The account that knows it, the release and its version.
    fn newer_release(&self) -> Option<(u64, Release, String)> {
        if !self.settings.updates.check {
            return None;
        }
        self.latest_newer_release()
    }

    /// Like `newer_release`, but runs even when automatic background checks are off.
    fn latest_newer_release(&self) -> Option<(u64, Release, String)> {
        let account = self.main_account()?.id;
        let releases = self.saved::<Vec<Release>>(account, &latest())?;
        let release = newest(&releases, VERSION)?.clone();
        let version = release.tag_name.trim_start_matches('v').to_string();
        Some((account, release, version))
    }

    pub(crate) fn look_for_updates(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            // Everything on screen comes first.
            let mut pause = Duration::from_secs(20);
            loop {
                cx.background_executor().timer(pause).await;
                pause = Duration::from_secs(6 * 3600);
                let look = |hub: &mut Self, _: &mut Context<Self>| {
                    if let Some(account) = hub.main_account().filter(|_| hub.settings.updates.check) {
                        hub.engine.want(account.id, latest(), Priority::Background, DAY);
                    }
                };
                if this.update(cx, look).is_err() {
                    return;
                }
            }
        })
        .detach();
    }
}

fn restart(window: &mut Window, cx: &mut App) {
    let engine = hub(cx).read(cx).engine.clone();
    let Some(ready) = engine.begin_restart() else { return };
    let handle = window.window_handle();
    window.push_notification(Notification::info("Preparing update…"), cx);
    let swap = cx.background_spawn(async move { engine.swap_on_exit(&ready) });
    cx.spawn(async move |cx| match swap.await {
        Ok(()) => cx.update(|cx| cx.quit()),
        Err(e) => {
            let _ = handle.update(cx, |_, window, cx| {
                window.push_notification(Notification::warning(format!("Couldn't restart Oxel: {e}")), cx);
            });
        }
    })
    .detach();
}

pub fn button(id: &'static str, cx: &App) -> Option<Button> {
    let shared = hub(cx).read(cx);
    let update = shared.engine.self_update();
    if update == Update::Preparing {
        return Some(Button::new(id).small().label("Preparing update…").disabled(true));
    }
    if let Update::Ready(ready) = update {
        let label = format!("Restart for Oxel {}", ready.version);
        return Some(
            Button::new(id).small().icon(Octicon::Sync).label(label).on_click(|_, window, cx| restart(window, cx)),
        );
    }
    // What the user started shows its progress, also if Oxel doesn't look for updates by itself.
    let (account, release, version) = match update {
        Update::Loading(_) | Update::Failed(_) => shared.latest_newer_release(),
        _ => shared.newer_release(),
    }?;
    let button = Button::new(id).small().icon(Octicon::Download);
    let open = {
        let tag = release.tag_name.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let route = Route::Release { repo: HOME.into(), tag: tag.clone() };
            hub(cx).clone().update(cx, |hub, cx| hub.open(account, route, false, cx));
        }
    };
    Some(match update {
        Update::Loading(percent) => {
            button.label(format!("Oxel {version}: {percent}%")).tooltip("Loading the new version").on_click(open)
        }
        Update::Failed(why) => {
            let why = format!("The update didn't work: {why}. Click to install it by hand");
            button.label(format!("Oxel {version} is out")).tooltip(why).on_click(open)
        }
        _ if self_update::place().is_some() && self_update::fits(&release, &version) => {
            button.label(format!("Update to Oxel {version}")).on_click(move |_, _, cx| {
                hub(cx).read(cx).engine.load_update(account, HOME, release.clone(), &version);
            })
        }
        _ => button.label(format!("Oxel {version} is out")).on_click(open),
    })
}

fn show_update_dialog(account: u64, release: Release, version: String, window: &mut Window, cx: &mut App) {
    let can_replace = self_update::place().is_some() && self_update::fits(&release, &version);
    let title = format!("Oxel {version} is available");
    let description = if can_replace {
        format!("You have Oxel {VERSION}. Download and install {version} now?")
    } else if cfg!(target_os = "linux") {
        format!("You have Oxel {VERSION}. Update through your package manager or open the release notes for {version}?")
    } else {
        format!("You have Oxel {VERSION}. Open the release notes for {version}?")
    };
    let ok = if can_replace { "Download Update" } else { "View Release" };
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let release = release.clone();
        let version = version.clone();
        dialog
            .title(title.clone())
            .description(description.clone())
            .show_cancel(true)
            .ok_text(ok)
            .ok_variant(ButtonVariant::Primary)
            .on_ok(move |_, _, cx| {
                if can_replace {
                    hub(cx).read(cx).engine.load_update(account, HOME, release.clone(), &version);
                } else {
                    let route = Route::Release { repo: HOME.into(), tag: release.tag_name.clone() };
                    hub(cx).clone().update(cx, |hub, cx| hub.open(account, route, false, cx));
                }
                true
            })
    });
}

/// Checks for a newer Oxel release right now and tells the user the outcome.
pub fn check_now(window: &mut Window, cx: &mut App) {
    let shared = hub(cx).read(cx);
    if let Update::Ready(ready) = shared.engine.self_update() {
        let title = format!("Oxel {} is ready", ready.version);

        window.open_alert_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .description("Restart Oxel to finish installing the update.")
                .show_cancel(true)
                .ok_text("Restart and Update")
                .ok_variant(ButtonVariant::Primary)
                .on_ok(|_, window, cx| {
                    restart(window, cx);
                    true
                })
        });
        return;
    }
    if shared.engine.self_update() == Update::Preparing {
        window.push_notification(Notification::info("Preparing update…"), cx);
        return;
    }
    if let Update::Loading(percent) = shared.engine.self_update() {
        window.push_notification(Notification::info(format!("Downloading Oxel update ({percent}%)…")), cx);
        return;
    }
    let Some(account) = shared.main_account().map(|a| a.id) else {
        let url = format!("https://github.com/{HOME}/releases");
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let url = url.clone();
            dialog
                .title(format!("Oxel {VERSION}"))
                .description("Sign in to check for updates in Oxel, or view releases on github.com.")
                .show_cancel(true)
                .ok_text("Open Releases")
                .on_ok(move |_, _, cx| {
                    crate::leave(&url, crate::Gap::SamePage, cx);
                    true
                })
        });
        return;
    };
    let want = latest();
    let key = want.key();
    let before = shared.store.page_time(account, &key).ok().flatten();
    shared.engine.want(account, want, Priority::Now, 0);
    window.push_notification(Notification::info("Checking for updates…"), cx);

    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        for _ in 0..120 {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let (updated, loading, newer, error) = cx.update(|cx| {
                let shared = hub(cx).read(cx);
                let now = shared.store.page_time(account, &key).ok().flatten();
                let updated = now.is_some() && now != before;
                let newer = shared.latest_newer_release();
                let page_state = shared.engine.page_state(account, &key);
                (updated, page_state.loading, newer, page_state.error)
            });
            if loading {
                continue;
            }
            if let Some((acc, release, version)) = newer
                && (updated || error.is_none())
            {
                let _ = handle.update(cx, |_, window, cx| show_update_dialog(acc, release, version, window, cx));
                return;
            }
            if updated || error.is_none() {
                let _ = handle.update(cx, |_, window, cx| {
                    window.open_alert_dialog(cx, |dialog, _, _| {
                        dialog
                            .title("Oxel is up to date")
                            .description(format!("Oxel {VERSION} is currently the newest version available."))
                            .ok_text("OK")
                    });
                });
                return;
            }
            if let Some(why) = error {
                let _ = handle.update(cx, |_, window, cx| {
                    window.push_notification(Notification::warning(format!("Couldn't check for updates: {why}")), cx);
                });
                return;
            }
        }
        // What was known before may be old, so this doesn't say that Oxel is up to date.
        let _ = handle.update(cx, |_, window, cx| match hub(cx).read(cx).latest_newer_release() {
            Some((acc, release, version)) => show_update_dialog(acc, release, version, window, cx),
            None => {
                let why = "Couldn't check for updates: GitHub hasn't answered yet";
                window.push_notification(Notification::warning(why), cx);
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn restart_never_runs_the_blocking_swap_in_a_click_handler() {
        let source = include_str!("updates.rs").split("#[cfg(test)]").next().unwrap();
        for line in source.lines().filter(|line| line.contains(".swap_on_exit(")) {
            assert!(line.contains("background_spawn"), "{line}");
        }
    }

    fn best(tags: &[&str], than: &str) -> Option<String> {
        let release =
            |tag: &&str| Release { tag_name: tag.to_string(), prerelease: tag.contains('-'), ..Default::default() };
        let releases: Vec<Release> = tags.iter().map(release).collect();
        newest(&releases, than).map(|release| release.tag_name.clone())
    }

    #[test]
    fn only_newer_versions_count() {
        let newer = |tag, than| best(&[tag], than).is_some();
        assert!(newer("v0.2.0", "0.1.9"));
        assert!(newer("0.10", "0.9.3"));
        assert!(newer("1", "0.9.3"));
        assert!(!newer("v0.1.0", "0.1.0"));
        assert!(!newer("v0.0.9", "0.1.0"));
        assert!(!newer("v0.2.0-beta", "0.1.0"));
        assert!(!newer("nightly", "0.1.0"));
        assert!(!newer("", "0.1.0"));
        assert!(!newer("1.2.3.4", "0.1.0"));
    }

    #[test]
    fn a_preview_hears_about_later_previews_and_its_release() {
        let newer = |tag, than| best(&[tag], than).is_some();
        assert!(newer("v0.1.0", "0.1.0-dev.1"));
        assert!(newer("v0.1.1", "0.1.0-dev.1"));
        assert!(!newer("v0.0.9", "0.1.0-dev.1"));
        assert!(newer("v0.1.0-rc.1", "0.1.0-dev.1"));
        assert!(newer("v0.1.0-rc.10", "0.1.0-rc.9"));
        assert!(newer("v0.1.0-dev.10", "0.1.0-dev.9"));
        assert!(newer("v0.1.0", "0.1.0-rc.1"));
        assert!(!newer("v0.1.0-rc.1", "0.1.0-rc.1"));
        assert!(!newer("v0.1.0-dev.2", "0.1.0-rc.1"));
        assert_eq!(best(&["v0.1.0-rc.2", "v0.1.0", "v0.1.0-rc.3"], "0.1.0-rc.1").as_deref(), Some("v0.1.0"));
    }

    #[test]
    fn this_version_can_be_compared() {
        assert_eq!(best(&["999"], VERSION).as_deref(), Some("999"));
    }
}
