//! A PDF, page below page. Draws each page to a picture when it comes into sight.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
};

use gpui_kit::{prelude::*, *};
use sync::native::{self, PageSize};
use ui::{
    ActiveLook, Button, ButtonVariants, Input, InputEvent, InputState, Octicon, Scrollbar, Small, color, octicon,
};

use super::{notice, picture::forget};
use crate::bits::{gutter, hstack, icon_button};

const GAP: f32 = 16.;
/// How wide a page is before anybody zooms.
const WIDTH: f32 = 800.;
const ZOOMS: [f32; 9] = [0.25, 0.5, 0.75, 1., 1.25, 1.5, 2., 3., 4.];
/// The most pixels of a page's width that are drawn.
const SHARPEST: f32 = 4_000.;
/// Pictures of pages that stay in memory, unless more are in sight.
const KEPT: usize = 12;

pub struct PdfView {
    file: Arc<Path>,
    pages: Option<Result<Arc<Vec<PageSize>>, String>>,
    /// With the width in pixels they were drawn for.
    drawn: HashMap<usize, (u32, Option<Arc<Image>>)>,
    /// The order they came into sight, the newest last.
    order: Vec<usize>,
    /// The pages of the last frame.
    in_sight: HashSet<usize>,
    working: HashSet<usize>,
    zoom: usize,
    list: ListState,
    search: Option<Entity<InputState>>,
    wants_focus: bool,
    /// The text of every page in small letters, once somebody searched.
    texts: Option<Arc<Vec<String>>>,
    reading_texts: Option<Task<()>>,
    needle: String,
    matches: Vec<usize>,
    current: usize,
}

/// Pages with `needle`, once for every time it's there.
fn look(texts: &[String], needle: &str) -> Vec<usize> {
    if needle.is_empty() {
        return vec![];
    }
    texts.iter().enumerate().flat_map(|(page, text)| text.matches(needle).map(move |_| page)).collect()
}

/// Takes the pages out of `order` whose pictures can go, the oldest first. One in sight stays: it would be drawn again at
/// once, push out another, and so on without an end.
fn let_go(order: &mut Vec<usize>, in_sight: &HashSet<usize>) -> Vec<usize> {
    let mut over = order.len().saturating_sub(KEPT);
    let (gone, kept) = order.iter().partition(|page| {
        let goes = over > 0 && !in_sight.contains(page);
        over -= usize::from(goes);
        goes
    });
    *order = kept;
    gone
}

