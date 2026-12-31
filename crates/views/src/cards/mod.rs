//! The cards that explain what the pointer rests on: a person, a repository, a thread, a commit and so on.
//!
//! A page says `cards::pointed(element, account, subject)`, links in text do it by themselves. This file decides when
//! something is asked, and when and where the card shows. `draw.rs` draws it.

mod draw;

#[cfg(test)]
mod checks;

use std::{cell::Cell, collections::HashMap, rc::Rc, time::Duration};

use github::cards::{Card, CardAnswer};
use gpui_kit::{prelude::*, *};
use store::{Change, OutboxEntry, OutboxState};
use sync::{Action, Health, Priority, cards::card};

pub(crate) use sync::cards::Subject;

use crate::{
    hub::{Open, hub},
    route::{ProfileTab, Route},
};

/// How long the pointer has to rest.
const REST: Duration = Duration::from_millis(500);
/// Time to get from the link into its card.
const LEAVE: Duration = Duration::from_millis(200);
/// A hand is never quite still.
const STILL: f32 = 4.;
/// In seconds. Within this time nothing is asked twice, however often the pointer comes back.
const FRESH: u64 = 10 * 60;
const WIDTH: f32 = 340.;
/// Between the card and what it is about.
const GAP: f32 = 6.;
/// Between the card and the edge of the window.
const MARGIN: f32 = 8.;
/// Below is better if there is this much room.
const ENOUGH: f32 = 260.;

/// Something that the pointer is on.
#[derive(Debug, Clone, PartialEq)]
struct At {
    window: WindowId,
    account: u64,
    subject: Subject,
    place: Bounds<Pixels>,
}

struct Resting {
    at: At,
    from: Point<Pixels>,
    _timer: Task<()>,
}

/// One for the whole app, drawn over every window.
pub struct Cards {
    resting: Option<Resting>,
    /// What the card is about. Nothing is drawn as long as nothing is known about it.
    shown: Option<At>,
    leaving: Option<Task<()>>,
    /// When something was asked, by account and key. Also what GitHub refused or doesn't have.
    asked: HashMap<(u64, String), std::time::Instant>,
    /// Where the card was drawn.
    drawn: Rc<Cell<Bounds<Pixels>>>,
    /// What GitHub refused about `shown`. Kept, because reading it takes the database.
    refused: Vec<(OutboxEntry, String)>,
    _watching: [Subscription; 4],
}

struct Shared(Entity<Cards>);

impl Global for Shared {}

/// The layer with the card. The workspace draws it last.
pub fn cards(cx: &mut App) -> Entity<Cards> {
    if !cx.has_global::<Shared>() {
        let cards = cx.new(Cards::new);
        cx.set_global(Shared(cards));
    }
    cx.global::<Shared>().0.clone()
}

