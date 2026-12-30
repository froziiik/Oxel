//! Fetching what a list shows before anyone opens it: the first ten threads, once the list has been
//! still for a second.

use std::time::Duration;

use gpui_kit::*;
use sync::Health;

use crate::{Route, hub};

const STILL: Duration = Duration::from_secs(1);
const THREADS: usize = 10;

#[derive(Default)]
pub(crate) struct Ahead {
    /// What the list showed when it was last drawn, and where it was.
    seen: Option<(Pixels, Vec<Route>)>,
    wait: Option<Task<()>>,
}

impl Ahead {
    /// Called whenever a list is drawn. `route` names the thread of a row, from the first that shows.
    /// Any change starts the second anew, so scrolling through a list fetches nothing.
    pub(crate) fn look<V: 'static>(
        &mut self,
        account: u64,
        list: &ListState,
        route: impl Fn(usize) -> Option<Route>,
        cx: &mut Context<V>,
    ) {
        if !hub(cx).read(cx).settings.view.preload_lists {
            self.wait = None;
            self.seen = None;
            return;
        }
        let top = list.logical_scroll_top();
        // A thread can stand in two groups.
        let mut routes: Vec<Route> = vec![];
        for route in (top.item_ix..).map_while(route) {
            if routes.len() == THREADS {
                break;
            }
            if !routes.contains(&route) {
                routes.push(route);
            }
        }
        let now = (top.offset_in_item, routes);
        if self.seen.as_ref() == Some(&now) {
            return;
        }
        let routes = now.1.clone();
        self.seen = Some(now);
        self.wait = (!routes.is_empty()).then(|| {
            cx.spawn(async move |_, cx| {
                cx.background_executor().timer(STILL).await;
                cx.update(|cx| fetch(account, &routes, cx));
            })
        });
    }
}

/// In the background budget: the engine skips it once half of the hour's requests are gone, and what
/// is younger than five minutes isn't asked for.
fn fetch(account: u64, routes: &[Route], cx: &App) {
    let hub = hub(cx).read(cx);
    if !hub.settings.view.preload_lists {
        return;
    }
    let engine = &hub.engine;
    if !matches!(engine.status(account).health, Health::Fine | Health::Starting) {
        return;
    }
    for route in routes {
        match route {
            Route::Pull { repo, number, .. } => engine.prefetch(account, repo, *number, true),
            Route::Issue { repo, number } => engine.prefetch(account, repo, *number, false),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;
    use crate::code::testing;

    #[gpui_kit::test]
    fn preload_lists_setting_blocks_background_prefetch(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let github = testing::demo(dir.path(), cx);
        testing::until(cx, "demo ready", |_| !github.requests().is_empty());
        github.clear_requests();

        // Use an issue number absent from the demo inbox so background inbox sync never requests it.
        let route = Route::Issue { repo: "acme/rocket".into(), number: 99_999 };
        let key = sync::wants::issue("acme/rocket", 99_999).key();
        let asked_issue = || {
            github
                .requests()
                .iter()
                .any(|r| r.path.contains("/issues/99999") || (r.path == "/graphql" && r.body.contains("99999")))
        };
        cx.update(|cx| {
            hub(cx).clone().update(cx, |h, cx| h.set(&["view", "preload_lists"], false, cx));
            fetch(1, std::slice::from_ref(&route), cx);
        });
        cx.run_until_parked();
        assert!(!cx.read(|cx| hub(cx).read(cx).engine.page_state(1, &key).loading));
        assert!(!asked_issue(), "expected no issue prefetch when view.preload_lists = false");

        cx.update(|cx| {
            hub(cx).clone().update(cx, |h, cx| h.set(&["view", "preload_lists"], true, cx));
            fetch(1, std::slice::from_ref(&route), cx);
        });
        testing::until(cx, "issue prefetch ran once re-enabled", |_| asked_issue());
    }
}
