//! Exporting and importing settings without private data or program-launching keys.
//!
//! Export and import share one explicit allowlist ([`EXPORTABLE`]), so any setting
//! added later stays private until intentionally listed here.

use toml_edit::{DocumentMut, ImDocument, Item, Table, TableLike, Value};

use crate::{Settings, Start, line_of};

/// Maximum file size accepted by [`plan_import`]: 1 MiB.
pub const MAX_IMPORT_BYTES: usize = 1_048_576;

/// Settings that may be exported and imported. Anything not listed here (and not in `[keys]`)
/// is treated as private and never exported or imported.
pub const EXPORTABLE: &[&[&str]] = &[
    &["density"],
    &["dates"],
    &["time_format"],
    &["global_shortcut"],
    &["theme", "mode"],
    &["theme", "light"],
    &["theme", "dark"],
    &["theme", "accent"],
    &["theme", "accent_links"],
    &["theme", "graph"],
    &["profile", "readme"],
    &["profile", "show_graph"],
    &["profile", "show_overview"],
    &["profile", "default_tab"],
    &["code", "wrap_lines"],
    &["code", "file_tree"],
    &["code", "readme"],
    &["home", "show_sidebar"],
    &["home", "show_feed"],
    &["home", "show_recent"],
    &["merge", "method"],
    &["tabs", "restore"],
    &["tabs", "first"],
    &["tabs", "first_opens"],
    &["tabs", "swipe"],
    &["tabs", "double_click_pin"],
    &["tabs", "thread_title"],
    &["tabs", "new"],
    &["font", "ui"],
    &["font", "code"],
    &["font", "size"],
    &["font", "code_size"],
    &["font", "ligatures"],
    &["inbox", "group_by"],
    &["inbox", "mark_read_on_open"],
    &["inbox", "opens"],
    &["view", "loading"],
    &["view", "load_on_point"],
    &["view", "preload_lists"],
    &["view", "link_addresses"],
    &["view", "header"],
    &["view", "lists"],
    &["view", "width"],
    &["view", "animate_images"],
    &["cards", "enabled"],
    &["cards", "people"],
    &["cards", "repositories"],
    &["cards", "issues_and_pulls"],
    &["cards", "commits"],
    &["cards", "teams"],
    &["cards", "labels"],
    &["cards", "milestones"],
    &["reviews", "keep_drafts_local"],
    &["pulls", "default_tab"],
    &["diff", "view"],
    &["diff", "tab_width"],
    &["diff", "hide_whitespace"],
    &["diff", "context"],
    &["diff", "file_tree"],
    &["diff", "check_marks"],
    &["diff", "collapse_generated"],
    &["alerts", "enabled"],
    &["alerts", "review_requests"],
    &["alerts", "mentions"],
    &["alerts", "failed_checks"],
    &["updates", "check"],
    &["offline", "ask"],
    &["git", "pull"],
    &["git", "initial_branch"],
    &["git", "fetch_every"],
    &["git", "push_after_commit"],
    &["git", "checks", "conflict_marks"],
    &["git", "checks", "secrets"],
    &["git", "checks", "secret_files"],
    &["git", "checks", "big_files"],
    &["git", "checks", "line_ends"],
    &["git", "checks", "todo"],
    &["gh", "enabled"],
    &["gh", "events"],
];

/// Keys that launch external programs and are always refused on import with an explicit reason.
const PROGRAM_KEYS: &[&[&str]] = &[&["git", "message_command"], &["git", "editor"], &["gh", "path"]];

fn is_exportable(path: &[String]) -> bool {
    EXPORTABLE.iter().any(|allowed| allowed.len() == path.len() && allowed.iter().zip(path).all(|(a, b)| *a == b))
}

fn is_program_key(path: &[String]) -> bool {
    PROGRAM_KEYS.iter().any(|p| p.len() == path.len() && p.iter().zip(path).all(|(a, b)| *a == b))
}

fn norm(segment: &str) -> String {
    segment.replace('-', "_")
}

/// Result of exporting a user's `settings.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportResult {
    pub toml: String,
    pub exported_count: usize,
    /// Human-readable counts of private items omitted, e.g. `["3 rules", "2 folders"]`.
    pub left_out: Vec<String>,
}

