//! Where tokens live, one item per account: the macOS Keychain, Windows' Credential Manager or Linux's Secret Service.

use std::{collections::HashMap, sync::Mutex};

use crate::auth::Tokens;

pub const SERVICE: &str = "Oxel";
/// Previous service name used before 0.1.0-rc.6; migrated after the first window opens.
pub const LEGACY_SERVICE: &str = "dev.oxel.Oxel";

#[derive(Clone, Debug, thiserror::Error)]
pub enum VaultError {
    #[cfg_attr(target_os = "macos", error("the Keychain refused: {0}"))]
    #[cfg_attr(windows, error("Credential Manager refused: {0}"))]
    #[cfg_attr(target_os = "linux", error("the Secret Service refused: {0}"))]
    Keychain(String),
    #[error("the saved sign-in is unreadable")]
    Corrupt,
}

/// `account` is GitHub's numeric user id, which survives a rename.
pub trait Vault: Send + Sync {
    fn load(&self, account: u64) -> Result<Option<Tokens>, VaultError>;
    fn save(&self, account: u64, tokens: &Tokens) -> Result<(), VaultError>;
    fn delete(&self, account: u64) -> Result<(), VaultError>;
    /// Every account with a saved sign-in. Finds them again after the cache was deleted.
    fn accounts(&self) -> Result<Vec<u64>, VaultError>;
    fn finish_migration(&self, _account: u64) -> Result<(), VaultError> {
        Ok(())
    }
    /// Whether a sign-in saved now would be gone after the app ends, because the system has no place for it.
    fn forgets(&self) -> bool {
        false
    }
    /// Whether this vault writes to the operating system's credential store rather than memory.
    fn is_system(&self) -> bool {
        false
    }
}

/// Forgets everything when the app quits. For tests.
#[derive(Default)]
pub struct MemoryVault(Mutex<HashMap<u64, Tokens>>);

impl Vault for MemoryVault {
    fn load(&self, account: u64) -> Result<Option<Tokens>, VaultError> {
        Ok(self.0.lock().unwrap_or_else(|e| e.into_inner()).get(&account).cloned())
    }
    fn save(&self, account: u64, tokens: &Tokens) -> Result<(), VaultError> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(account, tokens.clone());
        Ok(())
    }
    fn delete(&self, account: u64) -> Result<(), VaultError> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&account);
        Ok(())
    }
    fn accounts(&self) -> Result<Vec<u64>, VaultError> {
        Ok(self.0.lock().unwrap_or_else(|e| e.into_inner()).keys().copied().collect())
    }
}

/// The system's own store: Keychain, Credential Manager or Secret Service.
pub struct SystemVault;

#[cfg(target_os = "macos")]
mod system {
    use security_framework::{
        item::{ItemClass, ItemSearchOptions, Limit, Reference, SearchResult},
        passwords::{self as keychain, PasswordOptions},
    };

    use super::*;

    const NOT_FOUND: i32 = -25300;
    /// `errSecInvalidOwnerEdit`: another program made the item.
    const NOT_OURS: i32 = -25244;

    /// The usual call deletes only what a program with the same signature made. A sign-in saved by
    /// `oxel-login`, or by a build signed another way, has to go too, and the older call does that.
    fn remove(service: &str, account: &str) -> Result<(), VaultError> {
        let refused = match keychain::delete_generic_password(service, account) {
            Ok(()) => return Ok(()),
            Err(e) if e.code() == NOT_FOUND => return Ok(()),
            Err(e) => e,
        };
        if refused.code() == NOT_OURS {
            let find = || {
                let mut query = ItemSearchOptions::new();
                query
                    .class(ItemClass::generic_password())
                    .service(service)
                    .account(account)
                    .load_refs(true)
                    .limit(Limit::All)
                    .search()
            };
            for item in find().unwrap_or_default() {
                if let SearchResult::Ref(Reference::KeychainItem(item)) = item {
                    item.delete();
                }
            }
            // It doesn't say whether it worked.
            if find().is_err_and(|e| e.code() == NOT_FOUND) {
                return Ok(());
            }
        }
        Err(VaultError::Keychain(refused.to_string()))
    }

