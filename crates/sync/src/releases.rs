//! Releases and tags: writing, publishing, changing and deleting them.

use std::path::PathBuf;

use github::{
    ApiError, Client, Method,
    code::Release,
    http::{FULL, Fetched},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    Created, Engine, Want,
    code::{self, encode_path},
    patch::Pages,
};

pub fn release(repo: &str, tag: &str) -> Want {
    Want::One(format!("/repos/{repo}/releases/tags/{}", encode_path(tag)))
}

/// Who reacted to a release, and how.
pub fn reactions(repo: &str, release: u64) -> Want {
    Want::rest(format!("/repos/{repo}/releases/{release}/reactions?per_page=100"))
}

/// Where a release can start a discussion.
pub fn categories(repo: &str) -> Want {
    let (owner, name) = repo.split_once('/').unwrap_or((repo, ""));
    let query = "query ReleaseCategories($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { \
                 discussionCategories(first: 50) { nodes { name } } } }";
    let variables = json!({ "owner": owner, "name": name }).to_string();
    Want::Graph { name: "ReleaseCategories".into(), query: query.into(), variables }
}

/// The names in the answer to [`categories`].
pub fn category_names(answer: &Value) -> Vec<String> {
    let nodes = answer.pointer("/repository/discussionCategories/nodes").and_then(Value::as_array);
    nodes.into_iter().flatten().filter_map(|c| c["name"].as_str().map(String::from)).collect()
}

/// A file that goes up with a release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewFile {
    pub path: PathBuf,
    pub name: String,
    /// What the page shows instead of the name.
    pub label: Option<String>,
}

/// A release as the form has it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Save {
    /// `None` makes a new one.
    pub release: Option<u64>,
    /// The tag it had before.
    pub old_tag: String,
    /// Everybody sees it already.
    pub was_public: bool,
    pub tag: String,
    /// The branch or commit for a tag that isn't there yet.
    pub target: Option<String>,
    pub name: String,
    pub body: String,
    /// Otherwise it stays a draft.
    pub publish: bool,
    pub prerelease: bool,
    pub latest: bool,
    pub discussion: Option<String>,
    pub files: Vec<NewFile>,
    /// Files of an earlier save are still on their way. The engine knows.
    #[serde(default)]
    pub waits: bool,
}

impl Save {
    /// Nobody should find a release without its files. So it stays a draft until they are up.
    pub(crate) fn waits_for_files(&self) -> bool {
        self.publish && !self.was_public && (self.waits || !self.files.is_empty())
    }

    fn is_draft(&self) -> bool {
        !self.was_public && (!self.publish || self.waits_for_files())
    }

    fn body(&self) -> Value {
        let mut body = json!({
            "tag_name": self.tag, "name": self.name, "body": self.body, "draft": self.is_draft(),
            "prerelease": self.prerelease,
        });
        if let Some(target) = &self.target {
            body["target_commitish"] = json!(target);
        }
        if !self.is_draft() {
            body["make_latest"] = json!(latest(self.latest, self.prerelease));
            if let Some(category) = &self.discussion {
                body["discussion_category_name"] = json!(category);
            }
        }
        body
    }
}

/// GitHub wants a text here. A pre-release is never the latest.
fn latest(latest: bool, prerelease: bool) -> &'static str {
    if latest && !prerelease { "true" } else { "false" }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "how", rename_all = "snake_case")]
pub enum ReleaseChange {
    Save(Box<Save>),
    /// Shows a draft to everybody.
    Publish {
        id: u64,
        tag: String,
        prerelease: bool,
        latest: bool,
        discussion: Option<String>,
    },
    Delete {
        id: u64,
        tag: String,
        with_tag: bool,
    },
    RenameFile {
        tag: String,
        file: u64,
        name: String,
    },
    DeleteFile {
        tag: String,
        file: u64,
    },
    React {
        id: u64,
        content: String,
        login: String,
        on: bool,
    },
    CreateTag {
        tag: String,
        /// A branch or a commit.
        target: String,
        /// With one it's an annotated tag.
        message: String,
    },
    DeleteTag {
        tag: String,
    },
}

/// Changes a release wherever it is shown.
fn everywhere(pages: &mut Pages, repo: &str, tag: &str, edit: impl Fn(&mut Value)) -> store::Result<()> {
    pages.patch(&code::releases(repo), |doc| {
        doc.as_array_mut().into_iter().flatten().filter(|r| r["tag_name"] == tag).for_each(&edit);
    })?;
    pages.patch(&release(repo, tag), |doc| {
        if doc.is_object() {
            edit(doc);
        }
    })
}

