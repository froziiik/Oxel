//! Wikis. GitHub has no API for them, but each is a small git repository: a clone of it without
//! files answers what the pages ask, also offline.

mod links;
mod write;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

use git::{GitError, Login, Wiki};
use github::{ApiError, Client};
use serde::{Deserialize, Serialize};

pub use self::links::{Format, file_name, find, format, is_special, near, slug, title};
pub use self::write::{LARGEST_PICTURE, Old, Picture, WikiChange, is_conflict, is_free};
use crate::{Inner, Want, inbox::local};

/// The newest changes that a history shows.
const CHANGES: usize = 300;
/// Longer texts are no pages that somebody wrote.
const LONGEST: usize = 2 << 20;

/// What a view wants to know about a wiki.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    /// An [`Index`]. The only one that asks GitHub for news.
    Index,
    /// A [`Text`], now or in a commit.
    Page { path: String, rev: Option<String> },
    /// The [`Version`]s of a file, or of the whole wiki.
    History { path: Option<String> },
    /// What changed between two commits, as git writes it. Since the one before if `from` is `None`.
    Changes { from: Option<String>, to: String, path: Option<String> },
}

impl Ask {
    pub(crate) fn key(&self, repo: &str) -> String {
        let or_all = |path: &Option<String>| path.clone().unwrap_or_default();
        let key = match self {
            Self::Index => format!("wiki:{repo}"),
            Self::Page { path, rev: None } => format!("wiki:{repo}:page:{path}"),
            Self::Page { path, rev: Some(rev) } => format!("wiki:{repo}:page@{rev}:{path}"),
            Self::History { path } => format!("wiki:{repo}:history:{}", or_all(path)),
            Self::Changes { from, to, path } => {
                format!("wiki:{repo}:changes:{}...{to}:{}", from.as_deref().unwrap_or_default(), or_all(path))
            }
        };
        // The store takes what follows a `#` for the number of a further answer.
        key.replace('#', "%23")
    }
}

fn want(repo: &str, ask: Ask) -> Want {
    Want::Wiki { repo: repo.into(), ask }
}

pub fn index(repo: &str) -> Want {
    want(repo, Ask::Index)
}

pub fn page(repo: &str, path: &str, rev: Option<&str>) -> Want {
    want(repo, Ask::Page { path: path.into(), rev: rev.map(Into::into) })
}

pub fn history(repo: &str, path: Option<&str>) -> Want {
    want(repo, Ask::History { path: path.map(Into::into) })
}

pub fn changes(repo: &str, from: Option<&str>, to: &str, path: Option<&str>) -> Want {
    let own = |s: Option<&str>| s.map(Into::into);
    want(repo, Ask::Changes { from: own(from), to: to.into(), path: own(path) })
}

/// What is in a wiki.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Index {
    /// The newest commit. Empty if nobody wrote a page yet.
    pub head: String,
    /// The files that are pages, `_Sidebar` and the like included.
    pub pages: Vec<String>,
    /// All other files, such as pictures.
    pub files: Vec<String>,
}

impl Index {
    pub fn is_empty(&self) -> bool {
        self.head.is_empty()
    }

    /// The page an address means. Without a name the first one: `Home`, or whatever there is.
    pub fn find(&self, name: &str) -> Option<&str> {
        if !name.is_empty() {
            return find(&self.pages, name);
        }
        find(&self.pages, "Home").or_else(|| self.listed().next())
    }

    /// The pages for the list, without those that only surround others.
    pub fn listed(&self) -> impl Iterator<Item = &str> {
        self.pages.iter().map(String::as_str).filter(|path| !is_special(path))
    }
}

/// One change of a wiki.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub sha: String,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub message: String,
}

impl Version {
    /// The login, if GitHub gave the person an address that hides the real one.
    pub fn login(&self) -> Option<&str> {
        let name = self.email.strip_suffix("@users.noreply.github.com")?;
        Some(name.split_once('+').map_or(name, |(_, login)| login)).filter(|login| !login.is_empty())
    }
}

/// A page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Text {
    /// The newest commit of the wiki when this was read.
    pub head: String,
    pub path: String,
    /// Which content this is, for git.
    pub blob: String,
    pub text: String,
    /// GitHub's HTML. Missing for a moment, offline, and for other formats than Markdown.
    pub html: Option<String>,
    /// The last change of this page.
    pub last: Option<Version>,
}

/// Where the pages of a wiki are on github.com, without a slash at the end.
pub fn address(repo: &str) -> String {
    format!("https://github.com/{repo}/wiki")
}

