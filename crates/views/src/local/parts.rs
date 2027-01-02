//! Parts of a changed file: words of a line, halves of a hunk, only spaces, and files that git treats differently.

use std::collections::HashSet;

use git::{Kind, Pick, Piece, WordPair, split_hunk, whitespace_rows, with_words, word_pair};
use gpui_kit::{prelude::*, *};
use render::diff::{FileDiff, RowKind};
use ui::{
    ActiveLook, Button, ButtonVariants, Checkbox, Disableable, DropdownMenu, Octicon, PopupMenu, WindowExt, color,
    menu_item,
};

use super::{
    BusyOp, LocalPage,
    changes::{LinePicker, raw_line_index},
    gone::Gone,
};
use crate::bits::{hstack, vstack};

/// The line of the patch that each row of the diff is, for all rows at once.
fn raw_rows(diff: &FileDiff) -> Vec<usize> {
    let bytes = diff.text.as_bytes();
    let (mut at, mut lines) = (0, 0);
    let mut line_of = |row: &render::diff::Row| {
        let start = (row.text.start as usize).min(bytes.len());
        lines += bytes[at.min(start)..start].iter().filter(|b| **b == b'\n').count();
        at = start;
        lines
    };
    diff.rows.iter().map(&mut line_of).collect()
}

/// Rows of the diff whose line replaced another or was replaced.
pub(super) fn rows_with_words(diff: &FileDiff, patch: &str) -> HashSet<usize> {
    let changed: HashSet<usize> = git::changed_lines(patch).into_iter().collect();
    raw_rows(diff).into_iter().enumerate().filter(|(_, raw)| changed.contains(raw)).map(|(row, _)| row).collect()
}

/// Whether unchanged lines lie between the changes of a hunk.
pub(super) fn can_split(diff: &FileDiff, hunk_row: usize) -> bool {
    let mut seen = (false, false);
    for row in LinePicker::hunk_body(diff, hunk_row) {
        match diff.rows[row].kind {
            RowKind::Added | RowKind::Removed if seen.1 => return true,
            RowKind::Added | RowKind::Removed => seen.0 = true,
            RowKind::Context => seen.1 = seen.0,
            _ => {}
        }
    }
    false
}

/// A change of a word, for its checkbox.
fn change_words(old: &str, new: &str) -> String {
    let shown = |text: &str| match text.trim().is_empty() {
        true => text.replace(' ', "␣").replace('\t', "⇥").replace('\r', "carriage return"),
        false => text.to_string(),
    };
    match (old.is_empty(), new.is_empty()) {
        (true, _) => format!("Add  {}", shown(new)),
        (_, true) => format!("Remove  {}", shown(old)),
        _ => format!("{}  →  {}", shown(old), shown(new)),
    }
}

impl LocalPage {
    pub(super) fn split_hunk(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(diff) = &self.changes.diff else { return };
        let cut = raw_line_index(diff, row).and_then(|raw| split_hunk(&self.changes.diff_patch, raw));
        if let Some(cut) = cut {
            self.changes.cut = Some((self.changes.whole_patch.clone(), cut));
            self.reload_selected_diff(cx);
        }
    }

    /// Picks the lines that only change spaces, or all others.
    fn pick_spaces(&mut self, only: bool, cx: &mut Context<Self>) {
        let Some(diff) = self.changes.diff.clone() else { return };
        let spaces: HashSet<usize> = whitespace_rows(&self.changes.diff_patch).into_iter().collect();
        self.changes.picker.clear();
        self.changes.picker.selected = (raw_rows(&diff).into_iter().enumerate())
            .filter(|(row, raw)| LinePicker::is_pickable(&diff, *row) && spaces.contains(raw) == only)
            .map(|(row, _)| row)
            .collect();
        if self.changes.picker.selected.is_empty() {
            let words = if only { "No line changes only spaces." } else { "Every line changes only spaces." };
            self.set_plain_error(words.into(), cx);
        }
        cx.notify();
    }

