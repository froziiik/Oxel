//! Tests of when a card is asked for, when it shows and where.

use core::prelude::v1::test;

use testkit::FakeGitHub;

use super::*;
use crate::code::testing::{self, until};

/// `ada` at the top left, `priya-ops` further right, and a layer with the card, as in the workspace.
struct Names;

fn name(login: &str, left: f32) -> Div {
    let name = div().absolute().left(px(left)).top(px(40.)).w(px(60.)).h(px(20.));
    pointed(name, 1, Subject::Person { login: login.into() })
}

impl Render for Names {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(name("ada", 40.)).child(name("Priya-Ops", 500.)).child(cards(cx))
    }
}

const ADA: Point<Pixels> = point(px(50.), px(50.));
const PRIYA: Point<Pixels> = point(px(510.), px(50.));
const AWAY: Point<Pixels> = point(px(600.), px(600.));

fn open<'a>(github: Option<&FakeGitHub>, cx: &'a mut TestAppContext) -> &'a mut VisualTestContext {
    if let Some(github) = github {
        until(cx, "the first contact", |_| !github.requests().is_empty());
        github.clear_requests();
    }
    let (_, cx) = cx.add_window_view(|_, _| Names);
    draw(cx);
    cx
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn go(to: Point<Pixels>, cx: &mut VisualTestContext) {
    draw(cx);
    cx.simulate_mouse_move(to, None, Modifiers::none());
}

fn wait(ms: u64, cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_millis(ms));
    draw(cx);
}

/// Who the card on the screen is about.
fn shown(cx: &mut VisualTestContext) -> Option<String> {
    draw(cx);
    cx.update(|_, cx| {
        let cards = cards(cx);
        let cards = cards.read(cx);
        let (_, card) = cards.known(cx)?;
        assert!(cards.drawn.get().size.height > px(0.), "a card that is known is drawn");
        match card {
            Card::Person(person) => Some(person.login),
            other => panic!("{other:?}"),
        }
    })
}

