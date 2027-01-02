//! How often a page looks for news by itself. All pages ask here, so that a tab nobody sees costs nothing.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::*;

use crate::{Hub, hub};

/// What a page waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    /// The user just did something whose result GitHub shows in a moment.
    Eager,
    /// Something is at work there, such as a run.
    Busy,
    Queue,
    /// Something people talk about or work on.
    Open,
    /// A list, or something that is over.
    Quiet,
    /// GitHub tells us what happens. This is only in case it forgets something.
    Told,
}

/// Another tab came to the front, the window was hidden or shown, or the Mac woke up.
pub struct FrontChanged {
    /// What the page shows may be hours old.
    pub woke: bool,
}

impl EventEmitter<FrontChanged> for Hub {}

/// How long to wait between two looks. `None` is never.
pub fn pause(pace: Pace, seen: bool, battery: bool) -> Option<Duration> {
    let seconds = match pace {
        // Lasts less than a minute.
        Pace::Eager => return seen.then_some(Duration::from_secs(3)),
        Pace::Busy => 10,
        Pace::Queue => 15,
        Pace::Open => 30,
        Pace::Quiet => 60,
        Pace::Told => 300,
    };
    seen.then(|| Duration::from_secs(if battery { seconds * 2 } else { seconds }))
}

/// Whether the computer runs on its battery.
pub fn on_battery() -> bool {
    !sync::power::plugged_in_cached()
}

/// Tells every page which one is on screen, `None` if the window can't be seen.
pub fn set_front(page: Option<EntityId>, cx: &mut App) {
    // Called with every draw, so it touches nothing while nothing changed.
    if hub(cx).read(cx).front != page {
        hub(cx).clone().update(cx, |hub, cx| {
            hub.front = page;
            cx.emit(FrontChanged { woke: false });
        });
    }
}

/// Ends connections from before the Mac's sleep, and refreshes what is on screen once.
pub fn follow_sleep(cx: &mut App) {
    cx.on_system_wake(|cx| {
        hub(cx).clone().update(cx, |hub, cx| {
            hub.engine.woke_up();
            cx.emit(FrontChanged { woke: true });
        });
    })
    .detach();
}

/// Whether the page is the one on screen.
pub fn is_front<V: 'static>(cx: &Context<V>) -> bool {
    hub(cx).read(cx).front == Some(cx.entity_id())
}

struct Clock<V> {
    last: Cell<Instant>,
    task: RefCell<Option<Task<()>>>,
    pace: fn(&V, &App) -> Pace,
    look: fn(&mut V, &mut Context<V>),
}

/// Calls `look` again and again while the page is on screen, as often as `pace` says. One that comes
/// back to the front after a longer time looks at once.
pub fn keep_looking<V: 'static>(pace: fn(&V, &App) -> Pace, look: fn(&mut V, &mut Context<V>), cx: &mut Context<V>) {
    let clock =
        Rc::new(Clock { last: Cell::new(cx.background_executor().now()), task: RefCell::default(), pace, look });
    let hub = hub(cx).clone();
    cx.subscribe(&hub, move |this, _, change: &FrontChanged, cx| {
        if change.woke && is_front(cx) {
            clock.look(this, cx);
        }
        clock.wind(this, cx);
    })
    .detach();
}

impl<V: 'static> Clock<V> {
    fn look(&self, view: &mut V, cx: &mut Context<V>) {
        self.last.set(cx.background_executor().now());
        (self.look)(view, cx);
    }

    fn wind(self: &Rc<Self>, view: &V, cx: &mut Context<V>) {
        let Some(pause) = pause((self.pace)(view, cx), is_front(cx), on_battery()) else {
            *self.task.borrow_mut() = None;
            return;
        };
        let left = pause.saturating_sub(cx.background_executor().now().duration_since(self.last.get()));
        // Hold a weak reference so dropping the subscriber cancels the timer immediately.
        let clock = Rc::downgrade(self);
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(left).await;
            let Some(clock) = clock.upgrade() else { return };
            let _ = this.update(cx, |this, cx| {
                clock.look(this, cx);
                clock.wind(this, cx);
            });
        });
        *self.task.borrow_mut() = Some(task);
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn what_nobody_sees_is_never_refreshed() {
        for pace in [Pace::Queue, Pace::Eager, Pace::Busy, Pace::Open, Pace::Quiet, Pace::Told] {
            assert_eq!((pause(pace, false, false), pause(pace, false, true)), (None, None));
        }
    }

    #[test]
    fn a_battery_halves_it() {
        let seconds = |pace, battery| pause(pace, true, battery).unwrap().as_secs();
        assert_eq!([Pace::Busy, Pace::Open, Pace::Quiet, Pace::Told].map(|p| seconds(p, false)), [10, 30, 60, 300]);
        assert_eq!([Pace::Busy, Pace::Open, Pace::Quiet, Pace::Told].map(|p| seconds(p, true)), [20, 60, 120, 600]);
        assert_eq!(seconds(Pace::Eager, true), 3);
    }
}