fn delete_tag(client: &Client, repo: &str, tag: &str) -> Result<(), ApiError> {
    match client.write(Method::DELETE, &format!("/repos/{repo}/git/refs/tags/{}", encode_path(tag)), None) {
        // GitHub says it this way when there is no such tag.
        Err(ApiError::Status { status: 422, message }) if message.contains("does not exist") => Ok(()),
        Err(ApiError::NotFound) => Ok(()),
        result => result.map(drop),
    }
}

impl ReleaseChange {
    pub(crate) fn apply(&self, pages: &mut Pages, repo: &str) -> store::Result<()> {
        let without_tag = |pages: &mut Pages, tag: &str| {
            pages.patch(&code::tags(repo), |doc| {
                if let Some(list) = doc.as_array_mut() {
                    list.retain(|t| t["name"] != tag);
                }
            })
        };
        match self {
            Self::Save(save) => {
                let edit = |release: &mut Value| {
                    release["tag_name"] = json!(save.tag);
                    release["name"] = json!(save.name);
                    release["prerelease"] = json!(save.prerelease);
                    release["draft"] = json!(save.is_draft());
                    if release["body"] != save.body {
                        release["body"] = json!(save.body);
                        // GitHub's own drawing comes with the answer.
                        release["body_html"] = Value::Null;
                    }
                };
                if save.release.is_some() {
                    return everywhere(pages, repo, &save.old_tag, edit);
                }
                pages.patch(&code::releases(repo), |doc| {
                    let Some(list) = doc.as_array_mut() else { return };
                    if !list.iter().any(|r| r["tag_name"] == *save.tag) {
                        // Without a time until GitHub gives it one.
                        let mut release = json!({ "id": 0 });
                        edit(&mut release);
                        list.insert(0, release);
                    }
                })
            }
            Self::Publish { tag, .. } => everywhere(pages, repo, tag, |release| release["draft"] = json!(false)),
            Self::Delete { id, tag, with_tag } => {
                pages.patch(&code::releases(repo), |doc| {
                    if let Some(list) = doc.as_array_mut() {
                        list.retain(|r| r["id"] != *id);
                    }
                })?;
                if *with_tag { without_tag(pages, tag) } else { Ok(()) }
            }
            Self::RenameFile { tag, file, name } => everywhere(pages, repo, tag, |release| {
                let files = release["assets"].as_array_mut().into_iter().flatten();
                files.filter(|a| a["id"] == *file).for_each(|a| a["name"] = json!(name));
            }),
            Self::DeleteFile { tag, file } => everywhere(pages, repo, tag, |release| {
                if let Some(files) = release["assets"].as_array_mut() {
                    files.retain(|a| a["id"] != *file);
                }
            }),
            Self::React { id, content, login, on } => {
                let first = reactions(repo, *id).key();
                // The user's own may be on any page of the list. A new one shows on the first.
                pages.patch_under(&first, |key, doc| {
                    let Some(list) = doc.as_array_mut() else { return };
                    list.retain(|r| r["content"] != *content || r["user"]["login"] != *login);
                    if *on && key == first {
                        list.push(json!({ "id": 0, "content": content, "user": { "login": login } }));
                    }
                })
            }
            Self::CreateTag { tag, target, .. } => pages.patch(&code::tags(repo), |doc| {
                if let Some(list) = doc.as_array_mut()
                    && !list.iter().any(|t| t["name"] == *tag)
                {
                    // Only a commit is known by now. A branch gets its commit with the answer.
                    let sha = if is_commit(target) { target.as_str() } else { "" };
                    list.insert(0, json!({ "name": tag, "commit": { "sha": sha } }));
                }
            }),
            Self::DeleteTag { tag } => without_tag(pages, tag),
        }
    }

