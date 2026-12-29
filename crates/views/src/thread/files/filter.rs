//! Which files show: by name, by type, by who owns them.

use std::{collections::BTreeSet, rc::Rc};

use gpui_kit::{prelude::*, *};
use ui::{Button, DropdownMenu, PopupMenuItem};

use super::File;
use crate::thread::ThreadPage;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Filter {
    /// Part of the path, in lower case.
    pub name: String,
    /// Types that don't show.
    pub without: BTreeSet<String>,
    /// Only files the user owns.
    pub mine: bool,
    pub hide_viewed: bool,
    pub hide_removed: bool,
    pub hide_generated: bool,
    pub hide_renamed: bool,
}

/// ".rs", or the whole name of a file without a dot in it.
pub(super) fn kind(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rfind('.').filter(|at| *at > 0).map_or(name, |at| &name[at..])
}

pub(super) fn renamed_hidden_label(count: usize) -> String {
    if count == 1 { "1 renamed file hidden".into() } else { format!("{count} renamed files hidden") }
}

// PullRequestChangedFile does not carry Linguist's generated flag.
fn generated(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    matches!(
        name,
        "Cargo.lock"
            | "package-lock.json"
            | "yarn.lock"
            | "pnpm-lock.yaml"
            | "composer.lock"
            | "Gemfile.lock"
            | "go.sum"
            | "poetry.lock"
            | "uv.lock"
            | "bun.lock"
    ) || [".min.js", ".min.css", ".js.map", ".css.map", ".pb.go", ".pb.cc", ".pb.h", "_pb2.py"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
        || name.contains(".generated.")
        || name.contains(".gen.")
}

impl Filter {
    pub fn passes_without_renamed(&self, file: &File, viewed: bool) -> bool {
        let path = &file.info.filename;
        (self.name.is_empty() || path.to_lowercase().contains(&self.name))
            && !(self.hide_viewed && viewed)
            && !(self.hide_generated && generated(path))
            && !(self.hide_removed && file.info.status == "removed")
            && !(self.mine && !file.mine)
            && (self.without.is_empty() || !self.without.contains(kind(path)))
    }

    pub fn passes(&self, file: &File, viewed: bool) -> bool {
        self.passes_without_renamed(file, viewed) && !(self.hide_renamed && file.info.status == "renamed")
    }

    /// Whether the menu says something. The name has its own field.
    pub fn is_set(&self) -> bool {
        *self != Self { name: self.name.clone(), ..Default::default() }
    }
}

impl ThreadPage {
    fn filter_hides_active_editor(&self, next: &Filter) -> bool {
        let Some(super::Writing { on: super::Target::Lines(lines), .. }) = &self.writing else {
            return false;
        };
        let Some(state) = &self.files else { return false };
        let Some(file) = state.files.get(lines.file) else { return false };
        let viewed = self.model.viewed.contains(&file.info.filename);
        !next.passes(file, viewed)
    }

    pub(super) fn change_filter(&mut self, change: impl FnOnce(&mut Filter), cx: &mut Context<Self>) {
        let Some(next) = self.files.as_ref().map(|state| {
            let mut next = state.filter.clone();
            change(&mut next);
            next
        }) else {
            return;
        };
        if self.filter_hides_active_editor(&next) {
            return;
        }
        if let Some(state) = &mut self.files {
            state.filter = next;
            self.arrange_files(cx);
        }
    }

    pub(super) fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.filter_hides_active_editor(&Filter::default()) {
            return;
        }
        if let Some(state) = &mut self.files {
            state.filter = Filter::default();
            state.name.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.arrange_files(cx);
    }

    pub(super) fn reveal_file_for_thread(&mut self, file_ix: usize, cx: &mut Context<Self>) {
        let Some(state) = &mut self.files else { return };
        let Some(file) = state.files.get(file_ix) else { return };
        let viewed = self.model.viewed.contains(&file.info.filename);
        if state.filter.passes(file, viewed) {
            return;
        }
        let mut changed = false;
        if state.filter.hide_renamed && file.info.status == "renamed" {
            state.filter.hide_renamed = false;
            changed = true;
        }
        if !state.filter.passes(file, viewed) {
            if state.filter.hide_viewed && viewed {
                state.filter.hide_viewed = false;
                changed = true;
            }
            if state.filter.hide_generated && generated(&file.info.filename) {
                state.filter.hide_generated = false;
                changed = true;
            }
            if state.filter.hide_removed && file.info.status == "removed" {
                state.filter.hide_removed = false;
                changed = true;
            }
            if state.filter.mine && !file.mine {
                state.filter.mine = false;
                changed = true;
            }
            if state.filter.without.remove(kind(&file.info.filename)) {
                changed = true;
            }
            if !state.filter.name.is_empty() && !file.info.filename.to_lowercase().contains(&state.filter.name) {
                state.filter.name.clear();
                changed = true;
            }
        }
        if changed {
            self.arrange_files(cx);
        }
    }

    pub(super) fn filter_menu(&self, narrow: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = self.files.as_ref().expect("drawing files");
        let (filter, kinds) = (state.filter.clone(), state.kinds.clone());
        let (mine, hidden_renamed) = (state.has_owners, state.hidden_renamed);
        let editor_file = match &self.writing {
            Some(super::Writing { on: super::Target::Lines(lines), .. }) => {
                state.files.get(lines.file).map(|f| (f.clone(), self.model.viewed.contains(&f.info.filename)))
            }
            _ => None,
        };
        let view = cx.entity().downgrade();
        let label = if narrow && filter.hide_renamed {
            let short = if hidden_renamed == 1 {
                "Filter (1 renamed hidden)".into()
            } else {
                format!("Filter ({hidden_renamed} renamed hidden)")
            };
            SharedString::from(short)
        } else if filter.is_set() {
            "Filter: on".into()
        } else {
            "Filter".into()
        };
        Button::new("filter-menu").small().label(label).dropdown_caret(true).dropdown_menu(move |mut menu, _, _| {
            let blocked_by_editor = |change: &dyn Fn(&mut Filter)| -> bool {
                let Some((file, viewed)) = &editor_file else { return false };
                let mut next = filter.clone();
                change(&mut next);
                !next.passes(file, *viewed)
            };
            let item =
                |label: SharedString, checked: bool, hint: Option<&'static str>, change: Rc<dyn Fn(&mut Filter)>| {
                    let view = view.clone();
                    let blocked = blocked_by_editor(&*change);
                    let mut entry = PopupMenuItem::new(label).checked(checked).disabled(blocked);
                    if blocked {
                        entry = entry.accessibility_label("Finish or cancel this comment first.");
                    } else if let Some(hint) = hint {
                        entry = entry.accessibility_label(hint);
                    }
                    entry.on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| this.change_filter(&*change, cx));
                    })
                };
            menu = menu.scrollable(true).max_h(px(480.));
            if narrow && filter.hide_renamed {
                menu = menu
                    .item(item("Show renamed".into(), false, None, Rc::new(|f| f.hide_renamed = false)))
                    .separator();
            }
            menu = menu
                .item(item("Hide viewed files".into(), filter.hide_viewed, None, Rc::new(|f| f.hide_viewed ^= true)))
                .item(item(
                    "Hide generated files (by name)".into(),
                    filter.hide_generated,
                    None,
                    Rc::new(|f| f.hide_generated ^= true),
                ))
                .item(item("Hide deleted files".into(), filter.hide_removed, None, Rc::new(|f| f.hide_removed ^= true)))
                .item(item(
                    "Hide renamed files".into(),
                    filter.hide_renamed,
                    Some("Hide renamed files. Also hides renames with edits."),
                    Rc::new(|f| f.hide_renamed ^= true),
                ))
                .item(
                    item("Only files I own".into(), filter.mine, None, Rc::new(|f| f.mine ^= true))
                        .disabled((!mine && !filter.mine) || blocked_by_editor(&|f| f.mine ^= true)),
                );
            if kinds.len() > 1 {
                menu = menu.separator().label("Types");
                for (kind, count) in kinds.iter() {
                    let (name, label) = (kind.clone(), format!("{kind}  ({count})"));
                    let toggle = move |f: &mut Filter| {
                        if !f.without.remove(&name) {
                            f.without.insert(name.clone());
                        }
                    };
                    menu = menu.item(item(label.into(), !filter.without.contains(kind), None, Rc::new(toggle)));
                }
            }
            if filter.is_set() {
                let clear = |f: &mut Filter| *f = Filter { name: std::mem::take(&mut f.name), ..Default::default() };
                menu = menu.separator().item(item("Show all files".into(), false, None, Rc::new(clear)));
            }
            menu
        })
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn generated_names_ignore_parent_directories() {
        for name in ["web/yarn.lock", "web/main.min.js", "schema.gen.ts", "out/api.pb.go"] {
            assert!(generated(name));
        }
        for name in ["src.gen.ts/main.rs", "src/generator.rs", "locks/notes.lock"] {
            assert!(!generated(name));
        }
    }
    #[test]
    fn types_come_from_the_name() {
        for (path, expected) in [
            ("src/main.rs", ".rs"),
            ("web/schema.gen.ts", ".ts"),
            ("Makefile", "Makefile"),
            (".gitignore", ".gitignore"),
            ("a.b/LICENSE", "LICENSE"),
        ] {
            assert_eq!(kind(path), expected);
        }
    }

    #[test]
    fn every_part_of_the_filter_has_to_agree() {
        let mut file = super::super::tests::file("src/Main.rs");
        let passes = |filter: Filter, file: &File, viewed: bool| filter.passes(file, viewed);
        assert!(passes(Filter { name: "main".into(), ..Default::default() }, &file, true));
        assert!(!passes(Filter { name: "other".into(), ..Default::default() }, &file, false));
        assert!(!passes(Filter { hide_viewed: true, ..Default::default() }, &file, true));
        assert!(!passes(Filter { without: [".rs".to_string()].into(), ..Default::default() }, &file, false));
        let mine = Filter { mine: true, ..Default::default() };
        assert!(!passes(mine.clone(), &file, false));
        file.mine = true;
        assert!(passes(mine, &file, false));
        file.info.status = "removed".into();
        assert!(!passes(Filter { hide_removed: true, ..Default::default() }, &file, false));
    }
}
