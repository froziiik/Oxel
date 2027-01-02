//! The one place that holds and renews an account's tokens.
//!
//! Renewing ends the old token at once. So a renewal happens under a lock, and the new
//! tokens are in the Keychain before anything uses them. A file lock covers a second
//! copy of Oxel running at the same time.

use std::{
    fs::{File, OpenOptions},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use crate::{
    auth::{AuthClient, AuthError, Tokens, now},
    vault::{Vault, VaultError},
};

/// Renew this long before the token runs out.
const EARLY: u64 = 5 * 60;
/// How long to leave a Keychain alone that refused. Asking can open a window of the system each time.
const AGAIN: Duration = Duration::from_secs(60);

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("you are signed out of this account")]
    SignedOut,
    #[error(transparent)]
    Vault(#[from] VaultError),
    #[error("could not renew the sign-in: {0}")]
    Renew(#[from] AuthError),
    #[error("could not lock the sign-in: {0}")]
    Lock(#[from] std::io::Error),
}

impl SessionError {
    pub fn is_temporary(&self) -> bool {
        // A locked Keychain says nothing about what GitHub would answer.
        matches!(self, Self::Renew(AuthError::Network(_)) | Self::Lock(_) | Self::Vault(VaultError::Keychain(_)))
    }
}

pub struct Session {
    pub account: u64,
    auth: AuthClient,
    vault: Arc<dyn Vault>,
    lock_file: PathBuf,
    handed_off: Arc<AtomicBool>,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    tokens: Option<Tokens>,
    /// The Keychain didn't take `tokens`, and when it was last asked to. What it has is no longer good.
    unsaved: Option<Instant>,
    /// The Keychain didn't give any, and when.
    refused: Option<(Instant, VaultError)>,
}

impl Session {
    /// `lock_dir` must be the same folder for every copy of the app.
    pub fn new(account: u64, auth: AuthClient, vault: Arc<dyn Vault>, lock_dir: PathBuf) -> Self {
        let lock_file = lock_dir.join(format!("{account}.lock"));
        Self { account, auth, vault, lock_file, held: Default::default(), handed_off: Default::default() }
    }

    pub fn with_handoff(mut self, handed_off: Arc<AtomicBool>) -> Self {
        self.handed_off = handed_off;
        self
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A token that is good for at least a few minutes.
    pub fn token(&self) -> Result<String, SessionError> {
        let mut held = self.held();
        if held.tokens.is_none() {
            if let Some((_, why)) = held.refused.as_ref().filter(|(when, _)| when.elapsed() < AGAIN) {
                return Err(why.clone().into());
            }
            let loaded = self.vault.load(self.account);
            held.refused = loaded.as_ref().err().map(|why| (Instant::now(), why.clone()));
            held.tokens = loaded?;
        }
        let tokens = held.tokens.as_ref().ok_or(SessionError::SignedOut)?;
        if tokens.expires_at.is_some_and(|t| t <= now() + EARLY) {
            let old = tokens.access.clone();
            return self.renew(&old, &mut held);
        }
        let access = tokens.access.clone();
        if held.unsaved.is_some_and(|when| when.elapsed() >= AGAIN) {
            self.save_again(&mut held);
        }
        Ok(access)
    }

    /// Whether the user allowed `scope`. `None` while that isn't known. Never waits, so the
    /// interface may ask.
    pub fn has_scope(&self, scope: &str) -> Option<bool> {
        let held = self.held.try_lock().ok()?;
        let scopes = held.tokens.as_ref().map(|t| t.scopes.as_str()).filter(|s| !s.is_empty())?;
        Some(crate::scopes::covers(scopes, scope))
    }

    /// GitHub rejected `rejected`. Renews it, unless someone else already did.
    pub fn renew_if_still(&self, rejected: &str) -> Result<String, SessionError> {
        let mut held = self.held();
        if let Some(tokens) = held.tokens.as_ref().filter(|t| t.access != rejected) {
            return Ok(tokens.access.clone());
        }
        self.renew(rejected, &mut held)
    }

    fn renew(&self, old: &str, held: &mut Held) -> Result<String, SessionError> {
        let renewed = self.renewed(old, held);
        match &renewed {
            Ok(tokens) => held.tokens = Some(tokens.clone()),
            Err(SessionError::SignedOut) => *held = Held::default(),
            Err(_) => {}
        }
        renewed.map(|tokens| tokens.access)
    }

    fn renewed(&self, old: &str, held: &mut Held) -> Result<Tokens, SessionError> {
        let _guard = self.lock()?;
        // Check after locking so a renewal queued behind the helper cannot reclaim the item.
        if self.handed_off.load(Ordering::Acquire) {
            return Err(SessionError::Lock(std::io::Error::other("restart in progress")));
        }
        let newest = if held.unsaved.is_some() { held.tokens.clone() } else { self.vault.load(self.account)? };
        let saved = newest.ok_or(SessionError::SignedOut)?;
        if saved.access != old && saved.expires_at.is_none_or(|t| t > now() + EARLY) {
            return Ok(saved);
        }
        let refresh = saved.refresh.as_deref().ok_or(SessionError::SignedOut)?;
        let new = match self.auth.renew(refresh) {
            Err(AuthError::Refused(_)) => return Err(SessionError::SignedOut),
            other => other?,
        };
        // The old ones ended just now. Without these the user would have to sign in again.
        held.unsaved = self.vault.save(self.account, &new).is_err().then(Instant::now);
        let line = if held.unsaved.is_some() { "Sign-in renewed but not saved" } else { "Sign-in renewed" };
        report::log::line(line, &[]);
        Ok(new)
    }

    fn save_again(&self, held: &mut Held) {
        held.unsaved = Some(Instant::now());
        let Ok(_guard) = self.lock() else { return };
        if self.handed_off.load(Ordering::Acquire) {
            return;
        }
        // One that is gone was signed out, and stays so.
        let saved = match (self.vault.load(self.account), &held.tokens) {
            (Ok(Some(_)), Some(tokens)) => self.vault.save(self.account, tokens).is_ok(),
            (found, _) => found.is_ok(),
        };
        if saved {
            held.unsaved = None;
        }
    }

    fn lock(&self) -> Result<File, std::io::Error> {
        if let Some(dir) = self.lock_file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = OpenOptions::new().create(true).truncate(false).write(true).open(&self.lock_file)?;
        file.lock()?;
        Ok(file)
    }
}

#[test]
fn the_old_process_cannot_renew_after_handoff() {
    let dir = tempfile::tempdir().unwrap();
    let gate = Arc::new(AtomicBool::new(true));
    let session = Session::new(
        1,
        AuthClient::new("http://127.0.0.1:1"),
        Arc::new(crate::vault::MemoryVault::default()),
        dir.path().into(),
    )
    .with_handoff(gate.clone());
    assert!(session.renew_if_still("old").unwrap_err().is_temporary());
    gate.store(false, Ordering::Release);
    assert!(matches!(session.renew_if_still("old"), Err(SessionError::SignedOut)));
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::atomic::AtomicUsize,
    };

    use super::*;
    use crate::vault::MemoryVault;

    /// A Keychain that can be locked, and counts how often it was asked.
    #[derive(Default)]
    struct Locking {
        inside: MemoryVault,
        locked: AtomicBool,
        asked: AtomicUsize,
    }

    impl Locking {
        fn check(&self) -> Result<(), VaultError> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            if self.locked.load(Ordering::SeqCst) { Err(VaultError::Keychain("locked".into())) } else { Ok(()) }
        }
    }

    impl Vault for Locking {
        fn load(&self, account: u64) -> Result<Option<Tokens>, VaultError> {
            self.check()?;
            self.inside.load(account)
        }
        fn save(&self, account: u64, tokens: &Tokens) -> Result<(), VaultError> {
            self.check()?;
            self.inside.save(account, tokens)
        }
        fn delete(&self, account: u64) -> Result<(), VaultError> {
            self.inside.delete(account)
        }
        fn accounts(&self) -> Result<Vec<u64>, VaultError> {
            self.inside.accounts()
        }
    }

    fn tokens(n: u32, expires_at: u64) -> Tokens {
        let [access, refresh] = ["access", "refresh"].map(|kind| format!("{kind}-{n}"));
        Tokens { access, refresh: Some(refresh), expires_at: Some(expires_at), scopes: String::new() }
    }

    /// Renews `refresh-1` to 2 and so on, each of them once. Locks the Keychain before it answers, if it should.
    fn world(lock: bool) -> (Session, Arc<Locking>, tempfile::TempDir) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let vault = Arc::new(Locking::default());
        vault.inside.save(1, &tokens(1, now())).unwrap();
        let for_server = vault.clone();
        std::thread::spawn(move || {
            for n in 1.. {
                let Ok((mut stream, _)) = listener.accept() else { return };
                let mut asked = String::new();
                while !asked.contains("refresh-") {
                    let mut part = [0; 4096];
                    let Ok(length @ 1..) = stream.read(&mut part) else { break };
                    asked.push_str(&String::from_utf8_lossy(&part[..length]));
                }
                for_server.locked.store(lock, Ordering::SeqCst);
                let next = n + 1;
                let body = if asked.contains(&format!("refresh-{n}")) {
                    format!(r#"{{"access_token":"access-{next}","refresh_token":"refresh-{next}","expires_in":28800}}"#)
                } else {
                    r#"{"error":"bad_refresh_token"}"#.to_string()
                };
                let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close";
                let _ = write!(stream, "{head}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            }
        });
        let dir = tempfile::tempdir().unwrap();
        (Session::new(1, AuthClient::new(&url), vault.clone(), dir.path().into()), vault, dir)
    }

    fn a_while_later(session: &Session) {
        let before = Instant::now().checked_sub(AGAIN).unwrap();
        let mut held = session.held();
        held.unsaved = held.unsaved.map(|_| before);
        if let Some((when, _)) = &mut held.refused {
            *when = before;
        }
    }

    #[test]
    fn renewed_tokens_outlive_a_keychain_that_refuses_them() {
        let (session, vault, _dir) = world(true);
        assert_eq!(session.token().unwrap(), "access-2");
        assert_eq!(vault.inside.load(1).unwrap().unwrap().access, "access-1");
        // GitHub only takes the newest one for the next renewal, which the Keychain doesn't have.
        assert_eq!(session.renew_if_still("access-2").unwrap(), "access-3");
        vault.locked.store(false, Ordering::SeqCst);
        assert_eq!(session.token().unwrap(), "access-3");
        assert_eq!(vault.inside.load(1).unwrap().unwrap().access, "access-1", "not asked again at once");
        a_while_later(&session);
        assert_eq!(session.token().unwrap(), "access-3");
        assert_eq!(vault.inside.load(1).unwrap().unwrap().access, "access-3");
    }

    #[test]
    fn a_sign_in_that_was_deleted_is_not_saved_again() {
        let (session, vault, _dir) = world(true);
        session.token().unwrap();
        vault.locked.store(false, Ordering::SeqCst);
        vault.delete(1).unwrap();
        a_while_later(&session);
        session.token().unwrap();
        assert!(vault.inside.load(1).unwrap().is_none());
    }

    #[test]
    fn a_locked_keychain_is_asked_once_in_a_while() {
        let (session, vault, _dir) = world(false);
        vault.locked.store(true, Ordering::SeqCst);
        for _ in 0..5 {
            assert!(session.token().unwrap_err().is_temporary());
        }
        assert_eq!(vault.asked.load(Ordering::SeqCst), 1);
        vault.locked.store(false, Ordering::SeqCst);
        a_while_later(&session);
        assert_eq!(session.token().unwrap(), "access-2");
    }
}
