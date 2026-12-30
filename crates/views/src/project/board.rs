//! Precomputed board layout (columns and optional swimlanes) and rendering.

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use github::{
    graph::Actor,
    models::Label,
    projects::{Field, Item, Project, View},
};
use gpui_kit::{prelude::*, *};
use ui::{
    ActiveLook, Button, ButtonVariants, ContextMenuExt, DropdownMenu, Octicon, Palette, Scrollbar, Tooltip, color,
    menu_item, octicon,
};

use super::{
    Layout, ProjectPage,
    actions::AddSlot,
    cells::{format_date, item_icon, option_ring, tinted_pill},
    model::{self, Cell, ItemKind, format_number},
    ops::{self, DropSpec, is_pending},
};
use crate::{
    Route, avatar,
    bits::{code_title, counter, grouped, gutter, has_profile, hstack, icon_button, label_chip, tag, vstack},
    cards::{self, Subject},
};

pub(super) const COL_WIDTH: f32 = 350.;
pub(super) const COL_GAP: f32 = 8.;
const COL_HEAD_HEIGHT: f32 = 44.;
const GROUP_HEIGHT: f32 = 44.;
const DRAG_EDGE: f32 = 60.;
pub(super) const INITIAL_SWIMLANE_CARDS: usize = 10;
pub(super) const SWIMLANE_MORE_STEP: usize = 25;

#[derive(Clone)]
pub(super) struct DraggedCard {
    pub item_id: String,
    pub from_col: Option<String>,
    pub from_lane: Option<String>,
    pub card: BoardCard,
    pub account: u64,
}

impl Render for DraggedCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let (icon, tint) = item_icon(
            self.card.kind,
            self.card.state.as_deref(),
            self.card.state_reason.as_deref(),
            self.card.is_draft,
            p,
        );
        let chips: Vec<AnyElement> =
            self.card.chips.iter().flat_map(|ch| draw_card_chip(self.account, ch, p, cx)).collect();
        vstack(8.)
            .w(px(COL_WIDTH))
            .p(px(12.))
            .rounded(px(6.))
            .border_1()
            .border_color(color(p.border_accent_emphasis))
            .bg(color(p.bg_default))
            // It's drawn outside of the page, so nothing gives it the text's color.
            .text_color(color(p.fg_default))
            .opacity(0.9)
            .shadow_md()
            .child(hstack(6.).w_full().child(octicon(icon, tint)).children(self.card.repo_label.as_ref().map(
                |label| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(color(p.fg_muted))
                        .child(label.clone())
                },
            )))
            .child(
                div()
                    .w_full()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .overflow_hidden()
                    .line_clamp(3)
                    .text_ellipsis()
                    .child(if self.card.kind == ItemKind::Redacted {
                        "You can't see this item".to_string().into_any_element()
                    } else {
                        code_title(&self.card.title, cx).into_any_element()
                    }),
            )
            .when(!chips.is_empty(), |d| d.child(div().w_full().flex().flex_wrap().gap(px(4.)).children(chips)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BoardDropTarget {
    pub col_idx: usize,
    pub lane_key: Option<Option<String>>,
    pub drop_index: usize,
}

#[derive(Debug, Clone)]
pub(super) struct CardChip {
    pub field_name: String,
    pub cell: Cell,
}

#[derive(Debug, Clone)]
pub(super) struct BoardCard {
    pub item_id: String,
    pub title: String,
    pub kind: ItemKind,
    pub state: Option<String>,
    pub state_reason: Option<String>,
    pub is_draft: bool,
    pub repo_label: Option<String>,
    pub assignees: Vec<Actor>,
    pub chips: Vec<CardChip>,
    pub route: Option<Route>,
}

#[derive(Debug, Clone)]
pub(super) struct BoardColumn {
    pub key: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub color: Option<String>,
    pub count: usize,
    pub sums: Vec<(String, String)>,
    pub cards: Vec<BoardCard>,
}

#[derive(Debug, Clone)]
pub(super) struct SwimlaneCell {
    pub col_key: Option<String>,
    pub cards: Vec<BoardCard>,
    pub hidden: usize,
}

#[derive(Debug, Clone)]
pub(super) enum LaneRow {
    GroupHead {
        key: Option<String>,
        name: String,
        color: Option<String>,
        count: usize,
        sums: Vec<(String, String)>,
        collapsed: bool,
        item_ids: Vec<String>,
    },
    Cards {
        lane_key: Option<String>,
        cells: Vec<SwimlaneCell>,
    },
}

#[derive(Default)]
pub(super) struct BoardData {
    pub columns: Vec<BoardColumn>,
    /// Present when `view.group_by` is non-empty.
    pub lanes: Option<Vec<LaneRow>>,
    pub item_count: usize,
}

impl BoardData {
    pub fn build(
        project: &Project,
        view: Option<&View>,
        items: &[Item],
        folded: &HashSet<Option<String>>,
        cell_limits: &HashMap<(Option<String>, Option<String>), usize>,
    ) -> Self {
        let col_field = resolve_column_field(project, view);
        let visible_fields = visible_fields_for_view(project, view);
        let number_cols: Vec<&Field> = visible_fields.iter().filter(|f| f.data_type == "NUMBER").collect();
        let chip_fields: Vec<&Field> = visible_fields
            .iter()
            .filter(|f| {
                !matches!(f.data_type.as_str(), "TITLE" | "ASSIGNEES" | "REPOSITORY")
                    && col_field.is_none_or(|cf| cf.id != f.id)
            })
            .collect();

        let shared_owner = single_repo_owner(items);

        let mut indices: Vec<usize> = (0..items.len()).collect();
        if let Some(v) = view {
            model::sort(&mut indices, items, &v.sort_by, &project.fields);
        }

        let raw_cols = build_columns(items, &indices, col_field);
        let columns: Vec<BoardColumn> = raw_cols
            .iter()
            .map(|rc| {
                let sums = number_cols
                    .iter()
                    .filter_map(|nf| Some((nf.name.clone(), format_number(model::sum(items, &rc.items, nf)?))))
                    .collect();
                let cards =
                    rc.items.iter().map(|&idx| make_card(&items[idx], &chip_fields, shared_owner.as_deref())).collect();
                BoardColumn {
                    key: rc.key.clone(),
                    name: rc.name.clone(),
                    description: rc.description.clone(),
                    color: rc.color.clone(),
                    count: rc.items.len(),
                    sums,
                    cards,
                }
            })
            .collect();

        let group_field =
            view.and_then(|v| v.group_by.first()).and_then(|fid| project.fields.iter().find(|f| f.id == *fid));

        let lanes = group_field
            .map(|gf| {
                let groups = model::group(items, &indices, gf, false);
                let mut rows = Vec::new();
                for g in groups {
                    let collapsed = folded.contains(&g.key);
                    let sums: Vec<(String, String)> = number_cols
                        .iter()
                        .filter_map(|nf| Some((nf.name.clone(), format_number(model::sum(items, &g.items, nf)?))))
                        .collect();
                    let count = g.items.len();
                    let item_ids: Vec<String> = g.items.iter().map(|&idx| items[idx].id.clone()).collect();
                    let lane_key = g.key.clone();
                    rows.push(LaneRow::GroupHead {
                        key: g.key,
                        name: g.name,
                        color: g.color,
                        count,
                        sums,
                        collapsed,
                        item_ids,
                    });
                    if !collapsed {
                        let lane_cols = build_columns(items, &g.items, col_field);
                        let cells: Vec<SwimlaneCell> = columns
                            .iter()
                            .map(|col| {
                                let matched = lane_cols.iter().find(|lc| lc.key == col.key);
                                let all_indices = matched.map(|m| m.items.as_slice()).unwrap_or(&[]);
                                let limit = cell_limits
                                    .get(&(lane_key.clone(), col.key.clone()))
                                    .copied()
                                    .unwrap_or(INITIAL_SWIMLANE_CARDS);
                                let shown = all_indices.len().min(limit);
                                let hidden = all_indices.len().saturating_sub(shown);
                                let cards = all_indices[..shown]
                                    .iter()
                                    .map(|&idx| make_card(&items[idx], &chip_fields, shared_owner.as_deref()))
                                    .collect();
                                SwimlaneCell { col_key: col.key.clone(), cards, hidden }
                            })
                            .collect();
                        rows.push(LaneRow::Cards { lane_key, cells });
                    }
                }
                rows
            })
            .filter(|rows| !rows.is_empty());

        Self { columns, lanes, item_count: items.len() }
    }

    pub fn has_item(&self, item_id: &str) -> bool {
        if let Some(lanes) = &self.lanes {
            lanes.iter().any(|r| match r {
                LaneRow::Cards { cells, .. } => cells.iter().any(|c| c.cards.iter().any(|x| x.item_id == item_id)),
                LaneRow::GroupHead { .. } => false,
            })
        } else {
            self.columns.iter().any(|c| c.cards.iter().any(|x| x.item_id == item_id))
        }
    }

    pub fn item_route(&self, item_id: &str) -> Option<Route> {
        self.columns.iter().flat_map(|c| &c.cards).find(|c| c.item_id == item_id).and_then(|c| c.route.clone())
    }

    /// Finds `(col_index, card_index_in_column)` for regular board mode.
    fn locate_regular(&self, item_id: &str) -> Option<(usize, usize)> {
        for (ci, col) in self.columns.iter().enumerate() {
            if let Some(ri) = col.cards.iter().position(|c| c.item_id == item_id) {
                return Some((ci, ri));
            }
        }
        None
    }

    /// Finds `(col_index, flat_index_in_col, lane_row_index)` for swimlane mode.
    fn locate_swimlane(&self, item_id: &str) -> Option<(usize, usize, usize)> {
        let lanes = self.lanes.as_ref()?;
        for ci in 0..self.columns.len() {
            let mut flat = 0usize;
            for (li, row) in lanes.iter().enumerate() {
                if let LaneRow::Cards { cells, .. } = row
                    && let Some(cell) = cells.get(ci)
                {
                    if let Some(pos) = cell.cards.iter().position(|c| c.item_id == item_id) {
                        return Some((ci, flat + pos, li));
                    }
                    flat += cell.cards.len();
                }
            }
        }
        None
    }

    /// All visible cards in column `ci` for swimlane mode, as `(item_id, lane_row_index)`.
    fn swimlane_col_cards(&self, ci: usize) -> Vec<(String, usize)> {
        let Some(lanes) = &self.lanes else { return Vec::new() };
        let mut out = Vec::new();
        for (li, row) in lanes.iter().enumerate() {
            if let LaneRow::Cards { cells, .. } = row
                && let Some(cell) = cells.get(ci)
            {
                for card in &cell.cards {
                    out.push((card.item_id.clone(), li));
                }
            }
        }
        out
    }
}

struct RawColumn {
    key: Option<String>,
    name: String,
    description: Option<String>,
    color: Option<String>,
    items: Vec<usize>,
}

/// Resolves the board's column field: `columns_by`, else field named "Status", else first
/// `SINGLE_SELECT`, else `None` (one column with everything).
pub(super) fn resolve_column_field<'a>(project: &'a Project, view: Option<&View>) -> Option<&'a Field> {
    if let Some(fid) = view.and_then(|v| v.columns_by.first())
        && let Some(field) = project.fields.iter().find(|f| f.id == *fid)
    {
        return Some(field);
    }
    project
        .fields
        .iter()
        .find(|f| f.name.eq_ignore_ascii_case("status") && f.data_type == "SINGLE_SELECT")
        .or_else(|| project.fields.iter().find(|f| f.data_type == "SINGLE_SELECT"))
}

