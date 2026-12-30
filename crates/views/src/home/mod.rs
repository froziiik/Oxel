//! What a new tab shows: the user's repositories, what waits for them, and the activity feed.

mod feed;

use std::{collections::HashSet, rc::Rc};

use github::models::{Issue, Repository, SearchPage};
use gpui_kit::{prelude::*, *};
use store::{Change, Item, ItemState};
use sync::{Priority, Want, feed as feed_wants, profile as wants, wants::search};
use ui::{ActiveLook, Button, ButtonVariants, Input, InputEvent, InputState, Octicon, color, octicon, time};

use crate::{
    Page, Route,
    bits::{counter, heading, hstack, leads_to, strong, vstack},
    cards::{self, Subject},
    hub, picture, review_queue,
    route::{MY_ISSUES, MY_PULLS, ProfileTab},
    search::{api_query, item_icon, repo_of},
};

use feed::{Feed, FeedActions};

gpui_kit::actions!(home, [Refresh]);

pub(crate) fn keys() -> Vec<crate::keys::Key> {
    use crate::keys::key;
    vec![key("cmd-r", Refresh, Some("Home"), "Refresh", "Home")]
}

/// How old a saved answer may be before it's fetched again, in seconds.
const FRESH: u64 = 60;
const FEW_REPOS: usize = 8;
const ROWS: usize = 5;

/// A box of pull requests or issues: a search that github.com has too.
struct Waiting {
    icon: Octicon,
    title: &'static str,
    empty: &'static str,
    query: &'static str,
    pulls: bool,
}

const WAITING: [Waiting; 3] = [
    Waiting {
        icon: Octicon::Eye,
        title: "Waiting for your review",
        empty: "Nobody is waiting for your review.",
        query: review_queue::QUERY,
        pulls: true,
    },
    Waiting {
        icon: Octicon::GitPullRequest,
        title: "Your pull requests",
        empty: "You have no open pull requests.",
        query: MY_PULLS,
        pulls: true,
    },
    Waiting {
        icon: Octicon::IssueOpened,
        title: "Assigned to you",
        empty: "No open issue is assigned to you.",
        query: MY_ISSUES,
        pulls: false,
    },
];

impl Waiting {
    fn want(&self) -> Want {
        if self.query == review_queue::QUERY {
            return review_queue::want();
        }
        search(&api_query(self.query, self.pulls), "created", 1)
    }

    fn route(&self) -> Route {
        if self.pulls { Route::Pulls(self.query.into()) } else { Route::Issues(self.query.into()) }
    }
}

/// Asks the window for its search field.
pub struct Search;

impl EventEmitter<Search> for HomePage {}

pub struct HomePage {
    account: u64,
    keys: HashSet<String>,
    repos: Rc<Vec<Repository>>,
    waiting: Vec<Option<Rc<SearchPage<Issue>>>>,
    feed: Feed,
    recent: Vec<Item>,
    filter: Entity<InputState>,
    all_repos: bool,
    focus: FocusHandle,
}

impl HomePage {
    pub fn new(account: u64, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Find a repository…"));
        cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        let hub = hub(cx).clone();
        cx.subscribe(&hub, |this, _, change: &Change, cx| match change {
            Change::Page(account, key)
                if *account == this.account && (this.keys.contains(key) || this.feed.watches_key(key)) =>
            {
                this.reload(cx)
            }
            Change::Outbox(account) if *account == this.account => {
                let store = crate::hub(cx).read(cx).store.clone();
                this.feed.sync_outbox(&store);
                cx.notify();
            }
            Change::Image(_) | Change::Status(_) => cx.notify(),
            _ => {}
        })
        .detach();
        cx.subscribe(&hub, |this, hub, _: &crate::SettingsChanged, cx| {
            if hub.read(cx).settings.home.show_feed && this.feed.groups.is_empty() {
                this.feed.ask(feed_wants::MAX_AGE, cx);
                this.feed.reload(cx);
            }
            cx.notify();
        })
        .detach();
        let feed = Feed::new(account, cx);
        let mut this = Self {
            account,
            keys: WAITING.iter().map(Waiting::want).chain([wants::my_repos()]).map(|w| w.key()).collect(),
            repos: Rc::default(),
            waiting: vec![],
            feed,
            recent: vec![],
            filter,
            all_repos: false,
            focus: cx.focus_handle(),
        };
        this.ask(FRESH, feed_wants::MAX_AGE, cx);
        this.reload(cx);
        this
    }

