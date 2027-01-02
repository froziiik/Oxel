//! The worktrees of a clone: what is in each, new ones, and removing them.

use std::path::{Path, PathBuf};

use git::{Operation, Repo, Unsaved, Worktree, WorktreeFrom, folder_size};
use gpui_kit::{prelude::*, *};
use ui::{
    ActiveLook, Button, ButtonVariant, ButtonVariants, Disableable, DropdownMenu, Octicon, WindowExt, color, menu_item,
    octicon,
};

use super::{
    BusyOp, LocalPage,
    gone::Gone,
    remotes::{AT_WORK, counted, listed},
    util::{display_path, expand_tilde},
};
use crate::{
    Route,
    bits::{hstack, strong, tag, vstack},
    code::format_bytes,
    hub,
    releases::{Field, ask_for},
};

/// What a row says about a worktree's folder, read in the background.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TreeFacts {
    path: PathBuf,
    changes: usize,
    /// Reading it goes through all files, so it's read once.
    size: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Start {
    Branch,
    NewBranch,
    Pull,
}

/// `~/code/rocket-fix-login` for the branch `fix/login` of `~/code/rocket`.
fn folder_for(main: &Path, branch: &str) -> PathBuf {
    let name = main.file_name().unwrap_or_default().to_string_lossy();
    let branch: String =
        branch.chars().map(|c| if c.is_alphanumeric() || "-_.".contains(c) { c } else { '-' }).collect();
    main.with_file_name(format!("{name}-{branch}"))
}

/// What would be lost with a worktree, for the dialog before removing it.
fn losses(unsaved: &Unsaved) -> String {
    let mut lines = Vec::new();
    if !unsaved.files.is_empty() {
        let count = counted(unsaved.files.len(), "file isn't committed", "files aren't committed");
        lines.push(format!("{count}: {}.", listed(&unsaved.files, 6)));
    }
    if unsaved.commits > 0 {
        let count = counted(unsaved.commits, "commit is", "commits are");
        lines.push(format!("{count} on no branch."));
    }
    let unfinished = unsaved.operation.as_ref().map(|operation| match operation {
        Operation::Merge => "A merge",
        Operation::Rebase { .. } => "A rebase",
        Operation::Patches { .. } => "Applying patches",
        Operation::CherryPick => "A cherry-pick",
        Operation::Revert => "A revert",
        Operation::Bisect => "A search for a bad commit",
    });
    lines.extend(unfinished.map(|what| format!("{what} isn't finished. Undo doesn't bring that state back.")));
    if !unsaved.ignored.is_empty() {
        let names = listed(&unsaved.ignored, 6);
        lines.push(format!("Files that git ignores go for good, Undo doesn't bring them back: {names}."));
    }
    match lines.is_empty() {
        true => ui::mac!("Its folder goes from this Mac. The branch and its commits stay.").into(),
        false => lines.join("\n\n"),
    }
}

