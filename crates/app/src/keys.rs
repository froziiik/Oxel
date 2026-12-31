//! Keyboard shortcuts and the menu bar.

use std::collections::{BTreeMap, HashMap};

use crate::workspace::*;
use gpui_kit::{prelude::*, *};
use settings::{Density, DiffView, Mode, Settings};
use views::keys::{Key, KeyProblem, Shortcuts, key};
use views::shortcut_rules::{KeyWord, format_chord, guard_plain_context, is_default_disabled, parse_key_words};
use views::{
    EditorBold, EditorCode, EditorItalic, EditorLink, EditorOutside, EditorPastePlain, EditorQuote, FindNext, FindOpen,
    FindPrevious, try_hub,
};
#[cfg(test)]
mod tests;

const NAVIGATION: &str = "Oxel && !Input";

fn table(voice_over: bool) -> Vec<Key> {
    let mut keys = vec![
        key("cmd-q", Quit, None, "Quit", "Window"),
        key("cmd-h", Hide, None, "Hide", "Window"),
        key("alt-cmd-h", HideOthers, None, "Hide others", "Window"),
        key("cmd-m", Minimize, None, "Minimize", "Window"),
        key("ctrl-cmd-f", ToggleFullScreen, None, "Toggle full screen", "Window"),
        key("cmd-=", TextSizeLarger, None, "Larger text", "View"),
        key("cmd--", TextSizeSmaller, None, "Smaller text", "View"),
        key("cmd-0", TextSizeReset, None, "Actual text size", "View"),
        key("cmd-t", NewTab, None, "New tab", "Window"),
        key("cmd-w", CloseTab, None, "Close tab", "Window"),
        key("cmd-shift-w", CloseWindow, None, "Close window", "Window"),
        key("ctrl-tab", NextRecentTab, None, "Last used tab", "Window"),
        key("cmd-shift-]", NextTab, None, "Next tab", "Window"),
        key("ctrl-shift-tab", PreviousRecentTab, None, "Previous recent tab", "Window"),
        key("cmd-shift-[", PreviousTab, None, "Previous tab", "Window"),
        key("cmd-[", Back, None, "Back", "Window"),
        key("cmd-]", Forward, None, "Forward", "Window"),
        key("cmd-shift-t", ReopenTab, None, "Reopen closed tab", "Window"),
        key("cmd-shift-i", GoToInbox, None, "Inbox", "Window"),
        key("cmd-shift-h", GoHome, None, "Home", "Window"),
        key("cmd-shift-c", CopyLink, None, "Copy link", "Window"),
        key("cmd-shift-o", OpenInBrowser, None, "Open in browser", "Window"),
        key("cmd-,", OpenSettings, None, "Settings", "Window"),
        key("cmd-k", TogglePalette, None, "Go to anything", "Window"),
        key("cmd-shift-p", TogglePalette, None, "Go to anything", "Window"),
    ];
    // As in every browser: the ninth is the last one, however many there are.
    let numbers = ["cmd-1", "cmd-2", "cmd-3", "cmd-4", "cmd-5", "cmd-6", "cmd-7", "cmd-8", "cmd-9"];
    keys.extend(numbers.into_iter().zip(1..).map(|(keys, n)| key(keys, ShowTab(n), None, "Show tab", "Window")));
    keys.push(key("cmd-y", OpenHistory, None, "History", "Window"));
    let here = Some(NAVIGATION);
    keys.push(key("?", KeyboardShortcuts, here, "Keyboard shortcuts", "Window"));
    if !voice_over {
        keys.extend([
            key("g c", GoToCode, here, "Code", "Navigation"),
            key("g i", GoToIssues, here, "Issues", "Navigation"),
            key("g p", GoToPulls, here, "Pull requests", "Navigation"),
            key("g a", GoToActions, here, "Actions", "Navigation"),
            key("g b", GoToProjects, here, "Projects", "Navigation"),
            key("g w", GoToWiki, here, "Wiki", "Navigation"),
            key("g g", GoToDiscussions, here, "Discussions", "Navigation"),
            key("g n", GoToInbox, here, "Inbox", "Navigation"),
            key("g d", GoHome, here, "Home", "Navigation"),
        ]);
    }
    keys
}

