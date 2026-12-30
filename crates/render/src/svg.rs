//! Normalizes untrusted SVG markup so static rasterizers (`usvg`/`resvg`) render modern
//! GitHub stats panels, badges, graphs and animated cards cleanly.
//!
//! Works around specific gaps between web browsers and `usvg`/`simplecss`:
//! - CSS custom properties (`--foo: bar`) cause `simplecss` to abort parsing the rest of a
//!   `style` attribute or rule block; we collect root/local variables, substitute `var(...)`,
//!   and drop `--*` and non-SVG CSS declarations.
//! - CSS `@keyframes` animations with `forwards`/`both` (or hidden `opacity: 0` initial state)
//!   leave elements invisible or unstroked in static renderers; we apply each animation's final
//!   keyframe declarations.
//! - CSS units/syntax unsupported by `svgtypes`/`simplecss` (`rem`, `font` line-height `/...`,
//!   CSS `transform` units like `deg`/`px` and `translateX`/`scaleX`) are converted to SVG form.
//! - SMIL `<animate>` elements supplying empty `<path d="">` or revealing hidden elements are
//!   resolved to a visible static snapshot.

use std::{borrow::Cow, collections::HashMap, fmt::Write as _, ops::Range};

const MAX_INPUT_BYTES: usize = 16 << 20;
const MAX_KEYFRAMES: usize = 256;
const MAX_KEYFRAME_DECLS: usize = 64;
const MAX_VARS: usize = 256;
const MAX_VAR_LEN: usize = 1024;
const MAX_VAR_DEPTH: usize = 8;
const MAX_EXPANDED_LEN: usize = 4096;
const REM_PX: f64 = 16.0;

/// Presentation properties recognized by `usvg` in CSS rules and `style` attributes.
const PRESENTATION_PROPS: &[&str] = &[
    "alignment-baseline",
    "background-color",
    "baseline-shift",
    "clip-path",
    "clip-rule",
    "color",
    "color-interpolation",
    "color-interpolation-filters",
    "color-rendering",
    "direction",
    "display",
    "dominant-baseline",
    "fill",
    "fill-opacity",
    "fill-rule",
    "filter",
    "flood-color",
    "flood-opacity",
    "font",
    "font-family",
    "font-kerning",
    "font-optical-sizing",
    "font-size",
    "font-size-adjust",
    "font-stretch",
    "font-style",
    "font-variant",
    "font-variation-settings",
    "font-weight",
    "glyph-orientation-horizontal",
    "glyph-orientation-vertical",
    "image-rendering",
    "isolation",
    "letter-spacing",
    "lighting-color",
    "marker",
    "marker-end",
    "marker-mid",
    "marker-start",
    "mask",
    "mask-type",
    "mix-blend-mode",
    "opacity",
    "overflow",
    "paint-order",
    "shape-rendering",
    "stop-color",
    "stop-opacity",
    "stroke",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-opacity",
    "stroke-width",
    "text-anchor",
    "text-decoration",
    "text-overflow",
    "text-rendering",
    "transform",
    "transform-origin",
    "unicode-bidi",
    "vector-effect",
    "visibility",
    "white-space",
    "word-spacing",
    "writing-mode",
];

#[derive(Clone, Debug)]
struct Decl {
    name: String,
    value: String,
    important: bool,
}

#[derive(Default)]
struct Context {
    keyframes: HashMap<String, Vec<Decl>>,
    vars: HashMap<String, String>,
}

/// Rewrites SVG bytes for static rendering when needed, or borrows the input unchanged.
pub fn prepare(svg: &[u8]) -> Cow<'_, [u8]> {
    if svg.len() > MAX_INPUT_BYTES {
        return Cow::Borrowed(svg);
    }
    let Ok(text) = std::str::from_utf8(svg) else {
        return Cow::Borrowed(svg);
    };
    match prepare_str(text) {
        Cow::Borrowed(_) => Cow::Borrowed(svg),
        Cow::Owned(rewritten) => Cow::Owned(rewritten.into_bytes()),
    }
}

/// Rewrites an SVG string for static rendering when needed, or borrows it unchanged.
pub fn prepare_str(text: &str) -> Cow<'_, str> {
    if text.len() > MAX_INPUT_BYTES {
        return Cow::Borrowed(text);
    }
    let options = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let Ok(doc) = roxmltree::Document::parse_with_options(text, options) else {
        return Cow::Borrowed(text);
    };

    let mut ctx = Context::default();
    let mut style_nodes = Vec::new();
    for node in doc.descendants() {
        if node.is_element() && node.tag_name().name() == "style" && is_css_style(node) {
            let css = collect_style_text(node);
            if !css.trim().is_empty() {
                collect_css_globals(&css, &mut ctx);
                style_nodes.push((node, css));
            }
        }
    }

    let mut edits: Vec<(Range<usize>, String)> = Vec::new();

    for (node, css) in &style_nodes {
        let rewritten = rewrite_stylesheet(css, &ctx);
        if rewritten != *css
            && let (Some(first), Some(last)) = (node.first_child(), node.last_child())
        {
            let range = first.range().start..last.range().end;
            if valid_range(text, &range) {
                edits.push((range, escape_xml_text(&rewritten)));
            }
        }
    }

    for node in doc.descendants().filter(|n| n.is_element()) {
        if let Some(attr) = node.attribute_node("style") {
            let rewritten = rewrite_declarations(attr.value(), &ctx);
            if rewritten != attr.value() {
                let range = attr.range_value();
                if valid_range(text, &range) {
                    let quote =
                        range.start.checked_sub(1).and_then(|i| text.as_bytes().get(i)).copied().unwrap_or(b'"');
                    edits.push((range, escape_xml_attr(&rewritten, quote)));
                }
            }
        }
        collect_smil_edits(text, node, &mut edits);
    }

    if edits.is_empty() {
        return Cow::Borrowed(text);
    }

    edits.sort_by_key(|(range, _)| (range.start, range.end));
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for (range, replacement) in edits {
        if range.start < cursor || range.end > text.len() {
            continue;
        }
        out.push_str(&text[cursor..range.start]);
        out.push_str(&replacement);
        cursor = range.end;
    }
    out.push_str(&text[cursor..]);
    Cow::Owned(out)
}