    pub(super) fn ask_words(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, staged, false)) = self.changes.selected.clone() else { return };
        let Some(diff) = &self.changes.diff else { return };
        let patch = self.changes.diff_patch.clone();
        let Some(pair) = raw_line_index(diff, row).and_then(|raw| word_pair(&patch, raw)) else { return };
        let changes = pair.pieces.iter().filter(|p| matches!(p, Piece::Changed { .. })).count();
        let page = cx.weak_entity();
        let form = cx.new(|_| Words { page, path, staged, patch, pair, picked: vec![false; changes] });
        window.open_dialog(cx, move |dialog, _, _| dialog.title("Choose words").w(px(640.)).child(form.clone()));
    }

    pub(super) fn discard_pick(&mut self, path: String, patch: String, pick: Pick, cx: &mut Context<Self>) {
        self.changes.picker.clear();
        self.take_away(BusyOp::Discard, move |repo| repo.discard_pick(&path, &patch, &pick).map(Gone::Changes), cx);
    }

    /// What else can be done with a changed file.
    pub(super) fn file_items(
        menu: PopupMenu,
        page: &WeakEntity<Self>,
        path: &str,
        kind: Kind,
        staged: bool,
        partly_staged: bool,
    ) -> PopupMenu {
        let item = |label: &'static str, go: fn(&mut Self, String, &mut Window, &mut Context<Self>)| {
            let (page, path) = (page.clone(), path.to_string());
            menu_item(label, None).on_click(move |_, window, cx| {
                let _ = page.update(cx, |this, cx| {
                    if this.busy.is_none() {
                        go(this, path.clone(), window, cx);
                    }
                });
            })
        };
        let track_lfs = |menu: PopupMenu| {
            menu.item(item("Track with Git LFS", |this, path, _, cx| this.track_file_with_lfs(path, cx)))
        };
        match kind {
            Kind::Untracked => track_lfs(menu.item(item("Track without staging", |this, path, _, cx| {
                this.run_mutation(BusyOp::Stage, false, move |repo| repo.intend_to_add(&[&path]), cx)
            }))),
            Kind::Added if !staged => track_lfs(menu.item(item("Stop tracking", |this, path, _, cx| {
                this.run_mutation(BusyOp::Stage, false, move |repo| repo.unstage(&[&path]), cx)
            }))),
            Kind::Modified if !staged && !partly_staged => {
                track_lfs(menu.item(item("Assume unchanged…", |_, path, window, cx| ask_assume(path, window, cx))))
            }
            Kind::Modified if !staged => track_lfs(menu),
            _ => menu,
        }
    }

    pub(super) fn has_items(kind: Kind, staged: bool, _partly_staged: bool) -> bool {
        !staged && matches!(kind, Kind::Untracked | Kind::Added | Kind::Modified)
    }

    pub(super) fn diff_menu(
        &self,
        path: &str,
        kind: Kind,
        staged: bool,
        partly: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (page, path) = (cx.weak_entity(), path.to_string());
        Button::new("diff-more")
            .small()
            .ghost()
            .icon(Octicon::KebabHorizontal)
            .accessibility_label("More for this file")
            .disabled(self.busy.is_some())
            .dropdown_menu(move |menu, _, _| {
                let pick = |label: &'static str, only: bool| {
                    let page = page.clone();
                    menu_item(label, None).on_click(move |_, _, cx| {
                        let _ = page.update(cx, |this, cx| this.pick_spaces(only, cx));
                    })
                };
                let menu = menu
                    .item(pick("Select lines that only change spaces", true))
                    .item(pick("Select all other lines", false));
                Self::file_items(menu, &page, &path, kind, staged, partly)
            })
            .into_any_element()
    }

    pub(super) fn render_assumed(&self, cx: &mut Context<Self>) -> Option<Div> {
        let words = match self.assumed.len() {
            0 => return None,
            1 => "1 file is assumed unchanged".to_string(),
            n => format!("{n} files are assumed unchanged"),
        };
        let show =
            Button::new("show-assumed").xsmall().ghost().label("Show…").on_click(cx.listener(|_, _, window, cx| {
                let page = cx.entity();
                let form = cx.new(|cx| {
                    cx.observe(&page, |_, _, cx| cx.notify()).detach();
                    Assumed { page: page.downgrade() }
                });
                window.open_dialog(cx, move |dialog, _, _| {
                    dialog.title("Assumed unchanged").w(px(560.)).child(form.clone())
                });
            }));
        let row = hstack(6.)
            .px(px(16.))
            .py(px(6.))
            .text_size(px(12.))
            .text_color(color(cx.palette().fg_muted))
            .child(div().flex_1().child(words))
            .child(show);
        Some(row)
    }
}

fn ask_assume(path: String, window: &mut Window, cx: &mut Context<LocalPage>) {
    let page = cx.weak_entity();
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (page, path) = (page.clone(), path.clone());
        dialog
            .title(format!("Assume {path} is unchanged?"))
            .description(
                "Git stops looking at this file, so its changes don't show and aren't committed. They stay on this \
                 Mac only. Switching branches or pulling can still stop at them or replace them, and snapshots don't \
                 hold them. You can bring the file back below the list of changes.",
            )
            .show_cancel(true)
            .ok_text("Assume unchanged")
            .on_ok(move |_, _, cx| {
                let path = path.clone();
                let _ = page.update(cx, |this, cx| {
                    this.run_mutation(BusyOp::Stage, false, move |repo| repo.assume_unchanged(&[&path], true), cx)
                });
                true
            })
    });
}

struct Assumed {
    page: WeakEntity<LocalPage>,
}

