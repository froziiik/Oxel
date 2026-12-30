//! Branches and tags pages.

use std::{collections::HashSet, rc::Rc};

use github::{
    code::{GqlBranch, GqlBranchesData, TagItem},
    editing::Branch,
    models::Repository,
};
use gpui_kit::{prelude::*, *};
use store::Change;
use sync::{Priority, Want, code as wants, releases::ReleaseChange, transfers::Wanted};
use ui::{ActiveLook, Button, ButtonVariants, Input, InputEvent, InputState, Octicon, Tooltip, color, octicon, time};

use super::{FRESH, Leave, Refresh, default_branch::Renamed, page_heading, releases_or_tags, short_sha, state_box};
use crate::{
    Page, Route,
    bits::{counter, hstack, icon_button, page_column, row_height, tag, vstack},
    branch_rules::{self, Why},
    cards::{self, Subject},
    hub,
    releases::{ask, can_write, new_tag},
};

const STALE_SECONDS: i64 = 90 * 86_400;

// ---------------------------------------------------------------------------
// BranchesPage
// ---------------------------------------------------------------------------

pub struct BranchesPage {
    pub(super) account: u64,
    pub(super) repo: String,
    keys: HashSet<String>,
    pub(super) repo_info: Option<Repository>,
    pub(super) default_branch: String,
    pub(super) branches: Vec<GqlBranch>,
    pub(super) protected: HashSet<String>,
    /// Names and commits of the branches that were deleted here, for bringing them back.
    pub(super) deleted: Vec<(String, String)>,
    /// The default branch's new name, given here.
    pub(super) renamed: Option<Renamed>,
    filter: Entity<InputState>,
    focus: FocusHandle,
}

impl BranchesPage {
    pub fn new(account: u64, repo: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter branches…"));
        cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();

        let hub = hub(cx).clone();
        cx.subscribe(&hub, |this, _, change: &Change, cx| match change {
            Change::Page(acc, key) if *acc == this.account && this.keys.contains(key) => this.reload(cx),
            Change::Outbox(acc) if *acc == this.account => this.follow_rename(cx),
            Change::Image(_) => cx.notify(),
            _ => {}
        })
        .detach();

        let default_branch = hub.read(cx).default_branch(account, &repo).unwrap_or_default();
        let mut this = Self {
            account,
            repo,
            keys: HashSet::new(),
            repo_info: None,
            default_branch,
            branches: vec![],
            protected: HashSet::new(),
            deleted: vec![],
            renamed: None,
            filter,
            focus: cx.focus_handle(),
        };
        this.reload(cx);
        this.ask(FRESH, cx);
        this
    }

    fn want(&mut self, want: Want, max_age: u64, cx: &App) {
        self.keys.insert(want.key());
        hub(cx).read(cx).engine.want(self.account, want, Priority::Now, max_age);
    }