fn valid_range(text: &str, range: &Range<usize>) -> bool {
    range.start <= range.end
        && range.end <= text.len()
        && text.is_char_boundary(range.start)
        && text.is_char_boundary(range.end)
}

fn is_css_style(node: roxmltree::Node<'_, '_>) -> bool {
    match node.attribute("type") {
        None => true,
        Some(t) => t.trim().eq_ignore_ascii_case("text/css"),
    }
}

fn collect_style_text(node: roxmltree::Node<'_, '_>) -> String {
    let mut out = String::new();
    for child in node.children() {
        if let Some(t) = child.text() {
            out.push_str(t);
        }
    }
    out
}

fn escape_xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

fn escape_xml_attr(s: &str, quote: u8) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if quote == b'"' => out.push_str("&quot;"),
            '\'' if quote == b'\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

/// Applies static snapshots of SMIL `<animate>` children for empty paths, hidden opacity, and
/// completed `stroke-dashoffset`.
fn collect_smil_edits(text: &str, node: roxmltree::Node<'_, '_>, edits: &mut Vec<(Range<usize>, String)>) {
    let mut inserts = String::new();
    let mut edited = Vec::new();
    let tag = node.tag_name().name();

    for child in node.children().filter(|c| c.is_element() && matches!(c.tag_name().name(), "animate" | "set")) {
        let Some(attr_name) = child.attribute("attributeName").map(str::trim) else {
            continue;
        };
        if edited.contains(&attr_name) {
            continue;
        }
        if attr_name == "d" && tag == "path" {
            let existing = node.attribute_node("d");
            if existing.is_none_or(|a| a.value().trim().is_empty())
                && let Some(best) = best_smil_path(child)
            {
                apply_attr_edit(text, node, existing, "d", best, edits, &mut inserts);
                edited.push("d");
            }
        } else if matches!(attr_name, "opacity" | "fill-opacity" | "stroke-opacity") {
            let existing = node.attribute_node(attr_name);
            let hidden = existing.is_some_and(|a| is_zero_number(a.value()));
            if hidden && let Some(visible) = visible_smil_opacity(child) {
                apply_attr_edit(text, node, existing, attr_name, visible, edits, &mut inserts);
                edited.push(attr_name);
            }
        } else if attr_name == "stroke-dashoffset" {
            let freeze = child.attribute("fill").is_some_and(|f| f.trim().eq_ignore_ascii_case("freeze"));
            let final_val = final_smil_value(child);
            if let Some(val) = final_val
                && (freeze || is_zero_number(val))
            {
                let existing = node.attribute_node("stroke-dashoffset");
                apply_attr_edit(text, node, existing, "stroke-dashoffset", val, edits, &mut inserts);
                edited.push("stroke-dashoffset");
            }
        }
    }

    if !inserts.is_empty()
        && let Some(pos) = opening_tag_insert_pos(text, node.range())
    {
        edits.push((pos..pos, inserts));
    }
}

fn apply_attr_edit(
    text: &str,
    _node: roxmltree::Node<'_, '_>,
    existing: Option<roxmltree::Attribute<'_, '_>>,
    name: &str,
    value: &str,
    edits: &mut Vec<(Range<usize>, String)>,
    inserts: &mut String,
) {
    if let Some(attr) = existing {
        let range = attr.range_value();
        if valid_range(text, &range) {
            let quote = range.start.checked_sub(1).and_then(|i| text.as_bytes().get(i)).copied().unwrap_or(b'"');
            edits.push((range, escape_xml_attr(value, quote)));
        }
    } else {
        let _ = write!(inserts, r#" {name}="{}""#, escape_xml_attr(value, b'"'));
    }
}

fn opening_tag_insert_pos(text: &str, range: Range<usize>) -> Option<usize> {
    if !valid_range(text, &range) {
        return None;
    }
    let bytes = text.as_bytes();
    let mut i = range.start;
    let mut quote: Option<u8> = None;
    while i < range.end {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            let pos = if i > range.start && bytes[i - 1] == b'/' { i - 1 } else { i };
            return text.is_char_boundary(pos).then_some(pos);
        }
        i += 1;
    }
    None
}

