//! Stacked pull requests: the stack box above the conversation, add/unstack/stack-on actions,
//! and merge planning for stacked pull requests.

use github::{
    graph::{PullStack, StackPull},
    models::PullRequest,
};
use gpui_kit::{prelude::*, *};
use store::{Change, ItemState};
use sync::{Action, Priority, Want, stacks::StackChange};
use ui::{
    ActiveLook, Button, ButtonVariants, DropdownMenu, Octicon, PopupMenuItem, Spinner, WindowExt, color, octicon,
};

use super::{Tab, ThreadPage, state_icon};
use crate::{
    Route,
    bits::{hstack, leads_to, vstack},
    hub,
};

/// Maximum entries shown in the stack box before folding around the current pull request.
const FOLD_THRESHOLD: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Slot {
    Entry(usize),
    Folded(usize),
}

/// What merging this stacked pull request will merge, or why a pull request below blocks it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StackMergePlan {
    /// Open pull requests from the bottom up to and including this one (bottom first).
    pub open_up_to_here: Vec<u64>,
    /// Open pull requests strictly below this one (bottom first).
    pub below: Vec<u64>,
    /// First known draft or conflict below this pull request in the stack.
    pub blocked_below: Option<String>,
}

/// Returns stack pull requests ordered from top (highest position) to bottom (position 1).
pub(super) fn entries_top_to_bottom(stack: &PullStack) -> Vec<&StackPull> {
    let mut items: Vec<(u64, &StackPull)> =
        stack.entries.iter().filter_map(|e| e.pull_request.as_ref().map(|pr| (e.position, pr))).collect();
    items.sort_by_key(|item| std::cmp::Reverse(item.0));
    items.into_iter().map(|(_, pr)| pr).collect()
}

/// Computes which indices of a top-to-bottom stack list are visible, folding around `current`
/// when there are more than 8 entries.
pub(super) fn visible_slots(total: usize, current: Option<usize>, expanded: bool) -> Vec<Slot> {
    if total <= FOLD_THRESHOLD || expanded {
        return (0..total).map(Slot::Entry).collect();
    }
    let cur = current.unwrap_or(0).min(total.saturating_sub(1));
    let win_start = cur.saturating_sub(2);
    let win_end = (cur + 2).min(total - 1);
    let mut keep = vec![false; total];
    keep[0] = true;
    keep[total - 1] = true;
    for slot in &mut keep[win_start..=win_end] {
        *slot = true;
    }
    let mut out = vec![];
    let mut i = 0;
    while i < total {
        if keep[i] {
            out.push(Slot::Entry(i));
            i += 1;
        } else {
            let start = i;
            while i < total && !keep[i] {
                i += 1;
            }
            let hidden = i - start;
            if hidden == 1 {
                out.push(Slot::Entry(start));
            } else {
                out.push(Slot::Folded(hidden));
            }
        }
    }
    out
}

fn stack_item_state(pr: &StackPull) -> ItemState {
    match pr.state.as_str() {
        "MERGED" => ItemState::Merged,
        "CLOSED" => ItemState::Closed,
        "OPEN" if pr.is_draft => ItemState::Draft,
        "OPEN" => ItemState::Open,
        _ => ItemState::Unknown,
    }
}

/// Open non-fork pull requests of `repo` whose base branch is `top_head` and not already in `in_stack`.
pub(super) fn addable_pulls<'a>(
    repo: &str,
    top_head: &str,
    in_stack: &[u64],
    open_pulls: &'a [PullRequest],
) -> Vec<&'a PullRequest> {
    if top_head.is_empty() {
        return vec![];
    }
    open_pulls
        .iter()
        .filter(|pr| {
            pr.is_open()
                && !in_stack.contains(&pr.number)
                && pr.head.repo.as_ref().is_some_and(|r| r.full_name.eq_ignore_ascii_case(repo))
                && pr.base.name == top_head
        })
        .collect()
}

/// Finds the unique open non-fork pull request whose head branch is `current`'s base branch.
/// Returns `None` if `current` is from a fork, or if 0 or >1 pull requests match.
pub(super) fn unique_parent_pull(repo: &str, current: &PullRequest, open_pulls: &[PullRequest]) -> Option<u64> {
    if !current.is_open() || current.base.name.is_empty() {
        return None;
    }
    let same_repo = current.head.repo.as_ref().is_some_and(|r| r.full_name.eq_ignore_ascii_case(repo));
    if !same_repo {
        return None;
    }
    let mut matches = open_pulls.iter().filter(|other| {
        other.is_open()
            && other.number != current.number
            && other.head.repo.as_ref().is_some_and(|r| r.full_name.eq_ignore_ascii_case(repo))
            && other.head.name == current.base.name
    });
    let first = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some(first.number)
}

