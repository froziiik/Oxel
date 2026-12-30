//! The toolbar above the Files changed tab.

use gpui_kit::{prelude::*, *};
use ui::{ActiveLook, Button, ButtonVariants, Disableable, DropdownMenu, Octicon, PopupMenuItem, color};

use crate::{
    bits::{counter, gutter, hstack, icon_button},
    diff_look,
    thread::{ThreadPage, model::LineThread},
};

/// Height of the bar above the files.
pub(super) const BAR: Pixels = px(48.);

impl ThreadPage {
    pub(super) fn files_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = cx.palette();
        let state = self.files.as_ref().expect("drawing files");
        let total = state.files.len();
        let viewed = state.viewed;
        let drafts = state.drafts.len() + self.model.pending_count as usize;
        let narrow = window.viewport_size().width < px(960.);
        let renamed_notice = (!narrow && state.filter.hide_renamed).then(|| {
            hstack(6.)
                .flex_none()
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(color(p.fg_muted))
                        .child(super::filter::renamed_hidden_label(state.hidden_renamed)),
                )
                .child(
                    Button::new("show-renamed")
                        .small()
                        .ghost()
                        .label("Show renamed")
                        .accessibility_label("Show renamed files")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.change_filter(|f| f.hide_renamed = false, cx);
                        })),
                )
        });
        hstack(12.)
            .absolute()
            .top(self.covered())
            .left_0()
            .right_0()
            .h(BAR)
            .bg(color(p.bg_default))
            .pl(gutter(window) - px(6.))
            .pr(gutter(window))
            .border_b_1()
            .border_color(color(p.border_default))
            .child(icon_button("tree", Octicon::SidebarCollapse, "Show or hide the file list", p).on_click(
                cx.listener(|this, _, _, cx| {
                    if let Some(state) = &mut this.files {
                        state.show_tree = !state.show_tree;
                        state.tree_override = Some(state.show_tree);
                        state.list.remeasure();
                    }
                    cx.notify();
                }),
            ))
            .child(self.commits_menu(cx))
            .child(self.filter_menu(narrow, cx))
            .children(renamed_notice)
            .children(state.quiet.then(|| {
                let hidden: usize =
                    state.files.iter().map(|f| diff_look::hidden_whitespace_lines(&f.sent, &f.diff)).sum();
                // A reviewer could miss a change otherwise.
                Button::new("whitespace-hidden")
                    .small()
                    .ghost()
                    .label(diff_look::whitespace_label(hidden))
                    .disabled(self.is_on_lines() || state.news)
                    .tooltip("Show them again")
                    .on_click(cx.listener(|this, _, _, cx| this.set_quiet(false, cx)))
            }))
            .children(self.owner_errors(cx))
            .child(div().flex_1())
            .children(self.conversations_menu(cx))
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .child(format!("{viewed} of {total} viewed")),
            )
            .when(viewed < total, |d| {
                d.child(
                    icon_button("next-unviewed", Octicon::ArrowDown, "Next unviewed file", p)
                        .on_click(cx.listener(|this, _, _, cx| this.next_unviewed(cx))),
                )
            })
            .child(self.look_menu(cx))
            .child(
                hstack(6.).children((drafts > 0).then(|| counter(drafts, p))).child(
                    Button::new("review-changes")
                        .primary()
                        .label("Review changes")
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_review(window, cx))),
                ),
            )
    }
    /// Every conversation on lines, the open ones first.
    fn conversations_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let threads = &self.model.threads;
        let mut order: Vec<usize> = (0..threads.len()).filter(|&t| !threads[t].posts.is_empty()).collect();
        if order.is_empty() {
            return None;
        }
        order.sort_by_key(|&t| (threads[t].resolved, threads[t].outdated));
        let open = order.iter().filter(|&&t| !threads[t].resolved).count();
        let item = |&t: &usize| {
            let (thread, post) = (&threads[t], &threads[t].posts[0]);
            let name = thread.path.rsplit('/').next().unwrap_or_default();
            let place = thread.line.map(|line| format!("{name}:{line}")).unwrap_or(name.into());
            let said = post.source.lines().next().unwrap_or_default();
            let state = match thread {
                LineThread { resolved: true, .. } => " (resolved)",
                LineThread { outdated: true, .. } => " (outdated)",
                _ => "",
            };
            (thread.root, format!("{place}{state}  {}: {said}", post.user.login))
        };
        let items: Vec<(u64, String)> = order.iter().map(item).collect();
        let view = cx.entity().downgrade();
        let resolved: Vec<u64> = threads.iter().filter(|t| t.resolved).map(|t| t.root).collect();
        let shown = resolved.iter().all(|root| self.unfolded.contains(root));
        let label = if open == 0 { "Conversations".to_string() } else { format!("Conversations {open}") };
        Some(Button::new("conversations-menu").small().label(label).dropdown_caret(true).dropdown_menu(
            move |menu, _, _| {
                let mut menu = menu.scrollable(true).max_h(px(420.)).max_w(px(480.));
                if !resolved.is_empty() {
                    let (view, resolved) = (view.clone(), resolved.clone());
                    let words = if shown { "Hide resolved conversations" } else { "Show resolved conversations" };
                    let item = PopupMenuItem::new(words).on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            match shown {
                                true => this.unfolded.clear(),
                                false => this.unfolded.extend(&resolved),
                            }
                            this.arrange(cx);
                        });
                    });
                    menu = menu.item(item).separator();
                }
                items.iter().fold(menu, |menu, (root, label)| {
                    let (view, root) = (view.clone(), *root);
                    menu.item(PopupMenuItem::new(label.clone()).on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            if let Some(thread) = this.model.threads.iter().position(|t| t.root == root) {
                                this.go_to_line(thread, window, cx);
                            }
                        });
                    }))
                })
            },
        ))
    }

    fn look_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = self.files.as_ref().expect("drawing files");
        let (split, quiet, busy) = (state.split, state.quiet, self.is_on_lines() || state.news);
        let notes = state.show_notes;
        let view = cx.entity().downgrade();
        Button::new("diff-settings").small().icon(Octicon::Gear).tooltip("Diff settings").dropdown_menu(
            move |menu, _, _| {
                let mode = |name: &'static str, to: bool| {
                    let view = view.clone();
                    PopupMenuItem::new(name).checked(split == to).on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| this.set_split(to, cx));
                    })
                };
                let (view, other) = (view.clone(), view.clone());
                menu.item(mode("Unified", false))
                    .item(mode("Split", true))
                    .separator()
                    // Lines being written about would lose their place.
                    .item(PopupMenuItem::new("Hide whitespace changes").checked(quiet).disabled(busy).on_click(
                        move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| this.set_quiet(!quiet, cx));
                        },
                    ))
                    .item(PopupMenuItem::new("Show marks of checks").checked(notes).on_click(move |_, _, cx| {
                        let _ = other.update(cx, |this, cx| this.set_show_notes(!notes, cx));
                    }))
            },
        )
    }

    pub(super) fn set_split(&mut self, split: bool, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.files {
            state.split_override = Some(split);
            state.split = split;
        }
        self.arrange_files(cx);
    }
}
