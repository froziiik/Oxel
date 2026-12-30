//! Decoded images, with a limit. GPUI keeps every image it has drawn unless told otherwise.

mod animation;

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::Path,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use gpui_kit::{
    App, Asset, EntityId, ImageAssetLoader, ImageCache, ImageCacheError, RenderImage, Resource, Task, Window,
};

static ANIMATE_IMAGES: AtomicBool = AtomicBool::new(true);

/// Controls whether animated GIF and WebP images decode all frames or freeze on the first frame.
pub fn set_animate_images(animate: bool) {
    ANIMATE_IMAGES.store(animate, Ordering::Relaxed);
}

pub fn animate_images() -> bool {
    ANIMATE_IMAGES.load(Ordering::Relaxed)
}

/// Drops the images unused for longest once they take up more than `limit` bytes.
pub struct RecentImages {
    limit: usize,
    items: HashMap<Resource, (Item, Instant)>,
    /// Set by async completions so the next frame evicts post-decode bursts.
    dirty: Rc<Cell<bool>>,
}

/// Images drawn this recently are on screen, or just about to be again.
const IN_USE: Duration = Duration::from_secs(1);
/// Cap total entries (including failed/zero-byte ones) so cache metadata stays bounded.
const MAX_ITEMS: usize = 512;

impl RecentImages {
    pub fn new(limit: usize) -> Self {
        Self { limit, items: HashMap::new(), dirty: Rc::new(Cell::new(false)) }
    }

    /// Drops a cached decoded image so the next render reloads it from disk.
    pub fn forget(&mut self, path: Arc<Path>, window: &mut Window, cx: &mut App) {
        if let Some((item, _)) = self.items.remove(&Resource::Path(path))
            && let Some(Ok(image)) = item.get()
        {
            cx.drop_image(image, Some(window));
        }
    }

    /// Drops every cached decoded image so the next render decodes them with fresh settings.
    pub fn clear(&mut self, window: &mut Window, cx: &mut App) {
        for (_, (item, _)) in self.items.drain() {
            if let Some(Ok(image)) = item.get() {
                cx.drop_image(image, Some(window));
            }
        }
    }

    fn make_room(&mut self, window: &mut Window, cx: &mut App) {
        let mut total: usize = self.items.values().map(|(i, _)| bytes(i)).sum();
        if total <= self.limit && self.items.len() <= MAX_ITEMS {
            return;
        }
        let mut old: Vec<_> = self
            .items
            .iter()
            .filter(|(_, (_, used))| used.elapsed() > IN_USE)
            .map(|(k, (_, used))| (*used, k.clone()))
            .collect();
        old.sort_unstable_by_key(|(used, _)| *used);
        for (_, key) in old {
            if total <= self.limit && self.items.len() <= MAX_ITEMS {
                break;
            }
            let Some((item, _)) = self.items.remove(&key) else { continue };
            total = total.saturating_sub(bytes(&item));
            if let Some(Ok(image)) = item.get() {
                cx.drop_image(image, Some(window));
            }
        }
    }
}

fn bytes(item: &Item) -> usize {
    let Some(Ok(image)) = item.get() else { return 0 };
    (0..image.frame_count())
        .map(|f| image.size(f))
        .map(|s| (s.width.0.max(0) as usize).saturating_mul(s.height.0.max(0) as usize).saturating_mul(4))
        .fold(0usize, usize::saturating_add)
}

impl ImageCache for RecentImages {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        if self.dirty.replace(false) {
            self.make_room(window, cx);
        }
        if !self.items.contains_key(resource) {
            self.make_room(window, cx);
            self.items
                .insert(resource.clone(), (Item::new(resource, self.limit, self.dirty.clone(), cx), Instant::now()));
        }
        let (item, used) = self.items.get_mut(resource)?;
        *used = Instant::now();
        item.use_image(window)
    }
}

type Loaded = Result<Arc<RenderImage>, ImageCacheError>;

#[derive(Default)]
struct State {
    waiting: HashSet<EntityId>,
    result: Option<Loaded>,
}

// Keep the task with its cache entry so eviction cancels a pending load.
struct Item {
    state: Rc<RefCell<State>>,
    _task: Task<()>,
}

impl Item {
    fn new(resource: &Resource, limit: usize, dirty: Rc<Cell<bool>>, cx: &mut App) -> Self {
        let resource = resource.clone();
        let animate = animate_images();
        let fallback = ImageAssetLoader::load(resource.clone(), cx);
        let work = cx.background_executor().spawn(async move {
            if let Resource::Path(path) = resource
                && let Some(frames) = animation::load(&path, limit, animate)?
            {
                return Ok(Arc::new(RenderImage::new(frames)));
            }
            fallback.await
        });
        let state = Rc::new(RefCell::new(State::default()));
        let pending = state.clone();
        let task = cx.spawn(async move |cx| {
            let result = work.await;
            let waiting = {
                let mut state = pending.borrow_mut();
                state.result = Some(result);
                std::mem::take(&mut state.waiting)
            };
            dirty.set(true);
            cx.update(|cx| {
                for view in waiting {
                    cx.notify(view);
                }
            });
        });
        Self { state, _task: task }
    }

    fn get(&self) -> Option<Loaded> {
        self.state.borrow().result.clone()
    }

    fn use_image(&self, window: &Window) -> Option<Loaded> {
        let mut state = self.state.borrow_mut();
        if state.result.is_none() {
            state.waiting.insert(window.current_view());
        }
        state.result.clone()
    }
}
