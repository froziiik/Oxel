//! API wants for code browsing: trees, blobs, READMEs, commits, refs, releases, compare, blame, and search.

use github::http::{HTML, RAW, TEXT_MATCH};

use crate::{
    Want,
    wants::{encode, encode_name},
};

/// Maximum raw blob size fetched and stored (1 MB).
pub const MAX_BLOB_BYTES: usize = 1_048_576;

/// Maximum folder entries queried in one GraphQL last-commit batch.
pub const MAX_FOLDER_COMMITS: usize = 60;

/// Maximum symlinks queried in one GraphQL target batch.
pub const MAX_SYMLINK_TARGETS: usize = 60;

/// Maximum commits queried in one GraphQL status-check rollup batch.
pub const MAX_COMMIT_CHECKS: usize = 30;

/// True when `rev` is a full 40-character hex commit SHA (immutable, never needs refreshing).
pub fn is_full_sha(rev: &str) -> bool {
    rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Names as they go into an address, keeping the `/` between them. A `+` means a space only after the `?`.
pub fn encode_path(path: &str) -> String {
    let encoded = path.split('/').filter(|s| !s.is_empty()).map(encode_name);
    encoded.collect::<Vec<_>>().join("/")
}

fn split_repo(repo: &str) -> (&str, &str) {
    repo.split_once('/').unwrap_or((repo, ""))
}

pub fn repository(repo: &str) -> Want {
    Want::One(format!("/repos/{repo}"))
}

/// Rendered README HTML via `application/vnd.github.html+json`.
pub fn readme(repo: &str, rev: &str) -> Want {
    let path = if rev.is_empty() {
        format!("/repos/{repo}/readme")
    } else {
        format!("/repos/{repo}/readme?ref={}", encode(rev))
    };
    Want::Accept { path, accept: HTML.into(), max_bytes: Some(MAX_BLOB_BYTES) }
}

/// Root or recursive git tree at `rev` (pass `"HEAD"` if default branch is unknown).
pub fn tree(repo: &str, rev: &str, recursive: bool) -> Want {
    let r = if rev.is_empty() { "HEAD" } else { rev };
    let suffix = if recursive { "?recursive=1" } else { "" };
    Want::One(format!("/repos/{repo}/git/trees/{}{suffix}", encode_path(r)))
}

/// Contents of a folder (or metadata of a single file) at `rev` and `path`.
pub fn contents(repo: &str, rev: &str, path: &str) -> Want {
    let base = if path.is_empty() {
        format!("/repos/{repo}/contents")
    } else {
        format!("/repos/{repo}/contents/{}", encode_path(path))
    };
    let full = if rev.is_empty() { base } else { format!("{base}?ref={}", encode(rev)) };
    Want::One(full)
}

/// Raw file text via `application/vnd.github.raw+json`, capped at 1 MB.
pub fn blob_raw(repo: &str, rev: &str, path: &str) -> Want {
    let base = format!("/repos/{repo}/contents/{}", encode_path(path));
    let full = if rev.is_empty() { base } else { format!("{base}?ref={}", encode(rev)) };
    Want::Accept { path: full, accept: RAW.into(), max_bytes: Some(MAX_BLOB_BYTES) }
}

/// Rendered HTML for a file (e.g. Markdown preview) via `application/vnd.github.html+json`, capped at 1 MB.
pub fn blob_html(repo: &str, rev: &str, path: &str) -> Want {
    let base = format!("/repos/{repo}/contents/{}", encode_path(path));
    let full = if rev.is_empty() { base } else { format!("{base}?ref={}", encode(rev)) };
    Want::Accept { path: full, accept: HTML.into(), max_bytes: Some(MAX_BLOB_BYTES) }
}

/// Last commit for up to 60 entries in one GraphQL query using aliased `history(first: 1, path: ...)`.
pub fn folder_commits(repo: &str, rev: &str, paths: &[String]) -> Want {
    let (owner, name) = split_repo(repo);
    let expr = if rev.is_empty() { "HEAD" } else { rev };
    let capped: Vec<&String> = paths.iter().take(MAX_FOLDER_COMMITS).collect();
    let mut vars = serde_json::Map::new();
    vars.insert("owner".into(), serde_json::json!(owner));
    vars.insert("name".into(), serde_json::json!(name));
    vars.insert("expr".into(), serde_json::json!(expr));

    let mut decls = String::from("$owner:String!,$name:String!,$expr:String!");
    let mut fields = String::new();
    for (i, path) in capped.iter().enumerate() {
        vars.insert(format!("p{i}"), serde_json::json!(path));
        decls.push_str(&format!(",$p{i}:String!"));
        fields.push_str(&format!(
            "e{i}:history(first:1,path:$p{i}){{nodes{{oid messageHeadline committedDate author{{name avatarUrl user{{login avatarUrl}}}}}}}}"
        ));
    }
    let query = format!(
        "query FolderCommits({decls}){{repository(owner:$owner,name:$name){{object(expression:$expr){{... on Commit{{{fields}}}}}}}}}"
    );
    Want::Graph { name: "FolderCommits".into(), query, variables: serde_json::Value::Object(vars).to_string() }
}

/// Target paths for up to 60 symlinks in one GraphQL query using aliased `object(expression: "rev:path")`.
pub fn symlink_targets(repo: &str, rev: &str, paths: &[String]) -> Want {
    let (owner, name) = split_repo(repo);
    let rev = if rev.is_empty() { "HEAD" } else { rev };
    let capped: Vec<&String> = paths.iter().take(MAX_SYMLINK_TARGETS).collect();
    let mut vars = serde_json::Map::new();
    vars.insert("owner".into(), serde_json::json!(owner));
    vars.insert("name".into(), serde_json::json!(name));

    let mut decls = String::from("$owner:String!,$name:String!");
    let mut fields = String::new();
    for (i, path) in capped.iter().enumerate() {
        vars.insert(format!("e{i}"), serde_json::json!(format!("{rev}:{path}")));
        decls.push_str(&format!(",$e{i}:String!"));
        fields.push_str(&format!("l{i}:object(expression:$e{i}){{... on Blob{{text}}}}"));
    }
    let query = format!("query SymlinkTargets({decls}){{repository(owner:$owner,name:$name){{{fields}}}}}");
    Want::Graph { name: "SymlinkTargets".into(), query, variables: serde_json::Value::Object(vars).to_string() }
}

const COMMIT_COUNT_GQL: &str = "\
query CommitCount($owner: String!, $name: String!, $expr: String!) {
  repository(owner: $owner, name: $name) {
    object(expression: $expr) { ... on Commit { history { totalCount } } }
  }
}";

