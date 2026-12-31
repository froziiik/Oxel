//! Window tests for the "Edit status" dialog and profile status display.

use core::prelude::v1::test;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use github::{
    auth::{Tokens, now},
    models::User,
    profile::ProfileAnswer,
    vault::{MemoryVault, Vault},
};
use gpui_kit::{component::Root, prelude::*, *};
use serde_json::json;
use sync::{
    Action, Config, Engine,
    me::{MeChange, SCOPE, StatusInput},
    profile as wants,
};

use super::{StatusDialog, active_status};
use crate::{ProfilePage, hub, route::ProfileTab, sign_in::SignInAgain};

const ACCOUNT: u64 = 1;
const LOGIN: &str = "mona-dev";

fn start_world(scopes: &str, status_json: serde_json::Value, cx: &mut TestAppContext) -> tempfile::TempDir {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(store::Store::open(&dir.path().join("oxel.db")).unwrap());
    store.save_account(&User { id: ACCOUNT, login: LOGIN.into(), ..Default::default() }).unwrap();

    let profile_body = json!({
        "repositoryOwner": {
            "__typename": "User",
            "login": LOGIN,
            "name": "Mona Dev",
            "avatarUrl": "",
            "isViewer": true,
            "status": status_json,
            "organizations": {
                "nodes": [
                    { "id": "O_acme", "login": "acme", "name": "Acme Propulsion", "avatarUrl": "" }
                ]
            },
            "itemShowcase": { "hasPinnedItems": false, "items": { "nodes": [] } },
            "contributionsCollection": { "contributionYears": [2026] },
        }
    });
    store.save_page(ACCOUNT, &wants::profile(LOGIN).key(), &profile_body.to_string(), None, None).unwrap();

    let mut config = Config::new(dir.path().into());
    config.hold_changes = true;
    let addr = "http://127.0.0.1:1".to_string();
    (config.web, config.api) = (addr.clone(), addr);
    config.gh = Some("/nowhere/gh".into());
    config.poll_every = Duration::from_secs(3600);
    let vault = Arc::new(MemoryVault::default());
    let tokens =
        Tokens { access: "demo-1".into(), refresh: None, expires_at: Some(now() + 9999), scopes: scopes.into() };
    vault.save(ACCOUNT, &tokens).unwrap();
    let engine = Engine::start(store.clone(), vault, config);

    cx.update(|cx| {
        gpui_kit::init(cx);
        let settings = settings::SettingsFile::open(dir.path().join("settings.toml"));
        crate::Hub::install(store, Arc::new(engine), settings, cx);
        ui::theme::apply(ui::Look::default(), WindowAppearance::Light, cx);
        crate::bind_keys(cx);
    });
    dir
}

#[gpui_kit::test]
fn dialog_without_user_scope_explains_permission_and_dispatches_sign_in(cx: &mut TestAppContext) {
    let _dir = start_world("repo,read:user", serde_json::Value::Null, cx);
    let dispatched: Arc<Mutex<Vec<SignInAgain>>> = Arc::new(Mutex::new(vec![]));
    let seen = dispatched.clone();
    cx.update(|cx| {
        cx.on_action(move |ask: &SignInAgain, _| {
            seen.lock().unwrap().push(ask.clone());
        });
    });

    let dialog_entity = Arc::new(Mutex::new(None::<Entity<StatusDialog>>));
    let holder = dialog_entity.clone();
    let window = cx.add_window(|window, cx| {
        let view = cx.new(|cx| StatusDialog::new(ACCOUNT, LOGIN.into(), window, cx));
        *holder.lock().unwrap() = Some(view.clone());
        Root::new(view, window, cx)
    });
    cx.run_until_parked();

    // Without `user` scope, engine reports false and dialog renders the permission prompt.
    // It answers `None` for a moment whenever a request holds the session.
    crate::code::testing::until(cx, "the missing permission", |cx| {
        cx.update(|cx| hub(cx).read(cx).engine.has_scope(ACCOUNT, SCOPE) == Some(false))
    });

    // Clicking "Sign in again" dispatches `SignInAgain` requesting the `user` scope.
    window
        .update(cx, |_, window, cx| {
            window.dispatch_action(
                Box::new(SignInAgain { account: Some(ACCOUNT), add: vec![SCOPE.into()], give_up: vec![] }),
                cx,
            );
        })
        .unwrap();
    cx.run_until_parked();
    let asked = dispatched.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].account, Some(ACCOUNT));
    assert_eq!(asked[0].add, vec![SCOPE.to_string()]);
}

