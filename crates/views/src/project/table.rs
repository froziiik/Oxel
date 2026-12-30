//! Precomputed table layout, inline cell editing, and rendering for a project view.

use std::collections::{HashMap, HashSet};

use github::projects::{Field, Item, Project, View};
use gpui_kit::{prelude::*, *};
use ui::{
    ActiveLook, Button, ButtonVariants, ContextMenuExt, DropdownMenu, Input, Octicon, Scrollbar, Small, Tooltip, color,
    menu_item, octicon,
};

use super::{
    ProjectPage,
    actions::{AddSlot, CellEdit},
    cells::{draw_cell, option_ring},
    model::{self, Cell, ItemKind, format_number},
    ops::is_pending,
    rows::DraggedRow,
};
use crate::{
    Route,
    bits::{counter, grouped, hstack, icon_button},
};

pub(super) const HEADER_HEIGHT: f32 = 34.;
pub(super) const ROW_HEIGHT: f32 = 37.;
pub(super) const GROUP_HEIGHT: f32 = 44.;
const NUM_COL_WIDTH: f32 = 60.;
const TITLE_COL_WIDTH: f32 = 480.;
const LABELS_COL_WIDTH: f32 = 300.;
const DEFAULT_COL_WIDTH: f32 = 200.;

pub(super) enum TableRow {
    Group {
        key: Option<String>,
        name: String,
        color: Option<String>,
        count: usize,
        sums: Vec<(String, String)>,
        collapsed: bool,
        item_ids: Vec<String>,
    },
    Item {
        item_id: String,
        row_num: usize,
        cells: Vec<Cell>,
        route: Option<Route>,
        is_draft: bool,
    },
    AddItem {
        group_key: Option<String>,
    },
}

#[derive(Default)]
pub(super) struct TableData {
    pub columns: Vec<Field>,
    pub rows: Vec<TableRow>,
    pub item_count: usize,
    /// Chosen on this Mac, by field.
    pub widths: HashMap<String, f32>,
}

impl TableData {
    /// Recomputes visible columns, sorting, grouping, sums and cell values from `project`, `view`,
    /// `items` and `folded`. Called only when data, view, filter or folding change.
    pub fn build(
        project: &Project,
        view: Option<&View>,
        items: &[Item],
        folded: &HashSet<Option<String>>,
        can_update: bool,
    ) -> Self {
        let columns = visible_columns(project, view);
        let mut indices: Vec<usize> = (0..items.len()).collect();
        if let Some(v) = view {
            model::sort(&mut indices, items, &v.sort_by, &project.fields);
        }
        let group_field =
            view.and_then(|v| v.group_by.first()).and_then(|fid| project.fields.iter().find(|f| f.id == *fid));

        let mut rows = Vec::new();
        let mut row_num = 1usize;

        if let Some(gf) = group_field {
            let number_cols: Vec<&Field> = columns.iter().filter(|f| f.data_type == "NUMBER").collect();
            let groups = model::group(items, &indices, gf, false);
            let empty_groups = groups.is_empty();
            for g in groups {
                let collapsed = folded.contains(&g.key);
                let sums: Vec<(String, String)> = number_cols
                    .iter()
                    .filter_map(|nf| {
                        let total = model::sum(items, &g.items, nf)?;
                        Some((nf.name.clone(), format_number(total)))
                    })
                    .collect();
                let count = g.items.len();
                let item_ids: Vec<String> = g.items.iter().map(|&idx| items[idx].id.clone()).collect();
                let gkey = g.key.clone();
                rows.push(TableRow::Group {
                    key: g.key,
                    name: g.name,
                    color: g.color,
                    count,
                    sums,
                    collapsed,
                    item_ids,
                });
                if !collapsed {
                    for idx in g.items {
                        rows.push(make_item_row(&items[idx], row_num, &columns));
                        row_num += 1;
                    }
                    if can_update {
                        rows.push(TableRow::AddItem { group_key: gkey });
                    }
                }
            }
            if empty_groups && can_update {
                rows.push(TableRow::AddItem { group_key: None });
            }
        } else {
            for idx in indices {
                rows.push(make_item_row(&items[idx], row_num, &columns));
                row_num += 1;
            }
            if can_update {
                rows.push(TableRow::AddItem { group_key: None });
            }
        }

        Self { columns, rows, item_count: items.len(), widths: HashMap::new() }
    }

