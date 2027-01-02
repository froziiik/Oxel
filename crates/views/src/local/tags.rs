//! Tags in a clone: creating, signing, pushing, deleting and comparing with a remote.

use std::collections::{HashMap, HashSet};

use git::{NewTag, Remote, RemoteTag, Tag};
use gpui_kit::{prelude::*, *};
use ui::{
    ActiveLook, Button, ButtonVariant, ButtonVariants, Checkbox, Disableable, DropdownMenu, Input, Octicon, Tooltip,
    WindowExt, color, menu_item, octicon,
};

use super::{BusyOp, LocalPage, LocalTab, gone::Gone, refs::RefsSubTab, util::ago_unix};
use crate::bits::{hstack, tag, vstack};

const MAX_MENU_REMOTES: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TagRemoteState {
    OnRemote,
    NotOnRemote,
    Different,
}

struct ComparedTags {
    remote: String,
    tags: HashMap<String, String>,
}

enum TagOp {
    Create,
    Push { name: String, remote: String },
    Delete,
}

#[derive(Default)]
pub(crate) struct TagsState {
    pub(super) sign: bool,
    pub(super) at: Option<(String, String)>,
    pending_op: Option<TagOp>,
    clear_form: bool,
    ready_notice: Option<String>,
    compared: Option<ComparedTags>,
    comparing: bool,
    compare_seq: u64,
}

impl TagsState {
    pub(super) fn forget_remote_tags(&mut self) {
        self.compare_seq += 1;
        self.comparing = false;
        self.compared = None;
    }
}

fn short_oid(oid: &str) -> &str {
    &oid[..oid.len().min(7)]
}

fn can_sign_tag(has_key: bool, has_message: bool) -> bool {
    has_key && has_message
}

fn sign_tooltip(has_key: bool, has_message: bool) -> Option<&'static str> {
    if !has_key {
        Some(ui::mac!("Set up signing under This Mac first"))
    } else if !has_message {
        Some("Add a message to sign a tag")
    } else {
        None
    }
}

fn target_label(oid: &str, subject: &str) -> String {
    let short = short_oid(oid);
    let subject = subject.trim();
    if subject.is_empty() { format!("at {short}") } else { format!("at {short} {subject}") }
}

fn first_line(message: &str) -> Option<&str> {
    message.lines().map(str::trim).find(|line| !line.is_empty())
}

fn menu_remotes(remotes: &[Remote]) -> Vec<String> {
    remotes.iter().take(MAX_MENU_REMOTES).map(|r| r.name.clone()).collect()
}

fn push_title(name: &str, remote: &str) -> String {
    format!("Push the tag {name} to {remote}?")
}

fn push_description() -> &'static str {
    "Everybody who can read the repository sees it, and an automation or a release may start from it."
}

fn push_notice(name: &str, remote: &str) -> String {
    format!("Pushed {name} to {remote}.")
}

fn delete_local_title(name: &str) -> String {
    format!("Delete tag {name}?")
}

fn delete_local_description() -> &'static str {
    "You can bring it back with Undo. The tag on a remote stays."
}

fn missing_remote_tag_notice(remote: &str, name: &str) -> String {
    format!("{remote} has no tag {name}.")
}

fn delete_remote_title(name: &str, remote: &str) -> String {
    format!("Delete the tag {name} on {remote}?")
}

fn delete_remote_description(same_object: bool) -> &'static str {
    if same_object {
        "It goes for everybody. Releases that use it become drafts. Undo doesn't bring it back, but you can push it \
         again from here."
    } else {
        "It goes for everybody. Releases that use it become drafts. Undo doesn't bring it back."
    }
}

fn delete_remote_ok(remote: &str) -> String {
    format!("Delete on {remote}")
}

fn compare_button_label(remotes: &[Remote]) -> Option<String> {
    match remotes {
        [] => None,
        [only] => Some(format!("Compare with {}", only.name)),
        _ => Some("Compare with…".into()),
    }
}

fn compare_tag(local: &Tag, remote_tags: &HashMap<String, String>) -> TagRemoteState {
    match remote_tags.get(&local.name) {
        Some(object) if object == &local.object => TagRemoteState::OnRemote,
        Some(_) => TagRemoteState::Different,
        None => TagRemoteState::NotOnRemote,
    }
}

