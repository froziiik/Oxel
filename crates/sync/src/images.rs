//! Avatars and pictures, kept as files. Links to private images expire, files don't.

use std::{
    collections::{HashMap, VecDeque},
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use store::Change;

use crate::{Engine, Inner, attachments::SCHEME};

const MAX_BYTES: u64 = 20 << 20;
/// Drawings are kept as pixels, at twice their size for Retina displays.
const SCALE: f32 = 2.;
/// The most pixels along one side of a drawing.
const MAX_SIDE: f32 = 4000.;
const MIN_REFRESH: Duration = Duration::from_secs(60);
const DEFAULT_CAMO_REFRESH: Duration = Duration::from_secs(300);
const MAX_CAMO_REFRESH: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_VALIDATOR_LEN: usize = 256;

/// An image on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub file: Arc<Path>,
    /// How large to show it, if that isn't one point per pixel.
    pub size: Option<(f32, f32)>,
}

#[derive(Default)]
pub(crate) struct Images {
    /// `None` while downloading, or when it failed.
    known: HashMap<(u64, String), Option<Picture>>,
    refresh: HashMap<(u64, String), Refresh>,
    validators: HashMap<(u64, String), Validator>,
    queue: VecDeque<(u64, String)>,
}

#[derive(Default, Clone)]
struct Validator {
    etag: Option<String>,
    last_modified: Option<String>,
}

#[derive(Default)]
struct ResponseMeta {
    max_age: Option<Duration>,
    etag: Option<String>,
    last_modified: Option<String>,
}

enum Fetched {
    Body { bytes: Vec<u8>, meta: ResponseMeta },
    NotModified(ResponseMeta),
    Failed,
}

enum Outcome {
    Updated(Picture),
    Unchanged(Option<Picture>),
    Failed,
}

struct Refresh {
    at: Instant,
    // Retry a failed request once without a redraw. Badges and further failures
    // wait for a visible view to ask again, even if the tab has since closed.
    automatic: bool,
}

const MAX_KNOWN_IMAGES: usize = 2_000;

impl Engine {
    /// The file with this image. Starts a download and returns `None` if there isn't one
    /// yet. [`Change::Image`] tells when to ask again.
    pub fn image(&self, account: u64, url: &str) -> Option<Picture> {
        if url.starts_with(SCHEME) {
            return self.inner.attached_file(url).and_then(|file| Picture::not_sent(&file));
        }
        if !self.inner.may_load(url) {
            return None;
        }
        let id = (account, url.to_string());
        {
            let mut state = self.inner.state();
            if let Some(known) = state.images.known.get(&id) {
                let picture = known.clone();
                if state.images.refresh.get(&id).is_some_and(|refresh| Instant::now() >= refresh.at) {
                    state.images.refresh.remove(&id);
                    state.images.queue.push_back(id);
                    drop(state);
                    self.inner.wake.notify_all();
                }
                return picture;
            }
        }
        // Check disk outside the global state lock to avoid blocking UI/worker threads.
        let file = self.inner.image_file(account, url);
        let disk_picture = Picture::saved(&file);
        let is_camo = self.inner.is_camo(url);
        let disk_age = if is_camo {
            disk_picture.as_ref().and_then(|p| p.file.metadata().ok()?.modified().ok()?.elapsed().ok())
        } else {
            None
        };
        let mut state = self.inner.state();
        if let Some(known) = state.images.known.get(&id) {
            return known.clone();
        }
        if state.images.known.len() > MAX_KNOWN_IMAGES {
            state.images.known.clear();
            state.images.refresh.clear();
            state.images.validators.clear();
        }
        if let Some(picture) = disk_picture {
            state.images.known.insert(id.clone(), Some(picture.clone()));
            if matches!(repository_image(url), Some(RepositoryImage::Badge(_))) {
                state.images.queue.push_back(id);
                drop(state);
                self.inner.wake.notify_all();
            } else if is_camo {
                match disk_age.and_then(|age| MIN_REFRESH.checked_sub(age)) {
                    Some(wait) if !wait.is_zero() => {
                        state.images.refresh.insert(id, Refresh { at: Instant::now() + wait, automatic: false });
                    }
                    _ => {
                        state.images.queue.push_back(id);
                        drop(state);
                        self.inner.wake.notify_all();
                    }
                }
            }
            return Some(picture);
        }
        if self.inner.may_load(url) {
            state.images.known.insert(id.clone(), None);
            state.images.queue.push_back(id);
            drop(state);
            self.inner.wake.notify_all();
        }
        None
    }

    /// Cached file path currently known for `(account, url)`, without triggering a download.
    pub fn known_image(&self, account: u64, url: &str) -> Option<Arc<Path>> {
        if url.is_empty() {
            return None;
        }
        let state = self.inner.state();
        state.images.known.get(&(account, url.to_string()))?.as_ref().map(|p| p.file.clone())
    }

    /// Marks cached dynamic images (badges and proxied README images) due for revalidation
    /// the next time a visible view renders them.
    pub fn refresh_images(&self, account: u64) {
        let now = Instant::now();
        let mut state = self.inner.state();
        for ((acc, _), refresh) in &mut state.images.refresh {
            if *acc == account && !refresh.automatic {
                refresh.at = now;
            }
        }
    }
}