fn smil_values<'a>(node: roxmltree::Node<'a, 'a>) -> Vec<&'a str> {
    let mut out = Vec::new();
    if let Some(values) = node.attribute("values") {
        for part in values.split(';') {
            let part = part.trim();
            if !part.is_empty() {
                out.push(part);
            }
        }
    }
    if let Some(to) = node.attribute("to").map(str::trim).filter(|s| !s.is_empty()) {
        out.push(to);
    }
    if let Some(from) = node.attribute("from").map(str::trim).filter(|s| !s.is_empty()) {
        out.push(from);
    }
    out
}

fn best_smil_path<'a>(node: roxmltree::Node<'a, 'a>) -> Option<&'a str> {
    // Prefer the first longest path frame so typing-svg animations (`m0,25 h0 ; m0,25 h400 ; ...`)
    // show the full line while equal-length wave animations keep their initial frame.
    smil_values(node).into_iter().reduce(|best, next| if next.len() > best.len() { next } else { best })
}

fn final_smil_value<'a>(node: roxmltree::Node<'a, 'a>) -> Option<&'a str> {
    if let Some(values) = node.attribute("values")
        && let Some(last) = values.split(';').map(str::trim).rfind(|s| !s.is_empty())
    {
        return Some(last);
    }
    node.attribute("to").map(str::trim).filter(|s| !s.is_empty())
}

fn visible_smil_opacity<'a>(node: roxmltree::Node<'a, 'a>) -> Option<&'a str> {
    if let Some(final_val) = final_smil_value(node)
        && final_val.parse::<f64>().is_ok_and(|n| n.is_finite() && n > 0.0)
    {
        return Some(final_val);
    }
    smil_values(node)
        .into_iter()
        .filter_map(|s| s.parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0).map(|n| (s, n)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(s, _)| s)
}

fn is_zero_number(s: &str) -> bool {
    s.trim().parse::<f64>().is_ok_and(|n| n == 0.0)
}

// --- CSS parsing & rewriting ---

struct CssStream<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> CssStream<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    fn at_end(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.pos).copied()
    }

    fn skip_ws_and_comments(&mut self) {
        let bytes = self.src.as_bytes();
        while self.pos < bytes.len() {
            if bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            } else if bytes[self.pos..].starts_with(b"/*") {
                self.pos += 2;
                if let Some(end) = self.src[self.pos..].find("*/") {
                    self.pos += end + 2;
                } else {
                    self.pos = bytes.len();
                }
            } else {
                break;
            }
        }
    }

    /// Reads until one of `stops` at brace/paren depth 0 outside strings and comments.
    fn read_until(&mut self, stops: &[u8]) -> &'a str {
        let start = self.pos;
        let bytes = self.src.as_bytes();
        let mut parens = 0usize;
        while self.pos < bytes.len() {
            let b = bytes[self.pos];
            if parens == 0 && stops.contains(&b) {
                break;
            }
            if b == b'"' || b == b'\'' {
                self.skip_string(b);
            } else if bytes[self.pos..].starts_with(b"/*") {
                self.pos += 2;
                if let Some(end) = self.src[self.pos..].find("*/") {
                    self.pos += end + 2;
                } else {
                    self.pos = bytes.len();
                }
            } else {
                if b == b'(' {
                    parens += 1;
                } else if b == b')' {
                    parens = parens.saturating_sub(1);
                }
                self.pos += 1;
            }
        }
        &self.src[start..self.pos]
    }

    /// Reads `{ ... }` and returns the inner slice without outer braces.
    fn read_block(&mut self) -> &'a str {
        if self.peek() != Some(b'{') {
            return "";
        }
        self.pos += 1;
        let start = self.pos;
        let bytes = self.src.as_bytes();
        let mut depth = 1usize;
        while self.pos < bytes.len() {
            let b = bytes[self.pos];
            if b == b'"' || b == b'\'' {
                self.skip_string(b);
            } else if bytes[self.pos..].starts_with(b"/*") {
                self.pos += 2;
                if let Some(end) = self.src[self.pos..].find("*/") {
                    self.pos += end + 2;
                } else {
                    self.pos = bytes.len();
                }
            } else if b == b'{' {
                depth += 1;
                self.pos += 1;
            } else if b == b'}' {
                depth -= 1;
                if depth == 0 {
                    let inner = &self.src[start..self.pos];
                    self.pos += 1;
                    return inner;
                }
                self.pos += 1;
            } else {
                self.pos += 1;
            }
        }
        &self.src[start..self.pos]
    }

    fn skip_string(&mut self, quote: u8) {
        let bytes = self.src.as_bytes();
        self.pos += 1;
        while self.pos < bytes.len() {
            let b = bytes[self.pos];
            self.pos += 1;
            if b == b'\\' && self.pos < bytes.len() {
                self.pos += 1;
            } else if b == quote {
                break;
            }
        }
    }
}

