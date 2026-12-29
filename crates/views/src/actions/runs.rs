//! The Actions tab of a repository: its workflows, their runs, and a form to start one.

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use github::{
    actions::{
        Environments, Input as Asked, InputKind, InputValues, Workflow, WorkflowRun, WorkflowRuns, Workflows,
        dispatch_inputs,
    },
    editing::Branch,
    models::Repository,
    workflow_words,
};
use gpui_kit::{prelude::*, *};
use store::{Change, OutboxEntry};
use sync::{
    Action, Priority, Want,
    actions::{self as wants, RUNS_PER_PAGE, RunChange},
    code, editing,
};
use ui::{
    ActiveLook, Button, ButtonVariant, ButtonVariants, Disableable, DropdownMenu, Input, InputEvent, InputState,
    Octicon, PopupMenuItem, Scrollbar, Small, Spinner, Switch, WindowExt, color, octicon, time,
};

use super::{Leave, Next, OpenRun, Previous, Refresh, earlier, filter, later, look, refusals, refused, seconds};
use crate::pace::{Pace, on_battery, pause};
use crate::{
    Page, Route,
    bits::{EMPTY_LIST, heading, hstack, leads_to, list_box, row_height, side_column, strong, tag, vstack},
    code::{short_sha, state_box_outline},
    hub,
    picker::{Picker, PickerEvent, PickerItem, PickerVisual},
};

const EVENTS: [&str; 7] =
    ["push", "pull_request", "schedule", "workflow_dispatch", "release", "workflow_run", "merge_group"];

const STATES: [(&str, &str); 8] = [
    ("success", "Success"),
    ("failure", "Failure"),
    ("cancelled", "Cancelled"),
    ("in_progress", "In progress"),
    ("queued", "Queued"),
    ("waiting", "Waiting"),
    ("action_required", "Needs approval"),
    ("timed_out", "Timed out"),
];

const HEAD_HEIGHT: f32 = 49.;
const PAGER_HEIGHT: f32 = 60.;

enum Value {
    Text(Entity<InputState>),
    Switch(bool),
    Choice(String),
}

struct Field {
    asked: Asked,
    value: Value,
}