fn remote_state_label(state: TagRemoteState, remote: &str) -> String {
    match state {
        TagRemoteState::OnRemote => format!("on {remote}"),
        TagRemoteState::NotOnRemote => format!("not on {remote}"),
        TagRemoteState::Different => format!("different on {remote}"),
    }
}

fn remote_only_count(local: &[Tag], remote_tags: &HashMap<String, String>) -> usize {
    let names: HashSet<&str> = local.iter().map(|t| t.name.as_str()).collect();
    remote_tags.keys().filter(|name| !names.contains(name.as_str())).count()
}

fn remote_only_line(count: usize, remote: &str) -> Option<String> {
    match count {
        0 => None,
        1 => Some(format!("1 more tag is only on {remote}. Fetch to get it.")),
        n => Some(format!("{n} more tags are only on {remote}. Fetch to get them.")),
    }
}

impl LocalPage {
    pub(super) fn open_tag_at(&mut self, oid: String, subject: String, window: &mut Window, cx: &mut Context<Self>) {
        self.refs.tags.at = Some((oid, subject));
        self.refs.sub = RefsSubTab::Tags;
        self.set_tab(LocalTab::Branches, window, cx);
        self.refs.new_tag_name.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    pub(super) fn finish_tag_op(&mut self, ok: bool) {
        let op = self.refs.tags.pending_op.take();
        if !ok {
            return;
        }
        match op {
            Some(TagOp::Create) => {
                self.refs.tags.clear_form = true;
                self.refs.tags.sign = false;
                self.refs.tags.at = None;
            }
            Some(TagOp::Push { name, remote }) => {
                self.refs.tags.ready_notice = Some(push_notice(&name, &remote));
                self.refs.tags.forget_remote_tags();
            }
            Some(TagOp::Delete) => {
                self.refs.tags.forget_remote_tags();
            }
            None => {}
        }
    }

    pub(super) fn sync_tags(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.refs.tags.clear_form) {
            self.refs.new_tag_name.update(cx, |i, cx| i.set_value("", window, cx));
            self.refs.new_tag_msg.update(cx, |i, cx| i.set_value("", window, cx));
        }
        if let Some(notice) = self.refs.tags.ready_notice.take() {
            cx.defer_in(window, move |_, window, cx| {
                window.push_notification(ui::Notification::success(notice), cx);
            });
        }
    }

    pub(super) fn create_tag(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let name = self.refs.new_tag_name.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let msg = self.refs.new_tag_msg.read(cx).value().trim().to_string();
        let message = (!msg.is_empty()).then_some(msg);
        let has_key = self.form.info.signed.is_some();
        let signed = self.refs.tags.sign && can_sign_tag(has_key, message.is_some());
        let at = self.refs.tags.at.as_ref().map(|(oid, _)| oid.clone()).unwrap_or_else(|| "HEAD".into());
        let new_tag = NewTag { name, at, message, signed };
        self.refs.tags.pending_op = Some(TagOp::Create);
        self.run_mutation(BusyOp::Tag, false, move |repo| repo.new_tag(&new_tag), cx);
    }

