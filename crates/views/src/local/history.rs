//! History tab: commit graph drawn with canvas paths, branch/tag pills, filter, paging, commit menu, and diff viewer.

use super::graph_look::GraphChoice;
use std::collections::{HashMap, HashSet};
use std::ops::{Deref, Range};
use std::sync::Arc;

use git::{Commit, FileChange, GraphRow, Kind, ResetMode};
use github::models::PullFile;
use gpui_kit::{prelude::*, *};
use ui::{
    ActiveLook, Button, ButtonVariant, ButtonVariants, Disableable, DropdownMenu, Input, InputEvent, InputState,
    Octicon, Scrollbar, Spinner, WindowExt, color, menu_item, octicon,
};

use super::{
    BusyOp, LocalPage, apply_patch::ApplyPatchView, compare::CompareView, file::FileView, find::Find,
    rewrite::RewriteKind, signing::signature_tag, util::ago_unix,
};
use crate::{
    bits::{hstack, row_height, strong, tag, vstack},
    patch::PatchList,
};

const PAGE_SIZE: usize = 100;
const ROW_HEIGHT: f32 = 34.;
const LANE_W: f32 = 14.;
const GRAPH_PAD: f32 = 10.;

#[derive(Default)]
pub(crate) struct Commits(Arc<Vec<Commit>>);

impl Deref for Commits {
    type Target = [Commit];
    fn deref(&self) -> &[Commit] {
        &self.0
    }
}

impl Commits {
    pub(super) fn clear(&mut self) {
        self.0 = Arc::default();
    }
    pub(super) fn extend(&mut self, batch: Vec<Commit>) {
        Arc::make_mut(&mut self.0).extend(batch);
    }
}

pub(crate) struct HistoryState {
    pub commits: Commits,
    pub(super) choice: GraphChoice,
    opened: HashSet<String>,
    pub(super) email: Option<String>,
    pub(super) unpushed: Option<git::Unpushed>,
    pub graph: Vec<GraphRow>,
    max_lanes: usize,
    pub selected: Option<usize>,
    pub filter: Entity<InputState>,
    pub scroll: UniformListScrollHandle,
    pub loading: bool,
    pub has_more: bool,
    pub loaded_once: bool,
    pub detail_oid: Option<String>,
    pub detail_loading: bool,
    pub patch_list: Entity<PatchList>,
    pub new_branch_at: Option<(String, Entity<InputState>)>,
    /// Of the commits in `checked`, those that are signed.
    pub(super) signatures: HashMap<String, git::Signature>,
    pub(super) checked: HashSet<String>,
    pub(super) checking: bool,
    pub(super) file: Option<FileView>,
    pub(super) find: Option<Find>,
    pub(super) compare: Option<CompareView>,
    pub(super) apply_patch: Option<ApplyPatchView>,
    pub(super) notes: super::notes::NotesState,
    pub(super) seq: u64,
    detail_seq: u64,
}

impl HistoryState {
    pub fn new(window: &mut Window, cx: &mut Context<LocalPage>) -> Self {
        cx.defer_in(window, |page, _, cx| page.history.choice = GraphChoice::load(&page.path, cx));
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter commits by message, author, or SHA…"));
        cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.reload_history(cx);
            }
        })
        .detach();
        let patch_list = cx.new(|_| PatchList::new(None));
        Self {
            commits: Commits::default(),
            choice: GraphChoice::default(),
            opened: HashSet::new(),
            email: None,
            unpushed: None,
            graph: vec![],
            max_lanes: 1,
            selected: None,
            filter,
            scroll: UniformListScrollHandle::new(),
            loading: false,
            has_more: false,
            loaded_once: false,
            detail_oid: None,
            detail_loading: false,
            patch_list,
            new_branch_at: None,
            signatures: HashMap::new(),
            checked: HashSet::new(),
            checking: false,
            file: None,
            find: None,
            compare: None,
            apply_patch: None,
            notes: Default::default(),
            seq: 0,
            detail_seq: 0,
        }
    }
}

pub(super) fn lane_color(idx: usize, p: &ui::Palette) -> u32 {
    const COLORS: [fn(&ui::Palette) -> u32; 6] =
        [|p| p.fg_note, |p| p.fg_success, |p| p.fg_done, |p| p.fg_attention, |p| p.fg_sponsors, |p| p.fg_severe];
    COLORS[idx % COLORS.len()](p)
}

