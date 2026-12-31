//! The code search on this Mac: its switches, and the files it found.

use git::Search;
use gpui_kit::{prelude::*, *};
use serde::{Deserialize, Serialize};
use ui::{ActiveLook, Button, ButtonVariants, DropdownMenu, Octicon, Tooltip, color, menu_item, octicon};

use super::{
    clone_search::{self, FoundFile, MOST, News, Place},
    code_query::CodeQuery,
    code_search::CodeSearchPage,
};
use crate::{
    bits::{grouped, hstack, icon_button, page_row, strong, vstack},
    hub,
};

/// Whether the last search was on this Mac.
const ON_MAC: &str = "search_on_mac";
const OPTIONS: &str = "search_options";
/// So many lines of a file show at first.
const LINES: usize = 10;
/// Lines before and after a match, when the user wants some.
const AROUND: usize = 2;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Options {
    case: bool,
    words: bool,
    regex: bool,
    around: bool,
}

#[derive(Default)]
pub(super) struct MacResults {
    pub files: Vec<FoundFile>,
    /// Files that show all their lines.
    opened: std::collections::HashSet<usize>,
    count: usize,
    too_many: bool,
    problem: Option<String>,
    /// The branch to search. `None` for the files on disk.
    rev: Option<String>,
    branches: Vec<String>,
    /// No clone was known when the page opened.
    waits: bool,
}

fn mark(cx: &App) -> HighlightStyle {
    let back = color(cx.palette().bg_attention_muted);
    HighlightStyle { background_color: Some(back), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() }
}

impl CodeSearchPage {
    fn places(&self, cx: &App) -> Vec<Place> {
        let hub = hub(cx).read(cx);
        let clones: Vec<_> = match &self.repo {
            Some(repo) => hub.clone_of(repo).into_iter().collect(),
            None => hub.clones.iter().collect(),
        };
        let rev = &self.mac.rev;
        clones.into_iter().map(|clone| Place { revs: rev.iter().cloned().collect(), ..Place::of(clone) }).collect()
    }

    /// Chooses this Mac if there is something to search, unless the user prefers GitHub.
    pub(super) fn start_on_mac(&mut self, cx: &mut Context<Self>) {
        let store = hub(cx).read(cx).store.clone();
        self.options = store.setting(OPTIONS).ok().flatten().unwrap_or_default();
        let wanted = store.setting(ON_MAC).ok().flatten().unwrap_or(true);
        self.mac.waits = self.places(cx).is_empty();
        self.on_mac = wanted && !CodeQuery::parse(&self.query).only_github && !self.places(cx).is_empty();
        self.read_branches(cx);
        self.search_mac(cx);
    }

    /// The clones are looked for when the app starts, which can take longer than opening this page.
    pub(super) fn clones_came(&mut self, cx: &mut Context<Self>) {
        if self.mac.waits && !self.places(cx).is_empty() {
            self.start_on_mac(cx);
        }
        cx.notify();
    }

