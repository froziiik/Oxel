//! The API answers behind each page of the app.

use github::{ApiError, Client};
use serde_json::{Value, json};

use crate::Want;

/// Everything a pull request page needs that REST doesn't have: what the user may do,
/// which review threads are resolved, which files were viewed.
const PULL: &str = include_str!("pull.graphql");
const PULL_MORE: &str = include_str!("pull_more.graphql");

pub fn pull(repo: &str, number: u64) -> Want {
    Want::rest(format!("/repos/{repo}/pulls/{number}"))
}

pub fn pull_extra(repo: &str, number: u64) -> Want {
    let (owner, name) = repo.split_once('/').unwrap_or((repo, ""));
    let variables = json!({ "owner": owner, "name": name, "number": number }).to_string();
    Want::Graph { name: PULL_EXTRA.into(), query: PULL.into(), variables }
}

pub(crate) const PULL_EXTRA: &str = "PullExtra";

/// Reads the review threads and files after the first hundred into the answer for [`pull_extra`]. Without them,
/// resolved threads would count as open, and viewed files as new.
pub(crate) fn finish_pull_extra(client: &Client, answer: &mut Value) -> Result<(), ApiError> {
    let Some(pull) = answer.pointer_mut("/repository/pullRequest") else { return Ok(()) };
    // GitHub shows at most 3,000 files.
    for _ in 1..30 {
        let after = |list: &str| {
            let info = &pull[list]["pageInfo"];
            info["endCursor"].as_str().filter(|_| info["hasNextPage"] == true).map(String::from)
        };
        let (threads, files) = (after("reviewThreads"), after("files"));
        if threads.is_none() && files.is_none() {
            break;
        }
        let variables = json!({
            "id": pull["id"], "threads": threads, "files": files,
            "moreThreads": threads.is_some(), "moreFiles": files.is_some(),
        });
        let mut more: Value = client.graphql(PULL_MORE, variables)?;
        for (list, asked) in [("reviewThreads", threads.is_some()), ("files", files.is_some())] {
            if !asked {
                continue;
            }
            let mut page = more["node"][list].take();
            pull[list]["pageInfo"] = page["pageInfo"].take();
            if let (Some(all), Some(new)) = (pull[list]["nodes"].as_array_mut(), page["nodes"].as_array_mut()) {
                all.append(new);
            }
        }
    }
    Ok(())
}

/// Which reactions on these are the user's own. `nodes` are GraphQL ids. The answer is a list
/// of `github::graph::Reacted` for each hundred of them.
pub fn my_reactions(repo: &str, number: u64, nodes: &[String]) -> Want {
    let lists: String = nodes
        .chunks(100)
        .enumerate()
        .map(|(i, ids)| {
            let ids = json!(ids);
            format!(
                "n{i}: nodes(ids: {ids}) {{ id ... on Reactable {{ reactionGroups {{ content viewerHasReacted }} }} }} "
            )
        })
        .collect();
    // The ids stay out of the variables, so that there is one saved answer for each conversation.
    let variables = json!({ "repo": repo, "number": number }).to_string();
    Want::Graph { name: "MyReactions".into(), query: format!("query MyReactions {{ {lists}}}"), variables }
}

/// GraphQL's name for a reaction that REST calls `content`.
pub fn reaction_enum(content: &str) -> Option<&'static str> {
    Some(match content {
        "+1" => "THUMBS_UP",
        "-1" => "THUMBS_DOWN",
        "laugh" => "LAUGH",
        "hooray" => "HOORAY",
        "confused" => "CONFUSED",
        "heart" => "HEART",
        "rocket" => "ROCKET",
        "eyes" => "EYES",
        _ => return None,
    })
}

/// Lines commented on in reviews.
pub fn review_comments(repo: &str, number: u64) -> Want {
    Want::rest(format!("/repos/{repo}/pulls/{number}/comments?per_page=100"))
}

pub fn files(repo: &str, number: u64) -> Want {
    Want::rest(format!("/repos/{repo}/pulls/{number}/files?per_page=100"))
}

/// Teams the user is in, in every organization.
pub fn my_teams() -> Want {
    Want::rest("/user/teams?per_page=100".to_string())
}

pub fn commits(repo: &str, number: u64) -> Want {
    Want::rest(format!("/repos/{repo}/pulls/{number}/commits?per_page=100"))
}

pub fn check_runs(repo: &str, sha: &str) -> Want {
    Want::rest(format!("/repos/{repo}/commits/{sha}/check-runs?per_page=100"))
}

/// Results from services that don't use check runs.
pub fn statuses(repo: &str, sha: &str) -> Want {
    Want::rest(format!("/repos/{repo}/commits/{sha}/status?per_page=100"))
}