    fn ask(&self, max_age: u64, feed_max_age: u64, cx: &App) {
        let hub = hub(cx).read(cx);
        let engine = &hub.engine;
        let show_feed = hub.settings.home.show_feed;
        for want in WAITING.iter().map(Waiting::want).chain([wants::my_repos()]) {
            engine.want(self.account, want, Priority::Now, max_age);
        }
        if show_feed {
            self.feed.ask(feed_max_age, cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let (repos, waiting, recent) = {
            let hub = hub(cx).read(cx);
            (
                hub.my_repos(self.account).unwrap_or_default(),
                WAITING.iter().map(|w| hub.saved(self.account, &w.want())).collect(),
                hub.store.find_items(self.account, "", 6).unwrap_or_default(),
            )
        };
        self.repos = repos;
        self.waiting = waiting;
        self.recent = recent;
        self.feed.reload(cx);
        cx.notify();
    }

    fn repo_line(&self, repo: &Repository, cx: &App) -> AnyElement {
        let p = cx.palette();
        let link = hstack(8.).id(SharedString::from(repo.full_name.clone())).aria_label(repo.full_name.clone());
        leads_to(link, self.account, Route::Repo(repo.full_name.clone()))
            .px(px(8.))
            .py(px(4.))
            .mx(px(-8.))
            .rounded(px(6.))
            .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
            .child(picture(self.account, &repo.owner.avatar_url, 18., 5., cx))
            .child(cards::pointed(
                div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(repo.full_name.clone()),
                self.account,
                Subject::Repo { repo: repo.full_name.clone() },
            ))
            .when(repo.private, |d| d.child(octicon(Octicon::Lock, p.fg_muted).size(px(12.))))
            .into_any_element()
    }

    /// The column on the left, as on github.com.
    fn side(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let words = self.filter.read(cx).value().to_lowercase();
        let fits = |repo: &&Repository| {
            let name = repo.full_name.to_lowercase();
            words.split_whitespace().all(|word| name.contains(word))
        };
        let found: Vec<_> = self.repos.iter().filter(fits).collect();
        let few = !self.all_repos && words.trim().is_empty();
        let shown = if few { FEW_REPOS } else { usize::MAX };
        let lines: Vec<_> = found.iter().take(shown).map(|repo| self.repo_line(repo, cx)).collect();
        let more = few && found.len() > FEW_REPOS;
        let hub = hub(cx).read(cx);
        let loading = hub.engine.page_state(self.account, &wants::my_repos().key()).loading;
        let nothing = match () {
            _ if !lines.is_empty() => None,
            _ if !words.trim().is_empty() => Some("No repository matches."),
            _ if loading => Some("Loading…"),
            _ => Some("No repositories yet."),
        };
        let login = hub.account(self.account).map(|a| a.login.clone()).unwrap_or_default();
        let all = Route::Profile { login, tab: ProfileTab::Repositories };
        vstack(12.)
            .id("repositories")
            .w(px(320.))
            .h_full()
            .flex_none()
            .overflow_y_scroll()
            .p(px(24.))
            .border_r_1()
            .border_color(color(p.border_muted))
            .child(hstack(8.).child(strong("Top repositories")).child(div().flex_1()).child(
                Button::new("new-repo").primary().small().icon(Octicon::Repo).label("New").on_click(cx.listener(
                    |this, e: &ClickEvent, _, cx| {
                        let (account, route) = (this.account, Route::NewRepo { template: None });
                        let background = e.modifiers().secondary(cx);
                        crate::hub(cx).clone().update(cx, |hub, cx| hub.open(account, route, background, cx));
                    },
                )),
            ))
            .child(Input::new(&self.filter).aria_label("Find a repository"))
            .child(vstack(2.).children(lines))
            .children(nothing.map(|text| div().text_size(px(12.)).text_color(color(p.fg_muted)).child(text)))
            .when(more, |d| {
                let button = div().id("more").role(Role::Button).aria_label("Show more").cursor_pointer();
                d.child(
                    button
                        .text_size(px(12.))
                        .text_color(color(p.fg_muted))
                        .hover(|s| s.text_color(color(p.fg_link)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.all_repos = true;
                            cx.notify();
                        }))
                        .child("Show more"),
                )
            })
            .when(!few && words.trim().is_empty(), |d| {
                let link = div().id("all").aria_label("All your repositories").text_size(px(12.));
                d.child(leads_to(link, self.account, all).text_color(color(p.fg_link)).child("All your repositories"))
            })
            .into_any_element()
    }

    fn line(
        &self,
        id: SharedString,
        icon: (Octicon, u32),
        title: String,
        detail: String,
        to: Route,
        cx: &App,
    ) -> AnyElement {
        let p = cx.palette();
        let row = hstack(8.).id(id).aria_label(format!("{title}, {detail}"));
        leads_to(row, self.account, to)
            .w_full()
            .px(px(16.))
            .py(px(8.))
            .border_t_1()
            .border_color(color(p.border_muted))
            .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
            .child(octicon(icon.0, icon.1))
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(title))
            .child(div().flex_none().text_size(px(12.)).text_color(color(p.fg_muted)).child(detail))
            .into_any_element()
    }

