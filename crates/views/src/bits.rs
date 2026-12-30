//! Small pieces that several pages draw.

use std::{
    ops::Range,
    sync::atomic::{AtomicU8, Ordering},
};

use github::{
    lists::CheckState,
    models::{Label, User},
};
use gpui_kit::{prelude::*, *};
use render::diff::{FileDiff, RowKind};
use ui::{ActiveLook, Octicon, Palette, color, octicon};

use crate::{
    Route, avatar,
    cards::{self, Subject},
    hub,
};

pub fn hstack(gap: f32) -> Div {
    div().flex().items_center().gap(px(gap))
}

pub fn vstack(gap: f32) -> Div {
    div().flex().flex_col().gap(px(gap))
}

/// How wide a page's content gets, as on github.com.
pub const PAGE: f32 = 1216.;
/// Wider content width for large displays.
pub const PAGE_WIDE: f32 = 1536.;

static PAGE_WIDTH: AtomicU8 = AtomicU8::new(0);

pub(crate) fn set_page_width(width: settings::PageWidth) {
    let value = match width {
        settings::PageWidth::Default => 0,
        settings::PageWidth::Wide => 1,
        settings::PageWidth::Full => 2,
    };
    PAGE_WIDTH.store(value, Ordering::Relaxed);
}

pub fn page_max_width_for(width: settings::PageWidth) -> Option<f32> {
    match width {
        settings::PageWidth::Default => Some(PAGE),
        settings::PageWidth::Wide => Some(PAGE_WIDE),
        settings::PageWidth::Full => None,
    }
}

pub fn page_max_width() -> Option<f32> {
    match PAGE_WIDTH.load(Ordering::Relaxed) {
        1 => Some(PAGE_WIDE),
        2 => None,
        _ => Some(PAGE),
    }
}

/// The room left and right of a page's content. Small windows get less of it.
pub fn gutter(window: &Window) -> Pixels {
    let width = window.viewport_size().width;
    px(if width >= px(1012.) {
        32.
    } else if width >= px(768.) {
        24.
    } else {
        16.
    })
}

/// A page's content: in the middle, with the same edges on every page.
pub fn page_column(window: &Window) -> Div {
    let side = gutter(window);
    let column = div().w_full().mx_auto().px(side);
    match page_max_width() {
        Some(max) => column.max_w(px(max) + side * 2.),
        None => column,
    }
}

/// A row of a list in that column. A list puts its rows at the left, so the column needs
/// something to be in the middle of.
pub fn page_row(window: &Window, inner: impl IntoElement) -> Div {
    div().w_full().child(page_column(window).flex().flex_col().child(inner))
}

/// How wide the content of a page is in this window.
pub fn page_room(window: &Window) -> f32 {
    let available = f32::from(window.viewport_size().width - gutter(window) * 2.);
    match page_max_width() {
        Some(max) => available.min(max),
        None => available,
    }
}

/// The column for what is beside a sidebar. It has less room at its sides than a page alone.
pub fn side_column(window: &Window) -> Div {
    let side = px(if window.viewport_size().width >= px(1012.) { 24. } else { 16. });
    let column = div().w_full().mx_auto().px(side);
    match page_max_width() {
        Some(max) => column.max_w(px(max) + px(64.)),
        None => column,
    }
}

/// The box around a list that scrolls inside it. It ends where its content does, which is
/// `height` tall, or where its parent ends.
pub fn list_box(height: f32, p: &Palette) -> Div {
    vstack(0.)
        .flex_1()
        .min_h_0()
        .max_h(px(height + 2.))
        .rounded(px(6.))
        .border_1()
        .border_color(color(p.border_default))
        .overflow_hidden()
}

/// Whether long lists scroll the whole page instead of inside a bordered box.
pub fn lists_as_page(cx: &App) -> bool {
    crate::hub(cx).read(cx).settings.view.lists == settings::Lists::Page
}

/// Border styling for one row inside a page-scrolling list frame.
pub fn list_frame_row(first: bool, last: bool, p: &Palette) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .border_x_1()
        .border_color(color(p.border_default))
        .when(first, |d| d.border_t_1().rounded_t(px(6.)))
        .when(last, |d| d.border_b_1().rounded_b(px(6.)))
}

