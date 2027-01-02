//! What helps to write a commit's message: the template, earlier messages, the issue in the branch's name, and people.

use std::collections::HashMap;

use crate::{GitError, Repo, Result};

/// The file of `commit.template`, without what git would leave out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Template {
    pub text: String,
    /// Its comments, which are there to be read and never committed.
    pub hints: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Person {
    pub name: String,
    pub email: String,
}

/// Who the next commit will be by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitAs {
    pub person: Person,
    /// Nobody set an email, git made one from the name of this Mac.
    pub guessed: bool,
}

/// Whether GitHub counts commits with an email for an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counts {
    Yes,
    No,
    /// Only the person can see all emails of the account.
    Unknown,
}

impl Person {
    /// The line that GitHub reads as a second author.
    pub fn co_author(&self) -> Result<String> {
        self.trailer("Co-authored-by")
    }

    pub fn signed_off(&self) -> Result<String> {
        self.trailer("Signed-off-by")
    }

    fn trailer(&self, key: &str) -> Result<String> {
        let (name, email) = (self.name.trim(), self.email.trim());
        let bad = |c: char| c.is_control() || c == '<' || c == '>';
        if name.is_empty() || name.contains(bad) {
            return Err(GitError::InvalidInput("a name can't be empty or have < or > or a line break".into()));
        }
        if !email.contains('@') || email.contains(|c: char| bad(c) || c.is_whitespace()) {
            return Err(GitError::InvalidInput(format!("{email} isn't an email address")));
        }
        Ok(format!("{key}: {name} <{email}>"))
    }
}

/// Puts lines such as `Co-authored-by:` at the end of a message, each once. GitHub only reads them in the last paragraph.
pub fn with_trailers(message: &str, lines: &[String]) -> String {
    let mut text = message.trim_end().to_owned();
    let mut in_trailers =
        text.rsplit("\n\n").next().is_some_and(|last| last.len() < text.len() && last.lines().all(is_trailer));
    for line in lines {
        if text.lines().any(|have| have.trim().eq_ignore_ascii_case(line)) {
            continue;
        }
        text.push_str(if in_trailers { "\n" } else { "\n\n" });
        text.push_str(line);
        in_trailers = true;
    }
    text
}