    fn ask(&mut self, max_age: u64, cx: &App) {
        self.want(wants::repository(&self.repo), FRESH, cx);
        let base = if self.default_branch.is_empty() { "HEAD" } else { &self.default_branch };
        self.want(wants::branches(&self.repo, base), max_age, cx);
        self.want(wants::branches_rest_page(&self.repo), max_age, cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let store = hub(cx).read(cx).store.clone();
        let prev_default = self.default_branch.clone();
        let repo_key = wants::repository(&self.repo).key();
        self.repo_info = store.page_as(self.account, &repo_key).ok().flatten();
        if let Some(info) = &self.repo_info
            && !info.default_branch.is_empty()
            && self.default_branch.is_empty()
        {
            self.default_branch = info.default_branch.clone();
        }
        if prev_default != self.default_branch && !prev_default.is_empty() {
            self.want(wants::branches(&self.repo, &self.default_branch), FRESH, cx);
        }

        let base = if self.default_branch.is_empty() { "HEAD" } else { &self.default_branch };
        let key = wants::branches(&self.repo, base).key();
        if let Ok(Some(data)) = store.page_as::<GqlBranchesData>(self.account, &key)
            && let Some(repo) = data.repository
        {
            if let Some(def) = repo.default_branch_ref
                && !def.name.is_empty()
            {
                self.default_branch = def.name;
            }
            self.branches = repo.refs.nodes;
        }
        let key = wants::branches_rest_page(&self.repo).key();
        if let Ok(Some(list)) = store.page_as::<Vec<Branch>>(self.account, &key) {
            self.protected = list.into_iter().filter(|b| b.protected).map(|b| b.name).collect();
        }
        self.follow_rename(cx);
        cx.notify();
    }

    fn branch_row(&self, b: &GqlBranch, idx: usize, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let account = self.account;
        let is_default = b.name == self.default_branch;
        let code_route = Route::Code { repo: self.repo.clone(), rev: b.name.clone(), path: String::new() };
        let cmp_route =
            Route::Compare { repo: self.repo.clone(), range: format!("{}...{}", self.default_branch, b.name) };
        let when = b.target.as_ref().map(|t| time::ago(&t.committed_date, now)).unwrap_or_default();
        let author = b
            .target
            .as_ref()
            .and_then(|t| t.author.as_ref())
            .and_then(|a| a.user.as_ref().map(|u| u.login.as_str()).filter(|s| !s.is_empty()).or(Some(a.name.as_str())))
            .unwrap_or("");
        // Note: GraphQL compare(headRef: default) returns aheadBy = default ahead of branch (= branch behind),
        // behindBy = default behind branch (= branch ahead).
        let (ahead, behind) = b.compare.as_ref().map_or((0, 0), |c| (c.behind_by, c.ahead_by));
        let max_bar = ahead.max(behind).max(1) as f32;
        let behind_w = (behind as f32 / max_bar * 48.).min(48.);
        let ahead_w = (ahead as f32 / max_bar * 48.).min(48.);
        let pr = b.associated_pull_requests.nodes.first();

        hstack(12.)
            .id(("branch", idx))
            .role(Role::ListItem)
            .aria_label(b.name.clone())
            .w_full()
            .px(px(16.))
            .min_h(row_height(56., 44., cx))
            .border_b_1()
            .border_color(color(p.border_muted))
            .child(
                vstack(2.)
                    .flex_1()
                    .min_w_0()
                    .child(
                        hstack(8.)
                            .child(
                                div()
                                    .id(("branch-name", idx))
                                    .role(Role::Link)
                                    .aria_label(format!("Browse branch {}", b.name))
                                    .px(px(6.))
                                    .py(px(1.))
                                    .rounded(px(4.))
                                    .bg(color(p.bg_accent_muted))
                                    .text_color(color(p.fg_accent))
                                    .font_family(cx.look().code_font.clone())
                                    .text_size(px(12.))
                                    .hover(|s| s.underline())
                                    .child({
                                        let url: SharedString = code_route.url().into();
                                        let range = 0..b.name.len();
                                        let r = code_route.clone();
                                        ui::RichText::plain(("branch-text", idx), idx as u64, b.name.clone())
                                            .with_links(
                                                std::rc::Rc::from([(range, url)]),
                                                std::rc::Rc::new(move |_, background, _, cx| {
                                                    let r = r.clone();
                                                    hub(cx)
                                                        .clone()
                                                        .update(cx, |h, cx| h.open(account, r, background, cx));
                                                }),
                                            )
                                    }),
                            )
                            .when(is_default, |d| d.child(tag("Default", p.fg_muted, p.border_default)))
                            .when(self.protected.contains(&b.name), |d| {
                                let (repo, name) = (self.repo.clone(), b.name.clone());
                                d.child(
                                    div()
                                        .id(("protected", idx))
                                        .role(Role::Button)
                                        .aria_label(format!("Rules of {name}"))
                                        .cursor_pointer()
                                        .tooltip(|w, cx| Tooltip::new("Why can't I push?").build(w, cx))
                                        .on_click(move |_, window, cx| {
                                            branch_rules::open(account, &repo, &name, Why::Push(vec![]), window, cx)
                                        })
                                        .child(octicon(Octicon::ShieldLock, p.fg_muted)),
                                )
                            }),
                    )
                    .child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(if author.is_empty() {
                        format!("Updated {when}")
                    } else {
                        format!("Updated {when} by {author}")
                    })),
            )
            .when(!is_default, |d| {
                d.child(
                    hstack(6.)
                        .flex_none()
                        .w(px(150.))
                        .justify_center()
                        .text_size(px(12.))
                        .text_color(color(p.fg_muted))
                        .child(
                            hstack(4.)
                                .w(px(68.))
                                .justify_end()
                                .child(behind.to_string())
                                .child(div().w(px(behind_w)).h(px(4.)).rounded_l(px(2.)).bg(color(p.fg_muted))),
                        )
                        .child(div().w(px(1.)).h(px(14.)).bg(color(p.border_default)))
                        .child(
                            hstack(4.)
                                .w(px(68.))
                                .child(div().w(px(ahead_w)).h(px(4.)).rounded_r(px(2.)).bg(color(p.fg_success)))
                                .child(ahead.to_string()),
                        ),
                )
            })
            .child(div().flex().flex_none().justify_end().w(px(84.)).when_some(pr, |d, pr| {
                let pr_route = Route::pull(&self.repo, pr.number);
                let (icon, tint) = match pr.state.as_str() {
                    "MERGED" => (Octicon::GitMerge, p.fg_done),
                    "CLOSED" => (Octicon::GitPullRequestClosed, p.fg_closed),
                    _ if pr.is_draft => (Octicon::GitPullRequestDraft, p.fg_muted),
                    _ => (Octicon::GitPullRequest, p.fg_open),
                };
                d.child(
                    hstack(4.)
                        .id(("branch-pr", idx))
                        .role(Role::Link)
                        .aria_label(format!("Pull request #{}", pr.number))
                        .px(px(8.))
                        .py(px(2.))
                        .rounded_full()
                        .border_1()
                        .border_color(color(p.border_default))
                        .text_size(px(12.))
                        .cursor_pointer()
                        .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                        .on_click(move |e, _, cx| {
                            let r = pr_route.clone();
                            hub(cx).clone().update(cx, |h, cx| h.open(account, r, e.modifiers().secondary(cx), cx));
                        })
                        .child(octicon(icon, tint).size(px(14.)))
                        .child(format!("#{}", pr.number)),
                )
            }))
            .when(!is_default && !self.default_branch.is_empty(), |d| {
                d.child(Button::new(("cmp-branch", idx)).small().ghost().label("Compare").on_click(move |e, _, cx| {
                    let r = cmp_route.clone();
                    hub(cx).clone().update(cx, |h, cx| h.open(account, r, e.modifiers().secondary(cx), cx));
                }))
            })
            .when(self.may_change(cx), |d| d.child(self.branch_menu(&b.name, idx, cx.weak_entity())))
            .into_any_element()
    }
}

