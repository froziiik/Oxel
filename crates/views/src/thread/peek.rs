//! A look at a conversation from a list, without opening it: the space bar shows it at the right, the
//! arrows go on to the next, Escape closes it. It only reads. Nothing is marked as read, and nothing
//! can be written or changed here.

use std::{collections::HashSet, rc::Rc, sync::Arc, time::Duration};

use github::models::User;
use gpui_kit::{prelude::*, *};
use store::Change;
use sync::{Priority, Remark, wants};
use ui::{ActiveLook, Octicon, Scrollbar, color, octicon, time};

use super::{
    draw::pieces,
    model::{Entry, Model, Post, Subject},
    state_icon,
};
use crate::{
    Route,
    bits::{hstack, label_chip, strong, vstack},
    cards::{self, Subject as CardSubject},
    content::{Draw, Fold, OnFold, PART},
    hub::{avatar, hub},
    route::Mark,
};

gpui_kit::actions!(peek, [TogglePeek, ClosePeek, PeekDown, PeekUp]);

/// Only while the list itself has the keyboard: elsewhere space types, or presses a button.
pub(crate) fn keys() -> Vec<crate::keys::Key> {
    use crate::keys::key;
    let mut keys = vec![];
    for (list, section) in [("Search && !Input", "Lists"), ("InboxList", "Inbox")] {
        let list = Some(list);
        keys.extend([
            key("space", TogglePeek, list, "Look at it without opening", section),
            key("escape", ClosePeek, list, "Close the preview", section),
            key("pagedown", PeekDown, list, "Scroll the preview down", section),
            key("pageup", PeekUp, list, "Scroll the preview up", section),
        ]);
    }
    keys
}

/// Saved answers younger than this are shown without asking again.
const FRESH: u64 = 60;
/// Someone who holds the arrow down asks for nothing.
const PAUSE: Duration = Duration::from_millis(250);
/// How many of the newest entries show. The rest is for the page itself.
const NEWEST: usize = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    Top,
    Entry(usize),
    /// Comments that are left out here.
    Left(usize),
}

/// The peek of a list, if one is open.
#[derive(Default)]
pub(crate) struct Peeking(Option<Entity<Peek>>);

impl Peeking {
    pub(crate) fn is_open(&self) -> bool {
        self.0.is_some()
    }

    /// Opens it at the selected thread, or closes it.
    pub(crate) fn toggle(&mut self, at: Option<(u64, Option<Route>)>, cx: &mut App) {
        match (self.0.take(), at) {
            (None, Some((account, route))) => self.0 = Some(cx.new(|cx| Peek::new(account, route, cx))),
            (open, _) => drop(open),
        }
    }

    /// Goes to the thread that is selected now.
    pub(crate) fn follow(&self, account: u64, route: Option<Route>, cx: &mut App) {
        if let Some(peek) = &self.0 {
            peek.update(cx, |peek, cx| peek.show(account, route, cx));
        }
    }

    /// Returns whether there was one to close.
    pub(crate) fn close(&mut self) -> bool {
        self.0.take().is_some()
    }

    /// Returns whether there was one to scroll.
    pub(crate) fn scroll(&self, down: bool, cx: &mut App) -> bool {
        let Some(peek) = &self.0 else { return false };
        peek.update(cx, |peek, cx| {
            let page = peek.list.viewport_bounds().size.height * 0.85;
            peek.list.scroll_by(if down { page } else { -page });
            cx.notify();
        });
        true
    }

    /// Over the right side of the list, whose element has to be `relative`.
    pub(crate) fn view(&self) -> Option<Entity<Peek>> {
        self.0.clone()
    }
}

pub(crate) struct Peek {
    account: u64,
    /// `None` for what isn't a conversation, such as a release.
    subject: Option<Subject>,
    mark: Option<Remark>,
    model: Arc<Model>,
    keys: Vec<String>,
    lines: Vec<Line>,
    list: ListState,
    folds: HashSet<Fold>,
    ask: Option<Task<()>>,
    reload: Option<Task<()>>,
}

