//! Pages for creating a new issue (`Route::NewIssue`) or pull request (`Route::NewPull`).

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};

use github::{
    code::ContentEntry,
    editing::{Branch, BranchComparison, FormField, IssueTemplate, OrgIssueType, RepoTemplates, RepoTemplatesAnswer},
    models::{Label, Milestone, Team, User},
    projects::{ProjectCard, ProjectsAnswer},
};
use gpui_kit::{prelude::*, *};
use serde::{Deserialize, Serialize};
use store::{Change, OutboxState};
use sync::{
    Action, Created, Edit, Priority, Want, editing,
    projects::{self, InTo},
};
use ui::{
    ActiveLook, Button, ButtonVariants, Checkbox, Disableable, DropdownMenu, Input, InputEvent, InputState, Octicon,
    PopupMenuItem, Spinner, Switch, Textarea, TextareaState, color, octicon, time,
};

use crate::{
    How, Page, Route, avatar,
    bits::{
        counter, gutter, heading, hstack, icon_button, label_chip, page_column, page_row, person, strong, tag, vstack,
    },
    editor::{EditorEvent, MarkdownEditor},
    hub,
    patch::PatchList,
    picker::{Picker, PickerEvent, PickerFooter, PickerItem, PickerVisual},
    thread::side::type_color,
};

gpui_kit::actions!(create, [Submit]);

pub(crate) fn keys() -> Vec<crate::keys::Key> {
    use crate::keys::key;
    vec![key("cmd-enter", Submit, Some("CreatePage"), "Submit", "Create")]
}

const FRESH: u64 = 120;
const SIDEBAR_W: f32 = 296.;

/// Turns a branch name like `feat/add-dark-mode` into `"Add dark mode"`.
fn humanize_branch(name: &str) -> String {
    let tail = name.rsplit('/').next().unwrap_or(name);
    let spaced = tail.replace(['-', '_'], " ");
    let trimmed = spaced.trim();
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn split_range(range: &str) -> (String, String) {
    if let Some((a, b)) = range.split_once("...") {
        (a.to_string(), b.to_string())
    } else if let Some((a, b)) = range.split_once("..") {
        (a.to_string(), b.to_string())
    } else if !range.is_empty() {
        (String::new(), range.to_string())
    } else {
        (String::new(), String::new())
    }
}

fn has_project_scope(account: u64, cx: &App) -> bool {
    hub(cx).read(cx).engine.has_scope(account, "project") == Some(true)
}

pub(crate) fn open_projects<'a>(answers: impl IntoIterator<Item = &'a ProjectsAnswer>) -> Vec<ProjectCard> {
    let mut seen = HashSet::new();
    let mut out = vec![];
    for card in answers
        .into_iter()
        .filter_map(|answer| answer.owner.as_ref())
        .flat_map(|owner| owner.projects.nodes.iter().flatten())
    {
        if card.closed {
            continue;
        }
        let key = format!("{}/{}", card.owner.login, card.number).to_lowercase();
        if seen.insert(key) {
            out.push(card.clone());
        }
    }
    out
}

pub(crate) fn project_item(card: &ProjectCard) -> PickerItem {
    let id = format!("{}/{}", card.owner.login, card.number);
    PickerItem { title: card.title.clone(), detail: Some(id.clone()), id, visual: PickerVisual::Icon(Octicon::Table) }
}

pub(crate) fn project_choices<'a>(answers: impl IntoIterator<Item = &'a ProjectsAnswer>) -> Vec<PickerItem> {
    open_projects(answers).iter().map(project_item).collect()
}

pub(crate) fn load_projects(account: u64, repo: &str, cx: &App) -> Vec<ProjectCard> {
    let org = repo.split_once('/').map_or(repo, |(o, _)| o);
    let wants = [projects::of_repo(repo, false, "", None), projects::of_owner(org, false, "", None)];
    let shared = hub(cx).read(cx);
    let answers: Vec<_> = wants.iter().filter_map(|w| shared.saved::<ProjectsAnswer>(account, w)).collect();
    open_projects(answers.iter().map(std::ops::Deref::deref))
}

fn resolve_projects(
    chosen: &[String],
    known: &[ProjectCard],
    prev: &[InTo],
    titles: &mut HashMap<String, String>,
) -> Vec<InTo> {
    chosen
        .iter()
        .filter_map(|key| {
            if let Some(card) =
                known.iter().find(|c| format!("{}/{}", c.owner.login, c.number).eq_ignore_ascii_case(key))
            {
                titles.insert(card.id.clone(), card.title.clone());
                Some(InTo { id: card.id.clone(), owner: card.owner.login.clone(), number: card.number })
            } else {
                prev.iter().find(|p| format!("{}/{}", p.owner, p.number).eq_ignore_ascii_case(key)).cloned()
            }
        })
        .collect()
}

fn project_rows(
    projects: &[InTo],
    known: &[ProjectCard],
    titles: &HashMap<String, String>,
    p: &ui::Palette,
) -> Vec<AnyElement> {
    projects
        .iter()
        .map(|proj| {
            let title = known
                .iter()
                .find(|c| c.id == proj.id)
                .map(|c| c.title.clone())
                .or_else(|| titles.get(&proj.id).cloned())
                .unwrap_or_else(|| format!("{}/{}", proj.owner, proj.number));
            hstack(6.)
                .child(octicon(Octicon::Table, p.fg_muted))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .into_any_element()
        })
        .collect()
}

// ---------------------------------------------------------------------------
// NewIssuePage
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct IssueDraft {
    #[serde(default)]
    fields: Vec<FormField>,
    title: String,
    body: String,
    labels: Vec<String>,
    assignees: Vec<String>,
    milestone: Option<u64>,
    kind: Option<String>,
    #[serde(default)]
    projects: Vec<InTo>,
}

impl IssueDraft {
    fn is_empty(&self) -> bool {
        self.fields.is_empty()
            && self.title.is_empty()
            && self.body.is_empty()
            && self.labels.is_empty()
            && self.assignees.is_empty()
            && self.milestone.is_none()
            && self.kind.is_none()
            && self.projects.is_empty()
    }
}

fn issue_draft_key(account: u64, repo: &str) -> String {
    format!("new-issue:{account}:{repo}")
}