    pub fn row_index_of(&self, item_id: &str) -> Option<usize> {
        self.rows.iter().position(|r| matches!(r, TableRow::Item { item_id: id, .. } if id == item_id))
    }

    pub fn item_route(&self, item_id: &str) -> Option<Route> {
        self.rows.iter().find_map(|r| match r {
            TableRow::Item { item_id: id, route, .. } if id == item_id => route.clone(),
            _ => None,
        })
    }

    /// Column widths for the current viewport width. If the window has extra room, Title takes it.
    pub fn column_widths(&self, viewport: f32) -> (Vec<f32>, f32) {
        let mut widths: Vec<f32> = self
            .columns
            .iter()
            .map(|f| match (self.widths.get(&f.id), f.data_type.as_str()) {
                (Some(width), _) => *width,
                (None, "TITLE") => TITLE_COL_WIDTH,
                (None, "LABELS") => LABELS_COL_WIDTH,
                _ => DEFAULT_COL_WIDTH,
            })
            .collect();
        let base_total = NUM_COL_WIDTH + widths.iter().sum::<f32>();
        if viewport > base_total
            && let Some(title_col) =
                self.columns.iter().position(|f| f.data_type == "TITLE" && !self.widths.contains_key(&f.id))
        {
            widths[title_col] += viewport - base_total;
        }
        let total = NUM_COL_WIDTH + widths.iter().sum::<f32>();
        (widths, total)
    }
}

fn visible_columns(project: &Project, view: Option<&View>) -> Vec<Field> {
    let mut cols: Vec<Field> = match view {
        Some(v) if !v.fields.is_empty() => {
            v.fields.iter().filter_map(|id| project.fields.iter().find(|f| f.id == *id).cloned()).collect()
        }
        _ => project.fields.clone(),
    };
    if !cols.iter().any(|f| f.data_type == "TITLE") {
        if let Some(title) = project.fields.iter().find(|f| f.data_type == "TITLE") {
            cols.insert(0, title.clone());
        } else {
            cols.insert(
                0,
                Field { id: "TITLE".into(), name: "Title".into(), data_type: "TITLE".into(), ..Default::default() },
            );
        }
    }
    cols
}

fn make_item_row(item: &Item, row_num: usize, columns: &[Field]) -> TableRow {
    let cells: Vec<Cell> = columns.iter().map(|f| model::cell(item, f)).collect();
    let title = model::title_cell(item);
    let (route, is_draft) = match title {
        Cell::Title { kind: ItemKind::Issue, repo: Some(repo), number: Some(number), .. } => {
            (Some(Route::Issue { repo, number }), false)
        }
        Cell::Title { kind: ItemKind::PullRequest, repo: Some(repo), number: Some(number), .. } => {
            (Some(Route::pull(repo, number)), false)
        }
        Cell::Title { kind: ItemKind::Draft, .. } => (None, true),
        _ => (None, false),
    };
    TableRow::Item { item_id: item.id.clone(), row_num, cells, route, is_draft }
}