impl Peek {
    fn new(account: u64, route: Option<Route>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&hub(cx).clone(), |this, _, change: &Change, cx| match change {
            Change::Page(account, key) if *account == this.account && this.keys.contains(key) => this.reload(cx),
            Change::Image(url) => {
                if !crate::is_avatar_url(url) {
                    this.list.remeasure();
                }
                cx.notify();
            }
            _ => {}
        })
        .detach();
        let mut this = Self {
            account,
            subject: None,
            mark: None,
            model: Arc::default(),
            keys: vec![],
            lines: vec![],
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            folds: HashSet::new(),
            ask: None,
            reload: None,
        };
        this.show(account, route, cx);
        this
    }

    fn show(&mut self, account: u64, route: Option<Route>, cx: &mut Context<Self>) {
        let (page, mark) = route.map(Route::split).map_or((None, None), |(page, mark)| (Some(page), mark));
        let subject = match page {
            Some(Route::Pull { repo, number, .. }) => Some(Subject { account, repo, number, is_pull: true }),
            Some(Route::Issue { repo, number }) => Some(Subject { account, repo, number, is_pull: false }),
            _ => None,
        };
        self.mark = mark.and_then(|mark| match mark {
            Mark::Comment(id) => Some(Remark::Comment(id)),
            Mark::ReviewComment(id) => Some(Remark::ReviewComment(id)),
            Mark::Review(id) => Some(Remark::Review(id)),
            Mark::Discussion(_) => None,
        });
        if self.account == account && self.subject == subject && subject.is_some() {
            return;
        }
        (self.account, self.subject, self.reload, self.ask) = (account, subject.clone(), None, None);
        self.keys.clear();
        self.folds.clear();
        self.list.reset(0);
        self.lines.clear();
        let Some(subject) = subject else {
            self.model = Arc::default();
            return cx.notify();
        };
        let mut wants = wants::thread(&subject.repo, subject.number, subject.is_pull);
        let files = wants::files(&subject.repo, subject.number).key();
        wants.retain(|want| want.key() != files);
        self.keys = wants.iter().map(|want| want.key()).collect();
        let model = Model::load(&hub(cx).read(cx).store, &subject, &self.me(cx), None);
        self.set_model(model, cx);
        self.ask = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update(cx, |this, cx| {
                let engine = &hub(cx).read(cx).engine;
                // The one asked for last is fetched first.
                wants.into_iter().rev().for_each(|want| engine.want(this.account, want, Priority::Now, FRESH));
                cx.notify();
            });
        }));
    }

    fn me(&self, cx: &App) -> User {
        let account = hub(cx).read(cx).account(self.account).cloned();
        account.map(|a| User { id: a.id, login: a.login, ..Default::default() }).unwrap_or_default()
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(subject) = self.subject.clone() else { return };
        let (store, me, old) = (hub(cx).read(cx).store.clone(), self.me(cx), self.model.clone());
        // A later answer starts it anew, which also drops one about another thread.
        let load = cx.background_spawn(async move { Model::load(&store, &subject, &me, Some(&old)) });
        self.reload = Some(cx.spawn(async move |this, cx| {
            let model = load.await;
            let _ = this.update(cx, |this, cx| this.set_model(model, cx));
        }));
    }

    fn set_model(&mut self, model: Model, cx: &mut Context<Self>) {
        self.model = Arc::new(model);
        let marked = self.marked_entry();
        let lines = lines(&self.model, marked);
        let first = self.lines.is_empty();
        if self.lines != lines {
            let same = self.lines.iter().zip(&lines).take_while(|(a, b)| a == b).count();
            self.list.splice(same..self.lines.len(), lines.len() - same);
            self.lines = lines;
        }
        self.list.remeasure();
        // Only until the reader has moved.
        let top = self.list.logical_scroll_top();
        if let Some(at) = marked.filter(|_| first || (top.item_ix, top.offset_in_item) == (0, px(0.)))
            && let Some(item_ix) = self.lines.iter().position(|line| *line == Line::Entry(at))
        {
            self.list.scroll_to(ListOffset { item_ix, offset_in_item: px(0.) });
        }
        cx.notify();
    }

    fn marked_entry(&self) -> Option<usize> {
        let mark = self.mark?;
        self.model.entries.iter().position(|entry| match entry {
            Entry::Post(post) => post.on == Some(mark),
            Entry::Thread(t) => self.model.threads[*t].posts.iter().any(|post| post.on == Some(mark)),
            _ => false,
        })
    }

    // Drawing

    fn line(&self, index: usize, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let Some(line) = self.lines.get(index) else { return div().into_any_element() };
        match *line {
            Line::Top => self.head(cx).into_any_element(),
            Line::Left(count) => div()
                .mx(px(16.))
                .mt(px(16.))
                .py(px(10.))
                .border_y_1()
                .border_color(color(p.border_muted))
                .text_color(color(p.fg_muted))
                .text_center()
                .child(format!(
                    "{count} earlier {} on the page itself",
                    if count == 1 { "comment" } else { "comments" }
                ))
                .into_any_element(),
            Line::Entry(i) => match &self.model.entries[i] {
                Entry::Post(post) => {
                    div().px(px(16.)).pt(px(16.)).child(self.post(post, index, 0, width, window, cx)).into_any_element()
                }
                Entry::Thread(t) => {
                    let thread = &self.model.threads[*t];
                    let posts = thread.posts.iter().enumerate();
                    let posts: Vec<_> =
                        posts.map(|(n, post)| self.post(post, index, n, width - 16., window, cx)).collect();
                    let resolved = thread.resolved.then(|| div().flex_none().child("Resolved"));
                    let path = hstack(8.)
                        .text_size(px(12.))
                        .text_color(color(p.fg_muted))
                        .child(octicon(Octicon::Code, p.fg_muted))
                        .child(div().flex_1().min_w_0().truncate().child(thread.path.clone()))
                        .children(resolved);
                    vstack(8.).pl(px(32.)).pr(px(16.)).pt(px(12.)).child(path).children(posts).into_any_element()
                }
                Entry::Note(note) => {
                    let repo = self.subject.as_ref().map_or("", |s| s.repo.as_str());
                    self.event(
                        hstack(5.)
                            .flex_wrap()
                            .children(note.user.as_ref().map(|user| strong(user.login.clone())))
                            .children(pieces(self.account, repo, &note.text, cx))
                            .child(time::timestamp(&note.when, time::now())),
                        note.icon,
                        cx,
                    )
                }
                Entry::Commit { sha, title, .. } => self.event(
                    hstack(8.)
                        .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                        .child(super::model::short(sha).to_string()),
                    Octicon::GitCommit,
                    cx,
                ),
            },
        }
    }

    fn event(&self, words: Div, icon: Octicon, cx: &App) -> AnyElement {
        let p = cx.palette();
        div()
            .px(px(16.))
            .pt(px(12.))
            .flex()
            .gap(px(8.))
            .text_size(px(12.))
            .text_color(color(p.fg_muted))
            .child(div().flex_none().pt(px(1.)).child(octicon(icon, p.fg_muted)))
            .child(words.flex_1().min_w_0())
            .into_any_element()
    }

    fn head(&self, cx: &App) -> impl IntoElement + use<> {
        let p = cx.palette();
        let Some(subject) = &self.subject else { return div() };
        let (icon, tint) = state_icon(subject.is_pull, self.model.state(), p);
        let labels: Vec<_> = self
            .model
            .labels()
            .iter()
            .map(|label| {
                cards::pointed(
                    label_chip(label, p),
                    self.account,
                    CardSubject::Label { repo: subject.repo.clone(), name: label.name.clone() },
                )
            })
            .collect();
        let title = div()
            .text_size(px(20.))
            .line_height(px(26.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(self.model.title().to_string());
        vstack(8.)
            .px(px(16.))
            .pt(px(16.))
            .child(title)
            .child(
                hstack(6.)
                    .text_color(color(p.fg_muted))
                    .child(octicon(icon, tint))
                    .child(format!("{} #{}", subject.repo, subject.number)),
            )
            .when(!labels.is_empty(), |d| d.child(hstack(4.).flex_wrap().children(labels)))
    }

    fn post(
        &self,
        post: &Post,
        index: usize,
        n: usize,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = cx.palette();
        let head = hstack(8.)
            .px(px(12.))
            .py(px(8.))
            .bg(color(p.bg_muted))
            .rounded_t(px(6.))
            .child(avatar(self.account, &post.user.avatar_url, 20., cx))
            .child(strong(post.user.login.clone()))
            .child(div().text_color(color(p.fg_muted)).child(time::timestamp(&post.when, time::now())));
        let muted = |words: String| div().italic().text_color(color(p.fg_muted)).child(words);
        let body = match &post.hidden {
            Some(why) => vec![muted(format!("This comment was hidden as {why}.")).into_any_element()],
            None if post.blocks.is_empty() => vec![muted("No description provided.".into()).into_any_element()],
            None => {
                let view = cx.weak_entity();
                let on_fold: OnFold = Rc::new(move |fold, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if !this.folds.remove(&fold) {
                            this.folds.insert(fold);
                        }
                        this.list.remeasure();
                        cx.notify();
                    });
                });
                let repo = self.subject.as_ref().map(|s| s.repo.clone()).unwrap_or_default();
                let links = crate::autolink::of(self.account, &repo, cx);
                let place = ((index as u64) << 12 | n as u64) << PART;
                let blocks = post.blocks.iter().enumerate();
                blocks
                    .map(|(b, block)| {
                        Draw::new(self.account, post.key, &self.folds, on_fold.clone(), width - 58.)
                            .autolinks(links.clone())
                            .at(b, place)
                            .block(block, Some(window), cx)
                    })
                    .collect()
            }
        };
        let marked = post.on.is_some() && post.on == self.mark;
        div()
            .rounded(px(6.))
            .border_1()
            .border_color(color(if marked { p.border_accent_emphasis } else { p.border_default }))
            .child(head)
            .child(vstack(16.).p(px(12.)).children(body))
    }

    /// Instead of the conversation: still on its way, refused, or something without one.
    fn nothing_yet(&self, cx: &App) -> Div {
        let p = cx.palette();
        let engine = &hub(cx).read(cx).engine;
        let error = self.keys.iter().find_map(|key| engine.page_state(self.account, key).error);
        let content = match (&self.subject, error) {
            (None, _) => div().child("Only issues and pull requests can be shown here.").into_any_element(),
            (_, Some(error)) => crate::refused::failed(self.account, &error, Octicon::Alert, cx).into_any_element(),
            _ => ui::Spinner::new().into_any_element(),
        };
        div().flex_1().flex().items_center().justify_center().p(px(24.)).text_color(color(p.fg_muted)).child(content)
    }
}

