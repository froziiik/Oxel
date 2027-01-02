//! Inside an artifact: its files, one of them open, and what failed if it holds test results.

use std::{
    collections::HashSet,
    ops::Range,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use github::actions::{Artifact, Artifacts, WorkflowRun, WorkflowRuns};
use gpui_kit::{prelude::*, *};
use render::{archive::Archive, junit::Report};
use store::Change;
use sync::{
    Priority, Want,
    actions::{self as wants, RunFilter},
};
use ui::{ActiveLook, Octicon, Small, Spinner, color, octicon, time};

use super::{Leave, Next, Previous, Refresh};
use crate::{
    Page, Route,
    bits::{EMPTY_LIST, counter, heading, hstack, leads_to, side_column, strong, tag, vstack},
    code::{format_bytes, state_box},
    hub,
};

/// Larger ones can be saved, but not looked into: they are held in memory.
const MOST: u64 = 100 << 20;
/// The largest single file that is shown.
const MOST_FILE: u64 = 10 << 20;
const MOST_LINE: usize = 2_000;
/// Failed tests that are drawn.
const FAILURES: usize = 200;

enum Reading {
    Waiting,
    Failed(String),
    Open(Arc<Archive>),
}

enum Shown {
    Loading,
    Lines(Arc<Vec<SharedString>>),
    Picture(Arc<Image>),
    Note(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pick {
    Tests,
    File(usize),
}

pub struct ArtifactPage {
    account: u64,
    repo: String,
    run: u64,
    id: u64,
    keys: HashSet<String>,
    artifact: Option<Artifact>,
    reading: Reading,
    fetching: bool,
    report: Option<Report>,
    /// What failed in the run before, once that is known.
    before: Option<HashSet<String>>,
    asked_before: bool,
    pick: Pick,
    shown: Shown,
    list: UniformListScrollHandle,
    focus: FocusHandle,
}

/// Brings the zip file into memory. The file on the disk is gone right after.
fn fetch(account: u64, repo: &str, artifact: u64, cx: &App) -> Task<Result<Arc<Archive>, String>> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = format!("oxel-look-{}-{}.zip", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let to: PathBuf = std::env::temp_dir().join(name);
    let answer = hub(cx).read(cx).engine.download_artifact(account, repo, artifact, to);
    cx.background_spawn(async move {
        let saved = answer.recv().await.unwrap_or_else(|_| Err("the download stopped".into()))?;
        let bytes = std::fs::read(&saved).map_err(|e| e.to_string());
        let _ = std::fs::remove_file(&saved);
        Archive::open(bytes?).map(Arc::new)
    })
}

/// The test results in an archive, from all files that hold any.
fn tests(archive: &Archive) -> Option<Report> {
    let mut all: Option<Report> = None;
    for (i, member) in archive.members.iter().enumerate() {
        if !member.name.to_ascii_lowercase().ends_with(".xml") {
            continue;
        }
        let found = archive.read(i, MOST_FILE).ok().and_then(|b| Report::parse(&String::from_utf8_lossy(&b)));
        if let Some(found) = found {
            all.get_or_insert_default().add(found);
        }
    }
    all
}

fn picture(name: &str) -> Option<ImageFormat> {
    match name.rsplit('.').next()?.to_ascii_lowercase().as_str() {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "gif" => Some(ImageFormat::Gif),
        "webp" => Some(ImageFormat::Webp),
        _ => None,
    }
}

fn look_at(archive: &Archive, index: usize) -> Shown {
    let bytes = match archive.read(index, MOST_FILE) {
        Ok(bytes) => bytes,
        Err(why) => return Shown::Note(why),
    };
    if picture(&archive.members[index].name).is_some() {
        let Some(mut decoded) = crate::code::kinds::picture::decode(&bytes) else {
            return Shown::Note("This picture couldn't be read.".into());
        };
        if decoded.width() > 4_000 || decoded.height() > 4_000 {
            decoded = decoded.thumbnail(4_000, 4_000);
        }
        return match crate::code::kinds::picture::encode(decoded) {
            Some(image) => Shown::Picture(image),
            None => Shown::Note("This picture couldn't be read.".into()),
        };
    }
    if bytes.iter().take(8000).any(|b| *b == 0) {
        return Shown::Note("This file isn't text, so there is nothing to show. Save the artifact to open it.".into());
    }
    let text = String::from_utf8_lossy(&bytes);
    let cut = |line: &str| SharedString::from(line[..line.floor_char_boundary(MOST_LINE)].replace('\t', "    "));
    Shown::Lines(Arc::new(text.lines().map(cut).collect()))
}

impl ArtifactPage {
    pub fn new(account: u64, repo: String, run: u64, id: u64, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| {
            if let Shown::Picture(image) = &this.shown {
                crate::code::kinds::picture::forget(image, cx);
            }
        })
        .detach();
        cx.subscribe(&hub(cx).clone(), |this, _, change: &Change, cx| {
            if matches!(change, Change::Page(account, key) if *account == this.account && this.keys.contains(key)) {
                this.reload(cx);
            }
        })
        .detach();
        let mut this = Self {
            account,
            repo,
            run,
            id,
            keys: HashSet::new(),
            artifact: None,
            reading: Reading::Waiting,
            fetching: false,
            report: None,
            before: None,
            asked_before: false,
            pick: Pick::File(0),
            shown: Shown::Loading,
            list: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
        };
        this.want(wants::artifacts(&this.repo, run), 60, cx);
        this.want(wants::run(&this.repo, run, None), 60, cx);
        this.reload(cx);
        this
    }

    fn want(&mut self, want: Want, max_age: u64, cx: &App) {
        self.keys.insert(want.key());
        hub(cx).read(cx).engine.want(self.account, want, Priority::Now, max_age);
    }

    fn artifacts_of(&self, run: u64, cx: &App) -> Option<Vec<Artifact>> {
        let pages = hub(cx).read(cx).saved_pages::<Artifacts>(self.account, &wants::artifacts(&self.repo, run));
        (!pages.is_empty()).then(|| pages.iter().flat_map(|page| page.artifacts.clone()).collect())
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.artifact = self.artifacts_of(self.run, cx).and_then(|list| list.into_iter().find(|a| a.id == self.id));
        self.start(cx);
        self.look_back(cx);
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let Some(artifact) = self.artifact.as_ref().filter(|_| !self.fetching) else { return };
        if !matches!(self.reading, Reading::Waiting) {
            return;
        }
        if artifact.expired {
            self.reading = Reading::Failed("GitHub has deleted this artifact, because its time was over.".into());
            return;
        }
        if artifact.size_in_bytes > MOST {
            self.reading = Reading::Failed(format!(
                "This artifact is too large to look into ({}). You can still save it from the run's page.",
                format_bytes(artifact.size_in_bytes)
            ));
            return;
        }
        self.fetching = true;
        let got = fetch(self.account, &self.repo, self.id, cx);
        cx.spawn(async move |this, cx| {
            let result = match got.await {
                Ok(archive) => {
                    let inside = archive.clone();
                    let report = cx.background_spawn(async move { tests(&inside) }).await;
                    Ok((archive, report))
                }
                Err(why) => Err(why),
            };
            let _ = this.update(cx, |this, cx| {
                this.fetching = false;
                match result {
                    Ok((archive, report)) => {
                        this.reading = Reading::Open(archive);
                        this.report = report;
                        let first = if this.report.is_some() { Pick::Tests } else { Pick::File(0) };
                        this.open(first, cx);
                        this.look_back(cx);
                    }
                    Err(why) => this.reading = Reading::Failed(format!("The artifact didn't load: {why}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Finds the same artifact of the run before this one, to tell new failures from old ones.
    fn look_back(&mut self, cx: &mut Context<Self>) {
        if self.asked_before || self.report.as_ref().is_none_or(|r| r.failures.is_empty()) {
            return;
        }
        let hub = hub(cx).clone();
        let Some(run) = hub.read(cx).saved::<WorkflowRun>(self.account, &wants::run(&self.repo, self.run, None)) else {
            return;
        };
        let filter = RunFilter {
            workflow: run.path.rsplit('/').next().unwrap_or_default().split('@').next().unwrap_or_default().into(),
            branch: run.head_branch.clone().unwrap_or_default(),
            status: "completed".into(),
            ..Default::default()
        };
        let list = wants::runs(&self.repo, &filter, 1);
        let Some(runs) = hub.read(cx).saved::<WorkflowRuns>(self.account, &list) else {
            if !self.keys.contains(&list.key()) {
                self.want(list, 300, cx);
            }
            return;
        };
        let Some(last) = runs.workflow_runs.iter().map(|r| r.id).filter(|id| *id < self.run).max() else { return };
        let Some(artifacts) = self.artifacts_of(last, cx) else {
            let want = wants::artifacts(&self.repo, last);
            if !self.keys.contains(&want.key()) {
                self.want(want, 300, cx);
            }
            return;
        };
        self.asked_before = true;
        let name = self.artifact.as_ref().map(|a| a.name.clone()).unwrap_or_default();
        let same = artifacts.into_iter().find(|a| a.name == name && !a.expired && a.size_in_bytes <= MOST);
        let Some(same) = same else { return };
        let got = fetch(self.account, &self.repo, same.id, cx);
        cx.spawn(async move |this, cx| {
            let Ok(archive) = got.await else { return };
            let report = cx.background_spawn(async move { tests(&archive) }).await;
            let _ = this.update(cx, |this, cx| {
                this.before = report.map(|r| r.failures.into_iter().map(|f| f.name).collect());
                cx.notify();
            });
        })
        .detach();
    }

    fn open(&mut self, pick: Pick, cx: &mut Context<Self>) {
        self.pick = pick;
        cx.notify();
        let (Pick::File(index), Reading::Open(archive)) = (pick, &self.reading) else { return };
        if archive.members.is_empty() {
            return;
        }
        if let Shown::Picture(image) = std::mem::replace(&mut self.shown, Shown::Loading) {
            crate::code::kinds::picture::forget(&image, cx);
        }
        let archive = archive.clone();
        self.list.scroll_to_item(0, ScrollStrategy::Top);
        cx.spawn(async move |this, cx| {
            let shown = cx.background_spawn(async move { look_at(&archive, index) }).await;
            let _ = this.update(cx, |this, cx| {
                // Another file may have been opened meanwhile.
                if this.pick == pick {
                    if let Shown::Picture(old) = std::mem::replace(&mut this.shown, shown) {
                        crate::code::kinds::picture::forget(&old, cx);
                    }
                    cx.notify();
                } else if let Shown::Picture(unused) = shown {
                    crate::code::kinds::picture::forget(&unused, cx);
                }
            });
        })
        .detach();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let Reading::Open(archive) = &self.reading else { return };
        let tests = usize::from(self.report.is_some());
        let count = archive.members.len() + tests;
        let now = match self.pick {
            Pick::Tests => 0,
            Pick::File(i) => i + tests,
        };
        let next = now.saturating_add_signed(by).min(count.saturating_sub(1));
        self.open(if next < tests { Pick::Tests } else { Pick::File(next - tests) }, cx);
    }

    // Drawing

    fn entry(&self, pick: Pick, icon: Octicon, name: String, detail: String, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let (active, id) = (
            self.pick == pick,
            match pick {
                Pick::Tests => usize::MAX,
                Pick::File(i) => i,
            },
        );
        hstack(8.)
            .id(("member", id))
            .role(Role::Tab)
            .aria_label(name.clone())
            .aria_selected(active)
            .w_full()
            .h(px(32.))
            .flex_none()
            .px(px(8.))
            .rounded(px(6.))
            .cursor_pointer()
            .when(active, |d| d.bg(color(p.control_transparent_bg_selected)))
            .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
            .on_click(cx.listener(move |this, _, _, cx| this.open(pick, cx)))
            .child(octicon(icon, p.fg_muted))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(div().flex_none().text_size(px(12.)).text_color(color(p.fg_muted)).child(detail))
            .into_any_element()
    }

    fn sidebar(&self, archive: &Archive, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let tests = self.report.as_ref().map(|report| {
            let words = match report.failures.len() {
                0 => "all passed".into(),
                n => format!("{n} failed"),
            };
            self.entry(Pick::Tests, Octicon::Beaker, "Test results".into(), words, cx)
        });
        let rows = uniform_list(
            "members",
            archive.members.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                let Reading::Open(archive) = &this.reading else { return vec![] };
                let archive = archive.clone();
                let row = |i: usize| {
                    let member = &archive.members[i];
                    this.entry(Pick::File(i), Octicon::File, member.name.clone(), format_bytes(member.size), cx)
                };
                range.map(row).collect()
            }),
        );
        vstack(8.)
            .flex_none()
            .w(px(if window.viewport_size().width >= px(1012.) { 320. } else { 240. }))
            .h_full()
            .p(px(16.))
            .border_r_1()
            .border_color(color(p.border_default))
            .children(tests)
            .child(rows.flex_1().min_h_0())
            .into_any_element()
    }

    fn results(&self, report: &Report, window: &Window, cx: &App) -> AnyElement {
        let p = cx.palette();
        let code = cx.look().code_font.clone();
        let row = |(i, failed): (usize, &render::junit::Failure)| {
            let old = self.before.as_ref().map(|b| b.contains(&failed.name));
            let mark = old.map(|old| match old {
                true => tag("Also failed before", p.fg_muted, p.border_default),
                false => tag("New", p.fg_danger, p.fg_danger),
            });
            let mut detail = failed.detail.lines().take(20).collect::<Vec<_>>().join("\n");
            detail.truncate(detail.floor_char_boundary(4000));
            vstack(4.)
                .px(px(16.))
                .py(px(10.))
                .when(i > 0, |d| d.border_t_1().border_color(color(p.border_muted)))
                .child(
                    hstack(8.)
                        .child(octicon(Octicon::XCircleFill, p.fg_danger))
                        .child(strong(failed.name.clone()).flex_1().min_w_0().truncate())
                        .children(mark),
                )
                .when(!failed.message.is_empty(), |d| d.child(div().child(failed.message.clone())))
                .when(!detail.is_empty(), |d| {
                    d.child(
                        div()
                            .p(px(8.))
                            .rounded(px(6.))
                            .bg(color(p.bg_muted))
                            .font_family(code.clone())
                            .text_size(px(12.))
                            .child(detail),
                    )
                })
        };
        let count = report.failures.len();
        let words = format!("{} passed, {} skipped", report.passed, report.skipped);
        let more = count.saturating_sub(FAILURES);
        let head = hstack(8.)
            .px(px(16.))
            .h(px(40.))
            .bg(color(p.bg_muted))
            .rounded_t(px(6.))
            .child(strong("Failed tests"))
            .child(counter(count, p))
            .child(div().flex_1())
            .child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(words));
        let rows = report.failures.iter().take(FAILURES).enumerate().map(row);
        let body = vstack(0.).border_t_1().border_color(color(p.border_default)).children(rows);
        div()
            .id("test-results")
            .size_full()
            .overflow_y_scroll()
            .py(px(16.))
            .child(
                side_column(window).child(
                    div()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(color(p.border_default))
                        .child(head)
                        .child(body.when(count == 0, |d| d.child(div().p(px(16.)).child("Every test passed."))))
                        .when(more > 0, |d| {
                            d.child(div().p(px(16.)).child(format!("{more} more failed. They are in the files.")))
                        }),
                ),
            )
            .into_any_element()
    }

    fn content(&self, window: &Window, cx: &App) -> AnyElement {
        let p = cx.palette();
        let note = |text: String| {
            let words = div().text_color(color(p.fg_muted)).child(text);
            hstack(0.).size_full().justify_center().child(words).into_any_element()
        };
        if let (Pick::Tests, Some(report)) = (self.pick, &self.report) {
            return self.results(report, window, cx);
        }
        match &self.shown {
            _ if matches!(&self.reading, Reading::Open(a) if a.members.is_empty()) => note("This zip is empty.".into()),
            Shown::Loading => hstack(0.).size_full().justify_center().child(Spinner::new().small()).into_any_element(),
            Shown::Note(why) => note(why.clone()),
            Shown::Picture(image) => hstack(0.)
                .size_full()
                .p(px(24.))
                .justify_center()
                .child(img(image.clone()).max_w_full().max_h_full().object_fit(ObjectFit::ScaleDown))
                .into_any_element(),
            Shown::Lines(lines) => {
                let (lines, count) = (lines.clone(), lines.len());
                let (muted, code) = (color(p.fg_muted), cx.look().code_font.clone());
                let widest = lines.iter().enumerate().max_by_key(|(_, l)| l.len()).map(|(i, _)| i);
                let list = uniform_list("artifact-lines", count, move |range: Range<usize>, _, _| {
                    let row = |i: usize| {
                        let number = div().flex_none().w(px(56.)).pr(px(16.)).text_color(muted).text_right();
                        div()
                            .flex()
                            .h(px(20.))
                            .whitespace_nowrap()
                            .child(number.child((i + 1).to_string()))
                            .child(lines[i].clone())
                    };
                    range.map(row).collect()
                })
                .with_width_from_item(widest)
                .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                .track_scroll(&self.list)
                .size_full()
                .py(px(8.))
                .font_family(code)
                .text_size(px(12.))
                .line_height(px(20.));
                ui::guards_horizontal_scroll(
                    div()
                        .id("artifact-lines-scroll")
                        .relative()
                        .size_full()
                        .child(list)
                        .child(ui::Scrollbar::vertical(&self.list))
                        .child(ui::Scrollbar::horizontal(&self.list)),
                )
                .into_any_element()
            }
        }
    }
}

impl Focusable for ArtifactPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for ArtifactPage {
    fn title(&self, _: &App) -> SharedString {
        self.artifact.as_ref().map_or("Artifact".into(), |a| a.name.clone().into())
    }

    fn heading(&self, _: &App) -> SharedString {
        format!("{} · Actions", self.repo.replace('/', " / ")).into()
    }

    fn icon(&self, cx: &App) -> (Octicon, u32) {
        (Octicon::Package, cx.palette().fg_muted)
    }

    fn route(&self) -> Option<Route> {
        Some(Route::Artifact { repo: self.repo.clone(), run: self.run, id: self.id })
    }
}

impl Render for ArtifactPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let page = div()
            .id("artifact-page")
            .key_context("Actions")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(color(p.bg_default))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Leave, window, cx| this.focus.clone().focus(window, cx)))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                if matches!(this.reading, Reading::Failed(_)) {
                    this.reading = Reading::Waiting;
                }
                this.want(wants::artifacts(&this.repo, this.run), 0, cx);
                this.reload(cx);
            }));
        let Some(artifact) = self.artifact.clone() else {
            let key = wants::artifacts(&self.repo, self.run).key();
            let state = hub(cx).read(cx).engine.page_state(self.account, &key);
            let view = cx.weak_entity();
            let retry = std::rc::Rc::new(move |cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    this.want(wants::artifacts(&this.repo, this.run), 0, cx);
                    cx.notify();
                });
            });
            return page.child(state_box(self.account, &state, "This artifact isn't here.", retry, cx));
        };
        let run = Route::Run { repo: self.repo.clone(), id: self.run, attempt: None, job: None };
        let back = leads_to(div().id("artifact-run").aria_label("Back to the run"), self.account, run);
        let kept = artifact.expires_at.as_deref().and_then(time::day).map(|day| format!("GitHub keeps it until {day}"));
        let facts = [Some(format_bytes(artifact.size_in_bytes)), kept.filter(|_| !artifact.expired)];
        let facts = facts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let head = vstack(4.)
            .flex_none()
            .px(px(24.))
            .pt(px(12.))
            .pb(px(16.))
            .border_b_1()
            .border_color(color(p.border_default))
            .child(
                hstack(4.)
                    .text_size(px(12.))
                    .child(octicon(Octicon::ArrowLeft, p.fg_muted).size(px(12.)))
                    .child(back.text_color(color(p.fg_link)).child("Back to the run")),
            )
            .child(
                hstack(8.)
                    .child(octicon(Octicon::Package, p.fg_muted).size(px(20.)))
                    .child(heading(artifact.name.clone()))
                    .child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(facts)),
            );
        let body = match &self.reading {
            Reading::Open(archive) => {
                let archive = archive.clone();
                let content = div().flex_1().min_w_0().h_full().child(self.content(window, cx));
                div().flex().flex_1().min_h_0().child(self.sidebar(&archive, window, cx)).child(content)
            }
            Reading::Waiting => {
                hstack(8.).h(px(EMPTY_LIST)).justify_center().child(Spinner::new().small()).child("Fetching the zip…")
            }
            Reading::Failed(why) => hstack(0.)
                .h(px(EMPTY_LIST))
                .justify_center()
                .child(div().text_color(color(p.fg_muted)).child(why.clone())),
        };
        page.child(head).child(body)
    }
}