/// GitHub serves every image in a comment through its own proxy, so other hosts have no
/// business seeing who reads what.
fn is_github(url: &str) -> bool {
    let host = url.strip_prefix("https://").and_then(|u| u.split(['/', '?', '#']).next()).unwrap_or_default();
    ["githubusercontent.com", "github.com", "githubassets.com"]
        .iter()
        .any(|h| host == *h || host.strip_suffix(h).is_some_and(|sub| sub.ends_with('.')))
}

fn is_camo(url: &str) -> bool {
    url.strip_prefix("https://").and_then(|u| u.split(['/', '?', '#']).next()) == Some("camo.githubusercontent.com")
}

fn parse_cache_control(header: &str) -> Option<Duration> {
    let mut max_age = None;
    let mut s_maxage = None;
    for part in header.split(',') {
        let part = part.trim();
        if part.eq_ignore_ascii_case("no-cache") || part.eq_ignore_ascii_case("no-store") {
            return Some(Duration::ZERO);
        }
        if let Some((key, value)) = part.split_once('=') {
            let key = key.trim();
            let value = value.trim().trim_matches('"');
            if key.eq_ignore_ascii_case("max-age") {
                if let Ok(secs) = value.parse::<u64>() {
                    max_age = Some(Duration::from_secs(secs));
                }
            } else if key.eq_ignore_ascii_case("s-maxage")
                && let Ok(secs) = value.parse::<u64>()
            {
                s_maxage = Some(Duration::from_secs(secs));
            }
        }
    }
    max_age.or(s_maxage)
}

fn camo_refresh(max_age: Option<Duration>) -> Duration {
    max_age.unwrap_or(DEFAULT_CAMO_REFRESH).clamp(MIN_REFRESH, MAX_CAMO_REFRESH)
}

mod repository;
use repository::{RepositoryImage, repository_image};

impl Picture {
    /// A file that waits for being sent.
    fn not_sent(file: &Path) -> Option<Self> {
        if file.extension().is_none_or(|e| e != "svg") {
            return Self::saved(file);
        }
        let drawing = drawn(file);
        if !drawing.exists() {
            let bytes = std::fs::read(file).ok()?;
            save(&drawing, &draw(&bytes)?).ok()?;
        }
        Self::pixels(drawing)
    }

    /// A drawing, which was saved at twice its size.
    fn pixels(file: PathBuf) -> Option<Self> {
        let mut head = [0; 24];
        std::fs::File::open(&file).ok()?.read_exact(&mut head).ok()?;
        let side = |at: usize| u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]) as f32 / SCALE;
        Some(Self { file: file.into(), size: Some((side(16), side(20))) })
    }

    fn saved(file: &Path) -> Option<Self> {
        if file.exists() {
            return Some(Self { file: file.into(), size: None });
        }
        Self::pixels(drawn(file))
    }
}

/// Where the pixels of a drawing go.
fn drawn(file: &Path) -> PathBuf {
    file.with_extension("svg2.png")
}

fn is_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(4096)];
    head.windows(4).any(|w| w == b"<svg")
}

/// The few fonts that drawings get.
pub(crate) fn fonts() -> Arc<resvg::usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
    let fonts = FONTS.get_or_init(|| {
        let mut fonts = resvg::usvg::fontdb::Database::new();
        if cfg!(target_os = "macos") {
            // What badges and GitHub stats cards ask for, plus generic serif/monospace fallbacks.
            for name in [
                "Verdana",
                "Verdana Bold",
                "Verdana Italic",
                "Verdana Bold Italic",
                "Arial",
                "Arial Bold",
                "Arial Italic",
                "Arial Bold Italic",
                "Arial Unicode",
                "Times New Roman",
                "Times New Roman Bold",
                "Times New Roman Italic",
                "Times New Roman Bold Italic",
                "Courier New",
                "Courier New Bold",
                "Courier New Italic",
                "Courier New Bold Italic",
            ] {
                let _ = fonts.load_font_file(format!("/System/Library/Fonts/Supplemental/{name}.ttf"));
            }
            let _ = fonts.load_font_file("/System/Library/Fonts/HelveticaNeue.ttc");
            fonts.set_sans_serif_family("Arial");
            fonts.set_serif_family("Times New Roman");
            fonts.set_monospace_family("Courier New");
            fonts.set_cursive_family("Arial");
            fonts.set_fantasy_family("Arial");
        } else {
            fonts.load_system_fonts();
        }
        fonts.into()
    });
    fonts.clone()
}