    fn load_from(service: &str, account: &str) -> Result<Option<Tokens>, VaultError> {
        match keychain::get_generic_password(service, account) {
            Ok(data) => serde_json::from_slice(&data).map(Some).map_err(|_| VaultError::Corrupt),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(VaultError::Keychain(e.to_string())),
        }
    }

    fn save_to(service: &str, account: &str, data: &[u8]) -> Result<(), VaultError> {
        let options = || {
            let mut options = PasswordOptions::new_generic_password(service, account);
            options.set_label(service);
            options
        };
        match keychain::set_generic_password_options(data, options()) {
            Ok(()) => Ok(()),
            // An existing item under this service may carry a different label; update by service+account.
            Err(e) if e.code() == NOT_FOUND => {
                keychain::set_generic_password(service, account, data).map_err(|e| VaultError::Keychain(e.to_string()))
            }
            // An existing item owned by an earlier build can't be updated in place; replace it.
            Err(e) if e.code() == NOT_OURS => {
                remove(service, account)?;
                keychain::set_generic_password_options(data, options()).map_err(|e| VaultError::Keychain(e.to_string()))
            }
            Err(e) => Err(VaultError::Keychain(e.to_string())),
        }
    }

    fn accounts_in(service: &str) -> Result<Vec<u64>, VaultError> {
        let found = ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(service)
            .load_attributes(true)
            .limit(Limit::All)
            .search();
        match found {
            Ok(items) => Ok(items.iter().filter_map(|item| item.simplify_dict()?.get("acct")?.parse().ok()).collect()),
            Err(e) if e.code() == NOT_FOUND => Ok(vec![]),
            Err(e) => Err(VaultError::Keychain(e.to_string())),
        }
    }

