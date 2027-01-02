//! Keeps the store up to date: polling, page fetches, sign-in and the outbox.
//!
//! Everything here runs on its own threads. Views call the short methods on [`Engine`],
//! which never wait for the network, and learn about results through the store's changes.

pub mod about;
pub mod account;
mod action;
pub mod actions;
pub mod activity;
pub mod advisories;
pub mod agents;
pub mod attachments;
pub mod automation;
pub mod automations;
mod backup;
pub mod branches;
pub mod bulk;
pub mod cards;
pub mod code;
pub mod codespace_ports;
pub mod codespace_secrets;
pub mod codespace_work;
pub mod codespaces;
pub mod comment_tools;
pub mod commit;
pub mod commit_talk;
pub mod completions;
pub mod discussions;
mod drawings;
pub mod editing;
pub mod feed;
pub mod files;
pub mod find;
mod gh;
pub mod gists;
pub mod held;
pub mod hooks;
mod images;
mod inbox;
pub mod insights;
pub mod invitations;
pub mod issue_fate;
pub mod issue_links;
pub mod labels;
pub mod lists;
mod live;
pub mod me;
pub mod merge_queue;
pub mod native;
pub mod notices;
pub mod orgs;
pub mod package_fate;
pub mod package_tidy;
pub mod packages;
mod pages;
mod patch;
pub mod patches;
pub mod permits;
pub mod pins;
mod places;
pub mod power;
pub mod profile;
pub mod projects;
pub mod properties;
pub mod releases;
pub mod replies;
pub mod repo_fate;
pub mod repo_settings;
pub mod repos;
pub mod reviews;
pub mod rulesets;
pub mod security;
pub mod self_update;
pub mod site;
pub mod spaces;
pub mod ssh_keys;
pub mod stacks;
pub mod star_lists;
pub mod suggest;
pub mod task_issue;
pub mod tasks;
pub mod transfers;
pub mod usage;
mod video;
pub mod wants;
pub mod watching;
pub mod whole;
pub mod wiki;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use github::{
    ApiError, Client,
    auth::{AuthClient, Poll},
    http::Direct,
    models::User,
    scopes,
    session::Session,
    vault::Vault,
};
use store::{Change, Store};

pub use action::{Action, Created, Edit, LineComment, Remark, Suggestion, Verdict, Watching};
pub use drawings::{Drawing, Sketch};
pub use gh::GhInfo;
pub use held::Hold;
pub use images::{Picture, draw as draw_svg, image_bytes, image_name, image_size};
pub use live::LiveGuard;
pub use pages::{PageState, Priority, Want};
pub use places::downloads;

pub struct Config {
    /// Where images go.
    pub home: PathBuf,
    /// Lock files that keep two copies of the app from renewing the same token. The same
    /// folder for every copy that uses the same Keychain.
    pub locks: PathBuf,
    pub web: String,
    pub api: String,
    /// Never change anything on GitHub.
    pub read_only: bool,
    /// The shortest wait between inbox polls. GitHub may ask for longer.
    pub poll_every: Duration,
    /// Between two changes. GitHub asks for at least a second.
    pub pause: Duration,
    /// Where `gh` is, empty to look for it, and `None` if Oxel may not use it. The outbox starts
    /// with the engine, so this can't come later.
    pub gh: Option<String>,
    /// Changes wait in the outbox and none is tried, for tests of what a page queues.
    pub hold_changes: bool,
    /// Where downloads go.
    pub downloads: PathBuf,
    /// Another key than Oxel's own for the signatures of updates, for tests with a fake GitHub.
    pub update_key: Option<String>,
}

impl Config {
    pub fn new(home: PathBuf) -> Self {
        Self {
            locks: home.join("locks"),
            home,
            web: "https://github.com".into(),
            api: github::http::API.into(),
            read_only: false,
            poll_every: Duration::from_secs(60),
            pause: action::PAUSE,
            gh: None,
            hold_changes: false,
            downloads: downloads(),
            update_key: None,
        }
    }
}