/// Resolves case-insensitive generic font names (like `Sans-Serif`) and system UI aliases,
/// falling back to the loaded sans-serif/serif/monospace families so `<text>` never vanishes.
pub(crate) fn font_resolver() -> resvg::usvg::FontResolver<'static> {
    use resvg::usvg::{FontFamily, FontResolver, FontStretch, FontStyle, fontdb};
    FontResolver {
        select_font: Box::new(|font, db| {
            let mut families = Vec::with_capacity(font.families().len() + 4);
            for family in font.families() {
                match family {
                    FontFamily::Serif => families.push(fontdb::Family::Serif),
                    FontFamily::SansSerif => families.push(fontdb::Family::SansSerif),
                    FontFamily::Cursive => families.push(fontdb::Family::Cursive),
                    FontFamily::Fantasy => families.push(fontdb::Family::Fantasy),
                    FontFamily::Monospace => families.push(fontdb::Family::Monospace),
                    FontFamily::Named(name) => {
                        families.push(fontdb::Family::Name(name));
                        match name.trim().to_ascii_lowercase().as_str() {
                            "sans-serif" | "system-ui" | "-apple-system" | "blinkmacsystemfont" | "ui-sans-serif" => {
                                families.push(fontdb::Family::SansSerif);
                            }
                            "serif" | "ui-serif" => families.push(fontdb::Family::Serif),
                            "monospace" | "ui-monospace" | "sfmono-regular" | "sf mono" | "fira code"
                            | "jetbrains mono" | "consolas" | "menlo" | "monaco" | "dejavu sans mono"
                            | "liberation mono" | "courier" => families.push(fontdb::Family::Monospace),
                            "cursive" => families.push(fontdb::Family::Cursive),
                            "fantasy" => families.push(fontdb::Family::Fantasy),
                            _ => {}
                        }
                    }
                }
            }
            families.push(fontdb::Family::SansSerif);
            families.push(fontdb::Family::Serif);
            families.push(fontdb::Family::Monospace);

            let stretch = match font.stretch() {
                FontStretch::UltraCondensed => fontdb::Stretch::UltraCondensed,
                FontStretch::ExtraCondensed => fontdb::Stretch::ExtraCondensed,
                FontStretch::Condensed => fontdb::Stretch::Condensed,
                FontStretch::SemiCondensed => fontdb::Stretch::SemiCondensed,
                FontStretch::Normal => fontdb::Stretch::Normal,
                FontStretch::SemiExpanded => fontdb::Stretch::SemiExpanded,
                FontStretch::Expanded => fontdb::Stretch::Expanded,
                FontStretch::ExtraExpanded => fontdb::Stretch::ExtraExpanded,
                FontStretch::UltraExpanded => fontdb::Stretch::UltraExpanded,
            };
            let style = match font.style() {
                FontStyle::Normal => fontdb::Style::Normal,
                FontStyle::Italic => fontdb::Style::Italic,
                FontStyle::Oblique => fontdb::Style::Oblique,
            };
            let query = fontdb::Query { families: &families, weight: fontdb::Weight(font.weight()), stretch, style };
            db.query(&query).or_else(|| db.faces().next().map(|f| f.id))
        }),
        select_fallback: FontResolver::default_fallback_selector(),
    }
}

/// Turns an SVG into a PNG. GPUI can draw SVG too, but loads every font on the Mac for it.
pub fn draw(svg: &[u8]) -> Option<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let prepared = render::svg::prepare(svg);
    let options = usvg::Options {
        fontdb: fonts(),
        font_family: "Arial".into(),
        font_resolver: font_resolver(),
        // A drawing must not pull in files from this computer.
        image_href_resolver: usvg::ImageHrefResolver { resolve_string: Box::new(|_, _| None), ..Default::default() },
        ..Default::default()
    };
    let tree = usvg::Tree::from_data(&prepared, &options).ok()?;
    let size = tree.size();
    let (width, height) = ((size.width() * SCALE).ceil(), (size.height() * SCALE).ceil());
    if !(1. ..=MAX_SIDE).contains(&width) || !(1. ..=MAX_SIDE).contains(&height) {
        return None;
    }
    let mut pixels = tiny_skia::Pixmap::new(width as u32, height as u32)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(SCALE, SCALE), &mut pixels.as_mut());
    pixels.encode_png().ok()
}

/// The kind of a picture, as the end of a file name, and what is in the file.
pub fn image_bytes(file: &Path) -> Option<(&'static str, Vec<u8>)> {
    let bytes = std::fs::read(file).ok()?;
    let kind = match bytes.first()? {
        0x89 => "png",
        0xff => "jpg",
        b'G' => "gif",
        _ => "webp",
    };
    Some((kind, bytes))
}

/// The width and height of a picture in pixels, from the beginning of its file.
pub fn image_size(file: &Path) -> Option<(f32, f32)> {
    imagesize::size(file).ok().map(|size| (size.width as f32, size.height as f32))
}

/// A name for saving a picture: the one in its address, with the end that fits to it.
pub fn image_name(url: &str, file: &Path) -> String {
    let kind = image_bytes(file).map_or("png", |(kind, _)| kind);
    let last = url.split(['?', '#']).next().and_then(|path| path.rsplit('/').next()).unwrap_or_default();
    let stem = last.rsplit_once('.').map_or(last, |(stem, _)| stem);
    let stem: String = stem.chars().filter(|c| c.is_alphanumeric() || " -_.".contains(*c)).take(80).collect();
    format!("{}.{kind}", if stem.trim_matches('.').is_empty() { "image" } else { &stem })
}

/// Pictures GPUI can decode cheaply.
fn is_picture(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG")
        || bytes.starts_with(b"\xff\xd8\xff")
        || bytes.starts_with(b"GIF8")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
}

