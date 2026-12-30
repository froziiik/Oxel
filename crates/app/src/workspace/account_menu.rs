//! The menu behind the user's picture, laid out as on github.com, with the pages Oxel has itself first.

use std::rc::Rc;

use gpui_kit::{prelude::*, *};
use store::Account;
use ui::{ActiveLook, Button, ButtonVariants, DropdownMenu, Octicon, PopupMenu, PopupMenuItem, Side, color, octicon};
use views::{AppSettings, Gap, GistTab, How, ProfileTab, Route, avatar, hub};

use super::{
    AddAccount, OpenSettings,
    header::{confirm_sign_out, open, set_scope},
    show_about,
};

/// As wide as GitHub's.
const WIDTH: f32 = 256.;
const ROW: f32 = 32.;

struct Menu {
    accounts: Vec<Account>,
    /// The one whose things are shown, or `None` for all.
    scope: Option<u64>,
    main: Account,
    /// An emoji and words.
    status: Option<(String, String)>,
}

/// What a status says: its emoji, and its words, if it has any.
fn status_words(emoji: String, message: Option<&str>, busy: bool) -> Option<(String, String)> {
    let words = message.map(str::trim).filter(|m| !m.is_empty()).map(str::to_owned);
    let words = words.or_else(|| busy.then(|| "Busy".to_owned())).unwrap_or_default();
    (!emoji.is_empty() || !words.is_empty()).then_some((emoji, words))
}

fn line() -> Div {
    div().flex().flex_1().min_w_0().h(px(ROW)).items_center().gap(px(8.))
}

/// An icon in gray and words, with more room than the entries of other menus.
fn row(icon: Octicon, label: impl Into<SharedString>) -> PopupMenuItem {
    let label = label.into();
    let shown = label.clone();
    PopupMenuItem::element(move |_, cx| {
        let icon = div().w(px(20.)).flex().flex_none().justify_center().child(octicon(icon, cx.palette().fg_muted));
        line().child(icon).child(div().min_w_0().truncate().child(shown.clone()))
    })
    .accessibility_label(label)
}

/// A small button inside a row that changes the menu instead of closing it.
fn turn(
    id: &'static str,
    icon: Octicon,
    says: &'static str,
    cx: &App,
    to: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let p = cx.palette();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(says)
        .size(px(28.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
        .tooltip(move |window, cx| ui::Tooltip::new(says).build(window, cx))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            to(window, cx);
        })
        .child(octicon(icon, p.fg_muted))
}

