//! A repository's labels and milestones: what is asked for, and what can be changed.

use github::{
    ApiError, Client, Method,
    labels::LabelsAnswer,
    models::{Label, Milestone},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use store::Store;

use crate::{Created, Want, editing, patch::Pages, wants::encode_name};

const LABELS: &str = include_str!("labels.graphql");

/// 100 labels with how often they are used, as `github::labels::LabelsAnswer`. `after` is the cursor of the page before.
pub fn page(repo: &str, after: Option<&str>) -> Want {
    let (owner, name) = repo.split_once('/').unwrap_or((repo, ""));
    let variables = json!({ "owner": owner, "name": name, "after": after }).to_string();
    Want::Graph { name: "RepoLabels".into(), query: LABELS.into(), variables }
}

/// The open ones are `editing::milestones`.
pub fn closed_milestones(repo: &str) -> Want {
    Want::rest(format!("/repos/{repo}/milestones?state=closed&per_page=100"))
}

pub fn milestone(repo: &str, number: u64) -> Want {
    Want::One(format!("/repos/{repo}/milestones/{number}"))
}

/// All saved pages of the labels. The next one's cursor is in the one before.
fn saved_pages(account: u64, store: &Store, repo: &str) -> Vec<Want> {
    let mut all = vec![page(repo, None)];
    while let Some(want) = all.last()
        && let Ok(Some(saved)) = store.page(account, &want.key())
        && let Ok(answer) = serde_json::from_str::<LabelsAnswer>(&saved.body)
        && let Some(info) = answer.repository.map(|r| r.labels.page_info)
        && info.has_next_page
        && let Some(cursor) = info.end_cursor
        && all.len() < 20
    {
        all.push(page(repo, Some(&cursor)));
    }
    all
}

/// GitHub doesn't tell "Bug" from "bug".
pub fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "how", rename_all = "snake_case")]
pub enum LabelChange {
    Create {
        name: String,
        /// Six hex digits without `#`.
        color: String,
        description: String,
    },
    Edit {
        name: String,
        new_name: String,
        color: String,
        description: String,
    },
    Delete {
        name: String,
    },
}

fn is_taken(error: &ApiError) -> bool {
    matches!(error, ApiError::Status { status: 422, message } if message.contains("already exists"))
}

fn show(label: &mut Value, name: &str, color: &str, description: &str) {
    label["name"] = json!(name);
    label["color"] = json!(color);
    label["description"] = json!(description);
}

impl LabelChange {
    fn at(repo: &str, name: &str) -> String {
        format!("/repos/{repo}/labels/{}", encode_name(name))
    }

    /// Only in the lists of labels. The issues that have it follow in [`Self::landed`], because a refused
    /// change couldn't be taken back there.
    pub(crate) fn apply(&self, pages: &mut Pages, repo: &str) -> store::Result<()> {
        pages.patch(&editing::labels(repo), |doc| {
            if let Some(list) = doc.as_array_mut() {
                self.change_list(list, true);
            }
        })?;
        for (i, want) in saved_pages(pages.account, pages.store, repo).iter().enumerate() {
            pages.patch(want, |doc| {
                let labels = &mut doc["repository"]["labels"];
                let Some(list) = labels["nodes"].as_array_mut() else { return };
                let before = list.len();
                self.change_list(list, i == 0);
                let after = list.len();
                if let Some(total) = labels["totalCount"].as_u64() {
                    labels["totalCount"] = json!((total + after as u64).saturating_sub(before as u64));
                }
            })?;
        }
        Ok(())
    }

    fn change_list(&self, list: &mut Vec<Value>, first_page: bool) {
        match self {
            Self::Create { name, color, description } => {
                let taken = |l: &Value| l["name"].as_str().is_some_and(|n| same_name(n, name));
                if first_page && !list.iter().any(taken) {
                    let mut label = json!({});
                    show(&mut label, name, color, description);
                    list.insert(0, label);
                }
            }
            Self::Edit { name, new_name, color, description } => {
                for label in list.iter_mut().filter(|l| l["name"] == **name) {
                    show(label, new_name, color, description);
                }
            }
            Self::Delete { name } => list.retain(|l| l["name"] != **name),
        }
    }

