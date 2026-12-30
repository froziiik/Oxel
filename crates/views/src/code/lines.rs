//! The lines of a file: wrapped or not, with very long ones cut until the user opens them.
//!
//! A line of a packed script can have a million letters. Shaping one takes longer than a frame, so
//! only its start is drawn. Once opened it's drawn in parts, each a row of the list.

use std::{
    collections::{BTreeMap, HashSet},
    ops::Range,
    rc::Rc,
};

use gpui_kit::{prelude::*, *};
use ui::{ActiveLook, ContextMenuExt, Octicon, RichText, Scrollbar, TextBetween, color, keep_selection, octicon};

use super::file::{FileView, GUTTER};
use crate::{bits::grouped, diff_look, hub};

/// So many letters of a line show before the user opens it.
const CUT: usize = 2_000;
/// An opened line is drawn in parts of so many letters.
const PART: usize = 10_000;

/// One row: a line, or a part of a very long one.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    line: usize,
    /// The bytes of the line it shows.
    shows: Range<usize>,
    /// How many letters of the line aren't shown at all.
    hidden: usize,
}

/// Where the letter with this number starts, and the end of the text if there are fewer.
fn letter(text: &str, number: usize) -> usize {
    // No letter has less than a byte, which answers for nearly all lines at once.
    if text.len() <= number { text.len() } else { text.char_indices().nth(number).map_or(text.len(), |(at, _)| at) }
}

fn rows_of(line: usize, text: &str, opened: bool) -> Vec<Row> {
    let cut = letter(text, CUT);
    if cut == text.len() || !opened {
        let hidden = text[cut..].chars().count();
        return vec![Row { line, shows: 0..cut, hidden }];
    }
    let mut rows = vec![];
    let mut from = 0;
    while from < text.len() {
        let to = from + letter(&text[from..], PART);
        rows.push(Row { line, shows: from..to, hidden: 0 });
        from = to;
    }
    rows
}

/// The part of sorted marks that falls into `shows`, counted from its start.
fn marks_in<T: Clone>(marks: &[(Range<usize>, T)], shows: &Range<usize>) -> Vec<(Range<usize>, T)> {
    let first = marks.partition_point(|(at, _)| at.end <= shows.start);
    let inside = marks[first..].iter().take_while(|(at, _)| at.start < shows.end);
    inside
        .map(|(at, mark)| {
            let (from, to) = (at.start.max(shows.start), at.end.min(shows.end));
            (from - shows.start..to - shows.start, mark.clone())
        })
        .collect()
}

/// How the lines of a file are laid out.
pub(super) struct Sheet {
    pub wrap: bool,
    rows: Vec<Row>,
    opened: HashSet<usize>,
    /// Lines that are folded, with the last one that each hides.
    folded: BTreeMap<usize, usize>,
    /// The widest row, which decides how far the list scrolls sideways.
    widest: usize,
    scroll: UniformListScrollHandle,
    /// Rows of different heights, when lines wrap.
    list: ListState,
    /// Last applied line height, so changing code font size keeps the top line in place.
    line_height: f32,
}

impl Sheet {
    pub fn new(cx: &App) -> Self {
        let wrap = hub(cx).read(cx).settings.code.wrap_lines;
        let list = ListState::new(0, ListAlignment::Top, px(600.));
        Self {
            wrap,
            rows: vec![],
            opened: HashSet::new(),
            folded: BTreeMap::new(),
            widest: 0,
            scroll: UniformListScrollHandle::new(),
            list,
            line_height: line_height(cx),
        }
    }

    pub(super) fn keep_scroll(&mut self, cx: &App) {
        let next = line_height(cx);
        if (self.line_height - next).abs() > 0.01 {
            if !self.wrap {
                let top = self.row_of(self.top(self.line_height));
                self.scroll.scroll_to_item_strict(top, ScrollStrategy::Top);
            }
            self.line_height = next;
        }
        self.list.remeasure();
    }

