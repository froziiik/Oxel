//! Draws GitHub's rendered HTML: comments, descriptions, READMEs.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
};

use gpui_kit::{prelude::*, *};
use render::{
    diff::RowKind,
    html::{AlertKind, Align, Block, Cell, Image, Inline, Span, Style, Syntax},
};
use sync::{Drawing, Picture};
use ui::{ActiveLook, ContextMenuExt, Octicon, Palette, Pointing, PopupMenuItem, RichText, color, octicon};

use crate::{
    autolink::{self, Autolinks},
    bits::diff_colors,
    cards, embed, hub, open_link,
};

/// A foldable section: the document, its top-level block, and its number inside that block.
pub type Fold = (u64, usize, u32);

/// Folds or unfolds a section.
pub type OnFold = Rc<dyn Fn(Fold, &mut Window, &mut App)>;

/// Ticks a box of a task list, counted from the top of the document, or moves its item to the
/// place of another box.
pub type OnTick = Rc<dyn Fn(usize, Option<usize>, &mut App)>;

/// Makes a sub-issue of an item of a task list, counted in the same way.
pub type OnConvert = Rc<dyn Fn(usize, &mut App)>;

/// Goes to a place in the same document, by its name.
pub type OnJump = Rc<dyn Fn(&str, &mut App)>;

/// Room above the place that a jump leads to. Bars that stay at the top of a page fit in there.
const ABOVE: f32 = 64.;

/// Makes the list around it scroll until this block shows. For blocks that aren't rows of their own.
pub fn come_into_view(block: AnyElement) -> AnyElement {
    let ask = canvas(
        |bounds, window, _| {
            let above = size(px(0.), px(ABOVE));
            let top = point(bounds.left(), bounds.top() - above.height);
            window.request_autoscroll(Bounds::new(top, bounds.size + above));
        },
        |_, (), _, _| {},
    );
    div().relative().w_full().child(block).child(ask.absolute().inset_0()).into_any_element()
}

/// An item of a task list on its way to another place in the same list.
#[derive(Clone)]
struct DraggedTask {
    doc: u64,
    /// The first box in the list, or in what is before it there.
    list: usize,
    index: usize,
}

impl Render for DraggedTask {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let grip = octicon(Octicon::Grabber, p.fg_muted).size(px(16.));
        div()
            .p(px(4.))
            .rounded(px(6.))
            .border_1()
            .border_color(color(p.border_default))
            .bg(color(p.bg_default))
            .child(grip)
    }
}

/// What is being searched for while drawing a block, and which occurrence in that block is current.
#[derive(Clone, Copy)]
pub struct FindMark<'a> {
    pub needle: &'a str,
    pub current: Option<usize>,
}

/// Result of scanning a rendered block for a search needle without building GPUI elements.
#[derive(Default)]
pub struct Scan {
    pub matches: usize,
    pub closed_folds: Vec<Fold>,
}

/// Counts matches of `needle` (already lowercase) in the visible text of `block` and collects
/// any closed `<details>` folds that were skipped. Matches the exact traversal and fold IDs of [`Draw`].
pub fn scan_block(doc: u64, block_ix: usize, block: &Block, folds: &HashSet<Fold>, needle: &str) -> Scan {
    struct Scanner<'a> {
        doc: u64,
        block: usize,
        folds: &'a HashSet<Fold>,
        needle: &'a str,
        next: u32,
        out: Scan,
    }
    impl Scanner<'_> {
        fn id(&mut self) -> u32 {
            self.next += 1;
            self.next
        }
        fn text(&mut self, text: &str) {
            self.id();
            if !self.needle.is_empty() {
                self.out.matches += crate::find::matches(text, self.needle).len();
            }
        }
        fn spans(&mut self, spans: &[&Span]) {
            let mut joined = String::new();
            for span in spans {
                joined.push_str(&span.text);
            }
            self.text(&joined);
        }
        fn inline(&mut self, inline: &[Inline]) {
            let mut lines: Vec<Vec<&Inline>> = vec![vec![]];
            for part in inline {
                match part {
                    Inline::Break => lines.push(vec![]),
                    _ => lines.last_mut().expect("starts with one").push(part),
                }
            }
            for line in lines {
                if line.is_empty() {
                    continue;
                }
                if !line.iter().any(|i| matches!(i, Inline::Image(_)) || is_math(i)) {
                    let spans: Vec<_> = line
                        .iter()
                        .filter_map(|i| match i {
                            Inline::Text(span) => Some(span),
                            _ => None,
                        })
                        .collect();
                    self.spans(&spans);
                    continue;
                }
                let pictures = line.iter().any(|i| matches!(i, Inline::Image(_)));
                for part in line {
                    match part {
                        Inline::Image(_) => {
                            self.id();
                        }
                        // Drawn as a picture, with nothing to mark.
                        Inline::Text(span) if span.style.math => {
                            self.id();
                        }
                        Inline::Text(span) => {
                            for word in span.text.split_inclusive(' ').filter(|w| !pictures || !w.trim().is_empty()) {
                                self.text(word);
                            }
                        }
                        Inline::Break => {}
                    }
                }
            }
        }
        fn blocks(&mut self, blocks: &[Block]) {
            for block in blocks {
                self.block(block);
            }
        }
        fn block(&mut self, block: &Block) {
            match block {
                Block::Para { text, .. } | Block::Heading { text, .. } => self.inline(text),
                Block::Code { text, .. } => {
                    self.id();
                    let spans: Vec<_> = text.iter().collect();
                    self.spans(&spans);
                }
                Block::Suggestion { removed, added } => {
                    self.id();
                    for line in removed.iter().chain(added) {
                        let spans: Vec<_> = line.iter().collect();
                        self.spans(&spans);
                    }
                }
                Block::List { items, .. } => {
                    for item in items {
                        self.blocks(&item.blocks);
                    }
                }
                Block::Quote(blocks) | Block::Alert { blocks, .. } => self.blocks(blocks),
                Block::Table { rows } => {
                    self.id();
                    for row in rows {
                        for cell in row {
                            self.blocks(&cell.blocks);
                        }
                    }
                }
                Block::Details { summary, open, blocks } => {
                    let id = self.id();
                    let fold = (self.doc, self.block, id);
                    let shown = *open != self.folds.contains(&fold);
                    self.inline(summary);
                    if shown {
                        let after = self.next;
                        self.blocks(blocks);
                        self.next = after;
                    } else {
                        self.out.closed_folds.push(fold);
                    }
                    self.next += 1000;
                }
                // Drawn as a picture too: its source isn't searched.
                Block::Embed { .. } => {
                    self.id();
                    self.id();
                }
                Block::Rule => {}
            }
        }
    }
    let mut scanner = Scanner { doc, block: block_ix, folds, needle, next: 0, out: Scan::default() };
    scanner.block(block);
    scanner.out
}