    pub(crate) fn send(&self, repo: &str, client: &Client) -> Result<Option<Created>, ApiError> {
        let at = format!("/repos/{repo}/releases");
        // "Not found" would count as deleted, and then its tag would go.
        if let Self::Delete { id: 0, .. } | Self::Publish { id: 0, .. } | Self::React { id: 0, .. } = self {
            return Err(ApiError::Status { status: 0, message: "this release isn't on GitHub yet".into() });
        }
        match self {
            Self::Save(save) => {
                let answer = match save.release {
                    Some(id) => client.write(Method::PATCH, &format!("{at}/{id}"), Some(&save.body()))?,
                    None => client.write(Method::POST, &at, Some(&save.body()))?,
                };
                let saved: Release = serde_json::from_str(&answer)?;
                return Ok(Some(Created { number: saved.id, repo: repo.into(), is_pr: false }));
            }
            Self::Publish { id, prerelease, latest: newest, discussion, .. } => {
                let mut body = json!({ "draft": false, "make_latest": latest(*newest, *prerelease) });
                if let Some(category) = discussion {
                    body["discussion_category_name"] = json!(category);
                }
                client.write(Method::PATCH, &format!("{at}/{id}"), Some(&body))?;
            }
            Self::Delete { id, tag, with_tag } => {
                match client.write(Method::DELETE, &format!("{at}/{id}"), None) {
                    Ok(_) | Err(ApiError::NotFound) => {}
                    Err(e) => return Err(e),
                }
                if *with_tag {
                    delete_tag(client, repo, tag)?;
                }
            }
            Self::RenameFile { file, name, .. } => {
                client.write(Method::PATCH, &format!("{at}/assets/{file}"), Some(&json!({ "name": name })))?;
            }
            Self::DeleteFile { file, .. } => {
                client.write(Method::DELETE, &format!("{at}/assets/{file}"), None)?;
            }
            Self::React { id, content, on: true, .. } => {
                client.write(Method::POST, &format!("{at}/{id}/reactions"), Some(&json!({ "content": content })))?;
            }
            Self::React { id, content, login, on: false } => {
                let mut next = Some(format!("{at}/{id}/reactions?per_page=100"));
                while let Some(path) = next.take() {
                    let Fetched::New(page) = client.fetch(&path, FULL, None)? else { break };
                    let list: Vec<Value> = serde_json::from_str(&page.body)?;
                    let mine = list.iter().find(|r| r["content"] == *content && r["user"]["login"] == *login);
                    if let Some(reaction) = mine.and_then(|r| r["id"].as_u64()) {
                        client.write(Method::DELETE, &format!("{at}/{id}/reactions/{reaction}"), None)?;
                        break;
                    }
                    next = page.next;
                }
            }
            Self::CreateTag { tag, target, message } => {
                let commit: Value = client.get(&format!("/repos/{repo}/commits/{}", encode_path(target)))?;
                let mut sha = commit["sha"].clone();
                if !message.is_empty() {
                    let body = json!({ "tag": tag, "message": message, "object": sha, "type": "commit" });
                    let answer = client.write(Method::POST, &format!("/repos/{repo}/git/tags"), Some(&body))?;
                    sha = serde_json::from_str::<Value>(&answer)?["sha"].clone();
                }
                let body = json!({ "ref": format!("refs/tags/{tag}"), "sha": sha });
                client.write(Method::POST, &format!("/repos/{repo}/git/refs"), Some(&body))?;
            }
            Self::DeleteTag { tag } => delete_tag(client, repo, tag)?,
        }
        Ok(None)
    }

    /// A release that was made although its answer got lost.
    pub(crate) fn recover(&self, repo: &str, client: &Client, since: u64) -> Option<Created> {
        let Self::Save(save) = self else { return None };
        let list: Vec<Release> = client.get(&format!("/repos/{repo}/releases?per_page=10")).ok()?;
        let mut same = list.iter().filter(|r| r.tag_name == save.tag && r.name.as_deref() == Some(&save.name));
        // `created_at` is the time of the commit, except for a draft.
        let new = |r: &&Release| {
            let at = r.published_at.as_deref().unwrap_or(&r.created_at);
            crate::action::parse_iso_unix(at).is_some_and(|at| at >= since)
        };
        let found = same.find(new)?;
        Some(Created { number: found.id, repo: repo.into(), is_pr: false })
    }

    pub(crate) fn repeatable(&self) -> bool {
        match self {
            Self::Save(save) => save.release.is_some(),
            Self::CreateTag { .. } => false,
            _ => true,
        }
    }

    pub(crate) fn fine_if_gone(&self) -> bool {
        matches!(self, Self::Delete { .. } | Self::DeleteFile { .. } | Self::DeleteTag { .. })
    }

    pub(crate) fn touches(&self, repo: &str) -> Vec<Want> {
        match self {
            Self::Save(save) => {
                vec![code::releases(repo), release(repo, &save.old_tag), release(repo, &save.tag), code::tags(repo)]
            }
            Self::Publish { tag, .. } => vec![code::releases(repo), release(repo, tag), code::tags(repo)],
            Self::Delete { with_tag: false, .. } => vec![code::releases(repo)],
            Self::Delete { .. } => vec![code::releases(repo), code::tags(repo)],
            Self::RenameFile { tag, .. } | Self::DeleteFile { tag, .. } => {
                vec![code::releases(repo), release(repo, tag)]
            }
            Self::React { id, .. } => vec![reactions(repo, *id)],
            Self::CreateTag { .. } | Self::DeleteTag { .. } => vec![code::tags(repo), code::releases(repo)],
        }
    }
}