fn is_trailer(line: &str) -> bool {
    line.split_once(": ").is_some_and(|(key, value)| {
        !value.trim().is_empty() && !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// The issue that a branch's name speaks of: `123-fix`, `fix/123-login`, `issue-123`, `feature/gh_123`.
pub fn issue_in_branch(branch: &str) -> Option<u64> {
    let parts: Vec<&str> = branch.split('/').collect();
    let is_version = |part: &&str| {
        let part = part.to_ascii_lowercase();
        ["release", "releases", "version", "backport", "dependabot", "renovate"].contains(&&*part)
    };
    if parts.iter().any(is_version) {
        return None;
    }
    let number = |word: &str| {
        let word = word.strip_prefix('#').unwrap_or(word);
        (word.len() <= 7 && !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit()))
            .then(|| word.parse().ok())
            .flatten()
            .filter(|n| *n > 0)
    };
    parts.iter().rev().find_map(|part| {
        let words: Vec<&str> = part.split(['-', '_']).collect();
        // Two numbers in a row are a date or a version.
        let alone = |at: usize| words.get(at + 1).is_none_or(|next| !next.starts_with(|c: char| c.is_ascii_digit()));
        if let Some(found) = number(words[0]) {
            return alone(0).then_some(found);
        }
        words.windows(2).enumerate().find_map(|(at, pair)| {
            let before = pair[0].to_ascii_lowercase();
            let names_it = ["issue", "issues", "gh", "bug", "fix", "fixes", "closes", "ticket"].contains(&&*before);
            number(pair[1]).filter(|_| names_it && alone(at + 1))
        })
    })
}

/// What can be said about an email without asking GitHub. `public` is the email on the account's profile.
pub fn email_counts(email: &str, login: &str, id: u64, public: Option<&str>) -> Counts {
    let email = email.trim().to_ascii_lowercase();
    if public.is_some_and(|p| p.trim().eq_ignore_ascii_case(&email)) {
        return Counts::Yes;
    }
    let Some((name, host)) = email.split_once('@') else { return Counts::No };
    if host == "users.noreply.github.com" {
        // With the number the address holds after a new name for the account, so only the number counts.
        let own = match name.split_once('+') {
            Some((number, _)) => number == id.to_string(),
            None => name == login.to_ascii_lowercase(),
        };
        return if own { Counts::Yes } else { Counts::No };
    }
    let nowhere = !host.contains('.') || host.ends_with(".local") || host.ends_with(".localdomain");
    if nowhere { Counts::No } else { Counts::Unknown }
}

impl Repo {
    /// What a new message starts with. `None` without a template, an error if its file can't be read.
    pub fn message_template(&self) -> Result<Option<Template>> {
        // `--path` turns `~` into the home folder.
        let path = self.git_read_raw(["config", "--path", "--get", "commit.template"])?;
        let name = path.stdout_string().trim_end_matches('\n').to_owned();
        if !path.status.success() || name.is_empty() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(self.path().join(name))?;
        let mark =
            self.config("core.commentChar")?.filter(|m| !m.is_empty() && m != "auto").unwrap_or_else(|| "#".into());
        let mut template = Template::default();
        for line in text.lines() {
            match line.strip_prefix(&*mark) {
                Some(hint) if !hint.trim().is_empty() => template.hints.push(hint.trim().to_owned()),
                Some(_) => {}
                None => {
                    template.text.push_str(line);
                    template.text.push('\n');
                }
            }
        }
        template.text = template.text.trim_end().to_owned();
        Ok(Some(template))
    }

    /// The newest messages on this branch, each once: the person's own, or everyone's if there are none.
    pub fn last_messages(&self, limit: usize) -> Result<Vec<String>> {
        if !self.has_head_commit() {
            return Ok(Vec::new());
        }
        let ask = |author: Option<String>| -> Result<Vec<String>> {
            let mut args =
                ["log", "-z", "--no-show-signature", "--no-merges", "--format=%B"].map(String::from).to_vec();
            args.push(format!("-n{}", limit * 3));
            if let Some(author) = author {
                args.extend(["--fixed-strings".into(), format!("--author=<{author}>")]);
            }
            let out = self.git_read(args)?.stdout_string();
            let mut found: Vec<String> = Vec::new();
            for message in out.split('\0').map(str::trim).filter(|m| !m.is_empty()) {
                if found.len() < limit && !found.iter().any(|have| have == message) {
                    found.push(message.to_owned());
                }
            }
            Ok(found)
        };
        let own = match self.commit_as() {
            Ok(me) => ask(Some(me.person.email))?,
            Err(_) => Vec::new(),
        };
        if own.is_empty() { ask(None) } else { Ok(own) }
    }

    /// The name and email that git will really use, from wherever they are set. An error if git refuses to commit.
    pub fn commit_as(&self) -> Result<CommitAs> {
        let line = self.git_read(["var", "GIT_AUTHOR_IDENT"])?.stdout_string();
        let (name, rest) = line.split_once(" <").ok_or_else(|| GitError::Gix("git didn't say who commits".into()))?;
        let (email, _) = rest.split_once('>').ok_or_else(|| GitError::Gix("git didn't say who commits".into()))?;
        let mut set = std::env::var_os("GIT_AUTHOR_EMAIL").is_some() || std::env::var_os("EMAIL").is_some();
        for key in ["author.email", "user.email"] {
            set = set || self.config(key)?.is_some();
        }
        Ok(CommitAs { person: Person { name: name.to_owned(), email: email.to_owned() }, guessed: !set })
    }

    /// Who wrote the last commits here, most first, without the person who commits now. For choosing co-authors.
    pub fn people(&self) -> Result<Vec<Person>> {
        if !self.has_head_commit() {
            return Ok(Vec::new());
        }
        let own = self.commit_as().map(|me| me.person.email.to_lowercase()).unwrap_or_default();
        let out = self.git_read(["log", "-n2000", "--no-show-signature", "--format=%aN%x00%aE"])?.stdout_string();
        let mut found: HashMap<String, (usize, usize, Person)> = HashMap::new();
        for (at, line) in out.lines().enumerate() {
            let Some((name, email)) = line.split_once('\0') else { continue };
            let person = Person { name: name.to_owned(), email: email.to_owned() };
            let key = email.to_lowercase();
            if key == own || person.co_author().is_err() {
                continue;
            }
            // The newest name of an email is the one to show.
            found.entry(key).or_insert((0, at, person)).0 += 1;
        }
        let mut list: Vec<_> = found.into_values().collect();
        list.sort_by_key(|(count, at, _)| (std::cmp::Reverse(*count), *at));
        Ok(list.into_iter().map(|(_, _, person)| person).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issues_in_names_of_branches() {
        for (branch, issue) in [
            ("123-fix-login", Some(123)),
            ("fix/123-login", Some(123)),
            ("issue-7", Some(7)),
            ("feature/gh_42_menu", Some(42)),
            ("ann/fix-99", Some(99)),
            ("123", Some(123)),
            ("main", None),
            ("release/12", None),
            ("2026-12-25-notes", None),
            ("fix-1-2-crash", None),
            ("dependabot/cargo/gix-7", None),
            ("utf-8-names", None),
            ("0-start", None),
            ("123456789-big", None),
            ("", None),
        ] {
            assert_eq!(issue_in_branch(branch), issue, "{branch}");
        }
    }

    #[test]
    fn trailers_stand_together_at_the_end() {
        let ann = Person { name: "Ann".into(), email: "ann@oxel.dev".into() }.co_author().unwrap();
        let bob = Person { name: "Bob".into(), email: "bob@oxel.dev".into() }.signed_off().unwrap();
        let both = [ann.clone(), bob.clone()];
        assert_eq!(with_trailers("One\n", &both), format!("One\n\n{ann}\n{bob}"));
        // An amend has them already, and a subject such as "fix: this" is no trailer.
        assert_eq!(with_trailers(&format!("One\n\n{ann}"), &both), format!("One\n\n{ann}\n{bob}"));
        assert_eq!(with_trailers("fix: this", &both[..1]), format!("fix: this\n\n{ann}"));
        assert_eq!(with_trailers("One\n\nMore text", &[]), "One\n\nMore text");
    }

    #[test]
    fn a_person_cannot_add_lines_of_their_own() {
        for (name, email) in
            [("A\nB", "a@b.c"), ("A <x>", "a@b.c"), ("", "a@b.c"), ("A", "a@b.c>\nX: y"), ("A", "none")]
        {
            assert!(Person { name: name.into(), email: email.into() }.co_author().is_err(), "{name:?} {email:?}");
        }
    }

    #[test]
    fn which_emails_count() {
        let counts = |email| email_counts(email, "Ann", 7, Some("ann@oxel.dev"));
        assert_eq!(counts("Ann@Oxel.dev"), Counts::Yes);
        assert_eq!(counts("7+old-name@users.noreply.github.com"), Counts::Yes);
        assert_eq!(counts("ann@users.noreply.github.com"), Counts::Yes);
        assert_eq!(counts("8+ann@users.noreply.github.com"), Counts::No);
        assert_eq!(counts("bob@users.noreply.github.com"), Counts::No);
        assert_eq!(counts("ann@anns-mac.local"), Counts::No);
        assert_eq!(counts("ann@work.example"), Counts::Unknown);
    }
}
