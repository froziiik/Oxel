//! Drawing a repository's list. The measures are github.com's.

use github::lists::{Linked, ListItem};
use gpui_kit::{prelude::*, *};
use ui::{
    ActiveLook, Button, ButtonVariants, DropdownMenu, Input, Octicon, Palette, PopupMenu, PopupMenuItem, Scrollbar,
    Tooltip, color, menu_item, octicon, time,
};

use super::{Many, RepoList, View, filters::Filter, views};
use crate::{
    Route, avatar,
    bits::{
        check_mark, code_title, counter, grouped, gutter, has_profile, heading, hstack, icon_button, label_chip,
        page_column, tag, vstack,
    },
    cards::{self, Subject},
    hub, open_link,
    route::{OPEN, PullTab},
    saved, saved_news,
    search::{FocusList, FocusSearch, Next, Open, OpenBackground, Previous, Refresh},
    shape::{self, Column},
    terms,
    thread::peek::{ClosePeek, PeekDown, PeekUp, TogglePeek},
    thread::role_name,
};

/// The head of the box, with the counts and menus.
const HEAD: f32 = 48.;
const SIDEBAR: f32 = 256.;
/// Narrower lists put some of the menus into one.
const ALL_MENUS: f32 = 900.;
/// The room that "Active" takes, which only issues of organizations have.
const ACTIVE_TAB: f32 = 88.;
/// The room that the menu for projects takes, which not everyone has.
const PROJECTS_MENU: f32 = 96.;

/// The order that has no direction.
const BEST: &str = "relevance";

/// Orders, by GitHub's word for them: what is compared, then the words for down and up.
const SORTS: [(&str, &str, [&str; 2]); 4] = [
    ("created", "Created on", ["Newest", "Oldest"]),
    ("updated", "Last updated", ["Recently updated", "Least recently updated"]),
    ("comments", "Total comments", ["Most commented", "Least commented"]),
    (BEST, "Best match", ["Best match"; 2]),
];

const REVIEWS: [(&str, &str); 4] = [
    ("none", "No reviews"),
    ("required", "Review required"),
    ("approved", "Approved review"),
    ("changes_requested", "Changes requested"),
];

/// Which of the orders a search has, and whether it goes up.
fn order(query: &str) -> (usize, bool) {
    let sort = terms::values(query, "sort").pop().unwrap_or_default();
    let (by, up) = sort.strip_suffix("-asc").map_or((sort.trim_end_matches("-desc"), false), |by| (by, true));
    (SORTS.iter().position(|s| s.0 == by).unwrap_or(0), up)
}

/// Newest first needs no words.
fn with_order(query: &str, by: usize, up: bool) -> String {
    let rest = terms::without_sort(query);
    if SORTS[by].0 == BEST {
        return format!("{rest} sort:{BEST}").trim().into();
    }
    if (by, up) == (0, false) {
        return rest;
    }
    format!("{rest} sort:{}-{}", SORTS[by].0, if up { "asc" } else { "desc" }).trim().into()
}

fn state_icon(item: &ListItem, pulls: bool, p: &Palette) -> (Octicon, u32) {
    match (pulls, item.state.as_str()) {
        (true, "MERGED") => (Octicon::GitMerge, p.fg_done),
        (true, "CLOSED") => (Octicon::GitPullRequestClosed, p.fg_closed),
        (true, _) if item.is_draft => (Octicon::GitPullRequestDraft, p.fg_muted),
        (true, _) => (Octicon::GitPullRequest, p.fg_open),
        (false, "OPEN") => (Octicon::IssueOpened, p.fg_open),
        (false, _) if matches!(item.state_reason.as_deref(), Some("NOT_PLANNED" | "DUPLICATE")) => {
            (Octicon::Skip, p.fg_muted)
        }
        (false, _) => (Octicon::IssueClosed, p.fg_done),
    }
}

/// The icon for what a row is linked with: issues of a pull request, or the other way around.
fn link_icon(link: Option<&Linked>, pulls: bool, p: &Palette) -> (Octicon, u32) {
    let state = link.map_or("OPEN", |l| l.state.as_str());
    let (icon, tint) = state_icon(
        &ListItem { state: state.into(), is_draft: link.is_some_and(|l| l.is_draft), ..Default::default() },
        !pulls,
        p,
    );
    // The issues of a pull request are only counted.
    if pulls { (Octicon::IssueOpened, p.fg_muted) } else { (icon, tint) }
}

/// What happened to it last, and when.
fn event(item: &ListItem) -> (&'static str, &str) {
    let closed = item.closed_at.as_deref().unwrap_or_default();
    match item.state.as_str() {
        "MERGED" => ("merged", item.merged_at.as_deref().unwrap_or(closed)),
        "CLOSED" => ("closed", closed),
        _ => ("opened", &item.created_at),
    }
}

fn open_list_page(account: u64, repo: &str, path: &str, cx: &mut App) {
    if path == "labels" {
        hub(cx).clone().update(cx, |hub, cx| hub.open(account, Route::Labels { repo: repo.into() }, false, cx));
    } else {
        hub(cx)
            .clone()
            .update(cx, |hub, cx| hub.open(account, Route::Milestones { repo: repo.into(), closed: false }, false, cx));
    }
}

impl RepoList {
    fn has_sidebar(&self, window: &Window) -> bool {
        !self.pulls && self.sidebar && window.viewport_size().width >= px(1012.)
    }

    fn heading_row(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let account = self.account;
        let shown = views(self.pulls).into_iter().find(|v| v.query == self.query);
        let title = shown.map_or(if self.pulls { "All pull requests" } else { "Issues" }, |view| view.name);
        let expand = !self.pulls && !self.sidebar && window.viewport_size().width >= px(1012.);
        let site = |id: &'static str, icon, label: &'static str, count: Option<u64>| {
            let (account, repo) = (self.account, self.repo.clone());
            Button::new(id)
                .icon(icon)
                .label(label)
                .children(count.map(|n| counter(grouped(n), p)))
                .when(id != "labels", |d| d.tooltip("Opens github.com"))
                .on_click(move |_, _, cx| open_list_page(account, &repo, id, cx))
        };
        let new = self.new_item();
        let above = self.above.as_ref();
        hstack(8.)
            .flex_none()
            .when(expand, |d| {
                let button = icon_button("expand-sidebar", Octicon::SidebarCollapse, "Show the sidebar", p);
                d.child(button.on_click(cx.listener(|this, _, _, cx| this.set_sidebar(true, cx))))
            })
            .child(heading(title))
            .child(div().flex_1())
            .when(self.pulls, |d| {
                d.child(site("labels", Octicon::Tag, "Labels", above.map(|a| a.labels.total_count))).child(site(
                    "milestones",
                    Octicon::Milestone,
                    "Milestones",
                    above.map(|a| a.milestones.total_count),
                ))
            })
            .child(
                Button::new("new-item")
                    .primary()
                    .label(if self.pulls { "New pull request" } else { "New issue" })
                    .on_click(move |e, _, cx| {
                        let (route, background) = (new.clone(), e.modifiers().secondary(cx));
                        hub(cx).clone().update(cx, |hub, cx| hub.open(account, route, background, cx));
                    }),
            )
    }