impl Focusable for BranchesPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for BranchesPage {
    fn title(&self, _: &App) -> SharedString {
        format!("Branches · {}", self.repo.split('/').next_back().unwrap_or(&self.repo)).into()
    }

    fn heading(&self, _: &App) -> SharedString {
        format!("{} · Branches", self.repo.replace('/', " / ")).into()
    }

    fn icon(&self, cx: &App) -> (Octicon, u32) {
        (Octicon::GitBranch, cx.palette().fg_muted)
    }

    fn route(&self) -> Option<Route> {
        Some(Route::Branches(self.repo.clone()))
    }
}

impl Render for BranchesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let needle = self.filter.read(cx).value().to_lowercase();
        let now = time::now();

        let filtered: Vec<&GqlBranch> =
            self.branches.iter().filter(|b| needle.is_empty() || b.name.to_lowercase().contains(&needle)).collect();

        let me = hub(cx).read(cx).accounts.iter().find(|a| a.id == self.account).map(|a| a.login.clone());
        let is_mine = |b: &GqlBranch| {
            let author = b.target.as_ref().and_then(|t| t.author.as_ref()?.user.as_ref().map(|u| u.login.clone()));
            me.is_some() && author == me
        };
        let (mut default_list, mut my_list, mut active_list, mut stale_list) = (vec![], vec![], vec![], vec![]);
        for b in filtered {
            if b.name == self.default_branch {
                default_list.push(b);
            } else {
                let stale = b
                    .target
                    .as_ref()
                    .and_then(|t| time::parse(&t.committed_date))
                    .is_some_and(|ts| now - ts > STALE_SECONDS);
                if is_mine(b) {
                    my_list.push(b);
                } else if stale {
                    stale_list.push(b);
                } else {
                    active_list.push(b);
                }
            }
        }

        let rows = |items: &[&GqlBranch], from: usize, cx: &mut Context<Self>| -> Vec<AnyElement> {
            items.iter().enumerate().map(|(i, b)| self.branch_row(b, from + i, now, cx)).collect()
        };
        let section = |title: &'static str, count: usize, rows: Vec<AnyElement>| -> Option<AnyElement> {
            (count > 0).then(|| {
                vstack(0.)
                    .mb(px(16.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color(p.border_default))
                    .overflow_hidden()
                    .child(
                        div()
                            .px(px(16.))
                            .py(px(9.))
                            .bg(color(p.bg_muted))
                            .border_b_1()
                            .border_color(color(p.border_default))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(hstack(8.).child(title).child(counter(count, p))),
                    )
                    // The last line lies under the box's own.
                    .child(vstack(0.).w_full().mb(px(-1.)).children(rows))
                    .into_any_element()
            })
        };

        let mut lists = vec![section("Default", default_list.len(), rows(&default_list, 0, cx))];
        let gone: Vec<_> = self.deleted_rows(cx).into_iter().map(IntoElement::into_any_element).collect();
        lists.push(section("Deleted just now", gone.len(), gone));
        for (title, items, from) in [
            ("Your branches", &my_list, 1000),
            ("Active branches", &active_list, 2000),
            ("Stale branches", &stale_list, 3000),
        ] {
            lists.push(section(title, items.len(), rows(items, from, cx)));
        }
        let lists: Vec<AnyElement> = lists.into_iter().flatten().collect();

        let body: AnyElement = if self.branches.is_empty() {
            let base = if self.default_branch.is_empty() { "HEAD" } else { &self.default_branch };
            let key = wants::branches(&self.repo, base).key();
            let state = hub(cx).read(cx).engine.page_state(self.account, &key);
            let view = cx.weak_entity();
            state_box(
                self.account,
                &state,
                "No branches found.",
                Rc::new(move |cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.ask(0, cx);
                        cx.notify();
                    });
                }),
                cx,
            )
        } else {
            div()
                .id("branches-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pt(px(8.))
                .pb(px(32.))
                .child(
                    page_column(window)
                        .child(
                            hstack(8.)
                                .mb(px(16.))
                                .child(
                                    div().flex_1().child(
                                        Input::new(&self.filter)
                                            .aria_label("Filter branches")
                                            .prefix(octicon(Octicon::Search, p.fg_muted)),
                                    ),
                                )
                                .when(self.may_change(cx), |d| d.child(self.new_branch_button(cx))),
                        )
                        .children(self.renamed_bar(cx))
                        .children(lists),
                )
                .into_any_element()
        };

        div()
            .id("branches-page")
            .key_context("Code")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(color(p.bg_default))
            .on_action(cx.listener(|this, _: &Leave, window, cx| this.focus.clone().focus(window, cx)))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                this.ask(0, cx);
                cx.notify();
            }))
            .child(page_heading("Branches", "", window, cx))
            .child(body)
    }
}

