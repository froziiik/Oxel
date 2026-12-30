//! The tabs of a project: making, changing and deleting views, and what is kept on this Mac.

use std::rc::Rc;

use github::projects::{Field, View};
use gpui_kit::{prelude::*, *};
use sync::projects::{ProjectChange, ViewChange};
use ui::{
    ActiveLook, Button, ButtonVariant, ButtonVariants, ContextMenuExt, Disableable, DropdownMenu, Input, InputEvent,
    InputState, Octicon, PopupMenu, PopupMenuItem, WindowExt, color, menu_item, octicon,
};

use super::{
    ProjectPage,
    actions::CellEdit,
    local::{self, LocalView},
    ops::is_pending,
    table::layout_icon,
};
use crate::{
    bits::{gutter, hstack, vstack},
    hub,
    picker::{Picker, PickerEvent, PickerFooter, PickerItem, PickerVisual},
};

pub(super) const LAYOUTS: [(&str, &str); 3] =
    [("TABLE_LAYOUT", "Table"), ("BOARD_LAYOUT", "Board"), ("ROADMAP_LAYOUT", "Roadmap")];

/// The icon GitHub gives a kind of field.
pub(super) fn field_icon(data_type: &str) -> Octicon {
    match data_type {
        "NUMBER" => Octicon::Number,
        "DATE" => Octicon::Calendar,
        "SINGLE_SELECT" => Octicon::SingleSelect,
        "MULTI_SELECT" => Octicon::MultiSelect,
        "ITERATION" => Octicon::Iterations,
        "ASSIGNEES" | "REVIEWERS" => Octicon::People,
        "LABELS" => Octicon::Tag,
        "MILESTONE" => Octicon::Milestone,
        "REPOSITORY" => Octicon::Repo,
        _ => Octicon::Typography,
    }
}

/// Fields that a view can be grouped by.
fn can_group(field: &Field) -> bool {
    !matches!(
        field.data_type.as_str(),
        "TITLE" | "LABELS" | "REVIEWERS" | "LINKED_PULL_REQUESTS" | "SUB_ISSUES_PROGRESS"
    )
}

/// A name nobody uses yet: `Board copy`, `Board copy 2`.
pub(super) fn free_name(wanted: &str, taken: &[&str]) -> String {
    let free = |name: &str| !taken.iter().any(|t| t.eq_ignore_ascii_case(name));
    if free(wanted) {
        return wanted.into();
    }
    (2..).map(|n| format!("{wanted} {n}")).find(|name| free(name)).unwrap_or_default()
}

type Named = Rc<dyn Fn(String, &mut Window, &mut App)>;

struct NameForm {
    input: Entity<InputState>,
    label: &'static str,
    save: Named,
}

impl NameForm {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.input.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        window.close_dialog(cx);
        (self.save.clone())(name, window, cx);
    }
}

impl Render for NameForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.input.read(cx).value().trim().is_empty();
        vstack(16.).py(px(8.)).child(Input::new(&self.input).aria_label("Name")).child(
            hstack(8.)
                .justify_end()
                .child(Button::new("name-cancel").label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                .child(
                    Button::new("name-save")
                        .primary()
                        .label(self.label)
                        .disabled(empty)
                        .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                ),
        )
    }
}

/// Asks for a name.
fn ask_name(
    title: String,
    name: String,
    label: &'static str,
    window: &mut Window,
    cx: &mut App,
    save: impl Fn(String, &mut Window, &mut App) + 'static,
) {
    let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
    let form = cx.new(|cx| {
        cx.subscribe_in(&input, window, |this: &mut NameForm, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => this.submit(window, cx),
            _ => {}
        })
        .detach();
        NameForm { input: input.clone(), label, save: Rc::new(save) }
    });
    window.open_dialog(cx, move |dialog, _, _| dialog.title(title.clone()).w(px(440.)).child(form.clone()));
    // The dialog takes the focus first.
    window.defer(cx, move |window, cx| input.focus_handle(cx).focus(window, cx));
}

impl ProjectPage {
    fn view_by_id(&self, id: &str) -> Option<&View> {
        self.project.as_ref()?.views.iter().find(|v| v.id == id)
    }

