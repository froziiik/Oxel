//! Invented code-browsing demo data and endpoints for `acme/rocket`.

use std::{
    collections::{BTreeMap, HashMap},
    hash::{DefaultHasher, Hash, Hasher},
};

use base64::prelude::{BASE64_STANDARD, Engine as _};
use serde_json::{Value, json};

use super::data::{days_ago, hours_ago, mins_ago, user};

/// Not git's, but it changes with the text.
pub fn blob_sha(text: &str) -> String {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{:040x}", hasher.finish())
}

pub struct DemoBranch {
    pub name: String,
    pub sha: String,
    pub ahead: u64,
    pub behind: u64,
    pub protected: bool,
    pub pr: Option<u64>,
}

/// As pull request 42 leaves it, so that its comments are on the right lines.
const ENGINE: &str = r#"use std::time::Duration;
use std::sync::Arc;
use crate::telemetry::Sink;

pub struct Engine {
    throttle: f64,
    interval: Duration,
    sink: Option<Arc<Sink>>,
}

impl Engine {
    pub fn new(interval: Duration) -> Self {
        Self { throttle: 0.0, interval, sink: None }
    }

    /// Between 0 and 1.
    pub fn set_throttle(&mut self, throttle: f64) {
        self.throttle = throttle.clamp(0.0, 1.0);
    }

    pub fn attach(&mut self, sink: Arc<Sink>) {
        self.sink = Some(sink);
    }

    fn emit(&self, name: &str, value: f64) {
        if let Some(sink) = &self.sink {
            sink.send(name, value);
        }
    }

pub fn step(&mut self, pressure: f64) -> f64 {
    let target = (pressure * self.throttle).clamp(0.0, 1.0);
    if target < 0.02 {
        self.emit("idle", target);
        return 0.0;
    }
    let smoothed = self.last * 0.25 + target * 0.75;
    self.last = smoothed;
    self.emit("burn", smoothed);
    self.apply_curve(smoothed)
}
"#;

pub struct DemoCode {
    pub files: BTreeMap<String, String>,
    pub commits: Vec<Value>,
    pub commit_details: BTreeMap<String, Value>,
    pub branches: HashMap<String, Vec<DemoBranch>>,
    pub tags: Vec<(String, String)>,
    pub releases: Vec<Value>,
}

impl DemoCode {
    pub fn branch(&self, repo: &str, name: &str) -> Option<&DemoBranch> {
        self.branches.get(repo)?.iter().find(|b| b.name == name)
    }

    pub fn delete_branch(&mut self, repo: &str, name: &str) -> bool {
        let Some(list) = self.branches.get_mut(repo) else { return false };
        let before = list.len();
        list.retain(|b| b.name != name);
        list.len() < before
    }

