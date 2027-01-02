//! Models for GitHub Actions: workflows, their runs, jobs, steps, and what they leave behind.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::models::{User, null_default};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Workflow {
    #[serde(deserialize_with = "null_default")]
    pub id: u64,
    #[serde(deserialize_with = "null_default")]
    pub name: String,
    #[serde(deserialize_with = "null_default")]
    pub path: String,
    /// `active`, `disabled_manually`, `disabled_inactivity`, `disabled_fork` or `deleted`.
    #[serde(deserialize_with = "null_default")]
    pub state: String,
}

impl Workflow {
    /// `ci.yml`, which is also how addresses name it.
    pub fn file(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    pub fn is_disabled(&self) -> bool {
        self.state.starts_with("disabled")
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Workflows {
    #[serde(deserialize_with = "null_default")]
    pub total_count: u64,
    #[serde(deserialize_with = "null_default")]
    pub workflows: Vec<Workflow>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RunPull {
    #[serde(deserialize_with = "null_default")]
    pub number: u64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkflowRun {
    #[serde(deserialize_with = "null_default")]
    pub id: u64,
    /// The workflow's name.
    #[serde(deserialize_with = "null_default")]
    pub name: String,
    #[serde(deserialize_with = "null_default")]
    pub display_title: String,
    #[serde(deserialize_with = "null_default")]
    pub path: String,
    #[serde(deserialize_with = "null_default")]
    pub workflow_id: u64,
    #[serde(deserialize_with = "null_default")]
    pub run_number: u64,
    #[serde(deserialize_with = "null_default")]
    pub run_attempt: u64,
    #[serde(deserialize_with = "null_default")]
    pub event: String,
    /// `queued`, `in_progress`, `completed`, `waiting`, `requested` or `pending`.
    #[serde(deserialize_with = "null_default")]
    pub status: String,
    pub conclusion: Option<String>,
    pub head_branch: Option<String>,
    #[serde(deserialize_with = "null_default")]
    pub head_sha: String,
    pub actor: Option<User>,
    /// Who started this attempt, if it was run again.
    pub triggering_actor: Option<User>,
    #[serde(deserialize_with = "null_default")]
    pub pull_requests: Vec<RunPull>,
    #[serde(deserialize_with = "null_default")]
    pub created_at: String,
    #[serde(deserialize_with = "null_default")]
    pub updated_at: String,
    pub run_started_at: Option<String>,
    #[serde(deserialize_with = "null_default")]
    pub html_url: String,
}

impl WorkflowRun {
    pub fn is_done(&self) -> bool {
        self.status == "completed"
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkflowRuns {
    #[serde(deserialize_with = "null_default")]
    pub total_count: u64,
    #[serde(deserialize_with = "null_default")]
    pub workflow_runs: Vec<WorkflowRun>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Step {
    #[serde(deserialize_with = "null_default")]
    pub number: u64,
    #[serde(deserialize_with = "null_default")]
    pub name: String,
    #[serde(deserialize_with = "null_default")]
    pub status: String,
    pub conclusion: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Job {
    #[serde(deserialize_with = "null_default")]
    pub id: u64,
    #[serde(deserialize_with = "null_default")]
    pub run_id: u64,
    #[serde(deserialize_with = "null_default")]
    pub run_attempt: u64,
    #[serde(deserialize_with = "null_default")]
    pub name: String,
    #[serde(deserialize_with = "null_default")]
    pub status: String,
    pub conclusion: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    #[serde(deserialize_with = "null_default")]
    pub steps: Vec<Step>,
    #[serde(deserialize_with = "null_default")]
    pub labels: Vec<String>,
    pub runner_name: Option<String>,
}

impl Job {
    pub fn is_done(&self) -> bool {
        self.status == "completed"
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Jobs {
    #[serde(deserialize_with = "null_default")]
    pub total_count: u64,
    #[serde(deserialize_with = "null_default")]
    pub jobs: Vec<Job>,
}

/// A remark a job left on the run, often about a line of a file.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Annotation {
    #[serde(deserialize_with = "null_default")]
    pub path: String,
    #[serde(deserialize_with = "null_default")]
    pub start_line: u64,
    /// `notice`, `warning` or `failure`.
    #[serde(deserialize_with = "null_default")]
    pub annotation_level: String,
    pub title: Option<String>,
    #[serde(deserialize_with = "null_default")]
    pub message: String,
}

impl Annotation {
    /// Remarks about the run itself carry the made-up path `.github`.
    pub fn file(&self) -> Option<&str> {
        (!self.path.is_empty() && self.path != ".github").then_some(&self.path)
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Artifact {
    #[serde(deserialize_with = "null_default")]
    pub id: u64,
    #[serde(deserialize_with = "null_default")]
    pub name: String,
    #[serde(deserialize_with = "null_default")]
    pub size_in_bytes: u64,
    #[serde(deserialize_with = "null_default")]
    pub expired: bool,
    pub created_at: Option<String>,
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Artifacts {
    #[serde(deserialize_with = "null_default")]
    pub total_count: u64,
    #[serde(deserialize_with = "null_default")]
    pub artifacts: Vec<Artifact>,
}

/// Files a workflow keeps for its next run.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Cache {
    #[serde(deserialize_with = "null_default")]
    pub id: u64,
    /// `refs/heads/main` or `refs/pull/42/merge`.
    #[serde(rename = "ref", deserialize_with = "null_default")]
    pub reference: String,
    #[serde(deserialize_with = "null_default")]
    pub key: String,
    #[serde(deserialize_with = "null_default")]
    pub last_accessed_at: String,
    #[serde(deserialize_with = "null_default")]
    pub created_at: String,
    #[serde(deserialize_with = "null_default")]
    pub size_in_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Caches {
    #[serde(deserialize_with = "null_default")]
    pub total_count: u64,
    #[serde(deserialize_with = "null_default")]
    pub actions_caches: Vec<Cache>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheUsage {
    #[serde(deserialize_with = "null_default")]
    pub active_caches_size_in_bytes: u64,
    #[serde(deserialize_with = "null_default")]
    pub active_caches_count: u64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Environment {
    #[serde(deserialize_with = "null_default")]
    pub id: u64,
    #[serde(deserialize_with = "null_default")]
    pub name: String,
}

/// An environment that waits for someone's approval.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PendingDeployment {
    #[serde(deserialize_with = "null_default")]
    pub environment: Environment,
    #[serde(deserialize_with = "null_default")]
    pub wait_timer: u64,
    #[serde(deserialize_with = "null_default")]
    pub current_user_can_approve: bool,
    #[serde(deserialize_with = "null_default")]
    pub reviewers: Vec<Reviewer>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Reviewer {
    #[serde(rename = "type", deserialize_with = "null_default")]
    pub kind: String,
    #[serde(deserialize_with = "null_default")]
    pub reviewer: ReviewerName,
}

/// A user has a login, a team a name.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewerName {
    pub login: Option<String>,
    pub name: Option<String>,
}

/// Concurrency groups a workflow run belongs to, and who holds them.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ConcurrencyGroups {
    #[serde(deserialize_with = "null_default")]
    pub total_count: u64,
    #[serde(deserialize_with = "null_default")]
    pub concurrency_groups: Vec<ConcurrencyGroup>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ConcurrencyGroup {
    #[serde(alias = "name", deserialize_with = "null_default")]
    pub group_name: String,
    #[serde(alias = "url")]
    pub group_url: Option<String>,
    #[serde(alias = "members", deserialize_with = "null_default")]
    pub group_members: Vec<ConcurrencyMember>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ConcurrencyMember {
    #[serde(alias = "id")]
    pub run_id: Option<u64>,
    pub run_number: Option<u64>,
    pub run_name: Option<String>,
    pub job_id: Option<u64>,
    pub job_name: Option<String>,
    /// `in_progress` or `pending`.
    #[serde(deserialize_with = "null_default")]
    pub status: String,
    pub position: Option<u64>,
}

/// One field of the "Run workflow" form.
#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    pub name: String,
    pub description: String,
    pub required: bool,
    pub default: String,
    pub kind: InputKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InputKind {
    Text,
    Number,
    Switch,
    Choice(Vec<String>),
    Environment,
}

/// The fields a workflow asks for when started by hand, in the file's order.
/// `None` if it can't be started by hand.
pub fn dispatch_inputs(file: &Value) -> Option<Vec<Input>> {
    // Older YAML reads the key `on` as the word "yes".
    let on = file.get("on").or_else(|| file.get("true"))?;
    let dispatch = match on {
        Value::String(event) => (event == "workflow_dispatch").then_some(&Value::Null),
        Value::Array(events) => events.iter().any(|e| e == "workflow_dispatch").then_some(&Value::Null),
        on => on.get("workflow_dispatch"),
    }?;
    let Some(inputs) = dispatch.get("inputs").and_then(Value::as_object) else { return Some(vec![]) };
    let text = |v: &Value| match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let field = |(name, input): (&String, &Value)| {
        let options = || input["options"].as_array().into_iter().flatten().map(text).collect::<Vec<_>>();
        let kind = match input["type"].as_str() {
            Some("boolean") => InputKind::Switch,
            Some("number") => InputKind::Number,
            Some("choice") => InputKind::Choice(options()),
            Some("environment") => InputKind::Environment,
            _ => InputKind::Text,
        };
        let mut default = text(&input["default"]);
        match &kind {
            InputKind::Switch if default.is_empty() => default = "false".into(),
            // The form on github.com starts with the first one.
            InputKind::Choice(all) if default.is_empty() => default = all.first().cloned().unwrap_or_default(),
            _ => {}
        }
        Input {
            name: name.clone(),
            description: text(&input["description"]),
            required: input["required"].as_bool().unwrap_or(false),
            default,
            kind,
        }
    };
    Some(inputs.iter().map(field).collect())
}

/// What the form sends. Fields left empty are left out, so the workflow's own defaults apply.
pub type InputValues = BTreeMap<String, String>;

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reads_a_run_with_holes() {
        let run: WorkflowRun = serde_json::from_value(json!({
            "id": 5, "name": null, "display_title": "Fix it", "status": "completed", "conclusion": "success",
            "head_branch": null, "pull_requests": null, "actor": null
        }))
        .unwrap();
        assert!(run.is_done() && run.name.is_empty() && run.pull_requests.is_empty());
    }

    #[test]
    fn finds_the_form_of_a_workflow() {
        let file = json!({ "on": { "push": null, "workflow_dispatch": { "inputs": {
            "target": { "type": "choice", "options": ["staging", "production"], "required": true },
            "dry": { "type": "boolean", "description": "Only pretend" },
            "count": { "type": "number", "default": 3 },
            "note": null,
        }}}});
        let inputs = dispatch_inputs(&file).unwrap();
        let find = |name: &str| inputs.iter().find(|i| i.name == name).unwrap();
        assert_eq!(find("target").default, "staging");
        assert!(find("target").required);
        assert_eq!((find("dry").kind.clone(), &*find("dry").default), (InputKind::Switch, "false"));
        assert_eq!((find("count").kind.clone(), &*find("count").default), (InputKind::Number, "3"));
        assert_eq!(find("note").kind, InputKind::Text);
    }

    #[test]
    fn reads_concurrency_groups_with_holes() {
        let full: ConcurrencyGroups = serde_json::from_value(json!({
            "total_count": 1,
            "concurrency_groups": [{
                "group_name": "deploy-production",
                "group_members": [
                    { "run_id": 9002, "run_number": 41, "status": "in_progress", "position": 0 },
                    { "run_id": 9005, "status": "pending", "position": 1 }
                ]
            }]
        }))
        .unwrap();
        assert_eq!(full.total_count, 1);
        assert_eq!(full.concurrency_groups[0].group_name, "deploy-production");
        assert_eq!(full.concurrency_groups[0].group_members[0].run_id, Some(9002));
        assert_eq!(full.concurrency_groups[0].group_members[0].run_number, Some(41));
        assert_eq!(full.concurrency_groups[0].group_members[1].run_number, None);

        let sparse: ConcurrencyGroups = serde_json::from_value(json!({
            "total_count": null,
            "concurrency_groups": [{ "name": "ci", "members": null }]
        }))
        .unwrap();
        assert_eq!(sparse.concurrency_groups[0].group_name, "ci");
        assert!(sparse.concurrency_groups[0].group_members.is_empty());

        let empty: ConcurrencyGroups = serde_json::from_value(json!({})).unwrap();
        assert!(empty.concurrency_groups.is_empty());

        let single: ConcurrencyGroup = serde_json::from_value(json!({
            "group_name": "deploy/prod west",
            "group_members": [
                { "run_id": 9002, "run_name": "Release", "status": "in_progress", "position": 0 },
                { "run_id": 9005, "status": "pending", "position": 1 }
            ]
        }))
        .unwrap();
        assert_eq!(single.group_name, "deploy/prod west");
        assert_eq!(single.group_members.len(), 2);
        assert_eq!(single.group_members[0].run_id, Some(9002));
        assert_eq!(single.group_members[0].run_number, None);
    }

    #[test]
    fn knows_which_workflows_start_by_hand() {
        assert_eq!(dispatch_inputs(&json!({ "on": "workflow_dispatch" })), Some(vec![]));
        assert_eq!(dispatch_inputs(&json!({ "on": ["push", "workflow_dispatch"] })), Some(vec![]));
        assert_eq!(dispatch_inputs(&json!({ "true": { "workflow_dispatch": null } })), Some(vec![]));
        assert_eq!(dispatch_inputs(&json!({ "on": { "push": {} } })), None);
        assert_eq!(dispatch_inputs(&json!({ "on": "push" })), None);
        assert_eq!(dispatch_inputs(&json!({})), None);
    }
}
