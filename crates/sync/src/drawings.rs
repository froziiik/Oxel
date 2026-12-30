//! Formulas and diagrams as pictures, drawn on this computer and away from the main thread.

use std::{
    collections::{HashMap, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    thread,
    time::Duration,
};

use store::Change;

use crate::{
    Engine, Inner,
    images::{font_resolver, fonts, save},
};

/// The longest one drawing may take.
const LIMIT: Duration = Duration::from_secs(1);
/// The longest that the beginning of a video may take to load.
const LOADING: Duration = Duration::from_secs(20);
/// A deep formula needs more stack than a thread has by itself.
const STACK: usize = 32 << 20;
/// Pixels per point, for Retina displays.
const SCALE: f32 = 2.;
/// The most pixels along one side, and altogether.
const MAX_SIDE: f32 = 8000.;
const MAX_PIXELS: f32 = 20e6;

/// Something to draw, and how it should look.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Sketch {
    Math {
        tex: String,
        /// On a line of its own.
        display: bool,
        /// The font size in tenths of a point.
        size: u32,
        /// Color of the text, such as `0x1f2328`.
        color: u32,
    },
    Mermaid {
        source: String,
        dark: bool,
    },
    Map {
        source: String,
        colors: render::map::Colors,
    },
    /// Geometry only, with no external materials.
    Model {
        format: render::stl::Format,
        source: String,
        color: u32,
    },
    /// The first picture of a video.
    Video {
        url: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Drawing {
    /// [`Change::Image`] tells when to ask again.
    Working,
    Ready {
        file: Arc<std::path::Path>,
        /// In points.
        width: f32,
        height: f32,
        /// How much of a formula's height is below the line that letters stand on.
        below: f32,
    },
    /// Why there is no picture, as the rest of a sentence.
    Failed(String),
}

const MAX_KNOWN_DRAWINGS: usize = 1_000;
const MAX_VIDEO_WORKERS: usize = 4;

#[derive(Default)]
struct State {
    known: HashMap<u64, Drawing>,
    /// The newest is drawn first: the user looks at it.
    queue: VecDeque<(u64, Sketch)>,
    working: bool,
    videos: VecDeque<(u64, Sketch)>,
    video_workers: usize,
}

#[derive(Default)]
pub(crate) struct Drawings(Mutex<State>);

impl Drawings {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Engine {
    /// The picture of a formula or diagram. Starts drawing it if nobody has yet.
    pub fn drawing(&self, sketch: &Sketch) -> Drawing {
        let mut hasher = DefaultHasher::new();
        sketch.hash(&mut hasher);
        let key = hasher.finish();
        let mut state = self.inner.drawings.state();
        if let Some(known) = state.known.get(&key) {
            return known.clone();
        }
        if let Sketch::Video { url } = sketch
            && !self.inner.may_load(url)
            && !self.inner.is_whole(url)
        {
            let failed = Drawing::Failed("it isn't on GitHub".into());
            state.known.insert(key, failed.clone());
            return failed;
        }
        if state.known.len() > MAX_KNOWN_DRAWINGS {
            state.known.retain(|_, d| matches!(d, Drawing::Working));
        }
        state.known.insert(key, Drawing::Working);
        if matches!(sketch, Sketch::Video { .. }) {
            // Loading takes long, and the drawings below shouldn't wait for it; cap concurrency.
            state.videos.push_back((key, sketch.clone()));
            if state.video_workers < MAX_VIDEO_WORKERS {
                state.video_workers += 1;
                drop(state);
                self.spawn(|inner| inner.draw_videos());
            }
            return Drawing::Working;
        }
        state.queue.push_back((key, sketch.clone()));
        if !std::mem::replace(&mut state.working, true) {
            drop(state);
            self.spawn(|inner| inner.draw_all());
        }
        Drawing::Working
    }
}

impl Inner {
    fn drawing_dir(&self) -> PathBuf {
        self.config.home.join("images").join("drawings")
    }

    /// Pictures from the last time would pile up. Drawing them again takes a moment.
    pub(crate) fn forget_drawings(&self) {
        self.drawings.state().known.clear();
        let _ = std::fs::remove_dir_all(self.drawing_dir());
    }

    fn draw_videos(self: &Arc<Self>) {
        loop {
            let next = {
                let mut state = self.drawings.state();
                if self.state().stop {
                    state.video_workers = state.video_workers.saturating_sub(1);
                    return;
                }
                match state.videos.pop_back() {
                    Some(item) => Some(item),
                    None => {
                        state.video_workers = state.video_workers.saturating_sub(1);
                        return;
                    }
                }
            };
            if let Some((key, sketch)) = next {
                self.draw_one(key, sketch, LOADING);
            }
        }
    }

    fn draw_all(self: &Arc<Self>) {
        loop {
            let next = {
                let mut state = self.drawings.state();
                let next = state.queue.pop_back();
                state.working = next.is_some() && !self.state().stop;
                next.filter(|_| state.working)
            };
            let Some((key, sketch)) = next else { return };
            self.draw_one(key, sketch, LIMIT);
        }
    }

    fn draw_one(&self, key: u64, sketch: Sketch, limit: Duration) {
        let file = self.drawing_dir().join(format!("{key:016x}.png"));
        let drawing = match draw_in_time(sketch, limit) {
            Ok(done) => match save(&file, &done.png) {
                Ok(()) => {
                    Drawing::Ready { file: file.into(), width: done.width, height: done.height, below: done.below }
                }
                Err(e) => Drawing::Failed(format!("the picture could not be saved: {e}")),
            },
            Err(why) => Drawing::Failed(why),
        };
        self.drawings.state().known.insert(key, drawing);
        self.store.announce(Change::Image(format!("drawing:{key:016x}")));
    }
}

struct Done {
    png: Vec<u8>,
    width: f32,
    height: f32,
    below: f32,
}

/// A drawing that takes too long is given up. A mistake in a library must not take Oxel with it.
fn draw_in_time(sketch: Sketch, limit: Duration) -> Result<Done, String> {
    let (send, receive) = mpsc::channel();
    // Reading the fonts happens once, and doesn't count.
    fonts();
    let large_stack = matches!(sketch, Sketch::Math { .. });
    let run = move || {
        let done = catch_unwind(AssertUnwindSafe(|| report::crash::caught(|| draw(&sketch, limit))));
        let _ = send.send(done.unwrap_or_else(|_| Err("Oxel made a mistake while drawing it".into())));
    };
    let mut builder = thread::Builder::new().name("drawing".into());
    if large_stack {
        builder = builder.stack_size(STACK);
    }
    let started = builder.spawn(run);
    started.map_err(|e| e.to_string())?;
    receive.recv_timeout(limit * 2).unwrap_or_else(|_| Err("it takes too long".into()))
}

fn draw(sketch: &Sketch, limit: Duration) -> Result<Done, String> {
    match sketch {
        Sketch::Math { tex, display, size, color } => {
            let formula = render::math::draw(tex, *display, *size as f32 / 10., *color)?;
            pixels(&formula.svg, formula.below)
        }
        Sketch::Map { source, colors } => pixels(&render::map::draw(source, *colors)?, 0.),
        Sketch::Model { format, source, color } => {
            let model = format.draw(source, *color)?;
            let size = resvg::tiny_skia::IntSize::from_wh(model.width, model.height).ok_or("it is empty")?;
            let picture = resvg::tiny_skia::Pixmap::from_vec(model.pixels, size).ok_or("it is empty")?;
            let png = picture.encode_png().map_err(|e| e.to_string())?;
            Ok(Done { png, width: size.width() as f32 / SCALE, height: size.height() as f32 / SCALE, below: 0. })
        }
        Sketch::Video { url } => {
            let (png, width, height) = crate::video::first_frame(url)?;
            Ok(Done { png, width: width / SCALE, height: height / SCALE, below: 0. })
        }
        Sketch::Mermaid { source, dark } => pixels(&render::mermaid::draw(source, *dark, limit)?, 0.),
    }
}

fn pixels(svg: &str, below: f32) -> Result<Done, String> {
    use resvg::{tiny_skia, usvg};
    let options = usvg::Options {
        fontdb: fonts(),
        font_family: "Arial".into(),
        font_resolver: font_resolver(),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(svg, &options).map_err(|e| e.to_string())?;
    let (width, height) = (tree.size().width(), tree.size().height());
    let scale = SCALE.min(MAX_SIDE / width.max(height)).min((MAX_PIXELS / (width * height)).sqrt());
    if scale < SCALE / 8. {
        return Err("it is too large".into());
    }
    let side = |points: f32| ((points * scale).ceil() as u32).max(1);
    let mut pixels = tiny_skia::Pixmap::new(side(width), side(height)).ok_or("it is too large")?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixels.as_mut());
    let png = pixels.encode_png().map_err(|e| e.to_string())?;
    Ok(Done { png, width, height, below })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn math(tex: &str) -> Sketch {
        Sketch::Math { tex: tex.into(), display: true, size: 170, color: 0x1f_2328 }
    }

    #[test]
    fn formulas_and_diagrams_become_pictures() {
        let diagram = Sketch::Mermaid { source: "flowchart LR\n  A[Fuel] --> B[Launch]".into(), dark: true };
        for sketch in [math("$$\\frac{a}{b}$$"), diagram] {
            let done = draw_in_time(sketch, Duration::from_secs(20)).unwrap();
            assert!(done.png.starts_with(b"\x89PNG"));
            assert!(done.width > 5. && done.height > 20. && done.below < done.height);
        }
    }

    /// Without this, formulas would dance above and below the words around them.
    #[test]
    fn letters_stand_on_the_line() {
        for tex in ["x", "t = \\frac{m_0 - m_1}{\\dot m}", "\\hspace{0pt}x_{\\frac{a}{b}}"] {
            let sketch = Sketch::Math { tex: tex.into(), display: false, size: 170, color: 0 };
            let done = draw_in_time(sketch, Duration::from_secs(20)).unwrap();
            let picture = resvg::tiny_skia::Pixmap::decode_png(&done.png).unwrap();
            // The first letter's lowest pixel.
            let filled = |x: u32, y: u32| picture.pixel(x, y).is_some_and(|p| p.alpha() > 100);
            let empty = |x: &u32| (0..picture.height()).all(|y| !filled(*x, y));
            let columns: Vec<u32> = (0..picture.width()).skip_while(empty).take_while(|x| !empty(x)).collect();
            let lowest = (0..picture.height()).rev().find(|y| columns.iter().any(|x| filled(*x, *y))).unwrap();
            let line = done.height - done.below;
            assert!((lowest as f32 / 2. - line).abs() < 1.5, "{tex}: {} against {line} of {}", lowest / 2, done.height);
        }
    }

    #[test]
    fn what_fails_says_why_and_harms_nothing() {
        let deep = "\\frac{".repeat(9000);
        for tex in ["\\undefinedcommand{x}", &deep] {
            assert!(draw_in_time(math(tex), Duration::from_secs(20)).is_err());
        }
        let bad = Sketch::Mermaid { source: "this is no diagram".into(), dark: false };
        assert!(draw_in_time(bad, Duration::from_secs(20)).is_err());
        assert!(pixels("<svg xmlns='http://www.w3.org/2000/svg' width='900000' height='900000'/>", 0.).is_err());
    }
}