// ---------------------------------------------------------------------------
// TagsPage
// ---------------------------------------------------------------------------

pub struct TagsPage {
    account: u64,
    repo: String,
    keys: HashSet<String>,
    repo_info: Option<Repository>,
    tags: Vec<TagItem>,
    shown: Vec<usize>,
    filter: Entity<InputState>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

impl TagsPage {
    pub fn new(account: u64, repo: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter tags…"));
        cx.subscribe(&filter, |this: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.filter_tags(cx);
                cx.notify();
            }
        })
        .detach();

        let hub = hub(cx).clone();
        cx.subscribe(&hub, |this, _, change: &Change, cx| match change {
            Change::Page(acc, key) if *acc == this.account && this.keys.contains(key) => this.reload(cx),
            _ => {}
        })
        .detach();

        let mut this = Self {
            account,
            repo,
            keys: HashSet::new(),
            repo_info: None,
            tags: vec![],
            shown: vec![],
            filter,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
        };
        this.reload(cx);
        this.ask(FRESH, cx);
        this
    }

    fn want(&mut self, want: Want, max_age: u64, cx: &App) {
        self.keys.insert(want.key());
        hub(cx).read(cx).engine.want(self.account, want, Priority::Now, max_age);
    }

    fn ask(&mut self, max_age: u64, cx: &App) {
        self.want(wants::repository(&self.repo), FRESH, cx);
        self.want(wants::tags(&self.repo), max_age, cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let store = hub(cx).read(cx).store.clone();
        let repo_key = wants::repository(&self.repo).key();
        self.repo_info = store.page_as(self.account, &repo_key).ok().flatten();
        let key = wants::tags(&self.repo).key();
        if let Ok(Some(list)) = store.list::<TagItem>(self.account, &key) {
            self.tags = list;
        }
        self.filter_tags(cx);
        cx.notify();
    }

    fn filter_tags(&mut self, cx: &App) {
        let needle = self.filter.read(cx).value().to_lowercase();
        self.shown = self
            .tags
            .iter()
            .enumerate()
            .filter(|(_, t)| needle.is_empty() || t.name.to_lowercase().contains(&needle))
            .map(|(i, _)| i)
            .collect();
    }

    fn tag_row(&self, i: usize, t: &TagItem, last: bool, writable: bool, cx: &App) -> AnyElement {
        let p = cx.palette();
        let account = self.account;
        let code_route = Route::Code { repo: self.repo.clone(), rev: t.name.clone(), path: String::new() };
        let commit_route = Route::Commit { repo: self.repo.clone(), sha: t.commit.sha.clone() };
        let zip = Wanted::code(&self.repo, &t.name, true);
        let gone = t.name.clone();
        hstack(10.)
            .id(("tag-row", i))
            .role(Role::ListItem)
            .aria_label(t.name.clone())
            .w_full()
            .px(px(16.))
            .h(row_height(48., 36., cx))
            .when(!last, |d| d.border_b_1().border_color(color(p.border_muted)))
            .child(octicon(Octicon::Tag, p.fg_muted))
            .child(
                div()
                    .id(("tag-open", i))
                    .role(Role::Link)
                    .aria_label(format!("Browse tag {}", t.name))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .hover(|s| s.text_color(color(p.fg_link)))
                    .on_click(move |e, _, cx| {
                        let r = code_route.clone();
                        hub(cx).clone().update(cx, |h, cx| h.open(account, r, e.modifiers().secondary(cx), cx));
                    })
                    .child(t.name.clone()),
            )
            .child(div().flex_1())
            .child(cards::pointed(
                div()
                    .id(("tag-sha", i))
                    .role(Role::Link)
                    .aria_label(format!("Commit {}", short_sha(&t.commit.sha)))
                    .font_family(cx.look().code_font.clone())
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .cursor_pointer()
                    .hover(|s| s.text_color(color(p.fg_link)))
                    .on_click(move |e, _, cx| {
                        let r = commit_route.clone();
                        hub(cx).clone().update(cx, |h, cx| h.open(account, r, e.modifiers().secondary(cx), cx));
                    })
                    .child(short_sha(&t.commit.sha).to_string()),
                account,
                Subject::Commit { repo: self.repo.clone(), rev: t.commit.sha.clone() },
            ))
            .child(
                Button::new(("tag-zip", i))
                    .small()
                    .ghost()
                    .icon(Octicon::Download)
                    .label("zip")
                    .tooltip("Save to Downloads")
                    .on_click(move |_, _, cx| {
                        hub(cx).read(cx).engine.download(account, zip.clone());
                    }),
            )
            .when(writable, |d| {
                let repo = self.repo.clone();
                let delete = icon_button(("tag-delete", i), Octicon::Trash, "Delete the tag", p);
                d.child(delete.on_click(move |_, window, cx| {
                    let change = ReleaseChange::DeleteTag { tag: gone.clone() };
                    let text = "The commit it marks stays. A release of this tag becomes a draft.".into();
                    let ways = vec![("Delete tag", change)];
                    ask(format!("Delete the tag {gone}?"), text, ways, (account, repo.clone()), window, cx);
                }))
            })
            .into_any_element()
    }
}

