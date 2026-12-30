//! Repositories that stay readable offline. A thread of its own keeps them up to date, with what GitHub's hourly
//! budget leaves for the background.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use github::{ApiError, Client, http::Fetched, models::Repository, profile::parse_iso_unix};
use serde::Deserialize;
use serde_json::Value;
use store::{Pin, now};

use crate::{
    Engine, Inner, Want, code, discussions, lists,
    pages::{Job, Priority},
    power, profile, releases, wants, wiki,
};

/// How often a repository is looked at.
const EVERY: u64 = 60 * 60;
/// How often the thread looks whether something is due.
const LOOK: Duration = Duration::from_secs(5 * 60);
/// Launching comes first.
const START: Duration = Duration::from_secs(60);
/// Pages of 25 rows of the lists that can be scrolled offline.
const LIST_PAGES: usize = 10;
/// Pages of 100 issues.
const MOST: usize = 30;
const RELEASES: usize = 20;

/// What can be kept of a repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Keep {
    /// Open issues and pull requests, with everything on their pages.
    Open,
    /// The 100 that were closed or changed last.
    Closed,
    Discussions,
    Releases,
    Wiki,
    /// Its front page, the names of all files and the newest commits.
    Front,
}

impl Keep {
    pub const ALL: [Self; 6] = [Self::Open, Self::Closed, Self::Discussions, Self::Releases, Self::Wiki, Self::Front];

    pub fn id(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::Discussions => "discussions",
            Self::Releases => "releases",
            Self::Wiki => "wiki",
            Self::Front => "front",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|keep| keep.id() == id)
    }
}

type Repo = (u64, String);

fn key(account: u64, repo: &str) -> Repo {
    (account, repo.to_lowercase())
}

#[derive(Default)]
pub(crate) struct Pins {
    /// The user wants these now.
    asked: HashSet<Repo>,
    /// Those of them that the thread took on. Asking again meanwhile makes another round.
    taken: HashSet<Repo>,
    working: Option<Repo>,
    /// Why the last try didn't get to its end.
    trouble: HashMap<Repo, String>,
}

impl Pins {
    pub(crate) fn forget(&mut self, account: u64) {
        self.asked.retain(|(a, _)| *a != account);
        self.taken.retain(|(a, _)| *a != account);
        self.trouble.retain(|(a, _), _| *a != account);
    }
}

/// How far a pinned repository is, next to what the store says about it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PinState {
    pub working: bool,
    pub trouble: Option<String>,
}

enum Stop {
    /// Goes on by itself later.
    Later(&'static str),
    Failed(ApiError),
}

impl From<ApiError> for Stop {
    fn from(e: ApiError) -> Self {
        Self::Failed(e)
    }
}

fn local(e: store::StoreError) -> Stop {
    Stop::Failed(crate::inbox::local(e))
}

#[derive(Deserialize)]
struct Row {
    number: u64,
    updated_at: String,
    pull_request: Option<Value>,
}

impl Engine {
    /// Keeps something of a repository for reading offline, or stops doing so.
    pub fn keep(&self, account: u64, repo: &str, what: Keep, on: bool) -> store::Result<()> {
        self.inner.store.set_pin(account, repo, what.id(), on)?;
        if on {
            self.update_pin(account, repo);
        } else {
            let id = key(account, repo);
            let mut state = self.inner.state();
            state.pins.asked.remove(&id);
            state.pins.trouble.remove(&id);
        }
        Ok(())
    }

    /// Brings a pinned repository up to date now, also on battery.
    pub fn update_pin(&self, account: u64, repo: &str) {
        self.inner.state().pins.asked.insert(key(account, repo));
        self.inner.wake.notify_all();
        self.inner.store.announce(store::Change::Pins);
    }

    pub fn pin_state(&self, account: u64, repo: &str) -> PinState {
        let state = self.inner.state();
        let id = key(account, repo);
        let working = state.pins.working.as_ref() == Some(&id)
            || state.pins.asked.contains(&id)
            || state.pins.taken.contains(&id);
        PinState { working, trouble: state.pins.trouble.get(&id).cloned() }
    }
}

impl Inner {
    pub(crate) fn keep_pins(self: &Arc<Self>) {
        let mut pause = START;
        loop {
            let asked = self.wait(Some(pause), |state| match state.stop {
                true => Some(None),
                false => (!state.pins.asked.is_empty()).then(|| {
                    state.pins.taken = std::mem::take(&mut state.pins.asked);
                    Some(state.pins.taken.clone())
                }),
            });
            if matches!(asked, Some(None)) {
                return;
            }
            pause = LOOK;
            self.look_at_pins(&asked.flatten().unwrap_or_default());
        }
    }