impl PdfView {
    pub fn new(file: Arc<Path>, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| this.drawn.values().filter_map(|(_, i)| i.as_ref()).for_each(|i| forget(i, cx)))
            .detach();
        let path = file.clone();
        let work = cx.background_spawn(async move { native::pdf_pages(&path) });
        cx.spawn(async move |this, cx| {
            let pages = work.await.map(Arc::new);
            let _ = this.update(cx, |this, cx| {
                this.list.reset(pages.as_ref().map_or(0, |pages| pages.len()));
                this.pages = Some(pages);
                cx.notify();
            });
        })
        .detach();
        Self {
            file,
            pages: None,
            drawn: HashMap::new(),
            order: vec![],
            in_sight: HashSet::new(),
            working: HashSet::new(),
            zoom: 3,
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            search: None,
            wants_focus: false,
            texts: None,
            reading_texts: None,
            needle: String::new(),
            matches: vec![],
            current: 0,
        }
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.search {
            Some(search) => search.read(cx).focus_handle(cx).focus(window, cx),
            None => self.wants_focus = true,
        }
        cx.notify();
    }

    /// The picture of a page. A worse one stays until the right one is there.
    fn page(&mut self, page: usize, width: u32, cx: &mut Context<Self>) -> Option<Arc<Image>> {
        self.order.retain(|p| *p != page);
        self.order.push(page);
        self.in_sight.insert(page);
        let known = self.drawn.get(&page).cloned();
        if known.as_ref().is_none_or(|(w, _)| *w != width) && self.working.insert(page) {
            let file = self.file.clone();
            let work = cx.background_spawn(async move {
                let png = native::pdf_page(&file, page, width as f32).ok()?;
                Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)))
            });
            cx.spawn(async move |this, cx| {
                let image = work.await;
                let _ = this.update(cx, |this, cx| {
                    this.working.remove(&page);
                    if let Some((_, Some(old))) = this.drawn.insert(page, (width, image)) {
                        forget(&old, cx);
                    }
                    for far in let_go(&mut this.order, &this.in_sight) {
                        if let Some((_, Some(old))) = this.drawn.remove(&far) {
                            forget(&old, cx);
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        known.and_then(|(_, image)| image)
    }

    fn looked_for(&mut self, needle: String, cx: &mut Context<Self>) {
        self.needle = needle;
        if let Some(texts) = &self.texts {
            self.matches = look(texts, &self.needle);
            self.current = 0;
            self.go(0, cx);
            return;
        }
        if self.reading_texts.is_some() {
            return;
        }
        let Some(Ok(pages)) = &self.pages else { return };
        let (file, count) = (self.file.clone(), pages.len());
        let read = async move { (0..count).map(|page| native::pdf_text(&file, page).to_lowercase()).collect() };
        let work = cx.background_spawn(read);
        self.reading_texts = Some(cx.spawn(async move |this, cx| {
            let texts: Vec<String> = work.await;
            let _ = this.update(cx, |this, cx| {
                this.reading_texts = None;
                this.texts = Some(Arc::new(texts));
                this.looked_for(this.needle.clone(), cx);
            });
        }));
    }

    fn go(&mut self, to: usize, cx: &mut Context<Self>) {
        self.current = to;
        if let Some(page) = self.matches.get(to) {
            self.list.scroll_to(ListOffset { item_ix: *page, offset_in_item: px(0.) });
        }
        cx.notify();
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.matches.len();
        if count > 0 {
            self.go((self.current + if forward { 1 } else { count - 1 }) % count, cx);
        }
    }

    fn copy_page(&self, page: usize, cx: &mut Context<Self>) {
        let file = self.file.clone();
        let work = cx.background_spawn(async move { native::pdf_text(&file, page) });
        cx.spawn(async move |_, cx| {
            let text = work.await;
            cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
        })
        .detach();
    }

    fn bar(&mut self, count: usize, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let search = self.search.get_or_insert_with(|| {
            let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
            cx.subscribe(&search, |this, search, e: &InputEvent, cx| match e {
                InputEvent::Change => this.looked_for(search.read(cx).value().trim().to_lowercase(), cx),
                InputEvent::PressEnter { shift, .. } => this.step(!shift, cx),
                _ => {}
            })
            .detach();
            search
        });
        if std::mem::take(&mut self.wants_focus) {
            search.read(cx).focus_handle(cx).focus(window, cx);
        }
        let search = search.clone();
        let p = cx.palette();
        let now = self.list.logical_scroll_top().item_ix.min(count.saturating_sub(1));
        let found = (!self.needle.is_empty()).then(|| match (&self.texts, self.matches.len()) {
            (None, _) => "Searching…".to_string(),
            (_, 0) => "No matches".into(),
            (_, all) => format!("{} of {all}", self.current + 1),
        });
        let zoom = |id: &'static str, icon, label: &'static str, closer: bool| {
            icon_button(id, icon, label, p).on_click(cx.listener(move |this, _, _, cx| {
                this.zoom = if closer { (this.zoom + 1).min(ZOOMS.len() - 1) } else { this.zoom.saturating_sub(1) };
                this.list.remeasure();
                cx.notify();
            }))
        };
        hstack(8.)
            .flex_none()
            .h(px(48.))
            .px(gutter(window))
            .border_b_1()
            .border_color(color(p.border_default))
            .text_size(px(12.))
            .child(div().text_color(color(p.fg_muted)).child(format!("Page {} of {count}", now + 1)))
            .child(
                Button::new("copy-page")
                    .small()
                    .ghost()
                    .label("Copy page's text")
                    .on_click(cx.listener(move |this, _, _, cx| this.copy_page(now, cx))),
            )
            .child(div().flex_1())
            .children(found.map(|found| div().text_color(color(p.fg_muted)).child(found)))
            .child(div().w(px(200.)).child(Input::new(&search).small().prefix(octicon(Octicon::Search, p.fg_muted))))
            .child(zoom("pdf-out", Octicon::Dash, "Zoom out", false))
            .child(div().w(px(44.)).text_center().child(format!("{}%", (ZOOMS[self.zoom] * 100.).round())))
            .child(zoom("pdf-in", Octicon::Plus, "Zoom in", true))
    }
}

impl Render for PdfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pages = match &self.pages {
            None => return div().size_full(),
            Some(Err(message)) => return notice(message.clone(), cx),
            Some(Ok(pages)) if pages.is_empty() => return notice("This PDF has no pages.", cx),
            Some(Ok(pages)) => pages.clone(),
        };
        self.in_sight.clear();
        let bar = self.bar(pages.len(), window, cx);
        let p = *cx.palette();
        let sharp = window.scale_factor();
        let zoom = ZOOMS[self.zoom];
        let draw = cx.processor(move |this: &mut Self, page: usize, _, cx| {
            let Some((w, h)) = pages.get(page).copied().filter(|(w, h)| *w > 0. && *h > 0.) else {
                return div().into_any_element();
            };
            let width = WIDTH * zoom;
            let image = this.page(page, (width * sharp).min(SHARPEST) as u32, cx);
            let paper = div()
                .id(("paper", page))
                .flex_none()
                .w(px(width))
                .h(px(width * h / w))
                .bg(white())
                .border_1()
                .border_color(color(p.border_default))
                .role(Role::Image)
                .aria_label(format!("Page {}", page + 1))
                .when(matches!(this.drawn.get(&page), Some((_, None))), |paper| {
                    paper.bg(color(p.bg_muted)).text_color(color(p.fg_muted)).child("This page can’t be drawn.")
                })
                .children(image.map(|image| img(image).size_full().object_fit(ObjectFit::Fill)));
            ui::guards_horizontal_scroll(
                div().id(("pdf-page", page)).w_full().overflow_x_scroll().restrict_scroll_to_axis(),
            )
            .flex()
            .p(px(GAP / 2.))
            .child(paper.mx_auto())
            .into_any_element()
        });
        div().size_full().flex().flex_col().child(bar).child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .bg(color(p.bg_muted))
                .child(list(self.list.clone(), draw).size_full())
                .child(Scrollbar::vertical(&self.list)),
        )
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn a_word_is_found_on_its_pages() {
        let texts = ["burn and burn".to_string(), String::new(), "a burn".into()];
        assert_eq!(look(&texts, "burn"), [0, 0, 2]);
        assert!(look(&texts, "").is_empty() && look(&texts, "coast").is_empty());
    }

    #[test]
    fn pictures_in_sight_are_never_let_go() {
        let mut order: Vec<usize> = (0..20).collect();
        assert_eq!(let_go(&mut order, &(0..20).collect()), [0; 0]);
        assert_eq!(let_go(&mut order, &(0..5).collect()), [5, 6, 7, 8, 9, 10, 11, 12]);
        assert_eq!(order.len(), KEPT);
        assert_eq!(let_go(&mut order, &HashSet::new()), [0; 0]);
    }
}
