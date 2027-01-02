use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use settings::{
    Dates, Density, DiffView, Graph, GroupBy, Mode, Rule, Settings, SettingsError, SettingsFile, Start, Subject,
    TEMPLATE, Then, When,
};

static DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);
impl TempDir {
    fn new(label: &str) -> Self {
        let id = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("oxel-settings-test-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn wait_change(rx: &async_channel::Receiver<()>, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if rx.try_recv().is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn links_take_the_accent_only_when_asked() {
    let (on, problems) = Settings::parse("[theme]\naccent = \"purple\"\naccent_links = true");
    assert!(on.theme.accent_links && problems.is_empty());
    let (wrong, problems) = Settings::parse("[theme]\naccent = \"purple\"\naccent_links = \"yes\"");
    assert!(!wrong.theme.accent_links && wrong.theme.accent == "purple");
    assert_eq!(problems.len(), 1);
    assert_eq!((problems[0].line, &*problems[0].message), (3, "theme.accent_links must be true or false."));
}

#[test]
fn contribution_graph_style_is_parsed_validated_and_edited() {
    let (s, probs) = Settings::parse("[theme]\ngraph = \"gitlab\"");
    assert!(probs.is_empty(), "{probs:?}");
    assert_eq!(s.theme.graph, Graph::Gitlab);

    let (wrong, probs) = Settings::parse("[theme]\ngraph = \"bitbucket\"");
    assert_eq!(wrong.theme.graph, Graph::Github);
    assert_eq!(probs.len(), 1);
    assert_eq!(probs[0].line, 2);
    assert_eq!(probs[0].message, "theme.graph is \"bitbucket\". Use \"github\" or \"gitlab\".");

    let tmp = TempDir::new("graph");
    let path = tmp.path().join("settings.toml");
    let file = SettingsFile::open(path.clone());
    file.edit(&["theme", "graph"], "gitlab").unwrap();
    let text = fs::read_to_string(&path).unwrap();
    let (reloaded, probs) = Settings::parse(&text);
    assert!(probs.is_empty(), "{probs:?}");
    assert_eq!(reloaded.theme.graph, Graph::Gitlab);
    assert_eq!(file.current().0.theme.graph, Graph::Gitlab);
}

#[test]
fn gh_is_used_unless_told_otherwise() {
    assert!(Settings::default().gh.enabled);
    assert!(!Settings::default().gh.events, "it makes a subscription on GitHub");
    let (s, problems) = Settings::parse("[gh]\nevents = \"yes\"");
    assert!(!s.gh.events && problems.len() == 1);
    assert!(Settings::parse("[gh]\nevents = true").0.gh.events);
    let (s, problems) = Settings::parse("[gh]\nenabled = false\npath = \"~/bin/gh\"");
    assert!(!s.gh.enabled && s.gh.path == "~/bin/gh" && problems.is_empty());
    let (s, problems) = Settings::parse("[gh]\nenabled = \"no\"");
    assert!(s.gh.enabled && problems.len() == 1);
}

#[test]
fn fetching_by_itself_can_be_slower_or_off() {
    let every = |text: &str| {
        let (s, problems) = Settings::parse(text);
        (s.git.fetch_every, problems.len())
    };
    assert_eq!(every(""), (10, 0));
    assert_eq!(every("[git]\nfetch_every = 0"), (0, 0));
    assert_eq!(every("[git]\nfetch_every = 45"), (45, 0));
    assert_eq!(every("[git]\nfetch_every = -1"), (10, 1));
    assert_eq!(every("[git]\nfetch_every = \"often\""), (10, 1));
}

#[test]
fn defaults_and_missing_file_not_created() {
    let (s, probs) = Settings::parse("");
    assert!(probs.is_empty());
    assert_eq!(s.theme.mode, Mode::System);
    assert_eq!(s.theme.light, "light");
    assert_eq!(s.theme.dark, "dark");
    assert_eq!(s.theme.accent, "default");
    assert!(!s.theme.accent_links);
    assert_eq!(s.theme.graph, Graph::Github);
    assert_eq!((s.tabs.first, s.tabs.new), (Start::Inbox, Start::Home));
    assert_eq!(s.font.ui, None);
    assert_eq!(s.font.code, None);
    assert_eq!(s.font.size, 14.0);
    assert_eq!(s.font.code_size, 12.0);
    assert!(s.font.ligatures);
    assert_eq!(s.density, Density::Comfortable);
    assert_eq!(s.inbox.group_by, GroupBy::Date);
    assert!(s.inbox.mark_read_on_open);
    assert!(!s.reviews.keep_drafts_local);
    assert!(s.alerts.enabled);
    assert!(s.alerts.review_requests);
    assert!(s.alerts.mentions);
    assert!(s.alerts.failed_checks);
    assert!(s.keys.is_empty());
    assert!(s.rules.is_empty());
    assert!(s.updates.check);

    let tmp = TempDir::new("missing");
    let path = tmp.path().join("nested/settings.toml");
    let sf = SettingsFile::open(path.clone());
    assert_eq!(sf.path(), path);
    assert!(!path.exists());
    let (cur, cur_probs) = sf.current();
    assert_eq!(cur, Settings::default());
    assert!(cur_probs.is_empty());
}

#[test]
fn template_uncommented_is_valid() {
    let uncommented: String = TEMPLATE
        .lines()
        .map(|line| {
            if line.starts_with("##") {
                line.to_string()
            } else if let Some(rest) = line.strip_prefix("# ") {
                rest.to_string()
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");

    let (s, probs) = Settings::parse(&uncommented);
    assert!(probs.is_empty(), "TEMPLATE problems: {probs:?}\n{uncommented}");
    assert_eq!(s.theme.mode, Mode::System);
    assert_eq!(s.font.size, 14.0);
    assert_eq!(s.font.code_size, 12.0);
    assert!(s.font.ligatures);
    assert_eq!(s.density, Density::Comfortable);
    assert_eq!(s.inbox.group_by, GroupBy::Date);
    assert!(s.inbox.mark_read_on_open);
    assert!(!s.reviews.keep_drafts_local);
    assert!(s.alerts.enabled);
    assert!(s.updates.check);
    assert_eq!(s.keys.get("cmd-k").map(String::as_str), Some("oxel::TogglePalette"));
    assert_eq!(s.rules.len(), 1);
    assert_eq!(s.rules[0].then, Then::Mute);
}

#[test]
fn tabs_start_with_a_place_or_a_repository() {
    let (s, probs) = Settings::parse("[tabs]\nfirst = \"rust-lang/rust.vim\"\nnew = \"pull-requests\"");
    assert!(probs.is_empty(), "{probs:?}");
    assert_eq!(s.tabs.first, Start::Repository("rust-lang/rust.vim".into()));
    assert_eq!(s.tabs.new, Start::PullRequests);
    for place in Start::PLACES {
        assert_eq!(Start::parse(place.id()), Some(place));
    }
    for wrong in ["\"\"", "\"rust\"", "\"a/b/c\"", "\"/b\"", "\"a/\"", "\"a b/c\"", "7"] {
        let (s, probs) = Settings::parse(&format!("[tabs]\nfirst = {wrong}\nnew = {wrong}"));
        assert_eq!((s.tabs.first, s.tabs.new), (Start::Inbox, Start::Home), "{wrong}");
        assert_eq!(probs.len(), 2, "{wrong}");
    }
}

#[test]
fn wrong_values_keep_defaults_and_other_fields() {
    let input = r#"
density = 99

[theme]
mode = "drak"
light = 42
dark = "nord"

[font]
ui = true
code = "JetBrains Mono"
size = "huge"
code_size = 50

[inbox]
group_by = "author"
mark_read_on_open = "nope"

[reviews]
keep_drafts_local = "nope"

[alerts]
enabled = false
mentions = "yes"

[updates]
check = 123

[keys]
"cmd-k" = ""
"cmd-j" = 7

[[rules]]
name = "bad action"
then = "explode"

[[rules]]
name = "bad snooze"
then = { snooze = { hours = -5 } }

[[rules]]
name = "good rule"
when = { repo = ["rust-lang/*", 123], title = "RFC" }
then = { snooze = { hours = 4 } }
"#;
    let (s, probs) = Settings::parse(input);
    assert_eq!(s.density, Density::Comfortable);
    assert_eq!(s.theme.mode, Mode::System);
    assert_eq!(s.theme.light, "light");
    assert_eq!(s.theme.dark, "nord");
    assert_eq!(s.font.ui, None);
    assert_eq!(s.font.code.as_deref(), Some("JetBrains Mono"));
    assert_eq!(s.font.size, 14.0);
    assert_eq!(s.font.code_size, 24.0); // clamped
    assert_eq!(s.inbox.group_by, GroupBy::Date);
    assert!(s.inbox.mark_read_on_open);
    assert!(!s.reviews.keep_drafts_local);
    assert!(!s.alerts.enabled);
    assert!(s.alerts.mentions);
    assert!(s.updates.check);
    assert_eq!(s.keys.get("cmd-k").map(String::as_str), Some(""));
    assert!(!s.keys.contains_key("cmd-j"));
    assert_eq!(s.rules.len(), 1);
    assert_eq!(s.rules[0].name, "good rule");
    assert_eq!(s.rules[0].when.repo, vec!["rust-lang/*"]);
    assert_eq!(s.rules[0].then, Then::Snooze { hours: 4 });

    let mode_prob = probs.iter().find(|p| p.message.contains("theme.mode")).expect("theme.mode problem");
    assert_eq!(mode_prob.message, "theme.mode is \"drak\". Use \"system\", \"light\" or \"dark\".");
    assert_eq!(mode_prob.line, 5);
    assert!(probs.len() >= 11, "expected problems for every bad field, got {probs:?}");
}

#[test]
fn font_size_clamping_and_kebab_case() {
    let (s, probs) = Settings::parse(
        r#"
density = "compact"
[font]
size = 4
code-size = 2.5
[inbox]
group-by = "repository"
mark-read-on-open = false
[reviews]
keep-drafts-local = true
[alerts]
review-requests = false
failed-checks = false
"#,
    );
    assert!(probs.is_empty(), "{probs:?}");
    assert_eq!(s.density, Density::Compact);
    assert_eq!(s.font.size, 10.0);
    assert_eq!(s.font.code_size, 9.0);
    assert_eq!(s.inbox.group_by, GroupBy::Repository);
    assert!(!s.inbox.mark_read_on_open);
    assert!(s.reviews.keep_drafts_local);
    assert!(!s.alerts.review_requests);
    assert!(!s.alerts.failed_checks);
}

#[test]
fn syntax_error_reports_line_and_defaults() {
    let input = "[theme]\nmode = \"dark\"\nbroken = ===\n";
    let (s, probs) = Settings::parse(input);
    assert_eq!(s, Settings::default());
    assert_eq!(probs.len(), 1);
    assert_eq!(probs[0].line, 3);
}

#[test]
fn font_ligatures_and_file_comments_are_kept() {
    let (s, probs) = Settings::parse("[font]\nligatures = false");
    assert!(probs.is_empty(), "{probs:?}");
    assert!(!s.font.ligatures);

    let (s, probs) = Settings::parse("[font]\nligatures = \"yes\"");
    assert!(s.font.ligatures);
    assert_eq!(probs.len(), 1);
    assert_eq!(probs[0].line, 2);

    let tmp = TempDir::new("font-comments");
    let path = tmp.path().join("settings.toml");
    fs::write(&path, "# my header\n[font]\n# keep this note\nsize = 14\nui = \"Helvetica\" # inline\n").unwrap();
    let file = SettingsFile::open(path.clone());
    file.edit(&["font", "ligatures"], false).unwrap();
    file.edit(&["font", "ui"], "Georgia").unwrap();
    let edited = fs::read_to_string(&path).unwrap();
    assert!(edited.contains("# inline"), "{edited}");
    file.remove(&["font", "ui"]).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("# my header"), "{text}");
    assert!(text.contains("# keep this note"), "{text}");
    let (reloaded, probs) = Settings::parse(&text);
    assert!(probs.is_empty(), "{probs:?}");
    assert_eq!(reloaded.font.ui, None);
    assert!(!reloaded.font.ligatures);
}

#[test]
fn edit_keys_preserves_comments_order_and_reports_lines() {
    let tmp = TempDir::new("keys-comments");
    let path = tmp.path().join("settings.toml");
    fs::write(
        &path,
        "# top comment\n[keys]\n# palette override\n\"cmd-p\" = \"oxel::TogglePalette\" # inline\n\"bad-key\" = \"oxel::Nope\"\n",
    )
    .unwrap();
    let file = SettingsFile::open(path.clone());
    let lines = file.key_lines();
    assert_eq!(lines.get("cmd-p"), Some(&4));
    assert_eq!(lines.get("bad-key"), Some(&5));

    file.edit_keys(&["cmd-p"], &[("cmd-j", "oxel::TogglePalette")]).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("# top comment"), "{text}");
    assert!(text.contains("\"bad-key\" = \"oxel::Nope\""), "{text}");
    assert!(text.contains("cmd-j = \"oxel::TogglePalette\""), "{text}");
    assert!(!text.contains("\"cmd-p\""), "{text}");
    let (s, probs) = Settings::parse(&text);
    assert!(probs.is_empty(), "{probs:?}");
    assert_eq!(s.keys.get("cmd-j").map(String::as_str), Some("oxel::TogglePalette"));
    assert_eq!(s.keys.get("bad-key").map(String::as_str), Some("oxel::Nope"));
}

#[test]
fn remove_prunes_empty_tables_unless_they_have_a_comment() {
    let tmp = TempDir::new("remove-prune");
    let path = tmp.path().join("settings.toml");
    fs::write(
        &path,
        "# keep top\ndensity = \"compact\"\n\n[diff]\ntab_width = 8\n\n# keep commented table\n[merge]\nmethod = \"squash\"\n\n[theme]\nmode = \"dark\"\naccent = \"blue\"\n",
    )
    .unwrap();
    let file = SettingsFile::open(path.clone());

    // Removing the only key in `[diff]` removes the empty `[diff]` table too.
    file.remove(&["diff", "tab_width"]).unwrap();
    // Removing the only key in `[merge]` keeps `[merge]` because it has a comment.
    file.remove(&["merge", "method"]).unwrap();
    // Removing one key in `[theme]` keeps `[theme]` and the other key.
    file.remove(&["theme", "mode"]).unwrap();

    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("# keep top"), "{text}");
    assert!(!text.contains("[diff]"), "empty uncommented table should be pruned:\n{text}");
    assert!(text.contains("# keep commented table"), "{text}");
    assert!(text.contains("[merge]"), "commented table should stay:\n{text}");
    assert!(text.contains("accent = \"blue\""), "{text}");
    let (s, probs) = Settings::parse(&text);
    assert!(probs.is_empty(), "{probs:?}");
    assert_eq!(s.diff.tab_width, 4);
    assert_eq!(s.merge.method, settings::MergeMethod::Last);
    assert_eq!(s.theme.mode, Mode::System);
    assert_eq!(s.theme.accent, "blue");
}

#[test]
fn apply_import_keeps_comments_and_writes_once() {
    let tmp = TempDir::new("apply-import");
    let path = tmp.path().join("settings.toml");
    fs::write(&path, "# my header\n[theme]\n# favorite dark\ndark = \"nord\"\n").unwrap();
    let file = SettingsFile::open(path.clone());
    let plan = settings::portable::plan_import(
        b"[diff]\ntab_width = 8\n[keys]\n\"cmd-p\" = \"oxel::TogglePalette\"\n",
        &file.current().0,
        |_| true,
        |_| true,
    )
    .unwrap();
    let edits = settings::portable::import_edits(&plan);
    file.apply_import(&edits).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("# my header"), "{text}");
    assert!(text.contains("# favorite dark"), "{text}");
    assert!(text.contains("dark = \"nord\""), "{text}");
    let (s, probs) = Settings::parse(&text);
    assert!(probs.is_empty(), "{probs:?}");
    assert_eq!(s.diff.tab_width, 8);
    assert_eq!(s.keys.get("cmd-p").map(String::as_str), Some("oxel::TogglePalette"));
}

#[test]
fn unknown_key_warnings() {
    let input = "\
mystery = 1
[theme]
mode = \"dark\"
glow = \"blue\"
[inbox]
extra = true
";
    let (s, probs) = Settings::parse(input);
    assert_eq!(s.theme.mode, Mode::Dark);
    assert_eq!(probs.len(), 3, "{probs:?}");
    assert_eq!(probs[0].line, 1);
    assert!(probs[0].message.contains("mystery"));
    assert_eq!(probs[1].line, 4);
    assert!(probs[1].message.contains("theme.glow"));
    assert_eq!(probs[2].line, 6);
    assert!(probs[2].message.contains("inbox.extra"));
}

#[test]
fn single_string_as_list() {
    let input = r#"
[[rules]]
name = "single"
then = "archive"
[rules.when]
repo = "rust-lang/*"
reason = "subscribed"
author = "bors"
kind = "pull_request"
state = "open"
"#;
    let (s, probs) = Settings::parse(input);
    assert!(probs.is_empty(), "{probs:?}");
    assert_eq!(s.rules.len(), 1);
    let w = &s.rules[0].when;
    assert_eq!(w.repo, vec!["rust-lang/*"]);
    assert_eq!(w.reason, vec!["subscribed"]);
    assert_eq!(w.author, vec!["bors"]);
    assert_eq!(w.kind, vec!["pull_request"]);
    assert_eq!(w.state, vec!["open"]);
}

#[test]
fn rule_matching() {
    let labels = ["Dependencies".to_string()];
    let thread = Subject {
        repo: "Rust-Lang/cargo",
        reason: "review_requested",
        author: "Dependabot[bot]",
        title: "Bump SERDE from 1.0 to 1.1",
        kind: "pull_request",
        state: "open",
        labels: &labels,
        checks: "failing",
    };

    assert!(When::default().matches(&thread));

    let w = When {
        repo: vec!["other/*".into(), "rust-lang/*".into()],
        reason: vec!["review_*".into()],
        author: vec!["dependabot*".into()],
        title: Some("serde".into()),
        kind: vec!["PULL_REQUEST".into()],
        state: vec!["*en".into()],
        label: vec!["depend*".into()],
        checks: vec!["failing".into()],
    };
    assert!(w.matches(&thread));

    let mut wrong_repo = w.clone();
    wrong_repo.repo = vec!["tokio-rs/*".into()];
    assert!(!wrong_repo.matches(&thread));

    let mut wrong_title = w.clone();
    wrong_title.title = Some("tokio".into());
    assert!(!wrong_title.matches(&thread));

    let multi_star = When { repo: vec!["*lang*car*".into()], ..When::default() };
    assert!(multi_star.matches(&thread));
}

#[test]
fn edit_keeps_comments_and_refuses_syntax_error() {
    let tmp = TempDir::new("edit-comments");
    let path = tmp.path().join("settings.toml");
    let initial = "\
# Top comment
[theme]
# Mode comment
mode = \"light\" # inline comment
dark = \"nord\"
";
    fs::write(&path, initial).unwrap();
    let sf = SettingsFile::open(path.clone());
    sf.edit(&["theme", "mode"], "dark").unwrap();

    let after = fs::read_to_string(&path).unwrap();
    assert!(after.contains("# Top comment"), "{after}");
    assert!(after.contains("# Mode comment"), "{after}");
    assert!(after.contains("# inline comment"), "{after}");
    assert!(after.contains("dark = \"nord\""), "{after}");
    assert_eq!(sf.current().0.theme.mode, Mode::Dark);

    // Syntax error on disk causes edit to refuse.
    fs::write(&path, "[theme\nmode = \"dark\"\n").unwrap();
    let err = sf.edit(&["theme", "mode"], "light").unwrap_err();
    assert!(matches!(err, SettingsError::Syntax { line: 1, .. }), "{err:?}");
}

#[test]
fn edit_creates_missing_file_and_dirs() {
    let tmp = TempDir::new("edit-create");
    let path = tmp.path().join("deep/dir/settings.toml");
    let sf = SettingsFile::open(path.clone());
    assert!(!path.exists());

    sf.edit(&["theme", "mode"], "dark").unwrap();
    assert!(path.exists());
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("## Oxel settings"), "{text}");
    let (s, probs) = Settings::parse(&text);
    assert!(probs.is_empty(), "{probs:?}");
    assert_eq!(s.theme.mode, Mode::Dark);
    assert_eq!(sf.current().0.theme.mode, Mode::Dark);
}

