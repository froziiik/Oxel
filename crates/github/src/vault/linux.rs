//! The Secret Service, which GNOME Keyring and KWallet offer. Without one a sign-in lasts until the app ends:
//! it never goes into a plain file.

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, OnceLock},
    time::{Duration, Instant},
};

use async_io::block_on;
use oo7::{Keyring, dbus, zbus};

use super::*;

/// Used while the system has no Secret Service.
static MEMORY: LazyLock<MemoryVault> = LazyLock::new(MemoryVault::default);
// Select one backing store per process. A keyring appearing mid-session
// must not hide a temporary sign-in or bring back an older token.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Backend {
    Session,
    System,
}
static BACKEND: OnceLock<Backend> = OnceLock::new();

/// When the user last closed the window that unlocks the keyring. One at a time may ask.
static DECLINED: Mutex<Option<Instant>> = Mutex::new(None);
/// How long a closed window counts as a no, unless the user signs in or out.
const QUIET: Duration = Duration::from_secs(30 * 60);

fn may_ask(declined: Option<Instant>, urgent: bool) -> bool {
    urgent || declined.is_none_or(|when| when.elapsed() >= QUIET)
}

fn about(service: &str, account: Option<u64>) -> HashMap<&'static str, String> {
    let mut about = HashMap::from([("service", service.to_string())]);
    about.extend(account.map(|id| ("account", id.to_string())));
    about
}

// A running session bus with no Secret Service returns a method error inside ServiceError.
fn unavailable(error: &dbus::Error) -> bool {
    match error {
        dbus::Error::ZBus(_) | dbus::Error::IO(_) | dbus::Error::NotFound(_) => true,
        dbus::Error::Service(dbus::ServiceError::ZBus(zbus::Error::FDO(error))) => {
            matches!(**error, zbus::fdo::Error::ServiceUnknown(_))
        }
        dbus::Error::Service(dbus::ServiceError::ZBus(zbus::Error::MethodError(name, ..))) => {
            name.as_str() == "org.freedesktop.DBus.Error.ServiceUnknown"
        }
        _ => false,
    }
}

/// `None` if nothing on this system keeps secrets. One that is there but stays locked is an error.
async fn keyring(declined: &mut Option<Instant>, urgent: bool) -> Result<Option<Keyring>, VaultError> {
    if BACKEND.get() == Some(&Backend::Session) {
        return Ok(None);
    }
    let keyring = match Keyring::host().await {
        Ok(keyring) => keyring,
        Err(oo7::Error::DBus(error))
            if unavailable(&error) && *BACKEND.get_or_init(|| Backend::Session) == Backend::Session =>
        {
            return Ok(None);
        }
        Err(e) => return Err(refused(e)),
    };
    if *BACKEND.get_or_init(|| Backend::System) == Backend::Session {
        return Ok(None);
    }
    // It may have been unlocked elsewhere since.
    if keyring.is_locked().await.unwrap_or(true) {
        if !may_ask(*declined, urgent) {
            return Err(VaultError::Keychain("the keyring is locked".into()));
        }
        let unlocked = keyring.unlock().await;
        *declined = unlocked.is_err().then(Instant::now);
        unlocked.map_err(refused)?;
    }
    Ok(Some(keyring))
}

fn refused(error: oo7::Error) -> VaultError {
    VaultError::Keychain(error.to_string())
}

/// Asks the Secret Service, or the memory if there is none. What is `urgent` may always open the window that unlocks it.
fn with<T>(
    urgent: bool,
    ask: impl AsyncFnOnce(Keyring) -> Result<T, oo7::Error>,
    without: impl FnOnce(&MemoryVault) -> Result<T, VaultError>,
) -> Result<T, VaultError> {
    let mut declined = DECLINED.lock().unwrap_or_else(|e| e.into_inner());
    block_on(async {
        let Some(keyring) = keyring(&mut declined, urgent).await? else {
            return without(&MEMORY);
        };
        ask(keyring).await.map_err(refused)
    })
}

