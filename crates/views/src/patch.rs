//! Read-only diff list shared by commit, compare and local history pages.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
    sync::Arc,
};

use github::models::PullFile;
use gpui_kit::{prelude::*, *};
use render::diff::{FileDiff, RowKind, emphasis};
use ui::{ActiveLook, Octicon, Palette, RichText, Scrollbar, TextBetween, color, keep_selection, octicon};

use crate::{
    bits::{diff_colors, gutter, hstack, icon_button, line_counts, shown_text, tag},
    diff_look,
};

const WORKERS: usize = 3;
const MAX_COLORED: usize = 20_000;

type Colors = Vec<Vec<(Range<usize>, Hsla)>>;
type Words = HashMap<usize, Vec<Range<usize>>>;

struct PatchFile {
    info: PullFile,
    sent: Arc<FileDiff>,
    diff: Arc<FileDiff>,
    pairs: Arc<Vec<(Option<u32>, Option<u32>)>>,
    colors: Option<Arc<(Colors, Words)>>,
    asked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PatchRow {
    Head(usize),
    Line(usize, usize),
    Pair(usize, usize),
    /// What was said about the line above.
    Note(usize, usize),
    Message(usize),
    End(usize),
    /// Below all files.
    Foot,
}

/// Each row's texts get this many bits of the order in a selection, because comments have several.
const PART: u64 = 16;
/// Distinguishes the right side from the left side in split view.
const NEW_SIDE: u64 = 1 << 63;

/// A line as GitHub counts it for comments: 1 is the first one below the first `@@`.
pub type Place = (String, u32);

type DrawBelow = Rc<dyn Fn(Option<&Place>, u64, &mut Window, &mut App) -> AnyElement>;
type AddAt = Rc<dyn Fn(Place, &mut Window, &mut App)>;

/// Lets a page put comments below lines, and something below all files.
pub struct Talk {
    /// Draws what is below a line, or below everything for `None`. The number is its place in a selection.
    pub draw: DrawBelow,
    /// The "+" beside a line.
    pub add: AddAt,
}

/// Callback invoked when the user clicks a filename in a diff header.
pub type OnOpenFile = Rc<dyn Fn(&str, bool, &mut App)>;

pub struct PatchList {
    files: Vec<PatchFile>,
    rows: Vec<PatchRow>,
    list: ListState,
    folded: HashSet<String>,
    queue: Vec<usize>,
    working: usize,
    theme: &'static str,
    split: bool,
    hide_whitespace: bool,
    tab_width: u8,
    on_open_file: Option<OnOpenFile>,
    talk: Option<Talk>,
    noted: HashSet<Place>,
}

fn work_out_colors(diff: &FileDiff, path: &str, palette: &Palette, tab_width: u8) -> (Colors, Words) {
    let lines: Vec<String> = (0..diff.rows.len()).map(|i| shown_text(diff, i, tab_width)).collect();
    let mut colors: Colors = vec![vec![]; lines.len()];
    if let Some(language) = ui::language(path).filter(|_| lines.len() <= MAX_COLORED) {
        for changed in [RowKind::Removed, RowKind::Added] {
            let part = |i: &usize| [RowKind::Context, changed].contains(&diff.rows[*i].kind);
            let rows: Vec<usize> = (0..lines.len()).filter(part).collect();
            let text: Vec<String> = rows.iter().map(|&i| lines[i].clone()).collect();
            for (row, line) in rows.iter().zip(ui::highlight(language, &text, palette)) {
                colors[*row] = line;
            }
        }
    }
    let words = emphasis(diff, 0..diff.rows.len()).into_iter().map(|(row, ranges)| {
        let line = diff.line(row);
        let end = lines[row].len();
        let ranges = ranges.into_iter().map(|r| {
            let r = render::tabs::map_range(line, r, tab_width as usize);
            r.start.min(end)..r.end.min(end)
        });
        (row, ranges.filter(|r| r.start < r.end).collect())
    });
    (colors, words.collect())
}

impl PatchList {
    pub fn new(on_open_file: Option<OnOpenFile>) -> Self {
        Self {
            files: vec![],
            rows: vec![],
            list: ListState::new(0, ListAlignment::Top, px(800.)),
            folded: HashSet::new(),
            queue: vec![],
            working: 0,
            theme: "",
            split: false,
            hide_whitespace: false,
            tab_width: 4,
            on_open_file,
            talk: None,
            noted: HashSet::new(),
        }
    }