    /// Takes the lines of another file, or of a newer version.
    pub fn set_lines(&mut self, lines: &[String]) {
        self.opened.clear();
        self.folded.clear();
        self.arrange(lines);
    }

    fn arrange(&mut self, lines: &[String]) {
        let opened = &self.opened;
        self.rows.clear();
        let mut hidden_to = None;
        for (i, text) in lines.iter().enumerate() {
            if hidden_to.is_some_and(|to| i <= to) {
                continue;
            }
            self.rows.extend(rows_of(i, text, opened.contains(&i)));
            hidden_to = self.folded.get(&i).copied();
        }
        // Letters from about here on, such as Chinese ones, are two columns wide.
        let width = |row: &Row| {
            let text = &lines[row.line][row.shows.clone()];
            text.chars().map(|c| 1 + usize::from(c >= '\u{1100}')).sum::<usize>() + 30 * usize::from(row.hidden > 0)
        };
        self.widest = (0..self.rows.len()).max_by_key(|i| width(&self.rows[*i])).unwrap_or_default();
        self.list.reset(self.rows.len());
    }

    /// Opens every fold that hides this line. Says whether there was one.
    fn unfold_to(&mut self, line: usize, lines: &[String]) -> bool {
        let before = self.folded.len();
        self.folded.retain(|from, to| !(*from < line && line <= *to));
        let any = self.folded.len() != before;
        if any {
            self.arrange(lines);
        }
        any
    }

    /// The lines between two rows, with those that are folded.
    fn between(&self, from: usize, to: usize) -> Vec<(usize, Range<usize>)> {
        let hidden = |row: &Row, next: usize| (row.line + 1..next).map(|line| (line, 0..usize::MAX));
        let mut out = vec![];
        for (at, row) in self.rows.iter().enumerate().take(to).skip(from) {
            if at > from {
                out.push((row.line, row.shows.clone()));
            }
            if let Some(next) = self.rows.get(at + 1) {
                out.extend(hidden(row, next.line));
            }
        }
        out
    }

    fn row_of(&self, line: usize) -> usize {
        self.rows.partition_point(|row| row.line < line)
    }

    /// Scrolls to a line, counted from 0, with some of what is before it.
    pub fn reveal(&self, line: usize) {
        let row = self.row_of(line);
        self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        self.list.scroll_to(ListOffset { item_ix: row.saturating_sub(8), offset_in_item: px(0.) });
    }

    /// Scrolls until a line, counted from 0, is the first one on screen, with so many lines above it.
    pub fn reveal_at_top(&self, line: usize, above: usize) {
        let row = self.row_of(line).saturating_sub(above);
        self.scroll.scroll_to_item_strict(row, ScrollStrategy::Top);
        self.list.scroll_to(ListOffset { item_ix: row, offset_in_item: px(0.) });
    }

    /// The first line on screen.
    fn top(&self, line_height: f32) -> usize {
        let row = if self.wrap {
            self.list.logical_scroll_top().item_ix
        } else {
            // A line that begins at the top can be a rounding error away from it.
            (f32::from(-self.scroll.0.borrow().base_handle.offset().y) / line_height + 0.01).max(0.) as usize
        };
        self.rows.get(row).map_or(0, |row| row.line)
    }

    fn set_wrap(&mut self, wrap: bool, line_height: f32) {
        if self.wrap == wrap {
            return;
        }
        let top = self.row_of(self.top(line_height));
        self.wrap = wrap;
        self.scroll.scroll_to_item(top, ScrollStrategy::Top);
        self.list.scroll_to(ListOffset { item_ix: top, offset_in_item: px(0.) });
    }
}

fn line_height(cx: &App) -> f32 {
    f32::from(cx.look().code_size) * 1.667
}

impl FileView {
    /// The first line on screen, counted from 0.
    pub(super) fn top_line(&self, cx: &App) -> usize {
        self.sheet.top(line_height(cx))
    }