    fn boxed(head: Div, rows: Vec<AnyElement>, empty: &'static str, cx: &App) -> AnyElement {
        let p = cx.palette();
        let none = rows.is_empty().then(|| {
            let line = div().px(px(16.)).py(px(12.)).border_t_1().border_color(color(p.border_muted));
            line.text_color(color(p.fg_muted)).child(empty)
        });
        vstack(0.)
            .rounded(px(8.))
            .border_1()
            .border_color(color(p.border_default))
            .overflow_hidden()
            .child(head.px(px(16.)).h(px(44.)).bg(color(p.bg_muted)))
            .children(rows)
            .children(none)
            .into_any_element()
    }

    fn waiting_box(&self, index: usize, cx: &App) -> AnyElement {
        let p = cx.palette();
        let what = &WAITING[index];
        let found = self.waiting.get(index).and_then(Option::as_ref);
        let state = hub(cx).read(cx).engine.page_state(self.account, &what.want().key());
        let now = time::now();
        let rows = found.iter().flat_map(|page| page.items.iter()).take(ROWS).map(|issue| {
            let repo = repo_of(&issue.repository_url).to_string();
            let number = issue.number;
            let detail = format!("{repo} #{number} · {}", time::ago(&issue.updated_at, now));
            let id = format!("{}-{repo}-{number}", what.title);
            let to = if what.pulls { Route::pull(repo, number) } else { Route::Issue { repo, number } };
            self.line(id.into(), item_icon(issue, what.pulls, p), issue.title.clone(), detail, to, cx)
        });
        let rows = rows.collect();
        let total = found.map_or(0, |page| page.total_count);
        let empty = match (&found, state.error.is_some()) {
            (Some(_), _) => what.empty,
            (None, true) if cfg!(target_os = "macos") => "This couldn't be loaded. Press ⌘R to try again.",
            (None, true) => "This couldn't be loaded. Press Ctrl+R to try again.",
            (None, false) => "Loading…",
        };
        let account = self.account;
        let all = div().id(what.title).aria_label(format!("All: {}", what.title));
        let all = leads_to(all, self.account, what.route()).text_size(px(12.)).text_color(color(p.fg_link));
        let head = hstack(8.)
            .child(octicon(what.icon, p.fg_muted))
            .child(strong(what.title))
            .when(total > 0, |d| d.child(counter(total, p)))
            .child(div().flex_1())
            .when(what.query == review_queue::QUERY && total > 0, |d| {
                d.child(Button::new("next-review").small().label("Next review").on_click(move |_, _, cx| {
                    hub(cx).clone().update(cx, |hub, cx| hub.next_review(account, None, cx));
                }))
            })
            .child(all.hover(|s| s.underline()).child("View all"));
        Self::boxed(head, rows, empty, cx)
    }