    fn confirm_push_tag(&mut self, name: String, remote: String, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        let title = push_title(&name, &remote);
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, name, remote) = (view.clone(), name.clone(), remote.clone());
            dialog.title(title.clone()).description(push_description()).show_cancel(true).ok_text("Push tag").on_ok(
                move |_, _, cx| {
                    let (name, remote) = (name.clone(), remote.clone());
                    let _ = view.update(cx, |this, cx| {
                        if this.busy.is_some() {
                            return;
                        }
                        this.refs.tags.forget_remote_tags();
                        this.refs.tags.pending_op = Some(TagOp::Push { name: name.clone(), remote: remote.clone() });
                        this.run_mutation(BusyOp::Tag, false, move |repo| repo.push_tag(&remote, &name), cx);
                    });
                    true
                },
            )
        });
    }

    fn confirm_delete_tag(&mut self, tag: Tag, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        let title = delete_local_title(&tag.name);
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, tag) = (view.clone(), tag.clone());
            dialog
                .title(title.clone())
                .description(delete_local_description())
                .show_cancel(true)
                .ok_text("Delete tag")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    let tag = tag.clone();
                    let _ = view.update(cx, |this, cx| {
                        if this.busy.is_some() {
                            return;
                        }
                        this.refs.tags.forget_remote_tags();
                        this.refs.tags.pending_op = Some(TagOp::Delete);
                        this.take_away(
                            BusyOp::Tag,
                            move |repo| {
                                repo.remove_tag(&tag)?;
                                Ok(Gone::Tag(tag))
                            },
                            cx,
                        );
                    });
                    true
                })
        });
    }

    fn ask_delete_remote_tag(&mut self, remote: String, tag: Tag, window: &mut Window, cx: &mut Context<Self>) {
        let remote_for_look = remote.clone();
        let look = move |repo: &git::Repo| repo.remote_tags(&remote_for_look);
        let then = move |remote_tags: Vec<RemoteTag>, window: &mut Window, cx: &mut Context<Self>| {
            let Some(found) = remote_tags.into_iter().find(|rt| rt.name == tag.name) else {
                let notice = missing_remote_tag_notice(&remote, &tag.name);
                window.push_notification(ui::Notification::info(notice), cx);
                return;
            };
            let same = found.object == tag.object;
            let title = delete_remote_title(&found.name, &remote);
            let desc = delete_remote_description(same);
            let ok = delete_remote_ok(&remote);
            let view = cx.weak_entity();
            window.open_alert_dialog(cx, move |dialog, _, _| {
                let (view, remote, found) = (view.clone(), remote.clone(), found.clone());
                dialog
                    .title(title.clone())
                    .description(desc)
                    .show_cancel(true)
                    .ok_text(ok.clone())
                    .ok_variant(ButtonVariant::Danger)
                    .on_ok(move |_, _, cx| {
                        let (remote, found) = (remote.clone(), found.clone());
                        let _ = view.update(cx, |this, cx| {
                            if this.busy.is_some() {
                                return;
                            }
                            this.refs.tags.forget_remote_tags();
                            this.refs.tags.pending_op = Some(TagOp::Delete);
                            this.run_mutation(
                                BusyOp::Tag,
                                false,
                                move |repo| repo.delete_remote_tag(&remote, &found),
                                cx,
                            );
                        });
                        true
                    })
            });
        };
        self.look_first(BusyOp::Tag, look, then, window, cx);
    }

    fn compare_remote_tags(&mut self, remote: String, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else { return };
        self.refs.tags.compare_seq += 1;
        let seq = self.refs.tags.compare_seq;
        self.refs.tags.comparing = true;
        cx.notify();

        let remote_for_read = remote.clone();
        let work = cx.background_spawn(async move { repo.remote_tags(&remote_for_read) });
        cx.spawn(async move |this, cx| {
            let res = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.refs.tags.compare_seq != seq {
                    return;
                }
                this.refs.tags.comparing = false;
                match res {
                    Ok(list) => {
                        let tags = list.into_iter().map(|t| (t.name, t.object)).collect();
                        this.refs.tags.compared = Some(ComparedTags { remote, tags });
                    }
                    Err(err) => this.set_git_error(err, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_tags(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let busy = self.busy.is_some();
        let has_key = self.form.info.signed.is_some();
        let has_msg = !self.refs.new_tag_msg.read(cx).value().trim().is_empty();
        let can_sign = can_sign_tag(has_key, has_msg);
        let sign_tip = sign_tooltip(has_key, has_msg);

        let sign_box = div()
            .id("tag-sign-wrap")
            .when_some(sign_tip, |d, tip| d.tooltip(move |w, cx| Tooltip::new(tip).build(w, cx)))
            .child(
                Checkbox::new("tag-sign")
                    .label("Sign it")
                    .checked(self.refs.tags.sign && can_sign)
                    .disabled(busy || !can_sign)
                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                        this.refs.tags.sign = *on;
                        cx.notify();
                    })),
            );

        let form_row = hstack(8.)
            .flex_wrap()
            .child(div().w(px(170.)).child(Input::new(&self.refs.new_tag_name)))
            .child(div().flex_1().min_w(px(180.)).max_w(px(300.)).child(Input::new(&self.refs.new_tag_msg)))
            .child(sign_box)
            .child(
                Button::new("refs-create-tag")
                    .primary()
                    .icon(Octicon::Tag)
                    .label(if self.refs.tags.at.is_some() { "Create tag" } else { "Create tag at HEAD" })
                    .loading(self.busy == Some(BusyOp::Tag))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.create_tag(cx))),
            );

        let target_row = self.refs.tags.at.as_ref().map(|(oid, subject)| {
            hstack(6.)
                .min_w_0()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(color(p.fg_muted))
                        .child(target_label(oid, subject)),
                )
                .child(
                    Button::new("tag-at-clear")
                        .xsmall()
                        .ghost()
                        .icon(Octicon::X)
                        .accessibility_label("Tag HEAD instead")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refs.tags.at = None;
                            cx.notify();
                        })),
                )
        });

        let mut rows = vstack(0.).child(
            vstack(6.)
                .px(px(16.))
                .py(px(10.))
                .border_b_1()
                .border_color(color(p.border_muted))
                .child(form_row)
                .children(target_row),
        );

        let remote_only = self.refs.tags.compared.as_ref().and_then(|c| {
            let count = remote_only_count(&self.tags, &c.tags);
            remote_only_line(count, &c.remote)
        });
        if let Some(label) = compare_button_label(&self.remotes) {
            let comparing = self.refs.tags.comparing;
            let compare_btn: AnyElement = if self.remotes.len() == 1 {
                let remote = self.remotes[0].name.clone();
                Button::new("tags-compare")
                    .small()
                    .icon(Octicon::GitCompare)
                    .label(label)
                    .loading(comparing)
                    .disabled(busy || comparing)
                    .on_click(cx.listener(move |this, _, _, cx| this.compare_remote_tags(remote.clone(), cx)))
                    .into_any_element()
            } else {
                let view = cx.weak_entity();
                let names: Vec<String> = self.remotes.iter().map(|r| r.name.clone()).collect();
                Button::new("tags-compare")
                    .small()
                    .icon(Octicon::GitCompare)
                    .label(label)
                    .loading(comparing)
                    .disabled(busy || comparing)
                    .dropdown_menu(move |mut menu, _, _| {
                        for remote in &names {
                            let view = view.clone();
                            let remote = remote.clone();
                            menu = menu.item(menu_item(remote.clone(), Octicon::Repo).on_click(move |_, _, cx| {
                                let remote = remote.clone();
                                let _ = view.update(cx, |this, cx| this.compare_remote_tags(remote, cx));
                            }));
                        }
                        menu
                    })
                    .into_any_element()
            };
            rows = rows.child(
                hstack(10.)
                    .flex_wrap()
                    .px(px(16.))
                    .py(px(8.))
                    .bg(color(p.bg_muted))
                    .border_b_1()
                    .border_color(color(p.border_muted))
                    .child(compare_btn)
                    .children(remote_only.map(|line| {
                        div().flex_1().min_w_0().text_size(px(12.)).text_color(color(p.fg_muted)).child(line)
                    })),
            );
        }

        let tags = self.tags.clone();
        if tags.is_empty() {
            rows = rows.child(div().p(px(24.)).text_color(color(p.fg_muted)).child("No tags in this repository."));
        } else {
            let remotes = menu_remotes(&self.remotes);
            for (i, t) in tags.iter().enumerate() {
                rows = rows.child(self.render_tag_row(i, t, &remotes, cx));
            }
        }
        div().id("tags-scroll").flex_1().min_h_0().overflow_y_scroll().child(rows).into_any_element()
    }

    fn render_tag_row(&self, ix: usize, t: &Tag, remotes: &[String], cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let busy = self.busy.is_some();
        let short = short_oid(&t.oid).to_owned();
        let msg_line = t.message.as_deref().and_then(first_line).map(str::to_owned);
        let remote_badge = self.refs.tags.compared.as_ref().map(|c| {
            let state = compare_tag(t, &c.tags);
            let (fg, bd) = match state {
                TagRemoteState::OnRemote => (p.fg_success, p.border_success_muted),
                TagRemoteState::NotOnRemote => (p.fg_muted, p.border_default),
                TagRemoteState::Different => (p.fg_attention, p.border_attention_muted),
            };
            tag(remote_state_label(state, &c.remote), fg, bd)
        });

        let view = cx.weak_entity();
        let tag_for_menu = t.clone();
        let remotes_for_menu = remotes.to_vec();
        let menu = Button::new(("tag-menu", ix))
            .xsmall()
            .ghost()
            .icon(Octicon::KebabHorizontal)
            .accessibility_label(format!("Actions for {}", t.name))
            .disabled(busy)
            .dropdown_menu(move |mut menu, _, _| {
                for remote in &remotes_for_menu {
                    let (v, name, remote_name) = (view.clone(), tag_for_menu.name.clone(), remote.clone());
                    menu = menu.item(menu_item(format!("Push to {remote}…"), Octicon::RepoPush).on_click(
                        move |_, window, cx| {
                            let (name, remote_name) = (name.clone(), remote_name.clone());
                            let _ = v.update(cx, |this, cx| this.confirm_push_tag(name, remote_name, window, cx));
                        },
                    ));
                }
                let (v_show, oid_show) = (view.clone(), tag_for_menu.oid.clone());
                let name_copy = tag_for_menu.name.clone();
                menu = menu
                    .item(menu_item("Show the commit", Octicon::GitCommit).on_click(move |_, window, cx| {
                        let oid = oid_show.clone();
                        let _ = v_show.update(cx, |this, cx| this.show_commit(oid, window, cx));
                    }))
                    .item(menu_item("Copy name", Octicon::Copy).on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(name_copy.clone()));
                    }))
                    .separator();
                let (v_del, tag_del) = (view.clone(), tag_for_menu.clone());
                menu = menu.item(menu_item("Delete…", Octicon::Trash).on_click(move |_, window, cx| {
                    let tag_del = tag_del.clone();
                    let _ = v_del.update(cx, |this, cx| this.confirm_delete_tag(tag_del, window, cx));
                }));
                for remote in &remotes_for_menu {
                    let (v, tag_rem, remote_name) = (view.clone(), tag_for_menu.clone(), remote.clone());
                    menu = menu.item(menu_item(format!("Delete on {remote}…"), Octicon::Trash).on_click(
                        move |_, window, cx| {
                            let (tag_rem, remote_name) = (tag_rem.clone(), remote_name.clone());
                            let _ =
                                v.update(cx, |this, cx| this.ask_delete_remote_tag(remote_name, tag_rem, window, cx));
                        },
                    ));
                }
                menu
            });

        hstack(10.)
            .id(("tag-row", ix))
            .px(px(16.))
            .py(px(8.))
            .border_b_1()
            .border_color(color(p.border_muted))
            .child(octicon(Octicon::Tag, p.fg_attention))
            .child(
                vstack(2.)
                    .flex_1()
                    .min_w_0()
                    .child(
                        hstack(6.)
                            .min_w_0()
                            .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(t.name.clone()))
                            .when(t.signed, |d| d.child(tag("Signed", p.fg_success, p.border_success_muted)))
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(cx.look().code_font.clone())
                                    .text_size(px(12.))
                                    .text_color(color(p.fg_muted))
                                    .child(short),
                            )
                            .children(remote_badge),
                    )
                    .children(
                        msg_line.map(|m| div().truncate().text_size(px(12.)).text_color(color(p.fg_muted)).child(m)),
                    ),
            )
            .child(div().flex_none().text_size(px(12.)).text_color(color(p.fg_muted)).child(ago_unix(t.time)))
            .child(menu)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    fn sample_tag(name: &str, object: &str) -> Tag {
        Tag {
            name: name.into(),
            oid: "1234567890abcdef".into(),
            object: object.into(),
            message: None,
            signed: false,
            time: 0,
        }
    }

    fn sample_remote(name: &str) -> Remote {
        Remote { name: name.into(), url: String::new(), push_url: None, github: None }
    }

    #[test]
    fn signing_requires_both_key_and_message() {
        assert!(!can_sign_tag(false, false));
        assert!(!can_sign_tag(false, true));
        assert!(!can_sign_tag(true, false));
        assert!(can_sign_tag(true, true));

        assert_eq!(sign_tooltip(false, false), Some(ui::mac!("Set up signing under This Mac first")));
        assert_eq!(sign_tooltip(false, true), Some(ui::mac!("Set up signing under This Mac first")));
        assert_eq!(sign_tooltip(true, false), Some("Add a message to sign a tag"));
        assert_eq!(sign_tooltip(true, true), None);
    }

    #[test]
    fn target_label_formats_short_oid_and_subject() {
        assert_eq!(target_label("1a2b3c4d5e6f", "Fix crash"), "at 1a2b3c4 Fix crash");
        assert_eq!(target_label("1a2b3c4d5e6f", "   "), "at 1a2b3c4");
    }

    #[test]
    fn first_line_skips_leading_blank_lines() {
        assert_eq!(first_line("Release 1.0\n\nMore details"), Some("Release 1.0"));
        assert_eq!(first_line("\n  Second line  \nThird"), Some("Second line"));
        assert_eq!(first_line("   \n  "), None);
    }

    #[test]
    fn menu_remotes_caps_at_four() {
        let remotes: Vec<_> =
            ["origin", "upstream", "fork", "mirror", "backup"].into_iter().map(sample_remote).collect();
        assert_eq!(menu_remotes(&remotes), vec!["origin", "upstream", "fork", "mirror"]);
        assert_eq!(menu_remotes(&remotes[..2]), vec!["origin", "upstream"]);
    }

    #[test]
    fn push_and_delete_wording_matches_specification() {
        assert_eq!(push_title("v1", "origin"), "Push the tag v1 to origin?");
        assert_eq!(
            push_description(),
            "Everybody who can read the repository sees it, and an automation or a release may start from it."
        );
        assert_eq!(push_notice("v1", "origin"), "Pushed v1 to origin.");

        assert_eq!(delete_local_title("v1"), "Delete tag v1?");
        assert!(delete_local_description().contains("Undo"));
        assert!(delete_local_description().contains("remote"));

        assert_eq!(missing_remote_tag_notice("origin", "v1"), "origin has no tag v1.");
        assert_eq!(delete_remote_title("v1", "origin"), "Delete the tag v1 on origin?");
        assert_eq!(delete_remote_ok("origin"), "Delete on origin");
        assert_eq!(
            delete_remote_description(true),
            "It goes for everybody. Releases that use it become drafts. Undo doesn't bring it back, but you can push \
             it again from here."
        );
        assert_eq!(
            delete_remote_description(false),
            "It goes for everybody. Releases that use it become drafts. Undo doesn't bring it back."
        );
    }

    #[test]
    fn compare_button_adapts_to_remote_count() {
        assert_eq!(compare_button_label(&[]), None);
        assert_eq!(compare_button_label(&[sample_remote("origin")]), Some("Compare with origin".into()));
        assert_eq!(
            compare_button_label(&[sample_remote("origin"), sample_remote("upstream")]),
            Some("Compare with…".into())
        );
    }

    #[test]
    fn compare_tag_detects_matching_missing_and_different() {
        let remote = HashMap::from([("v1".into(), "aaa".into()), ("v2".into(), "bbb".into())]);
        assert_eq!(compare_tag(&sample_tag("v1", "aaa"), &remote), TagRemoteState::OnRemote);
        assert_eq!(compare_tag(&sample_tag("v2", "ccc"), &remote), TagRemoteState::Different);
        assert_eq!(compare_tag(&sample_tag("v3", "ddd"), &remote), TagRemoteState::NotOnRemote);

        assert_eq!(remote_state_label(TagRemoteState::OnRemote, "origin"), "on origin");
        assert_eq!(remote_state_label(TagRemoteState::NotOnRemote, "origin"), "not on origin");
        assert_eq!(remote_state_label(TagRemoteState::Different, "origin"), "different on origin");
    }

    #[test]
    fn remote_only_counts_and_formats_unfetched_tags() {
        let local = vec![sample_tag("v1", "aaa")];
        let remote = HashMap::from([
            ("v1".into(), "aaa".into()),
            ("v2".into(), "bbb".into()),
            ("v3".into(), "ccc".into()),
            ("v4".into(), "ddd".into()),
        ]);
        assert_eq!(remote_only_count(&local, &remote), 3);
        assert_eq!(remote_only_line(0, "origin"), None);
        assert_eq!(remote_only_line(1, "origin"), Some("1 more tag is only on origin. Fetch to get it.".into()));
        assert_eq!(remote_only_line(3, "origin"), Some("3 more tags are only on origin. Fetch to get them.".into()));
    }
}
