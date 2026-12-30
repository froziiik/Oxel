//! Commits history page: grouped by day with expandable bodies, short SHA copy, verified badge, and paging.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    rc::Rc,
};

use github::{
    code::{
        CommitChecks, CommitHistory, CommitVerification, CommitVerificationRow, parse_commit_checks,
        parse_commit_history,
    },
    lists::CheckState,
    models::{CommitItem, Repository},
};
use gpui_kit::{prelude::*, *};
use store::Change;
use sync::{
    Priority, Want,
    code::{self as wants, CommitFilter},
};
use ui::{
    ActiveLook, Button, ContextMenuExt, Disableable, Octicon, Scrollbar, Tooltip, color, menu_item, octicon, time,
};

use super::{FRESH, Next, Open, Previous, Refresh, commit_marks, max_age_for, page_heading, short_sha, state_box};
use crate::{
    Page, Route, autolink, avatar,
    bits::{author, hstack, page_row, row_height, vstack},
    cards::{self, Subject},
    hub,
};

const PER_PAGE: usize = 30;

/// How GitHub is asked for the commits of the person in the filter.
#[derive(Debug, Clone, PartialEq)]
enum Whose {
    /// Their id isn't known yet.
    Asking,
    Id(String),
    /// By the filter's own text: nobody, an email address, or a bot, which has no id.
    Text,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CommitRow {
    Day(String),
    Item(usize),
    Pager,
}

fn day_label(iso: &str) -> String {
    time::day(iso).map_or("Commits".into(), |day| format!("Commits on {day}"))
}

pub struct CommitsPage {
    pub(super) account: u64,
    pub(super) repo: String,
    rev: String,
    pub(super) path: String,
    page: u64,
    pub(super) filter: CommitFilter,
    whose: Whose,
    /// Where each page after the first starts, as far as they are known. Only with an id.
    starts: Vec<String>,
    /// Whether there is a page after this one.
    older: bool,
    /// The name of the time that was chosen.
    pub(super) period: &'static str,
    /// Everybody seen in the list so far, for the menu.
    pub(super) people: BTreeSet<String>,
    keys: HashSet<String>,
    repo_info: Option<Repository>,
    commits: Vec<CommitItem>,
    checks: HashMap<String, CommitChecks>,
    verifications: HashMap<String, CommitVerification>,
    open_sig: Option<String>,
    expanded: HashSet<String>,
    rows: Vec<CommitRow>,
    selected: Option<usize>,
    list: ListState,
    focus: FocusHandle,
}

impl CommitsPage {
    /// Only what one person did on the default branch.
    pub fn by(account: u64, repo: String, author: String, cx: &mut Context<Self>) -> Self {
        let mut page = Self::new(account, repo, String::new(), String::new(), cx);
        page.choose(CommitFilter { author, ..Default::default() }, cx);
        page
    }

    pub fn new(account: u64, repo: String, rev: String, path: String, cx: &mut Context<Self>) -> Self {
        let hub = hub(cx).clone();
        cx.subscribe(&hub, |this, _, change: &Change, cx| match change {
            Change::Page(acc, key) if *acc == this.account && this.keys.contains(key) => this.reload(cx),
            Change::Image(_) => cx.notify(),
            _ => {}
        })
        .detach();

        let rev = if rev.is_empty() { hub.read(cx).default_branch(account, &repo).unwrap_or_default() } else { rev };
        let mut this = Self {
            account,
            repo,
            rev,
            path,
            page: 1,
            filter: CommitFilter::default(),
            whose: Whose::Text,
            starts: vec![],
            older: false,
            period: super::commit_filter::ALWAYS,
            people: BTreeSet::new(),
            keys: HashSet::new(),
            repo_info: None,
            commits: vec![],
            checks: HashMap::new(),
            verifications: HashMap::new(),
            open_sig: None,
            expanded: HashSet::new(),
            rows: vec![],
            selected: None,
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            focus: cx.focus_handle(),
        };
        this.reload(cx);
        this.ask(max_age_for(&this.rev), cx);
        this
    }

    fn want(&mut self, want: Want, max_age: u64, cx: &App) {
        self.keys.insert(want.key());
        hub(cx).read(cx).engine.want(self.account, want, Priority::Now, max_age);
    }

