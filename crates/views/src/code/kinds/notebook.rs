//! A Jupyter notebook: a list with a row for every cell and every result.

use std::{collections::HashSet, ops::Range, rc::Rc, sync::Arc};

use gpui_kit::{prelude::*, *};
use render::{
    files::notebook::{Notebook, Part},
    html::{self, Block, Span, Style},
};
use store::Change;
use sync::{Priority, files as wants};
use ui::{ActiveLook, Octicon, Palette, RichText, Scrollbar, TextBetween, color, keep_selection, octicon};

use super::{notice, picture};
use crate::{
    bits::hstack,
    content::{Draw, Fold, OnFold, PART, text_between},
    hub,
};

/// Lines of one cell or result that are drawn. A row is drawn as a whole.
const MAX_LINES: usize = 400;
const MAX_LINE: usize = 1_000;
/// A picture is made smaller than this before it is drawn.
const MAX_SIDE: u32 = 1_600;
/// Points of all pictures together, about 100 MB once they are drawn.
pub const MAX_POINTS: u64 = 24_000_000;
/// Room for `In [12]:`.
const MARGIN: f32 = 80.;
/// How long GitHub's HTML of the same text stays good.
const DAY: u64 = 24 * 60 * 60;

pub type Colors = Vec<(Range<usize>, Hsla)>;