/// The repository and the file, if this is the address of a picture in a wiki.
fn picture(url: &str) -> Option<(String, String)> {
    let url = url.split(['?', '#']).next()?;
    let (repo, path) = match url.strip_prefix("https://raw.githubusercontent.com/wiki/") {
        Some(rest) => {
            let (owner, rest) = rest.split_once('/')?;
            let (name, path) = rest.split_once('/')?;
            (format!("{owner}/{name}"), path)
        }
        None => {
            let (repo, path) = url.strip_prefix("https://github.com/")?.split_once("/wiki/")?;
            (repo.into(), path)
        }
    };
    let ending = path.rsplit_once('.')?.1.to_lowercase();
    let known = ["png", "jpg", "jpeg", "gif", "svg", "webp"].contains(&&*ending);
    (known && is_repo(&repo)).then(|| (repo, links::percent_decode(path)))
}

/// Whether this is safe as the name of a folder, and of a repository on GitHub.
fn is_repo(repo: &str) -> bool {
    let plain = |s: &str| {
        !s.is_empty() && s != "." && s != ".." && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    repo.split_once('/').is_some_and(|(owner, name)| plain(owner) && plain(name))
}

/// Makes the addresses in GitHub's HTML whole, which are written from the page's place. A file that
/// is a page gets the page's address.
fn whole_addresses(html: &str, base: &str, pages: &[String]) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = [" href=\"", " src=\""].iter().filter_map(|name| Some(rest.find(name)? + name.len())).min() {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let address = &rest[..rest.find('"').unwrap_or(rest.len())];
        let first = address.split(['/', '?', '#']).next().unwrap_or_default();
        if !address.is_empty() && !address.starts_with(['/', '#']) && !first.contains(':') {
            out.push_str(base);
            out.push('/');
            let name = address.find('#').unwrap_or(address.len());
            match find(pages, address[..name].trim_start_matches("./")) {
                Some(page) => {
                    out.push_str(&links::encoded(slug(page)));
                    rest = &rest[name..];
                }
                None => rest = rest.strip_prefix("./").unwrap_or(rest),
            }
        }
    }
    out + rest
}

/// One clone at a time per wiki.
#[derive(Default)]
pub(crate) struct Clones(Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>);

impl Clones {
    fn of(&self, dir: &std::path::Path) -> Arc<Mutex<()>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).entry(dir.into()).or_default().clone()
    }
}

impl Inner {
    fn wikis_dir(&self, account: u64) -> PathBuf {
        self.config.home.join("wikis").join(account.to_string())
    }

    pub(crate) fn forget_wikis(&self, account: u64) {
        let _ = std::fs::remove_dir_all(self.wikis_dir(account));
    }

    /// Does something with the clone of a wiki.
    fn in_wiki<T>(&self, account: u64, repo: &str, run: impl FnMut(&Wiki) -> git::Result<T>) -> Result<T, ApiError> {
        self.with_wiki(account, repo, false, run)
    }

    /// The same for what moves the branch.
    fn in_wiki_alone<T>(
        &self,
        account: u64,
        repo: &str,
        run: impl FnMut(&Wiki) -> git::Result<T>,
    ) -> Result<T, ApiError> {
        self.with_wiki(account, repo, true, run)
    }

    /// Signs in once more if GitHub doesn't take the token.
    fn with_wiki<T>(
        &self,
        account: u64,
        repo: &str,
        alone: bool,
        mut run: impl FnMut(&Wiki) -> git::Result<T>,
    ) -> Result<T, ApiError> {
        if !is_repo(repo) {
            return Err(ApiError::NotFound);
        }
        let session = self.state().accounts.get(&account).filter(|l| !l.stop).map(|l| l.session.clone());
        let session = session.ok_or(ApiError::SignedOut)?;
        let dir = self.wikis_dir(account).join(repo.to_lowercase());
        let lock = self.wikis.of(&dir);
        // Git copes with somebody reading while it fetches, so only making a clone needs to be alone,
        // and moving the branch: an older answer must not come after a newer one.
        let alone = alone || !Wiki::new(&dir, "", None).exists();
        let _one = alone.then(|| lock.lock().unwrap_or_else(PoisonError::into_inner));
        let server = self.config.web.trim_end_matches('/').to_string();
        let mut again = true;
        let mut token = session.token()?;
        loop {
            let login = Login { server: server.clone(), token: token.clone() };
            let wiki = Wiki::new(&dir, format!("{server}/{repo}.wiki.git"), Some(login));
            match run(&wiki) {
                Err(GitError::Auth(_)) if again => {
                    again = false;
                    token = session.renew_if_still(&token)?;
                }
                answer => return answer.map_err(refused),
            }
        }
    }