#[cfg(unix)]
#[test]
fn edit_through_symlink_preserves_symlink() {
    use std::os::unix::fs::symlink;
    let tmp = TempDir::new("symlink");
    let dotfiles = tmp.path().join("dotfiles");
    let config = tmp.path().join("config");
    fs::create_dir_all(&dotfiles).unwrap();
    fs::create_dir_all(&config).unwrap();

    let real = dotfiles.join("settings.toml");
    let link = config.join("settings.toml");
    fs::write(&real, "# Dotfile\n[theme]\nmode = \"light\"\n").unwrap();
    symlink(&real, &link).unwrap();

    let sf = SettingsFile::open(link.clone());
    sf.edit(&["theme", "mode"], "dark").unwrap();

    assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    let text = fs::read_to_string(&real).unwrap();
    assert!(text.contains("# Dotfile"));
    assert_eq!(Settings::parse(&text).0.theme.mode, Mode::Dark);
}

#[test]
fn watcher_fires_on_rewrite_and_rename_and_not_on_touch() {
    let tmp = TempDir::new("watch");
    let path = tmp.path().join("settings.toml");
    let initial = "[theme]\nmode = \"light\"\n";
    fs::write(&path, initial).unwrap();

    let sf = SettingsFile::open(path.clone());
    let rx = sf.changes();
    std::thread::sleep(Duration::from_millis(150));

    // 1. Touch without content change -> should NOT fire.
    fs::write(&path, initial).unwrap();
    assert!(!wait_change(&rx, Duration::from_millis(400)), "watcher fired on unchanged rewrite");

    // 2. Rewrite in place with new value -> should fire.
    fs::write(&path, "[theme]\nmode = \"dark\"\n").unwrap();
    assert!(wait_change(&rx, Duration::from_secs(3)), "watcher did not fire on rewrite");
    assert_eq!(sf.current().0.theme.mode, Mode::Dark);

    // 3. Atomic rename-replace -> should fire.
    let swap = tmp.path().join("settings.toml.swap");
    fs::write(&swap, "density = \"compact\"\n[theme]\nmode = \"system\"\n").unwrap();
    fs::rename(&swap, &path).unwrap();
    assert!(wait_change(&rx, Duration::from_secs(3)), "watcher did not fire on rename-replace");
    let (cur, probs) = sf.current();
    assert!(probs.is_empty(), "{probs:?}");
    assert_eq!(cur.theme.mode, Mode::System);
    assert_eq!(cur.density, Density::Compact);
}

