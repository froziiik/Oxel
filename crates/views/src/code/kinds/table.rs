//! CSV and TSV as a table that is sorted and searched. Only the cells in sight are drawn.

use std::{ops::Range, sync::Arc};

use gpui_kit::{prelude::*, *};
use render::files::csv::{self, Table};
use ui::{ActiveLook, Input, InputEvent, InputState, Octicon, Scrollbar, Small, Tooltip, color, octicon};

use super::notice;
use crate::bits::{grouped, gutter, hstack, one_line};

const ROW: f32 = 33.;
/// Room for the line numbers.
const LINES: f32 = 72.;
const NARROWEST: f32 = 64.;
const WIDEST: f32 = 360.;
/// Letters of a cell that are drawn.
const MAX_LETTERS: usize = 200;
/// Rows that decide how wide a column is.
const MEASURED: usize = 200;

pub struct TableView {
    table: Option<Arc<Table>>,
    /// The left edge of every column, and the right edge of the last.
    edges: Vec<f32>,
    wrong: usize,
    order: Arc<Vec<u32>>,
    /// A column, and whether the largest comes first.
    sort: Option<(usize, bool)>,
    needle: String,
    /// Counts the orders asked for. Only the last one is taken.
    asked: usize,
    search: Option<Entity<InputState>>,
    wants_focus: bool,
    scroll: UniformListScrollHandle,
}

fn cut(text: &str) -> String {
    let short = &text[..text.char_indices().nth(MAX_LETTERS).map_or(text.len(), |(at, _)| at)];
    one_line(short)
}

/// Column edges from the letters in the first rows.
fn edges(table: &Table) -> Vec<f32> {
    let width = |text: &str| {
        // Letters from about here on, such as Chinese ones, are twice as wide.
        let letters = text.chars().take(MAX_LETTERS).map(|c| if c >= '\u{1100}' { 15. } else { 8. });
        (letters.sum::<f32>() + 28.).clamp(NARROWEST, WIDEST)
    };
    let mut at = LINES;
    let mut out = vec![at];
    for column in 0..table.columns() {
        let cells = (0..table.len().min(MEASURED)).map(|row| width(table.cell(row, column)));
        // The head has room for its arrow.
        at += cells.fold((width(table.head(column)) + 20.).min(WIDEST), f32::max);
        out.push(at);
    }
    out
}

/// The columns between two places.
fn in_sight(edges: &[f32], from: f32, to: f32) -> Range<usize> {
    let columns = edges.len().saturating_sub(1);
    let first = edges.partition_point(|edge| *edge <= from).saturating_sub(1).min(columns);
    first..edges.partition_point(|edge| *edge < to).clamp(first, columns)
}