/// The lines that a patch adds and removes. A removed `-- note` looks like the `---` above the changes.
fn count_lines(patch: &str) -> (u64, u64) {
    let (mut added, mut removed, mut in_changes) = (0, 0, false);
    for line in patch.lines() {
        match line.as_bytes().first() {
            Some(b'@') => in_changes = true,
            // A file that became a link has two parts.
            Some(b'd') => in_changes = false,
            Some(b'+') if in_changes => added += 1,
            Some(b'-') if in_changes => removed += 1,
            _ => {}
        }
    }
    (added, removed)
}

pub(super) fn to_pull_files(changes: Vec<(FileChange, String)>) -> Vec<PullFile> {
    changes
        .into_iter()
        .map(|(fc, patch)| {
            let (additions, deletions) = count_lines(&patch);
            let status = match fc.kind {
                Kind::Added | Kind::Untracked => "added",
                Kind::Deleted => "removed",
                Kind::Renamed => "renamed",
                _ => "modified",
            }
            .to_string();
            PullFile {
                sha: String::new(),
                filename: fc.path,
                previous_filename: fc.old_path,
                status,
                additions,
                deletions,
                changes: additions + deletions,
                patch: Some(patch),
                blob_url: String::new(),
            }
        })
        .collect()
}

fn graph_canvas(row: GraphRow, max_lanes: usize, p: &ui::Palette) -> AnyElement {
    let width = (max_lanes.max(1) as f32 * LANE_W + GRAPH_PAD * 2.).clamp(28., 160.);
    let p = *p;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x_of = |lane: usize| bounds.origin.x + px(GRAPH_PAD + lane as f32 * LANE_W + LANE_W * 0.5);
            let top = bounds.origin.y;
            let mid = bounds.origin.y + bounds.size.height * 0.5;
            let bot = bounds.origin.y + bounds.size.height;

            for line in &row.lanes {
                let c = color(lane_color(line.color, &p));
                let x1 = x_of(line.from);
                let x2 = x_of(line.to);
                let mut builder = PathBuilder::stroke(px(2.));
                if line.from == line.to {
                    builder.move_to(point(x1, top));
                    builder.line_to(point(x2, bot));
                } else if line.to == row.lane {
                    // Converging into this commit from above.
                    builder.move_to(point(x1, top));
                    builder.curve_to(point(x2, mid), point(x1, mid));
                } else {
                    // Branching from this commit downward.
                    builder.move_to(point(x1, mid));
                    builder.curve_to(point(x2, bot), point(x2, mid));
                }
                if let Ok(path) = builder.build() {
                    window.paint_path(path, c);
                }
            }

            let dot_color = row
                .lanes
                .iter()
                .find(|l| l.from == row.lane || l.to == row.lane)
                .map_or(p.fg_note, |l| lane_color(l.color, &p));
            let center = point(x_of(row.lane), mid);
            let dot = Bounds::centered_at(center, size(px(8.), px(8.)));
            window.paint_quad(fill(dot, color(dot_color)).corner_radii(Corners::all(px(4.))));
        },
    )
    .w(px(width))
    .h_full()
    .flex_none()
    .into_any_element()
}

impl LocalPage {
    pub(crate) fn reload_history(&mut self, cx: &mut Context<Self>) {
        self.history.seq += 1;
        let Some(repo) = self.repo.clone() else { return };
        if self.history.file.is_some() {
            self.history.compare = None;
            self.history.apply_patch = None;
            self.reload_file(repo, cx);
            return;
        }
        if self.history.compare.is_some() {
            self.reload_compare(cx);
            return;
        }
        if self.history.apply_patch.is_some() {
            return;
        }
        if let Some(find) = &mut self.history.find {
            find.reset();
            let query = find.query(cx);
            if !query.is_empty() {
                self.start_find(repo, query, cx);
                return;
            }
        }
        self.load_history(repo, 0, self.history.commits.len().max(PAGE_SIZE), cx);
    }

    pub(super) fn restart_history(&mut self, cx: &mut Context<Self>) {
        self.history.seq += 1;
        self.history.scroll.scroll_to_item(0, ScrollStrategy::Nearest);
        if let Some(repo) = self.repo.clone() {
            self.load_history(repo, 0, PAGE_SIZE, cx);
        }
    }

    fn load_more_history(&mut self, cx: &mut Context<Self>) {
        if self.history.loading
            || !self.history.has_more
            || self.history.find.as_ref().is_some_and(|f| !f.query(cx).is_empty())
        {
            return;
        }
        if let Some(repo) = self.repo.clone() {
            // Each page draws the graph anew. Larger ones further down keep that in proportion.
            let loaded = self.history.commits.len();
            self.load_history(repo, loaded, (loaded / 4).max(PAGE_SIZE), cx);
        }
    }

