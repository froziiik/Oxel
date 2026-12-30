//! Git's memory of how conflicts were solved: offered at a conflict, listed and forgotten under "This Mac".

use super::{BusyOp, LocalPage, util::ago_unix};
use crate::bits::{hstack, strong, vstack};
use git::{Remembered, Repo};
use gpui_kit::{prelude::*, *};
use ui::{ActiveLook, Button, ButtonVariant, Disableable, Octicon, WindowExt, color, octicon};

/// Conflicts that the list shows at once.
const MOST_ROWS: usize = 50;
/// Lines of what git filled in.
const MOST_LINES: usize = 2000;

/// What the memory has to do with the conflicted file on screen.
pub(super) struct Memory {
    pub on: bool,
    /// Git filled this file in: the lines of a diff against our side.
    pub filled: Option<String>,
}

impl Memory {
    pub(super) fn read(repo: &Repo, path: &str) -> Option<Self> {
        let on = repo.remembers_conflicts().ok()?;
        let filled = repo.solved_from_memory().ok()?.iter().any(|p| p == path);
        Some(Self {
            on,
            filled: filled.then(|| {
                repo.filled_in(path)
                    .unwrap_or_else(|_| "Git couldn’t compare this file. Open it to check the solution.".into())
            }),
        })
    }
}

pub(super) struct Known {
    on: bool,
    list: Vec<Remembered>,
}

impl Known {
    pub(super) fn read(repo: &Repo) -> git::Result<Self> {
        Ok(Self { on: repo.remembers_conflicts()?, list: repo.remembered_conflicts()? })
    }
}

/// The first line of a side that isn't empty, to tell conflicts apart.
fn name_of(conflict: &str) -> String {
    let inside = conflict.lines().skip_while(|l| !l.starts_with("<<<<<<<"));
    let line = inside
        .filter(|l| !["<<<<<<<", "|||||||", "=======", ">>>>>>>"].iter().any(|m| l.starts_with(m)))
        .map(str::trim)
        .find(|l| !l.is_empty());
    line.unwrap_or("A conflict without text").to_owned()
}

impl LocalPage {
    fn set_memory(&mut self, on: bool, cx: &mut Context<Self>) {
        self.run_mutation_then(
            BusyOp::Here,
            false,
            move |repo| repo.remember_conflicts(on),
            move |this, done, _| {
                if let (Ok(()), Some(memory)) = (done, &mut this.conflicts.memory) {
                    memory.on = on;
                }
                false
            },
            cx,
        );
    }