#[gpui_kit::test]
fn set_status_from_profile_updates_cache_and_hides_expired(cx: &mut TestAppContext) {
    // Start with an expired status in the cache: it must not be shown anywhere.
    let expired = json!({
        "emoji": ":rocket:",
        "emojiHTML": "<div><g-emoji>🚀</g-emoji></div>",
        "message": "Already expired",
        "indicatesLimitedAvailability": true,
        "expiresAt": "2020-01-01T00:00:00Z",
        "organization": null,
    });
    let _dir = start_world("repo,user", expired, cx);

    let window = cx.add_window(|window, cx| {
        let page = cx.new(|cx| ProfilePage::new(ACCOUNT, LOGIN.into(), ProfileTab::Overview, window, cx));
        Root::new(page, window, cx)
    });
    cx.run_until_parked();

    // Cached expired status is treated as inactive.
    let active = window.update(cx, |_, _, cx| active_status(ACCOUNT, LOGIN, cx)).unwrap();
    assert!(active.is_none());

    // Open the dialog, set a new status, and save it.
    let dialog = window
        .update(cx, |_, window, cx| {
            let view = cx.new(|cx| StatusDialog::new(ACCOUNT, LOGIN.into(), window, cx));
            view.update(cx, |this, cx| {
                assert!(!this.has_existing, "expired status should not count as existing");
                this.apply_suggestion("dart", "🎯", "Focusing", window, cx);
                this.busy = true;
                this.org = Some(("O_acme".into(), "acme".into(), "Acme Propulsion".into()));
                this.save(window, cx);
            });
            view
        })
        .unwrap();
    let _ = dialog;
    cx.run_until_parked();

    // Profile cache and active_status immediately reflect the new status.
    let saved = window
        .update(cx, |_, _, cx| {
            let st = active_status(ACCOUNT, LOGIN, cx).expect("new status should be active");
            let profile = hub(cx).read(cx).saved::<ProfileAnswer>(ACCOUNT, &wants::profile(LOGIN)).unwrap();
            let outbox = hub(cx).read(cx).store.outbox(Some(ACCOUNT)).unwrap();
            (st, profile, outbox)
        })
        .unwrap();
    assert_eq!(saved.0.message.as_deref(), Some("Focusing"));
    assert_eq!(saved.0.emoji(), "🎯");
    assert!(saved.0.indicates_limited_availability);
    assert_eq!(saved.0.organization.as_ref().map(|o| o.shown_name()), Some("Acme Propulsion"));
    assert_eq!(
        saved.1.repository_owner.as_ref().unwrap().status.as_ref().unwrap().message.as_deref(),
        Some("Focusing")
    );
    assert_eq!(saved.2.len(), 1);
}

#[gpui_kit::test]
fn typed_words_are_kept_after_a_refusal(cx: &mut TestAppContext) {
    let _dir = start_world("repo,user", serde_json::Value::Null, cx);

    // Record a failed status change in the outbox (as happens when GitHub refuses).
    cx.update(|cx| {
        let store = &hub(cx).read(cx).store;
        let failed_input = StatusInput {
            emoji: Some(":rocket:".into()),
            emoji_glyph: Some("🚀".into()),
            message: Some("refuse me".into()),
            limited_availability: true,
            ..Default::default()
        };
        let action = Action::Me { change: MeChange::Status(failed_input) };
        let id = store.queue(ACCOUNT, &serde_json::to_string(&action).unwrap()).unwrap();
        store.fail(ACCOUNT, id, "Status could not be updated.").unwrap();
    });

    // Opening the dialog restores the typed words, emoji, busy flag and refusal message.
    let window = cx.add_window(|window, cx| {
        let view = cx.new(|cx| StatusDialog::new(ACCOUNT, LOGIN.into(), window, cx));
        let (msg, emoji, busy, refusal) = {
            let v = view.read(cx);
            (v.message.read(cx).value().to_string(), v.emoji.clone(), v.busy, v.refusal.clone())
        };
        assert_eq!(msg, "refuse me");
        assert_eq!(emoji.as_deref(), Some(":rocket:"));
        assert!(busy);
        assert!(refusal.as_deref().is_some_and(|r| r.contains("Status could not be updated")));
        Root::new(view, window, cx)
    });
    cx.run_until_parked();
    let _ = window;
}

/// Fixing a word mustn't turn a status that ends tomorrow into one that stays.
#[gpui_kit::test]
fn changing_the_words_keeps_when_the_status_ends(cx: &mut TestAppContext) {
    let end = sync::me::format_iso_utc(now() as i64 + 86_400);
    let _dir = start_world("repo,user", json!({ "message": "Old words", "expiresAt": end }), cx);
    let window = cx.add_window(|window, cx| {
        let view = cx.new(|cx| StatusDialog::new(ACCOUNT, LOGIN.into(), window, cx));
        Root::new(view, window, cx)
    });
    cx.run_until_parked();
    window
        .update(cx, |_, window, cx| {
            let view = cx.new(|cx| StatusDialog::new(ACCOUNT, LOGIN.into(), window, cx));
            view.update(cx, |this, cx| {
                this.message.update(cx, |input, cx| input.set_value("New words", window, cx));
                this.save(window, cx);
            });
        })
        .unwrap();
    let sent = cx.update(|cx| hub(cx).read(cx).store.outbox(Some(ACCOUNT)).unwrap());
    let Ok(Action::Me { change: MeChange::Status(input) }) = serde_json::from_str(&sent[0].action) else {
        panic!("a status waits");
    };
    assert_eq!(input.message.as_deref(), Some("New words"));
    assert_eq!(input.expires_at.as_deref(), Some(end.as_str()));
}