fn until_shown(login: &str, cx: &mut VisualTestContext) {
    for _ in 0..300 {
        if shown(cx).as_deref() == Some(login) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the card of {login} didn't show");
}

fn asked(github: &FakeGitHub) -> usize {
    std::thread::sleep(Duration::from_millis(60));
    github.requests().iter().filter(|r| r.body.contains("query Card")).count()
}

#[gpui_kit::test]
fn a_card_comes_after_a_rest_and_is_asked_for_once(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let github = testing::demo(dir.path(), cx);
    let cx = open(Some(&github), cx);
    go(ADA, cx);
    wait(400, cx);
    assert_eq!(asked(&github), 0, "not before half a second");
    // Further on the same name: the rest begins again.
    go(ADA + point(px(20.), px(0.)), cx);
    wait(400, cx);
    assert_eq!(asked(&github), 0);
    // A hand that shakes a little rests.
    go(ADA + point(px(21.), px(1.)), cx);
    wait(150, cx);
    until_shown("ada", cx);
    assert_eq!(asked(&github), 1);
    for _ in 0..3 {
        go(AWAY, cx);
        wait(300, cx);
        assert_eq!(shown(cx), None);
        go(ADA, cx);
        wait(550, cx);
        assert_eq!(shown(cx).as_deref(), Some("ada"), "from the cache at once");
    }
    assert_eq!(asked(&github), 1);
}

#[gpui_kit::test]
fn passing_by_and_scrolling_ask_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let github = testing::demo(dir.path(), cx);
    let cx = open(Some(&github), cx);
    go(ADA, cx);
    wait(300, cx);
    go(AWAY, cx);
    wait(1_000, cx);
    // The page moves under a pointer that stays.
    go(ADA, cx);
    for _ in 0..4 {
        wait(300, cx);
        cx.simulate_event(ScrollEvent { position: ADA, ..Default::default() });
    }
    wait(1_000, cx);
    // Selecting text.
    draw(cx);
    cx.simulate_mouse_move(ADA + point(px(9.), px(0.)), MouseButton::Left, Modifiers::none());
    wait(1_000, cx);
    // Pressing the button before the rest is over.
    go(ADA, cx);
    wait(300, cx);
    cx.simulate_mouse_down(ADA, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(ADA, MouseButton::Left, Modifiers::none());
    wait(1_000, cx);
    assert_eq!(asked(&github), 0);
    assert_eq!(shown(cx), None);
}

#[gpui_kit::test]
fn a_card_closes_on_esc_scrolling_and_when_the_pointer_leaves(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let github = testing::demo(dir.path(), cx);
    let cx = open(Some(&github), cx);
    let again = |cx: &mut VisualTestContext| {
        go(AWAY, cx);
        go(ADA, cx);
        wait(550, cx);
        until_shown("ada", cx);
    };
    again(cx);
    cx.simulate_keystrokes("escape");
    assert_eq!(shown(cx), None);
    again(cx);
    cx.simulate_event(ScrollEvent { position: ADA, ..Default::default() });
    assert_eq!(shown(cx), None);
    again(cx);
    // Into the card, slowly, and out of it.
    let card = cx.update(|_, cx| cards(cx).read(cx).drawn.get());
    go(point(px(50.), px(63.)), cx);
    wait(100, cx);
    go(card.center(), cx);
    wait(2_000, cx);
    assert_eq!(shown(cx).as_deref(), Some("ada"));
    go(AWAY, cx);
    wait(100, cx);
    assert_eq!(shown(cx).as_deref(), Some("ada"));
    wait(150, cx);
    assert_eq!(shown(cx), None);
    // Another name takes over.
    again(cx);
    go(PRIYA, cx);
    wait(550, cx);
    until_shown("priya-ops", cx);
}

#[gpui_kit::test]
fn offline_shows_only_what_is_known(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    // Never online: an answer from before would say that GitHub is back.
    let store = std::sync::Arc::new(store::Store::open(&dir.path().join("oxel.db")).unwrap());
    let mona = github::models::User { id: 1, login: "mona-dev".into(), ..Default::default() };
    store.save_account(&mona).unwrap();
    let ada = r#"{"repositoryOwner": {"__typename": "User", "login": "ada", "avatarUrl": ""}}"#;
    store.save_page(1, &card(&Subject::Person { login: "ada".into() }).key(), ada, None, None).unwrap();
    testing::start(store, dir.path(), cx);
    let cx = open(None, cx);
    until(cx, "offline", |cx| cx.update(|cx| hub(cx).read(cx).engine.status(1).health == Health::Offline));
    go(ADA, cx);
    wait(550, cx);
    assert_eq!(shown(cx).as_deref(), Some("ada"));
    go(PRIYA, cx);
    wait(550, cx);
    assert_eq!(shown(cx), None);
    let known = cx.update(|_, cx| cards(cx).read(cx).asked.len());
    assert_eq!(known, 0, "nothing was asked, so it can be once GitHub is back");
}

#[test]
fn a_card_never_covers_what_it_is_about() {
    let window = size(px(800.), px(600.));
    for left in [0., 300., 790.] {
        for top in [0., 100., 290., 400., 580.] {
            for height in [16., 60.] {
                let place = Bounds::new(point(px(left), px(top)), size(px(80.), px(height)));
                let spot = spot(place, window);
                assert!(spot.left >= px(0.) && spot.left + px(WIDTH) <= window.width, "{place:?} {spot:?}");
                let (from, to) = match spot.below {
                    true => (place.bottom() + px(GAP), place.bottom() + px(GAP) + spot.room),
                    false => (place.top() - px(GAP) - spot.room, place.top() - px(GAP)),
                };
                assert!(from >= place.bottom() || to <= place.top(), "{place:?} {spot:?}");
                assert!(from >= px(0.) && to <= window.height, "{place:?} {spot:?}");
                assert!(spot.room >= px(200.), "{place:?} {spot:?}");
            }
        }
    }
}

#[test]
fn links_of_strangers_count_only_on_github() {
    let thread = |number| Some(Subject::Thread { repo: "acme/rocket".into(), number });
    for (url, subject) in [
        ("https://github.com/acme/rocket/pull/42/files", thread(42)),
        ("https://github.com/acme/rocket/issues/38#issuecomment-9", thread(38)),
        ("https://github.com/ada", Some(Subject::Person { login: "ada".into() })),
        ("https://github.com/acme/rocket", Some(Subject::Repo { repo: "acme/rocket".into() })),
        (
            "https://github.com/acme/rocket/commit/0123456789012345678901234567890123456789",
            Some(Subject::Commit {
                repo: "acme/rocket".into(),
                rev: "0123456789012345678901234567890123456789".into(),
            }),
        ),
        (
            "https://github.com/acme/rocket/milestone/3",
            Some(Subject::Milestone { repo: "acme/rocket".into(), number: 3 }),
        ),
        ("https://github.com/orgs/acme/teams/core", Some(Subject::Team { org: "acme".into(), slug: "core".into() })),
        (
            "https://github.com/acme/rocket/labels/good%20first%20issue",
            Some(Subject::Label { repo: "acme/rocket".into(), name: "good first issue".into() }),
        ),
        ("https://github.com.example.org/acme/rocket", None),
        ("https://github.community/acme/rocket", None),
        ("https://example.org/github.com/acme/rocket", None),
        ("https://github.com@example.org/acme/rocket", None),
        ("https://github.com/settings/profile", None),
        ("https://github.com/orgs//teams/x", None),
        ("#place", None),
        ("mailto:ada@example.org", None),
    ] {
        assert_eq!(of_link(url), subject, "{url}");
    }
}

/// A line of text with a link that starts in its middle and goes on below.
struct Wrapped(Vec<render::html::Block>);

impl Render for Wrapped {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let folds = Default::default();
        let mut draw = crate::content::Draw::new(1, 7, &folds, Rc::new(|_, _, _| ()), 300.);
        let text = draw.blocks(&self.0, false, Some(window), cx);
        div().size_full().child(div().w(px(300.)).line_height(px(20.)).children(text)).child(cards(cx))
    }
}