/// The shortcuts gpui-kit set up itself, such as copy and paste in text fields.
struct KitKeys {
    bindings: Vec<KeyBinding>,
    settings: Settings,
    key_lines: BTreeMap<String, usize>,
    voice_over: bool,
}

#[cfg(target_os = "macos")]
fn voice_over_enabled() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().isVoiceOverEnabled()
}

#[cfg(windows)]
fn voice_over_enabled() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETSCREENREADER, SystemParametersInfoW};

    let mut enabled: i32 = 0;
    // SAFETY: `enabled` is a stack `BOOL` (`i32`) as expected by `SPI_GETSCREENREADER`.
    let ok = unsafe { SystemParametersInfoW(SPI_GETSCREENREADER, 0, (&raw mut enabled).cast(), 0) };
    ok != 0 && enabled != 0
}

#[cfg(target_os = "linux")]
fn voice_over_enabled() -> bool {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    static ENABLED: AtomicBool = AtomicBool::new(false);
    static IN_FLIGHT: AtomicBool = AtomicBool::new(false);
    static LAST_CHECK: Mutex<Option<Instant>> = Mutex::new(None);

    let stale =
        LAST_CHECK.lock().map(|guard| guard.is_none_or(|at| at.elapsed() >= Duration::from_secs(10))).unwrap_or(false);
    if stale && IN_FLIGHT.compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
        // Refresh off the UI thread so keystroke interception never blocks on D-Bus.
        std::thread::spawn(|| {
            struct Clear;
            impl Drop for Clear {
                fn drop(&mut self) {
                    IN_FLIGHT.store(false, Ordering::Release);
                }
            }
            let _clear = Clear;
            let active = query_linux_screen_reader().unwrap_or(false);
            ENABLED.store(active, Ordering::Relaxed);
            if let Ok(mut guard) = LAST_CHECK.lock() {
                *guard = Some(Instant::now());
            }
        });
    }
    ENABLED.load(Ordering::Relaxed)
}