    /// The user's own searches that are about this list.
    fn saved_searches(&self, cx: &App) -> Vec<(String, settings::SavedSearch)> {
        let all = hub(cx).read(cx).settings.searches.clone().into_iter();
        all.filter_map(|(name, mut search)| {
            search.query = self.query_in(&Route::list(&search.query, self.pulls))?;
            Some((name, search))
        })
        .collect()
    }

    fn search_bar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let view = cx.weak_entity();
        let menu = (!self.has_sidebar(window)).then(|| {
            let saved = self.saved_searches(cx);
            let (pulls, at) = (self.pulls, self.query.clone());
            Button::new("filters").label("Filters").dropdown_caret(true).dropdown_menu(move |menu, _, cx| {
                // Beside an icon the check mark shows only on the right.
                let mut menu = menu.check_side(component::Side::Right);
                let go = |query: String| {
                    let view = view.clone();
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        let query = query.clone();
                        let _ = view.update(cx, |this, cx| this.show(query, window, cx));
                    }
                };
                for View { icon, name, query } in views(pulls) {
                    let here = query == at;
                    menu = menu.item(menu_item(name, icon).checked(here).on_click(go(query)));
                }
                if !saved.is_empty() {
                    menu = menu.separator().label("Your searches");
                }
                for (name, search) in &saved {
                    let item = saved::filter(name.clone(), search, cx.palette()).checked(search.query == at);
                    menu = menu.item(item.on_click(go(search.query.clone())));
                }
                menu
            })
        });
        hstack(8.)
            .flex_none()
            .children(menu)
            .child(div().flex_1().min_w_0().child(self.search_field(window, cx)))
            .children(self.keep_search(cx))
            .when(!self.pulls, |d| {
                let view = cx.weak_entity();
                d.children(self.similar.switch(&self.query, move |on, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.similar.set(*on);
                        this.start(cx);
                    });
                }))
            })
            // The file would hold what the usual search finds.
            .when(!self.is_similar(), |d| d.child(self.export.clone()))
    }

    /// The kit's field has one color for all its text, so github.com's blue values are drawn in
    /// its place while nobody types.
    fn search_field(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let name = if self.pulls { "Search pull requests" } else { "Search issues" };
        let text = self.input.read(cx).value();
        if text.is_empty() || self.input.focus_handle(cx).is_focused(window) {
            let field = Input::new(&self.input).aria_label(name).cleanable(true);
            return field.suffix(octicon(Octicon::Search, p.fg_muted)).into_any_element();
        }
        let blue = HighlightStyle {
            color: Some(color(p.fg_accent)),
            background_color: Some(color(p.bg_accent_muted)),
            ..Default::default()
        };
        let marks: Vec<_> = terms::colored(&text).into_iter().map(|at| (at, blue)).collect();
        let input = self.input.clone();
        let clear = (self.query != OPEN).then(|| {
            icon_button("clear-search", Octicon::FilterRemove, "Clear all filters", p).size(px(24.)).on_click(
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.show(OPEN.into(), window, cx);
                }),
            )
        });
        hstack(8.)
            .id("search-text")
            .role(Role::TextInput)
            .aria_label(name)
            .w_full()
            .h(px(32.))
            .px(px(11.))
            .rounded(px(6.))
            .border_1()
            .border_color(color(p.border_default))
            .bg(color(p.bg_default))
            .cursor_text()
            .on_click(move |_, window, cx| input.update(cx, |input, cx| input.focus(window, cx)))
            .child(div().flex_1().min_w_0().truncate().child(StyledText::new(text).with_highlights(marks)))
            .children(clear)
            .child(octicon(Octicon::Search, p.fg_muted))
            .into_any_element()
    }

    /// Keeps the search under a name, or takes it away again.
    fn keep_search(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(form) = &self.naming {
            return Some(form.clone().into_any_element());
        }
        if self.query.is_empty() || views(self.pulls).iter().any(|v| v.query == self.query) {
            return None;
        }
        let known = |text: &str| self.query_in(&Route::list(text, self.pulls)).is_some_and(|q| q == self.query);
        let searches = &hub(cx).read(cx).settings.searches;
        let saved = searches.iter().find(|(_, search)| known(&search.query)).map(|(name, _)| name.clone());
        let button = Button::new("keep-search");
        Some(match saved {
            Some(name) => button
                .icon(Octicon::BookmarkSlash)
                .accessibility_label("Remove this saved search")
                .tooltip("Remove this saved search")
                .on_click(move |_, window, cx| saved::delete(name.clone(), window, cx))
                .into_any_element(),
            None => button
                .icon(Octicon::Bookmark)
                .accessibility_label("Save this search")
                .tooltip("Save this search")
                .on_click(cx.listener(|this, _, window, cx| this.name_search(window, cx)))
                .into_any_element(),
        })
    }

    fn pinned(&self, now: i64, cx: &mut Context<Self>) -> Option<Div> {
        let p = cx.palette();
        let account = self.account;
        let issues: Vec<_> = self.above.as_ref()?.pinned_issues.iter().map(|pin| pin.issue.clone()).collect();
        if issues.is_empty() || self.query != OPEN {
            return None;
        }
        let cards = issues.into_iter().enumerate().map(|(i, issue)| {
            let (icon, tint) = state_icon(&issue, false, p);
            let who = issue.author.as_ref().map_or("ghost".into(), |a| a.name());
            let (verb, when) = event(&issue);
            let route = Route::Issue { repo: self.repo.clone(), number: issue.number };
            vstack(4.)
                .id(("pinned", i))
                .role(Role::Link)
                .aria_label(format!("Pinned issue: {}", issue.title))
                .flex_1()
                .min_w_0()
                .p(px(12.))
                .rounded(px(6.))
                .border_1()
                .border_color(color(p.border_default))
                .cursor_pointer()
                .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                .on_click(move |e, _, cx| {
                    let (route, background) = (route.clone(), e.modifiers().secondary(cx));
                    hub(cx).clone().update(cx, |hub, cx| hub.open(account, route, background, cx));
                })
                .child(
                    div().flex().gap(px(8.)).child(div().pt(px(4.)).child(octicon(icon, tint))).child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(16.))
                            .line_height(px(24.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(code_title(&issue.title, cx)),
                    ),
                )
                .child(
                    hstack(4.)
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(color(p.fg_muted))
                        .child(div().flex_1().min_w_0().truncate().child(format!(
                            "#{} · {who} {verb} {}",
                            issue.number,
                            time::short_ago(when, now)
                        )))
                        .child(octicon(Octicon::Comment, p.fg_muted))
                        .child(grouped(issue.comment_count())),
                )
        });
        Some(div().flex().flex_none().gap(px(12.)).children(cards))
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let row = |id: ElementId, icon: Octicon, tint: u32, name: SharedString, here: bool| {
            hstack(8.)
                .id(id)
                .aria_label(name.clone())
                .aria_selected(here)
                .relative()
                .h(px(32.))
                .px(px(8.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                .when(here, |d| {
                    let bar = div().absolute().left(px(-8.)).top(px(4.)).bottom(px(4.)).w(px(4.)).rounded_full();
                    d.bg(color(p.control_transparent_bg_selected))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(bar.bg(color(p.border_accent_emphasis)))
                })
                .child(octicon(icon, tint))
                .child(div().flex_1().min_w_0().truncate().child(name))
        };
        let line = || div().h(px(1.)).my(px(8.)).bg(color(p.border_muted));
        let own = views(false).into_iter().map(|v| (v.icon, SharedString::from(v.name), v.query));
        let saved: Vec<_> = self.saved_searches(cx);
        let any_saved = !saved.is_empty();
        let mut items = vec![];
        for (i, (icon, name, query)) in own.enumerate() {
            let here = query == self.query;
            items.push(
                row(("view", i).into(), icon, p.fg_muted, name, here)
                    .role(Role::Link)
                    .on_click(cx.listener(move |this, _, window, cx| this.show(query.clone(), window, cx))),
            );
        }
        let mut kept = vec![];
        for (i, (name, search)) in saved.iter().enumerate() {
            let query = search.query.clone();
            let (icon, tint) = saved::look(search, p);
            let here = query == self.query;
            // The list writes the search without its repository.
            let whole = hub(cx).read(cx).settings.searches.iter().find(|(n, _)| n == name).map(|(_, s)| &s.query);
            let count = whole.and_then(|q| saved_news::count(self.account, q, self.pulls, cx));
            kept.push(saved::controls(
                row(("saved", i).into(), icon, tint, name.clone().into(), here)
                    .children(count.map(|n| counter(grouped(n), p)))
                    .role(Role::Link)
                    .on_click(cx.listener(move |this, _, window, cx| this.show(query.clone(), window, cx))),
                &saved,
                i,
                here,
                false,
            ));
        }
        let above = self.above.as_ref();
        let site = |icon, name: &'static str, path: &'static str, count: Option<u64>| {
            let (account, repo) = (self.account, self.repo.clone());
            row(path.into(), icon, p.fg_muted, name.into(), false)
                .role(Role::Link)
                .when(path != "labels", |d| d.tooltip(|window, cx| Tooltip::new("Opens github.com").build(window, cx)))
                .children(count.map(|n| counter(grouped(n), p)))
                .on_click(move |_, _, cx| open_list_page(account, &repo, path, cx))
        };
        vstack(0.)
            .w(px(SIDEBAR))
            .h_full()
            .flex_none()
            .p(px(16.))
            .border_r_1()
            .border_color(color(p.border_default))
            .children(items)
            .when(any_saved, |d| d.child(line()).children(kept))
            .child(line())
            .child(site(Octicon::Milestone, "Milestones", "milestones", above.map(|a| a.milestones.total_count)))
            .child(site(Octicon::Tag, "Labels", "labels", above.map(|a| a.labels.total_count)))
            .child(div().flex_1())
            .child(
                row("collapse-sidebar".into(), Octicon::SidebarExpand, p.fg_muted, "Collapse sidebar".into(), false)
                    .role(Role::Button)
                    .on_click(cx.listener(|this, _, _, cx| this.set_sidebar(false, cx))),
            )
    }

    /// The list of an open filter, under the button that belongs to one of `filters`.
    fn open_filter(&self, filters: &[Filter]) -> Option<impl IntoElement + use<>> {
        let (_, picker) = self.picker.as_ref().filter(|(of, _)| filters.contains(of))?;
        Some(deferred(div().absolute().top(px(36.)).right_0().child(picker.clone())).with_priority(2))
    }

    fn filter_menu(&self, filter: Filter, label: &'static str, cx: &mut Context<Self>) -> Div {
        let is_open = self.picker.as_ref().is_some_and(|(of, _)| *of == filter);
        let button = Button::new(label).ghost().font_weight(FontWeight::NORMAL).label(label).dropdown_caret(true);
        div()
            .relative()
            .child(ui::guard_menu_trigger(
                button.on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                    if !ui::take_closed_trigger(e, window, cx) {
                        this.toggle_filter(filter, window, cx);
                    }
                })),
                is_open,
            ))
            .children(self.open_filter(&[filter]))
    }

    fn review_items(&self, cx: &mut Context<Self>) -> impl Fn(PopupMenu) -> PopupMenu + use<> {
        let view = cx.weak_entity();
        let now = terms::values(&self.query, "review").pop();
        move |mut menu| {
            menu = menu.label("Filter by reviews");
            for (value, label) in REVIEWS {
                let view = view.clone();
                let on = now.as_deref() == Some(value);
                menu = menu.item(PopupMenuItem::new(label).checked(on).on_click(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        let new = if on { vec![] } else { vec![terms::term("review", value)] };
                        this.show(terms::set(&this.query, "review", &new), window, cx);
                    });
                }));
            }
            menu
        }
    }

    fn reviews_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let items = self.review_items(cx);
        let button = Button::new("reviews").ghost().font_weight(FontWeight::NORMAL).label("Reviews");
        button.dropdown_caret(true).dropdown_menu(move |menu, _, _| items(menu)).into_any_element()
    }

    /// The filters that have no room of their own.
    fn more_menu(&self, filters: Vec<(Filter, &'static str)>, cx: &mut Context<Self>) -> Div {
        let view = cx.weak_entity();
        let reviews = self.pulls.then(|| self.review_items(cx));
        let list = self.open_filter(&filters.iter().map(|(filter, _)| *filter).collect::<Vec<_>>());
        let on: Vec<_> = filters.iter().map(|(filter, _)| self.is_set(*filter)).collect();
        let button = Button::new("more-filters")
            .ghost()
            .icon(Octicon::KebabHorizontal)
            .tooltip("More filters")
            .accessibility_label("More filters");
        let button = button.dropdown_menu(move |mut menu, _, _| {
            for ((filter, label), on) in filters.iter().zip(&on) {
                let (view, filter) = (view.clone(), *filter);
                menu = menu.item(PopupMenuItem::new(*label).checked(*on).on_click(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.toggle_filter(filter, window, cx));
                }));
            }
            match &reviews {
                Some(reviews) => reviews(menu.separator()),
                None => menu,
            }
        });
        div().relative().child(button).children(list)
    }

    fn sort_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.weak_entity();
        let (by, up) = order(&self.query);
        let button = Button::new("sort").ghost().font_weight(FontWeight::NORMAL);
        button
            .icon(if up { Octicon::SortAsc } else { Octicon::SortDesc })
            .label(SORTS[by].2[usize::from(up)])
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                let item = |label: &'static str, on: bool, by: usize, up: bool| {
                    let view = view.clone();
                    PopupMenuItem::new(label).checked(on).on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| this.show(with_order(&this.query, by, up), window, cx));
                    })
                };
                menu = menu.label("Sort by");
                for (i, sort) in SORTS.iter().enumerate() {
                    menu = menu.item(item(sort.1, i == by, i, up));
                }
                if SORTS[by].0 == BEST {
                    return menu;
                }
                menu = menu.separator().label("Order");
                for (i, label) in SORTS[by].2.into_iter().enumerate() {
                    menu = menu.item(item(label, (i == 1) == up, by, i == 1));
                }
                menu
            })
            .into_any_element()
    }

    /// Two lines for each row, or one.
    fn density_switch(&self, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let now = self.is_compact(cx);
        let half = |id, icon, name: &'static str, compact: bool| {
            let on = compact == now;
            div()
                .id(id)
                .role(Role::RadioButton)
                .aria_label(name)
                .aria_selected(on)
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .when(on, |d| d.bg(color(p.bg_default)).border_1().border_color(color(p.border_default)))
                .tooltip(move |window, cx| Tooltip::new(name).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.set_compact(compact, cx)))
                .child(octicon(icon, p.fg_muted))
        };
        hstack(0.)
            .flex_none()
            .rounded(px(6.))
            .bg(color(p.bg_neutral_muted))
            .child(half("roomy", Octicon::Rows, "Two lines for each", false))
            .child(half("compact", Octicon::ThreeBars, "One line for each", true))
    }

    fn box_head(&self, room: f32, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let now = terms::state(&self.query);
        let state = |id: &'static str, label: &'static str, count: Option<u64>, on: bool| {
            hstack(8.)
                .id(id)
                .role(Role::Tab)
                .aria_label(label)
                .aria_selected(on)
                .h(px(32.))
                .px(px(8.))
                .rounded(px(6.))
                .cursor_pointer()
                .text_color(color(if on { p.fg_default } else { p.fg_muted }))
                .when(on, |d| d.font_weight(FontWeight::SEMIBOLD))
                .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show(terms::with_state(&this.query, id), window, cx);
                }))
                .child(label)
                .children(count.map(|n| counter(grouped(n), p).text_color(color(p.fg_default))))
        };
        // GitHub counts the other states by the exact words.
        let count = |n: Option<u64>, on: bool| match self.is_similar() {
            true => self.total.filter(|_| on),
            false => n,
        };
        let on = now == Some("active");
        let organization = self.above.as_ref().is_some_and(|repo| repo.is_in_organization);
        let active = (!self.pulls && !self.embedded && (organization || on))
            .then(|| state("active", "Active", count(self.active, on), on));
        let room = if active.is_some() { room - ACTIVE_TAB } else { room };
        let is_closed = matches!(now, Some("closed" | "merged"));
        let states = hstack(4.)
            .flex_none()
            .child(state("open", "Open", count(self.open, now == Some("open")), now == Some("open")))
            .children(active)
            .child(state("closed", "Closed", count(self.closed, is_closed), is_closed));
        let (labels, people) = if self.pulls { ("Label", "Assignee") } else { ("Labels", "Assignees") };
        let projects = hub(cx).read(cx).engine.has_scope(self.account, "project") == Some(true);
        let mut menus = vec![
            self.filter_menu(Filter::Author, "Author", cx).into_any_element(),
            self.filter_menu(Filter::Label, labels, cx).into_any_element(),
        ];
        let project = projects.then_some((Filter::Project, "Projects"));
        let (milestone, person) = ((Filter::Milestone, "Milestones"), (Filter::Assignee, people));
        let kind = (!self.pulls).then_some((Filter::Type, "Types"));
        // What doesn't fit goes into a menu of its own.
        let (shown, rest): (Vec<_>, Vec<_>) = if room < ALL_MENUS {
            (vec![], project.into_iter().chain([milestone, person]).chain(kind).collect())
        } else if projects && room < ALL_MENUS + PROJECTS_MENU {
            match kind {
                Some(kind) => (project.into_iter().chain([person]).collect(), vec![milestone, kind]),
                None => (project.into_iter().collect(), vec![milestone, person]),
            }
        } else {
            (project.into_iter().chain([milestone, person]).chain(kind).collect(), vec![])
        };
        let mut reviews = self.pulls && room >= ALL_MENUS;
        for (filter, label) in shown {
            if filter == Filter::Assignee && std::mem::take(&mut reviews) {
                menus.push(self.reviews_menu(cx));
            }
            menus.push(self.filter_menu(filter, label, cx).into_any_element());
        }
        if reviews {
            menus.push(self.reviews_menu(cx));
        }
        if !rest.is_empty() {
            menus.push(self.more_menu(rest, cx).into_any_element());
        }
        hstack(0.)
            .flex_none()
            .h(px(HEAD))
            .px(px(8.))
            .bg(color(p.bg_muted))
            .border_1()
            .border_color(color(p.border_default))
            .rounded_t(px(6.))
            .child(div().mx(px(8.)).child(Many::checkbox(&self.many, None, "", true, cx)))
            .child(states)
            .child(div().flex_1())
            .when(!self.embedded, |d| d.children(menus))
            .when(!self.is_similar(), |d| d.child(self.sort_menu(cx)))
            .child({
                let view = cx.weak_entity();
                shape::menu(&self.shape, self.pulls, false, move |new, _, cx| {
                    let _ = view.update(cx, |this, cx| this.set_shape(new, cx));
                })
            })
            .child(self.density_switch(cx).ml(px(8.)))
    }

    /// The parts of a row's second line, each clickable where github.com's is.
    fn facts(&self, index: usize, item: &ListItem, now: i64, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let link = |id: &'static str, text: String, name: String| {
            div()
                .id((id, index))
                .role(Role::Button)
                .aria_label(name)
                .cursor_pointer()
                .hover(|s| s.text_color(color(p.fg_accent)).underline())
                .child(text)
        };
        let (verb, when) = event(item);
        let ago = if self.pulls { time::ago(when, now) } else { time::short_ago(when, now) };
        let who = match &item.author {
            Some(author) => {
                let id = if author.is_bot() { format!("app/{}", author.login) } else { author.login.clone() };
                link("author", author.name(), format!("Filter by author {}", author.name()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.filter_by("author", &id, window, cx);
                    }))
                    .into_any_element()
            }
            None => "ghost".into_any_element(),
        };
        let role = match &item.author {
            Some(author) if author.is_bot() => Some("Bot"),
            _ => role_name(&item.author_association),
        };
        let opened = hstack(4.)
            .map(|d| {
                if verb == "opened" {
                    d.child(who).child(format!("{verb} {ago}"))
                } else {
                    d.child("by").child(who).child(format!("was {verb} {ago}"))
                }
            })
            .children(role.map(|role| tag(role, p.fg_muted, p.border_default)));
        let mut parts = vec![format!("#{}", item.number).into_any_element(), opened.into_any_element()];
        let extra = self.extras.get(&item.number).filter(|_| self.pulls);
        if let Some(stack) = extra.and_then(|e| e.stack) {
            let text = format!("{}/{}", stack.position, stack.stack.size);
            parts.push(hstack(4.).child(octicon(Octicon::Stack, p.fg_muted)).child(text).into_any_element());
        }
        if let Some((done, all)) = extra.and_then(|e| e.tasks) {
            let icon = if done == all { Octicon::CheckCircle } else { Octicon::Tasklist };
            let text = format!("{done} of {all} tasks");
            parts.push(hstack(4.).child(octicon(icon, p.fg_muted).size(px(14.))).child(text).into_any_element());
        }
        if item.is_blocked() {
            let icon = octicon(Octicon::Blocked, p.fg_danger).size(px(14.));
            parts.push(hstack(4.).text_color(color(p.fg_danger)).child(icon).child("Blocked").into_any_element());
        }
        if let Some(milestone) = &item.milestone {
            let title = milestone.title.clone();
            let text = link("milestone", title.clone(), title);
            let text = text.when(milestone.number != 0, |d| {
                let d = cards::pointed(
                    d,
                    self.account,
                    Subject::Milestone { repo: self.repo.clone(), number: milestone.number },
                );
                crate::bits::leads_to(
                    d,
                    self.account,
                    Route::Milestone { repo: self.repo.clone(), number: milestone.number },
                )
            });
            let icon = octicon(Octicon::Milestone, p.fg_muted).size(px(14.));
            parts.push(hstack(4.).child(icon).child(text).into_any_element());
        }
        let review = item.review_decision.as_deref().and_then(|decision| match decision {
            "REVIEW_REQUIRED" => Some(("Review required", "required")),
            "APPROVED" => Some(("Approved", "approved")),
            "CHANGES_REQUESTED" => Some(("Changes requested", "changes_requested")),
            _ => None,
        });
        if let Some((text, value)) = review {
            let text = link("review", text.into(), format!("Filter by {text}"));
            parts.push(
                text.on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.filter_by("review", value, window, cx);
                }))
                .into_any_element(),
            );
        }
        parts.extend(self.checks(index, item, cx));
        let mut line = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(4.))
            .text_size(px(12.))
            .line_height(px(20.))
            .text_color(color(p.fg_muted));
        for (i, part) in parts.into_iter().enumerate() {
            line = line.children((i > 0).then_some("·")).child(part);
        }
        line
    }

    fn checks(&self, index: usize, item: &ListItem, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = cx.palette();
        let on = self.pulls && self.shape.has(Column::Checks);
        let checks = self.extras.get(&item.number).filter(|_| on)?.checks?;
        let (icon, tint, says) = check_mark(checks.state, p);
        let text = checks.total.map(|all| format!("{}/{all}", checks.passed));
        let base = hstack(4.)
            .id(("checks", index))
            .role(Role::Link)
            .aria_label(text.as_ref().map_or(says.to_string(), |text| format!("{says}: {text}")))
            .cursor_pointer()
            .hover(|s| s.text_color(color(p.fg_accent)));
        let button = match self.route_of(index, PullTab::Checks) {
            Some(route) => crate::bits::link_menu(base, self.account, route),
            None => base,
        }
        .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.open_item(index, PullTab::Checks, e.modifiers().secondary(cx), cx);
        }))
        .child(octicon(icon, tint))
        .children(text.map(|text| div().underline().child(text)));
        Some(button.into_any_element())
    }

    fn labels(&self, index: usize, item: &ListItem, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = cx.palette();
        let shown = if self.shape.has(Column::Labels) { usize::MAX } else { 0 };
        let chips = item.labels.iter().take(shown).enumerate().map(|(i, label)| {
            let name = label.name.clone();
            div()
                .id(SharedString::from(format!("label-{index}-{i}")))
                .role(Role::Button)
                .aria_label(format!("Filter by label {name}"))
                .flex_none()
                .max_w_full()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.filter_by("label", &name, window, cx);
                }))
                .child(cards::pointed(
                    label_chip(label, p),
                    self.account,
                    Subject::Label { repo: self.repo.clone(), name: label.name.clone() },
                ))
                .into_any_element()
        });
        chips.collect()
    }

    /// Links, comments and assignees, below each other in every row.
    fn columns(&self, index: usize, item: &ListItem, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let account = self.account;
        let column = |width: f32| hstack(4.).w(px(width)).flex_none();
        let links = item.links();
        let first = links.nodes.iter().flatten().next();
        let (icon, tint) = link_icon(first, self.is_pull(item.number), p);
        let linked = column(40.).when(links.total_count > 0, |d| {
            let what = if self.is_pull(item.number) { "issues" } else { "pull requests" };
            let name = first.map_or(format!("{} linked {what}", links.total_count), |l| l.title.clone());
            let to = first.map(|l| {
                let kind = if self.is_pull(item.number) { "issues" } else { "pull" };
                format!("https://github.com/{}/{kind}/{}", l.repository.name_with_owner, l.number)
            });
            d.child(
                hstack(4.)
                    .id(("links", index))
                    .role(Role::Link)
                    .aria_label(name.clone())
                    .cursor_pointer()
                    .hover(|s| s.text_color(color(p.fg_accent)))
                    .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
                    .on_click(move |e, _, cx| {
                        cx.stop_propagation();
                        if let Some(url) = &to {
                            open_link(account, url, e.modifiers().secondary(cx), cx);
                        }
                    })
                    .child(octicon(icon, tint))
                    .child(links.total_count.to_string()),
            )
        });
        let comments = item.comment_count();
        let talk =
            column(48.).when(comments > 0, |d| d.child(octicon(Octicon::Comment, p.fg_muted)).child(grouped(comments)));
        // Only as wide as the list needs.
        let people = self.shape.has(Column::Assignees);
        let most = self.items.iter().map(|i| i.assignees.iter().count().min(3)).max().filter(|_| people).unwrap_or(0);
        let faces = item.assignees.iter().take(3).enumerate().map(|(i, who)| {
            let login = who.login.clone();
            let tip = login.clone();
            let pic = div().flex_none().child(avatar(account, &who.avatar_url, 20., cx));
            let pic = if has_profile(&who.login) {
                cards::pointed(pic, account, Subject::Person { login: who.login.clone() })
            } else {
                pic
            };
            div()
                .id(SharedString::from(format!("assignee-{index}-{i}")))
                .role(Role::Button)
                .aria_label(format!("Filter by assignee {login}"))
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(format!("Assigned to {tip}")).build(window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.filter_by("assignee", &login, window, cx);
                }))
                .child(pic)
        });
        let faces: Vec<_> = faces.collect();
        hstack(8.)
            .flex_none()
            .text_size(px(12.))
            .text_color(color(p.fg_muted))
            .when(self.pulls && self.shape.has(Column::Lines), |d| {
                d.child(shape::lines(self.extras.get(&item.number).and_then(|e| e.lines), p))
            })
            .when(self.shape.has(Column::Changed), |d| d.child(shape::changed(&item.updated_at, time::now(), p)))
            .child(linked)
            .when(self.shape.has(Column::Comments), |d| d.child(talk))
            .when(most > 0, |d| d.child(column(most as f32 * 24. - 4.).justify_end().children(faces)))
    }

    fn roomy(&self, index: usize, item: &ListItem, now: i64, cx: &mut Context<Self>) -> Div {
        let title =
            div().max_w_full().text_size(px(16.)).line_height(px(24.)).font_weight(FontWeight::MEDIUM).child(
                crate::bits::code_title_rich(("row-title", index), index as u64, &item.title, None, None, None, cx),
            );
        let labels = self.labels(index, item, cx);
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .gap(px(16.))
            .py(px(10.))
            .child(
                vstack(2.)
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x(px(4.))
                            .child(title)
                            .children(self.many.read(cx).clock(index, cx))
                            .children(self.draft_tag(item, cx.palette()))
                            .children(labels),
                    )
                    .children(self.many.read(cx).refusal(index, cx))
                    .child(self.facts(index, item, now, cx)),
            )
            .child(self.columns(index, item, cx).h(px(24.)))
    }

    fn one_line(&self, index: usize, item: &ListItem, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let who = item.author.as_ref().map_or("ghost".into(), |a| a.name());
        let review = item.review_decision.as_deref().and_then(|decision| match decision {
            "REVIEW_REQUIRED" => Some((Octicon::DotFill, p.fg_attention)),
            "APPROVED" => Some((Octicon::Check, p.fg_success)),
            "CHANGES_REQUESTED" => Some((Octicon::FileDiff, p.fg_danger)),
            _ => None,
        });
        let checks = self.checks(index, item, cx);
        hstack(8.)
            .flex_1()
            .min_w_0()
            .h(px(36.))
            .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(crate::bits::code_title_rich(
                ("row-title-compact", index),
                index as u64,
                &item.title,
                None,
                None,
                None,
                cx,
            )))
            .children(self.many.read(cx).clock(index, cx))
            .children(self.draft_tag(item, p))
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .child(format!("#{} · {who}", item.number)),
            )
            .child(div().flex_1())
            .when(self.pulls, |d| {
                d.child(div().w(px(20.)).flex_none().children(review.map(|(icon, tint)| octicon(icon, tint)))).when(
                    self.shape.has(Column::Checks),
                    |d| {
                        let cell = div().w(px(64.)).flex_none().text_size(px(12.)).text_color(color(p.fg_muted));
                        d.child(cell.children(checks))
                    },
                )
            })
            .child(self.columns(index, item, cx))
    }

    /// Says that a comment of the user's own waits there. "Draft" alone is a state of pull requests.
    fn draft_tag(&self, item: &ListItem, p: &ui::Palette) -> Option<Div> {
        let has = self.drafts.0.contains(&item.number);
        has.then(|| crate::bits::tag("Unsent comment", p.fg_attention, p.border_attention_emphasis))
    }

    fn row(&mut self, index: usize, now: i64, cx: &mut Context<Self>) -> AnyElement {
        self.load_more(index, cx);
        let Some(item) = self.items.get(index) else { return Empty.into_any_element() };
        let p = cx.palette();
        let selected = self.selected == Some(index);
        let last = index + 1 == self.items.len();
        let (icon, tint) = state_icon(item, self.is_pull(item.number), p);
        let compact = self.is_compact(cx) && self.many.read(cx).refusal(index, cx).is_none();
        let content = if compact { self.one_line(index, item, cx) } else { self.roomy(index, item, now, cx) };
        let account = self.account;
        let item_route = self.route_of(index, PullTab::Conversation);
        let base_row = div()
            .id(("item", index))
            .role(Role::ListItem)
            .aria_label(format!("#{} {}", item.number, item.title))
            .aria_selected(selected)
            .relative()
            .w_full()
            .flex()
            .gap(px(8.))
            .px(px(16.))
            .when(!last, |d| d.border_b_1().border_color(color(p.border_muted)))
            .when(selected, |d| {
                let bar = div().absolute().left_0().top_0().bottom_0().w(px(2.));
                d.bg(color(p.control_transparent_bg_selected)).child(bar.bg(color(p.border_accent_emphasis)))
            })
            .group("many-row")
            .when(self.many.read(cx).chosen(index), |d| d.bg(color(p.bg_accent_muted)))
            .when(self.many.read(cx).faded(index, terms::state(&self.query)), |d| d.opacity(0.5))
            .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
            .cursor_pointer();
        let row = match item_route {
            Some(route) => crate::bits::link_menu(base_row, account, route),
            None => base_row,
        }
        .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
            this.focus.clone().focus(window, cx);
            this.open_item(index, PullTab::Conversation, e.modifiers().secondary(cx), cx);
        }))
        .child(div().flex_none().pt(px(if compact { 10. } else { 14. })).child(Many::checkbox(
            &self.many,
            Some(index),
            &item.title,
            selected,
            cx,
        )))
        .child(div().flex_none().pt(px(if compact { 10. } else { 14. })).child(octicon(icon, tint)))
        .child(content);
        // Room for the frame, which is drawn over the rows.
        div()
            .w_full()
            .px(px(1.))
            .when(last, |d| d.pb(px(1.)))
            .children(self.heads.get(&index).map(|head| shape::head_line(head, self.grows(), p)))
            .child(row)
            .children(self.foot(cx).filter(|_| last))
            .into_any_element()
    }

    /// The sides and the bottom of the box. It ends where the rows do, or where there is no
    /// more room for them. Rows can wrap, so that's only known once the list has its layout.
    fn frame(&self, line: Hsla) -> impl IntoElement + use<> {
        let (list, last) = (self.list.clone(), self.items.len().saturating_sub(1));
        let draw = move |mut bounds: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
            if list.max_offset_for_scrollbar().y <= px(0.)
                && let Some(row) = list.bounds_for_item(last)
            {
                bounds.size.height = (row.bottom() - bounds.top()).min(bounds.size.height);
            }
            let round = Corners { bottom_left: px(6.), bottom_right: px(6.), ..Default::default() };
            let sides = Edges { top: px(0.), left: px(1.), right: px(1.), bottom: px(1.) };
            window.paint_quad(quad(bounds, round, transparent_black(), sides, line, BorderStyle::Solid));
        };
        canvas(|_, _, _| (), draw).absolute().inset_0()
    }

    /// The box while it has no rows.
    fn blank(&self, inner: impl IntoElement, cx: &App) -> Div {
        let p = cx.palette();
        div()
            .flex_none()
            .h(px(240.))
            .flex()
            .items_center()
            .justify_center()
            .border_x_1()
            .border_b_1()
            .border_color(color(p.border_default))
            .rounded_b(px(6.))
            .child(inner)
    }

    fn head_section(&self, room: f32, pinned: Option<Div>, window: &Window, cx: &mut Context<Self>) -> Div {
        page_column(window)
            .debug_selector(|| "repo-list-head".into())
            .flex_none()
            .pt(px(24.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .when(!self.embedded, |d| d.child(self.heading_row(window, cx)))
            .children(pinned)
            .when(!self.embedded, |d| d.child(self.search_bar(window, cx)))
            .children(self.local.panel(self.account, cx))
            .children(self.similar.note(&self.query, self.exact, cx))
            .children(self.many.read(cx).bar(cx))
            .child(if self.many.read(cx).any() {
                self.many.clone().into_any_element()
            } else {
                self.box_head(room, cx).into_any_element()
            })
    }

    fn body(&self, room: f32, page_mode: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        if !self.items.is_empty() {
            let (now, view) = (time::now(), cx.entity());
            let total = self.items.len();
            let head_flag = self.has_list_head;
            let rows = list(self.list.clone(), move |i, window, cx| {
                view.update(cx, |this, cx| {
                    if head_flag {
                        if i == 0 {
                            let tall = window.viewport_size().height >= px(700.);
                            let pinned = (this.allow_pinned && !this.embedded && !this.pulls && tall)
                                .then(|| this.pinned(time::now(), cx))
                                .flatten();
                            return div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .child(this.head_section(room, pinned, window, cx))
                                .into_any_element();
                        }
                        let idx = i - 1;
                        let last = idx + 1 == total;
                        let row = this.row(idx, now, cx);
                        return div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .when(last, |d| d.pb(px(24.)))
                            .child(
                                page_column(window)
                                    .debug_selector(move || format!("repo-list-row-{idx}"))
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .flex_col()
                                            .border_x_1()
                                            .border_color(color(p.border_default))
                                            .when(last, |d| d.border_b_1().rounded_b(px(6.)))
                                            .overflow_hidden()
                                            .child(row),
                                    ),
                            )
                            .into_any_element();
                    }
                    this.row(i, now, cx)
                })
            });
            let items = div()
                .id("items")
                .role(Role::List)
                .aria_label(if self.embedded {
                    "Issues and pull requests"
                } else if self.pulls {
                    "Pull requests"
                } else {
                    "Issues"
                })
                .relative()
                .flex_1()
                .min_h_0()
                .when(!page_mode, |d| d.rounded_b(px(6.)))
                .overflow_hidden()
                .child(rows.size_full())
                .when(!page_mode, |d| d.child(self.frame(color(p.border_default))))
                .child(Scrollbar::vertical(&self.list));
            let column = if page_mode {
                div().flex_1().min_h_0().flex().flex_col()
            } else {
                page_column(window).flex_1().min_h_0().pb(px(24.)).flex().flex_col()
            };
            return column.child(items).into_any_element();
        }
        let state = hub(cx).read(cx).engine.page_state(self.account, &self.first_key);
        let offline = hub(cx).read(cx).engine.status(self.account).health == sync::Health::Offline;
        let inner = if let Some(error) = state.error {
            let again = Button::new("try-again").small().label("Try again");
            vstack(10.)
                .items_center()
                .child(crate::refused::failed(self.account, &error, Octicon::Alert, cx))
                .child(again.on_click(cx.listener(|this, _, _, cx| this.load(Some(0), cx))))
                .into_any_element()
        } else if offline && self.loaded == 0 {
            crate::refused::failed(
                self.account,
                "You're offline. Nothing saved for this page yet.",
                Octicon::CloudOffline,
                cx,
            )
            .into_any_element()
        } else if self.loaded == 0 || state.loading {
            return page_column(window)
                .flex_1()
                .min_h_0()
                .pb(px(24.))
                .child(
                    div()
                        .w_full()
                        .rounded_b(px(6.))
                        .border_l_1()
                        .border_r_1()
                        .border_b_1()
                        .border_color(color(p.border_default))
                        .overflow_hidden()
                        .child(crate::bits::outline_rows(6, 58., p)),
                )
                .into_any_element();
        } else {
            let what = if self.embedded {
                "issues or pull requests"
            } else if self.pulls {
                "pull requests"
            } else {
                "issues"
            };
            vstack(4.)
                .items_center()
                .child(heading("No results"))
                .child(div().text_color(color(p.fg_muted)).child(format!("No {what} match this search.")))
                .into_any_element()
        };
        page_column(window).child(self.blank(inner, cx)).into_any_element()
    }
}

