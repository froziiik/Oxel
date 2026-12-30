//! What others know about the changes: marks of checks, packages of lock files, errors in CODEOWNERS.

use gpui_kit::{prelude::*, *};
use render::diff::RowKind;
use ui::{ActiveLook, Octicon, Tooltip, color, octicon};

use crate::{
    bits::{hstack, tag, vstack},
    hub,
    thread::ThreadPage,
};

/// A list of packages longer than this is cut.
const MOST_PACKAGES: usize = 50;

impl ThreadPage {
    pub(super) fn set_show_notes(&mut self, show: bool, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.files {
            state.show_notes = show;
        }
        hub(cx).clone().update(cx, |hub, cx| hub.set(&["diff", "check_marks"], show, cx));
        self.arrange_files(cx);
    }

    /// The box under a line that a check marked.
    pub(super) fn check_mark(&self, f: usize, n: usize, cx: &App) -> AnyElement {
        let p = cx.palette();
        let state = self.files.as_ref().expect("drawing files");
        let note = state.notes.get(&state.files[f].info.filename).and_then(|notes| notes.get(n));
        let Some(note) = note else { return div().into_any_element() };
        let (icon, tint, border, name) = match note.annotation_level.as_str() {
            "failure" => (Octicon::XCircleFill, p.fg_danger, p.border_danger_muted, "Failure"),
            "warning" => (Octicon::Alert, p.fg_attention, p.border_attention_muted, "Warning"),
            _ => (Octicon::Info, p.fg_muted, p.border_default, "Notice"),
        };
        let title = if note.title.is_empty() { name.to_string() } else { note.title.clone() };
        let lines = match note.start_line == note.end_line {
            true => format!("Line {}", note.end_line),
            false => format!("Lines {} to {}", note.start_line, note.end_line),
        };
        let details = (!note.raw_details.is_empty())
            .then(|| div().font_family(cx.look().code_font.clone()).text_size(px(12.)).child(note.raw_details.clone()));
        let card = vstack(4.)
            .max_w(px(760.))
            .p(px(12.))
            .rounded(px(6.))
            .border_1()
            .border_color(color(border))
            .bg(color(p.bg_default))
            .child(
                hstack(8.)
                    .child(octicon(icon, tint))
                    .child(div().min_w_0().font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(lines)),
            )
            .child(note.message.clone())
            .children(details);
        self.hanging(cx).child(card).into_any_element()
    }

    /// The packages that a lock file adds, removes or changes.
    pub(super) fn packages(&self, f: usize, cx: &App) -> AnyElement {
        let p = cx.palette();
        let packages = &self.files.as_ref().expect("drawing files").files[f].packages;
        let row = |package: &github::changes::Dependency| {
            let (word, tint, versions) = match (&package.old, &package.new) {
                (Some(old), Some(new)) => ("Changed", p.fg_attention, format!("{old} → {new}")),
                (None, Some(new)) => ("Added", p.fg_success, new.clone()),
                (old, _) => ("Removed", p.fg_danger, old.clone().unwrap_or_default()),
            };
            let holes = package.holes.iter().map(|hole| {
                hstack(8.)
                    .pl(px(16.))
                    .child(octicon(Octicon::Alert, p.fg_danger))
                    .child(tag(hole.severity.clone(), p.fg_danger, p.border_danger_muted))
                    .child(div().min_w_0().child(hole.advisory_summary.clone()))
            });
            vstack(4.)
                .child(
                    hstack(8.)
                        .child(tag(word, tint, p.border_default))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(package.name.clone()))
                        .child(versions)
                        .child(
                            div()
                                .text_color(color(p.fg_muted))
                                .child(package.license.clone().unwrap_or("Unknown license".into())),
                        ),
                )
                .children(holes)
        };
        let more = packages.len().saturating_sub(MOST_PACKAGES);
        self.hanging(cx)
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(packages.iter().take(MOST_PACKAGES).map(row))
            .children((more > 0).then(|| div().text_color(color(p.fg_muted)).child(format!("and {more} more"))))
            .into_any_element()
    }

    /// A line for files that aren't what they look like.
    pub(super) fn what_it_is(&self, f: usize, cx: &App) -> Option<Div> {
        let p = cx.palette();
        let state = self.files.as_ref()?;
        let file = &state.files[f];
        if state.is_folded(&file.info.filename, &self.model.viewed) || file.sent.rows.len() > 12 {
            return None;
        }
        let rows = 0..file.sent.rows.len();
        let find = |kind: RowKind, start: &str| {
            let mut lines = rows.clone().filter(|&r| file.sent.rows[r].kind == kind).map(|r| file.sent.line(r));
            lines.find_map(|line| line.strip_prefix(start)).map(str::to_string)
        };
        let short = |sha: Option<String>| sha.map_or("nothing".into(), |s| s.chars().take(7).collect::<String>());
        let (old, new) = (find(RowKind::Removed, "Subproject commit "), find(RowKind::Added, "Subproject commit "));
        let text = if old.is_some() || new.is_some() {
            format!("Submodule, from {} to {}", short(old), short(new))
        } else if rows.clone().any(|r| file.sent.line(r).starts_with("version https://git-lfs.github.com/spec/")) {
            let size = |kind| find(kind, "size ").and_then(|s| s.parse::<u64>().ok());
            match (size(RowKind::Removed), size(RowKind::Added)) {
                (Some(old), Some(new)) => format!("Stored with Git LFS, {old} bytes before and {new} now"),
                _ => "Stored with Git LFS. These lines only point to it".into(),
            }
        } else {
            return None;
        };
        let line = div().px(px(16.)).py(px(6.)).border_l_1().border_r_1().border_color(color(p.border_default));
        Some(line.text_size(px(12.)).text_color(color(p.fg_muted)).child(text))
    }

    /// Says that GitHub can't read some lines of `CODEOWNERS`.
    pub(super) fn owner_errors(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let errors = &self.files.as_ref()?.owner_errors;
        let first = errors.first()?;
        let place = format!("{}, line {}: {}", first.path, first.line, first.kind);
        let text = match errors.len() {
            1 => place,
            n => format!("{place}, and {} more", n - 1),
        };
        Some(
            div()
                .id("owner-errors")
                .flex_none()
                .child(octicon(Octicon::Alert, cx.palette().fg_attention))
                .tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx)),
        )
    }
}
