//! What the palette sends for an issue or pull request, against the demo GitHub.

use core::prelude::v1::test;

use gpui_kit::*;
use testkit::FakeGitHub;

use super::{Tab, ThreadPage, offers::What};
use crate::{
    Page, PageAction,
    code::testing::{self, Opened},
};

const REPO: &str = "acme/rocket";

/// What changed something on GitHub: its method, path and body.
fn sent(github: &FakeGitHub) -> Vec<(String, String, String)> {
    let all = github.requests().into_iter();
    let changes = all.filter(|r| r.method != "GET" && (r.path != "/graphql" || r.body.contains("mutation")));
    changes.map(|r| (r.method, r.path, r.body)).collect()
}

fn open(number: u64, tab: Option<Tab>, needs: &'static str, cx: &mut TestAppContext) -> Opened<ThreadPage> {
    open_in(REPO, number, tab, needs, cx)
}

fn open_in(
    repo: &'static str,
    number: u64,
    tab: Option<Tab>,
    needs: &'static str,
    cx: &mut TestAppContext,
) -> Opened<ThreadPage> {
    let window = Opened::new(cx, move |window, cx| ThreadPage::new(1, repo.into(), number, tab, window, cx));
    testing::until(cx, needs, |cx| window.update(cx, |page, _, cx| ids(page, cx).contains(&needs)));
    window
}

fn ids(page: &ThreadPage, cx: &App) -> Vec<&'static str> {
    page.offers(cx).iter().map(|offer| offer.id).collect()
}

fn listed(window: &Opened<ThreadPage>, id: &str, cx: &mut TestAppContext) -> PageAction {
    window.update(cx, |page, _, cx| page.actions(cx).into_iter().find(|a| a.id == id).unwrap())
}

#[gpui_kit::test]
fn the_button_and_the_palette_send_the_same_once(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let mut both = vec![];
    for palette in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let github = testing::demo(dir.path(), cx);
        let window = open(38, None, "pin-issue", cx);
        let action = listed(&window, "pin-issue", cx);
        if palette {
            window.run(cx, &action);
        } else {
            let take = |page: &mut ThreadPage, window: &mut Window, cx: &mut Context<ThreadPage>| {
                let offer = page.offers(cx).into_iter().find(|offer| offer.id == "pin-issue").unwrap();
                page.take(offer.what, window, cx);
            };
            window.update(cx, take);
        }
        testing::until(cx, "the change", |_| !sent(&github).is_empty());
        std::thread::sleep(std::time::Duration::from_millis(300));
        cx.run_until_parked();
        both.push(sent(&github));
    }
    assert_eq!(both[0].len(), 1, "{:?}", both[0]);
    assert_eq!(both[0], both[1]);
}

#[gpui_kit::test]
fn what_has_changed_since_sends_nothing(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let github = testing::demo(dir.path(), cx);
    let window = open(38, None, "close", cx);
    testing::until(cx, "Close issue offer", |cx| {
        window.update(cx, |page, _, cx| page.offers(cx).iter().any(|o| o.id == "close" && o.name == "Close issue"))
    });
    let action = listed(&window, "close", cx);
    assert_eq!(action.name, "Close issue");
    let run = |cx: &mut TestAppContext| {
        window.run(cx, &action);
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(300));
        cx.run_until_parked();
    };
    // A comment was started, so closing would send it too.
    window.update(cx, |page, window, cx| page.composer.update(cx, |text, cx| text.set_value("Not yet", window, cx)));
    run(cx);
    assert_eq!(sent(&github), []);
    let names = window.update(cx, |page, _, cx| page.offers(cx).iter().map(|offer| offer.name).collect::<Vec<_>>());
    assert!(names.contains(&"Comment and close as not planned") && names.contains(&"Close with comment"), "{names:?}");
    window.update(cx, |page, window, cx| page.composer.update(cx, |text, cx| text.set_value("", window, cx)));
    run(cx);
    testing::until(cx, "the change", |_| !sent(&github).is_empty());
    let once = sent(&github);
    // It is closed now. The same again must not open it, nor close it twice.
    run(cx);
    assert_eq!(sent(&github), once);
    assert_eq!(once.len(), 1, "{once:?}");
}