    pub fn set_talk(&mut self, talk: Talk) {
        self.talk = Some(talk);
    }

    /// The lines that have something below them. Call it again when what is there changes.
    pub fn set_noted(&mut self, noted: HashSet<Place>, cx: &mut Context<Self>) {
        self.noted = noted;
        self.arrange(cx);
    }

    /// Position in GitHub's original patch so line comments never shift when whitespace is hidden.
    fn place(&self, file: usize, row: usize) -> Option<Place> {
        let f = &self.files[file];
        if !self.hide_whitespace {
            return (row > 0).then(|| (f.info.filename.clone(), row as u32));
        }
        let target = f.diff.rows.get(row)?;
        if target.kind == RowKind::Hunk {
            return None;
        }
        let pos = f.sent.rows.iter().enumerate().skip(1).find_map(|(i, s)| {
            let matches = match target.kind {
                RowKind::Added => s.kind == RowKind::Added && s.new == target.new,
                RowKind::Removed => s.kind == RowKind::Removed && s.old == target.old,
                RowKind::Context => s.old == target.old && s.new == target.new,
                _ => false,
            };
            matches.then_some(i as u32)
        })?;
        Some((f.info.filename.clone(), pos))
    }

    pub fn set_files(&mut self, files: Vec<PullFile>, cx: &mut Context<Self>) {
        let hide_ws = self.hide_whitespace;
        let mut parsed: Vec<PatchFile> = files
            .into_iter()
            .map(|mut info| {
                let sent = Arc::new(FileDiff::parse(info.patch.take().unwrap_or_default().into()));
                let diff = if hide_ws { Arc::new(sent.without_whitespace()) } else { sent.clone() };
                let pairs = Arc::new(diff.split());
                PatchFile { sent, diff, pairs, info, colors: None, asked: false }
            })
            .collect();
        for file in &mut parsed {
            if let Some(prev) = self.files.iter().find(|f| f.info.filename == file.info.filename && f.diff == file.diff)
            {
                file.colors = prev.colors.clone();
                file.asked = file.colors.is_some();
            }
        }
        self.queue.clear();
        self.files = parsed;
        self.arrange(cx);
    }

    pub fn step_file(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.files.is_empty() {
            return;
        }
        let top = self.list.logical_scroll_top();
        let current = self.file_at(top.item_ix).unwrap_or(0);
        let inside = self.rows.get(top.item_ix) != Some(&PatchRow::Head(current)) || top.offset_in_item > px(1.);
        let target = match (forward, inside) {
            (true, _) => (current + 1).min(self.files.len() - 1),
            (false, true) => current,
            (false, false) => current.saturating_sub(1),
        };
        if let Some(row) = self.rows.iter().position(|r| *r == PatchRow::Head(target)) {
            self.list.scroll_to(ListOffset { item_ix: row, offset_in_item: px(0.) });
            cx.notify();
        }
    }

    fn file_at(&self, row: usize) -> Option<usize> {
        let end = row.min(self.rows.len().checked_sub(1)?);
        self.rows[..=end].last().map(|r| match r {
            PatchRow::Head(f)
            | PatchRow::Line(f, _)
            | PatchRow::Pair(f, _)
            | PatchRow::Note(f, _)
            | PatchRow::Message(f)
            | PatchRow::End(f) => *f,
            PatchRow::Foot => self.files.len().saturating_sub(1),
        })
    }