/// FNV-1a. Only has to be stable and spread well.
fn name(url: &str) -> String {
    let hash = url.bytes().fold(0x6c62_272e_07bb_0142_62b8_2175_6295_c58d_u128, |h, b| {
        (h ^ u128::from(b)).wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b)
    });
    format!("{hash:032x}")
}

impl Inner {
    /// On a fake GitHub its own pictures count, too.
    pub(crate) fn may_load(&self, url: &str) -> bool {
        is_github(url) || (self.is_fake() && url.starts_with(&format!("{}/", self.config.api.trim_end_matches('/'))))
    }

    fn is_fake(&self) -> bool {
        self.config.api.trim_end_matches('/') != github::http::API
    }

    fn is_camo(&self, url: &str) -> bool {
        is_camo(url) || (self.is_fake() && url.starts_with(&format!("{}/camo/", self.config.api.trim_end_matches('/'))))
    }

    fn image_dir(&self, account: u64) -> PathBuf {
        self.config.home.join("images").join(account.to_string())
    }

    fn image_file(&self, account: u64, url: &str) -> PathBuf {
        self.image_dir(account).join(name(url))
    }

    pub(crate) fn forget_images(&self, account: u64) {
        let mut state = self.state();
        state.images.known.retain(|(a, _), _| *a != account);
        state.images.refresh.retain(|(a, _), _| *a != account);
        state.images.validators.retain(|(a, _), _| *a != account);
        state.images.queue.retain(|(a, _)| *a != account);
        drop(state);
        let _ = std::fs::remove_dir_all(self.image_dir(account));
    }

    pub(crate) fn fetch_images(self: &Arc<Self>) {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .https_only(!self.is_fake())
            .max_redirects(0)
            .http_status_as_error(false)
            .user_agent("Oxel")
            .build()
            .into();
        loop {
            let ((account, url), retry, validator) = {
                let mut state = self.state();
                loop {
                    if state.stop {
                        return;
                    }
                    if let Some(job) = state.images.queue.pop_front() {
                        let validator = state.images.validators.get(&job).cloned();
                        break (job, false, validator);
                    }
                    let next = state.images.refresh.iter().filter(|(_, r)| r.automatic).min_by_key(|(_, r)| r.at);
                    let Some((id, refresh)) = next else {
                        state = self.wake.wait(state).unwrap_or_else(std::sync::PoisonError::into_inner);
                        continue;
                    };
                    let wait = refresh.at.saturating_duration_since(Instant::now());
                    if wait.is_zero() {
                        let id = id.clone();
                        state.images.refresh.remove(&id);
                        let validator = state.images.validators.get(&id).cloned();
                        break (id, true, validator);
                    }
                    state = self.wake.wait_timeout(state, wait).unwrap_or_else(std::sync::PoisonError::into_inner).0;
                }
            };
            let file = self.image_file(account, &url);
            let existing = Picture::saved(&file);
            let send_validator = existing.as_ref().and(validator.as_ref());
            let load = |validator: Option<&Validator>| -> Fetched {
                let mut current = url.clone();
                for _ in 0..=5 {
                    if !self.may_load(&current) {
                        return Fetched::Failed;
                    }
                    let mut req = agent.get(&current);
                    if current == url
                        && let Some(validator) = validator
                    {
                        if let Some(etag) = &validator.etag {
                            req = req.header("if-none-match", etag);
                        }
                        if let Some(last_modified) = &validator.last_modified {
                            req = req.header("if-modified-since", last_modified);
                        }
                    }
                    let Ok(mut answer) = req.call() else {
                        return Fetched::Failed;
                    };
                    let status = answer.status().as_u16();
                    if matches!(status, 301 | 302 | 303 | 307 | 308) {
                        let Some(next) = answer.headers().get("location").and_then(|v| v.to_str().ok()) else {
                            return Fetched::Failed;
                        };
                        if next.starts_with("http://") || next.starts_with("https://") {
                            current = next.to_string();
                        } else {
                            return Fetched::Failed;
                        }
                        continue;
                    }
                    let meta = {
                        let headers = answer.headers();
                        let max_age = headers
                            .get_all("cache-control")
                            .iter()
                            .filter_map(|v| v.to_str().ok().and_then(parse_cache_control))
                            .min();
                        let short = |name: &str| {
                            let v = headers.get(name)?.to_str().ok()?.trim();
                            (!v.is_empty() && v.len() <= MAX_VALIDATOR_LEN).then(|| v.to_string())
                        };
                        ResponseMeta { max_age, etag: short("etag"), last_modified: short("last-modified") }
                    };
                    if status == 304 && validator.is_some() {
                        return Fetched::NotModified(meta);
                    }
                    if !(200..300).contains(&status) {
                        return Fetched::Failed;
                    }
                    return match answer.body_mut().with_config().limit(MAX_BYTES).read_to_vec() {
                        Ok(bytes) => Fetched::Body { bytes, meta },
                        Err(_) => Fetched::Failed,
                    };
                }
                Fetched::Failed
            };
            let source = repository_image(&url);
            let is_camo = self.is_camo(&url);
            let mut meta = ResponseMeta::default();
            let outcome = if let Some(bytes) = self.wiki_picture(account, &url) {
                store_picture(&file, existing.as_ref(), &bytes)
            } else {
                match load(send_validator) {
                    Fetched::NotModified(m) => {
                        meta = m;
                        Outcome::Unchanged(existing)
                    }
                    Fetched::Body { bytes, meta: m } if is_picture(&bytes) || is_svg(&bytes) => {
                        meta = m;
                        store_picture(&file, existing.as_ref(), &bytes)
                    }
                    Fetched::Body { .. } | Fetched::Failed => {
                        match source
                            .as_ref()
                            .and_then(|s| self.client(account).and_then(|c| s.fetch(&c)))
                            .filter(|bytes| is_picture(bytes) || is_svg(bytes))
                        {
                            Some(bytes) => store_picture(&file, existing.as_ref(), &bytes),
                            None => Outcome::Failed,
                        }
                    }
                }
            };
            let mut state = self.state();
            let id = (account, url.clone());
            if !state.images.known.contains_key(&id) {
                drop(state);
                if matches!(outcome, Outcome::Updated(_)) {
                    // Signed out while downloading: remove the newly written file.
                    let _ = std::fs::remove_file(&file);
                    let _ = std::fs::remove_file(drawn(&file));
                }
                continue;
            }
            match &outcome {
                Outcome::Updated(_) => {
                    if meta.etag.is_some() || meta.last_modified.is_some() {
                        state
                            .images
                            .validators
                            .insert(id.clone(), Validator { etag: meta.etag, last_modified: meta.last_modified });
                    } else {
                        state.images.validators.remove(&id);
                    }
                }
                Outcome::Unchanged(_) => {
                    if meta.etag.is_some() || meta.last_modified.is_some() {
                        let entry = state.images.validators.entry(id.clone()).or_default();
                        if meta.etag.is_some() {
                            entry.etag = meta.etag;
                        }
                        if meta.last_modified.is_some() {
                            entry.last_modified = meta.last_modified;
                        }
                    }
                }
                Outcome::Failed => {}
            }
            let had_picture = state.images.known.get(&id).is_some_and(Option::is_some);
            let refresh_after = match &outcome {
                Outcome::Failed => Some(MIN_REFRESH),
                Outcome::Updated(_) | Outcome::Unchanged(_) => {
                    if matches!(source, Some(RepositoryImage::Badge(_))) {
                        Some(MIN_REFRESH)
                    } else if is_camo {
                        Some(camo_refresh(meta.max_age))
                    } else {
                        None
                    }
                }
            };
            if let Some(delay) = refresh_after {
                let automatic = matches!(outcome, Outcome::Failed) && !had_picture && !retry;
                state.images.refresh.insert(id.clone(), Refresh { at: Instant::now() + delay, automatic });
            }
            let announce = match outcome {
                Outcome::Updated(saved) => {
                    state.images.known.insert(id, Some(saved));
                    true
                }
                Outcome::Unchanged(Some(saved)) if !had_picture => {
                    state.images.known.insert(id, Some(saved));
                    true
                }
                Outcome::Unchanged(_) | Outcome::Failed => false,
            };
            drop(state);
            if announce {
                self.store.announce(Change::Image(url));
            }
            #[cfg(test)]
            self.wake.notify_all();
        }
    }
}

