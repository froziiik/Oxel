//! The fields of a project: adding, renaming and deleting them, their options and iterations.

use std::time::{Duration, Instant};

use github::projects::{Choice, Field, Iteration, Project, ProjectAnswer};
use gpui_kit::{prelude::*, *};
use store::{Change, OutboxEntry, OutboxState};
use sync::{
    Action, Priority,
    projects::{self as wants, FieldChange, ProjectChange, Values},
};
use ui::{
    ActiveLook, Button, ButtonVariant, ButtonVariants, Disableable, DropdownMenu, Input, InputEvent, InputState,
    Octicon, PopupMenuItem, Spinner, WindowExt, color, octicon,
};

use super::{
    FRESH, ProjectPage, cells::option_ring, dates::today_day, iterations, needs_project_scope, ops::is_pending,
    permission_box, views::field_icon,
};
use crate::{
    Page, Route,
    bits::{gutter, heading, hstack, icon_button, side_column, subheading, vstack},
    hub, refused,
    repos::{small_note, trouble},
};

const KINDS: [(&str, &str); 6] = [
    ("TEXT", "Text"),
    ("NUMBER", "Number"),
    ("DATE", "Date"),
    ("SINGLE_SELECT", "Single select"),
    ("MULTI_SELECT", "Multi select"),
    ("ITERATION", "Iteration"),
];

const COLORS: [(&str, &str); 8] = [
    ("GRAY", "Gray"),
    ("BLUE", "Blue"),
    ("GREEN", "Green"),
    ("YELLOW", "Yellow"),
    ("ORANGE", "Orange"),
    ("RED", "Red"),
    ("PINK", "Pink"),
    ("PURPLE", "Purple"),
];

fn kind_name(data_type: &str) -> &str {
    KINDS.iter().find(|(id, _)| *id == data_type).map_or("Built in", |(_, name)| name)
}

pub(super) fn refused_label(change: &FieldChange) -> String {
    match change {
        FieldChange::New { name, .. } => format!("Couldn't add the field {name}"),
        FieldChange::Edit { name, .. } => format!("Couldn't change the field {name}"),
        FieldChange::Delete { name, .. } => format!("Couldn't delete the field {name}"),
    }
}

struct OptionRow {
    id: String,
    color: String,
    name: Entity<InputState>,
    words: Entity<InputState>,
}

struct IterationRow {
    id: String,
    title: Entity<InputState>,
    start: Entity<InputState>,
    days: Entity<InputState>,
}

/// What is being typed, and the field it began with.
struct Form {
    /// `None` makes a new one.
    field: Option<Field>,
    data_type: String,
    name: Entity<InputState>,
    options: Vec<OptionRow>,
    iterations: Vec<IterationRow>,
    trouble: Option<String>,
}

pub struct ProjectFieldsPage {
    account: u64,
    owner: String,
    org: bool,
    number: u64,
    project: Option<Project>,
    key: String,
    form: Option<Form>,
    /// A field that was just made, to stay on it once GitHub knows it.
    made: Option<String>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    seen: Instant,
}

impl ProjectPage {
    pub(super) fn open_fields(&self, cx: &mut Context<Self>) {
        let route = Route::ProjectFields { owner: self.owner.clone(), org: self.org, number: self.number };
        let account = self.account;
        hub(cx).clone().update(cx, |hub, cx| hub.open(account, route, false, cx));
    }
}

fn iterations_of(field: &Field) -> Vec<Iteration> {
    let mut all = [field.completed.clone(), field.iterations.clone()].concat();
    all.sort_by(|a, b| a.start_date.cmp(&b.start_date));
    all
}

/// The same options, whether a description is empty or missing.
fn same_options(a: &[Choice], b: &[Choice]) -> bool {
    let words = |c: &Choice| c.description.clone().unwrap_or_default();
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| (&a.id, &a.name, &a.color, words(a)) == (&b.id, &b.name, &b.color, words(b)))
}