impl ThreadPage {
    pub(super) fn stack(&self) -> Option<&PullStack> {
        self.model.extra.pull_request.as_ref()?.stack.as_ref().filter(|s| !s.entries.nodes.is_empty())
    }

    /// Computes what merging this stacked pull request will include, and whether any PR below blocks it.
    pub(super) fn stack_merge_plan(&self) -> Option<StackMergePlan> {
        let stack = self.stack()?;
        let mut entries: Vec<(u64, &StackPull)> =
            stack.entries.iter().filter_map(|e| e.pull_request.as_ref().map(|pr| (e.position, pr))).collect();
        entries.sort_by_key(|(pos, _)| *pos);
        let cur_pos = entries.iter().find(|(_, pr)| pr.number == self.subject.number)?.0;
        let open_up_to_here: Vec<&StackPull> =
            entries.into_iter().filter(|(pos, pr)| *pos <= cur_pos && pr.state == "OPEN").map(|(_, pr)| pr).collect();
        let mut blocked_below = None;
        for pr in &open_up_to_here {
            if pr.number == self.subject.number {
                continue;
            }
            if pr.is_draft {
                blocked_below = Some(format!("#{} below in the stack is still a draft.", pr.number));
                break;
            }
            if pr.mergeable == "CONFLICTING" {
                blocked_below = Some(format!("#{} below in the stack has conflicts.", pr.number));
                break;
            }
        }
        let below = open_up_to_here.iter().filter(|pr| pr.number != self.subject.number).map(|pr| pr.number).collect();
        let open_up_to_here = open_up_to_here.iter().map(|pr| pr.number).collect();
        Some(StackMergePlan { open_up_to_here, below, blocked_below })
    }

    /// When this pull request is in no stack and another open non-fork pull request's head branch
    /// is its non-default base branch, returns `(parent_pr_number, existing_open_stack_if_parent_is_top)`.
    pub(super) fn stack_on_target(&self) -> Option<(u64, Option<u64>)> {
        if !self.subject.is_pull || !self.can_push() || self.stack().is_some() {
            return None;
        }
        let pull = self.model.pull.as_ref()?;
        let default_branch =
            self.model.templates.as_ref().and_then(|t| t.default_branch_ref.as_ref()).map(|b| b.name.as_str())?;
        if pull.base.name == default_branch {
            return None;
        }
        let parent = unique_parent_pull(&self.subject.repo, pull, &self.model.parent_candidates)?;
        let stacks = self.model.parent_stacks.as_ref()?;
        let open_stacks: Vec<_> = stacks.iter().filter(|s| s.open).collect();
        if open_stacks.is_empty() {
            return Some((parent, None));
        }
        let matching = open_stacks.iter().find(|s| s.pull_requests.last().is_some_and(|p| p.number == parent))?;
        Some((parent, Some(matching.number)))
    }

    pub(super) fn stack_on(&mut self, parent: u64, existing_stack: Option<u64>, cx: &mut Context<Self>) {
        let change = match existing_stack {
            Some(stack) => StackChange::Add { stack, pull_requests: vec![self.subject.number] },
            None => StackChange::Create { pull_requests: vec![parent, self.subject.number] },
        };
        let action = Action::Stack { repo: self.subject.repo.clone(), change };
        let _ = hub(cx).read(cx).engine.act(self.subject.account, action);
    }

