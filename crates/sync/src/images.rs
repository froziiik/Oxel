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
    queue: VecDeque<(u64, String)>,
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
        let disk_picture = Picture::saved(&self.inner.image_file(account, url));
        let mut state = self.inner.state();
        if let Some(known) = state.images.known.get(&id) {
            return known.clone();
        }
        if state.images.known.len() > MAX_KNOWN_IMAGES {
            state.images.known.clear();
            state.images.refresh.clear();
        }
        if let Some(picture) = disk_picture {
            state.images.known.insert(id.clone(), Some(picture.clone()));
            if matches!(repository_image(url), Some(RepositoryImage::Badge(_))) {
                state.images.queue.push_back(id);
                drop(state);
                self.inner.wake.notify_all();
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
}

/// GitHub serves every image in a comment through its own proxy, so other hosts have no
/// business seeing who reads what.
fn is_github(url: &str) -> bool {
    let host = url.strip_prefix("https://").and_then(|u| u.split(['/', '?', '#']).next()).unwrap_or_default();
    ["githubusercontent.com", "github.com", "githubassets.com"]
        .iter()
        .any(|h| host == *h || host.strip_suffix(h).is_some_and(|sub| sub.ends_with('.')))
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
    file.with_extension("svg.png")
}

fn is_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    head.windows(4).any(|w| w == b"<svg")
}

/// The few fonts that drawings get.
pub(crate) fn fonts() -> Arc<resvg::usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
    let fonts = FONTS.get_or_init(|| {
        let mut fonts = resvg::usvg::fontdb::Database::new();
        if cfg!(target_os = "macos") {
            // What badges ask for, and what stands in for the rest.
            for name in ["Verdana", "Verdana Bold", "Arial", "Arial Bold", "Arial Italic", "Arial Unicode"] {
                let _ = fonts.load_font_file(format!("/System/Library/Fonts/Supplemental/{name}.ttf"));
            }
            fonts.set_sans_serif_family("Arial");
        } else {
            fonts.load_system_fonts();
        }
        fonts.into()
    });
    fonts.clone()
}

/// Turns an SVG into a PNG. GPUI can draw SVG too, but loads every font on the Mac for it.
pub fn draw(svg: &[u8]) -> Option<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let options = usvg::Options {
        fontdb: fonts(),
        font_family: "Arial".into(),
        // A drawing must not pull in files from this computer.
        image_href_resolver: usvg::ImageHrefResolver { resolve_string: Box::new(|_, _| None), ..Default::default() },
        ..Default::default()
    };
    let tree = usvg::Tree::from_data(svg, &options).ok()?;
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
            let ((account, url), retry) = {
                let mut state = self.state();
                loop {
                    if state.stop {
                        return;
                    }
                    if let Some(job) = state.images.queue.pop_front() {
                        break (job, false);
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
                        break (id, true);
                    }
                    state = self.wake.wait_timeout(state, wait).unwrap_or_else(std::sync::PoisonError::into_inner).0;
                }
            };
            let file = self.image_file(account, &url);
            let load = || {
                let mut current = url.clone();
                for _ in 0..=5 {
                    if !self.may_load(&current) {
                        return None;
                    }
                    let mut answer = agent.get(&current).call().ok()?;
                    let status = answer.status().as_u16();
                    if matches!(status, 301 | 302 | 303 | 307 | 308) {
                        let next = answer.headers().get("location")?.to_str().ok()?;
                        if next.starts_with("http://") || next.starts_with("https://") {
                            current = next.to_string();
                        } else {
                            return None;
                        }
                        continue;
                    }
                    if !(200..300).contains(&status) {
                        return None;
                    }
                    return answer.body_mut().with_config().limit(MAX_BYTES).read_to_vec().ok();
                }
                None
            };
            let source = repository_image(&url);
            let saved = self
                .wiki_picture(account, &url)
                .or_else(load)
                .filter(|bytes| is_picture(bytes) || is_svg(bytes))
                .or_else(|| source.as_ref()?.fetch(&self.client(account)?))
                .and_then(|bytes| {
                    if is_picture(&bytes) {
                        save(&file, &bytes).ok()
                    } else if is_svg(&bytes) {
                        save(&drawn(&file), &draw(&bytes)?).ok()
                    } else {
                        None
                    }
                })
                .and_then(|()| Picture::saved(&file));
            let mut state = self.state();
            let id = (account, url.clone());
            if !state.images.known.contains_key(&id) {
                drop(state);
                // Signed out while downloading: remove the newly written file.
                let _ = std::fs::remove_file(&file);
                let _ = std::fs::remove_file(drawn(&file));
                continue;
            }
            let failed = saved.is_none();
            if failed || matches!(source, Some(RepositoryImage::Badge(_))) {
                let refresh = Refresh { at: Instant::now() + Duration::from_secs(60), automatic: failed && !retry };
                state.images.refresh.insert(id.clone(), refresh);
            }
            if let Some(saved) = saved {
                state.images.known.insert(id, Some(saved));
                drop(state);
                self.store.announce(Change::Image(url));
            }
            #[cfg(test)]
            self.wake.notify_all();
        }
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
}