    /// Everything that may have the label on it, once GitHub agreed.
    pub(crate) fn landed(&self, pages: &mut Pages, repo: &str) -> store::Result<()> {
        let (Self::Edit { name, .. } | Self::Delete { name }) = self else { return Ok(()) };
        on_items(pages, repo, &in_json(name), &mut |key, value| {
            if key != "labels" {
                return;
            }
            let list = if value.is_array() { value } else { &mut value["nodes"] };
            let Some(list) = list.as_array_mut() else { return };
            if let Self::Edit { new_name, color, .. } = self {
                for label in list.iter_mut().filter(|l| l["name"] == **name) {
                    label["name"] = json!(new_name);
                    label["color"] = json!(color);
                }
            } else {
                list.retain(|l| l["name"] != **name);
            }
        })
    }

    /// Names are unique, so all of these can be sent again after a lost answer.
    pub(crate) fn send(&self, repo: &str, client: &Client) -> Result<(), ApiError> {
        let is_there = |name: &str, color: &str, description: &str| {
            client.get::<Label>(&Self::at(repo, name)).is_ok_and(|l| {
                l.name == name
                    && l.color.eq_ignore_ascii_case(color)
                    && l.description.as_deref().unwrap_or_default() == description
            })
        };
        match self {
            Self::Create { name, color, description } => {
                let body = json!({ "name": name, "color": color, "description": description });
                match client.write(Method::POST, &format!("/repos/{repo}/labels"), Some(&body)) {
                    Err(e) if is_taken(&e) && is_there(name, color, description) => Ok(()),
                    result => result.map(drop),
                }
            }
            Self::Edit { name, new_name, color, description } => {
                let mut body = json!({ "color": color, "description": description });
                if name != new_name {
                    body["new_name"] = json!(new_name);
                }
                match client.write(Method::PATCH, &Self::at(repo, name), Some(&body)) {
                    Err(ApiError::NotFound) if name != new_name && is_there(new_name, color, description) => Ok(()),
                    result => result.map(drop),
                }
            }
            Self::Delete { name } => client.write(Method::DELETE, &Self::at(repo, name), None).map(drop),
        }
    }

    pub(crate) fn fine_if_gone(&self) -> bool {
        matches!(self, Self::Delete { .. })
    }

    pub(crate) fn touches(&self, account: u64, store: &Store, repo: &str) -> Vec<Want> {
        let mut all = saved_pages(account, store, repo);
        all.push(editing::labels(repo));
        all
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "how", rename_all = "snake_case")]
pub enum MilestoneChange {
    /// Saves its number under `created:<entry>`.
    Create {
        title: String,
        description: String,
        /// A day: `2026-12-31`.
        due: Option<String>,
    },
    Edit {
        number: u64,
        title: String,
        description: String,
        due: Option<String>,
    },
    State {
        number: u64,
        open: bool,
    },
    Delete {
        number: u64,
    },
}

/// GitHub keeps only the day, and counts it in California. Noon is the same day there.
fn due_on(day: Option<&str>) -> Value {
    day.map_or(Value::Null, |day| json!(format!("{day}T12:00:00Z")))
}

impl MilestoneChange {
    fn number(&self) -> Option<u64> {
        match self {
            Self::Create { .. } => None,
            Self::Edit { number, .. } | Self::State { number, .. } | Self::Delete { number } => Some(*number),
        }
    }