#[gpui_kit::test]
fn text_beside_a_wrapped_link_is_not_the_link(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let _github = testing::demo(dir.path(), cx);
    let blocks = render::html::parse(
        "<p>Words before it <a href=\"https://github.com/acme/rocket/issues/42\">a link with so many words that \
         it goes on for more than one line of this text</a></p>",
    );
    let (_, cx) = cx.add_window_view(|_, _| Wrapped(blocks));
    let (beside, below) = (point(px(10.), px(10.)), point(px(12.), px(30.)));
    let resting = |cx: &mut VisualTestContext| cx.update(|_, cx| cards(cx).read(cx).resting.is_some());
    go(below, cx);
    assert!(resting(cx), "the second line is the link");
    go(beside, cx);
    assert!(!resting(cx), "the text before it isn't");
}

#[test]
fn card_settings_gate_each_subject_kind_independently() {
    let subjects = [
        Subject::Person { login: "ada".into() },
        Subject::Repo { repo: "acme/rocket".into() },
        Subject::Thread { repo: "acme/rocket".into(), number: 1 },
        Subject::Commit { repo: "acme/rocket".into(), rev: "abc".into() },
        Subject::Team { org: "acme".into(), slug: "core".into() },
        Subject::Label { repo: "acme/rocket".into(), name: "bug".into() },
        Subject::Milestone { repo: "acme/rocket".into(), number: 1 },
    ];
    let mut cfg = settings::Cards::default();
    assert!(subjects.iter().all(|s| allowed(s, &cfg)));

    cfg.people = false;
    assert!(!allowed(&subjects[0], &cfg));
    assert!(subjects[1..].iter().all(|s| allowed(s, &cfg)));

    cfg.people = true;
    cfg.enabled = false;
    assert!(subjects.iter().all(|s| !allowed(s, &cfg)));
}

#[gpui_kit::test]
fn disabled_hover_card_kind_skips_requests_and_closes_visible_card(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let github = testing::demo(dir.path(), cx);
    let cx = open(Some(&github), cx);

    cx.update(|_, cx| crate::hub(cx).clone().update(cx, |hub, cx| hub.set(&["cards", "people"], false, cx)));
    go(ADA, cx);
    wait(600, cx);
    assert_eq!(asked(&github), 0);
    assert_eq!(shown(cx), None);

    // Re-enabling shows the card; turning the master switch off closes it immediately.
    cx.update(|_, cx| crate::hub(cx).clone().update(cx, |hub, cx| hub.set(&["cards", "people"], true, cx)));
    go(AWAY, cx);
    go(ADA, cx);
    wait(550, cx);
    until_shown("ada", cx);
    cx.update(|_, cx| crate::hub(cx).clone().update(cx, |hub, cx| hub.set(&["cards", "enabled"], false, cx)));
    draw(cx);
    assert_eq!(shown(cx), None);
}

#[gpui_kit::test]
fn organization_hover_card_displays_from_pointed_route(cx: &mut TestAppContext) {
    struct OrgLink;
    impl Render for OrgLink {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let el = div().absolute().left(px(40.)).top(px(40.)).w(px(60.)).h(px(20.));
            div().size_full().child(pointed_route(el, 1, &Route::profile("acme"))).child(cards(cx))
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let github = testing::demo(dir.path(), cx);
    until(cx, "the first contact", |_| !github.requests().is_empty());
    let (_, cx) = cx.add_window_view(|_, _| OrgLink);
    draw(cx);

    go(point(px(50.), px(50.)), cx);
    wait(550, cx);
    until_shown("acme", cx);

    let is_org = cx.update(|_, cx| match cards(cx).read(cx).known(cx) {
        Some((_, Card::Person(person))) => person.organization,
        other => panic!("expected organization card, got {other:?}"),
    });
    assert!(is_org);
}

#[gpui_kit::test]
fn user_profile_organization_avatar_and_company_show_org_hover_cards(cx: &mut TestAppContext) {
    struct ProfileWithCards(Entity<crate::ProfilePage>);
    impl Render for ProfileWithCards {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone()).child(cards(cx))
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let github = testing::demo(dir.path(), cx);
    until(cx, "the first contact", |_| !github.requests().is_empty());
    let (_, cx) = cx.add_window_view(|window, cx| {
        let page = cx.new(|cx| crate::ProfilePage::new(1, "mona-dev".into(), ProfileTab::Overview, window, cx));
        ProfileWithCards(page)
    });

    // Wait for the profile to load and render both the `@acme` company link and the Organizations grid.
    for _ in 0..300 {
        draw(cx);
        if cx.debug_bounds("profile-org-0").is_some() && cx.debug_bounds("profile-company").is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let org_pos = cx.debug_bounds("profile-org-0").expect("organization avatar is drawn").center();
    let company_pos = cx.debug_bounds("profile-company").expect("company link is drawn").center();

    go(org_pos, cx);
    wait(550, cx);
    until_shown("acme", cx);

    go(AWAY, cx);
    wait(300, cx);
    assert_eq!(shown(cx), None);

    go(company_pos, cx);
    wait(550, cx);
    until_shown("acme", cx);
}