impl Render for Assumed {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let (files, busy) = self
            .page
            .upgrade()
            .map(|page| (page.read(cx).assumed.clone(), page.read(cx).busy.is_some()))
            .unwrap_or_default();
        let mut rows = vstack(6.).id("assumed-files").max_h(px(300.)).overflow_y_scroll();
        if files.is_empty() {
            rows = rows.child("Git looks at every file again.");
        }
        for (i, path) in files.into_iter().enumerate() {
            let page = self.page.clone();
            let label = path.clone();
            let again =
                Button::new(("look-again", i)).small().label("Look again").disabled(busy).on_click(move |_, _, cx| {
                    let path = path.clone();
                    let _ = page.update(cx, |this, cx| {
                        let run = move |repo: &git::Repo| repo.assume_unchanged(&[&path], false);
                        this.run_mutation(BusyOp::Stage, false, run, cx)
                    });
                });
            rows = rows.child(hstack(8.).child(div().flex_1().min_w_0().truncate().child(label)).child(again));
        }
        vstack(12.)
            .child(div().text_color(color(p.fg_muted)).child("Git doesn't look for changes in these files."))
            .child(rows)
    }
}

/// Which changes of one line to stage, unstage or discard.
struct Words {
    page: WeakEntity<LocalPage>,
    path: String,
    staged: bool,
    patch: String,
    pair: WordPair,
    picked: Vec<bool>,
}

impl Words {
    fn pick(&self) -> Pick {
        Pick::words(self.pair.added_row, self.picked.iter().enumerate().filter(|(_, on)| **on).map(|(i, _)| i))
    }

    fn go(&self, discard: bool, window: &mut Window, cx: &mut App) {
        let (path, patch, pick, staged) = (self.path.clone(), self.patch.clone(), self.pick(), self.staged);
        let _ = self.page.update(cx, |page, cx| {
            if page.busy.is_some() {
                return;
            }
            if discard {
                page.discard_pick(path, patch, pick, cx);
            } else {
                page.changes.picker.clear();
                page.run_mutation(BusyOp::Stage, false, move |repo| repo.stage_pick(&path, &patch, &pick, staged), cx);
            }
            window.close_dialog(cx);
        });
    }
}

impl Render for Words {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let font = cx.look().code_font.clone();
        let none = !self.picked.contains(&true);
        let changes = self.pair.pieces.iter().filter_map(|piece| match piece {
            Piece::Changed { old, new } => Some(change_words(old, new)),
            Piece::Same(_) => None,
        });
        let mut rows = vstack(6.).id("words").max_h(px(260.)).overflow_y_scroll().font_family(font.clone());
        for (i, label) in changes.enumerate() {
            rows = rows.child(Checkbox::new(("word", i)).label(label).checked(self.picked[i]).on_change(cx.listener(
                move |this, on: &bool, _, cx| {
                    this.picked[i] = *on;
                    cx.notify();
                },
            )));
        }
        // Unstaging takes the chosen words back out of what is staged.
        let line = |back: bool| with_words(&self.pair.pieces, |i| self.picked[i] != back).replace('\t', "    ");
        let preview = |words: &'static str, line: String| {
            vstack(4.).child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(words)).child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(color(p.bg_muted))
                    .font_family(font.clone())
                    .text_size(px(12.))
                    .child(line.trim_end().to_string()),
            )
        };
        let discard = (!self.staged).then(|| {
            Button::new("discard-words")
                .danger()
                .label("Discard")
                .disabled(none)
                .on_click(cx.listener(|this, _, window, cx| this.go(true, window, cx)))
        });
        vstack(12.)
            .child(rows)
            .child(preview("Staged after this", line(self.staged)))
            .children((!self.staged && !none).then(|| preview("In the file, if you discard", line(true))))
            .child(
                hstack(8.)
                    .justify_end()
                    .child(Button::new("cancel").label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                    .children(discard)
                    .child(
                        Button::new("stage-words")
                            .primary()
                            .label(if self.staged { "Unstage" } else { "Stage" })
                            .disabled(none)
                            .on_click(cx.listener(|this, _, window, cx| this.go(false, window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{can_split, change_words, raw_rows, rows_with_words};
    use render::diff::FileDiff;

    const PATCH: &str = "--- a/f\n+++ b/f\n@@ -1,4 +1,4 @@\n-let a = 1;\n+let b = 1;\n same\n-gone\n end\n+x\n\\ No newline at end of file\n";

    #[test]
    fn rows_know_their_line_of_the_patch() {
        let diff = FileDiff::parse(PATCH.into());
        let raw = raw_rows(&diff);
        let each: Vec<usize> = (0..diff.rows.len()).filter_map(|r| super::raw_line_index(&diff, r)).collect();
        assert_eq!(raw, each);
        let mut words: Vec<usize> = rows_with_words(&diff, PATCH).into_iter().map(|r| raw[r]).collect();
        words.sort_unstable();
        assert_eq!(words, [3, 4]);
    }

    #[test]
    fn only_hunks_with_lines_between_can_be_split() {
        assert!(can_split(&FileDiff::parse(PATCH.into()), 0));
        let one = "@@ -1,3 +1,3 @@\n a\n-b\n+c\n d\n";
        assert!(!can_split(&FileDiff::parse(one.into()), 0));
    }

    #[test]
    fn changes_of_spaces_can_be_seen() {
        assert_eq!(change_words("total", "sum"), "total  →  sum");
        assert_eq!(change_words("", "  "), "Add  ␣␣");
        assert_eq!(change_words("\r", ""), "Remove  carriage return");
    }
}
