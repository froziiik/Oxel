//! What happens while the system's Keychain doesn't give out the sign-in.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use github::{
    auth::{Tokens, now},
    models::User,
    vault::{MemoryVault, Vault, VaultError},
};
use store::{OutboxState, Store};
use sync::{Action, Config, Edit, Engine, Health};

#[derive(Default)]
struct Locking {
    inside: MemoryVault,
    locked: AtomicBool,
}

impl Vault for Locking {
    fn load(&self, account: u64) -> Result<Option<Tokens>, VaultError> {
        if self.locked.load(Ordering::SeqCst) {
            return Err(VaultError::Keychain("locked".into()));
        }
        self.inside.load(account)
    }
    fn save(&self, account: u64, tokens: &Tokens) -> Result<(), VaultError> {
        self.inside.save(account, tokens)
    }
    fn delete(&self, account: u64) -> Result<(), VaultError> {
        self.inside.delete(account)
    }
    fn accounts(&self) -> Result<Vec<u64>, VaultError> {
        self.inside.accounts()
    }
}

fn until(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "{what}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_change_waits_until_the_keychain_is_open() {
    let github = testkit::demo::start_on(0);
    let dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(Locking::default());
    let expires_at = Some(now() + 9999);
    vault.save(1, &Tokens { access: "demo-1".into(), refresh: None, expires_at, scopes: String::new() }).unwrap();
    vault.locked.store(true, Ordering::SeqCst);
    let store = Arc::new(Store::open(&dir.path().join("oxel.db")).unwrap());
    store.save_account(&User { id: 1, login: "mona-dev".into(), ..Default::default() }).unwrap();
    let config = || {
        let mut config = Config::new(dir.path().into());
        (config.web, config.api) = (github.url(), github.url());
        config.poll_every = Duration::from_millis(200);
        config
    };
    let engine = Engine::start(store.clone(), vault.clone(), config());
    let comment = Action::edit("acme/rocket", 42, Edit::Comment { body: "Later".into() });
    engine.act(1, comment).unwrap();
    until("the trouble is named", || matches!(engine.status(1).health, Health::Trouble(why) if why.contains("locked")));
    thread::sleep(Duration::from_millis(600));
    let states: Vec<_> = store.outbox(None).unwrap().iter().map(|e| e.state).collect();
    assert!(states.len() == 1 && states[0] != OutboxState::Failed, "{states:?}");
    drop(engine);

    vault.locked.store(false, Ordering::SeqCst);
    let _engine = Engine::start(store.clone(), vault, config());
    until("the comment is sent", || store.outbox(None).unwrap().is_empty());
}