    fn read_branches(&mut self, cx: &mut Context<Self>) {
        if self.repo.is_none() || !self.mac.branches.is_empty() {
            return;
        }
        let Some(place) = self.places(cx).pop() else { return };
        let read = cx.background_spawn(async move {
            let branches = git::Repo::open(&place.path).and_then(|repo| repo.branches()).unwrap_or_default();
            let full = |b: git::Branch| b.remote.map_or(b.name.clone(), |remote| format!("{remote}/{}", b.name));
            branches.into_iter().map(full).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let branches = read.await;
            let _ = this.update(cx, |this, cx| {
                this.mac.branches = branches;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn search_soon(&mut self, cx: &mut Context<Self>) {
        self.typing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
            let _ = this.update(cx, |this, cx| {
                let typed = this.input.read(cx).value().trim().to_string();
                if typed != this.query {
                    this.query = typed;
                    this.search_mac(cx);
                }
            });
        }));
    }

    /// Searches the clones from the start.
    pub(super) fn search_mac(&mut self, cx: &mut Context<Self>) {
        (self.running, self.selected) = (None, None);
        (self.mac.files, self.mac.opened) = Default::default();
        (self.mac.count, self.mac.too_many, self.mac.problem) = Default::default();
        cx.notify();
        if !self.on_mac {
            return;
        }
        self.list.reset(0);
        let query = CodeQuery::parse(&self.query);
        if query.text.is_empty() {
            return;
        }
        let Options { case, words, regex, around } = self.options;
        let search = Search {
            text: query.text.clone(),
            regex: regex || query.regex,
            case,
            words,
            rev: None,
            paths: query.patterns(),
            without: query.patterns_without(),
            context: if around { AROUND } else { 0 },
        };
        let (news, running) = clone_search::start(self.places(cx), search, query, cx);
        self.running = Some(running);
        // Another search takes the place of this task, which ends it.
        self.mac_news = Some(cx.spawn(async move |this, cx| {
            while let Ok(news) = news.recv().await {
                if this.update(cx, |this, cx| this.take_news(news, cx)).is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.running = None;
                cx.notify();
            });
        }));
    }

    fn take_news(&mut self, news: News, cx: &mut Context<Self>) {
        match news {
            News::Files(files) => {
                let before = self.mac.files.len();
                self.mac.count += files.iter().map(FoundFile::count).sum::<usize>();
                self.list.splice(before..before, files.len());
                self.mac.files.extend(files);
            }
            News::TooMany => self.mac.too_many = true,
            News::Problem(problem) => self.mac.problem = Some(problem),
        }
        cx.notify();
    }

    fn go_to(&mut self, on_mac: bool, window: &mut Window, cx: &mut Context<Self>) {
        let _ = hub(cx).read(cx).store.set_setting(ON_MAC, &on_mac);
        self.on_mac = on_mac;
        self.read_branches(cx);
        let typed = self.input.read(cx).value().trim().to_string();
        self.run_query(typed, window, cx);
    }

    fn choose(&mut self, change: impl Fn(&mut Options), cx: &mut Context<Self>) {
        change(&mut self.options);
        let _ = hub(cx).read(cx).store.set_setting(OPTIONS, &self.options);
        self.search_mac(cx);
    }

    pub(super) fn open_found(&self, index: usize, background: bool, cx: &mut App) {
        if let Some(file) = self.mac.files.get(index) {
            clone_search::open(self.account, file.clone(), file.first(), background, cx);
        }
    }

    /// The row under the field: where to search, how, and what came out.
    pub(super) fn below_field(&self, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let row = hstack(8.).flex_wrap().text_size(px(12.)).text_color(color(p.fg_muted));
        let places = self.places(cx).len();
        let side = |id: &'static str, label: &'static str, on_mac: bool| {
            let active = self.on_mac == on_mac;
            div()
                .id(id)
                .role(Role::Tab)
                .aria_label(label)
                .aria_selected(active)
                .px(px(8.))
                .py(px(2.))
                .rounded(px(4.))
                .cursor_pointer()
                .map(|d| match active {
                    true => d
                        .bg(color(p.bg_neutral_muted))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(p.fg_default)),
                    false => d.hover(|s| s.text_color(color(p.fg_default))),
                })
                .on_click(cx.listener(move |this, _, window, cx| this.go_to(on_mac, window, cx)))
                .child(label)
        };
        let row = row.when(places > 0, |d| {
            d.child(
                hstack(2.)
                    .p(px(2.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color(p.border_default))
                    .child(side("search-mac", ui::mac!("This Mac"), true))
                    .child(side("search-github", "GitHub", false)),
            )
        });
        if !self.on_mac {
            let count = self.total_count.map(|n| strong(plural(n as usize, "result")));
            return row.children(count).child("GitHub's code search API searches default branches only.");
        }
        let switch = |id: &'static str, label: &'static str, on: bool, change: fn(&mut Options)| {
            Button::new(id)
                .small()
                .when(!on, |b| b.ghost())
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| this.choose(change, cx)))
        };
        let o = self.options;
        let view = cx.weak_entity();
        let branches = self.mac.branches.clone();
        let rev = (self.repo.is_some() && !branches.is_empty()).then(|| {
            let label = self.mac.rev.clone().unwrap_or_else(|| "Files on disk".into());
            Button::new("search-rev").small().icon(Octicon::GitBranch).label(label).dropdown_caret(true).dropdown_menu(
                move |menu, _, _| {
                    let item = |name: String, rev: Option<String>| {
                        let view = view.clone();
                        menu_item(name, Octicon::GitBranch).on_click(move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.mac.rev = rev.clone();
                                this.search_mac(cx);
                            });
                        })
                    };
                    let all = branches.iter().take(30).map(|b| item(b.clone(), Some(b.clone())));
                    all.fold(menu.item(item("Files on disk".into(), None)), |menu, one| menu.item(one))
                },
            )
        });
        let files = self.mac.files.len();
        let count = match (self.mac.count, self.running.is_some()) {
            (0, _) => None,
            _ if self.mac.too_many => Some(format!("The first {} results", grouped(MOST as u64))),
            (n, going) => {
                let so_far = if going { " so far" } else { "" };
                Some(format!("{} in {}{so_far}", plural(n, "result"), plural(files, "file")))
            }
        };
        row.child(switch("match-case", "Match case", o.case, |o| o.case = !o.case))
            .child(switch("whole-words", "Whole words", o.words, |o| o.words = !o.words))
            .child(switch("regex", "Regular expression", o.regex, |o| o.regex = !o.regex))
            .child(switch("around", "Lines around", o.around, |o| o.around = !o.around))
            .children(rev)
            .child(div().flex_1())
            .children(count.map(strong))
    }

    pub(super) fn nothing_on_mac(&self, cx: &App) -> AnyElement {
        let p = cx.palette();
        let (says, tint) = match &self.mac.problem {
            Some(problem) => (problem.clone(), p.fg_danger),
            None if self.running.is_some() => ("Searching…".into(), p.fg_muted),
            None => (ui::mac!("No code on this Mac matched that search.").into(), p.fg_muted),
        };
        let says = div().max_w(px(560.)).text_center().text_color(color(tint)).child(says);
        div().flex_1().flex().items_center().justify_center().p(px(24.)).child(says).into_any_element()
    }

    pub(super) fn found_row(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(file) = self.mac.files.get(index) else { return div().into_any_element() };
        let p = cx.palette();
        let look = cx.look().clone();
        let selected = self.selected == Some(index);
        let all = self.mac.opened.contains(&index);
        let shown = if all { file.lines.len() } else { file.lines.len().min(LINES) };
        let account = self.account;
        let lines = file.lines[..shown].iter().enumerate().map(|(i, line)| {
            let number = line.line;
            // A gap between two places.
            let apart = i > 0 && file.lines[i - 1].line + 1 < number && self.options.around;
            let marks: Vec<_> = line.hits.iter().filter(|h| !h.is_empty()).map(|h| (h.clone(), mark(cx))).collect();
            let text = SharedString::from(line.text.clone());
            let file = file.clone();
            hstack(0.)
                .id(("found-line", number))
                .role(Role::Link)
                .aria_label(format!("Line {number}: {}", line.text.trim()))
                .w_full()
                .when(apart, |d| d.border_t_1().border_color(color(p.border_muted)))
                .cursor_pointer()
                .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                .on_click(move |e, _, cx| {
                    clone_search::open(account, file.clone(), number, e.modifiers().secondary(cx), cx);
                })
                .child(
                    div()
                        .flex_none()
                        .w(px(56.))
                        .pr(px(12.))
                        .text_right()
                        .text_color(color(p.fg_muted))
                        .child(number.to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(line.hits.is_empty(), |d| d.text_color(color(p.fg_muted)))
                        .child(StyledText::new(text).with_highlights(marks)),
                )
        });
        let lines: Vec<_> = lines.collect();
        let rest = file.lines.len() - shown;
        let more = (rest > 0).then(|| {
            div()
                .id("more-lines")
                .role(Role::Button)
                .aria_label(format!("Show {} more in {}", plural(rest, "line"), file.path))
                .px(px(16.))
                .py(px(6.))
                .border_t_1()
                .border_color(color(p.border_muted))
                .text_size(px(12.))
                .text_color(color(p.fg_link))
                .cursor_pointer()
                .hover(|s| s.underline())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.mac.opened.insert(index);
                    this.list.splice(index..index + 1, 1);
                    cx.notify();
                }))
                .child(format!("Show {} more", plural(rest, "line")))
        });
        let to_edit = file.clone();
        let head = hstack(8.)
            .px(px(16.))
            .py(px(6.))
            .bg(color(p.bg_muted))
            .border_b_1()
            .border_color(color(p.border_muted))
            .child(octicon(Octicon::FileCode, p.fg_muted))
            .when(self.repo.is_none(), |d| {
                d.child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(file.place.name.clone()))
            })
            .child(
                div()
                    .id("found-file")
                    .role(Role::Link)
                    .aria_label(format!("Open {}", file.path))
                    .min_w_0()
                    .truncate()
                    .font_family(look.code_font.clone())
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(p.fg_link))
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                        this.open_found(index, e.modifiers().secondary(cx), cx);
                    }))
                    .child(file.path.clone()),
            )
            .child(div().flex_1())
            .when(file.rev.is_none(), |d| {
                d.child(
                    icon_button("edit-found", Octicon::Pencil, "Open in your editor", p)
                        .tooltip(|w, cx| Tooltip::new("Open in your editor").build(w, cx))
                        .on_click(move |_, _, cx| clone_search::edit(&to_edit, to_edit.first(), cx)),
                )
            });
        let card = vstack(0.)
            .w_full()
            .mt(px(16.))
            .rounded(px(6.))
            .border_1()
            .border_color(color(if selected { p.border_accent_emphasis } else { p.border_default }))
            .overflow_hidden()
            .child(head)
            .child(
                vstack(0.)
                    .py(px(4.))
                    .font_family(look.code_font.clone())
                    .text_size(look.code_size)
                    .line_height(look.code_size * 1.667)
                    .children(lines),
            )
            .children(more);
        page_row(window, card).id(("found", index)).into_any_element()
    }
}

