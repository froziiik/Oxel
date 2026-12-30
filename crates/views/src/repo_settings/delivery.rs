//! What a webhook sent and what the server answered. It can hold private content and tokens, so it
//! lives in this view and nowhere else: closing it lets it go.

use std::{ops::Range, sync::Arc};

use gpui_kit::{prelude::*, *};
use serde_json::Value;
use ui::{ActiveLook, Button, ButtonVariants, Octicon, color};

use crate::{
    bits::{hstack, vstack},
    hub, refused,
    repos::{small_note, trouble},
};

/// So many letters of a line are drawn. Copying takes all of it.
const CUT: usize = 1_000;
const LINE: f32 = 20.;
/// So many lines show before the box scrolls.
const MOST: usize = 24;

type Colors = Vec<Vec<(Range<usize>, Hsla)>>;

/// Headers or a body, as text.
struct Text {
    whole: String,
    lines: Arc<Vec<String>>,
    colors: Arc<Colors>,
}

fn cut(line: &str) -> String {
    match line.char_indices().nth(CUT) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.into(),
    }
}

fn headers(of: &Value) -> String {
    let all = of["headers"].as_object().into_iter().flatten();
    let all =
        all.map(|(name, value)| format!("{name}: {}", value.as_str().map_or_else(|| value.to_string(), Into::into)));
    all.collect::<Vec<_>>().join("\n")
}

/// The body in lines, with whether it is JSON. An answer comes as text that may be JSON.
fn body(of: &Value) -> (String, bool) {
    let payload = &of["payload"];
    let pretty = |value: &Value| (serde_json::to_string_pretty(value).unwrap_or_default(), true);
    match payload {
        Value::Null => (String::new(), false),
        Value::String(text) => match serde_json::from_str::<Value>(text) {
            Ok(value) if value.is_object() || value.is_array() => pretty(&value),
            _ => (text.clone(), false),
        },
        value => pretty(value),
    }
}

pub(super) struct Opened {
    pub id: u64,
    /// Headers and body of what was sent, then of the answer.
    texts: Option<Result<[Text; 4], String>>,
    answer: bool,
}

impl Opened {
    pub fn new(account: u64, repo: &str, hook: u64, id: u64, cx: &mut Context<Self>) -> Self {
        let answer = hub(cx).read(cx).engine.delivery(account, repo, hook, id);
        let palette = cx.palette();
        cx.spawn(async move |this, cx| {
            let result = answer.recv().await.unwrap_or_else(|_| Err("Oxel stopped before GitHub answered".into()));
            let work = cx.background_spawn(async move {
                result.map(|whole| {
                    let text = |(whole, json): (String, bool)| {
                        let lines: Vec<_> = whole.lines().map(cut).collect();
                        let colors = if json { ui::highlight("json", &lines, palette) } else { vec![] };
                        Text { whole, lines: Arc::new(lines), colors: Arc::new(colors) }
                    };
                    let (sent, came) = (&whole["request"], &whole["response"]);
                    [(headers(sent), false), body(sent), (headers(came), false), body(came)].map(text)
                })
            });
            let texts = work.await;
            let _ = this.update(cx, |this, cx| {
                this.texts = Some(texts);
                cx.notify();
            });
        })
        .detach();
        Self { id, texts: None, answer: false }
    }

    fn shown(&self, id: &'static str, title: &'static str, text: &Text, cx: &App) -> Div {
        let (p, font) = (cx.palette(), cx.look().code_font.clone());
        let whole = text.whole.clone();
        let copy = Button::new(SharedString::from(format!("{id}-copy"))).icon(Octicon::Copy).ghost();
        let copy = copy.accessibility_label(format!("Copy: {title}"));
        let copy = copy.on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(whole.clone())));
        let head = hstack(8.).child(div().flex_1().child(small_note(title, cx)));
        if text.lines.is_empty() {
            return vstack(4.).child(head).child(small_note("Empty", cx));
        }
        let (lines, colors) = (text.lines.clone(), text.colors.clone());
        let widest = lines.iter().enumerate().max_by_key(|(_, line)| line.len()).map(|(i, _)| i);
        let rows = uniform_list(id, lines.len(), move |range: Range<usize>, _, _| {
            let row = |i: usize| {
                let marks = colors.get(i).into_iter().flatten().map(|(at, hue)| (at.clone(), (*hue).into()));
                let line = StyledText::new(lines[i].clone()).with_highlights(marks);
                div().h(px(LINE)).px(px(12.)).whitespace_nowrap().child(line)
            };
            range.map(row).collect::<Vec<_>>()
        });
        let rows = rows
            .with_width_from_item(widest)
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .h(px(LINE * text.lines.len().min(MOST) as f32));
        let boxed = ui::guards_horizontal_scroll(
            div()
                .id(SharedString::from(format!("{id}-box")))
                .py(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(color(p.border_muted)),
        );
        let boxed = boxed.bg(color(p.bg_muted)).font_family(font).text_size(px(12.)).line_height(px(LINE));
        vstack(4.).child(head.child(copy)).child(boxed.overflow_hidden().child(rows))
    }
}

impl Render for Opened {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let texts = match &self.texts {
            None => return small_note("Loading…", cx),
            Some(Err(why)) => return trouble(refused::sentence(&refused::why(why)), cx),
            Some(Ok(texts)) => texts,
        };
        let tabs = [("What was sent", false), ("The answer", true)].map(|(name, answer)| {
            let active = self.answer == answer;
            let tab = div().id(name).role(Role::Tab).aria_label(name).aria_selected(active);
            let tab = tab.px(px(12.)).py(px(4.)).rounded(px(6.)).cursor_pointer().child(name);
            let tab = match active {
                true => tab.bg(color(p.control_transparent_bg_selected)).font_weight(FontWeight::SEMIBOLD),
                false => tab.hover(|s| s.bg(color(p.control_transparent_bg_hover))),
            };
            tab.on_click(cx.listener(move |this, _, _, cx| {
                this.answer = answer;
                cx.notify();
            }))
        });
        let (head, body) = if self.answer { (&texts[2], &texts[3]) } else { (&texts[0], &texts[1]) };
        let ids = if self.answer { ["came-headers", "came-body"] } else { ["sent-headers", "sent-body"] };
        vstack(10.)
            .child(hstack(4.).flex_wrap().children(tabs))
            .child(self.shown(ids[0], "Headers", head, cx))
            .child(self.shown(ids[1], "Body", body, cx))
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use serde_json::json;

    use super::*;

    #[test]
    fn an_answer_can_be_text_or_json_in_text() {
        assert_eq!(body(&json!({ "payload": "ok" })), ("ok".into(), false));
        assert_eq!(body(&json!({ "payload": "{\"a\":1}" })), ("{\n  \"a\": 1\n}".into(), true));
        assert_eq!(body(&json!({ "payload": { "a": 1 } })), ("{\n  \"a\": 1\n}".into(), true));
        assert_eq!(body(&json!({ "payload": null })), (String::new(), false));
        assert_eq!(headers(&json!({ "headers": { "X-A": "b", "N": 1 } })).lines().count(), 2);
        assert_eq!(cut(&"ü".repeat(CUT + 5)).chars().count(), CUT + 1);
    }
}