impl TableView {
    pub fn new(path: &str, text: Arc<String>, cx: &mut Context<Self>) -> Self {
        let separator = csv::separator(path, &text);
        let work = cx.background_spawn(async move {
            let table = Table::parse(&text, separator);
            (edges(&table), table.wrong_rows(), Arc::new(table.order(None, "")), Arc::new(table))
        });
        cx.spawn(async move |this, cx| {
            let (edges, wrong, order, table) = work.await;
            let _ = this.update(cx, |this, cx| {
                (this.edges, this.wrong, this.order, this.table) = (edges, wrong, order, Some(table));
                if !this.needle.is_empty() || this.sort.is_some() {
                    this.arrange(cx);
                }
                cx.notify();
            });
        })
        .detach();
        Self {
            table: None,
            edges: vec![],
            wrong: 0,
            order: Arc::default(),
            sort: None,
            needle: String::new(),
            asked: 0,
            search: None,
            wants_focus: false,
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.search {
            Some(search) => search.read(cx).focus_handle(cx).focus(window, cx),
            None => self.wants_focus = true,
        }
        cx.notify();
    }

    fn arrange(&mut self, cx: &mut Context<Self>) {
        self.asked += 1;
        let Some(table) = self.table.clone() else { return };
        let (asked, sort, needle) = (self.asked, self.sort, self.needle.clone());
        let work = cx.background_spawn(async move { table.order(sort, &needle) });
        cx.spawn(async move |this, cx| {
            let order = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.asked == asked {
                    this.order = Arc::new(order);
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Smallest first, then largest first, then as in the file.
    fn sort_by(&mut self, column: usize, cx: &mut Context<Self>) {
        self.sort = match self.sort {
            Some((c, false)) if c == column => Some((column, true)),
            Some((c, true)) if c == column => None,
            _ => Some((column, false)),
        };
        self.arrange(cx);
        cx.notify();
    }

    fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(search) = &self.search {
            return search.clone();
        }
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search rows…"));
        cx.subscribe(&search, |this, search, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.needle = search.read(cx).value().to_string();
                this.arrange(cx);
            }
        })
        .detach();
        if std::mem::take(&mut self.wants_focus) {
            search.read(cx).focus_handle(cx).focus(window, cx);
        }
        self.search = Some(search.clone());
        search
    }

    fn bar(&mut self, table: &Table, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let search = self.search(window, cx);
        let rows = |n: usize| format!("{} {}", grouped(n as u64), if n == 1 { "row" } else { "rows" });
        let shown = match self.needle.trim() {
            "" => rows(table.len()),
            _ => format!("{} of {}", grouped(self.order.len() as u64), rows(table.len())),
        };
        let mut notes = vec![];
        if self.wrong > 0 {
            notes.push(format!("{} with a wrong number of cells", rows(self.wrong)));
        }
        if let Some(line) = table.open_quote {
            notes.push(format!("The quote that opens in line {line} is never closed"));
        }
        if table.more_columns() > 0 {
            notes.push(format!("{} more columns aren't shown", grouped(table.more_columns() as u64)));
        }
        hstack(12.)
            .flex_none()
            .h(px(48.))
            .px(gutter(window))
            .border_b_1()
            .border_color(color(p.border_default))
            .text_size(px(12.))
            .child(div().w(px(260.)).flex_none().child(Input::new(&search).aria_label("Search rows").small()))
            .child(div().flex_none().text_color(color(p.fg_muted)).child(shown))
            .when(!notes.is_empty(), |d| {
                d.child(octicon(Octicon::Alert, p.fg_attention).flex_none())
                    .child(div().min_w_0().truncate().text_color(color(p.fg_attention)).child(notes.join(" · ")))
            })
    }

    fn cell(&self, column: usize) -> Div {
        let width = self.edges[column + 1] - self.edges[column];
        div().absolute().top_0().left(px(self.edges[column])).w(px(width)).h_full().px(px(12.)).flex().items_center()
    }

    fn sight(&self, window: &Window) -> Range<usize> {
        let from = -f32::from(self.scroll.0.borrow().base_handle.offset().x);
        in_sight(&self.edges, from + LINES, from + f32::from(window.viewport_size().width))
    }

    fn head(&self, table: &Table, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let scrolled = self.scroll.0.borrow().base_handle.offset().x;
        let cells = self.sight(window).map(|column| {
            let down = self.sort.filter(|(c, _)| *c == column).map(|(_, down)| down);
            let arrow = down.map(|down| if down { Octicon::ArrowDown } else { Octicon::ArrowUp });
            let name = cut(table.head(column));
            self.cell(column)
                .id(("table-head", column))
                .role(Role::Button)
                .aria_label(format!("Sort by {name}"))
                .gap(px(4.))
                .cursor_pointer()
                .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                .on_click(cx.listener(move |this, _, _, cx| this.sort_by(column, cx)))
                .child(div().min_w_0().truncate().child(name))
                .children(arrow.map(|icon| octicon(icon, p.fg_muted).size(px(12.)).flex_none()))
        });
        div()
            .flex_none()
            .relative()
            .w_full()
            .h(px(ROW + 1.))
            .overflow_hidden()
            .bg(color(p.bg_muted))
            .border_b_1()
            .border_color(color(p.border_default))
            .font_weight(FontWeight::SEMIBOLD)
            .child(div().absolute().top_0().left(scrolled).h_full().children(cells))
            .child(div().absolute().top_0().left_0().w(px(LINES)).h_full().bg(color(p.bg_muted)))
    }

    fn row(&self, at: usize, table: &Table, sight: Range<usize>, cx: &App) -> AnyElement {
        let p = cx.palette();
        let row = self.order[at] as usize;
        let scrolled = self.scroll.0.borrow().base_handle.offset().x;
        let wrong = table.wrong(row);
        let cells =
            sight.map(|column| self.cell(column).child(div().min_w_0().truncate().child(cut(table.cell(row, column)))));
        let line = table.line(row);
        div()
            .id(("table-row", at))
            .relative()
            .h(px(ROW))
            .min_w_full()
            .w(px(self.edges.last().copied().unwrap_or(LINES)))
            .flex_none()
            .border_b_1()
            .border_color(color(p.border_muted))
            .children(cells)
            // The line stays in place while the cells scroll sideways.
            .child(
                div()
                    .id(("table-line", at))
                    .absolute()
                    .top_0()
                    .left(-scrolled)
                    .w(px(LINES))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_end()
                    .pr(px(12.))
                    .bg(color(p.bg_default))
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .when_some(wrong, |d, count| {
                        let cells = if count == 1 { "cell" } else { "cells" };
                        let columns = table.columns() + table.more_columns();
                        let note = format!("Line {line} has {count} {cells}, the head has {columns}");
                        d.aria_label(note.clone())
                            .text_color(color(p.fg_attention))
                            .child(octicon(Octicon::Alert, p.fg_attention).size(px(12.)).mr(px(4.)))
                            .tooltip(move |w, cx| Tooltip::new(note.clone()).build(w, cx))
                    })
                    .child(line.to_string()),
            )
            .into_any_element()
    }
}

impl Render for TableView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(table) = self.table.clone() else { return div().size_full() };
        if table.is_empty() {
            return notice("This table is empty.", cx);
        }
        let bar = self.bar(&table, window, cx);
        let rows = uniform_list(
            "table-rows",
            self.order.len(),
            cx.processor(move |this, range: Range<usize>, window, cx| {
                let sight = this.sight(window);
                range.map(|at| this.row(at, &table, sight.clone(), cx)).collect::<Vec<_>>()
            }),
        )
        .with_width_from_item(Some(0))
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .track_scroll(&self.scroll)
        .size_full();
        let table = self.table.clone().unwrap_or_default();
        div().size_full().flex().flex_col().child(bar).child(self.head(&table, window, cx)).child(
            ui::guards_horizontal_scroll(
                div()
                    .id("table-scroll")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(rows)
                    .child(Scrollbar::vertical(&self.scroll))
                    .child(Scrollbar::horizontal(&self.scroll)),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn only_columns_in_sight_are_drawn() {
        let edges = [72., 172., 272., 372.];
        assert_eq!(in_sight(&edges, 72., 1000.), 0..3);
        assert_eq!(in_sight(&edges, 180., 260.), 1..2);
        assert_eq!(in_sight(&edges, 172., 272.), 1..2);
        assert_eq!(in_sight(&edges, 5000., 6000.), 3..3);
        assert_eq!(in_sight(&[72.], 0., 100.), 0..0);
        assert_eq!(in_sight(&[], 0., 100.), 0..0);
    }

    #[gpui_kit::test]
    fn a_head_sorts_down_then_up_then_not_at_all(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            ui::theme::apply(ui::Look::default(), WindowAppearance::Light, cx);
        });
        let text = Arc::new("n,who\n2,ada\n1,mona\n3\n".to_string());
        let (view, cx) = cx.add_window_view(|_, cx| TableView::new("a.csv", text, cx));
        cx.run_until_parked();
        let order = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| view.order.to_vec());
        assert_eq!(order(cx), [0, 1, 2]);
        assert_eq!(view.read_with(cx, |view, _| view.wrong), 1);
        for expected in [[1, 0, 2], [2, 0, 1], [0, 1, 2]] {
            view.update(cx, |view, cx| view.sort_by(0, cx));
            cx.run_until_parked();
            assert_eq!(order(cx), expected);
        }
        // Drawn with a search that has no rows.
        view.update(cx, |view, cx| {
            view.needle = "nobody".into();
            view.arrange(cx);
        });
        cx.run_until_parked();
        assert!(order(cx).is_empty());
    }

    #[test]
    fn columns_are_as_wide_as_their_text() {
        let table = Table::parse(&format!("a,b\n1,{}\n", "x".repeat(5_000)), ',');
        assert_eq!(edges(&table), [LINES, LINES + NARROWEST + 20., LINES + NARROWEST + 20. + WIDEST]);
        assert_eq!(cut(&"é\n".repeat(500)).chars().count(), 199);
    }
}