/// How many commits lead up to `rev`. On its own, because GitHub takes seconds to count a huge repository.
pub fn commit_count(repo: &str, rev: &str) -> Want {
    let (owner, name) = split_repo(repo);
    let expr = if rev.is_empty() { "HEAD" } else { rev };
    let variables = serde_json::json!({ "owner": owner, "name": name, "expr": expr }).to_string();
    Want::Graph { name: "CommitCount".into(), query: COMMIT_COUNT_GQL.into(), variables }
}

/// Status check rollups for up to 30 full commit SHAs in one GraphQL query using aliased `object(oid: ...)`.
pub fn commit_checks(repo: &str, shas: &[String]) -> Want {
    let (owner, name) = split_repo(repo);
    let capped: Vec<&String> = shas.iter().filter(|s| is_full_sha(s)).take(MAX_COMMIT_CHECKS).collect();
    let mut vars = serde_json::Map::new();
    vars.insert("owner".into(), serde_json::json!(owner));
    vars.insert("name".into(), serde_json::json!(name));

    let mut decls = String::from("$owner:String!,$name:String!");
    let mut fields = String::new();
    for (i, sha) in capped.iter().enumerate() {
        vars.insert(format!("s{i}"), serde_json::json!(sha));
        decls.push_str(&format!(",$s{i}:GitObjectID!"));
        fields.push_str(&format!(
            "c{i}:object(oid:$s{i}){{... on Commit{{oid statusCheckRollup{{state contexts(first:1){{totalCount checkRunCountsByState{{state count}} statusContextCountsByState{{state count}}}}}}}}}}"
        ));
    }
    let query = format!("query CommitChecks({decls}){{repository(owner:$owner,name:$name){{{fields}}}}}");
    Want::Graph { name: "CommitChecks".into(), query, variables: serde_json::Value::Object(vars).to_string() }
}