impl Menu {
    fn first(self: &Rc<Self>, menu: PopupMenu, cx: &Context<PopupMenu>) -> PopupMenu {
        let (account, login) = (self.main.id, self.main.login.clone());
        let profile = |label: &'static str, icon, tab| {
            let route = Route::Profile { login: login.clone(), tab };
            row(icon, label).on_click(move |_, _, cx| open(How::Here, account, route.clone(), cx))
        };
        let web = |label: &'static str, icon, url: &'static str| {
            row(icon, label)
                .accessibility_label(format!("{label}, opens github.com"))
                .on_click(move |_, _, cx| views::leave(url, Gap::Account, cx))
        };
        let gists = Route::Gists { login: String::new(), tab: GistTab::All };
        let status_login = login.clone();
        let status = match self.status.clone() {
            Some((emoji, words)) if !emoji.is_empty() => {
                let says = format!("Edit status: {emoji} {words}");
                PopupMenuItem::element(move |_, _| {
                    let emoji = div().w(px(20.)).flex().flex_none().justify_center().child(emoji.clone());
                    line().child(emoji).child(div().min_w_0().truncate().child(words.clone()))
                })
                .accessibility_label(says)
            }
            Some((_, words)) => row(Octicon::Smiley, words),
            None => row(Octicon::Smiley, "Set status"),
        };
        let sign_out = if self.accounts.len() > 1 { format!("Sign out of {login}…") } else { "Sign out…".into() };
        let sign_out_login = login.clone();
        menu.item(self.who(cx))
            .item(status.on_click(move |_, window, cx| views::open_status_dialog(account, &status_login, window, cx)))
            .separator()
            .item(profile("Profile", Octicon::Person, ProfileTab::Overview))
            .item(profile("Repositories", Octicon::Repo, ProfileTab::Repositories))
            .item(profile("Stars", Octicon::Star, ProfileTab::Stars))
            .item(
                row(Octicon::CodeSquare, "Gists").on_click(move |_, _, cx| open(How::Here, account, gists.clone(), cx)),
            )
            .item(web("Organizations", Octicon::Organization, "https://github.com/settings/organizations"))
            .item(web("Enterprises", Octicon::Globe, "https://github.com/settings/enterprises"))
            .item(web("Sponsors", Octicon::Heart, "https://github.com/sponsors/accounts"))
            .item(
                row(Octicon::DeviceDesktop, "Local repositories")
                    .on_click(|_, _, cx| open(How::Tab, 0, Route::Clones, cx)),
            )
            .separator()
            .item(row(Octicon::Gear, "Settings").action(Box::new(OpenSettings)))
            .item(web("Copilot settings", Octicon::Agent, "https://github.com/settings/copilot"))
            .item(row(Octicon::Paintbrush, "Appearance").on_click(move |_, _, cx| {
                open(How::Here, account, Route::Settings(AppSettings::Appearance), cx);
            }))
            .item(row(Octicon::Info, "About Oxel").on_click(|_, window, cx| show_about(window, cx)))
            .separator()
            .item(
                row(Octicon::SignOut, sign_out)
                    .on_click(move |_, window, cx| confirm_sign_out(account, &sign_out_login, window, cx)),
            )
    }

    /// The picture and both names, with the way to the other accounts.
    fn who(self: &Rc<Self>, cx: &Context<PopupMenu>) -> PopupMenuItem {
        let (this, view) = (self.clone(), cx.weak_entity());
        let (account, route) = (self.main.id, Route::profile(&self.main.login));
        PopupMenuItem::element(move |_, cx| {
            let p = cx.palette();
            let a = &this.main;
            let name = a.name.clone().filter(|n| !n.trim().is_empty() && *n != a.login);
            let names = div()
                .flex_1()
                .min_w_0()
                .line_height(px(18.))
                .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(a.login.clone()))
                .children(name.map(|name| div().truncate().text_color(color(p.fg_muted)).child(name)));
            let (next, view) = (this.clone(), view.clone());
            let switch = turn("switch-account", Octicon::ArrowSwitch, "Switch account", cx, move |window, cx| {
                let _ = view.update(cx, |menu, cx| menu.rebuild(window, cx, |menu, _, cx| next.others(menu, cx)));
            });
            line().h(px(48.)).child(avatar(a.id, &a.avatar_url, 32., cx)).child(names).child(switch)
        })
        .accessibility_label(format!("{}, your profile", self.main.login))
        .on_click(move |_, _, cx| open(How::Here, account, route.clone(), cx))
    }

    /// Takes the place of the first menu.
    fn others(self: &Rc<Self>, menu: PopupMenu, cx: &Context<PopupMenu>) -> PopupMenu {
        let (this, view) = (self.clone(), cx.weak_entity());
        let head = PopupMenuItem::element(move |_, cx| {
            let (back, view) = (this.clone(), view.clone());
            let back = turn("account-menu-back", Octicon::ArrowLeft, "Back", cx, move |window, cx| {
                let _ = view.update(cx, |menu, cx| menu.rebuild(window, cx, |menu, _, cx| back.first(menu, cx)));
            });
            line().h(px(40.)).child(back).child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(cx.palette().fg_default))
                    .child("Switch account"),
            )
        })
        .disabled(true);
        let mut menu = menu.item(head).separator();
        let several = self.accounts.len() > 1;
        if several {
            let on = self.scope.is_none();
            let all = PopupMenuItem::element(move |_, cx| {
                let icon = octicon(Octicon::People, cx.palette().fg_muted);
                let icon = div().w(px(20.)).flex().flex_none().justify_center().child(icon);
                line().child(icon).child(div().flex_1().child("All accounts"))
            });
            menu =
                menu.item(all.accessibility_label("All accounts").checked(on).on_click(|_, _, cx| set_scope(None, cx)));
        }
        for a in &self.accounts {
            let (id, shown) = (a.id, a.clone());
            let on = !several || self.scope == Some(id);
            let item = PopupMenuItem::element(move |_, cx| {
                line()
                    .child(avatar(id, &shown.avatar_url, 20., cx))
                    .child(div().flex_1().min_w_0().truncate().child(shown.login.clone()))
            });
            menu = menu.item(item.accessibility_label(a.login.clone()).checked(on).on_click(move |_, _, cx| {
                if several {
                    set_scope(Some(id), cx);
                }
            }));
        }
        menu = menu.separator().item(row(Octicon::PersonAdd, "Add account…").action(Box::new(AddAccount)));
        if several {
            for a in &self.accounts {
                let (id, login) = (a.id, a.login.clone());
                menu = menu.item(
                    row(Octicon::SignOut, format!("Sign out of {login}…"))
                        .on_click(move |_, window, cx| confirm_sign_out(id, &login, window, cx)),
                );
            }
        }
        menu
    }
}