    /// What the list waits for. With a person in the filter that is first who they are.
    fn list_want(&self) -> Want {
        match &self.whose {
            Whose::Asking => wants::person(&self.filter.author),
            Whose::Id(id) => {
                let after = (self.page as usize).checked_sub(2).and_then(|i| self.starts.get(i));
                let after = after.map(String::as_str);
                wants::commits_of(&self.repo, &self.rev, &self.path, after, id, &self.filter.since)
            }
            Whose::Text => wants::commits_by(&self.repo, &self.rev, &self.path, self.page, &self.filter),
        }
    }

    pub(super) fn choose(&mut self, filter: CommitFilter, cx: &mut Context<Self>) {
        if filter == self.filter {
            return;
        }
        if filter.author != self.filter.author {
            let by_text = filter.author.is_empty() || filter.author.contains('@');
            self.whose = if by_text { Whose::Text } else { Whose::Asking };
        }
        self.filter = filter;
        self.starts.clear();
        self.set_page(1, cx);
    }

    /// The saved answer for this page of the list.
    fn saved(&self, store: &store::Store) -> Option<CommitHistory> {
        let key = self.list_want().key();
        match self.whose {
            Whose::Asking => None,
            Whose::Id(_) => store.page_as(self.account, &key).ok()?.map(|answer| parse_commit_history(&answer)),
            Whose::Text => {
                let commits: Vec<CommitItem> = store.page_as(self.account, &key).ok()??;
                let rows: Vec<CommitVerificationRow> =
                    store.page_as(self.account, &key).ok().flatten().unwrap_or_default();
                let verifications = rows.into_iter().filter_map(|row| {
                    let sha = row.sha.clone();
                    row.into_verification().map(|v| (sha, v))
                });
                Some(CommitHistory { commits, verifications: verifications.collect(), next: None })
            }
        }
    }

