//! The tabs, on the level of the window's own buttons. They are part of the same surface as
//! the header below: no boxes and no lines, only a soft highlight behind the open one.

use std::time::Duration;

use gpui_kit::{component::TitleBar, prelude::*, *};
use ui::{
    ActiveLook, Button, ButtonVariants, ContextMenuExt, DropdownMenu, Octicon, Tooltip, color, menu_item, octicon,
};
use views::{Place, Route, avatar, hub, picture};

use super::{CloseTab, CopyLink, NewTab, OpenInBrowser, ReopenTab, Workspace, first, route_url};

pub const HEIGHT: f32 = 44.;
const PILL: f32 = 30.;

/// A tab on its way to another place in the row. Nothing follows the pointer: the tab itself
/// moves along as the others give way.
#[derive(Clone, Copy)]
struct Dragged(u64);

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

pub(crate) fn tab_reference(route: &Route) -> Option<String> {
    let (Route::Issue { repo, number } | Route::Pull { repo, number, .. }) = route else {
        return None;
    };
    if *number == 0 || repo.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let (owner, name) = repo.split_once('/')?;
    if owner.is_empty() || name.is_empty() || name.contains('/') {
        return None;
    }
    Some(format!("{repo}#{number}"))
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct FormattedTab {
    pub(super) label: String,
    pub(super) expanded: String,
    pub(super) custom: bool,
}

pub(super) fn format_tab_title(
    mode: settings::ThreadTitle,
    route: &Route,
    default_title: &str,
    subject: Option<&str>,
) -> FormattedTab {
    if mode == settings::ThreadTitle::Title {
        return FormattedTab { label: default_title.into(), expanded: default_title.into(), custom: false };
    }
    let (Route::Issue { repo, number } | Route::Pull { repo, number, .. }) = route else {
        return FormattedTab { label: default_title.into(), expanded: default_title.into(), custom: false };
    };
    let clean_subject = subject.map(str::trim).filter(|s| !s.is_empty());
    let short_repo = repo.rsplit('/').next().unwrap_or(repo.as_str()).trim();
    let prefix = match mode {
        settings::ThreadTitle::Title => unreachable!(),
        settings::ThreadTitle::Number => format!("#{number}"),
        settings::ThreadTitle::Repository if !short_repo.is_empty() => format!("{short_repo}#{number}"),
        settings::ThreadTitle::Repository => format!("#{number}"),
    };
    let expanded_prefix = if repo.trim().is_empty() { format!("#{number}") } else { format!("{repo}#{number}") };
    let (label, expanded) = match clean_subject {
        Some(text) => (format!("{prefix} · {text}"), format!("{expanded_prefix} · {text}")),
        None => (prefix, expanded_prefix),
    };
    FormattedTab { label, expanded, custom: true }
}

/// Whether the tabs have so little room that a piece of a title says nothing. Then only the open
/// one keeps its title, and the others are their icons.
fn crowded(room: f32, tabs: usize) -> bool {
    tabs > 1 && room / (tabs as f32) < 84.
}

/// Which way a tab under the pointer has to give way, if it has to. Only once the pointer is
/// past its middle, or two tabs of different widths would keep swapping.
fn gives_way(dragged: usize, over: usize, x: f32, middle: f32) -> bool {
    (dragged < over && x > middle) || (dragged > over && x < middle)
}

/// The start of the title bar and its three buttons, as gpui-kit draws them on Linux and Windows.
const BUTTONS_ON_THE_RIGHT: f32 = 150.;

fn populate_menu(
    mut menu: ui::PopupMenu,
    items: &[OwnedMenuItem],
    window: &mut Window,
    cx: &mut Context<ui::PopupMenu>,
) -> ui::PopupMenu {
    for item in items {
        menu = match item {
            OwnedMenuItem::Separator => menu.separator(),
            OwnedMenuItem::Action { name, action, checked, disabled, .. } => {
                if *checked {
                    menu.menu_with_check_and_disabled(name.clone(), true, action.boxed_clone(), *disabled)
                } else {
                    menu.menu_with_enable(name.clone(), action.boxed_clone(), !*disabled)
                }
            }
            OwnedMenuItem::Submenu(OwnedMenu { name, items, .. }) => {
                let items = items.clone();
                menu.submenu(name.clone(), window, cx, move |menu, window, cx| populate_menu(menu, &items, window, cx))
            }
            OwnedMenuItem::SystemMenu(_) => menu,
        };
    }
    menu
}

/// What a Mac shows in its menu bar, behind one button.
fn app_menu() -> impl IntoElement {
    Button::new("app-menu")
        .ghost()
        .icon(Octicon::KebabHorizontal)
        .tooltip("Menu")
        .accessibility_label("Menu")
        .dropdown_menu(|mut menu, window, cx| {
            for OwnedMenu { name, items, .. } in cx.get_menus().unwrap_or_default() {
                menu = menu.submenu(name, window, cx, move |menu, window, cx| populate_menu(menu, &items, window, cx));
            }
            menu
        })
}

impl Workspace {
    /// A small button in the row of tabs.
    fn small_button(&self, id: &'static str, icon: Octicon, tip: &'static str, off: bool, cx: &App) -> Stateful<Div> {
        let p = cx.palette();
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(tip)
            .size(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            // Or the window would move with the pointer.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .map(|d| match off {
                true => d.opacity(0.4).tooltip(move |window, cx| {
                    Tooltip::new(if id == "back" { "No previous page in this tab" } else { "No next page in this tab" })
                        .build(window, cx)
                }),
                false => d
                    .cursor_pointer()
                    .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                    .active(|s| s.bg(color(p.control_transparent_bg_active)))
                    .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx)),
            })
            .child(octicon(icon, p.fg_muted))
    }

    fn tab(&self, index: usize, crowded: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let tab = &self.tabs[index];
        let (id, active, pinned) = (tab.id, index == self.active, index == 0);
        let kept = tab.pinned;
        let bare = crowded && !active && !pinned;
        let (least, shrink) = match (pinned || bare, crowded) {
            (true, _) => (if bare { 36. } else { 32. }, 0.),
            (_, true) => (150., 0.),
            _ => (48., 1.),
        };
        let page = tab.page.as_ref();
        let default_title = page.map_or_else(|| tab.place.route.title().into(), |page| page.title(cx));
        let subject = page.and_then(|page| page.thread_subject(cx));
        let mode = hub(cx).read(cx).settings.tabs.thread_title;
        let formatted = format_tab_title(mode, &tab.place.route, &default_title, subject.as_deref());
        let title: SharedString = formatted.label.into();
        let expanded: SharedString = formatted.expanded.into();
        // The first tab is known by its icon alone, so that stays wherever it goes.
        let (icon, tint) = match page {
            Some(page) if !pinned => page.icon(cx),
            _ => (if pinned { &self.first.route } else { &tab.place.route }.icon(), p.fg_muted),
        };
        let count = page.map_or(0, |page| page.count(cx));
        // A repository or person is found faster by its picture.
        let face = match &self.first {
            Place { account, route: Route::Repo(repo) } if pinned => {
                hub(cx).read(cx).repo_head(*account, repo).map(|head| (*account, head.owner.avatar_url, true))
            }
            _ => page.and_then(|page| page.picture(cx)),
        };
        let face = face.filter(|(_, url, _)| !url.is_empty());
        let face = face.map(|(account, url, square)| match square {
            true => picture(account, &url, 16., 4., cx),
            false => avatar(account, &url, 16., cx),
        });
        let group = SharedString::from(format!("tab-{id}"));
        let says: SharedString = match count {
            0 => expanded.clone(),
            n => format!("{expanded}, {n} unread").into(),
        };
        let tip: SharedString = match page {
            Some(page) if count == 0 => {
                let hint = page.tab_hint(cx);
                if formatted.custom {
                    let state_suffix = hint.strip_prefix(default_title.as_ref()).unwrap_or("");
                    format!("{expanded}{state_suffix}").into()
                } else {
                    hint
                }
            }
            _ => says.clone(),
        };
        let close = div()
            .id("close")
            .role(Role::Button)
            .aria_label(format!("Close tab {expanded}"))
            .tooltip(|window, cx| Tooltip::new("Close tab").build(window, cx))
            .absolute()
            .right(px(5.))
            .size(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .when(!active, |d| d.invisible().group_hover(group.clone(), |s| s.visible()))
            .hover(|s| s.bg(color(p.control_transparent_bg_active)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| this.close_tab(id, window, cx)))
            .child(octicon(Octicon::X, p.fg_muted).size(px(12.)));
        let url = route_url(&tab.place.route, cx);
        let account = tab.place.account;
        let reference = tab_reference(&tab.place.route);
        let markdown_title = default_title;
        let (many, last) = (self.tabs.len() > 2, index + 1 == self.tabs.len());
        // There is only one inbox.
        let twice = tab.place.route != Route::Inbox;
        let view = cx.weak_entity();
        let pill = div()
            .id(("tab", id as usize))
            .group(group)
            .role(Role::Tab)
            .aria_label(says)
            .aria_selected(active)
            .aria_position_in_set(index + 1)
            .aria_size_of_set(self.tabs.len())
            .relative()
            .h(px(PILL))
            .flex_shrink(shrink)
            .min_w(px(least))
            .max_w(px(240.))
            .px(px(if pinned { 9. } else { 10. }))
            .flex()
            .items_center()
            .gap(px(8.))
            .overflow_hidden()
            .rounded(px(8.))
            .cursor_pointer()
            .text_color(color(if active { p.fg_default } else { p.fg_muted }))
            .when(!active, |d| d.hover(|s| s.bg(color(p.control_transparent_bg_hover)).text_color(color(p.fg_default))))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if let Some(index) = this.index_of(id) {
                        if index > 0 && e.click_count == 2 && hub(cx).read(cx).settings.tabs.double_click_pin {
                            this.toggle_pin(id, window, cx);
                            return;
                        }
                        if index == 0 && this.active == 0 && this.tabs[0].place != this.first {
                            this.open(this.first.clone(), super::How::Here, window, cx);
                        } else {
                            this.show(index, window, cx);
                        }
                    }
                }),
            )
            .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, window, cx| this.close_tab(id, window, cx)))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .when(kept, |d| d.child(octicon(Octicon::Pin, p.fg_accent)))
            .when(!kept, |d| d.child(face.unwrap_or_else(|| octicon(icon, tint).into_any_element())))
            .when(pinned && count > 0, |d| {
                let count = if count > 99 { "99+".to_string() } else { count.to_string() };
                d.child(div().flex_none().font_weight(FontWeight::MEDIUM).child(count))
            })
            .when(!pinned && !bare, |d| {
                d.child(div().flex_1().min_w_0().truncate().pr(px(18.)).child(title)).when(!kept, |d| d.child(close))
            })
            .when(!pinned, |d| {
                d.on_drag(Dragged(id), |dragged, _, _, cx| cx.new(|_| *dragged)).on_drag_move(cx.listener(
                    move |this, e: &DragMoveEvent<Dragged>, _, cx| {
                        let (from, over) = (this.index_of(e.drag(cx).0), this.index_of(id));
                        let (Some(from), Some(over)) = (from, over) else { return };
                        let x = f32::from(e.event.position.x);
                        let middle = f32::from(e.bounds.center().x);
                        if e.bounds.contains(&e.event.position) && gives_way(from, over, x, middle) {
                            this.reorder(from, over, cx);
                        }
                    },
                ))
            })
            .context_menu(move |menu, window, cx| {
                let entry = |label: &'static str, icon, does: fn(&mut Self, u64, &mut Window, &mut Context<Self>)| {
                    let view = view.clone();
                    menu_item(label, icon).on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| does(this, id, window, cx));
                    })
                };
                let branch = view.upgrade().and_then(|v| {
                    let this = v.read(cx);
                    this.tabs.get(this.index_of(id)?)?.page.as_ref()?.pull_branch(cx)
                });
                let (link, page) = (url.clone(), url.clone());
                let markdown = views::markdown_link(&markdown_title, &url);
                let mut menu = menu
                    .item(
                        entry("New tab", Octicon::Plus, |this, _, window, cx| this.new_tab(window, cx))
                            .action(Box::new(NewTab)),
                    )
                    .when(!pinned, |m| {
                        m.item(entry(if kept { "Unpin tab" } else { "Pin tab" }, Octicon::Pin, Self::toggle_pin))
                    })
                    .when(twice, |menu| menu.item(entry("Duplicate tab", Octicon::Copy, Self::duplicate)))
                    .separator()
                    .item(menu_item("Copy link", Octicon::Link).action(Box::new(CopyLink)).on_click(
                        move |_, window, cx| {
                            ui::copy_text(link.clone(), window, cx);
                        },
                    ))
                    .when_some(reference.clone(), |menu, reference| {
                        let view = view.clone();
                        let hint = format!("Copy reference ({reference})");
                        menu.item(menu_item("Copy reference", Octicon::Hash).accessibility_label(hint).on_click(
                            move |_, window, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.copy_tab_reference(id, account, &reference, window, cx);
                                });
                            },
                        ))
                    })
                    .when_some(branch, |menu, branch| {
                        let view = view.clone();
                        menu.item(menu_item("Copy branch name", Octicon::GitBranch).on_click(move |_, window, cx| {
                            if let Some(this) = view.upgrade() {
                                let this = this.read(cx);
                                if this
                                    .tabs
                                    .iter()
                                    .find(|t| t.id == id)
                                    .and_then(|t| t.page.as_ref()?.pull_branch(cx))
                                    .as_ref()
                                    == Some(&branch)
                                {
                                    ui::copy_text(branch.clone(), window, cx);
                                }
                            }
                        }))
                    })
                    .item(menu_item("Copy as Markdown", Octicon::Copy).on_click(move |_, window, cx| {
                        ui::copy_text(markdown.clone(), window, cx);
                    }))
                    .item(entry("Copy all tab links as Markdown", Octicon::Copy, |this, _, window, cx| {
                        let links = this
                            .tabs
                            .iter()
                            .map(|tab| {
                                let route = &tab.place.route;
                                let title =
                                    tab.page.as_ref().map_or_else(|| route.title().into(), |page| page.title(cx));
                                format!(
                                    "- {}",
                                    views::markdown_link(&title.replace(['\r', '\n'], " "), &route_url(route, cx))
                                )
                            })
                            .collect::<Vec<_>>();
                        ui::copy_text_with_notice(links.join("\n"), "Tab links copied", window, cx);
                    }))
                    .item(
                        menu_item("Open in browser", Octicon::LinkExternal)
                            .action(Box::new(OpenInBrowser))
                            .on_click(move |_, _, cx| views::leave(&page, views::Gap::SamePage, cx)),
                    )
                    .separator();
                if !pinned {
                    menu = menu.item(entry("Close tab", Octicon::X, Self::close_tab).action(Box::new(CloseTab)));
                }
                if many {
                    menu = menu.item(entry("Close other tabs", Octicon::X, Self::close_others));
                }
                if index > 1 {
                    menu = menu.item(entry("Close tabs to the left", Octicon::X, Self::close_left));
                }
                if !last {
                    menu = menu.item(entry("Close tabs to the right", Octicon::X, Self::close_right));
                }
                if let Some(this) = view.upgrade().filter(|v| !v.read(cx).closed.is_empty()) {
                    let view = this.downgrade();
                    menu = menu.submenu("Recently closed", window, cx, move |mut menu, _, cx| {
                        let Some(this) = view.upgrade() else { return menu };
                        for closed in this.read(cx).closed.iter().rev().take(15) {
                            let id = closed.id;
                            let view = view.clone();
                            let route = &closed.place.route;
                            menu = menu.item(
                                menu_item(tab_reference(route).unwrap_or_else(|| route.title()), route.icon())
                                    .on_click(move |_, window, cx| {
                                        let _ = view.update(cx, |this, cx| this.reopen_id(id, window, cx));
                                    }),
                            );
                        }
                        menu
                    });
                }
                menu.item(menu_item("Reopen closed tab", Octicon::History).action(Box::new(ReopenTab)))
            });
        // The highlight fades in, so changing tabs is a change of light and not of furniture.
        let lit = color(p.fg_default).opacity(if p.dark { 0.13 } else { 0.09 });
        let behind = active.then(|| {
            div().absolute().inset_0().rounded(px(8.)).with_animation(
                ("lit", id as usize),
                Animation::new(Duration::from_millis(140)),
                move |d, t| d.bg(lit.opacity(t)),
            )
        });
        div()
            .relative()
            .flex_shrink(shrink)
            .min_w(px(least))
            .max_w(px(240.))
            .children(behind)
            .child(pill)
            .into_any_element()
    }

    pub(super) fn title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let here = &self.tabs[self.active];
        let (back, forward) = (here.back.is_empty(), here.forward.is_empty());
        // The title bar would grow with the tabs instead of making them narrower.
        // A Mac's buttons are on the left and gpui-kit leaves room for them. Others draw three on the right.
        let taken = match cfg!(target_os = "macos") {
            true => px(80.) + if window.is_fullscreen() { px(12.) } else { px(0.) },
            false => px(BUTTONS_ON_THE_RIGHT),
        };
        let row = div()
            .h_full()
            .w(window.viewport_size().width - taken)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .pr(px(8.));
        // Nothing but the window's buttons while signing in.
        let row = if self.sign_in.is_some() {
            row
        } else {
            // What the arrows, the inbox and the plus leave.
            let room = f32::from(window.viewport_size().width - taken) - 170.;
            let tight = crowded(room, self.tabs.len() - 1);
            let tabs: Vec<_> = (0..self.tabs.len()).map(|i| self.tab(i, tight, cx)).collect();
            // A Mac has the menus at the top of the screen.
            row.when(!cfg!(target_os = "macos"), |row| row.child(app_menu()))
                .child(self.small_button("back", Octicon::ChevronLeft, "Back", back, cx).when(!back, |button| {
                    button.on_click(cx.listener(|this, _, window, cx| this.step(false, window, cx)))
                }))
                .child(
                    self.small_button("forward", Octicon::ChevronRight, "Forward", forward, cx)
                        .when(!forward, |button| {
                            button.on_click(cx.listener(|this, _, window, cx| this.step(true, window, cx)))
                        }),
                )
                .child(
                    ui::guards_horizontal_scroll(
                        div()
                            .id("tabs")
                            .role(Role::TabList)
                            .min_w_0()
                            .pl(px(6.))
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .overflow_x_scroll()
                            .restrict_scroll_to_axis(),
                    )
                    .track_scroll(&self.strip)
                    .children(tabs),
                )
                .child(
                    self.small_button("new-tab", Octicon::Plus, "New tab", false, cx)
                        .on_click(cx.listener(|_, _, window, cx| window.dispatch_action(Box::new(NewTab), cx))),
                )
                .child(
                    div()
                        .id("empty-tab-strip")
                        .role(Role::Button)
                        .aria_label("Double-click for a new tab")
                        .flex_1()
                        .min_w_0()
                        .h(px(PILL))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                if event.click_count == 2 {
                                    cx.stop_propagation();
                                    this.new_tab(window, cx);
                                }
                            }),
                        ),
                )
        };
        TitleBar::new().h(px(HEIGHT)).bg(transparent_black()).border_color(transparent_black()).child(row)
    }

    // What the menu of a tab does

    fn index_of(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    pub(super) fn close_tab(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.index_of(id) {
            self.close(index, window, cx);
        }
    }

    pub(super) fn copy_tab_reference(
        &mut self,
        id: u64,
        expected_account: u64,
        expected_ref: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.index_of(id) else { return };
        if !hub(cx).read(cx).accounts.iter().any(|a| a.id == expected_account) {
            return;
        }
        let place = &self.tabs[index].place;
        if place.account != expected_account || tab_reference(&place.route).as_deref() != Some(expected_ref) {
            return;
        }
        ui::copy_text_with_notice(expected_ref.to_string(), "Reference copied", window, cx);
    }

    fn toggle_pin(&mut self, id: u64, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.index_of(id).filter(|&i| i > 0) {
            self.tabs[i].pinned ^= true;
            cx.notify();
        }
    }
    pub(super) fn close_others(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.index_of(id).is_none() {
            return;
        }
        for index in
            (1..self.tabs.len()).rev().filter(|&i| self.tabs[i].id != id && !self.tabs[i].pinned).collect::<Vec<_>>()
        {
            self.close(index, window, cx);
        }
        self.show(self.index_of(id).unwrap_or(0), window, cx);
    }

    pub(super) fn close_left(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.index_of(id) else { return };
        for i in (1..index).rev() {
            if !self.tabs[i].pinned {
                self.close(i, window, cx);
            }
        }
    }

    pub(super) fn close_right(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.index_of(id) else { return };
        for i in (index + 1..self.tabs.len()).rev() {
            if !self.tabs[i].pinned {
                self.close(i, window, cx);
            }
        }
    }

    pub(super) fn duplicate(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.index_of(id) else { return };
        let place = self.tabs[index].place.clone();
        self.insert(index + 1, place);
        self.show(index + 1, window, cx);
    }

    fn reorder(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let open = self.tabs[self.active].id;
        // The first one keeps its place.
        let tab = self.tabs.remove(from);
        self.tabs.insert(to.max(1), tab);
        self.active = self.index_of(open).unwrap_or(0);
        self.save(cx);
        cx.notify();
    }

    pub(super) fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = first::start(&hub(cx).read(cx).settings.tabs.new, cx);
        let inbox = place.route == Route::Inbox;
        let there = self.tabs.iter().position(|t| inbox && t.place.route == Route::Inbox);
        let index = there.unwrap_or_else(|| {
            self.insert(self.tabs.len(), place);
            self.tabs.len() - 1
        });
        self.show(index, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn titles_go_when_there_is_no_room_for_them() {
        assert!(!crowded(950., 1) && !crowded(950., 8) && crowded(950., 14));
        assert!(!crowded(40., 1), "the only tab always has its title");
    }

    #[test]
    fn a_tab_gives_way_only_past_its_middle() {
        assert!(gives_way(1, 2, 160., 150.) && !gives_way(1, 2, 140., 150.));
        assert!(gives_way(3, 2, 140., 150.) && !gives_way(3, 2, 160., 150.));
        assert!(!gives_way(2, 2, 160., 150.));
    }

    #[test]
    fn tab_titles_format_all_modes_and_routes() {
        use settings::ThreadTitle::{Number, Repository, Title};

        let issue = Route::Issue { repo: "octo/rocket".into(), number: 42 };
        let pr_files = Route::from_url("https://github.com/octo/rocket/pull/42/files").unwrap();
        let new_issue = Route::NewIssue("octo/rocket".into());
        let inbox = Route::Inbox;

        for (mode, expected_label, expected_expanded, custom) in [
            (Title, "Fix login #42", "Fix login #42", false),
            (Number, "#42 · Fix login", "octo/rocket#42 · Fix login", true),
            (Repository, "rocket#42 · Fix login", "octo/rocket#42 · Fix login", true),
        ] {
            let got = format_tab_title(mode, &issue, "Fix login #42", Some("Fix login"));
            assert_eq!(got.label, expected_label);
            assert_eq!(got.expanded, expected_expanded);
            assert_eq!(got.custom, custom);

            let pr_got = format_tab_title(mode, &pr_files, "Fix login #42", Some("Fix login"));
            assert_eq!(pr_got.label, expected_label);
            assert_eq!(pr_got.expanded, expected_expanded);

            let ni_got = format_tab_title(mode, &new_issue, "New issue · rocket", Some("Ignored"));
            assert_eq!(ni_got.label, "New issue · rocket");
            assert!(!ni_got.custom);

            let ib_got = format_tab_title(mode, &inbox, "Inbox", None);
            assert_eq!(ib_got.label, "Inbox");
            assert!(!ib_got.custom);
        }

        // Numbers in raw subjects are never stripped.
        assert_eq!(format_tab_title(Number, &issue, "Fix #42 #42", Some("Fix #42")).label, "#42 · Fix #42");
        // Empty and whitespace subjects omit the separator cleanly.
        assert_eq!(format_tab_title(Number, &issue, "octo/rocket #42", None).label, "#42");
        assert_eq!(format_tab_title(Repository, &issue, "octo/rocket #42", Some("   ")).label, "rocket#42");
        // Unicode subjects stay intact.
        assert_eq!(
            format_tab_title(Repository, &issue, "日本語 🚀 #42", Some("日本語 🚀")).label,
            "rocket#42 · 日本語 🚀"
        );
        // Empty repo component falls back to number mode.
        let empty_repo = Route::Issue { repo: "octo/".into(), number: 7 };
        assert_eq!(format_tab_title(Repository, &empty_repo, "octo/ #7", Some("Bug")).label, "#7 · Bug");
    }

    #[test]
    fn tab_reference_formats_valid_thread_routes_only() {
        for url in [
            "https://github.com/Octo/Rocket/issues/42",
            "https://github.com/Octo/Rocket/pull/42",
            "https://github.com/Octo/Rocket/pull/42/commits",
            "https://github.com/Octo/Rocket/pull/42/checks",
            "https://github.com/Octo/Rocket/pull/42/files",
        ] {
            let route = Route::from_url(url).unwrap();
            assert_eq!(tab_reference(&route).as_deref(), Some("Octo/Rocket#42"), "{url}");
        }

        for invalid in [
            Route::Issue { repo: "octo/rocket".into(), number: 0 },
            Route::Issue { repo: "octo".into(), number: 42 },
            Route::Issue { repo: "octo/".into(), number: 42 },
            Route::Issue { repo: "/rocket".into(), number: 42 },
            Route::Issue { repo: "a/b/c".into(), number: 42 },
            Route::Issue { repo: "octo/rock et".into(), number: 42 },
            Route::Issue { repo: "octo/rocket\n".into(), number: 42 },
            Route::Issues("octo/rocket".into()),
            Route::Pulls("octo/rocket".into()),
            Route::NewIssue("octo/rocket".into()),
            Route::NewPull { repo: "octo/rocket".into(), range: String::new() },
            Route::Compare { repo: "octo/rocket".into(), range: "main...dev".into() },
            Route::Inbox,
            Route::Repo("octo/rocket".into()),
            Route::Home,
        ] {
            assert_eq!(tab_reference(&invalid), None, "{invalid:?}");
        }
    }
}