    /// Answers what a view asked about a wiki, and saves it.
    pub(crate) fn fetch_wiki(
        &self,
        client: &Client,
        account: u64,
        repo: &str,
        ask: &Ask,
        sent: Option<i64>,
    ) -> Result<(), ApiError> {
        let key = ask.key(repo);
        let save = |answer: String| self.save_answer(account, &key, &answer, (None, None), false, sent).map_err(local);
        let ready = |wiki: &Wiki| if wiki.exists() { Ok(()) } else { wiki.fetch() };
        match ask {
            Ask::Index => {
                let index = self.in_wiki_alone(account, repo, |wiki| {
                    match wiki.fetch() {
                        // GitHub makes the repository with the first page.
                        Err(GitError::NotFound(_)) if !wiki.exists() => return Ok(Index::default()),
                        answer => answer?,
                    }
                    read_index(wiki)
                })?;
                save(serde_json::to_string(&index)?)
            }
            Ask::Page { path, rev } => {
                let mut page = self.in_wiki(account, repo, |wiki| {
                    ready(wiki)?;
                    let head = wiki.head()?.ok_or_else(|| gone(path))?;
                    let at = rev.as_deref().unwrap_or(&head);
                    if !wiki.has(at) {
                        wiki.fetch()?;
                    }
                    let blob = wiki.blob_of(at, path)?.ok_or_else(|| gone(path))?;
                    let bytes = wiki.read(&blob)?;
                    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(LONGEST)]).into_owned();
                    let last = wiki.log(at, Some(path), 1)?.pop().map(version);
                    Ok(Text { head, path: path.clone(), blob, text, html: None, last })
                })?;
                if format(path) == Some(Format::Markdown) {
                    let saved = self.store.page_as::<Text>(account, &key).ok().flatten();
                    page.html = saved.filter(|old| old.blob == page.blob).and_then(|old| old.html);
                    if page.html.is_none() {
                        // Shown as a preview until GitHub made its HTML, and offline.
                        save(serde_json::to_string(&page)?)?;
                        page.html = Some(self.wiki_html(client, account, repo, &page.text)?);
                    }
                }
                save(serde_json::to_string(&page)?)
            }
            Ask::History { path } => {
                let versions: Vec<Version> = self.in_wiki(account, repo, |wiki| {
                    ready(wiki)?;
                    let Some(head) = wiki.head()? else { return Ok(vec![]) };
                    Ok(wiki.log(&head, path.as_deref(), CHANGES)?.into_iter().map(version).collect())
                })?;
                save(serde_json::to_string(&versions)?)
            }
            Ask::Changes { from, to, path } => {
                let text = self.in_wiki(account, repo, |wiki| {
                    ready(wiki)?;
                    if !wiki.has(to) || from.as_ref().is_some_and(|from| !wiki.has(from)) {
                        wiki.fetch()?;
                    }
                    let before = match from {
                        Some(from) => Some(from.clone()),
                        None => wiki.log(to, path.as_deref(), 2)?.into_iter().nth(1).map(|c| c.oid),
                    };
                    wiki.diff(before.as_deref(), to, path.as_deref())
                })?;
                save(serde_json::to_string(&text)?)
            }
        }
    }

    fn wiki_html(&self, client: &Client, account: u64, repo: &str, text: &str) -> Result<String, ApiError> {
        let index = self.store.page_as::<Index>(account, &index(repo).key()).ok().flatten().unwrap_or_default();
        let base = address(repo);
        let html = client.markdown(&links::replace(text, &base, &index.pages, &index.files), repo)?;
        Ok(whole_addresses(&html, &base, &index.pages))
    }

    /// The bytes of a picture in a wiki that was opened before. Private ones need the login of git.
    pub(crate) fn wiki_picture(&self, account: u64, url: &str) -> Option<Vec<u8>> {
        let (repo, path) = picture(url)?;
        let found = self.in_wiki(account, &repo, |wiki| {
            let head = if wiki.exists() { wiki.head()? } else { None }.ok_or_else(|| gone(&path))?;
            let blob = wiki.blob_of(&head, &path)?.ok_or_else(|| gone(&path))?;
            wiki.read(&blob)
        });
        found.ok()
    }
}

