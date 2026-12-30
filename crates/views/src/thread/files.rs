//! The Files changed tab: diffs, comments on lines, and reviewing.

mod bar;
#[cfg(test)]
mod checks;
mod color;
mod draw;
mod filter;
mod load;
mod news;
mod notes;
#[cfg(test)]
mod pending_checks;
mod pick;
#[cfg(test)]
mod push_checks;
mod review;
mod rich;
mod span;
mod tree;
mod wide;

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
    sync::Arc,
};

use github::{
    changes::{Annotation, CodeownersError, Dependency},
    models::{CommitItem, PullFile},
};
use gpui_kit::{prelude::*, *};
use render::{
    compare::moved,
    diff::{FileDiff, RowKind},
    paths::Dull,
    reshape::Limits,
};
use sync::Edit;
use ui::{ActiveLook, InputEvent, InputState, Scrollbar, TextBetween, color, keep_selection};

use super::{At, Row, Target, ThreadPage, Writing};
use crate::{bits::gutter, diff_look, hub};
use bar::BAR;
use color::{Colors, Words};
use filter::Filter;
use review::{Draft, ReviewForm, review_key};
use rich::Rich;
use span::Span;
use tree::{Branch, TREE, tree};
use wide::can_widen;

/// GitHub's API has no more files of a pull request than this.
const MOST_FILES: usize = 3000;
/// Height of the line with a file's name.
const HEAD: f32 = 44.;

#[derive(Clone)]
struct File {
    info: PullFile,
    /// GitHub's diff.
    sent: Arc<FileDiff>,
    /// The diff as it shows, which can have other lines around the changes.
    diff: Arc<FileDiff>,
    /// Rows next to each other in the split view.
    pairs: Arc<Vec<(Option<u32>, Option<u32>)>>,
    /// Nothing is left out of GitHub's diff.
    whole: bool,
    /// Lines that can take comments.
    limits: Arc<Limits>,
    /// Rows that only stand somewhere else now.
    moved: Arc<Vec<bool>>,
    /// What a lock file changes.
    packages: Arc<[Dependency]>,
    /// Syntax colors and changed words, once worked out.
    colors: Option<Arc<(Colors, Words)>>,
    asked: bool,
    /// Lines around the changes that the user wants to see, by their number in the new file.
    shown: Vec<Range<u32>>,
    /// The new file, once it was needed, and how many lines it has.
    text: Option<Arc<str>>,
    length: Option<u32>,
    /// The new file isn't the one that the diff is about.
    stuck: bool,
    /// Why it starts closed.
    dull: Option<Dull>,
    owners: Vec<String>,
    /// Whether the user is one of them.
    mine: bool,
}

impl File {
    fn new(sent: Arc<FileDiff>, diff: Arc<FileDiff>) -> Self {
        Self {
            info: PullFile::default(),
            pairs: Arc::new(diff.split()),
            moved: Arc::new(moved(&diff)),
            packages: [].into(),
            whole: sent.is_whole(),
            sent,
            diff,
            limits: Arc::default(),
            colors: None,
            asked: false,
            shown: vec![],
            text: None,
            length: None,
            stuck: false,
            dull: None,
            owners: vec![],
            mine: false,
        }
    }