pub fn issue(repo: &str, number: u64) -> Want {
    Want::rest(format!("/repos/{repo}/issues/{number}"))
}

/// Comments, reviews and events of an issue or pull request, oldest first.
pub fn timeline(repo: &str, number: u64) -> Want {
    Want::rest(format!("/repos/{repo}/issues/{number}/timeline?per_page=100"))
}

/// Everything the page of an issue or pull request starts with. The timeline comes last,
/// because it tells whether the rest is there.
pub fn thread(repo: &str, number: u64, is_pull: bool) -> Vec<Want> {
    let mut wants = vec![issue(repo, number)];
    if is_pull {
        wants.extend([
            pull(repo, number),
            pull_extra(repo, number),
            review_comments(repo, number),
            files(repo, number),
        ]);
    }
    wants.push(timeline(repo, number));
    wants
}

/// Issues and pull requests that match GitHub's search text, 50 at a time.
/// `sort` is `created`, `updated` or `comments`, with `-asc` for the oldest or fewest first, or `relevance`.
pub fn search(text: &str, sort: &str, page: u64) -> Want {
    let (sort, order) = sort.strip_suffix("-asc").map_or((sort, "desc"), |sort| (sort, "asc"));
    // Without it GitHub finds nothing for brackets. With it, two `repo:` mean both at once instead of either.
    let mut words = text.split_whitespace();
    let bracket = |word: &str| word.trim_start_matches('-').starts_with('(') && text.contains(')');
    let advanced = words.any(|word| matches!(word, "AND" | "OR") || bracket(word));
    let advanced = if advanced { "&advanced_search=true" } else { "" };
    let text = encode(text);
    // GitHub's best match is what it does without an order.
    let order = if sort == "relevance" { String::new() } else { format!("&sort={sort}&order={order}") };
    Want::One(format!("/search/issues?q={text}{order}&per_page=50&page={page}{advanced}"))
}

/// Issues that match GitHub's hybrid search, 50 at a time, best match first.
pub fn search_similar(text: &str, page: u64) -> Want {
    let text = encode(text);
    Want::One(format!("/search/issues?q={text}&per_page=50&page={page}&search_type=hybrid"))
}

/// Text as it goes into the query of an address.
pub fn encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// A name as one part of an address, before the `?`. A `+` would stay a plus there, and GitHub wouldn't find the name.
pub fn encode_name(name: &str) -> String {
    encode(name).replace('+', "%20")
}

pub fn repository(repo: &str) -> Want {
    Want::rest(format!("/repos/{repo}"))
}

pub fn annotations(repo: &str, check_run: u64) -> Want {
    Want::rest(format!("/repos/{repo}/check-runs/{check_run}/annotations?per_page=100"))
}

pub fn dependency_changes(repo: &str, base: &str, head: &str) -> Want {
    Want::rest(format!("/repos/{repo}/dependency-graph/compare/{base}...{head}"))
}

pub fn codeowners_errors(repo: &str, rev: &str) -> Want {
    let rev = encode(rev);
    Want::One(format!("/repos/{repo}/codeowners/errors?ref={rev}"))
}

/// What an issue has that REST doesn't: relations, linked branches, whether the user follows it.
pub fn issue_extra(repo: &str, number: u64) -> Want {
    issue_query("IssueExtra", include_str!("issue.graphql"), repo, number)
}

/// Its fields and status. GitHub still changes these, so they have a query of their own.
pub fn issue_fields(repo: &str, number: u64) -> Want {
    issue_query("IssueFields", include_str!("issue_fields.graphql"), repo, number)
}

pub fn issue_suggestions(repo: &str, number: u64) -> Want {
    issue_query("IssueSuggestions", include_str!("issue_suggestions.graphql"), repo, number)
}

pub fn issue_documents(repo: &str, number: u64) -> Want {
    Want::rest(format!("/repos/{repo}/issues/{number}/artifacts?per_page=100"))
}

fn issue_query(name: &str, query: &str, repo: &str, number: u64) -> Want {
    let (owner, repo) = repo.split_once('/').unwrap_or((repo, ""));
    let variables = json!({ "owner": owner, "name": repo, "number": number }).to_string();
    Want::Graph { name: name.into(), query: query.into(), variables }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn change_addresses() {
        assert_eq!(annotations("acme/oxel", 42), Want::rest("/repos/acme/oxel/check-runs/42/annotations?per_page=100"),);
        assert_eq!(
            dependency_changes("acme/oxel", "abc123", "def456"),
            Want::rest("/repos/acme/oxel/dependency-graph/compare/abc123...def456"),
        );
        assert_eq!(
            codeowners_errors("acme/oxel", "feat/check+1"),
            Want::One("/repos/acme/oxel/codeowners/errors?ref=feat%2Fcheck%2B1".into()),
        );
    }
}
