//! File viewer: line numbers, background syntax highlighting, line selection, Markdown preview,
//! image preview, find in file, and toggleable left file tree.

use std::{
    collections::{BTreeMap, HashSet},
    ops::Range,
    rc::Rc,
    sync::Arc,
};

use github::code::{ContentEntry, GitTree};
use gpui_kit::{prelude::*, *};
use render::files::fields::Fields;
use render::links::FilePlace;
use store::Change;
use sync::{Priority, Want, code as wants, transfers::Wanted, whole::Whole};
use ui::{
    ActiveLook, Button, ButtonVariants, ContextMenuExt, DropdownMenu, InputState, Octicon, Palette, Scrollbar, Tooltip,
    color, menu_item, octicon,
};

use super::{
    Leave, format_bytes,
    kinds::{self, KindView, has_kind},
    lines::Sheet,
    max_age_for,
    outline::Outline,
    save, state_box,
};
use crate::{
    Route, SettingsChanged,
    bits::{folder_tint, gutter, hstack, icon_button, row_height, vstack},
    diff_look,
    document::Document,
    find::{self, Find, Findable, LeftOut},
    hub,
    local::util::open_in_editor,
};

/// Room for the line numbers.
pub(super) const GUTTER: f32 = 64.;
/// Files above this size are only loaded when the user says so.
const ASKED: u64 = 10 << 20;
/// Longer text is shown as any other file.
const LONGEST_TEXT: u64 = 25 << 20;
const MAX_HIGHLIGHT_LINES: usize = 15_000;

type Highlighted = Vec<Vec<(Range<usize>, Hsla)>>;

/// Callback when the user picks another file from the left tree sidebar.
pub type OnPickFile = Rc<dyn Fn(String, &mut Window, &mut App)>;

pub fn is_markdown(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or("");
    matches!(ext.to_ascii_lowercase().as_str(), "md" | "markdown" | "mdx")
}

/// Whether GitHub turns this file into HTML.
fn is_rendered(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let others = ["adoc", "asciidoc", "creole", "mediawiki", "org", "pod", "rdoc", "rst", "textile", "wiki"];
    is_markdown(path) || others.contains(&&*ext)
}

/// File formats handled by the same local renderers as embedded drawings.
fn local_drawing(path: &str) -> Option<(&'static str, usize)> {
    let (_, ext) = path.rsplit_once('.')?;
    match ext.to_ascii_lowercase().as_str() {
        "obj" => Some(("obj", render::stl::LONGEST)),
        "stl" => Some(("stl", render::stl::LONGEST)),
        "geojson" => Some(("geojson", render::map::LONGEST)),
        "topojson" => Some(("topojson", render::map::LONGEST)),
        "mmd" | "mermaid" => Some(("mermaid", render::mermaid::LONGEST)),
        _ => None,
    }
}

/// Whether a file has another form than its text.
fn has_preview(path: &str) -> bool {
    is_rendered(path) || has_kind(path) || local_drawing(path).is_some()
}

pub fn is_image(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or("");
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico" | "bmp" | "tif" | "tiff"
    )
}

pub fn is_binary_ext(path: &str) -> bool {
    if kinds::needs_whole(path) {
        return true;
    }
    let ext = path.rsplit('.').next().unwrap_or("");
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "zip"
            | "tar"
            | "gz"
            | "xz"
            | "7z"
            | "pdf"
            | "avif"
            | "heic"
            | "jar"
            | "whl"
            | "wasm"
            | "exe"
            | "dll"
            | "so"
            | "dylib"
            | "o"
            | "a"
            | "bin"
            | "dmg"
            | "pkg"
            | "ttf"
            | "otf"
            | "woff"
            | "woff2"
            | "mp3"
            | "mp4"
            | "mov"
            | "avi"
            | "sqlite"
            | "db"
    )
}

/// Check only small Contents responses. Real binary payloads stay on the background worker.
fn lfs_in_contents(body: &str) -> Option<(String, u64)> {
    if body.len() > 16 * 1024 {
        return None;
    }
    #[derive(serde::Deserialize)]
    struct Pointer {
        content: String,
    }
    let pointer: Pointer = serde_json::from_str(body).ok()?;
    render::files::lfs::pointer(&render::files::decode(&pointer.content)?)
}

fn strip_cr(line: &str) -> String {
    line.strip_suffix('\r').unwrap_or(line).to_string()
}

fn expand_line(line: &str, tab_width: u8) -> String {
    render::tabs::expand(line, tab_width as usize)
}

/// One row of the collapsible left file tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarNode {
    Folder { path: String, name: String, depth: usize, expanded: bool },
    File { path: String, name: String, depth: usize },
}

/// Builds a sorted, collapsible tree from a recursive `GitTree`.
pub fn build_sidebar_tree(tree: &GitTree, expanded: &HashSet<String>) -> Vec<SidebarNode> {
    #[derive(Default)]
    struct Dir {
        dirs: BTreeMap<String, Dir>,
        files: BTreeMap<String, String>,
    }
    fn walk(dir: &Dir, prefix: &str, depth: usize, expanded: &HashSet<String>, out: &mut Vec<SidebarNode>) {
        for (name, sub) in &dir.dirs {
            let full = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            let open = expanded.contains(&full);
            out.push(SidebarNode::Folder { path: full.clone(), name: name.clone(), depth, expanded: open });
            if open {
                walk(sub, &full, depth + 1, expanded, out);
            }
        }
        for (name, path) in &dir.files {
            out.push(SidebarNode::File { path: path.clone(), name: name.clone(), depth });
        }
    }
    let mut root = Dir::default();
    for entry in &tree.tree {
        if entry.kind == "tree" {
            let mut cur = &mut root;
            for part in entry.path.split('/').filter(|s| !s.is_empty()) {
                cur = cur.dirs.entry(part.to_string()).or_default();
            }
        } else if entry.kind == "blob" {
            let (folder, name) = entry.path.rsplit_once('/').unwrap_or(("", &entry.path));
            let mut cur = &mut root;
            for part in folder.split('/').filter(|s| !s.is_empty()) {
                cur = cur.dirs.entry(part.to_string()).or_default();
            }
            cur.files.insert(name.to_string(), entry.path.clone());
        }
    }
    let mut out = Vec::new();
    walk(&root, "", 0, expanded, &mut out);
    out
}