impl Focusable for TagsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for TagsPage {
    fn scroll_top(&self, _: &App) -> Option<Pixels> {
        Some(-self.scroll.0.borrow().base_handle.offset().y)
    }

    fn title(&self, _: &App) -> SharedString {
        format!("Tags · {}", self.repo.split('/').next_back().unwrap_or(&self.repo)).into()
    }

    fn heading(&self, _: &App) -> SharedString {
        format!("{} · Tags", self.repo.replace('/', " / ")).into()
    }

    fn icon(&self, cx: &App) -> (Octicon, u32) {
        (Octicon::Tag, cx.palette().fg_muted)
    }

    fn route(&self) -> Option<Route> {
        Some(Route::Tags(self.repo.clone()))
    }
}

impl Render for TagsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let account = self.account;
        let writable = can_write(account, &self.repo, cx);
        let new = writable.then(|| {
            let repo = self.repo.clone();
            let button = Button::new("new-tag").primary().label("New tag");
            button.on_click(move |_, window, cx| new_tag(account, repo.clone(), window, cx))
        });

        let body: AnyElement = if self.tags.is_empty() {
            let key = wants::tags(&self.repo).key();
            let state = hub(cx).read(cx).engine.page_state(self.account, &key);
            let view = cx.weak_entity();
            state_box(
                self.account,
                &state,
                "This repository has no tags.",
                Rc::new(move |cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.ask(0, cx);
                        cx.notify();
                    });
                }),
                cx,
            )
        } else {
            let count = self.shown.len();
            let row_h = f32::from(row_height(48., 36., cx));
            let height = (count as f32 * row_h).max(crate::bits::EMPTY_LIST);
            let list_el: AnyElement = if count == 0 {
                div()
                    .w_full()
                    .h(px(120.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(color(p.fg_muted))
                    .child("No matching tags.")
                    .into_any_element()
            } else {
                let rows = uniform_list(
                    "tags-list",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .filter_map(|pos| {
                                let idx = *this.shown.get(pos)?;
                                let tag = this.tags.get(idx)?;
                                Some(this.tag_row(idx, tag, pos + 1 == this.shown.len(), writable, cx))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full();
                div().relative().size_full().child(rows).child(ui::Scrollbar::vertical(&self.scroll)).into_any_element()
            };

            page_column(window)
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .pt(px(8.))
                .pb(px(32.))
                .child(div().flex_none().mb(px(16.)).child(
                    Input::new(&self.filter).aria_label("Filter tags").prefix(octicon(Octicon::Search, p.fg_muted)),
                ))
                .child(crate::bits::list_box(height, p).child(list_el))
                .into_any_element()
        };

        div()
            .id("tags-page")
            .key_context("Code")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(color(p.bg_default))
            .on_action(cx.listener(|this, _: &Leave, window, cx| this.focus.clone().focus(window, cx)))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                this.ask(0, cx);
                cx.notify();
            }))
            .child(releases_or_tags(self.account, &self.repo, true, new, window))
            .child(body)
    }
}