#[gpui_kit::test]
fn merging_from_another_tab_only_opens_the_form(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let github = testing::demo(dir.path(), cx);
    let window = open(42, Some(Tab::Commits), "merge", cx);
    let action = listed(&window, "merge", cx);
    window.run(cx, &action);
    cx.run_until_parked();
    window.update(cx, |page, window, cx| {
        assert_eq!(page.tab, Tab::Conversation);
        let form = page.merge_form.as_ref().expect("the form");
        assert_eq!(form.title.read(cx).value(), "Combine the changes");
        assert_eq!(form.message.read(cx).value(), "Suggested by the repository");
        form.message.update(cx, |text, cx| text.set_value("Mine", window, cx));
        // Asking again keeps what was typed.
        page.take(What::Merge { bypass: false }, window, cx);
        assert_eq!(page.merge_form.as_ref().unwrap().message.read(cx).value(), "Mine");
        page.merge_form = None;
    });
    std::thread::sleep(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    assert_eq!(sent(&github), []);
}

#[gpui_kit::test]
fn merging_when_ready_asks(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let github = testing::demo(dir.path(), cx);
    let window = open_in("acme/website", 7, None, "ready", cx);
    let ready = listed(&window, "ready", cx);
    window.run(cx, &ready);
    testing::until(cx, "auto-merge", |cx| window.update(cx, |page, _, cx| ids(page, cx).contains(&"auto-merge")));
    testing::until(cx, "GitHub's answer", |_| !sent(&github).is_empty());
    github.clear_requests();
    let action = listed(&window, "auto-merge", cx);
    assert_eq!(action.name, "Merge when ready…");
    // Return right away, Esc, and OK after another way to merge was chosen.
    for (keys, method) in [("enter", None), ("escape", None), ("tab enter", Some("REBASE"))] {
        window.run(cx, &action);
        assert!(window.asks(cx));
        window.update(cx, |page, _, _| page.merge_method = method.map(str::to_string));
        window.keys(cx, keys);
        assert!(!window.asks(cx), "{keys}");
        std::thread::sleep(std::time::Duration::from_millis(200));
        cx.run_until_parked();
        assert_eq!(sent(&github), [], "{keys}");
    }
    window.update(cx, |page, _, _| page.merge_method = None);
    window.run(cx, &action);
    window.keys(cx, "tab enter");
    testing::until(cx, "the request", |_| !sent(&github).is_empty());
    std::thread::sleep(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    let sent = sent(&github);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].2.contains("AutoMerge"), "{sent:?}");
}

#[gpui_kit::test]
fn adding_to_merge_queue_asks(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let github = testing::demo(dir.path(), cx);
    let window = open_in("acme/website", 7, None, "ready", cx);
    let ready = listed(&window, "ready", cx);
    window.run(cx, &ready);
    testing::until(cx, "auto-merge", |cx| window.update(cx, |page, _, cx| ids(page, cx).contains(&"auto-merge")));
    let auto = listed(&window, "auto-merge", cx);
    window.run(cx, &auto);
    window.keys(cx, "tab enter");
    testing::until(cx, "merge queue offer", |cx| window.update(cx, |page, _, cx| ids(page, cx).contains(&"merge")));
    testing::until(cx, "auto-merge request", |_| !sent(&github).is_empty());
    github.clear_requests();
    let action = listed(&window, "merge", cx);
    assert_eq!(action.name, "Add to merge queue…");
    // Return right away (Cancel) and Esc send nothing.
    for keys in ["enter", "escape"] {
        window.run(cx, &action);
        assert!(window.asks(cx));
        window.keys(cx, keys);
        assert!(!window.asks(cx), "{keys}");
        std::thread::sleep(std::time::Duration::from_millis(200));
        cx.run_until_parked();
        assert_eq!(sent(&github), [], "{keys}");
    }
    window.run(cx, &action);
    assert!(window.asks(cx));
    window.keys(cx, "tab enter");
    testing::until(cx, "the request", |_| !sent(&github).is_empty());
    std::thread::sleep(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    let sent = sent(&github);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].2.contains("enqueuePullRequest"), "{sent:?}");
}