    /// A line with its number, as the names at the top show it. `None` if the file has no such line.
    pub(super) fn name_row(&self, line: usize, cx: &App) -> Option<Div> {
        let row = self.sheet.rows.get(self.sheet.row_of(line)).filter(|row| row.line == line)?;
        let p = cx.palette();
        let look = cx.look();
        let (text, marks) = self.colored(row);
        let number = div().w(px(GUTTER - 8.)).flex_none().pr(px(12.)).text_right().text_color(color(p.fg_muted));
        Some(
            div()
                .w_full()
                .h(px(line_height(cx)))
                .flex()
                .items_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .font_family(look.code_font.clone())
                .font_features(look.code_features())
                .text_size(look.code_size)
                .line_height(px(line_height(cx)))
                .child(number.child((line + 1).to_string()))
                .child(div().pl(px(8.)).child(StyledText::new(text).with_highlights(marks))),
        )
    }

    /// The text of a row and its colors.
    fn colored(&self, row: &Row) -> (SharedString, Vec<(Range<usize>, HighlightStyle)>) {
        let text = SharedString::from(self.lines[row.line][row.shows.clone()].to_string());
        let marks = self.colors.as_ref().and_then(|c| c.get(row.line)).map(|marks| marks_in(marks, &row.shows));
        let paint = |(at, c)| (at, HighlightStyle { color: Some(c), ..Default::default() });
        (text, marks.unwrap_or_default().into_iter().map(paint).collect())
    }

    pub(super) fn sync_wrap(&mut self, cx: &mut Context<Self>) {
        let wrap = hub(cx).read(cx).settings.code.wrap_lines;
        if self.sheet.wrap == wrap {
            return;
        }
        if !wrap && !self.sheet.opened.is_empty() {
            self.sheet.opened.clear();
            self.sheet.arrange(&self.lines);
        }
        self.sheet.set_wrap(wrap, line_height(cx));
    }

    pub(super) fn toggle_wrap(&mut self, cx: &mut Context<Self>) {
        let wrap = !self.sheet.wrap;
        if !wrap && !self.sheet.opened.is_empty() {
            // One row can't hold an opened line.
            self.sheet.opened.clear();
            self.sheet.arrange(&self.lines);
        }
        self.sheet.set_wrap(wrap, line_height(cx));
        hub(cx).clone().update(cx, |hub, cx| hub.set(&["code", "wrap_lines"], wrap, cx));
        cx.notify();
    }

    /// Shows all of a very long line. Lines wrap from then on, though only on this page.
    fn open_line(&mut self, line: usize, cx: &mut Context<Self>) {
        self.sheet.set_wrap(true, line_height(cx));
        let top = self.sheet.list.logical_scroll_top();
        self.sheet.opened.insert(line);
        self.sheet.arrange(&self.lines);
        self.sheet.list.scroll_to(top);
        cx.notify();
    }

    /// Scrolls to a line with a match, and opens it if the match is in what isn't shown.
    pub(super) fn show_match(&mut self, line: usize, needle: &str, cx: &mut Context<Self>) {
        self.sheet.unfold_to(line, &self.lines);
        let Some(row) = self.sheet.rows.get(self.sheet.row_of(line)) else { return };
        if row.hidden > 0 && !self.lines[line][row.shows.clone()].to_lowercase().contains(needle) {
            self.open_line(line, cx);
        }
        let rows = self.sheet.rows.iter().enumerate().skip(self.sheet.row_of(line)).take_while(|(_, r)| r.line == line);
        let mut parts = rows.filter(|(_, r)| self.lines[line][r.shows.clone()].to_lowercase().contains(needle));
        match parts.next() {
            Some((part, row)) if row.shows.start > 0 => {
                self.sheet.list.scroll_to(ListOffset { item_ix: part, offset_in_item: px(0.) });
            }
            _ => self.sheet.reveal(line),
        }
    }