fn build_columns(items: &[Item], indices: &[usize], field: Option<&Field>) -> Vec<RawColumn> {
    let Some(field) = field else {
        return vec![RawColumn {
            key: None,
            name: "Items".into(),
            description: None,
            color: None,
            items: indices.to_vec(),
        }];
    };

    match field.data_type.as_str() {
        "SINGLE_SELECT" => {
            let mut groups = model::group(items, indices, field, true);
            let none = groups.iter().position(|g| g.key.is_none()).map(|i| groups.remove(i));
            let mut out = Vec::with_capacity(groups.len() + usize::from(none.is_some()));
            if let Some(n) = none {
                out.push(RawColumn { key: None, name: n.name, description: None, color: None, items: n.items });
            }
            for g in groups {
                let desc = g
                    .key
                    .as_deref()
                    .and_then(|id| field.options.iter().find(|o| o.id == id))
                    .and_then(|o| o.description.clone())
                    .filter(|d| !d.trim().is_empty());
                out.push(RawColumn { key: g.key, name: g.name, description: desc, color: g.color, items: g.items });
            }
            out
        }
        "ITERATION" => {
            let completed_ids: HashSet<&str> = field.completed.iter().map(|i| i.id.as_str()).collect();
            let mut groups = model::group(items, indices, field, true);
            let none = groups.iter().position(|g| g.key.is_none()).map(|i| groups.remove(i));
            // Keep active/future iterations even when empty, and completed ones only if they have items.
            groups.retain(|g| {
                let is_completed = g.key.as_deref().is_some_and(|id| completed_ids.contains(id));
                !is_completed || !g.items.is_empty()
            });
            let mut out = Vec::with_capacity(groups.len() + usize::from(none.is_some()));
            if let Some(n) = none {
                out.push(RawColumn { key: None, name: n.name, description: None, color: None, items: n.items });
            }
            for g in groups {
                out.push(RawColumn { key: g.key, name: g.name, description: None, color: g.color, items: g.items });
            }
            out
        }
        _ => {
            let mut groups = model::group(items, indices, field, false);
            let none = groups.iter().position(|g| g.key.is_none()).map(|i| groups.remove(i));
            let mut out = Vec::with_capacity(groups.len() + usize::from(none.is_some()));
            if let Some(n) = none {
                out.push(RawColumn { key: None, name: n.name, description: None, color: None, items: n.items });
            }
            for g in groups {
                out.push(RawColumn { key: g.key, name: g.name, description: None, color: g.color, items: g.items });
            }
            out
        }
    }
}

fn visible_fields_for_view(project: &Project, view: Option<&View>) -> Vec<Field> {
    match view {
        Some(v) if !v.fields.is_empty() => {
            v.fields.iter().filter_map(|id| project.fields.iter().find(|f| f.id == *id).cloned()).collect()
        }
        _ => project.fields.clone(),
    }
}

/// Returns the shared owner prefix (e.g. `"acme"`) if every item with a repository has the same owner.
fn single_repo_owner(items: &[Item]) -> Option<String> {
    let mut owner: Option<&str> = None;
    for item in items {
        let Some(repo) = item.content.as_ref().and_then(|c| c.repository.as_ref()) else { continue };
        let Some((o, _)) = repo.name_with_owner.split_once('/') else { continue };
        match owner {
            None => owner = Some(o),
            Some(prev) if prev.eq_ignore_ascii_case(o) => {}
            Some(_) => return None,
        }
    }
    owner.map(str::to_string)
}

fn make_card(item: &Item, chip_fields: &[&Field], shared_owner: Option<&str>) -> BoardCard {
    let title_cell = model::title_cell(item);
    let (title, number, kind, state, state_reason, is_draft, repo) = match title_cell {
        Cell::Title { title, number, kind, state, state_reason, is_draft, repo } => {
            (title, number, kind, state, state_reason, is_draft, repo)
        }
        _ => (String::new(), None, ItemKind::Redacted, None, None, false, None),
    };
    let route = match (kind, &repo, number) {
        (ItemKind::Issue, Some(r), Some(n)) => Some(Route::Issue { repo: r.clone(), number: n }),
        (ItemKind::PullRequest, Some(r), Some(n)) => Some(Route::pull(r.clone(), n)),
        _ => None,
    };
    let repo_label = match (kind, &repo, number) {
        (ItemKind::Draft, _, _) => Some("Draft".into()),
        (ItemKind::Redacted, _, _) => None,
        (_, Some(r), Some(n)) => {
            let short = if shared_owner.is_some() { r.split_once('/').map_or(r.as_str(), |(_, name)| name) } else { r };
            Some(format!("{short} #{n}"))
        }
        (_, None, Some(n)) => Some(format!("#{n}")),
        _ => None,
    };
    let assignees = item.content.as_ref().map(|c| c.assignees.iter().cloned().collect()).unwrap_or_default();
    let chips = if kind == ItemKind::Redacted {
        Vec::new()
    } else {
        chip_fields
            .iter()
            .filter_map(|f| {
                let c = model::cell(item, f);
                (!c.is_empty()).then(|| CardChip { field_name: f.name.clone(), cell: c })
            })
            .collect()
    };
    BoardCard {
        item_id: item.id.clone(),
        title,
        kind,
        state,
        state_reason,
        is_draft,
        repo_label,
        assignees,
        chips,
        route,
    }
}

fn neutral_pill(text: impl Into<SharedString>, icon: Option<Octicon>, p: &Palette) -> Div {
    hstack(4.)
        .flex_none()
        .max_w_full()
        .h(px(20.))
        .px(px(7.))
        .rounded_full()
        .border_1()
        .border_color(color(p.border_default))
        .bg(color(p.bg_muted))
        .text_color(color(p.fg_muted))
        .text_size(px(12.))
        .line_height(px(18.))
        .children(icon.map(|ic| octicon(ic, p.fg_muted).size(px(12.))))
        .child(div().min_w_0().truncate().child(text.into()))
}