    pub(crate) fn apply(&self, pages: &mut Pages, repo: &str) -> store::Result<()> {
        let (open, closed) = (editing::milestones(repo), closed_milestones(repo));
        match self {
            Self::Create { title, description, due } => pages.patch(&open, |doc| {
                let Some(list) = doc.as_array_mut() else { return };
                if !list.iter().any(|m| m["title"] == **title) {
                    list.insert(
                        0,
                        json!({
                            "number": 0, "title": title, "description": description, "state": "open",
                            "due_on": due_on(due.as_deref()), "open_issues": 0, "closed_issues": 0,
                        }),
                    );
                }
            }),
            Self::Edit { number, title, description, due } => {
                let edit = |m: &mut Value| {
                    m["title"] = json!(title);
                    m["description"] = json!(description);
                    m["due_on"] = due_on(due.as_deref());
                };
                for want in [&open, &closed] {
                    pages.patch(want, |doc| {
                        doc.as_array_mut().into_iter().flatten().filter(|m| m["number"] == *number).for_each(edit);
                    })?;
                }
                pages.patch(&milestone(repo, *number), |doc| {
                    if doc.is_object() {
                        edit(doc);
                    }
                })
            }
            Self::State { number, open: opens } => {
                let (from, to) = if *opens { (&closed, &open) } else { (&open, &closed) };
                let mut moved = None;
                pages.patch(from, |doc| {
                    if let Some(list) = doc.as_array_mut()
                        && let Some(at) = list.iter().position(|m| m["number"] == *number)
                    {
                        moved = Some(list.remove(at));
                    }
                })?;
                let state = if *opens { "open" } else { "closed" };
                pages.patch(to, |doc| {
                    if let (Some(list), Some(mut row)) = (doc.as_array_mut(), moved)
                        && !list.iter().any(|m| m["number"] == *number)
                    {
                        row["state"] = json!(state);
                        list.insert(0, row);
                    }
                })?;
                pages.patch(&milestone(repo, *number), |doc| {
                    if doc.is_object() {
                        doc["state"] = json!(state);
                    }
                })
            }
            Self::Delete { number } => {
                for want in [&open, &closed] {
                    pages.patch(want, |doc| {
                        if let Some(list) = doc.as_array_mut() {
                            list.retain(|m| m["number"] != *number);
                        }
                    })?;
                }
                Ok(())
            }
        }
    }

    /// The issues in it, once GitHub agreed.
    pub(crate) fn landed(&self, pages: &mut Pages, repo: &str) -> store::Result<()> {
        let (Self::Edit { number, .. } | Self::Delete { number }) = self else { return Ok(()) };
        on_items(pages, repo, "\"milestone\"", &mut |key, value| {
            if key != "milestone" || value["number"] != *number {
                return;
            }
            if let Self::Edit { title, .. } = self {
                value["title"] = json!(title);
            } else {
                *value = Value::Null;
            }
        })
    }

    /// Open titles are unique too.
    pub(crate) fn send(&self, repo: &str, client: &Client) -> Result<Option<Created>, ApiError> {
        let at = format!("/repos/{repo}/milestones");
        if self.number() == Some(0) {
            return Err(ApiError::Status { status: 0, message: "this milestone isn't on GitHub yet".into() });
        }
        let body = |title: &str, description: &str, due: &Option<String>| json!({ "title": title, "description": description, "due_on": due_on(due.as_deref()) });
        match self {
            Self::Create { title, description, due } => {
                let made = match client.write(Method::POST, &at, Some(&body(title, description, due))) {
                    Ok(answer) => serde_json::from_str::<Milestone>(&answer)?,
                    Err(e) if is_taken(&e) => {
                        let all: Vec<Milestone> = client.get(&format!("{at}?state=all&per_page=100"))?;
                        let ours = |m: &Milestone| {
                            m.title == *title
                                && m.is_open()
                                && m.description.as_deref().unwrap_or_default() == description
                                && m.due_on.as_deref().map(|d| d.get(..10)) == due.as_deref().map(Some)
                        };
                        all.into_iter().find(ours).ok_or(e)?
                    }
                    Err(e) => return Err(e),
                };
                return Ok(Some(Created { number: made.number, repo: repo.into(), is_pr: false }));
            }
            Self::Edit { number, title, description, due } => {
                client.write(Method::PATCH, &format!("{at}/{number}"), Some(&body(title, description, due)))?;
            }
            Self::State { number, open } => {
                let state = json!({ "state": if *open { "open" } else { "closed" } });
                client.write(Method::PATCH, &format!("{at}/{number}"), Some(&state))?;
            }
            Self::Delete { number } => {
                client.write(Method::DELETE, &format!("{at}/{number}"), None)?;
            }
        }
        Ok(None)
    }

    pub(crate) fn fine_if_gone(&self) -> bool {
        matches!(self, Self::Delete { .. })
    }

    pub(crate) fn touches(&self, repo: &str) -> Vec<Want> {
        let mut all = vec![editing::milestones(repo), closed_milestones(repo)];
        // Asking for a deleted one again would only save an error.
        if let Self::Edit { number, .. } | Self::State { number, .. } = self {
            all.push(milestone(repo, *number));
        }
        all
    }
}