/// Shows a card about `subject` when the pointer rests on `el`.
pub(crate) fn pointed<E: ParentElement>(el: E, account: u64, subject: Subject) -> E {
    el.child(
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                        // What is scrolled half out of sight counts only as far as it shows.
                        let place = hitbox.bounds.intersect(&hitbox.content_mask.bounds);
                        over(account, subject.clone(), place, event, window, cx);
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

/// Shows a card about `route` when the pointer rests on `el`, if that route has a card.
pub fn pointed_route<E: ParentElement>(el: E, account: u64, route: &Route) -> E {
    match of(route) {
        Some(subject) => pointed(el, account, subject),
        None => el,
    }
}

/// The pointer moved on something that has a card.
pub(crate) fn over(
    account: u64,
    subject: Subject,
    place: Bounds<Pixels>,
    event: &MouseMoveEvent,
    window: &Window,
    cx: &mut App,
) {
    // Text is being selected, or something dragged.
    if event.pressed_button.is_some() {
        return;
    }
    let at = At { window: window.window_handle().window_id(), account, subject, place };
    cards(cx).update(cx, |cards, cx| cards.over(at, event.position, cx));
}

/// What a link in text is about. Strangers write these: only addresses on github.com count, and only their parts are used.
pub(crate) fn of_link(url: &str) -> Option<Subject> {
    if let Some(route) = Route::from_url(url).as_ref().and_then(of) {
        return Some(route);
    }
    let path = url.strip_prefix("https://github.com/")?.split(['?', '#']).next()?;
    let parts: Vec<_> = path.trim_end_matches('/').split('/').collect();
    if parts.contains(&"") {
        return None;
    }
    match parts[..] {
        ["orgs", org, "teams", slug] => Some(Subject::Team { org: org.into(), slug: slug.into() }),
        [owner, repo, "labels", name] => {
            Some(Subject::Label { repo: format!("{owner}/{repo}"), name: crate::route::decode_name(name) })
        }
        _ => None,
    }
}

/// What a place is about, if there is a card for it.
pub(crate) fn of(route: &Route) -> Option<Subject> {
    Some(match route {
        Route::Comment { on, .. } => return of(on),
        Route::Team { org, slug, .. } => Subject::Team { org: org.clone(), slug: slug.clone() },
        Route::Profile { login, tab: ProfileTab::Overview } if crate::bits::has_profile(login) => {
            Subject::Person { login: login.clone() }
        }
        Route::Repo(repo) => Subject::Repo { repo: repo.clone() },
        Route::Pull { repo, number, .. } | Route::Issue { repo, number } => {
            Subject::Thread { repo: repo.clone(), number: *number }
        }
        Route::Commit { repo, sha } => Subject::Commit { repo: repo.clone(), rev: sha.clone() },
        Route::Milestone { repo, number } => Subject::Milestone { repo: repo.clone(), number: *number },
        _ => return None,
    })
}

/// Whether user settings allow showing a hover card for `subject`.
pub(crate) fn allowed(subject: &Subject, cards: &settings::Cards) -> bool {
    cards.enabled
        && match subject {
            Subject::Person { .. } => cards.people,
            Subject::Repo { .. } => cards.repositories,
            Subject::Thread { .. } => cards.issues_and_pulls,
            Subject::Commit { .. } => cards.commits,
            Subject::Team { .. } => cards.teams,
            Subject::Label { .. } => cards.labels,
            Subject::Milestone { .. } => cards.milestones,
        }
}

impl Cards {
    fn new(cx: &mut Context<Self>) -> Self {
        let hub = hub(cx).clone();
        let me = cx.weak_entity();
        let watching = [
            cx.subscribe(&hub, |this, _, change: &Change, cx| {
                if matches!(change, Change::Outbox(_))
                    && let Some(at) = &this.shown
                {
                    this.refused = refused(at, cx);
                }
                if this.shown.is_some() && matches!(change, Change::Page(..) | Change::Outbox(_) | Change::Image(_)) {
                    cx.notify();
                }
            }),
            cx.subscribe(&hub, |this, _, _: &Open, cx| this.close(cx)),
            cx.subscribe(&hub, |this, hub, _: &crate::SettingsChanged, cx| {
                let cfg = &hub.read(cx).settings.cards;
                if this.resting.as_ref().is_some_and(|r| !allowed(&r.at.subject, cfg)) {
                    this.resting = None;
                }
                if this.shown.as_ref().is_some_and(|at| !allowed(&at.subject, cfg)) {
                    this.close(cx);
                }
            }),
            // Before the page's own keys: Esc closes the card and nothing else.
            cx.intercept_keystrokes(move |event, window, cx| {
                let id = window.window_handle().window_id();
                let closed = me.update(cx, |this, cx| {
                    let visible = this.known(cx).is_some_and(|(at, _)| at.window == id);
                    this.close(cx);
                    visible
                });
                if closed.unwrap_or(false) && event.keystroke.key == "escape" {
                    cx.stop_propagation();
                }
            }),
        ];
        Self {
            resting: None,
            shown: None,
            leaving: None,
            asked: HashMap::new(),
            drawn: Rc::default(),
            refused: vec![],
            _watching: watching,
        }
    }

    fn over(&mut self, at: At, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        if !allowed(&at.subject, &hub(cx).read(cx).settings.cards) {
            return;
        }
        if self.shown.as_ref() == Some(&at) {
            return;
        }
        if let Some(resting) = &self.resting
            && resting.at == at
            && (pointer - resting.from).magnitude() <= f64::from(STILL)
        {
            return;
        }
        let timer = cx.background_executor().timer(REST);
        let rested = at.clone();
        let timer = cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| this.show(rested, cx));
        });
        self.resting = Some(Resting { at, from: pointer, _timer: timer });
    }

    fn show(&mut self, at: At, cx: &mut Context<Self>) {
        self.ask(&at, cx);
        self.leaving = None;
        self.drawn.set(Bounds::default());
        self.refused = refused(&at, cx);
        self.shown = Some(at);
        // Last: this is the timer that is running.
        self.resting = None;
        cx.notify();
    }

    fn ask(&mut self, at: &At, cx: &App) {
        let engine = hub(cx).read(cx).engine.clone();
        if !matches!(engine.status(at.account).health, Health::Fine | Health::Starting) {
            return;
        }
        let want = card(&at.subject);
        let now = cx.background_executor().now();
        let id = (at.account, want.key());
        // What GitHub refused stays refused. What didn't get there may work soon.
        let state = engine.page_state(at.account, &id.1);
        let wait = if state.error.is_some() && !state.refused { 30 } else { FRESH };
        if self.asked.get(&id).is_some_and(|then| now.duration_since(*then).as_secs() < wait) {
            return;
        }
        if self.asked.len() > 500 {
            self.asked.retain(|_, then| now.duration_since(*then).as_secs() < FRESH);
            if self.asked.len() > 500 {
                self.asked.clear();
            }
        }
        self.asked.insert(id, now);
        engine.want(at.account, want, Priority::Now, FRESH);
    }

    /// The pointer is somewhere. Comes before `over`.
    fn moved(&mut self, pointer: Point<Pixels>, window: WindowId, cx: &mut Context<Self>) {
        if self.resting.as_ref().is_some_and(|r| r.at.window != window || !r.at.place.contains(&pointer)) {
            self.resting = None;
        }
        let Some(at) = &self.shown else { return };
        if at.window == window && (at.place.contains(&pointer) || self.drawn.get().contains(&pointer)) {
            self.leaving = None;
        } else if self.leaving.is_none() {
            let timer = cx.background_executor().timer(LEAVE);
            self.leaving = Some(cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |this, cx| {
                    this.shown = None;
                    cx.notify();
                });
            }));
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.resting = None;
        self.leaving = None;
        if self.shown.take().is_some() {
            cx.notify();
        }
    }

    /// What the card shows, from the cache.
    fn known(&self, cx: &App) -> Option<(At, Card)> {
        let at = self.shown.clone()?;
        let answer = hub(cx).read(cx).saved::<CardAnswer>(at.account, &card(&at.subject))?;
        Some((at, CardAnswer::clone(&answer).card()?))
    }
}