fn draw_card_chip(account: u64, chip: &CardChip, p: &Palette, cx: &App) -> Vec<AnyElement> {
    match &chip.cell {
        Cell::Choice(c) => vec![tinted_pill(&c.name, &c.color, p).into_any_element()],
        Cell::Choices(list) => list.iter().map(|c| tinted_pill(&c.name, &c.color, p).into_any_element()).collect(),
        Cell::Iteration(it) => vec![tinted_pill(&it.title, "BLUE", p).into_any_element()],
        Cell::Labels(labels) => labels
            .iter()
            .map(|l| {
                let label = Label { name: l.name.clone(), color: l.color.clone(), description: None };
                label_chip(&label, p).into_any_element()
            })
            .collect(),
        Cell::Number(n) => {
            vec![neutral_pill(format!("{}: {}", chip.field_name, format_number(*n)), None, p).into_any_element()]
        }
        Cell::Date(d) => {
            vec![neutral_pill(format!("{}: {}", chip.field_name, format_date(d)), None, p).into_any_element()]
        }
        Cell::Milestone(m) => vec![neutral_pill(m.title.clone(), Some(Octicon::Milestone), p).into_any_element()],
        Cell::LinkedPrs(prs) => prs
            .iter()
            .map(|pr| {
                let (icon, tint) = item_icon(ItemKind::PullRequest, Some(&pr.state), None, pr.is_draft, p);
                hstack(4.)
                    .flex_none()
                    .h(px(20.))
                    .px(px(7.))
                    .rounded_full()
                    .border_1()
                    .border_color(color(p.border_default))
                    .bg(color(p.bg_muted))
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .child(octicon(icon, tint).size(px(12.)))
                    .child(format!("#{}", pr.number))
                    .into_any_element()
            })
            .collect(),
        Cell::SubIssues(s) => {
            let pct = (s.completed as f32 / s.total.max(1) as f32).clamp(0.0, 1.0);
            let bar = div()
                .w(px(40.))
                .h(px(5.))
                .flex_none()
                .rounded_full()
                .bg(color(p.bg_neutral_muted))
                .overflow_hidden()
                .child(div().h_full().w(relative(pct)).bg(color(p.bg_success_emphasis)));
            vec![
                hstack(6.)
                    .flex_none()
                    .h(px(20.))
                    .px(px(7.))
                    .rounded_full()
                    .border_1()
                    .border_color(color(p.border_default))
                    .bg(color(p.bg_muted))
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .child(bar)
                    .child(format!("{}/{}", s.completed, s.total))
                    .into_any_element(),
            ]
        }
        Cell::IssueType(t) => {
            let tint = crate::thread::side::type_color(t.color.as_deref(), p);
            vec![tag(t.name.clone(), tint, tint).into_any_element()]
        }
        Cell::Text(s) => vec![neutral_pill(format!("{}: {s}", chip.field_name), None, p).into_any_element()],
        Cell::Parent(parent) => {
            vec![neutral_pill(parent.title.clone(), Some(Octicon::IssueOpened), p).into_any_element()]
        }
        Cell::Reviewers(reviewers) => vec![
            hstack(0.)
                .flex_none()
                .children(reviewers.iter().take(3).enumerate().map(|(i, r)| {
                    let el = div()
                        .flex_none()
                        .when(i > 0, |d| d.ml(px(-4.)))
                        .rounded_full()
                        .border_1()
                        .border_color(color(p.bg_default))
                        .child(avatar(account, &r.avatar_url, 18., cx));
                    if !r.is_team && has_profile(&r.name) {
                        cards::pointed(el, account, Subject::Person { login: r.name.clone() })
                    } else {
                        el
                    }
                }))
                .into_any_element(),
        ],
        _ => Vec::new(),
    }
}

fn column_head(col: &BoardColumn, ci: usize, can_update: bool, view: WeakEntity<ProjectPage>, p: &Palette) -> Div {
    let ring = col.color.as_deref().map(|c| option_ring(c, p).size(px(16.)));
    let col_ids: Vec<String> = col.cards.iter().map(|c| c.item_id.clone()).collect();
    let col_name = col.name.clone();
    let menu_btn = (can_update && !col_ids.is_empty()).then(|| {
        Button::new(("col-menu", ci)).ghost().xsmall().icon(Octicon::KebabHorizontal).dropdown_menu(
            move |menu, _, _| {
                let ids = col_ids.clone();
                let name = col_name.clone();
                let view = view.clone();
                menu.item(menu_item("Archive all…", Octicon::Archive).on_click(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.confirm_archive_all(name.clone(), ids.clone(), window, cx);
                    });
                }))
            },
        )
    });
    let top = hstack(8.)
        .w_full()
        .h(px(COL_HEAD_HEIGHT))
        .px(px(16.))
        .children(ring)
        .child(div().min_w_0().truncate().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(col.name.clone()))
        .child(counter(grouped(col.count as u64), p))
        .child(div().flex_1())
        .children(col.sums.iter().map(|(fname, val)| {
            div().flex_none().text_size(px(12.)).text_color(color(p.fg_muted)).child(format!("{fname}: {val}"))
        }))
        .children(menu_btn);
    vstack(0.).w_full().flex_none().child(top).children(col.description.as_ref().map(|desc| {
        div()
            .w_full()
            .px(px(16.))
            .pb(px(10.))
            .text_size(px(14.))
            .text_color(color(p.fg_muted))
            .truncate()
            .child(desc.clone())
    }))
}

impl ProjectPage {
    fn can_drop_on(
        &self,
        item: &str,
        from_col: &Option<String>,
        from_lane: &Option<String>,
        to_col: &Option<String>,
        to_lane: Option<&Option<String>>,
    ) -> bool {
        if !self.can_update() {
            return false;
        }
        let Some(project) = &self.project else { return false };
        if to_col != from_col {
            let Some(cf) = resolve_column_field(project, self.active_view()) else { return false };
            if !self.can_set(item, cf) {
                return false;
            }
        }
        if let Some(tl) = to_lane
            && tl != from_lane
        {
            let gf = self
                .active_view()
                .and_then(|v| v.group_by.first())
                .and_then(|fid| project.fields.iter().find(|f| f.id == *fid));
            let Some(gf) = gf else { return false };
            if !self.can_set(item, gf) {
                return false;
            }
        }
        true
    }

    fn apply_board_drop(
        &mut self,
        dragged: &DraggedCard,
        ci: usize,
        lane_key: Option<Option<String>>,
        drop_index: usize,
        cx: &mut Context<Self>,
    ) {
        self.end_drag();
        let Some(project) = &self.project else { return };
        let Layout::Board(board) = &self.layout else { return };
        let Some(col) = board.columns.get(ci) else { return };
        let to_col = col.key.clone();
        if !self.can_drop_on(&dragged.item_id, &dragged.from_col, &dragged.from_lane, &to_col, lane_key.as_ref()) {
            cx.notify();
            return;
        }
        let col_field = resolve_column_field(project, self.active_view()).cloned();
        let lane_field = self
            .active_view()
            .and_then(|v| v.group_by.first())
            .and_then(|fid| project.fields.iter().find(|f| f.id == *fid))
            .cloned();
        let target_cards: Vec<String> = match &lane_key {
            None => col.cards.iter().map(|c| c.item_id.clone()).collect(),
            Some(lk) => board
                .lanes
                .as_ref()
                .and_then(|lanes| {
                    lanes.iter().find_map(|r| match r {
                        LaneRow::Cards { lane_key: rk, cells } if rk == lk => {
                            cells.get(ci).map(|c| c.cards.iter().map(|x| x.item_id.clone()).collect())
                        }
                        _ => None,
                    })
                })
                .unwrap_or_default(),
        };
        let project_order: Vec<String> = self.items.iter().map(|i| i.id.clone()).collect();
        let no_lane = None;
        let (from_lane_ref, to_lane_ref) = match &lane_key {
            Some(lk) => (&dragged.from_lane, lk),
            None => (&no_lane, &no_lane),
        };
        let changes = ops::drop_changes(&DropSpec {
            item_id: &dragged.item_id,
            col_field: col_field.as_ref(),
            from_col: &dragged.from_col,
            to_col: &to_col,
            lane_field: lane_field.as_ref(),
            from_lane: from_lane_ref,
            to_lane: to_lane_ref,
            target_col_items: &target_cards,
            drop_index,
            project_order: &project_order,
            sorted: self.is_sorted(),
        });
        for change in changes {
            self.act(change, cx);
        }
        cx.notify();
    }

