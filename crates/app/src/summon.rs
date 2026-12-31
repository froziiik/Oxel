//! The shortcut that works in every app: it shows Oxel, or hides it when it is in front.

use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use gpui_kit::*;

struct Summon {
    manager: GlobalHotKeyManager,
    current: Option<HotKey>,
}

impl Global for Summon {}

const fn current_os() -> OperatingSystem {
    if cfg!(target_os = "macos") {
        OperatingSystem::Mac
    } else if cfg!(windows) {
        OperatingSystem::Windows
    } else if cfg!(target_os = "linux") {
        OperatingSystem::Linux
    } else {
        OperatingSystem::Unknown
    }
}

fn is_function_key(key: &str) -> bool {
    key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=24).contains(&n))
}

fn parse_keystroke(shortcut: &str, os: OperatingSystem) -> Result<Keystroke, String> {
    let bad = || format!("\"{shortcut}\" is not a shortcut");
    let stroke = Keystroke::parse_with_os(shortcut, os).map_err(|_| bad())?;
    let Modifiers { control, alt, platform, .. } = stroke.modifiers;
    if !(control || alt || platform || is_function_key(&stroke.key)) {
        return Err(format!("\"{shortcut}\" would get in the way of typing. Add a modifier such as Ctrl or Alt"));
    }
    Ok(stroke)
}

/// `ctrl-alt-g`, the way shortcuts are written in the settings file, for the system.
fn parse_for_os(shortcut: &str, os: OperatingSystem) -> Result<HotKey, String> {
    let stroke = parse_keystroke(shortcut, os)?;
    let Modifiers { control, alt, shift, platform, .. } = stroke.modifiers;
    let held = [(control, "ctrl"), (alt, "alt"), (shift, "shift"), (platform, "cmd")];
    let mut parts: Vec<&str> = held.into_iter().filter(|(on, _)| *on).map(|(_, name)| name).collect();
    parts.push(&stroke.key);
    parts.join("+").parse().map_err(|_| format!("\"{shortcut}\" is not a shortcut"))
}

fn parse(shortcut: &str) -> Result<HotKey, String> {
    parse_for_os(shortcut, current_os())
}

#[cfg(any(target_os = "linux", test))]
fn xkb_keysym(key: &str) -> Option<String> {
    if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() {
        return Some(key.to_ascii_lowercase());
    }
    if is_function_key(key) {
        return Some(key.to_ascii_uppercase());
    }
    let mapped = match key {
        "space" => "space",
        "enter" => "Return",
        "tab" => "Tab",
        "escape" => "Escape",
        "backspace" => "BackSpace",
        "delete" => "Delete",
        "insert" => "Insert",
        "home" => "Home",
        "end" => "End",
        "pageup" => "Page_Up",
        "pagedown" => "Page_Down",
        "up" => "Up",
        "down" => "Down",
        "left" => "Left",
        "right" => "Right",
        "-" => "minus",
        "=" => "equal",
        "`" => "grave",
        "[" => "bracketleft",
        "]" => "bracketright",
        "\\" => "backslash",
        ";" => "semicolon",
        "'" => "apostrophe",
        "," => "comma",
        "." => "period",
        "/" => "slash",
        _ => return None,
    };
    Some(mapped.to_string())
}

/// Formats `shortcut` as an XDG GlobalShortcuts portal `preferred_trigger` string
/// (e.g. `CTRL+ALT+g`, `SHIFT+LOGO+space`, `F13`).
#[cfg(any(target_os = "linux", test))]
fn format_xdg_trigger(shortcut: &str, os: OperatingSystem) -> Result<String, String> {
    let stroke = parse_keystroke(shortcut, os)?;
    let keysym = xkb_keysym(&stroke.key).ok_or_else(|| format!("\"{shortcut}\" is not a shortcut"))?;
    let Modifiers { control, alt, shift, platform, .. } = stroke.modifiers;
    let held = [(control, "CTRL"), (alt, "ALT"), (shift, "SHIFT"), (platform, "LOGO")];
    let mut parts: Vec<String> = held.into_iter().filter(|(on, _)| *on).map(|(_, name)| name.to_string()).collect();
    parts.push(keysym);
    Ok(parts.join("+"))
}