/// Puts a line of text, such as a link to code, into the issue the user will write next.
pub(crate) fn add_to_issue_draft(account: u64, repo: &str, text: &str, cx: &App) {
    let (store, key) = (&hub(cx).read(cx).store, issue_draft_key(account, repo));
    let mut draft: IssueDraft = store.setting(&key).ok().flatten().unwrap_or_default();
    if !draft.body.is_empty() {
        draft.body = format!("{}\n\n", draft.body.trim_end());
    }
    draft.body.push_str(text);
    draft.body.push('\n');
    let _ = store.set_setting(&key, &draft);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IssuePicker {
    Assignees,
    Labels,
    Type,
    Projects,
    Milestone,
}

pub struct NewIssuePage {
    account: u64,
    repo: String,
    keys: HashSet<String>,
    templates: Vec<IssueTemplate>,
    fields: Vec<FormField>,
    controls: HashMap<usize, FormControl>,
    /// True once the user chose a template (or Blank issue), or when a draft existed.
    template_chosen: bool,
    title: Entity<InputState>,
    body: Entity<MarkdownEditor>,
    assignees: Vec<String>,
    labels: Vec<String>,
    projects: Vec<InTo>,
    project_titles: HashMap<String, String>,
    milestone: Option<u64>,
    kind: Option<String>,
    known_assignees: Vec<User>,
    known_labels: Vec<Label>,
    known_projects: Vec<ProjectCard>,
    known_milestones: Vec<Milestone>,
    known_types: Vec<OrgIssueType>,
    picker: Option<(IssuePicker, Entity<Picker>)>,
    create_more: bool,
    pending_id: Option<u64>,
    error: Option<String>,
    last_created: Option<u64>,
    save_draft: Option<Task<()>>,
    focus: FocusHandle,
}

enum FormControl {
    Line(Entity<InputState>),
    Area(Entity<TextareaState>),
}

impl NewIssuePage {
    fn load_fields(&mut self, fields: Vec<FormField>, window: &mut Window, cx: &mut Context<Self>) {
        self.controls.clear();
        self.fields = fields;
        for (i, f) in self.fields.iter().enumerate() {
            let control = match f.kind.as_str() {
                "input" => {
                    let input = cx.new(|cx| {
                        InputState::new(window, cx).placeholder(f.placeholder.clone()).default_value(f.value.clone())
                    });
                    cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change)
                            && let Some(FormControl::Line(active)) = this.controls.get(&i)
                            && *active == input
                        {
                            this.fields[i].value = input.read(cx).value().to_string();
                            this.keep_draft(cx);
                            cx.notify();
                        }
                    })
                    .detach();
                    FormControl::Line(input)
                }
                "textarea" => {
                    let area = cx.new(|cx| {
                        TextareaState::new(window, cx)
                            .auto_grow(3, 12)
                            .placeholder(f.placeholder.clone())
                            .default_value(f.value.clone())
                    });
                    cx.subscribe(&area, move |this, input, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change)
                            && let Some(FormControl::Area(active)) = this.controls.get(&i)
                            && *active == input
                        {
                            this.fields[i].value = input.read(cx).value().to_string();
                            this.keep_draft(cx);
                            cx.notify();
                        }
                    })
                    .detach();
                    FormControl::Area(area)
                }
                _ => continue,
            };
            self.controls.insert(i, control);
        }
    }
    fn choose_option(&mut self, i: usize, j: usize, cx: &mut Context<Self>) {
        let Some(field) = self.fields.get_mut(i) else { return };
        if j >= field.options.len() {
            return;
        }
        let checked = !field.options[j].checked;
        if field.kind == "dropdown" && !field.multiple {
            for o in &mut field.options {
                o.checked = false;
            }
        }
        field.options[j].checked = checked;
        self.keep_draft(cx);
        cx.notify();
    }
    fn form_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.fields
            .iter()
            .enumerate()
            .map(|(i, f)| {
                if f.kind == "markdown" {
                    return div().child(f.value.clone()).into_any_element();
                }
                let label = format!("{}{}", f.label, if f.required { " *" } else { "" });
                let mut row = vstack(6.).child(strong(label.clone())).when(!f.description.is_empty(), |d| {
                    d.child(div().text_color(color(cx.palette().fg_muted)).child(f.description.clone()))
                });
                match self.controls.get(&i) {
                    Some(FormControl::Line(input)) => row = row.child(Input::new(input).aria_label(label)),
                    Some(FormControl::Area(area)) => row = row.child(Textarea::new(area).aria_label(label)),
                    None if f.kind == "dropdown" => {
                        let selected = f
                            .options
                            .iter()
                            .filter(|o| o.checked)
                            .map(|o| o.label.as_str())
                            .collect::<Vec<_>>()
                            .join(", ");
                        let view = cx.weak_entity();
                        row = row.child(
                            Button::new(("form-select", i))
                                .label(if selected.is_empty() { "Select…".into() } else { selected })
                                .accessibility_label(label)
                                .dropdown_caret(true)
                                .dropdown_menu(move |mut menu, _, cx| {
                                    let Some(page) = view.upgrade() else { return menu };
                                    let Some(field) = page.read(cx).fields.get(i) else { return menu };
                                    menu = menu.scrollable(true).max_h(px(320.));
                                    for (j, opt) in field.options.iter().enumerate() {
                                        let view = view.clone();
                                        menu = menu.item(
                                            PopupMenuItem::new(opt.label.clone()).checked(opt.checked).on_click(
                                                move |_, _, cx| {
                                                    let _ = view.update(cx, |this, cx| this.choose_option(i, j, cx));
                                                },
                                            ),
                                        );
                                    }
                                    menu
                                }),
                        );
                    }
                    None => {
                        for (j, o) in f.options.iter().enumerate() {
                            row = row.child(
                                Checkbox::new(SharedString::from(format!("form-{i}-{j}")))
                                    .label(format!("{}{}", o.label, if o.required { " *" } else { "" }))
                                    .checked(o.checked)
                                    .on_change(cx.listener(move |this, _: &bool, _, cx| this.choose_option(i, j, cx))),
                            );
                        }
                    }
                }
                row.into_any_element()
            })
            .collect()
    }

    pub fn new(account: u64, repo: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this: &mut Self, cx| {
            if this.save_draft.is_some() {
                this.flush_draft(cx);
            }
        })
        .detach();
        let hub_ent = hub(cx).clone();
        let draft: IssueDraft =
            hub_ent.read(cx).store.setting(&issue_draft_key(account, &repo)).ok().flatten().unwrap_or_default();
        let template_chosen = !draft.is_empty();

        let title_val = draft.title.clone();
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Title").default_value(title_val));
        cx.subscribe(&title, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.keep_draft(cx);
                cx.notify();
            }
        })
        .detach();

        let body = cx.new(|cx| {
            let text = draft.body.clone();
            let mut ed = MarkdownEditor::new(account, repo.clone(), "Add a description", text, (8, 28), window, cx);
            ed.take_files(window, cx);
            ed
        });
        cx.subscribe(&body, |this, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::Change) {
                this.keep_draft(cx);
                cx.notify();
            }
        })
        .detach();

        cx.subscribe_in(&hub_ent, window, |this, _, change: &Change, window, cx| match change {
            Change::Page(acc, key) if *acc == this.account && this.keys.contains(key) => {
                this.reload(cx);
            }
            Change::Outbox(acc) if *acc == this.account => {
                this.check_outbox(window, cx);
            }
            Change::Image(_) => cx.notify(),
            _ => {}
        })
        .detach();

        let mut this = Self {
            account,
            repo,
            keys: HashSet::new(),
            templates: vec![],
            fields: vec![],
            controls: HashMap::new(),
            template_chosen,
            title,
            body,
            assignees: draft.assignees,
            labels: draft.labels,
            projects: draft.projects,
            project_titles: HashMap::new(),
            milestone: draft.milestone,
            kind: draft.kind,
            known_assignees: vec![],
            known_labels: vec![],
            known_projects: vec![],
            known_milestones: vec![],
            known_types: vec![],
            picker: None,
            create_more: false,
            pending_id: None,
            error: None,
            last_created: None,
            save_draft: None,
            focus: cx.focus_handle(),
        };
        this.load_fields(draft.fields, window, cx);
        this.reload(cx);
        this.ask(cx);
        this
    }

    fn want(&mut self, want: Want, max_age: u64, cx: &App) {
        self.keys.insert(want.key());
        hub(cx).read(cx).engine.want(self.account, want, Priority::Now, max_age);
    }

    fn ask(&mut self, cx: &App) {
        let repo = self.repo.clone();
        let org = repo.split_once('/').map_or(repo.as_str(), |(o, _)| o).to_string();
        self.want(editing::templates(&repo), FRESH, cx);
        self.want(editing::issue_template_files(&repo), FRESH, cx);
        self.want(editing::assignees(&repo), FRESH, cx);
        self.want(editing::labels(&repo), FRESH, cx);
        self.want(editing::milestones(&repo), FRESH, cx);
        self.want(editing::issue_types(&org), FRESH, cx);
        if has_project_scope(self.account, cx) {
            self.want(projects::of_repo(&repo, false, "", None), FRESH, cx);
            self.want(projects::of_owner(&org, false, "", None), FRESH, cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let store = hub(cx).read(cx).store.clone();
        let repo = self.repo.clone();
        let org = repo.split_once('/').map_or(repo.as_str(), |(o, _)| o).to_string();
        self.templates = store
            .page_as::<RepoTemplatesAnswer>(self.account, &editing::templates(&repo).key())
            .ok()
            .flatten()
            .and_then(|a| a.repository)
            .map(|repo| repo.issue_templates)
            .unwrap_or_default();
        let entries = store
            .page_as::<Vec<ContentEntry>>(self.account, &editing::issue_template_files(&repo).key())
            .ok()
            .flatten()
            .unwrap_or_default();
        // Bound the requests and parsing work for a repository-controlled directory.
        let files = entries.into_iter().filter(|entry| {
            let lower = entry.name.to_ascii_lowercase();
            entry.kind == "file"
                && entry.size <= 64 * 1024
                && !entry.name.contains(['/', '\\'])
                && (lower.ends_with(".yml") || lower.ends_with(".yaml"))
                && !matches!(lower.as_str(), "config.yml" | "config.yaml")
        });
        for entry in files.take(16) {
            let want = editing::issue_template_file(&repo, &entry.name);
            let key = want.key();
            if !self.keys.contains(&key) {
                self.want(want, FRESH, cx);
            }
            if let Ok(Some(page)) = store.page(self.account, &key)
                && page.body.len() <= 64 * 1024
                && let Some(form) = IssueTemplate::from_yaml(&entry.name, &page.body)
            {
                if let Some(tpl) = self
                    .templates
                    .iter_mut()
                    .find(|tpl| tpl.filename == form.filename || tpl.name.eq_ignore_ascii_case(&form.name))
                {
                    if !form.fields.is_empty() {
                        *tpl = form;
                    }
                } else {
                    self.templates.push(form);
                }
            }
        }
        self.known_assignees =
            store.list(self.account, &editing::assignees(&repo).key()).ok().flatten().unwrap_or_default();
        self.known_labels = store.list(self.account, &editing::labels(&repo).key()).ok().flatten().unwrap_or_default();
        self.known_milestones =
            store.list(self.account, &editing::milestones(&repo).key()).ok().flatten().unwrap_or_default();
        self.known_types =
            store.page_as(self.account, &editing::issue_types(&org).key()).ok().flatten().unwrap_or_default();
        if has_project_scope(self.account, cx) {
            self.known_projects = load_projects(self.account, &repo, cx);
        }

        let people = self.known_assignees.clone();
        self.body.update(cx, |ed, _| ed.set_people(people));
        self.refresh_picker(cx);
        cx.notify();
    }

    fn flush_draft(&self, cx: &App) {
        let draft = IssueDraft {
            fields: self.fields.clone(),
            title: self.title.read(cx).value().to_string(),
            body: self.body.read(cx).value(cx).to_string(),
            labels: self.labels.clone(),
            assignees: self.assignees.clone(),
            milestone: self.milestone,
            kind: self.kind.clone(),
            projects: self.projects.clone(),
        };
        let _ = hub(cx).read(cx).store.set_setting(&issue_draft_key(self.account, &self.repo), &draft);
    }

    fn keep_draft(&mut self, cx: &mut Context<Self>) {
        self.save_draft = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(350)).await;
            let _ = this.update(cx, |this, cx| {
                this.save_draft = None;
                this.flush_draft(cx);
            });
        }));
    }

    fn clear_draft(&mut self, cx: &App) {
        self.save_draft = None;
        let _ = hub(cx).read(cx).store.set_setting(&issue_draft_key(self.account, &self.repo), &IssueDraft::default());
    }

    fn choose_template(&mut self, tpl: Option<&IssueTemplate>, window: &mut Window, cx: &mut Context<Self>) {
        self.template_chosen = true;
        self.load_fields(tpl.map(|t| t.fields.clone()).unwrap_or_default(), window, cx);
        if let Some(tpl) = tpl {
            if let Some(t) = &tpl.title {
                self.title.update(cx, |i, cx| i.set_value(t.clone(), window, cx));
            }
            if self.fields.is_empty()
                && let Some(b) = &tpl.body
            {
                self.body.update(cx, |ed, cx| ed.set_value(b.clone(), window, cx));
            }
        }
        self.title.update(cx, |i, cx| i.focus(window, cx));
        self.keep_draft(cx);
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.pending_id.is_some() || !self.fields.iter().all(FormField::complete) {
            return;
        }
        let title = self.title.read(cx).value().trim().to_string();
        if title.is_empty() {
            return;
        }
        let extra = self.body.read(cx).value(cx).to_string();
        let body = self
            .fields
            .iter()
            .filter_map(FormField::markdown)
            .chain((!extra.is_empty()).then_some(extra))
            .collect::<Vec<_>>()
            .join("\n\n");
        let action = Action::CreateIssue {
            repo: self.repo.clone(),
            title,
            body,
            labels: self.labels.clone(),
            assignees: self.assignees.clone(),
            milestone: self.milestone,
            kind: self.kind.clone(),
            projects: self.projects.clone(),
        };
        match hub(cx).read(cx).engine.create(self.account, action) {
            Ok(id) => {
                self.pending_id = Some(id);
                self.error = None;
                self.last_created = None;
                cx.notify();
            }
            Err(e) => {
                self.error = Some(e.to_string());
                cx.notify();
            }
        }
    }

    fn check_outbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.pending_id else { return };
        let hub_ent = hub(cx).clone();
        let store = hub_ent.read(cx).store.clone();
        if let Ok(Some(created)) = store.setting::<Created>(&format!("created:{id}")) {
            self.pending_id = None;
            self.error = None;
            self.clear_draft(cx);
            if self.create_more {
                self.last_created = Some(created.number);
                self.fields.clear();
                self.controls.clear();
                self.title.update(cx, |i, cx| i.set_value("", window, cx));
                self.body.update(cx, |ed, cx| ed.set_value("", window, cx));
                self.assignees.clear();
                self.labels.clear();
                self.projects.clear();
                self.project_titles.clear();
                self.milestone = None;
                self.kind = None;
                cx.notify();
            } else {
                let route = Route::Issue { repo: created.repo, number: created.number };
                let account = self.account;
                hub_ent.update(cx, |h, cx| h.open_as(How::Replace, account, route, cx));
            }
            return;
        }
        if let Ok(entries) = store.outbox(Some(self.account))
            && let Some(entry) = entries.into_iter().find(|e| e.id == id as i64 && e.state == OutboxState::Failed)
        {
            self.pending_id = None;
            self.error = Some(entry.error.clone().unwrap_or_else(|| "GitHub refused to create this issue.".into()));
            let _ = hub_ent.read(cx).engine.take_back(&entry);
            cx.notify();
        }
    }

    fn open_picker(&mut self, kind: IssuePicker, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((cur, _)) = &self.picker
            && *cur == kind
        {
            self.picker = None;
            cx.notify();
            return;
        }
        let (title, placeholder, multi, selected, footer) = match kind {
            IssuePicker::Assignees => {
                let me = hub(cx).read(cx).account(self.account).map(|a| a.login.clone()).unwrap_or_default();
                let footer = (!me.is_empty() && !self.assignees.iter().any(|a| a.eq_ignore_ascii_case(&me)))
                    .then(|| PickerFooter { label: "Assign yourself".into(), icon: Some(Octicon::PersonAdd) });
                ("Assignees", "Filter people", true, self.assignees.clone(), footer)
            }
            IssuePicker::Labels => ("Labels", "Filter labels", true, self.labels.clone(), None),
            IssuePicker::Type => {
                let footer =
                    self.kind.is_some().then(|| PickerFooter { label: "Clear type".into(), icon: Some(Octicon::X) });
                ("Issue type", "Filter types", false, self.kind.clone().into_iter().collect(), footer)
            }
            IssuePicker::Projects => {
                let selected = self.projects.iter().map(|p| format!("{}/{}", p.owner, p.number)).collect();
                ("Projects", "Filter projects", true, selected, None)
            }
            IssuePicker::Milestone => {
                let footer = self
                    .milestone
                    .is_some()
                    .then(|| PickerFooter { label: "Clear milestone".into(), icon: Some(Octicon::X) });
                (
                    "Milestone",
                    "Filter milestones",
                    false,
                    self.milestone.map(|m| m.to_string()).into_iter().collect(),
                    footer,
                )
            }
        };
        let items = self.picker_items(kind, cx);
        let picker = cx.new(|cx| {
            let picker = Picker::new(title, placeholder, multi, items, selected, window, cx).with_footer(footer);
            match kind {
                IssuePicker::Labels => picker.for_labels(self.account, &self.repo, cx),
                IssuePicker::Milestone => picker.looked_up(),
                _ => picker,
            }
        });
        if matches!(kind, IssuePicker::Milestone) {
            crate::milestones::picker::attach(&picker, self.account, &self.repo, cx);
        }
        cx.subscribe_in(&picker, window, move |this, _, event: &PickerEvent, window, cx| {
            this.picker = None;
            match event {
                PickerEvent::Close(chosen) => match kind {
                    IssuePicker::Assignees => this.assignees = chosen.clone(),
                    IssuePicker::Labels => this.labels = chosen.clone(),
                    IssuePicker::Type => this.kind = chosen.first().cloned(),
                    IssuePicker::Projects => {
                        this.projects =
                            resolve_projects(chosen, &this.known_projects, &this.projects, &mut this.project_titles);
                    }
                    IssuePicker::Milestone => {
                        if !crate::milestones::picker::action(
                            this.account,
                            &this.repo,
                            chosen,
                            window,
                            cx,
                            |this, n, cx| {
                                this.milestone = Some(n);
                                this.keep_draft(cx);
                                cx.notify()
                            },
                        ) {
                            this.milestone = chosen.first().and_then(|s| s.parse().ok());
                        }
                    }
                },
                PickerEvent::Footer => match kind {
                    IssuePicker::Assignees => {
                        if let Some(me) = hub(cx).read(cx).account(this.account).map(|a| a.login.clone())
                            && !this.assignees.iter().any(|a| a.eq_ignore_ascii_case(&me))
                        {
                            this.assignees.push(me);
                        }
                    }
                    IssuePicker::Type => this.kind = None,
                    IssuePicker::Milestone => this.milestone = None,
                    IssuePicker::Labels | IssuePicker::Projects => {}
                },
            }
            this.keep_draft(cx);
            cx.notify();
        })
        .detach();
        self.picker = Some((kind, picker));
        cx.notify();
    }

    fn refresh_picker(&mut self, cx: &mut Context<Self>) {
        let Some((kind, picker)) = self.picker.as_ref().map(|(k, p)| (*k, p.clone())) else { return };
        if matches!(kind, IssuePicker::Milestone) {
            return;
        }
        let items = self.picker_items(kind, cx);
        picker.update(cx, |p, cx| p.set_items(items, false, cx));
    }

    fn picker_items(&self, kind: IssuePicker, cx: &App) -> Vec<PickerItem> {
        let p = cx.palette();
        match kind {
            IssuePicker::Assignees => self
                .known_assignees
                .iter()
                .map(|u| PickerItem {
                    id: u.login.clone(),
                    title: u.login.clone(),
                    detail: u.name.clone(),
                    visual: PickerVisual::Avatar { account: self.account, url: u.avatar_url.clone() },
                })
                .collect(),
            IssuePicker::Labels => self
                .known_labels
                .iter()
                .map(|l| {
                    let hex = u32::from_str_radix(&l.color, 16).unwrap_or(0x00ed_eded);
                    PickerItem {
                        id: l.name.clone(),
                        title: l.name.clone(),
                        detail: l.description.clone().filter(|d| !d.is_empty()),
                        visual: PickerVisual::Color(hex),
                    }
                })
                .collect(),
            IssuePicker::Type => self
                .known_types
                .iter()
                .filter(|t| t.is_enabled)
                .map(|t| {
                    let hex = type_color(t.color.as_deref(), p) >> 8;
                    PickerItem {
                        id: t.name.clone(),
                        title: t.name.clone(),
                        detail: t.description.clone().filter(|d| !d.is_empty()),
                        visual: PickerVisual::Color(hex),
                    }
                })
                .collect(),
            IssuePicker::Projects => self.known_projects.iter().map(project_item).collect(),
            IssuePicker::Milestone => vec![],
        }
    }

    fn render_template_chooser(&self, templates: &[IssueTemplate], cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let rows: Vec<AnyElement> =
            templates
                .iter()
                .enumerate()
                .map(|(i, tpl)| {
                    let tpl_clone = tpl.clone();
                    hstack(12.)
                        .id(("tpl", i))
                        .p(px(14.))
                        .when(i > 0, |d| d.border_t_1().border_color(color(p.border_muted)))
                        .child(vstack(2.).flex_1().min_w_0().child(strong(tpl.name.clone())).children(
                            tpl.about.as_ref().filter(|a| !a.is_empty()).map(|about| {
                                div().text_size(px(12.)).text_color(color(p.fg_muted)).child(about.clone())
                            }),
                        ))
                        .child(Button::new(("pick-tpl", i)).primary().small().label("Get started").on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.choose_template(Some(&tpl_clone), window, cx);
                            }),
                        ))
                        .into_any_element()
                })
                .collect();

        div()
            .id("template-chooser")
            .flex_1()
            .overflow_y_scroll()
            .px(px(24.))
            .py(px(16.))
            .child(
                vstack(12.).max_w(px(720.)).mx_auto().child(heading("Choose a template")).child(
                    vstack(0.).rounded(px(6.)).border_1().border_color(color(p.border_default)).children(rows).child(
                        hstack(12.)
                            .p(px(14.))
                            .border_t_1()
                            .border_color(color(p.border_muted))
                            .bg(color(p.bg_muted))
                            .child(
                                vstack(2.).flex_1().child(strong("Blank issue")).child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(color(p.fg_muted))
                                        .child("Start with an empty issue."),
                                ),
                            )
                            .child(
                                Button::new("blank-issue").small().label("Open a blank issue").on_click(
                                    cx.listener(|this, _, window, cx| this.choose_template(None, window, cx)),
                                ),
                            ),
                    ),
                ),
            )
            .into_any_element()
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let section = |title: &'static str,
                       kind: IssuePicker,
                       none: &'static str,
                       rows: Vec<AnyElement>,
                       cx: &mut Context<Self>| {
            let empty = rows.is_empty();
            vstack(8.)
                .py(px(12.))
                .border_b_1()
                .border_color(color(p.border_muted))
                .child(
                    hstack(4.)
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(color(p.fg_muted))
                                .child(title),
                        )
                        .child(
                            icon_button(SharedString::from(format!("new-issue-gear-{title}")), Octicon::Gear, title, p)
                                .size(px(24.))
                                .on_click(cx.listener(move |this, _, window, cx| this.open_picker(kind, window, cx))),
                        ),
                )
                .children(rows)
                .when(empty, |d| d.child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(none)))
        };

        let assignees: Vec<AnyElement> = self
            .assignees
            .iter()
            .map(|login| {
                let u = self
                    .known_assignees
                    .iter()
                    .find(|u| u.login.eq_ignore_ascii_case(login))
                    .cloned()
                    .unwrap_or_else(|| User { login: login.clone(), ..Default::default() });
                person(self.account, &u, cx).into_any_element()
            })
            .collect();

        let labels: Vec<AnyElement> = if self.labels.is_empty() {
            vec![]
        } else {
            let chips = self.labels.iter().map(|name| {
                let l = self
                    .known_labels
                    .iter()
                    .find(|l| l.name.eq_ignore_ascii_case(name))
                    .cloned()
                    .unwrap_or_else(|| Label { name: name.clone(), ..Default::default() });
                label_chip(&l, p)
            });
            vec![div().flex().flex_wrap().gap(px(4.)).children(chips).into_any_element()]
        };

        let types: Vec<AnyElement> = self
            .kind
            .as_ref()
            .map(|name| {
                let col = self
                    .known_types
                    .iter()
                    .find(|t| t.name.eq_ignore_ascii_case(name))
                    .and_then(|t| t.color.as_deref());
                let tint = type_color(col, p);
                tag(name.clone(), tint, tint).into_any_element()
            })
            .into_iter()
            .collect();

        let milestone: Vec<AnyElement> = self
            .milestone
            .map(|num| {
                let title = self
                    .known_milestones
                    .iter()
                    .find(|m| m.number == num)
                    .map(|m| m.title.clone())
                    .unwrap_or_else(|| format!("Milestone #{num}"));
                hstack(6.).child(octicon(Octicon::Milestone, p.fg_muted)).child(title).into_any_element()
            })
            .into_iter()
            .collect();

        let show_projects = has_project_scope(self.account, cx);
        let projects = project_rows(&self.projects, &self.known_projects, &self.project_titles, p);

        vstack(0.)
            .w(px(SIDEBAR_W))
            .flex_none()
            .child(section("Assignees", IssuePicker::Assignees, "No one", assignees, cx))
            .child(section("Labels", IssuePicker::Labels, "None", labels, cx))
            .when(!self.known_types.is_empty() || self.kind.is_some(), |d| {
                d.child(section("Type", IssuePicker::Type, "None", types, cx))
            })
            .when(show_projects, |d| d.child(section("Projects", IssuePicker::Projects, "None yet", projects, cx)))
            .child(section("Milestone", IssuePicker::Milestone, "None", milestone, cx))
    }
}

