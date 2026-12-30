//! Lists of gists: the user's, someone's, the starred ones, and everybody's newest.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
};

use github::gists::Gist;
use gpui_kit::{prelude::*, *};
use store::{Change, OutboxEntry};
use sync::{Priority, Want, gists as wants};
use ui::{
    ActiveLook, Button, ButtonVariants, DropdownMenu, Input, InputEvent, InputState, Octicon, PopupMenuItem, Scrollbar,
    Selectable, color, octicon, time,
};

use super::{Colors, Leave, Next, OpenGist, Previous, Refresh, code_line, fact, lines_of, refused_changes, secret_tag};
use crate::{
    GistTab, Page, Route,
    bits::{face, heading, hstack, one_line, page_column, page_row, strong, vstack},
    code::state_box,
    hub, refused,
};

/// How much of a gist its row shows, as on github.com.
const LINES: usize = 10;

/// The beginning of a gist's first file.
struct Start {
    /// Which state of the gist this is.
    updated_at: String,
    lines: Arc<Vec<String>>,
    colors: Option<Arc<Colors>>,
    theme: &'static str,
}

pub struct GistsPage {
    account: u64,
    /// Whose, or empty for the user's.
    login: String,
    tab: GistTab,
    key: String,
    gists: Vec<Gist>,
    shown: Vec<usize>,
    starts: HashMap<String, Start>,
    asked: HashSet<String>,
    loaded: bool,
    words: Entity<InputState>,
    language: Option<String>,
    selected: Option<String>,
    list: ListState,
    refused: Vec<(OutboxEntry, String)>,
    focus: FocusHandle,
}