    fn look_at_pins(&self, asked: &HashSet<Repo>) {
        let mut repos: Vec<(Repo, Vec<Pin>)> = vec![];
        for pin in self.store.pins().unwrap_or_default() {
            let id = key(pin.account, &pin.repo);
            if !asked.contains(&id) && pin.synced_at.is_some_and(|at| now().saturating_sub(at) < EVERY) {
                continue;
            }
            match repos.iter_mut().find(|(repo, _)| *repo == id) {
                Some((_, pins)) => pins.push(pin),
                None => repos.push((id, vec![pin])),
            }
        }
        // Nothing is due most of the time, and then nobody has to ask about the battery.
        let obstacle = if repos.is_empty() { None } else { power::obstacle() };
        for (id, pins) in repos {
            let wanted = asked.contains(&id);
            let result = match obstacle {
                Some(why) if !wanted => Err(Stop::Later(why)),
                _ => {
                    self.state().pins.working = Some(id.clone());
                    self.store.announce(store::Change::Pins);
                    self.update_all(&pins)
                }
            };
            let mut state = self.state();
            if state.stop {
                return;
            }
            state.pins.working = None;
            state.pins.taken.remove(&id);
            match result {
                Ok(()) => state.pins.trouble.remove(&id),
                Err(Stop::Later(why)) => state.pins.trouble.insert(id, why.into()),
                Err(Stop::Failed(e)) => state.pins.trouble.insert(id, format!("Couldn't load everything: {e}")),
            };
            drop(state);
            self.store.announce(store::Change::Pins);
        }
        // One that isn't pinned any more was asked for in vain.
        self.state().pins.taken.clear();
    }

    /// A part that isn't there, such as a wiki that was turned off, doesn't keep the others from coming.
    fn update_all(&self, pins: &[Pin]) -> Result<(), Stop> {
        let mut missing = Ok(());
        for pin in pins {
            match self.update(pin) {
                Err(e @ Stop::Failed(ApiError::NotFound)) => missing = Err(e),
                answer => answer?,
            }
        }
        missing
    }

    fn update(&self, pin: &Pin) -> Result<(), Stop> {
        let Some(client) = self.client(pin.account) else {
            return Err(Stop::Later("Waits until the account is signed in"));
        };
        let Some(keep) = Keep::from_id(&pin.what) else { return Ok(()) };
        let began = now();
        let work = Work { inner: self, client: &client, account: pin.account, repo: &pin.repo };
        work.fresh(code::repository(&pin.repo), 600)?;
        work.fresh(profile::repo_head(&pin.repo), 600)?;
        match keep {
            Keep::Open => work.open(pin.synced_at)?,
            Keep::Closed => work.closed()?,
            Keep::Discussions => work.discussions()?,
            Keep::Releases => work.releases()?,
            Keep::Wiki => work.wiki()?,
            Keep::Front => work.front()?,
        }
        self.store.pin_synced(pin, began).map_err(local)
    }
}

struct Work<'a> {
    inner: &'a Inner,
    client: &'a Client,
    account: u64,
    repo: &'a str,
}