impl Focusable for NewIssuePage {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        let choosing = !self.template_chosen && !self.templates.is_empty();
        let start = !choosing && self.title.read(cx).value().is_empty();
        if start { self.title.focus_handle(cx) } else { self.focus.clone() }
    }
}

impl Page for NewIssuePage {
    fn title(&self, _: &App) -> SharedString {
        let short = self.repo.split('/').next_back().unwrap_or(&self.repo);
        format!("New issue · {short}").into()
    }

    fn heading(&self, _: &App) -> SharedString {
        format!("{} · New issue", self.repo.replace('/', " / ")).into()
    }

    fn icon(&self, cx: &App) -> (Octicon, u32) {
        (Octicon::IssueOpened, cx.palette().fg_open)
    }

    fn route(&self) -> Option<Route> {
        Some(Route::NewIssue(self.repo.clone()))
    }
}

impl Render for NewIssuePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let templates = &self.templates;
        if !self.template_chosen && !templates.is_empty() {
            return div()
                .id("new-issue-page")
                .key_context("CreatePage")
                .track_focus(&self.focus)
                .size_full()
                .flex()
                .flex_col()
                .bg(color(p.bg_default))
                .child(self.render_template_chooser(templates, cx));
        }

        let empty_title = self.title.read(cx).value().trim().is_empty();
        let submitting = self.pending_id.is_some();
        let account = self.account;
        let repo = self.repo.clone();

        let error_banner = self.error.as_ref().map(|err| {
            hstack(8.)
                .px(px(12.))
                .py(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(color(p.border_danger_muted))
                .bg(color(p.bg_danger_muted))
                .child(octicon(Octicon::Alert, p.fg_danger))
                .child(div().flex_1().min_w_0().child(crate::refused::why(err)))
                .children(crate::refused::use_gh(self.account, err, None, cx))
        });

        let created_banner = self.last_created.map(|num| {
            hstack(8.)
                .px(px(12.))
                .py(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(color(p.border_success_muted))
                .bg(color(p.bg_success_muted))
                .child(octicon(Octicon::CheckCircleFill, p.fg_success))
                .child(div().child(format!("Created issue #{num}.")))
                .child(
                    div()
                        .id("open-created")
                        .role(Role::Link)
                        .aria_label(format!("Open issue #{num}"))
                        .cursor_pointer()
                        .text_color(color(p.fg_link))
                        .hover(|s| s.underline())
                        .on_click(move |e, _, cx| {
                            let route = Route::Issue { repo: repo.clone(), number: num };
                            hub(cx).clone().update(cx, |h, cx| h.open(account, route, e.modifiers().secondary(cx), cx));
                        })
                        .child("Open"),
                )
        });

        let picker_overlay = self.picker.as_ref().map(|(_, picker)| {
            deferred(div().absolute().top(px(80.)).right(px(24.)).child(picker.clone())).with_priority(2)
        });

        div()
            .id("new-issue-page")
            .key_context("CreatePage")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(color(p.bg_default))
            .on_action(cx.listener(|this, _: &Submit, _, cx| this.submit(cx)))
            .child(
                div()
                    .id("new-issue-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(self.body.read(cx).scroll())
                    .py(px(16.))
                    .child(page_row(
                        window,
                        hstack(24.)
                            .items_start()
                            .child(
                                vstack(12.)
                                    .flex_1()
                                    .min_w_0()
                                    .child(hstack(8.).child(heading("Create new issue").flex_1()).when(
                                        !templates.is_empty(),
                                        |d| {
                                            d.child(Button::new("switch-template").ghost().label("Templates").on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.template_chosen = false;
                                                    cx.notify();
                                                }),
                                            ))
                                        },
                                    ))
                                    .children(error_banner)
                                    .children(created_banner)
                                    .child(Input::new(&self.title).aria_label("Issue title"))
                                    .children(self.form_rows(cx))
                                    .when(!self.fields.iter().all(FormField::complete), |d| {
                                        d.child(
                                            div()
                                                .text_color(color(p.fg_muted))
                                                .child("Complete the required fields marked with *."),
                                        )
                                    })
                                    .child(self.body.clone())
                                    .child(
                                        hstack(12.)
                                            .justify_end()
                                            .child(
                                                hstack(6.)
                                                    .child(
                                                        Switch::new("create-more").checked(self.create_more).on_click(
                                                            cx.listener(|this, checked: &bool, _, cx| {
                                                                this.create_more = *checked;
                                                                cx.notify();
                                                            }),
                                                        ),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(12.))
                                                            .text_color(color(p.fg_muted))
                                                            .child("Create more"),
                                                    ),
                                            )
                                            .child(
                                                Button::new("create-issue")
                                                    .primary()
                                                    .label(if submitting { "Creating…" } else { "Create issue" })
                                                    .disabled(
                                                        empty_title
                                                            || submitting
                                                            || !self.fields.iter().all(FormField::complete),
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                                            ),
                                    ),
                            )
                            .child(self.sidebar(cx)),
                    )),
            )
            .children(picker_overlay)
    }
}