impl Vault for SystemVault {
    fn load(&self, account: u64) -> Result<Option<Tokens>, VaultError> {
        let found = with(
            false,
            async |keyring| {
                if let Some(item) = keyring.search_items(&about(SERVICE, Some(account))).await?.first() {
                    return Ok(Some(item.secret().await?));
                }
                if let Some(item) = keyring.search_items(&about(LEGACY_SERVICE, Some(account))).await?.first() {
                    let secret = item.secret().await?;
                    if keyring
                        .create_item("Oxel sign-in", &about(SERVICE, Some(account)), secret.as_bytes(), true)
                        .await
                        .is_ok()
                    {
                        let _ = keyring.delete(&about(LEGACY_SERVICE, Some(account))).await;
                    }
                    return Ok(Some(secret));
                }
                Ok(None)
            },
            |memory| Ok(memory.load(account)?.and_then(|t| serde_json::to_vec(&t).ok()).map(oo7::Secret::blob)),
        )?;
        found.map(|secret| serde_json::from_slice(secret.as_bytes()).map_err(|_| VaultError::Corrupt)).transpose()
    }
    fn save(&self, account: u64, tokens: &Tokens) -> Result<(), VaultError> {
        let data = serde_json::to_vec(tokens).map_err(|_| VaultError::Corrupt)?;
        with(
            true,
            async |keyring| {
                keyring.create_item("Oxel sign-in", &about(SERVICE, Some(account)), data, true).await?;
                let _ = keyring.delete(&about(LEGACY_SERVICE, Some(account))).await;
                Ok(())
            },
            |memory| memory.save(account, tokens),
        )
    }
    fn delete(&self, account: u64) -> Result<(), VaultError> {
        with(
            true,
            async |keyring| {
                keyring.delete(&about(SERVICE, Some(account))).await?;
                keyring.delete(&about(LEGACY_SERVICE, Some(account))).await
            },
            |memory| memory.delete(account),
        )
    }
    fn accounts(&self) -> Result<Vec<u64>, VaultError> {
        with(
            false,
            async |keyring| {
                let mut found = vec![];
                for service in [SERVICE, LEGACY_SERVICE] {
                    for item in keyring.search_items(&about(service, None)).await? {
                        let id = item.attributes().await?.get("account").and_then(|id| id.parse::<u64>().ok());
                        found.extend(id);
                    }
                }
                found.sort_unstable();
                found.dedup();
                Ok(found)
            },
            |memory| memory.accounts(),
        )
    }
    fn forgets(&self) -> bool {
        BACKEND.get() == Some(&Backend::Session)
    }
    fn is_system(&self) -> bool {
        !self.forgets()
    }
}

#[test]
fn session_sign_ins_are_isolated_replaceable_and_removable() {
    // Never contact a real keyring from this test.
    assert!(BACKEND.set(Backend::Session).is_ok());
    let vault = SystemVault;
    assert!(vault.forgets());
    let mut tokens = Tokens { access: "first".into(), refresh: None, expires_at: None, scopes: String::new() };
    vault.save(7, &tokens).unwrap();
    tokens.access = "second".into();
    vault.save(7, &tokens).unwrap();
    assert!(vault.load(8).unwrap().is_none());
    assert_eq!(vault.load(7).unwrap().unwrap().access, "second");
    assert_eq!(vault.accounts().unwrap(), [7]);
    vault.delete(7).unwrap();
    assert!(vault.accounts().unwrap().is_empty());
}

#[test]
fn a_closed_window_counts_as_a_no_for_a_while() {
    let now = Some(Instant::now());
    assert!(may_ask(None, false) && may_ask(now, true));
    assert!(!may_ask(now, false));
    assert!(now.unwrap().checked_sub(QUIET).is_none_or(|before| may_ask(Some(before), false)));
}

#[test]
fn missing_secret_service_is_distinct_from_a_refusal() {
    let service = |error: zbus::fdo::Error| dbus::Error::Service(dbus::ServiceError::ZBus(error.into()));
    assert!(unavailable(&service(zbus::fdo::Error::ServiceUnknown(String::new()))));
    assert!(!unavailable(&service(zbus::fdo::Error::AccessDenied(String::new()))));
    let reply = |name: &'static str| {
        let message = zbus::Message::method_call("/", "OpenSession").build(&()).unwrap();
        dbus::Error::Service(dbus::ServiceError::ZBus(zbus::Error::MethodError(
            name.try_into().unwrap(),
            None,
            message,
        )))
    };
    assert!(unavailable(&reply("org.freedesktop.DBus.Error.ServiceUnknown")));
    assert!(!unavailable(&reply("org.freedesktop.DBus.Error.AccessDenied")));
    assert!(!unavailable(&dbus::Error::Service(dbus::ServiceError::IsLocked(String::new()))));
}