#[test]
fn rules_and_filters_are_edited_in_place() {
    let dir = TempDir::new("rules");
    let path = dir.path().join("settings.toml");
    fs::write(&path, "# mine\n[filters]\nBots = \"author:*bot*\"\n").unwrap();
    let file = SettingsFile::open(path.clone());
    let when = When { repo: vec!["acme/*".into()], title: Some("bump".into()), ..Default::default() };
    let rule = |name: &str, then| Rule { name: name.into(), enabled: true, when: when.clone(), then };
    let rules = [rule("one", Then::Snooze { hours: 24 }), rule("two", Then::Mute), rule("three", Then::Archive)];
    rules.iter().for_each(|r| file.add_rule(r).unwrap());
    assert_eq!(file.current().0.rules, rules);
    file.set_rule_enabled(1, &rules[1], false).unwrap();
    file.remove_rule(0, &rules[0]).unwrap();
    let (settings, problems) = file.current();
    assert!(problems.is_empty());
    let left: Vec<_> = settings.rules.iter().map(|r| (&*r.name, r.enabled)).collect();
    assert_eq!(left, [("two", false), ("three", true)]);

    assert_eq!(settings.filters["Bots"], "author:*bot*");
    file.edit(&["filters", "My PRs"], "is:pr").unwrap();
    file.remove(&["filters", "Bots"]).unwrap();
    assert_eq!(file.current().0.filters.into_keys().collect::<Vec<_>>(), ["My PRs"]);
    assert!(fs::read_to_string(&path).unwrap().starts_with("# mine"));
}

