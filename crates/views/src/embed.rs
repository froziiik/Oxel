//! Formulas and diagrams in text, and the large view of a diagram.

use std::{
    cell::RefCell,
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
};

use gpui_kit::{prelude::*, *};
use sync::{Drawing, Picture, Sketch};
use ui::{ActiveLook, Button, Octicon, WindowExt, color, octicon, video::Video};

use crate::{
    bits::{hstack, vstack},
    hub,
};

/// GitHub's formulas are a little larger than the text around them, because their letters are small.
const MATH_SIZE: f32 = 1.21;

/// A formula with letters that fit to text of `size`.
pub fn formula(tex: &str, display: bool, size: f32, hex: u32, cx: &App) -> Drawing {
    let size = (size * MATH_SIZE * 10.).round() as u32;
    let sketch = Sketch::Math { tex: tex.into(), display, size, color: rgb_of(hex) };
    hub(cx).read(cx).engine.drawing(&sketch)
}

pub fn diagram(source: &str, cx: &App) -> Drawing {
    let dark = cx.palette().dark;
    hub(cx).read(cx).engine.drawing(&Sketch::Mermaid { source: source.into(), dark })
}

/// A map in the colors of the theme.
pub fn map(source: &str, cx: &App) -> Drawing {
    let p = cx.palette();
    let colors = render::map::Colors { background: rgb_of(p.bg_muted), line: rgb_of(p.fg_accent) };
    hub(cx).read(cx).engine.drawing(&Sketch::Map { source: source.into(), colors })
}

pub fn model(format: render::stl::Format, source: &str, cx: &App) -> Drawing {
    let color = rgb_of(cx.palette().fg_muted);
    hub(cx).read(cx).engine.drawing(&Sketch::Model { format, source: source.into(), color })
}

/// Width, depth and height of a 3D model. STL has no unit.
pub fn size_of_model(format: render::stl::Format, source: &str) -> Option<SharedString> {
    thread_local! {
        // Rows are drawn often, and the source is long.
        static KNOWN: RefCell<HashMap<u64, Option<SharedString>>> = RefCell::default();
    }
    let key = {
        let mut hasher = DefaultHasher::new();
        format.hash(&mut hasher);
        source.hash(&mut hasher);
        hasher.finish()
    };
    KNOWN.with_borrow_mut(|known| {
        if known.len() > 100 {
            known.clear();
        }
        let size = || {
            let [width, depth, height] = format.size(source).ok()?;
            let short = |n: f32| ((f64::from(n) * 100.).round() / 100.).to_string();
            Some(format!("{} × {} × {}", short(width), short(depth), short(height)).into())
        };
        known.entry(key).or_insert_with(size).clone()
    })
}

/// The first picture of a video.
pub fn still(url: &str, cx: &App) -> Drawing {
    hub(cx).read(cx).engine.drawing(&Sketch::Video { url: url.into() })
}

/// Lies over a video's first picture.
pub fn play_button() -> Div {
    div().absolute().inset_0().flex().items_center().justify_center().child(
        div()
            .size(px(64.))
            .rounded_full()
            .bg(black().opacity(0.6))
            .flex()
            .items_center()
            .justify_center()
            .child(octicon(Octicon::Play, 0xffff_ffff).size(px(28.))),
    )
}

/// Plays a video over the page. `shape` is its width and height.
pub fn open_video(url: String, shape: (f32, f32), window: &mut Window, cx: &mut App) {
    let Some(video) = Video::play(&url, window) else { return crate::leave(&url, crate::Gap::FileType, cx) };
    let shape = if shape.0 > 0. && shape.1 > 0. { shape } else { (640., 360.) };
    let size = window.viewport_size();
    let room = ((f32::from(size.width) - 128.).max(160.), (f32::from(size.height) - 200.).max(120.));
    let zoom = (room.0 / shape.0).min(room.1 / shape.1);
    let (width, height) = (shape.0 * zoom, shape.1 * zoom);
    let view = cx.new(|_| Movie { video: Rc::new(video), size: (width, height) });
    window.open_dialog(cx, move |dialog, _, _| dialog.title("Video").w(px(width + 48.)).child(view.clone()));
}

/// The player is gone as soon as the dialog is.
struct Movie {
    video: Rc<Video>,
    size: (f32, f32),
}

impl Render for Movie {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let video = self.video.clone();
        canvas(move |bounds, _, _| video.place(bounds), |_, _, _, _| {}).w(px(self.size.0)).h(px(self.size.1))
    }
}

/// A formula between words. Its line meets the one that the letters of the text stand on.
pub fn between_words(drawing: &Drawing, tex: &str, text_size: f32) -> Option<AnyElement> {
    let Drawing::Ready { file, width, height, below } = drawing else { return None };
    // The middle of a line of text is about a third of the letters' size above that line.
    let middle = text_size * 0.35;
    let (up, down) = (height - below - middle, below + middle);
    let half = up.max(down);
    Some(
        div()
            .id(SharedString::from(tex.to_string()))
            .flex_none()
            .max_w_full()
            .pt(px(half - up))
            .pb(px(half - down))
            .role(Role::Image)
            .aria_label(tex.to_string())
            .child(img(file.clone()).w(px(*width)).h(px(*height)).max_w_full().object_fit(ObjectFit::Contain))
            .into_any_element(),
    )
}

/// Holds the place while a picture is drawn, so the page moves little.
pub fn working(source: &str, cx: &App) -> AnyElement {
    let lines = source.lines().count().clamp(2, 12);
    let p = cx.palette();
    div().w_full().h(px(lines as f32 * 24.)).rounded(px(6.)).bg(color(p.bg_muted)).into_any_element()
}

