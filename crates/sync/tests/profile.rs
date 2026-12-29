//! Profile READMEs, contribution activity wants, and month-stepping logic.

use std::{
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use github::{
    auth::{Tokens, now},
    models::User,
    profile::{Calendar, ContributionsAnswer, Day, Week},
    vault::{MemoryVault, Vault},
};
use serde::de::DeserializeOwned;
use store::Store;
use sync::{
    Config, Engine, Priority, Want, code,
    profile::{
        self, PAST_MONTH_MAX_AGE, RUNNING_MONTH_MAX_AGE, day_max_age, days_in_month, month_activity_in_calendar,
        month_max_age, newest_month, next_active_month, prev_month,
    },
};
use testkit::FakeGitHub;

struct World {
    engine: Engine,
    store: Arc<Store>,
    _github: FakeGitHub,
    _dir: tempfile::TempDir,
}

impl World {
    fn new() -> Self {
        let github = testkit::demo::start_on(0);
        let dir = tempfile::tempdir().unwrap();
        let vault = Arc::new(MemoryVault::default());
        let tokens =
            Tokens { access: "demo-1".into(), refresh: None, expires_at: Some(now() + 9999), scopes: String::new() };
        vault.save(1, &tokens).unwrap();
        let store = Arc::new(Store::open(&dir.path().join("oxel.db")).unwrap());
        store.save_account(&User { id: 1, login: "mona-dev".into(), ..Default::default() }).unwrap();
        let mut config = Config::new(dir.path().into());
        config.web = github.url();
        config.api = github.url();
        config.poll_every = Duration::from_secs(60);
        let engine = Engine::start(store.clone(), vault, config);
        Self { engine, store, _github: github, _dir: dir }
    }

    fn wait_page(&self, want: Want) -> String {
        let key = want.key();
        self.engine.want(1, want, Priority::Now, 0);
        let start = Instant::now();
        loop {
            if let Some(page) = self.store.page(1, &key).unwrap() {
                return page.body;
            }
            let error = self.engine.page_state(1, &key).error;
            assert!(error.is_none() && start.elapsed() < Duration::from_secs(20), "{error:?}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn get<T: DeserializeOwned>(&self, want: Want) -> T {
        let body = self.wait_page(want);
        serde_json::from_str(&body).unwrap()
    }
}

fn cal_from(days: &[(&str, u64)]) -> Calendar {
    let items: Vec<Day> = days
        .iter()
        .map(|&(date, count)| Day { date: date.into(), contribution_count: count, ..Default::default() })
        .collect();
    Calendar {
        total_contributions: items.iter().map(|d| d.contribution_count).sum(),
        weeks: vec![Week { contribution_days: items }],
    }
}

#[test]
fn profile_readmes_load_for_person_and_org_and_missing_caches_empty() {
    let world = World::new();
    let person = world.wait_page(code::readme("mona-dev/mona-dev", ""));
    assert!(person.contains("Hi, I'm Mona"));

    let org = world.wait_page(profile::org_readme("acme"));
    assert!(org.contains("Acme Propulsion"));

    // Missing READMEs return 404 from GitHub, which `empty_on_404` saves as empty without error.
    let missing_person = world.wait_page(code::readme("ada/ada", ""));
    assert!(missing_person.is_empty());
    assert!(world.engine.page_state(1, &code::readme("ada/ada", "").key()).error.is_none());

    let missing_org = world.wait_page(profile::org_readme("moonbase"));
    assert!(missing_org.is_empty());
    assert!(world.engine.page_state(1, &profile::org_readme("moonbase").key()).error.is_none());
}

#[test]
fn activity_fetches_month_details_and_single_day() {
    let world = World::new();
    let month: ContributionsAnswer = world.get(profile::activity("mona-dev", 2026, 12, None));
    let cc = &month.user.unwrap().contributions_collection;
    assert!(cc.has_activity_in_the_past);
    assert!(!cc.commit_contributions_by_repository.is_empty());
    assert!(cc.repository_contributions.total_count > 0);
    assert!(cc.restricted_contributions_count > 0);
    let prs = &cc.pull_request_contributions_by_repository;
    assert!(!prs.is_empty());
    assert!(prs[0].contributions.nodes.iter().flatten().any(|n| !n.pull_request.title.is_empty()));
    let reviews = &cc.pull_request_review_contributions_by_repository;
    assert!(!reviews.is_empty());
    let issues = &cc.issue_contributions_by_repository;
    assert!(!issues.is_empty());
    assert!(issues[0].contributions.nodes.iter().flatten().any(|n| !n.issue.title.is_empty()));

    let day: ContributionsAnswer = world.get(profile::activity_day("mona-dev", "2026-12-03", None));
    let day_cc = &day.user.unwrap().contributions_collection;
    assert!(!day_cc.commit_contributions_by_repository.is_empty());
    let pr = day_cc.pull_request_contributions_by_repository[0].contributions.nodes[0].as_ref().unwrap();
    assert!(pr.pull_request.title.contains("2026-12-03"));
}

#[test]
fn month_steps_handle_year_change_leap_day_and_today_in_middle_of_month() {
    // Leap years and regular years.
    assert_eq!(days_in_month(2024, 2), 29);
    assert_eq!(days_in_month(2026, 2), 28);
    assert_eq!(days_in_month(2000, 2), 29);
    assert_eq!(days_in_month(1900, 2), 28);

    // Year change stepping backwards.
    assert_eq!(prev_month(2026, 1), (2025, 12));
    assert_eq!(prev_month(2026, 3), (2026, 2));

    // Today in the middle of a month (UTC).
    let today = (2026, 12, 15);
    assert_eq!(newest_month(None, today), (2026, 12));
    assert_eq!(newest_month(Some(2026), today), (2026, 12));
    assert_eq!(newest_month(Some(2025), today), (2025, 12));

    // Max-age: 5 minutes for running month / today, 1 day for past months / past days.
    assert_eq!(month_max_age(2026, 12, today), RUNNING_MONTH_MAX_AGE);
    assert_eq!(month_max_age(2026, 11, today), PAST_MONTH_MAX_AGE);
    assert_eq!(month_max_age(2025, 12, today), PAST_MONTH_MAX_AGE);
    assert_eq!(day_max_age("2026-12-15", today), RUNNING_MONTH_MAX_AGE);
    assert_eq!(day_max_age("2026-12-14", today), PAST_MONTH_MAX_AGE);
}

#[test]
fn next_active_month_skips_empty_months_and_respects_year_boundary() {
    let today = (2026, 3, 15);
    let cal = cal_from(&[
        ("2026-03-10", 4),
        ("2026-02-14", 0),
        ("2026-01-20", 0),
        ("2025-12-05", 7),
        ("2025-11-01", 0),
        ("2025-10-03", 2),
    ]);

    assert_eq!(month_activity_in_calendar(&cal, 2026, 2), Some(0));
    assert_eq!(month_activity_in_calendar(&cal, 2025, 12), Some(7));
    assert_eq!(month_activity_in_calendar(&cal, 2025, 9), None);

    // Rolling window crosses year boundary and skips empty Feb and Jan 2026.
    assert_eq!(next_active_month((2026, 3), None, Some(&cal), today), Some((2025, 12)));
    // Then skips empty Nov 2025 and lands on Oct 2025.
    assert_eq!(next_active_month((2025, 12), None, Some(&cal), today), Some((2025, 10)));
    // Past the calendar range: stops.
    assert_eq!(next_active_month((2025, 10), None, Some(&cal), today), None);

    // Chosen year 2026 stops at Jan 2026 and does not cross into 2025.
    assert_eq!(next_active_month((2026, 3), Some(2026), Some(&cal), today), None);
}