/// The "Run workflow" form.
struct Form {
    branch: String,
    /// `None` while the workflow file is on its way.
    fields: Option<Result<Vec<Field>, String>>,
    /// Inputs from an earlier start, waiting for the workflow file to load.
    pending: Option<InputValues>,
    earlier: Vec<earlier::Earlier>,
    missing: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Picking {
    Filter,
    Form,
}

pub struct ActionsPage {
    account: u64,
    repo: String,
    workflow: String,
    query: String,
    page: u64,
    keys: HashSet<String>,
    repo_info: Option<Repository>,
    workflows: Vec<Workflow>,
    runs: Vec<WorkflowRun>,
    total: u64,
    /// The runs that are listed: without those the typed words rule out.
    shown: Vec<usize>,
    selected: Option<u64>,
    /// Runs to delete together, while the user picks them.
    marked: Option<HashSet<u64>>,
    list: ListState,
    has_list_head: bool,
    input: Entity<InputState>,
    /// Whether the open workflow can be started by hand.
    by_hand: bool,
    /// What starts the open workflow, and when its schedule is due next.
    about: Option<String>,
    form: Option<Form>,
    picker: Option<(Picking, Entity<Picker>)>,
    refused: Vec<(OutboxEntry, RunChange)>,
    tick: Option<Task<()>>,
    asked: Instant,
    /// A run was just started, so look often until it shows up.
    eager_until: Option<Instant>,
    focus: FocusHandle,
}

/// Why a run started, in GitHub's words.
pub(super) fn cause(run: &WorkflowRun) -> String {
    let who = run.actor.as_ref().map(|a| a.login.as_str()).unwrap_or("someone");
    match run.event.as_str() {
        "push" => format!("Commit {} pushed by {who}", short_sha(&run.head_sha)),
        "pull_request" | "pull_request_target" => match run.pull_requests.first() {
            Some(pull) => format!("Pull request #{} by {who}", pull.number),
            None => format!("Pull request by {who}"),
        },
        "schedule" => "Scheduled".into(),
        "workflow_dispatch" => format!("Manually run by {who}"),
        other => {
            let event = other.replace('_', " ");
            let first = event.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
            format!("{first}{} by {who}", event.get(1..).unwrap_or_default())
        }
    }
}

/// The picture for a README that says how the workflow went last.
fn badge(repo: &str, workflow: &Workflow) -> String {
    let at = format!("https://github.com/{repo}/actions/workflows/{}", workflow.file());
    let name = workflow.name.replace(['[', ']'], "");
    format!("[![{name}]({at}/badge.svg)]({at})")
}

/// What starts a workflow, and when that happens next by itself, in the user's own time.
fn about(file: &serde_json::Value, now: i64, offset: i64) -> Option<String> {
    let triggers = workflow_words::triggers(file);
    let (last, rest) = triggers.split_last()?;
    let list = if rest.is_empty() { last.clone() } else { format!("{} or {last}", rest.join(", ")) };
    let schedules = workflow_words::schedules(file);
    let due = schedules.iter().filter(|s| s.zone.is_none()).filter_map(|s| workflow_words::next(&s.cron, now)).min();
    let next = match (due, schedules.iter().find_map(|s| s.zone.as_ref())) {
        (Some(due), None) => format!(" Next: {}.", time::until(due, now, offset)),
        // Oxel has no list of time zones.
        (_, Some(zone)) => format!(" Its schedule follows the clocks of {zone}."),
        _ => String::new(),
    };
    Some(format!("Starts with {list}.{next}"))
}

impl ActionsPage {
    pub fn new(
        account: u64,
        repo: String,
        workflow: String,
        query: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hub = hub(cx).clone();
        cx.subscribe_in(&hub, window, |this, _, change: &Change, window, cx| match change {
            Change::Page(account, key) if *account == this.account && this.keys.contains(key) => {
                this.reload(cx);
                this.fill_form(window, cx);
            }
            Change::Outbox(account) if *account == this.account => this.reload(cx),
            _ => {}
        })
        .detach();
        let typed = query.clone();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter workflow runs").default_value(typed));
        cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let query = input.read(cx).value().trim().to_string();
                this.go(this.workflow.clone(), query, window, cx);
                this.focus.clone().focus(window, cx);
            }
        })
        .detach();
        let mut this = Self {
            account,
            repo,
            workflow,
            query,
            page: 1,
            keys: HashSet::new(),
            repo_info: None,
            workflows: vec![],
            runs: vec![],
            total: 0,
            shown: vec![],
            selected: None,
            marked: None,
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            has_list_head: false,
            input,
            by_hand: false,
            about: None,
            form: None,
            picker: None,
            refused: vec![],
            tick: None,
            asked: Instant::now(),
            eager_until: None,
            focus: cx.focus_handle(),
        };
        this.reload(cx);
        this.ask(15, cx);
        this
    }

    fn want(&mut self, want: Want, max_age: u64, cx: &App) {
        self.keys.insert(want.key());
        hub(cx).read(cx).engine.want(self.account, want, Priority::Now, max_age);
    }

    fn runs_want(&self, cx: &App) -> (Want, String) {
        let me = hub(cx).read(cx).account(self.account).map(|a| a.login.clone()).unwrap_or_default();
        let (filter, words) = filter::parse(&self.query, &self.workflow, &me);
        (wants::runs(&self.repo, &filter, self.page), words)
    }

    /// The workflow file of the open workflow, as it is on a branch.
    fn file_want(&self, branch: &str) -> Option<Want> {
        let path = &self.current()?.path;
        path.starts_with(".github/").then(|| code::blob_raw(&self.repo, branch, path))
    }

    fn ask(&mut self, max_age: u64, cx: &App) {
        self.asked = Instant::now();
        self.want(code::repository(&self.repo), 60, cx);
        self.want(wants::workflows(&self.repo), max_age.max(60), cx);
        let runs = self.runs_want(cx).0;
        self.want(runs, max_age, cx);
        if let Some(file) = self.file_want("") {
            self.want(file, 300, cx);
        }
    }

    fn current(&self) -> Option<&Workflow> {
        self.workflows.iter().find(|w| w.file() == self.workflow)
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let store = hub(cx).read(cx).store.clone();
        self.repo_info = store.page_as(self.account, &code::repository(&self.repo).key()).ok().flatten();
        let saved = store.page_as::<Workflows>(self.account, &wants::workflows(&self.repo).key());
        let had = self.current().is_some();
        self.workflows = saved.ok().flatten().unwrap_or_default().workflows;
        self.workflows.retain(|w| w.state != "deleted");
        if !had && let Some(file) = self.file_want("") {
            self.want(file, 300, cx);
        }
        let file: Option<serde_json::Value> = self
            .file_want("")
            .and_then(|want| store.page(self.account, &want.key()).ok().flatten())
            .and_then(|page| serde_saphyr::from_str(&page.body).ok());
        self.by_hand = file.as_ref().is_some_and(|file| dispatch_inputs(file).is_some());
        self.about = file.and_then(|file| about(&file, time::now(), time::local_offset()));

        let (want, words) = self.runs_want(cx);
        let answer = store.page_as::<WorkflowRuns>(self.account, &want.key()).ok().flatten().unwrap_or_default();
        if self.eager_until.is_some() && answer.workflow_runs.first().map(|r| r.id) > self.runs.first().map(|r| r.id) {
            self.eager_until = None;
        }
        (self.runs, self.total) = (answer.workflow_runs, answer.total_count);
        let words = words.to_lowercase();
        let has = |run: &WorkflowRun| {
            words
                .split_whitespace()
                .all(|w| run.display_title.to_lowercase().contains(w) || run.name.to_lowercase().contains(w))
        };
        self.shown = (0..self.runs.len()).filter(|&i| has(&self.runs[i])).collect();
        // Rows are all the same height, so the place in the list can stay.
        let rows = self.shown.len() + usize::from(self.has_pager()) + usize::from(self.has_list_head);
        if self.list.item_count() != rows {
            self.list.splice(0..self.list.item_count(), rows);
        }
        let changes_workflows = |c: &RunChange| {
            matches!(c, RunChange::Start { .. } | RunChange::Enable { .. } | RunChange::DeleteRun { .. })
        };
        self.refused = refused(&store, self.account, &self.repo, changes_workflows);
        cx.notify();
    }

    fn has_pager(&self) -> bool {
        self.page > 1 || self.total > RUNS_PER_PAGE as u64
    }

    fn go(&mut self, workflow: String, query: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.set_value(query.clone(), window, cx));
        if self.workflow == workflow && self.query == query {
            return;
        }
        (self.workflow, self.query, self.page) = (workflow, query, 1);
        (self.form, self.selected, self.eager_until, self.marked) = (None, None, None, None);
        self.reload(cx);
        self.list.scroll_to(ListOffset::default());
        self.ask(15, cx);
    }

    fn set_filter(&mut self, name: &str, value: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.go(self.workflow.clone(), filter::with(&self.query, name, value), window, cx);
    }

    fn set_page(&mut self, page: u64, cx: &mut Context<Self>) {
        self.page = page.max(1);
        self.marked = self.marked.as_ref().map(|_| HashSet::new());
        self.selected = None;
        self.reload(cx);
        self.list.scroll_to(ListOffset::default());
        self.ask(15, cx);
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(last) = self.shown.len().checked_sub(1) else { return };
        let now = self.selected.and_then(|id| self.shown.iter().position(|&i| self.runs[i].id == id));
        let next = now.map_or(0, |i| i.saturating_add_signed(by).min(last));
        self.selected = Some(self.runs[self.shown[next]].id);
        self.list.scroll_to_reveal_item(next + usize::from(self.has_list_head));
        cx.notify();
    }

    fn sync_list_head(&mut self, want: bool) {
        crate::bits::sync_list_head(&self.list, &mut self.has_list_head, want);
    }

    fn open(&self, id: u64, background: bool, cx: &mut App) {
        let route = Route::Run { repo: self.repo.clone(), id, attempt: None, job: None };
        let account = self.account;
        hub(cx).clone().update(cx, |h, cx| h.open(account, route, background, cx));
    }

    fn can_write(&self) -> bool {
        self.repo_info.as_ref().is_some_and(|r| r.permissions.push && !r.archived)
    }

    /// Looks again now and then while the page is on screen, often if something is going on.
    fn keep_fresh(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.tick.is_some() {
            return;
        }
        let eager = self.eager_until.is_some_and(|t| Instant::now() < t);
        let busy = self.runs.iter().any(|r| !r.is_done());
        let pace = match (eager, busy) {
            (true, _) => Pace::Eager,
            (_, true) => Pace::Busy,
            _ => Pace::Quiet,
        };
        let Some(wait) = pause(pace, window.is_visible(), on_battery()) else { return };
        self.tick = Some(later(wait, cx, |this, cx| {
            this.tick = None;
            this.ask(2, cx);
            cx.notify();
        }));
    }

    // Starting a workflow

    fn toggle_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.take().is_none() {
            let branch = self.repo_info.as_ref().map(|r| r.default_branch.clone()).unwrap_or_default();
            let earlier = earlier::list(&hub(cx).read(cx).store, self.account, &self.repo, &self.workflow);
            self.form = Some(Form { branch, fields: None, pending: None, earlier, missing: None });
            self.ask_file(cx);
            self.want(wants::environments(&self.repo), 300, cx);
            self.fill_form(window, cx);
        }
        cx.notify();
    }

    fn apply_earlier(&mut self, entry: earlier::Earlier, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else { return };
        let changed = form.branch != entry.branch;
        form.missing = None;
        form.pending = Some(entry.inputs);
        if changed {
            form.branch = entry.branch;
            form.fields = None;
            self.ask_file(cx);
        }
        self.fill_form(window, cx);
    }

    fn ask_file(&mut self, cx: &mut Context<Self>) {
        if let Some(want) = self.form.as_ref().and_then(|f| self.file_want(&f.branch)) {
            self.want(want, 60, cx);
        }
    }

    /// Makes the form's fields from the workflow file. What was typed already stays.
    fn fill_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(branch) = self.form.as_ref().map(|f| f.branch.clone()) else { return };
        let Some(want) = self.file_want(&branch) else { return };
        let (store, engine) = {
            let hub = hub(cx).read(cx);
            (hub.store.clone(), hub.engine.clone())
        };
        let environments = store.page_as::<Environments>(self.account, &wants::environments(&self.repo).key());
        let environments: Vec<String> =
            environments.ok().flatten().unwrap_or_default().environments.into_iter().map(|e| e.name).collect();
        let asked = match store.page(self.account, &want.key()).ok().flatten() {
            Some(page) => match serde_saphyr::from_str::<serde_json::Value>(&page.body) {
                Ok(file) => dispatch_inputs(&file)
                    .ok_or_else(|| format!("On {branch}, this workflow can't be started by hand.")),
                Err(_) => Err("Oxel can't read this workflow file.".into()),
            },
            None => match engine.page_state(self.account, &want.key()).error {
                Some(_) => Err(format!("This workflow doesn't exist on {branch}.")),
                None => return,
            },
        };
        let Some(form) = &mut self.form else { return };
        let pending = form.pending.take();
        let old = match form.fields.take() {
            Some(Ok(fields)) if pending.is_none() => fields,
            _ => vec![],
        };
        let mut old: Vec<Option<Field>> = old.into_iter().map(Some).collect();
        form.fields = Some(asked.map(|mut asked| {
            for input in &mut asked {
                if input.kind == InputKind::Environment && !environments.is_empty() {
                    input.kind = InputKind::Choice(environments.clone());
                    if input.default.is_empty() {
                        input.default = environments[0].clone();
                    }
                }
            }
            let values: Vec<String> = match pending {
                Some(saved) => earlier::merge(&asked, &saved),
                None => asked.iter().map(|a| a.default.clone()).collect(),
            };
            asked
                .into_iter()
                .zip(values)
                .map(|(asked, initial)| {
                    if let Some(same) = old.iter_mut().find(|f| f.as_ref().is_some_and(|f| f.asked == asked)) {
                        return same.take().expect("just found");
                    }
                    let value = match &asked.kind {
                        InputKind::Switch => Value::Switch(initial == "true"),
                        InputKind::Choice(_) => Value::Choice(initial),
                        InputKind::Text | InputKind::Number | InputKind::Environment => {
                            Value::Text(cx.new(|cx| InputState::new(window, cx).default_value(initial)))
                        }
                    };
                    Field { asked, value }
                })
                .collect()
        }));
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else { return };
        let Some(Ok(fields)) = &form.fields else { return };
        let mut inputs = std::collections::BTreeMap::new();
        form.missing = None;
        for field in fields {
            let value = match &field.value {
                Value::Text(input) => input.read(cx).value().trim().to_string(),
                Value::Switch(on) => on.to_string(),
                Value::Choice(choice) => choice.clone(),
            };
            let name = &field.asked.name;
            if value.is_empty() {
                if field.asked.required {
                    form.missing = Some(format!("{name} is required."));
                    cx.notify();
                    return;
                }
                continue;
            }
            if field.asked.kind == InputKind::Number && value.parse::<f64>().is_err() {
                form.missing = Some(format!("{name} has to be a number."));
                cx.notify();
                return;
            }
            inputs.insert(name.clone(), value);
        }
        let branch = form.branch.clone();
        let store = hub(cx).read(cx).store.clone();
        earlier::save(&store, self.account, &self.repo, &self.workflow, branch.clone(), &inputs, time::now());
        let change = RunChange::Start { workflow: self.workflow.clone(), branch, inputs };
        self.form = None;
        self.eager_until = Some(Instant::now() + Duration::from_secs(45));
        self.tick = None;
        self.change(change, cx);
    }

    fn change(&mut self, change: RunChange, cx: &mut Context<Self>) {
        let _ = hub(cx).read(cx).engine.act(self.account, Action::Run { repo: self.repo.clone(), change });
        self.reload(cx);
    }

    fn delete_marked(&self, window: &mut Window, cx: &mut Context<Self>) {
        // Only what is on screen. A run may have left the list since it was marked.
        let listed = |id: &u64| self.runs.iter().any(|r| r.id == *id && r.is_done());
        let ids: Vec<u64> = self.marked.iter().flatten().copied().filter(listed).collect();
        if ids.is_empty() {
            return;
        }
        let view = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, ids) = (view.clone(), ids.clone());
            let what = if ids.len() == 1 { "1 run".to_string() } else { format!("{} runs", ids.len()) };
            dialog
                .title(format!("Delete {what}?"))
                .description("Their logs and artifacts go with them, for everyone. This can't be undone.")
                .show_cancel(true)
                .ok_text(format!("Delete {what}"))
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.marked = None;
                        for &run in &ids {
                            this.change(RunChange::DeleteRun { run }, cx);
                        }
                    });
                    true
                })
        });
    }

    fn pick_branch(&mut self, picking: Picking, window: &mut Window, cx: &mut Context<Self>) {
        let want = editing::branches(&self.repo);
        let key = want.key();
        self.want(want, 300, cx);
        let hub = hub(cx).clone();
        let account = self.account;
        let items = move |cx: &App| {
            let saved = hub.read(cx).store.list::<Branch>(account, &key).ok().flatten();
            let item = |b: Branch| PickerItem {
                id: b.name.clone(),
                title: b.name,
                detail: None,
                visual: PickerVisual::Icon(Octicon::GitBranch),
            };
            saved.map(|list| list.into_iter().map(item).collect::<Vec<_>>())
        };
        let now = match picking {
            Picking::Filter => filter::value(&self.query, "branch"),
            Picking::Form => self.form.as_ref().map(|f| f.branch.clone()),
        };
        let loaded = items(cx);
        let loading = loaded.is_none();
        let want_key = editing::branches(&self.repo).key();
        let hub = crate::hub(cx).clone();
        let picker = cx.new(|cx| {
            let chosen = now.into_iter().collect();
            cx.subscribe(&hub, move |picker: &mut Picker, _, change: &Change, cx| {
                if matches!(change, Change::Page(a, k) if *a == account && *k == want_key)
                    && let Some(list) = items(cx)
                {
                    picker.set_items(list, false, cx);
                }
            })
            .detach();
            Picker::new("Branch", "Find a branch", false, loaded.unwrap_or_default(), chosen, window, cx)
                .with_loading(loading)
        });
        cx.subscribe_in(&picker, window, move |this, _, event: &PickerEvent, window, cx| {
            this.picker = None;
            this.focus.clone().focus(window, cx);
            if let PickerEvent::Close(chosen) = event {
                match (picking, chosen.first()) {
                    (Picking::Filter, branch) => this.set_filter("branch", branch.map(String::as_str), window, cx),
                    (Picking::Form, Some(branch)) => {
                        if let Some(form) = this.form.as_mut().filter(|f| f.branch != *branch) {
                            form.branch = branch.clone();
                            form.fields = None;
                            form.pending = None;
                            this.ask_file(cx);
                            this.fill_form(window, cx);
                        }
                    }
                    (Picking::Form, None) => {}
                }
            }
            cx.notify();
        })
        .detach();
        self.picker = Some((picking, picker));
        cx.notify();
    }

    // Drawing

    fn sidebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let entry = |id: ElementId, file: String, name: String, disabled: bool, cx: &mut Context<Self>| {
            let active = self.workflow == file;
            hstack(6.)
                .id(id)
                .role(Role::Link)
                .aria_label(name.clone())
                .aria_selected(active)
                .h(px(32.))
                .px(px(8.))
                .rounded(px(6.))
                .cursor_pointer()
                .when(active, |d| d.bg(color(p.control_transparent_bg_selected)).font_weight(FontWeight::SEMIBOLD))
                .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let query = this.query.clone();
                    this.go(file.clone(), query, window, cx);
                }))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .when(disabled, |d| d.child(tag("Off", p.fg_muted, p.border_default)))
        };
        let all = entry("all-workflows".into(), String::new(), "All workflows".into(), false, cx);
        let each: Vec<_> = self
            .workflows
            .iter()
            .enumerate()
            .map(|(i, w)| entry(("workflow", i).into(), w.file().into(), w.name.clone(), w.is_disabled(), cx))
            .collect();
        div()
            .id("workflows")
            .flex_none()
            .w(px(if window.viewport_size().width >= px(1012.) { 280. } else { 216. }))
            .h_full()
            .overflow_y_scroll()
            .p(px(16.))
            .border_r_1()
            .border_color(color(p.border_default))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(heading("Actions").px(px(8.)).pb(px(8.)))
            .when(self.can_write(), |d| {
                d.child(Button::new("new-workflow").label("New workflow").w_full().mb(px(8.)).on_click(cx.listener(
                    |this, _, _, cx| {
                        let (account, route) = (this.account, Route::NewWorkflow(this.repo.clone()));
                        hub(cx).clone().update(cx, |hub, cx| hub.open(account, route, false, cx));
                    },
                )))
            })
            .child(all)
            .children(each)
            .child(div().h(px(1.)).flex_none().mx(px(8.)).my(px(8.)).bg(color(p.border_muted)))
            .child(
                leads_to(
                    hstack(8.).id("caches").aria_label("Caches").h(px(32.)).flex_none().px(px(8.)).rounded(px(6.)),
                    self.account,
                    Route::Caches(self.repo.clone()),
                )
                .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                .child(octicon(Octicon::Cache, p.fg_muted))
                .child("Caches"),
            )
    }

    fn filters(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let menu = |id: &'static str, label: &str, name: &'static str, options: Vec<(String, String)>| {
            let current = filter::value(&self.query, name);
            let shown = current.as_ref().and_then(|v| options.iter().find(|(id, _)| id == v)).map(|(_, l)| l.clone());
            let view = cx.weak_entity();
            Button::new(id)
                .ghost()
                .label(match shown.or(current.clone()) {
                    Some(value) => format!("{label}: {value}"),
                    None => label.to_string(),
                })
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    let pick = |value: Option<String>| {
                        let view = view.clone();
                        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                            let _ = view.update(cx, |this, cx| this.set_filter(name, value.as_deref(), window, cx));
                        }
                    };
                    menu = menu.item(PopupMenuItem::new("Any").checked(current.is_none()).on_click(pick(None)));
                    for (id, label) in &options {
                        let on = current.as_ref() == Some(id);
                        menu =
                            menu.item(PopupMenuItem::new(label.clone()).checked(on).on_click(pick(Some(id.clone()))));
                    }
                    menu
                })
        };
        let mut people: Vec<String> =
            self.runs.iter().filter_map(|r| r.actor.as_ref()).map(|a| a.login.clone()).collect();
        people.sort();
        people.dedup();
        let same = |list: Vec<String>| list.into_iter().map(|v| (v.clone(), v)).collect::<Vec<_>>();
        let states = STATES.iter().map(|(id, label)| ((*id).to_string(), (*label).to_string())).collect();
        let branch = filter::value(&self.query, "branch");
        let count = if self.total == 1 { "1 workflow run".into() } else { format!("{} workflow runs", self.total) };
        hstack(4.)
            .flex_none()
            .h(px(HEAD_HEIGHT))
            .pl(px(16.))
            .pr(px(8.))
            .bg(color(p.bg_muted))
            .border_b_1()
            .border_color(color(p.border_default))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(count))
            .child(div().flex_1())
            .when(!self.query.is_empty(), |d| {
                d.child(
                    Button::new("clear-all-filters")
                        .ghost()
                        .icon(Octicon::FilterRemove)
                        .accessibility_label("Clear all filters")
                        .tooltip("Clear all filters")
                        .on_click(
                            cx.listener(|this, _, window, cx| {
                                this.go(this.workflow.clone(), String::new(), window, cx)
                            }),
                        ),
                )
            })
            .when(self.can_write() && !self.shown.is_empty(), |d| match &self.marked {
                None => {
                    d.child(Button::new("mark-runs").ghost().label("Select").on_click(cx.listener(|this, _, _, cx| {
                        this.marked = Some(HashSet::new());
                        cx.notify();
                    })))
                }
                Some(marked) => d
                    .child(
                        Button::new("delete-marked")
                            .label(format!("Delete {}…", marked.len()))
                            .disabled(marked.is_empty())
                            .on_click(cx.listener(|this, _, window, cx| this.delete_marked(window, cx))),
                    )
                    .child(Button::new("mark-done").ghost().label("Done").on_click(cx.listener(|this, _, _, cx| {
                        this.marked = None;
                        cx.notify();
                    }))),
            })
            .child(menu("filter-event", "Event", "event", same(EVENTS.map(String::from).to_vec())))
            .child(menu("filter-status", "Status", "is", states))
            .child(
                Button::new("filter-branch")
                    .ghost()
                    .label(branch.map_or("Branch".into(), |b| format!("Branch: {b}")))
                    .dropdown_caret(true)
                    .on_click(cx.listener(|this, _, window, cx| this.pick_branch(Picking::Filter, window, cx))),
            )
            .child(menu("filter-actor", "Actor", "actor", same(people)))
    }

    fn head(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let current = self.current().cloned();
        let writable = self.can_write();
        let title = current.as_ref().map_or("All workflows".to_string(), |w| w.name.clone());
        let file = current.as_ref().map(|w| {
            let route = Route::Code { repo: self.repo.clone(), rev: String::new(), path: w.path.clone() };
            let account = self.account;
            div()
                .id("workflow-file")
                .role(Role::Link)
                .aria_label("Open the workflow file")
                .cursor_pointer()
                .text_size(px(12.))
                .text_color(color(p.fg_link))
                .hover(|s| s.underline())
                .on_click(move |e, _, cx| {
                    let route = route.clone();
                    hub(cx).clone().update(cx, |h, cx| h.open(account, route, e.modifiers().secondary(cx), cx));
                })
                .child(w.file().to_string())
        });
        let switch = current.as_ref().map(|w| {
            let (view, on, file) = (cx.weak_entity(), !w.is_disabled(), w.file().to_string());
            let badge = badge(&self.repo, w);
            let edit = Route::EditFile { repo: self.repo.clone(), rev: String::new(), path: w.path.clone() };
            let (account, editable) = (self.account, w.path.starts_with(".github/"));
            Button::new("workflow-more")
                .small()
                .ghost()
                .icon(Octicon::KebabHorizontal)
                .accessibility_label("Workflow actions")
                .dropdown_menu(move |menu, _, _| {
                    let (view, workflow) = (view.clone(), file.clone());
                    let (badge, edit) = (badge.clone(), edit.clone());
                    let label = if on { "Disable workflow" } else { "Enable workflow" };
                    let menu = menu.item(PopupMenuItem::new("Copy badge as Markdown").on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(badge.clone()));
                    }));
                    if !writable {
                        return menu;
                    }
                    let menu = menu.when(editable, |menu| {
                        menu.item(PopupMenuItem::new("Edit workflow file").on_click(move |_, _, cx| {
                            let edit = edit.clone();
                            hub(cx).clone().update(cx, |h, cx| h.open(account, edit, false, cx));
                        }))
                    });
                    menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        let change = RunChange::Enable { workflow: workflow.clone(), on: !on };
                        let _ = view.update(cx, |this, cx| this.change(change, cx));
                    }))
                })
        });
        let off = current.as_ref().is_some_and(Workflow::is_disabled);
        let search = div().w(px(300.)).flex_shrink(1.).min_w(px(140.)).child(
            Input::new(&self.input)
                .prefix(octicon(Octicon::Search, p.fg_muted))
                .aria_label("Filter workflow runs")
                .cleanable(true),
        );
        let started_by_hand = self.by_hand && !off && writable;
        vstack(16.)
            .flex_none()
            .child(
                hstack(10.).child(heading(title)).children(file).child(div().flex_1()).child(search).children(switch),
            )
            .children(self.about.clone().filter(|_| current.is_some() && !off).map(|about| {
                hstack(8.)
                    .text_color(color(p.fg_muted))
                    .child(octicon(Octicon::Zap, p.fg_muted))
                    .child(div().flex_1().min_w_0().child(about))
            }))
            .children(refusals(&self.refused, cx))
            .when(off, |d| {
                d.child(
                    hstack(10.)
                        .px(px(16.))
                        .py(px(12.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(color(p.border_attention_muted))
                        .bg(color(p.bg_attention_muted))
                        .child(octicon(Octicon::Alert, p.fg_attention))
                        .child(div().flex_1().child("This workflow is switched off, so nothing starts it."))
                        .when(writable, |d| {
                            d.child(Button::new("enable").small().label("Enable workflow").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.change(RunChange::Enable { workflow: this.workflow.clone(), on: true }, cx);
                                },
                            )))
                        }),
                )
            })
            .when(started_by_hand, |d| {
                d.child(
                    hstack(10.)
                        .px(px(16.))
                        .py(px(12.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(color(p.border_default))
                        .bg(color(p.bg_muted))
                        .child(div().flex_1().child("This workflow can be started by hand."))
                        .when(self.eager_until.is_some_and(|t| Instant::now() < t), |d| {
                            d.child(Spinner::new().small())
                                .child(div().text_color(color(p.fg_muted)).child("Waiting for the run to appear…"))
                        })
                        .child(
                            Button::new("run-workflow")
                                .small()
                                .label("Run workflow")
                                .dropdown_caret(true)
                                .on_click(cx.listener(|this, _, window, cx| this.toggle_form(window, cx))),
                        ),
                )
            })
    }

    fn form(&self, form: &Form, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let field = |(i, field): (usize, &Field)| {
            let asked = &field.asked;
            let label = if asked.description.is_empty() { &asked.name } else { &asked.description };
            let label = hstack(4.)
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(div().min_w_0().child(label.clone()))
                .when(asked.required, |d| d.child(div().text_color(color(p.fg_danger)).child("*")));
            match &field.value {
                Value::Switch(on) => hstack(8.)
                    .child(Switch::new(("input", i)).checked(*on).on_click(cx.listener(
                        move |this, on: &bool, _, cx| {
                            this.set_field(i, Value::Switch(*on), cx);
                        },
                    )))
                    .child(label)
                    .into_any_element(),
                Value::Text(input) => vstack(4.)
                    .child(label)
                    .child(Input::new(input).small().aria_label(asked.name.clone()))
                    .into_any_element(),
                Value::Choice(current) => {
                    let options = if let InputKind::Choice(all) = &asked.kind { all.clone() } else { vec![] };
                    let (view, chosen) = (cx.weak_entity(), current.clone());
                    let menu =
                        Button::new(("input", i)).small().label(current.clone()).dropdown_caret(true).dropdown_menu(
                            move |mut menu, _, _| {
                                for option in &options {
                                    let (view, pick) = (view.clone(), option.clone());
                                    let item = PopupMenuItem::new(option.clone()).checked(*option == chosen);
                                    menu = menu.item(item.on_click(move |_, _, cx| {
                                        let value = Value::Choice(pick.clone());
                                        let _ = view.update(cx, |this, cx| this.set_field(i, value, cx));
                                    }));
                                }
                                menu
                            },
                        );
                    vstack(4.).child(label).child(hstack(0.).child(menu)).into_any_element()
                }
            }
        };
        let ready = matches!(form.fields, Some(Ok(_)));
        let body = match &form.fields {
            None => hstack(8.).child(Spinner::new().small()).child("Reading the workflow…").into_any_element(),
            Some(Err(why)) => div().text_color(color(p.fg_danger)).child(why.clone()).into_any_element(),
            Some(Ok(fields)) => vstack(12.).children(fields.iter().enumerate().map(field)).into_any_element(),
        };
        let earlier_menu = (!form.earlier.is_empty()).then(|| {
            let (view, saved, now) = (cx.weak_entity(), form.earlier.clone(), time::now());
            Button::new("form-earlier").small().ghost().label("Earlier inputs").dropdown_caret(true).dropdown_menu(
                move |mut menu, _, _| {
                    for entry in &saved {
                        let (view, pick) = (view.clone(), entry.clone());
                        let label = earlier::line(entry, now);
                        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| this.apply_earlier(pick.clone(), window, cx));
                        }));
                    }
                    menu
                },
            )
        });
        vstack(12.)
            .id("run-form")
            .occlude()
            .w(px(320.))
            .max_h(px(520.))
            .overflow_y_scroll()
            .p(px(16.))
            .rounded(px(10.))
            .border_1()
            .border_color(color(p.border_default))
            .bg(color(p.overlay_bg))
            .shadow_lg()
            .child(
                vstack(4.)
                    .child(
                        hstack(8.)
                            .child(
                                div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child("Use workflow from"),
                            )
                            .child(div().flex_1())
                            .children(earlier_menu),
                    )
                    .child(
                        hstack(0.).child(
                            Button::new("form-branch")
                                .small()
                                .icon(Octicon::GitBranch)
                                .label(format!("Branch: {}", form.branch))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.pick_branch(Picking::Form, window, cx)),
                                ),
                        ),
                    ),
            )
            .child(body)
            .children(form.missing.as_ref().map(|why| div().text_color(color(p.fg_danger)).child(why.clone())))
            .child(
                hstack(8.)
                    .child(
                        Button::new("form-start")
                            .small()
                            .primary()
                            .label("Run workflow")
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
                    )
                    .child(Button::new("form-cancel").small().label("Cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.form = None;
                            cx.notify();
                        },
                    ))),
            )
    }

    fn set_field(&mut self, index: usize, value: Value, cx: &mut Context<Self>) {
        if let Some(Form { fields: Some(Ok(fields)), .. }) = &mut self.form
            && let Some(field) = fields.get_mut(index)
        {
            field.value = value;
            cx.notify();
        }
    }

    fn row(&self, index: usize, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let Some(run) = self.shown.get(index).and_then(|&i| self.runs.get(i)) else {
            return self.pager(cx).into_any_element();
        };
        let (icon, tint, state) = look(&run.status, run.conclusion.as_deref(), p);
        let (id, selected, done) = (run.id, self.selected == Some(run.id), run.is_done());
        let started = run.run_started_at.as_deref().unwrap_or(&run.created_at);
        let took = seconds(Some(started), Some(&run.updated_at), run.is_done());
        let fact = |icon: Octicon, text: String| {
            hstack(6.).child(octicon(icon, p.fg_muted).size(px(14.))).child(div().truncate().child(text))
        };
        hstack(12.)
            .id(("run", id))
            .debug_selector(move || format!("action-run-{id}"))
            .role(Role::Link)
            .aria_label(format!("{state}: {}", run.display_title))
            .aria_selected(selected)
            .w_full()
            .h(row_height(64., 46., cx))
            .px(px(16.))
            .when(index + 1 < self.shown.len() || self.has_pager(), |d| {
                d.border_b_1().border_color(color(p.border_muted))
            })
            .cursor_pointer()
            .when(selected, |d| d.bg(color(p.control_transparent_bg_selected)))
            .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                if let Some(marked) = &mut this.marked {
                    if done && !marked.remove(&id) {
                        marked.insert(id);
                    }
                    cx.notify();
                    return;
                }
                this.selected = Some(id);
                this.open(id, e.modifiers().secondary(cx), cx);
            }))
            .children(self.marked.as_ref().map(|marked| {
                let (icon, tint) = match marked.contains(&id) {
                    true => (Octicon::CheckboxFill, p.fg_accent),
                    // GitHub only deletes runs that are over.
                    false => (Octicon::Square, if done { p.fg_muted } else { p.border_muted }),
                };
                octicon(icon, tint)
            }))
            .child(octicon(icon, tint))
            .child(
                vstack(2.)
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(run.display_title.clone()))
                    .child(
                        hstack(4.)
                            .text_size(px(12.))
                            .text_color(color(p.fg_muted))
                            .child(strong(format!("{} #{}:", run.name, run.run_number)))
                            .child(div().min_w_0().truncate().child(cause(run))),
                    ),
            )
            .children(run.head_branch.clone().map(|branch| {
                div()
                    .flex_none()
                    .max_w(px(180.))
                    .truncate()
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(px(6.))
                    .bg(color(p.bg_accent_muted))
                    .font_family(cx.look().code_font.clone())
                    .text_size(px(12.))
                    .text_color(color(p.fg_link))
                    .child(branch)
            }))
            .child(
                vstack(2.)
                    .flex_none()
                    .w(px(time::column(110.) + 18.))
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .child(fact(Octicon::Calendar, time::ago(started, now)))
                    .child(fact(Octicon::Stopwatch, took.map_or(state.into(), time::took))),
            )
            .into_any_element()
    }

    fn pager(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let last = self.total.div_ceil(RUNS_PER_PAGE as u64).max(1);
        let muted = color(cx.palette().fg_muted);
        hstack(8.)
            .w_full()
            .h(px(PAGER_HEIGHT))
            .justify_center()
            .child(
                Button::new("runs-newer")
                    .small()
                    .label("Previous")
                    .disabled(self.page <= 1)
                    .on_click(cx.listener(|this, _, _, cx| this.set_page(this.page - 1, cx))),
            )
            .child(div().text_size(px(12.)).text_color(muted).child(format!("Page {} of {last}", self.page)))
            .child(
                Button::new("runs-older")
                    .small()
                    .label("Next")
                    .disabled(self.page >= last)
                    .on_click(cx.listener(|this, _, _, cx| this.set_page(this.page + 1, cx))),
            )
    }
}