impl GistsPage {
    pub fn new(account: u64, login: String, tab: GistTab, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&hub(cx).clone(), |this, _, change: &Change, cx| match change {
            Change::Page(account, key) if *account == this.account => {
                if *key == this.key {
                    this.reload(cx);
                } else if let Some(id) = key.strip_prefix("/gists/").filter(|id| this.asked.contains(*id)) {
                    this.load_start(id, cx);
                }
            }
            Change::Outbox(account) if *account == this.account => {
                this.refused = refused_changes(this.account, None, cx);
                cx.notify();
            }
            Change::Image(_) => cx.notify(),
            _ => {}
        })
        .detach();
        let words = cx.new(|cx| InputState::new(window, cx).placeholder("Find a gist…"));
        cx.subscribe(&words, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.filter(cx);
                cx.notify();
            }
        })
        .detach();
        let mut this = Self {
            account,
            login,
            tab,
            key: String::new(),
            gists: vec![],
            shown: vec![],
            starts: HashMap::new(),
            asked: HashSet::new(),
            loaded: false,
            words,
            language: None,
            selected: None,
            list: ListState::new(0, ListAlignment::Top, px(800.)),
            refused: refused_changes(account, None, cx),
            focus: cx.focus_handle(),
        };
        this.show(tab, cx);
        this
    }

    fn want(&self) -> Want {
        match self.tab {
            GistTab::Starred => wants::starred(),
            GistTab::Public => wants::public(),
            GistTab::All if self.login.is_empty() => wants::mine(),
            GistTab::All => wants::of(&self.login),
        }
    }

    fn show(&mut self, tab: GistTab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.key = self.want().key();
        (self.gists, self.loaded, self.language) = (vec![], false, None);
        self.reload(cx);
        self.ask(30, cx);
    }

    fn ask(&self, max_age: u64, cx: &App) {
        hub(cx).read(cx).engine.want(self.account, self.want(), Priority::Now, max_age);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let saved = hub(cx).read(cx).store.list::<Gist>(self.account, &self.key).ok().flatten();
        self.loaded = saved.is_some();
        self.gists = saved.unwrap_or_default();
        self.filter(cx);
        cx.notify();
    }

    fn filter(&mut self, cx: &App) {
        let words: Vec<String> =
            self.words.read(cx).value().to_lowercase().split_whitespace().map(String::from).collect();
        let shown: Vec<usize> =
            (0..self.gists.len()).filter(|&i| self.gists[i].matches(&words, self.language.as_deref())).collect();
        if shown != self.shown {
            let same = self.shown.iter().zip(&shown).take_while(|(a, b)| a == b).count();
            let max_tail = self.shown.len().min(shown.len()) - same;
            let tail =
                self.shown.iter().rev().zip(shown.iter().rev()).take(max_tail).take_while(|(a, b)| a == b).count();
            let old_len = self.shown.len();
            let new_len = shown.len();
            self.shown = shown;
            self.list.splice(same..old_len - tail, new_len - same - tail);
        }
        if !self.shown.iter().any(|&i| self.selected.as_ref() == Some(&self.gists[i].id)) {
            self.selected = None;
        }
    }

    /// Lists don't have what is in the files, so each gist that comes into sight is asked for.
    fn want_start(&mut self, gist: usize, cx: &mut Context<Self>) {
        let (id, updated_at) = (self.gists[gist].id.clone(), self.gists[gist].updated_at.clone());
        let theme = cx.palette().id;
        if self.starts.get(&id).is_some_and(|s| s.updated_at == updated_at && s.theme == theme) {
            return;
        }
        if self.asked.insert(id.clone()) {
            self.load_start(&id, cx);
        } else if self.starts.get(&id).is_some_and(|s| s.theme != theme) {
            self.starts.remove(&id);
            self.load_start(&id, cx);
        }
    }

    fn load_start(&mut self, id: &str, cx: &mut Context<Self>) {
        let hub_ref = hub(cx).read(cx);
        let want = wants::gist(id, None);
        let saved = hub_ref.store.page_as::<Gist>(self.account, &want.key()).ok().flatten();
        let listed = self.gists.iter().find(|g| g.id == id).map(|g| g.updated_at.clone()).unwrap_or_default();
        if saved.as_ref().is_none_or(|gist| gist.updated_at < listed) {
            hub_ref.engine.want(self.account, want, Priority::Background, 30);
        }
        let Some(gist) = saved else { return };
        let palette = cx.palette();
        if self.starts.get(id).is_some_and(|s| s.updated_at == gist.updated_at && s.theme == palette.id) {
            return;
        }
        let Some((name, file)) = gist.files.iter().next() else { return };
        let text = file.content.as_deref().filter(|_| !file.is_binary()).unwrap_or_default();
        let first: Vec<&str> = text.lines().take(LINES).collect();
        let lines = Arc::new(lines_of(&first.join("\n")));
        let (updated_at, theme) = (gist.updated_at, palette.id);
        let start = Start { updated_at: updated_at.clone(), lines: lines.clone(), colors: None, theme };
        self.starts.insert(id.into(), start);
        cx.notify();
        let Some(language) = ui::language(name) else { return };
        let work = cx.background_spawn(async move { ui::highlight(language, &lines, palette) });
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let colors = Arc::new(work.await);
            let _ = this.update(cx, |this, cx| {
                let start = this.starts.get_mut(&id);
                if let Some(start) = start.filter(|s| s.updated_at == updated_at && s.theme == theme) {
                    start.colors = Some(colors);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn step(&mut self, by: crate::keys::Movement, cx: &mut Context<Self>) {
        let now = self.shown.iter().position(|&i| Some(&self.gists[i].id) == self.selected.as_ref());
        let Some(next) = by.index(now, self.shown.len()) else { return };
        self.selected = Some(self.gists[self.shown[next]].id.clone());
        self.list.scroll_to_reveal_item(next);
        cx.notify();
    }

    fn open(&self, id: &str, background: bool, cx: &mut App) {
        let Some(gist) = self.gists.iter().find(|g| g.id == id) else { return };
        let owner = gist.owner.as_ref().map(|o| o.login.clone()).unwrap_or_default();
        let (account, route) = (self.account, Route::Gist { owner, id: id.into(), sha: None });
        hub(cx).clone().update(cx, |h, cx| h.open(account, route, background, cx));
    }

    // Drawing

    fn row(&mut self, index: usize, now: i64, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(&at) = self.shown.get(index) else { return div().into_any_element() };
        self.want_start(at, cx);
        let p = cx.palette();
        let gist = &self.gists[at];
        let id = gist.id.clone();
        let selected = self.selected.as_ref() == Some(&id);
        let owner = gist.owner.clone().unwrap_or_default();
        let files = match gist.files.len() {
            1 => "1 file".to_string(),
            n => format!("{n} files"),
        };
        let comments = match gist.comments {
            0 => None,
            1 => Some("1 comment".to_string()),
            n => Some(format!("{n} comments")),
        };
        let when = format!("Changed {}", time::ago(&gist.updated_at, now));
        let about = match one_line(&gist.description) {
            text if text.is_empty() => when,
            text => format!("{when} · {text}"),
        };
        let head = hstack(10.)
            .w_full()
            .child(face(self.account, &owner, 32., cx))
            .child(
                vstack(0.)
                    .flex_1()
                    .min_w_0()
                    .child(
                        hstack(6.)
                            .min_w_0()
                            .child(div().min_w_0().truncate().text_color(color(p.fg_link)).child(format!(
                                "{} / {}",
                                gist.owner_login(),
                                gist.name()
                            )))
                            .children(secret_tag(gist.public, p)),
                    )
                    .child(div().truncate().text_size(px(12.)).text_color(color(p.fg_muted)).child(about)),
            )
            .child(
                hstack(12.)
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .child(fact(Octicon::FileCode, files, p))
                    .children(comments.map(|text| fact(Octicon::Comment, text, p))),
            );
        let quiet = |text: &'static str| {
            div().px(px(16.)).text_size(px(12.)).text_color(color(p.fg_muted)).child(text).into_any_element()
        };
        let code: Vec<AnyElement> = match self.starts.get(&id) {
            None => vec![quiet("Loading…")],
            Some(start) if start.lines.is_empty() => vec![quiet("Nothing to show as text.")],
            Some(start) => {
                let lines = start.lines.iter().enumerate().map(|(n, line)| {
                    let colors = start.colors.as_ref().and_then(|c| c.get(n)).into_iter().flatten();
                    let marks = colors
                        .map(|(range, c)| (range.clone(), HighlightStyle { color: Some(*c), ..Default::default() }));
                    let code = StyledText::new(line.clone()).with_highlights(marks.collect::<Vec<_>>());
                    code_line(n + 1, div().w_full().truncate().child(code), cx).into_any_element()
                });
                lines.collect()
            }
        };
        let card = vstack(0.)
            .id(("gist", index))
            .role(Role::Link)
            .aria_label(format!("Gist {}", gist.title()))
            .aria_selected(selected)
            .rounded(px(6.))
            .border_1()
            .border_color(color(if selected { p.border_accent_emphasis } else { p.border_default }))
            .overflow_hidden()
            .cursor_pointer()
            .hover(|s| s.border_color(color(p.border_accent_emphasis)))
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                this.selected = Some(id.clone());
                this.open(&id, e.modifiers().secondary(cx), cx);
            }))
            .child(
                div()
                    .px(px(12.))
                    .py(px(10.))
                    .bg(color(p.bg_muted))
                    .border_b_1()
                    .border_color(color(p.border_muted))
                    .child(head),
            )
            .child(vstack(0.).py(px(8.)).children(code));
        page_row(window, card).pb(px(16.)).into_any_element()
    }

    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let mut languages: Vec<String> =
            self.gists.iter().flat_map(|g| g.files.values()).filter_map(|f| f.language.clone()).collect();
        languages.sort_unstable();
        languages.dedup();
        let (now, view) = (self.language.clone(), cx.weak_entity());
        let language = Button::new("gist-language")
            .label(now.as_ref().map_or("Language".into(), |l| format!("Language: {l}")))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for option in std::iter::once(None).chain(languages.iter().cloned().map(Some)) {
                    let view = view.clone();
                    let name = option.clone().unwrap_or_else(|| "Any".into());
                    let item = PopupMenuItem::new(name).checked(option == now);
                    menu = menu.item(item.on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.language.clone_from(&option);
                            this.filter(cx);
                            cx.notify();
                        });
                    }));
                }
                menu
            });
        // GitHub has no search for gists.
        let count = self.gists.len();
        let hint = match self.tab {
            _ if !self.loaded => String::new(),
            GistTab::Public => format!("Searches the {count} newest public gists. GitHub can't search all of them."),
            _ if count == 1 => "Searches names and descriptions of the one gist here.".into(),
            _ => format!("Searches names and descriptions of the {count} gists here, not what is in them."),
        };
        vstack(6.)
            .flex_none()
            .child(
                hstack(8.)
                    .child(div().flex_1().min_w_0().child(Input::new(&self.words).aria_label("Find a gist")))
                    .child(language),
            )
            .child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(hint))
    }

    fn tabs(&self, cx: &mut Context<Self>) -> Div {
        let all = [
            ("gists-all", "Yours", GistTab::All),
            ("gists-starred", "Starred", GistTab::Starred),
            ("gists-public", "Discover", GistTab::Public),
        ];
        hstack(4.).children(all.map(|(id, label, tab)| {
            let on = self.tab == tab;
            Button::new(id)
                .label(label)
                .when(!on, ButtonVariants::ghost)
                .selected(on)
                .on_click(cx.listener(move |this, _, _, cx| this.show(tab, cx)))
        }))
    }
}