    fn feed_box(&self, cx: &Context<Self>) -> AnyElement {
        let v_filter = cx.entity().downgrade();
        let v_more = cx.entity().downgrade();
        let v_toggle = cx.entity().downgrade();
        let v_star = cx.entity().downgrade();
        let v_retry = cx.entity().downgrade();
        self.feed.render(
            FeedActions {
                on_filter: Rc::new(move |filter, cx| {
                    let _ = v_filter.update(cx, |this, cx| {
                        this.feed.set_filter(filter, cx);
                        cx.notify();
                    });
                }),
                on_more: Rc::new(move |cx| {
                    let _ = v_more.update(cx, |this, cx| {
                        this.feed.show_more(cx);
                        cx.notify();
                    });
                }),
                on_toggle: Rc::new(move |gid, cx| {
                    let _ = v_toggle.update(cx, |this, cx| {
                        this.feed.toggle_expand(gid, cx);
                        cx.notify();
                    });
                }),
                on_star: Rc::new(move |repo, starred, cx| {
                    let _ = v_star.update(cx, |this, cx| {
                        this.feed.star(repo, starred, cx);
                        cx.notify();
                    });
                }),
                on_retry: Rc::new(move |cx| {
                    let _ = v_retry.update(cx, |this, cx| {
                        this.feed.ask(0, cx);
                        cx.notify();
                    });
                }),
            },
            cx,
        )
    }

    fn recent_box(&self, cx: &App) -> Option<AnyElement> {
        let p = cx.palette();
        let rows: Vec<_> = self
            .recent
            .iter()
            .map(|item| {
                let (repo, number) = (item.repo.clone(), item.number);
                let icon = match (item.is_pr, item.state) {
                    (true, ItemState::Merged) => (Octicon::GitMerge, p.fg_done),
                    (true, ItemState::Closed) => (Octicon::GitPullRequestClosed, p.fg_closed),
                    (true, ItemState::Draft) => (Octicon::GitPullRequestDraft, p.fg_muted),
                    (true, _) => (Octicon::GitPullRequest, p.fg_open),
                    (false, ItemState::Closed) => (Octicon::IssueClosed, p.fg_done),
                    (false, ItemState::NotPlanned) => (Octicon::Skip, p.fg_muted),
                    (false, _) => (Octicon::IssueOpened, p.fg_open),
                };
                let id = format!("recent-{repo}-{number}");
                let detail = format!("{repo} #{number}");
                let to = if item.is_pr { Route::pull(repo, number) } else { Route::Issue { repo, number } };
                self.line(id.into(), icon, item.title.clone(), detail, to, cx)
            })
            .collect();
        let head = hstack(8.).child(octicon(Octicon::History, p.fg_muted)).child(strong("Recent"));
        (!rows.is_empty()).then(|| Self::boxed(head, rows, "", cx))
    }
}

impl Focusable for HomePage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for HomePage {
    fn title(&self, _: &App) -> SharedString {
        "Home".into()
    }

    fn icon(&self, cx: &App) -> (Octicon, u32) {
        (Octicon::Home, cx.palette().fg_muted)
    }
}