#[gpui_kit::test]
fn revert_opens_form_sends_once_and_opens_new_pull_request(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let github = testing::demo(dir.path(), cx);
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::<crate::Open>::new()));
    let opened_for_sub = opened.clone();
    cx.update(|cx| {
        let hub = crate::hub(cx).clone();
        cx.subscribe(&hub, move |_, event: &crate::Open, _| {
            opened_for_sub.borrow_mut().push(event.clone());
        })
        .detach();
    });
    let window = open(40, Some(Tab::Conversation), "revert", cx);
    let action = listed(&window, "revert", cx);
    window.run(cx, &action);
    cx.run_until_parked();
    window.update(cx, |page, _, cx| {
        let form = page.revert_form.as_ref().expect("revert form");
        assert_eq!(form.title.read(cx).value(), "Revert \"Tighten ignition timeout defaults\"");
        assert_eq!(form.body.read(cx).value(), "Reverts acme/rocket#40");
        assert!(!form.draft);
        page.revert_form.as_mut().unwrap().draft = true;
        page.submit_revert(cx);
    });
    testing::until(cx, "new revert pull request opened", |_| !opened.borrow().is_empty());
    let reverts: Vec<_> = sent(&github).into_iter().filter(|(_, _, body)| body.contains("revertPullRequest")).collect();
    assert_eq!(reverts.len(), 1, "{reverts:?}");
    let open_event = opened.borrow()[0].clone();
    assert_eq!(open_event.how, crate::How::Here);
    match open_event.place.route {
        crate::Route::Pull { repo, number, tab } => {
            assert_eq!(repo, REPO);
            assert_ne!(number, 40);
            assert_eq!(tab, Tab::Conversation);
        }
        other => panic!("expected Pull route, got {other:?}"),
    }
}

#[gpui_kit::test]
fn revert_refusal_shows_github_sentence(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let github = testing::demo(dir.path(), cx);
    let window = open(40, Some(Tab::Conversation), "revert", cx);
    github.refuse_next_change("Pull request could not be reverted due to conflicts");
    let action = listed(&window, "revert", cx);
    window.run(cx, &action);
    cx.run_until_parked();
    window.update(cx, |page, _, cx| page.submit_revert(cx));
    testing::until(cx, "revert refusal recorded", |cx| window.update(cx, |page, _, _| !page.model.refused.is_empty()));
    window.update(cx, |page, _, _| {
        let error = page.model.refused[0].error.as_deref().unwrap_or_default();
        assert!(error.contains("Pull request could not be reverted due to conflicts"), "{error}");
        assert!(!page.model.reverting);
    });
    let reverts: Vec<_> = sent(&github).into_iter().filter(|(_, _, body)| body.contains("revertPullRequest")).collect();
    assert_eq!(reverts.len(), 1, "{reverts:?}");
}

#[gpui_kit::test]
fn person_without_push_rights_does_not_see_revert(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let _github = testing::demo(dir.path(), cx);
    let window = open(40, Some(Tab::Conversation), "revert", cx);
    window.update(cx, |page, _, cx| {
        assert!(page.model.pull.is_some());
        let mut next =
            super::model::Model::load(&crate::hub(cx).read(cx).store, &page.subject, &page.me(cx), Some(&page.model));
        next.extra.viewer_permission = Some("READ".into());
        if let Some(templates) = &mut next.templates {
            templates.viewer_permission = Some("READ".into());
        }
        page.model = std::sync::Arc::new(next);
        assert!(!page.can_revert());
        assert!(!ids(page, cx).contains(&"revert"));
    });
}

