//! Theme, icons and components. The only crate that uses gpui-kit's components.

mod assets;
mod button;
pub mod chart;
mod completions;
pub mod fonts;
mod highlight;
pub mod icons;
mod images;
mod keep_selection;
pub mod quick_look;
mod rich_text;
mod symbols;
pub mod theme;
pub mod time;
pub mod trash;
#[cfg(target_os = "macos")]
pub mod video;
pub mod words;

pub use assets::{Assets, badge, emblem, emblem_on, menu_item, octicon};
pub use button::{Button, Small, copy_branch_button};
pub use completions::{EditorCompletion, set_editor_completions};
pub use gpui_kit::{
    base::TestSupportExt,
    component::{
        Disableable, Selectable, Side, WindowExt,
        button::{ButtonVariant, ButtonVariants},
        checkbox::Checkbox,
        command::{Command, CommandGroup, CommandItem, CommandState},
        input::{Editor, EditorState, Input, InputEvent, InputState, Position, TabSize, Textarea, TextareaState},
        menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
        notification::Notification,
        radio::Radio,
        scroll::Scrollbar,
        spinner::Spinner,
        switch::Switch,
        tooltip::Tooltip,
    },
};
pub use highlight::{highlight, language};
pub use icons::Octicon;
pub use images::{RecentImages, animate_images, set_animate_images};
pub use keep_selection::{CopyRange, TextBetween, keep_selection};
pub use rich_text::{OnLink, OnPoint, Pointing, RichText, hand_over_text};
pub use symbols::{Symbol, SymbolKind, has_symbols, symbols, symbols_around};
pub use theme::{Accent, ActiveLook, Look, Palette, color};

/// Whether global shortcuts are supported in this desktop session.
/// On Linux, X11 uses `global-hotkey` and Wayland uses the XDG GlobalShortcuts portal.
pub fn global_shortcut_available() -> bool {
    !cfg!(target_os = "linux")
        || std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var_os("DISPLAY").is_some()
        || std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland")
}

pub fn copy_text(text: String, window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    copy_text_with_notice(text, "Copied", window, cx);
}

pub fn copy_text_with_notice(
    text: String,
    notice: &'static str,
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
) {
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text));
    window.push_notification(Notification::success(notice), cx);
}

#[derive(Default)]
struct HorizontalScrollMark(Option<gpui_kit::WindowId>);
impl gpui_kit::Global for HorizontalScrollMark {}

/// Marks that the current scroll-start event passed over a horizontal scroll area.
pub fn note_horizontal_scroll(window: &gpui_kit::Window, cx: &mut gpui_kit::App) {
    cx.set_global(HorizontalScrollMark(Some(window.window_handle().window_id())));
}

/// Returns whether a horizontal scroll area handled the current window's scroll-start event, clearing the mark.
pub fn take_horizontal_scroll(window: &gpui_kit::Window, cx: &mut gpui_kit::App) -> bool {
    let id = window.window_handle().window_id();
    let hit = cx.try_global::<HorizontalScrollMark>().is_some_and(|m| m.0 == Some(id));
    if hit {
        cx.set_global(HorizontalScrollMark(None));
    }
    hit
}

/// Attach to any `overflow_x_scroll` container so window swipe gestures defer to it even at its edges.
pub fn guards_horizontal_scroll<E: gpui_kit::InteractiveElement>(el: E) -> E {
    el.on_scroll(|event: &gpui_kit::ScrollEvent, window, cx| {
        if matches!(event.touch_phase, gpui_kit::TouchPhase::Started | gpui_kit::TouchPhase::Moved)
            && event.delta.precise()
        {
            note_horizontal_scroll(window, cx);
        }
    })
}

#[derive(Default)]
struct ClosedTrigger(Option<(gpui_kit::WindowId, gpui_kit::Point<gpui_kit::Pixels>)>);
impl gpui_kit::Global for ClosedTrigger {}

/// Marks a left mouse press on an already-open menu or picker trigger so its release
/// doesn't immediately reopen the popover that `on_mouse_down_out` just closed.
pub fn guard_menu_trigger<E: gpui_kit::InteractiveElement>(el: E, is_open: bool) -> E {
    el.capture_any_mouse_down(move |event, window, cx| {
        if is_open && event.button == gpui_kit::MouseButton::Left {
            cx.set_global(ClosedTrigger(Some((window.window_handle().window_id(), event.position))));
        }
    })
}

/// Returns true (consuming the mark) when `event` is the release of a click that just closed a menu.
pub fn take_closed_trigger(event: &gpui_kit::ClickEvent, window: &gpui_kit::Window, cx: &mut gpui_kit::App) -> bool {
    let gpui_kit::ClickEvent::Mouse(mouse) = event else { return false };
    let id = window.window_handle().window_id();
    let matched = cx.try_global::<ClosedTrigger>().is_some_and(|c| c.0 == Some((id, mouse.down.position)));
    if matched {
        cx.set_global(ClosedTrigger(None));
    }
    matched
}