fn plural(n: usize, what: &str) -> String {
    format!("{} {what}{}", grouped(n as u64), if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::{super::testing, *};
    use crate::CloneInfo;

    #[gpui_kit::test]
    fn a_clone_is_searched_while_the_user_types(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        testing::install(dir.path(), cx);
        let path = dir.path().join("rocket");
        std::fs::create_dir_all(&path).unwrap();
        let made = std::process::Command::new("git").args(["init", "-q"]).current_dir(&path).status().unwrap();
        assert!(made.success());
        std::fs::write(path.join("a.rs"), "fn launch() {}\nfn Launch() {}\n").unwrap();
        cx.update(|cx| {
            let clone = CloneInfo {
                path,
                name: "rocket".into(),
                github: Some("acme/rocket".into()),
                branch: None,
                ahead: 0,
                behind: 0,
                changes: 0,
            };
            hub(cx).clone().update(cx, |hub, cx| hub.put_clone(clone, cx));
        });
        let new = |query: &str, cx: &mut TestAppContext| {
            let query = query.to_string();
            cx.add_window(|window, cx| CodeSearchPage::new(1, Some("acme/rocket".into()), query, window, cx))
        };
        // Git answers from its own process, which the test's clock doesn't know about.
        let settle = |window: WindowHandle<CodeSearchPage>, cx: &mut TestAppContext| {
            for _ in 0..200 {
                cx.run_until_parked();
                let done = window.update(cx, |page, _, _| page.running.is_none()).unwrap();
                if done {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        let window = new("", cx);
        cx.write_to_clipboard(ClipboardItem::new_string("Launch".into()));
        window.update(cx, |page, window, cx| page.input.focus_handle(cx).focus(window, cx)).unwrap();
        cx.simulate_keystrokes(window.into(), "secondary-v");
        cx.executor().advance_clock(std::time::Duration::from_millis(200));
        settle(window, cx);
        window
            .update(cx, |page, _, cx| {
                assert!(page.on_mac);
                assert_eq!((page.mac.files.len(), page.mac.count, page.query.as_str()), (1, 2, "Launch"));
                page.choose(|o| o.case = true, cx);
            })
            .unwrap();
        settle(window, cx);
        window.update(cx, |page, _, _| assert_eq!(page.mac.count, 1)).unwrap();
        // Words that only GitHub knows are for GitHub.
        let window = new("launch org:acme", cx);
        window.update(cx, |page, _, _| assert!(!page.on_mac)).unwrap();
    }
}
