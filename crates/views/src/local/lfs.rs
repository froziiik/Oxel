//! Local Git LFS view: tracked patterns, LFS files (downloaded vs pointer), local cache pruning, and remote locks.

use std::ops::Range;

use git::{LfsFile, LfsLock, LfsPrunePreview, LfsStatus, Repo, Stop};
use gpui_kit::{prelude::*, *};
use render::diff::{FileDiff, RowKind};
use ui::{
    ActiveLook, Button, ButtonVariant, ButtonVariants, Checkbox, Disableable, DropdownMenu, Input, InputEvent,
    InputState, Octicon, Scrollbar, Spinner, WindowExt, color, menu_item, octicon,
};

use super::{
    BusyOp, LocalPage, LocalTab,
    refs::RefsSubTab,
    remotes::counted,
    util::{describe_git_error, next_question},
};
use crate::{
    bits::{counter, hstack, tag, vstack},
    code::format_bytes,
};

const FILE_ROW_HEIGHT: f32 = 44.;

pub(super) struct LfsState {
    /// Fast offline hint from `.gitattributes` / `.git/lfs/objects`.
    pub(super) hint: bool,
    pub(super) status: Option<LfsStatus>,
    pub(super) error: Option<String>,
    reading: Option<Task<()>>,
    seq: u64,
    stop: Stop,
    locks: Option<Vec<LfsLock>>,
    locks_loading: bool,
    locks_seq: u64,
    locks_task: Option<Task<()>>,
    filter: Entity<InputState>,
    files_scroll: UniformListScrollHandle,
    notice_dismissed: bool,
}

impl LfsState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<LocalPage>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter LFS files…"));
        cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            hint: false,
            status: None,
            error: None,
            reading: None,
            seq: 0,
            stop: Stop::default(),
            locks: None,
            locks_loading: false,
            locks_seq: 0,
            locks_task: None,
            filter,
            files_scroll: UniformListScrollHandle::new(),
            notice_dismissed: false,
        }
    }
}

/// Human-readable summary of an LFS pointer diff shown above local changes.
pub(super) fn lfs_diff_note(diff: &FileDiff) -> Option<String> {
    if diff.rows.is_empty() || diff.rows.len() > 24 {
        return None;
    }
    let rows = 0..diff.rows.len();
    if !rows.clone().any(|r| diff.line(r).starts_with("version https://git-lfs.github.com/spec/")) {
        return None;
    }
    let size = |kind: RowKind| {
        rows.clone()
            .filter(|&r| diff.rows[r].kind == kind)
            .find_map(|r| diff.line(r).strip_prefix("size ")?.trim().parse::<u64>().ok())
    };
    let text = match (size(RowKind::Removed), size(RowKind::Added)) {
        (Some(old), Some(new)) => {
            format!(
                "Stored with Git LFS ({} before, {} now). These lines only point to it.",
                format_bytes(old),
                format_bytes(new)
            )
        }
        (None, Some(new)) => format!("Stored with Git LFS ({}). These lines only point to it.", format_bytes(new)),
        (Some(old), None) => {
            format!("Stored with Git LFS ({} removed). These lines only point to it.", format_bytes(old))
        }
        (None, None) => "Stored with Git LFS. These lines only point to it.".into(),
    };
    Some(text)
}

fn status_summary(status: &LfsStatus) -> String {
    let mut parts = Vec::new();
    if let Some(ver) = &status.installed {
        parts.push(format!("Git LFS {ver}"));
    }
    if !status.files.is_empty() {
        parts.push(format!(
            "{} ({})",
            counted(status.files.len(), "file", "files"),
            format_bytes(status.total_bytes())
        ));
    }
    let missing = status.missing_count();
    if missing > 0 {
        parts.push(format!(
            "{} not downloaded ({})",
            counted(missing, "pointer", "pointers"),
            format_bytes(status.missing_bytes())
        ));
    }
    if status.cache_objects > 0 {
        parts.push(format!(
            "Cache: {} ({})",
            counted(status.cache_objects as usize, "object", "objects"),
            format_bytes(status.cache_bytes)
        ));
    }
    parts.join(" · ")
}

fn prune_description(preview: &LfsPrunePreview) -> String {
    let mut text = if preview.prunable_objects == 0 {
        "No old Git LFS objects can be pruned right now.".to_owned()
    } else if preview.prunable_bytes > 0 {
        format!(
            "{} ({}) will be removed from the local Git LFS cache. {} will stay.",
            counted(preview.prunable_objects as usize, "object", "objects"),
            format_bytes(preview.prunable_bytes),
            counted(preview.retained_objects as usize, "recent object", "recent objects")
        )
    } else {
        format!(
            "{} will be removed from the local Git LFS cache. {} will stay.",
            counted(preview.prunable_objects as usize, "object", "objects"),
            counted(preview.retained_objects as usize, "recent object", "recent objects")
        )
    };
    if !preview.summary.is_empty() {
        text.push_str("\n\n");
        text.push_str(&preview.summary);
    }
    text
}