fn toggle_window(cx: &mut App) {
    match cx.active_window() {
        #[cfg(target_os = "macos")]
        Some(_) => cx.hide(),
        #[cfg(not(target_os = "macos"))]
        Some(active) => {
            let _ = active.update(cx, |_, window, _| window.minimize_window());
        }
        None => crate::workspace::come_back(cx, |_, _| {}),
    }
}

#[cfg(target_os = "linux")]
fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland")
}

/// Listens for `shortcut` from now on, or for nothing if it is empty. Returns what went wrong.
pub fn apply(shortcut: &str, cx: &mut App) -> Option<String> {
    if !shortcut.is_empty() && !ui::global_shortcut_available() {
        return Some("Global shortcuts require a graphical desktop session on Linux.".into());
    }

    #[cfg(target_os = "linux")]
    if is_wayland() {
        return wayland::apply(shortcut, cx);
    }

    let wanted = match shortcut {
        "" => None,
        _ => match parse(shortcut) {
            Ok(key) => Some(key),
            Err(problem) => return Some(format!("global_shortcut: {problem}")),
        },
    };
    if !cx.has_global::<Summon>() {
        wanted?;
        let manager = match GlobalHotKeyManager::new() {
            Ok(manager) => manager,
            Err(e) => return Some(format!("global_shortcut: {e}")),
        };
        cx.set_global(Summon { manager, current: None });
        let (pressed, presses) = async_channel::bounded(1);
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                let _ = pressed.try_send(());
            }
        }));
        cx.spawn(async move |cx| {
            while presses.recv().await.is_ok() {
                cx.update(toggle_window);
            }
        })
        .detach();
    }
    let summon = cx.global_mut::<Summon>();
    if summon.current == wanted {
        return None;
    }
    if let Some(old) = summon.current.take() {
        let _ = summon.manager.unregister(old);
    }
    let new = wanted?;
    match summon.manager.register(new) {
        Ok(()) => {
            summon.current = Some(new);
            None
        }
        Err(_) => Some(format!("global_shortcut: another app already uses \"{shortcut}\"")),
    }
}