    struct Service(&'static str);
    impl Vault for Service {
        fn load(&self, id: u64) -> Result<Option<Tokens>, VaultError> {
            load_from(self.0, &id.to_string())
        }
        fn save(&self, id: u64, tokens: &Tokens) -> Result<(), VaultError> {
            save_to(self.0, &id.to_string(), &serde_json::to_vec(tokens).map_err(|_| VaultError::Corrupt)?)
        }
        fn delete(&self, id: u64) -> Result<(), VaultError> {
            remove(self.0, &id.to_string())
        }
        fn accounts(&self) -> Result<Vec<u64>, VaultError> {
            accounts_in(self.0)
        }
    }

    impl SystemVault {
        /// Replaces any existing Keychain entry for `account` with a fresh item created by this executable,
        /// so `login.keychain-db` binds the item's Partition ID to this build's `cdhash`.
        pub fn adopt(&self, account: u64, tokens: &Tokens) -> Result<(), VaultError> {
            let acct = account.to_string();
            let data = serde_json::to_vec(tokens).map_err(|_| VaultError::Corrupt)?;
            remove(SERVICE, &acct)?;
            save_to(SERVICE, &acct, &data)
        }
    }

    impl Vault for SystemVault {
        fn load(&self, account: u64) -> Result<Option<Tokens>, VaultError> {
            load_migrating(&Service(SERVICE), &Service(LEGACY_SERVICE), account)
        }
        fn finish_migration(&self, id: u64) -> Result<(), VaultError> {
            finish_migration(&Service(SERVICE), &Service(LEGACY_SERVICE), id)
        }
        fn save(&self, account: u64, tokens: &Tokens) -> Result<(), VaultError> {
            Service(SERVICE).save(account, tokens)
        }
        fn delete(&self, account: u64) -> Result<(), VaultError> {
            let acct = account.to_string();
            remove(SERVICE, &acct)?;
            remove(LEGACY_SERVICE, &acct)
        }
        fn accounts(&self) -> Result<Vec<u64>, VaultError> {
            let mut found = accounts_in(SERVICE)?;
            found.extend(accounts_in(LEGACY_SERVICE)?);
            found.sort_unstable();
            found.dedup();
            Ok(found)
        }
        fn is_system(&self) -> bool {
            true
        }
    }

    #[cfg(test)]
    mod tests {
        use std::process::Command;

        use super::*;

        /// Run by hand with `cargo test -p github -- --ignored`. It uses the login Keychain, with
        /// an item of its own.
        #[test]
        #[ignore = "uses the login Keychain"]
        fn deletes_an_item_that_another_program_made() {
            let (service, account) = ("dev.oxel.test", "made-elsewhere");
            let made = Command::new("/usr/bin/security")
                .args(["add-generic-password", "-U", "-s", service, "-a", account, "-w", "dummy"])
                .status()
                .unwrap();
            assert!(made.success());
            let refused = keychain::delete_generic_password(service, account).unwrap_err();
            assert_eq!(refused.code(), NOT_OURS);
            remove(service, account).unwrap();
            remove(service, account).unwrap();
            let left = Command::new("/usr/bin/security")
                .args(["find-generic-password", "-s", service, "-a", account])
                .output()
                .unwrap();
            assert!(!left.status.success());
        }

        #[test]
        #[ignore = "uses the login Keychain"]
        fn migrates_legacy_service_and_sets_label() {
            let (current, legacy, account) = ("dev.oxel.test.new", "dev.oxel.test.old", "42");
            let _ = remove(current, account);
            let _ = remove(legacy, account);
            let tokens = Tokens { access: "tok".into(), refresh: None, expires_at: Some(9), scopes: "repo".into() };
            let data = serde_json::to_vec(&tokens).unwrap();
            save_to(legacy, account, &data).unwrap();
            assert_eq!(load_migrating(&Service(current), &Service(legacy), 42).unwrap(), Some(tokens.clone()));
            finish_migration(&Service(current), &Service(legacy), 42).unwrap();
            assert_eq!(load_from(current, account).unwrap(), Some(tokens));
            assert!(load_from(legacy, account).unwrap().is_none());
            let meta = Command::new("/usr/bin/security")
                .args(["find-generic-password", "-s", current, "-a", account])
                .output()
                .unwrap();
            assert!(meta.status.success());
            let stdout = String::from_utf8_lossy(&meta.stdout);
            assert!(stdout.contains(&format!("0x00000007 <blob>=\"{current}\"")));
            remove(current, account).unwrap();
        }
    }
}

#[cfg(windows)]
#[path = "vault/windows.rs"]
mod system;

#[cfg(target_os = "linux")]
#[path = "vault/linux.rs"]
mod system;

#[cfg(any(test, target_os = "macos"))]
fn load_migrating(current: &dyn Vault, legacy: &dyn Vault, id: u64) -> Result<Option<Tokens>, VaultError> {
    if let Some(tokens) = current.load(id)? {
        return Ok(Some(tokens));
    }
    legacy.load(id)
}

#[cfg(any(test, target_os = "macos"))]
fn finish_migration(current: &dyn Vault, legacy: &dyn Vault, id: u64) -> Result<(), VaultError> {
    if let Some(old) = legacy.load(id)? {
        if current.load(id)?.is_none() {
            current.save(id, &old)?;
        }
        legacy.delete(id)?;
    }
    Ok(())
}

#[test]
fn rollback_can_read_the_old_item_until_startup_succeeds() {
    let (new, old) = (MemoryVault::default(), MemoryVault::default());
    let mut t = Tokens { access: "old".into(), refresh: None, expires_at: None, scopes: String::new() };
    old.save(1, &t).unwrap();
    assert_eq!(load_migrating(&new, &old, 1).unwrap(), Some(t.clone()));
    assert_eq!(old.load(1).unwrap(), Some(t.clone()));
    t.access = "renewed".into();
    new.save(1, &t).unwrap();
    finish_migration(&new, &old, 1).unwrap();
    assert_eq!(load_migrating(&new, &old, 1).unwrap(), Some(t.clone()));
    assert!(old.load(1).unwrap().is_none());
    old.save(2, &t).unwrap();
    finish_migration(&new, &old, 2).unwrap();
    assert_eq!(new.load(2).unwrap(), Some(t));
}
