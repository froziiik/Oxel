//! What the GitHub Actions pages ask for, and the changes they make.

use std::path::PathBuf;

use github::{ApiError, Client, Method, actions::InputValues};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    Engine, Want,
    code::encode_path,
    patch::Pages,
    wants::{encode, encode_name},
};

/// How much of a log is kept: its end, where the errors are.
const LOG_BYTES: usize = 8 << 20;

pub const RUNS_PER_PAGE: usize = 30;

pub fn workflows(repo: &str) -> Want {
    Want::rest(format!("/repos/{repo}/actions/workflows?per_page=100"))
}

/// Which runs to list. Empty fields don't filter.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RunFilter {
    /// The workflow's file name.
    pub workflow: String,
    pub branch: String,
    pub event: String,
    /// A status or a conclusion.
    pub status: String,
    pub actor: String,
}

pub fn runs(repo: &str, filter: &RunFilter, page: u64) -> Want {
    let mut path = format!("/repos/{repo}/actions");
    if !filter.workflow.is_empty() {
        path.push_str(&format!("/workflows/{}", encode_path(&filter.workflow)));
    }
    path.push_str(&format!("/runs?per_page={RUNS_PER_PAGE}&page={page}"));
    for (name, value) in
        [("branch", &filter.branch), ("event", &filter.event), ("status", &filter.status), ("actor", &filter.actor)]
    {
        if !value.is_empty() {
            path.push_str(&format!("&{name}={}", encode(value)));
        }
    }
    Want::One(path)
}

/// A run as it is now, or one of its earlier attempts.
pub fn run(repo: &str, id: u64, attempt: Option<u64>) -> Want {
    match attempt {
        Some(n) => Want::One(format!("/repos/{repo}/actions/runs/{id}/attempts/{n}")),
        None => Want::One(format!("/repos/{repo}/actions/runs/{id}")),
    }
}

pub fn jobs(repo: &str, id: u64, attempt: Option<u64>) -> Want {
    match attempt {
        Some(n) => Want::rest(format!("/repos/{repo}/actions/runs/{id}/attempts/{n}/jobs?per_page=100")),
        None => Want::rest(format!("/repos/{repo}/actions/runs/{id}/jobs?per_page=100")),
    }
}

/// One job, for an address that doesn't say which attempt it belongs to.
pub fn job(repo: &str, id: u64) -> Want {
    Want::One(format!("/repos/{repo}/actions/jobs/{id}"))
}

/// Exists only once the job is done. Until then there is [`step_log`].
pub fn log(repo: &str, job: u64) -> Want {
    Want::Tail { path: format!("/repos/{repo}/actions/jobs/{job}/logs"), keep: LOG_BYTES }
}

/// What one step printed. It's there within seconds after the step ends, also while the job goes on.
/// `step` is the step's number, which isn't its place in the list.
pub fn step_log(repo: &str, job: u64, step: u64) -> Want {
    Want::Tail { path: format!("/repos/{repo}/actions/jobs/{job}/steps/{step}/logs"), keep: LOG_BYTES }
}

/// A job is also a check run, under the same id.
pub fn annotations(repo: &str, job: u64) -> Want {
    Want::rest(format!("/repos/{repo}/check-runs/{job}/annotations?per_page=100"))
}

pub fn artifacts(repo: &str, run: u64) -> Want {
    Want::rest(format!("/repos/{repo}/actions/runs/{run}/artifacts?per_page=100"))
}

/// The least used ones are the first that GitHub throws away, so the order is the last use.
pub fn caches(repo: &str) -> Want {
    Want::rest(format!("/repos/{repo}/actions/caches?per_page=100&sort=last_accessed_at&direction=desc"))
}

pub fn cache_usage(repo: &str) -> Want {
    Want::One(format!("/repos/{repo}/actions/cache/usage"))
}

pub fn pending_deployments(repo: &str, run: u64) -> Want {
    Want::One(format!("/repos/{repo}/actions/runs/{run}/pending_deployments"))
}

pub fn concurrency_groups(repo: &str, run: u64) -> Want {
    Want::One(format!("/repos/{repo}/actions/runs/{run}/concurrency_groups"))
}

pub fn concurrency_group(repo: &str, group: &str, ahead_of_run: u64) -> Want {
    let name = encode_name(group);
    Want::One(format!("/repos/{repo}/actions/concurrency_groups/{name}?ahead_of_run={ahead_of_run}"))
}