impl Render for HomePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let home_cfg = hub(cx).read(cx).settings.home.clone();
        let wide = window.viewport_size().width > px(820.);
        let side = (wide && home_cfg.show_sidebar).then(|| self.side(cx));
        let search = hstack(10.)
            .id("jump")
            .role(Role::Button)
            .aria_label("Search or jump to")
            .h(px(44.))
            .px(px(14.))
            .rounded(px(8.))
            .border_1()
            .border_color(color(p.border_default))
            .bg(color(p.bg_inset))
            .text_color(color(p.fg_muted))
            .cursor_pointer()
            .hover(|s| s.border_color(color(p.border_emphasis)))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Search)))
            .child(octicon(Octicon::Search, p.fg_muted))
            .child(div().flex_1().child("Search or jump to a repository, person, pull request…"))
            .children(
                crate::keys::shortcut_for("oxel::TogglePalette", cx).map(|keys| div().text_size(px(12.)).child(keys)),
            );
        div()
            .id("home")
            .key_context("Home")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .bg(color(p.bg_default))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                this.ask(0, 0, cx);
                cx.notify();
            }))
            .children(side)
            .child(
                div().id("home-scroll").flex_1().min_w_0().h_full().overflow_y_scroll().child(
                    vstack(24.)
                        .mx_auto()
                        .w_full()
                        .max_w(px(928.))
                        .px(px(32.))
                        .py(px(24.))
                        .child(heading("Home"))
                        .child(search)
                        .children((0..WAITING.len()).map(|i| self.waiting_box(i, cx)))
                        .children(home_cfg.show_feed.then(|| self.feed_box(cx)))
                        .children(home_cfg.show_recent.then(|| self.recent_box(cx)).flatten()),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use sync::feed::FeedFilter;

    use super::*;
    use crate::code::testing::{demo, until};

    #[gpui_kit::test]
    fn feed_shows_rows_filters_shows_more_and_caches_within_five_minutes(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let github = demo(dir.path(), cx);

        let page = cx.add_window(|window, cx| HomePage::new(1, window, cx));
        until(cx, "feed groups and repo cards load", |cx| {
            page.read_with(cx, |p, _| p.feed.groups.len() > 15 && !p.feed.repo_cards.is_empty()).unwrap()
        });

        let total = page.read_with(cx, |p, _| p.feed.filtered.len()).unwrap();
        assert!(total > 15, "expected more than 15 groups so Show more works, got {total}");
        assert_eq!(page.read_with(cx, |p, _| p.feed.shown).unwrap(), 15);

        // "Show more" adds 15.
        page.update(cx, |p, _, cx| p.feed.show_more(cx)).unwrap();
        assert_eq!(page.read_with(cx, |p, _| p.feed.shown).unwrap(), 30);

        // Filtering narrows rows and resets shown to 15.
        page.update(cx, |p, _, cx| p.feed.set_filter(FeedFilter::Releases, cx)).unwrap();
        let releases = page.read_with(cx, |p, _| (p.feed.shown, p.feed.filtered.len())).unwrap();
        assert_eq!(releases.0, 15);
        assert!(releases.1 > 0 && releases.1 < total);

        // Second visit within 5 minutes asks no received_events request.
        github.clear_requests();
        let second = cx.add_window(|window, cx| HomePage::new(1, window, cx));
        cx.run_until_parked();
        second
            .read_with(cx, |p, _| {
                assert!(!p.feed.groups.is_empty());
                assert_eq!(p.feed.filter, FeedFilter::Releases);
            })
            .unwrap();
        let feed_requests = github.requests().into_iter().filter(|r| r.path.contains("/received_events")).count();
        assert_eq!(feed_requests, 0, "expected cached feed within 5 minutes");
    }

    #[gpui_kit::test]
    fn hiding_home_feed_skips_fetching_received_events(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let github = demo(dir.path(), cx);
        cx.update(|cx| hub(cx).clone().update(cx, |h, cx| h.set(&["home", "show_feed"], false, cx)));
        github.clear_requests();

        let page = cx.add_window(|window, cx| HomePage::new(1, window, cx));
        until(cx, "top repositories loaded", |cx| page.read_with(cx, |p, _| !p.repos.is_empty()).unwrap());
        let feed_requests = github.requests().into_iter().filter(|r| r.path.contains("/received_events")).count();
        assert_eq!(feed_requests, 0, "expected no feed fetch when home.show_feed = false");
    }
}
