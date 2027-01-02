//! Secrets, variables and environments, for the workflows of a repository.
//!
//! None of this goes through the outbox. A secret may not lie on the disk, not even until the
//! connection is back, so it is sealed here and sent at once, or not at all. The rest follows the
//! same way, because who may deploy counts when GitHub has it, and not before.

use std::fmt;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use crypto_box::aead::OsRng;
use github::{
    ApiError, Client, Method,
    automation::{BranchPolicy, Environment, PublicKey, Reviewer},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use store::Store;
use zeroize::Zeroizing;

use crate::{Engine, Want, hooks::HookChange, wants::encode_name};

/// A value that mustn't be seen: it is wiped from memory afterwards, and never printed.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Hidden(Zeroizing<String>);

impl Hidden {
    pub fn new(value: impl Into<String>) -> Self {
        Self(Zeroizing::new(value.into()))
    }

    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Hidden {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Hidden")
    }
}

/// Whose secrets and variables: GitHub keeps them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum User {
    Actions,
    Dependabot,
    Codespaces,
    Agents,
}

impl User {
    pub const ALL: [Self; 4] = [Self::Actions, Self::Dependabot, Self::Codespaces, Self::Agents];

    fn path(self) -> &'static str {
        match self {
            Self::Actions => "actions",
            Self::Dependabot => "dependabot",
            Self::Codespaces => "codespaces",
            Self::Agents => "agents",
        }
    }

    pub fn has_variables(self) -> bool {
        matches!(self, Self::Actions | Self::Agents)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Secret,
    Variable,
}

impl Kind {
    /// The part of an address, and the name of the list in the answer.
    fn path(self) -> &'static str {
        match self {
            Self::Secret => "secrets",
            Self::Variable => "variables",
        }
    }
}

/// Where secrets and variables are kept. Organizations have the same addresses under another start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place(String);

impl Place {
    pub fn repo(repo: &str, user: User) -> Self {
        Self(format!("/repos/{repo}/{}", user.path()))
    }

    pub fn environment(repo: &str, name: &str) -> Self {
        Self(environment_path(repo, name))
    }

    pub fn list(&self, kind: Kind) -> Want {
        // GitHub gives at most 30 variables at once.
        let most = if kind == Kind::Secret { 100 } else { 30 };
        Want::rest(format!("{}/{}?per_page={most}", self.0, kind.path()))
    }

    /// Those of the organization that reach this repository.
    pub fn from_org(&self, kind: Kind) -> Want {
        let most = if kind == Kind::Secret { 100 } else { 30 };
        Want::rest(format!("{}/organization-{}?per_page={most}", self.0, kind.path()))
    }

    fn one(&self, kind: Kind, name: &str) -> String {
        format!("{}/{}/{name}", self.0, kind.path())
    }
}

fn environment_path(repo: &str, name: &str) -> String {
    // Here a space is `%20`. A real plus is `%2B` already.
    format!("/repos/{repo}/environments/{}", encode_name(name))
}

pub fn environments(repo: &str) -> Want {
    Want::rest(format!("/repos/{repo}/environments?per_page=100"))
}

/// Branches and tags that may deploy, for an environment that has a list of its own.
pub fn patterns(repo: &str, environment: &str) -> Want {
    Want::rest(format!("{}/deployment-branch-policies?per_page=100", environment_path(repo, environment)))
}

const WORKFLOWS: &str = "query WorkflowTexts($owner: String!, $name: String!) { repository(owner: $owner, name: $name) \
                         { object(expression: \"HEAD:.github/workflows\") { ... on Tree { entries { name \
                         object { ... on Blob { text isTruncated } } } } } } }";

/// The text of every workflow in the default branch.
pub fn workflows(repo: &str) -> Want {
    let (owner, name) = repo.split_once('/').unwrap_or((repo, ""));
    let variables = json!({ "owner": owner, "name": name }).to_string();
    Want::Graph { name: "WorkflowTexts".into(), query: WORKFLOWS.into(), variables }
}

