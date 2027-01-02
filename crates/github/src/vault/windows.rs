//! Credential Manager. Each account is a generic credential, readable by this Windows user only.

use std::{io::Error, ptr, slice};

use windows_sys::Win32::{
    Foundation::ERROR_NOT_FOUND,
    Security::Credentials::{
        CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW,
        CredEnumerateW, CredFree, CredReadW, CredWriteW,
    },
};

use super::*;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn target(service: &str, account: u64) -> Vec<u16> {
    wide(&format!("{service}:{account}"))
}

/// `None` if there is no such credential.
fn check(worked: i32) -> Result<Option<()>, VaultError> {
    if worked != 0 {
        return Ok(Some(()));
    }
    let error = Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) { Ok(None) } else { Err(refused(error)) }
}

fn refused(error: Error) -> VaultError {
    VaultError::Keychain(error.to_string())
}

struct CredBuffer(*mut std::ffi::c_void);

impl Drop for CredBuffer {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Allocated by CredReadW or CredEnumerateW and freed once on drop.
            unsafe { CredFree(self.0) };
        }
    }
}

fn load(service: &str, account: u64) -> Result<Option<Tokens>, VaultError> {
    let name = target(service, account);
    let mut found: *mut CREDENTIALW = ptr::null_mut();
    // SAFETY: the name ends with a zero, and `found` is only read when the call says it worked.
    if check(unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) })?.is_none() {
        return Ok(None);
    }
    if found.is_null() {
        return Err(VaultError::Corrupt);
    }
    let _guard = CredBuffer(found.cast());
    // SAFETY: Windows made the credential and says how long its content is; `_guard` frees it on exit.
    unsafe {
        let (start, len) = ((*found).CredentialBlob, (*found).CredentialBlobSize as usize);
        let tokens = if start.is_null() { Err(VaultError::Corrupt) } else { read(slice::from_raw_parts(start, len)) };
        tokens.map(Some)
    }
}

fn read(bytes: &[u8]) -> Result<Tokens, VaultError> {
    serde_json::from_slice(bytes).map_err(|_| VaultError::Corrupt)
}

fn save(service: &str, account: u64, tokens: &Tokens) -> Result<(), VaultError> {
    let mut data = serde_json::to_vec(tokens).map_err(|_| VaultError::Corrupt)?;
    // Windows would only say that it received bad data.
    if data.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
        return Err(VaultError::Keychain("the sign-in is too long to save".into()));
    }
    let (mut name, mut user) = (target(service, account), wide(&account.to_string()));
    // SAFETY: a struct of numbers and pointers, for which zeros mean "not given".
    let mut item: CREDENTIALW = unsafe { std::mem::zeroed() };
    item.Type = CRED_TYPE_GENERIC;
    item.Persist = CRED_PERSIST_LOCAL_MACHINE;
    item.TargetName = name.as_mut_ptr();
    item.UserName = user.as_mut_ptr();
    item.CredentialBlobSize = data.len() as u32;
    item.CredentialBlob = data.as_mut_ptr();
    // SAFETY: everything the item points at lives until the call is over. It replaces an older one at once.
    if unsafe { CredWriteW(&item, 0) } == 0 { Err(refused(Error::last_os_error())) } else { Ok(()) }
}

fn delete(service: &str, account: u64) -> Result<(), VaultError> {
    let name = target(service, account);
    // SAFETY: the name ends with a zero.
    check(unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) }).map(|_| ())
}

fn accounts(service: &str) -> Result<Vec<u64>, VaultError> {
    let prefix = format!("{service}:");
    let filter = wide(&format!("{prefix}*"));
    let (mut count, mut items) = (0, ptr::null_mut::<*mut CREDENTIALW>());
    // SAFETY: the filter ends with a zero, and the list is only read when the call says it worked.
    if check(unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut items) })?.is_none() {
        return Ok(vec![]);
    }
    if items.is_null() {
        return Ok(vec![]);
    }
    let _guard = CredBuffer(items.cast());
    if count == 0 {
        return Ok(vec![]);
    }
    // SAFETY: Windows made a list of `count` credentials with NUL-terminated names; `_guard` frees them together.
    unsafe {
        let found = slice::from_raw_parts(items, count as usize).iter().filter_map(|&item| {
            if item.is_null() {
                return None;
            }
            let name = (*item).TargetName;
            if name.is_null() {
                return None;
            }
            let len = (0..).take_while(|i| *name.add(*i) != 0).count();
            String::from_utf16(slice::from_raw_parts(name, len)).ok()?.strip_prefix(&prefix)?.parse().ok()
        });
        Ok(found.collect())
    }
}

fn load_migrating(service: &str, legacy: &str, account: u64) -> Result<Option<Tokens>, VaultError> {
    if let Some(tokens) = load(service, account)? {
        return Ok(Some(tokens));
    }
    let Some(tokens) = load(legacy, account)? else { return Ok(None) };
    if save(service, account, &tokens).is_ok() {
        let _ = delete(legacy, account);
    }
    Ok(Some(tokens))
}

impl Vault for SystemVault {
    fn load(&self, account: u64) -> Result<Option<Tokens>, VaultError> {
        load_migrating(SERVICE, LEGACY_SERVICE, account)
    }
    fn save(&self, account: u64, tokens: &Tokens) -> Result<(), VaultError> {
        save(SERVICE, account, tokens)?;
        let _ = delete(LEGACY_SERVICE, account);
        Ok(())
    }
    fn delete(&self, account: u64) -> Result<(), VaultError> {
        delete(SERVICE, account)?;
        delete(LEGACY_SERVICE, account)
    }
    fn accounts(&self) -> Result<Vec<u64>, VaultError> {
        let mut found = accounts(SERVICE)?;
        found.extend(accounts(LEGACY_SERVICE)?);
        found.sort_unstable();
        found.dedup();
        Ok(found)
    }
    fn is_system(&self) -> bool {
        true
    }
}

/// Uses the real Credential Manager under a name of its own, which works on a machine of CI too.
#[test]
fn a_sign_in_is_kept_replaced_and_deleted() {
    let service = "dev.oxel.test";
    let _ = delete(service, 7);
    assert!(load(service, 7).unwrap().is_none());
    let mut tokens = Tokens { access: "first".into(), refresh: None, expires_at: Some(5), scopes: "repo".into() };
    save(service, 7, &tokens).unwrap();
    tokens.access = "second".into();
    save(service, 7, &tokens).unwrap();
    assert_eq!(load(service, 7).unwrap().unwrap().access, "second");
    assert_eq!(accounts(service).unwrap(), [7]);
    delete(service, 7).unwrap();
    delete(service, 7).unwrap();
    assert!(accounts(service).unwrap().is_empty());
    tokens.access = "x".repeat(3000);
    assert!(save(service, 7, &tokens).is_err());
}

#[test]
fn legacy_service_sign_in_is_migrated_on_load() {
    let (current, legacy) = ("dev.oxel.test.new", "dev.oxel.test.old");
    let _ = delete(current, 9);
    let _ = delete(legacy, 9);
    let tokens = Tokens { access: "migrated".into(), refresh: None, expires_at: Some(5), scopes: "repo".into() };
    save(legacy, 9, &tokens).unwrap();
    assert_eq!(load_migrating(current, legacy, 9).unwrap().unwrap().access, "migrated");
    assert_eq!(load(current, 9).unwrap().unwrap().access, "migrated");
    assert!(load(legacy, 9).unwrap().is_none());
    delete(current, 9).unwrap();
}
