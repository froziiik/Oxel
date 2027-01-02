//! What inbox rules do with a thread. Rules only change how the inbox looks here: nothing
//! is sent to GitHub, and switching a rule off brings everything back.

use settings::{Alerts, Rule, Subject, Then};
use store::{ItemState, Thread};
use ui::time;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Effect {
    /// The rule that keeps it out of the inbox.
    pub skipped_by: Option<String>,
    /// Never counts as unread, never alerts.
    pub muted: bool,
    pub highlighted: bool,
    pub alerts: bool,
    pub group: Option<String>,
}

/// GitHub's names as rules write them: `CheckSuite` is `check_suite`.
pub fn snake(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_uppercase() && !out.is_empty() {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

/// GitHub's reasons and its words for them. What waits for the user comes first.
pub const REASONS: [(&str, &str); 15] = [
    ("review_requested", "review requested"),
    ("approval_requested", "approval requested"),
    ("assign", "assigned"),
    ("mention", "mention"),
    ("team_mention", "team mentioned"),
    ("security_alert", "security alert"),
    ("author", "author"),
    ("comment", "comment"),
    ("state_change", "state change"),
    ("manual", "manual"),
    ("invitation", "invitation"),
    ("member_feature_requested", "feature requested"),
    ("security_advisory_credit", "advisory credit"),
    ("ci_activity", "ci activity"),
    ("subscribed", "subscribed"),
];

/// GitHub's own words for why a thread is in the inbox.
pub fn reason(reason: &str) -> &str {
    REASONS.iter().find(|(key, _)| *key == reason).map_or(reason, |(_, words)| words)
}

pub fn matches(rule: &Rule, t: &Thread) -> bool {
    let state = if t.state == ItemState::Unknown { "" } else { t.state.as_str() };
    rule.when.matches(&Subject {
        repo: &t.repo,
        reason: &t.reason,
        author: &t.author,
        title: &t.title,
        kind: &snake(&t.kind),
        state,
        labels: &t.labels,
        checks: &t.checks,
    })
}

/// What a rule does, for menus and lists.
pub fn action(then: &Then) -> String {
    match then {
        Then::Archive => "Skip the inbox".into(),
        Then::Highlight => "Highlight".into(),
        Then::Alert => "Alert me".into(),
        Then::Mute => "Mute".into(),
        Then::Group(name) => format!(r#"Put in the group "{name}""#),
        Then::Snooze { hours: 1 } => "Snooze for an hour".into(),
        Then::Snooze { hours: 24 } => "Snooze for a day".into(),
        Then::Snooze { hours } => format!("Snooze for {hours} hours"),
    }
}

/// What a rule catches, written like a search.
pub fn condition(rule: &Rule) -> String {
    let w = &rule.when;
    let keys = [
        ("repo", &w.repo),
        ("reason", &w.reason),
        ("author", &w.author),
        ("kind", &w.kind),
        ("state", &w.state),
        ("label", &w.label),
        ("checks", &w.checks),
    ];
    let mut words: Vec<String> =
        keys.iter().flat_map(|(key, values)| values.iter().map(move |v| format!("{key}:{v}"))).collect();
    words.extend(w.title.as_ref().map(|t| format!("title:{t}")));
    if words.is_empty() { "everything".into() } else { words.join(" ") }
}

/// Applies every rule that fits. `now` is in Unix seconds.
pub fn effect(rules: &[Rule], t: &Thread, now: i64) -> Effect {
    let mut effect = Effect::default();
    for rule in rules.iter().filter(|r| r.enabled && matches(r, t)) {
        let name = || Some(if rule.name.is_empty() { "a rule".into() } else { rule.name.clone() });
        match rule.then {
            Then::Archive => effect.skipped_by = effect.skipped_by.or_else(name),
            Then::Snooze { hours } => {
                let until = time::parse(&t.updated_at).unwrap_or(0) + i64::from(hours) * 3600;
                if until > now {
                    effect.skipped_by = effect.skipped_by.or_else(name);
                }
            }
            Then::Group(ref group) => {
                effect.group.get_or_insert_with(|| group.clone());
            }
            Then::Mute => effect.muted = true,
            Then::Highlight => effect.highlighted = true,
            Then::Alert => effect.alerts = true,
        }
    }
    // Something the user saved is something they want to see.
    if t.saved {
        effect.skipped_by = None;
    }
    // What the user muted by hand stays muted, saved or not.
    effect.muted |= t.muted;
    effect
}

/// Whether news in a thread is worth an alert. `None` if not, else why.
pub fn alert(rules: &[Rule], alerts: &Alerts, t: &Thread, now: i64) -> Option<&'static str> {
    let effect = effect(rules, t, now);
    if !alerts.enabled || !t.unread || effect.skipped_by.is_some() || effect.muted {
        return None;
    }
    if t.snoozed_until.is_some_and(|until| until as i64 > now) {
        return None;
    }
    match &*t.reason {
        "review_requested" if alerts.review_requests => Some("Review requested"),
        "mention" if alerts.mentions => Some("You were mentioned"),
        "team_mention" if alerts.mentions => Some("Your team was mentioned"),
        "ci_activity" if alerts.failed_checks && t.title.contains("failed") => Some("Checks failed"),
        _ => effect.alerts.then_some("Matches your rule"),
    }
}

#[cfg(test)]
mod tests {
    use settings::When;

    use super::*;

    fn rule(then: Then, when: When) -> Rule {
        Rule { name: "bots".into(), enabled: true, when, then }
    }

    fn thread() -> Thread {
        Thread {
            repo: "acme/rocket".into(),
            kind: "PullRequest".into(),
            reason: "review_requested".into(),
            author: "dependabot[bot]".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
            unread: true,
            state: ItemState::Open,
            labels: vec!["deps".into()],
            checks: "failing".into(),
            ..Default::default()
        }
    }

    #[test]
    fn first_matching_group_wins() {
        let rules = ["Releases", "Other"].map(|s| rule(Then::Group(s.into()), When::default()));
        assert_eq!(effect(&rules, &thread(), 0).group.as_deref(), Some("Releases"));
        assert_eq!(action(&rules[0].then), r#"Put in the group "Releases""#);
    }

    #[test]
    fn rules_combine_and_snooze_ends() {
        let start = time::parse("2026-01-01T00:00:00Z").unwrap();
        let bots = When { author: vec!["dependabot*".into()], ..Default::default() };
        let deps = When { label: vec!["deps".into()], checks: vec!["failing".into()], ..Default::default() };
        let kind = When { kind: vec!["pull_request".into()], ..Default::default() };
        let rules = [rule(Then::Snooze { hours: 2 }, bots), rule(Then::Highlight, deps), rule(Then::Mute, kind)];
        let early = effect(&rules, &thread(), start + 60);
        assert_eq!(early.skipped_by.as_deref(), Some("bots"));
        assert!(early.highlighted && early.muted);
        assert_eq!(effect(&rules, &thread(), start + 7201).skipped_by, None);
        let saved = Thread { saved: true, ..thread() };
        assert_eq!(effect(&rules, &saved, start).skipped_by, None);
    }

    #[test]
    fn alerts_follow_settings_and_rules() {
        let on = Alerts::default();
        assert_eq!(alert(&[], &on, &thread(), 0), Some("Review requested"));
        assert_eq!(alert(&[], &Alerts { review_requests: false, ..on.clone() }, &thread(), 0), None);
        assert_eq!(alert(&[], &on, &Thread { unread: false, ..thread() }, 0), None);
        let all = When::default();
        assert_eq!(alert(&[rule(Then::Mute, all.clone())], &on, &thread(), 0), None);
        let other = Thread { reason: "subscribed".into(), ..thread() };
        assert_eq!(alert(&[], &on, &other, 0), None);
        assert_eq!(alert(&[rule(Then::Alert, all)], &on, &other, 0), Some("Matches your rule"));
        assert_eq!(alert(&[], &on, &Thread { muted: true, saved: true, ..thread() }, 0), None);
        let ci = |title: &str| Thread { reason: "ci_activity".into(), title: title.into(), ..thread() };
        assert_eq!(alert(&[], &on, &ci("CI run failed for main"), 0), Some("Checks failed"));
        assert_eq!(alert(&[], &on, &ci("CI run succeeded for main"), 0), None);
    }
}