    fn load_history(&mut self, repo: Arc<git::Repo>, skip: usize, limit: usize, cx: &mut Context<Self>) {
        let h = &mut self.history;
        let seq = h.seq;
        h.loading = true;
        h.loaded_once = true;
        let q = h.filter.read(cx).value().trim().to_string();
        let search = (h.find.is_none() && !q.is_empty()).then_some(q);
        let mut opts = h.choice.options(search, &h.opened, skip, limit);
        if !opts.hidden.is_empty() && !self.branches.is_empty() {
            let others = self.branches.iter().filter(|b| !b.is_head).map(super::drag_branch::full_name);
            opts.hidden = others.filter(|name| h.choice.hides(name)).collect();
        }
        let old = (skip > 0).then(|| h.commits.0.clone());
        let mine = h.choice.mine && skip == 0;
        let work = cx.background_spawn(async move {
            let page = repo.log(&opts)?;
            let more = page.len() >= limit;
            let commits = if let Some(old) = old {
                let mut all = Arc::unwrap_or_clone(old);
                all.extend(page);
                all
            } else {
                page
            };
            let graph = git::graph_following(&commits, |c| {
                !opts.first_parent && opts.collapse.as_ref().is_none_or(|open| open.contains(&c.oid))
            });
            let max_lanes = graph
                .iter()
                .map(|r| r.lanes.iter().map(|l| l.from.max(l.to)).max().unwrap_or(0).max(r.lane) + 1)
                .max()
                .unwrap_or(1);

            let email = if mine { repo.identity().ok().and_then(|id| id.own_email.or(id.usual_email)) } else { None };
            Ok::<_, git::GitError>((commits, graph, max_lanes, more, email))
        });
        cx.spawn(async move |this, cx| {
            let res = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.history.seq != seq {
                    cx.background_spawn(async move { drop(res) }).detach();
                    return;
                }
                this.history.loading = false;
                match res {
                    Ok((commits, graph, max_lanes, more, email)) => {
                        this.history.has_more = more;
                        if skip == 0 {
                            let chosen = this.history.selected.and_then(|i| this.history.commits.get(i));
                            let same = chosen.and_then(|old| commits.iter().position(|c| c.oid == old.oid));
                            if same.is_none() {
                                this.clear_history_detail(cx);
                            }
                            this.history.selected = same.or((!commits.is_empty()).then_some(0));
                            this.history.email = email;
                        }
                        let old_commits = std::mem::replace(&mut this.history.commits, Commits(Arc::new(commits)));
                        let old_graph = std::mem::replace(&mut this.history.graph, graph);
                        if !old_commits.is_empty() || !old_graph.is_empty() {
                            cx.background_spawn(async move { drop((old_commits, old_graph)) }).detach();
                        }
                        this.history.max_lanes = max_lanes;
                        if skip == 0 {
                            this.read_unpushed(cx);
                        }
                        this.read_signatures(cx);
                        if skip == 0
                            && let Some(ix) = this.history.selected
                        {
                            this.load_commit_detail(ix, cx);
                        }
                    }
                    Err(err) => {
                        this.history.has_more = false;
                        this.set_git_error(err, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn step_history(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.history.commits.is_empty() {
            return;
        }
        let next = match self.history.selected {
            Some(i) => i.saturating_add_signed(by).min(self.history.commits.len() - 1),
            None => 0,
        };
        self.history.selected = Some(next);
        self.history.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        self.load_commit_detail(next, cx);
        cx.notify();
    }

    pub(super) fn show_commit(&mut self, oid: String, window: &mut Window, cx: &mut Context<Self>) {
        self.history.compare = None;
        self.history.apply_patch = None;
        self.history.find = None;
        self.history.file = None;
        self.bisect.form = None;
        self.set_tab(super::LocalTab::History, window, cx);
        if let Some(ix) = self.history.commits.iter().position(|c| c.oid == oid) {
            self.history.selected = Some(ix);
            self.history.scroll.scroll_to_item(ix, ScrollStrategy::Center);
            self.load_commit_detail(ix, cx);
            cx.notify();
            return;
        }
        let short = oid[..oid.len().min(7)].to_owned();
        self.history.filter.update(cx, |i, cx| i.set_value(short, window, cx));
        self.reload_history(cx);
    }

    pub(super) fn clear_history_detail(&mut self, cx: &mut Context<Self>) {
        self.history.selected = None;
        self.history.detail_oid = None;
        self.history.detail_loading = false;
        self.history.detail_seq += 1;
        self.history.notes.clear();
        self.history.patch_list.update(cx, |list, cx| list.set_files(vec![], cx));
    }

    pub(super) fn load_commit_detail(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(commit) = self.history.commits.get(ix) else { return };
        let oid = commit.oid.clone();
        if self.history.detail_oid.as_deref() == Some(oid.as_str()) {
            return;
        }
        let Some(repo) = self.repo.clone() else { return };
        self.history.detail_oid = Some(oid.clone());
        self.history.detail_loading = true;
        self.history.detail_seq += 1;
        let seq = self.history.detail_seq;
        self.load_commit_notes(oid.clone(), cx);

        let context = crate::diff_look::current(cx).context;
        let work = cx.background_spawn(async move {
            let changes = repo.diff_commit_with_context(&oid, context)?;
            Ok::<_, git::GitError>(to_pull_files(changes))
        });
        cx.spawn(async move |this, cx| {
            let res = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.history.detail_seq != seq {
                    return;
                }
                this.history.detail_loading = false;
                match res {
                    Ok(files) => {
                        this.history.patch_list.update(cx, |list, cx| list.set_files(files, cx));
                    }
                    Err(err) => {
                        this.history.patch_list.update(cx, |list, cx| list.set_files(vec![], cx));
                        this.set_git_error(err, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_new_branch_at(&mut self, oid: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("New branch name…"));
        input.update(cx, |i, cx| i.focus(window, cx));
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit_new_branch_at(window, cx);
            }
        })
        .detach();
        self.history.new_branch_at = Some((oid, input));
        cx.notify();
    }

    fn submit_new_branch_at(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((oid, input)) = self.history.new_branch_at.take() else { return };
        let name = input.read(cx).value().trim().to_string();
        self.focus.clone().focus(window, cx);
        if name.is_empty() {
            cx.notify();
            return;
        }
        self.run_mutation(BusyOp::Branch, false, move |repo| repo.create_branch(&name, Some(&oid), true), cx);
    }

    fn confirm_hard_reset(&mut self, oid: String, subject: String, window: &mut Window, cx: &mut Context<Self>) {
        let short = oid[..oid.len().min(7)].to_string();
        let view = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let oid = oid.clone();
            dialog
                .title(format!("Hard reset to {short}?"))
                .description(format!(
                    "The current branch will move to {short} ({subject}), and all staged and unstaged changes in your \
                     working tree will be discarded. Oxel saves a working-tree snapshot before resetting so it can be \
                     recovered."
                ))
                .show_cancel(true)
                .ok_text("Hard reset")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    let oid = oid.clone();
                    let _ = view.update(cx, |this, cx| {
                        this.run_mutation(BusyOp::History, true, move |repo| repo.reset(&oid, ResetMode::Hard), cx);
                    });
                    true
                })
        });
    }

    fn commit_menu(&self, id: (&'static str, usize), commit: &Commit, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        let oid = commit.oid.clone();
        let subject = commit.subject.clone();
        let busy = self.busy.is_some();
        let in_op = self.operation.is_some();
        let can_fixup = super::fixup::can_add_to_commit(
            super::fixup::has_staged(self.status.as_ref()),
            in_op,
            commit.parents.len(),
        );

        let can_rewrite = commit.parents.len() <= 1;
        let commit_for_patch = commit.clone();

        Button::new(id)
            .xsmall()
            .ghost()
            .icon(Octicon::KebabHorizontal)
            .accessibility_label("Commit actions")
            .disabled(busy)
            .dropdown_menu(move |menu, window, cx| {
                let (view, oid, subject) = (view.clone(), oid.clone(), subject.clone());
                let oid_copy = oid.clone();
                let oid_br = oid.clone();
                let oid_tag = oid.clone();
                let oid_co = oid.clone();
                let oid_cp = oid.clone();
                let oid_rv = oid.clone();
                let oid_rs = oid.clone();
                let oid_rm = oid.clone();
                let oid_rh = oid.clone();
                let oid_rb = oid.clone();
                let oid_fx = oid.clone();
                let oid_cmp = oid.clone();
                let oid_good = oid[..oid.len().min(7)].to_owned();
                let oid_bad = oid_good.clone();
                let subj_rh = subject.clone();
                let subj_tag = subject.clone();
                let subj_fx = subject.clone();
                let v_br = view.clone();
                let v_tag = view.clone();
                let v_co = view.clone();
                let v_cp = view.clone();
                let v_rv = view.clone();
                let v_rs = view.clone();
                let v_rm = view.clone();
                let v_rh = view.clone();
                let v_rb = view.clone();
                let v_fx = view.clone();
                let v_cmp = view.clone();
                let v_good = view.clone();
                let v_bad = view.clone();

                let menu = menu
                    .item(menu_item("Copy SHA", Octicon::Copy).on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(oid_copy.clone()));
                    }))
                    .item(menu_item("Compare with…", Octicon::GitCompare).on_click(move |_, window, cx| {
                        let _ = v_cmp.update(cx, |this, cx| {
                            this.bisect.form = None;
                            this.open_compare_with(oid_cmp.clone(), window, cx);
                        });
                    }));
                let menu = Self::commit_patch_items(menu, &view, &commit_for_patch);
                let menu = menu
                    .item(menu_item("New branch here…", Octicon::GitBranch).on_click(move |_, window, cx| {
                        let _ = v_br.update(cx, |this, cx| this.start_new_branch_at(oid_br.clone(), window, cx));
                    }))
                    .item(menu_item("Tag this commit…", Octicon::Tag).on_click(move |_, window, cx| {
                        let _ = v_tag
                            .update(cx, |this, cx| this.open_tag_at(oid_tag.clone(), subj_tag.clone(), window, cx));
                    }))
                    .item(menu_item("Check out commit", Octicon::GitCommit).on_click(move |_, _, cx| {
                        let oid = oid_co.clone();
                        let _ = v_co.update(cx, |this, cx| {
                            this.run_mutation(BusyOp::History, false, move |repo| repo.switch_detached(&oid), cx);
                        });
                    }))
                    .separator()
                    .item(menu_item("Cherry-pick", Octicon::GitPullRequest).on_click(move |_, _, cx| {
                        let oid = oid_cp.clone();
                        let _ = v_cp.update(cx, |this, cx| {
                            this.run_mutation(BusyOp::History, true, move |repo| repo.cherry_pick(&[oid.as_str()]), cx);
                        });
                    }))
                    .item(menu_item("Revert", Octicon::History).on_click(move |_, _, cx| {
                        let oid = oid_rv.clone();
                        let _ = v_rv.update(cx, |this, cx| {
                            this.run_mutation(BusyOp::History, true, move |repo| repo.revert(&oid), cx);
                        });
                    }));
                // One long list doesn't fit into a small window.
                let menu = menu.submenu("Reset branch here", window, cx, move |menu, _, _| {
                    let (v_rs, v_rm, v_rh) = (v_rs.clone(), v_rm.clone(), v_rh.clone());
                    let (oid_rs, oid_rm, oid_rh) = (oid_rs.clone(), oid_rm.clone(), oid_rh.clone());
                    let subj_rh = subj_rh.clone();
                    menu.item(menu_item("Keep changes staged (soft)", None).on_click(move |_, _, cx| {
                        let oid = oid_rs.clone();
                        let _ = v_rs.update(cx, |this, cx| {
                            this.run_mutation(BusyOp::History, true, move |repo| repo.reset(&oid, ResetMode::Soft), cx);
                        });
                    }))
                    .item(menu_item("Keep changes unstaged (mixed)", None).on_click(move |_, _, cx| {
                        let oid = oid_rm.clone();
                        let _ = v_rm.update(cx, |this, cx| {
                            this.run_mutation(
                                BusyOp::History,
                                true,
                                move |repo| repo.reset(&oid, ResetMode::Mixed),
                                cx,
                            );
                        });
                    }))
                    .item(menu_item("Discard changes (hard)…", None).on_click(
                        move |_, window, cx| {
                            let _ = v_rh.update(cx, |this, cx| {
                                this.confirm_hard_reset(oid_rh.clone(), subj_rh.clone(), window, cx);
                            });
                        },
                    ))
                });
                if in_op {
                    return menu;
                }
                let menu = menu.submenu("Find a broken commit", window, cx, move |menu, _, _| {
                    let (v_good, v_bad) = (v_good.clone(), v_bad.clone());
                    let (oid_good, oid_bad) = (oid_good.clone(), oid_bad.clone());
                    menu.item(menu_item("It worked here…", Octicon::Check).on_click(move |_, window, cx| {
                        let _ = v_good.update(cx, |this, cx| {
                            this.open_bisect_form(None, Some(oid_good.clone()), window, cx);
                        });
                    }))
                    .item(menu_item("It is broken here…", Octicon::X).on_click(
                        move |_, window, cx| {
                            let _ = v_bad.update(cx, |this, cx| {
                                this.open_bisect_form(Some(oid_bad.clone()), None, window, cx);
                            });
                        },
                    ))
                });
                menu.submenu("Change the past", window, cx, move |mut menu, _, _| {
                    // A merge can't be rewritten without losing what it merged.
                    if can_rewrite {
                        for (label, icon, kind) in [
                            ("Change the message…", Octicon::Pencil, RewriteKind::Message),
                            ("Change author and date…", Octicon::Person, RewriteKind::Author),
                            ("Squash with others…", Octicon::Fold, RewriteKind::Squash),
                            ("Split into two…", Octicon::Unfold, RewriteKind::Split),
                            ("Move files to another commit…", Octicon::FileMoved, RewriteKind::MoveFiles),
                            ("Drop…", Octicon::Trash, RewriteKind::Drop),
                        ] {
                            let (view, oid) = (view.clone(), oid.clone());
                            menu = menu.item(menu_item(label, icon).on_click(move |_, window, cx| {
                                let _ = view.update(cx, |this, cx| this.open_rewrite(kind, oid.clone(), window, cx));
                            }));
                        }
                        menu = menu.separator();
                    }
                    if can_fixup {
                        let (v_fx, oid_fx, subj_fx) = (v_fx.clone(), oid_fx.clone(), subj_fx.clone());
                        menu = menu.item(menu_item("Add staged changes to this commit…", Octicon::DiffAdded).on_click(
                            move |_, window, cx| {
                                let _ = v_fx.update(cx, |this, cx| {
                                    this.ask_add_to_commit(oid_fx.clone(), subj_fx.clone(), window, cx);
                                });
                            },
                        ));
                    }
                    let (v_rb, oid_rb) = (v_rb.clone(), oid_rb.clone());
                    menu.item(menu_item("Rebase commits after this…", Octicon::GitCompare).on_click(
                        move |_, window, cx| {
                            let _ =
                                v_rb.update(cx, |this, cx| this.open_interactive_rebase(oid_rb.clone(), window, cx));
                        },
                    ))
                })
            })
    }

    pub(crate) fn render_history(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(rebase_el) = self.render_rebase_editor(cx) {
            return rebase_el;
        }
        if let Some(compare_el) = self.render_compare(cx) {
            return compare_el;
        }
        if let Some(apply_el) = self.render_apply_patch(cx) {
            return apply_el;
        }
        if !self.history.loaded_once && self.repo.is_some() {
            self.reload_history(cx);
        }

        let p = cx.palette();
        let count = self.history.commits.len();
        let max_lanes = self.history.max_lanes;

        let new_branch_bar = self.history.new_branch_at.as_ref().map(|(oid, input)| {
            let short = &oid[..oid.len().min(7)];
            hstack(8.)
                .px(px(16.))
                .py(px(8.))
                .bg(color(p.bg_muted))
                .border_b_1()
                .border_color(color(p.border_default))
                .child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(format!("New branch at {short}:")))
                .child(div().w(px(220.)).child(Input::new(input)))
                .child(
                    Button::new("hist-nb-create")
                        .small()
                        .primary()
                        .label("Create")
                        .on_click(cx.listener(|this, _, window, cx| this.submit_new_branch_at(window, cx))),
                )
                .child(Button::new("hist-nb-cancel").small().label("Cancel").on_click(cx.listener(
                    |this, _, window, cx| {
                        this.history.new_branch_at = None;
                        this.focus.clone().focus(window, cx);
                        cx.notify();
                    },
                )))
        });

        let blame = self.history.file.as_ref().filter(|f| f.blame);
        let list_body: AnyElement = if let Some(file) = blame {
            file.render_blame(cx)
        } else if count == 0 {
            vstack(8.)
                .flex_1()
                .items_center()
                .justify_center()
                .when(self.history.loading, |d| d.child(Spinner::new()))
                .child(div().text_color(color(p.fg_muted)).child(if self.history.loading {
                    if self.history.find.as_ref().is_some_and(Find::searching) {
                        "Searching…"
                    } else {
                        "Loading commits…"
                    }
                } else {
                    "No commits found."
                }))
                .into_any_element()
        } else {
            let rows = uniform_list(
                "history-commits-list",
                count,
                cx.processor(move |this, range: Range<usize>, window, cx| {
                    if range.end + 15 >= this.history.commits.len() && this.history.has_more && !this.history.loading {
                        this.load_more_history(cx);
                    }
                    let p = cx.palette();
                    range
                        .map(|i| {
                            let Some(c) = this.history.commits.get(i) else {
                                return Empty.into_any_element();
                            };
                            let grow = this.history.graph.get(i);
                            let active = this.history.selected == Some(i);
                            let short = &c.oid[..c.oid.len().min(7)];
                            let when = ago_unix(c.time);
                            let pills = c.refs.iter().take(4).enumerate().map(|(j, r)| {
                                let pill = |fg, bd| tag(r.clone(), fg, bd).id(("history-ref", i * 4 + j));
                                if r == "HEAD" {
                                    pill(p.fg_accent, p.border_accent_emphasis)
                                } else if let Some(branch) = this
                                    .branches
                                    .iter()
                                    .filter(|b| b.oid == c.oid && super::drag_branch::branch_name(b) == *r)
                                    .nth(c.refs[..j].iter().filter(|previous| *previous == r).count())
                                {
                                    Self::branch_drag(pill(p.fg_success, p.border_success_muted), branch, cx)
                                } else if this.tags.iter().any(|t| t.name == *r && t.oid == c.oid) {
                                    pill(p.fg_attention, p.border_attention_muted)
                                } else {
                                    pill(p.fg_success, p.border_success_muted)
                                }
                            });
                            let fold = this.history.choice.collapse
                                && c.parents.len() > 1
                                && this.history.find.is_none()
                                && this.history.file.is_none()
                                && this.history.filter.read(cx).value().trim().is_empty();

                            hstack(6.)
                                .id(("hist-row", i))
                                .role(Role::ListItem)
                                .aria_label(format!("{short} {}", c.subject))
                                .aria_selected(active)
                                .w_full()
                                .h(row_height(ROW_HEIGHT, 28., cx))
                                .pr(px(10.))
                                .border_b_1()
                                .border_color(color(p.border_muted))
                                .cursor_pointer()
                                .when(active, |d| d.bg(color(p.control_transparent_bg_selected)))
                                .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.history.selected = Some(i);
                                    this.load_commit_detail(i, cx);
                                    cx.notify();
                                }))
                                .when(grow.is_none(), |d| d.pl(px(16.)))
                                .children(grow.map(|row| graph_canvas(row.clone(), max_lanes, p)))
                                .children(pills)
                                .when(fold, |d| {
                                    let oid = c.oid.clone();
                                    let open = this.history.opened.contains(&oid);
                                    d.child(
                                        Button::new(("fold-merge", i))
                                            .ghost()
                                            .xsmall()
                                            .icon(if open { Octicon::Fold } else { Octicon::Unfold })
                                            .tooltip(if open { "Hide what was merged" } else { "Show what was merged" })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                if !this.history.opened.remove(&oid) {
                                                    this.history.opened.insert(oid.clone());
                                                }
                                                this.reload_history(cx);
                                            })),
                                    )
                                })
                                .child(div().flex_1().min_w_0().truncate().child(c.subject.clone()))
                                .children(
                                    this.history
                                        .signatures
                                        .get(&c.oid)
                                        .filter(|s| s.state == git::SignState::Verified)
                                        .map(|_| octicon(Octicon::Verified, p.fg_success)),
                                )
                                .child(this.author_mark(c, window, cx))
                                .child(this.push_mark(i, c, cx))
                                .child(
                                    div()
                                        .w(px(62.))
                                        .flex_none()
                                        .font_family(cx.look().code_font.clone())
                                        .text_size(px(12.))
                                        .text_color(color(p.fg_muted))
                                        .child(short.to_string()),
                                )
                                .child(
                                    div()
                                        .w(px(104.))
                                        .flex_none()
                                        .whitespace_nowrap()
                                        .text_right()
                                        .text_size(px(12.))
                                        .text_color(color(p.fg_muted))
                                        .child(when),
                                )
                                .child(this.commit_menu(("hist-menu", i), c, cx))
                                .into_any_element()
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.history.scroll)
            .size_full();
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(rows)
                .child(Scrollbar::vertical(&self.history.scroll))
                .into_any_element()
        };