#[cfg(target_os = "linux")]
mod wayland {
    use ashpd::desktop::{
        CreateSessionOptions, ResponseError, Session,
        global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut},
    };
    use futures_util::{
        StreamExt,
        future::{Either, select},
    };
    use gpui_kit::*;

    use super::{current_os, format_xdg_trigger, toggle_window};

    const SHORTCUT_ID: &str = "toggle-oxel";
    const SHORTCUT_DESCRIPTION: &str = "Show or hide Oxel";

    enum Event {
        Activated,
        Bound,
        Error(String),
    }

    struct WaylandSummon {
        current: Option<String>,
        commands_tx: async_channel::Sender<Option<String>>,
        commands_rx: async_channel::Receiver<Option<String>>,
        _worker: Task<()>,
        _listener: Task<()>,
    }

    impl Global for WaylandSummon {}

    fn portal_error_message(err: &ashpd::Error) -> String {
        match err {
            ashpd::Error::PortalNotFound(_) => {
                "global_shortcut: your Wayland compositor does not support the GlobalShortcuts portal.".into()
            }
            ashpd::Error::Response(ResponseError::Cancelled) => {
                "global_shortcut: shortcut registration was cancelled in the desktop portal.".into()
            }
            other => format!("global_shortcut: Wayland GlobalShortcuts portal unavailable ({other})"),
        }
    }

    pub(super) fn apply(shortcut: &str, cx: &mut App) -> Option<String> {
        let wanted = match shortcut {
            "" => None,
            _ => match format_xdg_trigger(shortcut, current_os()) {
                Ok(trigger) => Some(trigger),
                Err(problem) => return Some(format!("global_shortcut: {problem}")),
            },
        };

        if !cx.has_global::<WaylandSummon>() {
            wanted.as_ref()?;
            let (commands_tx, commands_rx) = async_channel::bounded::<Option<String>>(1);
            let (events_tx, events_rx) = async_channel::bounded::<Event>(4);
            let worker_rx = commands_rx.clone();

            let worker = cx.background_executor().spawn(async move {
                run_portal(worker_rx, events_tx).await;
            });
            let listener = cx.spawn(async move |cx| {
                while let Ok(event) = events_rx.recv().await {
                    match event {
                        Event::Activated => cx.update(toggle_window),
                        Event::Bound => cx.update(|cx| {
                            let hub = views::hub(cx).clone();
                            hub.update(cx, |hub, cx| {
                                let before = hub.settings_problems.len();
                                hub.settings_problems.retain(|p| !p.starts_with("global_shortcut:"));
                                if hub.settings_problems.len() != before {
                                    cx.notify();
                                }
                            });
                        }),
                        Event::Error(message) => cx.update(|cx| {
                            let hub = views::hub(cx).clone();
                            hub.update(cx, |hub, cx| {
                                hub.settings_problems.retain(|p| !p.starts_with("global_shortcut:"));
                                hub.settings_problems.push(message);
                                cx.notify();
                            });
                        }),
                    }
                }
            });

            cx.set_global(WaylandSummon {
                current: None,
                commands_tx,
                commands_rx,
                _worker: worker,
                _listener: listener,
            });
        }

        let summon = cx.global_mut::<WaylandSummon>();
        if summon.current == wanted {
            return None;
        }
        summon.current = wanted.clone();
        // Keep only the latest desired trigger in the bounded 1-slot channel.
        while summon.commands_rx.try_recv().is_ok() {}
        let _ = summon.commands_tx.try_send(wanted);
        None
    }

    async fn run_portal(commands: async_channel::Receiver<Option<String>>, events: async_channel::Sender<Event>) {
        let mut portal: Option<GlobalShortcuts> = None;
        let mut session: Option<Session<GlobalShortcuts>> = None;
        let mut next_command = commands.recv().await.ok();

        while let Some(wanted) = next_command.take() {
            if let Some(old) = session.take() {
                let _ = old.close().await;
            }
            let Some(trigger) = wanted else {
                let _ = events.try_send(Event::Bound);
                next_command = commands.recv().await.ok();
                continue;
            };

            let shortcuts_portal = match portal.take() {
                Some(existing) => existing,
                None => match GlobalShortcuts::new().await {
                    Ok(created) => created,
                    Err(err) => {
                        let _ = events.try_send(Event::Error(portal_error_message(&err)));
                        next_command = commands.recv().await.ok();
                        continue;
                    }
                },
            };

            let new_session = match shortcuts_portal.create_session(CreateSessionOptions::default()).await {
                Ok(created) => created,
                Err(err) => {
                    portal = Some(shortcuts_portal);
                    let _ = events.try_send(Event::Error(portal_error_message(&err)));
                    next_command = commands.recv().await.ok();
                    continue;
                }
            };

            let descriptor = NewShortcut::new(SHORTCUT_ID, SHORTCUT_DESCRIPTION).preferred_trigger(trigger.as_str());
            let bind_result = shortcuts_portal
                .bind_shortcuts(&new_session, &[descriptor], None, BindShortcutsOptions::default())
                .await
                .and_then(|request| request.response());
            if let Err(err) = bind_result {
                let _ = new_session.close().await;
                portal = Some(shortcuts_portal);
                let _ = events.try_send(Event::Error(portal_error_message(&err)));
                next_command = commands.recv().await.ok();
                continue;
            }

            let stream = match shortcuts_portal.receive_activated().await {
                Ok(stream) => stream,
                Err(err) => {
                    let _ = new_session.close().await;
                    portal = Some(shortcuts_portal);
                    let _ = events.try_send(Event::Error(portal_error_message(&err)));
                    next_command = commands.recv().await.ok();
                    continue;
                }
            };
            let mut activated = std::pin::pin!(stream);

            let _ = events.try_send(Event::Bound);

            loop {
                let command_fut = std::pin::pin!(commands.recv());
                let activated_fut = activated.next();
                match select(command_fut, activated_fut).await {
                    Either::Left((Ok(command), _)) => {
                        next_command = Some(command);
                        break;
                    }
                    Either::Left((Err(_), _)) => {
                        let _ = new_session.close().await;
                        return;
                    }
                    Either::Right((Some(event), _)) => {
                        if event.shortcut_id() == SHORTCUT_ID {
                            let _ = events.try_send(Event::Activated);
                        }
                    }
                    Either::Right((None, _)) => {
                        next_command = commands.recv().await.ok();
                        break;
                    }
                }
            }

            session = Some(new_session);
            portal = Some(shortcuts_portal);
        }

        if let Some(old) = session.take() {
            let _ = old.close().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use gpui_kit::OperatingSystem;

    use super::{format_xdg_trigger, parse, parse_for_os};

    #[test]
    fn shortcuts_are_understood_or_refused() {
        for (shortcut, system) in [
            ("ctrl-alt-g", "control+alt+KeyG"),
            ("cmd-shift-space", "shift+meta+Space"),
            ("alt-`", "alt+Backquote"),
            ("ctrl--", "control+Minus"),
            ("f13", "F13"),
        ] {
            assert_eq!(parse(shortcut).unwrap().to_string(), system, "{shortcut}");
        }
        for shortcut in ["g", "shift-g", "ctrl-", "ctrl-alt-nonsense"] {
            assert!(parse(shortcut).is_err(), "{shortcut}");
        }
    }

    #[test]
    fn secondary_modifier_follows_target_os() {
        assert_eq!(parse_for_os("secondary-shift-g", OperatingSystem::Mac).unwrap().to_string(), "shift+meta+KeyG");
        assert_eq!(
            parse_for_os("secondary-shift-g", OperatingSystem::Linux).unwrap().to_string(),
            "shift+control+KeyG"
        );
        assert_eq!(
            parse_for_os("secondary-shift-g", OperatingSystem::Windows).unwrap().to_string(),
            "shift+control+KeyG"
        );
    }

    #[test]
    fn xdg_portal_triggers_match_shortcut_spec() {
        for (shortcut, os, expected) in [
            ("ctrl-alt-g", OperatingSystem::Linux, "CTRL+ALT+g"),
            ("cmd-shift-space", OperatingSystem::Linux, "SHIFT+LOGO+space"),
            ("super-enter", OperatingSystem::Linux, "LOGO+Return"),
            ("secondary-shift-g", OperatingSystem::Linux, "CTRL+SHIFT+g"),
            ("secondary-shift-g", OperatingSystem::Mac, "SHIFT+LOGO+g"),
            ("alt-`", OperatingSystem::Linux, "ALT+grave"),
            ("ctrl--", OperatingSystem::Linux, "CTRL+minus"),
            ("f13", OperatingSystem::Linux, "F13"),
            ("ctrl-pageup", OperatingSystem::Linux, "CTRL+Page_Up"),
        ] {
            assert_eq!(format_xdg_trigger(shortcut, os).unwrap(), expected, "{shortcut}");
        }
        for shortcut in ["g", "shift-g", "ctrl-", "ctrl-alt-nonsense"] {
            assert!(format_xdg_trigger(shortcut, OperatingSystem::Linux).is_err(), "{shortcut}");
        }
    }
}