/// Where a card goes, and how high it may get. It never covers `place`.
#[derive(Debug, PartialEq)]
struct Spot {
    left: Pixels,
    below: bool,
    room: Pixels,
}

fn spot(place: Bounds<Pixels>, window: Size<Pixels>) -> Spot {
    let left = place.left().min(window.width - px(WIDTH + MARGIN)).max(px(MARGIN));
    let (above, under) = (place.top() - px(GAP + MARGIN), window.height - place.bottom() - px(GAP + MARGIN));
    let below = under >= px(ENOUGH) || under >= above;
    Spot { left, below, room: if below { under } else { above }.max(px(0.)) }
}

/// What GitHub refused about this subject: following it, or its star.
fn refused(at: &At, cx: &App) -> Vec<(OutboxEntry, String)> {
    if !matches!(at.subject, Subject::Person { .. } | Subject::Repo { .. }) {
        return vec![];
    }
    let entries = hub(cx).read(cx).store.outbox(Some(at.account)).unwrap_or_default();
    let failed = entries.into_iter().filter(|entry| entry.state == OutboxState::Failed);
    failed
        .filter_map(|entry| {
            let text = match (serde_json::from_str(&entry.action).ok()?, &at.subject) {
                (Action::Follow { login, on }, Subject::Person { login: this }) if login.eq_ignore_ascii_case(this) => {
                    format!("Couldn't {} {login}", if on { "follow" } else { "unfollow" })
                }
                (Action::Star { repo, starred }, Subject::Repo { repo: this }) if repo.eq_ignore_ascii_case(this) => {
                    format!("Couldn't {} {repo}", if starred { "star" } else { "unstar" })
                }
                _ => return None,
            };
            Some((entry, text))
        })
        .collect()
}

impl Render for Cards {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = window.window_handle().window_id();
        let me = cx.weak_entity();
        let watch = canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let this = me.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = this.update(cx, |this, cx| this.moved(event.position, id, cx));
                    }
                });
                let this = me.clone();
                window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = this.update(cx, |this, cx| this.close(cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = me.update(cx, |this, cx| {
                            let here = this.shown.as_ref().is_some_and(|at| at.window == id);
                            if !here || !this.drawn.get().contains(&event.position) {
                                this.close(cx);
                            }
                        });
                    }
                });
            },
        );
        let card = self.known(cx).filter(|(at, _)| at.window == id).map(|(at, card)| {
            let size = window.viewport_size();
            let spot = spot(at.place, size);
            let drawn = self.drawn.clone();
            let banners = crate::refused::banners(&self.refused, cx);
            let card = div()
                .id("hover-card")
                .absolute()
                .left(spot.left)
                .map(|d| match spot.below {
                    true => d.top(at.place.bottom() + px(GAP)),
                    false => d.bottom(size.height - at.place.top() + px(GAP)),
                })
                .w(px(WIDTH))
                .max_h(spot.room)
                .overflow_hidden()
                .occlude()
                .child(draw::card(at.account, &card, banners, cx))
                .child(
                    canvas(move |bounds, _, _| drawn.set(bounds), |_, _, _, _| ())
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                );
            // Over everything, also over dialogs.
            deferred(card).with_priority(2)
        });
        // Another window's card isn't this one's to forget.
        if card.is_none() && self.shown.as_ref().is_none_or(|at| at.window == id) {
            self.drawn.set(Bounds::default());
        }
        div().absolute().top_0().left_0().size_full().child(watch).children(card)
    }
}