fn options_trouble(options: &[Choice]) -> Option<String> {
    if options.is_empty() {
        return Some("A field like this needs at least one option".into());
    }
    for (i, option) in options.iter().enumerate() {
        if option.name.is_empty() {
            return Some("Every option needs a name".into());
        }
        if options[..i].iter().any(|o| o.name.eq_ignore_ascii_case(&option.name)) {
            return Some(format!("There are two options called {}", option.name));
        }
    }
    None
}

impl ProjectFieldsPage {
    pub fn new(
        account: u64,
        owner: String,
        org: bool,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe_in(&hub(cx).clone(), window, |this, _, change: &Change, window, cx| match change {
            Change::Page(account, key) if *account == this.account && *key == this.key => this.reload(None, window, cx),
            Change::Outbox(account) if *account == this.account => cx.notify(),
            _ => {}
        })
        .detach();
        let mut this = Self {
            account,
            key: wants::project(&owner, number).key(),
            owner,
            org,
            number,
            project: None,
            form: None,
            made: None,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            seen: Instant::now(),
        };
        this.reload(Some(FRESH), window, cx);
        this
    }

    fn reload(&mut self, max_age: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        let want = wants::project(&self.owner, self.number);
        if let Some(max_age) = max_age {
            hub(cx).read(cx).engine.want(self.account, want.clone(), Priority::Now, max_age);
        }
        let saved = hub(cx).read(cx).saved::<ProjectAnswer>(self.account, &want);
        let Some(project) = saved.and_then(|a| a.project().cloned()) else {
            self.project = None;
            self.form = None;
            cx.notify();
            return;
        };
        self.project = Some(project);
        let fresh = |this: &Self, id: &str| this.project.as_ref()?.fields.iter().find(|f| f.id == id).cloned();
        if let Some(name) = &self.made {
            let known = |f: &&Field| f.name == *name && !is_pending(&f.id);
            if let Some(field) = self.project.iter().flat_map(|p| &p.fields).find(known).cloned() {
                self.made = None;
                self.edit(Some(field), window, cx);
            }
        } else if self.form.is_none() {
            let first = self.project.iter().flat_map(|p| &p.fields).find(|f| f.own()).cloned();
            if first.is_some() {
                self.edit(first, window, cx);
            }
        } else if let Some(old) = self.form.as_ref().and_then(|f| f.field.clone()) {
            // Words that aren't saved yet stay. Saving notices when the options are others by now.
            match fresh(self, &old.id) {
                Some(field) if field != old && !self.is_changed(cx) => self.edit(Some(field), window, cx),
                Some(_) => {}
                None => self.form = None,
            }
        }
        cx.notify();
    }