/// Name and text of each workflow in the answer to [`workflows`]. `None` if one of them is missing,
/// because then nobody can say what isn't used.
pub fn workflow_texts(answer: &Value) -> Option<Vec<(String, String)>> {
    let folder = &answer["repository"]["object"];
    if folder.is_null() {
        return answer["repository"].is_object().then(Vec::new);
    }
    let files = folder["entries"].as_array()?.iter().filter(|file| {
        let name = file["name"].as_str().unwrap_or_default();
        name.ends_with(".yml") || name.ends_with(".yaml")
    });
    files
        .map(|file| {
            let whole = file["object"]["isTruncated"] != true;
            Some((file["name"].as_str()?.to_string(), file["object"]["text"].as_str().filter(|_| whole)?.to_string()))
        })
        .collect()
}

/// Whether a workflow names this secret or variable, as `secrets.NAME` or `secrets['NAME']`.
pub fn names(text: &str, kind: Kind, name: &str) -> bool {
    let context = if kind == Kind::Secret { "secrets" } else { "vars" };
    let (text, name) = (text.to_ascii_lowercase(), name.to_ascii_lowercase());
    let part = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    text.match_indices(context).any(|(at, _)| {
        if text[..at].ends_with(|c| part(c) || c == '.') {
            return false;
        }
        let rest = text[at + context.len()..].trim_start();
        if let Some(rest) = rest.strip_prefix('.') {
            return rest.trim_start().strip_prefix(&name).is_some_and(|after| !after.starts_with(part));
        }
        let Some(rest) = rest.strip_prefix('[') else { return false };
        let rest = rest.trim_start().trim_start_matches(['\'', '"']);
        rest.strip_prefix(&name).is_some_and(|after| after.starts_with(['\'', '"']))
    })
}

/// Whether a workflow hands on every secret or variable without naming it.
pub fn takes_all(text: &str, kind: Kind) -> bool {
    let flat: String = text.to_ascii_lowercase().split_whitespace().collect();
    match kind {
        Kind::Secret => {
            flat.contains("secrets:inherit") || flat.contains("tojson(secrets)") || flat.contains("secrets[matrix")
        }
        Kind::Variable => flat.contains("tojson(vars)") || flat.contains("vars[matrix"),
    }
}

/// What GitHub would refuse about a name, in words.
pub fn name_trouble(name: &str) -> Option<&'static str> {
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        Some("A name can't start with a digit.")
    } else if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        Some("Only letters, digits and _ are allowed.")
    } else if name.to_ascii_uppercase().starts_with("GITHUB_") {
        Some("Names that start with GITHUB_ belong to GitHub.")
    } else {
        None
    }
}

/// What a `.env` file holds.
#[derive(Debug, Default, PartialEq)]
pub struct EnvFile {
    /// Each name once. As in a shell, the last line counts.
    pub entries: Vec<(String, Hidden)>,
    /// Numbers of the lines that make no sense. Not their text, which may be half a secret.
    pub skipped: Vec<usize>,
}

pub fn read_env(text: &str) -> EnvFile {
    let mut file = EnvFile::default();
    let mut lines = text.lines().enumerate();
    while let Some((i, line)) = lines.next() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((name, value)) = line.split_once('=') else {
            file.skipped.push(i + 1);
            continue;
        };
        let (name, value) = (name.trim(), value.trim_start());
        let value = match value.chars().next().filter(|c| matches!(c, '"' | '\'')) {
            Some(quote) => {
                // A key goes over several lines.
                let mut whole = Zeroizing::new(value[1..].to_string());
                loop {
                    if let Some(end) = closing(&whole, quote) {
                        whole.truncate(end);
                        break Some(if quote == '"' { unescape(&whole) } else { Hidden(whole) });
                    }
                    let Some((_, more)) = lines.next() else { break None };
                    whole.push('\n');
                    whole.push_str(more);
                }
            }
            None => Some(Hidden::new(value.split(" #").next().unwrap_or_default().trim_end())),
        };
        match value.filter(|_| !name.is_empty() && name_trouble(name).is_none()) {
            Some(value) => {
                let name = name.to_ascii_uppercase();
                file.entries.retain(|(old, _)| *old != name);
                file.entries.push((name, value));
            }
            None => file.skipped.push(i + 1),
        }
    }
    file
}