    pub(super) fn confirm_unstack(
        &mut self,
        stack: u64,
        pull_requests: Vec<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, pull_requests) = (view.clone(), pull_requests.clone());
            dialog
                .title("Unstack these pull requests?")
                .description("This removes the stack. No pull request is closed.")
                .show_cancel(true)
                .ok_text("Unstack")
                .on_ok(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        let change = StackChange::Unstack { stack, pull_requests: pull_requests.clone() };
                        let action = Action::Stack { repo: this.subject.repo.clone(), change };
                        let _ = hub(cx).read(cx).engine.act(this.subject.account, action);
                    });
                    true
                })
        });
    }

    pub(super) fn open_add_to_stack(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(stack) = self.stack() else { return };
        let stack_number = stack.number;
        let ordered = entries_top_to_bottom(stack);
        let top_head = ordered.first().map(|pr| pr.head_ref_name.clone()).unwrap_or_default();
        let in_stack: Vec<u64> = ordered.iter().map(|pr| pr.number).collect();
        let account = self.subject.account;
        let repo = self.subject.repo.clone();
        let want = sync::stacks::pulls_on_base(&repo, &top_head);
        let key = want.key();
        let dialog_view = cx.new(|cx| {
            let hub_ent = hub(cx).clone();
            let watch_key = key.clone();
            cx.subscribe(&hub_ent, move |_, _, change: &Change, cx| {
                if let Change::Page(acc, k) = change
                    && *acc == account
                    && *k == watch_key
                {
                    cx.notify();
                }
            })
            .detach();
            hub_ent.read(cx).engine.want(account, want.clone(), Priority::Now, 15);
            AddToStackDialog { account, repo, stack_number, top_head, in_stack, want }
        });
        let width = (window.viewport_size().width - px(32.)).min(px(480.));
        window.open_dialog(cx, move |dialog, _, _| dialog.title("Add to stack").w(width).child(dialog_view.clone()));
    }

    pub(super) fn stack_box(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(stack) = self.stack() else { return div().into_any_element() };
        let p = cx.palette();
        let ordered = entries_top_to_bottom(stack);
        let current = ordered.iter().position(|pr| pr.number == self.subject.number);
        let slots = visible_slots(ordered.len(), current, self.stack_expanded);
        let count = ordered.len();
        let header_title =
            if count == 1 { "Stack · 1 pull request".into() } else { format!("Stack · {count} pull requests") };

        let menu = self.can_push().then(|| {
            let view = cx.weak_entity();
            let stack_num = stack.number;
            let all_numbers: Vec<u64> = ordered.iter().map(|pr| pr.number).collect();
            Button::new("stack-menu")
                .xsmall()
                .ghost()
                .icon(Octicon::KebabHorizontal)
                .accessibility_label("Stack actions")
                .dropdown_menu(move |menu, _, _| {
                    let view_add = view.clone();
                    let (view_unstack, all_numbers) = (view.clone(), all_numbers.clone());
                    menu.item(PopupMenuItem::new("Add to stack…").on_click(move |_, window, cx| {
                        let _ = view_add.update(cx, |this, cx| this.open_add_to_stack(window, cx));
                    }))
                    .item(PopupMenuItem::new("Unstack").on_click(move |_, window, cx| {
                        let _ = view_unstack.update(cx, |this, cx| {
                            this.confirm_unstack(stack_num, all_numbers.clone(), window, cx);
                        });
                    }))
                })
        });

        let header = hstack(8.)
            .px(px(12.))
            .py(px(8.))
            .bg(color(p.bg_muted))
            .border_b_1()
            .border_color(color(p.border_muted))
            .child(octicon(Octicon::Stack, p.fg_muted))
            .child(div().flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD).text_size(px(13.)).child(header_title))
            .children(self.restack_button(cx))
            .children(menu);

        let mut rows = vstack(0.);
        for slot in slots {
            match slot {
                Slot::Entry(idx) => {
                    let pr = ordered[idx];
                    let is_current = pr.number == self.subject.number;
                    let (icon, tint) = state_icon(true, stack_item_state(pr), p);
                    let row = hstack(8.)
                        .id(("stack-pr", pr.number))
                        .px(px(12.))
                        .py(px(6.))
                        .border_b_1()
                        .border_color(color(p.border_muted))
                        .when(is_current, |d| d.bg(color(p.bg_accent_muted)))
                        .child(octicon(icon, tint).size(px(14.)).flex_none())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .when(is_current, |d| d.font_weight(FontWeight::SEMIBOLD))
                                .child(pr.title.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(12.))
                                .text_color(color(p.fg_muted))
                                .child(format!("#{}", pr.number)),
                        )
                        .when(is_current, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .px(px(6.))
                                    .py(px(1.))
                                    .rounded_full()
                                    .bg(color(p.bg_default))
                                    .border_1()
                                    .border_color(color(p.border_accent_emphasis))
                                    .text_size(px(11.))
                                    .text_color(color(p.fg_accent))
                                    .child("Current"),
                            )
                        });
                    let row: AnyElement = if is_current {
                        row.into_any_element()
                    } else {
                        let route =
                            Route::Pull { repo: self.subject.repo.clone(), number: pr.number, tab: Tab::Conversation };
                        leads_to(
                            row.aria_label(format!("#{} {}", pr.number, pr.title))
                                .hover(|s| s.bg(color(p.control_transparent_bg_hover))),
                            self.subject.account,
                            route,
                        )
                        .into_any_element()
                    };
                    rows = rows.child(row);
                }
                Slot::Folded(hidden) => {
                    let s = if hidden == 1 { "" } else { "s" };
                    let label = format!("Show {hidden} more pull request{s}");
                    let fold = hstack(8.)
                        .id(("stack-fold", hidden))
                        .role(Role::Button)
                        .aria_label(label.clone())
                        .px(px(12.))
                        .py(px(6.))
                        .border_b_1()
                        .border_color(color(p.border_muted))
                        .text_size(px(12.))
                        .text_color(color(p.fg_accent))
                        .cursor_pointer()
                        .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.stack_expanded = true;
                            this.list.remeasure();
                            cx.notify();
                        }))
                        .child(octicon(Octicon::Unfold, p.fg_accent).size(px(14.)))
                        .child(label);
                    rows = rows.child(fold);
                }
            }
        }

        let base = hstack(8.)
            .px(px(12.))
            .py(px(6.))
            .text_size(px(12.))
            .text_color(color(p.fg_muted))
            .child(octicon(Octicon::GitBranch, p.fg_muted).size(px(14.)))
            .child(stack.base_ref_name.clone());

        vstack(0.)
            .rounded(px(6.))
            .border_1()
            .border_color(color(p.border_default))
            .bg(color(p.bg_default))
            .overflow_hidden()
            .child(header)
            .child(rows)
            .child(base)
            .into_any_element()
    }
}