    /// Lays what is kept on this Mac over the views from GitHub.
    pub(super) fn apply_local_views(&mut self, cx: &App) {
        let Some(project) = &mut self.project else { return };
        self.github_views.clone_from(&project.views);
        self.local_views.clear();
        let store = &hub(cx).read(cx).store;
        // A copy just got its id: now its sorting and grouping have a place.
        self.copied.retain(|(name, look)| {
            let Some(view) = project.views.iter().find(|v| v.name == *name && !is_pending(&v.id)) else { return true };
            let _ = store.set_setting(&local::key(&view.id), look);
            false
        });
        for view in &mut project.views {
            let key = match self.copied.iter().find(|(name, _)| is_pending(&view.id) && *name == view.name) {
                Some((_, look)) => Some(look.clone()),
                None => store.setting::<LocalView>(&local::key(&view.id)).ok().flatten(),
            };
            let Some(mine) = key.filter(|mine| !mine.is_empty()) else { continue };
            mine.apply(view);
            self.local_views.insert(view.id.clone(), mine);
        }
    }

    /// Goes to the view that was just made, first as we numbered it and then as GitHub did.
    pub(super) fn follow_new_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(name), Some(project)) = (&self.follow_view, &self.project) else { return };
        let Some(view) = project.views.iter().rev().find(|v| v.name == *name) else { return };
        let (number, pending) = (view.number, is_pending(&view.id));
        if !pending {
            self.follow_view = None;
        }
        self.switch_view(Some(number), window, cx);
    }

    pub(super) fn change_local(&mut self, view: &str, change: impl FnOnce(&mut LocalView), cx: &mut Context<Self>) {
        let mut mine = self.local_views.get(view).cloned().unwrap_or_default();
        change(&mut mine);
        if let Some(github) = self.github_views.iter().find(|v| v.id == view) {
            mine = mine.against(github);
        }
        let store = &hub(cx).read(cx).store;
        let _ = if mine.is_empty() {
            store.forget_setting(&local::key(view))
        } else {
            store.set_setting(&local::key(view), &mine)
        };
        self.reload(None, None, cx);
    }

    fn act_view(&mut self, change: ViewChange, cx: &mut Context<Self>) {
        self.act(ProjectChange::View(change), cx);
    }

    fn make_view(&mut self, change: ViewChange, window: &mut Window, cx: &mut Context<Self>) {
        let ViewChange::New { name, .. } = &change else { return };
        self.follow_view = Some(name.clone());
        self.act_view(change, cx);
        self.follow_new_view(window, cx);
    }

    fn new_view(&mut self, layout: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = &self.project else { return };
        let taken: Vec<&str> = project.views.iter().map(|v| v.name.as_str()).collect();
        let (_, kind) = LAYOUTS.into_iter().find(|(id, _)| *id == layout).unwrap_or(LAYOUTS[0]);
        let name = free_name(kind, &taken);
        let view = cx.weak_entity();
        ask_name(format!("New {}", kind.to_lowercase()), name, "Create view", window, cx, move |name, window, cx| {
            let _ = view.update(cx, |this, cx| {
                let Some(project) = &this.project else { return };
                let taken: Vec<&str> = project.views.iter().map(|v| v.name.as_str()).collect();
                let name = free_name(&name, &taken);
                let change = ViewChange::New { name, layout: layout.into(), fields: vec![], filter: None };
                this.make_view(change, window, cx);
            });
        });
    }

    fn duplicate_view(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(project), Some(view)) = (&self.project, self.view_by_id(id)) else { return };
        let taken: Vec<&str> = project.views.iter().map(|v| v.name.as_str()).collect();
        let name = free_name(&format!("{} copy", view.name), &taken);
        let widths = self.local_views.get(id).map(|l| l.widths.clone()).unwrap_or_default();
        let look = LocalView::of(view, widths);
        let change = ViewChange::New {
            name: name.clone(),
            layout: view.layout.clone(),
            fields: view.fields.clone(),
            filter: view.filter.clone().filter(|f| !f.trim().is_empty()),
        };
        if !look.is_empty() {
            self.copied.push((name, look));
        }
        self.make_view(change, window, cx);
    }

    fn rename_view(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.view_by_id(&id).map(|v| v.name.clone()) else { return };
        let view = cx.weak_entity();
        let old = name.clone();
        ask_name("Rename view".into(), name, "Rename", window, cx, move |name, _, cx| {
            if name == old {
                return;
            }
            let _ = view.update(cx, |this, cx| {
                this.act_view(edit(&id, |name_, _, _, _| *name_ = Some(name.clone())), cx);
            });
        });
    }

    fn confirm_delete_view(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.view_by_id(&id).map(|v| v.name.clone()) else { return };
        let view = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, id, name) = (view.clone(), id.clone(), name.clone());
            dialog
                .title(format!("Delete \"{name}\"?"))
                .description("Everybody loses this view. The items in it stay in the project.")
                .show_cancel(true)
                .ok_text("Delete view")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        let _ = hub(cx).read(cx).store.forget_setting(&local::key(&id));
                        this.act_view(ViewChange::Delete { view: id.clone(), name: name.clone() }, cx);
                    });
                    true
                })
        });
    }

    pub(super) fn save_filter(&mut self, cx: &mut Context<Self>) {
        let number = self.active_view_number();
        let Some(view) = self.active_view().filter(|v| !is_pending(&v.id)).map(|v| v.id.clone()) else { return };
        let Some(text) = self.filter_overrides.remove(&number) else { return };
        self.act_view(edit(&view, |_, _, filter, _| *filter = Some(text.trim().into())), cx);
    }

    /// A picker in the middle of nothing: it opens where the menu was.
    #[allow(clippy::too_many_arguments)]
    fn pick(
        &mut self,
        title: &str,
        multi: bool,
        items: Vec<PickerItem>,
        chosen: Vec<String>,
        footer: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl Fn(&mut Self, Vec<String>, &mut Context<Self>) + 'static,
    ) {
        let footer = footer.map(|label| PickerFooter { label: label.into(), icon: Some(Octicon::X) });
        let name = title.to_string();
        let before = chosen.clone();
        let picker = cx.new(|cx| {
            Picker::new(name, "Filter fields".to_string(), multi, items, chosen, window, cx).with_footer(footer)
        });
        cx.subscribe_in(&picker, window, move |this, _, event: &PickerEvent, window, cx| {
            this.cell_edit = None;
            this.focus.clone().focus(window, cx);
            match event {
                PickerEvent::Footer => done(this, vec![], cx),
                PickerEvent::Close(chosen) if *chosen != before => done(this, chosen.clone(), cx),
                PickerEvent::Close(_) => {}
            }
            cx.notify();
        })
        .detach();
        self.picker_at = Some(window.mouse_position());
        let field = Field { id: title.into(), ..Default::default() };
        self.cell_edit = Some(CellEdit::Picker { item_id: String::new(), field, picker, cell_width: None });
        cx.notify();
    }

    fn field_choices(&self, keep: impl Fn(&Field) -> bool) -> Vec<PickerItem> {
        let fields = self.project.iter().flat_map(|p| &p.fields).filter(|f| !is_pending(&f.id) && keep(f));
        fields
            .map(|f| PickerItem {
                id: f.id.clone(),
                title: f.name.clone(),
                detail: None,
                visual: PickerVisual::Icon(field_icon(&f.data_type)),
            })
            .collect()
    }

    fn pick_fields(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.view_by_id(&id) else { return };
        let old = view.fields.clone();
        let items = self.field_choices(|f| f.data_type != "TITLE");
        let chosen = old.iter().filter(|f| items.iter().any(|i| i.id == **f)).cloned().collect();
        self.pick("Visible fields", true, items, chosen, None, window, cx, move |this, chosen, cx| {
            let title = this.project.iter().flat_map(|p| &p.fields).find(|f| f.data_type == "TITLE");
            let fields = visible_order(&old, &chosen, title.map(|f| f.id.as_str()));
            this.act_view(edit(&id, |_, _, _, all| *all = Some(fields)), cx);
        });
    }

    fn pick_group(&mut self, id: String, columns: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.view_by_id(&id) else { return };
        let now = if columns { &view.columns_by } else { &view.group_by };
        let chosen: Vec<String> = now.first().cloned().into_iter().collect();
        let items = if columns {
            self.field_choices(|f| matches!(f.data_type.as_str(), "SINGLE_SELECT" | "ITERATION"))
        } else {
            self.field_choices(can_group)
        };
        let title = if columns { "Column by" } else { "Group by" };
        let none = (!columns && !chosen.is_empty()).then_some("No grouping");
        self.pick(title, false, items, chosen, none, window, cx, move |this, chosen, cx| {
            this.change_local(
                &id,
                |mine| {
                    if columns {
                        mine.columns = Some(chosen);
                    } else {
                        mine.group = Some(chosen);
                    }
                },
                cx,
            );
        });
    }

    fn pick_sort(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.view_by_id(&id) else { return };
        let key = |field: &str, down: bool| format!("{}{field}", if down { "-" } else { "+" });
        let chosen: Vec<String> = view.sort_by.first().map(|(f, down)| key(f, *down)).into_iter().collect();
        let both = |item: PickerItem| {
            let one = |down: bool, words: &str| PickerItem {
                id: key(&item.id, down),
                title: item.title.clone(),
                detail: Some(words.into()),
                visual: PickerVisual::Icon(if down { Octicon::SortDesc } else { Octicon::SortAsc }),
            };
            [one(false, "Ascending"), one(true, "Descending")]
        };
        let items = self.field_choices(|_| true).into_iter().flat_map(both).collect();
        let none = (!chosen.is_empty()).then_some("No sorting");
        self.pick("Sort by", false, items, chosen, none, window, cx, move |this, chosen, cx| {
            let sort = chosen.iter().map(|c| (c[1..].to_string(), c.starts_with('-'))).collect();
            this.change_local(&id, |mine| mine.sort = Some(sort), cx);
        });
    }

    fn view_menu(&self, id: &str, mut menu: PopupMenu, page: &WeakEntity<Self>) -> PopupMenu {
        let Some(view) = self.view_by_id(id).filter(|v| !is_pending(&v.id)) else { return menu };
        let can_update = self.can_update();
        let entry = |label: &str, icon: Octicon, run: fn(&mut Self, String, &mut Window, &mut Context<Self>)| {
            let (page, id) = (page.clone(), id.to_string());
            menu_item(label.to_string(), icon).on_click(move |_, window, cx| {
                let _ = page.update(cx, |this, cx| run(this, id.clone(), window, cx));
            })
        };
        if can_update {
            let active = self.active_view_number() == view.number;
            if active && self.filter_is_modified() {
                menu = menu
                    .item(entry("Save filter to view", Octicon::Filter, |this, _, _, cx| this.save_filter(cx)))
                    .separator();
            }
            menu = menu.item(entry("Rename…", Octicon::Pencil, Self::rename_view)).item(entry(
                "Duplicate",
                Octicon::Copy,
                |this, id, window, cx| this.duplicate_view(&id, window, cx),
            ));
            menu = menu.separator().label("Layout");
            for (layout, label) in LAYOUTS {
                let (page, id) = (page.clone(), id.to_string());
                let on = view.layout == layout;
                menu = menu.item(PopupMenuItem::new(label).checked(on).on_click(move |_, _, cx| {
                    if !on {
                        let change = edit(&id, |_, kind, _, _| *kind = Some(layout.into()));
                        let _ = page.update(cx, |this, cx| this.act_view(change, cx));
                    }
                }));
            }
            if view.layout != "ROADMAP_LAYOUT" {
                menu = menu.separator().item(entry("Visible fields…", Octicon::Eye, Self::pick_fields));
            }
        }
        menu = menu.separator().label(ui::mac!("Only on this Mac"));
        if view.layout == "BOARD_LAYOUT" {
            menu = menu.item(entry("Column by…", Octicon::Columns, |this, id, window, cx| {
                this.pick_group(id, true, window, cx);
            }));
        }
        menu = menu
            .item(entry("Group by…", Octicon::Rows, |this, id, window, cx| this.pick_group(id, false, window, cx)))
            .item(entry("Sort by…", Octicon::SortDesc, Self::pick_sort));
        if self.local_views.contains_key(id) {
            menu = menu.item(entry("Reset to GitHub's", Octicon::Undo, |this, id, _, cx| {
                this.change_local(&id, |mine| *mine = LocalView::default(), cx);
            }));
        }
        if can_update {
            let last = self.github_views.len() < 2;
            menu = menu
                .separator()
                .item(entry("Delete view…", Octicon::Trash, Self::confirm_delete_view).danger().disabled(last));
        }
        menu
    }

    pub(super) fn view_tabs(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = cx.palette();
        let active = self.active_view_number();
        let views = self.project.as_ref().map(|pr| pr.views.as_slice()).unwrap_or(&[]);
        let tabs: Vec<AnyElement> = views
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let on = v.number == active;
                let number = v.number;
                let pending = is_pending(&v.id);
                let mine = self.local_views.contains_key(&v.id);
                let (page, id) = (cx.weak_entity(), v.id.clone());
                let caret = (on && !pending).then(|| {
                    let (page, id) = (page.clone(), id.clone());
                    // Its own press must not count as one of the tab.
                    div().ml(px(-4.)).mr(px(-10.)).child(
                        Button::new("view-menu")
                            .ghost()
                            .xsmall()
                            .icon(Octicon::TriangleDown)
                            .accessibility_label("View options")
                            .dropdown_menu(move |menu, _, cx| match page.upgrade() {
                                Some(this) => this.read(cx).view_menu(&id, menu, &page),
                                None => menu,
                            }),
                    )
                });
                hstack(8.)
                    .id(("view-tab", i))
                    .role(Role::Tab)
                    .aria_label(v.name.clone())
                    .aria_selected(on)
                    .flex_none()
                    .h(px(37.))
                    .px(px(16.))
                    .py(px(8.))
                    .rounded_t(px(6.))
                    .cursor_pointer()
                    .text_color(color(if on { p.fg_default } else { p.fg_muted }))
                    .when(pending, |d| d.opacity(0.6))
                    .when(on, |d| {
                        d.bg(color(p.bg_default))
                            .border_t_1()
                            .border_x_1()
                            .border_color(color(p.border_default))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!on, |d| d.hover(|s| s.bg(color(p.control_transparent_bg_hover))))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.active_view_number() != number {
                            this.switch_view(Some(number), window, cx);
                        }
                    }))
                    .child(octicon(layout_icon(&v.layout), p.fg_muted))
                    .child(v.name.clone())
                    .when(mine, |d| {
                        d.child(
                            div()
                                .id(("view-local", i))
                                .size(px(8.))
                                .flex_none()
                                .rounded_full()
                                .bg(color(p.fg_accent))
                                .tooltip(|window, cx| {
                                    ui::Tooltip::new(ui::mac!("Looks different only on this Mac")).build(window, cx)
                                }),
                        )
                    })
                    .children(caret)
                    .context_menu(move |menu, _, cx| match page.upgrade() {
                        Some(this) => this.read(cx).view_menu(&id, menu, &page),
                        None => menu,
                    })
                    .into_any_element()
            })
            .collect();
        let new = self.can_update().then(|| {
            let page = cx.weak_entity();
            div().flex_none().py(px(4.)).child(
                Button::new("new-view").ghost().small().icon(Octicon::Plus).label("New view").dropdown_menu(
                    move |mut menu, _, _| {
                        for (layout, label) in LAYOUTS {
                            let page = page.clone();
                            menu = menu.item(menu_item(label, layout_icon(layout)).on_click(move |_, window, cx| {
                                let _ = page.update(cx, |this, cx| this.new_view(layout, window, cx));
                            }));
                        }
                        menu
                    },
                ),
            )
        });
        ui::guards_horizontal_scroll(
            hstack(2.)
                .id("project-view-tabs")
                .role(Role::TabList)
                .w_full()
                .overflow_x_scroll()
                .restrict_scroll_to_axis(),
        )
        .track_scroll(&self.tab_scroll)
        .px(gutter(window))
        .pt(px(12.))
        .children(tabs)
        .children(new)
    }
}