    fn ask(&mut self, max_age: u64, cx: &App) {
        self.want(wants::repository(&self.repo), FRESH, cx);
        self.want(self.list_want(), max_age, cx);
        let shas: Vec<String> = self.commits.iter().map(|c| c.sha.clone()).filter(|s| wants::is_full_sha(s)).collect();
        if !shas.is_empty() {
            self.want(wants::commit_checks(&self.repo, &shas), max_age.min(FRESH), cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let store = hub(cx).read(cx).store.clone();
        let repo_key = wants::repository(&self.repo).key();
        self.repo_info = store.page_as(self.account, &repo_key).ok().flatten();

        if self.whose == Whose::Asking
            && let Ok(Some(answer)) = store.page_as::<serde_json::Value>(self.account, &self.list_want().key())
        {
            let id = answer["repositoryOwner"]["id"].as_str();
            self.whose = id.map_or(Whose::Text, |id| Whose::Id(id.into()));
            self.want(self.list_want(), max_age_for(&self.rev), cx);
        }
        if let Some(found) = self.saved(&store) {
            self.commits = found.commits;
            self.verifications = found.verifications;
            self.older = found.next.is_some() || self.whose == Whose::Text && self.commits.len() >= PER_PAGE;
            if let Some(next) = found.next {
                self.starts.truncate(self.page as usize - 1);
                self.starts.push(next);
            }
            let seen = self.commits.iter().filter_map(|c| c.author.as_ref().map(|user| user.login.clone()));
            self.people.extend(seen.filter(|login| !login.is_empty()));
            self.arrange();
        }
        let shas: Vec<String> = self.commits.iter().map(|c| c.sha.clone()).filter(|s| wants::is_full_sha(s)).collect();
        if !shas.is_empty() {
            let want = wants::commit_checks(&self.repo, &shas);
            let checks_key = want.key();
            if let Ok(Some(val)) = store.page_as::<serde_json::Value>(self.account, &checks_key) {
                self.checks = parse_commit_checks(&val, shas.len());
                if self.checks.values().any(|c| c.state == CheckState::Running) {
                    self.want(want, FRESH, cx);
                }
            } else if !self.keys.contains(&checks_key) {
                self.want(want, FRESH, cx);
            }
        }
        cx.notify();
    }

    fn arrange(&mut self) {
        let mut rows = Vec::new();
        let mut last_day = String::new();
        for (i, c) in self.commits.iter().enumerate() {
            let date = c
                .commit
                .committer
                .as_ref()
                .map(|a| a.date.as_str())
                .or_else(|| c.commit.author.as_ref().map(|a| a.date.as_str()))
                .unwrap_or("");
            let day = day_label(date);
            if day != last_day {
                rows.push(CommitRow::Day(day.clone()));
                last_day = day;
            }
            rows.push(CommitRow::Item(i));
        }
        if !self.commits.is_empty() && (self.page > 1 || self.older) {
            rows.push(CommitRow::Pager);
        }
        if rows != self.rows {
            let same = self.rows.iter().zip(&rows).take_while(|(a, b)| a == b).count();
            let max_tail = self.rows.len().min(rows.len()) - same;
            let tail = self.rows.iter().rev().zip(rows.iter().rev()).take(max_tail).take_while(|(a, b)| a == b).count();
            let old_len = self.rows.len();
            let new_len = rows.len();
            self.rows = rows;
            self.list.splice(same..old_len - tail, new_len - same - tail);
        }
    }

    #[cfg(test)]
    pub(super) fn titles(&self) -> Vec<&str> {
        self.commits.iter().map(CommitItem::title).collect()
    }

    pub(super) fn set_page(&mut self, page: u64, cx: &mut Context<Self>) {
        self.page = page.max(1);
        self.commits.clear();
        self.checks.clear();
        self.verifications.clear();
        self.open_sig = None;
        self.selected = None;
        self.rows.clear();
        self.list.reset(0);
        self.reload(cx);
        self.ask(max_age_for(&self.rev), cx);
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.commits.is_empty() {
            return;
        }
        let next = match self.selected {
            Some(i) => i.saturating_add_signed(by).min(self.commits.len() - 1),
            None => 0,
        };
        self.selected = Some(next);
        if let Some(row_idx) = self.rows.iter().position(|r| matches!(r, CommitRow::Item(i) if *i == next)) {
            self.list.scroll_to_reveal_item(row_idx);
        }
        cx.notify();
    }

    fn open_commit(&self, index: usize, background: bool, cx: &mut App) {
        let Some(c) = self.commits.get(index) else { return };
        let route = Route::Commit { repo: self.repo.clone(), sha: c.sha.clone() };
        let account = self.account;
        hub(cx).clone().update(cx, |h, cx| h.open(account, route, background, cx));
    }

    fn row(&self, index: usize, now: i64, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(index) else { return div().into_any_element() };
        let p = cx.palette();
        let inner = match row {
            CommitRow::Day(day) => hstack(8.)
                .pt(px(16.))
                .pb(px(8.))
                .text_color(color(p.fg_muted))
                .child(octicon(Octicon::GitCommit, p.fg_muted))
                .child(day.clone())
                .into_any_element(),
            CommitRow::Item(i) => {
                let c = &self.commits[*i];
                let selected = self.selected == Some(*i);
                let who = c
                    .author
                    .as_ref()
                    .map(|u| u.login.clone())
                    .or_else(|| c.commit.author.as_ref().map(|a| a.name.clone()))
                    .unwrap_or_default();
                let pic = c.author.as_ref().map(|u| u.avatar_url.clone()).unwrap_or_default();
                let idx = *i;
                let when = c.commit.committer.as_ref().map(|a| time::timestamp(&a.date, now));
                let verification = self.verifications.get(&c.sha).cloned().or_else(|| {
                    c.commit.verification.as_ref().map(|v| CommitVerification {
                        verified: v.verified,
                        reason: v.reason.clone(),
                        signature: None,
                        verified_at: None,
                    })
                });
                let checks = self.checks.get(&c.sha).copied().map(|ch| {
                    commit_marks::checks_link(
                        ("commit-checks", idx),
                        ch,
                        self.account,
                        self.repo.clone(),
                        c.sha.clone(),
                        cx,
                    )
                });
                let sha_sig = c.sha.clone();
                let sig_open = self.open_sig.as_deref() == Some(c.sha.as_str());
                let sig_badge = verification.as_ref().and_then(|v| {
                    commit_marks::signature_badge(
                        ("commit-sig", idx),
                        v,
                        sig_open,
                        true,
                        cx.listener(move |this, _, _, cx| {
                            if this.open_sig.as_deref() == Some(sha_sig.as_str()) {
                                this.open_sig = None;
                            } else {
                                this.open_sig = Some(sha_sig.clone());
                            }
                            cx.notify();
                        }),
                        cx.listener(|this, _, _, cx| {
                            this.open_sig = None;
                            cx.notify();
                        }),
                        cx,
                    )
                });
                let body = c.description().map(str::to_string);
                let is_expanded = self.expanded.contains(&c.sha);
                let sha_toggle = c.sha.clone();
                let sha_copy = c.sha.clone();
                let short = short_sha(&sha_copy).to_owned();
                // The commits of a day share one box.
                let day = |at: Option<usize>| matches!(at.and_then(|i| self.rows.get(i)), Some(CommitRow::Item(_)));
                let (first, last) = (!day(index.checked_sub(1)), !day(Some(index + 1)));

                vstack(8.)
                    .id(("commit-item", idx))
                    .role(Role::ListItem)
                    .aria_label(c.title().to_string())
                    .aria_selected(selected)
                    .w_full()
                    .px(px(16.))
                    .py(row_height(10., 5., cx))
                    .border_l_1()
                    .border_r_1()
                    .border_b_1()
                    .when(first, |d| d.border_t_1().rounded_t(px(6.)))
                    .when(last, |d| d.rounded_b(px(6.)))
                    .border_color(color(p.border_default))
                    .bg(color(if selected { p.control_transparent_bg_selected } else { p.bg_default }))
                    .child(
                        hstack(10.)
                            .w_full()
                            .child(
                                vstack(2.)
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        hstack(6.)
                                            .child(cards::pointed(
                                                div()
                                                    .id(("commit-title", idx))
                                                    .role(Role::Link)
                                                    .aria_label(format!("Open commit {}", c.title()))
                                                    .min_w_0()
                                                    .truncate()
                                                    .cursor_pointer()
                                                    .text_size(px(16.))
                                                    .line_height(px(24.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .hover(|s| s.text_color(color(p.fg_link)))
                                                    .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                                                        this.open_commit(idx, e.modifiers().secondary(cx), cx);
                                                    }))
                                                    .child(c.title().to_string()),
                                                self.account,
                                                Subject::Commit { repo: self.repo.clone(), rev: c.sha.clone() },
                                            ))
                                            .when(body.is_some(), |d| {
                                                d.child(
                                                    div()
                                                        .id(("commit-more", idx))
                                                        .role(Role::Button)
                                                        .aria_label("Toggle commit message body")
                                                        .aria_expanded(is_expanded)
                                                        .px(px(6.))
                                                        .rounded(px(4.))
                                                        .bg(color(p.bg_neutral_muted))
                                                        .text_size(px(12.))
                                                        .line_height(px(16.))
                                                        .cursor_pointer()
                                                        .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            if !this.expanded.remove(&sha_toggle) {
                                                                this.expanded.insert(sha_toggle.clone());
                                                            }
                                                            this.list.remeasure();
                                                            cx.notify();
                                                        }))
                                                        .child("…"),
                                                )
                                            }),
                                    )
                                    .child(
                                        hstack(6.)
                                            .text_size(px(12.))
                                            .text_color(color(p.fg_muted))
                                            .child(avatar(self.account, &pic, 16., cx))
                                            .child(author(self.account, c.author.as_ref(), &who))
                                            .child("committed")
                                            .children(when),
                                    ),
                            )
                            .children(sig_badge)
                            .children(checks)
                            .child(
                                hstack(2.).flex_none().child(self.browse_button(idx, &c.sha, cx)).child(
                                    div()
                                        .id(("copy-sha", idx))
                                        .role(Role::Button)
                                        .aria_label("Copy commit SHA")
                                        .h(px(28.))
                                        .px(px(8.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(color(p.border_default))
                                        .cursor_pointer()
                                        .font_family(cx.look().code_font.clone())
                                        .text_size(px(12.))
                                        .text_color(color(p.fg_muted))
                                        .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                                        .tooltip(|w, cx| Tooltip::new("Copy full SHA").build(w, cx))
                                        .on_click(move |_, window, cx| {
                                            ui::copy_text(sha_copy.clone(), window, cx);
                                        })
                                        .child(short_sha(&c.sha).to_string())
                                        .context_menu(move |menu, _, _| {
                                            let short = short.clone();
                                            menu.item(menu_item("Copy short SHA", Octicon::Copy).on_click(
                                                move |_, window, cx| {
                                                    ui::copy_text(short.clone(), window, cx);
                                                },
                                            ))
                                        }),
                                ),
                            ),
                    )
                    .when(is_expanded, |d| {
                        d.children(body.map(|text| {
                            div()
                                .p(px(12.))
                                .rounded(px(6.))
                                .bg(color(p.bg_muted))
                                .font_family(cx.look().code_font.clone())
                                .text_size(px(12.))
                                .text_color(color(p.fg_muted))
                                .child(autolink::plain(("commit-text", idx), text, self.account, &self.repo, cx))
                        }))
                    })
                    .into_any_element()
            }
            CommitRow::Pager => hstack(8.)
                .py(px(16.))
                .justify_center()
                .child(
                    Button::new("commits-newer")
                        .small()
                        .label("Newer")
                        .disabled(self.page <= 1)
                        .when(self.page <= 1, |button| button.tooltip("Already on the newest page"))
                        .on_click(cx.listener(|this, _, _, cx| this.set_page(this.page - 1, cx))),
                )
                .child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(format!("Page {}", self.page)))
                .child(
                    Button::new("commits-older")
                        .small()
                        .label("Older")
                        .disabled(!self.older)
                        .when(!self.older, |button| button.tooltip("No older commits"))
                        .on_click(cx.listener(|this, _, _, cx| this.set_page(this.page + 1, cx))),
                )
                .into_any_element(),
        };