    /// Scrolls to a line, counted from 0, even if it's folded away.
    pub(super) fn reveal_line(&mut self, line: usize) {
        self.sheet.unfold_to(line, &self.lines);
        self.sheet.reveal(line);
    }

    pub(super) fn reveal_line_at_top(&mut self, line: usize, above: usize) {
        self.sheet.unfold_to(line, &self.lines);
        self.sheet.reveal_at_top(line, above);
    }

    #[cfg(test)]
    pub(super) fn rows_shown(&self) -> Vec<usize> {
        self.sheet.rows.iter().map(|row| row.line).collect()
    }

    #[cfg(test)]
    pub(super) fn lines_between(&self, from: usize, to: usize) -> Vec<usize> {
        self.sheet.between(from, to).into_iter().map(|(line, _)| line).collect()
    }

    pub(super) fn toggle_fold(&mut self, line: usize, cx: &mut Context<Self>) {
        let Some(end) = self.fields.as_ref().and_then(|fields| fields.ends.get(&line)).copied() else { return };
        if self.sheet.folded.remove(&line).is_none() {
            self.sheet.folded.insert(line, end);
        }
        let top = self.sheet.list.logical_scroll_top();
        self.sheet.arrange(&self.lines);
        self.sheet.list.scroll_to(top);
        cx.notify();
    }

    /// The field under the pointer, or in the chosen line, below the code.
    fn field_bar(&self, cx: &App) -> Option<AnyElement> {
        let fields = self.fields.as_ref()?;
        let p = cx.palette();
        let line = self.pointed.or(self.selection.map(|(from, _)| from - 1));
        let path = line.and_then(|line| fields.paths.get(line)).filter(|path| !path.is_empty()).cloned();
        let bar = div()
            .id("field-path")
            .flex_none()
            .h(px(28.))
            .px(px(16.))
            .flex()
            .items_center()
            .border_t_1()
            .border_color(color(p.border_muted))
            .bg(color(p.bg_muted))
            .font_family(cx.look().code_font.clone())
            .text_size(px(12.))
            .text_color(color(p.fg_muted));
        Some(bar.child(div().min_w_0().truncate().children(path)).into_any_element())
    }