/// Changes one or more things of a view: its name, layout, filter and visible fields.
fn edit(
    view: &str,
    set: impl FnOnce(&mut Option<String>, &mut Option<String>, &mut Option<String>, &mut Option<Vec<String>>),
) -> ViewChange {
    let (mut name, mut layout, mut filter, mut fields) = (None, None, None, None);
    set(&mut name, &mut layout, &mut filter, &mut fields);
    ViewChange::Edit { view: view.into(), name, layout, filter, fields }
}

/// The columns after a choice: the old ones keep their order, new ones go to the end. The title is
/// always there.
fn visible_order(old: &[String], chosen: &[String], title: Option<&str>) -> Vec<String> {
    let is_title = |id: &str| Some(id) == title;
    let mut out: Vec<String> = old.iter().filter(|id| is_title(id) || chosen.contains(id)).cloned().collect();
    if let Some(title) = title
        && !out.iter().any(|id| id == title)
    {
        out.insert(0, title.into());
    }
    let new: Vec<String> = chosen.iter().filter(|id| !out.contains(id)).cloned().collect();
    out.extend(new);
    out
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn hidden_and_shown_fields_keep_their_order() {
        let s = |list: &[&str]| list.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(visible_order(&s(&["T", "A", "B"]), &s(&["C", "B"]), Some("T")), s(&["T", "B", "C"]));
        assert_eq!(visible_order(&s(&["A"]), &[], Some("T")), s(&["T"]));
    }

    #[test]
    fn names_of_views_stay_apart() {
        assert_eq!(free_name("Board", &["Table"]), "Board");
        assert_eq!(free_name("Board", &["board", "Board 2"]), "Board 3");
    }
}