        page_row(window, inner).id(("commits-row", index)).into_any_element()
    }
}

impl Focusable for CommitsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for CommitsPage {
    fn title(&self, _: &App) -> SharedString {
        let short = self.repo.split('/').next_back().unwrap_or(&self.repo);
        format!("Commits · {short}").into()
    }

    fn heading(&self, _: &App) -> SharedString {
        format!("{} · Commits", self.repo.replace('/', " / ")).into()
    }

    fn icon(&self, cx: &App) -> (Octicon, u32) {
        (Octicon::GitCommit, cx.palette().fg_muted)
    }

    fn route(&self) -> Option<Route> {
        Some(Route::Commits { repo: self.repo.clone(), rev: self.rev.clone(), path: self.path.clone() })
    }
}

impl Render for CommitsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let subtitle = match (self.rev.is_empty(), self.path.is_empty()) {
            (true, true) => "on the default branch".to_string(),
            (false, true) => format!("on {}", self.rev),
            (true, false) => format!("of {}", self.path),
            (false, false) => format!("of {} on {}", self.path, self.rev),
        };

        let body: AnyElement = if self.commits.is_empty() {
            let key = self.list_want().key();
            let state = hub(cx).read(cx).engine.page_state(self.account, &key);
            let view = cx.weak_entity();
            state_box(
                self.account,
                &state,
                if self.filter == CommitFilter::default() { "No commits found." } else { "No commits match this." },
                Rc::new(move |cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.ask(0, cx);
                        cx.notify();
                    });
                }),
                cx,
            )
        } else {
            let now = time::now();
            let view = cx.entity();
            let rows =
                list(self.list.clone(), move |i, window, cx| view.update(cx, |this, cx| this.row(i, now, window, cx)))
                    .size_full();
            div().relative().flex_1().min_h_0().child(rows).child(Scrollbar::vertical(&self.list)).into_any_element()
        };

        div()
            .id("commits-page")
            .key_context("Code")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(color(p.bg_default))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Open, _, cx| {
                if let Some(i) = this.selected {
                    this.open_commit(i, false, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                this.ask(0, cx);
                cx.notify();
            }))
            .child(page_heading("Commits", subtitle, window, cx))
            .child(self.filter_bar(window, cx))
            .child(body)
    }
}