    fn input(
        text: impl Into<SharedString>,
        hint: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(text));
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(form) = &mut this.form {
                    form.trouble = None;
                }
                cx.notify();
            }
        })
        .detach();
        input
    }

    fn option_row(option: &Choice, window: &mut Window, cx: &mut Context<Self>) -> OptionRow {
        OptionRow {
            id: option.id.clone(),
            color: option.color.clone(),
            name: Self::input(option.name.clone(), "Name", window, cx),
            words: Self::input(option.description.clone().unwrap_or_default(), "Description", window, cx),
        }
    }

    fn iteration_rows(list: &[Iteration], window: &mut Window, cx: &mut Context<Self>) -> Vec<IterationRow> {
        list.iter()
            .map(|i| IterationRow {
                id: i.id.clone(),
                title: Self::input(i.title.clone(), "Name", window, cx),
                start: Self::input(i.start_date.clone(), "2026-12-31", window, cx),
                days: Self::input(i.duration.to_string(), "14", window, cx),
            })
            .collect()
    }

    /// Opens a field, or a form for a new one.
    fn edit(&mut self, field: Option<Field>, window: &mut Window, cx: &mut Context<Self>) {
        let name = Self::input(field.as_ref().map_or("", |f| f.name.as_str()).to_string(), "Name", window, cx);
        let mut form = Form {
            data_type: field.as_ref().map_or("TEXT", |f| f.data_type.as_str()).to_string(),
            name,
            options: vec![],
            iterations: vec![],
            trouble: None,
            field: None,
        };
        if let Some(field) = &field {
            form.options = field.options.iter().map(|o| Self::option_row(o, window, cx)).collect();
            form.iterations = Self::iteration_rows(&iterations_of(field), window, cx);
        }
        if field.is_none() {
            form.name.update(cx, |input, cx| input.focus(window, cx));
        }
        form.field = field;
        self.form = Some(form);
        cx.notify();
    }

    fn set_kind(&mut self, kind: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else { return };
        form.data_type = kind.into();
        form.trouble = None;
        if kind.ends_with("_SELECT") && form.options.is_empty() {
            self.add_option(window, cx);
        }
        if kind == "ITERATION" && self.form.as_ref().is_some_and(|f| f.iterations.is_empty()) {
            let mut list = vec![];
            for _ in 0..3 {
                list.push(iterations::next(&list, today_day()));
            }
            let rows = Self::iteration_rows(&list, window, cx);
            self.form.as_mut().unwrap().iterations = rows;
        }
        cx.notify();
    }

    fn add_option(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let used = self.form.as_ref().map_or(0, |f| f.options.len());
        let color = COLORS[used % COLORS.len()].0.to_string();
        let row = Self::option_row(&Choice { color, ..Default::default() }, window, cx);
        row.name.update(cx, |input, cx| input.focus(window, cx));
        if let Some(form) = &mut self.form {
            form.options.push(row);
        }
        cx.notify();
    }

    fn typed_options(&self, cx: &App) -> Vec<Choice> {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let rows = self.form.iter().flat_map(|f| &f.options);
        rows.map(|row| Choice {
            id: row.id.clone(),
            name: text(&row.name),
            color: row.color.clone(),
            description: Some(text(&row.words)).filter(|w| !w.is_empty()),
        })
        .collect()
    }

    fn typed_iterations(&self, cx: &App) -> Vec<Iteration> {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let rows = self.form.iter().flat_map(|f| &f.iterations);
        rows.map(|row| Iteration {
            id: row.id.clone(),
            title: text(&row.title),
            start_date: text(&row.start),
            duration: text(&row.days).parse().unwrap_or(0),
        })
        .collect()
    }

    fn change_iterations(
        &mut self,
        change: impl FnOnce(&mut Vec<Iteration>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut list = self.typed_iterations(cx);
        change(&mut list);
        let rows = Self::iteration_rows(&list, window, cx);
        if let Some(form) = &mut self.form {
            (form.iterations, form.trouble) = (rows, None);
        }
        cx.notify();
    }

    /// What saving would send. `None` if there is nothing to save.
    fn change(&self, cx: &App) -> Option<FieldChange> {
        let form = self.form.as_ref()?;
        let name = form.name.read(cx).value().trim().to_string();
        let data_type = form.data_type.clone();
        let (options, mut iterations) = (self.typed_options(cx), self.typed_iterations(cx));
        iterations.sort_by(|a, b| a.start_date.cmp(&b.start_date));
        let Some(field) = &form.field else {
            let is_select = data_type.ends_with("_SELECT");
            let options = if is_select { options } else { vec![] };
            let iterations = if data_type == "ITERATION" { iterations } else { vec![] };
            return Some(FieldChange::New { name, data_type, options, iterations });
        };
        let before = iterations_of(field);
        let values = if data_type.ends_with("_SELECT") && !same_options(&field.options, &options) {
            Some(Values::Options { before: field.options.clone(), after: options })
        } else if data_type == "ITERATION" && before != iterations {
            Some(Values::Iterations { before, after: iterations })
        } else {
            None
        };
        (name != field.name || values.is_some()).then(|| FieldChange::Edit {
            field: field.id.clone(),
            name,
            data_type,
            values,
        })
    }

    fn is_changed(&self, cx: &App) -> bool {
        self.form.as_ref().is_some_and(|f| match f.field {
            Some(_) => self.change(cx).is_some(),
            None => !f.name.read(cx).value().trim().is_empty(),
        })
    }

    fn trouble(&self, change: &FieldChange) -> Option<String> {
        let (name, id) = match change {
            FieldChange::New { name, .. } => (name, None),
            FieldChange::Edit { name, field, .. } => (name, Some(field)),
            FieldChange::Delete { .. } => return None,
        };
        if name.is_empty() {
            return Some("The field needs a name".into());
        }
        let fields = self.project.iter().flat_map(|p| &p.fields);
        if fields.filter(|f| Some(&f.id) != id).any(|f| f.name.eq_ignore_ascii_case(name)) {
            return Some(format!("There is a field called {name} already"));
        }
        match change {
            FieldChange::New { data_type, options, .. } if data_type.ends_with("_SELECT") => options_trouble(options),
            FieldChange::New { iterations, .. } => iterations::trouble(iterations),
            FieldChange::Edit { values: Some(Values::Options { after, .. }), .. } => options_trouble(after),
            FieldChange::Edit { values: Some(Values::Iterations { after, .. }), .. } => iterations::trouble(after),
            _ => None,
        }
    }

    /// Options or iterations that items lose when this is saved.
    fn lost(change: &FieldChange) -> Vec<String> {
        let FieldChange::Edit { values: Some(values), .. } = change else { return vec![] };
        match values {
            Values::Options { before, after } => {
                before.iter().filter(|b| after.iter().all(|a| a.id != b.id)).map(|b| b.name.clone()).collect()
            }
            Values::Iterations { before, after } => {
                before.iter().filter(|b| after.iter().all(|a| a.id != b.id)).map(|b| b.title.clone()).collect()
            }
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(change) = self.change(cx) else { return };
        if let Some(why) = self.trouble(&change) {
            if let Some(form) = &mut self.form {
                form.trouble = Some(why);
            }
            cx.notify();
            return;
        }
        let lost = Self::lost(&change);
        if lost.is_empty() {
            self.send(change, window, cx);
            return;
        }
        let view = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, change) = (view.clone(), change.clone());
            dialog
                .title(format!("Delete {}?", lost.join(", ")))
                .description("Items that have it now lose their value. That can't be undone.")
                .show_cancel(true)
                .ok_text("Delete and save")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.send(change.clone(), window, cx));
                    true
                })
        });
    }

    fn send(&mut self, change: FieldChange, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = &self.project else { return };
        self.made = match &change {
            FieldChange::New { name, .. } => Some(name.clone()),
            _ => None,
        };
        let edited = match &change {
            FieldChange::Edit { field, .. } => Some(field.clone()),
            _ => None,
        };
        let action = Action::Project {
            owner: self.owner.clone(),
            number: self.number,
            project: project.id.clone(),
            change: ProjectChange::Field(change),
        };
        let _ = hub(cx).read(cx).engine.act(self.account, action);
        // From here on the form shows what GitHub has, and follows when it answers.
        self.reload(None, window, cx);
        if let Some(id) = edited {
            let field = self.project.iter().flat_map(|p| &p.fields).find(|f| f.id == id).cloned();
            if field.is_some() {
                self.edit(field, window, cx);
            }
        }
    }

    fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.form.as_ref().and_then(|f| f.field.clone()) else { return };
        let view = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, field) = (view.clone(), field.clone());
            dialog
                .title(format!("Delete the field \"{}\"?", field.name))
                .description("Every item loses its value in it. That can't be undone.")
                .show_cancel(true)
                .ok_text("Delete field")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.form = None;
                        this.send(
                            FieldChange::Delete { field: field.id.clone(), name: field.name.clone() },
                            window,
                            cx,
                        );
                    });
                    true
                })
        });
    }

    /// Opens another field, after asking about changes that aren't saved.
    fn leave_for(&mut self, field: Option<Field>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_changed(cx) {
            self.made = None;
            self.edit(field, window, cx);
            return;
        }
        let view = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, field) = (view.clone(), field.clone());
            dialog
                .title("Discard changes?")
                .description("This field has changes that aren't saved.")
                .show_cancel(true)
                .ok_text("Discard")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.edit(field.clone(), window, cx));
                    true
                })
        });
    }

    fn refused(&self, cx: &App) -> Vec<(OutboxEntry, String)> {
        let entries = hub(cx).read(cx).store.outbox(Some(self.account)).unwrap_or_default();
        let failed = entries.into_iter().filter(|e| e.state == OutboxState::Failed);
        failed
            .filter_map(|entry| match serde_json::from_str(&entry.action).ok()? {
                Action::Project { owner, number, change: ProjectChange::Field(change), .. }
                    if owner.eq_ignore_ascii_case(&self.owner) && number == self.number =>
                {
                    Some((entry, refused_label(&change)))
                }
                _ => None,
            })
            .collect()
    }

    // Drawing

    fn list(&self, project: &Project, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let open = self.form.as_ref().and_then(|f| f.field.as_ref()).map(|f| f.id.clone());
        let row = |field: &Field, own: bool| {
            let on = open.as_deref() == Some(field.id.as_str());
            let (id, target) = (SharedString::from(format!("field-{}", field.id)), field.clone());
            hstack(8.)
                .id(id)
                .w_full()
                .h(px(32.))
                .px(px(8.))
                .rounded(px(6.))
                .when(is_pending(&field.id), |d| d.opacity(0.6))
                .when(on, |d| d.bg(color(p.control_transparent_bg_selected)).font_weight(FontWeight::SEMIBOLD))
                .child(octicon(field_icon(&field.data_type), p.fg_muted))
                .child(div().min_w_0().truncate().child(field.name.clone()))
                .when(!own, |d| d.text_color(color(p.fg_muted)))
                .when(own, |d| {
                    d.role(Role::Button)
                        .aria_label(field.name.clone())
                        .cursor_pointer()
                        .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if !is_pending(&target.id) && !on {
                                this.leave_for(Some(target.clone()), window, cx);
                            }
                        }))
                })
        };
        let (own, others): (Vec<&Field>, Vec<&Field>) = project.fields.iter().partition(|f| f.own());
        vstack(2.)
            .w(px(240.))
            .flex_none()
            .children(own.into_iter().map(|f| row(f, true)))
            .child(div().pt(px(12.)).pb(px(4.)).px(px(8.)).child(small_note("Come from issues and pull requests", cx)))
            .children(others.into_iter().map(|f| row(f, false)))
    }

    fn option_rows(&self, form: &Form, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let last = form.options.len().saturating_sub(1);
        let rows = form.options.iter().enumerate().map(|(i, row)| {
            let page = cx.weak_entity();
            let now = row.color.clone();
            let label = COLORS.iter().find(|(id, _)| *id == now).map_or("Gray", |(_, name)| name);
            let pick = Button::new(("option-color", i))
                .label(label)
                .dropdown_caret(true)
                .accessibility_label("Color")
                .dropdown_menu(move |mut menu, _, _| {
                    for (id, name) in COLORS {
                        let page = page.clone();
                        menu = menu.item(PopupMenuItem::new(name).checked(id == now).on_click(move |_, _, cx| {
                            let _ = page.update(cx, |this, cx| {
                                if let Some(row) = this.form.as_mut().and_then(|f| f.options.get_mut(i)) {
                                    row.color = id.into();
                                }
                                cx.notify();
                            });
                        }));
                    }
                    menu
                });
            let swap = |a: usize, b: usize| {
                cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                    if let Some(form) = this.form.as_mut().filter(|f| a.max(b) < f.options.len()) {
                        form.options.swap(a, b);
                    }
                    cx.notify();
                })
            };
            let up = icon_button(("option-up", i), Octicon::ArrowUp, "Move up", p);
            let down = icon_button(("option-down", i), Octicon::ArrowDown, "Move down", p);
            let gone = |b: Stateful<Div>| b.invisible();
            hstack(8.)
                .w_full()
                .child(option_ring(&row.color, p))
                .child(div().w(px(180.)).flex_none().child(Input::new(&row.name).aria_label("Name of the option")))
                .child(div().flex_1().min_w_0().child(Input::new(&row.words).aria_label("Description")))
                .child(div().w(px(104.)).flex_none().child(pick))
                .child(if i == 0 { gone(up) } else { up.on_click(swap(i, i.wrapping_sub(1))) })
                .child(if i == last { gone(down) } else { down.on_click(swap(i, i + 1)) })
                .child(icon_button(("option-delete", i), Octicon::Trash, "Delete option", p).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some(form) = this.form.as_mut().filter(|f| i < f.options.len()) {
                            form.options.remove(i);
                        }
                        cx.notify();
                    },
                )))
        });
        vstack(8.).w_full().child(subheading("Options")).children(rows).child(
            hstack(0.).child(
                Button::new("add-option")
                    .icon(Octicon::Plus)
                    .label("Add option")
                    .on_click(cx.listener(|this, _, window, cx| this.add_option(window, cx))),
            ),
        )
    }

    fn iteration_list(&self, form: &Form, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let typed = self.typed_iterations(cx);
        let over = form.field.as_ref().map(|f| f.completed.as_slice()).unwrap_or(&[]);
        let rows = form.iterations.iter().enumerate().flat_map(|(i, row)| {
            let days = iterations::break_before(&typed, i);
            let gap = (days > 0).then(|| {
                hstack(8.)
                    .w_full()
                    .child(div().flex_1().h(px(1.)).bg(color(p.border_muted)))
                    .child(small_note(format!("Break of {days} day{}", if days == 1 { "" } else { "s" }), cx))
                    .child(icon_button(("break-close", i), Octicon::X, "Remove break", p).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.change_iterations(|list| iterations::shift_from(list, i, -days), window, cx);
                        },
                    )))
                    .child(div().flex_1().h(px(1.)).bg(color(p.border_muted)))
                    .into_any_element()
            });
            let done = over.iter().any(|o| o.id == row.id);
            let line = hstack(8.)
                .w_full()
                .when(done, |d| d.opacity(0.6))
                .child(div().flex_1().min_w_0().child(Input::new(&row.title).aria_label("Name of the iteration")))
                .child(div().w(px(128.)).flex_none().child(Input::new(&row.start).aria_label("Start")))
                .child(div().w(px(64.)).flex_none().child(Input::new(&row.days).aria_label("Days")))
                .child(div().flex_none().text_color(color(p.fg_muted)).child("days"))
                .child(
                    Button::new(("break", i))
                        .label("Break before")
                        .tooltip("A week without an iteration. Later ones move too.")
                        .disabled(i == 0)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.change_iterations(|list| iterations::shift_from(list, i, 7), window, cx);
                        })),
                )
                .child(icon_button(("iteration-delete", i), Octicon::Trash, "Delete iteration", p).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if let Some(form) = this.form.as_mut().filter(|f| i < f.iterations.len()) {
                            form.iterations.remove(i);
                        }
                        cx.notify();
                    }),
                ))
                .into_any_element();
            gap.into_iter().chain([line])
        });
        let rows: Vec<AnyElement> = rows.collect();
        vstack(8.).w_full().child(subheading("Iterations")).children(rows).child(hstack(0.).child(
            Button::new("add-iteration").icon(Octicon::Plus).label("Add iteration").on_click(cx.listener(
                |this, _, window, cx| {
                    this.change_iterations(|list| list.push(iterations::next(list, today_day())), window, cx);
                },
            )),
        ))
    }

    fn form(&self, form: &Form, cx: &mut Context<Self>) -> Div {
        let is_new = form.field.is_none();
        let changed = self.is_changed(cx);
        let kind = kind_name(&form.data_type).to_string();
        let kind: AnyElement = if is_new {
            let page = cx.weak_entity();
            let now = form.data_type.clone();
            Button::new("field-kind")
                .label(kind)
                .icon(field_icon(&form.data_type))
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for (id, name) in KINDS {
                        let page = page.clone();
                        menu = menu.item(PopupMenuItem::new(name).checked(id == now).on_click(move |_, window, cx| {
                            let _ = page.update(cx, |this, cx| this.set_kind(id, window, cx));
                        }));
                    }
                    menu
                })
                .into_any_element()
        } else {
            hstack(8.)
                .h(px(32.))
                .text_color(color(cx.palette().fg_muted))
                .child(octicon(field_icon(&form.data_type), cx.palette().fg_muted))
                .child(kind)
                .into_any_element()
        };
        let part = |label: &'static str, inner: AnyElement| {
            vstack(6.).child(div().font_weight(FontWeight::SEMIBOLD).child(label)).child(inner)
        };
        let old = form.field.clone();
        vstack(20.)
            .flex_1()
            .min_w_0()
            .child(
                hstack(16.)
                    .items_start()
                    .child(
                        part("Name", Input::new(&form.name).aria_label("Name of the field").into_any_element())
                            .w(px(280.)),
                    )
                    .child(part("Type", kind)),
            )
            .when(form.data_type.ends_with("_SELECT"), |d| d.child(self.option_rows(form, cx)))
            .when(form.data_type == "ITERATION", |d| d.child(self.iteration_list(form, cx)))
            .children(form.trouble.clone().map(|why| trouble(why, cx)))
            .child(
                hstack(8.)
                    .child(
                        Button::new("field-save")
                            .primary()
                            .label(if is_new { "Create field" } else { "Save" })
                            .disabled(!changed)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .when(changed && !is_new, |d| {
                        d.child(
                            Button::new("field-discard")
                                .label("Discard")
                                .on_click(cx.listener(move |this, _, window, cx| this.edit(old.clone(), window, cx))),
                        )
                    })
                    .child(div().flex_1())
                    .when(!is_new, |d| {
                        d.child(
                            Button::new("field-delete")
                                .danger()
                                .label("Delete field…")
                                .on_click(cx.listener(|this, _, window, cx| this.confirm_delete(window, cx))),
                        )
                    }),
            )
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        let center =
            |inner: AnyElement| div().w_full().py(px(64.)).flex().justify_center().child(inner).into_any_element();
        let Some(project) = &self.project else {
            let state = hub(cx).read(cx).engine.page_state(self.account, &self.key);
            if needs_project_scope(self.account, &state, cx) {
                return center(permission_box(self.address().url(), cx));
            }
            return match state.error {
                Some(error) => center(refused::failed(self.account, &error, Octicon::Alert, cx).into_any_element()),
                None if state.loading => center(Spinner::new().into_any_element()),
                None => center(heading("Project not found").into_any_element()),
            };
        };
        if !project.viewer_can_update {
            return center(div().child("You can look at this project, but not change its fields.").into_any_element());
        }
        let right = match &self.form {
            Some(form) if self.made.is_none() => self.form(form, cx).into_any_element(),
            Some(_) => div().flex_1().flex().justify_center().py(px(32.)).child(Spinner::new()).into_any_element(),
            None => vstack(8.)
                .flex_1()
                .child(subheading("No field chosen"))
                .child(small_note("Fields say more about an item, such as how urgent or how large it is.", cx))
                .into_any_element(),
        };
        hstack(32.).items_start().w_full().child(self.list(project, cx)).child(right).into_any_element()
    }

    fn address(&self) -> Route {
        Route::ProjectFields { owner: self.owner.clone(), org: self.org, number: self.number }
    }
}