#[gpui_kit::test]
fn merge_blockers_list_known_reasons_and_survive_missing_rulesets_permission(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let _github = testing::demo(dir.path(), cx);
    let window = open_in("acme/website", 7, Some(Tab::Conversation), "ready", cx);
    testing::until(cx, "blockers loaded with ruleset name", |cx| {
        window.update(cx, |page, _, _| {
            page.model
                .blockers
                .reasons
                .iter()
                .any(|r| matches!(r, super::blockers::Reason::Ruleset { name, .. } if name == "Merge queue"))
        })
    });
    window.update(cx, |page, _, _| {
        let reasons = &page.model.blockers.reasons;
        assert!(reasons.contains(&super::blockers::Reason::Draft), "{reasons:?}");
        assert!(reasons.contains(&super::blockers::Reason::MissingReviews { approved: 0, required: 1 }), "{reasons:?}");
        assert!(
            reasons.contains(&super::blockers::Reason::Ruleset { id: Some(110), name: "Merge queue".into() }),
            "{reasons:?}"
        );
    });

    // A missing permission on rulesets only costs the ruleset name line.
    let dir2 = tempfile::tempdir().unwrap();
    let github2 = testing::demo(dir2.path(), cx);
    // More than once, because the page may ask again after a refusal.
    for _ in 0..20 {
        let no = serde_json::json!({ "message": "Resource not accessible" });
        github2.fail_next("GET", "/repos/acme/website/rulesets", 403, &[], no);
    }
    let window2 = open_in("acme/website", 7, Some(Tab::Conversation), "ready", cx);
    testing::until(cx, "blockers loaded without rulesets", |cx| {
        window2.update(cx, |page, _, _| {
            page.model.blockers.reasons.contains(&super::blockers::Reason::MissingReviews { approved: 0, required: 1 })
        })
    });
    window2.update(cx, |page, _, _| {
        let reasons = &page.model.blockers.reasons;
        assert!(reasons.contains(&super::blockers::Reason::Draft), "{reasons:?}");
        assert!(
            !reasons.iter().any(|r| matches!(r, super::blockers::Reason::Ruleset { .. })),
            "ruleset name should be omitted when rulesets endpoint is refused: {reasons:?}"
        );
    });
}

#[gpui_kit::test]
fn rebase_branch_asks_sends_once_waits_for_head_change_and_hides_without_rights(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let github = testing::demo(dir.path(), cx);
    let window = open(42, Some(Tab::Conversation), "merge", cx);
    // Again before each click: an answer that arrives in between brings back what the demo says.
    let behind = |cx: &mut TestAppContext| {
        window.update(cx, |page, _, cx| {
            let mut next = super::model::Model::load(
                &crate::hub(cx).read(cx).store,
                &page.subject,
                &page.me(cx),
                Some(&page.model),
            );
            next.extra.pull_request.as_mut().unwrap().merge_state_status = "BEHIND".into();
            page.model = std::sync::Arc::new(next);
            assert!(ids(page, cx).contains(&"update-branch"));
            assert!(ids(page, cx).contains(&"rebase-branch"));
        });
    };
    behind(cx);
    let action = listed(&window, "rebase-branch", cx);
    github.clear_requests();
    for keys in ["enter", "escape"] {
        behind(cx);
        window.run(cx, &action);
        assert!(window.asks(cx));
        window.keys(cx, keys);
        assert!(!window.asks(cx), "{keys}");
        std::thread::sleep(std::time::Duration::from_millis(200));
        cx.run_until_parked();
        assert_eq!(sent(&github), [], "{keys}");
    }
    behind(cx);
    window.run(cx, &action);
    assert!(window.asks(cx));
    window.keys(cx, "tab enter");
    // Immediately after sending, rebase is not offered again for the same head.
    window.update(cx, |page, _, cx| {
        assert!(!ids(page, cx).contains(&"rebase-branch"));
    });
    testing::until(cx, "rebase mutation", |_| {
        sent(&github).iter().any(|(_, _, body)| body.contains("updatePullRequestBranch"))
    });
    let rebases: Vec<_> =
        sent(&github).into_iter().filter(|(_, _, body)| body.contains("updatePullRequestBranch")).collect();
    assert_eq!(rebases.len(), 1, "{rebases:?}");
    assert!(rebases[0].2.contains("REBASE"), "{rebases:?}");

    // Without push/update rights, neither update-branch nor rebase-branch is offered.
    window.update(cx, |page, _, cx| {
        let mut next =
            super::model::Model::load(&crate::hub(cx).read(cx).store, &page.subject, &page.me(cx), Some(&page.model));
        next.extra.viewer_permission = Some("READ".into());
        if let Some(templates) = &mut next.templates {
            templates.viewer_permission = Some("READ".into());
        }
        let pr = next.extra.pull_request.as_mut().unwrap();
        pr.merge_state_status = "BEHIND".into();
        pr.viewer_can_update = false;
        page.model = std::sync::Arc::new(next);
        assert!(!ids(page, cx).contains(&"update-branch"));
        assert!(!ids(page, cx).contains(&"rebase-branch"));
    });
}