/// How an account's connection is doing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Health {
    #[default]
    Starting,
    Fine,
    Offline,
    RateLimited {
        until: u64,
    },
    SignedOut,
    /// Signing out failed, and why. Nothing is asked for until it works or Oxel restarts.
    StillSignedIn(String),
    Trouble(String),
}

impl From<&ApiError> for Health {
    fn from(e: &ApiError) -> Self {
        match e {
            ApiError::Offline(_) => Self::Offline,
            ApiError::RateLimited { until } => Self::RateLimited { until: *until },
            ApiError::SignedOut => Self::SignedOut,
            ApiError::Session(github::session::SessionError::SignedOut) => Self::SignedOut,
            // It waits like a lost connection, but only the user can end it.
            ApiError::Session(e @ github::session::SessionError::Vault(_)) => Self::Trouble(e.to_string()),
            ApiError::Session(e) if e.is_temporary() => Self::Offline,
            e => Self::Trouble(e.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Status {
    pub health: Health,
    pub syncing: bool,
    /// When the inbox last matched GitHub, in Unix seconds.
    pub synced_at: Option<u64>,
    /// Since when GitHub can't be reached, in Unix seconds.
    pub offline_since: Option<u64>,
}

/// What a sign-in asks for besides the permissions that every sign-in has.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Permissions {
    /// The account it is for. What it was given before is asked for again.
    pub account: Option<u64>,
    pub add: Vec<String>,
    pub give_up: Vec<String>,
}

fn extra_scopes_key(account: u64) -> String {
    format!("extra_scopes:{account}")
}

/// Progress of a sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignIn {
    /// The user has to enter this code at this address.
    Code {
        code: String,
        url: String,
    },
    Done {
        account: u64,
        login: String,
    },
    Failed(String),
}

struct Live {
    /// Tells a poller that the account was signed in again and has a new one.
    epoch: u64,
    client: Client,
    session: Arc<Session>,
    status: Status,
    /// Set to poll now instead of waiting.
    poll_now: bool,
    stop: bool,
}

#[derive(Default)]
struct State {
    accounts: HashMap<u64, Live>,
    wants: VecDeque<pages::Job>,
    busy: HashSet<(u64, String)>,
    /// Pages that changed while they were on their way. That answer may be the old one, so they are
    /// asked for once more when it's here.
    outdated: HashMap<(u64, String), Want>,
    page_errors: HashMap<(u64, String), pages::PageError>,
    /// What an organization refused to Oxel, by the page's key, and its name.
    blocked: HashMap<(u64, String), (Want, String)>,
    /// Threads that were fetched before anyone opened them.
    loaded_ahead: HashSet<(u64, String)>,
    /// Pointer-hover prefetch currently in flight or queued (one at a time).
    point_prefetch: HashSet<(u64, String)>,
    /// Invitations that are being answered right now.
    answering: HashSet<(u64, String)>,
    outbox_version: u64,
    /// Which changes made offline wait for the user.
    hold: Hold,
    merges_version: u64,
    epochs: u64,
    images: images::Images,
    wholes: whole::Wholes,
    transfers: transfers::Transfers,
    update: self_update::Update,
    /// Folders of files that an open text field may still need.
    held: Vec<String>,
    live: live::Watches,
    pins: pins::Pins,
    /// Versions of containers that are being deleted, by account.
    tidying: HashMap<u64, package_tidy::Tidying>,
    stop: bool,
}

struct Inner {
    store: Arc<Store>,
    desk: Arc<gh::Desk>,
    vault: Arc<dyn Vault>,
    handed_off: Arc<std::sync::atomic::AtomicBool>,
    config: Config,
    state: Mutex<State>,
    /// Held while a page and the changes that wait to be sent have to fit together.
    pages: Mutex<()>,
    wake: Condvar,
    drawings: drawings::Drawings,
    wikis: wiki::Clones,
}

pub struct Engine {
    inner: Arc<Inner>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

/// Page fetches at the same time. GitHub asks clients not to send many at once.
const FETCHERS: usize = 4;
/// Days until pages nobody looked at are dropped.
pub const KEEP_PAGES: u64 = 60;

impl Engine {
    pub fn home(&self) -> &std::path::Path {
        &self.inner.config.home
    }

    pub fn start(store: Arc<Store>, vault: Arc<dyn Vault>, config: Config) -> Self {
        let desk = Arc::new(gh::Desk::new(store.clone(), &config));
        let inner = Arc::new(Inner {
            store,
            desk,
            vault,
            handed_off: Default::default(),
            config,
            state: Mutex::default(),
            pages: Mutex::default(),
            wake: Condvar::new(),
            drawings: drawings::Drawings::default(),
            wikis: wiki::Clones::default(),
        });
        inner.forget_drawings();
        let engine = Self { inner, threads: Mutex::default() };
        for _ in 0..FETCHERS {
            engine.spawn(|inner| inner.fetch_pages());
        }
        for _ in 0..FETCHERS {
            engine.spawn(|inner| inner.fetch_images());
        }
        engine.inner.remember_uploads();
        engine.spawn(|inner| inner.transfer(true));
        engine.spawn(|inner| inner.transfer(false));
        let known: Vec<u64> = engine.inner.store.accounts().unwrap_or_default().iter().map(|a| a.id).collect();
        for account in &known {
            engine.open_account(*account);
        }
        // Not before the accounts are open: a change of an account that isn't there counts as refused.
        if !engine.inner.config.hold_changes {
            // Read here and not on the thread, which would take a change made right now for one of the last time.
            let left_over = engine.inner.store.outbox(None).unwrap_or_default().iter().map(|entry| entry.id).collect();
            engine.spawn(move |inner| inner.send_outbox(left_over));
        }
        engine.spawn(|inner| inner.follow_merges());
        if !engine.inner.config.hold_changes {
            engine.spawn(|inner| inner.keep_pins());
        }
        engine.spawn(move |inner| {
            let _ = inner.store.forget_old_pages(KEEP_PAGES);
            if power::plugged_in() {
                let _ = inner.store.shrink();
            }
            inner.sweep_attachments();
            inner.find_lost_accounts(&known);
        });
        engine
    }

    fn spawn(&self, run: impl FnOnce(&Arc<Inner>) + Send + 'static) {
        let inner = self.inner.clone();
        let mut threads = self.threads.lock().unwrap_or_else(PoisonError::into_inner);
        threads.retain(|t| !t.is_finished());
        threads.push(thread::spawn(move || run(&inner)));
    }

    fn open_account(&self, account: u64) {
        let epoch = self.inner.connect(account);
        self.spawn(move |inner| inner.poll_inbox(account, epoch));
    }

    /// Whether sign-ins are gone when Oxel ends, because the system has nothing that keeps them.
    pub fn forgets_sign_ins(&self) -> bool {
        self.inner.vault.forgets()
    }

    /// Starts signing in. Dropping the receiver cancels it.
    pub fn sign_in(self: &Arc<Self>) -> async_channel::Receiver<SignIn> {
        self.sign_in_for(Permissions::default())
    }

    /// The same with permissions that only some features need, or without some again.
    pub fn sign_in_for(self: &Arc<Self>, ask: Permissions) -> async_channel::Receiver<SignIn> {
        let (tx, rx) = async_channel::unbounded();
        let engine = Arc::downgrade(self);
        self.spawn(move |inner| {
            let end = match inner.sign_in(&tx, &ask) {
                Ok(Some(user)) => {
                    if let Some(engine) = engine.upgrade() {
                        engine.open_account(user.id);
                        // It may see more now than when these were saved.
                        let _ = inner.store.expire_pages(user.id);
                    }
                    SignIn::Done { account: user.id, login: user.login }
                }
                Ok(None) => return,
                Err(message) => SignIn::Failed(message),
            };
            let _ = tx.try_send(end);
        });
        rx
    }

    /// Forgets the account's tokens and deletes everything cached for it.
    pub fn sign_out(&self, account: u64) {
        let mut state = self.inner.state();
        if let Some(live) = state.accounts.get_mut(&account) {
            live.stop = true;
        }
        state.wants.retain(|j| j.account != account);
        state.outdated.retain(|(of, _), _| *of != account);
        state.transfers.forget(account);
        drop(state);
        self.inner.transfers_changed();
        self.spawn(move |inner| {
            let result = inner.vault.delete(account).map_err(|e| e.to_string());
            let result = result.and_then(|()| inner.store.remove_account(account).map_err(|e| e.to_string()));
            match result {
                Ok(()) => {
                    {
                        let mut state = inner.state();
                        state.accounts.remove(&account);
                        state.wants.retain(|j| j.account != account);
                        state.outdated.retain(|(of, _), _| *of != account);
                        state.page_errors.retain(|(of, _), _| *of != account);
                        state.blocked.retain(|(of, _), _| *of != account);
                        state.loaded_ahead.retain(|(of, _)| *of != account);
                        state.point_prefetch.retain(|(of, _)| *of != account);
                        state.pins.forget(account);
                        state.tidying.remove(&account);
                    }
                    inner.forget_images(account);
                    inner.forget_wholes(account);
                    inner.forget_wikis(account);
                    inner.forget_drawings();
                    inner.desk.forget(account);
                }
                Err(e) => {
                    inner.set_status(account, |s| s.health = Health::StillSignedIn(e));
                    if let Some(live) = inner.state().accounts.get_mut(&account) {
                        live.stop = false;
                    }
                }
            }
        });
    }

    pub fn status(&self, account: u64) -> Status {
        self.inner.state().accounts.get(&account).map(|l| l.status.clone()).unwrap_or_default()
    }

    /// Whether the user allowed `scope` when signing in. `None` while that isn't known.
    pub fn has_scope(&self, account: u64, scope: &str) -> Option<bool> {
        self.inner.state().accounts.get(&account)?.session.has_scope(scope)
    }

    /// What the account was given besides the usual permissions, and is asked for at every sign-in.
    pub fn extra_scopes(&self, account: u64) -> Vec<String> {
        self.inner.extra_scopes(account)
    }

    /// Polls the inbox now.
    pub fn refresh(&self, account: u64) {
        if let Some(live) = self.inner.state().accounts.get_mut(&account) {
            live.poll_now = true;
        }
        self.inner.wake.notify_all();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.inner.state().stop = true;
        self.inner.wake.notify_all();
        for t in std::mem::take(&mut *self.threads.lock().unwrap_or_else(PoisonError::into_inner)) {
            // The last owner can be one of these threads.
            if t.thread().id() != thread::current().id() {
                let _ = t.join();
            }
        }
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn connect(&self, account: u64) -> u64 {
        let auth = AuthClient::new(&self.config.web);
        let session = Arc::new(
            Session::new(account, auth, self.vault.clone(), self.config.locks.clone())
                .with_handoff(self.handed_off.clone()),
        );
        let direct = Direct::new(session.clone(), &self.config.api);
        let way = gh::Detour::new(account, direct, self.desk.clone());
        let client = Client::over(Arc::new(way)).read_only(self.config.read_only);
        let mut state = self.state();
        state.epochs += 1;
        let epoch = state.epochs;
        state
            .accounts
            .insert(account, Live { epoch, client, session, status: Status::default(), poll_now: false, stop: false });
        drop(state);
        self.wake.notify_all();
        epoch
    }

    fn client(&self, account: u64) -> Option<Client> {
        self.state().accounts.get(&account).filter(|l| !l.stop).map(|l| l.client.clone())
    }

    fn set_status(&self, account: u64, edit: impl FnOnce(&mut Status)) {
        let mut state = self.state();
        let Some(live) = state.accounts.get_mut(&account) else { return };
        let old = live.status.clone();
        edit(&mut live.status);
        live.status.offline_since =
            (live.status.health == Health::Offline).then(|| old.offline_since.unwrap_or_else(store::now));
        let changed = old != live.status;
        drop(state);
        if changed {
            self.store.announce(Change::Status(account));
        }
    }

    /// Waits until `done` returns something or the time is up. `None` when the time is up.
    fn wait<T>(&self, limit: Option<Duration>, mut done: impl FnMut(&mut State) -> Option<T>) -> Option<T> {
        let end = limit.map(|l| Instant::now() + l);
        let mut state = self.state();
        loop {
            if let Some(result) = done(&mut state) {
                return Some(result);
            }
            state = match end {
                None => self.wake.wait(state).unwrap_or_else(PoisonError::into_inner),
                Some(end) => {
                    let left = end.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return None;
                    }
                    self.wake.wait_timeout(state, left).unwrap_or_else(PoisonError::into_inner).0
                }
            };
        }
    }

    fn extra_scopes(&self, account: u64) -> Vec<String> {
        self.store.setting(&extra_scopes_key(account)).ok().flatten().unwrap_or_default()
    }

    fn sign_in(&self, tx: &async_channel::Sender<SignIn>, ask: &Permissions) -> Result<Option<User>, String> {
        let auth = AuthClient::new(&self.config.web);
        // Some of what it had may be part of every sign-in by now.
        let mut extra = ask.account.map(|account| self.extra_scopes(account)).unwrap_or_default();
        extra.extend(ask.add.iter().filter(|s| !extra.contains(s)).cloned().collect::<Vec<_>>());
        extra.retain(|s| !ask.give_up.contains(s) && !scopes::covers(github::auth::SCOPES, s));
        let code = auth.start(&extra).map_err(|e| e.to_string())?;
        let show = SignIn::Code { code: code.user_code.clone(), url: code.verification_uri.clone() };
        let _ = tx.try_send(show);
        let mut pause = Duration::from_secs(code.interval);
        let tokens = loop {
            // Stops early when the window was closed or the app quits.
            let end = Instant::now() + pause;
            while Instant::now() < end {
                if tx.is_closed() || self.state().stop {
                    return Ok(None);
                }
                thread::sleep(Duration::from_millis(200).min(end.saturating_duration_since(Instant::now())));
            }
            match auth.poll(&code, pause) {
                Ok(Poll::Done(tokens)) => break tokens,
                Ok(Poll::Wait(next)) => pause = next,
                // A dropped connection shouldn't throw away a code the user is typing.
                Err(github::auth::AuthError::Network(_)) => pause = pause.max(Duration::from_secs(1)),
                Err(e) => return Err(e.to_string()),
            }
        };
        let user = auth.user(&tokens, &self.config.api).map_err(|e| e.to_string())?;
        // A new item belongs to this build. An old one keeps whoever made it as its owner.
        let _ = self.vault.delete(user.id);
        self.vault.save(user.id, &tokens).map_err(|e| e.to_string())?;
        self.store.save_account(&user).map_err(|e| e.to_string())?;
        // Someone else may have signed in than the one who was asked.
        let mut kept = self.extra_scopes(user.id);
        kept.extend(extra.into_iter().filter(|s| !kept.contains(s)).collect::<Vec<_>>());
        kept.retain(|s| !ask.give_up.contains(s) && !scopes::ONCE.contains(&s.as_str()));
        self.store.set_setting(&extra_scopes_key(user.id), &kept).map_err(|e| e.to_string())?;
        Ok(Some(user))
    }

    /// Accounts with a saved sign-in but no row in the cache, for example after it was deleted.
    /// Returns when Oxel quits: every account it finds is polled from here.
    fn find_lost_accounts(self: &Arc<Self>, known: &[u64]) {
        let saved = self.vault.accounts().unwrap_or_default();
        thread::scope(|threads| {
            for account in saved.into_iter().filter(|a| !known.contains(a)) {
                threads.spawn(move || {
                    let epoch = self.connect(account);
                    let user = self.client(account).map(|c| c.get::<User>("/user"));
                    match user {
                        Some(Ok(user)) if user.id == account && self.store.save_account(&user).is_ok() => {
                            self.poll_inbox(account, epoch);
                        }
                        _ => drop(self.state().accounts.remove(&account)),
                    }
                });
            }
        });
    }
}