/// Synchronizes whether row `0` is a page-header slot, preserving scroll position across mode switches.
pub fn sync_list_head(list: &ListState, has_head: &mut bool, want: bool) {
    if *has_head == want {
        return;
    }
    *has_head = want;
    if want {
        list.splice(0..0, 1);
    } else {
        list.splice(0..1, 0);
    }
}

/// Converts a `ListState` scroll position into a simple vertical offset for header hiding.
pub fn list_scroll_top(list: &ListState) -> Pixels {
    let top = list.logical_scroll_top();
    if top.item_ix == 0 { top.offset_in_item.max(px(0.)) } else { px(1000.) }
}

/// How tall the inside of such a box is when there is only a message in it.
pub const EMPTY_LIST: f32 = 240.;

/// The name of a page, or of a large part of one.
pub fn heading(text: impl Into<SharedString>) -> Div {
    strong(text).text_size(px(20.)).line_height(px(32.))
}

/// The name of a section, such as "About".
pub fn subheading(text: impl Into<SharedString>) -> Div {
    strong(text).text_size(px(16.)).line_height(px(24.))
}

/// Folders are blue in the light looks only, as on github.com.
pub fn folder_tint(p: &Palette) -> u32 {
    if p.dark { p.fg_muted } else { p.border_accent_muted | 0xff }
}

pub fn strong(text: impl Into<SharedString>) -> Div {
    div().flex_none().font_weight(FontWeight::SEMIBOLD).child(text.into())
}

/// Text without its backticks, and where the code between them is.
fn code_spans(text: &str) -> (String, Vec<Range<usize>>) {
    let (mut out, mut spans, mut rest) = (String::new(), vec![], text);
    while let Some((before, (code, after))) = rest.split_once('`').and_then(|(b, r)| Some((b, r.split_once('`')?))) {
        out.push_str(before);
        let from = out.len();
        out.push_str(if code.is_empty() { "``" } else { code });
        spans.extend((!code.is_empty()).then_some(from..out.len()));
        rest = after;
    }
    (out + rest, spans)
}

/// The title of an issue or pull request. Backticks make code there too.
pub fn code_title(title: &str, cx: &App) -> StyledText {
    code_title_with(title, None, cx)
}

/// The rendered text of a title (without backtick delimiters), for searching.
pub fn code_title_text(title: &str) -> String {
    code_spans(title).0
}

/// The same with the number behind it, so that both wrap as one text.
pub fn code_title_with(title: &str, number: Option<u64>, cx: &App) -> StyledText {
    code_title_with_find(title, number, None, None, cx)
}

/// Like [`code_title_with`], optionally marking case-insensitive find matches in the title text.
pub fn code_title_with_find(
    title: &str,
    number: Option<u64>,
    needle: Option<&str>,
    current: Option<usize>,
    cx: &App,
) -> StyledText {
    let (mut text, spans) = code_spans(title);
    let title_len = text.len();
    let quiet = number.map(|number| {
        let start = text.len();
        text.push_str(&if start == 0 { format!("#{number}") } else { format!(" #{number}") });
        let style = HighlightStyle {
            color: Some(color(cx.palette().fg_muted)),
            font_weight: Some(FontWeight::NORMAL),
            ..Default::default()
        };
        (start..text.len(), style)
    });
    let look = cx.look();
    let p = cx.palette();
    let mark = HighlightStyle { background_color: Some(color(p.bg_neutral_muted)), ..Default::default() };
    let fonts: Vec<_> = spans.iter().map(|at| (at.clone(), look.code_font.clone())).collect();
    let marks: Vec<_> = spans.into_iter().map(|at| (at, mark)).chain(quiet).collect();
    let marks: Vec<_> = match needle.filter(|n| !n.is_empty()) {
        Some(needle) => {
            let hits = crate::find::highlights(&text[..title_len], needle, current, p);
            combine_highlights(marks, hits).collect()
        }
        None => marks,
    };
    StyledText::new(text).with_highlights(marks).with_font_family_overrides(fonts)
}