pub struct FileView {
    pub(super) account: u64,
    pub(super) repo: String,
    pub(super) rev: String,
    commit_sha: String,
    pub(super) path: String,
    keys: HashSet<String>,
    pub(super) raw: Option<Arc<String>>,
    /// Original lines without `\r`, keeping `\t` intact for copying.
    pub(super) raw_lines: Arc<Vec<String>>,
    /// Display lines with tabs expanded to `tab_width` column stops.
    pub(super) lines: Arc<Vec<String>>,
    pub(super) tab_width: u8,
    /// How `lines` are drawn: wrapped or not, and the very long ones in parts.
    pub(super) sheet: Sheet,
    /// Syntax highlights computed off the main thread.
    pub(super) colors: Option<Arc<Highlighted>>,
    /// Whether names in the code can be looked up.
    pub(super) has_names: bool,
    /// Functions, types and headings, with their panel.
    pub(super) outline: Outline,
    theme: &'static str,
    highlighting: bool,
    meta: Option<ContentEntry>,
    /// The checksum and size of the original, for a pointer of Git LFS.
    lfs: Option<(String, u64)>,
    /// Markdown as GitHub draws it.
    preview: Entity<Document>,
    pub(super) preview_mode: bool,
    /// Tables, notebooks, and files without text.
    kind: Option<KindView>,
    too_large: bool,
    /// The content's name and size, for a file that is loaded whole.
    whole: Option<(String, u64)>,
    /// Large ones wait for this.
    whole_wanted: bool,
    binary: bool,
    /// Which lines hold others, and which field each is about, in files of data.
    pub(super) fields: Option<Arc<Fields>>,
    /// The line under the pointer.
    pub(super) pointed: Option<usize>,
    /// Selected 1-based line range `(start, end)`.
    pub(super) selection: Option<(usize, usize)>,
    /// Find-in-file state.
    pub(super) find: Find,
    pub(super) find_matches: Vec<usize>,
    /// Focus handle of the parent page, restored when the find bar closes.
    page_focus: Option<FocusHandle>,
    /// The field for a line to jump to, while it's open.
    pub(super) jump: Option<Entity<InputState>>,
    /// Toggleable left file tree.
    show_tree: bool,
    tree_data: Option<Arc<GitTree>>,
    expanded_dirs: HashSet<String>,
    sidebar_nodes: Vec<SidebarNode>,
    sidebar_scroll: UniformListScrollHandle,
    on_pick: OnPickFile,
}