pub fn environments(repo: &str) -> Want {
    Want::rest(format!("/repos/{repo}/environments?per_page=100"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunChange {
    Rerun {
        run: u64,
        failed_only: bool,
        debug: bool,
    },
    /// One job, and those that depend on it.
    RerunJob {
        run: u64,
        job: u64,
        debug: bool,
    },
    Cancel {
        run: u64,
        /// Also stops jobs that insist on finishing.
        force: bool,
    },
    /// Lets the workflows of a first-time contributor run.
    Approve {
        run: u64,
    },
    Review {
        run: u64,
        environments: Vec<u64>,
        approve: bool,
        comment: String,
    },
    DeleteArtifact {
        run: u64,
        artifact: u64,
    },
    /// With its logs and artifacts, for everyone.
    DeleteRun {
        run: u64,
    },
    DeleteCache {
        cache: u64,
    },
    Start {
        workflow: String,
        branch: String,
        inputs: InputValues,
    },
    Enable {
        workflow: String,
        on: bool,
    },
    /// Asks a check's app to run it again.
    RerequestCheck {
        check_run: u64,
        sha: String,
    },
}

impl RunChange {
    pub(crate) fn apply(&self, pages: &mut Pages, repo: &str) -> store::Result<()> {
        match self {
            Self::Rerun { run, .. } | Self::RerunJob { run, .. } => pages.patch(&self::run(repo, *run, None), |doc| {
                doc["status"] = "queued".into();
                doc["conclusion"] = Value::Null;
            }),
            Self::Review { run, environments, .. } => pages.patch(&pending_deployments(repo, *run), |doc| {
                if let Some(list) = doc.as_array_mut() {
                    list.retain(|d| d["environment"]["id"].as_u64().is_none_or(|id| !environments.contains(&id)));
                }
            }),
            Self::DeleteArtifact { run, artifact } => pages.patch_under(&artifacts(repo, *run).key(), |_, doc| {
                if let Some(list) = doc["artifacts"].as_array_mut() {
                    list.retain(|a| a["id"].as_u64() != Some(*artifact));
                }
            }),
            Self::DeleteRun { run } => {
                pages.patch_under(&format!("/repos/{repo}/actions/"), |key, doc| {
                    // Only the lists. The run's own page says that it's gone once GitHub agrees.
                    if key.contains("/runs?")
                        && let Some(list) = doc["workflow_runs"].as_array_mut()
                    {
                        let before = list.len();
                        list.retain(|r| r["id"].as_u64() != Some(*run));
                        let gone = (before - list.len()) as u64;
                        if gone > 0 {
                            doc["total_count"] = doc["total_count"].as_u64().unwrap_or(0).saturating_sub(gone).into();
                        }
                    }
                })
            }
            Self::DeleteCache { cache } => pages.patch_under(&caches(repo).key(), |_, doc| {
                if let Some(list) = doc["actions_caches"].as_array_mut() {
                    list.retain(|c| c["id"].as_u64() != Some(*cache));
                }
            }),
            Self::Enable { workflow, on } => pages.patch_under(&workflows(repo).key(), |_, doc| {
                for entry in doc["workflows"].as_array_mut().into_iter().flatten() {
                    if entry["path"].as_str().is_some_and(|p| p.rsplit('/').next() == Some(workflow)) {
                        entry["state"] = if *on { "active" } else { "disabled_manually" }.into();
                    }
                }
            }),
            Self::RerequestCheck { .. } | Self::Cancel { .. } | Self::Approve { .. } | Self::Start { .. } => Ok(()),
        }
    }

    pub(crate) fn send(&self, repo: &str, client: &Client) -> Result<(), ApiError> {
        let at = format!("/repos/{repo}/actions");
        let post = |path: String, body: Option<Value>| client.write(Method::POST, &path, body.as_ref()).map(drop);
        let debug = |on: &bool| Some(json!({ "enable_debug_logging": on }));
        match self {
            Self::Rerun { run, failed_only, debug: on } => {
                let what = if *failed_only { "rerun-failed-jobs" } else { "rerun" };
                post(format!("{at}/runs/{run}/{what}"), debug(on))
            }
            Self::RerunJob { job, debug: on, .. } => post(format!("{at}/jobs/{job}/rerun"), debug(on)),
            Self::Cancel { run, force } => {
                post(format!("{at}/runs/{run}/{}", if *force { "force-cancel" } else { "cancel" }), None)
            }
            Self::Approve { run } => post(format!("{at}/runs/{run}/approve"), None),
            Self::Review { run, environments, approve, comment } => post(
                format!("{at}/runs/{run}/pending_deployments"),
                Some(json!({
                    "environment_ids": environments,
                    "state": if *approve { "approved" } else { "rejected" },
                    "comment": comment,
                })),
            ),
            Self::DeleteArtifact { artifact, .. } => {
                client.write(Method::DELETE, &format!("{at}/artifacts/{artifact}"), None).map(drop)
            }
            Self::DeleteRun { run } => client.write(Method::DELETE, &format!("{at}/runs/{run}"), None).map(drop),
            Self::DeleteCache { cache } => {
                client.write(Method::DELETE, &format!("{at}/caches/{cache}"), None).map(drop)
            }
            Self::Start { workflow, branch, inputs } => post(
                format!("{at}/workflows/{}/dispatches", encode_path(workflow)),
                Some(json!({ "ref": branch, "inputs": inputs })),
            ),
            Self::Enable { workflow, on } => {
                let what = if *on { "enable" } else { "disable" };
                client.write(Method::PUT, &format!("{at}/workflows/{}/{what}", encode_path(workflow)), None).map(drop)
            }
            Self::RerequestCheck { check_run, .. } => {
                post(format!("/repos/{repo}/check-runs/{check_run}/rerequest"), None)
            }
        }
    }

    /// Each of these would start work twice.
    pub(crate) fn repeatable(&self) -> bool {
        matches!(
            self,
            Self::Cancel { .. }
                | Self::DeleteArtifact { .. }
                | Self::DeleteRun { .. }
                | Self::DeleteCache { .. }
                | Self::Enable { .. }
                | Self::RerequestCheck { .. }
        )
    }

    /// Saved answers that are out of date once this is done.
    pub(crate) fn touches(&self, repo: &str) -> Vec<Want> {
        match self {
            Self::Rerun { run, .. }
            | Self::RerunJob { run, .. }
            | Self::Cancel { run, .. }
            | Self::Approve { run }
            | Self::Review { run, .. } => {
                vec![self::run(repo, *run, None), jobs(repo, *run, None), pending_deployments(repo, *run)]
            }
            Self::DeleteArtifact { run, .. } => vec![artifacts(repo, *run)],
            Self::Enable { .. } => vec![workflows(repo)],
            Self::DeleteCache { .. } => vec![caches(repo), cache_usage(repo)],
            // The lists are asked for again while they are on screen.
            Self::DeleteRun { .. } => vec![],
            // The new run takes a moment to appear. The list looks for it.
            Self::Start { .. } => vec![],
            Self::RerequestCheck { sha, .. } => {
                if sha.is_empty() {
                    vec![]
                } else {
                    vec![crate::wants::check_runs(repo, sha)]
                }
            }
        }
    }
}

impl Engine {
    /// Saves an artifact as a zip file. The answer comes when it's there, or why it isn't.
    pub fn download_artifact(
        &self,
        account: u64,
        repo: &str,
        artifact: u64,
        to: PathBuf,
    ) -> async_channel::Receiver<Result<PathBuf, String>> {
        let (tell, answer) = async_channel::bounded(1);
        let client = self.inner.client(account);
        let path = format!("/repos/{repo}/actions/artifacts/{artifact}/zip");
        std::thread::spawn(move || {
            let result = match client {
                Some(client) => (|| {
                    if let Some(dir) = to.parent().filter(|p| !p.as_os_str().is_empty()) {
                        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                        if crate::transfers::free_space(dir).is_some_and(|free| free < crate::transfers::SPARE) {
                            return Err("the disk is too full".into());
                        }
                    }
                    client.download(&path, &to).map_err(|e| e.to_string())?;
                    if let Err(e) = crate::transfers::quarantine(&to) {
                        let _ = std::fs::remove_file(&to);
                        return Err(e.to_string());
                    }
                    Ok(to)
                })(),
                None => Err(ApiError::SignedOut.to_string()),
            };
            let _ = tell.send_blocking(result);
        });
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_become_an_address() {
        assert_eq!(
            runs("o/r", &RunFilter::default(), 2),
            Want::One("/repos/o/r/actions/runs?per_page=30&page=2".into())
        );
        let filter = RunFilter {
            workflow: "ci.yml".into(),
            branch: "feat/a b".into(),
            status: "failure".into(),
            ..Default::default()
        };
        assert_eq!(
            runs("o/r", &filter, 1),
            Want::One(
                "/repos/o/r/actions/workflows/ci.yml/runs?per_page=30&page=1&branch=feat%2Fa+b&status=failure".into()
            )
        );
        assert_eq!(
            concurrency_group("o/r", "deploy/prod west", 9005),
            Want::One("/repos/o/r/actions/concurrency_groups/deploy%2Fprod%20west?ahead_of_run=9005".into())
        );
    }
}