/// Selectable version of [`code_title_with_find`], keeping rounded inline code backgrounds.
pub fn code_title_rich(
    id: impl Into<ElementId>,
    order: u64,
    title: &str,
    number: Option<u64>,
    needle: Option<&str>,
    current: Option<usize>,
    cx: &App,
) -> ui::RichText {
    let (mut text, spans) = code_spans(title);
    let title_len = text.len();
    let quiet = number.map(|number| {
        let start = text.len();
        text.push_str(&if start == 0 { format!("#{number}") } else { format!(" #{number}") });
        let style = HighlightStyle {
            color: Some(color(cx.palette().fg_muted)),
            font_weight: Some(FontWeight::NORMAL),
            ..Default::default()
        };
        (start..text.len(), style)
    });
    let look = cx.look();
    let p = cx.palette();
    let fonts: Vec<_> = spans.iter().map(|at| (at.clone(), look.code_font.clone())).collect();
    let marks: Vec<_> = quiet.into_iter().collect();
    let marks: Vec<_> = match needle.filter(|n| !n.is_empty()) {
        Some(needle) => {
            let hits = crate::find::highlights(&text[..title_len], needle, current, p);
            combine_highlights(marks, hits).collect()
        }
        None => marks,
    };
    let styled = StyledText::new(text.clone()).with_highlights(marks).with_font_family_overrides(fonts);
    ui::RichText::styled(id, order, text, styled).with_code(spans)
}

/// A number with commas: `1,234`.
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Without the line breaks and gaps that people leave in descriptions.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The height of a list row, which the density setting can make smaller.
pub fn row_height(comfortable: f32, compact: f32, cx: &App) -> Pixels {
    px(if cx.look().compact { compact } else { comfortable })
}

/// A small outlined word, such as "Member" or "Outdated".
pub fn tag(text: impl Into<SharedString>, hex: u32, border: u32) -> Div {
    div()
        .flex_none()
        .px(px(7.))
        .border_1()
        .border_color(color(border))
        .rounded_full()
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(color(hex))
        .child(text.into())
}

/// A number next to a tab or heading.
pub fn counter(n: impl ToString, p: &Palette) -> Div {
    div()
        .px(px(6.))
        .rounded_full()
        .bg(color(p.bg_neutral_muted))
        .text_size(px(12.))
        .line_height(px(18.))
        .font_weight(FontWeight::MEDIUM)
        .child(n.to_string())
}

/// `+12 −3`
pub fn line_counts(added: u64, removed: u64, p: &Palette) -> Div {
    hstack(6.)
        .flex_none()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(div().text_color(color(p.fg_success)).child(format!("+{added}")))
        .child(div().text_color(color(p.fg_danger)).child(format!("−{removed}")))
}

/// How the changed lines divide into added and removed ones, in five squares.
fn squares(added: u64, removed: u64) -> (usize, usize) {
    let total = added + removed;
    // Few lines get a square each.
    if total <= 5 {
        return (added as usize, removed as usize);
    }
    let share = |n: u64| ((n as f64 / total as f64 * 5.) as usize).max(usize::from(n > 0));
    (share(added), share(removed).min(5 - share(added)))
}

/// Five small squares, green for added lines and red for removed ones.
pub fn line_squares(added: u64, removed: u64, p: &Palette) -> Div {
    let (green, red) = squares(added, removed);
    hstack(1.).flex_none().children((0..5).map(|i| {
        let tint = match i {
            i if i < green => p.bg_success_emphasis,
            i if i < green + red => p.bg_danger_emphasis,
            _ => p.bg_neutral_muted,
        };
        div().size(px(8.)).bg(color(tint))
    }))
}

/// What says how the checks of a commit went, and its color and name.
pub fn check_mark(state: CheckState, p: &Palette) -> (Octicon, u32, &'static str) {
    match state {
        CheckState::Passed => (Octicon::Check, p.fg_success, "Checks passed"),
        CheckState::Failed => (Octicon::X, p.fg_danger, "Checks failed"),
        CheckState::Running => (Octicon::DotFill, p.fg_attention, "Checks are running"),
    }
}