#[gpui_kit::test]
fn maintainer_edits_visibility_follows_personal_fork_author_and_push_rights(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let _github = testing::demo(dir.path(), cx);
    let window = open(42, Some(Tab::Conversation), "merge", cx);
    window.update(cx, |page, _, cx| {
        // Same-repo PR: never shown.
        assert_eq!(page.maintainer_edits_visibility(), None);

        // Personal fork PR where viewer is the author: editable.
        let mut next =
            super::model::Model::load(&crate::hub(cx).read(cx).store, &page.subject, &page.me(cx), Some(&page.model));
        let pull = next.pull.as_mut().unwrap();
        let head_repo = pull.head.repo.as_mut().unwrap();
        head_repo.full_name = "ada/rocket".into();
        head_repo.owner.kind = "User".into();
        pull.maintainer_can_modify = true;
        pull.user = Some(github::models::User { id: 1, login: "mona".into(), ..Default::default() });
        page.model = std::sync::Arc::new(next);
        assert_eq!(page.maintainer_edits_visibility(), Some((true, true)));

        // Organization-owned fork PR: hidden even for the author.
        let mut next =
            super::model::Model::load(&crate::hub(cx).read(cx).store, &page.subject, &page.me(cx), Some(&page.model));
        let pull = next.pull.as_mut().unwrap();
        let head_repo = pull.head.repo.as_mut().unwrap();
        head_repo.full_name = "other-org/rocket".into();
        head_repo.owner.kind = "Organization".into();
        pull.maintainer_can_modify = true;
        pull.user = Some(github::models::User { id: 1, login: "mona".into(), ..Default::default() });
        page.model = std::sync::Arc::new(next);
        assert_eq!(page.maintainer_edits_visibility(), None);

        // Personal fork PR where viewer is not author, but can push: read-only.
        let mut next =
            super::model::Model::load(&crate::hub(cx).read(cx).store, &page.subject, &page.me(cx), Some(&page.model));
        let pull = next.pull.as_mut().unwrap();
        let head_repo = pull.head.repo.as_mut().unwrap();
        head_repo.full_name = "ada/rocket".into();
        head_repo.owner.kind = "User".into();
        pull.maintainer_can_modify = true;
        pull.user = Some(github::models::User { id: 99, login: "ada".into(), ..Default::default() });
        next.extra.pull_request.as_mut().unwrap().viewer_did_author = false;
        page.model = std::sync::Arc::new(next);
        assert_eq!(page.maintainer_edits_visibility(), Some((true, false)));

        // Personal fork PR where viewer is neither author nor able to push: hidden.
        let mut next =
            super::model::Model::load(&crate::hub(cx).read(cx).store, &page.subject, &page.me(cx), Some(&page.model));
        let pull = next.pull.as_mut().unwrap();
        let head_repo = pull.head.repo.as_mut().unwrap();
        head_repo.full_name = "ada/rocket".into();
        head_repo.owner.kind = "User".into();
        pull.user = Some(github::models::User { id: 99, login: "ada".into(), ..Default::default() });
        next.extra.viewer_permission = Some("READ".into());
        if let Some(templates) = &mut next.templates {
            templates.viewer_permission = Some("READ".into());
        }
        next.extra.pull_request.as_mut().unwrap().viewer_did_author = false;
        page.model = std::sync::Arc::new(next);
        assert_eq!(page.maintainer_edits_visibility(), None);
    });
}