/// How `text` stands in a saved answer, without the quotes.
fn in_json(text: &str) -> String {
    let quoted = json!(text).to_string();
    quoted[1..quoted.len() - 1].to_string()
}

/// Goes through the saved issues, pull requests and lists of a repository that mention `id`.
fn on_items(pages: &mut Pages, repo: &str, id: &str, edit: &mut dyn FnMut(&str, &mut Value)) -> store::Result<()> {
    let (owner, name) = repo.split_once('/').unwrap_or((repo, ""));
    let (owner, name) = (json!({ "owner": owner }).to_string(), json!({ "name": name }).to_string());
    let (owner, name) = (&owner[1..owner.len() - 1], &name[1..name.len() - 1]);
    for prefix in ["issues", "pulls"].map(|kind| format!("/repos/{repo}/{kind}")) {
        pages.patch_about(&prefix, id, |_| true, |doc| walk(doc, edit))?;
    }
    for prefix in ["graphql:RepoIssues:", "graphql:RepoPulls:", "graphql:Discussion"] {
        pages.patch_about(prefix, id, |key| key.contains(owner) && key.contains(name), |doc| walk(doc, edit))?;
    }
    Ok(())
}

fn walk(doc: &mut Value, edit: &mut dyn FnMut(&str, &mut Value)) {
    match doc {
        Value::Array(list) => list.iter_mut().for_each(|v| walk(v, edit)),
        Value::Object(map) => {
            for (key, value) in map {
                edit(key, value);
                walk(value, edit);
            }
        }
        _ => {}
    }
}

/// What copying the labels of one repository does to another. It never deletes any.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CopyPlan {
    pub added: Vec<Label>,
    /// How it is now, and how it will be.
    pub changed: Vec<(Label, Label)>,
    pub same: usize,
}

impl CopyPlan {
    pub fn new(from: &[Label], to: &[Label]) -> Self {
        let mut plan = Self::default();
        for label in from {
            let Some(old) = to.iter().find(|l| same_name(&l.name, &label.name)) else {
                plan.added.push(label.clone());
                continue;
            };
            let words = |l: &Label| l.description.clone().unwrap_or_default();
            if old.color.eq_ignore_ascii_case(&label.color) && words(old) == words(label) {
                plan.same += 1;
            } else {
                plan.changed.push((old.clone(), Label { name: old.name.clone(), ..label.clone() }));
            }
        }
        plan
    }

    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.changed.is_empty()
    }

    pub fn changes(&self) -> Vec<LabelChange> {
        let words = |l: &Label| l.description.clone().unwrap_or_default();
        let added = self.added.iter().map(|l| LabelChange::Create {
            name: l.name.clone(),
            color: l.color.clone(),
            description: words(l),
        });
        let changed = self.changed.iter().map(|(old, new)| LabelChange::Edit {
            name: old.name.clone(),
            new_name: old.name.clone(),
            color: new.color.clone(),
            description: words(new),
        });
        added.chain(changed).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(name: &str, color: &str, words: Option<&str>) -> Label {
        Label { name: name.into(), color: color.into(), description: words.map(Into::into) }
    }

    #[test]
    fn copying_adds_and_changes_but_never_deletes() {
        let from = [label("Bug", "ff0000", None), label("docs", "00FF00", Some("")), label("new", "0000ff", Some("n"))];
        let to = [label("bug", "111111", Some("old")), label("docs", "00ff00", None), label("mine", "222222", None)];
        let plan = CopyPlan::new(&from, &to);
        assert_eq!((plan.added.len(), plan.changed.len(), plan.same), (1, 1, 1));
        let changes = plan.changes();
        assert_eq!(
            changes[0],
            LabelChange::Create { name: "new".into(), color: "0000ff".into(), description: "n".into() }
        );
        // It keeps the name it has here.
        assert!(matches!(&changes[1], LabelChange::Edit { name, new_name, .. } if name == "bug" && new_name == "bug"));
        assert!(CopyPlan::new(&from, &from).is_empty());
    }

    #[test]
    fn names_are_safe_in_a_path() {
        assert_eq!(LabelChange::at("a/b", "area/ui? 🚀+c"), "/repos/a/b/labels/area%2Fui%3F%20%F0%9F%9A%80%2Bc");
    }
}
