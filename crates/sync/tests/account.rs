//! Integration tests for account settings sync: emails, SSH keys, signing keys, GPG keys and
//! blocked people, including request bodies, refusals, fine-if-gone deletes and per-scope isolation.

use std::{
    process::Command,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use github::{
    account::{BlockedUser, Email, GpgKey, SshKey},
    auth::{Tokens, now},
    models::User,
    vault::{MemoryVault, Vault},
};
use serde_json::{Value, json};
use store::{OutboxState, Store};
use sync::{
    Action, Config, Engine, Priority, Want,
    account::{self, AccountChange, SCOPE_GPG, SCOPE_SIGNING, SCOPE_SSH, SCOPE_USER},
    me::MeChange,
    ssh_keys::{list_local_pub_keys, ssh_fingerprint},
};
use testkit::FakeGitHub;

struct World {
    engine: Engine,
    store: Arc<Store>,
    github: FakeGitHub,
    _dir: tempfile::TempDir,
}

impl World {
    fn demo_with_scopes(scopes: &str) -> Self {
        let github = testkit::demo::start_on(0);
        let dir = tempfile::tempdir().unwrap();
        let vault = Arc::new(MemoryVault::default());
        let tokens =
            Tokens { access: "demo-1".into(), refresh: None, expires_at: Some(now() + 9999), scopes: scopes.into() };
        vault.save(1, &tokens).unwrap();
        let store = Arc::new(Store::open(&dir.path().join("oxel.db")).unwrap());
        store.save_account(&User { id: 1, login: "mona-dev".into(), ..Default::default() }).unwrap();
        let mut config = Config::new(dir.path().into());
        config.web = github.url();
        config.api = github.url();
        config.poll_every = Duration::from_millis(40);
        config.pause = Duration::from_millis(20);
        let engine = Engine::start(store.clone(), vault, config);
        Self { engine, store, github, _dir: dir }
    }

    fn demo_all_scopes() -> Self {
        Self::demo_with_scopes("repo,user,admin:public_key,admin:ssh_signing_key,admin:gpg_key")
    }

    fn fetch(&self, want: Want) {
        let key = want.key();
        self.engine.want(1, want, Priority::Now, 0);
        until("page", || self.store.page(1, &key).unwrap().is_some() && !self.engine.page_state(1, &key).loading);
        assert_eq!(self.engine.page_state(1, &key).error, None);
    }

    fn list<T: serde::de::DeserializeOwned>(&self, want: Want) -> Vec<T> {
        self.store.list(1, &want.key()).unwrap().unwrap_or_default()
    }

    fn act(&self, change: AccountChange) {
        self.engine.act(1, Action::Me { change: MeChange::Account(change) }).unwrap();
    }

    fn outbox(&self) -> Vec<store::OutboxEntry> {
        self.store.outbox(Some(1)).unwrap()
    }

    fn matching_requests(&self, method: &str, path: &str) -> Vec<Value> {
        self.github
            .requests()
            .into_iter()
            .filter(|r| r.method == method && r.path == path)
            .map(|r| serde_json::from_str(&r.body).unwrap_or(Value::Null))
            .collect()
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(10), "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn emails_add_visibility_delete_and_refusals() {
    let world = World::demo_all_scopes();
    world.fetch(account::emails());

    let initial: Vec<Email> = world.list(account::emails());
    assert_eq!(initial.len(), 3);
    assert!(initial[0].primary);
    assert_eq!(initial[0].visibility.as_deref(), Some("private"));

    // Add an email and verify exact request body {"emails": [...]}.
    world.act(AccountChange::AddEmail { email: "new@orbit.example".into() });
    let optimistic: Vec<Email> = world.list(account::emails());
    assert!(optimistic.iter().any(|e| e.email == "new@orbit.example"));
    until("add email landed", || world.outbox().is_empty());
    let posts = world.matching_requests("POST", "/user/emails");
    assert_eq!(posts.last(), Some(&json!({ "emails": ["new@orbit.example"] })));

    // Change primary visibility and verify PATCH /user/email/visibility body.
    world.act(AccountChange::SetEmailVisibility { visibility: "public".into() });
    until("visibility landed", || world.outbox().is_empty());
    let patches = world.matching_requests("PATCH", "/user/email/visibility");
    assert_eq!(patches.last(), Some(&json!({ "visibility": "public" })));
    let updated: Vec<Email> = world.list(account::emails());
    assert_eq!(updated.iter().find(|e| e.primary).unwrap().visibility.as_deref(), Some("public"));

    // Delete the added email and verify DELETE /user/emails body.
    world.act(AccountChange::DeleteEmail { email: "new@orbit.example".into() });
    until("delete email landed", || world.outbox().is_empty());
    let deletes = world.matching_requests("DELETE", "/user/emails");
    assert_eq!(deletes.last(), Some(&json!({ "emails": ["new@orbit.example"] })));
    let after_del: Vec<Email> = world.list(account::emails());
    assert!(!after_del.iter().any(|e| e.email == "new@orbit.example"));

    // Deleting an already-gone email (404) succeeds because fine_if_gone is true.
    world.act(AccountChange::DeleteEmail { email: "gone@orbit.example".into() });
    until("delete gone email succeeded", || world.outbox().is_empty());

    // Refused add email is taken back and recorded as Failed.
    world.act(AccountChange::AddEmail { email: "refuse@bad.example".into() });
    until("add email refused", || world.outbox().iter().any(|e| e.state == OutboxState::Failed));
    until("refused email reverted", || {
        let list: Vec<Email> = world.list(account::emails());
        !list.iter().any(|e| e.email == "refuse@bad.example")
    });
}

#[test]
fn ssh_signing_and_gpg_keys_request_bodies_and_refusals() {
    let world = World::demo_all_scopes();
    world.fetch(account::ssh_keys());
    world.fetch(account::signing_keys());
    world.fetch(account::gpg_keys());

    // Generate a real temporary keypair to test fingerprint & upload of ONLY the .pub file.
    let tmp = tempfile::tempdir().unwrap();
    let key_path = tmp.path().join("id_ed25519");
    assert!(
        Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "test@mac.example", "-f"])
            .arg(&key_path)
            .status()
            .unwrap()
            .success()
    );
    let out = Command::new("ssh-keygen").args(["-lf"]).arg(tmp.path().join("id_ed25519.pub")).output().unwrap();
    let expected_fp = String::from_utf8_lossy(&out.stdout).split_whitespace().nth(1).unwrap().to_owned();

    // Disguise the private key as x.pub: list_local_pub_keys must refuse it.
    std::fs::write(tmp.path().join("x.pub"), std::fs::read(&key_path).unwrap()).unwrap();
    let local = list_local_pub_keys(tmp.path());
    assert_eq!(local.len(), 1);
    assert_eq!(local[0].file_name, "id_ed25519.pub");
    assert_eq!(local[0].fingerprint, expected_fp);

    // Add SSH key.
    world.act(AccountChange::AddSshKey { title: "Temp Mac".into(), key: local[0].content.clone() });
    until("add ssh key landed", || world.outbox().is_empty());
    let ssh_posts = world.matching_requests("POST", "/user/keys");
    assert_eq!(ssh_posts.last(), Some(&json!({ "title": "Temp Mac", "key": local[0].content })));
    let ssh_list: Vec<SshKey> = world.list(account::ssh_keys());
    let added_ssh = ssh_list.iter().find(|k| k.title == "Temp Mac").unwrap();
    assert_eq!(ssh_fingerprint(&added_ssh.key).as_deref(), Some(expected_fp.as_str()));

    // Delete SSH key.
    world.act(AccountChange::DeleteSshKey { id: added_ssh.id });
    until("delete ssh key landed", || world.outbox().is_empty());
    let ssh_dels = world.matching_requests("DELETE", &format!("/user/keys/{}", added_ssh.id));
    assert_eq!(ssh_dels.len(), 1);

    // Add & delete Signing key.
    world.act(AccountChange::AddSigningKey { title: "Temp Signing".into(), key: local[0].content.clone() });
    until("add signing key landed", || world.outbox().is_empty());
    let sign_posts = world.matching_requests("POST", "/user/ssh_signing_keys");
    assert_eq!(sign_posts.last(), Some(&json!({ "title": "Temp Signing", "key": local[0].content })));
    let sign_list: Vec<SshKey> = world.list(account::signing_keys());
    let added_sign = sign_list.iter().find(|k| k.title == "Temp Signing").unwrap();
    world.act(AccountChange::DeleteSigningKey { id: added_sign.id });
    until("delete signing key landed", || world.outbox().is_empty());
    assert_eq!(world.matching_requests("DELETE", &format!("/user/ssh_signing_keys/{}", added_sign.id)).len(), 1);

    // Add & delete GPG key.
    let armored = "-----BEGIN PGP PUBLIC KEY BLOCK-----\nmQINBGtest\n-----END PGP PUBLIC KEY BLOCK-----";
    world.act(AccountChange::AddGpgKey { name: "Laptop GPG".into(), armored_public_key: armored.into() });
    until("add gpg key landed", || world.outbox().is_empty());
    let gpg_posts = world.matching_requests("POST", "/user/gpg_keys");
    assert_eq!(gpg_posts.last(), Some(&json!({ "name": "Laptop GPG", "armored_public_key": armored })));
    let gpg_list: Vec<GpgKey> = world.list(account::gpg_keys());
    let added_gpg = gpg_list.iter().find(|k| k.name.as_deref() == Some("Laptop GPG")).unwrap();
    world.act(AccountChange::DeleteGpgKey { id: added_gpg.id });
    until("delete gpg key landed", || world.outbox().is_empty());
    assert_eq!(world.matching_requests("DELETE", &format!("/user/gpg_keys/{}", added_gpg.id)).len(), 1);

    // Refused SSH key fails cleanly.
    world.act(AccountChange::AddSshKey { title: "refuse".into(), key: local[0].content.clone() });
    until("refused ssh key failed", || world.outbox().iter().any(|e| e.state == OutboxState::Failed));
}