impl ProjectPage {
    pub(super) fn render_table(&self, table: &TableData, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let viewport = f32::from(window.viewport_size().width);
        let (col_widths, total_width) = table.column_widths(viewport);

        let header = div()
            .flex_none()
            .w(px(total_width))
            .h(px(HEADER_HEIGHT))
            .flex()
            .items_center()
            .bg(color(p.bg_muted))
            .border_b_1()
            .border_color(color(p.border_default))
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color(p.fg_muted))
            .child(
                div()
                    .w(px(NUM_COL_WIDTH))
                    .h_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_r_1()
                    .border_color(color(p.border_muted))
                    .child("#"),
            )
            .children(table.columns.iter().enumerate().map(|(i, col)| {
                let w = col_widths[i];
                let last = i + 1 == table.columns.len();
                let is_num = col.data_type == "NUMBER";
                let id = col.id.clone();
                div()
                    .relative()
                    .w(px(w))
                    .h_full()
                    .flex_none()
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .when(is_num, |d| d.justify_end())
                    .when(!last, |d| d.border_r_1().border_color(color(p.border_muted)))
                    .child(div().min_w_0().truncate().child(col.name.clone()))
                    .child(
                        div()
                            .id(("col-width", i))
                            .absolute()
                            .right_0()
                            .top_0()
                            .bottom_0()
                            .w(px(6.))
                            .cursor_col_resize()
                            .hover(|s| s.bg(color(p.border_accent_muted)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, e: &MouseDownEvent, _, _| {
                                    this.col_drag = Some((id.clone(), e.position.x, w));
                                }),
                            ),
                    )
            }));

        let view = cx.entity();
        let widths_for_rows = col_widths.clone();
        let rows = list(self.list.clone(), move |i, _, cx| {
            view.update(cx, |this, cx| this.render_table_row(i, &widths_for_rows, total_width, cx))
        })
        .size_full();

