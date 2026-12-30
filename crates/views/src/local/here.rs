//! Settings and files that belong to this clone.

use super::{
    BusyOp, LocalPage,
    extent::Contents,
    util::{display_path, open_in_editor},
};
use crate::{
    bits::{hstack, strong, vstack},
    hub,
};
use git::{HOOKS, HookState, Hooks, Identity, PullWay, Repo, Signing, Space};
use gpui_kit::{prelude::*, *};
use std::path::PathBuf;
use ui::{ActiveLook, Button, ButtonVariants, Disableable, Input, InputState, WindowExt};

#[derive(Default)]
pub(super) struct Here {
    pub(super) data: Option<Data>,
    inputs: Option<(Entity<InputState>, Entity<InputState>)>,
    started: bool,
}

pub(super) struct Data {
    identity: Identity,
    way: Option<PullWay>,
    signing: Signing,
    hooks: Hooks,
    pub(super) contents: Contents,
    ignored: Vec<String>,
    exclude: PathBuf,
    pub(super) space: Space,
    pub(super) memory: super::memory::Known,
}

impl Data {
    fn read(repo: &Repo) -> git::Result<Self> {
        Ok(Self {
            identity: repo.identity()?,
            way: repo.pull_way()?,
            signing: repo.signing()?,
            hooks: repo.hooks()?,
            contents: Contents::read(repo)?,
            ignored: repo.ignored_files()?,
            exclude: repo.exclude_file()?,
            space: repo.space()?,
            memory: super::memory::Known::read(repo)?,
        })
    }
}

impl Here {
    pub(super) fn reload(&mut self) {
        self.started = false;
    }
}