fn strip_css_comments(input: &str) -> Cow<'_, str> {
    if !input.contains("/*") {
        return Cow::Borrowed(input);
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                i += 1;
                if c == b'\\' && i < bytes.len() {
                    i += 1;
                } else if c == b {
                    break;
                }
            }
            out.push_str(&input[start..i]);
        } else if bytes[i..].starts_with(b"/*") {
            i += 2;
            if let Some(end) = input[i..].find("*/") {
                i += end + 2;
            } else {
                break;
            }
        } else {
            let ch = input[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    Cow::Owned(out)
}

fn collect_css_globals(css: &str, ctx: &mut Context) {
    let mut stream = CssStream::new(css);
    while !stream.at_end() {
        stream.skip_ws_and_comments();
        if stream.at_end() {
            break;
        }
        if stream.peek() == Some(b'@') {
            let header = strip_css_comments(stream.read_until(b"{;"));
            let header = header.trim();
            if stream.peek() == Some(b'{') {
                let body = stream.read_block();
                if let Some(name) = keyframes_name(header)
                    && ctx.keyframes.len() < MAX_KEYFRAMES
                    && let Some(final_decls) = parse_keyframes_final(body)
                {
                    ctx.keyframes.insert(name, final_decls);
                }
            } else if stream.peek() == Some(b';') {
                stream.pos += 1;
            }
            continue;
        }
        let selector = strip_css_comments(stream.read_until(b"{}"));
        if stream.peek() == Some(b'{') {
            let body = stream.read_block();
            if is_root_selector(selector.trim()) {
                for decl in parse_declarations(body) {
                    if decl.name.starts_with("--") && decl.value.len() <= MAX_VAR_LEN && ctx.vars.len() < MAX_VARS {
                        ctx.vars.insert(decl.name, decl.value);
                    }
                }
            }
        } else if stream.peek() == Some(b'}') {
            stream.pos += 1;
        }
    }
}

fn keyframes_name(header: &str) -> Option<String> {
    let mut parts = header.split_whitespace();
    let kw = parts.next()?;
    if !kw.eq_ignore_ascii_case("@keyframes") && !kw.eq_ignore_ascii_case("@-webkit-keyframes") {
        return None;
    }
    let name = parts.next()?.trim_matches(|c| c == '"' || c == '\'');
    (!name.is_empty()).then(|| name.to_string())
}

fn parse_keyframes_final(body: &str) -> Option<Vec<Decl>> {
    let mut stream = CssStream::new(body);
    let mut best_pct: f64 = -1.0;
    let mut best_decls: Option<Vec<Decl>> = None;

    while !stream.at_end() {
        stream.skip_ws_and_comments();
        if stream.at_end() {
            break;
        }
        let stops = strip_css_comments(stream.read_until(b"{}"));
        if stream.peek() == Some(b'{') {
            let block = stream.read_block();
            let pct = stops.split(',').filter_map(parse_keyframe_stop).fold(-1.0_f64, f64::max);
            if pct >= 0.0 && pct >= best_pct {
                let decls: Vec<Decl> = parse_declarations(block).into_iter().take(MAX_KEYFRAME_DECLS).collect();
                if !decls.is_empty() {
                    if (pct - best_pct).abs() < f64::EPSILON {
                        if let Some(prev) = best_decls.as_mut() {
                            for d in decls {
                                upsert_decl(prev, d);
                            }
                        } else {
                            best_decls = Some(decls);
                        }
                    } else {
                        best_pct = pct;
                        best_decls = Some(decls);
                    }
                }
            }
        } else if stream.peek() == Some(b'}') {
            stream.pos += 1;
        }
    }
    best_decls
}

fn parse_keyframe_stop(stop: &str) -> Option<f64> {
    let s = stop.trim();
    if s.eq_ignore_ascii_case("to") {
        return Some(100.0);
    }
    if s.eq_ignore_ascii_case("from") {
        return Some(0.0);
    }
    let num = s.strip_suffix('%')?.trim().parse::<f64>().ok()?;
    (num.is_finite() && (0.0..=100.0).contains(&num)).then_some(num)
}

fn is_root_selector(selector: &str) -> bool {
    selector.split(',').any(|s| matches!(s.trim(), ":root" | "svg" | "*"))
}

fn rewrite_stylesheet(css: &str, ctx: &Context) -> String {
    let mut out = String::with_capacity(css.len());
    let mut stream = CssStream::new(css);
    while !stream.at_end() {
        stream.skip_ws_and_comments();
        if stream.at_end() {
            break;
        }
        if stream.peek() == Some(b'@') {
            let _ = stream.read_until(b"{;");
            if stream.peek() == Some(b'{') {
                let _ = stream.read_block();
            } else if stream.peek() == Some(b';') {
                stream.pos += 1;
            }
            continue;
        }
        let selector = strip_css_comments(stream.read_until(b"{}"));
        let selector = selector.trim();
        if stream.peek() == Some(b'{') {
            let body = stream.read_block();
            if selector.is_empty() {
                continue;
            }
            let rewritten = rewrite_declarations(body, ctx);
            if !rewritten.is_empty() {
                if !out.is_empty() {
                    out.push('\n');
                }
                let _ = write!(out, "{selector} {{ {rewritten} }}");
            }
        } else if stream.peek() == Some(b'}') {
            stream.pos += 1;
        }
    }
    out
}

fn parse_declarations(body: &str) -> Vec<Decl> {
    let mut decls = Vec::new();
    let mut stream = CssStream::new(body);
    while !stream.at_end() {
        stream.skip_ws_and_comments();
        if stream.at_end() {
            break;
        }
        let raw = stream.read_until(b";");
        if stream.peek() == Some(b';') {
            stream.pos += 1;
        }
        let cleaned = strip_css_comments(raw);
        let Some((name, rest)) = cleaned.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let name = if name.starts_with("--") { name.to_string() } else { name.to_ascii_lowercase() };
        let (value, important) = split_important(rest.trim());
        if value.is_empty() {
            continue;
        }
        decls.push(Decl { name, value: value.to_string(), important });
    }
    decls
}

fn split_important(value: &str) -> (&str, bool) {
    let trimmed = value.trim_end();
    if let Some(pos) = trimmed.rfind('!') {
        let tail = trimmed[pos + 1..].trim();
        if tail.eq_ignore_ascii_case("important") {
            return (trimmed[..pos].trim_end(), true);
        }
    }
    (trimmed, false)
}

fn rewrite_declarations(body: &str, ctx: &Context) -> String {
    let parsed = parse_declarations(body);
    if parsed.is_empty() {
        return String::new();
    }

    let mut local_vars: HashMap<&str, &str> = HashMap::new();
    let mut fill_mode_forwards = false;
    let mut has_opacity_zero = false;
    let mut anim_shorthands: Vec<&str> = Vec::new();
    let mut anim_names: Vec<&str> = Vec::new();

    for d in &parsed {
        if d.name.starts_with("--") && d.value.len() <= MAX_VAR_LEN && local_vars.len() < MAX_VARS {
            local_vars.insert(&d.name, &d.value);
        } else if d.name == "animation" {
            anim_shorthands.push(&d.value);
        } else if d.name == "animation-name" {
            anim_names.push(&d.value);
        } else if d.name == "animation-fill-mode" {
            if d.value
                .split([',', ' ', '\t'])
                .any(|t| t.eq_ignore_ascii_case("forwards") || t.eq_ignore_ascii_case("both"))
            {
                fill_mode_forwards = true;
            }
        } else if d.name == "opacity" && is_zero_number(&d.value) {
            has_opacity_zero = true;
        }
    }

    // Collect animation final-state declarations to apply.
    let mut anim_decls: Vec<Decl> = Vec::new();
    for shorthand in anim_shorthands {
        for part in split_top_level(shorthand, b',') {
            let mut forwards = fill_mode_forwards;
            let mut matched: Option<&Vec<Decl>> = None;
            for token in part.split_whitespace() {
                if token.eq_ignore_ascii_case("forwards") || token.eq_ignore_ascii_case("both") {
                    forwards = true;
                } else if matched.is_none()
                    && let Some(kf) = ctx.keyframes.get(token)
                {
                    matched = Some(kf);
                }
            }
            if let Some(kf) = matched {
                merge_keyframe_decls(kf, forwards, has_opacity_zero, &mut anim_decls);
            }
        }
    }
    for names in anim_names {
        for name in names.split(',').map(str::trim) {
            if let Some(kf) = ctx.keyframes.get(name) {
                merge_keyframe_decls(kf, fill_mode_forwards, has_opacity_zero, &mut anim_decls);
            }
        }
    }

    let mut final_decls: Vec<Decl> = Vec::new();
    for d in parsed.iter().chain(anim_decls.iter()) {
        if !is_presentation_prop(&d.name) {
            continue;
        }
        let expanded = expand_vars(&d.value, &local_vars, &ctx.vars, 0);
        let Some(normalized) = normalize_prop_value(&d.name, &expanded) else {
            continue;
        };
        upsert_decl(&mut final_decls, Decl { name: d.name.clone(), value: normalized, important: d.important });
    }

    let mut out = String::new();
    for (i, d) in final_decls.iter().enumerate() {
        if i > 0 {
            out.push_str("; ");
        }
        let _ = write!(out, "{}: {}", d.name, d.value);
        if d.important {
            out.push_str(" !important");
        }
    }
    out
}

fn merge_keyframe_decls(kf: &[Decl], forwards: bool, has_opacity_zero: bool, out: &mut Vec<Decl>) {
    if forwards {
        for d in kf {
            upsert_decl(out, d.clone());
        }
    } else if has_opacity_zero {
        for d in kf {
            if d.name == "opacity" && d.value.trim().parse::<f64>().is_ok_and(|n| n.is_finite() && n > 0.0) {
                upsert_decl(out, d.clone());
            }
        }
    }
}

fn upsert_decl(decls: &mut Vec<Decl>, next: Decl) {
    if let Some(existing) = decls.iter_mut().find(|d| d.name == next.name) {
        *existing = next;
    } else {
        decls.push(next);
    }
}

fn is_presentation_prop(name: &str) -> bool {
    PRESENTATION_PROPS.binary_search(&name).is_ok()
}

fn expand_vars(value: &str, local: &HashMap<&str, &str>, global: &HashMap<String, String>, depth: usize) -> String {
    if depth >= MAX_VAR_DEPTH || !value.contains("var(") {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len());
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() && out.len() < MAX_EXPANDED_LEN {
        if bytes[i..].starts_with(b"var(")
            && let Some((inner, end)) = read_paren_group(value, i + 3)
        {
            let (name, fallback) = split_first_top_level(inner, b',');
            let name = name.trim();
            let resolved = local
                .get(name)
                .copied()
                .or_else(|| global.get(name).map(String::as_str))
                .or_else(|| fallback.map(str::trim));
            if let Some(val) = resolved {
                let expanded = expand_vars(val, local, global, depth + 1);
                let room = MAX_EXPANDED_LEN.saturating_sub(out.len());
                if expanded.len() <= room {
                    out.push_str(&expanded);
                }
            }
            i = end;
            continue;
        }
        let ch = value[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Given `text` with `open_paren` pointing at `(`, returns `(inner, index_after_close_paren)`.
fn read_paren_group(text: &str, open_paren: usize) -> Option<(&str, usize)> {
    let bytes = text.as_bytes();
    if bytes.get(open_paren) != Some(&b'(') {
        return None;
    }
    let mut depth = 1usize;
    let mut i = open_paren + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                i += 1;
                if c == b'\\' && i < bytes.len() {
                    i += 1;
                } else if c == b {
                    break;
                }
            }
            continue;
        }
        if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth -= 1;
            if depth == 0 {
                return Some((&text[open_paren + 1..i], i + 1));
            }
        }
        i += 1;
    }
    None
}