impl Focusable for GistsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for GistsPage {
    fn actions(&self, cx: &mut Context<Self>) -> Vec<crate::PageAction> {
        self.offers(cx)
            .map(|id| crate::page::action(id, "New gist", Octicon::Plus, cx, |this, w, cx| this.create(false, w, cx)))
            .into_iter()
            .collect()
    }

    fn title(&self, _: &App) -> SharedString {
        self.route().map(|r| r.title()).unwrap_or_default().into()
    }

    fn icon(&self, cx: &App) -> (Octicon, u32) {
        (Octicon::CodeSquare, cx.palette().fg_muted)
    }

    fn route(&self) -> Option<Route> {
        Some(Route::Gists { login: self.login.clone(), tab: self.tab })
    }

    fn go(&mut self, route: &Route, _: &mut Window, cx: &mut Context<Self>) -> bool {
        match route {
            Route::Gists { login, tab } if *login == self.login => {
                self.show(*tab, cx);
                true
            }
            _ => false,
        }
    }
}

impl Render for GistsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let body = if self.shown.is_empty() {
            let mut state = hub(cx).read(cx).engine.page_state(self.account, &self.key);
            if self.loaded {
                // What is saved stays, whatever became of the last try.
                state = Default::default();
            }
            let empty = match self.tab {
                _ if !self.gists.is_empty() => "No gists match.",
                GistTab::Starred => "No starred gists yet.",
                _ => "No gists yet.",
            };
            let view = cx.weak_entity();
            let retry = Rc::new(move |cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    this.ask(0, cx);
                    cx.notify();
                });
            });
            state_box(self.account, &state, empty, retry, cx)
        } else {
            let (now, view) = (time::now(), cx.entity());
            let rows =
                list(self.list.clone(), move |i, window, cx| view.update(cx, |this, cx| this.row(i, now, window, cx)));
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(rows.size_full())
                .child(Scrollbar::vertical(&self.list))
                .into_any_element()
        };
        let whose = (!self.login.is_empty()).then(|| strong(self.login.clone()).text_color(color(p.fg_muted)));
        div()
            .id("gists-page")
            .key_context("Gists GistList Filterable")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(color(p.bg_default))
            .on_action(cx.listener(|this, _: &crate::search::FocusSearch, window, cx| {
                this.words.read(cx).focus_handle(cx).focus(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &crate::keys::FirstRow, _, cx| this.step(crate::keys::Movement::First, cx)),
            )
            .on_action(cx.listener(|this, _: &crate::keys::LastRow, _, cx| this.step(crate::keys::Movement::Last, cx)))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.step(crate::keys::Movement::Step(1), cx)))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.step(crate::keys::Movement::Step(-1), cx)))
            .on_action(cx.listener(|this, _: &OpenGist, _, cx| {
                if let Some(id) = this.selected.clone() {
                    this.open(&id, false, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                this.ask(0, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Leave, window, cx| this.focus.clone().focus(window, cx)))
            .child(
                page_column(window).flex_none().py(px(16.)).child(
                    vstack(16.)
                        .child(
                            hstack(12.)
                                .child(octicon(Octicon::CodeSquare, p.fg_muted).size(px(20.)))
                                .child(heading("Gists"))
                                .children(whose)
                                .child(div().flex_1())
                                // Only the user sees what they starred.
                                .when(self.login.is_empty(), |d| d.child(self.tabs(cx)))
                                .children(self.offers(cx).map(|id| {
                                    Button::new(id).primary().icon(Octicon::Plus).label("New gist").on_click(
                                        cx.listener(|this, e: &ClickEvent, w, cx| {
                                            this.create(e.modifiers().secondary(cx), w, cx)
                                        }),
                                    )
                                })),
                        )
                        .children(refused::banners(&self.refused, cx))
                        .child(self.bar(cx)),
                ),
            )
            .child(body)
    }
}

impl GistsPage {
    fn offers(&self, cx: &App) -> Option<&'static str> {
        hub(cx).read(cx).account(self.account).map(|_| "new-gist")
    }
    fn create(&self, background: bool, window: &mut Window, cx: &mut Context<Self>) {
        use ui::WindowExt;
        if self.offers(cx).is_none() {
            window.push_notification(ui::Notification::warning("This account is no longer available."), cx);
            return;
        }
        let account = self.account;
        cx.defer(move |cx| hub(cx).clone().update(cx, |h, cx| h.open(account, Route::NewGist, background, cx)));
    }
}

#[cfg(test)]
mod offer_checks {
    use super::*;
    use crate::{
        Page,
        code::testing::{self, Opened},
    };
    use core::prelude::v1::test;

    #[gpui_kit::test]
    fn navigation_never_opens_a_gist_hidden_by_filters(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        testing::install(dir.path(), cx);
        let page = Opened::new(cx, |w, cx| GistsPage::new(1, String::new(), Default::default(), w, cx));
        page.update(cx, |p, _, cx| {
            p.gists = ["one", "two"].map(|id| Gist { id: id.into(), ..Default::default() }).to_vec();
            p.filter(cx);
            p.step(crate::keys::Movement::Last, cx);
            assert_eq!(p.selected.as_deref(), Some("two"));
            p.step(crate::keys::Movement::First, cx);
            assert_eq!(p.selected.as_deref(), Some("one"));
            p.language = Some("Rust".into());
            p.filter(cx);
            p.step(crate::keys::Movement::Last, cx);
            assert!(p.selected.is_none());
        });
    }

    #[gpui_kit::test]
    fn new_gist_needs_an_account(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        testing::install(dir.path(), cx);
        let store = cx.update(|cx| crate::hub(cx).read(cx).store.clone());

        let opened = std::rc::Rc::new(std::cell::Cell::new(0));
        let page = Opened::new(cx, |w, cx| GistsPage::new(1, String::new(), Default::default(), w, cx));
        let command = page.update(cx, |p, _, cx| {
            let count = opened.clone();
            cx.subscribe(&crate::hub(cx).clone(), move |_, _, event: &crate::Open, _| {
                if matches!(event.place.route, Route::NewGist) {
                    count.set(count.get() + 1);
                }
            })
            .detach();
            p.actions(cx).pop().unwrap()
        });
        page.run(cx, &command);
        assert_eq!(opened.get(), 1);
        page.update(cx, |p, _, cx| {
            crate::hub(cx).clone().update(cx, |h, _| h.accounts.clear());
            assert!(p.actions(cx).is_empty());
        });
        page.run(cx, &command);
        assert_eq!(opened.get(), 1);
        assert_eq!(store.outbox(Some(1)).unwrap().len(), 0);
    }
}