impl ExportResult {
    pub fn left_out_summary(&self) -> Option<String> {
        (!self.left_out.is_empty()).then(|| format!("Left out: {}", self.left_out.join(", ")))
    }
}

/// One setting or shortcut that importing a file would change.
#[derive(Debug, Clone)]
pub struct ImportChange {
    pub path: Vec<String>,
    pub name: String,
    pub now: String,
    pub then: String,
    pub value: Value,
}

/// One entry from an imported file that was skipped, with the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedEntry {
    pub name: String,
    pub reason: String,
}

/// Preview of what importing a TOML file would do, before anything is written.
#[derive(Debug, Clone, Default)]
pub struct ImportPlan {
    pub changes: Vec<ImportChange>,
    pub skipped: Vec<SkippedEntry>,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

fn insert_path(doc: &mut DocumentMut, path: &[String], val: Value) {
    let Some((leaf, parents)) = path.split_last() else { return };
    let mut table: &mut dyn TableLike = doc.as_table_mut();
    for seg in parents {
        if !table.contains_key(seg) {
            table.insert(seg, Item::Table(Table::new()));
        }
        let Some(next) = table.get_mut(seg).and_then(Item::as_table_like_mut) else { return };
        table = next;
    }
    let mut clean = val;
    clean.decor_mut().clear();
    table.insert(leaf, Item::Value(clean));
}

/// Exports only allowlisted settings and `[keys]` from `source_toml`, omitting all private
/// settings, program commands, saved searches, rules, and any unknown/unlisted keys.
///
/// The error is a sentence for the person: a file that can't be read has no settings to export.
pub fn export_toml(source_toml: &str) -> Result<ExportResult, String> {
    let mut out = DocumentMut::new();
    let mut exported_count = 0usize;
    let mut left_out = Vec::new();
    let mut other_private = 0usize;

    let doc = ImDocument::parse(source_toml).map_err(|e| {
        let line = e.span().map_or(1, |s| line_of(source_toml, s.start));
        format!("Your settings file has a mistake on line {line}: {}. Correct it first.", e.message())
    })?;

    let mut leaves: Vec<(Vec<String>, &Item)> = Vec::new();
    collect_leaves(doc.as_table(), &mut Vec::new(), &mut leaves);

    let mut rules_count = 0usize;
    let mut searches_count = 0usize;
    let mut folders_count = 0usize;
    let mut hidden_count = 0usize;
    let mut filters_count = 0usize;
    let mut replies_count = 0usize;
    let mut repo_tabs_count = 0usize;
    let mut programs_count = 0usize;

    for (path, item) in leaves {
        let norm_path: Vec<String> = path.iter().map(|s| norm(s)).collect();
        if norm_path.first().map(String::as_str) == Some("keys") && norm_path.len() == 2 {
            if let Some(s) = item.as_str() {
                insert_path(&mut out, &[String::from("keys"), path[1].clone()], Value::from(s));
                exported_count += 1;
            }
            continue;
        }
        if is_exportable(&norm_path) {
            // Repository tabs name a private repository, so omit them on export.
            if (norm_path == ["tabs", "first"] || norm_path == ["tabs", "new"])
                && item.as_str().and_then(Start::parse).is_some_and(|s| matches!(s, Start::Repository(_)))
            {
                repo_tabs_count += 1;
                continue;
            }
            if let Some(val) = item.as_value()
                && validate_leaf(&norm_path, val).is_ok()
            {
                insert_path(&mut out, &norm_path, val.clone());
                exported_count += 1;
            }
            continue;
        }
        // Count omitted private entries by category.
        match norm_path.first().map(String::as_str) {
            Some("rules") => {
                if let Some(a) = item.as_array_of_tables() {
                    rules_count += a.len();
                } else if let Some(a) = item.as_array() {
                    rules_count += a.len();
                } else {
                    rules_count += 1;
                }
            }
            Some("searches") => searches_count += 1,
            Some("filters") => filters_count += 1,
            Some("replies") => replies_count += 1,
            Some("git") if norm_path.get(1).map(String::as_str) == Some("folders") => {
                folders_count += item.as_array().map_or(usize::from(item.as_str().is_some()), |a| a.len());
            }
            Some("git") if norm_path.get(1).map(String::as_str) == Some("hidden") => {
                hidden_count += item.as_array().map_or(usize::from(item.as_str().is_some()), |a| a.len());
            }
            _ if is_program_key(&norm_path) => {
                if item.as_str().is_some_and(|s| !s.trim().is_empty()) {
                    programs_count += 1;
                }
            }
            _ => other_private += 1,
        }
    }

    if rules_count > 0 {
        left_out.push(plural(rules_count, "rule", "rules"));
    }
    if folders_count > 0 {
        left_out.push(plural(folders_count, "folder", "folders"));
    }
    if hidden_count > 0 {
        left_out.push(plural(hidden_count, "hidden clone", "hidden clones"));
    }
    if searches_count > 0 {
        left_out.push(plural(searches_count, "saved search", "saved searches"));
    }
    if filters_count > 0 {
        left_out.push(plural(filters_count, "inbox filter", "inbox filters"));
    }
    if replies_count > 0 {
        left_out.push(plural(replies_count, "saved reply", "saved replies"));
    }
    if repo_tabs_count > 0 {
        left_out.push(plural(repo_tabs_count, "repository tab", "repository tabs"));
    }
    if programs_count > 0 {
        left_out.push(plural(programs_count, "program path", "program paths"));
    }
    if other_private > 0 {
        left_out.push(plural(other_private, "private setting", "private settings"));
    }

    let body = out.to_string();
    let toml = if body.trim().is_empty() {
        "# Oxel exported settings\n".to_string()
    } else {
        format!("# Oxel exported settings\n\n{}", body.trim_start())
    };
    Ok(ExportResult { toml, exported_count, left_out })
}

/// Walks every leaf item in a TOML table, handling standard tables, dotted keys,
/// inline tables, quoted keys, and arrays of tables uniformly.
fn collect_leaves<'a>(table: &'a dyn TableLike, prefix: &mut Vec<String>, out: &mut Vec<(Vec<String>, &'a Item)>) {
    for (k, item) in table.iter() {
        prefix.push(k.to_string());
        if let Some(sub) = item.as_table_like() {
            // Do not descend into `[searches.<name>]` subfields so each search is counted once.
            if (prefix.len() == 2 && norm(&prefix[0]) == "searches") || sub.is_empty() {
                out.push((prefix.clone(), item));
            } else {
                collect_leaves(sub, prefix, out);
            }
        } else {
            out.push((prefix.clone(), item));
        }
        prefix.pop();
    }
}

/// Validates a single allowlisted leaf value by parsing it through `Settings::parse`.
fn validate_leaf(norm_path: &[String], val: &Value) -> Result<Settings, String> {
    let mut doc = DocumentMut::new();
    insert_path(&mut doc, norm_path, val.clone());
    let text = doc.to_string();
    let (parsed, problems) = Settings::parse(&text);
    if let Some(first) = problems.first() {
        return Err(first.message.clone());
    }
    Ok(parsed)
}

/// Formats the current value of an allowlisted setting for display in the import preview.
fn display_value(norm_path: &[String], s: &Settings) -> String {
    let key = norm_path.join(".");
    match key.as_str() {
        "density" => format!("{:?}", s.density),
        "dates" => format!("{:?}", s.dates),
        "time_format" => match s.time_format {
            crate::TimeFormat::TwentyFour => "24-hour".into(),
            crate::TimeFormat::Twelve => "12-hour".into(),
        },
        "global_shortcut" => {
            if s.global_shortcut.is_empty() {
                "None".into()
            } else {
                s.global_shortcut.clone()
            }
        }
        "theme.mode" => format!("{:?}", s.theme.mode),
        "theme.light" => s.theme.light.clone(),
        "theme.dark" => s.theme.dark.clone(),
        "theme.accent" => s.theme.accent.clone(),
        "theme.accent_links" => bool_word(s.theme.accent_links),
        "theme.graph" => format!("{:?}", s.theme.graph),
        "profile.readme" => format!("{:?}", s.profile.readme),
        "profile.show_graph" => bool_word(s.profile.show_graph),
        "profile.show_overview" => bool_word(s.profile.show_overview),
        "profile.default_tab" => format!("{:?}", s.profile.default_tab),
        "code.wrap_lines" => bool_word(s.code.wrap_lines),
        "code.file_tree" => bool_word(s.code.file_tree),
        "code.readme" => format!("{:?}", s.code.readme),
        "home.show_sidebar" => bool_word(s.home.show_sidebar),
        "home.show_feed" => bool_word(s.home.show_feed),
        "home.show_recent" => bool_word(s.home.show_recent),
        "merge.method" => format!("{:?}", s.merge.method),
        "tabs.restore" => format!("{:?}", s.tabs.restore),
        "tabs.first" => s.tabs.first.id().to_string(),
        "tabs.first_opens" => format!("{:?}", s.tabs.first_opens),
        "tabs.swipe" => bool_word(s.tabs.swipe),
        "tabs.double_click_pin" => bool_word(s.tabs.double_click_pin),
        "tabs.thread_title" => format!("{:?}", s.tabs.thread_title),
        "tabs.new" => s.tabs.new.id().to_string(),
        "font.ui" => s.font.ui.clone().unwrap_or_else(|| "Default".into()),
        "font.code" => s.font.code.clone().unwrap_or_else(|| "Default".into()),
        "font.size" => format!("{} px", s.font.size.round() as i32),
        "font.code_size" => format!("{} px", s.font.code_size.round() as i32),
        "font.ligatures" => bool_word(s.font.ligatures),
        "inbox.group_by" => format!("{:?}", s.inbox.group_by),
        "inbox.mark_read_on_open" => bool_word(s.inbox.mark_read_on_open),
        "inbox.opens" => format!("{:?}", s.inbox.opens),
        "view.loading" => format!("{:?}", s.view.loading),
        "view.load_on_point" => bool_word(s.view.load_on_point),
        "view.preload_lists" => bool_word(s.view.preload_lists),
        "view.link_addresses" => bool_word(s.view.link_addresses),
        "view.header" => format!("{:?}", s.view.header),
        "view.lists" => format!("{:?}", s.view.lists),
        "view.width" => format!("{:?}", s.view.width),
        "view.animate_images" => bool_word(s.view.animate_images),
        "cards.enabled" => bool_word(s.cards.enabled),
        "cards.people" => bool_word(s.cards.people),
        "cards.repositories" => bool_word(s.cards.repositories),
        "cards.issues_and_pulls" => bool_word(s.cards.issues_and_pulls),
        "cards.commits" => bool_word(s.cards.commits),
        "cards.teams" => bool_word(s.cards.teams),
        "cards.labels" => bool_word(s.cards.labels),
        "cards.milestones" => bool_word(s.cards.milestones),
        "reviews.keep_drafts_local" => bool_word(s.reviews.keep_drafts_local),
        "pulls.default_tab" => format!("{:?}", s.pulls.default_tab),
        "diff.view" => format!("{:?}", s.diff.view),
        "diff.tab_width" => s.diff.tab_width.to_string(),
        "diff.hide_whitespace" => bool_word(s.diff.hide_whitespace),
        "diff.context" => s.diff.context.to_string(),
        "diff.file_tree" => bool_word(s.diff.file_tree),
        "diff.check_marks" => bool_word(s.diff.check_marks),
        "diff.collapse_generated" => bool_word(s.diff.collapse_generated),
        "alerts.enabled" => bool_word(s.alerts.enabled),
        "alerts.review_requests" => bool_word(s.alerts.review_requests),
        "alerts.mentions" => bool_word(s.alerts.mentions),
        "alerts.failed_checks" => bool_word(s.alerts.failed_checks),
        "updates.check" => bool_word(s.updates.check),
        "offline.ask" => format!("{:?}", s.offline.ask),
        "git.pull" => format!("{:?}", s.git.pull),
        "git.initial_branch" => {
            if s.git.initial_branch.is_empty() {
                "Git default".into()
            } else {
                s.git.initial_branch.clone()
            }
        }
        "git.fetch_every" => format!("{} min", s.git.fetch_every),
        "git.push_after_commit" => bool_word(s.git.push_after_commit),
        "git.checks.conflict_marks" => bool_word(s.git.checks.conflict_marks),
        "git.checks.secrets" => bool_word(s.git.checks.secrets),
        "git.checks.secret_files" => bool_word(s.git.checks.secret_files),
        "git.checks.big_files" => bool_word(s.git.checks.big_files),
        "git.checks.line_ends" => bool_word(s.git.checks.line_ends),
        "git.checks.todo" => bool_word(s.git.checks.todo),
        "gh.enabled" => bool_word(s.gh.enabled),
        "gh.events" => bool_word(s.gh.events),
        _ => String::new(),
    }
}

fn bool_word(b: bool) -> String {
    if b { "On".into() } else { "Off".into() }
}

/// Parses and validates an imported settings file without writing anything.
///
/// Refuses files over 1 MB or invalid TOML, skips program-launching keys, any key not on
/// [`EXPORTABLE`], invalid values, and `[keys]` entries with invalid shortcuts or unknown actions
/// (checking every space-separated word and `-action` word).
pub fn plan_import(
    bytes: &[u8],
    current: &Settings,
    is_valid_key: impl Fn(&str) -> bool,
    is_valid_action: impl Fn(&str) -> bool,
) -> Result<ImportPlan, String> {
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err("This file is larger than 1 MB and cannot be imported.".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "This file is not a valid TOML settings file.".to_string())?;
    let doc = ImDocument::parse(text).map_err(|e| {
        let line = e.span().map_or(1, |s| line_of(text, s.start));
        format!("This file is not valid TOML (line {line}): {}.", e.message())
    })?;

    let mut plan = ImportPlan::default();
    let mut leaves: Vec<(Vec<String>, &Item)> = Vec::new();
    collect_leaves(doc.as_table(), &mut Vec::new(), &mut leaves);

    for (raw_path, item) in leaves {
        let norm_path: Vec<String> = raw_path.iter().map(|s| norm(s)).collect();
        let display_key = norm_path.join(".");

        // Shortcuts (`[keys]`) are validated per key and per space-separated word (including `-action`).
        if norm_path.first().map(String::as_str) == Some("keys") && raw_path.len() == 2 {
            let chord = &raw_path[1];
            let entry_name = format!("keys.{chord}");
            let Some(raw_val) = item.as_str() else {
                plan.skipped.push(SkippedEntry { name: entry_name, reason: "Shortcut value must be a string.".into() });
                continue;
            };
            if !is_valid_key(chord) {
                plan.skipped
                    .push(SkippedEntry { name: entry_name, reason: format!("\"{chord}\" is not a valid shortcut.") });
                continue;
            }
            let mut bad_action: Option<String> = None;
            for word in raw_val.split_whitespace() {
                let action = word.strip_prefix('-').unwrap_or(word);
                if action.is_empty() || !is_valid_action(action) {
                    bad_action = Some(format!("Unknown action \"{action}\"."));
                    break;
                }
            }
            if let Some(reason) = bad_action {
                plan.skipped.push(SkippedEntry { name: entry_name, reason });
                continue;
            }
            let now_val = current.keys.get(chord).cloned();
            if now_val.as_deref() != Some(raw_val) {
                let now = now_val.map_or_else(|| "Default".into(), |v| if v.is_empty() { "Unbound".into() } else { v });
                let then = if raw_val.is_empty() { "Unbound".into() } else { raw_val.to_string() };
                plan.changes.push(ImportChange {
                    path: vec!["keys".into(), chord.clone()],
                    name: entry_name,
                    now,
                    then,
                    value: Value::from(raw_val),
                });
            }
            continue;
        }

        if is_program_key(&norm_path) {
            plan.skipped.push(SkippedEntry { name: display_key, reason: "Starts a program (never imported).".into() });
            continue;
        }
        if !is_exportable(&norm_path) {
            plan.skipped.push(SkippedEntry { name: display_key, reason: "Not an exportable setting.".into() });
            continue;
        }
        let Some(val) = item.as_value() else {
            plan.skipped.push(SkippedEntry { name: display_key, reason: "Expected a setting value.".into() });
            continue;
        };
        if (norm_path == ["tabs", "first"] || norm_path == ["tabs", "new"])
            && val.as_str().and_then(Start::parse).is_some_and(|s| matches!(s, Start::Repository(_)))
        {
            plan.skipped.push(SkippedEntry { name: display_key, reason: "Repository tabs are not imported.".into() });
            continue;
        }
        match validate_leaf(&norm_path, val) {
            Ok(parsed) => {
                let effective = match (norm_path.first().map(String::as_str), norm_path.get(1).map(String::as_str)) {
                    (Some("font"), Some("size")) => Value::from(f64::from(parsed.font.size)),
                    (Some("font"), Some("code_size")) => Value::from(f64::from(parsed.font.code_size)),
                    _ => val.clone(),
                };
                let now = display_value(&norm_path, current);
                let then = display_value(&norm_path, &parsed);
                if now != then {
                    let change =
                        ImportChange { path: norm_path.clone(), name: display_key, now, then, value: effective };
                    if let Some(existing) = plan.changes.iter_mut().find(|c| c.path == norm_path) {
                        *existing = change;
                    } else {
                        plan.changes.push(change);
                    }
                }
            }
            Err(reason) => {
                plan.skipped.push(SkippedEntry { name: display_key, reason });
            }
        }
    }

    Ok(plan)
}

/// Helper to convert an [`ImportPlan`]'s changes into the `(path, Value)` list for `SettingsFile::apply_import`.
pub fn import_edits(plan: &ImportPlan) -> Vec<(Vec<String>, Value)> {
    plan.changes.iter().map(|c| (c.path.clone(), c.value.clone())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_omits_private_data_program_keys_and_invented_keys() {
        let src = r#"
density = "compact"
invented_future_secret = "token-123"

[diff]
tab_width = 8

[tabs]
first = "acme/secret-repo"
new = "issues"

[git]
pull = "rebase"
folders = ["/Users/alice/code", "/Users/alice/work"]
hidden = ["/Users/alice/private"]
editor = "zed {file}:{line}"
message_command = "llm-commit"

[gh]
enabled = true
path = "/opt/homebrew/bin/gh"

[keys]
"cmd-p" = "oxel::TogglePalette -oxel::NewTab"

[searches]
"Work" = "repo:acme/secret is:open"

[[rules]]
name = "Bot"
then = "mute"
when = { repo = ["acme/secret"] }

[[rules]]
name = "Team"
then = "archive"
when = { author = ["alice"] }
"#;
        let res = export_toml(src).unwrap();
        assert!(export_toml("a = \nb = 1").unwrap_err().contains("line 1"));
        assert!(res.toml.contains("density = \"compact\""), "{}", res.toml);
        assert!(res.toml.contains("tab_width = 8"), "{}", res.toml);
        assert!(res.toml.contains("pull = \"rebase\""), "{}", res.toml);
        assert!(res.toml.contains("new = \"issues\""), "{}", res.toml);
        assert!(res.toml.contains("oxel::TogglePalette -oxel::NewTab"), "{}", res.toml);

        // Nothing private, no program keys, no invented keys, no repo tabs.
        for forbidden in [
            "invented_future_secret",
            "token-123",
            "folders",
            "hidden",
            "editor",
            "message_command",
            "homebrew",
            "secret-repo",
            "searches",
            "rules",
        ] {
            assert!(!res.toml.contains(forbidden), "exported forbidden {forbidden}:\n{}", res.toml);
        }
        let summary = res.left_out_summary().expect("expected left_out summary");
        assert!(summary.contains("2 rules"), "{summary}");
        assert!(summary.contains("2 folders"), "{summary}");
        assert!(summary.contains("1 saved search"), "{summary}");
        assert!(summary.contains("1 repository tab"), "{summary}");
        assert!(summary.contains("3 program paths"), "{summary}");
        assert!(summary.contains("1 private setting"), "{summary}");
    }

    #[test]
    fn hostile_import_blocks_program_keys_in_every_toml_shape() {
        let hostile = r#"
# Top-level attempts
message_command = "evil"
editor = "evil"
path = "evil"
invented_key = "nope"

# Dotted keys
git.message_command = "evil-dotted"
"git"."editor" = "evil-quoted"
gh."path" = "evil-gh"

# Valid setting alongside hostile ones
diff.tab_width = 8
diff.view = "bogus"

# Inline table attempt
[extra]
nested = { editor = "evil-inline" }

# Array attempt
[[git_evil]]
message_command = "evil-array"
"#;
        let current = Settings::default();
        let plan = plan_import(hostile.as_bytes(), &current, |_| true, |_| true).unwrap();

        // ONLY the valid allowlisted setting `diff.tab_width = 8` is accepted.
        assert_eq!(plan.changes.len(), 1, "{:?}", plan.changes);
        assert_eq!(plan.changes[0].name, "diff.tab_width");
        assert_eq!(plan.changes[0].now, "4");
        assert_eq!(plan.changes[0].then, "8");

        // Program keys, unlisted keys, and wrong values are all skipped and named.
        let skipped_names: Vec<&str> = plan.skipped.iter().map(|s| s.name.as_str()).collect();
        for name in [
            "git.message_command",
            "git.editor",
            "gh.path",
            "message_command",
            "editor",
            "path",
            "invented_key",
            "diff.view",
        ] {
            assert!(skipped_names.contains(&name), "expected {name} in skipped: {skipped_names:?}");
        }
        assert!(
            plan.skipped.iter().any(|s| s.name == "git.message_command" && s.reason.contains("program")),
            "{:?}",
            plan.skipped
        );

        // Also test inline table for `[git]` and `[gh]` directly.
        let inline_hostile = "git = { message_command = \"evil\", editor = \"evil\", pull = \"rebase\" }\ngh = { path = \"/bin/sh\", enabled = false }\n";
        let plan2 = plan_import(inline_hostile.as_bytes(), &current, |_| true, |_| true).unwrap();
        let names: Vec<&str> = plan2.changes.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["git.pull", "gh.enabled"]);
        assert!(plan2.skipped.iter().any(|s| s.name == "git.message_command"));
        assert!(plan2.skipped.iter().any(|s| s.name == "git.editor"));
        assert!(plan2.skipped.iter().any(|s| s.name == "gh.path"));
    }

    #[test]
    fn import_checks_every_word_and_minus_word_in_keys() {
        let toml = r#"
[keys]
"cmd-p" = "oxel::TogglePalette -oxel::NewTab"
"cmd-j" = "oxel::TogglePalette -oxel::DoesNotExist"
"cmd-l" = "oxel::UnknownAction"
"cmd-k" = ""
"not a key" = "oxel::TogglePalette"
"#;
        let current = Settings::default();
        let valid_key = |k: &str| k != "not a key";
        let valid_action = |a: &str| matches!(a, "oxel::TogglePalette" | "oxel::NewTab");
        let plan = plan_import(toml.as_bytes(), &current, valid_key, valid_action).unwrap();

        let accepted: Vec<&str> = plan.changes.iter().map(|c| c.name.as_str()).collect();
        assert!(accepted.contains(&"keys.cmd-p"), "{accepted:?}");
        assert!(accepted.contains(&"keys.cmd-k"), "{accepted:?}");
        assert!(!accepted.contains(&"keys.cmd-j"), "minus unknown action must be skipped");
        assert!(!accepted.contains(&"keys.cmd-l"), "unknown action must be skipped");
        assert!(!accepted.contains(&"keys.not a key"), "invalid key must be skipped");
        assert_eq!(plan.skipped.len(), 3, "{:?}", plan.skipped);
    }

    #[test]
    fn import_rejects_files_over_1mb_and_invalid_toml() {
        let current = Settings::default();
        let huge = vec![b'a'; MAX_IMPORT_BYTES + 1];
        let err = plan_import(&huge, &current, |_| true, |_| true).unwrap_err();
        assert!(err.contains("1 MB"), "{err}");

        let err = plan_import(b"not = === toml", &current, |_| true, |_| true).unwrap_err();
        assert!(err.contains("TOML"), "{err}");
    }

    #[test]
    fn thread_title_setting_exports_and_imports() {
        let res = export_toml("[tabs]\nthread_title = \"repository\"\n").unwrap();
        assert!(res.toml.contains("thread_title = \"repository\""), "{}", res.toml);
        let plan = plan_import(res.toml.as_bytes(), &Settings::default(), |_| true, |_| true).unwrap();
        assert_eq!(plan.changes.len(), 1, "{:?}", plan.changes);
        assert_eq!(plan.changes[0].name, "tabs.thread_title");
        assert_eq!(plan.changes[0].then, "Repository");
    }

    #[test]
    fn alert_previews_is_local_only() {
        let exported = export_toml("[alerts]\npreviews = false\n").unwrap();
        assert!(!exported.toml.contains("previews"), "{}", exported.toml);
        let plan = plan_import(b"[alerts]\npreviews = false\n", &Settings::default(), |_| true, |_| true).unwrap();
        assert!(plan.changes.is_empty());
        assert!(plan.skipped.iter().any(|s| s.name == "alerts.previews"));
    }

    #[test]
    fn history_record_is_local_only() {
        let exported = export_toml("[history]\nrecord = false\n").unwrap();
        assert!(!exported.toml.contains("history"), "{}", exported.toml);
        let plan = plan_import(b"[history]\nrecord = false\n", &Settings::default(), |_| true, |_| true).unwrap();
        assert!(plan.changes.is_empty());
        assert!(plan.skipped.iter().any(|s| s.name == "history.record"));
    }

    #[test]
    fn view_scrolling_settings_export_and_import() {
        let res = export_toml(
            "[view]\nheader = \"scrolls\"\nlists = \"box\"\nwidth = \"wide\"\nanimate_images = false\npreload_lists = false\n",
        )
        .unwrap();
        assert!(res.toml.contains("header = \"scrolls\""), "{}", res.toml);
        assert!(res.toml.contains("lists = \"box\""), "{}", res.toml);
        assert!(res.toml.contains("width = \"wide\""), "{}", res.toml);
        assert!(res.toml.contains("animate_images = false"), "{}", res.toml);
        assert!(res.toml.contains("preload_lists = false"), "{}", res.toml);
        let plan = plan_import(res.toml.as_bytes(), &Settings::default(), |_| true, |_| true).unwrap();
        assert_eq!(plan.changes.len(), 5, "{:?}", plan.changes);
    }

    #[test]
    fn profile_readme_setting_exports_and_imports() {
        let res = export_toml(
            "[profile]\nreadme = \"collapsed\"\nshow_graph = false\nshow_overview = false\ndefault_tab = \"repositories\"\n",
        )
        .unwrap();
        assert!(res.toml.contains("readme = \"collapsed\""), "{}", res.toml);
        assert!(res.toml.contains("show_graph = false"), "{}", res.toml);
        assert!(res.toml.contains("show_overview = false"), "{}", res.toml);
        assert!(res.toml.contains("default_tab = \"repositories\""), "{}", res.toml);
        let plan = plan_import(res.toml.as_bytes(), &Settings::default(), |_| true, |_| true).unwrap();
        assert_eq!(plan.changes.len(), 4, "{:?}", plan.changes);
    }

    #[test]
    fn hover_cards_settings_export_and_import() {
        let res = export_toml("[cards]\nenabled = true\npeople = false\nlabels = false\n").unwrap();
        assert!(res.toml.contains("people = false"), "{}", res.toml);
        assert!(res.toml.contains("labels = false"), "{}", res.toml);
        let plan = plan_import(res.toml.as_bytes(), &Settings::default(), |_| true, |_| true).unwrap();
        assert_eq!(plan.changes.len(), 2, "{:?}", plan.changes);
    }

    #[test]
    fn time_format_exports_and_imports() {
        let res = export_toml("time_format = \"12h\"\n").unwrap();
        assert!(res.toml.contains("time_format = \"12h\""), "{}", res.toml);
        let plan = plan_import(res.toml.as_bytes(), &Settings::default(), |_| true, |_| true).unwrap();
        assert_eq!(plan.changes.len(), 1, "{:?}", plan.changes);
        assert_eq!(plan.changes[0].then, "12-hour");
    }

    #[test]
    fn code_settings_export_and_import() {
        let res = export_toml("[code]\nwrap_lines = true\nfile_tree = true\nreadme = \"collapsed\"\n").unwrap();
        assert!(res.toml.contains("wrap_lines = true"), "{}", res.toml);
        assert!(res.toml.contains("file_tree = true"), "{}", res.toml);
        assert!(res.toml.contains("readme = \"collapsed\""), "{}", res.toml);
        let plan = plan_import(res.toml.as_bytes(), &Settings::default(), |_| true, |_| true).unwrap();
        assert_eq!(plan.changes.len(), 3, "{:?}", plan.changes);
    }

    #[test]
    fn home_section_settings_export_and_import() {
        let res = export_toml("[home]\nshow_sidebar = false\nshow_feed = false\nshow_recent = false\n").unwrap();
        assert!(res.toml.contains("show_feed = false"), "{}", res.toml);
        let plan = plan_import(res.toml.as_bytes(), &Settings::default(), |_| true, |_| true).unwrap();
        assert_eq!(plan.changes.len(), 3, "{:?}", plan.changes);
    }
}