impl LocalPage {
    /// Reads what is in each worktree, while their list is on screen.
    pub(super) fn read_worktrees(&mut self, cx: &mut Context<Self>) {
        let known = self.tree_facts.clone();
        let trees = self.worktrees.clone();
        let work = cx.background_spawn(async move {
            let there = trees.into_iter().filter(|t| t.prunable.is_none());
            let facts = there.map(|tree| {
                let status = Repo::open(&tree.path).and_then(|repo| repo.status());
                let size = known.iter().find(|f| f.path == tree.path).and_then(|f| f.size);
                TreeFacts { changes: status.map_or(0, |s| s.files.len()), size, path: tree.path }
            });
            facts.collect::<Vec<_>>()
        });
        self.reading_trees = Some(cx.spawn(async move |this, cx| {
            let facts = work.await;
            let unsized_ones: Vec<_> = facts.iter().filter(|f| f.size.is_none()).map(|f| f.path.clone()).collect();
            let shown = this.update(cx, |this, cx| {
                this.tree_facts = facts;
                cx.notify();
            });
            if shown.is_err() {
                return;
            }
            // Slow with a big build folder, so each shows when it's there.
            for path in unsized_ones {
                let folder = path.clone();
                let size = cx.background_spawn(async move { folder_size(&folder) }).await;
                let shown = this.update(cx, |this, cx| {
                    if let Some(facts) = this.tree_facts.iter_mut().find(|f| f.path == path) {
                        facts.size = Some(size);
                    }
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
            }
        }));
    }

    fn new_worktree(&mut self, start: Start, window: &mut Window, cx: &mut Context<Self>) {
        let folder = Field { label: "Folder", hint: "Empty for one beside this clone", value: String::new() };
        let (title, mut fields) = match start {
            Start::Branch => {
                ("Open a branch in its own folder", vec![Field { label: "Branch", hint: "main", value: String::new() }])
            }
            Start::NewBranch => {
                let from = self.status.as_ref().and_then(|s| s.head.branch.clone()).unwrap_or_default();
                let name = Field { label: "New branch", hint: "fix-login", value: String::new() };
                ("Start a branch in its own folder", vec![name, Field { label: "From", hint: "main", value: from }])
            }
            Start::Pull => {
                let number = Field { label: "Number", hint: "42", value: String::new() };
                let remote = Field { label: "Remote", hint: "origin", value: self.default_remote() };
                ("Open a pull request in its own folder", vec![number, remote])
            }
        };
        fields.push(folder);
        let view = cx.weak_entity();
        let go = move |values: &[String], cx: &mut App| {
            let (first, second, folder) = match values {
                [first, folder] => (first.clone(), String::new(), folder.clone()),
                [first, second, folder] => (first.clone(), second.clone(), folder.clone()),
                _ => return None,
            };
            view.update(cx, |this, cx| this.make_worktree(start, first, second, &folder, cx)).unwrap_or(None)
        };
        ask_for(title, "Create worktree", fields, go, window, cx);
    }

    /// Says what is wrong, or starts.
    fn make_worktree(
        &mut self,
        start: Start,
        first: String,
        second: String,
        folder: &str,
        cx: &mut Context<Self>,
    ) -> Option<&'static str> {
        if self.busy.is_some() {
            return Some(AT_WORK);
        }
        let first = first.trim_start_matches('#').to_owned();
        let named = |name: &str| !name.is_empty() && !name.starts_with('-') && !name.contains(char::is_whitespace);
        let (from, called) = match start {
            Start::Pull => {
                let Ok(number) = first.parse() else { return Some("Say the number of the pull request.") };
                if !named(&second) {
                    return Some("Say which remote the pull request is on.");
                }
                (WorktreeFrom::Pull { remote: second, number, head: None }, format!("pr-{number}"))
            }
            _ if !named(&first) || !second.is_empty() && !named(&second) => {
                return Some("Git doesn't take this name for a branch.");
            }
            Start::Branch => (WorktreeFrom::Branch(first.clone()), first),
            Start::NewBranch => {
                let start = Some(second).filter(|s| !s.is_empty());
                (WorktreeFrom::NewBranch { name: first.clone(), start }, first)
            }
        };
        let main = self.worktrees.first().map_or(&self.path, |main| &main.path);
        let folder = match folder {
            "" => folder_for(main, &called),
            folder => expand_tilde(folder, std::env::home_dir().as_deref()),
        };
        if !folder.is_absolute() {
            return Some("The folder needs its whole path, such as ~/code/rocket-fix.");
        }
        self.run_mutation(BusyOp::Worktree, false, move |repo| repo.add_worktree(&folder, &from), cx);
        None
    }

    /// Looks what isn't saved there, then asks.
    fn ask_to_remove_worktree(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let folder = path.clone();
        let look = move |_: &Repo| Repo::open(&folder)?.unsaved();
        let then = move |unsaved: Unsaved, window: &mut Window, cx: &mut Context<Self>| {
            let view = cx.weak_entity();
            let (text, lose) = (losses(&unsaved), unsaved.any());
            window.open_alert_dialog(cx, move |dialog, _, _| {
                let (view, path) = (view.clone(), path.clone());
                dialog
                    .title(format!("Remove {}?", display_path(&path)))
                    .description(text.clone())
                    .show_cancel(true)
                    .ok_text(if lose { "Remove with changes" } else { "Remove" })
                    .ok_variant(ButtonVariant::Danger)
                    .on_ok(move |_, _, cx| {
                        let path = path.clone();
                        let _ = view.update(cx, |this, cx| {
                            let away = move |repo: &Repo| repo.remove_worktree(&path, lose).map(Gone::Worktree);
                            this.take_away(BusyOp::Worktree, away, cx);
                        });
                        true
                    })
            });
        };
        self.look_first(BusyOp::Worktree, look, then, window, cx);
    }

    fn ask_to_forget_worktrees(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let missing = self.worktrees.iter().filter(|t| t.prunable.is_some() && !t.locked);
        let missing: Vec<_> = missing.map(|t| display_path(&t.path)).collect();
        let view = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let text = format!(
                "{}. If one is on a disk that isn't connected now, lock it instead. Branches stay.",
                listed(&missing, 6)
            );
            dialog
                .title(format!("Forget {}?", counted(missing.len(), "missing worktree", "missing worktrees")))
                .description(text)
                .show_cancel(true)
                .ok_text("Forget")
                .on_ok(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.run_mutation(BusyOp::Worktree, false, Repo::prune_worktrees, cx);
                    });
                    true
                })
        });
    }

    fn lock_worktree(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        let why = Field { label: "Why", hint: "Optional, such as: on the external disk", value: String::new() };
        let go = move |values: &[String], cx: &mut App| {
            let (path, why) = (path.clone(), values[0].clone());
            let lock = |this: &mut Self, cx: &mut Context<Self>| {
                if this.busy.is_some() {
                    return Some(AT_WORK);
                }
                this.run_mutation(BusyOp::Worktree, false, move |repo| repo.lock_worktree(&path, &why), cx);
                None
            };
            view.update(cx, lock).unwrap_or(None)
        };
        ask_for("Keep this worktree from being removed", "Lock", vec![why], go, window, cx);
    }

    pub(super) fn render_worktrees(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let busy = self.busy.is_some();
        let view = cx.weak_entity();
        let new = Button::new("new-worktree")
            .primary()
            .icon(Octicon::Plus)
            .label("New worktree")
            .loading(self.busy == Some(BusyOp::Worktree))
            .disabled(busy)
            .dropdown_menu(move |menu, _, _| {
                let item = |words: &'static str, icon, start| {
                    let view = view.clone();
                    menu_item(words, icon).on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| this.new_worktree(start, window, cx));
                    })
                };
                menu.item(item("With a new branch…", Octicon::Plus, Start::NewBranch))
                    .item(item("From a branch…", Octicon::GitBranch, Start::Branch))
                    .item(item("From a pull request…", Octicon::GitPullRequest, Start::Pull))
            });
        let missing = self.worktrees.iter().any(|t| t.prunable.is_some() && !t.locked);
        let head = hstack(8.)
            .px(px(16.))
            .py(px(10.))
            .border_b_1()
            .border_color(color(p.border_muted))
            .child(new)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .child("More folders of this repository, each with its own branch."),
            )
            .when(missing, |d| {
                d.child(
                    Button::new("forget-worktrees")
                        .label("Forget missing ones…")
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| this.ask_to_forget_worktrees(window, cx))),
                )
            });
        let rows: Vec<_> =
            self.worktrees.iter().enumerate().map(|(i, tree)| self.render_worktree(i, tree, cx)).collect();
        let list = vstack(0.).child(head).children(rows);
        div().id("worktrees-scroll").size_full().overflow_y_scroll().child(list).into_any_element()
    }

    fn render_worktree(&self, i: usize, tree: &Worktree, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let busy = self.busy.is_some();
        // Git names folders without links in them, and the page may have been opened through one.
        let here = self.repo.as_deref().is_some_and(|repo| git::same_folder(repo.path(), &tree.path));
        let missing = tree.prunable.is_some();
        let short = tree.oid.as_deref().map(|oid| oid[..oid.len().min(7)].to_owned()).unwrap_or_default();
        let facts = self.tree_facts.iter().find(|f| f.path == tree.path);
        let facts = facts.map(|f| {
            let changes = match f.changes {
                0 => "nothing to commit".into(),
                n => counted(n, "changed file", "changed files"),
            };
            f.size.map_or(changes.clone(), |size| format!("{changes} · {}", format_bytes(size)))
        });
        let small = |text: String| div().text_size(px(12.)).text_color(color(p.fg_muted)).child(text);
        let lock = match &tree.lock_reason {
            Some(why) => format!("Locked: {why}"),
            None => "Locked".into(),
        };
        let name = tree.branch.clone().unwrap_or_else(|| "No branch".into());
        let title = hstack(6.)
            .min_w_0()
            .flex_wrap()
            .child(strong(name))
            .child(small(short).font_family(cx.look().code_font.clone()))
            .when(here, |d| d.child(tag("This one", p.fg_accent, p.border_accent_emphasis)))
            .when(tree.main, |d| d.child(tag("Main folder", p.fg_muted, p.border_default)))
            .when(tree.locked, |d| d.child(tag(lock, p.fg_attention, p.border_attention_muted)))
            .when(missing, |d| d.child(tag("Folder is missing", p.fg_danger, p.border_danger_muted)));
        let path = small(display_path(&tree.path)).truncate().font_family(cx.look().code_font.clone());
        let open = tree.path.clone();
        let (view, menu_of) = (cx.weak_entity(), tree.clone());
        hstack(10.)
            .px(px(16.))
            .py(px(8.))
            .border_b_1()
            .border_color(color(p.border_muted))
            .child(octicon(Octicon::FileDirectory, p.fg_muted))
            .child(vstack(2.).flex_1().min_w_0().child(title).child(path).children(facts.map(small)))
            .when(!here && !missing, |d| {
                d.child(Button::new(("wt-open", i)).xsmall().label("Open").on_click(move |_, _, cx| {
                    let route = Route::Local { path: open.clone() };
                    hub(cx).clone().update(cx, |hub, cx| hub.open(0, route, false, cx));
                }))
            })
            .child(
                Button::new(("wt-menu", i))
                    .xsmall()
                    .ghost()
                    .icon(Octicon::KebabHorizontal)
                    .accessibility_label("More for this worktree")
                    .disabled(busy)
                    .dropdown_menu(move |mut menu, _, _| {
                        let path = menu_of.path.clone();
                        if !missing {
                            let folder = path.clone();
                            menu = menu.item(menu_item(ui::mac!("Show in Finder"), Octicon::FileDirectory).on_click(
                                move |_, _, cx| {
                                    cx.reveal_path(&folder);
                                },
                            ));
                        }
                        if menu_of.main {
                            return menu;
                        }
                        let (view, folder) = (view.clone(), path.clone());
                        if menu_of.locked {
                            return menu.item(menu_item("Unlock", Octicon::Unlock).on_click(move |_, _, cx| {
                                let folder = folder.clone();
                                let _ = view.update(cx, |this, cx| {
                                    let unlock = move |repo: &Repo| repo.unlock_worktree(&folder);
                                    this.run_mutation(BusyOp::Worktree, false, unlock, cx);
                                });
                            }));
                        }
                        let remove = view.clone();
                        menu = menu.item(menu_item("Lock…", Octicon::Lock).on_click(move |_, window, cx| {
                            let folder = folder.clone();
                            let _ = view.update(cx, |this, cx| this.lock_worktree(folder, window, cx));
                        }));
                        if here || missing {
                            return menu;
                        }
                        menu.item(menu_item("Remove…", Octicon::Trash).on_click(move |_, window, cx| {
                            let path = path.clone();
                            let _ = remove.update(cx, |this, cx| this.ask_to_remove_worktree(path, window, cx));
                        }))
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn a_folder_beside_the_clone() {
        assert_eq!(folder_for(Path::new("/code/rocket"), "fix/login page"), Path::new("/code/rocket-fix-login-page"));
        assert_eq!(folder_for(Path::new("/code/rocket"), "../../x"), Path::new("/code/rocket-..-..-x"));
    }

    #[test]
    fn the_dialog_names_what_is_lost() {
        let nothing = losses(&Unsaved::default());
        assert!(nothing.contains("branch and its commits stay"), "{nothing}");
        let files: Vec<String> = (1..=8).map(|n| format!("{n}.txt")).collect();
        let some =
            losses(&Unsaved { files, ignored: vec![".env".into()], commits: 1, operation: Some(Operation::Merge) });
        for part in
            ["8 files aren't committed: 1.txt", "6.txt and 2 more", "1 commit is on no branch", "A merge", ".env"]
        {
            assert!(some.contains(part), "{part} in {some}");
        }
    }
}
