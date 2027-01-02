//! The inbox's search: words, and `key:value` terms like GitHub's own.

use settings::{When, glob_match};
use store::Thread;
use ui::time;

use crate::rules::{Effect, snake};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Term {
    /// Empty for a plain word.
    key: String,
    value: String,
    not: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query(Vec<Term>);

/// Splits at spaces, but not inside quotes. The quotes go away.
fn split(text: &str) -> Vec<String> {
    let (mut out, mut word, mut quoted) = (vec![], String::new(), false);
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => out.push(std::mem::take(&mut word)),
            c => word.push(c),
        }
    }
    out.push(word);
    out.retain(|w| !w.is_empty());
    out
}

const KEYS: &[&str] = &["is", "repo", "org", "reason", "author", "label", "checks", "title"];

fn term(word: String) -> Term {
    let (not, rest) = match word.strip_prefix('-') {
        Some(rest) if !rest.is_empty() => (true, rest),
        _ => (false, &*word),
    };
    let rest = rest.to_lowercase();
    match rest.split_once(':') {
        Some((key, value)) if KEYS.contains(&key) => Term { key: key.into(), value: value.into(), not },
        _ => Term { key: String::new(), value: rest, not },
    }
}

impl Query {
    pub fn parse(text: &str) -> Self {
        Self(split(text).into_iter().map(term).collect())
    }

    /// Several values for one key mean any of them, as on github.com. Words and `is:` add up.
    pub fn matches(&self, t: &Thread, effect: &Effect) -> bool {
        self.0.iter().all(|term| {
            if term.not {
                !fits(term, t, effect)
            } else if matches!(&*term.key, "" | "is" | "title") {
                fits(term, t, effect)
            } else {
                self.0.iter().any(|other| !other.not && other.key == term.key && fits(other, t, effect))
            }
        })
    }

    /// The same as a rule's condition, or why that isn't possible.
    pub fn to_when(&self) -> Result<When, &'static str> {
        let mut when = When::default();
        for term in &self.0 {
            if term.not {
                return Err("A rule can't use terms that start with a minus.");
            }
            let value = term.value.clone();
            match (&*term.key, &*term.value) {
                ("is", "pr" | "pull-request") => when.kind.push("pull_request".into()),
                ("is", "issue") => when.kind.push("issue".into()),
                ("is", "open" | "closed" | "merged" | "draft") => when.state.push(value),
                ("is", _) => return Err("A rule can't depend on what is read, saved or snoozed."),
                ("repo", _) => when.repo.push(value),
                ("org", _) => when.repo.push(format!("{value}/*")),
                ("reason", _) => when.reason.push(value.replace('-', "_")),
                ("author", _) => when.author.push(value),
                ("label", _) => when.label.push(value),
                ("checks", _) => when.checks.push(value),
                _ if when.title.is_some() => return Err("Put words that belong together in quotes to make a rule."),
                _ => when.title = Some(value),
            }
        }
        if when == When::default() { Err("Type what the rule should catch.") } else { Ok(when) }
    }
}

fn fits(term: &Term, t: &Thread, effect: &Effect) -> bool {
    let value = &*term.value;
    match &*term.key {
        "is" => match value {
            "unread" => t.unread && !effect.muted,
            "read" => !t.unread,
            "saved" => t.saved,
            "snoozed" => t.snoozed_until.is_some_and(|until| until as i64 > time::now()),
            "muted" => effect.muted,
            "highlighted" => effect.highlighted,
            "private" => t.private,
            "pr" | "pull-request" => t.kind == "PullRequest",
            "issue" => t.kind == "Issue",
            // GitHub counts drafts as open and merged ones as closed.
            "open" => matches!(t.state.as_str(), "open" | "draft"),
            "closed" => matches!(t.state.as_str(), "closed" | "not_planned" | "merged"),
            "merged" | "draft" => t.state.as_str() == value,
            other => snake(&t.kind).replace('_', "-") == other,
        },
        "repo" => glob_match(value, &t.repo) || t.repo.split('/').nth(1).is_some_and(|name| glob_match(value, name)),
        "org" => t.repo.split('/').next().is_some_and(|owner| glob_match(value, owner)),
        "reason" => glob_match(&value.replace('-', "_"), &t.reason),
        "author" => glob_match(value, &t.author),
        "label" => t.labels.iter().any(|l| glob_match(value, l)),
        "checks" => glob_match(value, &t.checks),
        "title" => t.title.to_lowercase().contains(value),
        _ => format!("{} #{} {} {}", t.repo, t.number.unwrap_or_default(), t.title, t.author)
            .to_lowercase()
            .contains(value),
    }
}

#[cfg(test)]
mod tests {
    use store::ItemState;

    use super::*;

    fn thread() -> Thread {
        Thread {
            repo: "acme/rocket".into(),
            kind: "PullRequest".into(),
            number: Some(12),
            title: "Bump serde from 1 to 2".into(),
            reason: "review_requested".into(),
            author: "dependabot[bot]".into(),
            unread: true,
            state: ItemState::Draft,
            labels: vec!["good first issue".into()],
            ..Default::default()
        }
    }

    #[test]
    fn labels_match_in_any_alphabet() {
        let thread = Thread { labels: vec!["Ошибка".into(), "Übersicht".into()], ..thread() };
        for text in ["label:Ошибка", "label:ошибка", "label:ОШ*", "label:übersicht"] {
            let query = Query::parse(text);
            assert!(query.matches(&thread, &Effect::default()), "{text}");
            assert!(
                query.to_when().unwrap().label.iter().all(|l| thread.labels.iter().any(|t| glob_match(l, t))),
                "{text}"
            );
        }
        assert!(!Query::parse("label:Ошибки").matches(&thread, &Effect::default()));
    }

    #[test]
    fn finds_by_words_and_terms() {
        let found = |text: &str| Query::parse(text).matches(&thread(), &Effect::default());
        for text in [
            "",
            "bump rocket",
            "#12",
            "is:unread is:pr is:open is:draft",
            "repo:acme/rocket",
            "repo:rocket",
            "org:acme",
            "repo:other/x repo:acme/*",
            "reason:review-requested",
            "author:dependabot*",
            "label:\"good first issue\"",
            "-is:read -author:mona",
            "\"serde from\"",
            "title:SERDE",
        ] {
            assert!(found(text), "{text}");
        }
        for text in
            ["tokio", "is:read", "is:issue", "repo:other/*", "-is:pr", "is:merged", "label:good", "\"from serde\""]
        {
            assert!(!found(text), "{text}");
        }
    }

    #[test]
    fn becomes_a_rule() {
        let when = Query::parse("author:dependabot* is:pr org:acme bump").to_when().unwrap();
        assert_eq!((when.author, when.kind), (vec!["dependabot*".into()], vec!["pull_request".into()]));
        assert_eq!((when.repo, when.title), (vec!["acme/*".into()], Some("bump".into())));
        for text in ["", "is:unread", "-author:x", "two words"] {
            assert!(Query::parse(text).to_when().is_err(), "{text}");
        }
    }
}