impl Render for RepoList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Something may have changed while another page was in front.
        let away = self.seen.elapsed() > std::time::Duration::from_secs(70);
        self.seen = std::time::Instant::now();
        if (std::mem::take(&mut self.stale) || away) && !self.many.read(cx).busy() {
            cx.defer_in(window, |this, _, cx| {
                if !this.many.read(cx).busy() {
                    this.load(Some(5), cx)
                }
            });
        }
        if self.drafts.1.is_none_or(|at| at.elapsed() > std::time::Duration::from_secs(1)) {
            let found = crate::drafts_page::numbers(&hub(cx).read(cx).store, self.account, &self.repo);
            if found != self.drafts.0 {
                self.list.remeasure();
            }
            self.drafts = (found, Some(std::time::Instant::now()));
        }
        self.look_ahead(cx);
        let p = cx.palette();
        let sidebar = !self.embedded && self.has_sidebar(window);
        let room = f32::from(window.viewport_size().width - gutter(window) * 2.) - if sidebar { SIDEBAR } else { 0. };
        let tall = window.viewport_size().height >= px(700.);
        let pinned = (self.allow_pinned && !self.embedded && !self.pulls && tall)
            .then(|| self.pinned(time::now(), cx))
            .flatten();
        let page_mode =
            !self.embedded && crate::bits::lists_as_page(cx) && !self.many.read(cx).any() && !self.items.is_empty();
        self.sync_list_head(page_mode);
        let main = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .when(!page_mode, |d| d.child(self.head_section(room, pinned, window, cx)))
            .child(self.body(room, page_mode, window, cx));
        Many::keys(&self.many, div().id("repo-list"), self.selected, cx)
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .bg(color(p.bg_default))
            .on_action(cx.listener(|this, _: &TogglePeek, window, cx| {
                if !this.focus.is_focused(window) {
                    return cx.propagate();
                }
                this.selected = this.selected.or((!this.items.is_empty()).then_some(0));
                let at = this.selected.map(|at| (this.account, this.route_of(at, PullTab::Conversation)));
                this.peek.toggle(at, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ClosePeek, _, cx| match this.peek.close() {
                true => cx.notify(),
                false => cx.propagate(),
            }))
            .on_action(cx.listener(|this, _: &PeekDown, _, cx| {
                if !this.peek.scroll(true, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &PeekUp, _, cx| {
                if !this.peek.scroll(false, cx) {
                    cx.propagate();
                }
            }))
            .on_action(
                cx.listener(|this, _: &crate::keys::FirstRow, _, cx| this.step(crate::keys::Movement::First, cx)),
            )
            .on_action(cx.listener(|this, _: &crate::keys::LastRow, _, cx| this.step(crate::keys::Movement::Last, cx)))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.step(crate::keys::Movement::Step(1), cx)))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.step(crate::keys::Movement::Step(-1), cx)))
            .on_action(cx.listener(|this, _: &Open, _, cx| {
                if let Some(at) = this.selected {
                    this.open_item(at, PullTab::Conversation, false, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenBackground, _, cx| {
                if let Some(at) = this.selected {
                    this.open_item(at, PullTab::Conversation, true, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.input.update(cx, |input, cx| input.focus(window, cx));
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FocusList, window, cx| this.stop_typing(window, cx)))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.load(Some(0), cx)))
            .when(sidebar, |d| d.child(self.sidebar(cx)))
            .child(main)
            .children(self.peek.view())
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn the_order_is_part_of_the_search() {
        assert_eq!((order("state:open"), order("sort:updated-desc a"), order("sort:comments-asc")), {
            ((0, false), (1, false), (2, true))
        });
        assert_eq!(order("sort:sideways"), (0, false));
        assert_eq!(with_order("a sort:updated-desc", 0, false), "a");
        assert_eq!((with_order("a", 3, true), order("sort:relevance-desc").0), ("a sort:relevance".into(), 3));
        assert_eq!(with_order("a sort:updated-desc b", 2, true), "a b sort:comments-asc");
        for (by, sort) in SORTS.iter().enumerate() {
            assert_eq!(order(&with_order("a", by, true)), (by, sort.0 != BEST));
        }
    }

    #[test]
    fn says_what_happened_last() {
        let item = |state: &str| ListItem {
            state: state.into(),
            created_at: "1".into(),
            closed_at: Some("2".into()),
            merged_at: Some("3".into()),
            ..Default::default()
        };
        assert_eq!(event(&item("OPEN")), ("opened", "1"));
        assert_eq!(event(&item("CLOSED")), ("closed", "2"));
        assert_eq!(event(&item("MERGED")), ("merged", "3"));
    }
}

#[cfg(test)]
mod saved_checks {
    use super::*;
    use core::prelude::v1::test;

    #[gpui_kit::test]
    fn move_past_next_visible_search(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        let head = "# keep this\n[searches]\n";
        let a = "a = 'repo:a/b first'\n";
        let b = "b = 'repo:c/d hidden'\n";
        let c = "c = 'repo:a/b second'\n";
        let d = "d = 'repo:c/d last'\n";
        std::fs::write(&file, format!("{head}{a}{b}{c}{d}")).unwrap();
        crate::code::testing::install(dir.path(), cx);
        let page = cx.add_window(|window, cx| RepoList::new(1, "a/b".into(), "first", false, window, cx));
        page.update(cx, |page, _, cx| {
            let list = page.saved_searches(cx);
            assert_eq!(list.len(), 2);
            saved::move_past(&list[0].0, &list[1].0, true, cx);
        })
        .unwrap();
        assert_eq!(std::fs::read_to_string(file).unwrap(), format!("{head}{b}{c}{a}{d}"));
    }

    #[gpui_kit::test]
    fn page_mode_keeps_the_header_and_rows_in_the_same_column(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        crate::code::testing::install(dir.path(), cx);
        let (page, vcx) = cx.add_window_view(|window, cx| RepoList::new(1, "a/b".into(), "is:open", false, window, cx));
        page.update(vcx, |page, cx| {
            page.items = (1..=3)
                .map(|n| ListItem {
                    number: n,
                    title: format!("Issue {n}"),
                    state: "OPEN".into(),
                    ..Default::default()
                })
                .collect();
            let rows = page
                .items
                .iter()
                .map(|item| crate::many::plan::Target {
                    repo: page.repo.clone(),
                    number: item.number,
                    open: true,
                    ..Default::default()
                })
                .collect();
            page.many.update(cx, |many, _| many.set_rows(rows));
            page.keys.clear();
            page.list.reset(page.items.len());
        });
        for _ in 0..3 {
            vcx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
            vcx.run_until_parked();
        }
        let head = vcx.debug_bounds("repo-list-head").expect("list header is drawn");
        let row = vcx.debug_bounds("repo-list-row-0").expect("list row is drawn");
        assert_eq!(head.origin.x, row.origin.x);
        assert_eq!(head.size.width, row.size.width);
    }

    #[gpui_kit::test]
    fn switching_view_lists_mode_preserves_scroll_position(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        crate::code::testing::install(dir.path(), cx);
        let page = cx.add_window(|window, cx| RepoList::new(1, "a/b".into(), "is:open", false, window, cx));
        page.update(cx, |page, _, _| {
            page.items = (1..=10)
                .map(|n| ListItem {
                    number: n,
                    title: format!("Issue {n}"),
                    state: "OPEN".into(),
                    ..Default::default()
                })
                .collect();
            page.list.reset(page.items.len());
            page.list.scroll_to(ListOffset { item_ix: 4, offset_in_item: px(12.) });

            page.sync_list_head(true);
            assert_eq!(page.list.item_count(), 11);
            assert_eq!(page.list.logical_scroll_top().item_ix, 5);

            page.sync_list_head(false);
            assert_eq!(page.list.item_count(), 10);
            assert_eq!(page.list.logical_scroll_top().item_ix, 4);
        })
        .unwrap();
    }
}
