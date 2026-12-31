//! Branches and tags, with remotes and worktrees beside them (under Branches tab) and Stashes (under Stashes tab).

use git::Branch;
use github::models::PullFile;
use gpui_kit::{prelude::*, *};
use ui::{
    ActiveLook, Button, ButtonVariant, ButtonVariants, Disableable, DropdownMenu, Input, InputEvent, InputState,
    Octicon, Spinner, WindowExt, color, menu_item, octicon,
};

use super::{BusyOp, LocalPage, gone::Gone, history::to_pull_files, tags::TagsState, util::ago_unix};
use crate::{
    bits::{counter, hstack, strong, tag, vstack},
    patch::PatchList,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefsSubTab {
    Branches,
    Tags,
    Remotes,
    Worktrees,
    Submodules,
    Lfs,
    Positions,
}

pub(crate) struct RefsState {
    pub sub: RefsSubTab,
    pub(super) stack_bases: std::collections::HashMap<(u64, String), String>,
    pub(super) stack: Option<Entity<super::stack::Builder>>,
    pub new_branch: Entity<InputState>,
    pub renaming: Option<(String, Entity<InputState>)>,
    pub new_tag_name: Entity<InputState>,
    pub new_tag_msg: Entity<InputState>,
    pub tags: TagsState,
    pub stash_msg: Entity<InputState>,
    /// The stash or snapshot whose changes show.
    pub selected_stash: Option<String>,
    pub stash_diff_loading: bool,
    pub stash_patch: Entity<PatchList>,
    stash_seq: u64,
    selected_snapshot: bool,
}

impl RefsState {
    pub fn new(window: &mut Window, cx: &mut Context<LocalPage>) -> Self {
        let new_branch = cx.new(|cx| InputState::new(window, cx).placeholder("New branch name…"));
        cx.subscribe_in(&new_branch, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.create_new_branch_from_refs(window, cx);
            }
        })
        .detach();

        let new_tag_name = cx.new(|cx| InputState::new(window, cx).placeholder("Tag name (e.g. v1.0.0)"));
        cx.subscribe_in(&new_tag_name, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.create_tag(cx);
            }
        })
        .detach();
        let new_tag_msg = cx.new(|cx| InputState::new(window, cx).placeholder("Optional tag message…"));
        cx.subscribe_in(&new_tag_msg, window, |this, _, event: &InputEvent, _, cx| match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => this.create_tag(cx),
            _ => {}
        })
        .detach();
        let stash_msg = cx.new(|cx| InputState::new(window, cx).placeholder("Stash message (optional)…"));
        cx.subscribe_in(&stash_msg, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.create_stash(window, cx);
            }
        })
        .detach();

        let stash_patch = cx.new(|_| PatchList::new(None));
        Self {
            sub: RefsSubTab::Branches,
            stack_bases: Default::default(),
            stack: None,
            new_branch,
            renaming: None,
            new_tag_name,
            new_tag_msg,
            tags: TagsState::default(),
            stash_msg,
            selected_stash: None,
            stash_diff_loading: false,
            stash_patch,
            stash_seq: 0,
            selected_snapshot: false,
        }
    }
}