/// Paged commits list, optionally filtered by `rev` and `path`.
pub fn commits(repo: &str, rev: &str, path: &str, page: u64) -> Want {
    let mut url = format!("/repos/{repo}/commits?per_page=30&page={page}");
    if !rev.is_empty() {
        url.push_str(&format!("&sha={}", encode(rev)));
    }
    if !path.is_empty() {
        url.push_str(&format!("&path={}", encode(path)));
    }
    Want::One(url)
}

/// Which commits a list shows. Empty texts leave it open.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommitFilter {
    /// A login, or the email address of a commit.
    pub author: String,
    /// The first day, such as `2026-12-01`.
    pub since: String,
}

const PERSON: &str = "query PersonId($login: String!) { repositoryOwner(login: $login) { id } }";

const COMMITS_OF: &str = "\
query CommitsOf($owner: String!, $name: String!, $rev: String!, $id: ID!, $path: String, $since: GitTimestamp, \
$after: String) {
  repository(owner: $owner, name: $name) {
    object(expression: $rev) {
      ... on Commit {
        history(first: 30, after: $after, path: $path, since: $since, author: { id: $id }) {
          pageInfo { hasNextPage endCursor }
          nodes {
            oid url message authoredDate committedDate
            author { name email user { login avatarUrl } }
            committer { name email user { login avatarUrl } }
            signature { isValid state verifiedAt }
          }
        }
      }
    }
  }
}";

/// The id of a person, for `commits_of`. The answer has none for bots.
pub fn person(login: &str) -> Want {
    let variables = serde_json::json!({ "login": login }).to_string();
    Want::Graph { name: "PersonId".into(), query: PERSON.into(), variables }
}

/// Thirty commits of one person, after the place that `after` stands for.
///
/// `commits_by` with a login misses commits with GitHub's private address, `ID+login@users.noreply.github.com`.
/// This finds all that belong to the person, whatever address they have.
pub fn commits_of(repo: &str, rev: &str, path: &str, after: Option<&str>, id: &str, since: &str) -> Want {
    let (owner, name) = split_repo(repo);
    let given = |text: &str| (!text.is_empty()).then(|| text.to_string());
    let variables = serde_json::json!({
        "owner": owner, "name": name, "id": id, "after": after,
        // A tag may have an object of its own, which has no history.
        "rev": format!("{}^{{commit}}", if rev.is_empty() { "HEAD" } else { rev }),
        "path": given(path),
        "since": given(since).map(|day| format!("{day}T00:00:00Z")),
    });
    Want::Graph { name: "CommitsOf".into(), query: COMMITS_OF.into(), variables: variables.to_string() }
}

/// Paged commits list with a filter. Without one it's the same as `commits`. For a person see `commits_of`.
pub fn commits_by(repo: &str, rev: &str, path: &str, page: u64, filter: &CommitFilter) -> Want {
    let Want::One(mut url) = commits(repo, rev, path, page) else { unreachable!("a list of commits is one page") };
    if !filter.author.is_empty() {
        url.push_str(&format!("&author={}", encode(&filter.author)));
    }
    if !filter.since.is_empty() {
        url.push_str(&format!("&since={}T00:00:00Z", filter.since));
    }
    Want::One(url)
}

/// Single commit with stats and file diffs.
pub fn commit(repo: &str, sha: &str) -> Want {
    Want::One(format!("/repos/{repo}/commits/{sha}"))
}