    /// Above a conflict: the offer to remember it, or that git has filled it in.
    pub(super) fn memory_bar(&self, path: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = cx.palette();
        let memory = self.conflicts.memory.as_ref()?;
        let busy = self.busy.is_some();
        let bar = |icon, bg: u32, border: u32, fg: u32| {
            hstack(8.)
                .px(px(16.))
                .py(px(8.))
                .bg(color(bg))
                .border_b_1()
                .border_color(color(border))
                .text_size(px(12.))
                .child(octicon(icon, fg))
        };
        if memory.filled.is_some() {
            let path = path.to_owned();
            return Some(
                bar(Octicon::History, p.bg_attention_muted, p.border_attention_muted, p.fg_attention)
                    .child(div().flex_1().min_w_0().child(
                        "Git filled in how you solved this conflict before. Look at it, then mark it as resolved.",
                    ))
                    .child(
                        Button::new("memory-forget")
                            .small()
                            .label("Forget this and solve again")
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let path = path.clone();
                                this.run_mutation(BusyOp::Resolve, false, move |repo| repo.forget_solution(&path), cx);
                            })),
                    )
                    .into_any_element(),
            );
        }
        if memory.on {
            return None;
        }
        Some(
            bar(Octicon::History, p.bg_muted, p.border_muted, p.fg_muted)
                .child(div().flex_1().min_w_0().text_color(color(p.fg_muted)).child(
                    "If the same conflict comes again in this clone, git can fill in your solution for you to check.",
                ))
                .child(
                    Button::new("memory-on")
                        .small()
                        .label("Remember solutions")
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.set_memory(true, cx))),
                )
                .into_any_element(),
        )
    }

    /// What git filled in, as a diff against our side.
    pub(super) fn filled_in(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let p = cx.palette();
        let diff = self.conflicts.memory.as_ref()?.filled.as_ref()?;
        let mut lines = vstack(0.).font_family(cx.look().code_font.clone()).text_size(cx.look().code_size);
        for line in diff.lines().take(MOST_LINES) {
            let (fg, bg) = match line.as_bytes().first() {
                Some(b'+') => (p.fg_default, Some(p.bg_success_muted)),
                Some(b'-') => (p.fg_default, Some(p.bg_danger_muted)),
                Some(b'@') => (p.fg_muted, Some(p.bg_muted)),
                _ => (p.fg_default, None),
            };
            lines = lines.child(
                div()
                    .px(px(16.))
                    .whitespace_nowrap()
                    .text_color(color(fg))
                    .when_some(bg, |d, bg| d.bg(color(bg)))
                    .child(line.to_owned()),
            );
        }
        let more = diff.lines().count().saturating_sub(MOST_LINES);
        if more > 0 {
            lines = lines.child(div().px(px(16.)).child(format!("{more} more lines. Open the file to see them.")));
        }
        Some(
            ui::guards_horizontal_scroll(div().id("filled-in").flex_1().min_h_0().overflow_scroll().py(px(12.)).child(
                if diff.is_empty() {
                    div().px(px(16.)).child("The file is the same as our side.").into_any_element()
                } else {
                    lines.into_any_element()
                },
            ))
            .into_any_element(),
        )
    }

    /// The part of "This Mac".
    pub(super) fn memory_rows(&self, known: &Known, busy: bool, cx: &Context<Self>) -> Div {
        let p = cx.palette();
        let muted = |text: String| div().text_size(px(12.)).text_color(color(p.fg_muted)).child(text);
        let on = known.on;
        let count = known.list.len();
        let head = hstack(8.)
            .child(strong("Conflicts that were solved"))
            .child(
                Button::new("memory-switch")
                    .small()
                    .label(if on { "Stop remembering" } else { "Remember solutions" })
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_memory(!on, cx))),
            )
            .when(count > 0, |d| {
                let ids: Vec<String> = known.list.iter().map(|r| r.id.clone()).collect();
                d.child(
                    Button::new("memory-clear")
                        .small()
                        .label("Forget all…")
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| this.ask_forget(ids.clone(), window, cx))),
                )
            });
        let words = match (on, count) {
            (true, 0) => "Git remembers them from now on. None so far.",
            (true, _) => "If one of these comes again, git fills in the solution, and you check it.",
            (false, 0) => "Git can remember how you solve a conflict, and fill it in when the same one comes again.",
            (false, _) => "Switched off. What git knows from before stays until you forget it.",
        };
        let mut rows = vstack(4.).child(head).child(muted(words.into()));
        for (i, one) in known.list.iter().take(MOST_ROWS).enumerate() {
            let (look, id) = (one.clone(), one.id.clone());
            let state = if one.solution.is_some() { "solved" } else { "not solved" };
            rows = rows.child(
                hstack(8.)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(cx.look().code_font.clone())
                            .text_size(px(12.))
                            .child(name_of(&one.conflict)),
                    )
                    .child(muted(format!("{state} {}", ago_unix(one.time))))
                    .child(
                        Button::new(("memory-look", i))
                            .small()
                            .label("Look")
                            .on_click(cx.listener(move |_, _, window, cx| Self::show_remembered(&look, window, cx))),
                    )
                    .child(Button::new(("memory-drop", i)).small().label("Forget…").disabled(busy).on_click(
                        cx.listener(move |this, _, window, cx| this.ask_forget(vec![id.clone()], window, cx)),
                    )),
            );
        }
        rows.when(count > MOST_ROWS, |d| d.child(muted(format!("And {} more.", count - MOST_ROWS))))
    }

    fn show_remembered(one: &Remembered, window: &mut Window, cx: &mut Context<Self>) {
        let (conflict, solution) = (one.conflict.clone(), one.solution.clone());
        window.open_dialog(cx, move |dialog, _, cx| {
            let p = cx.palette();
            let code = |id: &'static str, text: String| {
                ui::guards_horizontal_scroll(
                    div()
                        .id(id)
                        .max_h(px(220.))
                        .overflow_scroll()
                        .p(px(8.))
                        .rounded(px(6.))
                        .bg(color(p.bg_muted))
                        .font_family(cx.look().code_font.clone())
                        .text_size(px(12.))
                        .child(text),
                )
            };
            let solved = match &solution {
                Some(text) if text.trim().is_empty() => {
                    div().child("Nothing: the lines were left out.").into_any_element()
                }
                Some(text) => code("memory-solution", text.clone()).into_any_element(),
                None => div().child("It was never solved.").into_any_element(),
            };
            dialog.title("A conflict that git remembers").w(px(640.)).child(
                vstack(8.)
                    .child(strong("The conflict"))
                    .child(code("memory-conflict", conflict.clone()))
                    .child(strong("How it was solved"))
                    .child(solved),
            )
        });
    }

    fn ask_forget(&mut self, ids: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        let title = match ids.len() {
            1 => "Forget this solution?".to_owned(),
            n => format!("Forget {n} solutions?"),
        };
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, ids) = (view.clone(), ids.clone());
            dialog
                .title(title.clone())
                .description(
                    "If the conflict comes again, you solve it yourself. This can’t be undone. Commits don’t change.",
                )
                .show_cancel(true)
                .ok_text("Forget")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    let ids = ids.clone();
                    let _ = view.update(cx, |this, cx| {
                        this.run_mutation(BusyOp::Here, false, move |repo| repo.forget_conflicts(&ids), cx);
                    });
                    true
                })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn a_conflict_is_named_after_its_first_line() {
        assert_eq!(name_of("a\n<<<<<<<\n\n  let x = 1;\n=======\ny\n>>>>>>>\n"), "let x = 1;");
        assert_eq!(name_of("<<<<<<<\n=======\ntheirs\n>>>>>>>\n"), "theirs");
        assert_eq!(name_of(""), "A conflict without text");
    }
}