impl LocalPage {
    pub(super) fn read_lfs(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else { return };
        self.lfs.error = None;
        let seq = next_question();
        self.lfs.seq = seq;
        let work = cx.background_spawn(async move { repo.lfs_status() });
        self.lfs.reading = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.lfs.seq != seq {
                    return;
                }
                match result {
                    Ok(status) => {
                        this.lfs.hint = status.uses_lfs();
                        this.lfs.status = Some(status);
                    }
                    Err(err) => {
                        this.lfs.error = Some(describe_git_error(&err).0);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn open_lfs_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = LocalTab::Branches;
        self.refs.sub = RefsSubTab::Lfs;
        self.read_lfs(cx);
        self.branch_picker_open = false;
        self.focus.clone().focus(window, cx);
        cx.notify();
    }

    fn new_lfs_stop(&mut self) -> Stop {
        let stop = Stop::default();
        if self.busy.is_none() {
            self.lfs.stop = stop.clone();
        }
        stop
    }

    fn stop_lfs_button(&self, cx: &Context<Self>) -> Option<Button> {
        if self.busy != Some(BusyOp::Lfs) {
            return None;
        }
        let asked = self.lfs.stop.is_asked();
        Some(Button::new("stop-lfs").small().label(if asked { "Stopping…" } else { "Stop" }).disabled(asked).on_click(
            cx.listener(|this, _, _, cx| {
                this.lfs.stop.stop();
                cx.notify();
            }),
        ))
    }

    fn lfs_install(&mut self, cx: &mut Context<Self>) {
        self.run_mutation(BusyOp::Lfs, false, Repo::lfs_install, cx);
    }

    fn lfs_pull(&mut self, include: Option<String>, cx: &mut Context<Self>) {
        let remote = (!self.remotes.is_empty()).then(|| self.default_remote());
        let stop = self.new_lfs_stop();
        self.run_progress_mutation(
            BusyOp::Lfs,
            false,
            move |repo, heard| repo.lfs_pull(remote.as_deref(), include.as_deref(), &stop, heard).map(drop),
            cx,
        );
    }

    fn lfs_fetch(&mut self, include: Option<String>, cx: &mut Context<Self>) {
        let remote = (!self.remotes.is_empty()).then(|| self.default_remote());
        let stop = self.new_lfs_stop();
        self.run_progress_mutation(
            BusyOp::Lfs,
            false,
            move |repo, heard| repo.lfs_fetch(remote.as_deref(), include.as_deref(), false, &stop, heard).map(drop),
            cx,
        );
    }

    fn lfs_checkout(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        let stop = self.new_lfs_stop();
        self.run_progress_mutation(
            BusyOp::Lfs,
            false,
            move |repo, heard| {
                let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
                repo.lfs_checkout(&refs, &stop, heard).map(drop)
            },
            cx,
        );
    }

    fn ask_lfs_prune(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.look_first(
            BusyOp::Lfs,
            Repo::lfs_prune_preview,
            |preview, window, cx| {
                let view = cx.weak_entity();
                let desc = prune_description(&preview);
                let has_work = preview.prunable_objects > 0;
                window.open_alert_dialog(cx, move |dialog, _, _| {
                    let view = view.clone();
                    let dialog = dialog
                        .title("Prune Git LFS cache?")
                        .description(desc.clone())
                        .show_cancel(true)
                        .ok_text(if has_work { "Prune cache" } else { "Run prune anyway" });
                    dialog.on_ok(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            let stop = this.new_lfs_stop();
                            this.run_progress_mutation(
                                BusyOp::Lfs,
                                false,
                                move |repo, heard| repo.lfs_prune(&stop, heard).map(drop),
                                cx,
                            );
                        });
                        true
                    })
                });
            },
            window,
            cx,
        );
    }

    fn ask_lfs_track(&mut self, initial: String, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.weak_entity();
        let form = cx.new(|cx| TrackLfsForm::new(page, initial, window, cx));
        window.open_dialog(cx, move |dialog, _, _| dialog.title("Track with Git LFS").w(px(480.)).child(form.clone()));
    }

    pub(super) fn track_file_with_lfs(&mut self, path: String, cx: &mut Context<Self>) {
        self.run_mutation(BusyOp::Lfs, false, move |repo| repo.lfs_track(&path, false), cx);
    }

    fn check_lfs_locks(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else { return };
        let remote = (!self.remotes.is_empty()).then(|| self.default_remote());
        let seq = next_question();
        self.lfs.locks_seq = seq;
        self.lfs.locks_loading = true;
        cx.notify();
        let work = cx.background_spawn(async move { repo.lfs_locks(remote.as_deref()) });
        self.lfs.locks_task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.lfs.locks_seq != seq {
                    return;
                }
                this.lfs.locks_loading = false;
                match result {
                    Ok(locks) => this.lfs.locks = Some(locks),
                    Err(err) => this.set_git_error(err, cx),
                }
                cx.notify();
            });
        }));
    }

    fn lfs_lock_file(&mut self, path: String, cx: &mut Context<Self>) {
        let remote = (!self.remotes.is_empty()).then(|| self.default_remote());
        self.run_mutation_then(
            BusyOp::Lfs,
            false,
            move |repo| repo.lfs_lock(&path, remote.as_deref()).map(drop),
            |this, res, cx| {
                if res.is_ok() {
                    this.check_lfs_locks(cx);
                }
                false
            },
            cx,
        );
    }

    fn lfs_unlock_file(&mut self, path: String, force: bool, cx: &mut Context<Self>) {
        let remote = (!self.remotes.is_empty()).then(|| self.default_remote());
        self.run_mutation_then(
            BusyOp::Lfs,
            false,
            move |repo| repo.lfs_unlock(&path, force, remote.as_deref()),
            |this, res, cx| {
                if res.is_ok() {
                    this.check_lfs_locks(cx);
                }
                false
            },
            cx,
        );
    }

    fn confirm_force_unlock(&mut self, path: String, owner: String, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        let by = if owner.is_empty() { "someone else".to_owned() } else { owner };
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, path) = (view.clone(), path.clone());
            dialog
                .title(format!("Force unlock {path}?"))
                .description(format!(
                    "This file is locked by {by}. Forcing the lock off may discard or conflict with their changes."
                ))
                .show_cancel(true)
                .ok_text("Force unlock")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    let path = path.clone();
                    let _ = view.update(cx, |this, cx| this.lfs_unlock_file(path, true, cx));
                    true
                })
        });
    }

    /// Subtle top banner when a clone uses LFS without `git-lfs` installed or configured yet.
    pub(super) fn render_lfs_notice(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.lfs.hint
            || self.lfs.notice_dismissed
            || (self.tab == LocalTab::Branches && self.refs.sub == RefsSubTab::Lfs)
        {
            return None;
        }
        let status = self.lfs.status.as_ref()?;
        if !status.uses_lfs() {
            return None;
        }
        let missing_cli = status.installed.is_none();
        let needs_setup = !missing_cli && !status.configured && !status.hooks_installed;
        if !missing_cli && !needs_setup {
            return None;
        }
        let p = cx.palette();
        let (bg, border, icon_fg, words) = if missing_cli {
            (
                p.bg_attention_muted,
                p.border_attention_muted,
                p.fg_attention,
                "This repository uses Git LFS, but git-lfs was not found in PATH.",
            )
        } else {
            (
                p.bg_accent_muted,
                p.border_accent_muted,
                p.fg_accent,
                "This repository uses Git LFS, which isn't set up in this clone yet.",
            )
        };
        let busy = self.busy.is_some();
        Some(
            hstack(8.)
                .px(px(16.))
                .py(px(6.))
                .bg(color(bg))
                .border_b_1()
                .border_color(color(border))
                .child(octicon(Octicon::Database, icon_fg))
                .child(div().flex_1().min_w_0().child(words))
                .when(needs_setup, |d| {
                    d.child(
                        Button::new("lfs-banner-install")
                            .small()
                            .label("Set up Git LFS")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.lfs_install(cx))),
                    )
                })
                .child(
                    Button::new("lfs-banner-open")
                        .small()
                        .label("Open Git LFS")
                        .on_click(cx.listener(|this, _, window, cx| this.open_lfs_tab(window, cx))),
                )
                .child(
                    Button::new("lfs-banner-dismiss")
                        .small()
                        .ghost()
                        .icon(Octicon::X)
                        .accessibility_label("Dismiss Git LFS notice")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.lfs.notice_dismissed = true;
                            cx.notify();
                        })),
                ),
        )
    }

    fn filtered_lfs_files<'a>(&'a self, status: &'a LfsStatus, cx: &App) -> Vec<&'a LfsFile> {
        let q = self.lfs.filter.read(cx).value().trim().to_lowercase();
        if q.is_empty() {
            return status.files.iter().collect();
        }
        let words: Vec<&str> = q.split_whitespace().collect();
        status
            .files
            .iter()
            .filter(|f| {
                let lower = f.path.to_lowercase();
                words.iter().all(|w| lower.contains(w))
            })
            .collect()
    }

    pub(super) fn render_lfs(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let busy = self.busy.is_some();

        let Some(status) = self.lfs.status.clone() else {
            let msg = self.lfs.error.as_deref().unwrap_or("Reading Git LFS status…");
            return hstack(8.)
                .p(px(20.))
                .when(self.lfs.error.is_none(), |d| d.child(Spinner::new()))
                .child(div().text_color(color(p.fg_muted)).child(msg.to_owned()))
                .into_any_element();
        };

        let installed = status.installed.is_some();
        let has_remote = !self.remotes.is_empty();
        let cached_pointers = status.cached_pointer_count();

        let head = hstack(8.)
            .flex_none()
            .flex_wrap()
            .px(px(16.))
            .py(px(10.))
            .border_b_1()
            .border_color(color(p.border_muted))
            .child(
                Button::new("lfs-track")
                    .primary()
                    .icon(Octicon::Plus)
                    .label("Track pattern…")
                    .disabled(busy || !installed)
                    .on_click(cx.listener(|this, _, window, cx| this.ask_lfs_track(String::new(), window, cx))),
            )
            .child(
                Button::new("lfs-pull")
                    .icon(Octicon::Download)
                    .label("Pull")
                    .tooltip("Download and check out Git LFS files from the remote")
                    .disabled(busy || !installed || !has_remote)
                    .on_click(cx.listener(|this, _, _, cx| this.lfs_pull(None, cx))),
            )
            .child(
                Button::new("lfs-fetch")
                    .label("Fetch")
                    .tooltip("Download Git LFS objects into the local cache without changing working-tree files")
                    .disabled(busy || !installed || !has_remote)
                    .on_click(cx.listener(|this, _, _, cx| this.lfs_fetch(None, cx))),
            )
            .when(cached_pointers > 0, |d| {
                d.child(
                    Button::new("lfs-checkout")
                        .label(format!("Checkout {cached_pointers}"))
                        .tooltip("Replace pointer files using objects already in the local cache")
                        .disabled(busy || !installed)
                        .on_click(cx.listener(|this, _, _, cx| this.lfs_checkout(Vec::new(), cx))),
                )
            })
            .child(
                Button::new("lfs-check-locks")
                    .icon(Octicon::Lock)
                    .label("Check locks")
                    .loading(self.lfs.locks_loading)
                    .disabled(busy || self.lfs.locks_loading || !installed || !has_remote)
                    .on_click(cx.listener(|this, _, _, cx| this.check_lfs_locks(cx))),
            )
            .child(
                Button::new("lfs-prune")
                    .icon(Octicon::Trash)
                    .label("Prune…")
                    .tooltip("Remove old unreferenced objects from the local Git LFS cache")
                    .disabled(busy || !installed || status.cache_objects == 0)
                    .on_click(cx.listener(|this, _, window, cx| this.ask_lfs_prune(window, cx))),
            )
            .child(div().flex_1())
            .children(self.stop_lfs_button(cx))
            .child(
                Button::new("lfs-refresh")
                    .small()
                    .ghost()
                    .icon(Octicon::Sync)
                    .accessibility_label("Refresh Git LFS")
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.read_lfs(cx))),
            );

        let setup_bar: Option<Div> = if !installed {
            Some(
                hstack(8.)
                    .flex_none()
                    .px(px(16.))
                    .py(px(8.))
                    .bg(color(p.bg_attention_muted))
                    .border_b_1()
                    .border_color(color(p.border_attention_muted))
                    .child(octicon(Octicon::Alert, p.fg_attention))
                    .child(div().flex_1().min_w_0().text_size(px(12.)).child(
                        "Git LFS (git-lfs) was not found in PATH. Install git-lfs to track, pull, prune, or lock \
                         files. Tracked patterns and pointers in this clone are still shown below.",
                    )),
            )
        } else if !status.configured || !status.hooks_installed {
            Some(
                hstack(8.)
                    .flex_none()
                    .px(px(16.))
                    .py(px(8.))
                    .bg(color(p.bg_accent_muted))
                    .border_b_1()
                    .border_color(color(p.border_accent_muted))
                    .child(octicon(Octicon::Database, p.fg_accent))
                    .child(div().flex_1().min_w_0().text_size(px(12.)).child(format!(
                        "Git LFS {} is installed, but its filters and hooks aren't set up in this clone yet.",
                        status.installed.as_deref().unwrap_or("")
                    )))
                    .child(
                        Button::new("lfs-install")
                            .small()
                            .primary()
                            .label("Set up in this clone")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.lfs_install(cx))),
                    ),
            )
        } else {
            let summary = status_summary(&status);
            (!summary.is_empty()).then(|| {
                hstack(8.)
                    .flex_none()
                    .px(px(16.))
                    .py(px(6.))
                    .bg(color(p.bg_muted))
                    .border_b_1()
                    .border_color(color(p.border_muted))
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .child(summary)
            })
        };

        let mut patterns_box = vstack(0.).flex_none().child(
            hstack(6.)
                .px(px(16.))
                .py(px(6.))
                .bg(color(p.bg_muted))
                .border_b_1()
                .border_color(color(p.border_muted))
                .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child("Tracked patterns"))
                .child(counter(status.patterns.len(), p)),
        );
        if status.patterns.is_empty() {
            patterns_box = patterns_box.child(
                div()
                    .px(px(16.))
                    .py(px(10.))
                    .border_b_1()
                    .border_color(color(p.border_muted))
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .child("No Git LFS patterns in .gitattributes yet."),
            );
        } else {
            let mut pat_list = vstack(0.).id("lfs-patterns-list").max_h(px(140.)).overflow_y_scroll();
            for (i, pat) in status.patterns.iter().enumerate() {
                let pattern = pat.pattern.clone();
                pat_list = pat_list.child(
                    hstack(8.)
                        .px(px(16.))
                        .py(px(6.))
                        .border_b_1()
                        .border_color(color(p.border_muted))
                        .child(
                            div()
                                .font_family(cx.look().code_font.clone())
                                .text_size(px(12.))
                                .child(pat.pattern.clone()),
                        )
                        .when(pat.source != ".gitattributes", |d| {
                            d.child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(pat.source.clone()))
                        })
                        .when(pat.lockable, |d| d.child(tag("Lockable", p.fg_accent, p.border_accent_muted)))
                        .child(div().flex_1())
                        .child(
                            Button::new(("lfs-untrack", i))
                                .xsmall()
                                .ghost()
                                .label("Untrack")
                                .disabled(busy || !installed)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let pattern = pattern.clone();
                                    this.run_mutation(BusyOp::Lfs, false, move |repo| repo.lfs_untrack(&pattern), cx);
                                })),
                        ),
                );
            }
            patterns_box = patterns_box.child(pat_list);
        }

        let locks_box = self.lfs.locks.as_ref().map(|locks| {
            let mut box_el = vstack(0.).flex_none().child(
                hstack(6.)
                    .px(px(16.))
                    .py(px(6.))
                    .bg(color(p.bg_muted))
                    .border_b_1()
                    .border_color(color(p.border_muted))
                    .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child("Remote locks"))
                    .child(counter(locks.len(), p)),
            );
            if locks.is_empty() {
                box_el = box_el.child(
                    div()
                        .px(px(16.))
                        .py(px(8.))
                        .border_b_1()
                        .border_color(color(p.border_muted))
                        .text_size(px(12.))
                        .text_color(color(p.fg_muted))
                        .child("No active Git LFS locks on the remote."),
                );
            } else {
                let mut list = vstack(0.).id("lfs-locks-list").max_h(px(140.)).overflow_y_scroll();
                for (i, lock) in locks.iter().enumerate() {
                    let path = lock.path.clone();
                    let owner = lock.owner.clone();
                    let ours = lock.ours;
                    list = list.child(
                        hstack(8.)
                            .px(px(16.))
                            .py(px(6.))
                            .border_b_1()
                            .border_color(color(p.border_muted))
                            .child(octicon(Octicon::Lock, if ours { p.fg_accent } else { p.fg_attention }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(cx.look().code_font.clone())
                                    .text_size(px(12.))
                                    .child(lock.path.clone()),
                            )
                            .when(!lock.owner.is_empty(), |d| {
                                d.child(
                                    div().text_size(px(12.)).text_color(color(p.fg_muted)).child(lock.owner.clone()),
                                )
                            })
                            .when(ours, |d| d.child(tag("Yours", p.fg_accent, p.border_accent_muted)))
                            .child(
                                Button::new(("lfs-unlock-row", i))
                                    .xsmall()
                                    .label(if ours { "Unlock" } else { "Force unlock…" })
                                    .disabled(busy || !installed)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if ours {
                                            this.lfs_unlock_file(path.clone(), false, cx);
                                        } else {
                                            this.confirm_force_unlock(path.clone(), owner.clone(), window, cx);
                                        }
                                    })),
                            ),
                    );
                }
                box_el = box_el.child(list);
            }
            box_el
        });

        let filtered_count = self.filtered_lfs_files(&status, cx).len();
        let files_head = hstack(8.)
            .flex_none()
            .px(px(16.))
            .py(px(6.))
            .bg(color(p.bg_muted))
            .border_b_1()
            .border_color(color(p.border_muted))
            .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child("Files"))
            .child(counter(filtered_count, p))
            .child(div().flex_1())
            .when(!status.files.is_empty(), |d| d.child(div().w(px(240.)).child(Input::new(&self.lfs.filter))));

        let files_body: AnyElement = if status.files.is_empty() {
            div()
                .flex_1()
                .p(px(24.))
                .text_center()
                .text_size(px(12.))
                .text_color(color(p.fg_muted))
                .child("No Git LFS files in the current commit.")
                .into_any_element()
        } else if filtered_count == 0 {
            div()
                .flex_1()
                .p(px(24.))
                .text_center()
                .text_size(px(12.))
                .text_color(color(p.fg_muted))
                .child("No Git LFS files match that filter.")
                .into_any_element()
        } else {
            let list_el = uniform_list(
                "lfs-files-list",
                filtered_count,
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    let Some(status) = this.lfs.status.as_ref() else { return Vec::new() };
                    let filtered: Vec<LfsFile> = this.filtered_lfs_files(status, cx).into_iter().cloned().collect();
                    range
                        .map(|i| match filtered.get(i) {
                            Some(file) => this.render_lfs_file_row(i, file, status.installed.is_some(), cx),
                            None => Empty.into_any_element(),
                        })
                        .collect()
                }),
            )
            .track_scroll(&self.lfs.files_scroll)
            .size_full();
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(list_el)
                .child(Scrollbar::vertical(&self.lfs.files_scroll))
                .into_any_element()
        };

        vstack(0.)
            .size_full()
            .child(head)
            .children(setup_bar)
            .child(patterns_box)
            .children(locks_box)
            .child(files_head)
            .child(files_body)
            .into_any_element()
    }

    fn render_lfs_file_row(&self, i: usize, file: &LfsFile, installed: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let busy = self.busy.is_some();
        let has_remote = !self.remotes.is_empty();
        let lock = self.lfs.locks.as_ref().and_then(|locks| locks.iter().find(|l| l.path == file.path)).cloned();

        let (state_label, state_fg, state_border) = if file.downloaded {
            ("Downloaded", p.fg_success, p.border_success_muted)
        } else if file.cached {
            ("Cached", p.fg_accent, p.border_accent_muted)
        } else {
            ("Pointer", p.fg_attention, p.border_attention_muted)
        };

        let path_action = file.path.clone();
        let path_menu = file.path.clone();
        let full_path = self.path.join(&file.path);
        let view = cx.weak_entity();
        let lock_for_menu = lock.clone();
        let cached = file.cached;

        hstack(10.)
            .id(("lfs-file-row", i))
            .role(Role::ListItem)
            .aria_label(format!("Git LFS file {}", file.path))
            .w_full()
            .h(px(FILE_ROW_HEIGHT))
            .px(px(16.))
            .border_b_1()
            .border_color(color(p.border_muted))
            .child(octicon(Octicon::FileBinary, p.fg_muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(cx.look().code_font.clone())
                    .text_size(px(12.))
                    .child(file.path.clone()),
            )
            .when(file.size > 0, |d| {
                d.child(
                    div().flex_none().text_size(px(12.)).text_color(color(p.fg_muted)).child(format_bytes(file.size)),
                )
            })
            .child(tag(state_label, state_fg, state_border))
            .children(lock.as_ref().map(|l| {
                let label = if l.ours {
                    "Locked by you".to_owned()
                } else if l.owner.is_empty() {
                    "Locked".to_owned()
                } else {
                    format!("Locked by {}", l.owner)
                };
                tag(label, if l.ours { p.fg_accent } else { p.fg_attention }, p.border_default)
            }))
            .when(!file.downloaded && file.cached && installed, |d| {
                let path = path_action.clone();
                d.child(
                    Button::new(("lfs-file-checkout", i))
                        .xsmall()
                        .label("Checkout")
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| this.lfs_checkout(vec![path.clone()], cx))),
                )
            })
            .when(!file.downloaded && !file.cached && installed && has_remote, |d| {
                let path = path_action.clone();
                d.child(
                    Button::new(("lfs-file-pull", i))
                        .xsmall()
                        .label("Download")
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| this.lfs_pull(Some(path.clone()), cx))),
                )
            })
            .child(
                Button::new(("lfs-file-menu", i))
                    .xsmall()
                    .ghost()
                    .icon(Octicon::KebabHorizontal)
                    .accessibility_label(format!("More actions for {}", file.path))
                    .disabled(busy)
                    .dropdown_menu(move |mut menu, _, _| {
                        if installed && has_remote {
                            let (v_pull, p_pull) = (view.clone(), path_menu.clone());
                            menu = menu.item(menu_item("Download", Octicon::Download).on_click(move |_, _, cx| {
                                let _ = v_pull.update(cx, |this, cx| this.lfs_pull(Some(p_pull.clone()), cx));
                            }));
                            if !cached {
                                let (v_fetch, p_fetch) = (view.clone(), path_menu.clone());
                                menu = menu.item(menu_item("Fetch to cache", Octicon::Database).on_click(
                                    move |_, _, cx| {
                                        let _ =
                                            v_fetch.update(cx, |this, cx| this.lfs_fetch(Some(p_fetch.clone()), cx));
                                    },
                                ));
                            }
                            match &lock_for_menu {
                                None => {
                                    let (v_lock, p_lock) = (view.clone(), path_menu.clone());
                                    menu =
                                        menu.item(menu_item("Lock file", Octicon::Lock).on_click(move |_, _, cx| {
                                            let _ =
                                                v_lock.update(cx, |this, cx| this.lfs_lock_file(p_lock.clone(), cx));
                                        }));
                                }
                                Some(l) if l.ours => {
                                    let (v_unlock, p_unlock) = (view.clone(), path_menu.clone());
                                    menu = menu.item(menu_item("Unlock file", Octicon::Unlock).on_click(
                                        move |_, _, cx| {
                                            let _ = v_unlock.update(cx, |this, cx| {
                                                this.lfs_unlock_file(p_unlock.clone(), false, cx)
                                            });
                                        },
                                    ));
                                }
                                Some(l) => {
                                    let (v_unlock, p_unlock, owner) =
                                        (view.clone(), path_menu.clone(), l.owner.clone());
                                    menu = menu.item(menu_item("Force unlock…", Octicon::Unlock).on_click(
                                        move |_, window, cx| {
                                            let _ = v_unlock.update(cx, |this, cx| {
                                                this.confirm_force_unlock(p_unlock.clone(), owner.clone(), window, cx);
                                            });
                                        },
                                    ));
                                }
                            }
                        }
                        let reveal = full_path.clone();
                        menu.item(menu_item(ui::mac!("Show in Finder"), Octicon::FileDirectory).on_click(
                            move |_, _, cx| {
                                cx.reveal_path(&reveal);
                            },
                        ))
                    }),
            )
            .into_any_element()
    }
}