impl FileView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        account: u64,
        repo: String,
        rev: String,
        path: String,
        lines: Option<(usize, usize)>,
        tree_data: Option<Arc<GitTree>>,
        on_pick: OnPickFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let find = Find::new("Find in file…", window, cx);

        let hub = hub(cx).clone();
        cx.subscribe(&hub, |this, _, change: &Change, cx| match change {
            Change::Page(acc, key) if *acc == this.account && this.keys.contains(key) => {
                this.reload(cx);
            }
            Change::Image(_) => {
                if this.whole.is_some() && this.kind.is_none() && this.raw.is_none() {
                    this.take_whole(cx);
                }
                cx.notify();
            }
            Change::Transfers => cx.notify(),
            _ => {}
        })
        .detach();

        cx.subscribe(&hub, |this, _, _: &SettingsChanged, cx| {
            let tab_width = diff_look::current(cx).tab_width;
            if this.tab_width != tab_width {
                this.tab_width = tab_width;
                this.reexpand_tabs(cx);
            }
            this.sync_wrap(cx);
            this.sheet.keep_scroll(cx);
            cx.notify();
        })
        .detach();

        let tab_width = diff_look::current(cx).tab_width;
        let mut expanded_dirs = HashSet::new();
        expand_ancestors(&path, &mut expanded_dirs);
        let sidebar_nodes = tree_data.as_ref().map(|t| build_sidebar_tree(t, &expanded_dirs)).unwrap_or_default();
        let preview_mode = has_preview(&path) && lines.is_none();

        let mut this = Self {
            account,
            repo,
            rev,
            commit_sha: String::new(),
            path,
            keys: HashSet::new(),
            raw: None,
            raw_lines: Arc::default(),
            lines: Arc::default(),
            tab_width,
            sheet: Sheet::new(cx),
            colors: None,
            has_names: false,
            outline: Outline::new(window, cx),
            theme: "",
            highlighting: false,
            meta: None,
            lfs: None,
            preview: Self::new_preview(account, cx),
            preview_mode,
            kind: None,
            too_large: false,
            whole: None,
            whole_wanted: false,
            fields: None,
            pointed: None,
            binary: false,
            selection: lines,
            find,
            find_matches: vec![],
            page_focus: None,
            jump: None,
            show_tree: hub.read(cx).settings.code.file_tree,
            tree_data,
            expanded_dirs,
            sidebar_nodes,
            sidebar_scroll: UniformListScrollHandle::new(),
            on_pick,
        };
        this.reload(cx);
        this.ask(max_age_for(&this.rev), cx);
        this
    }

    pub fn set_target(
        &mut self,
        rev: String,
        commit_sha: String,
        path: String,
        tree_data: Option<Arc<GitTree>>,
        cx: &mut Context<Self>,
    ) {
        let changed = self.rev != rev || self.path != path;
        self.commit_sha = commit_sha;
        if let Some(tree) = tree_data {
            self.tree_data = Some(tree);
        }
        if changed {
            self.rev = rev;
            self.path = path;
            self.raw = None;
            self.raw_lines = Arc::default();
            self.lines = Arc::default();
            self.sheet.set_lines(&self.lines);
            self.outline.clear();
            self.colors = None;
            self.highlighting = false;
            self.meta = None;
            self.lfs = None;
            self.preview = Self::new_preview(self.account, cx);
            self.preview_mode = has_preview(&self.path);
            self.kind = None;
            self.too_large = false;
            self.whole = None;
            self.whole_wanted = false;
            self.fields = None;
            self.pointed = None;
            self.binary = false;
            self.selection = None;
            self.jump = None;
            self.find_matches.clear();
            self.find.clear_results();
            self.keys.clear();
            expand_ancestors(&self.path, &mut self.expanded_dirs);
            self.rebuild_sidebar();
            self.reload(cx);
            self.ask(max_age_for(&self.rev), cx);
        } else {
            self.rebuild_sidebar();
            cx.notify();
        }
    }

    pub fn set_commit_sha(&mut self, sha: String) {
        self.commit_sha = sha;
    }

    pub fn set_page_focus(&mut self, focus: FocusHandle) {
        self.page_focus = Some(focus);
    }

    fn showing_preview(&self, cx: &App) -> bool {
        self.preview_mode && self.kind.is_none() && !self.preview.read(cx).is_empty()
    }

    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.kind.as_ref().is_some_and(|kind| self.preview_mode && kind.search(window, cx)) {
            return;
        }
        find::open(self, window, cx);
    }

    /// Closes the fields for finding and for jumping, and the uses of a name. False when none was open.
    fn new_preview(account: u64, cx: &mut Context<Self>) -> Entity<Document> {
        let preview = cx.new(|_| Document::new(account));
        cx.subscribe(&preview, |this, _, _: &crate::document::Folded, cx| find::refresh(this, cx)).detach();
        preview
    }

    pub fn close_find(&mut self, cx: &mut Context<Self>) -> bool {
        if self.find.open || self.jump.is_some() || self.outline.uses.is_some() {
            self.find.open = false;
            self.jump = None;
            self.outline.uses = None;
            self.preview.update(cx, |doc, cx| doc.clear_find(cx));
            cx.notify();
            true
        } else {
            false
        }
    }

    pub fn permalink(&self) -> String {
        let rev = [&self.commit_sha, &self.rev].into_iter().find(|rev| !rev.is_empty()).cloned().unwrap_or_default();
        let (repo, path) = (self.repo.clone(), self.path.clone());
        match self.selection {
            Some((from, to)) => Route::Lines { repo, rev, path, from, to }.url(),
            // GitHub says `blob` for a file and `tree` for a folder.
            None => Route::Code { repo, rev, path }.url().replacen("/tree/", "/blob/", 1),
        }
    }

    fn want(&mut self, want: Want, max_age: u64, cx: &App) {
        self.keys.insert(want.key());
        hub(cx).read(cx).engine.want(self.account, want, Priority::Now, max_age);
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.ask(0, cx);
        cx.notify();
    }

    fn ask(&mut self, max_age: u64, cx: &App) {
        // Check size from recursive tree if available.
        let known_size =
            self.tree_data.as_ref().and_then(|t| t.tree.iter().find(|e| e.path == self.path)).and_then(|e| e.size);
        if known_size.is_some_and(|s| s as usize > wants::MAX_BLOB_BYTES) {
            self.want_large(max_age, cx);
            return;
        }
        if is_image(&self.path) {
            self.want(wants::contents(&self.repo, &self.rev, &self.path), max_age, cx);
            return;
        }
        if is_binary_ext(&self.path) {
            self.want_bytes(max_age, cx);
            return;
        }
        self.want(wants::blob_raw(&self.repo, &self.rev, &self.path), max_age, cx);
        if is_rendered(&self.path) {
            self.want(wants::blob_html(&self.repo, &self.rev, &self.path), max_age, cx);
        }
    }

    /// GitHub names the content of a file over 1 MB here, without giving it.
    fn want_large(&mut self, max_age: u64, cx: &App) {
        self.too_large = true;
        self.want(wants::contents(&self.repo, &self.rev, &self.path), max_age, cx);
    }

    /// Shows the whole file once it's on disk. Asks for it unless it's large and nobody said so.
    fn take_whole(&mut self, cx: &mut Context<Self>) {
        let Some((sha, size)) = &self.whole else { return };
        if *size > ASKED && !self.whole_wanted {
            return;
        }
        let whole = hub(cx).read(cx).engine.whole_file(self.account, &self.repo, &self.path, sha, *size);
        if let Whole::Here(file) = whole {
            self.show_file(file, cx);
        }
    }

    /// Text is shown as any other. Everything else gets the view of its kind.
    fn show_file(&mut self, file: Arc<std::path::Path>, cx: &mut Context<Self>) {
        if is_binary_ext(&self.path) || is_image(&self.path) {
            self.binary = true;
            self.kind = Some(KindView::of_file(self.account, &self.path, file, cx));
            return cx.notify();
        }
        let from = file.clone();
        let work = cx.background_spawn(async move {
            let small = std::fs::metadata(&from).is_ok_and(|about| about.len() <= LONGEST_TEXT);
            let text = small.then(|| std::fs::read(&from).ok()).flatten().filter(|bytes| !bytes.contains(&0));
            text.and_then(|bytes| String::from_utf8(bytes).ok())
        });
        let path = self.path.clone();
        let rev = self.rev.clone();
        cx.spawn(async move |this, cx| {
            let text = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.path != path || this.rev != rev {
                    return;
                }
                match text {
                    Some(text) => {
                        (this.too_large, this.whole, this.lfs) = (false, None, None);
                        this.take_text(text, cx);
                    }
                    None => {
                        this.binary = true;
                        this.kind = Some(KindView::of_file(this.account, &this.path, file, cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The object behind a pointer of Git LFS, if a clone here has it.
    fn take_lfs(&mut self, cx: &mut Context<Self>) {
        let Some((oid, size)) = &self.lfs else { return };
        let Some(clone) = hub(cx).read(cx).clone_of(&self.repo).map(|clone| clone.path.join(".git")) else { return };
        let Some(file) = render::files::lfs::place(oid).map(|place| clone.join(place)) else { return };
        if self.kind.is_none() && std::fs::metadata(&file).is_ok_and(|about| about.is_file() && about.len() == *size) {
            self.show_file(file.into(), cx);
        }
    }

    /// A file without text comes with GitHub's `contents`, up to 1 MB.
    fn want_bytes(&mut self, max_age: u64, cx: &App) {
        self.binary = true;
        self.want(wants::contents(&self.repo, &self.rev, &self.path), max_age, cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let store = hub(cx).read(cx).store.clone();
        if self.too_large || self.binary || is_image(&self.path) || is_binary_ext(&self.path) {
            let key = wants::contents(&self.repo, &self.rev, &self.path).key();
            if let Ok(Some(saved)) = store.page(self.account, &key) {
                let meta: Option<ContentEntry> = serde_json::from_str(&saved.body).ok();
                let same = self.meta.as_ref().is_some_and(|old| meta.as_ref().is_some_and(|new| new.sha == old.sha));
                if self.kind.is_none() || !same {
                    self.meta = meta;
                    self.lfs = lfs_in_contents(&saved.body);
                    if self.lfs.is_some() {
                        self.kind = None;
                        self.take_lfs(cx);
                        cx.notify();
                        return;
                    }
                    let about = self.meta.as_ref().map(|meta| (meta.sha.clone(), meta.size));
                    let large = about.as_ref().is_some_and(|(_, size)| *size as usize > wants::MAX_BLOB_BYTES);
                    // GitHub gives large pictures an address of their own.
                    let whole = if is_image(&self.path) { false } else { large || self.is_whole_kind() };
                    if whole && self.whole != about {
                        self.kind = None;
                        self.whole = about;
                        self.take_whole(cx);
                        cx.notify();
                        return;
                    }
                    if whole {
                        return;
                    }
                    self.kind = Some(if is_image(&self.path) {
                        KindView::of_picture(self.account, &self.path, saved.body, cx)
                    } else {
                        KindView::of_bytes(&self.path, saved.body, cx)
                    });
                }
            }
            cx.notify();
            return;
        }
        let raw_key = wants::blob_raw(&self.repo, &self.rev, &self.path).key();
        if let Ok(Some(saved)) = store.page(self.account, &raw_key) {
            if saved.body.len() > wants::MAX_BLOB_BYTES {
                self.want_large(max_age_for(&self.rev), cx);
                self.reload(cx);
                return;
            } else if saved.body.as_bytes().contains(&0) {
                self.want_bytes(max_age_for(&self.rev), cx);
                self.reload(cx);
                return;
            } else {
                let same = self.raw.as_ref().is_some_and(|r| **r == saved.body);
                if !same {
                    self.take_text(saved.body, cx);
                }
            }
        }
        let refused = |cx: &App| hub(cx).read(cx).engine.page_state(self.account, &raw_key).too_large;
        if self.raw.is_none() && refused(cx) {
            self.want_large(max_age_for(&self.rev), cx);
            self.reload(cx);
            return;
        }
        if is_rendered(&self.path) {
            let html_key = wants::blob_html(&self.repo, &self.rev, &self.path).key();
            if let Ok(Some(saved)) = store.page(self.account, &html_key) {
                let place = FilePlace::new(&self.repo, &self.rev, &self.path);
                self.preview.update(cx, |preview, cx| preview.set_html(&saved.body, place, cx));
                if self.preview_mode {
                    find::refresh(self, cx);
                }
            }
        }
        cx.notify();
    }

    fn take_text(&mut self, text: String, cx: &mut Context<Self>) {
        let raw_lines: Vec<String> = text.split('\n').map(strip_cr).collect();
        let lines: Vec<String> = raw_lines.iter().map(|l| expand_line(l, self.tab_width)).collect();
        let first = self.raw.is_none();
        self.raw = Some(Arc::new(text));
        self.raw_lines = Arc::new(raw_lines);
        self.sheet.set_lines(&lines);
        self.lines = Arc::new(lines);
        if let Some((from, _)) = self.selection.filter(|_| first) {
            self.sheet.reveal((from - 1).min(self.lines.len().saturating_sub(1)));
        }
        let raw = self.raw.clone().unwrap_or_default();
        self.lfs = render::files::lfs::pointer(raw.as_bytes());
        if self.lfs.is_some() {
            self.kind = None;
            self.preview_mode = false;
            self.take_lfs(cx);
        } else if let Some((kind, limit)) = local_drawing(&self.path) {
            self.preview.update(cx, |doc, cx| {
                if raw.len() <= limit {
                    doc.set_drawing(kind, &raw, cx);
                } else {
                    let place = FilePlace::new(&self.repo, &self.rev, &self.path);
                    doc.set_html("<p>This file is too large to preview. Choose Code to read it.</p>", place, cx);
                }
            });
        }
        if self.lfs.is_none() {
            self.kind = KindView::of_text(self.account, &self.repo, &self.path, &raw, cx);
        }
        self.colors = None;
        self.highlighting = false;
        find::refresh(self, cx);
        self.start_highlight(cx);
        self.find_symbols(cx);
        self.find_fields(cx);
    }

    /// Looks for what JSON and its like hold in the background. Until then nothing folds.
    fn find_fields(&mut self, cx: &mut Context<Self>) {
        self.fields = None;
        let Some(raw) = self.raw.clone() else { return };
        let path = self.path.clone();
        let from = raw.clone();
        let work = cx.background_spawn(async move { Fields::of(&path, &from) });
        cx.spawn(async move |this, cx| {
            let fields = work.await.map(Arc::new);
            let _ = this.update(cx, |this, cx| {
                if this.raw.as_ref().is_some_and(|now| Arc::ptr_eq(now, &raw)) {
                    this.fields = fields;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn is_whole_kind(&self) -> bool {
        kinds::needs_whole(&self.path) || self.binary && kinds::is_model(&self.path)
    }

    fn reexpand_tabs(&mut self, cx: &mut Context<Self>) {
        if self.raw_lines.is_empty() {
            return;
        }
        let lines: Vec<String> = self.raw_lines.iter().map(|l| expand_line(l, self.tab_width)).collect();
        self.sheet.set_lines(&lines);
        self.lines = Arc::new(lines);
        self.colors = None;
        self.highlighting = false;
        find::refresh(self, cx);
        self.start_highlight(cx);
        cx.notify();
    }

    fn start_highlight(&mut self, cx: &mut Context<Self>) {
        if self.highlighting || self.lines.is_empty() || self.lines.len() > MAX_HIGHLIGHT_LINES {
            return;
        }
        let Some(lang) = ui::language(&self.path) else { return };
        let palette = cx.palette();
        self.theme = palette.id;
        self.highlighting = true;
        let lines = self.lines.clone();
        let path = self.path.clone();
        let work = cx.background_spawn(async move { ui::highlight(lang, &lines, palette) });
        let expected_lines = self.lines.clone();
        cx.spawn(async move |this, cx| {
            let colors = Arc::new(work.await);
            let _ = this.update(cx, |this, cx| {
                if this.path == path && this.theme == palette.id && Arc::ptr_eq(&this.lines, &expected_lines) {
                    this.highlighting = false;
                    this.colors = Some(colors);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn rebuild_sidebar(&mut self) {
        self.sidebar_nodes =
            self.tree_data.as_ref().map(|t| build_sidebar_tree(t, &self.expanded_dirs)).unwrap_or_default();
        if let Some(idx) =
            self.sidebar_nodes.iter().position(|n| matches!(n, SidebarNode::File { path, .. } if path == &self.path))
        {
            self.sidebar_scroll.scroll_to_item(idx, ScrollStrategy::Center);
        }
    }

    fn toggle_dir(&mut self, dir_path: &str, cx: &mut Context<Self>) {
        if !self.expanded_dirs.remove(dir_path) {
            self.expanded_dirs.insert(dir_path.to_string());
        }
        self.rebuild_sidebar();
        cx.notify();
    }

    pub(super) fn click_line(&mut self, line: usize, shift: bool, cx: &mut Context<Self>) {
        self.selection = match (shift, self.selection) {
            (true, Some((anchor, _))) => Some((anchor.min(line), anchor.max(line))),
            _ => Some((line, line)),
        };
        cx.notify();
    }

    pub(super) fn selected_text(&self) -> Option<String> {
        let ((start, end), raw) = (self.selection?, self.raw.as_ref()?);
        let lines = raw.lines().skip(start.saturating_sub(1)).take(end.saturating_sub(start) + 1);
        Some(lines.collect::<Vec<_>>().join("\n"))
    }

    fn copy_selected_lines(&self, cx: &mut App) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// This file as a download, once the tree is there and says which content it has.
    fn wanted(&self) -> Option<Wanted> {
        // The Git blob endpoint would save only the pointer under the object's name.
        if self.lfs.is_some() {
            return None;
        }
        let entry = self.tree_data.as_ref()?.tree.iter().find(|e| e.path == self.path && !e.sha.is_empty())?;
        Some(Wanted::blob(&self.repo, &self.rev, &self.path, &entry.sha, entry.size.unwrap_or_default()))
    }

    fn rev_or_head(&self) -> String {
        if self.rev.is_empty() { "HEAD".into() } else { self.rev.clone() }
    }

    fn toolbar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let md = !self.binary && self.lfs.is_none() && has_preview(&self.path);
        let line_count = self.lines.len();
        let bytes = self.raw.as_ref().map(|r| r.len() as u64).or_else(|| self.meta.as_ref().map(|m| m.size));
        let lines = if line_count == 1 { "line" } else { "lines" };
        let info = match (line_count > 0 && !self.binary && !is_image(&self.path), bytes) {
            (true, Some(b)) => format!("{line_count} {lines} · {}", format_bytes(b)),
            (true, None) => format!("{line_count} {lines}"),
            (false, Some(b)) => format_bytes(b),
            (false, None) => String::new(),
        };
        let info = match &self.lfs {
            Some((_, size)) => format!("Git LFS · {}", format_bytes(*size)),
            None => info,
        };
        let path_copy = self.path.clone();
        let file_name = path_copy.rsplit('/').next().unwrap_or_default().to_owned();
        let raw_copy = self.raw.clone();
        let account = self.account;
        let blame_route = Route::Blame { repo: self.repo.clone(), rev: self.rev.clone(), path: self.path.clone() };
        let history_route = Route::Commits { repo: self.repo.clone(), rev: self.rev.clone(), path: self.path.clone() };
        let web_url = self.permalink();
        let raw_url = Route::Code { repo: self.repo.clone(), rev: self.rev_or_head(), path: self.path.clone() };
        let raw_url = raw_url.url().replacen("/tree/", "/raw/", 1);
        // Nothing changes at a commit or in an archive.
        let archived = hub(cx).read(cx).repo_head(account, &self.repo).is_some_and(|head| head.is_archived);
        let can_change = !archived && !wants::is_full_sha(&self.rev);
        let (repo, rev, path) = (self.repo.clone(), self.rev.clone(), self.path.clone());
        let edit_route = Route::EditFile { repo: repo.clone(), rev: rev.clone(), path: path.clone() };
        let delete_route = Route::DeleteFile { repo, rev, path };
        let clone = hub(cx).read(cx).clone_of(&self.repo).map(|c| c.path.join(&self.path)).filter(|f| f.exists());

        hstack(8.)
            .flex_none()
            .h(px(48.))
            // An icon's button is a little wider than the icon.
            .px(gutter(window) - px(6.))
            .bg(color(p.bg_muted))
            .border_b_1()
            .border_color(color(p.border_default))
            .when(self.tree_data.is_some(), |d| {
                d.child(
                    icon_button(
                        "toggle-tree",
                        if self.show_tree { Octicon::SidebarExpand } else { Octicon::SidebarCollapse },
                        "Toggle file tree",
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_tree = !this.show_tree;
                        cx.notify();
                    })),
                )
            })
            .when(md, |d| {
                d.child(
                    hstack(2.)
                        .p(px(2.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(color(p.border_default))
                        .bg(color(p.bg_default))
                        .child(mode_pill("preview-tab", "Preview", self.preview_mode, p).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.preview_mode = true;
                                find::refresh(this, cx);
                                cx.notify();
                            },
                        )))
                        .child(mode_pill("code-tab", "Code", !self.preview_mode, p).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.preview_mode = false;
                                this.preview.update(cx, |doc, cx| doc.clear_find(cx));
                                find::refresh(this, cx);
                                cx.notify();
                            },
                        ))),
                )
            })
            .child(div().text_size(px(12.)).text_color(color(p.fg_muted)).child(info))
            .child(div().flex_1())
            .when_some(self.selection, |d, (a, b)| {
                let label = if a == b { format!("L{a}") } else { format!("L{a}–L{b}") };
                let link = self.permalink();
                d.child(
                    hstack(4.)
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(6.))
                        .bg(color(p.bg_attention_muted))
                        .text_size(px(12.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
                        .child(
                            Button::new("copy-line-link").small().ghost().label("Copy link").on_click(
                                move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(link.clone())),
                            ),
                        )
                        .child(
                            Button::new("copy-lines")
                                .small()
                                .ghost()
                                .label("Copy lines")
                                .on_click(cx.listener(|this, _, _, cx| this.copy_selected_lines(cx))),
                        )
                        .child(Button::new("gist-lines").small().ghost().label("Create gist").on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(text) = this.selected_text() {
                                    crate::gists::new_gist_with(this.account, &this.path, text, cx);
                                }
                            },
                        ))),
                )
            })
            .when(raw_copy.is_some() && !self.preview_mode, |d| {
                let (icon, says) = match self.sheet.wrap {
                    true => (Octicon::Unwrap, "Don't wrap lines"),
                    false => (Octicon::Wrap, "Wrap lines"),
                };
                d.child(
                    icon_button("wrap-lines", icon, says, p)
                        .tooltip(move |w, cx| Tooltip::new(says).build(w, cx))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_wrap(cx))),
                )
            })
            .when(raw_copy.is_some(), |d| {
                d.child(
                    icon_button("copy-raw", Octicon::Copy, "Copy raw file", p)
                        .tooltip(|w, cx| Tooltip::new("Copy raw file").build(w, cx))
                        .on_click(move |_, _, cx| {
                            if let Some(raw) = &raw_copy {
                                cx.write_to_clipboard(ClipboardItem::new_string((**raw).clone()));
                            }
                        }),
                )
            })
            .child(
                Button::new("open-raw")
                    .small()
                    .ghost()
                    .label("Raw")
                    .tooltip("Open the raw file in the browser")
                    .on_click(move |_, _, cx| crate::leave(&raw_url, crate::Gap::SamePage, cx)),
            )
            .children(self.wanted().map(|wanted| {
                icon_button("download-file", Octicon::Download, "Download this file", p)
                    .tooltip(|w, cx| Tooltip::new("Download this file").build(w, cx))
                    .on_click(move |_, _, cx| {
                        hub(cx).read(cx).engine.download(account, wanted.clone());
                    })
            }))
            .child(
                div()
                    .id("file-path-menu")
                    .child(
                        Button::new("copy-file-path")
                            .small()
                            .ghost()
                            .label("Copy path")
                            .on_click(move |_, window, cx| ui::copy_text(path_copy.clone(), window, cx)),
                    )
                    .context_menu(move |menu, _, _| {
                        let name = file_name.clone();
                        menu.item(menu_item("Copy file name", Octicon::Copy).on_click(move |_, window, cx| {
                            ui::copy_text(name.clone(), window, cx);
                        }))
                    }),
            )
            .child(Button::new("open-blame").small().ghost().label("Blame").on_click(move |e, _, cx| {
                let route = blame_route.clone();
                hub(cx).clone().update(cx, |h, cx| h.open(account, route, e.modifiers().secondary(cx), cx));
            }))
            .child(Button::new("open-history").small().ghost().icon(Octicon::History).label("History").on_click(
                move |e, _, cx| {
                    let route = history_route.clone();
                    hub(cx).clone().update(cx, |h, cx| h.open(account, route, e.modifiers().secondary(cx), cx));
                },
            ))
            .children(can_change.then(|| {
                let to = move |route: Route| {
                    move |e: &ClickEvent, _: &mut Window, cx: &mut App| {
                        let (route, background) = (route.clone(), e.modifiers().secondary(cx));
                        hub(cx).clone().update(cx, |h, cx| h.open(account, route, background, cx));
                    }
                };
                let edit = icon_button("edit-file", Octicon::Pencil, "Edit this file", p)
                    .tooltip(|w, cx| Tooltip::new("Edit this file").build(w, cx))
                    .on_click(to(edit_route.clone()));
                let more = Button::new("change-file").small().ghost().dropdown_caret(true);
                let more =
                    more.accessibility_label("More ways to change this file").dropdown_menu(move |menu, _, _| {
                        let clone = clone.clone().map(|file| {
                            menu_item("Open in editor", Octicon::Code).on_click(move |_, _, cx| {
                                let editor = hub(cx).read(cx).settings.git.editor.clone();
                                let _ = open_in_editor(&editor, &file, None);
                            })
                        });
                        let edit = menu_item("Edit here", Octicon::Pencil).on_click(to(edit_route.clone()));
                        let delete = menu_item("Delete file", Octicon::Trash).on_click(to(delete_route.clone()));
                        clone.into_iter().fold(menu, |menu, clone| menu.item(clone)).item(edit).item(delete)
                    });
                hstack(0.).child(edit).child(more)
            }))
            .children(self.symbols_button(window, cx))
            .child(
                icon_button("open-web", Octicon::LinkExternal, "Open in browser", p)
                    .tooltip(|w, cx| Tooltip::new("Open in browser").build(w, cx))
                    .on_click(move |_, _, cx| crate::leave(&web_url, crate::Gap::SamePage, cx)),
            )
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let count = self.sidebar_nodes.len();
        let rows = uniform_list(
            "file-tree-list",
            count,
            cx.processor(|this, range: Range<usize>, _, cx| {
                let p = cx.palette();
                range
                    .map(|i| match &this.sidebar_nodes[i] {
                        SidebarNode::Folder { path, name, depth, expanded } => {
                            let path_click = path.clone();
                            hstack(4.)
                                .id(("tree-dir", i))
                                .role(Role::Button)
                                .aria_label(format!("Folder {name}"))
                                .aria_expanded(*expanded)
                                .w_full()
                                .h(row_height(32., 26., cx))
                                .pl(px(8. + *depth as f32 * 12.))
                                .pr(px(8.))
                                .cursor_pointer()
                                .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                                .on_click(cx.listener(move |this, _, _, cx| this.toggle_dir(&path_click, cx)))
                                .child(
                                    octicon(
                                        if *expanded { Octicon::ChevronDown } else { Octicon::ChevronRight },
                                        p.fg_muted,
                                    )
                                    .size(px(16.)),
                                )
                                .child(
                                    octicon(
                                        if *expanded {
                                            Octicon::FileDirectoryOpenFill
                                        } else {
                                            Octicon::FileDirectoryFill
                                        },
                                        folder_tint(p),
                                    )
                                    .mr(px(4.)),
                                )
                                .child(div().min_w_0().truncate().child(name.clone()))
                                .into_any_element()
                        }
                        SidebarNode::File { path, name, depth } => {
                            let active = path == &this.path;
                            let path_click = path.clone();
                            let on_pick = this.on_pick.clone();
                            hstack(8.)
                                .id(("tree-file", i))
                                .role(Role::Link)
                                .aria_label(format!("Open {name}"))
                                .aria_selected(active)
                                .w_full()
                                .h(row_height(32., 26., cx))
                                .pl(px(28. + *depth as f32 * 12.))
                                .pr(px(8.))
                                .cursor_pointer()
                                .when(active, |d| {
                                    d.bg(color(p.control_transparent_bg_selected)).font_weight(FontWeight::SEMIBOLD)
                                })
                                .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
                                .on_click(move |_, window, cx| on_pick(path_click.clone(), window, cx))
                                .child(octicon(Octicon::File, p.fg_muted))
                                .child(div().min_w_0().truncate().child(name.clone()))
                                .into_any_element()
                        }
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.sidebar_scroll)
        .size_full();

        div()
            .id("file-tree-sidebar")
            .w(px(280.))
            .flex_none()
            .h_full()
            .relative()
            .border_r_1()
            .border_color(color(p.border_default))
            .bg(color(p.bg_muted))
            .child(rows)
            .child(Scrollbar::vertical(&self.sidebar_scroll))
    }

    /// Instead of a file that isn't on disk yet.
    fn loading_whole(&self, sha: &str, size: u64, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let middle = vstack(12.).flex_1().items_center().justify_center().p(px(32.));
        let middle = middle.child(octicon(Octicon::FileBinary, p.fg_muted).size(px(28.)));
        let says = |text: String| div().text_color(color(p.fg_muted)).child(text);
        if size > ASKED && !self.whole_wanted && size <= sync::whole::LARGEST {
            let load = Button::new("load-whole").primary().label("Load it").on_click(cx.listener(|this, _, _, cx| {
                this.whole_wanted = true;
                this.take_whole(cx);
                cx.notify();
            }));
            return middle.child(says(format!("This file has {}.", format_bytes(size)))).child(load).into_any_element();
        }
        match hub(cx).read(cx).engine.whole_file(self.account, &self.repo, &self.path, sha, size) {
            Whole::Failed(why) => {
                let (account, path, sha) = (self.account, self.path.clone(), sha.to_string());
                let again =
                    Button::new("load-again").label("Try again").on_click(cx.listener(move |this, _, _, cx| {
                        hub(cx).read(cx).engine.whole_file_again(account, &path, &sha);
                        this.take_whole(cx);
                    }));
                let outside = crate::outside("open-large", "Open in browser", crate::Gap::FileType, self.permalink());
                middle
                    .child(says(format!("This file wasn't loaded: {why}")))
                    .child(hstack(8.).when(size <= sync::whole::LARGEST, |d| d.child(again)).child(outside))
                    .into_any_element()
            }
            Whole::Loading(got) => middle
                .child(says(format!("Loading… {} of {}", format_bytes(got), format_bytes(size))))
                .into_any_element(),
            Whole::Here(_) => middle.into_any_element(),
        }
    }

    fn main_content(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let shown = self.raw.is_some() || self.kind.is_some();
        if let Some(size) = self.lfs.as_ref().map(|(_, size)| *size).filter(|_| !shown) {
            return vstack(8.)
                .flex_1()
                .items_center()
                .justify_center()
                .p(px(24.))
                .child(format!("Git LFS stores this file separately ({}).", format_bytes(size)))
                .child(
                    div()
                        .text_color(color(p.fg_muted))
                        .child("Oxel shows it once a clone of this repository on your computer has it."),
                )
                .into_any_element();
        }
        if !shown && let Some((sha, size)) = self.whole.clone() {
            return self.loading_whole(&sha, size, cx);
        }
        if let Some(kind) = self.kind.as_ref().filter(|_| self.preview_mode || self.binary || is_image(&self.path)) {
            return div().flex_1().min_h_0().child(kind.element()).into_any_element();
        }
        if self.preview_mode && !self.preview.read(cx).is_empty() {
            return div().flex_1().min_h_0().child(self.preview.clone()).into_any_element();
        }
        if self.raw.is_some() {
            return self.code_body(cx);
        }
        let key = if self.too_large || self.binary || is_image(&self.path) {
            wants::contents(&self.repo, &self.rev, &self.path).key()
        } else {
            wants::blob_raw(&self.repo, &self.rev, &self.path).key()
        };
        let state = hub(cx).read(cx).engine.page_state(self.account, &key);
        let view = cx.weak_entity();
        state_box(
            self.account,
            &state,
            "This file is empty.",
            Rc::new(move |cx| {
                let _ = view.update(cx, |this, cx| this.refresh(cx));
            }),
            cx,
        )
    }
}

fn expand_ancestors(path: &str, expanded: &mut HashSet<String>) {
    let mut cur = String::new();
    let parts: Vec<&str> = path.split('/').collect();
    for part in parts.iter().take(parts.len().saturating_sub(1)) {
        if !cur.is_empty() {
            cur.push('/');
        }
        cur.push_str(part);
        expanded.insert(cur.clone());
    }
}

fn mode_pill(id: &'static str, label: &'static str, active: bool, p: &Palette) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Tab)
        .aria_label(label)
        .aria_selected(active)
        .px(px(8.))
        .py(px(2.))
        .rounded(px(4.))
        .text_size(px(12.))
        .cursor_pointer()
        .map(|d| {
            if active {
                d.bg(color(p.bg_neutral_muted)).font_weight(FontWeight::SEMIBOLD).text_color(color(p.fg_default))
            } else {
                d.text_color(color(p.fg_muted)).hover(|s| s.text_color(color(p.fg_default)))
            }
        })
        .child(label)
}

impl Findable for FileView {
    fn find(&mut self) -> &mut Find {
        &mut self.find
    }

    fn look(&mut self, needle: &str, cx: &mut Context<Self>) -> usize {
        if self.showing_preview(cx) {
            self.find_matches.clear();
            let (count, current) = self.preview.update(cx, |doc, cx| doc.look(needle, cx));
            self.find.current = current;
            return count;
        }
        self.preview.update(cx, |doc, cx| doc.clear_find(cx));
        let prev = self.find_matches.get(self.find.current).copied();
        if needle.is_empty() {
            self.find_matches.clear();
            return 0;
        }
        self.find_matches = self
            .lines
            .iter()
            .enumerate()
            .filter_map(|(i, line)| (!find::matches(line, needle).is_empty()).then_some(i))
            .collect();
        self.find.current = find::keep_current(prev.as_ref(), &self.find_matches);
        self.find_matches.len()
    }

    fn go(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.showing_preview(cx) {
            self.preview.update(cx, |doc, cx| doc.go(index, cx));
            return;
        }
        if let Some(&line) = self.find_matches.get(index) {
            let needle = self.find.needle().to_string();
            self.show_match(line, &needle, cx);
        }
    }

    fn left_out(&self, cx: &Context<Self>) -> Option<LeftOut> {
        if !self.showing_preview(cx) {
            return None;
        }
        let preview = self.preview.clone();
        let view = cx.weak_entity();
        self.preview.read(cx).left_out(Rc::new(move |cx| {
            preview.update(cx, |doc, cx| doc.unfold_closed(cx));
            let _ = view.update(cx, find::refresh);
        }))
    }

    fn give_back_focus(&self, window: &mut Window, cx: &mut App) {
        self.preview.update(cx, |doc, cx| doc.clear_find(cx));
        if let Some(focus) = &self.page_focus {
            focus.clone().focus(window, cx);
        }
    }
}

impl Render for FileView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.palette().id;
        if self.theme != theme && self.raw.is_some() {
            self.colors = None;
            self.highlighting = false;
            self.start_highlight(cx);
        }
        let p = cx.palette();
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, _: &find::Open, window, cx| this.open_find(window, cx)))
            .on_action(cx.listener(|this, _: &find::Next, _, cx| find::step(this, true, cx)))
            .on_action(cx.listener(|this, _: &find::Previous, _, cx| find::step(this, false, cx)))
            .on_action(cx.listener(|this, _: &find::Close, window, cx| {
                find::close(this, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Leave, _, cx| {
                this.close_find(cx);
            }))
            .child(self.toolbar(window, cx))
            .when(self.find.open, |d| d.child(find::bar(self, "Find in file", cx)))
            .children(self.wanted().and_then(|wanted| save::bar(self.account, &wanted, cx)))
            .children(self.jump.as_ref().map(|input| self.jump_bar(input, cx)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .flex()
                    .bg(color(p.bg_default))
                    .when(self.show_tree && self.tree_data.is_some(), |d| d.child(self.sidebar(cx)))
                    .child(div().flex_1().min_w_0().h_full().flex().flex_col().child(self.main_content(cx)))
                    .children(self.side_panel(window, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use github::code::TreeEntry;

    use super::*;

    #[gpui_kit::test]
    fn cached_diagrams_preview_locally_and_line_links_show_source(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(store::Store::open(&dir.path().join("oxel.db")).unwrap());
        store.save_account(&github::models::User { id: 1, login: "mona".into(), ..Default::default() }).unwrap();
        let path = "docs/launch.MMD";
        let source = "flowchart LR\n  A[Fuel] --> B[Launch]";
        let key = wants::blob_raw("acme/rocket", "main", path).key();
        store.save_page(1, &key, source, None, None).unwrap();
        crate::code::testing::start(store, dir.path(), cx);
        for lines in [None, Some((1, 1))] {
            let window = cx.add_window(move |window, cx| {
                FileView::new(
                    1,
                    "acme/rocket".into(),
                    "main".into(),
                    path.into(),
                    lines,
                    None,
                    Rc::new(|_, _, _| {}),
                    window,
                    cx,
                )
            });
            window
                .update(cx, |view, _, cx| {
                    assert_eq!(view.showing_preview(cx), lines.is_none());
                    assert_eq!(view.raw.as_deref().unwrap(), source);
                    assert!(!view.keys.contains(&wants::blob_html("acme/rocket", "main", path).key()));
                    assert!(!view.preview.read(cx).is_empty());
                })
                .unwrap();
        }
        assert_eq!(local_drawing("flow.mermaid").unwrap().0, "mermaid");
        assert!(local_drawing("flow.mermaid.txt").is_none());
    }

    #[test]
    fn maps_use_local_previews_without_claiming_arbitrary_json() {
        for (path, source) in [
            ("track.geojson", include_str!("../../../testkit/src/demo/samples/track.geojson")),
            ("track.TOPOJSON", include_str!("../../../testkit/src/demo/samples/track.topojson")),
        ] {
            let (kind, limit) = local_drawing(path).unwrap();
            assert_eq!(kind, path.split_once('.').unwrap().1.to_ascii_lowercase());
            assert!(source.len() <= limit && has_preview(path) && !is_rendered(path));
            for background in [0xffffff, 0x0d1117] {
                let colors = render::map::Colors { background, line: 0x388bfd };
                assert!(render::map::draw(source, colors).unwrap().contains("<svg"));
            }
        }
        assert!(!has_preview("settings.json"));
    }

    #[test]
    fn text_stl_files_use_the_three_view_model_renderer() {
        let source = include_str!("../../../testkit/src/demo/samples/nose.stl");
        assert_eq!(local_drawing("nose.STL"), Some(("stl", render::stl::LONGEST)));
        assert!(!is_binary_ext("nose.stl"));
        assert!(has_preview("nose.stl"));
        for color in [0x59636e, 0x9198a1] {
            let model = render::stl::draw(source, color).unwrap();
            assert_eq!(model.size, [6., 4., 8.]);
            assert!(model.pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0));
        }
    }

    #[test]
    fn wavefront_files_show_the_geometry_without_materials() {
        let source = include_str!("../../../testkit/src/demo/samples/fin.obj");
        assert_eq!(local_drawing("fin.OBJ"), Some(("obj", render::stl::LONGEST)));
        assert!(!is_binary_ext("fin.obj"));
        assert!(has_preview("fin.obj"));
        let format = render::stl::Format::Obj;
        assert_eq!(format.size(source).unwrap(), [4., 0.25, 2.]);
        for color in [0x59636e, 0x9198a1] {
            let model = format.draw(source, color).unwrap();
            assert!(model.pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0));
        }
    }

    fn opened(path: &'static str, cx: &mut TestAppContext) -> WindowHandle<FileView> {
        cx.add_window(move |window, cx| {
            let pick = Rc::new(|_: String, _: &mut Window, _: &mut App| {});
            FileView::new(1, "acme/rocket".into(), "main".into(), path.into(), None, None, pick, window, cx)
        })
    }

    #[gpui_kit::test]
    fn every_kind_of_file_gets_its_view(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let _github = crate::code::testing::demo(dir.path(), cx);
        type Fits = fn(&KindView) -> bool;
        let kinds: [(&str, Fits); 9] = [
            ("samples/flight-plan.pdf", |k| matches!(k, KindView::Pdf(_))),
            ("samples/missions.sqlite", |k| matches!(k, KindView::Database(_))),
            ("samples/countdown.wav", |k| matches!(k, KindView::Media(_))),
            ("samples/dial.ttf", |k| matches!(k, KindView::Picture(_))),
            ("samples/pad.heic", |k| matches!(k, KindView::Picture(_))),
            ("samples/pad.avif", |k| matches!(k, KindView::Picture(_))),
            ("samples/cone.stl", |k| matches!(k, KindView::Picture(_))),
            ("samples/briefing.docx", |k| matches!(k, KindView::Bytes(_))),
            ("samples/firmware.bin", |k| matches!(k, KindView::Bytes(_))),
        ];
        for (path, fits) in kinds {
            let window = opened(path, cx);
            crate::code::testing::until(cx, path, |cx| {
                window.update(cx, |view, _, _| view.kind.as_ref().is_some_and(fits)).unwrap()
            });
        }
    }

    #[gpui_kit::test]
    fn text_over_a_megabyte_is_loaded_whole(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let _github = crate::code::testing::demo(dir.path(), cx);
        let window = opened("samples/flight.log", cx);
        crate::code::testing::until(cx, "the log", |cx| window.update(cx, |view, _, _| view.raw.is_some()).unwrap());
        window
            .update(cx, |view, _, _| {
                assert!(!view.too_large && view.kind.is_none());
                assert_eq!(view.lines.len(), 40_001);
                assert_eq!(view.lines[39_999], "003999.9 engine 4 burns as planned");
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn fields_fold_and_open_again_for_a_match(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let _github = crate::code::testing::demo(dir.path(), cx);
        let window = opened("samples/mission.json", cx);
        crate::code::testing::until(cx, "the fields", |cx| {
            window.update(cx, |view, _, _| view.fields.is_some()).unwrap()
        });
        window
            .update(cx, |view, _, cx| {
                assert_eq!(view.fields.as_ref().unwrap().paths[10], "stages.second.\"burn time\"");
                view.toggle_fold(6, cx);
                assert_eq!(view.rows_shown(), [0, 1, 2, 3, 4, 5, 6, 12, 13, 14]);
                // What is copied across a fold has its lines.
                assert_eq!(view.lines_between(5, 7), [6, 7, 8, 9, 10, 11]);
                view.show_match(10, "162", cx);
                assert_eq!(view.rows_shown().len(), view.lines.len());
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn a_clone_with_the_object_shows_a_file_of_git_lfs(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let _github = crate::code::testing::demo(dir.path(), cx);
        // As the demo's pointer has it.
        let object = dir.path().join("clone/.git").join(render::files::lfs::place(&"a".repeat(64)).unwrap());
        std::fs::create_dir_all(object.parent().unwrap()).unwrap();
        let mut text = "ms,g\n1,2\n".to_string();
        text.push_str(&" ".repeat(8_388_608 - text.len()));
        std::fs::write(&object, text).unwrap();
        cx.update(|cx| {
            let info = crate::CloneInfo {
                path: dir.path().join("clone"),
                name: "rocket".into(),
                github: Some("acme/rocket".into()),
                branch: None,
                ahead: 0,
                behind: 0,
                changes: 0,
            };
            hub(cx).clone().update(cx, |hub, cx| hub.put_clone(info, cx));
        });
        let window = opened("samples/telemetry.csv", cx);
        crate::code::testing::until(cx, "the original", |cx| {
            window.update(cx, |view, _, _| view.lines.len() == 3 && view.lfs.is_none()).unwrap()
        });
        window.update(cx, |view, _, _| assert!(matches!(view.kind, Some(KindView::Table(_))))).unwrap();
    }

    #[gpui_kit::test]
    fn a_pointer_is_never_downloaded_as_the_original_file(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(store::Store::open(&dir.path().join("oxel.db")).unwrap());
        store.save_account(&github::models::User { id: 1, login: "mona".into(), ..Default::default() }).unwrap();
        let path = "large.csv";
        let key = wants::blob_raw("acme/rocket", "main", path).key();
        let raw = format!("version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 8388608\n", "a".repeat(64));
        store.save_page(1, &key, &raw, None, None).unwrap();
        let tree = Arc::new(GitTree {
            tree: vec![TreeEntry { path: path.into(), kind: "blob".into(), sha: "abc".into(), ..Default::default() }],
            ..Default::default()
        });
        crate::code::testing::start(store, dir.path(), cx);
        let window = cx.add_window(move |window, cx| {
            FileView::new(
                1,
                "acme/rocket".into(),
                "main".into(),
                path.into(),
                None,
                Some(tree),
                Rc::new(|_, _, _| {}),
                window,
                cx,
            )
        });
        window
            .update(cx, |view, _, cx| {
                assert_eq!(view.lfs.as_ref().map(|(_, size)| *size), Some(8388608));
                assert!(view.wanted().is_none());
                assert!(!view.preview_mode && view.kind.is_none());
                view.set_target("main".into(), String::new(), "other.csv".into(), None, cx);
                assert_eq!(view.lfs, None);
                assert!(view.preview_mode);
            })
            .unwrap();
    }

    #[test]
    fn lfs_metadata_in_a_binary_contents_response_has_the_real_size() {
        let encoded = "dmVyc2lvbiBodHRwczovL2dpdC1sZnMuZ2l0aHViLmNvbS9zcGVjL3YxCm9pZCBzaGEyNTY6YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYQpzaXplIDgzODg2MDgK";
        let body = serde_json::json!({"content": encoded, "size": 132}).to_string();
        assert_eq!(lfs_in_contents(&body), Some(("a".repeat(64), 8388608)));
        assert_eq!(lfs_in_contents(r#"{"content":"YWJj"}"#), None);
        assert_eq!(lfs_in_contents(r#"{"content":"!"}"#), None);
        assert_eq!(lfs_in_contents(&"x".repeat(16385)), None);
    }

    #[test]
    fn builds_collapsible_sidebar_tree() {
        let tree = GitTree {
            sha: "abc".into(),
            truncated: false,
            tree: vec![
                TreeEntry { path: "src".into(), kind: "tree".into(), ..Default::default() },
                TreeEntry { path: "src/lib.rs".into(), kind: "blob".into(), ..Default::default() },
                TreeEntry { path: "README.md".into(), kind: "blob".into(), ..Default::default() },
            ],
        };
        let collapsed = build_sidebar_tree(&tree, &HashSet::new());
        assert_eq!(collapsed.len(), 2);
        assert!(matches!(&collapsed[0], SidebarNode::Folder { name, expanded: false, .. } if name == "src"));
        assert!(matches!(&collapsed[1], SidebarNode::File { name, .. } if name == "README.md"));

        let mut open = HashSet::new();
        open.insert("src".into());
        let expanded = build_sidebar_tree(&tree, &open);
        assert_eq!(expanded.len(), 3);
        assert!(matches!(&expanded[1], SidebarNode::File { path, depth: 1, .. } if path == "src/lib.rs"));
    }

    #[gpui_kit::test]
    fn file_find_counts_steps_and_closes(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(store::Store::open(&dir.path().join("oxel.db")).unwrap());
        let me = github::models::User { id: 1, login: "mona".into(), ..Default::default() };
        store.save_account(&me).unwrap();
        let key = wants::blob_raw("acme/rocket", "main", "src/lib.rs").key();
        store.save_page(1, &key, "fn alpha() {}\nfn beta() {}\nfn ALPHA_two() {}\n", None, None).unwrap();
        crate::code::testing::start(store, dir.path(), cx);

        let window = cx.add_window(|window, cx| {
            FileView::new(
                1,
                "acme/rocket".into(),
                "main".into(),
                "src/lib.rs".into(),
                None,
                None,
                Rc::new(|_, _, _| {}),
                window,
                cx,
            )
        });
        cx.run_until_parked();

        window
            .update(cx, |view, window, cx| {
                view.open_find(window, cx);
                assert!(view.find.open);
                view.find.input.update(cx, |input, cx| input.set_value("alpha", window, cx));
                find::update(view, cx);
                assert_eq!(view.find.count, 2);
                assert_eq!(view.find_matches, vec![0, 2]);
                assert_eq!(view.find.current, 0);
                find::step(view, true, cx);
                assert_eq!(view.find.current, 1);
                find::step(view, true, cx);
                assert_eq!(view.find.current, 0);
                assert!(view.close_find(cx));
                assert!(!view.find.open);
            })
            .unwrap();
    }
}
