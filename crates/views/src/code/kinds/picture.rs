//! A picture with its size, zoom, and a background to see it on.

use std::{io::Cursor, path::Path, sync::Arc};

use gpui_kit::{prelude::*, *};
use image::{DynamicImage, GenericImageView, ImageFormat as Format, ImageReader, Limits};
use serde::Deserialize;
use ui::{ActiveLook, Button, ButtonVariants, Octicon, Palette, Scrollbar, color};

use super::notice;
use crate::{
    bits::{gutter, hstack, icon_button},
    hub,
};

/// Larger pictures are made smaller before they are drawn.
const MAX_SIDE: u32 = 4_000;
const SMALLEST: f32 = 0.1;
const LARGEST: f32 = 16.;
/// Room around the picture.
const ROOM: f32 = 24.;

/// Decoded with limits, so that a small file can't fill the memory with a huge picture.
pub fn decode(bytes: &[u8]) -> Option<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(12_000), Some(12_000));
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok()
}

/// A picture for GPUI. What it was made from is never decoded a second time.
pub fn encode(picture: DynamicImage) -> Option<Arc<Image>> {
    let mut png = Cursor::new(vec![]);
    DynamicImage::from(picture.into_rgba8()).write_to(&mut png, Format::Png).ok()?;
    Some(Arc::new(Image::from_bytes(ImageFormat::Png, png.into_inner())))
}

/// GPUI keeps what it has decoded until it is told otherwise.
pub fn forget(image: &Arc<Image>, cx: &mut App) {
    ImageSource::from(image.clone()).remove_asset(cx);
}

/// What a picture is made from.
pub enum From {
    /// GitHub's `contents`, which has the bytes of files up to 1 MB.
    Contents(String),
    Svg(Arc<String>),
    /// A whole file, of any kind that we or the system can read.
    File(Arc<Path>),
    Font(Arc<Path>),
    Model(Arc<[u8]>),
    ModelFile(Arc<Path>),
}

/// Letters and models are drawn in this gray, which can be seen on light and on dark.
const INK: u32 = 0x7d_8590;

fn drawn_font(bytes: &[u8]) -> Option<(DynamicImage, f32)> {
    let sheet = render::files::font::sheet(bytes, INK).ok()?;
    sync::draw_svg(sheet.svg.as_bytes()).and_then(|png| Some((decode(&png)?, 0.5)))
}

fn drawn_model(path: &str, bytes: &[u8]) -> Option<(DynamicImage, f32)> {
    use render::stl::Format;
    let format = if path.to_ascii_lowercase().ends_with(".obj") { Format::Obj } else { Format::Stl };
    let model = format.draw_bytes(bytes, INK).ok()?;
    let pixels = image::RgbaImage::from_raw(model.width, model.height, model.pixels)?;
    Some((pixels.into(), 0.5))
}

pub enum Shown {
    /// With the size that the file says.
    Here(Arc<Image>, f32, f32),
    /// Too large for `contents`, or a GIF that moves: the engine gets it from this address.
    There(String),
    Broken,
}

#[derive(Clone, Copy, PartialEq)]
enum Ground {
    Light,
    Dark,
    Checkered,
}

pub struct PictureView {
    account: u64,
    shown: Option<Shown>,
    /// `None` fits the picture into the page.
    zoom: Option<f32>,
    ground: Option<Ground>,
    scroll: ScrollHandle,
}