impl LocalPage {
    pub(super) fn render_here(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.here.started && self.busy.is_none() && self.repo.is_some() {
            self.here.started = true;
            self.look_first(
                BusyOp::Here,
                Data::read,
                |data, window, cx| {
                    cx.defer_in(window, move |this, window, cx| {
                        if this.here.data.as_ref().is_none_or(|old| old.identity != data.identity) {
                            let mut input = |usual: &Option<String>, own: &Option<String>| {
                                cx.new(|cx| {
                                    InputState::new(window, cx)
                                        .placeholder(usual.clone().unwrap_or_default())
                                        .default_value(own.clone().unwrap_or_default())
                                })
                            };
                            let id = &data.identity;
                            this.here.inputs =
                                Some((input(&id.usual_name, &id.own_name), input(&id.usual_email, &id.own_email)));
                        }
                        this.here.data = Some(data);
                        cx.notify();
                    });
                },
                window,
                cx,
            );
        }
        let (Some(data), Some((name, email))) = (&self.here.data, &self.here.inputs) else {
            return div()
                .p(px(16.))
                .child(if self.error.is_some() { "Couldn’t read this clone." } else { "Reading this clone…" })
                .into_any_element();
        };
        let busy = self.busy.is_some();
        let save =
            Button::new("save-who").small().label("Save").disabled(busy).on_click(cx.listener(|this, _, _, cx| {
                let Some((name, email)) = &this.here.inputs else { return };
                let (name, email) = (name.read(cx).value(), email.read(cx).value());
                this.run_mutation(BusyOp::Here, false, move |repo| repo.set_identity(Some(&name), Some(&email)), cx);
            }));
        let mut pull = hstack(8.).child(strong("Pull"));
        for (label, way) in [
            ("Use Oxel’s setting", None),
            ("Merge", Some(PullWay::Merge)),
            ("Rebase", Some(PullWay::Rebase)),
            ("Only fast-forward", Some(PullWay::FastForward)),
        ] {
            pull = pull.child(
                Button::new(label).small().label(label).when(data.way == way, |b| b.primary()).disabled(busy).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.run_mutation(BusyOp::Here, false, move |repo| repo.set_pull_way(way), cx);
                    }),
                ),
            );
        }
        let mut ignored = hstack(8.).child(strong("Ignored files"));
        for (label, path) in [("Edit .gitignore", self.path.join(".gitignore")), ("Edit exclude", data.exclude.clone())]
        {
            ignored = ignored.child(Button::new(label).small().label(label).disabled(busy).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.edit_local(path.clone(), true, cx);
                },
            )));
        }
        vstack(20.)
            .id("this-mac")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(20.))
            .child(
                vstack(8.).child(strong("Who commits here")).child(
                    hstack(8.)
                        .child("Name")
                        .child(div().flex_1().child(Input::new(name)))
                        .child("Email")
                        .child(div().flex_1().child(Input::new(email)))
                        .child(save),
                ),
            )
            .child(self.signing_rows(&data.signing, busy, cx))
            .child(pull)
            .child(self.memory_rows(&data.memory, busy, cx))
            .child(data.contents.rows(busy, cx))
            .child(self.tidy_rows(&data.space, busy, cx))
            .child(self.hook_rows(&data.hooks, cx))
            .child(
                vstack(6.)
                    .child(ignored)
                    .when(data.ignored.is_empty(), |d| d.child("No ignored files."))
                    .children(data.ignored.clone()),
            )
            .into_any_element()
    }

    fn edit_local(&mut self, path: PathBuf, create: bool, cx: &mut Context<Self>) {
        let editor = hub(cx).read(cx).settings.git.editor.clone();
        self.run_mutation(
            BusyOp::Edit,
            false,
            move |_| {
                if create && !path.exists() {
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::File::create_new(&path)?;
                }
                open_in_editor(&editor, &path, None).map_err(git::GitError::InvalidInput)
            },
            cx,
        );
    }

    fn hook_rows(&self, hooks: &Hooks, cx: &Context<Self>) -> Div {
        let mut rows = vstack(8.).child(strong("Hooks")).child(display_path(&hooks.folder));
        if hooks.shared {
            rows = rows.child("Other repositories use this folder too. Hooks here are read-only.");
        }
        let busy = self.busy.is_some();
        for (i, name) in HOOKS.into_iter().enumerate() {
            let hook = hooks.list.iter().find(|h| h.name == name);
            if hooks.shared && hook.is_none() {
                continue;
            }
            let mut row = hstack(8.).child(div().w(px(180.)).child(name));
            if let Some(hook) = hook {
                let label = match hook.state {
                    HookState::On => "on",
                    HookState::Off => "off",
                    HookState::Example => "example",
                };
                row = row.child(div().flex_1().child(label));
                if !hooks.shared {
                    let path = hook.path.clone();
                    row = row.child(
                        Button::new(("edit-hook", i))
                            .small()
                            .label("Edit")
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| this.edit_local(path.clone(), false, cx))),
                    );
                }
            } else {
                row = row.child(div().flex_1());
            }
            if !hooks.shared {
                let state = hook.map(|h| h.state);
                let label = match state {
                    Some(HookState::On) => "Switch off",
                    Some(HookState::Off) => "Switch on…",
                    _ => "Write one",
                };
                row = row.child(Button::new(("hook", i)).small().label(label).disabled(busy).on_click(cx.listener(
                    move |this, _, window, cx| match state {
                        Some(HookState::On) => {
                            this.run_mutation(BusyOp::Here, false, move |repo| repo.switch_hook_off(name), cx)
                        }
                        Some(HookState::Off) => this.ask_hook(name, window, cx),
                        _ => {
                            let editor = hub(cx).read(cx).settings.git.editor.clone();
                            this.run_mutation(
                                BusyOp::Here,
                                false,
                                move |repo| {
                                    let path = repo.new_hook(name)?;
                                    open_in_editor(&editor, &path, None).map_err(git::GitError::InvalidInput)
                                },
                                cx,
                            );
                        }
                    },
                )));
            }
            rows = rows.child(row);
        }
        rows
    }

    fn ask_hook(&mut self, name: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let read = move |repo: &Repo| {
            let hooks = repo.hooks()?;
            let hook = hooks
                .list
                .iter()
                .find(|h| !hooks.shared && h.name == name && h.state == HookState::Off)
                .ok_or_else(|| git::GitError::InvalidInput("The hook changed. Look again.".into()))?;
            Ok(std::fs::read(&hook.path)?)
        };
        self.look_first(
            BusyOp::Here,
            read,
            move |bytes, window, cx| {
                let page = cx.weak_entity();
                let text = match String::from_utf8(bytes.clone()) {
                    Ok(text) => shown(&text),
                    Err(_) => bytes.escape_ascii().to_string(),
                };
                window.open_dialog(cx, move |dialog, _, cx| {
                    let (page, bytes) = (page.clone(), bytes.clone());
                    let go = Button::new("enable-hook").danger().label("Switch on").on_click(move |_, window, cx| {
                        let bytes = bytes.clone();
                        let _ = page.update(cx, |this, cx| {
                            this.run_mutation(BusyOp::Here, false, move |repo| repo.switch_hook_on(name, &bytes), cx);
                        });
                        window.close_dialog(cx);
                    });
                    dialog.title(format!("Switch on {name}?")).w(px(640.)).child(
                        vstack(12.)
                            .child("Git will run this file as a program.")
                            .child(ui::guards_horizontal_scroll(
                                div()
                                    .id("hook-code")
                                    .max_h(px(360.))
                                    .overflow_scroll()
                                    .font_family(cx.look().code_font.clone())
                                    .child(text.clone()),
                            ))
                            .child(
                                hstack(8.)
                                    .justify_end()
                                    .child(
                                        Button::new("cancel").label("Cancel").on_click(|_, w, cx| w.close_dialog(cx)),
                                    )
                                    .child(go),
                            ),
                    )
                });
            },
            window,
            cx,
        );
    }
}

/// Signs that would hide or turn around a part of the file are written out.
fn shown(text: &str) -> String {
    let hides = |c: char| {
        (c.is_control() && !matches!(c, '\n' | '\t'))
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    text.chars().map(|c| if hides(c) { c.escape_unicode().to_string() } else { c.to_string() }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn nothing_in_a_hook_is_hidden() {
        assert_eq!(shown("#!/bin/sh\n\techo é\n"), "#!/bin/sh\n\techo é\n");
        assert_eq!(shown("a\u{202e}b\rc"), "a\\u{202e}b\\u{d}c");
    }
}