/// Draws one top-level block, handing out ids and reading order as it goes.
///
/// Long documents are drawn block by block, as rows of a list. The row needs an element id
/// of its own, because the ids handed out here only differ inside one block.
pub struct Draw<'a> {
    pub account: u64,
    /// Identifies the document, whatever moves around it.
    pub doc: u64,
    pub block: usize,
    /// Where the block comes in the reading order of the page.
    pub order: u64,
    /// Sections the reader has flipped from how they start.
    pub folds: &'a HashSet<Fold>,
    pub on_fold: OnFold,
    /// Room for tables.
    pub width: f32,
    /// 1 for comments. READMEs and release notes are larger.
    scale: f32,
    next: u32,
    /// What a click on a box of a task list does, and how many boxes came before the next one.
    tick: Option<OnTick>,
    convert: Option<OnConvert>,
    boxes: usize,
    jump: Option<OnJump>,
    /// The repository's own, for what people write in it. Files don't get them on GitHub either.
    autolinks: Autolinks,
    /// Optional search term to highlight while drawing, and how many matches were seen in this block.
    find: Option<FindMark<'a>>,
    find_seen: usize,
    /// Collects the text with its place in the reading order, when it is wanted for copying.
    read: Option<Vec<(u64, SharedString)>>,
}

/// The lower bits of a place in the reading order count the pieces of text in one block.
pub const PART: u32 = 24;

const HEADINGS: [f32; 6] = [2., 1.5, 1.25, 1., 0.875, 0.85];

pub fn syntax_color(syntax: Syntax, p: &Palette) -> u32 {
    match syntax {
        Syntax::Comment => p.prettylights_syntax_comment,
        Syntax::Constant => p.prettylights_syntax_constant,
        Syntax::Entity => p.prettylights_syntax_entity,
        Syntax::EntityTag => p.prettylights_syntax_entity_tag,
        Syntax::Keyword => p.prettylights_syntax_keyword,
        Syntax::String => p.prettylights_syntax_string,
        Syntax::StringRegexp => p.prettylights_syntax_string_regexp,
        Syntax::Variable => p.prettylights_syntax_variable,
        Syntax::StorageImport => p.prettylights_syntax_storage_modifier_import,
        Syntax::MarkupHeading => p.prettylights_syntax_markup_heading,
        Syntax::MarkupList => p.prettylights_syntax_markup_list,
        Syntax::MarkupBold | Syntax::MarkupItalic => p.fg_default,
        Syntax::Inserted => p.prettylights_syntax_markup_inserted_text,
        Syntax::Deleted | Syntax::Invalid => p.prettylights_syntax_markup_deleted_text,
        Syntax::Changed => p.fg_attention,
    }
}

/// The text strictly between two places, from the blocks of one document. `draw` starts the
/// drawing of a block.
pub fn text_between<'a>(
    from: u64,
    to: u64,
    cx: &App,
    draw: impl Fn(u64) -> Option<(Draw<'a>, &'a Block)>,
) -> Vec<SharedString> {
    let blocks = (from >> PART..=to >> PART).filter_map(draw);
    let texts = blocks.flat_map(|(draw, block)| draw.texts(block, cx));
    texts.filter(|(at, _)| (from + 1..to).contains(at)).map(|(_, text)| text).collect()
}

impl<'a> Draw<'a> {
    pub fn new(account: u64, doc: u64, folds: &'a HashSet<Fold>, on_fold: OnFold, width: f32) -> Self {
        Self {
            account,
            doc,
            block: 0,
            order: 0,
            folds,
            on_fold,
            width,
            scale: 1.,
            next: 0,
            tick: None,
            convert: None,
            boxes: 0,
            jump: None,
            autolinks: None,
            find: None,
            find_seen: 0,
            read: None,
        }
    }

    /// For a document that is a page of its own: 16 px text where comments have 14.
    pub fn document(mut self) -> Self {
        self.scale = 16. / 14.;
        self
    }

    /// Items of task lists get a button that makes them sub-issues.
    pub fn convertible(mut self, on_convert: OnConvert) -> Self {
        self.convert = Some(on_convert);
        self
    }

    /// Boxes of task lists can be clicked. `before` is how many there are above this block.
    pub fn tickable(mut self, before: usize, on_tick: OnTick) -> Self {
        (self.boxes, self.tick) = (before, Some(on_tick));
        self
    }

    /// Links within the document, such as footnotes, call this with the name of the place.
    pub fn jumps(mut self, on_jump: OnJump) -> Self {
        self.jump = Some(on_jump);
        self
    }

    pub fn autolinks(mut self, links: Autolinks) -> Self {
        self.autolinks = links;
        self
    }

    /// Highlights occurrences of a search term while drawing this block.
    pub fn find(mut self, mark: Option<FindMark<'a>>) -> Self {
        self.find = mark;
        self
    }

    fn task_box(&mut self, done: bool, cx: &App) -> AnyElement {
        let p = cx.palette();
        let index = self.boxes;
        self.boxes += 1;
        let square = div()
            .id(("task", index))
            .role(Role::CheckBox)
            .aria_toggled(if done { Toggled::True } else { Toggled::False })
            .mt(px(4.))
            .size(px(13.))
            .rounded(px(3.))
            .border_1()
            .border_color(color(if done { p.bg_accent_emphasis } else { p.border_emphasis }))
            .when(done, |d| {
                d.bg(color(p.bg_accent_emphasis)).child(octicon(Octicon::Check, p.fg_on_emphasis).size(px(11.)))
            });
        let Some(tick) = self.tick.clone() else { return square.into_any_element() };
        square
            .cursor_pointer()
            .when(!done, |d| d.hover(|s| s.border_color(color(p.border_accent_emphasis))))
            .on_click(move |_, _, cx| tick(index, None, cx))
            .into_any_element()
    }

    /// Moves to a top-level block.
    pub fn at(mut self, block: usize, order: u64) -> Self {
        (self.block, self.order, self.next, self.find_seen) = (block, order, 0, 0);
        self
    }

    /// The text of a block as it would be drawn, with its place in the reading order.
    pub fn texts(mut self, block: &Block, cx: &App) -> Vec<(u64, SharedString)> {
        self.read = Some(vec![]);
        self.block(block, None, cx);
        self.read.unwrap_or_default()
    }

    /// The text of a single list item as it would be drawn, with its place in the reading order.
    pub fn list_item_texts(mut self, item: &render::html::ListItem, cx: &App) -> Vec<(u64, SharedString)> {
        self.read = Some(vec![]);
        self.blocks(&item.blocks, true, None, cx);
        self.read.unwrap_or_default()
    }