#[cfg(target_os = "linux")]
fn query_linux_screen_reader() -> Option<bool> {
    let conn = zbus::blocking::Connection::session().ok()?;
    let proxy = zbus::blocking::Proxy::new(&conn, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Status").ok()?;
    proxy.get_property::<bool>("ScreenReaderEnabled").ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn voice_over_enabled() -> bool {
    false
}

impl Global for KitKeys {}

/// Binds the defaults, then what the settings file adds or removes. Returns what didn't work.
pub fn apply(settings: &Settings, key_lines: &BTreeMap<String, usize>, cx: &mut App) -> Vec<String> {
    apply_with(settings, key_lines, voice_over_enabled(), cx)
}

fn apply_with(settings: &Settings, key_lines: &BTreeMap<String, usize>, voice_over: bool, cx: &mut App) -> Vec<String> {
    if !cx.has_global::<KitKeys>() {
        let kit = cx.key_bindings().borrow().bindings().cloned().collect();
        cx.set_global(KitKeys { bindings: kit, settings: settings.clone(), key_lines: key_lines.clone(), voice_over });
        let navigation = KeyBindingContextPredicate::parse(NAVIGATION).unwrap();
        let mut timers = std::collections::HashMap::new();
        cx.intercept_keystrokes(move |event, window, cx| {
            let enabled = voice_over_enabled();
            if enabled != cx.global::<KitKeys>().voice_over {
                let kit = cx.global::<KitKeys>();
                let (settings, lines) = (kit.settings.clone(), kit.key_lines.clone());
                apply_with(&settings, &lines, enabled, cx);
            }
            let id = window.window_handle().window_id();
            timers.remove(&id);
            if !enabled
                && event.keystroke.key == "g"
                && !event.keystroke.modifiers.modified()
                && navigation.depth_of(&event.context_stack).is_some()
            {
                // GPUI doesn't time out a prefix without a standalone binding outside inputs.
                let timer = cx.background_executor().timer(std::time::Duration::from_secs(1));
                timers.insert(
                    id,
                    window.spawn(cx, async move |cx| {
                        timer.await;
                        let _ = cx.update(|window, cx| {
                            if let Some([stroke]) = window.pending_input_keystrokes()
                                && stroke.key == "g"
                            {
                                // A focus change clears pending input without replaying it.
                                let focus = window.focused(cx);
                                window.blur(cx);
                                if let Some(focus) = focus {
                                    window.focus(&focus, cx);
                                }
                            }
                        });
                    }),
                );
            }
        })
        .detach();
    } else {
        let kit = cx.global_mut::<KitKeys>();
        kit.settings = settings.clone();
        kit.key_lines = key_lines.clone();
        kit.voice_over = voice_over;
    }
    // GPUI can't remove one shortcut, so start over: a line deleted from the file must
    // stop working too.
    cx.clear_key_bindings();
    let kit = cx.global::<KitKeys>().bindings.clone();
    cx.bind_keys(kit);

    let mut defaults = table(voice_over);
    defaults.extend(views::keys::table());
    defaults.extend(menu_keys());
    let fixed = views::keys::fixed();

    // A default binding is left out iff its normalized key has `-action` or `""` in `[keys]`.
    let keep_default = |k: &Key| !is_default_disabled(&settings.keys, k.keys, k.binding.action().name());

    // Bind defaults in dispatch order: app table, views (with local), then side menu.
    cx.bind_keys(table(voice_over).into_iter().filter(&keep_default).map(|k| k.binding));
    views::bind_keys_filtered(cx, &keep_default);
    cx.bind_keys(menu_keys().into_iter().filter(&keep_default).map(|k| k.binding));

    let mut mine = vec![];
    let mut problems = vec![];
    let mut key_problems = vec![];
    let mut active: HashMap<String, String> = HashMap::new();

    for k in &defaults {
        if keep_default(k) {
            active.entry(k.binding.action().name().to_string()).or_insert_with(|| format_chord(k.keys));
        }
    }

    let contexts_for = |action_name: &str| -> Vec<Option<&'static str>> {
        let mut ctxs: Vec<Option<&'static str>> = Vec::new();
        for k in &defaults {
            if k.binding.action().name() == action_name && !ctxs.contains(&k.context) {
                ctxs.push(k.context);
            }
        }
        if ctxs.is_empty() {
            ctxs.push(None);
        }
        ctxs
    };

    for (keys, raw_value) in &settings.keys {
        let line = key_lines.get(keys).copied().unwrap_or(1);
        let words = parse_key_words(raw_value);
        if words.is_empty() {
            // `""` unbinds the key everywhere, as on main.
            let act = cx.build_action("zed::NoAction", None).unwrap();
            match KeyBinding::load(keys, act, None, false, None, cx) {
                Ok(binding) => {
                    mine.push(("Nothing".into(), binding.clone()));
                    cx.bind_keys([binding]);
                }
                Err(_) => {
                    let message = format!("\"{keys}\" is not a shortcut");
                    problems.push(format!("Line {line}: {message}"));
                    key_problems.push(KeyProblem { line, keys: keys.clone(), action: raw_value.clone(), message });
                }
            }
            continue;
        }
        for word in words {
            match word {
                KeyWord::Remove(act_name) => {
                    let valid = !act_name.is_empty() && cx.build_action(act_name, None).is_ok();
                    if !valid {
                        let message = format!("There is no action called \"{act_name}\"");
                        problems.push(format!("Line {line}: {message}"));
                        key_problems.push(KeyProblem {
                            line,
                            keys: keys.clone(),
                            action: format!("-{act_name}"),
                            message,
                        });
                    } else if KeyBinding::load(
                        keys,
                        cx.build_action("zed::NoAction", None).unwrap(),
                        None,
                        false,
                        None,
                        cx,
                    )
                    .is_err()
                    {
                        let message = format!("\"{keys}\" is not a shortcut");
                        problems.push(format!("Line {line}: {message}"));
                        key_problems.push(KeyProblem {
                            line,
                            keys: keys.clone(),
                            action: format!("-{act_name}"),
                            message,
                        });
                    }
                }
                KeyWord::Add(act_name) => {
                    if cx.build_action(act_name, None).is_err() {
                        let message = format!("There is no action called \"{act_name}\"");
                        problems.push(format!("Line {line}: {message}"));
                        key_problems.push(KeyProblem {
                            line,
                            keys: keys.clone(),
                            action: act_name.to_string(),
                            message,
                        });
                        continue;
                    }
                    // Bind in EVERY default context of this action, guarding plain keys from firing in text fields.
                    let mut failed_key = false;
                    for default_ctx in contexts_for(act_name) {
                        let ctx_str = guard_plain_context(default_ctx, keys);
                        let context = ctx_str.as_deref().and_then(|c| KeyBindingContextPredicate::parse(c).ok());
                        let act = cx.build_action(act_name, None).unwrap();
                        match KeyBinding::load(keys, act, context.map(Into::into), false, None, cx) {
                            Ok(binding) => {
                                let known = defaults.iter().find(|k| k.binding.action().partial_eq(binding.action()));
                                let does = known.map_or_else(|| action_name(act_name), |k| k.name.into());
                                active.insert(act_name.to_string(), format_chord(keys));
                                mine.push((does, binding.clone()));
                                cx.bind_keys([binding]);
                            }
                            Err(_) => {
                                failed_key = true;
                                break;
                            }
                        }
                    }
                    if failed_key {
                        let message = format!("\"{keys}\" is not a shortcut");
                        problems.push(format!("Line {line}: {message}"));
                        key_problems.push(KeyProblem {
                            line,
                            keys: keys.clone(),
                            action: act_name.to_string(),
                            message,
                        });
                    }
                }
            }
        }
    }
    cx.set_global(Shortcuts { defaults, fixed, mine, problems: key_problems, active });
    problems
}

/// Tracks dynamic window state reflected in the macOS menu bar (such as Full Screen label).
#[derive(Default)]
struct MenuState {
    fullscreen: bool,
}

impl Global for MenuState {}

/// Updates the fullscreen menu title (`Enter Full Screen` / `Exit Full Screen`) when window state changes.
pub fn set_fullscreen(fullscreen: bool, cx: &mut App) {
    let changed = cx.try_global::<MenuState>().is_none_or(|state| state.fullscreen != fullscreen);
    cx.set_global(MenuState { fullscreen });
    if changed {
        set_menus(cx);
    }
}

pub fn set_menus(cx: &mut App) {
    let menu = |name: &str, items: Vec<MenuItem>| Menu::new(name.to_string()).items(items);
    let fullscreen = cx.try_global::<MenuState>().is_some_and(|state| state.fullscreen);
    let (settings, accounts, scope) = try_hub(cx)
        .map(|h| {
            let h = h.read(cx);
            (h.settings.clone(), h.accounts.clone(), h.scope)
        })
        .unwrap_or_else(|| (Settings::default(), vec![], None));

    let mut account_items =
        vec![MenuItem::action("Set Status…", SetStatus), MenuItem::action("Add Account…", AddAccount)];
    if accounts.len() > 1 {
        account_items.push(MenuItem::separator());
        account_items.push(MenuItem::action("All Accounts", SwitchAccount(None)).checked(scope.is_none()));
        for account in &accounts {
            account_items.push(
                MenuItem::action(account.login.clone(), SwitchAccount(Some(account.id)))
                    .checked(scope == Some(account.id)),
            );
        }
    }

    let full_screen_label = if fullscreen { "Exit Full Screen" } else { "Enter Full Screen" };

    cx.set_menus([
        menu(
            "Oxel",
            vec![
                MenuItem::action("About Oxel", About),
                MenuItem::separator(),
                MenuItem::action("Check for Updates…", CheckForUpdates),
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::separator(),
                MenuItem::submenu(menu("Account", account_items)),
                MenuItem::separator(),
                MenuItem::action("Hide Oxel", Hide),
                MenuItem::action("Hide Others", HideOthers),
                MenuItem::action("Show All", ShowAll),
                MenuItem::separator(),
                MenuItem::action("Quit Oxel", Quit),
            ],
        ),
        menu(
            "File",
            vec![
                MenuItem::action("New Tab", NewTab),
                MenuItem::action("Duplicate Tab", DuplicateTab),
                MenuItem::separator(),
                MenuItem::action("New Issue…", NewIssue),
                MenuItem::action("New Pull Request…", NewPullRequest),
                MenuItem::action("New Repository…", NewRepository),
                MenuItem::action("New Gist…", NewGist),
                MenuItem::action("New Gist from Clipboard", GistFromClipboard),
                MenuItem::separator(),
                MenuItem::action("Import Repository…", ImportRepository),
                MenuItem::action("Publish Folder…", PublishFolder),
                MenuItem::action("Clone Repository…", CloneRepository),
                MenuItem::separator(),
                MenuItem::action("Reopen Closed Tab", ReopenTab),
                MenuItem::action("Close Tab", CloseTab),
                MenuItem::action("Close Other Tabs", CloseOtherTabs),
                MenuItem::action("Close Tabs to the Right", CloseTabsToRight),
                MenuItem::action("Close Window", CloseWindow),
                MenuItem::separator(),
                MenuItem::action("Copy Link", CopyLink),
                MenuItem::action("Open in Browser", OpenInBrowser),
            ],
        ),
        menu(
            "Edit",
            vec![
                MenuItem::os_action("Undo", gpui_kit::component::input::Undo, OsAction::Undo),
                MenuItem::os_action("Redo", gpui_kit::component::input::Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("Cut", gpui_kit::component::input::Cut, OsAction::Cut),
                MenuItem::os_action("Copy", gpui_kit::component::input::Copy, OsAction::Copy),
                MenuItem::os_action("Paste", gpui_kit::component::input::Paste, OsAction::Paste),
                MenuItem::action("Paste as Plain Text", EditorPastePlain),
                MenuItem::os_action("Select All", gpui_kit::component::input::SelectAll, OsAction::SelectAll),
                MenuItem::separator(),
                MenuItem::submenu(menu(
                    "Find",
                    vec![
                        MenuItem::action("Find…", FindOpen),
                        MenuItem::action("Find Next", FindNext),
                        MenuItem::action("Find Previous", FindPrevious),
                        MenuItem::separator(),
                        MenuItem::action("Go to Anything…", TogglePalette),
                        MenuItem::action("Search GitHub…", SearchGitHub),
                        MenuItem::action("Search Code…", SearchCode),
                    ],
                )),
                MenuItem::submenu(menu(
                    "Formatting",
                    vec![
                        MenuItem::action("Bold", EditorBold),
                        MenuItem::action("Italic", EditorItalic),
                        MenuItem::action("Inline Code", EditorCode),
                        MenuItem::action("Link", EditorLink),
                        MenuItem::action("Quote", EditorQuote),
                        MenuItem::separator(),
                        MenuItem::action("Edit in External Editor", EditorOutside),
                    ],
                )),
            ],
        ),
        menu(
            "View",
            vec![
                MenuItem::action("Reload Page", ReloadPage),
                MenuItem::action("Toggle Navigation Menu", ToggleMenu),
                MenuItem::separator(),
                MenuItem::submenu(menu(
                    "Appearance",
                    vec![
                        MenuItem::action("System", SetThemeMode(Mode::System))
                            .checked(settings.theme.mode == Mode::System),
                        MenuItem::action("Light", SetThemeMode(Mode::Light))
                            .checked(settings.theme.mode == Mode::Light),
                        MenuItem::action("Dark", SetThemeMode(Mode::Dark)).checked(settings.theme.mode == Mode::Dark),
                    ],
                )),
                MenuItem::submenu(menu(
                    "Density",
                    vec![
                        MenuItem::action("Comfortable", SetDensity(Density::Comfortable))
                            .checked(settings.density == Density::Comfortable),
                        MenuItem::action("Compact", SetDensity(Density::Compact))
                            .checked(settings.density == Density::Compact),
                    ],
                )),
                MenuItem::submenu(menu(
                    "Diff Layout",
                    vec![
                        MenuItem::action("Unified", SetDiffView(DiffView::Unified))
                            .checked(settings.diff.view == DiffView::Unified),
                        MenuItem::action("Split", SetDiffView(DiffView::Split))
                            .checked(settings.diff.view == DiffView::Split),
                        MenuItem::action("Automatic by Width", SetDiffView(DiffView::Width))
                            .checked(settings.diff.view == DiffView::Width),
                        MenuItem::separator(),
                        MenuItem::action("Hide Whitespace", ToggleHideWhitespace)
                            .checked(settings.diff.hide_whitespace),
                    ],
                )),
                MenuItem::submenu(menu(
                    "Text Size",
                    vec![
                        MenuItem::action("Larger", TextSizeLarger),
                        MenuItem::action("Smaller", TextSizeSmaller),
                        MenuItem::separator(),
                        MenuItem::action("Actual Size", TextSizeReset),
                    ],
                )),
                MenuItem::separator(),
                MenuItem::action(full_screen_label, ToggleFullScreen),
            ],
        ),
        menu(
            "Go",
            vec![
                MenuItem::action("Back", Back),
                MenuItem::action("Forward", Forward),
                MenuItem::separator(),
                MenuItem::action("Go to Anything…", TogglePalette),
                MenuItem::separator(),
                MenuItem::action("Home", GoHome),
                MenuItem::action("Inbox", GoToInbox),
                MenuItem::action("Next Review", NextReview),
                MenuItem::action("Pull Requests", OpenPulls),
                MenuItem::action("Issues", OpenIssues),
                MenuItem::action("Review Requests", OpenReviewRequests),
                MenuItem::separator(),
                MenuItem::action("Explore", OpenExplore),
                MenuItem::action("Local Repositories", OpenClones),
                MenuItem::action("Your Profile", OpenProfile),
                MenuItem::action("Your Stars", OpenStars),
                MenuItem::separator(),
                MenuItem::submenu(menu(
                    "More",
                    vec![
                        MenuItem::action("Agents", OpenAgents),
                        MenuItem::action("Codespaces", OpenCodespaces),
                        MenuItem::action("Gists", OpenGists),
                        MenuItem::action("Drafts", OpenDrafts),
                        MenuItem::action("Waiting to Be Sent", OpenWaiting),
                        MenuItem::separator(),
                        MenuItem::action("Inbox Rules", OpenInboxRules),
                        MenuItem::action("Watched Repositories", OpenWatching),
                        MenuItem::separator(),
                        MenuItem::action("Security Alerts", OpenSecurityAlerts),
                        MenuItem::action("Advisory Database", OpenAdvisories),
                    ],
                )),
                MenuItem::submenu(menu(
                    "Repository",
                    vec![
                        MenuItem::action("Code", GoToCode),
                        MenuItem::action("Issues", GoToIssues),
                        MenuItem::action("Pull Requests", GoToPulls),
                        MenuItem::action("Actions", GoToActions),
                        MenuItem::action("Projects", GoToProjects),
                        MenuItem::action("Wiki", GoToWiki),
                        MenuItem::action("Discussions", GoToDiscussions),
                        MenuItem::action("Releases", GoToReleases),
                        MenuItem::action("Security", GoToSecurity),
                        MenuItem::action("Insights", GoToInsights),
                        MenuItem::action("Repository Settings", GoToRepoSettings),
                    ],
                )),
                MenuItem::separator(),
                MenuItem::action("History", OpenHistory),
            ],
        ),
        menu(
            "Window",
            vec![
                MenuItem::action("Minimize", Minimize),
                MenuItem::action("Zoom", ZoomWindow),
                MenuItem::separator(),
                MenuItem::action("Show Previous Tab", PreviousTab),
                MenuItem::action("Show Next Tab", NextTab),
                MenuItem::separator(),
                MenuItem::action("Bring All to Front", BringAllToFront),
            ],
        ),
        menu(
            "Help",
            vec![
                MenuItem::action("Oxel Help", OpenHelp),
                MenuItem::action("Welcome to Oxel", OpenWelcome),
                MenuItem::action("Keyboard Shortcuts", ShowKeyboardShortcuts),
                MenuItem::separator(),
                MenuItem::action("Diagnostics", OpenDiagnostics),
                MenuItem::action("Libraries in Oxel", OpenLibraries),
                MenuItem::separator(),
                MenuItem::action("Oxel on GitHub", OpenOxelRepo),
            ],
        ),
    ]);

    cx.set_dock_menu(vec![
        MenuItem::action("New Tab", NewTab),
        MenuItem::action("Go to Anything…", TogglePalette),
        MenuItem::separator(),
        MenuItem::action("Home", GoHome),
        MenuItem::action("Inbox", GoToInbox),
        MenuItem::action("Next Review", NextReview),
        MenuItem::action("Local Repositories", OpenClones),
        MenuItem::separator(),
        MenuItem::action("New Issue…", NewIssue),
        MenuItem::action("New Pull Request…", NewPullRequest),
    ]);
}

fn action_name(action: &str) -> String {
    let mut name = String::new();
    for ch in action.rsplit("::").next().unwrap().chars() {
        if !name.is_empty() && ch.is_uppercase() {
            name.push(' ');
            name.extend(ch.to_lowercase());
        } else {
            name.push(ch);
        }
    }
    name
}

/// `in_repo` is whether the page belongs to a repository. Without one there is nowhere for `g i` to go.
fn rows(contexts: &[KeyContext], in_repo: bool, cx: &App) -> [Vec<(String, KeyBinding)>; 2] {
    let mut result = [vec![], vec![]];
    let map = cx.key_bindings();
    let map = map.borrow();
    let mut seen = std::collections::HashSet::new();
    for binding in map.bindings().skip(cx.global::<KitKeys>().bindings.len()) {
        let predicate = binding.predicate();
        if predicate.as_ref().is_some_and(|p| p.depth_of(contexts).is_none()) {
            continue;
        }
        let strokes = binding.keystrokes();
        if !seen.insert(strokes.iter().map(|s| s.unparse(OperatingSystem::Mac)).collect::<Vec<_>>()) {
            continue;
        }
        let (matches, _) = map.bindings_for_input(strokes, contexts);
        let Some(active) = matches.into_iter().next() else { continue };
        let action = active.action();
        let needs_repo = action.partial_eq(&GoToCode)
            || action.partial_eq(&GoToIssues)
            || action.partial_eq(&GoToPulls)
            || action.partial_eq(&GoToActions)
            || action.partial_eq(&GoToProjects)
            || action.partial_eq(&GoToWiki)
            || action.partial_eq(&GoToDiscussions);
        if needs_repo && !in_repo {
            continue;
        }
        let entry = cx.global::<Shortcuts>().defaults.iter().find(|k| k.binding.action().partial_eq(active.action()));
        let name = entry.map_or_else(|| action_name(active.action().name()), |k| k.name.into());
        let everywhere = entry.map_or_else(
            || active.predicate().is_none_or(|p| p.to_string() == NAVIGATION),
            |k| matches!(k.section, "Window" | "Navigation" | "Focus"),
        );
        result[everywhere as usize].push((name, active));
    }
    result
}

pub fn show(in_repo: bool, window: &mut Window, cx: &mut App) {
    use ui::{ActiveLook, WindowExt, color};
    let groups = rows(&window.context_stack(), in_repo, cx);
    window.open_dialog(cx, move |dialog, window, cx| {
        let size = window.viewport_size();
        let wide = size.width >= px(960.);
        let mut list = div().id("keyboard-shortcuts").overflow_y_scroll().max_h(size.height * 0.6);
        for (title, items) in ["This page", "Everywhere"].into_iter().zip(&groups) {
            if items.is_empty() {
                continue;
            }
            list = list.child(div().py(px(10.)).text_color(color(cx.palette().fg_muted)).child(title));
            for chunk in items.chunks(if wide { 2 } else { 1 }) {
                list = list.child(
                    div()
                        .flex()
                        .gap(px(32.))
                        .py(px(4.))
                        .children(chunk.iter().map(|(name, binding)| views::keys::row(name.clone(), binding).flex_1()))
                        .when(wide && chunk.len() == 1, |d| d.child(div().flex_1())),
                );
            }
        }
        dialog.title("Keyboard shortcuts").w(px(if wide { 840. } else { 540. })).child(list)
    });
}