struct AddToStackDialog {
    account: u64,
    repo: String,
    stack_number: u64,
    top_head: String,
    in_stack: Vec<u64>,
    want: Want,
}

impl Render for AddToStackDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let hub_read = hub(cx).read(cx);
        let key = self.want.key();
        let state = hub_read.engine.page_state(self.account, &key);
        let loaded = hub_read.saved::<Vec<PullRequest>>(self.account, &self.want);
        if let Some(pulls) = loaded {
            let candidates = addable_pulls(&self.repo, &self.top_head, &self.in_stack, &pulls);
            if candidates.is_empty() {
                return div()
                    .py(px(12.))
                    .text_color(color(p.fg_muted))
                    .child(format!("No open pull requests are based on {}.", self.top_head))
                    .into_any_element();
            }
            let account = self.account;
            let repo = self.repo.clone();
            let stack_number = self.stack_number;
            let rows = candidates.into_iter().map(|pr| {
                let num = pr.number;
                let title = pr.title.clone();
                let repo = repo.clone();
                hstack(8.)
                    .id(("add-stack-pr", num))
                    .role(Role::Button)
                    .aria_label(format!("Add #{num} {title} to stack"))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        let change = StackChange::Add { stack: stack_number, pull_requests: vec![num] };
                        let action = Action::Stack { repo: repo.clone(), change };
                        let _ = hub(cx).read(cx).engine.act(account, action);
                    })
                    .child(octicon(Octicon::GitPullRequest, p.fg_open))
                    .child(div().text_color(color(p.fg_muted)).child(format!("#{num}")))
                    .child(div().flex_1().min_w_0().truncate().child(title))
            });
            return vstack(4.).children(rows).into_any_element();
        }
        if let Some(error) = state.error {
            return hstack(8.)
                .py(px(12.))
                .text_color(color(p.fg_danger))
                .child(octicon(Octicon::Alert, p.fg_danger))
                .child(div().flex_1().min_w_0().child(error))
                .into_any_element();
        }
        hstack(8.)
            .py(px(12.))
            .text_color(color(p.fg_muted))
            .child(Spinner::new())
            .child("Loading pull requests…")
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use github::graph::{Nodes, PullStack, PullStackEntry, StackPull};

    use super::*;

    fn entry(position: u64, number: u64) -> Option<PullStackEntry> {
        Some(PullStackEntry {
            position,
            pull_request: Some(StackPull {
                number,
                title: format!("PR #{number}"),
                state: "OPEN".into(),
                ..Default::default()
            }),
        })
    }

    #[test]
    fn stack_orders_top_to_bottom_and_folds_above_eight_around_current() {
        let stack = PullStack {
            number: 1,
            size: 3,
            base_ref_name: "main".into(),
            entries: Nodes { nodes: vec![entry(1, 51), entry(3, 53), entry(2, 52)] },
            ..Default::default()
        };
        let ordered: Vec<u64> = entries_top_to_bottom(&stack).iter().map(|p| p.number).collect();
        assert_eq!(ordered, vec![53, 52, 51]);

        assert_eq!(visible_slots(8, Some(4), false).len(), 8);
        let folded = visible_slots(12, Some(6), false);
        assert_eq!(
            folded,
            vec![
                Slot::Entry(0),
                Slot::Folded(3),
                Slot::Entry(4),
                Slot::Entry(5),
                Slot::Entry(6),
                Slot::Entry(7),
                Slot::Entry(8),
                Slot::Folded(2),
                Slot::Entry(11),
            ]
        );
        assert_eq!(visible_slots(12, Some(6), true).len(), 12);
    }
}