pub fn read(path: &str, from: From) -> Shown {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Contents {
        content: Option<String>,
        download_url: Option<String>,
    }
    let (picture, there) = match from {
        // Twice as large, so it stays sharp.
        From::Svg(text) => (sync::draw_svg(text.as_bytes()).and_then(|png| Some((decode(&png)?, 0.5))), None),
        From::File(file) => {
            let bytes = std::fs::read(file).unwrap_or_default();
            let ours = decode(&bytes);
            (ours.or_else(|| decode(&sync::native::system_picture(&bytes)?)).map(|p| (p, 1.)), None)
        }
        From::Font(file) => (std::fs::read(file).ok().and_then(|bytes| drawn_font(&bytes)), None),
        From::Model(bytes) => (drawn_model(path, &bytes), None),
        From::ModelFile(file) => (std::fs::read(file).ok().and_then(|bytes| drawn_model(path, &bytes)), None),
        From::Contents(text) => {
            let contents: Contents = serde_json::from_str(&text).unwrap_or_default();
            let bytes = contents.content.as_deref().and_then(render::files::decode).unwrap_or_default();
            let moves = Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("gif"));
            let there = contents.download_url.filter(|_| moves || bytes.is_empty());
            let picture = if there.is_some() {
                None
            } else {
                decode(&bytes).or_else(|| decode(&sync::native::system_picture(&bytes)?))
            };
            (picture.map(|p| (p, 1.)), there)
        }
    };
    if let Some(url) = there {
        return Shown::There(url);
    }
    let Some((mut picture, scale)) = picture else { return Shown::Broken };
    let (width, height) = picture.dimensions();
    if width.max(height) > MAX_SIDE {
        picture = picture.thumbnail(MAX_SIDE, MAX_SIDE);
    }
    let image = encode(picture);
    image.map_or(Shown::Broken, |image| Shown::Here(image, width as f32 * scale, height as f32 * scale))
}

/// The next step up or down, from wherever the picture is now.
fn step(zoom: f32, closer: bool) -> f32 {
    (if closer { zoom * 1.25 } else { zoom / 1.25 }).clamp(SMALLEST, LARGEST)
}

impl PictureView {
    pub fn new(account: u64, path: &str, from: From, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| {
            if let Some(Shown::Here(image, ..)) = &this.shown {
                forget(image, cx);
            }
        })
        .detach();
        let path = path.to_string();
        let work = cx.background_spawn(async move { read(&path, from) });
        cx.spawn(async move |this, cx| {
            let shown = work.await;
            let _ = this.update(cx, |this, cx| {
                this.shown = Some(shown);
                cx.notify();
            });
        })
        .detach();
        Self { account, shown: None, zoom: None, ground: None, scroll: ScrollHandle::new() }
    }

    fn bar(&self, size: Option<(f32, f32)>, now: f32, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = cx.palette();
        let ground = |id: &'static str, label: &'static str, ground: Ground| {
            let on = self.ground == Some(ground);
            Button::new(id).small().label(label).when(!on, |b| b.ghost()).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.ground = (this.ground != Some(ground)).then_some(ground);
                    cx.notify();
                },
            ))
        };
        let zoom = |id: &'static str, icon, label: &'static str, closer: bool, p: &Palette| {
            icon_button(id, icon, label, p).on_click(cx.listener(move |this, _, _, cx| {
                this.zoom = Some(step(now, closer));
                cx.notify();
            }))
        };
        hstack(4.)
            .flex_none()
            .h(px(48.))
            .px(gutter(window))
            .border_b_1()
            .border_color(color(p.border_default))
            .text_size(px(12.))
            .children(size.map(|(w, h)| {
                let size = format!("{} × {} pixels", w.round(), h.round());
                div().text_color(color(p.fg_muted)).child(size)
            }))
            .child(div().flex_1())
            .child(ground("ground-light", "Light", Ground::Light))
            .child(ground("ground-dark", "Dark", Ground::Dark))
            .child(ground("ground-checkered", "Checkered", Ground::Checkered))
            .when(size.is_some(), |d| {
                d.child(div().w(px(12.)))
                    .child(zoom("zoom-out", Octicon::Dash, "Zoom out", false, p))
                    .child(div().w(px(44.)).text_center().child(format!("{}%", (now * 100.).round())))
                    .child(zoom("zoom-in", Octicon::Plus, "Zoom in", true, p))
                    .child(Button::new("zoom-real").small().ghost().label("Actual size").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.zoom = Some(1.);
                            cx.notify();
                        },
                    )))
                    .child(Button::new("zoom-fit").small().ghost().label("Fit").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.zoom = None;
                            cx.notify();
                        },
                    )))
            })
    }
}