#[test]
fn the_first_change_goes_below_the_explanations() {
    let dir = TempDir::new("comments");
    let path = dir.path().join("settings.toml");
    let file = SettingsFile::open(path.clone());
    file.edit(&["density"], "compact").unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with(TEMPLATE.trim_end()), "{text}");
    assert!(text.ends_with("\n\ndensity = \"compact\"\n"), "{text}");
    file.edit(&["inbox", "group_by"], "none").unwrap();
    file.edit(&["updates", "check"], false).unwrap();
    let (settings, problems) = Settings::parse(&std::fs::read_to_string(&path).unwrap());
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(
        (settings.density, settings.inbox.group_by, settings.updates.check),
        (Density::Compact, GroupBy::None, false)
    );

    // Nothing but the user's own comments, and a change that changes nothing.
    std::fs::write(&path, "# mine\n").unwrap();
    file.remove(&["density"]).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "# mine\n");
}

#[test]
fn reviews_keep_drafts_local_is_parsed_validated_and_edited() {
    let (s, probs) = Settings::parse("[reviews]\nkeep_drafts_local = true");
    assert!(probs.is_empty(), "{probs:?}");
    assert!(s.reviews.keep_drafts_local);

    let (wrong, probs) = Settings::parse("[reviews]\nkeep_drafts_local = \"yes\"");
    assert!(!wrong.reviews.keep_drafts_local);
    assert_eq!(probs.len(), 1);
    assert_eq!((probs[0].line, &*probs[0].message), (2, "reviews.keep_drafts_local must be true or false."));

    let tmp = TempDir::new("reviews-drafts");
    let path = tmp.path().join("settings.toml");
    let file = SettingsFile::open(path.clone());
    file.edit(&["reviews", "keep_drafts_local"], true).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    let (reloaded, probs) = Settings::parse(&text);
    assert!(probs.is_empty(), "{probs:?}");
    assert!(reloaded.reviews.keep_drafts_local);
    assert!(file.current().0.reviews.keep_drafts_local);
}

#[test]
fn searches_in_file_order() {
    let (s, p) = Settings::parse(
        "[searches]\nz='first'\na={query='x',icon='bug',color='red',alert=true}\nb.icon='bad'\nb.query='b'\nc=42\nd={color='blue'}\n[searches.e]\nquery=false\nextra=1\nalert='yes'\ncolor='pink'\n",
    );
    assert_eq!(s.searches.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["z", "a", "b"]);
    let a = &s.searches[1].1;
    assert_eq!((a.query.as_str(), a.icon.as_str(), a.color.as_str(), a.alert), ("x", "bug", "red", true));
    assert!(s.searches[2].1.icon.is_empty());
    assert_eq!(p.iter().map(|p| p.line).collect::<Vec<_>>(), [4, 6, 7, 9, 10, 11, 12], "{p:?}");
}