impl Work<'_> {
    /// Whether to go on. Half of the hourly budget stays for the user.
    fn may_go_on(&self) -> Result<(), Stop> {
        if self.inner.state().stop {
            return Err(Stop::Later(""));
        }
        let budgets = self.client.budgets();
        match budgets.rest.allows_background() && budgets.graphql.allows_background() {
            true => Ok(()),
            false => Err(Stop::Later("Half of this hour's requests to GitHub are used. Goes on by itself")),
        }
    }

    fn get(&self, want: Want) -> Result<(), Stop> {
        self.may_go_on()?;
        let key = want.key();
        let job = Job { account: self.account, want, priority: Priority::Background, sent: None, after_change: false };
        self.inner.fetch_page(self.client, &job)?;
        self.inner.store.announce(store::Change::Page(self.account, key));
        Ok(())
    }

    /// The same for something that may be missing, such as a README.
    fn try_get(&self, want: Want) -> Result<(), Stop> {
        match self.get(want) {
            Err(Stop::Failed(ApiError::NotFound | ApiError::Status { status: 400..500, .. })) => Ok(()),
            answer => answer,
        }
    }

    fn fresh(&self, want: Want, max_age: u64) -> Result<(), Stop> {
        match self.saved_at(&want).is_some_and(|at| now().saturating_sub(at) < max_age) {
            true => Ok(()),
            false => self.get(want),
        }
    }

    fn saved_at(&self, want: &Want) -> Option<u64> {
        self.inner.store.page_time(self.account, &want.key()).ok().flatten()
    }

    /// Whether the saved answer is from before a change on GitHub.
    fn is_old(&self, want: &Want, changed: &str) -> bool {
        let changed = parse_iso_unix(changed).unwrap_or(i64::MAX);
        // The same second can hold both.
        self.saved_at(want).is_none_or(|at| at as i64 <= changed)
    }

    /// Rows of the issue list, which has the pull requests too. Not saved: no page shows this list.
    fn rows(&self, query: &str, pages: usize) -> Result<Vec<Row>, Stop> {
        let mut path = format!("/repos/{}/issues?{query}&sort=updated&direction=desc&per_page=100", self.repo);
        let mut rows = vec![];
        for _ in 0..pages {
            self.may_go_on()?;
            let Fetched::New(page) = self.client.fetch(&path, github::http::JSON, None)? else { break };
            rows.extend(page.parse::<Vec<Row>>()?);
            match page.next {
                Some(next) => path = next,
                None => break,
            }
        }
        Ok(rows)
    }

    fn threads(&self, rows: &[Row]) -> Result<(), Stop> {
        for row in rows {
            // It's fetched last, so with it the rest is there. That is also how an interrupted round goes on.
            if !self.is_old(&wants::timeline(self.repo, row.number), &row.updated_at) {
                continue;
            }
            for want in wants::thread(self.repo, row.number, row.pull_request.is_some()) {
                self.try_get(want)?;
            }
        }
        Ok(())
    }

    /// The lists as their pages open them.
    fn list(&self, state: &str, pages: usize) -> Result<(), Stop> {
        for pulls in [false, true] {
            let search = lists::Search::usual(self.repo, pulls, state);
            let mut after: Option<String> = None;
            for _ in 0..pages {
                let want = lists::page(self.repo, pulls, &search, after.as_deref());
                self.get(want.clone())?;
                let answer = self.inner.store.page_as::<Value>(self.account, &want.key()).map_err(local)?;
                let info = answer.as_ref().and_then(|answer| answer.pointer("/list/pageInfo"));
                let Some(info) = info.filter(|info| info["hasNextPage"] == true) else { break };
                after = info["endCursor"].as_str().map(String::from);
            }
        }
        Ok(())
    }

    fn open(&self, synced_at: Option<u64>) -> Result<(), Stop> {
        // With the closed ones, since closing is a change as well.
        let query = synced_at
            .map_or("state=open".into(), |at| format!("state=all&since={}", crate::me::format_iso_utc(at as i64)));
        let rows = self.rows(&query, MOST)?;
        if synced_at.is_none() || !rows.is_empty() {
            self.list("open", LIST_PAGES)?;
        }
        self.threads(&rows)
    }

    fn closed(&self) -> Result<(), Stop> {
        self.list("closed", LIST_PAGES / 2)?;
        self.threads(&self.rows("state=closed", 1)?)
    }

    fn discussions(&self) -> Result<(), Stop> {
        self.get(discussions::about(self.repo))?;
        let mut after: Option<String> = None;
        for _ in 0..LIST_PAGES {
            let want = discussions::list(self.repo, &discussions::Filter::default(), after.as_deref());
            self.get(want.clone())?;
            let answer = self.inner.store.page_as::<Value>(self.account, &want.key()).map_err(local)?;
            let Some(list) = answer.as_ref().and_then(|answer| answer.pointer("/repository/discussions")) else {
                break;
            };
            let mut all_known = true;
            for row in list["nodes"].as_array().into_iter().flatten() {
                let Some(number) = row["number"].as_u64() else { continue };
                let want = discussions::discussion(self.repo, number);
                if self.is_old(&want, row["updatedAt"].as_str().unwrap_or_default()) {
                    all_known = false;
                    self.try_get(want)?;
                }
            }
            // The list begins with what changed last.
            if all_known || list["pageInfo"]["hasNextPage"] != true {
                break;
            }
            after = list["pageInfo"]["endCursor"].as_str().map(String::from);
        }
        Ok(())
    }

    fn releases(&self) -> Result<(), Stop> {
        self.get(code::releases(self.repo))?;
        self.get(code::tags(self.repo))?;
        let all: Vec<Value> =
            self.inner.store.list(self.account, &code::releases(self.repo).key()).map_err(local)?.unwrap_or_default();
        for tag in all.iter().take(RELEASES).filter_map(|release| release["tag_name"].as_str()) {
            self.fresh(releases::release(self.repo, tag), 24 * 3600)?;
        }
        Ok(())
    }

    fn wiki(&self) -> Result<(), Stop> {
        let index = wiki::index(self.repo);
        self.get(index.clone())?;
        let Some(index) = self.inner.store.page_as::<wiki::Index>(self.account, &index.key()).map_err(local)? else {
            return Ok(());
        };
        for path in &index.pages {
            let want = wiki::page(self.repo, path, None);
            let saved = self.inner.store.page_as::<wiki::Text>(self.account, &want.key()).ok().flatten();
            if saved.is_none_or(|text| text.head != index.head) {
                self.try_get(want)?;
            }
        }
        Ok(())
    }

    fn front(&self) -> Result<(), Stop> {
        let about = self.inner.store.page_as::<Repository>(self.account, &code::repository(self.repo).key());
        let rev = about.map_err(local)?.map(|about| about.default_branch).filter(|branch| !branch.is_empty());
        let rev = rev.unwrap_or("HEAD".into());
        let wants = [
            code::tree(self.repo, &rev, true),
            code::contents(self.repo, &rev, ""),
            code::commits(self.repo, &rev, "", 1),
            code::commit_count(self.repo, &rev),
            code::readme(self.repo, &rev),
            code::languages(self.repo),
            code::contributors(self.repo),
            code::branches_rest(self.repo),
        ];
        // An empty repository has none of these.
        wants.into_iter().try_for_each(|want| self.try_get(want))
    }
}