impl Render for PictureView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (source, size) = match &self.shown {
            None => return div().size_full(),
            Some(Shown::Broken) => return notice("This file can't be shown. It may be damaged.", cx),
            Some(Shown::Here(image, w, h)) => (img(image.clone()), Some((*w, *h))),
            Some(Shown::There(url)) => match hub(cx).read(cx).engine.image(self.account, url) {
                Some(picture) => (img(picture.file), picture.size),
                None => return notice("Loading the picture…", cx),
            },
        };
        let room = self.scroll.bounds().size;
        let fit = size.map_or(1., |(w, h)| {
            let (width, height) = (f32::from(room.width) - 2. * ROOM, f32::from(room.height) - 2. * ROOM);
            // Before the first frame nothing is known about the room.
            if width > 0. && height > 0. { (width / w).min(height / h).min(1.) } else { 1. }
        });
        let now = self.zoom.unwrap_or(fit);
        let picture = div()
            .flex_none()
            .m_auto()
            .map(|d| match self.ground {
                None => d,
                Some(Ground::Light) => d.bg(white()),
                Some(Ground::Dark) => d.bg(color(0x0d1117ff)),
                Some(Ground::Checkered) => d.bg(white()),
            })
            .child(
                div().when(self.ground == Some(Ground::Checkered), |d| d.bg(checkerboard(color(0xd0d7deff), 8.))).map(
                    |d| match size {
                        Some((w, h)) => {
                            d.w(px(w * now)).h(px(h * now)).child(source.size_full().object_fit(ObjectFit::Fill))
                        }
                        None => d.child(source.max_w(px(800.)).max_h(px(600.)).object_fit(ObjectFit::Contain)),
                    },
                ),
            );
        let bar = self.bar(size, now, window, cx);
        // The room is only known once it was drawn.
        if room.width == px(0.) {
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |_, cx| cx.notify());
            });
        }
        div().size_full().flex().flex_col().child(bar).child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(ui::guards_horizontal_scroll(
                    div()
                        .id("picture-scroll")
                        .size_full()
                        .flex()
                        .overflow_scroll()
                        .track_scroll(&self.scroll)
                        .p(px(ROOM))
                        .child(picture),
                ))
                .child(Scrollbar::vertical(&self.scroll))
                .child(Scrollbar::horizontal(&self.scroll)),
        )
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn zoom_goes_in_steps_with_ends() {
        assert_eq!(step(1., true), 1.25);
        assert_eq!(step(1.25, false), 1.);
        assert_eq!((step(15., true), step(0.1, false)), (LARGEST, SMALLEST));
    }

    #[test]
    fn broken_and_huge_pictures_are_refused() {
        let mut out = Cursor::new(vec![]);
        DynamicImage::new_rgb8(30, 20).write_to(&mut out, Format::Png).unwrap();
        let whole = out.into_inner();
        assert!(decode(&whole).is_some());
        for end in 0..whole.len() {
            decode(&whole[..end]);
        }
        let mut huge = whole.clone();
        huge[16..24].copy_from_slice(&[0, 1, 0, 0, 0, 1, 0, 0]);
        assert!(decode(&huge).is_none());
        assert!(matches!(read("a.png", From::Contents("{}".into())), Shown::Broken));
        assert!(matches!(read("a.svg", From::Svg(Arc::new("<svg".into()))), Shown::Broken));
    }

    #[test]
    fn large_and_moving_pictures_come_from_their_address() {
        let contents = |content: &str| {
            let url = "https://raw.githubusercontent.com/a/b/main/c";
            From::Contents(serde_json::json!({ "content": content, "download_url": url }).to_string())
        };
        assert!(matches!(read("a.png", contents("")), Shown::There(_)));
        assert!(matches!(read("a.GIF", contents("aGV5")), Shown::There(_)));
        assert!(matches!(read("a.png", contents("aGV5")), Shown::Broken));
    }
}