        let top_pane = vstack(0.)
            .flex_1()
            .min_h_0()
            .border_b_1()
            .border_color(color(p.border_default))
            .child(
                hstack(8.)
                    .px(px(16.))
                    .py(px(8.))
                    .bg(color(p.bg_default))
                    .border_b_1()
                    .border_color(color(p.border_muted))
                    .when_some(self.history.find.as_ref(), |d, find| d.child(find.render(cx)))
                    .when_some(self.history.file.as_ref(), |d, file| d.child(file.render(cx)))
                    .when(self.history.find.is_none() && self.history.file.is_none(), |d| {
                        d.child(div().flex_1().max_w(px(360.)).child(Input::new(&self.history.filter)))
                            .child(self.graph_menu(cx))
                            .child(
                                Button::new("hist-find")
                                    .small()
                                    .icon(Octicon::Search)
                                    .label("Search")
                                    .on_click(cx.listener(|this, _, window, cx| this.open_find(window, cx))),
                            )
                            .child(
                                Button::new("hist-file")
                                    .small()
                                    .label("File…")
                                    .on_click(cx.listener(|this, _, window, cx| this.ask_file(window, cx))),
                            )
                            .child(Button::new("hist-compare").small().label("Compare…").on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.bisect.form = None;
                                    this.open_compare(window, cx);
                                },
                            )))
                            .child(Button::new("hist-apply-patch").small().label("Apply a patch…").on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.bisect.form = None;
                                    this.open_apply_patch(window, cx);
                                }),
                            ))
                            .child(
                                Button::new("hist-bisect")
                                    .small()
                                    .label("Find a bad commit…")
                                    .disabled(self.operation.is_some())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_bisect_form(None, None, window, cx);
                                    })),
                            )
                            .when(self.history.loading, |d| d.child(Spinner::new()))
                    }),
            )
            .children(self.render_bisect_form(cx))
            .children(new_branch_bar)
            .child(list_body);

        if blame.is_some() {
            return vstack(0.).size_full().child(top_pane).into_any_element();
        }
        let detail_pane: AnyElement = match self.history.selected.and_then(|i| self.history.commits.get(i)) {
            None => div().into_any_element(),
            Some(c) => {
                let short = &c.oid[..c.oid.len().min(7)];
                let body_text = c.body.trim().to_string();
                let header = vstack(4.)
                    .px(px(16.))
                    .py(px(10.))
                    .bg(color(p.bg_muted))
                    .border_b_1()
                    .border_color(color(p.border_default))
                    .child(
                        hstack(8.)
                            .child(div().flex_1().min_w_0().truncate().child(strong(c.subject.clone())))
                            .child(
                                div()
                                    .font_family(cx.look().code_font.clone())
                                    .text_size(px(12.))
                                    .text_color(color(p.fg_muted))
                                    .child(short.to_string()),
                            )
                            .child(self.commit_menu(("hist-detail-menu", 0), c, cx)),
                    )
                    .child(
                        hstack(8.)
                            .text_size(px(12.))
                            .text_color(color(p.fg_muted))
                            .child(format!("{} <{}>", c.author, c.email))
                            .child("·")
                            .child(ago_unix(c.time))
                            .children(self.history.signatures.get(&c.oid).map(|s| signature_tag(s, cx))),
                    )
                    .when(!body_text.is_empty(), |d| {
                        d.child(div().pt(px(4.)).text_size(px(12.)).text_color(color(p.fg_default)).child(body_text))
                    })
                    .children(self.render_notes(&c.oid, cx));

                let diff_area: AnyElement = if self.history.detail_loading {
                    vstack(8.).flex_1().items_center().justify_center().child(Spinner::new()).into_any_element()
                } else {
                    div().flex_1().min_h_0().child(self.history.patch_list.clone()).into_any_element()
                };

                vstack(0.).flex_1().min_h_0().child(header).child(diff_area).into_any_element()
            }
        };

        vstack(0.).size_full().child(top_pane).child(detail_pane).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::count_lines;

    #[test]
    fn lines_that_look_like_a_header_count_too() {
        let patch = "diff --git a/q.sql b/q.sql\n--- a/q.sql\n+++ b/q.sql\n@@ -1,3 +1,2 @@\n--- old note\n-select 1;\n+++ two;\n same\n";
        assert_eq!(count_lines(patch), (1, 2));
        let link = "diff --git a/l b/l\n--- a/l\n+++ /dev/null\n@@ -1 +0,0 @@\n-one\ndiff --git a/l b/l\n--- /dev/null\n+++ b/l\n@@ -0,0 +1 @@\n+to\n\\ No newline at end of file\n";
        assert_eq!(count_lines(link), (1, 1));
        assert_eq!(count_lines(""), (0, 0));
    }
}