/// Where a quoted value ends. In double quotes a backslash protects the next character.
fn closing(text: &str, quote: char) -> Option<usize> {
    let mut chars = text.char_indices();
    while let Some((i, c)) = chars.next() {
        if c == quote {
            return Some(i);
        }
        if c == '\\' && quote == '"' {
            chars.next();
        }
    }
    None
}

fn unescape(text: &str) -> Hidden {
    // Never longer than before, so that no copy stays behind when it grows.
    let mut out = Zeroizing::new(String::with_capacity(text.len()));
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (c, if c == '\\' { chars.next() } else { None }) {
            ('\\', Some('n')) => out.push('\n'),
            ('\\', Some('r')) => out.push('\r'),
            ('\\', Some('t')) => out.push('\t'),
            ('\\', Some(c @ ('"' | '\\' | '$'))) => out.push(c),
            ('\\', Some(other)) => out.extend(['\\', other]),
            (c, _) => out.push(c),
        }
    }
    Hidden(out)
}

/// How saving several went. Values are never part of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Saved {
    pub done: Vec<String>,
    /// Names with GitHub's reason.
    pub failed: Vec<(String, String)>,
}

/// Who and what may deploy to an environment. GitHub takes all of it at once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    /// In minutes.
    pub wait: u64,
    pub prevent_self_review: bool,
    /// "User" or "Team", with the id.
    pub reviewers: Vec<(String, u64)>,
    /// `None` lets every branch and tag deploy.
    pub branches: Option<Branches>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Branches {
    Protected,
    Listed,
}

impl Rules {
    pub const LONGEST_WAIT: u64 = 43_200;
    pub const MOST_REVIEWERS: usize = 6;

    pub fn of(environment: &Environment) -> Self {
        let id = |r: &Reviewer| (r.kind.clone(), r.reviewer.id);
        Self {
            wait: environment.wait(),
            prevent_self_review: environment.prevents_self_review(),
            reviewers: environment.reviewers().iter().map(id).collect(),
            branches: environment.deployment_branch_policy.as_ref().map(|policy| match policy {
                BranchPolicy { protected_branches: true, .. } => Branches::Protected,
                _ => Branches::Listed,
            }),
        }
    }