#[test]
fn search_edits_keep_the_rest_of_the_file() {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    let dir = TempDir::new("search");
    let path = dir.path().join("settings.toml");
    let file = SettingsFile::open(path.clone());
    let read = || fs::read_to_string(&path).unwrap();
    file.remove_search("").unwrap();
    file.rename_search("a", "b").unwrap();
    file.move_search("a", None).unwrap();
    file.style_search("a", Some("eye"), None, None).unwrap();
    assert!(!path.exists());
    file.save_search("", "x").unwrap();
    assert_eq!(read(), format!("{}\n\n[searches]\n\"\" = \"x\"\n", TEMPLATE.trim_end()));
    let before = "density='compact'\r\n\r\n[searches]\r\n# first\r\n'a.b'  ='one' # tail\r\n\r\n# two\r\nb = '2'\r\n[font]\r\nsize=12";
    fs::write(&path, before).unwrap();
    #[cfg(unix)]
    let ino = || fs::metadata(&path).unwrap().ino();
    #[cfg(unix)]
    let initial = ino();
    file.move_search("a.b", Some("a.b")).unwrap();
    file.save_search("a.b", "one").unwrap();
    file.style_search("a.b", Some(""), None, Some(false)).unwrap();
    assert!(matches!(file.rename_search("a.b","b"),Err(SettingsError::NameTaken(k)) if k=="b"));
    #[cfg(unix)]
    assert_eq!(initial, ino());
    file.move_search("a.b", None).unwrap();
    assert_eq!(
        read(),
        "density='compact'\r\n\r\n[searches]\r\n# two\r\nb = '2'\r\n\r\n# first\r\n'a.b'  ='one' # tail\r\n[font]\r\nsize=12"
    );
    file.move_search("a.b", Some("b")).unwrap();
    assert_eq!(read(), before);
    file.style_search("a.b", Some("bug"), Some("red"), Some(true)).unwrap();
    let styled = before.replace("'one'", "{ query = 'one', icon = \"bug\", color = \"red\", alert = true }");
    assert_eq!(read(), styled);
    file.save_search("a.b", "new").unwrap();
    assert_eq!(read(), styled.replace("'one'", "\"new\""));
    file.style_search("a.b", Some(""), Some(""), Some(false)).unwrap();
    let plain = before.replace("'one'", "\"new\"");
    assert_eq!(read(), plain);
    file.rename_search("a.b", "ü.\"").unwrap();
    assert_eq!(read(), plain.replace("'a.b'", r#"'ü."'"#));
    file.remove_search("ü.\"").unwrap();
    assert_eq!(read(), "density='compact'\r\n\r\n[searches]\r\n\r\n# two\r\nb = '2'\r\n[font]\r\nsize=12");
}

#[test]
fn search_tables_and_inline_searches() {
    let dir = TempDir::new("tables");
    let path = dir.path().join("settings.toml");
    let file = SettingsFile::open(path.clone());
    let read = || fs::read_to_string(&path).unwrap();
    fs::write(&path, "searches = { a = \"x\" } # end\n").unwrap();
    file.save_search("b", "y").unwrap();
    assert_eq!(read(), "searches = { a = \"x\", b = \"y\" } # end\n");
    file.move_search("b", Some("a")).unwrap();
    assert_eq!(read(), "searches = { b = \"y\", a = \"x\" } # end\n");
    file.remove_search("b").unwrap();
    assert_eq!(read(), "searches = { a = \"x\" } # end\n");
    let a = "# A\n[searches.'a'] # keep\nquery='1' # one";
    let b = "# B\n[searches.b]\nquery='2'";
    let before = format!("[searches]\nz='x'\ny='y'\n\n{a}\n\n{b}\n");
    fs::write(&path, &before).unwrap();
    file.move_search("b", Some("z")).unwrap();
    assert_eq!(read(), format!("[searches]\nz='x'\ny='y'\n\n{b}\n\n{a}\n"));
    file.move_search("b", None).unwrap();
    assert_eq!(read(), before);
    file.move_search("z", None).unwrap();
    let moved = before.replace("z='x'\ny='y'", "y='y'\nz='x'");
    assert_eq!(read(), moved);
    file.rename_search("a", "abc").unwrap();
    file.style_search("abc", None, None, Some(true)).unwrap();
    assert_eq!(read(), moved.replace("'a'", "abc").replace("# one", "# one\nalert = true"));
    file.remove_search("abc").unwrap();
    assert_eq!(read(), moved.replace(&format!("{a}\n"), ""));
    fs::write(&path, "searches.'q'.query = 'x'\nsearches.q.alert=true\n").unwrap();
    file.rename_search("q", "new").unwrap();
    file.style_search("new", Some("eye"), None, Some(false)).unwrap();
    assert_eq!(read(), "searches.new.query = 'x'\nsearches.new.icon = \"eye\"\n");
}

#[test]
fn dotted_searches_can_share_a_section() {
    let dir = TempDir::new("dotted");
    let path = dir.path().join("settings.toml");
    let file = SettingsFile::open(path.clone());
    let read = || fs::read_to_string(&path).unwrap();
    let before = "[searches]\n# one\na.query='x'\nb='y'\na.color='red' # keep\n";
    fs::write(&path, before).unwrap();
    file.move_search("a", None).unwrap();
    assert_eq!(read(), "[searches]\nb='y'\n# one\na.query='x'\na.color='red' # keep\n");
    fs::write(&path, before).unwrap();
    file.remove_search("a").unwrap();
    assert_eq!(read(), "[searches]\nb='y'\n");
    fs::write(&path, "# table\n[searches.a]\nquery='x'\n").unwrap();
    file.save_search("new", "q").unwrap();
    assert_eq!(read(), "[searches]\nnew = \"q\"\n\n# table\n[searches.a]\nquery='x'\n");
    file.save_search("a", "changed").unwrap();
    assert_eq!(read(), "[searches]\nnew = \"q\"\n\n# table\n[searches.a]\nquery=\"changed\"\n");
}

#[test]
fn dotted_fields_inside_inline_searches() {
    let dir = TempDir::new("inline-dotted");
    let path = dir.path().join("settings.toml");
    let file = SettingsFile::open(path.clone());
    fs::write(&path, "searches = { a.query='x', a.icon='bug', b='y' }\n").unwrap();
    file.rename_search("a", "c").unwrap();
    file.style_search("c", Some(""), Some("red"), None).unwrap();
    file.move_search("c", None).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "searches = { b='y', c.query='x', c.color = \"red\" }\n");
}

#[test]
fn hidden_clones_are_separate_from_scan_folders() {
    let (s, problems) = Settings::parse("[git]\nfolders = ['/code']\nhidden = ['/code/old']");
    assert!(problems.is_empty());
    assert_eq!(s.git.hidden, ["/code/old"]);
    assert_eq!(s.git.folders, ["/code"]);
}

#[test]
fn a_commit_is_only_pushed_at_once_when_asked() {
    assert!(!Settings::parse("").0.git.push_after_commit);
    assert!(!Settings::parse("[git]\npush_after_commit = 'yes'").0.git.push_after_commit);
    assert!(Settings::parse("[git]\npush_after_commit = true").0.git.push_after_commit);
}

#[test]
fn git_checks_keep_defaults_for_bad_values_and_round_trip() {
    let (s, problems) = Settings::parse("[git.checks]\nsecrets = 1\nline_ends = false\nunknown = true");
    assert_eq!(problems.len(), 2);
    let c = s.git.checks;
    assert!(c.secrets && c.conflict_marks && c.secret_files && c.big_files);
    assert!(!c.line_ends && !c.todo);
    let dir = TempDir::new("checks");
    let file = SettingsFile::open(dir.path().join("settings.toml"));
    file.edit(&["git", "checks", "todo"], true).unwrap();
    assert!(file.current().0.git.checks.todo);
}

#[test]
fn rule_edits_keep_the_rest_of_the_file() {
    for inline in [false, true] {
        let dir = TempDir::new("rule-text");
        let path = dir.path().join("settings.toml");
        let (a, b) = if inline {
            (
                "{then='mute'}",
                r#"{name="B", extra=4, enabled=true, then={ group = "Releases" }, when={repo=["acme/*"]}}"#,
            )
        } else {
            (
                "[[rules]] # first\nthen='mute'",
                r#"[[rules]] # second
name="B" # name
extra=4
# keep
enabled=true # on
then={ group = "Releases" } # effect
[rules.when] # match
repo=["acme/*"] # pattern"#,
            )
        };
        let file_text = |a: &str, b: &str| {
            if inline {
                format!("font={{}}\nrules = [\n# A\n{a},\n{{then=4}},\n# B\n{b}\n]\n[filters]\n")
            } else {
                format!("[font]\n\n# A\n{a}\n\n[[rules]]\nthen=4\n\n# B\n{b}\n\n[filters]\n")
            }
        };
        let original = file_text(a, b);
        fs::write(&path, &original).unwrap();
        let file = SettingsFile::open(path.clone());
        let read = || fs::read_to_string(&path).unwrap();
        let rules = file.current().0.rules;
        let r = &rules[1];
        assert_eq!(r.then, Then::Group("Releases".into()));
        assert!(matches!(file.remove_rule(0, r), Err(SettingsError::RuleChanged)));
        file.set_rule_enabled(1, r, false).unwrap();
        assert_eq!(read(), original.replace("true", "false"));
        file.set_rule_enabled(1, &file.current().0.rules[1], true).unwrap();
        let mut edit = r.clone();
        edit.name = "C".into();
        edit.when.repo = vec!["org/*".into()];
        file.replace_rule(1, r, &edit).unwrap();
        assert_eq!(read(), original.replace("\"B\"", "\"C\"").replace("acme", "org"));
        file.replace_rule(1, &edit, r).unwrap();
        assert_eq!(read(), original);
        file.move_rule(1, r, Some(0)).unwrap();
        assert_eq!(read(), file_text(b, a).replace("# A", "# temp").replace("# B", "# A").replace("# temp", "# B"));
        file.move_rule(0, r, None).unwrap();
        assert_eq!(read(), original);
        file.remove_rule(1, r).unwrap();
        assert_eq!(read(), original.replace(&format!("# B\n{b}\n"), ""));
        file.add_rule(r).unwrap();
        assert_eq!(file.current().0.rules, rules);
    }
}

#[test]
fn inline_rule_comments_and_additions() {
    let dir = TempDir::new("inline-rule");
    let path = dir.path().join("settings.toml");
    let original =
        "font={}\nrules=[\n# one\n{then='alert'}, # first\n{then=4},\n# two\n{then='mute'} # last\n]\n[filters]\n";
    fs::write(&path, original).unwrap();
    let file = SettingsFile::open(path.clone());
    let read = || fs::read_to_string(&path).unwrap();
    let first = &file.current().0.rules[0];
    file.move_rule(0, first, None).unwrap();
    assert_eq!(
        read(),
        "font={}\nrules=[\n# two\n{then='mute'}, # last\n{then=4},\n# one\n{then='alert'} # first\n]\n[filters]\n"
    );
    file.move_rule(1, first, Some(0)).unwrap();
    assert_eq!(read(), original);
    file.add_rule(first).unwrap();
    assert_eq!(read(), original.replace("} # last", "}, # last\n{ then = \"alert\", when = {} }"));
}

#[test]
fn add_group_and_reject_bad_names() {
    let dir = TempDir::new("add-group");
    let path = dir.path().join("settings.toml");
    let original = "[font]\n\n# old\n[[rules]] # unreadable\nthen=4\n[filters]\n";
    fs::write(&path, original).unwrap();
    let file = SettingsFile::open(path.clone());
    let hand = "[[rules]]\nname = \"News\"\nenabled = false\nthen = { group = \"Releases\" }\n\n[rules.when]\nrepo = [\"acme/*\"]\n";
    let rules = Settings::parse(hand).0.rules;
    file.add_rule(&rules[0]).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), format!("{original}{hand}"));
    assert_eq!(file.current().0.rules, rules);
    for value in ["''", "'  '", "1"] {
        let (s, p) = Settings::parse(&format!("rules=[{{then={{ group={value} }} }}]"));
        assert!(s.rules.is_empty());
        assert_eq!(p.len(), 1);
    }
}

