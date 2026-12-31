//! Window tests for inline profile editing (`ProfileEditor` and `ProfilePage`).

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
    me::{MeChange, ProfileEdit, SCOPE},
    profile as wants,
};

use crate::{ProfilePage, hub, route::ProfileTab, sign_in::SignInAgain};

const ACCOUNT: u64 = 1;
const LOGIN: &str = "mona-dev";

fn start_world(scopes: &str, cx: &mut TestAppContext) -> tempfile::TempDir {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(store::Store::open(&dir.path().join("oxel.db")).unwrap());
    store.save_account(&User { id: ACCOUNT, login: LOGIN.into(), ..Default::default() }).unwrap();

    let profile_body = json!({
        "repositoryOwner": {
            "__typename": "User",
            "login": LOGIN,
            "name": "Mona Dev",
            "bio": "Making things fly.",
            "pronouns": "she/her",
            "company": "@acme",
            "location": "Lisbon",
            "websiteUrl": "https://mona-dev.example",
            "avatarUrl": "",
            "isViewer": true,
            "socialAccounts": {
                "nodes": [
                    { "provider": "MASTODON", "displayName": "@mona@space.example", "url": "https://space.example" }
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
fn edit_and_save_validates_links_and_sends_only_changed_fields(cx: &mut TestAppContext) {
    let _dir = start_world("repo,user", cx);
    let page_ref = Arc::new(Mutex::new(None::<Entity<ProfilePage>>));
    let holder = page_ref.clone();
    let window = cx.add_window(|window, cx| {
        let page = cx.new(|cx| ProfilePage::new(ACCOUNT, LOGIN.into(), ProfileTab::Overview, window, cx));
        *holder.lock().unwrap() = Some(page.clone());
        Root::new(page, window, cx)
    });
    cx.run_until_parked();
    let page = page_ref.lock().unwrap().clone().unwrap();

    window
        .update(cx, |_, window, cx| {
            page.update(cx, |p, cx| p.start_editing(window, cx));
            let editor = page.read(cx).editing.clone().expect("editor should open");

            // Non-http(s) website is refused in the field before sending.
            editor.update(cx, |e, cx| {
                e.website.update(cx, |s, cx| s.set_value("javascript:alert(1)", window, cx));
                assert!(!e.save(cx));
                assert!(e.website_error.is_some());
            });
            assert!(hub(cx).read(cx).store.outbox(Some(ACCOUNT)).unwrap().is_empty());

            // Non-http(s) social link is refused in the field before sending.
            editor.update(cx, |e, cx| {
                e.website.update(cx, |s, cx| s.set_value("mona-new.example", window, cx));
                e.socials[1].update(cx, |s, cx| s.set_value("ftp://bad.example", window, cx));
                assert!(!e.save(cx));
                assert!(e.social_errors[1].is_some());
            });
            assert!(hub(cx).read(cx).store.outbox(Some(ACCOUNT)).unwrap().is_empty());

            // Valid bare website gets `https://`, and only changed fields are queued.
            editor.update(cx, |e, cx| {
                e.name.update(cx, |s, cx| s.set_value("Mona Edited", window, cx));
                e.socials[1].update(cx, |s, cx| s.set_value("https://blog.example", window, cx));
                assert!(e.save(cx));
            });
        })
        .unwrap();
    cx.run_until_parked();

    let (editing_open, outbox, profile) = window
        .update(cx, |_, _, cx| {
            let open = page.read(cx).editing.is_some();
            let outbox = hub(cx).read(cx).store.outbox(Some(ACCOUNT)).unwrap();
            let prof = hub(cx).read(cx).saved::<ProfileAnswer>(ACCOUNT, &wants::profile(LOGIN)).unwrap();
            (open, outbox, prof)
        })
        .unwrap();
    assert!(!editing_open);
    assert_eq!(outbox.len(), 1);
    let Action::Me { change: MeChange::Profile(edit) } = serde_json::from_str(&outbox[0].action).unwrap() else {
        panic!("expected MeChange::Profile");
    };
    assert_eq!(edit.name.as_deref(), Some("Mona Edited"));
    assert_eq!(edit.blog.as_deref(), Some("https://mona-new.example"));
    assert_eq!(edit.add_socials, vec!["https://blog.example"]);
    assert!(edit.remove_socials.is_empty());
    // Untouched fields were not sent.
    assert_eq!(edit.bio, None);
    assert_eq!(edit.company, None);
    assert_eq!(edit.location, None);

    let owner = profile.repository_owner.as_ref().unwrap();
    assert_eq!(owner.name.as_deref(), Some("Mona Edited"));
    assert_eq!(owner.website_url.as_deref(), Some("https://mona-new.example"));
}

#[gpui_kit::test]
fn cancel_closes_editor_without_sending(cx: &mut TestAppContext) {
    let _dir = start_world("repo,user", cx);
    let page_ref = Arc::new(Mutex::new(None::<Entity<ProfilePage>>));
    let holder = page_ref.clone();
    let window = cx.add_window(|window, cx| {
        let page = cx.new(|cx| ProfilePage::new(ACCOUNT, LOGIN.into(), ProfileTab::Overview, window, cx));
        *holder.lock().unwrap() = Some(page.clone());
        Root::new(page, window, cx)
    });
    cx.run_until_parked();
    let page = page_ref.lock().unwrap().clone().unwrap();

    window
        .update(cx, |_, window, cx| {
            page.update(cx, |p, cx| p.start_editing(window, cx));
            let editor = page.read(cx).editing.clone().expect("editor should open");
            assert!(!editor.read(cx).is_dirty(cx));
            editor.update(cx, |e, cx| {
                e.name.update(cx, |s, cx| s.set_value("Unsaved Name", window, cx));
                assert!(e.is_dirty(cx));
                e.cancel(cx);
            });
        })
        .unwrap();
    cx.run_until_parked();

    let (editing_open, outbox) = window
        .update(cx, |_, _, cx| (page.read(cx).editing.is_some(), hub(cx).read(cx).store.outbox(Some(ACCOUNT)).unwrap()))
        .unwrap();
    assert!(!editing_open);
    assert!(outbox.is_empty());
}

#[gpui_kit::test]
fn missing_user_scope_shows_permission_and_blocks_save(cx: &mut TestAppContext) {
    let _dir = start_world("repo,read:user", cx);
    let dispatched: Arc<Mutex<Vec<SignInAgain>>> = Arc::new(Mutex::new(vec![]));
    let seen = dispatched.clone();
    cx.update(|cx| {
        cx.on_action(move |ask: &SignInAgain, _| {
            seen.lock().unwrap().push(ask.clone());
        });
    });

    let page_ref = Arc::new(Mutex::new(None::<Entity<ProfilePage>>));
    let holder = page_ref.clone();
    let window = cx.add_window(|window, cx| {
        let page = cx.new(|cx| ProfilePage::new(ACCOUNT, LOGIN.into(), ProfileTab::Overview, window, cx));
        *holder.lock().unwrap() = Some(page.clone());
        Root::new(page, window, cx)
    });
    cx.run_until_parked();
    let page = page_ref.lock().unwrap().clone().unwrap();

    // `None` for a moment whenever a request holds the session.
    crate::code::testing::until(cx, "the missing permission", |cx| {
        cx.update(|cx| hub(cx).read(cx).engine.has_scope(ACCOUNT, SCOPE) == Some(false))
    });
    window
        .update(cx, |_, window, cx| {
            page.update(cx, |p, cx| p.start_editing(window, cx));
            let editor = page.read(cx).editing.clone().expect("editor should open");
            assert!(!editor.update(cx, |e, cx| e.save(cx)));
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
fn refused_profile_edit_restores_typed_words_in_fields(cx: &mut TestAppContext) {
    let _dir = start_world("repo,user", cx);
    cx.update(|cx| {
        let store = &hub(cx).read(cx).store;
        let failed =
            ProfileEdit { name: Some("refuse me".into()), bio: Some("Draft bio".into()), ..Default::default() };
        let action = Action::Me { change: MeChange::Profile(failed) };
        let id = store.queue(ACCOUNT, &serde_json::to_string(&action).unwrap()).unwrap();
        store.fail(ACCOUNT, id, "Profile could not be updated.").unwrap();
    });

    let page_ref = Arc::new(Mutex::new(None::<Entity<ProfilePage>>));
    let holder = page_ref.clone();
    let window = cx.add_window(|window, cx| {
        let page = cx.new(|cx| ProfilePage::new(ACCOUNT, LOGIN.into(), ProfileTab::Overview, window, cx));
        *holder.lock().unwrap() = Some(page.clone());
        Root::new(page, window, cx)
    });
    cx.run_until_parked();
    let page = page_ref.lock().unwrap().clone().unwrap();

    window
        .update(cx, |_, window, cx| {
            page.update(cx, |p, cx| p.start_editing(window, cx));
            let editor = page.read(cx).editing.clone().expect("editor should open");
            let e = editor.read(cx);
            assert_eq!(e.name.read(cx).value().as_ref(), "refuse me");
            assert_eq!(e.bio.read(cx).value().as_ref(), "Draft bio");
            assert_eq!(e.company.read(cx).value().as_ref(), "@acme");
            assert!(e.refusal.as_deref().is_some_and(|r| r.contains("Profile could not be updated")));
        })
        .unwrap();
}
