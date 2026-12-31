//! What this clone takes on the disk, tidying it up, and commits that nothing names any more.

use super::{BusyOp, LocalPage, util::ago_unix};
use crate::{
    bits::{grouped, hstack, one_line, strong, vstack},
    code::format_bytes,
};
use git::{LostCommit, Space, Stop, Upkeep};
use gpui_kit::{prelude::*, *};
use ui::{ActiveLook, Button, Disableable, WindowExt, color};

/// More would hardly be read, and the newest come first.
const MOST_LOST: usize = 50;

#[derive(Default)]
pub(super) struct Tidying {
    doing: &'static str,
    stop: Stop,
    /// Before the last tidying.
    before: Option<u64>,
    lost: Option<Vec<LostCommit>>,
}

fn space_words(space: &Space, before: Option<u64>) -> String {
    let mut words = format!("The history takes {}: ", format_bytes(space.bytes));
    words += &match (space.packs, space.loose) {
        (0, loose) => format!("{} loose objects", grouped(loose)),
        (packs, loose) => {
            let packs = if packs == 1 { "1 pack".into() } else { format!("{} packs", grouped(packs)) };
            format!("{packs} and {} loose objects", grouped(loose))
        }
    };
    if space.leftovers > 0 {
        words += &format!(
            ", {} {} left over from something that was interrupted",
            grouped(space.leftovers),
            if space.leftovers == 1 { "file" } else { "files" }
        );
    }
    words.push('.');
    if let Some(before) = before.filter(|&b| b != space.bytes) {
        words += &format!(" Before tidying up it was {}.", format_bytes(before));
    }
    if space.lfs_objects > 0 {
        let count = if space.lfs_objects == 1 {
            "1 object".to_owned()
        } else {
            format!("{} objects", grouped(space.lfs_objects))
        };
        words += &format!(" Git LFS cache: {} ({count}).", format_bytes(space.lfs_bytes));
    }
    words
}

impl LocalPage {
    fn tidy_up(&mut self, how: Upkeep, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let stop = Stop::default();
        self.tidying.stop = stop.clone();
        self.tidying.doing = "Tidying up…";
        // Some of them may be gone after this.
        self.tidying.lost = None;
        self.tidying.before = self.here.data.as_ref().map(|d| d.space.bytes);
        self.run_mutation(BusyOp::Upkeep, false, move |repo| repo.tidy_up(how, &stop).map(drop), cx);
    }

    fn ask_full_tidy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            dialog
                .title("Pack everything anew?")
                .description(
                    "In a big clone this takes minutes. Commits and files that nothing has led to for two weeks go for \
                     good: no branch, tag, stash, Undo or recent position. If you miss a commit, look for lost commits \
                     first.",
                )
                .show_cancel(true)
                .ok_text("Clean up")
                .on_ok(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| this.tidy_up(Upkeep::Full, cx));
                    true
                })
        });
    }

    pub(super) fn find_lost(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let stop = Stop::default();
        self.tidying.stop = stop.clone();
        self.tidying.doing = "Looking through the whole history…";
        self.look_first(
            BusyOp::Upkeep,
            move |repo| repo.lost_commits(MOST_LOST, &stop),
            |found, window, cx| {
                cx.defer_in(window, move |this, _, cx| {
                    if found.is_some() {
                        this.tidying.lost = found;
                    }
                    cx.notify();
                });
            },
            window,
            cx,
        );
    }

    pub(super) fn stop_tidying(&self, cx: &Context<Self>) -> Div {
        let asked = self.tidying.stop.is_asked();
        hstack(8.).child(if asked { "Stopping…" } else { self.tidying.doing }).child(
            Button::new("stop-tidying").small().label("Stop").disabled(asked).on_click(cx.listener(
                |this, _, _, cx| {
                    this.tidying.stop.stop();
                    cx.notify();
                },
            )),
        )
    }

    pub(super) fn tidy_rows(&self, space: &Space, busy: bool, cx: &Context<Self>) -> Div {
        let rows = vstack(8.)
            .child(strong(ui::mac!("Space on this Mac")))
            .child(space_words(space, self.tidying.before))
            .child(if self.busy == Some(BusyOp::Upkeep) {
                self.stop_tidying(cx)
            } else {
                hstack(8.)
                    .flex_wrap()
                    .child(
                        Button::new("tidy-quick")
                            .small()
                            .label("Tidy up")
                            .tooltip("Packs loose objects, which makes git faster. Nothing is thrown away.")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.tidy_up(Upkeep::Quick, cx))),
                    )
                    .child(
                        Button::new("tidy-full")
                            .small()
                            .label("Pack everything anew…")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| this.ask_full_tidy(window, cx))),
                    )
                    .child(
                        Button::new("find-lost")
                            .small()
                            .label("Look for lost commits")
                            .tooltip("Commits that no branch, tag, stash or recent position leads to")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| this.find_lost(window, cx))),
                    )
                    .when(space.lfs_objects > 0, |d| {
                        d.child(
                            Button::new("manage-lfs")
                                .small()
                                .label("Manage Git LFS")
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| this.open_lfs_tab(window, cx))),
                        )
                    })
            });
        rows.children(self.lost_rows(busy, cx))
    }

    /// What the last search found, once there was one.
    pub(super) fn lost_rows(&self, busy: bool, cx: &Context<Self>) -> Option<Div> {
        let p = cx.palette();
        let muted = |text: String| div().text_size(px(12.)).text_color(color(p.fg_muted)).child(text);
        // Those that are back by now aren't lost.
        let back =
            |oid: &String| self.branches.iter().any(|b| b.oid == *oid) || self.stashes.iter().any(|s| s.oid == *oid);
        let lost: Vec<_> = self.tidying.lost.as_ref()?.iter().filter(|c| !back(&c.oid)).cloned().collect();
        let rows = vstack(8.);
        if lost.is_empty() {
            return Some(rows.child(muted("No commit and no stash is lost.".into())));
        }
        let about = "Lost commits and closed stashes, the newest first. A commit also brings back those before it.";
        Some(rows.child(muted(about.into())).children(lost.into_iter().enumerate().map(|(i, commit)| {
            let kind = if commit.stash { "Closed stash" } else { &commit.author };
            let short = &commit.oid[..commit.oid.len().min(7)];
            hstack(8.)
                .child(
                    vstack(2.)
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(one_line(&commit.subject)))
                        .child(muted(format!("{short} · {kind} · {}", ago_unix(commit.time)))),
                )
                .child(
                    Button::new(("bring-back-lost", i))
                        .small()
                        .label(if commit.stash { "Back to stashes" } else { "Bring back…" })
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| match commit.stash {
                            true => this.reopen_stash(&commit, cx),
                            false => {
                                let title = "Bring this commit back on a branch";
                                this.ask_branch_at(commit.oid.clone(), title, window, cx)
                            }
                        })),
                )
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::space_words;
    use git::Space;

    #[test]
    fn the_space_in_words() {
        let mut space = Space { loose: 1200, bytes: 2_000_000, ..Space::default() };
        assert!(space_words(&space, None).ends_with(": 1,200 loose objects."));
        space.packs = 1;
        space.leftovers = 3;
        let words = space_words(&space, Some(5_000_000));
        assert!(words.contains("1 pack and 1,200 loose objects, 3 files left over"), "{words}");
        assert!(words.contains("Before tidying up it was"), "{words}");
        assert!(!space_words(&space, Some(2_000_000)).contains("Before"));
    }
}
