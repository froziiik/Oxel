//! The one place that holds and renews an account's tokens.
//!
//! Renewing ends the old token at once. So a renewal happens under a lock, and the new
//! tokens are in the Keychain before anything uses them. A file lock covers a second
//! copy of Oxel running at the same time.

use std::{
    fs::{File, OpenOptions},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::{
    auth::{AuthClient, AuthError, Tokens, now},
    vault::{Vault, VaultError},
};

/// Renew this long before the token runs out.
const EARLY: u64 = 5 * 60;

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
        matches!(self, Self::Renew(AuthError::Network(_)) | Self::Lock(_))
    }
}

pub struct Session {
    pub account: u64,
    auth: AuthClient,
    vault: Arc<dyn Vault>,
    lock_file: PathBuf,
    handed_off: Arc<AtomicBool>,
    held: Mutex<Option<Tokens>>,
}

impl Session {
    /// `lock_dir` must be the same folder for every copy of the app.
    pub fn new(account: u64, auth: AuthClient, vault: Arc<dyn Vault>, lock_dir: PathBuf) -> Self {
        let lock_file = lock_dir.join(format!("{account}.lock"));
        Self { account, auth, vault, lock_file, held: Mutex::new(None), handed_off: Default::default() }
    }

    pub fn with_handoff(mut self, handed_off: Arc<AtomicBool>) -> Self {
        self.handed_off = handed_off;
        self
    }

    /// A token that is good for at least a few minutes.
    pub fn token(&self) -> Result<String, SessionError> {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        if held.is_none() {
            *held = Some(self.vault.load(self.account)?.ok_or(SessionError::SignedOut)?);
        }
        let tokens = held.as_ref().ok_or(SessionError::SignedOut)?;
        if tokens.expires_at.is_some_and(|t| t <= now() + EARLY) {
            let old = tokens.access.clone();
            match self.renew(&old) {
                Ok(new) => *held = Some(new),
                Err(SessionError::SignedOut) => {
                    *held = None;
                    return Err(SessionError::SignedOut);
                }
                Err(e) => return Err(e),
            }
        }
        held.as_ref().map(|t| t.access.clone()).ok_or(SessionError::SignedOut)
    }

    /// Whether the user allowed `scope`. `None` while that isn't known. Never waits, so the
    /// interface may ask.
    pub fn has_scope(&self, scope: &str) -> Option<bool> {
        let held = self.held.try_lock().ok()?;
        let scopes = held.as_ref().map(|t| t.scopes.as_str()).filter(|s| !s.is_empty())?;
        Some(crate::scopes::covers(scopes, scope))
    }

    /// GitHub rejected `rejected`. Renews it, unless someone else already did.
    pub fn renew_if_still(&self, rejected: &str) -> Result<String, SessionError> {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tokens) = held.as_ref().filter(|t| t.access != rejected) {
            return Ok(tokens.access.clone());
        }
        let tokens = match self.renew(rejected) {
            Ok(tokens) => tokens,
            Err(SessionError::SignedOut) => {
                *held = None;
                return Err(SessionError::SignedOut);
            }
            Err(e) => return Err(e),
        };
        let access = tokens.access.clone();
        *held = Some(tokens);
        Ok(access)
    }

    fn renew(&self, old: &str) -> Result<Tokens, SessionError> {
        let _guard = self.lock()?;
        // Check after locking so a renewal queued behind the helper cannot reclaim the item.
        if self.handed_off.load(Ordering::Acquire) {
            return Err(SessionError::Lock(std::io::Error::other("restart in progress")));
        }
        let saved = self.vault.load(self.account)?.ok_or(SessionError::SignedOut)?;
        if saved.access != old && saved.expires_at.is_none_or(|t| t > now() + EARLY) {
            return Ok(saved);
        }
        let refresh = saved.refresh.as_deref().ok_or(SessionError::SignedOut)?;
        let new = match self.auth.renew(refresh) {
            Err(AuthError::Refused(_)) => return Err(SessionError::SignedOut),
            other => other?,
        };
        self.vault.save(self.account, &new)?;
        report::log::line("Sign-in renewed", &[]);
        Ok(new)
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