fn read_index(wiki: &Wiki) -> git::Result<Index> {
    let Some(head) = wiki.head()? else { return Ok(Index::default()) };
    let mut paths: Vec<String> = wiki.files(&head)?.into_iter().map(|f| f.path).collect();
    paths.sort_by_cached_key(|path| title(path).to_lowercase());
    let (pages, files) = paths.into_iter().partition(|path| format(path).is_some());
    Ok(Index { head, pages, files })
}

fn version(commit: git::WikiCommit) -> Version {
    let git::WikiCommit { oid, author, email, time, message } = commit;
    Version { sha: oid, author, email, time, message }
}

fn gone(path: &str) -> GitError {
    GitError::NotFound(path.into())
}

/// Git says in words what the API says in numbers.
fn refused(e: GitError) -> ApiError {
    let words = git::without_passwords(&e.to_string());
    let has = |parts: &[&str]| parts.iter().any(|part| words.contains(part));
    match e {
        GitError::NotFound(_) => ApiError::NotFound,
        GitError::NoGit => ApiError::Status { status: 0, message: "git isn't installed".into() },
        GitError::NoGitLfs => ApiError::Status { status: 0, message: "git-lfs isn't installed".into() },
        GitError::Auth(_) => ApiError::Status { status: 401, message: "the login was not taken".into() },
        GitError::Io(e) => ApiError::Disk(e),
        GitError::InvalidInput(words) => ApiError::Status { status: 0, message: words },
        _ if has(&["error: 403", "Permission to", "Write access"]) => {
            ApiError::Status { status: 403, message: "you may not change this wiki, or not read it with Oxel".into() }
        }
        _ if has(&[
            "Could not resolve",
            "Failed to connect",
            "Couldn't connect",
            "timed out",
            "Operation too slow",
            "unexpected disconnect",
            "returned error: 5",
        ]) =>
        {
            ApiError::Offline(Box::new(ureq::Error::ConnectionFailed))
        }
        _ => ApiError::Status { status: 0, message: words },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_of_wikis() {
        let found = |url| picture(url).map(|(repo, path)| format!("{repo} {path}"));
        assert_eq!(
            found("https://github.com/acme/oxel/wiki/images/a%20b.PNG?x=1").unwrap(),
            "acme/oxel images/a b.PNG"
        );
        assert_eq!(found("https://raw.githubusercontent.com/wiki/acme/oxel/a.svg").unwrap(), "acme/oxel a.svg");
        for url in ["https://github.com/acme/oxel/wiki/Home", "https://github.com/../x/wiki/a.png", "https://x.y/a.png"]
        {
            assert_eq!(found(url), None, "{url}");
        }
    }

    #[test]
    fn addresses_become_whole() {
        let html = r##"<a class="x" href="Setup">a</a> <img src="./images/ä.png"> <a href="#top"> <a href="/acme"> <a href="https://x.y"> <a href="mailto:a@b.c">"##;
        let whole = r##"<a class="x" href="B/Setup">a</a> <img src="B/images/ä.png"> <a href="#top"> <a href="/acme"> <a href="https://x.y"> <a href="mailto:a@b.c">"##;
        assert_eq!(whole_addresses(html, "B", &[]), whole);
        let pages = ["guides/Set-up.md".to_string()];
        let html = whole_addresses(r#"<a href="./guides/Set-up.md#ä">"#, "B", &pages);
        assert_eq!(html, r#"<a href="B/Set-up#ä">"#);
    }

    #[test]
    fn the_first_page_and_the_list() {
        let pages =
            |paths: &[&str]| Index { pages: paths.iter().map(|p| p.to_string()).collect(), ..Default::default() };
        assert_eq!(pages(&["About.md", "Home.md", "_Sidebar.md"]).find(""), Some("Home.md"));
        assert_eq!(pages(&["_Sidebar.md", "About.md"]).find(""), Some("About.md"));
        assert_eq!(pages(&["_Sidebar.md"]).find(""), None);
        assert_eq!(pages(&["_Sidebar.md"]).find("_sidebar"), Some("_Sidebar.md"));
    }

    #[test]
    fn logins_from_hidden_addresses() {
        let by = |email: &str| Version { email: email.into(), ..Default::default() }.login().map(String::from);
        assert_eq!(by("12+mona@users.noreply.github.com").as_deref(), Some("mona"));
        assert_eq!(by("mona@users.noreply.github.com").as_deref(), Some("mona"));
        assert_eq!(by("mona@example.com"), None);
    }
}