fn is_commit(target: &str) -> bool {
    target.len() == 40 && target.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The next tags after the newest version among `tags`: a fix, a new feature, a big change.
pub fn next_tags<'a>(tags: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let read = |tag: &'a str| {
        let start = tag.find(|c: char| c.is_ascii_digit())?;
        let (before, rest) = tag.split_at(start);
        let (numbers, preview) = rest.split_once('-').map_or((rest, false), |(n, _)| (n, true));
        let mut parts = numbers.split('.').map(|n| n.parse::<u64>().ok());
        let numbers = (parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some((numbers, !preview, before))
    };
    let Some(((major, minor, patch), done, before)) = tags.into_iter().filter_map(read).max() else {
        return vec!["v1.0.0".into(), "v0.1.0".into()];
    };
    let mut next = vec![
        format!("{before}{major}.{minor}.{}", patch + 1),
        format!("{before}{major}.{}.0", minor + 1),
        format!("{before}{}.0.0", major + 1),
    ];
    if !done {
        // After `v1.5.0-rc.1` comes `v1.5.0`.
        next.insert(0, format!("{before}{major}.{minor}.{patch}"));
    }
    next
}

/// Whether git takes this as the name of a tag.
pub fn is_tag_name(tag: &str) -> bool {
    let bad = |c: char| c.is_whitespace() || c.is_control() || "~^:?*[\\".contains(c);
    let part = |p: &str| !p.is_empty() && !p.starts_with('.') && !p.ends_with(".lock");
    !tag.contains(bad)
        && !tag.contains("..")
        && !tag.contains("@{")
        && !tag.starts_with('-')
        && !tag.ends_with('.')
        && tag.split('/').all(part)
}

/// What GitHub writes about the changes since another tag.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Notes {
    pub name: String,
    pub body: String,
}

impl Engine {
    /// Asks GitHub to write the notes. `since` is the tag before, or GitHub picks one.
    pub fn generate_notes(
        &self,
        account: u64,
        repo: &str,
        tag: &str,
        target: Option<&str>,
        since: Option<&str>,
    ) -> async_channel::Receiver<Result<Notes, String>> {
        let (tell, answer) = async_channel::bounded(1);
        let mut body = json!({ "tag_name": tag });
        for (key, value) in [("target_commitish", target), ("previous_tag_name", since)] {
            if let Some(value) = value {
                body[key] = json!(value);
            }
        }
        let path = format!("/repos/{repo}/releases/generate-notes");
        self.spawn(move |inner| {
            let ask = || -> Result<Notes, ApiError> {
                let client = inner.client(account).ok_or(ApiError::SignedOut)?;
                Ok(serde_json::from_str(&client.write(Method::POST, &path, Some(&body))?)?)
            };
            let _ = tell.send_blocking(ask().map_err(|e| e.to_string()));
        });
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_the_next_version() {
        assert_eq!(next_tags(["v1.4.0", "v1.10.2", "v1.9.9"]), ["v1.10.3", "v1.11.0", "v2.0.0"]);
        assert_eq!(next_tags(["v1.4.0", "v1.5.0-rc.1"])[0], "v1.5.0");
        assert_eq!(next_tags(["v1.5.0", "v1.5.0-rc.1"])[0], "v1.5.1", "it is out already");
        assert_eq!(next_tags(["cli-0.3.1", "nightly", "2024"])[0], "cli-0.3.2");
        assert_eq!(next_tags(["nightly"])[0], "v1.0.0");
    }

    #[test]
    fn names_git_takes() {
        for good in ["v1.0.0", "cli/v2", "größe"] {
            assert!(is_tag_name(good), "{good}");
        }
        for bad in ["", "a b", "-x", "a..b", "a/", "/a", ".a", "a.", "a.lock", "a:b", "a@{b"] {
            assert!(!is_tag_name(bad), "{bad}");
        }
    }

    #[test]
    fn a_release_waits_for_its_files() {
        let file = NewFile { path: "/a".into(), name: "a".into(), label: None };
        let mut save = Save { tag: "v1".into(), publish: true, latest: true, ..Save::default() };
        assert_eq!((save.body()["draft"].as_bool(), save.body()["make_latest"].as_str()), (Some(false), Some("true")));
        save.files.push(file);
        assert_eq!((save.body()["draft"].as_bool(), save.body()["make_latest"].as_str()), (Some(true), None));
        save.was_public = true;
        assert_eq!(save.body()["draft"], false, "nobody hides what is public");
    }
}