    /// Takes over how a file shows, from the same diff.
    fn keep(&mut self, now: Self) {
        (self.diff, self.pairs, self.colors, self.moved) = (now.diff, now.pairs, now.colors, now.moved);
        (self.shown, self.text, self.length, self.stuck) = (now.shown, now.text, now.length, now.stuck);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileRow {
    /// Room for the top of the page.
    Top,
    Head(usize),
    Line(usize, usize),
    Pair(usize, usize),
    /// The end of the file, with lines below that don't show.
    More(usize),
    /// What a check says about the line above: the file and the number of the note.
    Note(usize, usize),
    Packages(usize),
    /// A part of a file that shows as what it is: a picture, or a block of a document.
    Rich(usize, usize),
    /// Why there is nothing to see.
    Message(usize),
    /// A file that nobody writes by hand, not opened yet.
    Closed(usize),
    /// A thread about the line above, drawn as in the conversation.
    Thread(Row),
    /// A comment that is part of the review being written.
    Draft(usize),
    Write,
    End(usize),
    /// The filter leaves nothing.
    Nothing,
    /// GitHub doesn't send more files.
    Cut,
}

/// Where the row at the top of the window goes when the rows of `replaced` change, or the next one that stays. With
/// comments that come or go above and below, the list itself would jump to the first of them. `now` is what a row
/// is called among the new ones.
fn still_at(
    old: &[FileRow],
    new: &[FileRow],
    replaced: Range<usize>,
    top: usize,
    now: impl Fn(&FileRow) -> Option<FileRow>,
) -> Option<(usize, bool)> {
    if !replaced.contains(&top) {
        return None;
    }
    let after = old.iter().enumerate().skip(top).take(200);
    after.into_iter().find_map(|(i, row)| {
        let row = now(row)?;
        Some((new.iter().position(|r| *r == row)?, i == top))
    })
}

/// A row after the threads were counted anew. Pending comments have no lasting place, so they have none here.
fn recount(row: &FileRow, thread: impl Fn(usize) -> Option<usize>) -> Option<FileRow> {
    let at = |at: &At| match at {
        At::Reply(t, n) => Some(At::Reply(thread(*t)?, *n)),
        _ => None,
    };
    let row = match row {
        FileRow::Thread(row) => row,
        FileRow::Draft(_) | FileRow::Write => return None,
        row => return Some(*row),
    };
    Some(FileRow::Thread(match row {
        Row::Head(a) => Row::Head(at(a)?),
        Row::Block(a, n) => Row::Block(at(a)?, *n),
        Row::Editor(a) => Row::Editor(at(a)?),
        Row::Foot(a) => Row::Foot(at(a)?),
        Row::ThreadHead(t) => Row::ThreadHead(thread(*t)?),
        Row::Hunk(t) => Row::Hunk(thread(*t)?),
        Row::ThreadFoot(t) => Row::ThreadFoot(thread(*t)?),
        _ => return None,
    }))
}

/// What people wrote about a file: threads, drafts, and pending comments.
type OnFile = (Vec<usize>, Vec<usize>, Vec<usize>);

/// Lines being commented on: rows of one file, on one side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Lines {
    file: usize,
    old_side: bool,
    from: usize,
    to: usize,
    /// The file itself instead of its lines.
    pub(super) whole: bool,
}

pub(super) struct Files {
    files: Vec<File>,
    loaded: bool,
    rows: Vec<FileRow>,
    /// The first comments of the threads that `rows` counts.
    roots: Vec<u64>,
    list: ListState,
    tree: Rc<Vec<Branch>>,
    split: bool,
    /// Per-page override chosen from the toolbar menu; `None` follows `settings.diff.view`.
    split_override: Option<bool>,
    show_tree: bool,
    tree_override: Option<bool>,
    /// Last known content width for `diff.view = "width"`.
    last_width: f32,
    /// Tab width the current syntax colors were built with.
    tab_width: u8,
    /// Files the user folded or unfolded. Others are folded once viewed.
    folded: HashMap<String, bool>,
    /// Waiting for colors. The last one goes first, because it was scrolled to last.
    queue: Vec<usize>,
    working: usize,
    /// The theme the colors are for.
    theme: &'static str,
    picking: Option<Lines>,
    drafts: Vec<Draft>,
    review: Option<ReviewForm>,
    span: Span,
    /// Without changes in whitespace.
    quiet: bool,
    /// Per-page override chosen from the toolbar menu; `None` follows `settings.diff.hide_whitespace`.
    quiet_override: Option<bool>,
    /// The newest commit and the base branch, as they were when the files were loaded.
    pub(super) ends: Option<(String, String)>,
    /// The commit that the shown files say they are of, where they say it.
    of: Option<String>,
    /// Something newer was pushed, and what shows stays until the user wants to see it.
    news: bool,
    /// The user asked for the newest files, and they aren't here yet.
    refreshing: bool,
    /// Where each thread stands in the files that show, by its first comment. GitHub only tells its place
    /// in the newest ones.
    places: HashMap<u64, Option<(bool, u32)>>,
    /// What `files` was made for.
    made_for: (Span, bool),
    /// The commits of the pull request, the oldest first.
    commits: Rc<[CommitItem]>,
    filter: Filter,
    /// The field for part of a name.
    name: Entity<InputState>,
    /// Types of files, and how many there are.
    kinds: Rc<[(String, usize)]>,
    has_owners: bool,
    owner_errors: Vec<CodeownersError>,
    /// What checks say about lines, for each file, and the check runs it comes from.
    notes: HashMap<String, Vec<Annotation>>,
    marked_by: Vec<u64>,
    show_notes: bool,
    collapse_generated: bool,
    /// Files that pass the filter. `None` when the tree has to be made anew.
    order: Option<Vec<usize>>,
    /// How many files are viewed, how many renamed files are hidden, and how many comments each has.
    viewed: usize,
    hidden_renamed: usize,
    comments: Vec<usize>,
    /// Files opened although they start closed.
    opened: HashSet<String>,
    /// Files that the user wants to see as their source, or as what they are.
    as_rich: HashMap<String, bool>,
    rich: HashMap<String, Rich>,
    /// The commit that the changes start from, once it is known.
    from: Option<String>,
    /// Saved answers that only this tab needs.
    aside: HashSet<String>,
    /// Files whose text was asked for, by the key of the answer.
    texts: HashMap<String, String>,
    /// The conversation that a key led to, until the user scrolls. Near the end several share one screen.
    visited: Option<FileRow>,
    /// Cancels an older background file-load if a newer one starts before it finishes.
    load_task: Option<Task<()>>,
}

impl Files {
    fn new(name: Entity<InputState>) -> Self {
        Self {
            files: vec![],
            loaded: false,
            rows: vec![],
            roots: vec![],
            list: ListState::new(0, ListAlignment::Top, px(800.)),
            tree: Rc::default(),
            split: false,
            split_override: None,
            show_tree: true,
            tree_override: None,
            last_width: 0.,
            tab_width: 4,
            folded: HashMap::new(),
            queue: vec![],
            working: 0,
            theme: "",
            picking: None,
            drafts: vec![],
            review: None,
            span: Span::All,
            quiet: false,
            quiet_override: None,
            ends: None,
            of: None,
            news: false,
            refreshing: false,
            places: HashMap::new(),
            made_for: Default::default(),
            commits: [].into(),
            filter: Filter::default(),
            name,
            kinds: [].into(),
            has_owners: false,
            owner_errors: vec![],
            notes: HashMap::new(),
            marked_by: vec![],
            show_notes: true,
            collapse_generated: true,
            order: None,
            viewed: 0,
            hidden_renamed: 0,
            comments: vec![],
            opened: HashSet::new(),
            as_rich: HashMap::new(),
            rich: HashMap::new(),
            from: None,
            aside: HashSet::new(),
            texts: HashMap::new(),
            visited: None,
            load_task: None,
        }
    }