    fn body(&self) -> Value {
        let reviewers: Vec<_> = self.reviewers.iter().map(|(kind, id)| json!({ "type": kind, "id": id })).collect();
        let branches = self.branches.map(|b| {
            json!({ "protected_branches": b == Branches::Protected, "custom_branch_policies": b == Branches::Listed })
        });
        json!({
            "wait_timer": self.wait,
            "prevent_self_review": self.prevent_self_review,
            "reviewers": reviewers,
            "deployment_branch_policy": branches,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Drop {
        place: Place,
        kind: Kind,
        name: String,
    },
    /// Makes an environment, or replaces its rules, which were `before`.
    Environment {
        repo: String,
        name: String,
        before: Option<Rules>,
        rules: Rules,
    },
    DropEnvironment {
        repo: String,
        name: String,
    },
    /// Lets branches or tags deploy whose name fits.
    Pattern {
        repo: String,
        environment: String,
        name: String,
        tag: bool,
    },
    DropPattern {
        repo: String,
        environment: String,
        id: u64,
    },
    /// Webhooks and deploy keys.
    Hook {
        repo: String,
        change: HookChange,
    },
}

impl Change {
    /// The id of an environment or webhook that was made.
    fn send(&self, client: &Client) -> Result<Option<u64>, ApiError> {
        let (method, path, body) = match self {
            Self::Drop { place, kind, name } => (Method::DELETE, place.one(*kind, name), None),
            Self::Environment { repo, name, before, rules } => {
                // GitHub takes the new rules without asking, and the old ones would be lost.
                let now = match client.get::<Environment>(&environment_path(repo, name)) {
                    Err(ApiError::NotFound) => None,
                    other => Some(Rules::of(&other?)),
                };
                if now != *before {
                    let why = match (before, &now) {
                        (None, _) => "there already is an environment with this name",
                        (_, None) => "somebody deleted this environment meanwhile",
                        _ => "somebody changed these rules meanwhile, so nothing was saved",
                    };
                    return Err(ApiError::Status { status: 0, message: why.into() });
                }
                let answer = client.write(Method::PUT, &environment_path(repo, name), Some(&rules.body()))?;
                return Ok(serde_json::from_str::<Environment>(&answer).ok().map(|e| e.id).filter(|id| *id > 0));
            }
            Self::DropEnvironment { repo, name } => (Method::DELETE, environment_path(repo, name), None),
            Self::Pattern { repo, environment, name, tag } => {
                let body = json!({ "name": name, "type": if *tag { "tag" } else { "branch" } });
                let path = format!("{}/deployment-branch-policies", environment_path(repo, environment));
                (Method::POST, path, Some(body))
            }
            Self::DropPattern { repo, environment, id } => {
                let path = format!("{}/deployment-branch-policies/{id}", environment_path(repo, environment));
                (Method::DELETE, path, None)
            }
            Self::Hook { repo, change } => return change.send(client, repo),
        };
        client.write(method, &path, body.as_ref()).map(|_| None)
    }

    /// The lists that show it.
    pub fn touches(&self) -> Vec<Want> {
        match self {
            Self::Drop { place, kind, .. } => vec![place.list(*kind)],
            Self::Environment { repo, .. } | Self::DropEnvironment { repo, .. } => vec![environments(repo)],
            Self::Pattern { repo, environment, .. } | Self::DropPattern { repo, environment, .. } => {
                vec![patterns(repo, environment)]
            }
            Self::Hook { repo, change } => change.touches(repo),
        }
    }
}

/// Encrypts a value so that only GitHub can read it: a sealed box, as libsodium makes it.
pub(crate) fn seal(value: &Hidden, key: &PublicKey) -> Result<String, ApiError> {
    let bad = |message: &str| ApiError::Status { status: 0, message: message.into() };
    let bytes = STANDARD.decode(&key.key).ok().and_then(|bytes| <[u8; 32]>::try_from(bytes).ok());
    let public = crypto_box::PublicKey::from(bytes.ok_or_else(|| bad("GitHub's public key makes no sense"))?);
    let sealed = public.seal(&mut OsRng, value.reveal().as_bytes());
    Ok(STANDARD.encode(sealed.map_err(|_| bad("the value could not be encrypted, so nothing was sent"))?))
}

fn put_secret(client: &Client, place: &Place, name: &str, value: &Hidden, key: &PublicKey) -> Result<(), ApiError> {
    let body = json!({ "encrypted_value": seal(value, key)?, "key_id": key.key_id });
    client.write(Method::PUT, &place.one(Kind::Secret, name), Some(&body)).map(drop)
}

fn put_variable(client: &Client, place: &Place, name: &str, value: &Hidden) -> Result<(), ApiError> {
    let change = json!({ "value": value.reveal() });
    match client.write(Method::PATCH, &place.one(Kind::Variable, name), Some(&change)) {
        Err(ApiError::NotFound) => {
            let new = json!({ "name": name, "value": value.reveal() });
            client.write(Method::POST, &format!("{}/variables", place.0), Some(&new)).map(drop)
        }
        other => other.map(drop),
    }
}

/// Whether the next one would fail in the same way.
fn ends_it(error: &ApiError) -> bool {
    use ApiError as E;
    matches!(error, E::Offline(_) | E::SignedOut | E::RateLimited { .. } | E::ReadOnly | E::Session(_))
}

fn save_all(client: &Client, place: &Place, kind: Kind, values: &[(String, Hidden)]) -> Saved {
    let mut saved = Saved::default();
    let key = match kind {
        Kind::Secret => client.get::<PublicKey>(&format!("{}/secrets/public-key", place.0)).map(Some),
        Kind::Variable => Ok(None),
    };
    let key = match key {
        Ok(key) => key,
        Err(e) => {
            saved.failed = values.iter().map(|(name, _)| (name.clone(), e.to_string())).collect();
            return saved;
        }
    };
    let mut ended: Option<String> = None;
    for (name, value) in values {
        if let Some(why) = &ended {
            saved.failed.push((name.clone(), why.clone()));
            continue;
        }
        let result = match &key {
            Some(key) => put_secret(client, place, name, value, key),
            None => put_variable(client, place, name, value),
        };
        match result {
            Ok(()) => saved.done.push(name.clone()),
            Err(e) => {
                ended = ends_it(&e).then(|| e.to_string());
                saved.failed.push((name.clone(), e.to_string()));
            }
        }
    }
    saved
}

impl Engine {
    /// Saves secrets or variables now, or not at all. The values are gone afterwards.
    pub fn save_values(
        &self,
        account: u64,
        place: Place,
        kind: Kind,
        values: Vec<(String, Hidden)>,
    ) -> async_channel::Receiver<Saved> {
        let (tx, rx) = async_channel::bounded(1);
        self.spawn(move |inner| {
            let saved = match inner.client(account) {
                Some(client) => save_all(&client, &place, kind, &values),
                None => {
                    let why = ApiError::SignedOut.to_string();
                    Saved { done: vec![], failed: values.iter().map(|(n, _)| (n.clone(), why.clone())).collect() }
                }
            };
            drop(values);
            let _ = tx.try_send(saved);
        });
        rx
    }

    /// Does it now, once. Holds the id of an environment that was made, or why it didn't work.
    pub fn automate(&self, account: u64, change: Change) -> async_channel::Receiver<Result<Option<u64>, String>> {
        let (tx, rx) = async_channel::bounded(1);
        self.spawn(move |inner| {
            let client = inner.client(account).ok_or(ApiError::SignedOut);
            let _ = tx.try_send(client.and_then(|client| change.send(&client)).map_err(|e| e.to_string()));
        });
        rx
    }
}

/// A list inside an answer, put together from all its pages. `None` until the first one is here.
pub fn saved<T: DeserializeOwned>(store: &Store, account: u64, want: &Want, field: &str) -> Option<Vec<T>> {
    let key = want.key();
    let mut page = store.page(account, &key).ok()??;
    let mut all = vec![];
    for n in 2.. {
        let mut doc: Value = serde_json::from_str(&page.body).ok()?;
        all.extend(serde_json::from_value::<Vec<T>>(doc[field].take()).ok()?);
        if page.next.is_none() {
            break;
        }
        match store.page(account, &format!("{key}#{n}")) {
            Ok(Some(more)) => page = more,
            _ => break,
        }
    }
    Some(all)
}

#[cfg(test)]
mod tests {
    use crypto_box::SecretKey;

    use super::*;

    fn entries(text: &str) -> Vec<(String, String)> {
        read_env(text).entries.into_iter().map(|(name, value)| (name, value.reveal().to_string())).collect()
    }

    #[test]
    fn what_is_sealed_opens_only_with_the_other_half() {
        let ours = SecretKey::generate(&mut OsRng);
        let key = PublicKey { key_id: "1".into(), key: STANDARD.encode(ours.public_key().as_bytes()) };
        let value = Hidden::new("correct horse\nbattery ☂");
        let sealed = seal(&value, &key).unwrap();
        assert_ne!(sealed, seal(&value, &key).unwrap(), "each box has its own key");
        let bytes = STANDARD.decode(&sealed).unwrap();
        assert_eq!(ours.unseal(&bytes).unwrap(), value.reveal().as_bytes());
        assert!(SecretKey::generate(&mut OsRng).unseal(&bytes).is_err());
        assert!(seal(&value, &PublicKey { key: "bm8=".into(), ..key }).is_err());
    }

    #[test]
    fn a_box_from_libsodium_opens() {
        // Made with libsodium itself (`crypto_box_seal`), for the secret key 07…07.
        let ours = SecretKey::from([7; 32]);
        assert_eq!(STANDARD.encode(ours.public_key().as_bytes()), "E75P6uryBMf9M1j8nAByGIHRdCeBKCJ+xnTzf3/pe20=");
        let made = "ttnTGvdPSmhzCRqYewhxgmpEpEeMgp4UAZQyPV/rSlGttL4lotjo1577Bs1d2sLdRx4o+gEQJ5I8G1z/f5WPupQ=";
        assert_eq!(ours.unseal(&STANDARD.decode(made).unwrap()).unwrap(), b"made by libsodium");
    }

    #[test]
    fn a_hidden_value_is_never_printed() {
        let value = Hidden::new("hunter2");
        let file = EnvFile { entries: vec![("A".into(), value)], skipped: vec![] };
        assert!(!format!("{file:?}").contains("hunter2"));
        assert!(!format!("{file:#?}").contains("hunter2"));
    }

    #[test]
    fn env_files_are_read_like_a_shell_would() {
        let text = "# note\nexport API=abc # why\n\nurl = \"a\\nb \\\"c\\\"\"\nRAW='a\\nb #1'\nbroken\n1A=x\nAPI=last\nHASH=a#b\nEMPTY=\n";
        let all = entries(text);
        let get = |name: &str| all.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
        assert_eq!((get("API"), get("URL"), get("RAW")), (Some("last"), Some("a\nb \"c\""), Some("a\\nb #1")));
        assert_eq!((get("HASH"), get("EMPTY"), all.len()), (Some("a#b"), Some(""), 5));
        assert_eq!(read_env(text).skipped, [6, 7]);
        assert_eq!(
            entries("KEY=\"-----BEGIN\nabc\n-----END\"\nB=2"),
            [("KEY".to_string(), "-----BEGIN\nabc\n-----END".to_string()), ("B".into(), "2".into())]
        );
        let open = read_env("A=1\nKEY=\"never closed\nB=2");
        assert_eq!((open.entries.len(), open.skipped), (1, vec![2]));
    }

    #[test]
    fn names_are_checked_before_github_refuses() {
        assert_eq!((name_trouble("NPM_TOKEN"), name_trouble("_a1")), (None, None));
        assert!(["1A", "A-B", "GITHUB_X", "github_x", "Ä"].iter().all(|name| name_trouble(name).is_some()));
    }

    #[test]
    fn a_workflow_names_what_it_uses() {
        let text = "env: ${{ secrets.NPM_TOKEN }} ${{ vars['Region'] }} ${{ mysecrets.OTHER }} ${{ secrets.DEPLOY-X }}";
        let secret = |name| names(text, Kind::Secret, name);
        assert!(secret("npm_token") && names(text, Kind::Variable, "REGION"));
        assert!(!secret("NPM") && !secret("OTHER") && !secret("DEPLOY") && !secret("REGION"));
        assert!(takes_all("secrets:  inherit", Kind::Secret) && !takes_all(text, Kind::Secret));
    }

    #[test]
    fn a_workflow_that_did_not_come_whole_leaves_it_open() {
        let answer = |cut: bool| {
            let file = json!({ "name": "ci.yml", "object": { "text": "a", "isTruncated": cut } });
            json!({ "repository": { "object": { "entries": [file, { "name": "README.md", "object": {} }] } } })
        };
        assert_eq!(workflow_texts(&answer(false)), Some(vec![("ci.yml".into(), "a".into())]));
        assert_eq!(workflow_texts(&answer(true)), None);
        assert_eq!(workflow_texts(&json!({ "repository": { "object": null } })), Some(vec![]));
        assert_eq!(workflow_texts(&json!({ "repository": null })), None);
    }

    #[test]
    fn addresses_of_environments_are_encoded() {
        let place = Place::environment("a/b", "qa west/1+1");
        let start = "/repos/a/b/environments/qa%20west%2F1%2B1";
        assert_eq!(place.list(Kind::Variable).key(), format!("{start}/variables?per_page=30"));
        assert_eq!(place.one(Kind::Secret, "A"), format!("{start}/secrets/A"));
    }
}