// ---------------------------------------------------------------------------
// NewPullPage
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PullPicker {
    Base,
    Head,
    Reviewers,
    Assignees,
    Labels,
    Projects,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PullTab {
    Files,
    Commits,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PullDraft {
    title: String,
    body: String,
}

fn pull_draft_key(account: u64, repo: &str, head: &str) -> String {
    format!("new-pull:{account}:{repo}:{head}")
}

mod stack;
pub struct NewPullPage {
    stack: stack::Choice,
    account: u64,
    repo: String,
    base: String,
    head: String,
    keys: HashSet<String>,
    templates: Option<RepoTemplates>,
    branches: Vec<Branch>,
    comparison: Option<BranchComparison>,
    title: Entity<InputState>,
    body: Entity<MarkdownEditor>,
    title_touched: bool,
    body_touched: bool,
    draft: bool,
    reviewers: Vec<String>,
    assignees: Vec<String>,
    labels: Vec<String>,
    projects: Vec<InTo>,
    project_titles: HashMap<String, String>,
    known_reviewers: Vec<User>,
    known_teams: Vec<Team>,
    known_assignees: Vec<User>,
    known_labels: Vec<Label>,
    known_projects: Vec<ProjectCard>,
    picker: Option<(PullPicker, Entity<Picker>)>,
    tab: PullTab,
    patches: Entity<PatchList>,
    pending_id: Option<u64>,
    save_draft: Option<Task<()>>,
    error: Option<String>,
    focus: FocusHandle,
}

impl NewPullPage {
    pub fn new(account: u64, repo: String, range: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this: &mut Self, cx| {
            if this.save_draft.is_some() {
                this.flush_draft(cx);
            }
        })
        .detach();
        let (base, head) = split_range(&range);
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Title"));
        cx.subscribe(&title, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.title_touched = true;
                this.keep_draft(cx);
                cx.notify();
            }
        })
        .detach();

        let body = cx.new(|cx| {
            let mut ed = MarkdownEditor::new(account, repo.clone(), "Add a description", "", (6, 20), window, cx);
            ed.take_files(window, cx);
            ed
        });
        cx.subscribe(&body, |this, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::Change) {
                this.body_touched = true;
                this.keep_draft(cx);
                cx.notify();
            }
        })
        .detach();

        let open_repo = repo.clone();
        let on_open = Rc::new(move |path: &str, bg: bool, cx: &mut App| {
            let route = Route::Code { repo: open_repo.clone(), rev: String::new(), path: path.to_string() };
            hub(cx).clone().update(cx, |h, cx| h.open(account, route, bg, cx));
        });
        let patches = cx.new(|_| PatchList::new(Some(on_open)));

        let hub_ent = hub(cx).clone();
        cx.subscribe_in(&hub_ent, window, |this, _, change: &Change, window, cx| match change {
            Change::Page(acc, key) if *acc == this.account && this.keys.contains(key) => {
                this.reload(window, cx);
            }
            Change::Outbox(acc) if *acc == this.account => {
                this.check_outbox(cx);
            }
            Change::Image(_) => cx.notify(),
            _ => {}
        })
        .detach();

        let mut this = Self {
            account,
            repo,
            base,
            head,
            keys: HashSet::new(),
            templates: None,
            branches: vec![],
            comparison: None,
            title,
            body,
            title_touched: false,
            body_touched: false,
            stack: Default::default(),
            draft: false,
            reviewers: vec![],
            assignees: vec![],
            labels: vec![],
            projects: vec![],
            project_titles: HashMap::new(),
            known_reviewers: vec![],
            known_teams: vec![],
            known_assignees: vec![],
            known_labels: vec![],
            known_projects: vec![],
            picker: None,
            tab: PullTab::Files,
            patches,
            pending_id: None,
            save_draft: None,
            error: None,
            focus: cx.focus_handle(),
        };
        this.take_draft(window, cx);
        this.reload(window, cx);
        this.ask(cx);
        this
    }

    fn flush_draft(&self, cx: &App) {
        if self.head.is_empty() || self.pending_id.is_some() {
            return;
        }
        let draft = PullDraft {
            title: self.title.read(cx).value().to_string(),
            body: self.body.read(cx).value(cx).to_string(),
        };
        let _ = hub(cx).read(cx).store.set_setting(&pull_draft_key(self.account, &self.repo, &self.head), &draft);
    }

    /// Title and description, by branch: they describe what is on it. The title can be a suggestion.
    fn keep_draft(&mut self, cx: &mut Context<Self>) {
        self.save_draft = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let _ = this.update(cx, |this, cx| {
                this.save_draft = None;
                this.flush_draft(cx);
            });
        }));
    }

    /// What was written about this branch before. Suggestions don't replace it.
    fn take_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = pull_draft_key(self.account, &self.repo, &self.head);
        let draft: PullDraft = hub(cx).read(cx).store.setting(&key).ok().flatten().unwrap_or_default();
        if !self.title_touched && !draft.title.is_empty() {
            self.title_touched = true;
            self.title.update(cx, |title, cx| title.set_value(draft.title, window, cx));
        }
        if !self.body_touched && !draft.body.is_empty() {
            self.body_touched = true;
            self.body.update(cx, |body, cx| body.set_value(draft.body, window, cx));
        }
    }

    fn range(&self) -> String {
        if self.base.is_empty() || self.head.is_empty() {
            String::new()
        } else {
            format!("{}...{}", self.base, self.head)
        }
    }

    fn want(&mut self, want: Want, max_age: u64, cx: &App) {
        self.keys.insert(want.key());
        hub(cx).read(cx).engine.want(self.account, want, Priority::Now, max_age);
    }

    fn ask(&mut self, cx: &App) {
        let repo = self.repo.clone();
        self.want(editing::templates(&repo), FRESH, cx);
        self.want(editing::branches(&repo), FRESH, cx);
        self.want(editing::collaborators(&repo), FRESH, cx);
        self.want(editing::teams(&repo), FRESH, cx);
        self.want(editing::assignees(&repo), FRESH, cx);
        self.want(editing::labels(&repo), FRESH, cx);
        if has_project_scope(self.account, cx) {
            let org = repo.split_once('/').map_or(repo.as_str(), |(o, _)| o).to_string();
            self.want(projects::of_repo(&repo, false, "", None), FRESH, cx);
            self.want(projects::of_owner(&org, false, "", None), FRESH, cx);
        }
        self.ask_compare(cx);
    }

    fn ask_compare(&mut self, cx: &App) {
        if !self.base.is_empty() {
            self.want(sync::stacks::parent_pull(&self.repo, &self.base), 15, cx);
        }
        if !self.base.is_empty() && !self.head.is_empty() && self.base != self.head {
            self.want(editing::branch_comparison(&self.repo, &self.base, &self.head), 30, cx);
        }
    }

    fn set_branches(&mut self, base: String, head: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.base == base && self.head == head {
            return;
        }
        self.base = base;
        self.head = head;
        self.comparison = None;
        self.patches.update(cx, |p, cx| p.set_files(vec![], cx));
        self.take_draft(window, cx);
        self.reload(window, cx);
        self.ask_compare(cx);
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = hub(cx).read(cx).store.clone();
        self.templates = store
            .page_as::<RepoTemplatesAnswer>(self.account, &editing::templates(&self.repo).key())
            .ok()
            .flatten()
            .and_then(|a| a.repository);
        if self.base.is_empty()
            && let Some(def) = self
                .templates
                .as_ref()
                .and_then(|t| t.default_branch_ref.as_ref())
                .map(|r| r.name.clone())
                .filter(|s| !s.is_empty())
        {
            self.base = def;
            self.ask_compare(cx);
        }

        self.load_parent(cx);
        self.branches =
            store.list(self.account, &editing::branches(&self.repo).key()).ok().flatten().unwrap_or_default();
        self.known_reviewers =
            store.list(self.account, &editing::collaborators(&self.repo).key()).ok().flatten().unwrap_or_default();
        self.known_teams =
            store.list(self.account, &editing::teams(&self.repo).key()).ok().flatten().unwrap_or_default();
        self.known_assignees =
            store.list(self.account, &editing::assignees(&self.repo).key()).ok().flatten().unwrap_or_default();
        self.known_labels =
            store.list(self.account, &editing::labels(&self.repo).key()).ok().flatten().unwrap_or_default();
        if has_project_scope(self.account, cx) {
            self.known_projects = load_projects(self.account, &self.repo, cx);
        }

        let people = self.known_assignees.clone();
        self.body.update(cx, |ed, _| ed.set_people(people));

        if !self.base.is_empty() && !self.head.is_empty() && self.base != self.head {
            let key = editing::branch_comparison(&self.repo, &self.base, &self.head).key();
            if let Ok(Some(cmp)) = store.page_as::<BranchComparison>(self.account, &key) {
                let files = cmp.files.clone();
                self.patches.update(cx, |p, cx| p.set_files(files, cx));
                if !self.title_touched {
                    let suggested = if cmp.commits.len() == 1 {
                        cmp.commits[0].title().to_string()
                    } else {
                        humanize_branch(&self.head)
                    };
                    if !suggested.is_empty() {
                        self.title.update(cx, |i, cx| i.set_value(suggested, window, cx));
                    }
                }
                if !self.body_touched {
                    let tpl_body = self
                        .templates
                        .as_ref()
                        .and_then(|t| t.pull_request_templates.first())
                        .and_then(|t| t.body.clone())
                        .filter(|s| !s.trim().is_empty());
                    let commit_body =
                        if cmp.commits.len() == 1 { cmp.commits[0].description().map(str::to_string) } else { None };
                    if let Some(prefill) = tpl_body.or(commit_body) {
                        self.body.update(cx, |ed, cx| ed.set_value(prefill, window, cx));
                    }
                }
                self.comparison = Some(cmp);
            }
        }
        self.refresh_picker(cx);
        cx.notify();
    }

    fn can_create(&self, cx: &App) -> bool {
        !self.base.is_empty()
            && !self.head.is_empty()
            && self.base != self.head
            && !self.title.read(cx).value().trim().is_empty()
            && self.comparison.as_ref().is_none_or(|c| c.total_commits > 0 && c.status != "identical")
            && self.pending_id.is_none()
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.can_create(cx) {
            return;
        }
        let title = self.title.read(cx).value().trim().to_string();
        let body = self.body.read(cx).value(cx).to_string();
        let reviewers: Vec<String> =
            self.reviewers.iter().filter_map(|id| id.strip_prefix("user:").map(str::to_string)).collect();
        let action = Action::CreatePull {
            on_top: self.stack.parent.filter(|_| !self.stack.off),
            repo: self.repo.clone(),
            head: self.head.clone(),
            base: self.base.clone(),
            title,
            body,
            draft: self.draft,
            reviewers,
            projects: self.projects.clone(),
        };
        match hub(cx).read(cx).engine.create(self.account, action) {
            Ok(id) => {
                self.pending_id = Some(id);
                self.error = None;
                cx.notify();
            }
            Err(e) => {
                self.error = Some(e.to_string());
                cx.notify();
            }
        }
    }

    fn check_outbox(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.pending_id else { return };
        let hub_ent = hub(cx).clone();
        let store = hub_ent.read(cx).store.clone();
        if let Ok(Some(created)) = store.setting::<Created>(&format!("created:{id}")) {
            self.pending_id = None;
            self.save_draft = None;
            let _ = store.set_setting(&pull_draft_key(self.account, &self.repo, &self.head), &PullDraft::default());
            self.error = None;
            let engine = hub_ent.read(cx).engine.clone();
            // Follow-up edits for team reviewers, assignees, and labels if selected.
            let team_reviewers: Vec<String> =
                self.reviewers.iter().filter_map(|r| r.strip_prefix("team:").map(str::to_string)).collect();
            if !team_reviewers.is_empty() {
                let _ = engine.act(
                    self.account,
                    Action::edit(
                        &created.repo,
                        created.number,
                        Edit::Reviewers {
                            add_users: vec![],
                            add_teams: team_reviewers,
                            remove_users: vec![],
                            remove_teams: vec![],
                        },
                    ),
                );
            }
            if !self.assignees.is_empty() {
                let _ = engine.act(
                    self.account,
                    Action::edit(
                        &created.repo,
                        created.number,
                        Edit::Assignees { add: self.assignees.clone(), remove: vec![] },
                    ),
                );
            }
            if !self.labels.is_empty() {
                let _ = engine.act(
                    self.account,
                    Action::edit(&created.repo, created.number, Edit::Labels { names: self.labels.clone() }),
                );
            }
            let route = Route::pull(created.repo, created.number);
            let account = self.account;
            hub_ent.update(cx, |h, cx| h.open_as(How::Replace, account, route, cx));
            return;
        }
        if let Ok(entries) = store.outbox(Some(self.account))
            && let Some(entry) = entries.into_iter().find(|e| e.id == id as i64 && e.state == OutboxState::Failed)
        {
            self.pending_id = None;
            self.error =
                Some(entry.error.clone().unwrap_or_else(|| "GitHub refused to create this pull request.".into()));
            let _ = hub_ent.read(cx).engine.take_back(&entry);
            cx.notify();
        }
    }

    fn open_picker(&mut self, kind: PullPicker, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((cur, _)) = &self.picker
            && *cur == kind
        {
            self.picker = None;
            cx.notify();
            return;
        }
        let (title, placeholder, multi, selected) = match kind {
            PullPicker::Base => ("Choose base branch", "Filter branches", false, vec![self.base.clone()]),
            PullPicker::Head => ("Choose compare branch", "Filter branches", false, vec![self.head.clone()]),
            PullPicker::Reviewers => ("Request reviewers", "Filter people or teams", true, self.reviewers.clone()),
            PullPicker::Assignees => ("Assignees", "Filter people", true, self.assignees.clone()),
            PullPicker::Labels => ("Labels", "Filter labels", true, self.labels.clone()),
            PullPicker::Projects => (
                "Projects",
                "Filter projects",
                true,
                self.projects.iter().map(|p| format!("{}/{}", p.owner, p.number)).collect(),
            ),
        };
        let items = self.picker_items(kind);
        let picker = cx.new(|cx| Picker::new(title, placeholder, multi, items, selected, window, cx));
        cx.subscribe_in(&picker, window, move |this, _, event: &PickerEvent, window, cx| {
            this.picker = None;
            if let PickerEvent::Close(chosen) = event {
                match kind {
                    PullPicker::Base => {
                        if let Some(b) = chosen.first().cloned() {
                            this.set_branches(b, this.head.clone(), window, cx);
                        }
                    }
                    PullPicker::Head => {
                        if let Some(h) = chosen.first().cloned() {
                            this.set_branches(this.base.clone(), h, window, cx);
                        }
                    }
                    PullPicker::Reviewers => this.reviewers = chosen.clone(),
                    PullPicker::Assignees => this.assignees = chosen.clone(),
                    PullPicker::Labels => this.labels = chosen.clone(),
                    PullPicker::Projects => {
                        this.projects =
                            resolve_projects(chosen, &this.known_projects, &this.projects, &mut this.project_titles);
                    }
                }
            }
            cx.notify();
        })
        .detach();
        self.picker = Some((kind, picker));
        cx.notify();
    }

    fn refresh_picker(&mut self, cx: &mut Context<Self>) {
        let Some((kind, picker)) = self.picker.as_ref().map(|(k, p)| (*k, p.clone())) else { return };
        let items = self.picker_items(kind);
        picker.update(cx, |p, cx| p.set_items(items, false, cx));
    }

    fn picker_items(&self, kind: PullPicker) -> Vec<PickerItem> {
        match kind {
            PullPicker::Base | PullPicker::Head => self
                .branches
                .iter()
                .map(|b| PickerItem {
                    id: b.name.clone(),
                    title: b.name.clone(),
                    detail: b.protected.then(|| "protected".into()),
                    visual: PickerVisual::Icon(Octicon::GitBranch),
                })
                .collect(),
            PullPicker::Reviewers => {
                let mut seen = HashSet::new();
                let mut out = Vec::new();
                for u in self.known_reviewers.iter().chain(&self.known_assignees) {
                    if !seen.insert(u.login.to_lowercase()) {
                        continue;
                    }
                    out.push(PickerItem {
                        id: format!("user:{}", u.login),
                        title: u.login.clone(),
                        detail: u.name.clone(),
                        visual: PickerVisual::Avatar { account: self.account, url: u.avatar_url.clone() },
                    });
                }
                for t in &self.known_teams {
                    out.push(PickerItem {
                        id: format!("team:{}", t.slug),
                        title: t.name.clone(),
                        detail: Some(format!("@{}", t.slug)),
                        visual: PickerVisual::Icon(Octicon::People),
                    });
                }
                out
            }
            PullPicker::Assignees => self
                .known_assignees
                .iter()
                .map(|u| PickerItem {
                    id: u.login.clone(),
                    title: u.login.clone(),
                    detail: u.name.clone(),
                    visual: PickerVisual::Avatar { account: self.account, url: u.avatar_url.clone() },
                })
                .collect(),
            PullPicker::Labels => self
                .known_labels
                .iter()
                .map(|l| {
                    let hex = u32::from_str_radix(&l.color, 16).unwrap_or(0x00ed_eded);
                    PickerItem {
                        id: l.name.clone(),
                        title: l.name.clone(),
                        detail: l.description.clone().filter(|d| !d.is_empty()),
                        visual: PickerVisual::Color(hex),
                    }
                })
                .collect(),
            PullPicker::Projects => self.known_projects.iter().map(project_item).collect(),
        }
    }

    fn compare_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let cmp_key = if !self.base.is_empty() && !self.head.is_empty() && self.base != self.head {
            Some(editing::branch_comparison(&self.repo, &self.base, &self.head).key())
        } else {
            None
        };
        let state = cmp_key.as_ref().map(|k| hub(cx).read(cx).engine.page_state(self.account, k));

        let status_el: AnyElement = if self.base.is_empty() || self.head.is_empty() || self.base == self.head {
            div()
                .text_size(px(12.))
                .text_color(color(p.fg_muted))
                .child("There isn't anything to compare.")
                .into_any_element()
        } else if let Some(cmp) = &self.comparison {
            if cmp.total_commits == 0 || cmp.status == "identical" {
                div()
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .child("There isn't anything to compare.")
                    .into_any_element()
            } else if cmp.status == "behind" {
                hstack(4.)
                    .text_size(px(12.))
                    .text_color(color(p.fg_attention))
                    .child(octicon(Octicon::Alert, p.fg_attention).size(px(14.)))
                    .child("Can't automatically merge.")
                    .into_any_element()
            } else {
                hstack(4.)
                    .text_size(px(12.))
                    .text_color(color(p.fg_success))
                    .child(octicon(Octicon::Check, p.fg_success).size(px(14.)))
                    .child("Able to merge.")
                    .into_any_element()
            }
        } else if state.as_ref().is_some_and(|s| s.error.is_some()) {
            hstack(4.)
                .text_size(px(12.))
                .text_color(color(p.fg_attention))
                .child(octicon(Octicon::Alert, p.fg_attention).size(px(14.)))
                .child("Can't automatically merge.")
                .into_any_element()
        } else if state.as_ref().is_some_and(|s| s.loading) {
            hstack(6.)
                .child(Spinner::new())
                .child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child("Comparing…"))
                .into_any_element()
        } else {
            div().into_any_element()
        };

        hstack(8.)
            .flex_none()
            .px(gutter(window))
            .py(px(12.))
            .bg(color(p.bg_muted))
            .border_b_1()
            .border_color(color(p.border_default))
            .child(octicon(Octicon::GitCompare, p.fg_muted))
            .child(
                Button::new("new-pr-base")
                    .icon(Octicon::GitBranch)
                    .label(if self.base.is_empty() { "base: …".into() } else { format!("base: {}", self.base) })
                    .on_click(cx.listener(|this, _, window, cx| this.open_picker(PullPicker::Base, window, cx))),
            )
            .child(div().text_color(color(p.fg_muted)).child("←"))
            .child(
                Button::new("new-pr-head")
                    .icon(Octicon::GitBranch)
                    .label(if self.head.is_empty() { "compare: …".into() } else { format!("compare: {}", self.head) })
                    .on_click(cx.listener(|this, _, window, cx| this.open_picker(PullPicker::Head, window, cx))),
            )
            .child(div().flex_1())
            .child(status_el)
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let section = |title: &'static str,
                       kind: PullPicker,
                       none: &'static str,
                       rows: Vec<AnyElement>,
                       cx: &mut Context<Self>| {
            let empty = rows.is_empty();
            vstack(8.)
                .py(px(12.))
                .border_b_1()
                .border_color(color(p.border_muted))
                .child(
                    hstack(4.)
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(color(p.fg_muted))
                                .child(title),
                        )
                        .child(
                            icon_button(SharedString::from(format!("new-pr-gear-{title}")), Octicon::Gear, title, p)
                                .size(px(24.))
                                .on_click(cx.listener(move |this, _, window, cx| this.open_picker(kind, window, cx))),
                        ),
                )
                .children(rows)
                .when(empty, |d| d.child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(none)))
        };

        let reviewers: Vec<AnyElement> = self
            .reviewers
            .iter()
            .map(|id| {
                if let Some(login) = id.strip_prefix("user:") {
                    let u = self
                        .known_reviewers
                        .iter()
                        .chain(&self.known_assignees)
                        .find(|u| u.login.eq_ignore_ascii_case(login))
                        .cloned()
                        .unwrap_or_else(|| User { login: login.into(), ..Default::default() });
                    person(self.account, &u, cx).into_any_element()
                } else {
                    let slug = id.strip_prefix("team:").unwrap_or(id);
                    let name = self
                        .known_teams
                        .iter()
                        .find(|t| t.slug.eq_ignore_ascii_case(slug))
                        .map(|t| t.name.clone())
                        .unwrap_or_else(|| slug.to_string());
                    hstack(8.).child(octicon(Octicon::People, p.fg_muted)).child(strong(name)).into_any_element()
                }
            })
            .collect();

        let assignees: Vec<AnyElement> = self
            .assignees
            .iter()
            .map(|login| {
                let u = self
                    .known_assignees
                    .iter()
                    .find(|u| u.login.eq_ignore_ascii_case(login))
                    .cloned()
                    .unwrap_or_else(|| User { login: login.clone(), ..Default::default() });
                person(self.account, &u, cx).into_any_element()
            })
            .collect();

        let labels: Vec<AnyElement> = if self.labels.is_empty() {
            vec![]
        } else {
            let chips = self.labels.iter().map(|name| {
                let l = self
                    .known_labels
                    .iter()
                    .find(|l| l.name.eq_ignore_ascii_case(name))
                    .cloned()
                    .unwrap_or_else(|| Label { name: name.clone(), ..Default::default() });
                label_chip(&l, p)
            });
            vec![div().flex().flex_wrap().gap(px(4.)).children(chips).into_any_element()]
        };

        let show_projects = has_project_scope(self.account, cx);
        let projects = project_rows(&self.projects, &self.known_projects, &self.project_titles, p);

        vstack(0.)
            .w(px(SIDEBAR_W))
            .flex_none()
            .child(section("Reviewers", PullPicker::Reviewers, "No one", reviewers, cx))
            .child(section("Assignees", PullPicker::Assignees, "No one", assignees, cx))
            .child(section("Labels", PullPicker::Labels, "None", labels, cx))
            .when(show_projects, |d| d.child(section("Projects", PullPicker::Projects, "None yet", projects, cx)))
    }

    fn commits_view(&self, cmp: &BranchComparison, cx: &App) -> AnyElement {
        let p = cx.palette();
        let now = time::now();
        let account = self.account;
        let rows: Vec<AnyElement> = cmp
            .commits
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let who = c
                    .author
                    .as_ref()
                    .map(|u| u.login.clone())
                    .or_else(|| c.commit.author.as_ref().map(|a| a.name.clone()))
                    .unwrap_or_default();
                let pic = c.author.as_ref().map(|u| u.avatar_url.clone()).unwrap_or_default();
                let when = c.commit.committer.as_ref().map(|a| time::ago(&a.date, now)).unwrap_or_default();
                let sha_short = &c.sha[..c.sha.len().min(7)];
                hstack(10.)
                    .id(("pr-cmp-commit", i))
                    .w_full()
                    .px(px(14.))
                    .py(px(10.))
                    .when(i > 0, |d| d.border_t_1().border_color(color(p.border_muted)))
                    .child(avatar(account, &pic, 20., cx))
                    .child(
                        vstack(2.)
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(c.title().to_string()))
                            .child(
                                hstack(6.)
                                    .text_size(px(12.))
                                    .text_color(color(p.fg_muted))
                                    .child(strong(who))
                                    .child(format!("committed {when}")),
                            ),
                    )
                    .child(
                        div()
                            .font_family(cx.look().code_font.clone())
                            .text_size(px(12.))
                            .text_color(color(p.fg_muted))
                            .child(sha_short.to_string()),
                    )
                    .into_any_element()
            })
            .collect();

        vstack(0.)
            .w_full()
            .rounded(px(6.))
            .border_1()
            .border_color(color(p.border_default))
            .children(rows)
            .into_any_element()
    }
}