struct TrackLfsForm {
    page: WeakEntity<LocalPage>,
    pattern: Entity<InputState>,
    lockable: bool,
    error: Option<String>,
}

impl TrackLfsForm {
    fn new(page: WeakEntity<LocalPage>, initial: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pattern = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("*.psd, assets/*.bin, or path/to/file");
            if !initial.is_empty() {
                input = input.default_value(initial);
            }
            input
        });
        pattern.update(cx, |i, cx| i.focus(window, cx));
        cx.subscribe_in(&pattern, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                if this.error.is_some() {
                    this.error = None;
                    cx.notify();
                }
            }
            InputEvent::PressEnter { .. } => this.submit(window, cx),
            _ => {}
        })
        .detach();
        Self { page, pattern, lockable: false, error: None }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.pattern.read(cx).value().trim().to_owned();
        if value.is_empty() {
            self.error = Some("Enter a pattern to track (for example *.psd).".into());
            cx.notify();
            return;
        }
        if value.starts_with('-') {
            self.error = Some("Pattern cannot start with '-'.".into());
            cx.notify();
            return;
        }
        let lockable = self.lockable;
        let _ = self.page.update(cx, |this, cx| {
            this.run_mutation(BusyOp::Lfs, false, move |repo| repo.lfs_track(&value, lockable), cx);
        });
        window.close_dialog(cx);
    }
}