impl Focusable for ActionsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for ActionsPage {
    fn scroll_top(&self, _: &App) -> Option<Pixels> {
        Some(crate::bits::list_scroll_top(&self.list))
    }

    fn title(&self, _: &App) -> SharedString {
        let short = self.repo.split('/').next_back().unwrap_or(&self.repo);
        match self.current() {
            Some(workflow) => format!("{} · {short}", workflow.name).into(),
            None => format!("Actions · {short}").into(),
        }
    }

    fn heading(&self, _: &App) -> SharedString {
        format!("{} · Actions", self.repo.replace('/', " / ")).into()
    }

    fn icon(&self, cx: &App) -> (Octicon, u32) {
        (Octicon::Play, cx.palette().fg_muted)
    }

    fn route(&self) -> Option<Route> {
        let (repo, workflow) = (self.repo.clone(), self.workflow.clone());
        Some(Route::Actions { repo, workflow, query: self.query.clone() })
    }
}

impl Render for ActionsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.keep_fresh(window, cx);
        let p = cx.palette();
        let page_mode = crate::bits::lists_as_page(cx) && !self.shown.is_empty() && self.marked.is_none();
        self.sync_list_head(page_mode);
        let body: AnyElement = if self.shown.is_empty() {
            let key = self.runs_want(cx).0.key();
            let state = hub(cx).read(cx).engine.page_state(self.account, &key);
            let view = cx.weak_entity();
            let empty = if self.query.is_empty() { "No workflow runs yet." } else { "No workflow runs match." };
            let retry = std::rc::Rc::new(move |cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    this.ask(0, cx);
                    cx.notify();
                });
            });
            state_box_outline(self.account, &state, empty, retry, (6, 64.), cx)
        } else {
            let (now, view) = (time::now(), cx.entity());
            let head_flag = self.has_list_head;
            let total_rows = self.shown.len() + usize::from(self.has_pager());
            let rows = list(self.list.clone(), move |i, window, cx| {
                view.update(cx, |this, cx| {
                    if head_flag {
                        if i == 0 {
                            let p = cx.palette();
                            return div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .child(
                                    side_column(window)
                                        .pt(px(16.))
                                        .flex()
                                        .flex_col()
                                        .gap(px(16.))
                                        .child(this.head(cx))
                                        .child(
                                            div()
                                                .w_full()
                                                .rounded_t(px(6.))
                                                .border_t_1()
                                                .border_x_1()
                                                .border_color(color(p.border_default))
                                                .overflow_hidden()
                                                .child(this.filters(cx)),
                                        ),
                                )
                                .into_any_element();
                        }
                        let idx = i - 1;
                        let last = idx + 1 == total_rows;
                        let p = cx.palette();
                        let row = this.row(idx, now, cx);
                        return div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .when(last, |d| d.pb(px(16.)))
                            .child(
                                side_column(window)
                                    .flex()
                                    .flex_col()
                                    .child(crate::bits::list_frame_row(false, last, p).overflow_hidden().child(row)),
                            )
                            .into_any_element();
                    }
                    this.row(i, now, cx)
                })
            })
            .size_full();
            div().relative().flex_1().min_h_0().child(rows).child(Scrollbar::vertical(&self.list)).into_any_element()
        };
        let height = if self.shown.is_empty() {
            EMPTY_LIST
        } else {
            let rows = f32::from(row_height(64., 46., cx)) * self.shown.len() as f32;
            rows + if self.has_pager() { PAGER_HEIGHT } else { 0. }
        };
        let overlay = |top: f32, view: AnyElement, order| {
            let place = side_column(window).flex().justify_end().child(view);
            deferred(div().absolute().top(px(top)).left_0().right_0().child(place)).with_priority(order)
        };
        let form = self.form.as_ref().map(|form| overlay(104., self.form(form, cx).into_any_element(), 1));
        let picker = self.picker.as_ref().map(|(_, picker)| overlay(140., picker.clone().into_any_element(), 2));
        div()
            .id("actions-page")
            .key_context("Actions Findable")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(color(p.bg_default))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &OpenRun, _, cx| {
                if let Some(id) = this.selected {
                    this.open(id, false, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &crate::find::Open, window, cx| {
                this.input.read(cx).focus_handle(cx).focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                this.ask(0, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Leave, window, cx| {
                (this.form, this.marked) = (None, None);
                this.focus.clone().focus(window, cx);
                cx.notify();
            }))
            .child(
                div().flex().flex_1().min_h_0().child(self.sidebar(window, cx)).child(
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(if page_mode {
                            body
                        } else {
                            side_column(window)
                                .flex_1()
                                .min_h_0()
                                .py(px(16.))
                                .flex()
                                .flex_col()
                                .gap(px(16.))
                                .child(self.head(cx))
                                .child(list_box(HEAD_HEIGHT + height, p).child(self.filters(cx)).child(body))
                                .into_any_element()
                        })
                        .children(form)
                        .children(picker),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use serde_json::json;

    use super::*;

    #[test]
    fn a_workflow_says_when_it_runs() {
        let now = time::parse("2026-12-23T12:00:00Z").unwrap();
        let file = json!({ "on": { "push": { "branches": ["main"] }, "schedule": [{ "cron": "30 4 * * 1-5" }] } });
        let said = about(&file, now, 3600).unwrap();
        assert!(said.contains("pushes to main") && said.ends_with(" Next: tomorrow 05:30."), "{said}");
        let zoned = json!({ "on": { "schedule": [{ "cron": "0 4 * * *", "timezone": "Asia/Tokyo" }] } });
        assert_eq!(
            about(&zoned, now, 0).unwrap(),
            "Starts with a schedule. Its schedule follows the clocks of Asia/Tokyo."
        );
        assert_eq!(about(&json!({}), now, 0), None);
    }

    #[test]
    fn a_badge_links_to_its_workflow() {
        let workflow =
            Workflow { name: "CI [all]".into(), path: ".github/workflows/ci.yml".into(), ..Default::default() };
        let at = "https://github.com/o/r/actions/workflows/ci.yml";
        assert_eq!(badge("o/r", &workflow), format!("[![CI all]({at}/badge.svg)]({at})"));
    }

    #[gpui_kit::test]
    fn workflow_runs_render_in_page_mode(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        crate::code::testing::install(dir.path(), cx);
        cx.update(|cx| {
            let store = &hub(cx).read(cx).store;
            store
                .save_page(
                    1,
                    &code::repository("acme/rocket").key(),
                    r#"{"full_name":"acme/rocket","default_branch":"main"}"#,
                    None,
                    None,
                )
                .unwrap();
            store
                .save_page(
                    1,
                    &wants::workflows("acme/rocket").key(),
                    r#"{"total_count":1,"workflows":[{"id":1,"name":"CI","path":".github/workflows/ci.yml","state":"active"}]}"#,
                    None,
                    None,
                )
                .unwrap();
            let runs = serde_json::json!({
                "total_count": 1,
                "workflow_runs": [{
                    "id": 42,
                    "name": "CI",
                    "display_title": "Build app",
                    "status": "completed",
                    "conclusion": "success",
                    "event": "push",
                    "run_number": 7,
                    "head_sha": "abc",
                    "created_at": "2026-12-29T00:00:00Z",
                    "updated_at": "2026-12-29T00:01:00Z",
                    "run_started_at": "2026-12-29T00:00:00Z"
                }]
            });
            store
                .save_page(
                    1,
                    &wants::runs("acme/rocket", &sync::actions::RunFilter::default(), 1).key(),
                    &runs.to_string(),
                    None,
                    None,
                )
                .unwrap();
        });
        let (_page, vcx) = cx.add_window_view(|window, cx| {
            ActionsPage::new(1, "acme/rocket".into(), String::new(), String::new(), window, cx)
        });
        for _ in 0..3 {
            vcx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
            vcx.run_until_parked();
        }
        let bounds = vcx.debug_bounds("action-run-42").expect("workflow run row is drawn");
        assert!(bounds.size.height > px(0.), "workflow run row has no height");
    }
}