fn split_patch_to_pull_files(full_patch: &str) -> Vec<PullFile> {
    let mut chunks = Vec::new();
    let mut cur = String::new();
    for line in full_patch.split_inclusive('\n') {
        if line.starts_with("diff --git ") && !cur.is_empty() {
            chunks.push(std::mem::take(&mut cur));
        }
        cur.push_str(line);
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    chunks
        .into_iter()
        .map(|patch| {
            let filename = patch
                .lines()
                .next()
                .and_then(|l| l.strip_prefix("diff --git "))
                .and_then(|rest| rest.rsplit_once(" b/"))
                .map(|(_, b)| b.to_owned())
                .unwrap_or_else(|| "stash".into());
            let mut additions = 0u64;
            let mut deletions = 0u64;
            for l in patch.lines() {
                if l.starts_with('+') && !l.starts_with("+++") {
                    additions += 1;
                } else if l.starts_with('-') && !l.starts_with("---") {
                    deletions += 1;
                }
            }
            PullFile {
                sha: String::new(),
                filename,
                previous_filename: None,
                status: "modified".into(),
                additions,
                deletions,
                changes: additions + deletions,
                patch: Some(patch),
                blob_url: String::new(),
            }
        })
        .collect()
}

impl LocalPage {
    pub(super) fn read_refs_tab(&mut self, cx: &mut Context<Self>) {
        match self.refs.sub {
            RefsSubTab::Worktrees => self.read_worktrees(cx),
            RefsSubTab::Lfs => self.read_lfs(cx),
            RefsSubTab::Positions => self.read_positions(cx),
            _ => {}
        }
    }

    fn create_new_branch_from_refs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.refs.new_branch.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        self.refs.new_branch.update(cx, |i, cx| i.set_value("", window, cx));
        self.run_mutation(BusyOp::Branch, false, move |repo| repo.create_branch(&name, None, true), cx);
    }

    fn start_rename_branch(&mut self, old: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(old.clone()));
        input.update(cx, |i, cx| i.focus(window, cx));
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit_rename_branch(window, cx);
            }
        })
        .detach();
        self.refs.renaming = Some((old, input));
        cx.notify();
    }

    fn submit_rename_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((old, input)) = self.refs.renaming.take() else { return };
        let new_name = input.read(cx).value().trim().to_string();
        self.focus.clone().focus(window, cx);
        if new_name.is_empty() || new_name == old {
            cx.notify();
            return;
        }
        self.run_mutation(BusyOp::Branch, false, move |repo| repo.rename_branch(&old, &new_name), cx);
    }

    fn confirm_delete_branch(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let merged = self.merged_branches.contains(&name);
        let view = cx.weak_entity();
        let title = format!("Delete branch {name}?");
        let desc = if merged {
            format!("Branch \"{name}\" is already merged into HEAD and can be safely deleted.")
        } else {
            format!(
                "Warning: \"{name}\" has commits that are NOT merged into HEAD. Deleting it will make those commits \
                 unreachable from any branch."
            )
        };
        let ok = if merged { "Delete" } else { "Delete unmerged branch" };
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let name = name.clone();
            dialog
                .title(title.clone())
                .description(desc.clone())
                .show_cancel(true)
                .ok_text(ok)
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    let name = name.clone();
                    let _ = view.update(cx, |this, cx| {
                        this.run_mutation(BusyOp::Branch, false, move |repo| repo.delete_branch(&name, !merged), cx);
                    });
                    true
                })
        });
    }

    fn create_stash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let msg = self.refs.stash_msg.read(cx).value().trim().to_string();
        let msg_opt = (!msg.is_empty()).then_some(msg);
        self.refs.stash_msg.update(cx, |i, cx| i.set_value("", window, cx));
        self.run_mutation(BusyOp::Stash, false, move |repo| repo.stash(msg_opt.as_deref(), true), cx);
    }

    fn confirm_drop_stash(&mut self, oid: String, message: String, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let oid = oid.clone();
            dialog
                .title("Drop this stash?")
                .description(format!("You can bring back \"{message}\" with Undo until you close this clone's tab."))
                .show_cancel(true)
                .ok_text("Drop stash")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    let oid = oid.clone();
                    let _ = view.update(cx, |this, cx| {
                        if !this.refs.selected_snapshot && this.refs.selected_stash.as_ref() == Some(&oid) {
                            this.refs.selected_stash = None;
                        }
                        this.take_away(BusyOp::Stash, move |repo| repo.stash_drop(&oid).map(Gone::Stash), cx);
                    });
                    true
                })
        });
    }

    fn confirm_restore(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let id = id.clone();
            dialog
                .title("Restore this snapshot?")
                .description(
                    "The files go back to how they were then. How they are now is kept as another snapshot. Branches \
                     don't move.",
                )
                .show_cancel(true)
                .ok_text("Restore")
                .on_ok(move |_, _, cx| {
                    let id = id.clone();
                    let _ = view.update(cx, |this, cx| {
                        this.run_mutation(BusyOp::Stash, false, move |repo| repo.restore_snapshot(&id), cx);
                    });
                    true
                })
        });
    }

    fn confirm_restore_staged(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let id = id.clone();
            dialog
                .title("Stage what was staged then?")
                .description(
                    "Some files were staged and then changed again. Their staged versions are staged again. The files \
                     on disk stay as they are, and what is staged now is kept as another snapshot.",
                )
                .show_cancel(true)
                .ok_text("Stage")
                .on_ok(move |_, _, cx| {
                    let id = id.clone();
                    let _ = view.update(cx, |this, cx| {
                        this.run_mutation(BusyOp::Stash, false, move |repo| repo.restore_staged(&id), cx);
                    });
                    true
                })
        });
    }

    fn load_stash_diff(&mut self, oid: String, snapshot: bool, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else { return };
        self.refs.selected_snapshot = snapshot;
        self.refs.selected_stash = Some(oid.clone());
        self.refs.stash_diff_loading = true;
        self.refs.stash_seq += 1;
        let seq = self.refs.stash_seq;

        let context = crate::diff_look::current(cx).context;
        let work = cx.background_spawn(async move {
            if snapshot {
                return Ok(to_pull_files(repo.diff_snapshot(&oid)?));
            }
            Ok::<_, git::GitError>(split_patch_to_pull_files(&repo.stash_diff_with_context(&oid, context)?))
        });
        cx.spawn(async move |this, cx| {
            let res = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.refs.stash_seq != seq {
                    return;
                }
                this.refs.stash_diff_loading = false;
                match res {
                    Ok(files) => {
                        this.refs.stash_patch.update(cx, |p, cx| p.set_files(files, cx));
                    }
                    Err(err) => this.set_git_error(err, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_branch_row(&self, ix: usize, b: &Branch, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let busy = self.busy.is_some();
        let is_remote = b.remote.is_some();
        let full_name = super::drag_branch::branch_name(b);
        let is_renaming = !is_remote && self.refs.renaming.as_ref().is_some_and(|(old, _)| old == &b.name);
        let merged = !is_remote && self.merged_branches.contains(&b.name);
        let ab = match (b.ahead, b.behind) {
            (0, 0) => None,
            (a, 0) => Some(format!("↑{a}")),
            (0, bh) => Some(format!("↓{bh}")),
            (a, bh) => Some(format!("↑{a} ↓{bh}")),
        };

        let view = cx.weak_entity();
        let chosen = b.clone();
        let full_mg = super::drag_branch::full_name(b);
        let full_rb = full_mg.clone();
        let name_rn = b.name.clone();
        let name_del = b.name.clone();
        let is_head = b.is_head;

        let menu = Button::new(("br-menu", ix))
            .xsmall()
            .ghost()
            .icon(Octicon::KebabHorizontal)
            .accessibility_label(format!("Actions for {full_name}"))
            .disabled(busy)
            .dropdown_menu(move |mut menu, _, _| {
                let v_sw = view.clone();
                let v_mg = view.clone();
                let v_rb = view.clone();
                let v_rn = view.clone();
                let v_del = view.clone();
                let chosen = chosen.clone();
                let full_mg = full_mg.clone();
                let full_rb = full_rb.clone();
                let name_rn = name_rn.clone();
                let name_del = name_del.clone();

                if !is_head {
                    menu = menu.item(menu_item("Switch to branch", Octicon::GitBranch).on_click(move |_, _, cx| {
                        let _ = v_sw.update(cx, |this, cx| this.switch_to(chosen.clone(), cx));
                    }));
                    menu = menu.item(menu_item("Merge into current", Octicon::GitMerge).on_click(move |_, _, cx| {
                        let target = full_mg.clone();
                        let _ = v_mg.update(cx, |this, cx| {
                            this.run_mutation(BusyOp::Branch, true, move |repo| repo.merge(&target, false), cx);
                        });
                    }));
                    menu = menu.item(menu_item("Rebase current onto this", Octicon::GitCompare).on_click(
                        move |_, _, cx| {
                            let target = full_rb.clone();
                            let _ = v_rb.update(cx, |this, cx| {
                                this.run_mutation(BusyOp::Branch, true, move |repo| repo.rebase(&target), cx);
                            });
                        },
                    ));
                }
                if !is_remote {
                    menu =
                        menu.separator().item(menu_item("Rename…", Octicon::Pencil).on_click(move |_, window, cx| {
                            let _ = v_rn.update(cx, |this, cx| this.start_rename_branch(name_rn.clone(), window, cx));
                        }));
                    if !is_head {
                        menu = menu.item(menu_item("Delete…", Octicon::Trash).on_click(move |_, window, cx| {
                            let _ =
                                v_del.update(cx, |this, cx| this.confirm_delete_branch(name_del.clone(), window, cx));
                        }));
                    }
                }
                menu
            });

        Self::branch_drag(hstack(10.).id(("branch-row", ix)), b, cx)
            .px(px(16.))
            .py(px(8.))
            .border_b_1()
            .border_color(color(p.border_muted))
            .child(octicon(Octicon::GitBranch, if b.is_head { p.fg_accent } else { p.fg_muted }))
            .child(if is_renaming {
                let input = self.refs.renaming.as_ref().map(|(_, i)| i.clone());
                hstack(6.)
                    .flex_1()
                    .children(input.map(|i| div().w(px(220.)).child(Input::new(&i))))
                    .child(
                        Button::new("br-ren-ok")
                            .xsmall()
                            .primary()
                            .label("Save")
                            .on_click(cx.listener(|this, _, window, cx| this.submit_rename_branch(window, cx))),
                    )
                    .child(Button::new("br-ren-cancel").xsmall().label("Cancel").on_click(cx.listener(
                        |this, _, window, cx| {
                            this.refs.renaming = None;
                            this.focus.clone().focus(window, cx);
                            cx.notify();
                        },
                    )))
                    .into_any_element()
            } else {
                vstack(2.)
                    .flex_1()
                    .min_w_0()
                    .child(
                        hstack(6.)
                            .child(strong(full_name))
                            .when(b.is_head, |d| d.child(tag("Current", p.fg_accent, p.border_accent_emphasis)))
                            .when(!is_remote && !b.is_head && !merged, |d| {
                                d.child(tag("Unmerged", p.fg_attention, p.border_attention_muted))
                            })
                            .children(ab.map(|s| {
                                div()
                                    .font_family(cx.look().code_font.clone())
                                    .text_size(px(12.))
                                    .text_color(color(p.fg_muted))
                                    .child(s)
                            })),
                    )
                    .child(div().truncate().text_size(px(12.)).text_color(color(p.fg_muted)).child(b.subject.clone()))
                    .into_any_element()
            })
            .child(div().flex_none().text_size(px(12.)).text_color(color(p.fg_muted)).child(ago_unix(b.time)))
            .child(menu)
            .into_any_element()
    }

    pub(crate) fn render_branches_tab(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let busy = self.busy.is_some();

        let sub_btn = |id: &'static str, sub: RefsSubTab, label: &'static str, count: Option<usize>| {
            let active = self.refs.sub == sub;
            hstack(6.)
                .id(id)
                .role(Role::Tab)
                .aria_label(label)
                .aria_selected(active)
                .px(px(10.))
                .py(px(5.))
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(12.))
                .when(active, |d| {
                    d.bg(color(p.bg_accent_muted)).text_color(color(p.fg_accent)).font_weight(FontWeight::SEMIBOLD)
                })
                .when(!active, |d| {
                    d.text_color(color(p.fg_muted)).hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.refs.sub = sub;
                    this.read_refs_tab(cx);
                    cx.notify();
                }))
                .child(label)
                .children(count.map(|n| counter(n, p)))
        };

        let sub_bar = hstack(6.)
            .px(px(16.))
            .py(px(8.))
            .border_b_1()
            .border_color(color(p.border_default))
            .bg(color(p.bg_default))
            .child(sub_btn("refs-sub-branches", RefsSubTab::Branches, "Branches", Some(self.branches.len())))
            .child(sub_btn("refs-sub-tags", RefsSubTab::Tags, "Tags", Some(self.tags.len())))
            .child(sub_btn("refs-sub-remotes", RefsSubTab::Remotes, "Remotes", Some(self.remotes.len())))
            .child(sub_btn("refs-sub-worktrees", RefsSubTab::Worktrees, "Worktrees", Some(self.worktrees.len())))
            .child(sub_btn(
                "refs-sub-submodules",
                RefsSubTab::Submodules,
                "Submodules",
                Some(self.submodules.list.len()),
            ))
            .child(sub_btn(
                "refs-sub-lfs",
                RefsSubTab::Lfs,
                "Git LFS",
                self.lfs.status.as_ref().map(|s| s.files.len()).filter(|&n| n > 0),
            ))
            .child(sub_btn("refs-sub-positions", RefsSubTab::Positions, "Recent positions", None));

        let content: AnyElement = match self.refs.sub {
            RefsSubTab::Branches => {
                let local: Vec<Branch> = self.branches.iter().filter(|b| b.remote.is_none()).cloned().collect();
                let remote: Vec<Branch> = self.branches.iter().filter(|b| b.remote.is_some()).cloned().collect();
                let mut rows = vstack(0.)
                    .child(
                        hstack(8.)
                            .px(px(16.))
                            .py(px(10.))
                            .border_b_1()
                            .border_color(color(p.border_muted))
                            .child(div().w(px(260.)).child(Input::new(&self.refs.new_branch)))
                            .children(self.stack_buttons(cx))
                            .child(
                                Button::new("refs-create-branch")
                                    .primary()
                                    .icon(Octicon::Plus)
                                    .label("New branch")
                                    .loading(self.busy == Some(BusyOp::Branch))
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.create_new_branch_from_refs(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .px(px(16.))
                            .py(px(6.))
                            .bg(color(p.bg_muted))
                            .border_b_1()
                            .border_color(color(p.border_muted))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("Local ({})", local.len())),
                    );
                for (i, b) in local.iter().enumerate() {
                    rows = rows.child(self.render_branch_row(i, b, cx));
                }
                if !remote.is_empty() {
                    rows = rows.child(
                        div()
                            .px(px(16.))
                            .py(px(6.))
                            .bg(color(p.bg_muted))
                            .border_b_1()
                            .border_color(color(p.border_muted))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("Remote ({})", remote.len())),
                    );
                    for (i, b) in remote.iter().enumerate() {
                        rows = rows.child(self.render_branch_row(local.len() + i, b, cx));
                    }
                }
                div().id("branches-scroll").flex_1().min_h_0().overflow_y_scroll().child(rows).into_any_element()
            }
            RefsSubTab::Tags => self.render_tags(cx),
            RefsSubTab::Remotes => self.render_remotes(cx),
            RefsSubTab::Worktrees => self.render_worktrees(cx),
            RefsSubTab::Submodules => self.render_submodules(cx),
            RefsSubTab::Lfs => self.render_lfs(cx),
            RefsSubTab::Positions => self.render_positions(cx),
        };

        vstack(0.).size_full().child(sub_bar).child(content).into_any_element()
    }

    pub(crate) fn render_stashes_tab(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let busy = self.busy.is_some();
        let stashes = self.stashes.clone();

        let create_bar = hstack(8.)
            .px(px(16.))
            .py(px(10.))
            .bg(color(p.bg_muted))
            .border_b_1()
            .border_color(color(p.border_default))
            .child(div().flex_1().child(Input::new(&self.refs.stash_msg)))
            .child(
                Button::new("stash-create")
                    .small()
                    .primary()
                    .icon(Octicon::Archive)
                    .label("Stash")
                    .loading(self.busy == Some(BusyOp::Stash))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.create_stash(window, cx))),
            );

        let mut list_col = vstack(0.).id("stashes-list").flex_1().min_h_0().overflow_y_scroll();
        if stashes.is_empty() {
            list_col =
                list_col.child(div().p(px(24.)).text_center().text_color(color(p.fg_muted)).child("No stashes saved."));
        } else {
            for s in &stashes {
                let idx = s.index;
                let [show, apply, pop, dropped] = std::array::from_fn(|_| s.oid.clone());
                let active = !self.refs.selected_snapshot && self.refs.selected_stash.as_ref() == Some(&s.oid);
                let msg_drop = s.message.clone();
                list_col = list_col.child(
                    vstack(4.)
                        .id(("stash-row", idx))
                        .role(Role::ListItem)
                        .aria_label(format!("Stash {idx}: {}", s.message))
                        .aria_selected(active)
                        .px(px(16.))
                        .py(px(8.))
                        .border_b_1()
                        .border_color(color(p.border_muted))
                        .cursor_pointer()
                        .when(active, |d| d.bg(color(p.control_transparent_bg_selected)))
                        .hover(|st| st.bg(color(p.control_transparent_bg_hover)))
                        .on_click(cx.listener(move |this, _, _, cx| this.load_stash_diff(show.clone(), false, cx)))
                        .child(
                            hstack(6.)
                                .child(
                                    div()
                                        .font_family(cx.look().code_font.clone())
                                        .text_size(px(12.))
                                        .text_color(color(p.fg_accent))
                                        .child(format!("stash@{{{idx}}}")),
                                )
                                .child(div().flex_1())
                                .child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(ago_unix(s.time))),
                        )
                        .child(div().truncate().text_size(px(12.)).child(s.message.clone()))
                        .child(
                            hstack(4.)
                                .pt(px(2.))
                                .child(
                                    Button::new(("stash-apply", idx)).xsmall().label("Apply").disabled(busy).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            let oid = apply.clone();
                                            this.run_mutation(
                                                BusyOp::Stash,
                                                false,
                                                move |repo| repo.stash_apply(&oid, false),
                                                cx,
                                            );
                                        }),
                                    ),
                                )
                                .child(Button::new(("stash-pop", idx)).xsmall().label("Pop").disabled(busy).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        let oid = pop.clone();
                                        this.run_mutation(
                                            BusyOp::Stash,
                                            false,
                                            move |repo| repo.stash_apply(&oid, true),
                                            cx,
                                        );
                                    }),
                                ))
                                .child(
                                    Button::new(("stash-drop", idx))
                                        .xsmall()
                                        .ghost()
                                        .icon(Octicon::Trash)
                                        .accessibility_label(format!("Drop stash@{{{idx}}}"))
                                        .disabled(busy)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.confirm_drop_stash(dropped.clone(), msg_drop.clone(), window, cx);
                                        })),
                                ),
                        ),
                );
            }
        }

        if !self.snapshots.is_empty() {
            list_col = list_col.child(
                vstack(2.)
                    .px(px(16.))
                    .py(px(8.))
                    .bg(color(p.bg_muted))
                    .border_b_1()
                    .border_color(color(p.border_muted))
                    .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child("Snapshots"))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(color(p.fg_muted))
                            .child("Kept before changes were thrown away. The last 20 stay."),
                    ),
            );
        }
        for (i, s) in self.snapshots.iter().enumerate() {
            let active = self.refs.selected_snapshot && self.refs.selected_stash.as_ref() == Some(&s.oid);
            let (show, id, staged_id) = (s.oid.clone(), s.id.clone(), s.id.clone());
            let what = s.message.strip_prefix("oxel snapshot: ").unwrap_or(&s.message);
            let mut chars = what.chars();
            let what: String = chars.next().into_iter().flat_map(char::to_uppercase).chain(chars).collect();
            list_col = list_col.child(
                hstack(6.)
                    .id(("snapshot-row", i))
                    .role(Role::ListItem)
                    .aria_label(format!("Snapshot: {what}"))
                    .aria_selected(active)
                    .px(px(16.))
                    .py(px(6.))
                    .border_b_1()
                    .border_color(color(p.border_muted))
                    .cursor_pointer()
                    .when(active, |d| d.bg(color(p.control_transparent_bg_selected)))
                    .hover(|st| st.bg(color(p.control_transparent_bg_hover)))
                    .on_click(cx.listener(move |this, _, _, cx| this.load_stash_diff(show.clone(), true, cx)))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).child(what))
                    .child(div().flex_none().text_size(px(12.)).text_color(color(p.fg_muted)).child(ago_unix(s.time)))
                    .when(s.staged, |row| {
                        row.child(
                            Button::new(("snapshot-staged", i)).xsmall().label("Staged…").disabled(busy).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.confirm_restore_staged(staged_id.clone(), window, cx)
                                }),
                            ),
                        )
                    })
                    .child(Button::new(("snapshot-restore", i)).xsmall().label("Restore…").disabled(busy).on_click(
                        cx.listener(move |this, _, window, cx| this.confirm_restore(id.clone(), window, cx)),
                    )),
            );
        }

        let left = vstack(0.)
            .w(px(320.))
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(color(p.border_default))
            .child(create_bar)
            .child(list_col);

        let right: AnyElement = if self.refs.selected_stash.is_none() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(color(p.fg_muted))
                .child("Select a stash or snapshot to see its changes.")
                .into_any_element()
        } else if self.refs.stash_diff_loading {
            vstack(8.).flex_1().items_center().justify_center().child(Spinner::new()).into_any_element()
        } else {
            let selected = stashes
                .iter()
                .find(|s| !self.refs.selected_snapshot && self.refs.selected_stash.as_ref() == Some(&s.oid));
            vstack(0.)
                .flex_1()
                .min_w_0()
                .h_full()
                .when_some(selected, |pane, stash| {
                    let apply = stash.oid.clone();
                    let branch = apply.clone();
                    pane.child(
                        hstack(8.)
                            .px(px(16.))
                            .py(px(8.))
                            .border_b_1()
                            .border_color(color(p.border_default))
                            .child(
                                Button::new("stash-apply-some")
                                    .small()
                                    .label("Apply some files…")
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.ask_apply_files(apply.clone(), window, cx)
                                    })),
                            )
                            .child(
                                Button::new("stash-branch")
                                    .small()
                                    .label("Branch from this stash…")
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.ask_stash_branch(branch.clone(), window, cx)
                                    })),
                            ),
                    )
                })
                .child(div().flex_1().min_h_0().child(self.refs.stash_patch.clone()))
                .into_any_element()
        };

        div().flex().size_full().child(left).child(right).into_any_element()
    }
}