    /// Notes where a dragged card is, and scrolls for as long as it's held at an edge.
    pub(super) fn drag_moved(&mut self, item: String, x: Pixels, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        self.drag_board = Some((x, bounds));
        if self.dragging_item.as_deref() == Some(item.as_str()) {
            return;
        }
        self.dragging_item = Some(item);
        self.drag_scroll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                let going = this.update(cx, |this, cx| {
                    if !cx.has_active_drag() {
                        // Also when it was let go outside of every column.
                        this.end_drag();
                        cx.notify();
                        return false;
                    }
                    let mut moved = false;
                    if let Some((x, bounds)) = this.drag_board {
                        moved |= this.auto_scroll_board_x(x, bounds);
                    }
                    if let Some((list, y, bounds)) = &this.drag_list
                        && Self::auto_scroll_list_y(list, *y, *bounds)
                    {
                        moved = true;
                        // Other cards came below the pointer, and it didn't move to say so.
                        if let Some(target) = this.drag_target.as_mut().filter(|t| t.lane_key.is_none()) {
                            let below = (0..list.item_count())
                                .filter_map(|i| Some((i, list.bounds_for_item(i)?)))
                                .find(|(_, card)| *y < card.bottom());
                            target.drop_index =
                                below.map_or(list.item_count(), |(i, card)| i + usize::from(*y >= card.center().y));
                        }
                    }
                    if moved {
                        cx.notify();
                    }
                    true
                });
                if !going.unwrap_or(false) {
                    break;
                }
            }
        });
        cx.notify();
    }

    pub(super) fn end_drag(&mut self) {
        self.drag_target = None;
        self.dragging_item = None;
        self.drag_board = None;
        self.drag_list = None;
        self.row_target = None;
    }

    fn auto_scroll_board_x(&self, x: Pixels, bounds: Bounds<Pixels>) -> bool {
        let max_x = f32::from(self.h_scroll.max_offset().x);
        let step = if x < bounds.left() + px(DRAG_EDGE) {
            -10.0
        } else if x > bounds.right() - px(DRAG_EDGE) {
            10.0
        } else {
            return false;
        };
        let cur = f32::from(-self.h_scroll.offset().x);
        let next = (cur + step).clamp(0.0, max_x.max(0.0));
        self.h_scroll.set_offset(point(px(-next), self.h_scroll.offset().y));
        next != cur
    }

    fn auto_scroll_list_y(ls: &ListState, y: Pixels, bounds: Bounds<Pixels>) -> bool {
        let delta = if y < bounds.top() + px(DRAG_EDGE) {
            px(-8.)
        } else if y > bounds.bottom() - px(DRAG_EDGE) {
            px(8.)
        } else {
            return false;
        };
        ls.scroll_by(delta);
        true
    }

    fn render_board_add_footer(
        &self,
        id: String,
        col_key: Option<String>,
        col_name: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = cx.palette();
        let slot = AddSlot::BoardColumn { col: col_key.clone(), lane: None };
        let is_adding = self.adding.as_ref().is_some_and(|a| a.slot == slot);
        if is_adding && let Some(input_box) = self.render_add_input(cx) {
            return div().flex_none().w_full().p(px(8.)).key_context("AddInput").child(input_box);
        }
        let label = format!("Add item to {col_name}");
        let set = self.add_set_for_board_col(&col_key);
        div().flex_none().w_full().p(px(8.)).border_t_1().border_color(color(p.border_muted)).child(
            hstack(6.)
                .id(SharedString::from(id))
                .role(Role::Button)
                .aria_label(label)
                .w_full()
                .h(px(32.))
                .px(px(8.))
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(14.))
                .text_color(color(p.fg_muted))
                .hover(|s| s.bg(color(p.control_transparent_bg_hover)).text_color(color(p.fg_default)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.start_add(slot.clone(), set.clone(), window, cx);
                }))
                .child(octicon(Octicon::Plus, p.fg_muted))
                .child("Add item"),
        )
    }

    pub(super) fn render_board(&self, board: &BoardData, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if board.lanes.is_some() {
            self.render_swimlane_board(board, window, cx)
        } else {
            self.render_column_board(board, window, cx)
        }
    }

    fn render_column_board(&self, board: &BoardData, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let side = gutter(window);
        let can_update = self.can_update();
        let cols: Vec<AnyElement> = board
            .columns
            .iter()
            .enumerate()
            .map(|(ci, col)| {
                let list_state = self.column_lists.get(ci).cloned();
                let view = cx.entity();
                let is_drop_col = self.drag_target.as_ref().is_some_and(|t| t.col_idx == ci && t.lane_key.is_none());
                let body: AnyElement = match list_state {
                    Some(ls) => {
                        let rows = list(ls.clone(), move |ri, _, cx| {
                            view.update(cx, |this, cx| this.render_column_card(ci, ri, cx))
                        })
                        .size_full();
                        let ls_scroll = ls.clone();
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<DraggedCard>, _, _| {
                                if e.bounds.contains(&e.event.position) {
                                    this.drag_list = Some((ls_scroll.clone(), e.event.position.y, e.bounds));
                                }
                            }))
                            .child(rows)
                            .child(Scrollbar::vertical(&ls))
                            .into_any_element()
                    }
                    None => div().flex_1().into_any_element(),
                };
                let col_key = col.key.clone();
                let card_len = col.cards.len();
                let footer = can_update
                    .then(|| self.render_board_add_footer(format!("board-add-{ci}"), col.key.clone(), &col.name, cx));
                vstack(0.)
                    .id(("board-col", ci))
                    .w(px(COL_WIDTH))
                    .h_full()
                    .flex_none()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color(if is_drop_col { p.border_accent_emphasis } else { p.border_default }))
                    .bg(color(p.bg_muted))
                    .overflow_hidden()
                    .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<DraggedCard>, _, cx| {
                        if !e.bounds.contains(&e.event.position) {
                            return;
                        }
                        let d = e.drag(cx);
                        if !this.can_drop_on(&d.item_id, &d.from_col, &d.from_lane, &col_key, None) {
                            if this.drag_target.as_ref().is_some_and(|t| t.col_idx == ci && t.lane_key.is_none()) {
                                this.drag_target = None;
                                cx.notify();
                            }
                            return;
                        }
                        let same_col =
                            this.drag_target.as_ref().is_some_and(|t| t.col_idx == ci && t.lane_key.is_none());
                        if !same_col {
                            this.drag_target =
                                Some(BoardDropTarget { col_idx: ci, lane_key: None, drop_index: card_len });
                            cx.notify();
                        }
                    }))
                    .on_drop(cx.listener(move |this, dragged: &DraggedCard, _, cx| {
                        let drop_index = this
                            .drag_target
                            .as_ref()
                            .filter(|t| t.col_idx == ci && t.lane_key.is_none())
                            .map_or(card_len, |t| t.drop_index);
                        this.apply_board_drop(dragged, ci, None, drop_index, cx);
                    }))
                    .child(column_head(col, ci, self.can_update(), cx.weak_entity(), p))
                    .child(body)
                    .children(footer)
                    .into_any_element()
            })
            .collect();

        let total_w = f32::from(side) * 2.0
            + board.columns.len() as f32 * COL_WIDTH
            + board.columns.len().saturating_sub(1) as f32 * COL_GAP;
        let horizontal = ui::guards_horizontal_scroll(
            div().id("project-board-x").size_full().overflow_x_scroll().restrict_scroll_to_axis(),
        )
        .track_scroll(&self.h_scroll)
        .child(
            div()
                .w(px(total_w))
                .h_full()
                .flex()
                .gap(px(COL_GAP))
                .pl(side)
                .pr(side)
                .pt(px(12.))
                .pb(px(16.))
                .children(cols),
        );

        div()
            .id("project-board")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .on_drag_move(cx.listener(|this, e: &DragMoveEvent<DraggedCard>, _, cx| {
                let id = e.drag(cx).item_id.clone();
                this.drag_moved(id, e.event.position.x, e.bounds, cx);
            }))
            .child(horizontal)
            .child(Scrollbar::horizontal(&self.h_scroll))
            .into_any_element()
    }

    fn render_column_card(&mut self, ci: usize, ri: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let Layout::Board(board) = &self.layout else { return Empty.into_any_element() };
        let Some(col) = board.columns.get(ci) else { return Empty.into_any_element() };
        let Some(card) = col.cards.get(ri) else { return Empty.into_any_element() };
        let card = card.clone();
        let col_key = col.key.clone();
        let total = col.cards.len();
        let show_line = !self.is_sorted();
        let drop_before = show_line
            && self.drag_target.as_ref().is_some_and(|t| t.col_idx == ci && t.lane_key.is_none() && t.drop_index == ri);
        let drop_after = show_line
            && ri + 1 == total
            && self
                .drag_target
                .as_ref()
                .is_some_and(|t| t.col_idx == ci && t.lane_key.is_none() && t.drop_index == total);
        let ck_move = col_key.clone();
        vstack(0.)
            .w_full()
            .px(px(8.))
            .pb(px(8.))
            .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<DraggedCard>, _, cx| {
                if !e.bounds.contains(&e.event.position) {
                    return;
                }
                let d = e.drag(cx);
                if !this.can_drop_on(&d.item_id, &d.from_col, &d.from_lane, &ck_move, None) {
                    return;
                }
                let drop_index = if e.event.position.y < e.bounds.center().y { ri } else { ri + 1 };
                let next = BoardDropTarget { col_idx: ci, lane_key: None, drop_index };
                if this.drag_target.as_ref() != Some(&next) {
                    this.drag_target = Some(next);
                    cx.notify();
                }
            }))
            .when(drop_before, |d| {
                d.child(div().w_full().h(px(2.)).mb(px(4.)).rounded_full().bg(color(p.border_accent_emphasis)))
            })
            .child(self.draw_card(&card, format!("c-{ci}-{ri}"), col_key, None, cx))
            .when(drop_after, |d| {
                d.child(div().w_full().h(px(2.)).mt(px(4.)).rounded_full().bg(color(p.border_accent_emphasis)))
            })
            .into_any_element()
    }

    fn render_swimlane_board(&self, board: &BoardData, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let side = gutter(window);
        let cols_w = board.columns.len() as f32 * COL_WIDTH + board.columns.len().saturating_sub(1) as f32 * COL_GAP;
        let total_w = (f32::from(side) * 2.0 + cols_w).max(f32::from(window.viewport_size().width));

        let head_row = div()
            .flex_none()
            .w(px(total_w))
            .flex()
            .gap(px(COL_GAP))
            .pl(side)
            .pr(side)
            .py(px(8.))
            .border_b_1()
            .border_color(color(p.border_default))
            .bg(color(p.bg_default))
            .children(board.columns.iter().enumerate().map(|(ci, col)| {
                div()
                    .w(px(COL_WIDTH))
                    .flex_none()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color(p.border_default))
                    .bg(color(p.bg_muted))
                    .child(column_head(col, ci, self.can_update(), cx.weak_entity(), p))
            }));

        let view = cx.entity();
        let rows = list(self.list.clone(), move |ri, _, cx| {
            view.update(cx, |this, cx| this.render_swimlane_row(ri, side, total_w, cx))
        })
        .size_full();

        let ls_scroll = self.list.clone();
        let inner = div().w(px(total_w)).h_full().flex().flex_col().child(head_row).child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<DraggedCard>, _, _| {
                    if e.bounds.contains(&e.event.position) {
                        this.drag_list = Some((ls_scroll.clone(), e.event.position.y, e.bounds));
                    }
                }))
                .child(rows),
        );

        let horizontal = ui::guards_horizontal_scroll(
            div().id("project-board-x").size_full().overflow_x_scroll().restrict_scroll_to_axis(),
        )
        .track_scroll(&self.h_scroll)
        .child(inner);

        div()
            .id("project-board")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .on_drag_move(cx.listener(|this, e: &DragMoveEvent<DraggedCard>, _, cx| {
                let id = e.drag(cx).item_id.clone();
                this.drag_moved(id, e.event.position.x, e.bounds, cx);
            }))
            .child(horizontal)
            .child(Scrollbar::vertical(&self.list))
            .child(Scrollbar::horizontal(&self.h_scroll))
            .into_any_element()
    }

    fn render_swimlane_row(&mut self, ri: usize, side: Pixels, total_w: f32, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let Layout::Board(board) = &self.layout else { return Empty.into_any_element() };
        let Some(row) = board.lanes.as_ref().and_then(|l| l.get(ri)).cloned() else {
            return Empty.into_any_element();
        };
        match row {
            LaneRow::GroupHead { key, name, color: opt_color, count, sums, collapsed, item_ids } => {
                let chevron = if collapsed { Octicon::ChevronRight } else { Octicon::ChevronDown };
                let toggle_key = key.clone();
                let label = format!("{} group {name}", if collapsed { "Expand" } else { "Collapse" });
                let ring = opt_color.as_deref().map(|c| option_ring(c, p));
                let shift_x = (-self.h_scroll.offset().x).max(px(0.));
                let menu_btn = (self.can_update() && !item_ids.is_empty()).then(|| {
                    let gname = name.clone();
                    let gids = item_ids.clone();
                    let view = cx.weak_entity();
                    Button::new(("lane-menu", ri)).ghost().xsmall().icon(Octicon::KebabHorizontal).dropdown_menu(
                        move |menu, _, _| {
                            let ids = gids.clone();
                            let name = gname.clone();
                            let view = view.clone();
                            menu.item(menu_item("Archive all…", Octicon::Archive).on_click(move |_, window, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.confirm_archive_all(name.clone(), ids.clone(), window, cx);
                                });
                            }))
                        },
                    )
                });
                div()
                    .id(("lane-head", ri))
                    .w(px(total_w))
                    .h(px(GROUP_HEIGHT))
                    .flex()
                    .items_center()
                    .bg(color(p.bg_muted))
                    .border_b_1()
                    .border_color(color(p.border_muted))
                    .child(
                        hstack(8.)
                            .pl(side + shift_x)
                            .pr(px(12.))
                            .child(
                                icon_button(("lane-fold", ri), chevron, "Toggle group", p).aria_label(label).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.toggle_group(toggle_key.clone(), cx);
                                    }),
                                ),
                            )
                            .children(ring)
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(16.))
                                    .line_height(px(24.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name),
                            )
                            .child(counter(grouped(count as u64), p))
                            .children(sums.iter().map(|(fname, val)| {
                                div()
                                    .pl(px(8.))
                                    .flex_none()
                                    .text_size(px(12.))
                                    .text_color(color(p.fg_muted))
                                    .child(format!("{fname}: {val}"))
                            }))
                            .children(menu_btn),
                    )
                    .into_any_element()
            }
            LaneRow::Cards { lane_key, cells } => {
                let can_update = self.can_update();
                let show_line = !self.is_sorted();
                let col_names: Vec<String> = board.columns.iter().map(|c| c.name.clone()).collect();
                let cols: Vec<AnyElement> = cells
                    .into_iter()
                    .enumerate()
                    .map(|(ci, cell)| {
                        let is_drop_cell = self
                            .drag_target
                            .as_ref()
                            .is_some_and(|t| t.col_idx == ci && t.lane_key.as_ref() == Some(&lane_key));
                        let total = cell.cards.len();
                        let more_btn = (cell.hidden > 0).then(|| {
                            let lk = lane_key.clone();
                            let ck = cell.col_key.clone();
                            let label = format!("Show {} more", cell.hidden);
                            Button::new(SharedString::from(format!("more-{ri}-{ci}")))
                                .small()
                                .w_full()
                                .label(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.show_more_in_cell(lk.clone(), ck.clone(), cx);
                                }))
                        });
                        let cards: Vec<AnyElement> = cell
                            .cards
                            .iter()
                            .enumerate()
                            .map(|(ki, card)| {
                                let drop_before = show_line
                                    && self.drag_target.as_ref().is_some_and(|t| {
                                        t.col_idx == ci && t.lane_key.as_ref() == Some(&lane_key) && t.drop_index == ki
                                    });
                                let drop_after = show_line
                                    && ki + 1 == total
                                    && self.drag_target.as_ref().is_some_and(|t| {
                                        t.col_idx == ci
                                            && t.lane_key.as_ref() == Some(&lane_key)
                                            && t.drop_index == total
                                    });
                                let ck_m = cell.col_key.clone();
                                let lk_m = lane_key.clone();
                                vstack(0.)
                                    .w_full()
                                    .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<DraggedCard>, _, cx| {
                                        if !e.bounds.contains(&e.event.position) {
                                            return;
                                        }
                                        let d = e.drag(cx);
                                        if !this.can_drop_on(&d.item_id, &d.from_col, &d.from_lane, &ck_m, Some(&lk_m))
                                        {
                                            return;
                                        }
                                        let drop_index =
                                            if e.event.position.y < e.bounds.center().y { ki } else { ki + 1 };
                                        let next =
                                            BoardDropTarget { col_idx: ci, lane_key: Some(lk_m.clone()), drop_index };
                                        if this.drag_target.as_ref() != Some(&next) {
                                            this.drag_target = Some(next);
                                            cx.notify();
                                        }
                                    }))
                                    .when(drop_before, |d| {
                                        d.child(
                                            div()
                                                .w_full()
                                                .h(px(2.))
                                                .mb(px(4.))
                                                .rounded_full()
                                                .bg(color(p.border_accent_emphasis)),
                                        )
                                    })
                                    .child(self.draw_card(
                                        card,
                                        format!("l-{ri}-{ci}-{ki}"),
                                        cell.col_key.clone(),
                                        lane_key.clone(),
                                        cx,
                                    ))
                                    .when(drop_after, |d| {
                                        d.child(
                                            div()
                                                .w_full()
                                                .h(px(2.))
                                                .mt(px(4.))
                                                .rounded_full()
                                                .bg(color(p.border_accent_emphasis)),
                                        )
                                    })
                                    .into_any_element()
                            })
                            .collect();
                        let add_btn = can_update.then(|| {
                            let col_name = col_names.get(ci).map(String::as_str).unwrap_or("column");
                            let ck = cell.col_key.clone();
                            let set = self.add_set_for_swimlane(&ck, &lane_key);
                            let slot = AddSlot::BoardColumn { col: ck.clone(), lane: Some(lane_key.clone()) };
                            let is_adding = self.adding.as_ref().is_some_and(|a| a.slot == slot);
                            if is_adding && let Some(input_box) = self.render_add_input(cx) {
                                div().w_full().key_context("AddInput").child(input_box).into_any_element()
                            } else {
                                hstack(6.)
                                    .id(SharedString::from(format!("lane-add-{ri}-{ci}")))
                                    .role(Role::Button)
                                    .aria_label(format!("Add item to {col_name}"))
                                    .w_full()
                                    .h(px(28.))
                                    .px(px(6.))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .text_size(px(12.))
                                    .text_color(color(p.fg_muted))
                                    .hover(|s| {
                                        s.bg(color(p.control_transparent_bg_hover)).text_color(color(p.fg_default))
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.start_add(slot.clone(), set.clone(), window, cx);
                                    }))
                                    .child(octicon(Octicon::Plus, p.fg_muted).size(px(12.)))
                                    .child("Add item")
                                    .into_any_element()
                            }
                        });
                        let ck_cell = cell.col_key.clone();
                        let lk_cell = lane_key.clone();
                        let lk_drop = lane_key.clone();
                        vstack(8.)
                            .w(px(COL_WIDTH))
                            .flex_none()
                            .p(px(8.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(color(if is_drop_cell { p.border_accent_emphasis } else { p.border_default }))
                            .bg(color(p.bg_muted))
                            .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<DraggedCard>, _, cx| {
                                if !e.bounds.contains(&e.event.position) {
                                    return;
                                }
                                let d = e.drag(cx);
                                if !this.can_drop_on(&d.item_id, &d.from_col, &d.from_lane, &ck_cell, Some(&lk_cell)) {
                                    if this
                                        .drag_target
                                        .as_ref()
                                        .is_some_and(|t| t.col_idx == ci && t.lane_key.as_ref() == Some(&lk_cell))
                                    {
                                        this.drag_target = None;
                                        cx.notify();
                                    }
                                    return;
                                }
                                let same = this
                                    .drag_target
                                    .as_ref()
                                    .is_some_and(|t| t.col_idx == ci && t.lane_key.as_ref() == Some(&lk_cell));
                                if !same {
                                    this.drag_target = Some(BoardDropTarget {
                                        col_idx: ci,
                                        lane_key: Some(lk_cell.clone()),
                                        drop_index: total,
                                    });
                                    cx.notify();
                                }
                            }))
                            .on_drop(cx.listener(move |this, dragged: &DraggedCard, _, cx| {
                                let drop_index = this
                                    .drag_target
                                    .as_ref()
                                    .filter(|t| t.col_idx == ci && t.lane_key.as_ref() == Some(&lk_drop))
                                    .map_or(total, |t| t.drop_index);
                                this.apply_board_drop(dragged, ci, Some(lk_drop.clone()), drop_index, cx);
                            }))
                            .children(cards)
                            .children(more_btn)
                            .children(add_btn)
                            .into_any_element()
                    })
                    .collect();
                div()
                    .w(px(total_w))
                    .flex()
                    .items_stretch()
                    .gap(px(COL_GAP))
                    .pl(side)
                    .pr(side)
                    .py(px(12.))
                    .border_b_1()
                    .border_color(color(p.border_muted))
                    .children(cols)
                    .into_any_element()
            }
        }
    }

    fn draw_card(
        &self,
        card: &BoardCard,
        id: String,
        col_key: Option<String>,
        lane_key: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = cx.palette();
        let selected = self.selected.as_deref() == Some(card.item_id.as_str());
        let pending = is_pending(&card.item_id);
        let being_dragged = self.dragging_item.as_deref() == Some(card.item_id.as_str());
        let account = self.account;
        let clickable = !pending && (card.route.is_some() || card.kind == ItemKind::Draft);
        let can_drag = self.can_update() && !pending;
        let card_group = SharedString::from(format!("card-{id}"));

        let mut base = vstack(8.)
            .id(SharedString::from(id.clone()))
            .group(card_group.clone())
            .role(if clickable { Role::Link } else { Role::ListItem })
            .aria_label(if card.kind == ItemKind::Redacted { "Redacted item".to_string() } else { card.title.clone() })
            .aria_selected(selected)
            .w_full()
            .p(px(12.))
            .rounded(px(6.))
            .bg(color(p.bg_default))
            .map(|d| {
                if selected {
                    d.border_2().border_color(color(p.border_accent_emphasis))
                } else {
                    d.border_1()
                        .border_color(color(p.border_default))
                        .hover(|s| s.border_color(color(p.border_accent_muted)))
                }
            })
            .when(being_dragged, |d| d.opacity(0.4))
            .when(!being_dragged && pending, |d| d.opacity(0.6))
            .when(clickable, |d| d.cursor_pointer());

        if can_drag {
            let drag = DraggedCard {
                item_id: card.item_id.clone(),
                from_col: col_key,
                from_lane: lane_key,
                card: card.clone(),
                account,
            };
            base = base.on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()));
        }

        let menu_id = card.item_id.clone();
        let view = cx.weak_entity();
        let wrap_menu = |el: Stateful<Div>| -> AnyElement {
            if pending {
                el.into_any_element()
            } else {
                let mid = menu_id.clone();
                let v = view.clone();
                el.context_menu(move |menu, _, cx| {
                    if let Some(ent) = v.upgrade() {
                        ent.read(cx).build_item_menu(mid.clone(), menu, v.clone())
                    } else {
                        menu
                    }
                })
                .into_any_element()
            }
        };

        if card.kind == ItemKind::Redacted {
            let item_id = card.item_id.clone();
            return wrap_menu(
                base.on_click(cx.listener(move |this, _, window, cx| {
                    this.selected = Some(item_id.clone());
                    this.focus.clone().focus(window, cx);
                    cx.notify();
                }))
                .child(
                    hstack(8.)
                        .text_color(color(p.fg_muted))
                        .child(octicon(Octicon::Lock, p.fg_muted))
                        .child("You can't see this item"),
                ),
            );
        }

        let (icon, tint) = item_icon(card.kind, card.state.as_deref(), card.state_reason.as_deref(), card.is_draft, p);
        let faces = hstack(0.).flex_none().children(card.assignees.iter().take(3).enumerate().map(|(i, u)| {
            let login = u.login.clone();
            let el = div()
                .id(SharedString::from(format!("{id}-a-{i}")))
                .flex_none()
                .when(i > 0, |d| d.ml(px(-6.)))
                .rounded_full()
                .border_1()
                .border_color(color(p.bg_default))
                .tooltip(move |window, cx| Tooltip::new(login.clone()).build(window, cx))
                .child(avatar(account, &u.avatar_url, 20., cx));
            if has_profile(&u.login) {
                cards::pointed(el, account, Subject::Person { login: u.login.clone() })
            } else {
                el
            }
        }));

        let more_btn = (!pending).then(|| {
            let mid = menu_id.clone();
            let v = view.clone();
            div()
                .id(SharedString::from(format!("{id}-more-wrap")))
                .flex_none()
                .w(px(0.))
                .overflow_hidden()
                .group_hover(card_group, |s| s.w(px(24.)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, e: &MouseDownEvent, _, cx| {
                        this.menu_at = Some(e.position);
                        cx.stop_propagation();
                    }),
                )
                .child(
                    Button::new(SharedString::from(format!("{id}-more")))
                        .ghost()
                        .xsmall()
                        .icon(Octicon::KebabHorizontal)
                        .dropdown_menu(move |menu, _, cx| {
                            if let Some(ent) = v.upgrade() {
                                ent.read(cx).build_item_menu(mid.clone(), menu, v.clone())
                            } else {
                                menu
                            }
                        }),
                )
        });

        let row1 = hstack(6.)
            .w_full()
            .child(octicon(icon, tint))
            .children(card.repo_label.as_ref().map(|label| {
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .child(label.clone())
            }))
            .when(card.repo_label.is_none(), |d| d.child(div().flex_1()))
            .child(faces)
            .children(more_btn);

        let title = div()
            .w_full()
            .text_size(px(14.))
            .line_height(px(20.))
            .overflow_hidden()
            .line_clamp(3)
            .text_ellipsis()
            .child(code_title(&card.title, cx));

        let chips: Vec<AnyElement> = card.chips.iter().flat_map(|ch| draw_card_chip(account, ch, p, cx)).collect();
        let item_id = card.item_id.clone();

        wrap_menu(
            base.on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                this.selected = Some(item_id.clone());
                this.focus.clone().focus(window, cx);
                this.open_item_by_id(&item_id, e.modifiers().secondary(cx), window, cx);
                cx.notify();
            }))
            .child(row1)
            .child(title)
            .when(!chips.is_empty(), |d| d.child(div().w_full().flex().flex_wrap().gap(px(4.)).children(chips))),
        )
    }

    pub(super) fn move_board_card_horizontal(&mut self, by: isize, cx: &mut Context<Self>) {
        if !self.can_update() {
            return;
        }
        let Some(item_id) = self.selected.clone() else { return };
        if is_pending(&item_id) {
            return;
        }
        let Some(project) = &self.project else { return };
        let Layout::Board(board) = &self.layout else { return };
        let Some(col_field) = resolve_column_field(project, self.active_view()).cloned() else { return };
        if !self.can_set(&item_id, &col_field) {
            return;
        }
        if let Some(lanes) = &board.lanes {
            let Some((ci, _, lane_row)) = board.locate_swimlane(&item_id) else { return };
            let next_ci = ci as isize + by;
            if next_ci < 0 || next_ci as usize >= board.columns.len() {
                return;
            }
            let next_ci = next_ci as usize;
            let from_col = board.columns[ci].key.clone();
            let to_col = board.columns[next_ci].key.clone();
            let (lane_key, target_cards) = match lanes.get(lane_row) {
                Some(LaneRow::Cards { lane_key, cells }) => (
                    lane_key.clone(),
                    cells
                        .get(next_ci)
                        .map(|c| c.cards.iter().map(|x| x.item_id.clone()).collect::<Vec<_>>())
                        .unwrap_or_default(),
                ),
                _ => return,
            };
            let project_order: Vec<String> = self.items.iter().map(|i| i.id.clone()).collect();
            let changes = ops::drop_changes(&DropSpec {
                item_id: &item_id,
                col_field: Some(&col_field),
                from_col: &from_col,
                to_col: &to_col,
                lane_field: None,
                from_lane: &lane_key,
                to_lane: &lane_key,
                target_col_items: &target_cards,
                drop_index: target_cards.len(),
                project_order: &project_order,
                sorted: self.is_sorted(),
            });
            for change in changes {
                self.act(change, cx);
            }
            self.scroll_board_col_into_view(next_ci);
            return;
        }

        let Some((ci, ri)) = board.locate_regular(&item_id) else { return };
        let next_ci = ci as isize + by;
        if next_ci < 0 || next_ci as usize >= board.columns.len() {
            return;
        }
        let next_ci = next_ci as usize;
        let from_col = board.columns[ci].key.clone();
        let to_col = board.columns[next_ci].key.clone();
        let target_cards: Vec<String> = board.columns[next_ci].cards.iter().map(|c| c.item_id.clone()).collect();
        let drop_index = ri.min(target_cards.len());
        let project_order: Vec<String> = self.items.iter().map(|i| i.id.clone()).collect();
        let no_lane = None;
        let changes = ops::drop_changes(&DropSpec {
            item_id: &item_id,
            col_field: Some(&col_field),
            from_col: &from_col,
            to_col: &to_col,
            lane_field: None,
            from_lane: &no_lane,
            to_lane: &no_lane,
            target_col_items: &target_cards,
            drop_index,
            project_order: &project_order,
            sorted: self.is_sorted(),
        });
        for change in changes {
            self.act(change, cx);
        }
        self.scroll_board_col_into_view(next_ci);
    }

    pub(super) fn move_board_card_vertical(&mut self, by: isize, cx: &mut Context<Self>) {
        if !self.can_update() || self.is_sorted() || by == 0 {
            return;
        }
        let Some(item_id) = self.selected.clone() else { return };
        if is_pending(&item_id) {
            return;
        }
        let Layout::Board(board) = &self.layout else { return };
        if let Some(lanes) = &board.lanes {
            let Some((ci, _, lane_row)) = board.locate_swimlane(&item_id) else { return };
            let Some(LaneRow::Cards { lane_key, cells }) = lanes.get(lane_row) else { return };
            let Some(cell) = cells.get(ci) else { return };
            let Some(pos) = cell.cards.iter().position(|c| c.item_id == item_id) else { return };
            let drop_index = if by < 0 {
                if pos == 0 {
                    return;
                }
                pos - 1
            } else {
                if pos + 1 >= cell.cards.len() {
                    return;
                }
                pos + 2
            };
            let target_cards: Vec<String> = cell.cards.iter().map(|c| c.item_id.clone()).collect();
            let col_key = board.columns[ci].key.clone();
            let lane_key = lane_key.clone();
            let project_order: Vec<String> = self.items.iter().map(|i| i.id.clone()).collect();
            let changes = ops::drop_changes(&DropSpec {
                item_id: &item_id,
                col_field: None,
                from_col: &col_key,
                to_col: &col_key,
                lane_field: None,
                from_lane: &lane_key,
                to_lane: &lane_key,
                target_col_items: &target_cards,
                drop_index,
                project_order: &project_order,
                sorted: false,
            });
            for change in changes {
                self.act(change, cx);
            }
            return;
        }

        let Some((ci, ri)) = board.locate_regular(&item_id) else { return };
        let col = &board.columns[ci];
        let drop_index = if by < 0 {
            if ri == 0 {
                return;
            }
            ri - 1
        } else {
            if ri + 1 >= col.cards.len() {
                return;
            }
            ri + 2
        };
        let target_cards: Vec<String> = col.cards.iter().map(|c| c.item_id.clone()).collect();
        let col_key = col.key.clone();
        let project_order: Vec<String> = self.items.iter().map(|i| i.id.clone()).collect();
        let no_lane = None;
        let changes = ops::drop_changes(&DropSpec {
            item_id: &item_id,
            col_field: None,
            from_col: &col_key,
            to_col: &col_key,
            lane_field: None,
            from_lane: &no_lane,
            to_lane: &no_lane,
            target_col_items: &target_cards,
            drop_index,
            project_order: &project_order,
            sorted: false,
        });
        for change in changes {
            self.act(change, cx);
        }
    }

    pub(super) fn step_board_vertical(&mut self, by: isize, cx: &mut Context<Self>) {
        let Layout::Board(board) = &self.layout else { return };
        if board.lanes.is_some() {
            let cur = self.selected.as_deref().and_then(|id| board.locate_swimlane(id));
            let (ci, next_id, lane_row) = match cur {
                Some((ci, flat, _)) => {
                    let cards = board.swimlane_col_cards(ci);
                    let Some(last) = cards.len().checked_sub(1) else { return };
                    let next = flat.saturating_add_signed(by).min(last);
                    (ci, cards[next].0.clone(), cards[next].1)
                }
                None => {
                    let Some(first) = (0..board.columns.len()).find_map(|ci| {
                        let cards = board.swimlane_col_cards(ci);
                        cards.first().map(|(id, row)| (ci, id.clone(), *row))
                    }) else {
                        return;
                    };
                    first
                }
            };
            self.selected = Some(next_id);
            self.list.scroll_to_reveal_item(lane_row);
            self.scroll_board_col_into_view(ci);
            cx.notify();
            return;
        }

        let cur = self.selected.as_deref().and_then(|id| board.locate_regular(id));
        let (ci, ri, next_id) = match cur {
            Some((ci, ri)) => {
                let col = &board.columns[ci];
                let Some(last) = col.cards.len().checked_sub(1) else { return };
                let next = ri.saturating_add_signed(by).min(last);
                (ci, next, col.cards[next].item_id.clone())
            }
            None => {
                let Some((ci, col)) = board.columns.iter().enumerate().find(|(_, c)| !c.cards.is_empty()) else {
                    return;
                };
                (ci, 0, col.cards[0].item_id.clone())
            }
        };
        self.selected = Some(next_id);
        if let Some(ls) = self.column_lists.get(ci) {
            ls.scroll_to_reveal_item(ri);
        }
        self.scroll_board_col_into_view(ci);
        cx.notify();
    }

    pub(super) fn step_board_horizontal(&mut self, by: isize, cx: &mut Context<Self>) {
        let Layout::Board(board) = &self.layout else { return };
        if board.lanes.is_some() {
            let cur = self.selected.as_deref().and_then(|id| board.locate_swimlane(id));
            let (start_ci, target_flat) = cur.map_or((0usize, 0usize), |(ci, flat, _)| (ci, flat));
            let mut ci = start_ci as isize + by;
            while ci >= 0 && (ci as usize) < board.columns.len() {
                let cards = board.swimlane_col_cards(ci as usize);
                if !cards.is_empty() {
                    let pick = target_flat.min(cards.len() - 1);
                    let (id, row) = cards[pick].clone();
                    self.selected = Some(id);
                    self.list.scroll_to_reveal_item(row);
                    self.scroll_board_col_into_view(ci as usize);
                    cx.notify();
                    return;
                }
                ci += by.signum();
            }
            return;
        }

        let cur = self.selected.as_deref().and_then(|id| board.locate_regular(id));
        let (start_ci, target_ri) = match cur {
            Some((ci, ri)) => (ci, ri),
            None => {
                self.step_board_vertical(0, cx);
                return;
            }
        };
        let mut ci = start_ci as isize + by;
        while ci >= 0 && (ci as usize) < board.columns.len() {
            let col = &board.columns[ci as usize];
            if !col.cards.is_empty() {
                let pick = target_ri.min(col.cards.len() - 1);
                let id = col.cards[pick].item_id.clone();
                self.selected = Some(id);
                if let Some(ls) = self.column_lists.get(ci as usize) {
                    ls.scroll_to_reveal_item(pick);
                }
                self.scroll_board_col_into_view(ci as usize);
                cx.notify();
                return;
            }
            ci += by.signum();
        }
    }

    fn scroll_board_col_into_view(&self, ci: usize) {
        let col_left = ci as f32 * (COL_WIDTH + COL_GAP);
        let col_right = col_left + COL_WIDTH;
        let offset = self.h_scroll.offset();
        let cur_left = f32::from(-offset.x);
        let max_x = f32::from(self.h_scroll.max_offset().x);
        let bounds_w = f32::from(self.h_scroll.bounds().size.width);
        if bounds_w <= 0.0 || max_x <= 0.0 {
            return;
        }
        let target = if col_left < cur_left {
            col_left
        } else if col_right > cur_left + bounds_w {
            col_right - bounds_w + 32.0
        } else {
            return;
        };
        self.h_scroll.set_offset(point(px(-target.clamp(0.0, max_x)), offset.y));
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use github::{
        graph::{Nodes, RepoName},
        projects::{Choice, Content, FieldRef, FieldValue, Iteration},
    };

    use super::*;

    fn field(id: &str, name: &str, data_type: &str) -> Field {
        Field { id: id.into(), name: name.into(), data_type: data_type.into(), ..Default::default() }
    }

    fn choice(id: &str, name: &str, color: &str, desc: Option<&str>) -> Choice {
        Choice { id: id.into(), name: name.into(), color: color.into(), description: desc.map(str::to_string) }
    }

    fn item(id: &str, num: u64, repo: &str, fvs: Vec<FieldValue>) -> Item {
        Item {
            id: id.into(),
            kind: "ISSUE".into(),
            content: Some(Content {
                kind: "Issue".into(),
                number: Some(num),
                title: format!("Item {num}"),
                state: Some("OPEN".into()),
                repository: Some(RepoName { name_with_owner: repo.into(), ..Default::default() }),
                ..Default::default()
            }),
            field_values: Nodes { nodes: fvs.into_iter().map(Some).collect() },
            ..Default::default()
        }
    }

    fn fv_choice(field_id: &str, opt_id: &str, name: &str, color: &str) -> FieldValue {
        FieldValue {
            kind: "ProjectV2ItemFieldSingleSelectValue".into(),
            field: Some(FieldRef { id: field_id.into(), ..Default::default() }),
            option_id: Some(opt_id.into()),
            name: Some(name.into()),
            color: Some(color.into()),
            ..Default::default()
        }
    }

    fn fv_iter(field_id: &str, iter_id: &str, title: &str, start: &str) -> FieldValue {
        FieldValue {
            kind: "ProjectV2ItemFieldIterationValue".into(),
            field: Some(FieldRef { id: field_id.into(), ..Default::default() }),
            iteration_id: Some(iter_id.into()),
            title: Some(title.into()),
            start_date: Some(start.into()),
            duration: Some(14),
            ..Default::default()
        }
    }

    #[test]
    fn builds_columns_in_option_order_with_no_field_first_and_fallbacks() {
        let mut status = field("F_ST", "Status", "SINGLE_SELECT");
        status.options = vec![
            choice("O1", "Todo", "GRAY", Some("Up next")),
            choice("O2", "Doing", "YELLOW", None),
            choice("O3", "Done", "GREEN", None),
        ];
        let project = Project { fields: vec![field("F_T", "Title", "TITLE"), status], ..Default::default() };
        let items = vec![
            item("1", 1, "acme/rocket", vec![fv_choice("F_ST", "O3", "Done", "GREEN")]),
            item("2", 2, "acme/website", vec![]),
        ];

        // Without columns_by, falls back to "Status"; "No Status" comes first since it has an item;
        // empty options ("Todo", "Doing") are kept.
        let board = BoardData::build(&project, None, &items, &HashSet::new(), &HashMap::new());
        let names: Vec<_> = board.columns.iter().map(|c| (c.name.as_str(), c.count)).collect();
        assert_eq!(names, [("No Status", 1), ("Todo", 0), ("Doing", 0), ("Done", 1)]);
        assert_eq!(board.columns[1].description.as_deref(), Some("Up next"));
        // All items share owner "acme", so card repo labels omit the owner.
        assert_eq!(board.columns[0].cards[0].repo_label.as_deref(), Some("website #2"));

        // Iteration columns drop empty completed iterations but keep empty active ones.
        let mut iter_f = field("F_IT", "Sprint", "ITERATION");
        iter_f.completed = vec![
            Iteration { id: "C1".into(), title: "Sprint 1".into(), start_date: "2026-10-01".into(), duration: 14 },
            Iteration { id: "C2".into(), title: "Sprint 2".into(), start_date: "2026-10-15".into(), duration: 14 },
        ];
        iter_f.iterations = vec![Iteration {
            id: "A1".into(),
            title: "Sprint 3".into(),
            start_date: "2026-11-01".into(),
            duration: 14,
        }];
        let proj_iter = Project { fields: vec![field("F_T", "Title", "TITLE"), iter_f], ..Default::default() };
        let view_iter = View { columns_by: vec!["F_IT".into()], ..Default::default() };
        let iter_items = vec![item("1", 1, "acme/rocket", vec![fv_iter("F_IT", "C2", "Sprint 2", "2026-10-15")])];
        let b_iter = BoardData::build(&proj_iter, Some(&view_iter), &iter_items, &HashSet::new(), &HashMap::new());
        let inames: Vec<_> = b_iter.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(inames, ["Sprint 2", "Sprint 3"]);
    }

    #[test]
    fn swimlanes_paginate_cells_at_10_and_expand_with_limits() {
        let mut status = field("F_ST", "Status", "SINGLE_SELECT");
        status.options = vec![choice("O1", "Ready", "BLUE", None)];
        let mut prio = field("F_PR", "Priority", "SINGLE_SELECT");
        prio.options = vec![choice("P0", "P0", "RED", None)];
        let project = Project { fields: vec![field("F_T", "Title", "TITLE"), status, prio], ..Default::default() };
        let view = View { columns_by: vec!["F_ST".into()], group_by: vec!["F_PR".into()], ..Default::default() };
        let items: Vec<Item> = (1..=15)
            .map(|n| {
                item(
                    &format!("I_{n}"),
                    n,
                    "acme/rocket",
                    vec![fv_choice("F_ST", "O1", "Ready", "BLUE"), fv_choice("F_PR", "P0", "P0", "RED")],
                )
            })
            .collect();

        let board = BoardData::build(&project, Some(&view), &items, &HashSet::new(), &HashMap::new());
        let lanes = board.lanes.as_ref().unwrap();
        assert_eq!(lanes.len(), 2);
        let LaneRow::Cards { cells, .. } = &lanes[1] else { panic!("expected cards row") };
        assert_eq!((cells[0].cards.len(), cells[0].hidden), (10, 5));

        let mut limits = HashMap::new();
        limits.insert((Some("P0".into()), Some("O1".into())), INITIAL_SWIMLANE_CARDS + SWIMLANE_MORE_STEP);
        let expanded = BoardData::build(&project, Some(&view), &items, &HashSet::new(), &limits);
        let LaneRow::Cards { cells, .. } = &expanded.lanes.as_ref().unwrap()[1] else { panic!() };
        assert_eq!((cells[0].cards.len(), cells[0].hidden), (15, 0));
    }
}