#[gpui_kit::test]
fn archive_offers_single_stateful_entry_closes_hides_comment_and_respects_triage(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let github = testing::demo(dir.path(), cx);
    let window = open(42, Some(Tab::Conversation), "archive-pull", cx);
    window.update(cx, |page, _, cx| {
        assert!(ids(page, cx).contains(&"archive-pull"));
        assert!(!ids(page, cx).contains(&"unarchive-pull"));
        assert!(ids(page, cx).contains(&"write-comment"));
    });
    let archive = listed(&window, "archive-pull", cx);
    github.clear_requests();
    for keys in ["enter", "escape"] {
        window.run(cx, &archive);
        assert!(window.asks(cx));
        window.keys(cx, keys);
        assert!(!window.asks(cx), "{keys}");
        std::thread::sleep(std::time::Duration::from_millis(200));
        cx.run_until_parked();
        assert_eq!(sent(&github), [], "{keys}");
    }
    window.run(cx, &archive);
    assert!(window.asks(cx));
    window.keys(cx, "tab enter");
    testing::until(cx, "archive mutation and state update", |cx| {
        sent(&github).iter().any(|(_, _, body)| body.contains("archivePullRequest"))
            && window.update(cx, |page, _, cx| ids(page, cx).contains(&"unarchive-pull"))
    });
    let archives: Vec<_> =
        sent(&github).into_iter().filter(|(_, _, body)| body.contains("archivePullRequest")).collect();
    assert_eq!(archives.len(), 1, "{archives:?}");
    window.update(cx, |page, _, cx| {
        assert!(page.is_archived());
        assert_eq!(page.model.state(), store::ItemState::Closed);
        assert!(!ids(page, cx).contains(&"archive-pull"));
        assert!(ids(page, cx).contains(&"unarchive-pull"));
        assert!(!ids(page, cx).contains(&"write-comment"));
    });

    // Triage permission still sees unarchive; READ permission sees neither; unloaded PullExtra sees neither.
    window.update(cx, |page, _, cx| {
        let mut next =
            super::model::Model::load(&crate::hub(cx).read(cx).store, &page.subject, &page.me(cx), Some(&page.model));
        next.extra.viewer_permission = Some("TRIAGE".into());
        if let Some(templates) = &mut next.templates {
            templates.viewer_permission = Some("TRIAGE".into());
        }
        page.model = std::sync::Arc::new(next);
        assert!(ids(page, cx).contains(&"unarchive-pull"));

        let mut next =
            super::model::Model::load(&crate::hub(cx).read(cx).store, &page.subject, &page.me(cx), Some(&page.model));
        next.extra.viewer_permission = Some("READ".into());
        if let Some(templates) = &mut next.templates {
            templates.viewer_permission = Some("READ".into());
        }
        page.model = std::sync::Arc::new(next);
        assert!(!ids(page, cx).contains(&"archive-pull"));
        assert!(!ids(page, cx).contains(&"unarchive-pull"));

        let mut next =
            super::model::Model::load(&crate::hub(cx).read(cx).store, &page.subject, &page.me(cx), Some(&page.model));
        next.extra.pull_request = None;
        page.model = std::sync::Arc::new(next);
        assert!(!ids(page, cx).contains(&"archive-pull"));
        assert!(!ids(page, cx).contains(&"unarchive-pull"));
    });
}