/// A cell or a result, ready to be drawn.
pub enum Shown {
    /// A quote holds the blocks, so text can be copied across them.
    Markdown {
        source: String,
        blocks: Block,
        done: bool,
    },
    Code {
        count: Option<u64>,
        block: Block,
    },
    Output {
        block: Block,
        error: bool,
    },
    Html(Block),
    Picture(Arc<Image>, f32, f32),
    Note(&'static str),
}

impl Shown {
    pub fn block(&self) -> Option<&Block> {
        match self {
            Self::Markdown { blocks: block, .. }
            | Self::Code { block, .. }
            | Self::Output { block, .. }
            | Self::Html(block) => Some(block),
            Self::Picture(..) | Self::Note(_) => None,
        }
    }
}

pub struct NotebookView {
    account: u64,
    repo: String,
    language: String,
    parts: Option<Result<Vec<Shown>, String>>,
    colors: Arc<Vec<Colors>>,
    /// The theme that the colors are for, or that they are being made for.
    theme: &'static str,
    folds: HashSet<Fold>,
    list: ListState,
}

fn code_block(text: &str) -> Block {
    let mut lines: Vec<String> = text.split('\n').take(MAX_LINES).map(|l| l.chars().take(MAX_LINE).collect()).collect();
    let more = text.split('\n').count() - lines.len();
    if more > 0 {
        lines.push(format!("… {more} more lines, see Code"));
    }
    let text = lines.join("\n").replace('\t', "    ");
    Block::Code { lang: None, text: vec![Span { text, style: Style::default() }] }
}

pub fn code_text(block: &Block) -> &str {
    let Block::Code { text, .. } = block else { return "" };
    text.first().map_or("", |span| &span.text)
}

fn picture(bytes: &[u8], left: &mut u64) -> Option<Shown> {
    let mut picture = picture::decode(bytes)?;
    if picture.width().max(picture.height()) > MAX_SIDE {
        picture = picture.thumbnail(MAX_SIDE, MAX_SIDE);
    }
    let (width, height) = (picture.width(), picture.height());
    *left = left.checked_sub(u64::from(width) * u64::from(height))?;
    Some(Shown::Picture(picture::encode(picture)?, width as f32, height as f32))
}

pub fn shown(part: Part, left: &mut u64) -> Shown {
    match part {
        Part::Markdown(source) => {
            Shown::Markdown { blocks: Block::Quote(vec![code_block(&source)]), source, done: false }
        }
        Part::Code { count, text } => Shown::Code { count, block: code_block(&text) },
        Part::Raw(text) => Shown::Output { block: code_block(&text), error: false },
        Part::Output { text, error } => Shown::Output { block: code_block(&text), error },
        Part::Html(blocks) => Shown::Html(Block::Quote(blocks)),
        Part::Picture(_) if *left == 0 => Shown::Note("This picture isn't shown, there are too many."),
        Part::Picture(bytes) => picture(&bytes, left).unwrap_or(Shown::Note("This picture can't be shown.")),
    }
}

/// The colors of code, by their place in the text.
pub fn colors_of(language: &str, cell: &str, palette: &'static Palette) -> Colors {
    if cell.is_empty() {
        return vec![];
    }
    let lines: Vec<String> = cell.split('\n').map(String::from).collect();
    let mut at = 0;
    let mut out = vec![];
    for (line, marks) in lines.iter().zip(ui::highlight(language, &lines, palette)) {
        out.extend(marks.into_iter().map(|(r, hue)| (at + r.start..at + r.end, hue)));
        at += line.len() + 1;
    }
    out
}

impl Shown {
    pub fn draw(&self, colors: &[(Range<usize>, Hsla)], mut draw: Draw, window: &Window, cx: &App) -> Div {
        let (p, look) = (cx.palette(), cx.look());
        let part = self;
        match self {
            Shown::Markdown { blocks, .. } => {
                let Block::Quote(blocks) = blocks else { return div() };
                div().children(draw.blocks(blocks, false, Some(window), cx))
            }
            Shown::Html(Block::Quote(blocks)) => div().children(draw.blocks(blocks, false, Some(window), cx)),
            Shown::Html(_) => div(),
            Shown::Code { block, .. } | Shown::Output { block, .. } => {
                let text = SharedString::from(code_text(block).to_string());
                let marks =
                    colors.iter().map(|(r, c)| (r.clone(), HighlightStyle { color: Some(*c), ..Default::default() }));
                let rich = RichText {
                    id: "cell-text".into(),
                    // As `Draw` counts, which hands out the text when it is copied.
                    order: draw.order << PART | 2,
                    styled: StyledText::new(text.clone()).with_highlights(marks),
                    text,
                    code: vec![],
                    links: [].into(),
                    on_link: Rc::new(|_, _, _, _| {}),
                    copy: None,
                };
                let (code, error) =
                    (matches!(part, Shown::Code { .. }), matches!(part, Shown::Output { error: true, .. }));
                div().child(
                    ui::guards_horizontal_scroll(
                        div()
                            .id(("cell-box", draw.order as usize))
                            .w_full()
                            .flex()
                            .px(px(12.))
                            .py(px(if code { 10. } else { 6. }))
                            .rounded(px(6.))
                            .when(code, |d| d.bg(color(p.bg_muted)).border_1().border_color(color(p.border_muted)))
                            .when(error, |d| d.bg(color(p.bg_danger_muted)))
                            .overflow_x_scroll()
                            .restrict_scroll_to_axis(),
                    )
                    .font_family(look.code_font.clone())
                    .text_size(look.code_size)
                    .line_height(look.code_size * 1.5)
                    .whitespace_nowrap()
                    .child(div().flex_none().min_w_full().child(rich)),
                )
            }
            Shown::Picture(image, w, h) => {
                let shrink = (draw.width / w).min(1.);
                div().p(px(8.)).child(
                    // Most plots expect white behind them.
                    div()
                        .w(px(w * shrink))
                        .h(px(h * shrink))
                        .bg(white())
                        .child(img(image.clone()).size_full().object_fit(ObjectFit::Contain)),
                )
            }
            Shown::Note(note) => div().child(
                hstack(8.)
                    .px(px(12.))
                    .text_color(color(p.fg_muted))
                    .child(octicon(Octicon::FileMedia, p.fg_muted))
                    .child(*note),
            ),
        }
    }
}

impl NotebookView {
    pub fn new(account: u64, repo: &str, text: Arc<String>, cx: &mut Context<Self>) -> Self {
        let hub = hub(cx).clone();
        cx.subscribe(&hub, |this, _, change: &Change, cx| match change {
            Change::Page(account, key) if *account == this.account => this.answered(key, cx),
            Change::Image(_) => cx.notify(),
            _ => {}
        })
        .detach();
        cx.on_release(|this, cx| {
            for part in this.parts.iter().flatten().flatten() {
                if let Shown::Picture(image, ..) = part {
                    picture::forget(image, cx);
                }
            }
        })
        .detach();
        let work = cx.background_spawn(async move {
            let book = Notebook::parse(&text)?;
            let mut left = MAX_POINTS;
            let mut parts: Vec<_> = book.parts.into_iter().map(|part| shown(part, &mut left)).collect();
            if book.cut {
                parts.push(Shown::Note("The rest of this notebook isn't shown."));
            }
            Ok((book.language.to_lowercase(), parts))
        });
        cx.spawn(async move |this, cx| {
            let done = work.await;
            let _ = this.update(cx, |this, cx| {
                this.parts = Some(done.map(|(language, parts)| {
                    this.list.reset(parts.len());
                    this.language = language;
                    parts
                }));
                cx.notify();
            });
        })
        .detach();
        Self {
            account,
            repo: repo.into(),
            language: String::new(),
            parts: None,
            colors: Arc::default(),
            theme: "",
            folds: HashSet::new(),
            list: ListState::new(0, ListAlignment::Top, px(600.)),
        }
    }

    /// GitHub has turned the Markdown of a cell into HTML.
    fn answered(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(Ok(parts)) = &mut self.parts else { return };
        let store = hub(cx).read(cx).store.clone();
        for (i, part) in parts.iter_mut().enumerate() {
            let Shown::Markdown { source, blocks, done } = part else { continue };
            if *done || wants::preview(&self.repo, source).key() != key {
                continue;
            }
            if let Ok(Some(page)) = store.page(self.account, key) {
                (*blocks, *done) = (Block::Quote(html::parse(&page.body)), true);
                self.list.splice(i..i + 1, 1);
                cx.notify();
            }
        }
    }