        let table_column = div()
            .w(px(total_width))
            .h_full()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().w_full().child(rows));

        let horizontal = ui::guards_horizontal_scroll(
            div()
                .id("project-table-x")
                .size_full()
                .overflow_x_scroll()
                // Else a wheel that turns down also moves the columns.
                .restrict_scroll_to_axis(),
        )
        .track_scroll(&self.h_scroll)
        .child(table_column);

        div()
            .id("project-table")
            .role(Role::List)
            .aria_label("Project items")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.pull_column(e, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.drop_column(cx)))
            .on_drag_move(cx.listener(|this, e: &DragMoveEvent<DraggedRow>, _, cx| {
                let id = e.drag(cx).item_id.clone();
                this.drag_moved(id, e.event.position.x, e.bounds, cx);
                this.drag_list = Some((this.list.clone(), e.event.position.y, e.bounds));
            }))
            .child(horizontal)
            // `self.list` lives inside the horizontally scrolling `table_column`, so pin the
            // vertical scrollbar to the visible viewport below the column headers.
            .child(
                div()
                    .absolute()
                    .top(px(HEADER_HEIGHT))
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .child(Scrollbar::vertical(&self.list).viewport_from_layout()),
            )
            .child(Scrollbar::horizontal(&self.h_scroll))
            .into_any_element()
    }

    fn render_table_row(
        &mut self,
        index: usize,
        col_widths: &[f32],
        total_width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = cx.palette();
        let super::Layout::Table(table) = &self.layout else { return Empty.into_any_element() };
        let Some(row) = table.rows.get(index) else { return Empty.into_any_element() };
        match row {
            TableRow::Group { key, name, color: opt_color, count, sums, collapsed, item_ids } => {
                let chevron = if *collapsed { Octicon::ChevronRight } else { Octicon::ChevronDown };
                let toggle_key = key.clone();
                let label = format!("{} group {name}", if *collapsed { "Expand" } else { "Collapse" });
                let ring = opt_color.as_deref().map(|c| option_ring(c, p));
                let shift_x = (-self.h_scroll.offset().x).max(px(0.));
                let menu_btn = (self.can_update() && !item_ids.is_empty()).then(|| {
                    let gname = name.clone();
                    let gids = item_ids.clone();
                    let view = cx.weak_entity();
                    Button::new(("table-group-menu", index))
                        .ghost()
                        .xsmall()
                        .icon(Octicon::KebabHorizontal)
                        .dropdown_menu(move |menu, _, _| {
                            let ids = gids.clone();
                            let name = gname.clone();
                            let view = view.clone();
                            menu.item(menu_item("Archive all…", Octicon::Archive).on_click(move |_, window, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.confirm_archive_all(name.clone(), ids.clone(), window, cx);
                                });
                            }))
                        })
                });
                let head = div()
                    .id(("group", index))
                    .w(px(total_width))
                    .h(px(GROUP_HEIGHT))
                    .flex()
                    .items_center()
                    .bg(color(p.bg_muted))
                    .border_b_1()
                    .border_color(color(p.border_muted))
                    .child(
                        hstack(8.)
                            .pl(px(12.) + shift_x)
                            .pr(px(12.))
                            .child(icon_button(("fold", index), chevron, "Toggle group", p).aria_label(label).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.toggle_group(toggle_key.clone(), cx);
                                }),
                            ))
                            .children(ring)
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(16.))
                                    .line_height(px(24.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name.clone()),
                            )
                            .child(counter(grouped(*count as u64), p))
                            .children(sums.iter().map(|(fname, val)| {
                                div()
                                    .pl(px(8.))
                                    .flex_none()
                                    .text_size(px(12.))
                                    .text_color(color(p.fg_muted))
                                    .child(format!("{fname}: {val}"))
                            }))
                            .children(menu_btn),
                    );
                self.row_drop(index, head, cx).into_any_element()
            }
            TableRow::AddItem { group_key } => {
                let is_grouped = self.active_view().is_some_and(|v| !v.group_by.is_empty());
                let slot = if is_grouped { AddSlot::Group(group_key.clone()) } else { AddSlot::Bottom };
                let is_open = self.adding.as_ref().is_some_and(|a| a.slot == slot);
                let shift_x = (-self.h_scroll.offset().x).max(px(0.));
                if is_open {
                    let input_box = self.render_add_input(cx);
                    return div()
                        .id(("tbl-add-open", index))
                        .key_context("AddInput")
                        .w(px(total_width))
                        .py(px(6.))
                        .border_b_1()
                        .border_color(color(p.border_muted))
                        .child(div().w(px(520.)).pl(px(12.) + shift_x).children(input_box))
                        .into_any_element();
                }
                let gkey = group_key.clone();
                let add = div()
                    .id(("tbl-add", index))
                    .role(Role::Button)
                    .aria_label("Add item")
                    .w(px(total_width))
                    .h(px(ROW_HEIGHT))
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(color(p.border_muted))
                    .cursor_pointer()
                    .text_size(px(14.))
                    .text_color(color(p.fg_muted))
                    .hover(|s| s.bg(color(p.control_transparent_bg_hover)).text_color(color(p.fg_default)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let set = if is_grouped { this.add_set_for_group(&gkey) } else { Vec::new() };
                        this.start_add(slot.clone(), set, window, cx);
                    }))
                    .child(
                        hstack(6.)
                            .pl(px(16.) + shift_x)
                            .child(octicon(Octicon::Plus, p.fg_muted).size(px(14.)))
                            .child("Add item"),
                    );
                self.row_drop(index, add, cx).into_any_element()
            }
            TableRow::Item { item_id, row_num, cells, is_draft, .. } => {
                let pending = is_pending(item_id);
                let drag = self.row_drag(index, cx);
                let row_selected = self.selected.as_deref() == Some(item_id.as_str());
                let selected_col = row_selected.then_some(self.selected_col);
                let account = self.account;
                let columns = table.columns.clone();
                let item_id_owned = item_id.clone();
                let row_num = *row_num;
                let is_draft = *is_draft;
                let cells_owned = cells.clone();
                let view_weak = cx.weak_entity();
                let ctx_id = item_id_owned.clone();

                let row_div = div()
                    .id(("row", index))
                    .role(Role::ListItem)
                    .aria_label(format!("Row {row_num}"))
                    .aria_selected(row_selected)
                    .w(px(total_width))
                    .h(px(ROW_HEIGHT))
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(color(p.border_muted))
                    .when(pending, |d| d.opacity(0.6))
                    .when(row_selected, |d| d.bg(color(p.control_transparent_bg_selected)))
                    .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                    .child(
                        div()
                            .id(("row-number", index))
                            .when_some(drag, |d, drag| {
                                d.cursor_grab().on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                            })
                            .w(px(NUM_COL_WIDTH))
                            .h_full()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_r_1()
                            .border_color(color(p.border_muted))
                            .text_size(px(12.))
                            .text_color(color(p.fg_muted))
                            .child(row_num.to_string()),
                    )
                    .children(cells_owned.iter().enumerate().map(|(col, cell)| {
                        let w = col_widths[col];
                        let last = col + 1 == cells_owned.len();
                        let cell_selected = selected_col == Some(col);
                        let field = &columns[col];
                        let editable = self.can_set(&item_id_owned, field);
                        let has_picker_chevron = editable
                            && matches!(field.data_type.as_str(), "SINGLE_SELECT" | "MULTI_SELECT" | "ITERATION");

                        let editing_text = match &self.cell_edit {
                            Some(CellEdit::Text { item_id: eid, field: ef, input, error, .. })
                                if *eid == item_id_owned && ef.id == field.id =>
                            {
                                Some((input.clone(), *error))
                            }
                            _ => None,
                        };
                        let editing_picker = match &self.cell_edit {
                            Some(CellEdit::Picker { item_id: eid, field: ef, picker, cell_width: Some(cw) })
                                if *eid == item_id_owned && ef.id == field.id =>
                            {
                                Some((picker.clone(), *cw))
                            }
                            _ => None,
                        };

                        if let Some((input, err)) = editing_text {
                            let border =
                                if err.is_some() { p.border_danger_emphasis } else { p.border_accent_emphasis };
                            let mut editor_box = div()
                                .id(SharedString::from(format!("edit-{index}-{col}")))
                                .key_context("CellInput")
                                .w(px(w))
                                .h_full()
                                .flex_none()
                                .px(px(4.))
                                .flex()
                                .items_center()
                                .border_1()
                                .border_color(color(border))
                                .bg(color(p.bg_default))
                                .child(Input::new(&input).small().aria_label(field.name.clone()));
                            if let Some(msg) = err {
                                editor_box = editor_box.tooltip(move |window, cx| Tooltip::new(msg).build(window, cx));
                            }
                            return editor_box.into_any_element();
                        }

                        let group_name = SharedString::from(format!("tcell-{index}-{col}"));
                        let click_id = item_id_owned.clone();
                        let is_title = field.data_type == "TITLE";
                        let picker_el = editing_picker.map(|(pk, cw)| {
                            let menu = anchored()
                                .anchor(Anchor::TopLeft)
                                .snap_to_window_with_margin(px(8.))
                                .child(div().min_w(cw).child(pk));
                            // In a place of its own, or the cell centers the menu over itself.
                            div().absolute().top(px(ROW_HEIGHT)).left_0().child(deferred(menu).with_priority(2))
                        });

                        div()
                            .id(SharedString::from(format!("cell-{index}-{col}")))
                            .group(group_name.clone())
                            .relative()
                            .w(px(w))
                            .h_full()
                            .flex_none()
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .overflow_hidden()
                            .when(!last, |d| d.border_r_1().border_color(color(p.border_muted)))
                            .when(cell_selected, |d| d.border_1().border_color(color(p.border_accent_emphasis)))
                            .when(editable || (is_title && is_draft && !pending), |d| d.cursor_pointer())
                            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                                let already =
                                    this.selected.as_deref() == Some(click_id.as_str()) && this.selected_col == col;
                                this.selected = Some(click_id.clone());
                                this.selected_col = col;
                                this.focus.clone().focus(window, cx);
                                if is_title && is_draft && !pending {
                                    this.open_item_by_id(&click_id, false, window, cx);
                                } else if editable && (already || e.click_count() >= 2) {
                                    this.start_edit_table_cell(click_id.clone(), col, w, window, cx);
                                }
                                cx.notify();
                            }))
                            .child(div().flex_1().min_w_0().child(draw_cell(account, index, col, cell, cx)))
                            .when(has_picker_chevron, |d| {
                                d.child(
                                    div()
                                        .id(SharedString::from(format!("cell-chevron-{index}-{col}")))
                                        .flex_none()
                                        .when(!cell_selected, |el| {
                                            el.invisible().group_hover(group_name, |s| s.visible())
                                        })
                                        .child(octicon(Octicon::ChevronDown, p.fg_muted).size(px(12.))),
                                )
                            })
                            .children(picker_el)
                            .into_any_element()
                    }));

                let row_div = self.row_drop(index, row_div, cx);
                if pending {
                    row_div.into_any_element()
                } else {
                    row_div
                        .context_menu(move |menu, _, cx| {
                            if let Some(ent) = view_weak.upgrade() {
                                ent.read(cx).build_item_menu(ctx_id.clone(), menu, view_weak.clone())
                            } else {
                                menu
                            }
                        })
                        .into_any_element()
                }
            }
        }
    }

    pub(super) fn step_table_row(&mut self, by: isize, cx: &mut Context<Self>) {
        let super::Layout::Table(table) = &self.layout else { return };
        let item_rows: Vec<(usize, String)> = table
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| match r {
                TableRow::Item { item_id, .. } => Some((i, item_id.clone())),
                _ => None,
            })
            .collect();
        let Some(last) = item_rows.len().checked_sub(1) else { return };
        let current_pos = self.selected.as_deref().and_then(|id| item_rows.iter().position(|(_, rid)| rid == id));
        let next_pos = current_pos.map_or(0, |pos| pos.saturating_add_signed(by).min(last));
        let max_col = table.columns.len().saturating_sub(1);
        let (row_idx, next_id) = item_rows[next_pos].clone();
        self.selected = Some(next_id);
        self.selected_col = self.selected_col.min(max_col);
        self.list.scroll_to_reveal_item(row_idx);
        cx.notify();
    }

    pub(super) fn step_table_col(&mut self, by: isize, window: &Window, cx: &mut Context<Self>) {
        let super::Layout::Table(table) = &self.layout else { return };
        let Some(last_col) = table.columns.len().checked_sub(1) else { return };
        if self.selected.is_some() {
            self.selected_col = self.selected_col.saturating_add_signed(by).min(last_col);
            let viewport = f32::from(window.viewport_size().width);
            let (widths, _) = table.column_widths(viewport);
            let left = NUM_COL_WIDTH + widths[..self.selected_col].iter().sum::<f32>();
            let right = left + widths[self.selected_col];
            let x = f32::from(-self.h_scroll.offset().x);
            // The first column brings the row numbers back too.
            let left = if self.selected_col == 0 { 0. } else { left };
            let next = x.max(right - viewport).min(left);
            self.h_scroll.set_offset(point(px(-next), self.h_scroll.offset().y));
            cx.notify();
        } else {
            self.step_table_row(0, cx);
        }
    }

    pub(super) fn activate_table_cell(&mut self, background: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item_id) = self.selected.clone() else { return };
        let col = self.selected_col;
        let super::Layout::Table(table) = &self.layout else { return };
        let Some(field) = table.columns.get(col) else { return };
        if field.data_type == "TITLE" {
            self.open_item_by_id(&item_id, background, window, cx);
        } else if self.can_set(&item_id, field) {
            let (widths, _) = table.column_widths(f32::from(window.viewport_size().width));
            let w = widths.get(col).copied().unwrap_or(DEFAULT_COL_WIDTH);
            self.start_edit_table_cell(item_id, col, w, window, cx);
        }
    }
}

/// Icon for a project view layout.
pub(super) fn layout_icon(layout: &str) -> Octicon {
    match layout {
        "BOARD_LAYOUT" => Octicon::Project,
        "ROADMAP_LAYOUT" => Octicon::ProjectRoadmap,
        _ => Octicon::Table,
    }
}