#[gpui_kit::test]
fn archived_pull_request_blocks_reactions_and_review_replies(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let github = testing::demo(dir.path(), cx);
    let window = open(42, Some(Tab::Conversation), "archive-pull", cx);
    github.clear_requests();
    window.update(cx, |page, window, cx| {
        let mut next =
            super::model::Model::load(&crate::hub(cx).read(cx).store, &page.subject, &page.me(cx), Some(&page.model));
        next.extra.pull_request.as_mut().unwrap().is_archived = true;
        page.model = std::sync::Arc::new(next);
        assert!(page.is_archived());
        assert!(!ids(page, cx).contains(&"write-comment"));
        // Reactions and review thread replies do nothing while archived.
        page.react(sync::Remark::Description, "+1", cx);
        page.write(super::Target::Reply(900), "", window, cx);
        assert!(page.writing.is_none());
    });
    std::thread::sleep(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(sent(&github), []);
}

#[gpui_kit::test]
fn stack_box_merge_count_draft_below_and_permissions(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let _github = testing::demo(dir.path(), cx);
    // PR #53 is the top of the 3-PR demo stack (#51 -> #52 -> #53).
    let window = open(53, Some(Tab::Conversation), "merge", cx);
    testing::until(cx, "stack loaded on #53", |cx| window.update(cx, |page, _, _| page.stack().is_some()));
    window.update(cx, |page, _, cx| {
        assert!(page.rows.contains(&super::Row::Stack));
        let plan = page.stack_merge_plan().expect("stack merge plan");
        assert_eq!(plan.open_up_to_here, vec![51, 52, 53]);
        assert_eq!(plan.below, vec![51, 52]);
        assert_eq!(plan.blocked_below, None);
        assert!(ids(page, cx).contains(&"merge"));

        // If #52 below is a draft, the merge button is not offered and #52 is named.
        let mut next =
            super::model::Model::load(&crate::hub(cx).read(cx).store, &page.subject, &page.me(cx), Some(&page.model));
        let stack = next.extra.pull_request.as_mut().unwrap().stack.as_mut().unwrap();
        for entry in stack.entries.nodes.iter_mut().flatten() {
            if let Some(pr) = &mut entry.pull_request
                && pr.number == 52
            {
                pr.is_draft = true;
            }
        }
        page.model = std::sync::Arc::new(next);
        let plan = page.stack_merge_plan().expect("stack merge plan with draft below");
        assert!(plan.blocked_below.as_deref().is_some_and(|s| s.contains("#52") && s.contains("draft")));
        assert!(!ids(page, cx).contains(&"merge"));
    });

    // PR #54 is unstacked and based on #53's head branch: offers "Stack on #53" only with push rights.
    let window54 = open(54, Some(Tab::Conversation), "merge", cx);
    testing::until(cx, "stack_on_target loaded on #54", |cx| {
        window54.update(cx, |page, _, _| page.stack_on_target() == Some((53, Some(1))))
    });
    window54.update(cx, |page, _, cx| {
        let mut next =
            super::model::Model::load(&crate::hub(cx).read(cx).store, &page.subject, &page.me(cx), Some(&page.model));
        next.extra.viewer_permission = Some("READ".into());
        if let Some(templates) = &mut next.templates {
            templates.viewer_permission = Some("READ".into());
        }
        page.model = std::sync::Arc::new(next);
        assert_eq!(page.stack_on_target(), None);
    });
}

#[gpui_kit::test]
fn default_branch_pr_asks_for_neither_parent_nor_candidates(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let github = testing::demo(dir.path(), cx);
    // PR #42 is based on `main` (the default branch) and is not in a stack.
    let window = open(42, Some(Tab::Conversation), "merge", cx);
    testing::until(cx, "templates loaded", |cx| window.update(cx, |page, _, _| page.model.templates.is_some()));
    std::thread::sleep(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    let pull_list_queries: Vec<_> =
        github.requests().into_iter().filter(|r| r.method == "GET" && r.path == "/repos/acme/rocket/pulls").collect();
    assert!(pull_list_queries.is_empty(), "default-branch PR should not query pulls list: {pull_list_queries:?}");
}

#[gpui_kit::test]
fn closed_stack_and_open_merge_form_blocked_below_and_queue_leave(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let github = testing::demo(dir.path(), cx);

    // Closed stack does not count as the parent's stack on #54.
    let window54 = open(54, Some(Tab::Conversation), "merge", cx);
    testing::until(cx, "stack_on_target loaded on #54", |cx| {
        window54.update(cx, |page, _, _| page.stack_on_target() == Some((53, Some(1))))
    });
    window54.update(cx, |page, _, cx| {
        let mut next =
            super::model::Model::load(&crate::hub(cx).read(cx).store, &page.subject, &page.me(cx), Some(&page.model));
        if let Some(stacks) = &mut next.parent_stacks {
            for s in stacks.iter_mut() {
                s.open = false;
            }
        }
        page.model = std::sync::Arc::new(next);
        assert_eq!(page.stack_on_target(), Some((53, None)));
    });

    // An open merge form cannot send once a PR below becomes a draft.
    let window53 = open(53, Some(Tab::Conversation), "merge", cx);
    testing::until(cx, "stack loaded on #53", |cx| window53.update(cx, |page, _, _| page.stack().is_some()));
    github.clear_requests();
    window53.update(cx, |page, window, cx| {
        page.open_merge_form(false, window, cx);
        assert!(page.merge_form.is_some());
        let mut next =
            super::model::Model::load(&crate::hub(cx).read(cx).store, &page.subject, &page.me(cx), Some(&page.model));
        let stack = next.extra.pull_request.as_mut().unwrap().stack.as_mut().unwrap();
        for entry in stack.entries.nodes.iter_mut().flatten() {
            if let Some(pr) = &mut entry.pull_request
                && pr.number == 52
            {
                pr.is_draft = true;
            }
        }
        page.model = std::sync::Arc::new(next);
        page.merge(cx);
        assert!(page.merge_form.is_some(), "blocked merge form must not submit");
    });
    std::thread::sleep(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(sent(&github), []);

    // After enqueued clears the track and the PR leaves the merge queue, the merge button is back.
    window53.update(cx, |page, _, cx| {
        let mut next =
            super::model::Model::load(&crate::hub(cx).read(cx).store, &page.subject, &page.me(cx), Some(&page.model));
        next.merge_track = None;
        next.extra.pull_request.as_mut().unwrap().is_in_merge_queue = false;
        page.model = std::sync::Arc::new(next);
        assert!(ids(page, cx).contains(&"merge"));
    });
}

#[gpui_kit::test]
fn the_conflict_control_requires_push_access_in_the_same_repository(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let _github = testing::demo(dir.path(), cx);
    let window = open(42, Some(Tab::Conversation), "merge", cx);
    window.update(cx, |page, _, cx| {
        for permission in ["READ", "WRITE"] {
            let mut next = super::model::Model::load(
                &crate::hub(cx).read(cx).store,
                &page.subject,
                &page.me(cx),
                Some(&page.model),
            );
            next.extra.viewer_permission = Some(permission.into());
            if let Some(templates) = &mut next.templates {
                templates.viewer_permission = Some(permission.into());
            }
            next.extra.pull_request.as_mut().unwrap().mergeable = "CONFLICTING".into();
            page.model = std::sync::Arc::new(next);
            assert_eq!(page.resolve_control(cx).is_some(), permission == "WRITE");
        }
    });
}