/// REST branch list (used for quick pickers and slash-branch repair).
pub fn branches_rest(repo: &str) -> Want {
    Want::Rest(format!("/repos/{repo}/branches?per_page=100"))
}

const BRANCHES_GQL: &str = "\
query RepoBranches($owner: String!, $name: String!, $base: String!) {
  repository(owner: $owner, name: $name) {
    defaultBranchRef { name }
    refs(refPrefix: \"refs/heads/\", first: 100, orderBy: { field: TAG_COMMIT_DATE, direction: DESC }) {
      nodes {
        name
        target {
          ... on Commit {
            oid
            committedDate
            messageHeadline
            author { name avatarUrl user { login avatarUrl } }
          }
        }
        compare(headRef: $base) { aheadBy behindBy }
        associatedPullRequests(first: 1, orderBy: { field: UPDATED_AT, direction: DESC }) {
          nodes { number title state isDraft }
        }
      }
    }
  }
}";

/// Branches with ahead/behind counts relative to `default_branch` and associated PR.
pub fn branches(repo: &str, default_branch: &str) -> Want {
    let (owner, name) = split_repo(repo);
    let base = if default_branch.is_empty() { "HEAD" } else { default_branch };
    let variables = serde_json::json!({ "owner": owner, "name": name, "base": base }).to_string();
    Want::Graph { name: "RepoBranches".into(), query: BRANCHES_GQL.into(), variables }
}

pub const PEOPLE_PER_PAGE: usize = 60;

/// Who starred a repository, the first ones first.
pub fn stargazers(repo: &str, page: u64) -> Want {
    Want::One(format!("/repos/{repo}/stargazers?per_page={PEOPLE_PER_PAGE}&page={page}"))
}

/// Who watches a repository. GitHub calls them subscribers here.
pub fn watchers(repo: &str, page: u64) -> Want {
    Want::One(format!("/repos/{repo}/subscribers?per_page={PEOPLE_PER_PAGE}&page={page}"))
}

pub fn tags(repo: &str) -> Want {
    Want::Rest(format!("/repos/{repo}/tags?per_page=100"))
}

pub fn releases(repo: &str) -> Want {
    Want::Rest(format!("/repos/{repo}/releases?per_page=30"))
}

/// First page of releases for sidebar summaries without paginating the entire release history.
pub fn latest_releases(repo: &str) -> Want {
    Want::One(format!("/repos/{repo}/releases?per_page=10"))
}

/// First page of branches for protection flags without paginating every branch in a repository.
pub fn branches_rest_page(repo: &str) -> Want {
    Want::One(format!("/repos/{repo}/branches?per_page=100"))
}

pub fn compare(repo: &str, range: &str) -> Want {
    Want::One(format!("/repos/{repo}/compare/{}", encode_path(range)))
}

const BLAME_GQL: &str = "\
query FileBlame($owner: String!, $name: String!, $expr: String!, $path: String!) {
  repository(owner: $owner, name: $name) {
    object(expression: $expr) {
      ... on Commit {
        blame(path: $path) {
          ranges {
            startingLine
            endingLine
            age
            commit {
              oid
              abbreviatedOid
              messageHeadline
              committedDate
              author { name avatarUrl user { login avatarUrl } }
              parents(first: 1) { nodes { oid } }
            }
          }
        }
      }
    }
  }
}";

pub fn blame(repo: &str, rev: &str, path: &str) -> Want {
    let (owner, name) = split_repo(repo);
    let expr = if rev.is_empty() { "HEAD" } else { rev };
    let variables = serde_json::json!({ "owner": owner, "name": name, "expr": expr, "path": path }).to_string();
    Want::Graph { name: "FileBlame".into(), query: BLAME_GQL.into(), variables }
}

pub fn languages(repo: &str) -> Want {
    Want::One(format!("/repos/{repo}/languages"))
}

/// Who contributed to a repository, most commits first (one page of up to 100).
pub fn contributors(repo: &str) -> Want {
    Want::One(format!("/repos/{repo}/contributors?per_page=100"))
}