    pub(super) fn code_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity();
        let between: TextBetween = Rc::new(move |from, to, cx| {
            let this = view.read(cx);
            let rows = this.sheet.between(from as usize, to as usize).into_iter();
            rows.map(|(line, shows)| {
                let shows = shows.start..shows.end.min(this.lines[line].len());
                this.raw_lines
                    .get(line)
                    .map(|raw| render::tabs::copy_slice(raw, shows.clone(), this.tab_width as usize))
                    .unwrap_or_else(|| this.lines[line][shows].to_string())
                    .into()
            })
            .collect()
        });
        let names = self.names_on_top(cx);
        let body = div().id("file-code-scroll").relative().flex_1().min_h_0().min_w_0();
        if self.sheet.wrap {
            let draw = cx.processor(|this: &mut Self, row: usize, _, cx| this.code_row(row, cx));
            let rows = list(self.sheet.list.clone(), draw).size_full();
            let body = body
                .child(keep_selection(format!("lines {}", self.path), between, rows))
                .children(names)
                .child(Scrollbar::vertical(&self.sheet.list));
            return self.with_field_bar(body, cx);
        }
        let draw = cx.processor(|this: &mut Self, range: Range<usize>, _, cx| {
            range.map(|row| this.code_row(row, cx)).collect::<Vec<_>>()
        });
        let rows = uniform_list("code-lines", self.sheet.rows.len(), draw)
            .with_width_from_item(Some(self.sheet.widest))
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .track_scroll(&self.sheet.scroll)
            .size_full();
        let body = body
            .child(keep_selection(format!("lines {}", self.path), between, rows))
            .children(names)
            .child(Scrollbar::vertical(&self.sheet.scroll))
            .child(Scrollbar::horizontal(&self.sheet.scroll));
        let body = body.on_scroll(|event: &ScrollEvent, window, cx| {
            if matches!(event.touch_phase, TouchPhase::Started | TouchPhase::Moved) && event.delta.precise() {
                ui::note_horizontal_scroll(window, cx);
            }
        });
        self.with_field_bar(body, cx)
    }

    fn with_field_bar(&self, body: Stateful<Div>, cx: &App) -> AnyElement {
        match self.field_bar(cx) {
            None => body.into_any_element(),
            Some(bar) => div().flex_1().min_h_0().min_w_0().flex().flex_col().child(body).child(bar).into_any_element(),
        }
    }

    /// The arrow that folds what this line holds.
    fn fold_arrow(&self, line: usize, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        self.fields.as_ref()?.ends.get(&line)?;
        let p = cx.palette();
        let folded = self.sheet.folded.contains_key(&line);
        let icon = if folded { Octicon::ChevronRight } else { Octicon::ChevronDown };
        Some(
            div()
                .id(("fold", line))
                .role(Role::Button)
                .aria_label(if folded { "Unfold" } else { "Fold" })
                .aria_expanded(!folded)
                .absolute()
                .right_0()
                .top_0()
                .h_full()
                .w(px(14.))
                .flex()
                .items_center()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_fold(line, cx);
                }))
                .child(octicon(icon, p.fg_muted).size(px(12.))),
        )
    }

    /// Where the word searched for is in a text.
    fn hits(&self, text: &str, cx: &App) -> Vec<(Range<usize>, HighlightStyle)> {
        let Some(needle) = self.find.active_needle() else {
            return vec![];
        };
        let look =
            HighlightStyle { background_color: Some(color(cx.palette().bg_attention_emphasis)), ..Default::default() };
        crate::find::matches(text, needle).into_iter().map(|at| (at, look)).collect()
    }

    fn code_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.sheet.rows.get(index) else { return div().into_any_element() };
        let p = cx.palette();
        let look = cx.look().clone();
        let wrap = self.sheet.wrap;
        let line_h = px(line_height(cx));
        let line = row.line;
        let line_no = line + 1;
        let selected = self.selection.is_some_and(|(a, b)| line_no >= a && line_no <= b);
        let bg = if selected {
            p.bg_attention_muted
        } else if self.find.open && self.find_matches.get(self.find.current) == Some(&line) {
            p.bg_accent_muted
        } else {
            p.bg_default
        };
        let (text, marks) = self.colored(row);
        let hits = self.hits(&text, cx);
        let links = self.links_in(&text, &marks, p);
        let view = cx.weak_entity();
        let copy =
            self.raw_lines.get(line).and_then(|raw| diff_look::copy_for_tabs_at(raw, row.shows.start, self.tab_width));
        let rich = RichText {
            id: ("file-line", index as u64).into(),
            order: index as u64,
            styled: StyledText::new(text.clone()).with_highlights(combine_highlights(marks, hits)),
            text,
            code: vec![],
            links,
            on_link: Rc::new(move |name, _, _, cx| {
                let _ = view.update(cx, |this, cx| this.find_uses(name, cx));
            }),
            copy,
        };
        let more = (row.hidden > 0).then(|| {
            div()
                .id(("open-line", line))
                .role(Role::Button)
                .aria_label(format!("Show all of line {line_no}"))
                .flex_none()
                .cursor_pointer()
                .text_color(color(p.fg_link))
                .hover(|s| s.underline())
                .on_click(cx.listener(move |this, _, _, cx| this.open_line(line, cx)))
                .child(format!("… {} more characters", grouped(row.hidden as u64)))
        });
        let folded = self.sheet.folded.get(&line).map(|to| {
            let says = grouped((to - line) as u64);
            div()
                .id(("folded", line))
                .role(Role::Button)
                .aria_label("Unfold")
                .flex_none()
                .ml(px(8.))
                .px(px(6.))
                .rounded(px(4.))
                .bg(color(p.bg_accent_muted))
                .text_color(color(p.fg_muted))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_fold(line, cx)))
                .child(format!("… {says} {}", if *to == line + 1 { "line" } else { "lines" }))
        });
        // Only the first part of a line has its number.
        let number = (row.shows.start == 0).then(|| {
            div()
                .id(("ln", line_no))
                .role(Role::Button)
                .aria_label(format!("Select line {line_no}"))
                .size_full()
                .pr(px(12.))
                .text_right()
                .bg(color(bg))
                .text_color(color(p.fg_muted))
                .cursor_pointer()
                .hover(|s| s.text_color(color(p.fg_default)))
                .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                    this.click_line(line_no, e.modifiers().shift, cx);
                }))
                .child(line_no.to_string())
                .context_menu({
                    let view = cx.weak_entity();
                    move |menu, _, cx| match view.upgrade() {
                        Some(view) => view.update(cx, |this, cx| this.line_menu(line_no, menu, cx)),
                        None => menu,
                    }
                })
        });
        // The numbers stay in place while the text scrolls sideways.
        let scrolled = if wrap { px(0.) } else { self.sheet.scroll.0.borrow().base_handle.offset().x };
        let numbers = div()
            .absolute()
            .top_0()
            .left(-scrolled)
            .h_full()
            .w(px(GUTTER - 8.))
            .bg(color(p.bg_default))
            .children(number)
            .children((row.shows.start == 0).then(|| self.fold_arrow(line, cx)).flatten());
        div()
            .id(("line-row", index))
            .when(self.fields.is_some(), |d| {
                d.on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    if *over {
                        this.pointed = Some(line);
                    } else if this.pointed == Some(line) {
                        this.pointed = None;
                    }
                    cx.notify();
                }))
            })
            .relative()
            .w_full()
            .bg(color(bg))
            .font_family(look.code_font.clone())
            .font_features(look.code_features())
            .text_size(look.code_size)
            .line_height(line_h)
            .map(|d| match wrap {
                true => d.min_h(line_h).pl(px(GUTTER)).pr(px(16.)).child(rich).children(more).children(folded),
                false => {
                    let text =
                        div().flex_none().pl(px(GUTTER)).pr(px(16.)).flex().child(rich).children(more).children(folded);
                    d.h(line_h).flex().items_center().whitespace_nowrap().child(text)
                }
            })
            .child(numbers)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn a_very_long_line_is_cut_until_it_is_opened() {
        assert_eq!(rows_of(3, "short", false), [Row { line: 3, shows: 0..5, hidden: 0 }]);
        assert_eq!(rows_of(0, "", true), [Row { line: 0, shows: 0..0, hidden: 0 }]);
        // Letters of two bytes: nothing is cut in the middle of one.
        let long = "ä".repeat(25_000);
        assert_eq!(rows_of(0, &long, false), [Row { line: 0, shows: 0..4_000, hidden: 23_000 }]);
        let parts = rows_of(0, &long, true);
        assert_eq!(parts.iter().map(|r| r.shows.len()).collect::<Vec<_>>(), [20_000, 20_000, 10_000]);
        assert_eq!(parts.iter().map(|r| &long[r.shows.clone()]).collect::<String>(), long);
        let fits = "x".repeat(CUT);
        assert_eq!(rows_of(0, &fits, false)[0].hidden, 0);
    }

    #[test]
    fn colors_follow_their_part() {
        let marks = [(0..4, 'a'), (6..12, 'b'), (12..15, 'c')];
        assert_eq!(marks_in(&marks, &(0..8)), [(0..4, 'a'), (6..8, 'b')]);
        assert_eq!(marks_in(&marks, &(8..20)), [(0..4, 'b'), (4..7, 'c')]);
        assert!(marks_in(&marks, &(20..30)).is_empty());
    }
}