impl Render for TrackLfsForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        vstack(12.)
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .child("Adds a filter=lfs rule to .gitattributes in this clone."),
            )
            .child(Input::new(&self.pattern))
            .child(
                Checkbox::new("lfs-track-lockable")
                    .label("Lockable (mark matching files read-only until locked)")
                    .checked(self.lockable)
                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                        this.lockable = *on;
                        cx.notify();
                    })),
            )
            .children(
                self.error
                    .as_ref()
                    .map(|msg| div().text_size(px(12.)).text_color(color(p.fg_danger)).child(msg.clone())),
            )
            .child(
                hstack(8.)
                    .justify_end()
                    .child(Button::new("lfs-track-cancel").label("Cancel").on_click(|_, w, cx| w.close_dialog(cx)))
                    .child(
                        Button::new("lfs-track-ok")
                            .primary()
                            .label("Track")
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn lfs_diff_note_describes_added_changed_and_removed_pointers() {
        let changed = FileDiff::parse(
            "diff --git a/m.bin b/m.bin\n--- a/m.bin\n+++ b/m.bin\n@@ -1,3 +1,3 @@\n \
             version https://git-lfs.github.com/spec/v1\n\
             -oid sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n\
             -size 1048576\n\
             +oid sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n\
             +size 2097152\n"
                .into(),
        );
        let note = lfs_diff_note(&changed).unwrap();
        assert!(note.contains("Stored with Git LFS"), "{note}");
        assert!(note.contains("before") && note.contains("now"), "{note}");

        let plain = FileDiff::parse("diff --git a/a.txt b/a.txt\n@@ -1 +1 @@\n-one\n+two\n".into());
        assert_eq!(lfs_diff_note(&plain), None);
    }

    #[test]
    fn status_summary_and_prune_description_format_counts_and_sizes() {
        let status = LfsStatus {
            installed: Some("3.5.1".into()),
            configured: true,
            hooks_installed: true,
            patterns: vec![],
            files: vec![
                LfsFile { path: "a.bin".into(), oid: "a".repeat(64), size: 1024, downloaded: true, cached: true },
                LfsFile { path: "b.bin".into(), oid: "b".repeat(64), size: 2048, downloaded: false, cached: false },
            ],
            cache_objects: 1,
            cache_bytes: 1024,
        };
        let line = status_summary(&status);
        assert!(line.contains("Git LFS 3.5.1"), "{line}");
        assert!(line.contains("2 files"), "{line}");
        assert!(line.contains("1 pointer not downloaded"), "{line}");
        assert!(line.contains("Cache: 1 object"), "{line}");

        let preview = LfsPrunePreview {
            prunable_objects: 3,
            prunable_bytes: 4096,
            retained_objects: 2,
            summary: "3 files would be pruned".into(),
        };
        let desc = prune_description(&preview);
        assert!(desc.contains("3 objects"), "{desc}");
        assert!(desc.contains("2 recent objects"), "{desc}");
    }

    #[gpui_kit::test]
    fn local_page_loads_and_renders_git_lfs_tab(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        crate::code::testing::install(dir.path(), cx);
        let repo_dir = dir.path().join("lfs-clone");
        std::fs::create_dir(&repo_dir).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(&repo_dir)
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@oxel.dev",
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "filter.lfs.process=",
                    "-c",
                    "filter.lfs.clean=",
                    "-c",
                    "filter.lfs.smudge=",
                    "-c",
                    "filter.lfs.required=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-qb", "main"]);
        for (k, v) in [
            ("filter.lfs.process", ""),
            ("filter.lfs.clean", ""),
            ("filter.lfs.smudge", ""),
            ("filter.lfs.required", "false"),
        ] {
            git(&["config", k, v]);
        }
        let oid = "a".repeat(64);
        let pointer = format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize 8192\n");
        std::fs::write(repo_dir.join(".gitattributes"), "*.bin filter=lfs diff=lfs merge=lfs -text\n").unwrap();
        std::fs::write(repo_dir.join("engine.bin"), &pointer).unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "initial"]);

        let window = cx.add_window(|window, cx| LocalPage::new(repo_dir.clone(), window, cx));
        crate::code::testing::until(cx, "LFS status to load", |cx| {
            window.update(cx, |page, _, _| page.repo.is_some() && page.lfs.status.is_some()).unwrap()
        });

        window
            .update(cx, |page, window, cx| {
                page.open_lfs_tab(window, cx);
                let status = page.lfs.status.as_ref().expect("lfs status loaded");
                assert!(status.uses_lfs());
                assert_eq!(status.patterns.len(), 1);
                assert_eq!(status.patterns[0].pattern, "*.bin");
                assert_eq!(status.files.len(), 1);
                assert_eq!(status.files[0].path, "engine.bin");
                assert_eq!(status.files[0].size, 8192);
                assert!(!status.files[0].downloaded);
                assert_eq!(page.filtered_lfs_files(status, cx).len(), 1);
                page.lfs.filter.update(cx, |input, cx| input.set_value("nomatch", window, cx));
                assert_eq!(page.filtered_lfs_files(status, cx).len(), 0);
                page.lfs.filter.update(cx, |input, cx| input.set_value("engine", window, cx));
                assert_eq!(page.filtered_lfs_files(status, cx).len(), 1);
            })
            .unwrap();
        cx.run_until_parked();
        window.update(cx, |_, window, _| window.refresh()).unwrap();
        cx.run_until_parked();
    }
}