/// A label in its own color, made readable the way github.com does it.
pub fn label_chip(label: &Label, p: &Palette) -> Div {
    let hex = u32::from_str_radix(&label.color, 16).unwrap_or(0x00ed_eded);
    let own = rgb(hex);
    let lightness = 0.2126 * own.r + 0.7152 * own.g + 0.0722 * own.b;
    let own: Hsla = own.into();
    let (text, background, border) = if p.dark {
        let text = Hsla { l: (own.l + (0.6 - lightness).max(0.)).min(1.), ..own };
        (text, own.opacity(0.18), text.opacity(0.3))
    } else {
        let text = if lightness > 0.453 { black() } else { white() };
        let border = if lightness > 0.96 { color(p.border_default) } else { transparent_black() };
        (text, own, border)
    };
    div()
        .flex_none()
        .max_w_full()
        .px(px(7.))
        .border_1()
        .border_color(border)
        .rounded_full()
        .bg(background)
        .text_color(text)
        .text_size(px(12.))
        .line_height(px(18.))
        .font_weight(FontWeight::MEDIUM)
        .truncate()
        .child(SharedString::from(label.name.clone()))
}

/// Adds link hover preview, middle-click open in background, and a link context menu.
pub fn link_menu(el: Stateful<Div>, account: u64, route: Route) -> Stateful<Div> {
    let preview = std::rc::Rc::new(route);
    let aux = preview.clone();
    let menu_route = preview.clone();
    el.on_hover(move |hovered, window, cx| {
        let url = preview.url();
        if url.starts_with("https://") {
            let event = crate::LinkPreview { window: window.window_handle().window_id(), url, hovered: *hovered };
            hub(cx).clone().update(cx, |hub, cx| {
                cx.emit(event);
                if *hovered {
                    hub.preload(account, &preview, cx);
                } else {
                    hub.cancel_preload();
                }
            });
        }
    })
    .on_aux_click(move |e: &ClickEvent, _, cx| {
        // GPUI invokes on_aux_click for right-click and navigate buttons too, so filter strictly to Middle.
        if let ClickEvent::Mouse(m) = e
            && m.down.button == MouseButton::Middle
        {
            cx.stop_propagation();
            let route = (*aux).clone();
            hub(cx).clone().update(cx, |hub, cx| hub.open(account, route, true, cx));
        }
    })
    .on_mouse_down(MouseButton::Right, move |event, window, cx| {
        cx.stop_propagation();
        let event = crate::LinkContextMenu {
            window: window.window_handle().window_id(),
            account,
            route: (*menu_route).clone(),
            position: event.position,
        };
        hub(cx).clone().update(cx, |_, cx| cx.emit(event));
    })
}

/// Static gray placeholder bars matching real row heights (no shimmer).
pub fn outline_rows(count: usize, height: f32, p: &Palette) -> Div {
    let widths: [f32; 5] = [0.62, 0.48, 0.74, 0.55, 0.68];
    let bar = color(p.bg_neutral_muted);
    let rows = (0..count).map(|i| {
        let primary = widths[i % widths.len()];
        let secondary = (primary * 0.45).max(0.2);
        div()
            .w_full()
            .h(px(height))
            .px(px(16.))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(6.))
            .when(i + 1 < count, |d| d.border_b_1().border_color(color(p.border_muted)))
            .child(div().h(px(12.)).w(relative(primary)).rounded(px(4.)).bg(bar))
            .when(height >= 48., |d| d.child(div().h(px(10.)).w(relative(secondary)).rounded(px(4.)).bg(bar)))
    });
    vstack(0.).w_full().children(rows)
}

/// Goes to a page when clicked, or opens it in the background with Cmd or middle click.
pub fn leads_to(el: Stateful<Div>, account: u64, route: Route) -> Stateful<Div> {
    let click_route = std::rc::Rc::new(route.clone());
    link_menu(el.role(Role::Link).cursor_pointer(), account, route).on_click(move |e, _, cx| {
        cx.stop_propagation();
        let (route, background) = ((*click_route).clone(), e.modifiers().secondary(cx));
        hub(cx).clone().update(cx, |hub, cx| hub.open(account, route, background, cx));
    })
}

/// Bots and deleted users have no profile.
pub(crate) fn has_profile(login: &str) -> bool {
    !login.is_empty() && !login.ends_with("[bot]") && login != "ghost" && !login.contains(' ')
}