/// License summary from `GET /licenses/{key}`.
pub fn license(key: &str) -> Want {
    Want::One(format!("/licenses/{}", encode(key)))
}

/// Code search with text matches (GitHub API searches default branches only).
pub fn code_search(repo: Option<&str>, query: &str, page: u64) -> Want {
    let q = match repo {
        Some(r) if !query.contains("repo:") => format!("repo:{r} {query}"),
        _ => query.to_string(),
    };
    Want::Accept {
        path: format!("/search/code?q={}&per_page=30&page={page}", encode(q.trim())),
        accept: TEXT_MATCH.into(),
        max_bytes: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_keys_for_different_media_types() {
        let raw = blob_raw("acme/rocket", "main", "README.md");
        let html = blob_html("acme/rocket", "main", "README.md");
        let meta = contents("acme/rocket", "main", "README.md");
        assert_ne!(raw.key(), html.key());
        assert_ne!(raw.key(), meta.key());
        assert_ne!(html.key(), meta.key());
    }

    #[test]
    fn commits_are_filtered_by_person_and_day() {
        let none = CommitFilter::default();
        assert_eq!(commits_by("o/r", "main", "src", 2, &none), commits("o/r", "main", "src", 2));
        let filter = CommitFilter { author: "a b@c.d".into(), since: "2026-12-01".into() };
        let path = "/repos/o/r/commits?per_page=30&page=1&author=a+b%40c.d&since=2026-12-01T00:00:00Z";
        assert_eq!(commits_by("o/r", "", "", 1, &filter), Want::One(path.into()));
    }

    #[test]
    fn recognizes_full_sha() {
        assert!(is_full_sha("0123456789abcdef0123456789abcdef01234567"));
        assert!(!is_full_sha("main"));
        assert!(!is_full_sha("0123456789abcdef0123456789abcdef0123456g"));
    }

    #[test]
    fn folder_commits_caps_at_60() {
        let paths: Vec<String> = (0..75).map(|i| format!("file_{i}.rs")).collect();
        let want = folder_commits("acme/rocket", "main", &paths);
        match want {
            Want::Graph { query, variables, .. } => {
                assert!(query.contains("e59:history"));
                assert!(!query.contains("e60:history"));
                assert!(variables.contains("file_59.rs"));
                assert!(!variables.contains("file_60.rs"));
            }
            _ => panic!("expected Graph"),
        }
    }

    #[test]
    fn symlink_targets_caps_at_60() {
        let paths: Vec<String> = (0..75).map(|i| format!("link_{i}")).collect();
        let want = symlink_targets("acme/rocket", "main", &paths);
        match want {
            Want::Graph { query, variables, .. } => {
                assert!(query.contains("l59:object(expression:$e59)"));
                assert!(!query.contains("l60:object"));
                assert!(variables.contains("main:link_59"));
                assert!(!variables.contains("main:link_60"));
            }
            _ => panic!("expected Graph"),
        }
    }

    #[test]
    fn contributors_asks_for_one_page_of_100() {
        assert_eq!(contributors("acme/rocket"), Want::One("/repos/acme/rocket/contributors?per_page=100".into()));
    }

    #[test]
    fn commit_checks_caps_at_30_full_shas() {
        let mut shas: Vec<String> = (0..35).map(|i| format!("{i:040x}")).collect();
        shas.insert(0, "not-a-sha".into());
        let want = commit_checks("acme/rocket", &shas);
        match want {
            Want::Graph { name, query, variables } => {
                assert_eq!(name, "CommitChecks");
                assert!(query.contains("c29:object(oid:$s29)"));
                assert!(!query.contains("c30:object"));
                assert!(!variables.contains("not-a-sha"));
                assert!(variables.contains(&format!("{:040x}", 29)));
                assert!(!variables.contains(&format!("{:040x}", 30)));
            }
            _ => panic!("expected Graph"),
        }
    }
}