    fn toggle_fold(&mut self, file: usize, cx: &mut Context<Self>) {
        let Some(f) = self.files.get(file) else { return };
        let path = f.info.filename.clone();
        if !self.folded.remove(&path) {
            self.folded.insert(path);
        }
        self.arrange(cx);
    }

    fn arrange(&mut self, cx: &mut Context<Self>) {
        let mut rows = Vec::new();
        for (f, file) in self.files.iter().enumerate() {
            rows.push(PatchRow::Head(f));
            if self.folded.contains(&file.info.filename) {
                rows.push(PatchRow::End(f));
                continue;
            }
            if file.diff.rows.is_empty() {
                rows.push(PatchRow::Message(f));
            } else if self.split {
                for (n, &(left, right)) in file.pairs.iter().enumerate() {
                    rows.push(PatchRow::Pair(f, n));
                    if !self.noted.is_empty() {
                        if let Some(l) = left
                            && self.place(f, l as usize).is_some_and(|at| self.noted.contains(&at))
                        {
                            rows.push(PatchRow::Note(f, l as usize));
                        }
                        if let Some(r) = right
                            && left != Some(r)
                            && self.place(f, r as usize).is_some_and(|at| self.noted.contains(&at))
                        {
                            rows.push(PatchRow::Note(f, r as usize));
                        }
                    }
                }
            } else {
                for r in 0..file.diff.rows.len() {
                    rows.push(PatchRow::Line(f, r));
                    if !self.noted.is_empty() && self.place(f, r).is_some_and(|at| self.noted.contains(&at)) {
                        rows.push(PatchRow::Note(f, r));
                    }
                }
            }
            rows.push(PatchRow::End(f));
        }
        if self.talk.is_some() {
            rows.push(PatchRow::Foot);
        }
        let same = self.rows.iter().zip(&rows).take_while(|(a, b)| a == b).count();
        let max = self.rows.len().min(rows.len()) - same;
        let tail = self.rows.iter().rev().zip(rows.iter().rev()).take(max).take_while(|(a, b)| a == b).count();
        self.list.splice(same..self.rows.len() - tail, rows.len() - tail - same);
        self.list.remeasure();
        self.rows = rows;
        cx.notify();
    }

    fn want_colors(&mut self, file: usize, cx: &mut Context<Self>) {
        let Some(f) = self.files.get_mut(file) else { return };
        if !std::mem::replace(&mut f.asked, true) {
            self.queue.push(file);
            self.color_next(cx);
        }
    }