pub(super) fn account_menu(cx: &App) -> impl IntoElement + use<> {
    let hub_ref = hub(cx).read(cx);
    let main = hub_ref.main_account().cloned();
    let (scope, accounts) = (hub_ref.scope, hub_ref.accounts.clone());
    let picture = match &main {
        Some(a) => avatar(a.id, &a.avatar_url, 32., cx),
        None => div().size(px(32.)).into_any_element(),
    };
    let label = match &main {
        Some(a) => format!("Account: {}", a.login),
        None => "Account".into(),
    };
    let button = Button::new("account")
        .accessibility_label(label.clone())
        .tooltip(label)
        .ghost()
        .size(px(32.))
        .p_0()
        .rounded(px(999.))
        .child(picture);
    let menu = main.map(|main| {
        let status = views::active_status(main.id, &main.login, cx)
            .and_then(|s| status_words(s.emoji(), s.message.as_deref(), s.indicates_limited_availability));
        Rc::new(Menu { accounts, scope, main, status })
    });
    button.dropdown_menu(move |popup, window, cx| {
        // All of it stays in reach in a small window.
        let room = (window.viewport_size().height - px(72.)).max(px(120.));
        let popup = popup.min_w(px(WIDTH)).max_w(px(320.)).scrollable(true).max_h(room).check_side(Side::Right);
        match &menu {
            Some(menu) => menu.first(popup, cx),
            None => popup
                .item(row(Octicon::PersonAdd, "Add account…").action(Box::new(AddAccount)))
                .separator()
                .item(row(Octicon::Info, "About Oxel").on_click(|_, window, cx| show_about(window, cx))),
        }
    })
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::status_words;

    #[test]
    fn a_status_needs_an_emoji_or_words() {
        let words = |emoji: &str, message, busy| status_words(emoji.into(), message, busy);
        let some = |emoji: &str, text: &str| Some((emoji.to_owned(), text.to_owned()));
        assert_eq!(words("🎯", Some(" Focusing "), true), some("🎯", "Focusing"));
        assert_eq!(words("🎯", None, true), some("🎯", "Busy"));
        assert_eq!(words("🎯", Some(" "), false), some("🎯", ""));
        assert_eq!(words("", Some("Away"), false), some("", "Away"));
        assert_eq!(words("", None, false), None);
    }
}