#[test]
fn blocks_put_delete_and_refusal() {
    let world = World::demo_all_scopes();
    world.fetch(account::blocks());

    world.act(AccountChange::BlockUser { login: "spam-bot".into() });
    until("block landed", || world.outbox().is_empty());
    assert_eq!(world.matching_requests("PUT", "/user/blocks/spam-bot").len(), 1);
    let blocked: Vec<BlockedUser> = world.list(account::blocks());
    assert!(blocked.iter().any(|u| u.login == "spam-bot"));

    world.act(AccountChange::UnblockUser { login: "spam-bot".into() });
    until("unblock landed", || world.outbox().is_empty());
    assert_eq!(world.matching_requests("DELETE", "/user/blocks/spam-bot").len(), 1);
    let blocked: Vec<BlockedUser> = world.list(account::blocks());
    assert!(!blocked.iter().any(|u| u.login == "spam-bot"));

    // Refused block is reverted.
    world.act(AccountChange::BlockUser { login: "refuse-me".into() });
    until("refused block failed", || world.outbox().iter().any(|e| e.state == OutboxState::Failed));
    until("refused block reverted", || {
        let list: Vec<BlockedUser> = world.list(account::blocks());
        !list.iter().any(|u| u.login == "refuse-me")
    });
}

#[test]
fn missing_one_scope_still_allows_other_sections_to_work() {
    // Grant SSH, signing, and GPG scopes, but omit `user`.
    let world = World::demo_with_scopes("repo,admin:public_key,admin:ssh_signing_key,admin:gpg_key");
    // `has_scope` is `None` for a moment whenever a request holds the session, so wait for each answer.
    for (scope, allowed) in [(SCOPE_USER, false), (SCOPE_SSH, true), (SCOPE_SIGNING, true), (SCOPE_GPG, true)] {
        until(scope, || world.engine.has_scope(1, scope) == Some(allowed));
    }

    world.fetch(account::ssh_keys());
    let ssh: Vec<SshKey> = world.list(account::ssh_keys());
    assert_eq!(ssh.len(), 2);
}