fn split_first_top_level(s: &str, sep: u8) -> (&str, Option<&str>) {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                i += 1;
                if c == b'\\' && i < bytes.len() {
                    i += 1;
                } else if c == b {
                    break;
                }
            }
            continue;
        }
        if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth = depth.saturating_sub(1);
        } else if depth == 0 && b == sep {
            return (&s[..i], Some(&s[i + 1..]));
        }
        i += 1;
    }
    (s, None)
}

fn split_top_level(s: &str, sep: u8) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = s;
    loop {
        let (head, tail) = split_first_top_level(rest, sep);
        parts.push(head);
        match tail {
            Some(next) => rest = next,
            None => break,
        }
    }
    parts
}

fn normalize_prop_value(name: &str, value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if name == "display" && value.starts_with('-') {
        // Vendor-prefixed flexbox values like `-webkit-box` mean nothing in SVG.
        return None;
    }
    if name == "transform" {
        return normalize_transform(value);
    }
    let mut v = replace_rem_units(value);
    if name == "font" {
        v = strip_font_line_height(&v);
    }
    let trimmed = v.trim();
    if trimmed.is_empty() || trimmed.contains("var(") || trimmed.contains("calc(") {
        return None;
    }
    Some(trimmed.to_string())
}

/// Converts CSS `rem` lengths (e.g. `.75rem`, `1.25rem`) into `px` (`12px`, `20px`) because
/// `svgtypes` does not support `rem`.
fn replace_rem_units(input: &str) -> String {
    if !input.as_bytes().windows(3).any(|w| w.eq_ignore_ascii_case(b"rem")) {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len() + 8);
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                i += 1;
                if c == b'\\' && i < bytes.len() {
                    i += 1;
                } else if c == b {
                    break;
                }
            }
            out.push_str(&input[start..i]);
            continue;
        }
        let prev_ident =
            i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_' || bytes[i - 1] == b'-');
        if !prev_ident && (b.is_ascii_digit() || b == b'.' || b == b'+' || b == b'-') {
            let num_start = i;
            let mut j = i;
            if bytes[j] == b'+' || bytes[j] == b'-' {
                j += 1;
            }
            let mut has_digit = false;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                has_digit = true;
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'.' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    has_digit = true;
                    j += 1;
                }
            }
            if has_digit
                && j + 3 <= bytes.len()
                && bytes[j..j + 3].eq_ignore_ascii_case(b"rem")
                && !bytes.get(j + 3).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'-' || *c == b'_')
                && let Ok(n) = input[num_start..j].parse::<f64>()
                && n.is_finite()
            {
                let px = n * REM_PX;
                if px.is_finite() {
                    format_number(&mut out, px);
                    out.push_str("px");
                    i = j + 3;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Removes `/<line-height>` from CSS `font` shorthand because `simplecss` cannot tokenize `/`.
fn strip_font_line_height(input: &str) -> String {
    if !input.contains('/') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                i += 1;
                if c == b'\\' && i < bytes.len() {
                    i += 1;
                } else if c == b {
                    break;
                }
            }
            out.push_str(&input[start..i]);
            continue;
        }
        if b == b'/' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b',' {
                i += 1;
            }
            if !out.ends_with(' ') && bytes.get(i).is_some_and(|c| !c.is_ascii_whitespace()) {
                out.push(' ');
            }
            continue;
        }
        let ch = input[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Converts CSS `transform` syntax (`rotate(-90deg)`, `translate(-5px, 5px)`, `translateX(0)`)
/// to SVG 1.1 transform syntax that `svgtypes::TransformListParser` accepts.
fn normalize_transform(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.eq_ignore_ascii_case("none") {
        return Some("translate(0, 0)".into());
    }
    let mut out = String::with_capacity(trimmed.len());
    let bytes = trimmed.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_') {
            i += 1;
        }
        let func = &trimmed[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let (args_str, after) = read_paren_group(trimmed, i)?;
        i = after;
        let args: Vec<&str> =
            args_str.split([',', ' ', '\t', '\n', '\r']).map(str::trim).filter(|s| !s.is_empty()).collect();

        if !out.is_empty() {
            out.push(' ');
        }
        match func {
            "translate" => {
                let x = parse_px_arg(args.first()?)?;
                let y = match args.get(1) {
                    Some(v) => parse_px_arg(v)?,
                    None => 0.0,
                };
                write_call2(&mut out, "translate", x, y);
            }
            "translateX" => {
                let x = parse_px_arg(args.first()?)?;
                write_call2(&mut out, "translate", x, 0.0);
            }
            "translateY" => {
                let y = parse_px_arg(args.first()?)?;
                write_call2(&mut out, "translate", 0.0, y);
            }
            "translate3d" => {
                let x = parse_px_arg(args.first()?)?;
                let y = parse_px_arg(args.get(1)?)?;
                write_call2(&mut out, "translate", x, y);
            }
            "scale" => {
                let x = parse_plain_arg(args.first()?)?;
                if let Some(y_str) = args.get(1) {
                    let y = parse_plain_arg(y_str)?;
                    write_call2(&mut out, "scale", x, y);
                } else {
                    write_call1(&mut out, "scale", x);
                }
            }
            "scaleX" => {
                let x = parse_plain_arg(args.first()?)?;
                write_call2(&mut out, "scale", x, 1.0);
            }
            "scaleY" => {
                let y = parse_plain_arg(args.first()?)?;
                write_call2(&mut out, "scale", 1.0, y);
            }
            "rotate" | "rotateZ" => {
                let deg = parse_angle_arg(args.first()?)?;
                if args.len() == 3 {
                    let cx = parse_px_arg(args.get(1)?)?;
                    let cy = parse_px_arg(args.get(2)?)?;
                    out.push_str("rotate(");
                    format_number(&mut out, deg);
                    out.push(' ');
                    format_number(&mut out, cx);
                    out.push(' ');
                    format_number(&mut out, cy);
                    out.push(')');
                } else {
                    write_call1(&mut out, "rotate", deg);
                }
            }
            "skewX" | "skewY" => {
                let deg = parse_angle_arg(args.first()?)?;
                write_call1(&mut out, func, deg);
            }
            "matrix" if args.len() == 6 => {
                out.push_str("matrix(");
                for (idx, arg) in args.iter().enumerate() {
                    if idx > 0 {
                        out.push(' ');
                    }
                    let n = if idx >= 4 { parse_px_arg(arg)? } else { parse_plain_arg(arg)? };
                    format_number(&mut out, n);
                }
                out.push(')');
            }
            _ => return None,
        }
    }
    (!out.is_empty()).then_some(out)
}

