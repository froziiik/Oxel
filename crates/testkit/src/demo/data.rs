use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use super::{DemoState, IssueData, PullExtraState, ThreadState};

pub fn now_iso() -> String {
    ago(0)
}
pub fn mins_ago(m: u64) -> String {
    ago(m * 60)
}
pub fn hours_ago(h: u64) -> String {
    ago(h * 3600)
}
pub fn days_ago(d: u64) -> String {
    ago(d * 86400)
}

pub fn ago(secs: u64) -> String {
    let unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs().saturating_sub(secs);
    let days = (unix / 86400) as i64;
    let rem = unix % 86400;
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

pub fn user(id: u64, login: &str, name: &str, kind: &str) -> Value {
    json!({
        "id": id,
        "login": login,
        "name": name,
        "avatar_url": "",
        "html_url": format!("https://github.com/{login}"),
        "type": kind,
    })
}

fn mona() -> Value {
    user(1, "mona-dev", "Mona Dev", "User")
}
fn sam() -> Value {
    user(2, "sam-work", "Sam Work", "User")
}
fn ada() -> Value {
    user(3, "ada", "Ada Lin", "User")
}
fn linus() -> Value {
    user(4, "linus-k", "Linus K", "User")
}
fn priya() -> Value {
    user(5, "priya-ops", "Priya Ops", "User")
}
fn bot() -> Value {
    user(99, "rocket-bot[bot]", "Rocket Bot", "Bot")
}

fn label(name: &str, color: &str, desc: &str) -> Value {
    json!({"node_id": format!("L_{name}"), "name": name, "color": color, "description": desc})
}

pub fn repo_json(id: u64, owner: &str, owner_id: u64, name: &str, lang: &str, desc: &str) -> Value {
    let full = format!("{owner}/{name}");
    json!({
        "id": id,
        "node_id": format!("R_{id}"),
        "name": name,
        "full_name": full,
        "owner": user(owner_id, owner, owner, "Organization"),
        "private": false,
        "fork": false,
        "archived": false,
        "html_url": format!("https://github.com/{owner}/{name}"),
        "description": desc,
        "default_branch": "main",
        "language": lang,
        "stargazers_count": 420 + id,
        "forks_count": 32,
        "subscribers_count": 18,
        "open_issues_count": 14,
        "homepage": "https://acme.example/rocket",
        "topics": ["rust", "propulsion", "telemetry", "embedded"],
        "license": {"key": "mit", "name": "MIT License", "spdx_id": "MIT"},
        "pushed_at": mins_ago(12),
        "updated_at": mins_ago(12),
        "visibility": "public",
        "permissions": {"admin": false, "maintain": true, "push": true, "triage": true, "pull": true},
        "allow_merge_commit": true,
        "allow_squash_merge": true,
        "allow_rebase_merge": true,
        "allow_auto_merge": true,
        "delete_branch_on_merge": true,
    })
}

pub fn empty_reactions() -> Value {
    json!({
        "total_count": 0, "+1": 0, "-1": 0, "laugh": 0,
        "hooray": 0, "confused": 0, "heart": 0, "rocket": 0, "eyes": 0
    })
}

fn git_actor(name: &str, email: &str, date: &str) -> Value {
    json!({"name": name, "email": email, "date": date})
}

pub fn build_state() -> DemoState {
    let mut users = HashMap::new();
    users.insert("demo-1".into(), mona());
    users.insert("demo-2".into(), sam());
    users.insert("fake-gh-mona-dev".into(), mona());
    users.insert("fake-gh-sam-work".into(), sam());

    let r_rocket = repo_json(101, "acme", 1000, "rocket", "Rust", "High-thrust propulsion control");
    let r_web = repo_json(102, "acme", 1000, "website", "TypeScript", "Acme public site and docs");
    let r_api = repo_json(103, "moonbase", 1001, "api", "Rust", "Moonbase telemetry API");
    let mut r_cli = repo_json(104, "moonbase", 1001, "cli", "Rust", "Command-line tools for Moonbase");

    r_cli["permissions"]["admin"] = json!(true);
    let mut repos = HashMap::new();
    repos.insert("acme/rocket".into(), r_rocket.clone());
    repos.insert("acme/website".into(), r_web.clone());
    repos.insert("moonbase/api".into(), r_api.clone());
    repos.insert("moonbase/cli".into(), r_cli.clone());

    let mut issues = HashMap::new();
    issues.insert(("acme/rocket".into(), 42), pr_rocket_42(&r_rocket));
    issues.insert(("acme/rocket".into(), 40), pr_rocket_40(&r_rocket));
    issues.insert(("acme/website".into(), 7), pr_website_7(&r_web));
    issues.insert(("acme/rocket".into(), 38), issue_rocket_38());
    issues.insert(("acme/rocket".into(), 39), issue_rocket_39());
    issues.insert(("acme/website".into(), 3), issue_website_3());

    issues.insert(("acme/website".into(), 9), super::rich::launch_plan(&mona(), &sam()));
    issues.insert(("acme/website".into(), 10), super::rich::landing_site(&mona()));

    super::stacks::seed_pulls(&r_rocket, &mut issues);
    super::walled::add(&mut repos, &mut issues);

    let (notifs_1, inbox_items) = notifications_user_1(&repos);
    let notifs_2 = notifications_user_2(&repos);
    let mut notifications = HashMap::new();
    notifications.insert(1, notifs_1);
    notifications.insert(2, notifs_2);

    let next_number = HashMap::from([
        ("acme/rocket".into(), 43),
        ("acme/website".into(), 10),
        ("moonbase/api".into(), 110),
        ("moonbase/cli".into(), 63),
    ]);
    let mut next_number = next_number;
    next_number.insert("acme/website".into(), 11);

    let labels = demo_labels(&repos);
    let milestones = demo_milestones(&repos);
    let people = demo_people(&repos);
    let teams = demo_teams(&repos);
    let issue_types = demo_issue_types();
    let templates = demo_templates(&repos);
    let sub_issues = HashMap::from([(("acme/rocket".into(), 38), vec![3900])]);

    DemoState {
        update: std::env::var("OXEL_DEMO_UPDATE").ok(),
        queue: vec![],
        pending: HashMap::new(),
        new_repos: super::repos::DemoRepos::default(),
        files: super::files::DemoFiles::default(),
        new_releases: super::releases::DemoReleases::default(),
        insights: super::insights::DemoInsights::default(),
        security: super::security::build_security(),
        settings: super::settings::DemoSettings::default(),
        rules: super::rules::DemoRules::default(),
        next_id: 10_000,
        next_number,
        users,
        codespaces: super::codespaces::build(&repos),
        repos,
        issues,
        notifications,
        invited: super::inbox::invited(),
        inbox_items,
        labels,
        milestones,
        people,
        teams,
        issue_types,
        templates,
        sub_issues,
        issue_links: super::issue_links::IssueLinks::default(),
        code: super::code::build_code(),
        actions: super::actions::build_actions(),
        automation: super::automation::DemoAutomation::default(),
        hooks: super::hooks::DemoHooks::default(),
        properties: Default::default(),
        sites: Default::default(),
        agents: super::agents::build_agents(),
        gists: super::gists::build_gists(),
        packages: super::packages::build(),
        discussions: super::discussions::build(),
        projects: super::projects::build_projects(),
        blocked: Default::default(),
        my_reactions: [("IC_808".into(), "+1".into()), ("PR_acme_rocket_42".into(), "rocket".into())].into(),
        starred: ["acme/rocket".to_string()].into(),
        watching: HashMap::new(),
        following: std::collections::HashSet::new(),
        statuses: HashMap::new(),
        profile_edits: HashMap::new(),
        social_accounts: HashMap::new(),
        star_lists: super::star_lists::build(),
        account: super::account::build(),
        stacks: super::stacks::DemoStacks::build(),
    }
}

const PR42_HEAD: &str = "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2";
const PR42_BASE: &str = "0011223344556677889900112233445566778899";

const PR42_BODY_HTML: &str = r#"<h2>Streaming thruster telemetry</h2>
<p>Replaces the polling burn loop with a <strong>bounded async stream</strong> and <em>adaptive smoothing</em> in <code>Engine::step</code>. See <a href="https://example.invalid/rocket/rfc-19">RFC-19</a> and ping <a class="user-mention" href="https://github.com/mona-dev">@mona-dev</a> for review.</p>
<h3>Highlights</h3>
<ul>
<li>Removes <code>src/legacy_burn.rs</code> and renames <code>src/rocket_lib.rs</code> to <code>src/lib.rs</code>.</li>
<li>Adds TypeScript telemetry decoder in <code>web/telemetry.ts</code>.</li>
</ul>
<ol>
<li>Run <code>cargo test</code> locally.</li>
<li>Verify thrust curve plots against baseline.</li>
</ol>
<ul class="contains-task-list">
<li class="task-list-item"><input type="checkbox" class="task-list-item-checkbox" disabled checked> Unit tests for smoothing window</li>
<li class="task-list-item"><input type="checkbox" class="task-list-item-checkbox" disabled> Soak test on staging rig</li>
</ul>
<table>
<thead><tr><th align="left">Stage</th><th align="center">Latency</th><th align="right">Delta</th></tr></thead>
<tbody>
<tr><td align="left">Burn loop</td><td align="center">4.2 ms</td><td align="right">-38%</td></tr>
<tr><td align="left">Sink flush</td><td align="center">1.1 ms</td><td align="right">-12%</td></tr>
</tbody>
</table>
<div class="highlight highlight-source-rust"><pre><span class="pl-k">pub</span> <span class="pl-k">fn</span> <span class="pl-en">step</span>(<span class="pl-k">&amp;mut</span> <span class="pl-smi">self</span>, <span class="pl-smi">pressure</span>: <span class="pl-k">f64</span>) -&gt; <span class="pl-k">f64</span> {
    <span class="pl-k">let</span> smoothed = <span class="pl-smi">self</span>.last * <span class="pl-c1">0.25</span> + pressure * <span class="pl-c1">0.75</span>;
    <span class="pl-smi">self</span>.last = smoothed;
    smoothed
}</pre></div>
<blockquote><p>Measure twice, ignite once.</p></blockquote>
<div class="markdown-alert markdown-alert-note"><p class="markdown-alert-title">Note</p><p>Telemetry frames use protocol v2; older dashboards will ignore unknown fields.</p></div>
<details><summary>Benchmark environment</summary><p>Measured on M3 Pro, Rust 1.85, release profile with LTO enabled.</p></details>"#;

const ENGINE_HUNK_2: &str = "\
@@ -28,7 +31,11 @@ impl Engine {
 pub fn step(&mut self, pressure: f64) -> f64 {
     let target = (pressure * self.throttle).clamp(0.0, 1.0);
-    if target < 0.05 {
-        return 0.0;
-    }
+    if target < 0.02 {
+        self.emit(\"idle\", target);
+        return 0.0;
+    }
+    let smoothed = self.last * 0.25 + target * 0.75;
+    self.last = smoothed;
+    self.emit(\"burn\", smoothed);
     self.apply_curve(smoothed)
 }";

const SUGGESTION_HTML: &str = r#"<p dir="auto">Something like this?</p>
  <div class="my-2 border rounded-2 js-suggested-changes-blob diff-view js-check-hidden-unicode" id="">
    <div class="f6 p-2 lh-condensed border-bottom d-flex">
      <div class="flex-auto flex-items-center color-fg-muted">
        Suggested change
      </div>
    </div>
    <div itemprop="text" class="blob-wrapper data file rounded-0">
      <table class="d-table tab-size mb-0 width-full" data-paste-markdown-skip="">
          <tbody><tr class="border-0">
            <td class="blob-num blob-num-deletion" data-line-number="37"></td>
            <td class="border-0 px-2 py-1 blob-code-inner blob-code-deletion js-blob-code-deletion blob-code-marker-deletion">    <span class="pl-k">let</span> smoothed = <span class="pl-smi">self</span>.last * <span class="pl-c1">0.25</span> + target * <span class="pl-c1">0.75</span>;</td>
          </tr>
          <tr class="border-0">
            <td class="blob-num blob-num-addition" data-line-number="37"></td>
            <td class="border-0 px-2 py-1 blob-code-inner blob-code-addition js-blob-code-addition blob-code-marker-addition">    <span class="pl-k">let</span> smoothed = <span class="pl-en">lerp</span>(<span class="pl-smi">self</span>.last, target, <span class="pl-c1">SMOOTH_ALPHA</span>);</td>
          </tr>
          <tr class="border-0">
            <td class="blob-num blob-num-addition" data-line-number="38"></td>
            <td class="border-0 px-2 py-1 blob-code-inner blob-code-addition js-blob-code-addition blob-code-marker-addition">    <span class="pl-en">debug_assert!</span>(smoothed.<span class="pl-en">is_finite</span>());</td>
          </tr>
      </tbody></table>
    </div>
    <div class="js-apply-changes"></div>
  </div>"#;

const SUGGESTION_2_HTML: &str = r#"<p dir="auto">Skip the event when nothing burns:</p>
  <div class="my-2 border rounded-2 js-suggested-changes-blob diff-view js-check-hidden-unicode" id="">
    <div class="f6 p-2 lh-condensed border-bottom d-flex">
      <div class="flex-auto flex-items-center color-fg-muted">
        Suggested change
      </div>
    </div>
    <div itemprop="text" class="blob-wrapper data file rounded-0">
      <table class="d-table tab-size mb-0 width-full" data-paste-markdown-skip="">
          <tbody><tr class="border-0">
            <td class="blob-num blob-num-deletion" data-line-number="39"></td>
            <td class="border-0 px-2 py-1 blob-code-inner blob-code-deletion js-blob-code-deletion blob-code-marker-deletion">    <span class="pl-smi">self</span>.<span class="pl-en">emit</span>(<span class="pl-s">"burn"</span>, smoothed);</td>
          </tr>
          <tr class="border-0">
            <td class="blob-num blob-num-addition" data-line-number="39"></td>
            <td class="border-0 px-2 py-1 blob-code-inner blob-code-addition js-blob-code-addition blob-code-marker-addition">    <span class="pl-k">if</span> smoothed &gt; <span class="pl-c1">0.0</span> {</td>
          </tr>
          <tr class="border-0">
            <td class="blob-num blob-num-addition" data-line-number="40"></td>
            <td class="border-0 px-2 py-1 blob-code-inner blob-code-addition js-blob-code-addition blob-code-marker-addition">        <span class="pl-smi">self</span>.<span class="pl-en">emit</span>(<span class="pl-s">"burn"</span>, smoothed);</td>
          </tr>
          <tr class="border-0">
            <td class="blob-num blob-num-addition" data-line-number="41"></td>
            <td class="border-0 px-2 py-1 blob-code-inner blob-code-addition js-blob-code-addition blob-code-marker-addition">    }</td>
          </tr>
      </tbody></table>
    </div>
    <div class="js-apply-changes"></div>
  </div>"#;

const ENGINE_PATCH: &str = "\
@@ -1,6 +1,9 @@
 use std::time::Duration;
+use std::sync::Arc;
+use crate::telemetry::Sink;
 
 pub struct Engine {
     throttle: f64,
-    interval: Duration,
+    interval: Duration,
+    sink: Option<Arc<Sink>>,
 }
@@ -28,7 +31,11 @@ impl Engine {
 pub fn step(&mut self, pressure: f64) -> f64 {
     let target = (pressure * self.throttle).clamp(0.0, 1.0);
-    if target < 0.05 {
-        return 0.0;
-    }
+    if target < 0.02 {
+        self.emit(\"idle\", target);
+        return 0.0;
+    }
+    let smoothed = self.last * 0.25 + target * 0.75;
+    self.last = smoothed;
+    self.emit(\"burn\", smoothed);
     self.apply_curve(smoothed)
 }
@@ -72,5 +79,8 @@ impl Engine {
 fn apply_curve(&self, val: f64) -> f64 {
     let scaled = val.powf(1.2);
-    scaled.min(1.0)
+    if scaled.is_nan() {
+        return 0.0;
+    }
+    scaled.clamp(0.0, 1.0)
 }";

const LIB_PATCH: &str = "\
@@ -1,5 +1,7 @@
 pub mod engine;
-pub mod legacy_burn;
+pub mod telemetry;
+
+pub const STREAM_VERSION: u32 = 2;
 
 pub fn version() -> &'static str {
     \"2.4.0\"";

const TELEMETRY_TS_PATCH: &str = "\
@@ -0,0 +1,12 @@
+export interface Frame {
+  kind: \"idle\" | \"burn\";
+  value: number;
+  ts: number;
+}
+
+export function decodeFrame(raw: string): Frame {
+  const parsed = JSON.parse(raw) as Frame;
+  if (typeof parsed.value !== \"number\") {
+    throw new Error(\"invalid telemetry frame\");
+  }
+  return parsed;
+}";

const LEGACY_REMOVED_PATCH: &str = "\
@@ -1,8 +0,0 @@
-pub fn legacy_step(p: f64) -> f64 {
-    if p < 0.05 {
-        0.0
-    } else {
-        p.min(1.0)
-    }
-}
-// deprecated";

const DOCS_PATCH: &str = "\
@@ -1,4 +1,9 @@
 # Streaming Telemetry
 
-Frames are emitted once per second.
+Frames are emitted on every `Engine::step` tick using protocol v2.
+
+## Format
+
+Each frame carries `kind`, `value`, and `ts` fields.
+
 See `web/telemetry.ts` for the reference decoder.";

fn pr_rocket_42(repo: &Value) -> IssueData {
    let created = days_ago(3);
    let updated = mins_ago(14);
    let labels = vec![
        label("performance", "0e8a16", "Latency or throughput improvement"),
        label("telemetry", "1d76db", "Streaming metrics"),
    ];
    let body_md = "## Streaming thruster telemetry\n\nReplaces the polling burn loop with a bounded async stream.";
    let c1_sha = "1111111111111111111111111111111111111111";
    let c2_sha = "2222222222222222222222222222222222222222";
    let c3_sha = PR42_HEAD;

    let pr = json!({
        "id": 4200, "node_id": "PR_acme_rocket_42", "number": 42,
        "title": "Stream thruster telemetry from Engine::step",
        "state": "open", "draft": false, "merged": false,
        "merged_at": null, "merged_by": null, "merge_commit_sha": null,
        "mergeable": true, "mergeable_state": "unstable", "rebaseable": true,
        "html_url": "https://github.com/acme/rocket/pull/42",
        "user": ada(), "body": body_md, "body_html": PR42_BODY_HTML,
        "author_association": "MEMBER",
        "labels": labels, "assignees": [ada()],
        "requested_reviewers": [mona()], "requested_teams": [],
        "milestone": null,
        "created_at": created, "updated_at": updated, "closed_at": null,
        "comments": 3, "review_comments": 5, "commits": 3,
        "additions": 35, "deletions": 14, "changed_files": 6,
        "head": {"label": "acme:feat/streaming-thruster", "ref": "feat/streaming-thruster", "sha": PR42_HEAD, "user": ada(), "repo": repo},
        "base": {"label": "acme:main", "ref": "main", "sha": PR42_BASE, "user": repo["owner"], "repo": repo},
        "auto_merge": null, "locked": false, "maintainer_can_modify": true,
    });

    let issue = json!({
        "id": 4200, "node_id": "PR_acme_rocket_42", "number": 42,
        "title": "Stream thruster telemetry from Engine::step",
        "state": "open", "state_reason": null,
        "html_url": "https://github.com/acme/rocket/pull/42",
        "user": ada(), "labels": labels, "assignees": [ada()],
        "milestone": null, "comments": 3,
        "created_at": created, "updated_at": updated, "closed_at": null,
        "body": body_md, "body_html": PR42_BODY_HTML,
        "author_association": "MEMBER", "draft": false, "locked": false,
        "pull_request": {"html_url": "https://github.com/acme/rocket/pull/42", "merged_at": null},
        "repository_url": "https://api.github.com/repos/acme/rocket",
        "reactions": {"total_count": 4, "+1": 2, "-1": 0, "laugh": 0, "hooray": 0, "confused": 0, "heart": 1, "rocket": 1, "eyes": 0},
        "closed_by": null,
    });

    let commits = vec![
        json!({
            "sha": c1_sha, "html_url": format!("https://github.com/acme/rocket/commit/{c1_sha}"),
            "author": ada(), "committer": ada(),
            "commit": {
                "message": "Rename rocket_lib.rs to lib.rs and add telemetry module",
                "author": git_actor("Ada Lin", "ada@acme.invalid", &days_ago(3)),
                "committer": git_actor("Ada Lin", "ada@acme.invalid", &days_ago(3)),
                "comment_count": 0,
                "verification": {"verified": true, "reason": "valid"},
            },
            "parents": [{"sha": PR42_BASE}],
        }),
        json!({
            "sha": c2_sha, "html_url": format!("https://github.com/acme/rocket/commit/{c2_sha}"),
            "author": ada(), "committer": ada(),
            "commit": {
                "message": "Add exponential smoothing and telemetry frames to Engine::step",
                "author": git_actor("Ada Lin", "ada@acme.invalid", &days_ago(2)),
                "committer": git_actor("Ada Lin", "ada@acme.invalid", &days_ago(2)),
                "comment_count": 0,
                "verification": {"verified": true, "reason": "valid"},
            },
            "parents": [{"sha": c1_sha}],
        }),
        json!({
            "sha": c3_sha, "html_url": format!("https://github.com/acme/rocket/commit/{c3_sha}"),
            "author": ada(), "committer": ada(),
            "commit": {
                "message": "Add TypeScript decoder and update streaming docs\n\nIncludes thrust curve asset.",
                "author": git_actor("Ada Lin", "ada@acme.invalid", &hours_ago(5)),
                "committer": git_actor("Ada Lin", "ada@acme.invalid", &hours_ago(5)),
                "comment_count": 0,
                "verification": {"verified": true, "reason": "valid"},
            },
            "parents": [{"sha": c2_sha}],
        }),
    ];

    let timeline = vec![
        json!({
            "event": "committed", "sha": c1_sha,
            "message": "Rename rocket_lib.rs to lib.rs and add telemetry module",
            "author": git_actor("Ada Lin", "ada@acme.invalid", &days_ago(3)),
            "committer": git_actor("Ada Lin", "ada@acme.invalid", &days_ago(3)),
            "html_url": format!("https://github.com/acme/rocket/commit/{c1_sha}"),
        }),
        json!({
            "event": "committed", "sha": c2_sha,
            "message": "Add exponential smoothing and telemetry frames to Engine::step\n\nThe factor is 0.2 for now. A lower one hides the ignition spike.",
            "author": git_actor("Ada Lin", "ada@acme.invalid", &days_ago(2)),
            "committer": git_actor("Ada Lin", "ada@acme.invalid", &days_ago(2)),
            "html_url": format!("https://github.com/acme/rocket/commit/{c2_sha}"),
        }),
        json!({
            "event": "labeled", "id": 801, "actor": ada(),
            "label": label("performance", "0e8a16", "Latency or throughput improvement"),
            "created_at": days_ago(3),
        }),
        json!({
            "event": "renamed", "id": 802, "actor": ada(),
            "rename": {"from": "WIP: telemetry stream", "to": "Stream thruster telemetry from Engine::step"},
            "created_at": days_ago(2),
        }),
        json!({
            "event": "commented", "id": 803, "node_id": "IC_803", "actor": bot(), "user": bot(),
            "body": "Preview build ready: 4.2 ms p99 latency (-38% vs main).",
            "body_html": "<p>Preview build ready: <strong>4.2 ms</strong> p99 latency (<code>-38%</code> vs <code>main</code>).</p>",
            "created_at": days_ago(2), "updated_at": days_ago(2),
            "html_url": "https://github.com/acme/rocket/pull/42#issuecomment-803",
            "author_association": "NONE", "reactions": empty_reactions(),
        }),
        json!({
            "event": "review_requested", "id": 804, "actor": ada(),
            "review_requester": ada(), "requested_reviewer": mona(),
            "created_at": days_ago(2),
        }),
        json!({
            "event": "reviewed", "id": 900, "node_id": "PRR_900", "user": mona(), "actor": mona(),
            "state": "changes_requested",
            "body": "Looks very close! Left a note on the smoothing factor in `src/engine.rs`.",
            "body_html": "<p>Looks very close! Left a note on the smoothing factor in <code>src/engine.rs</code>.</p>",
            "submitted_at": days_ago(1), "created_at": days_ago(1),
            "commit_id": c2_sha,
            "html_url": "https://github.com/acme/rocket/pull/42#pullrequestreview-900",
            "author_association": "MEMBER",
        }),
        json!({
            "event": "cross-referenced", "id": 805, "actor": priya(),
            "created_at": hours_ago(18),
            "source": {
                "type": "issue",
                "issue": {
                    "id": 3800, "number": 38, "title": "Telemetry stalls under cold-start thrust",
                    "state": "open", "html_url": "https://github.com/acme/rocket/issues/38",
                    "repository_url": "https://api.github.com/repos/acme/rocket",
                    "user": priya(), "created_at": days_ago(6), "updated_at": hours_ago(3),
                }
            }
        }),
        json!({
            "event": "committed", "sha": c3_sha,
            "message": "Add TypeScript decoder and update streaming docs",
            "author": git_actor("Ada Lin", "ada@acme.invalid", &hours_ago(5)),
            "committer": git_actor("Ada Lin", "ada@acme.invalid", &hours_ago(5)),
            "html_url": format!("https://github.com/acme/rocket/commit/{c3_sha}"),
        }),
        json!({
            "event": "head_ref_force_pushed", "id": 806, "actor": ada(),
            "commit_id": c3_sha, "created_at": hours_ago(4),
        }),
        json!({
            "event": "reviewed", "id": 901, "node_id": "PRR_901", "user": linus(), "actor": linus(),
            "state": "approved", "body": "", "body_html": "",
            "submitted_at": hours_ago(2), "created_at": hours_ago(2),
            "commit_id": c3_sha,
            "html_url": "https://github.com/acme/rocket/pull/42#pullrequestreview-901",
            "author_association": "COLLABORATOR",
        }),
        json!({
            "event": "commented", "id": 807, "node_id": "IC_807", "actor": mona(), "user": mona(),
            "body": "Re-checking the latest force-push now — thanks for the quick rebase!",
            "body_html": "<p>Re-checking the latest force-push now — thanks for the quick rebase!</p>",
            "created_at": hours_ago(1), "updated_at": hours_ago(1),
            "html_url": "https://github.com/acme/rocket/pull/42#issuecomment-807",
            "author_association": "MEMBER", "reactions": empty_reactions(),
        }),
        json!({
            "event": "commented", "id": 808, "node_id": "IC_808", "actor": ada(), "user": ada(),
            "body": "Updated the curve clamp and added the staging check.",
            "body_html": "<p>Updated the curve clamp and added the staging check.</p>",
            "created_at": mins_ago(14), "updated_at": mins_ago(14),
            "html_url": "https://github.com/acme/rocket/pull/42#issuecomment-808",
            "author_association": "MEMBER",
            "reactions": {"total_count": 6, "+1": 3, "-1": 0, "laugh": 0, "hooray": 0, "confused": 0, "heart": 2, "rocket": 1, "eyes": 0},
        }),
    ];

    let review_comments = vec![
        json!({
            "id": 1001, "node_id": "PRRC_1001", "pull_request_review_id": 900, "in_reply_to_id": null,
            "user": mona(),
            "body": "Should the smoothing weight `0.75` be configurable on `Engine`?",
            "body_html": "<p>Should the smoothing weight <code>0.75</code> be configurable on <code>Engine</code>?</p>",
            "path": "src/engine.rs", "line": 37, "original_line": 37, "side": "RIGHT",
            "diff_hunk": ENGINE_HUNK_2, "commit_id": PR42_HEAD, "original_commit_id": c2_sha,
            "created_at": days_ago(1), "updated_at": days_ago(1),
            "html_url": "https://github.com/acme/rocket/pull/42#discussion_r1001",
            "author_association": "MEMBER", "reactions": empty_reactions(), "subject_type": "line",
        }),
        json!({
            "id": 1002, "node_id": "PRRC_1002", "pull_request_review_id": 900, "in_reply_to_id": 1001,
            "user": ada(),
            "body": "Good call — I kept it constant for now to avoid changing the config schema.",
            "body_html": "<p>Good call — I kept it constant for now to avoid changing the config schema.</p>",
            "path": "src/engine.rs", "line": 37, "original_line": 37, "side": "RIGHT",
            "diff_hunk": ENGINE_HUNK_2, "commit_id": PR42_HEAD, "original_commit_id": c2_sha,
            "created_at": hours_ago(16), "updated_at": hours_ago(16),
            "html_url": "https://github.com/acme/rocket/pull/42#discussion_r1002",
            "author_association": "MEMBER", "reactions": empty_reactions(), "subject_type": "line",
        }),
        json!({
            "id": 1003, "node_id": "PRRC_1003", "pull_request_review_id": 900, "in_reply_to_id": 1001,
            "user": mona(),
            "body": "Makes sense, let's extract a named constant `SMOOTH_ALPHA` at least.",
            "body_html": "<p>Makes sense, let's extract a named constant <code>SMOOTH_ALPHA</code> at least.</p>",
            "path": "src/engine.rs", "line": 37, "original_line": 37, "side": "RIGHT",
            "diff_hunk": ENGINE_HUNK_2, "commit_id": PR42_HEAD, "original_commit_id": c2_sha,
            "created_at": hours_ago(3), "updated_at": hours_ago(3),
            "html_url": "https://github.com/acme/rocket/pull/42#discussion_r1003",
            "author_association": "MEMBER", "reactions": empty_reactions(), "subject_type": "line",
        }),
        json!({
            "id": 1005, "node_id": "PRRC_1005", "pull_request_review_id": 900, "in_reply_to_id": 1001,
            "user": linus(),
            "body": "Something like this?\r\n```suggestion\r\n    let smoothed = lerp(self.last, target, SMOOTH_ALPHA);\r\n    debug_assert!(smoothed.is_finite());\r\n```",
            "body_html": SUGGESTION_HTML,
            "path": "src/engine.rs", "line": 37, "original_line": 37, "side": "RIGHT",
            "diff_hunk": ENGINE_HUNK_2, "commit_id": PR42_HEAD, "original_commit_id": c2_sha,
            "created_at": hours_ago(2), "updated_at": hours_ago(2),
            "html_url": "https://github.com/acme/rocket/pull/42#discussion_r1005",
            "author_association": "COLLABORATOR", "reactions": empty_reactions(), "subject_type": "line",
        }),
        json!({
            "id": 1006, "node_id": "PRRC_1006", "pull_request_review_id": 901, "in_reply_to_id": null,
            "user": linus(),
            "body": "Skip the event when nothing burns:\r\n```suggestion\r\n    if smoothed > 0.0 {\r\n        self.emit(\"burn\", smoothed);\r\n    }\r\n```",
            "body_html": SUGGESTION_2_HTML,
            "path": "src/engine.rs", "line": 39, "original_line": 39, "side": "RIGHT",
            "diff_hunk": ENGINE_HUNK_2, "commit_id": PR42_HEAD, "original_commit_id": PR42_HEAD,
            "created_at": hours_ago(2), "updated_at": hours_ago(2),
            "html_url": "https://github.com/acme/rocket/pull/42#discussion_r1006",
            "author_association": "COLLABORATOR", "reactions": empty_reactions(), "subject_type": "line",
        }),
        json!({
            "id": 1004, "node_id": "PRRC_1004", "pull_request_review_id": 901, "in_reply_to_id": null,
            "user": linus(),
            "body": "Nice bump to `STREAM_VERSION = 2`.",
            "body_html": "<p>Nice bump to <code>STREAM_VERSION = 2</code>.</p>",
            "path": "src/lib.rs", "line": 4, "original_line": 4, "side": "RIGHT",
            "diff_hunk": LIB_PATCH, "commit_id": PR42_HEAD, "original_commit_id": PR42_HEAD,
            "created_at": hours_ago(2), "updated_at": hours_ago(2),
            "html_url": "https://github.com/acme/rocket/pull/42#discussion_r1004",
            "author_association": "COLLABORATOR", "reactions": empty_reactions(), "subject_type": "line",
        }),
    ];

    let files = vec![
        json!({
            "sha": "f101", "filename": "src/engine.rs", "previous_filename": null,
            "status": "modified", "additions": 14, "deletions": 5, "changes": 19,
            "patch": ENGINE_PATCH, "blob_url": format!("https://github.com/acme/rocket/blob/{PR42_HEAD}/src/engine.rs"),
        }),
        json!({
            "sha": "f102", "filename": "web/telemetry.ts", "previous_filename": null,
            "status": "added", "additions": 12, "deletions": 0, "changes": 12,
            "patch": TELEMETRY_TS_PATCH, "blob_url": format!("https://github.com/acme/rocket/blob/{PR42_HEAD}/web/telemetry.ts"),
        }),
        json!({
            "sha": "f103", "filename": "src/legacy_burn.rs", "previous_filename": null,
            "status": "removed", "additions": 0, "deletions": 8, "changes": 8,
            "patch": LEGACY_REMOVED_PATCH, "blob_url": format!("https://github.com/acme/rocket/blob/{PR42_BASE}/src/legacy_burn.rs"),
        }),
        json!({
            "sha": "f104", "filename": "src/lib.rs", "previous_filename": "src/rocket_lib.rs",
            "status": "renamed", "additions": 3, "deletions": 1, "changes": 4,
            "patch": LIB_PATCH, "blob_url": format!("https://github.com/acme/rocket/blob/{PR42_HEAD}/src/lib.rs"),
        }),
        json!({
            "sha": "f105", "filename": "assets/thrust-curve.png", "previous_filename": null,
            "status": "added", "additions": 0, "deletions": 0, "changes": 0,
            "patch": null, "blob_url": format!("https://github.com/acme/rocket/blob/{PR42_HEAD}/assets/thrust-curve.png"),
        }),
        json!({
            "sha": "f106", "filename": "docs/streaming.md", "previous_filename": null,
            "status": "modified", "additions": 6, "deletions": 1, "changes": 7,
            "patch": DOCS_PATCH, "blob_url": format!("https://github.com/acme/rocket/blob/{PR42_HEAD}/docs/streaming.md"),
        }),
    ];

    let app_ci = json!({"id": 15368, "slug": "github-actions", "name": "GitHub Actions"});
    let app_preview = json!({"id": 8329, "slug": "vercel", "name": "Vercel"});
    let check_runs = json!({
        "total_count": 6,
        "check_runs": [
            {
                "id": 5001, "name": "cargo test (macos)", "status": "completed", "conclusion": "success",
                "started_at": mins_ago(25), "completed_at": mins_ago(21),
                "html_url": "https://github.com/acme/rocket/actions/runs/9001/job/5001", "details_url": null,
                "app": app_ci, "output": {"title": "All 118 tests passed", "summary": "0 failed"},
            },
            {
                "id": 5002, "name": "cargo clippy", "status": "completed", "conclusion": "success",
                "started_at": mins_ago(25), "completed_at": mins_ago(23),
                "html_url": "https://github.com/acme/rocket/actions/runs/9001/job/5002", "details_url": null,
                "app": app_ci, "output": {"title": "No warnings", "summary": ""},
            },
            {
                "id": 5003, "name": "integration / thruster-sim", "status": "completed", "conclusion": "failure",
                "started_at": mins_ago(24), "completed_at": mins_ago(19),
                "html_url": "https://github.com/acme/rocket/actions/runs/9001/job/5003", "details_url": null,
                "app": app_ci, "output": {"title": "2 assertions failed in burn_loop_backoff", "summary": "Expected <= 0.02"},
            },
            {
                "id": 5004, "name": "build / release-universal", "status": "in_progress", "conclusion": null,
                "started_at": mins_ago(4), "completed_at": null,
                "html_url": "https://github.com/acme/rocket/actions/runs/9001/job/5004", "details_url": null,
                "app": app_ci, "output": {"title": null, "summary": null},
            },
            {
                "id": 5005, "name": "deploy / staging", "status": "completed", "conclusion": "skipped",
                "started_at": mins_ago(19), "completed_at": mins_ago(19),
                "html_url": "https://github.com/acme/rocket/runs/5005", "details_url": null,
                "app": app_ci, "output": {"title": "Skipped due to upstream failure", "summary": null},
            },
            {
                "id": 5006, "name": "Vercel", "status": "completed", "conclusion": "failure",
                "started_at": mins_ago(22), "completed_at": mins_ago(20),
                "html_url": "https://vercel.com/acme/rocket/5006", "details_url": null,
                "app": app_preview, "output": {"title": "Preview deployment failed", "summary": "Build error"},
            },
        ]
    });

    let status = json!({
        "state": "pending", "total_count": 1,
        "statuses": [{
            "context": "rig/telemetry-smoke", "state": "pending",
            "description": "Waiting for staging rig slot",
            "target_url": "https://example.invalid/rig/42", "created_at": mins_ago(10),
        }]
    });

    let mut viewed = HashMap::new();
    for path in [
        "src/engine.rs",
        "web/telemetry.ts",
        "src/legacy_burn.rs",
        "src/lib.rs",
        "assets/thrust-curve.png",
        "docs/streaming.md",
    ] {
        viewed.insert(path.into(), if path == "src/lib.rs" { "VIEWED".into() } else { "UNVIEWED".into() });
    }

    let extra = PullExtraState {
        node_id: "PR_acme_rocket_42".into(),
        review_decision: "CHANGES_REQUESTED".into(),
        subscription: "SUBSCRIBED".into(),
        latest_reviews: vec![
            json!({"databaseId": 900, "state": "CHANGES_REQUESTED", "author": {"login": "mona-dev", "avatarUrl": ""}}),
            json!({"databaseId": 901, "state": "APPROVED", "author": {"login": "linus-k", "avatarUrl": ""}}),
        ],
        latest_opinionated_reviews: vec![
            json!({"databaseId": 900, "state": "CHANGES_REQUESTED", "author": {"login": "mona-dev", "avatarUrl": ""}}),
            json!({"databaseId": 901, "state": "APPROVED", "author": {"login": "linus-k", "avatarUrl": ""}}),
        ],
        code_owners: vec!["mona-dev".into()],
        suggested_reviewers: vec![
            json!({"isAuthor": false, "isCommenter": true, "reviewer": {"login": "priya-ops", "avatarUrl": ""}}),
            json!({"isAuthor": false, "isCommenter": false, "reviewer": {"login": "sam-r", "avatarUrl": ""}}),
        ],
        threads: vec![
            ThreadState { id: "PRRT_1001".into(), resolved: false, comment_ids: vec![1001, 1002, 1003] },
            ThreadState { id: "PRRT_1006".into(), resolved: false, comment_ids: vec![1006] },
            ThreadState { id: "PRRT_1004".into(), resolved: true, comment_ids: vec![1004] },
        ],
        viewed,
        closing_issues: vec![json!({
            "number": 38, "title": "Telemetry stalls under cold-start thrust",
            "state": "OPEN", "repository": {"nameWithOwner": "acme/rocket"},
        })],
        queued: false,
        auto_merge: None,
        archived: false,
    };

    IssueData { issue, pr: Some(pr), timeline, review_comments, files, commits, check_runs, status, extra: Some(extra) }
}

fn pr_rocket_40(repo: &Value) -> IssueData {
    let (created, merged_at) = (days_ago(9), days_ago(7));
    let head = "4040404040404040404040404040404040404040";
    let pr = json!({
        "id": 4000, "node_id": "PR_acme_rocket_40", "number": 40,
        "title": "Tighten ignition timeout defaults",
        "state": "closed", "draft": false, "merged": true,
        "merged_at": merged_at, "merged_by": mona(), "merge_commit_sha": head,
        "mergeable": null, "mergeable_state": "unknown", "rebaseable": false,
        "html_url": "https://github.com/acme/rocket/pull/40",
        "user": mona(), "body": "Reduces ignition timeout from 10s to 4s.",
        "body_html": "<p>Reduces ignition timeout from <code>10s</code> to <code>4s</code>.</p>",
        "author_association": "MEMBER", "labels": [label("bug", "d73a4a", "Something isn't working")],
        "assignees": [mona()], "requested_reviewers": [], "requested_teams": [],
        "milestone": null, "created_at": created, "updated_at": merged_at, "closed_at": merged_at,
        "comments": 1, "review_comments": 0, "commits": 1, "additions": 4, "deletions": 2, "changed_files": 1,
        "head": {"label": "acme:fix/ignition-timeout", "ref": "fix/ignition-timeout", "sha": head, "user": mona(), "repo": repo},
        "base": {"label": "acme:main", "ref": "main", "sha": PR42_BASE, "user": repo["owner"], "repo": repo},
        "auto_merge": null, "locked": false, "maintainer_can_modify": false,
    });
    let issue = json!({
        "id": 4000, "node_id": "PR_acme_rocket_40", "number": 40,
        "title": "Tighten ignition timeout defaults", "state": "closed", "state_reason": null,
        "html_url": "https://github.com/acme/rocket/pull/40", "user": mona(),
        "labels": [label("bug", "d73a4a", "Something isn't working")], "assignees": [mona()],
        "milestone": null, "comments": 1,
        "created_at": created, "updated_at": merged_at, "closed_at": merged_at,
        "body": "Reduces ignition timeout from 10s to 4s.",
        "body_html": "<p>Reduces ignition timeout from <code>10s</code> to <code>4s</code>.</p>",
        "author_association": "MEMBER", "draft": false, "locked": false,
        "pull_request": {"html_url": "https://github.com/acme/rocket/pull/40", "merged_at": merged_at},
        "repository_url": "https://api.github.com/repos/acme/rocket",
        "reactions": empty_reactions(), "closed_by": mona(),
    });
    let timeline = vec![
        json!({
            "event": "reviewed", "id": 910, "user": ada(), "actor": ada(), "state": "approved",
            "body": "Ship it.", "body_html": "<p>Ship it.</p>", "submitted_at": merged_at, "created_at": merged_at,
        }),
        json!({"event": "merged", "id": 911, "actor": mona(), "commit_id": head, "created_at": merged_at}),
    ];
    let files = vec![json!({
        "sha": "f401", "filename": "src/ignition.rs", "previous_filename": null,
        "status": "modified", "additions": 2, "deletions": 1, "changes": 3,
        "patch": "@@ -1,3 +1,4 @@\n-pub const TIMEOUT_MS: u64 = 10_000;\n+pub const TIMEOUT_MS: u64 = 4_000;\n+// tightened default\n pub fn ready() -> bool { true }",
        "blob_url": format!("https://github.com/acme/rocket/blob/{head}/src/ignition.rs"),
    })];
    let commits = vec![json!({
        "sha": head, "html_url": format!("https://github.com/acme/rocket/commit/{head}"),
        "author": mona(), "committer": mona(),
        "commit": {"message": "Tighten ignition timeout defaults", "author": git_actor("Mona Dev", "mona@acme.invalid", &created), "committer": git_actor("Mona Dev", "mona@acme.invalid", &created), "comment_count": 0},
        "parents": [{"sha": PR42_BASE}],
    })];
    let extra = PullExtraState {
        node_id: "PR_acme_rocket_40".into(),
        review_decision: "APPROVED".into(),
        subscription: "SUBSCRIBED".into(),
        latest_reviews: vec![
            json!({"databaseId": 910, "state": "APPROVED", "author": {"login": "ada", "avatarUrl": ""}}),
        ],
        latest_opinionated_reviews: vec![
            json!({"databaseId": 910, "state": "APPROVED", "author": {"login": "ada", "avatarUrl": ""}}),
        ],
        code_owners: vec![],
        suggested_reviewers: vec![],
        threads: vec![],
        viewed: HashMap::from([("src/ignition.rs".into(), "VIEWED".into())]),
        closing_issues: vec![],
        queued: false,
        auto_merge: None,
        archived: false,
    };
    IssueData {
        issue,
        pr: Some(pr),
        timeline,
        review_comments: vec![],
        files,
        commits,
        check_runs: json!({"total_count": 0, "check_runs": []}),
        status: json!({"state": "success", "total_count": 0, "statuses": []}),
        extra: Some(extra),
    }
}

fn pr_website_7(repo: &Value) -> IssueData {
    let (created, updated) = (days_ago(2), hours_ago(2));
    let head = "7777777777777777777777777777777777777777";
    let pr = json!({
        "id": 700, "node_id": "PR_acme_website_7", "number": 7,
        "title": "Draft: refresh pricing comparison table",
        "state": "open", "draft": true, "merged": false,
        "merged_at": null, "merged_by": null, "merge_commit_sha": null,
        "mergeable": true, "mergeable_state": "draft", "rebaseable": true,
        "html_url": "https://github.com/acme/website/pull/7",
        "user": sam(), "body": "Early pass on the pricing page layout. @mona-dev thoughts?",
        "body_html": "<p>Early pass on the pricing page layout. <a class=\"user-mention\" href=\"https://github.com/mona-dev\">@mona-dev</a> thoughts?</p>",
        "author_association": "MEMBER", "labels": [label("design", "fbca04", "UI and layout")],
        "assignees": [sam()], "requested_reviewers": [], "requested_teams": [],
        "milestone": null, "created_at": created, "updated_at": updated, "closed_at": null,
        "comments": 1, "review_comments": 0, "commits": 1, "additions": 18, "deletions": 6, "changed_files": 1,
        "head": {"label": "acme:feat/pricing-refresh", "ref": "feat/pricing-refresh", "sha": head, "user": sam(), "repo": repo},
        "base": {"label": "acme:main", "ref": "main", "sha": PR42_BASE, "user": repo["owner"], "repo": repo},
        "auto_merge": null, "locked": false, "maintainer_can_modify": true,
    });
    let issue = json!({
        "id": 700, "node_id": "PR_acme_website_7", "number": 7,
        "title": "Draft: refresh pricing comparison table", "state": "open", "state_reason": null,
        "html_url": "https://github.com/acme/website/pull/7", "user": sam(),
        "labels": [label("design", "fbca04", "UI and layout")], "assignees": [sam()],
        "milestone": null, "comments": 1,
        "created_at": created, "updated_at": updated, "closed_at": null,
        "body": "Early pass on the pricing page layout. @mona-dev thoughts?",
        "body_html": "<p>Early pass on the pricing page layout. <a class=\"user-mention\" href=\"https://github.com/mona-dev\">@mona-dev</a> thoughts?</p>",
        "author_association": "MEMBER", "draft": true, "locked": false,
        "pull_request": {"html_url": "https://github.com/acme/website/pull/7", "merged_at": null},
        "repository_url": "https://api.github.com/repos/acme/website",
        "reactions": empty_reactions(), "closed_by": null,
    });
    let timeline = vec![json!({
        "event": "commented", "id": 701, "node_id": "IC_701", "actor": sam(), "user": sam(),
        "body": "Still tweaking mobile breakpoints.",
        "body_html": "<p>Still tweaking mobile breakpoints.</p>",
        "created_at": updated, "updated_at": updated,
        "html_url": "https://github.com/acme/website/pull/7#issuecomment-701",
        "author_association": "MEMBER", "reactions": empty_reactions(),
    })];
    let files = vec![json!({
        "sha": "f701", "filename": "src/pricing.tsx", "previous_filename": null,
        "status": "modified", "additions": 4, "deletions": 2, "changes": 6,
        "patch": "@@ -1,3 +1,5 @@\n-export const TIERS = [\"Free\", \"Pro\"];\n+export const TIERS = [\"Free\", \"Pro\", \"Team\"];\n+export const CURRENCY = \"USD\";\n export function Pricing() { return null; }",
        "blob_url": format!("https://github.com/acme/website/blob/{head}/src/pricing.tsx"),
    })];
    let commits = vec![json!({
        "sha": head, "html_url": format!("https://github.com/acme/website/commit/{head}"),
        "author": sam(), "committer": sam(),
        "commit": {"message": "WIP: add Team tier to pricing table", "author": git_actor("Sam Work", "sam@acme.invalid", &created), "committer": git_actor("Sam Work", "sam@acme.invalid", &created), "comment_count": 0},
        "parents": [{"sha": PR42_BASE}],
    })];
    let extra = PullExtraState {
        node_id: "PR_acme_website_7".into(),
        review_decision: "REVIEW_REQUIRED".into(),
        subscription: "SUBSCRIBED".into(),
        latest_reviews: vec![],
        latest_opinionated_reviews: vec![],
        code_owners: vec![],
        suggested_reviewers: vec![],
        threads: vec![],
        viewed: HashMap::from([("src/pricing.tsx".into(), "UNVIEWED".into())]),
        closing_issues: vec![],
        queued: false,
        auto_merge: None,
        archived: false,
    };
    IssueData {
        issue,
        pr: Some(pr),
        timeline,
        review_comments: vec![],
        files,
        commits,
        check_runs: json!({"total_count": 0, "check_runs": []}),
        status: json!({"state": "success", "total_count": 0, "statuses": []}),
        extra: Some(extra),
    }
}

fn issue_rocket_38() -> IssueData {
    let (created, updated) = (days_ago(6), hours_ago(3));
    let milestone = json!({
        "number": 5, "title": "v2.5", "state": "open",
        "due_on": ago(0), "open_issues": 4, "closed_issues": 11,
    });
    let labels = vec![
        label("bug", "d73a4a", "Something isn't working"),
        label("priority:high", "b60205", "Needs prompt attention"),
    ];
    let issue = json!({
        "id": 3800, "node_id": "I_acme_rocket_38", "number": 38,
        "title": "Telemetry stalls under cold-start thrust",
        "state": "open", "state_reason": null,
        "html_url": "https://github.com/acme/rocket/issues/38",
        "user": priya(), "labels": labels, "assignees": [mona()],
        "milestone": milestone, "comments": 4,
        "created_at": created, "updated_at": updated, "closed_at": null,
        "body": "When ambient temp drops below -10C, telemetry pauses for ~8 seconds.",
        "body_html": "<p>When ambient temp drops below <code>-10C</code>, telemetry pauses for ~8 seconds.</p>",
        "author_association": "MEMBER", "draft": false, "locked": false, "pull_request": null,
        "repository_url": "https://api.github.com/repos/acme/rocket",
        "reactions": {"total_count": 2, "+1": 2, "-1": 0, "laugh": 0, "hooray": 0, "confused": 0, "heart": 0, "rocket": 0, "eyes": 0},
        "closed_by": null,
        "type": {"name": "Bug", "color": "red"},
        "sub_issues_summary": {"total": 1, "completed": 0, "percent_completed": 0},
    });
    let timeline = vec![
        json!({
            "event": "commented", "id": 381, "node_id": "IC_381", "actor": mona(), "user": mona(),
            "body": "Reproduced on rig #2. Looks like the polling loop blocks on flush.",
            "body_html": "<p>Reproduced on rig #2. Looks like the polling loop blocks on flush.</p>",
            "created_at": days_ago(5), "updated_at": days_ago(5),
            "html_url": "https://github.com/acme/rocket/issues/38#issuecomment-381",
            "author_association": "MEMBER", "reactions": empty_reactions(),
        }),
        json!({
            "event": "commented", "id": 382, "node_id": "IC_382", "actor": ada(), "user": ada(),
            "body": "Opening #42 to move telemetry onto a bounded async stream.",
            "body_html": "<p>Opening <strong>#42</strong> to move telemetry onto a bounded async stream.</p>",
            "created_at": days_ago(3), "updated_at": days_ago(3),
            "html_url": "https://github.com/acme/rocket/issues/38#issuecomment-382",
            "author_association": "MEMBER", "pin": {"pinned_at": days_ago(2), "pinned_by": mona()}, "reactions": empty_reactions(),
        }),
        json!({
            "event": "commented", "id": 383, "node_id": "IC_383", "actor": linus(), "user": linus(),
            "body": "Confirmed the stall disappears with the new smoothing path.",
            "body_html": "<p>Confirmed the stall disappears with the new smoothing path.</p>",
            "created_at": days_ago(1), "updated_at": days_ago(1),
            "html_url": "https://github.com/acme/rocket/issues/38#issuecomment-383",
            "author_association": "COLLABORATOR", "minimized": {"reason": "outdated"}, "reactions": empty_reactions(),
        }),
        json!({
            "event": "commented", "id": 384, "node_id": "IC_384", "actor": priya(), "user": priya(),
            "body": "Thanks everyone, keeping this open until #42 lands.",
            "body_html": "<p>Thanks everyone, keeping this open until <strong>#42</strong> lands.</p>",
            "created_at": updated, "updated_at": updated,
            "html_url": "https://github.com/acme/rocket/issues/38#issuecomment-384",
            "author_association": "MEMBER", "reactions": empty_reactions(),
        }),
    ];
    IssueData {
        issue,
        pr: None,
        timeline,
        review_comments: vec![],
        files: vec![],
        commits: vec![],
        check_runs: json!({"total_count": 0, "check_runs": []}),
        status: json!({"state": "success", "total_count": 0, "statuses": []}),
        extra: None,
    }
}

fn issue_rocket_39() -> IssueData {
    let (created, updated) = (days_ago(4), hours_ago(6));
    let issue = json!({
        "id": 3900, "node_id": "I_acme_rocket_39", "number": 39,
        "title": "Add cold-chamber regression test for telemetry ring",
        "state": "open", "state_reason": null,
        "html_url": "https://github.com/acme/rocket/issues/39",
        "user": ada(), "labels": [label("telemetry", "0e8a16", "Telemetry subsystem")],
        "assignees": [ada()], "milestone": null, "comments": 0,
        "created_at": created, "updated_at": updated, "closed_at": null,
        "body": "Verify telemetry ring never blocks below -10C.",
        "body_html": "<p>Verify telemetry ring never blocks below -10C.</p>",
        "author_association": "MEMBER", "draft": false, "locked": false, "pinned": true,
        "pull_request": null,
        "repository_url": "https://api.github.com/repos/acme/rocket",
        "reactions": empty_reactions(), "closed_by": null,
        "type": {"name": "Task", "color": "blue"},
    });
    IssueData {
        issue,
        pr: None,
        timeline: vec![],
        review_comments: vec![],
        files: vec![],
        commits: vec![],
        check_runs: json!({"total_count": 0, "check_runs": []}),
        status: json!({"state": "success", "total_count": 0, "statuses": []}),
        extra: None,
    }
}

fn demo_labels(repos: &HashMap<String, Value>) -> HashMap<String, Vec<Value>> {
    let mut out = HashMap::new();
    for repo in repos.keys() {
        let mut list = vec![
            label("bug", "d73a4a", "Something isn't working"),
            label("enhancement", "a2eeef", "New feature or request"),
            label("documentation", "0075ca", "Improvements or additions to documentation"),
            label("priority:high", "b60205", "Needs prompt attention"),
            label("wontfix", "ffffff", "This will not be worked on"),
        ];
        if repo == "acme/rocket" {
            list.push(label("telemetry", "0e8a16", "Telemetry subsystem"));
            list.push(label("guidance", "1d76db", "Guidance and control"));
        } else if repo == "acme/website" {
            list.push(label("design", "fbca04", "UI and layout"));
        }
        out.insert(repo.clone(), list);
    }
    out
}

fn demo_milestones(repos: &HashMap<String, Value>) -> HashMap<String, Vec<Value>> {
    let mut out = HashMap::new();
    for repo in repos.keys() {
        out.insert(
            repo.clone(),
            vec![
                json!({
                    "number": 5, "title": "v2.5", "state": "open",
                    "due_on": ago(0), "open_issues": 4, "closed_issues": 11,
                }),
                json!({
                    "number": 6, "title": "v2.6", "state": "open",
                    "due_on": null, "open_issues": 2, "closed_issues": 0,
                }),
            ],
        );
    }
    out
}

fn demo_people(repos: &HashMap<String, Value>) -> HashMap<String, Vec<Value>> {
    let everyone = vec![mona(), sam(), ada(), linus(), priya()];
    repos.keys().map(|r| (r.clone(), everyone.clone())).collect()
}

fn demo_teams(repos: &HashMap<String, Value>) -> HashMap<String, Vec<Value>> {
    let mut out = HashMap::new();
    for repo in repos.keys() {
        let list = if repo.starts_with("acme/") {
            vec![
                json!({"id": 501, "name": "Propulsion", "slug": "propulsion"}),
                json!({"id": 502, "name": "Flight Software", "slug": "flight-software"}),
            ]
        } else {
            vec![json!({"id": 503, "name": "Platform", "slug": "platform"})]
        };
        out.insert(repo.clone(), list);
    }
    out
}

fn demo_issue_types() -> HashMap<String, Vec<Value>> {
    HashMap::from([(
        "acme".into(),
        vec![
            json!({"id": 1, "name": "Bug", "description": "An unexpected problem or behavior", "color": "red", "is_enabled": true}),
            json!({"id": 2, "name": "Feature", "description": "A request, idea, or new functionality", "color": "green", "is_enabled": true}),
            json!({"id": 3, "name": "Task", "description": "A specific piece of work", "color": "blue", "is_enabled": true}),
        ],
    )])
}

fn demo_templates(repos: &HashMap<String, Value>) -> HashMap<String, Value> {
    repos
        .keys()
        .map(|repo| {
            (
                repo.clone(),
                json!({
                    "viewerPermission": "WRITE",
                    "hasIssuesEnabled": true,
                    "isArchived": false,
                    "defaultBranchRef": {"name": "main"},
                    "issueTemplates": [
                        {
                            "name": "Bug report",
                            "about": "Report something that broke",
                            "title": "[Bug]: ",
                            "body": "## What happened\n\n## Steps to reproduce\n",
                            "filename": "bug_report.md"
                        },
                        {
                            "name": "Feature request",
                            "about": "Suggest a new capability",
                            "title": "[Feature]: ",
                            "body": "## Motivation\n\n## Proposal\n",
                            "filename": "feature_request.md"
                        }
                    ],
                    "pullRequestTemplates": [
                        {
                            "filename": "pull_request_template.md",
                            "body": "## Summary\n\n## Testing\n- [ ] Unit tests\n"
                        }
                    ]
                }),
            )
        })
        .collect()
}

fn issue_website_3() -> IssueData {
    let (created, closed) = (days_ago(14), days_ago(10));
    let issue = json!({
        "id": 300, "node_id": "I_acme_website_3", "number": 3,
        "title": "Support Internet Explorer 11 flexbox fallback",
        "state": "closed", "state_reason": "not_planned",
        "html_url": "https://github.com/acme/website/issues/3",
        "user": linus(), "labels": [label("wontfix", "ffffff", "This will not be worked on")],
        "assignees": [], "milestone": null, "comments": 1,
        "created_at": created, "updated_at": closed, "closed_at": closed,
        "body": "Should we keep IE11 CSS fallbacks in the footer?",
        "body_html": "<p>Should we keep IE11 CSS fallbacks in the footer?</p>",
        "author_association": "COLLABORATOR", "draft": false, "locked": false, "pull_request": null,
        "repository_url": "https://api.github.com/repos/acme/website",
        "reactions": empty_reactions(), "closed_by": sam(),
    });
    let timeline = vec![
        json!({
            "event": "commented", "id": 301, "node_id": "IC_301", "actor": sam(), "user": sam(),
            "body": "Closing as not planned — IE11 is out of our browser matrix.",
            "body_html": "<p>Closing as not planned — IE11 is out of our browser matrix.</p>",
            "created_at": closed, "updated_at": closed,
            "html_url": "https://github.com/acme/website/issues/3#issuecomment-301",
            "author_association": "MEMBER", "reactions": empty_reactions(),
        }),
        json!({"event": "closed", "id": 302, "actor": sam(), "state_reason": "not_planned", "created_at": closed}),
    ];
    IssueData {
        issue,
        pr: None,
        timeline,
        review_comments: vec![],
        files: vec![],
        commits: vec![],
        check_runs: json!({"total_count": 0, "check_runs": []}),
        status: json!({"state": "success", "total_count": 0, "statuses": []}),
        extra: None,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn notif(
    id: &str,
    repo: &Value,
    kind: &str,
    number: Option<u64>,
    title: &str,
    reason: &str,
    unread: bool,
    updated_at: String,
) -> Value {
    let full = repo["full_name"].as_str().unwrap_or("");
    let url = match (kind, number) {
        ("PullRequest", Some(n)) => Some(format!("https://api.github.com/repos/{full}/pulls/{n}")),
        ("Issue", Some(n)) => Some(format!("https://api.github.com/repos/{full}/issues/{n}")),
        ("Release", Some(n)) => Some(format!("https://api.github.com/repos/{full}/releases/{n}")),
        _ => None,
    };
    json!({
        "id": id,
        "unread": unread,
        "reason": reason,
        "updated_at": updated_at,
        "last_read_at": if unread { Value::Null } else { Value::String(updated_at.clone()) },
        "subject": {"title": title, "url": url, "latest_comment_url": url, "type": kind},
        "repository": repo,
    })
}

type NotifItemSpec = (
    &'static str,
    &'static str,
    &'static str,
    Option<u64>,
    &'static str,
    &'static str,
    bool,
    u64,
    &'static str,
    bool,
    Option<&'static str>,
    &'static str,
);
type NotifSpec = (&'static str, &'static str, &'static str, Option<u64>, &'static str, &'static str, bool, u64);

fn notifications_user_1(repos: &HashMap<String, Value>) -> (Vec<Value>, HashMap<(String, u64), Value>) {
    let specs: &[NotifItemSpec] = &[
        (
            "101",
            "acme/rocket",
            "PullRequest",
            Some(42),
            "Stream thruster telemetry from Engine::step",
            "review_requested",
            true,
            14 * 60,
            "OPEN",
            false,
            None,
            "ada",
        ),
        (
            "102",
            "acme/website",
            "PullRequest",
            Some(7),
            "Draft: refresh pricing comparison table",
            "mention",
            true,
            2 * 3600,
            "OPEN",
            true,
            None,
            "sam-work",
        ),
        (
            "103",
            "acme/rocket",
            "Issue",
            Some(38),
            "Telemetry stalls under cold-start thrust",
            "assign",
            true,
            3 * 3600,
            "OPEN",
            false,
            None,
            "priya-ops",
        ),
        (
            "104",
            "acme/rocket",
            "CheckSuite",
            None,
            "CI workflow run failed for main branch",
            "ci_activity",
            true,
            4 * 3600,
            "",
            false,
            None,
            "",
        ),
        (
            "105",
            "moonbase/api",
            "PullRequest",
            Some(118),
            "Add cursor pagination to /v2/sensors",
            "review_requested",
            true,
            5 * 3600,
            "OPEN",
            false,
            None,
            "linus-k",
        ),
        (
            "106",
            "moonbase/cli",
            "Issue",
            Some(64),
            "Support --json flag on `moonbase status`",
            "team_mention",
            true,
            7 * 3600,
            "OPEN",
            false,
            None,
            "priya-ops",
        ),
        (
            "107",
            "acme/rocket",
            "Release",
            Some(9001),
            "v2.4.0 — Streaming Telemetry",
            "subscribed",
            false,
            12 * 3600,
            "",
            false,
            None,
            "",
        ),
        (
            "108",
            "moonbase/api",
            "Issue",
            Some(115),
            "Rate limit header missing on 429 responses",
            "mention",
            true,
            18 * 3600,
            "OPEN",
            false,
            None,
            "ada",
        ),
        (
            "109",
            "acme/website",
            "PullRequest",
            Some(11),
            "Migrate docs search index to local JSON",
            "author",
            false,
            24 * 3600,
            "OPEN",
            false,
            None,
            "mona-dev",
        ),
        (
            "110",
            "moonbase/cli",
            "PullRequest",
            Some(62),
            "Colorize diff output when stdout is a TTY",
            "review_requested",
            true,
            30 * 3600,
            "OPEN",
            false,
            None,
            "sam-work",
        ),
        (
            "111",
            "acme/rocket",
            "Issue",
            Some(35),
            "Add soak test harness for valve controller",
            "subscribed",
            false,
            2 * 86400,
            "OPEN",
            false,
            None,
            "linus-k",
        ),
        (
            "112",
            "moonbase/api",
            "PullRequest",
            Some(112),
            "Rotate signing keys without downtime",
            "team_mention",
            true,
            2 * 86400 + 3600,
            "MERGED",
            false,
            None,
            "priya-ops",
        ),
        (
            "113",
            "acme/website",
            "Issue",
            Some(9),
            "Broken anchor link on quickstart guide",
            "assign",
            true,
            3 * 86400,
            "OPEN",
            false,
            None,
            "ada",
        ),
        (
            "114",
            "moonbase/cli",
            "PullRequest",
            Some(59),
            "Cache auth profile per host",
            "author",
            false,
            4 * 86400,
            "MERGED",
            false,
            None,
            "mona-dev",
        ),
        (
            "115",
            "acme/rocket",
            "PullRequest",
            Some(39),
            "Expose burn metrics over Prometheus",
            "subscribed",
            false,
            5 * 86400,
            "MERGED",
            false,
            None,
            "ada",
        ),
        (
            "116",
            "moonbase/api",
            "Issue",
            Some(109),
            "WebSocket keepalive drops after 10 minutes",
            "mention",
            false,
            6 * 86400,
            "CLOSED",
            false,
            Some("COMPLETED"),
            "sam-work",
        ),
        (
            "117",
            "acme/rocket",
            "PullRequest",
            Some(40),
            "Tighten ignition timeout defaults",
            "author",
            false,
            7 * 86400,
            "MERGED",
            false,
            None,
            "mona-dev",
        ),
        (
            "118",
            "moonbase/cli",
            "Issue",
            Some(55),
            "Warn when config file has world-readable mode",
            "subscribed",
            false,
            8 * 86400,
            "OPEN",
            false,
            None,
            "linus-k",
        ),
        (
            "119",
            "acme/website",
            "PullRequest",
            Some(5),
            "Add dark mode tokens for code blocks",
            "review_requested",
            false,
            9 * 86400,
            "MERGED",
            false,
            None,
            "sam-work",
        ),
        (
            "120",
            "acme/website",
            "Issue",
            Some(3),
            "Support Internet Explorer 11 flexbox fallback",
            "subscribed",
            false,
            10 * 86400,
            "CLOSED",
            false,
            Some("NOT_PLANNED"),
            "linus-k",
        ),
        (
            "121",
            "moonbase/api",
            "PullRequest",
            Some(104),
            "Switch TLS backend to rustls",
            "ci_activity",
            false,
            11 * 86400,
            "MERGED",
            false,
            None,
            "priya-ops",
        ),
        (
            "122",
            "acme/rocket",
            "Issue",
            Some(31),
            "Document calibration CSV schema",
            "assign",
            false,
            12 * 86400,
            "CLOSED",
            false,
            Some("COMPLETED"),
            "ada",
        ),
        (
            "123",
            "moonbase/cli",
            "PullRequest",
            Some(51),
            "Add shell completions for zsh and fish",
            "subscribed",
            false,
            13 * 86400,
            "MERGED",
            false,
            None,
            "linus-k",
        ),
        (
            "124",
            "moonbase/api",
            "Issue",
            Some(98),
            "Return request-id header on 5xx errors",
            "team_mention",
            false,
            14 * 86400,
            "CLOSED",
            false,
            Some("COMPLETED"),
            "priya-ops",
        ),
        (
            "125",
            "acme/website",
            "PullRequest",
            Some(2),
            "Set up initial Astro landing page",
            "author",
            false,
            15 * 86400,
            "MERGED",
            false,
            None,
            "mona-dev",
        ),
    ];

    let mut list = Vec::with_capacity(specs.len());
    let mut items = HashMap::new();
    for &(id, repo_name, kind, num, title, reason, unread, secs, state, is_draft, state_reason, author) in specs {
        let ts = ago(secs);
        list.push(notif(id, &repos[repo_name], kind, num, title, reason, unread, ts.clone()));
        if let Some(n) = num
            && matches!(kind, "PullRequest" | "Issue")
        {
            let gql = if kind == "PullRequest" {
                json!({
                    "__typename": "PullRequest", "title": title, "state": state,
                    "isDraft": is_draft, "updatedAt": ts, "author": {"login": author},
                })
            } else {
                json!({
                    "__typename": "Issue", "title": title, "state": state,
                    "stateReason": state_reason, "updatedAt": ts, "author": {"login": author},
                })
            };
            items.insert((repo_name.into(), n), gql);
        }
    }
    // GitHub says where the newest comment is.
    for (id, comment) in [("101", "acme/rocket/issues/comments/808"), ("102", "acme/website/issues/comments/701")] {
        if let Some(n) = list.iter_mut().find(|n| n["id"] == id) {
            n["subject"]["latest_comment_url"] = json!(format!("https://api.github.com/repos/{comment}"));
        }
    }
    (list, items)
}

fn notifications_user_2(repos: &HashMap<String, Value>) -> Vec<Value> {
    let specs: &[NotifSpec] = &[
        (
            "201",
            "acme/website",
            "PullRequest",
            Some(7),
            "Draft: refresh pricing comparison table",
            "author",
            true,
            2 * 3600,
        ),
        (
            "202",
            "acme/rocket",
            "PullRequest",
            Some(42),
            "Stream thruster telemetry from Engine::step",
            "subscribed",
            true,
            4 * 3600,
        ),
        (
            "203",
            "moonbase/cli",
            "PullRequest",
            Some(62),
            "Colorize diff output when stdout is a TTY",
            "author",
            true,
            30 * 3600,
        ),
        (
            "204",
            "acme/website",
            "Issue",
            Some(9),
            "Broken anchor link on quickstart guide",
            "mention",
            false,
            3 * 86400,
        ),
        (
            "205",
            "moonbase/api",
            "Issue",
            Some(109),
            "WebSocket keepalive drops after 10 minutes",
            "author",
            false,
            6 * 86400,
        ),
        (
            "206",
            "acme/website",
            "Issue",
            Some(3),
            "Support Internet Explorer 11 flexbox fallback",
            "subscribed",
            false,
            10 * 86400,
        ),
    ];
    specs
        .iter()
        .map(|&(id, repo, kind, num, title, reason, unread, secs)| {
            notif(id, &repos[repo], kind, num, title, reason, unread, ago(secs))
        })
        .collect()
}