fn store_picture(file: &Path, existing: Option<&Picture>, bytes: &[u8]) -> Outcome {
    let (target, rendered, stale) = if is_picture(bytes) {
        (file.to_path_buf(), bytes.to_vec(), Some(drawn(file)))
    } else if is_svg(bytes) {
        let Some(png) = draw(bytes) else {
            return Outcome::Failed;
        };
        let _ = std::fs::remove_file(file.with_extension("svg.png"));
        (drawn(file), png, Some(file.to_path_buf()))
    } else {
        return Outcome::Failed;
    };
    if let Some(prev) = existing
        && prev.file.as_ref() == target.as_path()
        && std::fs::read(&target).ok().as_deref() == Some(rendered.as_slice())
    {
        return Outcome::Unchanged(Some(prev.clone()));
    }
    if save(&target, &rendered).is_err() {
        return Outcome::Failed;
    }
    if let Some(stale) = stale {
        let _ = std::fs::remove_file(stale);
    }
    match Picture::saved(file) {
        Some(saved) => Outcome::Updated(saved),
        None => Outcome::Failed,
    }
}

/// Writes next to the real name first, so a half-written file is never shown.
pub(crate) fn save(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = file.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut part = tempfile::NamedTempFile::new_in(dir)?;
    std::io::Write::write_all(&mut part, bytes)?;
    part.persist(file).map(|_| ()).map_err(|e| e.error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawings_become_pixels_without_reading_files() {
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("secret.png");
        std::fs::write(&secret, draw(br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>"#).unwrap())
            .unwrap();
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="90" height="20">
            <rect width="90" height="20" fill="#4c1"/><image xlink:href="{}" width="9" height="9"/>
            <text x="10" y="14" font-family="Verdana" font-size="11">build</text></svg>"##,
            secret.display()
        );
        assert!(is_svg(svg.as_bytes()));
        let file = dir.path().join("badge");
        save(&drawn(&file), &draw(svg.as_bytes()).unwrap()).unwrap();
        assert_eq!(Picture::saved(&file).unwrap().size, Some((90., 20.)));
        let huge = br#"<svg xmlns="http://www.w3.org/2000/svg" width="90000" height="90000"/>"#;
        assert!(draw(huge).is_none());
    }

    fn count_color(png: &[u8], r: u8, g: u8, b: u8) -> usize {
        let picture = resvg::tiny_skia::Pixmap::decode_png(png).unwrap();
        picture
            .pixels()
            .iter()
            .filter(|p| {
                p.alpha() > 150
                    && p.red().abs_diff(r) <= 30
                    && p.green().abs_diff(g) <= 30
                    && p.blue().abs_diff(b) <= 30
            })
            .count()
    }

    #[test]
    fn stats_panels_with_custom_properties_and_capitalized_generics_render_text() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="340" height="200" viewBox="0 0 340 200">
            <style>* { font-family: 'Segoe UI', Ubuntu, "Helvetica Neue", Sans-Serif }</style>
            <g class="gpsc-root">
                <rect x="1" y="1" rx="5" ry="5" height="99%" width="99%" fill="#1a1b27"/>
                <text x="30" y="40" class="gpsc-item" style="--gpsc-i: 0; font-size: 22px; fill: #70a5fd;">Stats</text>
                <text x="51" y="74" class="gpsc-item" style="--gpsc-i: 0; fill: #38bdae; font-size: 14px;">Total Stars:</text>
                <text x="160" y="74" class="gpsc-item" style="--gpsc-i: 0; fill: #38bdae; font-size: 14px;">8</text>
            </g>
        </svg>"##;
        let png = draw(svg).expect("renders stats card");
        assert!(count_color(&png, 0x70, 0xa5, 0xfd) > 80, "title text must be visible in #70a5fd");
        assert!(count_color(&png, 0x38, 0xbd, 0xae) > 80, "stat text must be visible in #38bdae");
    }

    #[test]
    fn animated_stats_cards_and_smil_banners_render_visible_final_state() {
        // Keyframe fade-in + stroke-dashoffset animation (github-readme-stats / streak-stats / activity-graph).
        let animated = br##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="120" viewBox="0 0 300 120">
            <style>
                @keyframes fadein { 0% { opacity: 0; } 100% { opacity: 1; } }
                @keyframes dash { to { stroke-dashoffset: 0; } }
                .row { opacity: 0; animation: fadein 0.3s ease-in-out forwards; }
                .line { stroke: #fb8c00; stroke-width: 6; stroke-dasharray: 200; stroke-dashoffset: 200; animation: dash 1s forwards; }
            </style>
            <rect width="300" height="120" fill="#1a1b27"/>
            <text x="20" y="40" class="row" fill="#70a5fd" font-family="'Segoe UI', Sans-Serif" font-size="20">Contributions</text>
            <text x="20" y="72" fill="#38bdae" font-family="'Segoe UI', Sans-Serif" font-size="18" style="opacity: 0; animation: fadein 0.5s linear forwards 0.6s">2,534</text>
            <line x1="20" y1="95" x2="220" y2="95" class="line"/>
        </svg>"##;
        let png = draw(animated).expect("renders animated card");
        assert!(count_color(&png, 0x70, 0xa5, 0xfd) > 80, "class keyframe fade-in text must render");
        assert!(count_color(&png, 0x38, 0xbd, 0xae) > 50, "inline keyframe fade-in text must render");
        assert!(count_color(&png, 0xfb, 0x8c, 0x00) > 200, "stroke-dashoffset line must render");

        // SMIL `<animate attributeName="d">` for typing-svg and waving headers.
        let smil = br##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="300" height="60" viewBox="0 0 300 60">
            <rect width="300" height="60" fill="#1a1b27"/>
            <path d="" fill="#bf91f3"><animate attributeName="d" values="M0 0L300 0L300 15L0 15Z;M0 0L300 0L300 20L0 20Z"/></path>
            <path id="p0"><animate attributeName="d" values="m10,45 h0 ; m10,45 h280 ; m10,45 h0"/></path>
            <text font-family="'Fira Code', monospace" fill="#36bcf7" font-size="18"><textPath xlink:href="#p0">Hello World</textPath></text>
        </svg>"##;
        let png = draw(smil).expect("renders SMIL SVG");
        assert!(count_color(&png, 0xbf, 0x91, 0xf3) > 500, "SMIL animated path must render");
        assert!(count_color(&png, 0x36, 0xbc, 0xf7) > 80, "SMIL animated textPath must render");
    }

    #[test]
    fn only_github_is_asked_for_images() {
        assert!(is_github("https://avatars.githubusercontent.com/u/1?v=4"));
        assert!(is_github("https://github.com/user-attachments/assets/1"));
        for bad in [
            "https://evilgithub.com/x",
            "http://github.com/x",
            "https://github.com.evil.io/x",
            "file:///etc/passwd",
            "",
        ] {
            assert!(!is_github(bad), "{bad}");
        }
    }

    #[test]
    fn a_failed_image_is_fetched_again_after_its_refresh_time() {
        use github::{
            auth::{Tokens, now},
            models::User,
            vault::{MemoryVault, Vault},
        };

        let github = testkit::FakeGitHub::start();
        let access = github.add_user(1, "ana");
        let vault = Arc::new(MemoryVault::default());
        vault
            .save(1, &Tokens { access, refresh: None, expires_at: Some(now() + 9999), scopes: String::new() })
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(store::Store::open(&dir.path().join("oxel.db")).unwrap());
        store.save_account(&User { id: 1, login: "ana".into(), ..Default::default() }).unwrap();
        let mut config = crate::Config::new(dir.path().into());
        config.web = github.url();
        config.api = github.url();
        let engine = crate::Engine::start(store, vault, config);
        let url = github
            .add_asset("badge.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>"#.to_vec());
        github.set_offline(true);
        assert!(engine.image(1, &url).is_none());
        let id = (1, url.clone());
        let limit = Some(Duration::from_secs(8));
        engine.inner.wait(limit, |state| state.images.refresh.contains_key(&id).then_some(())).expect("failed fetch");
        let broken = github.add_asset("broken.png", vec![]);
        let broken_id = (1, broken.clone());
        assert!(engine.image(1, &broken).is_none());
        engine
            .inner
            .wait(limit, |state| state.images.refresh.contains_key(&broken_id).then_some(()))
            .expect("broken image");
        github.set_offline(false);
        engine.inner.state().images.refresh.get_mut(&id).unwrap().at = Instant::now();
        engine.inner.state().images.refresh.get_mut(&broken_id).unwrap().at = Instant::now();
        engine.inner.wake.notify_all();
        // No render calls engine.image() again; the image thread must retry on its own.
        engine.inner.wait(limit, |state| state.images.known.get(&id).cloned().flatten()).expect("successful retry");
        engine
            .inner
            .wait(limit, |state| (!state.images.refresh.get(&broken_id)?.automatic).then_some(()))
            .expect("stop automatic retries");
    }

    #[test]
    fn camo_detection_and_cache_control_parsing() {
        assert!(is_camo("https://camo.githubusercontent.com/abc/68747470"));
        assert!(!is_camo("https://avatars.githubusercontent.com/u/1?v=4"));
        assert!(!is_camo("http://camo.githubusercontent.com/abc/def"));
        assert!(!is_camo("https://camo.githubusercontent.com.evil/abc"));

        assert_eq!(parse_cache_control("max-age=60, s-maxage=300"), Some(Duration::from_secs(60)));
        assert_eq!(parse_cache_control("s-maxage=120, public"), Some(Duration::from_secs(120)));
        assert_eq!(parse_cache_control("public, MAX-AGE = \"45\""), Some(Duration::from_secs(45)));
        assert_eq!(parse_cache_control("no-cache, max-age=300"), Some(Duration::ZERO));
        assert_eq!(parse_cache_control("private, no-store"), Some(Duration::ZERO));
        assert_eq!(parse_cache_control("public"), None);

        assert_eq!(camo_refresh(Some(Duration::ZERO)), MIN_REFRESH);
        assert_eq!(camo_refresh(Some(Duration::from_secs(30))), MIN_REFRESH);
        assert_eq!(camo_refresh(Some(Duration::from_secs(300))), Duration::from_secs(300));
        assert_eq!(camo_refresh(Some(Duration::from_secs(432_000))), MAX_CAMO_REFRESH);
        assert_eq!(camo_refresh(None), DEFAULT_CAMO_REFRESH);
    }

    #[test]
    fn camo_badges_revalidate_with_validators_and_update_when_changed() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            sync::{
                Mutex,
                atomic::{AtomicBool, Ordering},
            },
            time::SystemTime,
        };

        use github::{
            auth::{Tokens, now},
            models::User,
            vault::{MemoryVault, Vault},
        };

        struct State {
            etag: String,
            cache_control: String,
            body: Vec<u8>,
            hits: usize,
            not_modified_hits: usize,
        }

        struct BadgeServer {
            addr: std::net::SocketAddr,
            state: Arc<Mutex<State>>,
            stop: Arc<AtomicBool>,
            thread: Option<std::thread::JoinHandle<()>>,
        }

        impl BadgeServer {
            fn start(etag: &str, cache_control: &str, body: Vec<u8>) -> Self {
                let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                let addr = listener.local_addr().unwrap();
                let state = Arc::new(Mutex::new(State {
                    etag: etag.into(),
                    cache_control: cache_control.into(),
                    body,
                    hits: 0,
                    not_modified_hits: 0,
                }));
                let stop = Arc::new(AtomicBool::new(false));
                let s = state.clone();
                let done = stop.clone();
                let thread = std::thread::spawn(move || {
                    for stream in listener.incoming().flatten() {
                        if done.load(Ordering::Relaxed) {
                            break;
                        }
                        let mut reader = BufReader::new(&stream);
                        let mut if_none_match = None;
                        let mut line = String::new();
                        while reader.read_line(&mut line).unwrap_or(0) > 0 {
                            let trimmed = line.trim_end_matches(['\r', '\n']);
                            if trimmed.is_empty() {
                                break;
                            }
                            if let Some((k, v)) = trimmed.split_once(':')
                                && k.trim().eq_ignore_ascii_case("if-none-match")
                            {
                                if_none_match = Some(v.trim().to_string());
                            }
                            line.clear();
                        }
                        let mut st = s.lock().unwrap();
                        st.hits += 1;
                        let mut out = &stream;
                        if if_none_match.as_deref() == Some(st.etag.as_str()) {
                            st.not_modified_hits += 1;
                            let head = format!(
                                "HTTP/1.1 304 Not Modified\r\nCache-Control: {}\r\nETag: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                st.cache_control, st.etag
                            );
                            let _ = out.write_all(head.as_bytes());
                        } else {
                            let head = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: image/svg+xml\r\nCache-Control: {}\r\nETag: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                st.cache_control,
                                st.etag,
                                st.body.len()
                            );
                            let _ = out.write_all(head.as_bytes());
                            let _ = out.write_all(&st.body);
                        }
                    }
                });
                Self { addr, state, stop, thread: Some(thread) }
            }

            fn url(&self) -> String {
                format!("http://{}", self.addr)
            }
        }

        impl Drop for BadgeServer {
            fn drop(&mut self) {
                self.stop.store(true, Ordering::Relaxed);
                let _ = std::net::TcpStream::connect(self.addr);
                if let Some(thread) = self.thread.take() {
                    let _ = thread.join();
                }
            }
        }

        let badge = |w: u32, color: &str| {
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="20"><rect width="{w}" height="20" fill="{color}"/></svg>"##
            )
            .into_bytes()
        };

        let server = BadgeServer::start("\"v1\"", "max-age=60, s-maxage=60", badge(80, "#cf222e"));
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(store::Store::open(&dir.path().join("oxel.db")).unwrap());
        store.save_account(&User { id: 1, login: "ana".into(), ..Default::default() }).unwrap();
        let vault = Arc::new(MemoryVault::default());
        vault
            .save(
                1,
                &Tokens { access: "t".into(), refresh: None, expires_at: Some(now() + 9999), scopes: String::new() },
            )
            .unwrap();
        let rx = store.changes();
        let drain_image_changes = || {
            let mut count = 0;
            while let Ok(change) = rx.try_recv() {
                if matches!(change, Change::Image(_)) {
                    count += 1;
                }
            }
            count
        };
        let make_config = || {
            let mut config = crate::Config::new(dir.path().into());
            config.web = server.url();
            config.api = server.url();
            config
        };
        let engine = crate::Engine::start(store.clone(), vault.clone(), make_config());
        let url = format!("{}/camo/ci", server.url());
        let id = (1, url.clone());
        let limit = Some(Duration::from_secs(8));

        // Initial fetch caches failing badge and records a non-automatic refresh deadline.
        assert!(engine.image(1, &url).is_none());
        let first = engine
            .inner
            .wait(limit, |state| {
                let pic = state.images.known.get(&id)?.as_ref()?;
                (drain_image_changes() > 0).then(|| pic.clone())
            })
            .expect("initial badge");
        assert_eq!(first.size, Some((80., 20.)));
        assert_eq!(engine.known_image(1, &url), Some(first.file.clone()));
        assert!(!engine.inner.state().images.refresh.get(&id).unwrap().automatic);
        assert_eq!(drain_image_changes(), 0);

        // Revalidate while unchanged: server receives If-None-Match and responds 304 without emitting Change::Image.
        engine.refresh_images(1);
        assert_eq!(engine.image(1, &url), Some(first.clone()));
        engine
            .inner
            .wait(limit, |state| state.images.refresh.contains_key(&id).then_some(()))
            .expect("304 revalidation");
        assert_eq!(server.state.lock().unwrap().not_modified_hits, 1);
        assert_eq!(drain_image_changes(), 0);

        // Badge changes from failing (80px) to passing (87px): updates file, known size, and emits Change::Image.
        {
            let mut st = server.state.lock().unwrap();
            st.etag = "\"v2\"".into();
            st.body = badge(87, "#4b0");
        }
        engine.refresh_images(1);
        assert_eq!(engine.image(1, &url), Some(first.clone()));
        let updated = engine
            .inner
            .wait(limit, |state| {
                let pic = state.images.known.get(&id)?.as_ref()?;
                (pic.size == Some((87., 20.)) && drain_image_changes() > 0).then(|| pic.clone())
            })
            .expect("updated badge");
        assert_eq!(updated.file, first.file);

        // Cold restart with an old disk-cached badge revalidates in the background and picks up v3.
        drop(engine);
        let old = SystemTime::now().checked_sub(Duration::from_secs(120)).unwrap();
        std::fs::File::options().write(true).open(&updated.file).unwrap().set_modified(old).unwrap();
        {
            let mut st = server.state.lock().unwrap();
            st.etag = "\"v3\"".into();
            st.body = badge(94, "#4b0");
        }
        let restarted = crate::Engine::start(store, vault, make_config());
        let immediate = restarted.image(1, &url).expect("served immediately from disk");
        assert_eq!(immediate.size, Some((87., 20.)));
        let refreshed = restarted
            .inner
            .wait(limit, |state| {
                let pic = state.images.known.get(&id)?.as_ref()?;
                (pic.size == Some((94., 20.)) && drain_image_changes() > 0).then(|| pic.clone())
            })
            .expect("cold-start revalidation");
        assert_eq!(refreshed.size, Some((94., 20.)));
    }
}