fn parse_plain_arg(s: &&str) -> Option<f64> {
    let n = s.trim().parse::<f64>().ok()?;
    n.is_finite().then_some(n)
}

fn parse_px_arg(s: &&str) -> Option<f64> {
    let t = s.trim();
    if let Some(num) = t.strip_suffix("px").or_else(|| t.strip_suffix("PX")) {
        let n = num.trim().parse::<f64>().ok()?;
        return n.is_finite().then_some(n);
    }
    if let Some(num) = t.strip_suffix("rem").or_else(|| t.strip_suffix("REM")) {
        let n = num.trim().parse::<f64>().ok()?;
        let px = n * REM_PX;
        return px.is_finite().then_some(px);
    }
    let n = t.parse::<f64>().ok()?;
    n.is_finite().then_some(n)
}

fn parse_angle_arg(s: &&str) -> Option<f64> {
    let t = s.trim();
    let deg = if let Some(num) = t.strip_suffix("deg").or_else(|| t.strip_suffix("DEG")) {
        num.trim().parse::<f64>().ok()?
    } else if let Some(num) = t.strip_suffix("rad").or_else(|| t.strip_suffix("RAD")) {
        num.trim().parse::<f64>().ok()?.to_degrees()
    } else if let Some(num) = t.strip_suffix("grad").or_else(|| t.strip_suffix("GRAD")) {
        num.trim().parse::<f64>().ok()? * 0.9
    } else if let Some(num) = t.strip_suffix("turn").or_else(|| t.strip_suffix("TURN")) {
        num.trim().parse::<f64>().ok()? * 360.0
    } else {
        t.parse::<f64>().ok()?
    };
    deg.is_finite().then_some(deg)
}