impl Focusable for ProjectFieldsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for ProjectFieldsPage {
    fn title(&self, _: &App) -> SharedString {
        match &self.project {
            Some(p) => format!("Fields · {}", p.title).into(),
            None => format!("Fields · {}/#{}", self.owner, self.number).into(),
        }
    }

    fn icon(&self, cx: &App) -> (Octicon, u32) {
        (Octicon::Project, cx.palette().fg_muted)
    }
}

impl Render for ProjectFieldsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.seen.elapsed() > Duration::from_secs(FRESH) {
            cx.defer_in(window, |this, window, cx| this.reload(Some(FRESH), window, cx));
        }
        self.seen = Instant::now();
        // A new field that was refused: its form comes back.
        let refused = self.refused(cx);
        if self.made.is_some() && !refused.is_empty() {
            self.made = None;
        }
        let p = cx.palette();
        let title = self.project.as_ref().map(|p| p.title.clone()).unwrap_or_default();
        let account = self.account;
        let back = Route::Project { owner: self.owner.clone(), org: self.org, number: self.number, view: None };
        let new = self.project.as_ref().is_some_and(|p| p.viewer_can_update).then(|| {
            Button::new("new-field")
                .icon(Octicon::Plus)
                .label("New field")
                .on_click(cx.listener(|this, _, window, cx| this.leave_for(None, window, cx)))
        });
        let head = hstack(8.)
            .flex_none()
            .w_full()
            .px(gutter(window))
            .py(px(16.))
            .border_b_1()
            .border_color(color(p.border_muted))
            .child(icon_button("fields-back", Octicon::ArrowLeft, "Back to the project", p).on_click(
                move |_, _, cx| {
                    let back = back.clone();
                    hub(cx).clone().update(cx, |hub, cx| hub.open(account, back, false, cx));
                },
            ))
            .child(heading("Fields"))
            .child(div().flex_1().min_w_0().truncate().text_color(color(p.fg_muted)).child(title))
            .children(new);
        div()
            .key_context("ProjectFields")
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(color(p.bg_default))
            .child(head)
            .child(
                div().id("project-fields").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).child(
                    side_column(window)
                        .py(px(24.))
                        .child(vstack(16.).children(refused::banners(&refused, cx)).child(self.body(cx))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    fn choice(id: &str, name: &str) -> Choice {
        Choice { id: id.into(), name: name.into(), color: "RED".into(), description: None }
    }

    #[test]
    fn an_empty_description_is_no_change() {
        let mut other = choice("1", "A");
        other.description = Some(String::new());
        assert!(same_options(&[choice("1", "A")], &[other]));
        assert!(!same_options(&[choice("1", "A")], &[choice("1", "B")]));
        assert!(!same_options(&[choice("1", "A"), choice("2", "B")], &[choice("2", "B"), choice("1", "A")]), "order");
    }

    #[test]
    fn options_need_names_of_their_own() {
        assert!(options_trouble(&[]).is_some());
        assert!(options_trouble(&[choice("1", "A"), choice("", "a")]).is_some());
        assert_eq!(options_trouble(&[choice("1", "A"), choice("", "B")]), None);
    }

    #[test]
    fn deleting_options_says_what_items_lose() {
        let change = FieldChange::Edit {
            field: "F".into(),
            name: "F".into(),
            data_type: "SINGLE_SELECT".into(),
            values: Some(Values::Options {
                before: vec![choice("1", "A"), choice("2", "B")],
                after: vec![choice("2", "C")],
            }),
        };
        assert_eq!(ProjectFieldsPage::lost(&change), ["A"]);
    }
}