    fn id(&mut self) -> u32 {
        self.next += 1;
        self.next
    }

    fn text(&mut self, spans: &[&Span], mono: bool, cx: &App) -> RichText {
        let p = cx.palette();
        let mono_font = cx.look().code_font.clone();
        let (mut text, mut marks, mut fonts, mut code, mut links) = (String::new(), vec![], vec![], vec![], vec![]);
        for Span { text: part, style } in spans {
            let range = text.len()..text.len() + part.len();
            let own = match &self.autolinks {
                Some(own) if !mono && !style.code && !style.kbd && !style.math && style.link.is_none() => {
                    autolink::find(part, text.chars().last(), own)
                }
                _ => vec![],
            };
            text.push_str(part);
            let hex = match style {
                Style { mention: true, .. } => Some(p.fg_default),
                Style { link: Some(_), .. } => Some(p.fg_link),
                Style { syntax: Some(s), .. } => Some(syntax_color(*s, p)),
                Style { small: true, .. } => Some(p.fg_muted),
                _ => None,
            };
            let background = match style.syntax {
                Some(Syntax::Inserted) => Some(p.prettylights_syntax_markup_inserted_bg),
                Some(Syntax::Deleted) => Some(p.prettylights_syntax_markup_deleted_bg),
                _ => None,
            };
            let bold = style.bold || style.mention;
            let mark = HighlightStyle {
                color: hex.map(color),
                background_color: background.map(color),
                font_weight: bold.then_some(FontWeight::SEMIBOLD),
                font_style: style.italic.then_some(FontStyle::Italic),
                strikethrough: style.strike.then(|| StrikethroughStyle { thickness: px(1.), color: None }),
                underline: style.underline.then(|| UnderlineStyle { thickness: px(1.), ..Default::default() }),
                ..Default::default()
            };
            // Marks may not overlap, so autolinks cut the span in pieces.
            let mut from = range.start;
            for (at, url) in own {
                let at = range.start + at.start..range.start + at.end;
                marks.push((from..at.start, mark));
                marks.push((at.clone(), HighlightStyle { color: Some(color(p.fg_link)), ..mark }));
                from = at.end;
                links.push((at, url.into()));
            }
            marks.push((from..range.end, mark));
            // A code span that is a color shows it. As a letter, the dot wraps with the text.
            let range = match render::swatch::color(part).filter(|_| style.code && !mono) {
                Some(rgb) => {
                    text.push(' ');
                    let dot = text.len();
                    text.push('●');
                    marks.push((
                        dot..text.len(),
                        HighlightStyle { color: Some(color(rgb << 8 | 0xff)), ..Default::default() },
                    ));
                    range.start..text.len()
                }
                None => range,
            };
            if (style.code || style.kbd) && !mono {
                fonts.push((range.clone(), mono_font.clone()));
                code.push(range.clone());
            }
            if let Some(link) = &style.link {
                links.push((range, link.clone().into()));
            }
        }
        marks.retain(|(at, _): &(std::ops::Range<usize>, _)| !at.is_empty());
        if self.read.is_none()
            && let Some(find) = self.find
            && !find.needle.is_empty()
        {
            let current = find.current.and_then(|c| c.checked_sub(self.find_seen));
            let hit_marks = crate::find::highlights(&text, find.needle, current, p);
            self.find_seen += hit_marks.len();
            if !hit_marks.is_empty() {
                marks = combine_highlights(marks, hit_marks).collect();
            }
        }
        let text = SharedString::from(text);
        let (id, account) = (self.id(), self.account);
        let order = self.order << PART | u64::from(id);
        if let Some(read) = &mut self.read {
            read.push((order, text.clone()));
        }
        let jump = self.jump.clone();
        RichText {
            id: ("text", id).into(),
            order,
            styled: StyledText::new(text.clone()).with_highlights(marks).with_font_family_overrides(fonts),
            text,
            code,
            links: links.into(),
            on_link: Rc::new(move |url, background, window, cx| match (url.strip_prefix('#'), &jump) {
                _ if window.modifiers().alt => cx.write_to_clipboard(ClipboardItem::new_string(url.to_owned())),
                (Some(place), Some(jump)) => jump(place, cx),
                _ => open_link(account, url, background, cx),
            }),
            copy: None,
        }
    }