    fn is_folded(&self, path: &str, viewed: &HashSet<String>) -> bool {
        self.folded.get(path).copied().unwrap_or(viewed.contains(path))
    }

    /// The file a list row belongs to. The page's top belongs to the first.
    fn file_at(&self, row: usize) -> Option<usize> {
        let row = row.min(self.rows.len().checked_sub(1)?).max(1);
        self.rows.get(..=row)?.iter().rev().find_map(|r| match r {
            FileRow::Head(f)
            | FileRow::Line(f, _)
            | FileRow::Pair(f, _)
            | FileRow::End(f)
            | FileRow::More(f)
            | FileRow::Closed(f)
            | FileRow::Note(f, _)
            | FileRow::Packages(f)
            | FileRow::Rich(f, _)
            | FileRow::Message(f) => Some(*f),
            _ => None,
        })
    }
}

impl ThreadPage {
    pub(super) fn open_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.is_some() {
            return;
        }
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Filter files by name"));
        cx.subscribe(&name, |this, name, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let name = name.read(cx).value().trim().to_lowercase();
                this.change_filter(|filter| filter.name = name, cx);
            }
        })
        .detach();
        let mut files = Files::new(name);
        let store = hub(cx).read(cx).store.clone();
        files.drafts = store.setting(&review_key(&self.subject)).ok().flatten().unwrap_or_default();
        // Older versions of Oxel didn't save the commit, and sent them for the newest one.
        for draft in files.drafts.iter_mut().filter(|d| d.commit.is_empty()) {
            draft.commit = self.model.sha().into();
        }
        let cfg = diff_look::current(cx);
        files.show_tree = cfg.file_tree;
        let total = f32::from(window.viewport_size().width);
        let show_tree = files.show_tree && total >= 900.;
        let width = total - if show_tree { TREE } else { 0. } - f32::from(gutter(window)) * 2.;
        files.last_width = width;
        files.split = diff_look::is_split(cfg.view, width);
        files.quiet = cfg.hide_whitespace;
        files.tab_width = cfg.tab_width;
        files.show_notes = cfg.check_marks;
        files.collapse_generated = cfg.collapse_generated;
        self.files = Some(files);
        self.load_files(cx);
    }

    /// Updates open diff state when `[diff]` settings change, keeping any per-page menu overrides.
    pub(super) fn apply_diff_settings(&mut self, cx: &mut Context<Self>) {
        let cfg = diff_look::current(cx);
        let on_lines = self.is_on_lines();
        let Some(state) = &mut self.files else { return };
        let mut reload = false;
        let mut rearrange = false;
        if state.quiet_override.is_none() && state.quiet != cfg.hide_whitespace && !on_lines && !state.news {
            state.quiet = cfg.hide_whitespace;
            reload = true;
        }
        if state.split_override.is_none() {
            let next_split = diff_look::is_split(cfg.view, state.last_width);
            if state.split != next_split {
                state.split = next_split;
                rearrange = true;
            }
        }
        if state.tree_override.is_none() && state.show_tree != cfg.file_tree {
            state.show_tree = cfg.file_tree;
            state.list.remeasure();
        }
        if state.show_notes != cfg.check_marks {
            state.show_notes = cfg.check_marks;
            rearrange = true;
        }
        if state.collapse_generated != cfg.collapse_generated {
            state.collapse_generated = cfg.collapse_generated;
            rearrange = true;
        }
        if state.tab_width != cfg.tab_width {
            state.tab_width = cfg.tab_width;
            state.queue.clear();
            state.files.iter_mut().for_each(|f| (f.colors, f.asked) = (None, false));
            state.list.remeasure();
        }
        if reload {
            self.load_files(cx);
        } else if rearrange {
            self.arrange_files(cx);
        } else {
            state.list.remeasure();
        }
    }

    /// Whether a comment on lines is being written. Then the lines have to stay.
    fn is_on_lines(&self) -> bool {
        matches!(&self.writing, Some(Writing { on: Target::Lines(_), .. }))
    }

    fn set_quiet(&mut self, quiet: bool, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.files {
            state.quiet_override = Some(quiet);
            state.quiet = quiet;
            self.load_files(cx);
        }
    }

    /// The files that pass the filter, and the tree of them.
    fn choose_files(&mut self) {
        let Some(state) = &mut self.files else { return };
        let viewed: Vec<bool> = state.files.iter().map(|f| self.model.viewed.contains(&f.info.filename)).collect();
        state.viewed = viewed.iter().filter(|v| **v).count();
        let mut hidden_renamed = 0usize;
        let mut order = Vec::with_capacity(state.files.len());
        for (f, file) in state.files.iter().enumerate() {
            let without_renamed = state.filter.passes_without_renamed(file, viewed[f]);
            if without_renamed && state.filter.hide_renamed && file.info.status == "renamed" {
                hidden_renamed += 1;
            } else if without_renamed {
                order.push(f);
            }
        }
        state.hidden_renamed = hidden_renamed;
        if state.order.as_ref() != Some(&order) {
            state.tree = Rc::new(tree(order.iter().map(|&f| (f, state.files[f].info.filename.as_str()))));
            state.order = Some(order);
        }
    }

    pub(super) fn arrange_files(&mut self, cx: &mut Context<Self>) {
        self.choose_files();
        let Some(state) = &self.files else { return };
        let writing = match &self.writing {
            Some(Writing { on: Target::Lines(lines), .. }) => Some(*lines),
            _ => None,
        };
        let (head, all) = (self.shown_head(), state.span == Span::All);
        // Between commits only what was written there shows. Otherwise all of it: nothing goes out unseen.
        let end = state.span.end(head);
        let with_drafts = |draft: &Draft| end == head || draft.commit == end;
        let behind = head != self.model.sha();
        let places: HashMap<u64, Option<(bool, u32)>> = self
            .model
            .threads
            .iter()
            .map(|t| {
                let known = state.places.get(&t.root).copied().filter(|_| behind);
                let first = || t.first_line.filter(|_| t.first_commit == end).map(|line| (t.old_side, line));
                let place = if behind { known.unwrap_or_else(first) } else { state.span.place(head, t) };
                (t.root, place)
            })
            .collect();
        let mut on_file: HashMap<&str, OnFile> = HashMap::new();
        for (t, thread) in self.model.threads.iter().enumerate() {
            on_file.entry(&thread.path).or_default().0.push(t);
        }
        for (d, draft) in state.drafts.iter().enumerate().filter(|(_, draft)| with_drafts(draft)) {
            on_file.entry(&draft.at.path).or_default().1.push(d);
        }
        // Replies stand in their threads.
        for (i, pending) in self.model.pending.iter().enumerate().filter(|(i, _)| self.is_apart(*i)) {
            if end == head || pending.commit == end {
                on_file.entry(&pending.path).or_default().2.push(i);
            }
        }
        let place_of = |i: usize| {
            let pending = &self.model.pending[i];
            let line = match pending.commit == end {
                true => pending.first_line,
                // GitHub tells the line in the newest commit.
                false => pending.line.filter(|_| end == self.model.sha()),
            };
            // The old side is another commit when only some of them show.
            line.filter(|_| !pending.old_side || all).map(|line| (pending.old_side, line))
        };
        let pending_rows = |i: usize| self.pending_rows(i).into_iter().map(FileRow::Thread);
        let mut comments = vec![0; state.files.len()];
        let mut rows = if state.files.is_empty() { vec![] } else { vec![FileRow::Top] };
        let order = state.order.as_deref().unwrap_or_default();
        if order.is_empty() && !state.files.is_empty() {
            rows.push(FileRow::Nothing);
        }
        for (f, file) in state.files.iter().enumerate() {
            let path = &file.info.filename;
            let (threads, drafts, pending) = on_file.remove(path.as_str()).unwrap_or_default();
            // A thread that has no place in these commits belongs to others, except where all of them show.
            let threads: Vec<_> = threads
                .into_iter()
                .map(|t| (t, places[&self.model.threads[t].root]))
                .filter(|(_, place)| all || place.is_some())
                .collect();
            let posts = |t: usize| {
                let thread = &self.model.threads[t];
                thread.posts.len() + self.pending_replies(thread.root).count()
            };
            comments[f] = threads.iter().map(|(t, _)| posts(*t)).sum::<usize>() + drafts.len() + pending.len();
            // Both lists go in the same order.
            if order.binary_search(&f).is_err() {
                continue;
            }
            rows.push(FileRow::Head(f));
            if writing.is_some_and(|w| w.whole && w.file == f) {
                rows.push(FileRow::Write);
            }
            if state.is_folded(path, &self.model.viewed) {
                rows.push(FileRow::End(f));
                continue;
            }
            let (whole, mut pending_left): (Vec<_>, Vec<_>) =
                pending.into_iter().partition(|&i| self.model.pending[i].whole);
            rows.extend(whole.into_iter().flat_map(pending_rows));
            if !file.packages.is_empty() {
                rows.push(FileRow::Packages(f));
            }
            if state.collapse_generated
                && file.dull.is_some()
                && !file.diff.rows.is_empty()
                && !state.opened.contains(path)
            {
                rows.push(FileRow::Closed(f));
                rows.extend(pending_left.into_iter().flat_map(pending_rows));
                rows.push(FileRow::End(f));
                continue;
            }
            let rich = state.is_rich(f);
            if rich {
                rows.extend((0..state.rich_rows(f)).map(|n| FileRow::Rich(f, n)));
            } else if file.diff.rows.is_empty() {
                rows.push(FileRow::Message(f));
            }
            let notes = state.notes.get(path).filter(|_| state.show_notes).map_or(&[][..], |n| n);
            let mut left_over = threads.clone();
            let mut drafts_left = drafts.clone();
            // What hangs under a row of the diff.
            let mut below = |rows: &mut Vec<FileRow>, row: usize| {
                let line = &file.diff.rows[row];
                let here = |old_side: bool, at: u32| {
                    let number = if old_side { line.old } else { line.new };
                    let side = if old_side { line.kind != RowKind::Added } else { line.kind != RowKind::Removed };
                    number == Some(at) && side
                };
                if writing.is_some_and(|w| !w.whole && w.file == f && w.from.max(w.to) == row) {
                    rows.push(FileRow::Write);
                }
                left_over.retain(|&(t, place)| {
                    let found = place.is_some_and(|(old_side, line)| here(old_side, line));
                    if found {
                        rows.extend(self.thread_rows(t, false).into_iter().map(FileRow::Thread));
                    }
                    !found
                });
                for (n, note) in notes.iter().enumerate() {
                    if here(false, note.end_line as u32) {
                        rows.push(FileRow::Note(f, n));
                    }
                }
                drafts_left.retain(|&d| {
                    let Draft { commit, at } = &state.drafts[d];
                    // The same number is another line in another commit.
                    let found = commit == end && here(at.side == "LEFT", at.line);
                    if found {
                        rows.push(FileRow::Draft(d));
                    }
                    !found
                });
                pending_left.retain(|&i| {
                    let found = place_of(i).is_some_and(|(old_side, line)| here(old_side, line));
                    if found {
                        rows.extend(pending_rows(i));
                    }
                    !found
                });
            };
            if rich {
                // Comments are about lines, which don't show. They follow below.
            } else if state.split {
                for (n, (left, right)) in file.pairs.iter().enumerate() {
                    rows.push(FileRow::Pair(f, n));
                    left.iter().for_each(|&l| below(&mut rows, l as usize));
                    right.iter().filter(|r| *left != Some(**r)).for_each(|&r| below(&mut rows, r as usize));
                }
            } else {
                for row in 0..file.diff.rows.len() {
                    rows.push(FileRow::Line(f, row));
                    below(&mut rows, row);
                }
            }
            let more = match file.length {
                Some(length) => file.diff.end() <= length,
                None => !file.whole && !file.diff.reaches_end(),
            };
            if more && !rich && !file.stuck && !file.diff.rows.is_empty() && can_widen(&file.info.status) {
                rows.push(FileRow::More(f));
            }
            // Their lines are gone, or don't show without the changes in whitespace.
            for (t, _) in left_over {
                rows.extend(self.thread_rows(t, true).into_iter().map(FileRow::Thread));
            }
            rows.extend(pending_left.into_iter().flat_map(pending_rows));
            rows.extend(drafts_left.into_iter().map(FileRow::Draft));
            rows.push(FileRow::End(f));
        }
        // Their files don't change any more.
        let (mut homeless, mut pending_left) = (vec![], vec![]);
        for (_, drafts, pending) in on_file.into_values() {
            homeless.extend(drafts);
            pending_left.extend(pending);
        }
        homeless.sort_unstable();
        pending_left.sort_unstable();
        if state.loaded && !(homeless.is_empty() && pending_left.is_empty()) {
            if rows.is_empty() {
                rows.push(FileRow::Top);
            }
            rows.extend(pending_left.into_iter().flat_map(pending_rows));
            rows.extend(homeless.into_iter().map(FileRow::Draft));
        }
        if all && state.files.len() >= MOST_FILES {
            rows.push(FileRow::Cut);
        }
        let Some(state) = &mut self.files else { return };
        let same = state.rows.iter().zip(&rows).take_while(|(a, b)| a == b).count();
        let max = state.rows.len().min(rows.len()) - same;
        let tail = state.rows.iter().rev().zip(rows.iter().rev()).take(max).take_while(|(a, b)| a == b).count();
        let top = state.list.logical_scroll_top();
        let prev_file = state.file_at(top.item_ix);
        let roots: Vec<u64> = self.model.threads.iter().map(|t| t.root).collect();
        let before = std::mem::replace(&mut state.roots, roots);
        let thread = |t: usize| state.roots.iter().position(|root| before.get(t) == Some(root));
        let changed = same..state.rows.len() - tail;
        let kept = still_at(&state.rows, &rows, changed, top.item_ix, |row| recount(row, thread));
        state.list.splice(same..state.rows.len() - tail, rows.len() - tail - same);
        if let Some(prev) = prev_file
            && state.order.as_ref().is_some_and(|o| !o.contains(&prev))
        {
            let order = state.order.as_deref().unwrap_or_default();
            let fallback =
                order.iter().copied().find(|&f| f > prev).or_else(|| order.iter().copied().rev().find(|&f| f < prev));
            let target = fallback.and_then(|f| rows.iter().position(|r| *r == FileRow::Head(f))).unwrap_or(0);
            state.list.scroll_to(ListOffset { item_ix: target, offset_in_item: px(0.) });
        } else if let Some((item_ix, exact)) = kept {
            let offset_in_item = if exact { top.offset_in_item } else { px(0.) };
            state.list.scroll_to(ListOffset { item_ix, offset_in_item });
        }
        state.list.remeasure();
        (state.rows, state.comments, state.places) = (rows, comments, places);
        cx.notify();
    }

    pub(super) fn files_list(&self) -> Option<&ListState> {
        self.files.as_ref().map(|state| &state.list)
    }

    pub(super) fn remeasure_files(&self) {
        if let Some(state) = &self.files {
            state.list.remeasure();
        }
    }

    fn set_viewed(&mut self, file: usize, cx: &mut Context<Self>) {
        let Some(state) = &mut self.files else { return };
        let path = state.files[file].info.filename.clone();
        let Some(pull) = self.model.extra.pull_request.as_ref().map(|p| p.id.clone()) else { return };
        // Folding follows from viewing again.
        state.folded.remove(&path);
        let viewed = !self.model.viewed.contains(&path);
        self.act(Edit::Viewed { pull, path, viewed }, cx);
    }

    fn fold_file(&mut self, file: usize, cx: &mut Context<Self>) {
        let Some(state) = &mut self.files else { return };
        let path = state.files[file].info.filename.clone();
        let folded = state.is_folded(&path, &self.model.viewed);
        state.folded.insert(path, !folded);
        self.arrange_files(cx);
    }

    fn go_to_file(&mut self, file: usize, cx: &mut Context<Self>) {
        let Some(state) = &mut self.files else { return };
        state.visited = None;
        if let Some(row) = state.rows.iter().position(|r| *r == FileRow::Head(file)) {
            state.list.scroll_to(ListOffset { item_ix: row, offset_in_item: px(0.) });
            cx.notify();
        }
    }

    fn next_unviewed(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &self.files else { return };
        let top = state.list.logical_scroll_top().item_ix;
        let order = state.order.as_deref().unwrap_or_default();
        let start = if top == 0 { 0 } else { state.file_at(top).map_or(0, |at| order.partition_point(|&f| f <= at)) };
        if let Some(&file) = order[start..]
            .iter()
            .chain(&order[..start])
            .find(|&&i| !self.model.viewed.contains(&state.files[i].info.filename))
        {
            self.go_to_file(file, cx);
        }
    }

    pub(super) fn step_file(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(state) = &self.files else { return };
        let top = state.list.logical_scroll_top();
        let Some(at) = state.file_at(top.item_ix) else { return };
        let inside = state.rows.get(top.item_ix) != Some(&FileRow::Head(at)) || top.offset_in_item > px(1.);
        let to = match (forward, inside) {
            _ if top.item_ix == 0 => at,
            (false, true) => at,
            _ => {
                let order = state.order.as_deref().unwrap_or_default();
                let place = order.partition_point(|f| *f < at);
                let place = if forward { place + 1 } else { place.saturating_sub(1) };
                order.get(place).copied().unwrap_or(at)
            }
        };
        self.go_to_file(to, cx);
    }

    fn open_closed(&mut self, file: usize, cx: &mut Context<Self>) {
        let Some(state) = &mut self.files else { return };
        state.opened.insert(state.files[file].info.filename.clone());
        self.arrange_files(cx);
    }

    /// Goes to the next conversation, or the one before.
    pub(super) fn step_conversation(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(state) = self.files.as_ref().filter(|_| self.tab == super::Tab::Files) else { return };
        let is_one = |r: &FileRow| match r {
            FileRow::Thread(Row::Head(At::Pending(i))) => self.is_apart(*i),
            r => matches!(r, FileRow::Thread(Row::ThreadHead(_)) | FileRow::Draft(_)),
        };
        let mut found = (0..state.rows.len()).filter(|&row| is_one(&state.rows[row]));
        let visited = state.visited.and_then(|v| state.rows.iter().position(|r| *r == v));
        let at = visited.unwrap_or(state.list.logical_scroll_top().item_ix);
        let next = match forward {
            true => found.find(|&row| row > at || visited.is_none() && row == at),
            false => found.take_while(|&row| row < at).last(),
        };
        if let Some(row) = next {
            self.show_conversation(row, cx);
        }
    }

    fn show_conversation(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(state) = &mut self.files else { return };
        // A few lines of the code before it show too, but nothing of another file.
        let lines = state.rows[..row].iter().rev().take(4);
        let lines = lines.take_while(|r| matches!(r, FileRow::Line(..) | FileRow::Pair(..))).count();
        state.list.scroll_to(ListOffset { item_ix: row - lines, offset_in_item: px(0.) });
        if lines < 4 {
            // The name of the file stays over the top.
            state.list.scroll_by(-px(HEAD));
        }
        state.visited = Some(state.rows[row]);
        cx.notify();
    }

    pub(super) fn view_current(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &self.files else { return };
        if let Some(file) = state.file_at(state.list.logical_scroll_top().item_ix) {
            self.set_viewed(file, cx);
        }
    }

    /// Shows a thread at its place in the diff.
    pub(super) fn go_to_line(&mut self, thread: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.set_tab(super::Tab::Files, window, cx);
        let path = self.model.threads[thread].path.clone();
        if let Some(head) = self.files.as_ref().and_then(|s| s.files.iter().position(|f| f.info.filename == path)) {
            self.reveal_file_for_thread(head, cx);
        }
        let Some(state) = &self.files else { return };
        let row = state.rows.iter().position(|r| *r == FileRow::Thread(Row::ThreadHead(thread)));
        let head = state.files.iter().position(|f| f.info.filename == path);
        match (row, head) {
            (Some(row), _) => self.show_conversation(row, cx),
            (None, Some(head)) => self.go_to_file(head, cx),
            _ => {}
        }
    }

    pub(super) fn files_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.palette().id;
        let cfg = diff_look::current(cx);
        let total = f32::from(window.viewport_size().width);
        let mut need_arrange = false;
        let Some(state) = &mut self.files else { return div().into_any_element() };
        let show_tree = state.show_tree && total >= 900.;
        let width = total - if show_tree { TREE } else { 0. } - f32::from(gutter(window)) * 2.;
        state.last_width = width;
        if state.split_override.is_none() {
            let next_split = diff_look::is_split(cfg.view, width);
            if state.split != next_split {
                state.split = next_split;
                need_arrange = true;
            }
        }
        if state.tree_override.is_none() && state.show_tree != cfg.file_tree {
            state.show_tree = cfg.file_tree;
            state.list.remeasure();
        }
        if state.tab_width != cfg.tab_width {
            state.tab_width = cfg.tab_width;
            state.queue.clear();
            state.files.iter_mut().for_each(|f| (f.colors, f.asked) = (None, false));
            state.list.remeasure();
        }
        if state.theme != theme {
            state.theme = theme;
            state.queue.clear();
            state.files.iter_mut().for_each(|f| (f.colors, f.asked) = (None, false));
            let end = self.shown_commit();
            if let Some(state) = &mut self.files {
                state.forget_rich(&end, true);
            }
            need_arrange = true;
        }
        if need_arrange {
            self.arrange_files(cx);
        }
        let Some(state) = &self.files else { return div().into_any_element() };
        if !state.loaded {
            return self.nothing_yet(cx);
        }
        let show_tree = state.show_tree && total >= 900.;
        let width = total - if show_tree { TREE } else { 0. } - f32::from(gutter(window)) * 2.;
        let top = state.list.logical_scroll_top();
        let current = state.file_at(top.item_ix);
        // The name of a file stays in view while its lines scroll past.
        let head_visible =
            matches!(state.rows.get(top.item_ix), Some(FileRow::Head(_))) && top.offset_in_item < px(16.);
        let ending = matches!(state.rows.get(top.item_ix), Some(FileRow::End(_) | FileRow::Top));
        let stuck = current.filter(|_| !head_visible && !ending);
        let (list_state, tree) = (state.list.clone(), state.tree.clone());
        let p = cx.palette();
        let view = cx.entity();
        let list = list(list_state.clone(), move |index, window, cx| {
            view.update(cx, |this, cx| this.file_row(index, width, window, cx))
        })
        .size_full();
        let view = cx.entity();
        let between: TextBetween = Rc::new(move |from, to, cx| view.read(cx).files_text(from, to, cx));
        let list = keep_selection("files", between, list);
        let stuck = stuck.map(|f| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .px(gutter(window))
                .bg(color(p.bg_default))
                .child(self.file_head(f, true, cx).rounded(px(0.)))
        });
        let form = self.files.as_ref().and_then(|s| s.review.as_ref());
        let form = form.map(|form| deferred(self.review_form(form, cx)).with_priority(1));
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, window, cx| this.finish_pick(window, cx)))
            .on_scroll(cx.listener(|this, _, _, _| {
                if let Some(state) = &mut this.files {
                    state.visited = None;
                }
            }))
            .child(
                div()
                    .absolute()
                    .top(BAR + self.strip_height())
                    .bottom_0()
                    .left(px(if show_tree { TREE } else { 0. }))
                    .right_0()
                    .overflow_hidden()
                    .child(list)
                    .children(stuck)
                    .child(div().absolute().inset_0().child(Scrollbar::vertical(&list_state))),
            )
            // These move up with the page's top, over the list, and stay at its end.
            .when(show_tree, |d| d.child(self.file_tree(tree, current, window, cx)))
            .child(self.files_bar(window, cx))
            .children(self.push_strip(window, cx))
            .children(form)
            .into_any_element()
    }

    /// The rows of one thread, here and in the conversation.
    pub(super) fn thread_rows(&self, t: usize, with_code: bool) -> Vec<Row> {
        let thread = &self.model.threads[t];
        let mut rows = vec![Row::ThreadHead(t)];
        if !self.shows_posts(t) {
            return rows;
        }
        rows.extend(with_code.then_some(Row::Hunk(t)));
        for (n, post) in thread.posts.iter().enumerate() {
            rows.extend(self.post_rows(At::Reply(t, n), post));
        }
        rows.extend(self.pending_replies(thread.root).flat_map(|i| self.pending_rows(i)));
        rows.push(Row::ThreadFoot(t));
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn file(name: &str) -> File {
        let info = PullFile { filename: name.into(), ..Default::default() };
        let diff = Arc::new(FileDiff::parse("".into()));
        File { info, ..File::new(diff.clone(), diff) }
    }
}