impl Focusable for NewPullPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for NewPullPage {
    fn title(&self, _: &App) -> SharedString {
        let short = self.repo.split('/').next_back().unwrap_or(&self.repo);
        format!("New pull request · {short}").into()
    }

    fn heading(&self, _: &App) -> SharedString {
        format!("{} · New pull request", self.repo.replace('/', " / ")).into()
    }

    fn icon(&self, cx: &App) -> (Octicon, u32) {
        (Octicon::GitPullRequest, cx.palette().fg_open)
    }

    fn route(&self) -> Option<Route> {
        Some(Route::NewPull { repo: self.repo.clone(), range: self.range() })
    }
}

impl Render for NewPullPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let can_create = self.can_create(cx);
        let submitting = self.pending_id.is_some();
        let draft = self.draft;
        let view = cx.weak_entity();
        let create_label = match (submitting, draft) {
            (true, _) => "Creating…",
            (false, true) => "Create draft pull request",
            (false, false) => "Create pull request",
        };
        let mode_menu = Button::new("pr-draft-menu")
            .dropdown_caret(true)
            .tooltip("Choose pull request type")
            .dropdown_menu(move |menu, _, _| {
                let v1 = view.clone();
                let v2 = view.clone();
                menu.item(PopupMenuItem::new("Create pull request").checked(!draft).on_click(move |_, _, cx| {
                    let _ = v1.update(cx, |this, cx| {
                        this.draft = false;
                        cx.notify();
                    });
                }))
                .item(PopupMenuItem::new("Create draft pull request").checked(draft).on_click(
                    move |_, _, cx| {
                        let _ = v2.update(cx, |this, cx| {
                            this.draft = true;
                            cx.notify();
                        });
                    },
                ))
            });

        let error_banner = self.error.as_ref().map(|err| {
            hstack(8.)
                .px(px(12.))
                .py(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(color(p.border_danger_muted))
                .bg(color(p.bg_danger_muted))
                .child(octicon(Octicon::Alert, p.fg_danger))
                .child(div().flex_1().min_w_0().child(crate::refused::why(err)))
                .children(crate::refused::use_gh(self.account, err, None, cx))
        });

        let picker_overlay = self.picker.as_ref().map(|(kind, picker)| {
            let el = match kind {
                PullPicker::Base | PullPicker::Head => {
                    div().absolute().top(px(52.)).left(gutter(window)).child(picker.clone())
                }
                _ => {
                    let column = page_column(window).flex().justify_end().child(picker.clone());
                    div().absolute().top(px(80.)).left_0().right_0().child(column)
                }
            };
            deferred(el).with_priority(2)
        });

        let tab_btn = |id: &'static str, label: &'static str, count: usize, active: bool, target: PullTab| {
            hstack(6.)
                .id(id)
                .role(Role::Tab)
                .aria_label(label)
                .aria_selected(active)
                .h(px(40.))
                .px(px(12.))
                .cursor_pointer()
                .border_b_2()
                .border_color(if active { color(p.underline_nav_border_active) } else { transparent_black() })
                .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                .when(!active, |d| d.text_color(color(p.fg_muted)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = target;
                    cx.notify();
                }))
                .child(label)
                .child(counter(count, p))
        };

        let diff_section = self.comparison.as_ref().filter(|c| c.total_commits > 0).map(|cmp| {
            vstack(0.)
                .w_full()
                .border_t_1()
                .border_color(color(p.border_default))
                .child(
                    hstack(4.)
                        .px(gutter(window))
                        .border_b_1()
                        .border_color(color(p.border_default))
                        .child(tab_btn(
                            "new-pr-files",
                            "Files changed",
                            cmp.files.len(),
                            self.tab == PullTab::Files,
                            PullTab::Files,
                        ))
                        .child(tab_btn(
                            "new-pr-commits",
                            "Commits",
                            cmp.commits.len(),
                            self.tab == PullTab::Commits,
                            PullTab::Commits,
                        )),
                )
                .child(match self.tab {
                    PullTab::Files => div().w_full().h(px(480.)).child(self.patches.clone()).into_any_element(),
                    PullTab::Commits => page_row(window, self.commits_view(cmp, cx)).py(px(24.)).into_any_element(),
                })
        });

        div()
            .id("new-pull-page")
            .key_context("CreatePage")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(color(p.bg_default))
            .on_action(cx.listener(|this, _: &Submit, _, cx| this.submit(cx)))
            .child(self.compare_bar(window, cx))
            .child(
                div()
                    .id("new-pull-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(self.body.read(cx).scroll())
                    .child(
                        div().py(px(16.)).child(page_row(
                            window,
                            hstack(24.)
                                .items_start()
                                .child(
                                    vstack(12.)
                                        .flex_1()
                                        .min_w_0()
                                        .children(error_banner)
                                        .child(Input::new(&self.title).aria_label("Pull request title"))
                                        .child(self.body.clone())
                                        .children(self.stack_switch(cx))
                                        .child(
                                            hstack(4.)
                                                .justify_end()
                                                .child(
                                                    Button::new("create-pr")
                                                        .primary()
                                                        .label(create_label)
                                                        .disabled(!can_create)
                                                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                                                )
                                                .child(mode_menu),
                                        ),
                                )
                                .child(self.sidebar(cx)),
                        )),
                    )
                    .children(diff_section),
            )
            .children(picker_overlay)
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn humanizes_branch_names() {
        assert_eq!(humanize_branch("feat/add-dark-mode"), "Add dark mode");
        assert_eq!(humanize_branch("fix_login_bug"), "Fix login bug");
        assert_eq!(humanize_branch("main"), "Main");
    }

    #[test]
    fn splits_compare_ranges() {
        assert_eq!(split_range("main...feat/x"), ("main".into(), "feat/x".into()));
        assert_eq!(split_range("main..dev"), ("main".into(), "dev".into()));
        assert_eq!(split_range("feat/x"), ("".into(), "feat/x".into()));
        assert_eq!(split_range(""), ("".into(), "".into()));
    }

    #[gpui_kit::test]
    fn yaml_issue_forms_appear_in_the_template_chooser(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let github = crate::code::testing::demo(dir.path(), cx);
        github.before(|request| match request.path.as_str() {
            "/repos/acme/rocket/contents/.github/ISSUE_TEMPLATE" => Some((200, serde_json::json!([
                {"name": "bug.yml", "type": "file"},
                {"name": "config.yml", "type": "file"}
            ]))),
            "/repos/acme/rocket/contents/.github/ISSUE_TEMPLATE/bug.yml" => Some((200, serde_json::json!(
                "name: Crash report\ndescription: Something broke\nbody:\n  - type: textarea\n    attributes:\n      label: What happened?\n"
            ))),
            _ => None,
        });
        let opened =
            crate::code::testing::Opened::new(cx, |window, cx| NewIssuePage::new(1, "acme/rocket".into(), window, cx));
        crate::code::testing::until(cx, "the YAML issue form", |cx| {
            opened.update(cx, |page, _, _| {
                page.templates.iter().any(|tpl| tpl.name == "Crash report")
                    && page.templates.iter().any(|tpl| tpl.name == "Bug report")
            })
        });
        opened.update(cx, |page, _, _| {
            let form = page.templates.iter().find(|tpl| tpl.name == "Crash report").unwrap();
            assert!(form.body.as_deref().is_some_and(|body| body.contains("### What happened?")));
            assert!(!page.template_chosen);
        });
    }

    #[gpui_kit::test]
    fn create_more_clears_form_answers_once_and_keeps_the_next_title(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let _github = crate::code::testing::demo(dir.path(), cx);
        let opened =
            crate::code::testing::Opened::new(cx, |window, cx| NewIssuePage::new(1, "acme/rocket".into(), window, cx));
        opened.update(cx, |page, window, cx| {
            let tpl = IssueTemplate::from_yaml(
                "a.yml",
                "name: Bug\nbody:\n - type: input\n   attributes: {label: Version}\n   validations: {required: true}",
            )
            .unwrap();
            page.choose_template(Some(&tpl), window, cx);
            page.title.update(cx, |i, cx| i.set_value("First", window, cx));
            page.submit(cx);
            assert!(page.pending_id.is_none());
            page.create_more = true;
            page.pending_id = Some(42);
            hub(cx)
                .read(cx)
                .store
                .set_setting("created:42", &Created { repo: "acme/rocket".into(), number: 7, is_pr: false })
                .unwrap();
            page.check_outbox(window, cx);
            assert!(page.fields.is_empty() && page.controls.is_empty());
            assert!(page.title.read(cx).value().is_empty());
            page.title.update(cx, |i, cx| i.set_value("Second", window, cx));
            let _ = page.render(window, cx);
            assert_eq!(page.title.read(cx).value().as_ref(), "Second");
        });
    }

    #[test]
    fn resolves_projects_and_draft_defaults() {
        use github::projects::ProjectOwner;

        let card = ProjectCard {
            id: "PVT_1".into(),
            number: 7,
            title: "Launch".into(),
            owner: ProjectOwner { kind: "Organization".into(), login: "acme".into() },
            ..Default::default()
        };
        let kept = InTo { id: "PVT_2".into(), owner: "acme".into(), number: 9 };
        let mut titles = HashMap::new();
        let resolved =
            resolve_projects(&["acme/7".into(), "ACME/9".into()], &[card], std::slice::from_ref(&kept), &mut titles);
        assert_eq!(resolved, [InTo { id: "PVT_1".into(), owner: "acme".into(), number: 7 }, kept]);
        assert_eq!(titles.get("PVT_1").map(String::as_str), Some("Launch"));

        let old: IssueDraft =
            serde_json::from_str(r#"{"title":"","body":"","labels":[],"assignees":[],"milestone":null,"kind":null}"#)
                .unwrap();
        assert!(old.is_empty());
        let with_project = IssueDraft { projects: resolved, ..Default::default() };
        assert!(!with_project.is_empty());
    }
}