    fn highlight(&mut self, cx: &mut Context<Self>) {
        let palette = cx.palette();
        let Some(Ok(parts)) = &self.parts else { return };
        if self.theme == palette.id {
            return;
        }
        self.theme = palette.id;
        let code = |part: &Shown| match part {
            Shown::Code { block, .. } => code_text(block).to_string(),
            _ => String::new(),
        };
        let cells: Vec<String> = parts.iter().map(code).collect();
        let language = self.language.clone();
        let work = cx.background_spawn(async move {
            cells.into_iter().map(|cell| colors_of(&language, &cell, palette)).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let colors = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.theme == palette.id {
                    this.colors = Arc::new(colors);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn row(&self, i: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(part) = self.parts.as_ref().and_then(|p| p.as_ref().ok()?.get(i)) else {
            return div().into_any_element();
        };
        let (p, look) = (cx.palette(), cx.look().clone());
        let weak = cx.weak_entity();
        let on_fold: OnFold = Rc::new(move |fold, _, cx| {
            let _ = weak.update(cx, |this, cx| {
                if !this.folds.remove(&fold) {
                    this.folds.insert(fold);
                }
                this.list.remeasure();
                cx.notify();
            });
        });
        let width = (f32::from(window.viewport_size().width) - 80. - MARGIN).clamp(240., 948.);
        let draw = Draw::new(self.account, 1, &self.folds, on_fold, width).at(i, i as u64);
        let label = match part {
            Shown::Code { count, .. } => format!("[{}]", count.map_or(" ".into(), |n| n.to_string())),
            _ => String::new(),
        };
        if let Shown::Markdown { source, done: false, .. } = part {
            // Only for cells that come into sight. A notebook can have hundreds.
            let (account, want) = (self.account, wants::preview(&self.repo, source));
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                let key = want.key();
                hub(cx).read(cx).engine.want(account, want, Priority::Now, DAY);
                let _ = weak.update(cx, |this, cx| this.answered(&key, cx));
            });
        }
        let content = part.draw(self.colors.get(i).map_or(&[], |c| c), draw, window, cx);
        div()
            .id(("cell", i))
            .w_full()
            .pt(px(if i == 0 { 24. } else { 0. }))
            .pb(px(12.))
            .child(
                div()
                    .w_full()
                    .max_w(px(1012. + MARGIN))
                    .mx_auto()
                    .px(px(24.))
                    .flex()
                    .child(
                        div()
                            .w(px(MARGIN - 24.))
                            .flex_none()
                            .pt(px(11.))
                            .pr(px(12.))
                            .text_right()
                            .font_family(look.code_font.clone())
                            .text_size(px(12.))
                            .text_color(color(p.fg_muted))
                            .child(label),
                    )
                    .child(content.flex_1().min_w_0()),
            )
            .into_any_element()
    }
}

impl Render for NotebookView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.highlight(cx);
        match &self.parts {
            None => return div().size_full(),
            Some(Err(message)) => return notice(message.clone(), cx),
            Some(Ok(parts)) if parts.is_empty() => return notice("This notebook has no cells.", cx),
            Some(Ok(_)) => {}
        }
        let view = cx.entity();
        let rows = list(self.list.clone(), move |i, window, cx| view.update(cx, |this, cx| this.row(i, window, cx)));
        let view = cx.entity();
        let between: TextBetween = Rc::new(move |from, to, cx| {
            let this = view.read(cx);
            text_between(from, to, cx, |i| {
                let draw = Draw::new(this.account, 1, &this.folds, Rc::new(|_, _, _| {}), 0.);
                let part = this.parts.as_ref()?.as_ref().ok()?.get(i as usize)?;
                Some((draw.at(i as usize, i), part.block()?))
            })
        });
        div()
            .relative()
            .size_full()
            .child(keep_selection(format!("notebook {}", cx.entity_id()), between, rows.size_full()))
            .child(Scrollbar::vertical(&self.list))
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use std::io::Cursor;

    use image::{DynamicImage, ImageFormat as Format};

    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Cursor::new(vec![]);
        DynamicImage::new_rgb8(width, height).write_to(&mut out, Format::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn pictures_are_shrunk_and_counted() {
        let mut left = 2_000_000;
        assert!(matches!(picture(&png(40, 20), &mut left), Some(Shown::Picture(_, 40., 20.))));
        assert_eq!(left, 2_000_000 - 800);
        assert!(matches!(picture(&png(3_200, 1_600), &mut left), Some(Shown::Picture(_, 1_600., 800.))));
        assert!(picture(&png(1_600, 800), &mut left).is_none());
        let whole = png(30, 30);
        for end in 0..whole.len() {
            picture(&whole[..end], &mut 1_000_000);
        }
        assert!(picture(&png(13_000, 1), &mut 1_000_000).is_none());
    }

    #[test]
    fn long_results_are_cut() {
        let block = code_block(&"line\n".repeat(1_000));
        assert_eq!(code_text(&block).lines().count(), MAX_LINES + 1);
        assert!(code_text(&block).ends_with("… 601 more lines, see Code"));
        assert_eq!(code_text(&code_block(&"é".repeat(5_000))).chars().count(), MAX_LINE);
    }
}