    fn color_next(&mut self, cx: &mut Context<Self>) {
        let palette = cx.palette();
        while self.working < WORKERS
            && let Some(index) = self.queue.pop()
        {
            let Some(file) = self.files.get(index) else { continue };
            self.working += 1;
            let tab_width = self.tab_width;
            let (diff, path) = (file.diff.clone(), file.info.filename.clone());
            let work = cx.background_spawn({
                let (diff, path) = (diff.clone(), path.clone());
                async move { work_out_colors(&diff, &path, palette, tab_width) }
            });
            cx.spawn(async move |this, cx| {
                let colors = Arc::new(work.await);
                let _ = this.update(cx, |this, cx| {
                    this.working -= 1;
                    if palette.id == this.theme
                        && tab_width == this.tab_width
                        && let Some(file) =
                            this.files.iter_mut().find(|f| f.info.filename == path && Arc::ptr_eq(&f.diff, &diff))
                    {
                        file.colors = Some(colors);
                    }
                    this.color_next(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn code(&self, file: usize, row: usize, order: u64, cx: &App) -> RichText {
        let p = cx.palette();
        let file = &self.files[file];
        let raw = diff_look::raw_diff_line(&file.diff, row);
        let text = SharedString::from(shown_text(&file.diff, row, self.tab_width));
        let kind = file.diff.rows[row].kind;
        let mut marks: Vec<(Range<usize>, HighlightStyle)> = vec![];
        if let Some(colors) = &file.colors {
            let words = match kind {
                RowKind::Added => p.diff_blob_addition_word_bg,
                _ => p.diff_blob_deletion_word_bg,
            };
            let syntax = colors
                .0
                .get(row)
                .into_iter()
                .flatten()
                .map(|(range, c)| (range.clone(), HighlightStyle { color: Some(*c), ..Default::default() }));
            let changed = colors.1.get(&row).into_iter().flatten().map(|range| {
                (range.clone(), HighlightStyle { background_color: Some(color(words)), ..Default::default() })
            });
            marks = combine_highlights(syntax, changed).collect();
        }
        RichText {
            id: ("patch-code", order).into(),
            order,
            styled: StyledText::new(text.clone()).with_highlights(marks),
            text,
            code: vec![],
            links: [].into(),
            on_link: Rc::new(|_, _, _, _| {}),
            copy: diff_look::copy_for_tabs(&raw, self.tab_width),
        }
    }

    fn file_head(&self, f: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = cx.palette();
        let info = &self.files[f].info;
        let folded = self.folded.contains(&info.filename);
        let name = match &info.previous_filename {
            Some(old) if info.status == "renamed" => format!("{old} → {}", info.filename),
            _ => info.filename.clone(),
        };
        let copy = info.filename.clone();
        let open_path = info.filename.clone();
        let on_open = self.on_open_file.clone();
        let status = match info.status.as_str() {
            "added" => Some("New"),
            "removed" => Some("Deleted"),
            "renamed" => Some("Renamed"),
            _ => None,
        };
        let hidden = self
            .hide_whitespace
            .then(|| {
                let n = diff_look::hidden_whitespace_lines(&self.files[f].sent, &self.files[f].diff);
                (n > 0).then(|| diff_look::whitespace_label(n))
            })
            .flatten();
        hstack(8.)
            .id(("patch-head", f))
            .w_full()
            .h(px(44.))
            .px(px(8.))
            .bg(color(p.bg_muted))
            .border_1()
            .border_color(color(p.border_default))
            .map(|d| if folded { d.rounded(px(6.)) } else { d.rounded_t(px(6.)) })
            .child(
                icon_button(
                    "fold",
                    if folded { Octicon::ChevronRight } else { Octicon::ChevronDown },
                    "Toggle file",
                    p,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_fold(f, cx))),
            )
            .child(
                div()
                    .id(("patch-name", f))
                    .role(Role::Link)
                    .aria_label(format!("Open {name}"))
                    .min_w_0()
                    .truncate()
                    .font_family(cx.look().code_font.clone())
                    .text_size(px(12.))
                    .when(on_open.is_some(), |d| {
                        d.cursor_pointer().hover(|s| s.text_color(color(p.fg_link))).on_click(move |e, _, cx| {
                            if let Some(cb) = &on_open {
                                cb(&open_path, e.modifiers().secondary(cx), cx);
                            }
                        })
                    })
                    .child(name),
            )
            .child(
                icon_button("copy-path", Octicon::Copy, "Copy path", p)
                    .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))),
            )
            .children(status.map(|s| tag(s, p.fg_muted, p.border_default)))
            .children(hidden.map(|h| div().text_size(px(12.)).text_color(color(p.fg_muted)).child(h)))
            .child(div().flex_1())
            .child(line_counts(info.additions, info.deletions, p))
    }

    fn half(&self, index: usize, f: usize, r: usize, old_side: bool, both: bool, cx: &App) -> Div {
        let p = cx.palette();
        let line = &self.files[f].diff.rows[r];
        let (bg, gutter) = diff_colors(line.kind, p);
        let num = |n: Option<u32>| {
            div()
                .w(px(46.))
                .flex_none()
                .pr(px(8.))
                .text_right()
                .bg(color(gutter))
                .text_color(color(p.fg_muted))
                .child(n.map(|n| n.to_string()).unwrap_or_default())
        };
        let sign = match line.kind {
            RowKind::Added => "+",
            RowKind::Removed => "−",
            _ => "",
        };
        let hunk = line.kind == RowKind::Hunk;
        let order = (index as u64) << PART | if old_side && !both { 0 } else { NEW_SIDE };
        let group = SharedString::from(format!("patch-line-{index}-{r}-{old_side}"));
        let add = self.talk.as_ref().filter(|_| !hunk).zip(self.place(f, r)).map(|(talk, place)| {
            let add = talk.add.clone();
            div()
                .id(("comment-here", order))
                .role(Role::Button)
                .aria_label("Comment on this line")
                .absolute()
                .left(px(-11.))
                .top_0()
                .size(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .bg(color(p.bg_accent_emphasis))
                .invisible()
                .group_hover(group.clone(), |s| s.visible())
                .on_click(move |_, window, cx| add(place.clone(), window, cx))
                .child(octicon(Octicon::Plus, p.fg_on_emphasis))
        });
        div()
            .relative()
            .group(group)
            .flex()
            .min_w_0()
            .bg(color(bg))
            .map(|d| match both {
                true => d.child(num(line.old)).child(num(line.new)),
                false => d.child(num(if old_side { line.old } else { line.new })),
            })
            .child(div().w(px(18.)).flex_none().pl(px(6.)).text_color(color(p.fg_muted)).child(sign))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pr(px(8.))
                    .when(hunk, |d| d.text_color(color(p.diff_blob_hunk_line_fg)))
                    .child(self.code(f, r, order, cx)),
            )
            .children(add)
    }

    fn row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(index).copied() else { return div().into_any_element() };
        if let PatchRow::Line(f, _) | PatchRow::Pair(f, _) = row {
            self.want_colors(f, cx);
        }
        let p = cx.palette();
        let look = cx.look().clone();
        let sides = |d: Div| d.border_l_1().border_r_1().border_color(color(p.border_default));
        // Lines instead of borders: a border is painted over the comment button, which sits across it.
        let edge = || div().absolute().top_0().bottom_0().w(px(1.)).bg(color(p.border_default));
        let code_row = |d: Div| {
            d.relative()
                .w_full()
                .px(px(1.))
                .child(edge().left_0())
                .child(edge().right_0())
                .font_family(look.code_font.clone())
                .font_features(look.code_features())
                .text_size(look.code_size)
                .line_height(look.code_size * 1.667)
        };
        let content = match row {
            PatchRow::Head(f) => div().pt(px(16.)).child(self.file_head(f, cx)).into_any_element(),
            PatchRow::Line(f, r) => {
                let old_side = self.files[f].diff.rows[r].kind == RowKind::Removed;
                code_row(div()).child(self.half(index, f, r, old_side, true, cx).w_full()).into_any_element()
            }
            PatchRow::Pair(f, n) => {
                let (left, right) = self.files[f].pairs[n];
                let whole = left == right;
                let hunk = left.is_some_and(|l| self.files[f].diff.rows[l as usize].kind == RowKind::Hunk);
                if whole && hunk {
                    code_row(div())
                        .child(self.half(index, f, left.unwrap() as usize, true, true, cx).w_full())
                        .into_any_element()
                } else {
                    let side = |r: Option<u32>, old_side: bool| match r {
                        Some(r) => self.half(index, f, r as usize, old_side, false, cx),
                        None => div().bg(color(p.diff_blob_empty_line_bg)),
                    };
                    code_row(div())
                        .flex()
                        .child(side(left, true).flex_1().flex_basis(px(0.)))
                        .child(div().w(px(1.)).flex_none().bg(color(p.border_muted)))
                        .child(side(right, false).flex_1().flex_basis(px(0.)))
                        .into_any_element()
                }
            }
            PatchRow::Note(f, r) => {
                let (Some(talk), Some(place)) = (&self.talk, self.place(f, r)) else { return div().into_any_element() };
                let below = (talk.draw)(Some(&place), (index as u64) << PART, window, cx);
                sides(div().w_full())
                    .border_t_1()
                    .border_b_1()
                    .bg(color(p.bg_muted))
                    .p(px(12.))
                    .child(below)
                    .into_any_element()
            }
            PatchRow::Foot => {
                let Some(talk) = &self.talk else { return div().into_any_element() };
                (talk.draw)(None, (index as u64) << PART, window, cx)
            }
            PatchRow::Message(f) => {
                let file = &self.files[f];
                let info = &file.info;
                let quiet = self.hide_whitespace && !file.sent.rows.is_empty();
                let msg: String = if quiet {
                    let hidden = diff_look::hidden_whitespace_lines(&file.sent, &file.diff);
                    match hidden {
                        0 => "Only whitespace changed.".into(),
                        1 => "Only whitespace changed (1 line hidden).".into(),
                        n => format!("Only whitespace changed ({n} lines hidden)."),
                    }
                } else if info.status == "renamed" && info.changes == 0 {
                    "Renamed without changes.".into()
                } else if info.changes == 0 {
                    "Binary file or no text changes to show.".into()
                } else {
                    "This diff is too large to display here.".into()
                };
                sides(div().w_full())
                    .p(px(20.))
                    .text_center()
                    .text_color(color(p.fg_muted))
                    .child(msg)
                    .into_any_element()
            }
            PatchRow::End(f) => {
                let folded = self.folded.contains(&self.files[f].info.filename);
                if folded {
                    div().h(px(4.)).into_any_element()
                } else {
                    div()
                        .w_full()
                        .h(px(6.))
                        .border_l_1()
                        .border_r_1()
                        .border_b_1()
                        .border_color(color(p.border_default))
                        .rounded_b(px(6.))
                        .into_any_element()
                }
            }
        };
        div().id(("patch-row", index)).w_full().flex().flex_col().px(gutter(window)).child(content).into_any_element()
    }
}

impl Render for PatchList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.palette().id;
        let cfg = diff_look::current(cx);
        let width = f32::from(window.viewport_size().width) - f32::from(gutter(window)) * 2.;
        let split = diff_look::is_split(cfg.view, width);
        let mut need_arrange = false;
        if self.hide_whitespace != cfg.hide_whitespace {
            self.hide_whitespace = cfg.hide_whitespace;
            self.queue.clear();
            for file in &mut self.files {
                file.diff =
                    if self.hide_whitespace { Arc::new(file.sent.without_whitespace()) } else { file.sent.clone() };
                file.pairs = Arc::new(file.diff.split());
                file.colors = None;
                file.asked = false;
            }
            need_arrange = true;
        }
        if self.split != split {
            self.split = split;
            need_arrange = true;
        }
        if self.theme != theme || self.tab_width != cfg.tab_width {
            self.theme = theme;
            self.tab_width = cfg.tab_width;
            self.queue.clear();
            for file in &mut self.files {
                file.colors = None;
                file.asked = false;
            }
            self.list.remeasure();
        }
        if need_arrange {
            self.arrange(cx);
        }
        let view = cx.entity();
        let rows = list(self.list.clone(), move |i, window, cx| view.update(cx, |this, cx| this.row(i, window, cx)))
            .size_full();
        let view = cx.entity();
        let between: TextBetween = Rc::new(move |from, to, cx| {
            let this = view.read(cx);
            let (new_side, place) = (from & NEW_SIDE, |order: u64| ((order & !NEW_SIDE) >> PART) as usize);
            let rows = this.rows.get(place(from) + 1..place(to)).unwrap_or_default();
            let line = |row: &PatchRow| match row {
                PatchRow::Line(f, r) => Some(diff_look::raw_diff_line(&this.files[*f].diff, *r).into()),
                PatchRow::Pair(f, n) => {
                    let (left, right) = this.files[*f].pairs[*n];
                    let r = if new_side == 0 { left } else { right }?;
                    Some(diff_look::raw_diff_line(&this.files[*f].diff, r as usize).into())
                }
                _ => None,
            };
            rows.iter().filter_map(line).collect()
        });
        let rows = keep_selection("patch", between, rows);
        div().relative().size_full().child(rows).child(Scrollbar::vertical(&self.list))
    }
}