    pub fn restore_branch(&mut self, repo: &str, name: String, sha: String) {
        let list = self.branches.entry(repo.into()).or_default();
        if let Some(existing) = list.iter_mut().find(|b| b.name == name) {
            existing.sha = sha;
        } else {
            list.push(DemoBranch { name, sha, ahead: 0, behind: 0, protected: false, pr: None });
        }
    }
}

pub const SHA_HEAD: &str = "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2";
const SHA_PREV: &str = "b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3";
const SHA_OLD: &str = "c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4";
const SHA_FEAT: &str = "d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5";
const SHA_STALE: &str = "e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6";

/// Whether the demo has had this commit from the start.
pub fn is_commit(code: &DemoCode, sha: &str) -> bool {
    code.commit_details.contains_key(sha) || [SHA_FEAT, SHA_STALE].contains(&sha)
}

pub fn build_code() -> DemoCode {
    let mut files = BTreeMap::new();
    super::samples::add(&mut files);
    files.insert(".github/workflows/ci.yml".into(), super::actions::CI.into());
    files.insert(".github/workflows/release.yml".into(), super::actions::RELEASE.into());
    files.insert(".github/workflows/ship.yml".into(), super::actions::SHIP.into());

    files.insert(
        "README.md".into(),
        "# Acme Rocket\n\nHigh-thrust propulsion control and flight telemetry written in Rust.\n\nRead the [documentation](./docs/README.md), or how we handle [security](SECURITY.md).\n\n## Modules\n\n| Module | Purpose |\n|---|---|\n| `guidance` | PID loops, gimbal actuation, Kalman filter |\n| `telemetry` | Packet framing and ring buffers |\n| `propulsion` | Valve sequencing and igniter checks |\n\n```rust\nuse rocket::guidance::PidController;\nlet mut pid = PidController::new(1.2, 0.05, 0.3);\nlet cmd = pid.step(0.0, 0.12, 0.01);\n```\n".into(),
    );
    files.insert(
        "Cargo.toml".into(),
        "[package]\nname = \"acme-rocket\"\nversion = \"1.4.0\"\nedition = \"2024\"\n\n[dependencies]\nserde = { version = \"1\", features = [\"derive\"] }\n".into(),
    );
    files.insert("LICENSE".into(), "MIT License\n\nCopyright (c) 2026 Acme Spaceworks\n".into());
    files.insert("src/engine.rs".into(), ENGINE.into());
    files.insert(".gitignore".into(), "/target\n*.log\n".into());

    files.insert(
        "src/lib.rs".into(),
        "//! Core flight software for Acme Rocket.\n\npub mod config;\npub mod error;\npub mod guidance;\npub mod propulsion;\npub mod telemetry;\n\npub fn version() -> &'static str {\n    \"1.4.0\"\n}\n".into(),
    );
    files.insert(
        "src/main.rs".into(),
        "fn main() {\n    let cfg = rocket::config::FlightConfig::default();\n    println!(\"Acme Rocket {} armed (max_g={})\", rocket::version(), cfg.max_g);\n}\n".into(),
    );
    files.insert(
        "src/config.rs".into(),
        "#[derive(Debug, Clone)]\npub struct FlightConfig {\n    pub max_g: f64,\n    pub sample_hz: u32,\n}\n\nimpl Default for FlightConfig {\n    fn default() -> Self {\n        Self { max_g: 4.5, sample_hz: 200 }\n    }\n}\n".into(),
    );
    files.insert(
        "src/error.rs".into(),
        "#[derive(Debug, Clone, PartialEq, Eq)]\npub enum FlightError {\n    SensorTimeout,\n    ValveStuck(&'static str),\n    TelemetryOverflow,\n}\n".into(),
    );
    files.insert(
        "src/guidance/mod.rs".into(),
        "pub mod gimbal;\npub mod kalman;\npub mod pid;\npub mod thrust;\n".into(),
    );
    files.insert(
        "src/guidance/pid.rs".into(),
        "/// Proportional-Integral-Derivative loop for attitude control.\npub struct PidController {\n    kp: f64,\n    ki: f64,\n    kd: f64,\n    integral: f64,\n    last_error: f64,\n}\n\nimpl PidController {\n    pub fn new(kp: f64, ki: f64, kd: f64) -> Self {\n        Self { kp, ki, kd, integral: 0.0, last_error: 0.0 }\n    }\n\n    pub fn step(&mut self, target: f64, measured: f64, dt: f64) -> f64 {\n        let error = target - measured;\n        self.integral += error * dt;\n        let deriv = if dt > 0.0 { (error - self.last_error) / dt } else { 0.0 };\n        self.last_error = error;\n        self.kp * error + self.ki * self.integral + self.kd * deriv\n    }\n}\n".into(),
    );
    files.insert(
        "src/guidance/thrust.rs".into(),
        "pub fn throttle_curve(altitude_m: f64) -> f64 {\n    if altitude_m < 12_000.0 { 1.0 } else { 0.72 }\n}\n"
            .into(),
    );
    files.insert(
        "src/guidance/gimbal.rs".into(),
        "pub const MAX_DEFLECTION_DEG: f64 = 7.5;\n\npub fn clamp_angle(deg: f64) -> f64 {\n    deg.clamp(-MAX_DEFLECTION_DEG, MAX_DEFLECTION_DEG)\n}\n".into(),
    );
    files.insert(
        "src/guidance/kalman.rs".into(),
        "pub struct Kalman1D {\n    pub estimate: f64,\n    pub variance: f64,\n}\n\nimpl Kalman1D {\n    pub fn update(&mut self, measurement: f64, noise: f64) -> f64 {\n        let gain = self.variance / (self.variance + noise);\n        self.estimate += gain * (measurement - self.estimate);\n        self.variance *= 1.0 - gain;\n        self.estimate\n    }\n}\n".into(),
    );
    files.insert(
        "src/telemetry/mod.rs".into(),
        "pub mod generated_table;\npub mod packet;\npub mod ring;\npub mod stream;\n".into(),
    );
    files.insert(
        "src/telemetry/stream.rs".into(),
        "pub struct StreamStats {\n    pub frames_sent: u64,\n    pub dropped: u64,\n}\n".into(),
    );
    files.insert(
        "src/telemetry/packet.rs".into(),
        "pub struct Frame {\n    pub seq: u32,\n    pub channel: u8,\n    pub payload: [u8; 16],\n}\n".into(),
    );
    files.insert(
        "src/telemetry/ring.rs".into(),
        "pub struct Ring<T, const N: usize> {\n    buf: Vec<T>,\n}\n\nimpl<T, const N: usize> Ring<T, N> {\n    pub fn new() -> Self { Self { buf: Vec::with_capacity(N) } }\n}\n".into(),
    );

    // 3,000-line generated lookup table for scrolling performance testing.
    let mut big = String::with_capacity(140_000);
    big.push_str("// Auto-generated atmospheric pressure table (3,000 lines).\n");
    big.push_str("pub const PRESSURE_PA: &[f64] = &[\n");
    for i in 0..2997 {
        let p = 101_325.0 * (-((i as f64) * 10.0) / 8500.0).exp();
        big.push_str(&format!("    {p:.4}, // altitude {} m\n", i * 10));
    }
    big.push_str("];\n");
    files.insert("src/telemetry/generated_table.rs".into(), big);

    files.insert("src/propulsion/mod.rs".into(), "pub mod igniter;\npub mod sensor;\npub mod valve;\n".into());
    files.insert("src/propulsion/valve.rs".into(), "pub enum ValveState { Closed, Primed, Open }\n".into());
    files.insert(
        "src/propulsion/igniter.rs".into(),
        "pub fn armed(voltage_v: f32) -> bool { voltage_v >= 24.0 }\n".into(),
    );
    files.insert(
        "src/propulsion/sensor.rs".into(),
        "pub struct ChamberReading { pub temp_k: f32, pub bar: f32 }\n".into(),
    );

    files.insert(
        "docs/architecture.md".into(),
        "# Guidance Architecture\n\nOverview of control loops and update rates.\n\n| Subsystem | Rate | Owner |\n|---|---|---|\n| Gimbal PID | 200 Hz | mona-dev |\n| Telemetry | 50 Hz | ada |\n| Propulsion | 100 Hz | priya-ops |\n\n```rust\nlet angle = clamp_angle(pid.step(0.0, pitch, 0.005));\n```\n".into(),
    );
    files.insert(
        "docs/flight-plan.md".into(),
        "# Flight Plan\n\n1. Pre-flight check\n2. Ignition\n3. Max-Q throttle\n4. Stage separation\n".into(),
    );
    files
        .insert("docs/safety.md".into(), "# Safety Interlocks\n\nAll valves default to closed on power loss.\n".into());

    files.insert(
        "scripts/analyze_flight.py".into(),
        "#!/usr/bin/env python3\n\"\"\"Analyze post-flight telemetry logs.\"\"\"\n\nimport json\nimport sys\n\ndef summarize(samples):\n    peak_g = max((s['accel_g'] for s in samples), default=0.0)\n    return {'count': len(samples), 'peak_g': round(peak_g, 2)}\n\nif __name__ == '__main__':\n    data = json.load(sys.stdin)\n    print(json.dumps(summarize(data), indent=2))\n".into(),
    );
    files.insert(
        "scripts/plot_burn.py".into(),
        "def burn_duration(timestamps):\n    return timestamps[-1] - timestamps[0] if len(timestamps) >= 2 else 0.0\n"
            .into(),
    );

    files.insert(
        "config/launch_profile.json".into(),
        "{\n  \"vehicle\": \"acme-rocket-mk4\",\n  \"max_q_altitude_m\": 12000,\n  \"throttle_bucket\": 0.72,\n  \"gimbal_limit_deg\": 7.5,\n  \"telemetry_hz\": 200\n}\n".into(),
    );
    files.insert(
        "config/staging.json".into(),
        "{\n  \"stage_1_burn_s\": 162,\n  \"coast_s\": 4,\n  \"stage_2_burn_s\": 397\n}\n".into(),
    );

    files.insert(
        "tests/integration.rs".into(),
        "#[test]\nfn boots_default_config() {\n    assert_eq!(rocket::version(), \"1.4.0\");\n}\n".into(),
    );
    files.insert(
        "tests/guidance_sim.rs".into(),
        "#[test]\nfn gimbal_clamps_output() {\n    assert_eq!(rocket::guidance::gimbal::clamp_angle(12.0), 7.5);\n}\n"
            .into(),
    );

    let mona = user(1, "mona-dev", "Mona Dev", "User");
    let ada = user(3, "ada", "Ada Lin", "User");
    let priya = user(5, "priya-ops", "Priya Ops", "User");

    let mk_commit = |sha: &str, msg: &str, u: &Value, date: String, parent: Option<&str>, verified: bool| {
        let parents = parent.map(|p| vec![json!({"sha": p})]).unwrap_or_default();
        json!({
            "sha": sha,
            "html_url": format!("https://github.com/acme/rocket/commit/{sha}"),
            "author": u,
            "committer": u,
            "commit": {
                "message": msg,
                "author": {"name": u["name"], "email": format!("{}@acme.example", u["login"].as_str().unwrap_or("dev")), "date": date},
                "committer": {"name": u["name"], "email": format!("{}@acme.example", u["login"].as_str().unwrap_or("dev")), "date": date},
                "comment_count": 0,
                "verification": {"verified": verified, "reason": if verified { "valid" } else { "unsigned" }}
            },
            "parents": parents,
        })
    };

    let c1 = mk_commit(
        SHA_HEAD,
        "Tighten PID derivative guard and refresh docs\n\nAvoid division by zero when dt is 0 during dry-run replay.\nAlso document the 200 Hz gimbal loop in docs/architecture.md, see TICKET-12.",
        &mona,
        mins_ago(25),
        Some(SHA_PREV),
        true,
    );
    let c2 = mk_commit(
        SHA_PREV,
        "Add 3,000-line atmospheric pressure lookup table",
        &ada,
        hours_ago(5),
        Some(SHA_OLD),
        true,
    );
    let c3 =
        mk_commit(SHA_OLD, "Initial propulsion, guidance, and telemetry scaffolding", &priya, days_ago(3), None, false);

    let mut commit_details = BTreeMap::new();
    let mut c1_full = c1.clone();
    c1_full["stats"] = json!({"total": 9, "additions": 6, "deletions": 3});
    c1_full["files"] = json!([
        {
            "sha": "1111111",
            "filename": "src/guidance/pid.rs",
            "status": "modified",
            "additions": 4,
            "deletions": 2,
            "changes": 6,
            "patch": "@@ -12,7 +12,9 @@ impl PidController {\n     pub fn step(&mut self, target: f64, measured: f64, dt: f64) -> f64 {\n         let error = target - measured;\n         self.integral += error * dt;\n-        let deriv = (error - self.last_error) / dt;\n+        let deriv = if dt > 0.0 {\n+            (error - self.last_error) / dt\n+        } else { 0.0 };\n         self.last_error = error;\n         self.kp * error + self.ki * self.integral + self.kd * deriv\n     }\n"
        },
        {
            "sha": "2222222",
            "filename": "config/launch_profile.json",
            "status": "modified",
            "additions": 2,
            "deletions": 1,
            "changes": 3,
            "patch": "@@ -2,5 +2,6 @@\n   \"vehicle\": \"acme-rocket-mk4\",\n   \"max_q_altitude_m\": 12000,\n   \"throttle_bucket\": 0.72,\n-  \"gimbal_limit_deg\": 7.0\n+  \"gimbal_limit_deg\": 7.5,\n+  \"telemetry_hz\": 200\n }\n"
        }
    ]);
    commit_details.insert(SHA_HEAD.into(), c1_full);

    let mut c2_full = c2.clone();
    c2_full["stats"] = json!({"total": 3000, "additions": 3000, "deletions": 0});
    c2_full["files"] = json!([
        {
            "sha": "3333333",
            "filename": "src/telemetry/generated_table.rs",
            "status": "added",
            "additions": 3000,
            "deletions": 0,
            "changes": 3000,
            "patch": "@@ -0,0 +1,4 @@\n+// Auto-generated atmospheric pressure table (3,000 lines).\n+pub const PRESSURE_PA: &[f64] = &[\n+    101325.0000, // altitude 0 m\n+];\n"
        }
    ]);
    commit_details.insert(SHA_PREV.into(), c2_full);

    let mut c3_full = c3.clone();
    c3_full["stats"] = json!({"total": 12, "additions": 12, "deletions": 0});
    c3_full["files"] = json!([
        {
            "sha": "4444444",
            "filename": "src/lib.rs",
            "status": "added",
            "additions": 10,
            "deletions": 0,
            "changes": 10,
            "patch": "@@ -0,0 +1,5 @@\n+//! Core flight software for Acme Rocket.\n+pub mod config;\n+pub mod error;\n+pub mod guidance;\n+pub mod telemetry;\n"
        }
    ]);
    commit_details.insert(SHA_OLD.into(), c3_full);

    let releases = vec![
        json!({
            "id": 9001,
            "tag_name": "v1.4.0",
            "name": "v1.4.0 — Gimbal & Telemetry",
            "body": "Improved PID damping and added atmospheric lookup table.",
            "body_html": "<h3>Highlights</h3><ul><li>Guard against zero <code>dt</code> in <code>PidController::step</code></li><li>Added 200 Hz telemetry framing</li></ul>",
            "draft": false,
            "prerelease": false,
            "created_at": days_ago(1),
            "published_at": days_ago(1),
            "html_url": "https://github.com/acme/rocket/releases/tag/v1.4.0",
            "author": mona,
            "assets": [
                {"id": 1, "name": "acme-rocket-1.4.0-arm64.tar.gz", "size": 4_820_412, "download_count": 142, "browser_download_url": "https://github.com/acme/rocket/releases/download/v1.4.0/acme-rocket-1.4.0-arm64.tar.gz", "content_type": "application/gzip"},
                {"id": 2, "name": "SHA256SUMS.txt", "size": 256, "download_count": 88, "browser_download_url": "https://github.com/acme/rocket/releases/download/v1.4.0/SHA256SUMS.txt", "content_type": "text/plain"}
            ]
        }),
        json!({
            "id": 9002,
            "tag_name": "v1.5.0-rc.1",
            "name": "v1.5.0-rc.1 (Preview)",
            "body": super::rich::with_footnotes("Release candidate with **Kalman1D** noise tuning"),
            "body_html": super::rich::to_html(&super::rich::with_footnotes("Release candidate with **Kalman1D** noise tuning")),
            "draft": false,
            "prerelease": true,
            "created_at": hours_ago(4),
            "published_at": hours_ago(4),
            "html_url": "https://github.com/acme/rocket/releases/tag/v1.5.0-rc.1",
            "author": ada,
            "assets": [
                {"id": 3, "name": "acme-rocket-1.5.0-rc.1-arm64.tar.gz", "size": 4_910_000, "download_count": 19, "browser_download_url": "https://github.com/acme/rocket/releases/download/v1.5.0-rc.1/acme-rocket-1.5.0-rc.1-arm64.tar.gz", "digest": "sha256:0000000000000000000000000000000000000000000000000000000000000000", "content_type": "application/gzip"}
            ]
        }),
        json!({
            "id": 9003,
            "tag_name": "v1.3.0",
            "name": "v1.3.0",
            "body": "First flight.",
            "body_html": "<p>First flight.</p>",
            "draft": false,
            "prerelease": false,
            "immutable": true,
            "created_at": days_ago(30),
            "published_at": days_ago(30),
            "html_url": "https://github.com/acme/rocket/releases/tag/v1.3.0",
            "author": mona,
            "assets": []
        }),
    ];

    let branches = HashMap::from([
        (
            "acme/rocket".into(),
            vec![
                DemoBranch {
                    name: "main".into(),
                    sha: SHA_HEAD.into(),
                    ahead: 0,
                    behind: 0,
                    protected: true,
                    pr: None,
                },
                DemoBranch {
                    name: "feat/gimbal-v2".into(),
                    sha: SHA_FEAT.into(),
                    ahead: 3,
                    behind: 1,
                    protected: false,
                    pr: Some(42),
                },
                DemoBranch {
                    name: "feat/telemetry-stream".into(),
                    sha: SHA_HEAD.into(),
                    ahead: 2,
                    behind: 0,
                    protected: false,
                    pr: Some(42),
                },
                DemoBranch {
                    name: "legacy/mk3-adapter".into(),
                    sha: SHA_STALE.into(),
                    ahead: 1,
                    behind: 14,
                    protected: false,
                    pr: None,
                },
                DemoBranch {
                    name: "docs/release-notes".into(),
                    sha: SHA_STALE.into(),
                    ahead: 0,
                    behind: 5,
                    protected: false,
                    pr: None,
                },
                DemoBranch {
                    name: "sync/main".into(),
                    sha: SHA_HEAD.into(),
                    ahead: 0,
                    behind: 0,
                    protected: false,
                    pr: None,
                },
            ],
        ),
        (
            "acme/website".into(),
            vec![
                DemoBranch {
                    name: "main".into(),
                    sha: SHA_PREV.into(),
                    ahead: 0,
                    behind: 0,
                    protected: true,
                    pr: None,
                },
                DemoBranch {
                    name: "feat/pricing-refresh".into(),
                    sha: SHA_FEAT.into(),
                    ahead: 1,
                    behind: 0,
                    protected: false,
                    pr: Some(7),
                },
            ],
        ),
        (
            "moonbase/api".into(),
            vec![
                DemoBranch {
                    name: "main".into(),
                    sha: SHA_HEAD.into(),
                    ahead: 0,
                    behind: 0,
                    protected: true,
                    pr: None,
                },
                DemoBranch {
                    name: "fix/rate-limit-header".into(),
                    sha: SHA_PREV.into(),
                    ahead: 2,
                    behind: 0,
                    protected: false,
                    pr: None,
                },
            ],
        ),
        (
            "moonbase/cli".into(),
            vec![
                DemoBranch {
                    name: "main".into(),
                    sha: SHA_HEAD.into(),
                    ahead: 0,
                    behind: 0,
                    protected: true,
                    pr: None,
                },
                DemoBranch {
                    name: "feat/json-status".into(),
                    sha: SHA_PREV.into(),
                    ahead: 1,
                    behind: 0,
                    protected: false,
                    pr: None,
                },
            ],
        ),
    ]);

    DemoCode {
        files,
        commits: vec![c1, c2, c3],
        commit_details,
        branches,
        tags: [("v1.5.0-rc.1", SHA_HEAD), ("v1.4.0", SHA_PREV), ("v1.3.0", SHA_OLD)]
            .map(|(name, sha)| (name.into(), sha.into()))
            .into(),
        releases,
    }
}

const DEMO_SYMLINKS: &[&str] = &["docs/latest.md"];
const DEMO_SUBMODULES: &[(&str, &str)] = &[("vendor/telemetry", SHA_PREV), ("vendor/orbit-math", SHA_OLD)];

pub fn handle_rest(code: &DemoCode, segs: &[&str], query: &str, accept: Option<&str>) -> Option<(u16, Value)> {
    let want_html = accept.is_some_and(|a| a.contains("html+json"));
    let want_raw = accept.is_some_and(|a| a.contains("raw+json"));

    match segs {
        ["search", "code"] => {
            let q =
                query.split('&').find_map(|p| p.strip_prefix("q=")).map(super::pct_decode_lossy).unwrap_or_default();
            let terms: Vec<String> =
                q.split_whitespace().filter(|t| !t.starts_with("repo:")).map(|t| t.to_lowercase()).collect();
            let mut items = Vec::new();
            for (path, content) in &code.files {
                let lower = content.to_lowercase();
                if terms.is_empty() || terms.iter().all(|t| lower.contains(t) || path.to_lowercase().contains(t)) {
                    let mut text_matches = Vec::new();
                    if let Some(first) = terms.first()
                        && let Some(pos) = lower.find(first)
                    {
                        let line_start = content[..pos].rfind('\n').map_or(0, |i| i + 1);
                        let line_end = content[pos..].find('\n').map_or(content.len(), |i| pos + i);
                        let frag = &content[line_start..line_end];
                        let rel = pos - line_start;
                        text_matches.push(json!({
                            "fragment": frag,
                            "matches": [{"text": &frag[rel..(rel + first.len()).min(frag.len())], "indices": [rel, (rel + first.len()).min(frag.len())]}]
                        }));
                    }
                    items.push(json!({
                        "name": path.rsplit('/').next().unwrap_or(path),
                        "path": path,
                        "sha": SHA_HEAD,
                        "html_url": format!("https://github.com/acme/rocket/blob/main/{path}"),
                        "repository": {"full_name": "acme/rocket", "name": "rocket"},
                        "text_matches": text_matches,
                    }));
                }
            }
            Some((200, json!({"total_count": items.len(), "incomplete_results": false, "items": items})))
        }
        ["repos", "acme", "rocket", "readme"] => {
            if want_html {
                let html = "<h1>Acme Rocket</h1><p>High-thrust propulsion control and flight telemetry written in Rust.</p><p>Read the <a href=\"./docs/README.md\">documentation</a>, or how we handle <a href=\"SECURITY.md\">security</a>.</p><h2>Modules</h2><table><thead><tr><th>Module</th><th>Purpose</th></tr></thead><tbody><tr><td><code>guidance</code></td><td>PID loops, gimbal actuation, Kalman filter</td></tr><tr><td><code>telemetry</code></td><td>Packet framing and ring buffers</td></tr><tr><td><code>propulsion</code></td><td>Valve sequencing and igniter checks</td></tr></tbody></table><div class=\"highlight highlight-source-rust\"><pre><span class=\"pl-k\">use</span> rocket::guidance::PidController;\n<span class=\"pl-k\">let</span> <span class=\"pl-k\">mut</span> pid = PidController::new(<span class=\"pl-c1\">1.2</span>, <span class=\"pl-c1\">0.05</span>, <span class=\"pl-c1\">0.3</span>);\n<span class=\"pl-k\">let</span> cmd = pid.step(<span class=\"pl-c1\">0.0</span>, <span class=\"pl-c1\">0.12</span>, <span class=\"pl-c1\">0.01</span>);</pre></div>";
                Some((200, Value::String(html.into())))
            } else {
                Some((200, json!({"name": "README.md", "path": "README.md", "sha": SHA_HEAD, "type": "file"})))
            }
        }
        ["repos", "acme", "rocket", "git", "trees", ..] => {
            let mut entries = Vec::new();
            let mut dirs = std::collections::BTreeSet::new();
            for (path, content) in &code.files {
                let mut cur = String::new();
                let parts: Vec<&str> = path.split('/').collect();
                for part in parts.iter().take(parts.len().saturating_sub(1)) {
                    if !cur.is_empty() {
                        cur.push('/');
                    }
                    cur.push_str(part);
                    dirs.insert(cur.clone());
                }
                let mode = if DEMO_SYMLINKS.contains(&&**path) {
                    "120000"
                } else if super::files::PROGRAMS.contains(&&**path) {
                    "100755"
                } else {
                    "100644"
                };
                entries.push(json!({
                    "path": path,
                    "mode": mode,
                    "type": "blob",
                    "sha": super::samples::bytes(path).map_or_else(
                        || blob_sha(content),
                        |bytes| blob_sha(&String::from_utf8_lossy(bytes)),
                    ),
                    "size": super::samples::bytes(path).map_or(content.len(), <[u8]>::len),
                }));
            }
            for &(sub_path, sub_sha) in DEMO_SUBMODULES {
                let mut cur = String::new();
                let parts: Vec<&str> = sub_path.split('/').collect();
                for part in parts.iter().take(parts.len().saturating_sub(1)) {
                    if !cur.is_empty() {
                        cur.push('/');
                    }
                    cur.push_str(part);
                    dirs.insert(cur.clone());
                }
                entries.push(json!({
                    "path": sub_path,
                    "mode": "160000",
                    "type": "commit",
                    "sha": sub_sha,
                }));
            }
            for dir in dirs {
                entries.push(json!({
                    "path": dir,
                    "mode": "040000",
                    "type": "tree",
                    "sha": SHA_PREV,
                }));
            }
            Some((200, json!({"sha": SHA_HEAD, "tree": entries, "truncated": false})))
        }
        ["repos", "acme", "rocket", "contents", rest @ ..] => {
            let path = rest.iter().map(|s| super::pct_decode_lossy(s)).collect::<Vec<_>>().join("/");
            if path == ".github/ISSUE_TEMPLATE" {
                return Some((200, json!([{"name":"report.yml","type":"file","size":512}])));
            }
            if path == ".github/ISSUE_TEMPLATE/report.yml" && want_raw {
                return Some((
                    200,
                    Value::String(
                        r#"name: Flight report
description: Report a launch problem
body:
  - type: input
    attributes: {label: Version}
    validations: {required: true}
  - type: dropdown
    attributes: {label: Platform, options: [Mac, Windows, Linux]}
    validations: {required: true}
  - type: textarea
    attributes: {label: Steps}
  - type: checkboxes
    attributes:
      options:
        - {label: Checked existing issues, required: true}
"#
                        .into(),
                    ),
                ));
            }
            if let Some(bytes) = super::samples::bytes(&path) {
                if want_raw {
                    return Some((200, Value::String(String::from_utf8_lossy(bytes).into_owned())));
                }
                return Some((
                    200,
                    json!({
                        "name": path.rsplit('/').next(), "path": path, "sha": blob_sha(&String::from_utf8_lossy(bytes)), "size": bytes.len(),
                        "type": "file", "encoding": "base64", "content": BASE64_STANDARD.encode(bytes),
                    }),
                ));
            }
            if let Some(body) = code.files.get(&path) {
                if want_raw {
                    return Some((200, Value::String(body.clone())));
                }
                if want_html {
                    let html = if path == "docs/architecture.md" {
                        "<h1>Guidance Architecture</h1><p>Overview of control loops and update rates.</p><table><thead><tr><th>Subsystem</th><th>Rate</th><th>Owner</th></tr></thead><tbody><tr><td>Gimbal PID</td><td>200 Hz</td><td>mona-dev</td></tr><tr><td>Telemetry</td><td>50 Hz</td><td>ada</td></tr><tr><td>Propulsion</td><td>100 Hz</td><td>priya-ops</td></tr></tbody></table><div class=\"highlight highlight-source-rust\"><pre><span class=\"pl-k\">let</span> angle = clamp_angle(pid.step(<span class=\"pl-c1\">0.0</span>, pitch, <span class=\"pl-c1\">0.005</span>));</pre></div>".to_string()
                    } else if path == "samples/checklist.rst" {
                        super::samples::CHECKLIST_HTML.to_string()
                    } else {
                        format!("<pre>{}</pre>", super::escape_html(body))
                    };
                    return Some((200, Value::String(html)));
                }
                return Some((
                    200,
                    json!({
                        "name": path.rsplit('/').next().unwrap_or(&path),
                        "path": path,
                        "sha": blob_sha(body),
                        "size": body.len(),
                        "type": "file",
                        "encoding": "base64",
                        "content": BASE64_STANDARD.encode(body),
                        "html_url": format!("https://github.com/acme/rocket/blob/main/{path}"),
                    }),
                ));
            }
            // Directory listing.
            let prefix = if path.is_empty() { String::new() } else { format!("{path}/") };
            let mut seen = std::collections::BTreeSet::new();
            let mut items = Vec::new();
            for (fp, content) in &code.files {
                let Some(rem) = fp.strip_prefix(&prefix) else { continue };
                let (name, is_dir) = match rem.split_once('/') {
                    Some((d, _)) => (d.to_string(), true),
                    None => (rem.to_string(), false),
                };
                if seen.insert(name.clone()) {
                    let full = if prefix.is_empty() { name.clone() } else { format!("{prefix}{name}") };
                    let kind = if is_dir {
                        "dir"
                    } else if DEMO_SYMLINKS.contains(&full.as_str()) {
                        "symlink"
                    } else {
                        "file"
                    };
                    items.push(json!({
                        "name": name,
                        "path": full,
                        "sha": SHA_HEAD,
                        "size": if is_dir { 0 } else { content.len() },
                        "type": kind,
                        "html_url": format!("https://github.com/acme/rocket/tree/main/{full}"),
                    }));
                }
            }
            for &(sub_path, sub_sha) in DEMO_SUBMODULES {
                let Some(rem) = sub_path.strip_prefix(&prefix) else { continue };
                let (name, is_dir) = match rem.split_once('/') {
                    Some((d, _)) => (d.to_string(), true),
                    None => (rem.to_string(), false),
                };
                if seen.insert(name.clone()) {
                    let full = if prefix.is_empty() { name.clone() } else { format!("{prefix}{name}") };
                    items.push(json!({
                        "name": name,
                        "path": full,
                        "sha": if is_dir { SHA_PREV } else { sub_sha },
                        "size": 0,
                        "type": if is_dir { "dir" } else { "submodule" },
                        "html_url": format!("https://github.com/acme/rocket/tree/main/{full}"),
                    }));
                }
            }
            if items.is_empty() {
                Some((404, json!({"message": "Not Found"})))
            } else {
                Some((200, Value::Array(items)))
            }
        }
        ["repos", "acme", "rocket", "commits"] => Some((200, Value::Array(code.commits.clone()))),
        ["repos", "acme", "rocket", "commits", sha] => {
            let found = code
                .commit_details
                .get(*sha)
                .or_else(|| {
                    code.commit_details.values().find(|c| c["sha"].as_str().is_some_and(|s| s.starts_with(*sha)))
                })
                .or_else(|| code.commit_details.get(SHA_HEAD))
                .cloned()?;
            Some((200, found))
        }
        ["repos", owner, name, "branches"] => {
            let repo = format!("{owner}/{name}");
            let list: Vec<Value> = code
                .branches
                .get(&repo)?
                .iter()
                .map(|b| json!({"name": b.name, "protected": b.protected, "commit": {"sha": b.sha}}))
                .collect();
            Some((200, Value::Array(list)))
        }
        ["repos", owner, name, "git", "ref", "heads", rest @ ..] => {
            let repo = format!("{owner}/{name}");
            let branch = rest.join("/");
            let b = code.branch(&repo, &branch)?;
            Some((200, json!({"ref": format!("refs/heads/{branch}"), "object": {"sha": b.sha}})))
        }
        ["repos", "acme", "rocket", "tags"] => {
            let list: Vec<Value> = code
                .tags
                .iter()
                .map(|(name, sha)| {
                    json!({
                        "name": name,
                        "commit": {"sha": sha},
                        "zipball_url": format!("https://github.com/acme/rocket/archive/refs/tags/{name}.zip"),
                        "tarball_url": format!("https://github.com/acme/rocket/archive/refs/tags/{name}.tar.gz"),
                    })
                })
                .collect();
            Some((200, Value::Array(list)))
        }
        ["repos", "acme", "rocket", "releases"] => Some((200, Value::Array(code.releases.clone()))),
        ["repos", owner, name, "compare", range_parts @ ..] => {
            let repo = format!("{owner}/{name}");
            let branches = code.branches.get(&repo)?;
            let raw_range = range_parts.join("/");
            let range = raw_range.split('?').next().unwrap_or(&raw_range);
            let decoded = super::pct_decode_lossy(range);
            let head_name = decoded.split_once("...").map_or(decoded.as_str(), |(_, h)| h);
            let (ahead_by, behind_by) =
                branches.iter().find(|b| b.name == head_name).map_or((0, 0), |b| (b.ahead, b.behind));
            let status = match (ahead_by, behind_by) {
                (0, 0) => "identical",
                (_, 0) => "ahead",
                (0, _) => "behind",
                _ => "diverged",
            };
            let files = code.commit_details.get(SHA_HEAD).map(|c| c["files"].clone()).unwrap_or_else(|| json!([]));
            Some((
                200,
                json!({
                    "status": status,
                    "ahead_by": ahead_by,
                    "behind_by": behind_by,
                    "total_commits": ahead_by,
                    "base_commit": code.commits[2],
                    "merge_base_commit": code.commits[2],
                    "commits": [code.commits[1], code.commits[0]],
                    "files": files,
                }),
            ))
        }
        ["repos", "acme", "rocket", "languages"] => {
            Some((200, json!({"Rust": 148_200, "Python": 6_400, "JSON": 1_850})))
        }
        _ => None,
    }
}

pub fn handle_graphql(code: &DemoCode, query: &str, vars: &Value) -> Option<(u16, Value)> {
    if query.contains("FolderCommits") {
        let mut obj = serde_json::Map::new();
        for i in 0..60 {
            let key = format!("p{i}");
            if vars.get(&key).is_none() {
                break;
            }
            let c = &code.commits[i % code.commits.len()];
            obj.insert(
                format!("e{i}"),
                json!({
                    "nodes": [{
                        "oid": c["sha"],
                        "messageHeadline": c["commit"]["message"].as_str().unwrap_or("").lines().next().unwrap_or(""),
                        "committedDate": c["commit"]["committer"]["date"],
                        "author": {
                            "name": c["commit"]["author"]["name"],
                            "avatarUrl": "",
                            "user": {"login": c["author"]["login"], "avatarUrl": ""}
                        }
                    }]
                }),
            );
        }
        return Some((200, json!({"data": {"repository": {"object": Value::Object(obj)}}})));
    }
    if query.contains("SymlinkTargets") {
        let mut repo = serde_json::Map::new();
        for i in 0..60 {
            let Some(expr) = vars.get(format!("e{i}")).and_then(Value::as_str) else { break };
            let path = expr.split_once(':').map_or(expr, |(_, p)| p);
            let node = code.files.get(path).map_or(Value::Null, |text| json!({"text": text}));
            repo.insert(format!("l{i}"), node);
        }
        return Some((200, json!({"data": {"repository": Value::Object(repo)}})));
    }
    if query.contains("CommitsOf") {
        let since = vars["since"].as_str().unwrap_or_default();
        let nodes: Vec<Value> = code
            .commits
            .iter()
            .filter(|c| vars["id"] == format!("U_{}", c["author"]["login"].as_str().unwrap_or_default()))
            .filter(|c| c["commit"]["committer"]["date"].as_str().unwrap_or_default() >= since)
            .map(|c| {
                let person = |role: &str| {
                    let (git, user) = (&c["commit"][role], &c[role]);
                    json!({"name": git["name"], "email": git["email"], "user": {"login": user["login"], "avatarUrl": ""}})
                };
                json!({
                    "oid": c["sha"],
                    "url": c["html_url"],
                    "message": c["commit"]["message"],
                    "authoredDate": c["commit"]["author"]["date"],
                    "committedDate": c["commit"]["committer"]["date"],
                    "author": person("author"),
                    "committer": person("author"),
                    "signature": null,
                })
            })
            .collect();
        let history = json!({"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": nodes});
        return Some((200, json!({"data": {"repository": {"object": {"history": history}}}})));
    }
    if query.contains("CommitCount") {
        let count = code.commits.len();
        return Some((200, json!({"data": {"repository": {"object": {"history": {"totalCount": count}}}}})));
    }
    if query.contains("CommitChecks") {
        let mut repo = serde_json::Map::new();
        for i in 0..30 {
            let Some(sha) = vars.get(format!("s{i}")).and_then(Value::as_str) else { break };
            let rollup = match sha {
                SHA_HEAD => json!({
                    "state": "SUCCESS",
                    "contexts": {
                        "totalCount": 4,
                        "checkRunCountsByState": [{"state": "SUCCESS", "count": 4}],
                        "statusContextCountsByState": []
                    }
                }),
                SHA_PREV => json!({
                    "state": "FAILURE",
                    "contexts": {
                        "totalCount": 4,
                        "checkRunCountsByState": [
                            {"state": "SUCCESS", "count": 3},
                            {"state": "FAILURE", "count": 1}
                        ],
                        "statusContextCountsByState": []
                    }
                }),
                SHA_OLD => json!({
                    "state": "PENDING",
                    "contexts": {
                        "totalCount": 3,
                        "checkRunCountsByState": [
                            {"state": "SUCCESS", "count": 2},
                            {"state": "IN_PROGRESS", "count": 1}
                        ],
                        "statusContextCountsByState": []
                    }
                }),
                _ => Value::Null,
            };
            repo.insert(format!("c{i}"), json!({"oid": sha, "statusCheckRollup": rollup}));
        }
        return Some((200, json!({"data": {"repository": Value::Object(repo)}})));
    }
    if query.contains("RepoBranches") {
        let owner = vars["owner"].as_str().unwrap_or("acme");
        let name = vars["name"].as_str().unwrap_or("rocket");
        let repo = format!("{owner}/{name}");
        let list = code.branches.get(&repo).map(Vec::as_slice).unwrap_or(&[]);
        let main = list.iter().find(|b| b.name == "main").or(list.first());
        let default = main.map_or("main", |b| b.name.as_str());
        let nodes: Vec<Value> = code
            .branches
            .get(&repo)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .map(|b| {
                let date = if b.name == "legacy/mk3-adapter" { days_ago(140) } else { hours_ago(2) };
                let prs = match b.pr {
                    Some(n) => {
                        vec![json!({"number": n, "title": "Gimbal v2 damping", "state": "OPEN", "isDraft": false})]
                    }
                    None => vec![],
                };
                json!({
                    "name": b.name,
                    "target": {
                        "oid": b.sha,
                        "committedDate": date,
                        "messageHeadline": if b.protected { "Tighten PID derivative guard" } else { "Update branch" },
                        "author": {"name": "Mona Dev", "avatarUrl": "", "user": {"login": "mona-dev", "avatarUrl": ""}}
                    },
                    // compare(headRef: default): aheadBy = default ahead of branch (branch behind), behindBy = branch ahead.
                    "compare": {"aheadBy": b.behind, "behindBy": b.ahead},
                    "associatedPullRequests": {"nodes": prs}
                })
            })
            .collect();
        return Some((
            200,
            json!({
                "data": {
                    "repository": {
                        "defaultBranchRef": {"name": default},
                        "refs": {"nodes": nodes}
                    }
                }
            }),
        ));
    }
    if query.contains("FileBlame") {
        let path = vars["path"].as_str().unwrap_or("");
        let expr = vars["expr"].as_str().unwrap_or("");
        let total = code.files.get(path).map_or(20, |s| s.lines().count().max(1));
        let mid = (total / 2).max(1);
        let second = if expr == SHA_PREV {
            json!({
                "startingLine": (mid + 1).min(total),
                "endingLine": total,
                "age": 5,
                "commit": {
                    "oid": SHA_PREV,
                    "abbreviatedOid": &SHA_PREV[..7],
                    "messageHeadline": "Add 3,000-line atmospheric pressure lookup table",
                    "committedDate": hours_ago(5),
                    "author": {"name": "Ada Lin", "avatarUrl": "", "user": {"login": "ada", "avatarUrl": ""}},
                    "parents": {"nodes": [{"oid": SHA_OLD}]}
                }
            })
        } else {
            json!({
                "startingLine": (mid + 1).min(total),
                "endingLine": total,
                "age": 8,
                "commit": {
                    "oid": SHA_HEAD,
                    "abbreviatedOid": &SHA_HEAD[..7],
                    "messageHeadline": "Tighten PID derivative guard and refresh docs",
                    "committedDate": mins_ago(25),
                    "author": {"name": "Mona Dev", "avatarUrl": "", "user": {"login": "mona-dev", "avatarUrl": ""}},
                    "parents": {"nodes": [{"oid": SHA_PREV}]}
                }
            })
        };
        let ranges = vec![
            json!({
                "startingLine": 1,
                "endingLine": mid,
                "age": 2,
                "commit": {
                    "oid": SHA_OLD,
                    "abbreviatedOid": &SHA_OLD[..7],
                    "messageHeadline": "Initial propulsion, guidance, and telemetry scaffolding",
                    "committedDate": days_ago(3),
                    "author": {"name": "Priya Ops", "avatarUrl": "", "user": {"login": "priya-ops", "avatarUrl": ""}},
                    "parents": {"nodes": []}
                }
            }),
            second,
        ];
        return Some((200, json!({"data": {"repository": {"object": {"blame": {"ranges": ranges}}}}})));
    }
    None
}