/// Someone's login, which leads to their profile.
pub fn login(account: u64, login: &str) -> AnyElement {
    let name = strong(login.to_string());
    if !has_profile(login) {
        return name.into_any_element();
    }
    let link = name.id(SharedString::from(format!("who-{login}"))).aria_label(login.to_string());
    let link = cards::pointed(link, account, Subject::Person { login: login.into() });
    leads_to(link, account, Route::profile(login)).hover(|s| s.underline()).into_any_element()
}

/// Who wrote a commit: their login if GitHub knows them, else the name in the commit.
pub fn author(account: u64, user: Option<&User>, name: &str) -> AnyElement {
    match user.filter(|u| !u.login.is_empty()) {
        Some(user) => login(account, &user.login),
        None => strong(name.to_string()).into_any_element(),
    }
}

/// Someone's picture, which leads to their profile.
pub fn face(account: u64, user: &User, size: f32, cx: &App) -> AnyElement {
    let picture = avatar(account, &user.avatar_url, size, cx);
    if !has_profile(&user.login) {
        return picture;
    }
    let link = div().id(SharedString::from(format!("face-{}", user.login))).flex_none();
    let link = leads_to(link.aria_label(user.login.clone()), account, Route::profile(&user.login)).child(picture);
    cards::pointed(link, account, Subject::Person { login: user.login.clone() }).into_any_element()
}

/// Someone's picture and name.
pub fn person(account: u64, user: &User, cx: &App) -> Div {
    hstack(8.).child(face(account, user, 20., cx)).child(login(account, &user.login))
}

/// A colored dot and the name of a programming language.
pub fn language_dot(name: &str, hex: u32) -> Div {
    hstack(5.).flex_none().child(div().size(px(12.)).rounded_full().bg(color(hex))).child(name.to_string())
}

/// The text of a diff line, as it is drawn, with tabs expanded to column stops.
pub fn shown_text(diff: &FileDiff, row: usize, tab_width: u8) -> String {
    crate::diff_look::shown_diff_line(diff, row, tab_width)
}

/// Backgrounds of a diff line: for the text, and for the line number.
pub fn diff_colors(kind: RowKind, p: &Palette) -> (u32, u32) {
    match kind {
        RowKind::Added => (p.diff_blob_addition_line_bg, p.diff_blob_addition_num_bg),
        RowKind::Removed => (p.diff_blob_deletion_line_bg, p.diff_blob_deletion_num_bg),
        RowKind::Hunk => (p.diff_blob_hunk_line_bg, p.diff_blob_hunk_num_bg_rest),
        RowKind::Context | RowKind::NoNewline => (p.bg_default, p.bg_default),
    }
}

/// A square button with only an icon.
pub fn icon_button(id: impl Into<ElementId>, icon: Octicon, name: &'static str, p: &Palette) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(name)
        .size(px(28.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
        .child(octicon(icon, p.fg_muted))
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn finds_code_in_titles() {
        let spans = |text: &str| {
            let (out, spans) = code_spans(text);
            let code: Vec<_> = spans.into_iter().map(|at| out[at].to_string()).collect();
            (out, code)
        };
        assert_eq!(spans("Add `é gh` to `x`!"), ("Add é gh to x!".into(), vec!["é gh".into(), "x".into()]));
        assert_eq!(spans("An `open one"), ("An `open one".into(), vec![]));
        assert_eq!(spans("Two `` ticks"), ("Two `` ticks".into(), vec![]));
    }

    #[test]
    fn groups_digits() {
        let all = [0, 42, 999, 1_000, 1_234, 1_234_567].map(grouped);
        assert_eq!(all, ["0", "42", "999", "1,000", "1,234", "1,234,567"]);
    }

    #[test]
    fn page_width_modes_map_to_default_wide_and_unbounded() {
        assert_eq!(page_max_width_for(settings::PageWidth::Default), Some(PAGE));
        assert_eq!(page_max_width_for(settings::PageWidth::Wide), Some(PAGE_WIDE));
        assert_eq!(page_max_width_for(settings::PageWidth::Full), None);
    }
}