/// What a peek shows: the description and the newest, also where a link points to.
fn lines(model: &Model, marked: Option<usize>) -> Vec<Line> {
    let entries = &model.entries;
    if entries.is_empty() {
        return vec![];
    }
    let mut lines = vec![Line::Top];
    let newest = entries.len().saturating_sub(NEWEST).max(1);
    let mut left = 0;
    for (i, entry) in entries.iter().enumerate() {
        if i == 0 || i >= newest || marked == Some(i) {
            lines.extend((left > 0).then_some(Line::Left(left)));
            left = 0;
            lines.push(Line::Entry(i));
            continue;
        }
        left += match entry {
            Entry::Post(_) => 1,
            Entry::Thread(t) => model.threads[*t].posts.len(),
            _ => 0,
        };
    }
    lines
}

impl Render for Peek {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let room = f32::from(window.viewport_size().width);
        let width = (room * 0.5).clamp(360., 680.);
        let body = if self.lines.is_empty() {
            self.nothing_yet(cx)
        } else {
            let view = cx.entity();
            let list = list(self.list.clone(), move |index, window, cx| {
                view.update(cx, |this, cx| this.line(index, width, window, cx))
            });
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(list.size_full())
                .child(div().absolute().inset_0().child(Scrollbar::vertical(&self.list)))
        };
        let foot = hstack(12.)
            .flex_none()
            .px(px(16.))
            .py(px(8.))
            .border_t_1()
            .border_color(color(p.border_muted))
            .text_size(px(12.))
            .text_color(color(p.fg_muted))
            .child(div().flex_1().child("Enter opens it, the arrows go on, Escape closes this"));
        div()
            .id("peek")
            .role(Role::Group)
            .aria_label("Preview")
            .occlude()
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(width))
            .flex()
            .flex_col()
            .bg(color(p.bg_default))
            .border_l_1()
            .border_color(color(p.border_default))
            .shadow_lg()
            .text_size(cx.look().text_size)
            .line_height(cx.look().text_size * 1.5)
            .child(body)
            .child(foot)
    }
}

#[cfg(test)]
impl Peek {
    pub(crate) fn number(&self) -> Option<u64> {
        self.subject.as_ref().map(|subject| subject.number)
    }
}