    /// Text whose links show a card when the pointer rests on them.
    fn linked(&mut self, spans: &[&Span], mono: bool, cx: &App) -> AnyElement {
        let account = self.account;
        let on_point: ui::OnPoint = Rc::new(move |url, place, event, window, cx| {
            if let Some(subject) = cards::of_link(url) {
                cards::over(account, subject, place, event, window, cx);
            }
        });
        let text = self.text(spans, mono, cx);
        if text.links.is_empty() {
            return text.into_any_element();
        }
        let layout = text.styled.layout().clone();
        let links = text.links.clone();
        let visible = text.text.clone();
        let id = text.order;
        div()
            .id(("linked-text", id as usize))
            .min_w_0()
            .child(Pointing { text, on_point })
            .context_menu(move |menu, window, _| {
                let Ok(index) = layout.index_for_position(window.mouse_position()) else { return menu };
                let Some((range, url)) = links.iter().find(|(range, _)| range.contains(&index)) else { return menu };
                let copy = |name: &'static str, value: String| {
                    PopupMenuItem::new(name)
                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(value.clone())))
                };
                let open_account = account;
                let open_url = url.clone();
                let mut menu = menu
                    .item(PopupMenuItem::new("Open in new tab").on_click(move |_, _, cx| {
                        open_link(open_account, &open_url, true, cx);
                    }))
                    .item(copy("Copy link", url.to_string()))
                    .item(copy("Copy as Markdown", markdown_link(&visible[range.clone()], url)));
                if let Some(reference) = short_reference(url) {
                    menu = menu.item(copy("Copy owner/repo#number", reference));
                }
                if crate::leave::is_web(url) {
                    let url = url.clone();
                    menu = menu.item(
                        PopupMenuItem::new("Open in browser")
                            .on_click(move |_, _, cx| crate::leave(&url, crate::Gap::SamePage, cx)),
                    );
                }
                menu
            })
            .into_any_element()
    }

    fn image(&mut self, image: &Image, cx: &App) -> AnyElement {
        let p = cx.palette();
        let (id, account) = (self.id(), self.account);
        if self.read.is_some() {
            return div().into_any_element();
        }
        let dark = p.dark;
        if image.only.is_some_and(|only| only != dark) {
            return div().into_any_element();
        }
        let address = image.address(dark).to_string();
        let picture = match hub(cx).read(cx).engine.image(account, &address) {
            Some(Picture { file, size }) => img(file)
                .max_w_full()
                .when_some(image.width.or(size.map(|s| s.0).filter(|_| image.height.is_none())), |d, w| d.w(px(w)))
                .when_some(image.height, |d, h| d.h(px(h)))
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => {
                let alt = if image.alt.is_empty() { "Image".to_string() } else { image.alt.clone() };
                let linked = image.link.is_some();
                div()
                    .px(px(6.))
                    .rounded(px(4.))
                    .bg(color(p.bg_neutral_muted))
                    .text_size(px(12.))
                    .text_color(color(if linked { p.fg_link } else { p.fg_muted }))
                    .child(alt)
                    .into_any_element()
            }
        };
        // A picture that leads nowhere but to itself opens large.
        let link = image.link.clone().filter(|link| !is_picture_link(link, &image.src));
        div()
            .id(("image", id))
            .role(Role::Link)
            .aria_label(if image.alt.trim().is_empty() {
                "Picture without a description".into()
            } else {
                image.alt.clone()
            })
            .max_w_full()
            .cursor_pointer()
            .on_click(move |e, window, cx| match &link {
                Some(link) if e.modifiers().alt => cx.write_to_clipboard(ClipboardItem::new_string(link.clone())),
                Some(link) => open_link(account, link, e.modifiers().secondary(cx), cx),
                None => embed::open_large(embed::Shown::Image { account, url: address.clone() }, window, cx),
            })
            .child(picture)
            .into_any_element()
    }

    /// A formula between words. Until it is drawn, and if it can't be, its source shows.
    fn math(&mut self, span: &Span, cx: &App) -> AnyElement {
        // Also takes the id and the place that its text would have.
        let find = self.find.take();
        let source = self.text(&[span], false, cx);
        self.find = find;
        if self.read.is_some() {
            return source.into_any_element();
        }
        let size = f32::from(cx.look().text_size) * self.scale;
        let drawing = embed::formula(&span.text, false, size, cx.palette().fg_default, cx);
        embed::between_words(&drawing, &span.text, size).unwrap_or_else(|| source.into_any_element())
    }

    /// A formula on its own line, a diagram, or the source of what Oxel doesn't draw.
    fn embed(
        &mut self,
        kind: &str,
        source: &str,
        code: impl Fn(Stateful<Div>) -> Stateful<Div>,
        cx: &App,
    ) -> AnyElement {
        // `scan_block` leaves its source out, so nothing in it is marked.
        let find = self.find.take();
        let drawn = self.draw_embed(kind, source, code, cx);
        self.find = find;
        drawn
    }

    fn draw_embed(
        &mut self,
        kind: &str,
        source: &str,
        code: impl Fn(Stateful<Div>) -> Stateful<Div>,
        cx: &App,
    ) -> AnyElement {
        let p = cx.palette();
        let id = self.id();
        let span = Span { text: source.to_string(), style: Style::default() };
        let text = self.text(&[&span], true, cx);
        let size = f32::from(cx.look().text_size) * self.scale;
        let format = if kind == "obj" { render::stl::Format::Obj } else { render::stl::Format::Stl };
        let drawing = match kind {
            _ if self.read.is_some() => None,
            "math" => Some(embed::formula(source, true, size, p.fg_default, cx)),
            "mermaid" => Some(embed::diagram(source, cx)),
            "geojson" | "topojson" => Some(embed::map(source, cx)),
            "stl" | "obj" => Some(embed::model(format, source, cx)),
            "video" => Some(embed::still(source, cx)),
            _ => None,
        };
        let why = match drawing {
            Some(Drawing::Working) => return embed::working(source, cx),
            Some(Drawing::Ready { file, width, height, .. }) if kind == "math" => {
                return ui::guards_horizontal_scroll(
                    div()
                        .id(("math", id))
                        .role(Role::Image)
                        .aria_label(source.to_string())
                        .w_full()
                        .flex()
                        .overflow_x_scroll()
                        .restrict_scroll_to_axis(),
                )
                .child(img(file).flex_none().mx_auto().w(px(width)).h(px(height)))
                .into_any_element();
            }
            // Its address says enough to open it elsewhere.
            Some(Drawing::Failed(_)) if kind == "video" => {
                let style = Style { link: Some(source.to_string()), ..Style::default() };
                let link = Span { text: format!("Video: {source}"), style };
                return div().w_full().child(self.linked(&[&link], false, cx)).into_any_element();
            }
            Some(Drawing::Ready { file, width, height, .. }) => {
                // Shrinks to the room there is, and keeps its shape.
                let shown = if self.width > 0. { width.min(self.width) } else { width };
                let picture = img(file).flex_none().w(px(shown)).h(px(height * shown / width));
                let frame = div().id(("drawing", id)).w_full().flex().justify_center();
                let source = source.to_string();
                let opens = |frame: Stateful<Div>, label: &'static str| {
                    frame.role(Role::Button).aria_label(label).cursor_pointer()
                };
                return match kind {
                    "stl" | "obj" => frame
                        .role(Role::Image)
                        .aria_label("3D model")
                        .flex_col()
                        .items_center()
                        .gap(px(4.))
                        .child(picture)
                        .children(
                            embed::size_of_model(format, &source)
                                .map(|size| div().text_size(px(12.)).text_color(color(p.fg_muted)).child(size)),
                        ),
                    "video" => opens(frame, "Play video")
                        .on_click(move |_, window, cx| embed::open_video(source.clone(), (width, height), window, cx))
                        .child(
                            div()
                                .relative()
                                .rounded(px(6.))
                                .overflow_hidden()
                                .child(picture)
                                .child(embed::play_button()),
                        ),
                    "mermaid" => opens(frame, "Diagram. Opens large")
                        .on_click(move |_, window, cx| {
                            embed::open_large(embed::Shown::Diagram(source.clone()), window, cx);
                        })
                        .child(picture),
                    _ => opens(frame, "Map. Opens large")
                        .on_click(move |_, window, cx| {
                            embed::open_large(embed::Shown::Map(source.clone()), window, cx);
                        })
                        .child(div().rounded(px(6.)).overflow_hidden().child(picture)),
                }
                .into_any_element();
            }
            Some(Drawing::Failed(why)) if kind == "math" => format!("Oxel can't draw this formula: {why}"),
            Some(Drawing::Failed(why)) if matches!(kind, "stl" | "obj") => format!("Oxel can't draw this model: {why}"),
            Some(Drawing::Failed(why)) if kind == "mermaid" => format!("Oxel can't draw this diagram: {why}"),
            Some(Drawing::Failed(why)) => format!("Oxel can't draw this map: {why}"),
            None => format!("{kind}, shown as source"),
        };
        div()
            .w_full()
            .child(div().mb(px(4.)).text_size(px(12.)).text_color(color(p.fg_muted)).child(why))
            .child(code(div().id(("code", id))).child(text))
            .into_any_element()
    }

    /// Text-only lines become one wrapped element each. Pictures turn a line into a
    /// wrapping row of words.
    fn inline(&mut self, inline: &[Inline], align: Align, cx: &App) -> AnyElement {
        let mut lines: Vec<Vec<&Inline>> = vec![vec![]];
        for part in inline {
            match part {
                Inline::Break => lines.push(vec![]),
                _ => lines.last_mut().expect("starts with one").push(part),
            }
        }
        let justify = |d: Div| match align {
            Align::Left => d,
            Align::Center => d.justify_center(),
            Align::Right => d.justify_end(),
        };
        let lines: Vec<_> = lines
            .into_iter()
            .map(|line| {
                if line.is_empty() {
                    return div().h(cx.look().text_size * self.scale * 1.5).into_any_element();
                }
                if !line.iter().any(|i| matches!(i, Inline::Image(_)) || is_math(i)) {
                    let spans: Vec<_> = line
                        .iter()
                        .filter_map(|i| match i {
                            Inline::Text(span) => Some(span),
                            _ => None,
                        })
                        .collect();
                    // GPUI ignores text alignment when it maps clicks to text, so place the
                    // element instead.
                    let text = div().min_w_0().max_w_full().child(self.linked(&spans, false, cx));
                    return match align {
                        Align::Left => text.w_full().into_any_element(),
                        _ => justify(div().w_full().flex()).child(text).into_any_element(),
                    };
                }
                // Formulas have the same spaces around them as words. Pictures get their own.
                let pictures = line.iter().any(|i| matches!(i, Inline::Image(_)));
                let mut parts = vec![];
                for part in line {
                    match part {
                        Inline::Image(image) => parts.push(self.image(image, cx)),
                        Inline::Text(span) if span.style.math => parts.push(self.math(span, cx)),
                        Inline::Text(span) => {
                            for word in span.text.split_inclusive(' ').filter(|w| !pictures || !w.trim().is_empty()) {
                                let word = Span { text: word.into(), style: span.style.clone() };
                                parts.push(self.linked(&[&word], false, cx).into_any_element());
                            }
                        }
                        Inline::Break => {}
                    }
                }
                justify(div().w_full().flex().flex_wrap().items_center().gap_y(px(4.)))
                    .when(pictures, |d| d.gap_x(px(4.)))
                    .children(parts)
                    .into_any_element()
            })
            .collect();
        div().flex().flex_col().w_full().min_w_0().children(lines).into_any_element()
    }

    /// Natural column widths from measured text. If they don't fit, narrow columns keep
    /// theirs and wide ones share the rest.
    fn columns(&self, rows: &[Vec<Cell>], count: usize, window: Option<&Window>, cx: &App) -> Vec<f32> {
        // Nothing to measure with means nobody will see it.
        let Some(window) = window else { return vec![0.; count] };
        let look = cx.look();
        let cache_key = {
            let mut h = DefaultHasher::new();
            count.hash(&mut h);
            self.width.to_bits().hash(&mut h);
            f32::from(look.text_size).to_bits().hash(&mut h);
            self.scale.to_bits().hash(&mut h);
            look.ui_font.hash(&mut h);
            look.code_font.hash(&mut h);
            rows.len().hash(&mut h);
            for row in rows {
                row.len().hash(&mut h);
                for cell in row {
                    cell.header.hash(&mut h);
                    cell.blocks.len().hash(&mut h);
                    for block in &cell.blocks {
                        if let Block::Para { text, .. } = block {
                            text.len().hash(&mut h);
                            for part in text {
                                match part {
                                    Inline::Text(span) => {
                                        0u8.hash(&mut h);
                                        span.text.hash(&mut h);
                                        span.style.code.hash(&mut h);
                                        span.style.bold.hash(&mut h);
                                    }
                                    Inline::Image(img) => {
                                        1u8.hash(&mut h);
                                        img.width.map(f32::to_bits).hash(&mut h);
                                    }
                                    Inline::Break => 2u8.hash(&mut h),
                                }
                            }
                        } else {
                            3u8.hash(&mut h);
                        }
                    }
                }
            }
            h.finish()
        };
        thread_local! {
            static COLUMN_WIDTHS: RefCell<HashMap<u64, Vec<f32>>> = RefCell::new(HashMap::new());
        }
        if let Some(cached) = COLUMN_WIDTHS.with_borrow(|cache| cache.get(&cache_key).cloned()) {
            return cached;
        }
        let measure = |span: &Span, header: bool| {
            let family = if span.style.code { look.code_font.clone() } else { look.ui_font.clone() };
            let mut font = font(family);
            if span.style.bold || header {
                font.weight = FontWeight::SEMIBOLD;
            }
            let run = TextRun {
                len: span.text.len(),
                font,
                color: black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = span.text.replace('\n', " ").into();
            f32::from(window.text_system().shape_line(line, look.text_size * self.scale, &[run], None).width)
        };
        let line_width = |line: &[Inline], header: bool| -> f32 {
            line.iter()
                .map(|part| match part {
                    Inline::Text(span) => measure(span, header),
                    Inline::Image(image) => image.width.unwrap_or(90.) + 4.,
                    Inline::Break => 0.,
                })
                .sum()
        };
        let cell_width = |cell: &Cell| {
            let content = cell.blocks.iter().map(|block| match block {
                Block::Para { text, .. } => text
                    .split(|i| matches!(i, Inline::Break))
                    .map(|line| line_width(line, cell.header))
                    .fold(0., f32::max),
                _ => 200.,
            });
            content.fold(0., f32::max) + 29.
        };
        let mut widths: Vec<f32> =
            (0..count).map(|c| rows.iter().filter_map(|r| r.get(c)).map(cell_width).fold(44., f32::max)).collect();
        if widths.iter().sum::<f32>() > self.width {
            let (mut left, mut open) = (self.width, (0..count).collect::<Vec<_>>());
            loop {
                let share = (left / open.len().max(1) as f32).max(44.);
                let (fits, wide): (Vec<usize>, Vec<usize>) = open.iter().partition(|&&c| widths[c] <= share);
                if fits.is_empty() {
                    wide.into_iter().for_each(|c| widths[c] = share);
                    break;
                }
                left -= fits.iter().map(|&c| widths[c]).sum::<f32>();
                open = wide;
            }
        }
        COLUMN_WIDTHS.with_borrow_mut(|cache| {
            if cache.len() >= 128 {
                cache.clear();
            }
            cache.insert(cache_key, widths.clone());
        });
        widths
    }

    fn table(&mut self, rows: &[Vec<Cell>], window: Option<&Window>, cx: &App) -> AnyElement {
        let p = cx.palette();
        let id = self.id();
        let widths = self.columns(rows, rows.iter().map(Vec::len).max().unwrap_or(1), window, cx);
        let total: f32 = widths.iter().sum();
        let border = color(p.border_default);
        let rows: Vec<_> = rows
            .iter()
            .enumerate()
            .map(|(y, row)| {
                let cells: Vec<_> = row
                    .iter()
                    .zip(&widths)
                    .map(|(cell, width)| {
                        let aligned: Vec<_> = cell
                            .blocks
                            .iter()
                            .map(|block| match block {
                                Block::Para { text, .. } => self.inline(text, cell.align, cx),
                                block => self.block(block, window, cx),
                            })
                            .collect();
                        div()
                            .w(px(*width))
                            .flex_none()
                            .px(px(13.))
                            .py(px(6.))
                            .border_r_1()
                            .border_b_1()
                            .border_color(border)
                            .when(cell.header, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .children(aligned)
                    })
                    .collect();
                div().flex().when(y > 0 && y % 2 == 0, |d| d.bg(color(p.bg_muted))).children(cells)
            })
            .collect();
        ui::guards_horizontal_scroll(div().id(("table", id)).w_full().overflow_x_scroll().restrict_scroll_to_axis())
            .child(div().w(px(total + 1.)).border_t_1().border_l_1().border_color(border).children(rows))
            .into_any_element()
    }

    fn list_item_row(
        &mut self,
        start: Option<u32>,
        list: usize,
        i: usize,
        item: &render::html::ListItem,
        window: Option<&Window>,
        cx: &App,
    ) -> AnyElement {
        let index = self.boxes;
        let mark = match (item.task, start) {
            (Some(done), _) => self.task_box(done, cx),
            (None, Some(start)) => div().child(format!("{}.", u64::from(start) + i as u64)).into_any_element(),
            (None, None) => div().child("•").into_any_element(),
        };
        let content = self.blocks(&item.blocks, true, window, cx);
        let row = div()
            .flex()
            .w_full()
            .child(div().w(px(28. * self.scale)).flex_none().pr(px(8.)).flex().justify_end().child(mark))
            .child(div().flex_1().min_w_0().children(content));
        match self.tick.clone().filter(|_| item.task.is_some()) {
            Some(tick) => self.movable(row, DraggedTask { doc: self.doc, list, index }, tick, cx).into_any_element(),
            None => row.into_any_element(),
        }
    }

    /// Draws one top-level item of a `Block::List` as its own virtual list row.
    pub fn list_item(
        &mut self,
        start: Option<u32>,
        i: usize,
        item: &render::html::ListItem,
        window: Option<&Window>,
        cx: &App,
    ) -> AnyElement {
        let list = self.boxes;
        let drawn = self.list_item_row(start, list, i, item, window, cx);
        if self.scale == 1. {
            return drawn;
        }
        div().w_full().min_w_0().text_size(cx.look().text_size * self.scale).child(drawn).into_any_element()
    }

    fn list(
        &mut self,
        start: Option<u32>,
        items: &[render::html::ListItem],
        window: Option<&Window>,
        cx: &App,
    ) -> AnyElement {
        let list = self.boxes;
        let items: Vec<_> =
            items.iter().enumerate().map(|(i, item)| self.list_item_row(start, list, i, item, window, cx)).collect();
        div().flex().flex_col().gap(px(4.)).w_full().children(items).into_any_element()
    }

    /// Under the pointer an item shows a grip. It can be dropped on the others in its list.
    fn movable(&self, row: Div, task: DraggedTask, tick: OnTick, cx: &App) -> Stateful<Div> {
        let p = cx.palette();
        let (accent, group) = (color(p.bg_accent_muted), SharedString::from(format!("task-{}", task.index)));
        let to = task.clone();
        let index = task.index;
        let convert = self.convert.clone().map(|convert| {
            div().id(("convert-wrap", index)).flex_none().invisible().group_hover(group.clone(), |s| s.visible()).child(
                crate::bits::icon_button(("convert", index), Octicon::IssueTracks, "Convert to sub-issue", p)
                    .size(px(20.))
                    .on_click(move |_, _, cx| convert(index, cx)),
            )
        });
        row.children(convert)
            .id(("item", task.index))
            .group(group.clone())
            .relative()
            .rounded(px(4.))
            .can_drop(move |dragged, _, _| {
                dragged
                    .downcast_ref::<DraggedTask>()
                    .is_some_and(|d| (d.doc, d.list) == (to.doc, to.list) && d.index != to.index)
            })
            .drag_over::<DraggedTask>(move |style, _, _, _| style.bg(accent))
            .on_drop(move |dragged: &DraggedTask, _, cx| tick(dragged.index, Some(task.index), cx))
            .child(
                div()
                    .id(("grip", task.index))
                    .absolute()
                    .left(px(-8.))
                    .top(px(3.))
                    .cursor_grab()
                    .invisible()
                    .group_hover(group, |s| s.visible())
                    .child(octicon(Octicon::Grabber, p.fg_muted).size(px(14.)))
                    .on_drag(task, |d, _, _, cx| cx.new(|_| d.clone())),
            )
    }

    pub fn blocks(&mut self, blocks: &[Block], tight: bool, window: Option<&Window>, cx: &App) -> Vec<AnyElement> {
        let gap = if tight { 4. } else { 16. };
        blocks
            .iter()
            .enumerate()
            .map(|(i, block)| {
                let last = i + 1 == blocks.len();
                div()
                    .w_full()
                    .min_w_0()
                    .when(!last, |d| d.mb(px(gap)))
                    .child(self.block(block, window, cx))
                    .into_any_element()
            })
            .collect()
    }

    pub fn block(&mut self, block: &Block, window: Option<&Window>, cx: &App) -> AnyElement {
        let drawn = self.block_at_size(block, window, cx);
        if self.scale == 1. {
            return drawn;
        }
        div().w_full().min_w_0().text_size(cx.look().text_size * self.scale).child(drawn).into_any_element()
    }

    fn block_at_size(&mut self, block: &Block, window: Option<&Window>, cx: &App) -> AnyElement {
        let p = cx.palette();
        let look = cx.look();
        // GitHub sets code at 85% of the text around it.
        let code_size = look.code_size * self.scale;
        let code = |d: Stateful<Div>| {
            ui::guards_horizontal_scroll(
                d.w_full()
                    .flex()
                    .p(px(16.))
                    .rounded(px(6.))
                    .bg(color(p.bg_muted))
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .font_family(look.code_font.clone())
                    .font_features(look.code_features())
                    .text_size(code_size)
                    .line_height(code_size * 1.45)
                    .whitespace_nowrap(),
            )
        };
        match block {
            Block::Para { text, align } => self.inline(text, *align, cx),
            Block::Heading { level, text, align, .. } => {
                let size = look.text_size * self.scale * HEADINGS[usize::from(level.clamp(&1, &6) - 1)];
                div()
                    .w_full()
                    .mt(px(8.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(size)
                    .line_height(size * 1.25)
                    .when(*level <= 2, |d| d.pb(size * 0.3).border_b_1().border_color(color(p.border_muted)))
                    .when(*level == 6, |d| d.text_color(color(p.fg_muted)))
                    .child(self.inline(text, *align, cx))
                    .into_any_element()
            }
            Block::Code { text, .. } => {
                let id = self.id();
                let spans: Vec<_> = text.iter().collect();
                code(div().id(("code", id)))
                    .child(
                        div()
                            .debug_selector(|| "code-block-inner".into())
                            .flex_none()
                            .min_w_full()
                            .child(self.text(&spans, true, cx)),
                    )
                    .into_any_element()
            }
            Block::Suggestion { removed, added } => {
                let id = self.id();
                let mut lines = vec![];
                for (kind, sign, group) in [(RowKind::Removed, "−", removed), (RowKind::Added, "+", added)] {
                    let (background, side) = diff_colors(kind, p);
                    for line in group {
                        let spans: Vec<_> = line.iter().collect();
                        let sign = div().w(px(28.)).flex_none().text_center().bg(color(side)).child(sign);
                        let text = div().px(px(8.)).child(self.text(&spans, true, cx));
                        lines.push(div().flex().min_h(code_size * 1.6).bg(color(background)).child(sign).child(text));
                    }
                }
                let title = div()
                    .px(px(12.))
                    .py(px(6.))
                    .border_b_1()
                    .border_color(color(p.border_default))
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .child("Suggested change");
                div()
                    .w_full()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color(p.border_default))
                    .overflow_hidden()
                    .child(title)
                    .child(
                        ui::guards_horizontal_scroll(
                            div()
                                .id(("suggestion", id))
                                .w_full()
                                .flex()
                                .overflow_x_scroll()
                                .restrict_scroll_to_axis()
                                .font_family(look.code_font.clone())
                                .font_features(look.code_features())
                                .text_size(code_size)
                                .line_height(code_size * 1.6)
                                .whitespace_nowrap(),
                        )
                        .child(div().flex_none().min_w_full().children(lines)),
                    )
                    .into_any_element()
            }
            Block::List { start, items } => self.list(*start, items, window, cx),
            Block::Quote(blocks) => div()
                .w_full()
                .pl(px(14.))
                .border_l_4()
                .border_color(color(p.border_default))
                .text_color(color(p.fg_muted))
                .children(self.blocks(blocks, false, window, cx))
                .into_any_element(),
            Block::Alert { kind, blocks } => {
                let (name, icon, tint) = match kind {
                    AlertKind::Note => ("Note", Octicon::Info, p.fg_note),
                    AlertKind::Tip => ("Tip", Octicon::LightBulb, p.fg_success),
                    AlertKind::Important => ("Important", Octicon::Report, p.fg_done),
                    AlertKind::Warning => ("Warning", Octicon::Alert, p.fg_attention),
                    AlertKind::Caution => ("Caution", Octicon::Stop, p.fg_danger),
                };
                let title = div()
                    .mb(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color(tint))
                    .child(octicon(icon, tint))
                    .child(name);
                div()
                    .w_full()
                    .px(px(14.))
                    .py(px(8.))
                    .border_l_4()
                    .border_color(color(tint))
                    .child(title)
                    .children(self.blocks(blocks, false, window, cx))
                    .into_any_element()
            }
            Block::Table { rows } => self.table(rows, window, cx),
            Block::Details { summary, open, blocks } => {
                let id = self.id();
                let fold = (self.doc, self.block, id);
                let shown = *open != self.folds.contains(&fold);
                let on_fold = self.on_fold.clone();
                let head = div()
                    .id(("fold", id))
                    .relative()
                    .role(Role::Button)
                    .aria_expanded(shown)
                    .flex()
                    .gap(px(6.))
                    .cursor_pointer()
                    .on_click(move |_, window, cx| on_fold(fold, window, cx))
                    .child(div().pt(px(3.)).child(octicon(
                        if shown { Octicon::TriangleDown } else { Octicon::TriangleRight },
                        p.fg_default,
                    )))
                    .child(div().flex_1().min_w_0().child(self.inline(summary, Align::Left, cx)))
                    .child(ui::hand_over_text());
                // Ids inside must not depend on whether a section before them is open.
                let body = shown.then(|| {
                    let after = self.next;
                    let body = self.blocks(blocks, false, window, cx);
                    self.next = after;
                    div().mt(px(8.)).w_full().children(body)
                });
                self.next += 1000;
                if !shown {
                    self.boxes += render::tasks::drawn(blocks).len();
                }
                div().w_full().child(head).children(body).into_any_element()
            }
            Block::Embed { kind, source } => self.embed(kind, source, code, cx),
            Block::Rule => div().w_full().h(px(3.)).my(px(8.)).bg(color(p.border_default)).into_any_element(),
        }
    }
}

/// GitHub links every picture to its own file.
fn short_reference(url: &str) -> Option<String> {
    use crate::Route;
    match Route::from_url(url)?.split().0 {
        Route::Issue { repo, number } | Route::Pull { repo, number, .. } | Route::Discussion { repo, number } => {
            Some(format!("{repo}#{number}"))
        }
        _ => None,
    }
}

pub fn markdown_link(label: &str, url: &str) -> String {
    let label = label.replace('\\', "\\\\").replace('[', "\\[").replace(']', "\\]");
    let url = url.replace(' ', "%20").replace('(', "%28").replace(')', "%29");
    format!("[{label}]({url})")
}

fn is_picture_link(link: &str, src: &str) -> bool {
    let bare = |url: &str| url.split(['?', '#']).next().unwrap_or_default().to_string();
    let name = |url: &str| bare(url).rsplit('/').next().unwrap_or_default().to_string();
    let hosts = ["https://github.com/user-attachments/", "https://camo.githubusercontent.com/"];
    // A picture of the repository links to its page, and shows its file.
    let file = |url: &str| bare(url).replacen("/raw/", "/blob/", 1).replace("%2F", "/");
    file(link) == file(src) || hosts.iter().any(|host| link.starts_with(host)) && src.contains(&name(link))
}

fn is_math(part: &Inline) -> bool {
    matches!(part, Inline::Text(span) if span.style.math)
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn copying_a_link() {
        assert_eq!(short_reference("https://github.com/o/r/pull/7#issuecomment-8").as_deref(), Some("o/r#7"));
        assert!(short_reference("https://example.com/o/r/issues/7").is_none());
        assert_eq!(markdown_link("a[b]", "https://example.com/a (b)"), r"[a\[b\]](https://example.com/a%20%28b%29)");
    }

    #[gpui_kit::test]
    fn boxes_in_a_closed_section_are_counted(cx: &mut TestAppContext) {
        let task = |text| format!("<ul><li><input type=checkbox class=task-list-item-checkbox> {text}</li></ul>");
        let html = format!(
            "<blockquote>{}<details><summary>s</summary>{}</details>{}</blockquote>",
            task("a"),
            task("b"),
            task("c")
        );
        let blocks = render::html::parse(&html);
        cx.update(|cx| {
            gpui_kit::init(cx);
            ui::theme::apply(ui::Look::default(), WindowAppearance::Light, cx);
            // Closed, and then opened.
            for open in [false, true] {
                let mut folds = HashSet::new();
                if open {
                    // Whichever number the section has.
                    folds.extend((0..10).map(|id| (1, 0, id)));
                }
                let mut draw = Draw::new(1, 1, &folds, Rc::new(|_, _, _| {}), 0.).tickable(4, Rc::new(|_, _, _| {}));
                draw.block(&blocks[0], None, cx);
                assert_eq!(draw.boxes, 7, "open: {open}");
            }
        });
    }

    #[gpui_kit::test]
    fn text_between_two_places_comes_in_reading_order(cx: &mut TestAppContext) {
        let html = "<p>One <b>bold</b></p><ul><li>two</li><li>three</li></ul><details><summary>four</summary>\
                    <p>hidden</p></details><table><tr><td>five</td><td>six</td></tr></table><p>seven</p>";
        let blocks = render::html::parse(html);
        let folds = HashSet::new();
        cx.update(|cx| {
            gpui_kit::init(cx);
            ui::theme::apply(ui::Look::default(), WindowAppearance::Light, cx);
            let at = |i: u64| {
                let draw = Draw::new(1, 1, &folds, Rc::new(|_, _, _| {}), 0.).at(i as usize, i);
                Some((draw, blocks.get(i as usize)?))
            };
            let all: Vec<_> =
                blocks.iter().enumerate().flat_map(|(i, b)| at(i as u64).unwrap().0.texts(b, cx)).collect();
            let words: Vec<_> = all.iter().map(|(_, text)| text.to_string()).collect();
            assert_eq!(words, ["One bold", "two", "three", "four", "five", "six", "seven"]);
            assert!(all.is_sorted_by_key(|(order, _)| *order));
            // From the first item of the list to the first cell of the table, without both.
            let between = text_between(all[1].0, all[4].0, cx, at);
            assert_eq!(between, ["three", "four"]);
        });
    }

    #[gpui_kit::test]
    fn autolinks_are_in_text_and_not_in_code(cx: &mut TestAppContext) {
        let link = github::site::Autolink {
            id: 1,
            key_prefix: "T-".into(),
            url_template: "https://a.b/<num>".into(),
            is_alphanumeric: false,
        };
        let own = Some(Rc::new(vec![link]));
        let html = "<p>T-1, <b>éT-2 T-3</b> <code>T-4</code> <a href=\"https://c.d\">T-5</a> x<i>T-6</i></p>";
        let blocks = render::html::parse(html);
        let Block::Para { text, .. } = &blocks[0] else { panic!("not a paragraph") };
        let spans: Vec<&Span> =
            text.iter().filter_map(|i| if let Inline::Text(s) = i { Some(s) } else { None }).collect();
        let folds = HashSet::new();
        cx.update(|cx| {
            gpui_kit::init(cx);
            ui::theme::apply(ui::Look::default(), WindowAppearance::Light, cx);
            let draw = || Draw::new(1, 1, &folds, Rc::new(|_, _, _| {}), 0.).autolinks(own.clone());
            let shown = |text: &RichText| -> Vec<(String, String)> {
                text.links.iter().map(|(at, url)| (text.text[at.clone()].to_string(), url.to_string())).collect()
            };
            let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
            let expected = [pair("T-1", "https://a.b/1"), pair("T-3", "https://a.b/3"), pair("T-5", "https://c.d")];
            assert_eq!(shown(&draw().text(&spans, false, cx)), expected);
            assert_eq!(shown(&draw().text(&spans, true, cx)), [pair("T-5", "https://c.d")], "in a block of code");
        });
    }

    struct CodeBlockView {
        block: Block,
    }

    impl Render for CodeBlockView {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let folds = HashSet::new();
            let mut draw = Draw::new(1, 1, &folds, Rc::new(|_, _, _| {}), 300.);
            div().size_full().child(draw.block(&self.block, Some(window), cx))
        }
    }

    #[gpui_kit::test]
    fn code_blocks_scroll_horizontally_and_ignore_vertical_wheel(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        crate::code::testing::install(dir.path(), cx);
        let long_line = "let value = ".to_string() + &"x".repeat(200) + ";";
        let html = format!("<pre><code>{long_line}</code></pre>");
        let block = render::html::parse(&html).into_iter().next().unwrap();
        let handle = cx.open_window(size(px(300.), px(200.)), |_, _| CodeBlockView { block });
        let mut vcx = VisualTestContext::from_window(handle.into(), cx);
        vcx.run_until_parked();

        let initial = vcx.debug_bounds("code-block-inner").unwrap();
        assert!(initial.size.width > px(300.), "code line must exceed container width: {:?}", initial.size.width);

        // Vertical scroll must NOT move the code block sideways.
        vcx.simulate_event(ScrollEvent {
            position: point(px(150.), px(24.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-60.))),
            touch_phase: TouchPhase::Moved,
            ..Default::default()
        });
        vcx.run_until_parked();
        let after_vertical = vcx.debug_bounds("code-block-inner").unwrap();
        assert_eq!(after_vertical.origin.x, initial.origin.x, "vertical scroll hijacked horizontal offset");

        // Horizontal scroll MUST shift the inner content left and guard window swipe.
        vcx.simulate_event(ScrollEvent {
            position: point(px(150.), px(24.)),
            delta: ScrollDelta::Pixels(point(px(-60.), px(0.))),
            touch_phase: TouchPhase::Moved,
            ..Default::default()
        });
        vcx.run_until_parked();
        let after_horizontal = vcx.debug_bounds("code-block-inner").unwrap();
        assert!(
            after_horizontal.origin.x < initial.origin.x,
            "horizontal scroll did not move code block: before={:?} after={:?}",
            initial.origin.x,
            after_horizontal.origin.x
        );
        let guarded = vcx.update(|window, cx| ui::take_horizontal_scroll(window, cx));
        assert!(guarded, "horizontal scroll over code block must guard window swipe");
    }
}