/// Whatever the form changes, the file then says exactly that, however the rule was written.
#[test]
fn every_change_of_a_rule_is_read_back() {
    let hand = [
        "[[rules]]\nname = 'a' # x\nthen = 'mute'\n[rules.when]\nrepo = 'a/b'\nlabel = ['x', 'y'] # l\n",
        "[[rules]]\nwhen.repo = ['a/b'] # r\nwhen.title = 'bump'\nthen.snooze.hours = 3\n",
        "[[rules]]\nthen = { snooze = { hours = 3 } }\nwhen = { repo = ['a/b'], reason = ['mention'] }\n",
        "[[rules]]\nwhen = {}\nthen = 'mute'\n",
        "[[rules]]\nthen = 'mute'\n",
        "[[rules]]\n[rules.then.snooze]\nhours = 9\n[rules.when]\nrepo = [\n  'a/b', # one\n  'c/d',\n]\n",
        "rules = [{ then = 'mute' }]\n",
        "rules = [\n  { then = { group = 'G' }, when = { repo = 'a/b', title = 't' } }, # c\n]\n",
        "rules = [{ name = 'n', enabled = false, when.repo = ['a/b'], then = 'alert' }]\n",
    ];
    let full = When {
        repo: vec!["o/*".into(), "p/\"q\"".into()],
        label: vec!["x".into()],
        title: Some("it's".into()),
        checks: vec!["failing".into()],
        ..Default::default()
    };
    let when = [When::default(), When { repo: vec!["o/r".into()], ..Default::default() }, full];
    let then = [Then::Archive, Then::Snooze { hours: 5 }, Then::Group("a \"b\"".into())];
    let mut wrong = vec![];
    for (i, text) in hand.iter().enumerate() {
        for (when, then) in when.iter().flat_map(|w| then.iter().map(move |t| (w.clone(), t.clone()))) {
            for name in ["", "new"] {
                let dir = TempDir::new("read-back");
                let path = dir.path().join("settings.toml");
                fs::write(&path, format!("# top\n{text}\n# end\n")).unwrap();
                let file = SettingsFile::open(path.clone());
                let old = file.current().0.rules[0].clone();
                let new = Rule { name: name.into(), enabled: !old.enabled, when: when.clone(), then: then.clone() };
                let result = file.replace_rule(0, &old, &new);
                let now = fs::read_to_string(&path).unwrap();
                let read = Settings::parse(&now);
                if result.is_err() || read.0.rules != [new.clone()] || !read.1.is_empty() || !now.ends_with("# end\n") {
                    wrong.push(format!("{i}: {result:?} {new:?}\n{now}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong, such as\n{}", wrong.len(), wrong[..wrong.len().min(4)].join("\n---\n"));
}

#[test]
fn switching_a_rule_keeps_windows_line_ends() {
    let dir = TempDir::new("rule-crlf");
    let path = dir.path().join("settings.toml");
    let text = "# top\r\n[[rules]] # one\r\nenabled = true # on\r\nthen = 'mute'\r\n\r\n# end\r\n";
    fs::write(&path, text).unwrap();
    let file = SettingsFile::open(path.clone());
    file.set_rule_enabled(0, &file.current().0.rules[0], false).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), text.replace("true", "false"));
}

#[test]
fn diff_and_date_settings_defaults_wrong_values_and_comments() {
    let (def, probs) = Settings::parse("");
    assert!(probs.is_empty(), "{probs:?}");
    assert_eq!(def.diff.view, DiffView::Unified);
    assert_eq!(def.diff.tab_width, 4);
    assert!(!def.diff.hide_whitespace);
    assert_eq!(def.diff.context, 3);
    assert_eq!(def.dates, Dates::Relative);

    let (ok, probs) = Settings::parse(
        "dates = \"full\"\n[diff]\nview = \"width\"\ntab_width = 8\nhide_whitespace = true\ncontext = 10\n",
    );
    assert!(probs.is_empty(), "{probs:?}");
    assert_eq!(ok.dates, Dates::Full);
    assert_eq!(ok.diff.view, DiffView::Width);
    assert_eq!(ok.diff.tab_width, 8);
    assert!(ok.diff.hide_whitespace);
    assert_eq!(ok.diff.context, 10);

    let (ok2, probs) = Settings::parse("[diff]\nview = \"split\"\ntab-width = 2\ncontext = 0\n");
    assert!(probs.is_empty(), "{probs:?}");
    assert_eq!((ok2.diff.view, ok2.diff.tab_width, ok2.diff.context), (DiffView::Split, 2, 0));

    let (ok3, probs) = Settings::parse("[diff]\ncontext = 20\n");
    assert!(probs.is_empty(), "{probs:?}");
    assert_eq!(ok3.diff.context, 20);

    let bad = "\
dates = \"iso\"
[diff]
view = \"side\"
tab_width = 3
hide_whitespace = \"yes\"
context = 25
";
    let (s, probs) = Settings::parse(bad);
    assert_eq!(s.dates, Dates::Relative);
    assert_eq!(s.diff.view, DiffView::Unified);
    assert_eq!(s.diff.tab_width, 4);
    assert!(!s.diff.hide_whitespace);
    assert_eq!(s.diff.context, 3);
    assert_eq!(probs.len(), 5, "{probs:?}");
    assert_eq!(probs.iter().map(|p| p.line).collect::<Vec<_>>(), [1, 3, 4, 5, 6]);

    let (neg, probs) = Settings::parse("[diff]\ncontext = -1\n");
    assert_eq!(neg.diff.context, 3);
    assert_eq!(probs.len(), 1);

    // Editing preserves existing comments and formatting.
    let tmp = TempDir::new("diff-comments");
    let path = tmp.path().join("settings.toml");
    let initial = "\
# Header comment
dates = \"relative\" # date format

[diff]
# How diffs look
view = \"unified\" # layout
tab_width = 4 # spaces
hide_whitespace = false # spaces/tabs
context = 3 # lines
";
    fs::write(&path, initial).unwrap();
    let file = SettingsFile::open(path.clone());
    file.edit(&["dates"], "full").unwrap();
    file.edit(&["diff", "view"], "width").unwrap();
    file.edit(&["diff", "tab_width"], 8i64).unwrap();
    file.edit(&["diff", "hide_whitespace"], true).unwrap();
    file.edit(&["diff", "context"], 7i64).unwrap();

    let after = fs::read_to_string(&path).unwrap();
    for comment in
        ["# Header comment", "# date format", "# How diffs look", "# layout", "# spaces", "# spaces/tabs", "# lines"]
    {
        assert!(after.contains(comment), "lost comment {comment} in:\n{after}");
    }
    let (reloaded, probs) = Settings::parse(&after);
    assert!(probs.is_empty(), "{probs:?}");
    assert_eq!(reloaded.dates, Dates::Full);
    assert_eq!(reloaded.diff.view, DiffView::Width);
    assert_eq!(reloaded.diff.tab_width, 8);
    assert!(reloaded.diff.hide_whitespace);
    assert_eq!(reloaded.diff.context, 7);
}

#[test]
fn link_addresses_show_unless_turned_off() {
    assert!(Settings::parse("").0.view.link_addresses);
    let (s, problems) = Settings::parse("[view]\nlink_addresses = false");
    assert!(problems.is_empty());
    assert!(!s.view.link_addresses);
    let (s, problems) = Settings::parse("[view]\nlink_addresses = 'no'");
    assert_eq!(problems.len(), 1);
    assert!(s.view.link_addresses);
}

#[test]
fn profile_readme_parses_show_collapsed_and_hide() {
    use settings::ReadmeDisplay;
    assert_eq!(Settings::parse("").0.profile.readme, ReadmeDisplay::Show);
    let (s, problems) = Settings::parse("[profile]\nreadme = 'collapsed'");
    assert!(problems.is_empty());
    assert_eq!(s.profile.readme, ReadmeDisplay::Collapsed);
    let (s, problems) = Settings::parse("[profile]\nreadme = 'hide'");
    assert!(problems.is_empty());
    assert_eq!(s.profile.readme, ReadmeDisplay::Hide);
    let (s, problems) = Settings::parse("[profile]\nreadme = 'maybe'");
    assert_eq!(problems.len(), 1);
    assert_eq!(s.profile.readme, ReadmeDisplay::Show);
}

#[test]
fn profile_show_graph_defaults_on_and_validates() {
    assert!(Settings::parse("").0.profile.show_graph);
    let (s, problems) = Settings::parse("[profile]\nshow_graph = false");
    assert!(problems.is_empty());
    assert!(!s.profile.show_graph);
    let (s, problems) = Settings::parse("[profile]\nshow_graph = 'no'");
    assert_eq!(problems.len(), 1);
    assert!(s.profile.show_graph);
}

#[test]
fn profile_show_overview_defaults_on_and_validates() {
    assert!(Settings::parse("").0.profile.show_overview);
    let (s, problems) = Settings::parse("[profile]\nshow_overview = false");
    assert!(problems.is_empty());
    assert!(!s.profile.show_overview);
    let (s, problems) = Settings::parse("[profile]\nshow_overview = 'no'");
    assert_eq!(problems.len(), 1);
    assert!(s.profile.show_overview);
}

#[test]
fn profile_default_tab_parses_overview_and_repositories() {
    use settings::ProfileDefaultTab;
    assert_eq!(Settings::parse("").0.profile.default_tab, ProfileDefaultTab::Overview);
    let (s, problems) = Settings::parse("[profile]\ndefault_tab = 'repositories'");
    assert!(problems.is_empty());
    assert_eq!(s.profile.default_tab, ProfileDefaultTab::Repositories);
    let (s, problems) = Settings::parse("[profile]\ndefault_tab = 'stars'");
    assert_eq!(problems.len(), 1);
    assert_eq!(s.profile.default_tab, ProfileDefaultTab::Overview);
}

#[test]
fn hover_card_kinds_default_on_and_validate() {
    let def = Settings::parse("").0.cards;
    assert!(
        def.enabled
            && def.people
            && def.repositories
            && def.issues_and_pulls
            && def.commits
            && def.teams
            && def.labels
            && def.milestones
    );
    let (s, problems) = Settings::parse(
        "[cards]\nenabled = false\npeople = false\nrepositories = false\nissues_and_pulls = false\ncommits = false\nteams = false\nlabels = false\nmilestones = false",
    );
    assert!(problems.is_empty());
    assert!(
        !s.cards.enabled
            && !s.cards.people
            && !s.cards.repositories
            && !s.cards.issues_and_pulls
            && !s.cards.commits
            && !s.cards.teams
            && !s.cards.labels
            && !s.cards.milestones
    );
    let (s, problems) = Settings::parse("[cards]\npeople = 'nope'");
    assert_eq!(problems.len(), 1);
    assert!(s.cards.people);
}

#[test]
fn view_width_parses_default_wide_and_full() {
    use settings::PageWidth;
    assert_eq!(Settings::parse("").0.view.width, PageWidth::Default);
    let (s, problems) = Settings::parse("[view]\nwidth = 'wide'");
    assert!(problems.is_empty());
    assert_eq!(s.view.width, PageWidth::Wide);
    let (s, problems) = Settings::parse("[view]\nwidth = 'full'");
    assert!(problems.is_empty());
    assert_eq!(s.view.width, PageWidth::Full);
    let (s, problems) = Settings::parse("[view]\nwidth = 'narrow'");
    assert_eq!(problems.len(), 1);
    assert_eq!(s.view.width, PageWidth::Default);
}

#[test]
fn view_animate_images_defaults_on_and_validates() {
    assert!(Settings::parse("").0.view.animate_images);
    let (s, problems) = Settings::parse("[view]\nanimate_images = false");
    assert!(problems.is_empty());
    assert!(!s.view.animate_images);
    let (s, problems) = Settings::parse("[view]\nanimate_images = 'no'");
    assert_eq!(problems.len(), 1);
    assert!(s.view.animate_images);
}

#[test]
fn view_preload_lists_defaults_on_and_validates() {
    assert!(Settings::parse("").0.view.preload_lists);
    let (s, problems) = Settings::parse("[view]\npreload_lists = false");
    assert!(problems.is_empty());
    assert!(!s.view.preload_lists);
    let (s, problems) = Settings::parse("[view]\npreload_lists = 'no'");
    assert_eq!(problems.len(), 1);
    assert!(s.view.preload_lists);
}

#[test]
fn time_format_parses_24h_and_12h() {
    use settings::TimeFormat;
    assert_eq!(Settings::parse("").0.time_format, TimeFormat::TwentyFour);
    let (s, problems) = Settings::parse("time_format = '12h'");
    assert!(problems.is_empty());
    assert_eq!(s.time_format, TimeFormat::Twelve);
    let (s, problems) = Settings::parse("time_format = '24h'");
    assert!(problems.is_empty());
    assert_eq!(s.time_format, TimeFormat::TwentyFour);
    let (s, problems) = Settings::parse("time_format = 'ampm'");
    assert_eq!(problems.len(), 1);
    assert_eq!(s.time_format, TimeFormat::TwentyFour);
}

#[test]
fn code_wrap_lines_defaults_off_and_validates() {
    assert!(!Settings::parse("").0.code.wrap_lines);
    let (s, problems) = Settings::parse("[code]\nwrap_lines = true");
    assert!(problems.is_empty());
    assert!(s.code.wrap_lines);
    let (s, problems) = Settings::parse("[code]\nwrap_lines = 'yes'");
    assert_eq!(problems.len(), 1);
    assert!(!s.code.wrap_lines);
}

#[test]
fn code_file_tree_defaults_off_and_validates() {
    assert!(!Settings::parse("").0.code.file_tree);
    let (s, problems) = Settings::parse("[code]\nfile_tree = true");
    assert!(problems.is_empty());
    assert!(s.code.file_tree);
    let (s, problems) = Settings::parse("[code]\nfile_tree = 'yes'");
    assert_eq!(problems.len(), 1);
    assert!(!s.code.file_tree);
}

#[test]
fn code_readme_parses_show_collapsed_and_hide() {
    use settings::ReadmeDisplay;
    assert_eq!(Settings::parse("").0.code.readme, ReadmeDisplay::Show);
    let (s, problems) = Settings::parse("[code]\nreadme = 'collapsed'");
    assert!(problems.is_empty());
    assert_eq!(s.code.readme, ReadmeDisplay::Collapsed);
    let (s, problems) = Settings::parse("[code]\nreadme = 'hide'");
    assert!(problems.is_empty());
    assert_eq!(s.code.readme, ReadmeDisplay::Hide);
    let (s, problems) = Settings::parse("[code]\nreadme = 'bogus'");
    assert_eq!(problems.len(), 1);
    assert_eq!(s.code.readme, ReadmeDisplay::Show);
}

#[test]
fn diff_file_tree_defaults_on_and_validates() {
    assert!(Settings::parse("").0.diff.file_tree);
    let (s, problems) = Settings::parse("[diff]\nfile_tree = false");
    assert!(problems.is_empty());
    assert!(!s.diff.file_tree);
    let (s, problems) = Settings::parse("[diff]\nfile_tree = 'no'");
    assert_eq!(problems.len(), 1);
    assert!(s.diff.file_tree);
}

#[test]
fn diff_check_marks_defaults_on_and_validates() {
    assert!(Settings::parse("").0.diff.check_marks);
    let (s, problems) = Settings::parse("[diff]\ncheck_marks = false");
    assert!(problems.is_empty());
    assert!(!s.diff.check_marks);
    let (s, problems) = Settings::parse("[diff]\ncheck_marks = 'no'");
    assert_eq!(problems.len(), 1);
    assert!(s.diff.check_marks);
}

#[test]
fn diff_collapse_generated_defaults_on_and_validates() {
    assert!(Settings::parse("").0.diff.collapse_generated);
    let (s, problems) = Settings::parse("[diff]\ncollapse_generated = false");
    assert!(problems.is_empty());
    assert!(!s.diff.collapse_generated);
    let (s, problems) = Settings::parse("[diff]\ncollapse_generated = 'no'");
    assert_eq!(problems.len(), 1);
    assert!(s.diff.collapse_generated);
}

#[test]
fn pulls_default_tab_parses_conversation_and_files() {
    use settings::PullDefaultTab;
    assert_eq!(Settings::parse("").0.pulls.default_tab, PullDefaultTab::Conversation);
    let (s, problems) = Settings::parse("[pulls]\ndefault_tab = 'files'");
    assert!(problems.is_empty());
    assert_eq!(s.pulls.default_tab, PullDefaultTab::Files);
    let (s, problems) = Settings::parse("[pulls]\ndefault_tab = 'commits'");
    assert_eq!(problems.len(), 1);
    assert_eq!(s.pulls.default_tab, PullDefaultTab::Conversation);
}

#[test]
fn home_sections_default_on_and_validate() {
    let def = Settings::parse("").0.home;
    assert!(def.show_sidebar && def.show_feed && def.show_recent);
    let (s, problems) = Settings::parse("[home]\nshow_sidebar = false\nshow_feed = false\nshow_recent = false");
    assert!(problems.is_empty());
    assert!(!s.home.show_sidebar && !s.home.show_feed && !s.home.show_recent);
    let (s, problems) = Settings::parse("[home]\nshow_feed = 'no'");
    assert_eq!(problems.len(), 1);
    assert!(s.home.show_feed);
}