/// What the large view shows.
#[derive(Clone)]
pub enum Shown {
    Diagram(String),
    Map(String),
    Image { account: u64, url: String },
}

impl Shown {
    fn drawing(&self, cx: &App) -> Drawing {
        match self {
            Self::Diagram(source) => diagram(source, cx),
            Self::Map(source) => map(source, cx),
            Self::Image { account, url } => match hub(cx).read(cx).engine.image(*account, url) {
                Some(Picture { file, size }) => match size.or_else(|| sync::image_size(&file)) {
                    Some((width, height)) => Drawing::Ready { file, width, height, below: 0. },
                    None => Drawing::Failed("its size is unknown".into()),
                },
                None => Drawing::Working,
            },
        }
    }
}

pub fn open_large(shown: Shown, window: &mut Window, cx: &mut App) {
    let title = match shown {
        Shown::Diagram(_) => "Diagram",
        Shown::Map(_) => "Map",
        Shown::Image { .. } => "Image",
    };
    let size = window.viewport_size();
    let (width, height) = (f32::from(size.width) - 80., f32::from(size.height) - 200.);
    let view = cx.new(|cx| {
        cx.subscribe(&hub(cx).clone(), |_, _, change: &store::Change, cx| {
            if matches!(change, store::Change::Image(_)) {
                cx.notify();
            }
        })
        .detach();
        Large { shown, zoom: None, room: (width - 48., height) }
    });
    window.open_dialog(cx, move |dialog, _, _| dialog.title(title).w(px(width)).child(view.clone()));
}

struct Large {
    shown: Shown,
    /// `None` fits it into the room.
    zoom: Option<f32>,
    room: (f32, f32),
}

/// How large a picture shows so that all of it can be seen, at most at twice its size.
fn fitting((width, height): (f32, f32), room: (f32, f32)) -> f32 {
    if width <= 0. || height <= 0. || room.0 <= 0. || room.1 <= 0. {
        return 1.;
    }
    (room.0 / width).min(room.1 / height).min(2.)
}

impl Large {
    fn buttons(&self, cx: &App) -> Vec<Button> {
        let button = |id: &'static str, label: &'static str| Button::new(id).small().label(label);
        match &self.shown {
            Shown::Diagram(source) | Shown::Map(source) => {
                let source = source.clone();
                vec![button("copy", "Copy source").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(source.clone()));
                })]
            }
            Shown::Image { url, .. } => {
                let Drawing::Ready { file, .. } = self.shown.drawing(cx) else { return vec![] };
                let (saved, name) = (file.clone(), sync::image_name(url, &file));
                vec![
                    button("copy", "Copy image").on_click(move |_, _, cx| {
                        if let Some((format, bytes)) = sync::image_bytes(&file) {
                            let format = match format {
                                "png" => ImageFormat::Png,
                                "jpg" => ImageFormat::Jpeg,
                                "gif" => ImageFormat::Gif,
                                _ => ImageFormat::Webp,
                            };
                            cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(format, bytes)));
                        }
                    }),
                    button("save", "Save as…").on_click(move |_, _, cx| {
                        let downloads = sync::downloads();
                        let (chosen, saved) = (cx.prompt_for_new_path(&downloads, Some(&name)), saved.clone());
                        cx.spawn(async move |_| {
                            if let Ok(Ok(Some(to))) = chosen.await {
                                let _ = std::fs::copy(&saved, to);
                            }
                        })
                        .detach();
                    }),
                ]
            }
        }
    }
}

impl Render for Large {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let (picture, zoom) = match self.shown.drawing(cx) {
            Drawing::Ready { file, width, height, .. } => {
                let zoom = self.zoom.unwrap_or_else(|| fitting((width, height), self.room));
                (img(file).flex_none().w(px(width * zoom)).h(px(height * zoom)).into_any_element(), zoom)
            }
            Drawing::Working => (div().child("Drawing…").into_any_element(), 1.),
            Drawing::Failed(why) => (div().child(format!("Oxel can't draw this: {why}.")).into_any_element(), 1.),
        };
        let step = |by: f32| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.zoom = Some((zoom * by).clamp(0.1, 8.));
                cx.notify();
            })
        };
        let bar = hstack(8.)
            .child(Button::new("smaller").small().label("−").tooltip("Zoom out").on_click(step(0.8)))
            .child(div().w(px(48.)).text_center().child(format!("{:.0}%", zoom * 100.)))
            .child(Button::new("larger").small().label("+").tooltip("Zoom in").on_click(step(1.25)))
            .child(Button::new("fit").small().label("Fit").on_click(cx.listener(|this, _, _, cx| {
                this.zoom = None;
                cx.notify();
            })))
            .child(div().flex_1())
            .children(self.buttons(cx));
        vstack(12.).child(bar).child(ui::guards_horizontal_scroll(
            div()
                .id("large")
                .w_full()
                .h(px(self.room.1))
                .rounded(px(6.))
                .bg(color(p.bg_default))
                .overflow_scroll()
                .child(div().flex().min_w_full().min_h_full().items_center().justify_center().child(picture)),
        ))
    }
}

fn rgb_of(hex: u32) -> u32 {
    // Colors of the palette carry their opacity in the last byte.
    hex >> 8
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn a_large_diagram_fits_and_a_small_one_is_not_blown_up() {
        assert_eq!(fitting((2000., 500.), (1000., 600.)), 0.5);
        assert_eq!(fitting((500., 1200.), (1000., 600.)), 0.5);
        assert_eq!(fitting((50., 50.), (1000., 600.)), 2.);
    }
}
