//! Who forked a repository.

use std::ops::Range;

use github::models::Repository;
use gpui_kit::{prelude::*, *};
use store::Change;
use sync::{Priority, repos as wants, repos::FORKS_PER_PAGE};
use ui::{ActiveLook, Button, DropdownMenu, Octicon, PopupMenuItem, Scrollbar, color, octicon, time};

use super::fork;
use crate::{
    Page, Route,
    bits::{EMPTY_LIST, hstack, leads_to, list_box, page_column, page_row, strong, vstack},
    cards::{self, Subject},
    code::{format_count, page_heading, state_box},
    hub, picture,
};

const ROW: f32 = 64.;
const FRESH: u64 = 5 * 60;
/// GitHub's names for the orders, and ours.
const ORDERS: [(&str, &str); 4] =
    [("newest", "Newest"), ("oldest", "Oldest"), ("stargazers", "Most stars"), ("watchers", "Most watched")];

pub struct ForksPage {
    account: u64,
    repo: String,
    order: usize,
    pages: u64,
    forks: Vec<Repository>,
    /// The last page was full, so there may be another.
    more: bool,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

impl ForksPage {
    pub fn new(account: u64, repo: String, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&hub(cx).clone(), |this, _, change: &Change, cx| match change {
            Change::Page(account, key) if *account == this.account && key.starts_with(&this.start()) => {
                this.reload(cx);
            }
            Change::Image(_) => cx.notify(),
            _ => {}
        })
        .detach();
        let mut this = Self {
            account,
            repo,
            order: 0,
            pages: 1,
            forks: vec![],
            more: false,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
        };
        this.reload(cx);
        this.ask(FRESH, cx);
        this
    }

    /// What the addresses of all pages of this list begin with.
    fn start(&self) -> String {
        format!("/repos/{}/forks?", self.repo)
    }

    fn page(&self, n: u64) -> sync::Want {
        wants::forks(&self.repo, ORDERS[self.order].0, n)
    }

    fn ask(&self, max_age: u64, cx: &App) {
        let engine = &hub(cx).read(cx).engine;
        for n in 1..=self.pages {
            engine.want(self.account, self.page(n), Priority::Now, max_age);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let hub = hub(cx).read(cx);
        let pages = (1..=self.pages).map_while(|n| hub.saved::<Vec<Repository>>(self.account, &self.page(n)));
        let pages: Vec<_> = pages.collect();
        self.more = pages.last().is_some_and(|page| page.len() == FORKS_PER_PAGE);
        self.forks = pages.iter().flat_map(|page| page.iter().cloned()).collect();
        cx.notify();
    }

    fn row(&self, i: usize, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let Some(fork) = self.forks.get(i) else {
            let loading = hub(cx).read(cx).engine.page_state(self.account, &self.page(self.pages).key()).loading;
            let button = Button::new("more-forks").label("Show more").loading(loading);
            let button = button.on_click(cx.listener(|this, _, _, cx| {
                this.pages += 1;
                this.ask(FRESH, cx);
                this.reload(cx);
            }));
            let line = hstack(0.).w_full().h(px(ROW)).justify_center().border_t_1().border_color(color(p.border_muted));
            return line.child(button).into_any_element();
        };
        let stat = |kind: &'static str, icon, n: u64, what: &'static str, route: Route| {
            let el = hstack(4.)
                .id(SharedString::from(format!("fork-{i}-{kind}")))
                .aria_label(format!("{n} {what}"))
                .child(octicon(icon, p.fg_muted).size(px(12.)))
                .child(format_count(n));
            leads_to(el, self.account, route)
                .hover(|s| s.text_color(color(p.fg_link)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let pushed = fork.pushed_at.as_deref().map(|at| format!("Updated {}", time::ago(at, now)));
        let row = hstack(12.).id(i).aria_label(fork.full_name.clone());
        leads_to(row, self.account, Route::Repo(fork.full_name.clone()))
            .w_full()
            .h(px(ROW))
            .px(px(16.))
            .when(i > 0, |d| d.border_t_1().border_color(color(p.border_muted)))
            .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
            .child(picture(self.account, &fork.owner.avatar_url, 32., 16., cx))
            .child(
                vstack(2.)
                    .flex_1()
                    .min_w_0()
                    .child(cards::pointed(
                        strong(fork.full_name.clone()).truncate(),
                        self.account,
                        Subject::Repo { repo: fork.full_name.clone() },
                    ))
                    .child(
                        hstack(16.)
                            .text_size(px(12.))
                            .text_color(color(p.fg_muted))
                            .child(stat(
                                "stars",
                                Octicon::Star,
                                fork.stargazers_count,
                                "stars",
                                Route::Stargazers(fork.full_name.clone()),
                            ))
                            .child(stat(
                                "forks",
                                Octicon::RepoForked,
                                fork.forks_count,
                                "forks",
                                Route::Forks(fork.full_name.clone()),
                            ))
                            .children(pushed),
                    ),
            )
            .into_any_element()
    }
}

impl Focusable for ForksPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for ForksPage {
    fn title(&self, _: &App) -> SharedString {
        Route::Forks(self.repo.clone()).title().into()
    }

    fn heading(&self, _: &App) -> SharedString {
        format!("{} / forks", self.repo).into()
    }

    fn icon(&self, cx: &App) -> (Octicon, u32) {
        (Octicon::RepoForked, cx.palette().fg_muted)
    }
}

impl Render for ForksPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let view = cx.weak_entity();
        let current = self.order;
        let order = Button::new("order").label(format!("Sort: {}", ORDERS[current].1)).dropdown_caret(true);
        let order = order.dropdown_menu(move |mut menu, _, _| {
            for (i, (_, name)) in ORDERS.iter().enumerate() {
                let view = view.clone();
                menu = menu.item(PopupMenuItem::new(*name).checked(i == current).on_click(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        (this.order, this.pages) = (i, 1);
                        this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                        this.reload(cx);
                        this.ask(FRESH, cx);
                    });
                }));
            }
            menu
        });
        let (account, repo) = (self.account, self.repo.clone());
        let new = Button::new("new-fork").icon(Octicon::RepoForked).label("New fork");
        let new = new.on_click(move |_, window, cx| fork::open_dialog(account, &repo, window, cx));
        let tools = hstack(8.).pb(px(16.)).child(order).child(div().flex_1()).child(new);

        let state = hub(cx).read(cx).engine.page_state(self.account, &self.page(self.pages).key());
        let list = if self.forks.is_empty() {
            let view = cx.weak_entity();
            let retry = move |cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    this.ask(0, cx);
                    cx.notify();
                });
            };
            let state = state_box(self.account, &state, "Nobody has forked this yet.", std::rc::Rc::new(retry), cx);
            list_box(EMPTY_LIST, p).flex().child(state)
        } else {
            let now = time::now();
            let lines = self.forks.len() + usize::from(self.more);
            let rows = uniform_list(
                "forks",
                lines,
                cx.processor(move |this, range: Range<usize>, _, cx| range.map(|i| this.row(i, now, cx)).collect()),
            );
            let height = ROW * lines as f32;
            list_box(height, p)
                .relative()
                .child(rows.track_scroll(&self.scroll).size_full())
                .child(Scrollbar::vertical(&self.scroll))
        };
        div()
            .id("forks-page")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(color(p.bg_default))
            .child(page_heading("Forks", "Copies of this repository that others work on", window, cx))
            .child(page_row(window, tools).flex_none())
            .child(page_column(window).flex_1().min_h_0().pb(px(24.)).flex().flex_col().child(list))
    }
}