fn write_call1(out: &mut String, name: &str, a: f64) {
    out.push_str(name);
    out.push('(');
    format_number(out, a);
    out.push(')');
}

fn write_call2(out: &mut String, name: &str, a: f64, b: f64) {
    out.push_str(name);
    out.push('(');
    format_number(out, a);
    out.push_str(", ");
    format_number(out, b);
    out.push(')');
}

fn format_number(out: &mut String, n: f64) {
    let n = if n == 0.0 { 0.0 } else { n };
    if (n - n.round()).abs() < 1e-6 && n.abs() < 1e12 {
        let _ = write!(out, "{}", n.round() as i64);
    } else {
        let s = format!("{n:.4}");
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        out.push_str(trimmed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_props_list_is_sorted() {
        assert!(PRESENTATION_PROPS.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn strips_css_custom_properties_and_keeps_following_styles() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="340" height="200">
            <text x="30" y="40" class="gpsc-item" style="--gpsc-i: 0; font-size: 22px; fill: #70a5fd;">Stats</text>
        </svg>"##;
        let out = prepare_str(svg);
        assert!(out.contains(r##"style="font-size: 22px; fill: #70a5fd""##), "{out}");
        assert!(!out.contains("--gpsc-i"), "{out}");
    }

    #[test]
    fn substitutes_css_variables_and_guards_cycles() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="40">
            <style>
                :root { --fg: #38bdae; --a: var(--b); --b: var(--a); }
                .label { fill: var(--fg); stroke: var(--missing, #fff); color: var(--a); }
            </style>
            <text class="label" style="--local: 18px; font-size: var(--local);">hi</text>
        </svg>"##;
        let out = prepare_str(svg);
        assert!(out.contains("fill: #38bdae"), "{out}");
        assert!(out.contains("stroke: #fff"), "{out}");
        assert!(out.contains(r#"style="font-size: 18px""#), "{out}");
        assert!(!out.contains("var("), "{out}");
    }

    #[test]
    fn resolves_keyframes_animations_in_stylesheets_and_inline_styles() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="495" height="195">
            <style>
                @keyframes fadein { 0% { opacity: 0; } 100% { opacity: 1; } }
                @keyframes rank { from { stroke-dashoffset: 251; } to { stroke-dashoffset: 75.5; } }
                .stagger { opacity: 0; animation: fadein 0.3s ease-in-out forwards; }
                .ring { stroke-dasharray: 250; transform: rotate(-90deg); animation: rank 1s forwards; }
            </style>
            <text class="stagger">Stats</text>
            <circle class="ring" r="40"/>
            <text style='opacity: 0; animation: fadein 0.5s linear forwards 0.6s'>2,534</text>
        </svg>"##;
        let out = prepare_str(svg);
        assert!(out.contains(".stagger { opacity: 1 }"), "{out}");
        assert!(out.contains("transform: rotate(-90)"), "{out}");
        assert!(out.contains("stroke-dashoffset: 75.5"), "{out}");
        assert!(out.contains("style='opacity: 1'"), "{out}");
        assert!(!out.contains("@keyframes"), "{out}");
    }

    #[test]
    fn converts_rem_font_shorthand_and_css_transforms() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100">
            <style>
                .a { font: 600 1.25rem/1.5 'Segoe UI', Sans-Serif; font-size: .75rem; }
                .b { transform: translate(-5px, 5px) scale(1); }
                .c { transform: translateX(-20px) rotate(0.25turn); }
            </style>
        </svg>"##;
        let out = prepare_str(svg);
        assert!(out.contains("font: 600 20px 'Segoe UI', Sans-Serif"), "{out}");
        assert!(out.contains("font-size: 12px"), "{out}");
        assert!(out.contains("transform: translate(-5, 5) scale(1)"), "{out}");
        assert!(out.contains("transform: translate(-20, 0) rotate(90)"), "{out}");
    }

    #[test]
    fn populates_empty_smil_animated_paths_and_hidden_opacity() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="50">
            <path id="p0"><animate attributeName="d" values="m0,25 h0 ; m0,25 h400 ; m0,25 h0"/></path>
            <path d="" fill="#09f"><animate attributeName="d" values="M0 0L100 20Z;M0 0L100 40Z"/></path>
            <text opacity="0"><animate attributeName="opacity" from="0" to="1" fill="freeze"/>Hi</text>
        </svg>"##;
        let out = prepare_str(svg);
        assert!(out.contains(r#"<path id="p0" d="m0,25 h400">"#), "{out}");
        assert!(out.contains(r##"<path d="M0 0L100 20Z" fill="#09f">"##), "{out}");
        assert!(out.contains(r#"<text opacity="1">"#), "{out}");
    }

    #[test]
    fn chained_smil_animations_do_not_emit_duplicate_attributes() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="50">
            <path id="p1">
                <animate attributeName="d" begin="0s" values="M0 0L50 10;M0 0L100 20"/>
                <animate attributeName="d" begin="2s" values="M0 0L100 20;M0 0L200 40"/>
                <animate attributeName="stroke-dashoffset" begin="0s" from="100" to="0" fill="freeze"/>
                <animate attributeName="stroke-dashoffset" begin="2s" from="50" to="0" fill="freeze"/>
            </path>
        </svg>"##;
        let out = prepare_str(svg);
        assert_eq!(out.matches(r#" d=""#).count(), 1, "{out}");
        assert_eq!(out.matches(r#" stroke-dashoffset=""#).count(), 1, "{out}");
        assert!(roxmltree::Document::parse(&out).is_ok(), "{out}");
    }

    #[test]
    fn leaves_plain_svg_borrowed_and_handles_invalid_input() {
        let plain =
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><path d="M0 0h16v16H0z"/></svg>"#;
        assert!(matches!(prepare(plain), Cow::Borrowed(_)));
        assert!(matches!(prepare(b"\xff\xfe<svg"), Cow::Borrowed(_)));
        assert!(matches!(prepare(b"<svg><unclosed"), Cow::Borrowed(_)));
    }
}
