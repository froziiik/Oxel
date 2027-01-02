//! Any other file: what an archive holds, or its first bytes.

use std::{
    fs::File,
    io::{self, Write},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui_kit::{prelude::*, *};
use render::files::{
    archive::{self, Archive},
    hex,
};
use serde::Deserialize;
use ui::{ActiveLook, Button, Octicon, Scrollbar, color, octicon};

use super::notice;
use crate::{
    bits::{folder_tint, grouped, gutter, hstack},
    code::format_bytes,
};

/// The part of GitHub's answer that isn't in `ContentEntry`.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Contents {
    size: u64,
    content: Option<String>,
}

enum Shown {
    Archive(Archive),
    Hex(Vec<String>),
    Note(&'static str),
}

pub struct BytesView {
    shown: Option<Arc<Shown>>,
    /// What stands above the list.
    title: String,
    name: String,
    bytes: Arc<Vec<u8>>,
    /// The whole file, where it's on disk.
    file: Option<Arc<Path>>,
    /// Where Quick Look finds a file that isn't. Gone with this view.
    lent: Option<tempfile::TempDir>,
    /// What came of the last download.
    saved: Option<Result<PathBuf, String>>,
    scroll: UniformListScrollHandle,
}

/// Writes a file into a folder under a name that isn't taken. It isn't opened.
fn save(folder: &Path, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    let name = name.replace(['/', '\\', ':', '\0'], "-");
    let name = name.trim_start_matches('.');
    let (stem, end) = name.rsplit_once('.').map_or((name, String::new()), |(stem, end)| (stem, format!(".{end}")));
    for n in 1..1_000 {
        let to = folder.join(if n == 1 { format!("{stem}{end}") } else { format!("{stem} {n}{end}") });
        match File::create_new(&to) {
            Ok(mut file) => return file.write_all(bytes).map(|()| to),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

fn read(path: &str, contents: &str) -> (Shown, String, Vec<u8>) {
    let Ok(contents) = serde_json::from_str::<Contents>(contents) else {
        return (Shown::Note("GitHub's answer can't be read."), String::new(), vec![]);
    };
    let Some(bytes) = render::files::decode(contents.content.as_deref().unwrap_or_default()) else {
        return (Shown::Note("GitHub sent invalid base64 for this file."), String::new(), vec![]);
    };
    if !bytes.is_empty() && contents.size > 0 && bytes.len() as u64 != contents.size {
        return (Shown::Note("The file size differs from what GitHub reported."), String::new(), vec![]);
    }
    if bytes.is_empty() {
        let note = if contents.size > 0 {
            "This file is larger than 1 MB and isn't shown here."
        } else {
            "This file is empty."
        };
        return (Shown::Note(note), String::new(), vec![]);
    }
    let (shown, title) = look(path, &bytes);
    (shown, title, bytes)
}

/// What an archive holds, or the first bytes of any other file.
fn look(path: &str, bytes: &[u8]) -> (Shown, String) {
    let mut damaged = None;
    if archive::is_archive(path) {
        match archive::list(bytes) {
            Ok(archive) => {
                let files = archive.entries.iter().filter(|e| !e.folder);
                let size = files.clone().map(|e| e.size).fold(0, u64::saturating_add);
                let count = files.count();
                let mut title = format!("{} {}", grouped(count as u64), if count == 1 { "file" } else { "files" });
                title.push_str(&format!(" · {} unpacked", format_bytes(size)));
                if archive.more > 0 {
                    title.push_str(&format!(" · {} more aren't listed", grouped(archive.more as u64)));
                }
                if archive.cut {
                    title.push_str(" · This archive is damaged, so files may be missing");
                }
                return (Shown::Archive(archive), title);
            }
            Err(message) => damaged = Some(message),
        }
    }
    let start = if bytes.len() > hex::MAX_BYTES { "The first 64 KB of this file" } else { "The bytes of this file" };
    let title = damaged.map_or(start.to_string(), |message| format!("{message} {start}:"));
    (Shown::Hex(hex::lines(bytes)), title)
}

impl BytesView {
    pub fn new(path: &str, contents: String, cx: &mut Context<Self>) -> Self {
        let owned = path.to_string();
        Self::with(path, None, cx.background_spawn(async move { read(&owned, &contents) }), cx)
    }

    pub fn of_file(path: &str, file: Arc<Path>, cx: &mut Context<Self>) -> Self {
        let (owned, from) = (path.to_string(), file.clone());
        let work = cx.background_spawn(async move {
            match std::fs::read(&from) {
                Ok(bytes) => {
                    let (shown, title) = look(&owned, &bytes);
                    (shown, title, vec![])
                }
                Err(_) => (Shown::Note("This file can't be read from the disk."), String::new(), vec![]),
            }
        });
        Self::with(path, Some(file), work, cx)
    }

    fn with(path: &str, file: Option<Arc<Path>>, work: Task<(Shown, String, Vec<u8>)>, cx: &mut Context<Self>) -> Self {
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        cx.spawn(async move |this, cx| {
            let (shown, title, bytes) = work.await;
            let _ = this.update(cx, |this, cx| {
                (this.shown, this.title, this.bytes) = (Some(Arc::new(shown)), title, Arc::new(bytes));
                cx.notify();
            });
        })
        .detach();
        Self {
            shown: None,
            title: String::new(),
            name,
            bytes: Arc::default(),
            file,
            lent: None,
            saved: None,
            scroll: UniformListScrollHandle::new(),
        }
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let (name, bytes) = (self.name.clone(), self.bytes.clone());
        let file = self.file.clone();
        let work = cx.background_spawn(async move {
            let whole = file.map(std::fs::read).transpose()?;
            save(&sync::downloads(), &name, whole.as_ref().unwrap_or(&bytes))
        });
        cx.spawn(async move |this, cx| {
            let saved = work.await.map_err(|e| e.to_string());
            let _ = this.update(cx, |this, cx| {
                this.saved = Some(saved);
                cx.notify();
            });
        })
        .detach();
    }
}

/// Whether to offer opening a cached file in the system's default application.
/// macOS uses Quick Look instead.
fn can_open_with_default(quick_look_here: bool, has_cached_file: bool) -> bool {
    !quick_look_here && has_cached_file
}

impl BytesView {
    fn quick_look(&mut self, window: &Window) {
        if self.file.is_none() && self.lent.is_none() {
            self.lent = tempfile::Builder::new().prefix("oxel-look").tempdir().ok();
            let folder = self.lent.as_ref().map(|dir| dir.path());
            self.file = folder.and_then(|folder| save(folder, &self.name, &self.bytes).ok()).map(Into::into);
        }
        if let Some(file) = &self.file {
            ui::quick_look::show(file, window);
        }
    }

    fn open_with_default(&self, cx: &mut App) {
        if let Some(file) = &self.file {
            cx.open_with_system(file);
        }
    }
}

impl Render for BytesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let Some(shown) = self.shown.clone() else { return div().size_full() };
        let count = match &*shown {
            Shown::Note(note) => return notice(*note, cx),
            Shown::Archive(archive) => archive.entries.len(),
            Shown::Hex(lines) => lines.len(),
        };
        let side = gutter(window);
        let saved = self.saved.as_ref().map(|saved| match saved {
            Ok(file) => {
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                div().text_color(color(p.fg_muted)).child(format!("Saved to Downloads as {name}"))
            }
            Err(message) => div().text_color(color(p.fg_danger)).child(format!("Not saved: {message}")),
        });
        let rows = uniform_list("bytes", count, move |range: Range<usize>, _, cx| {
            let (p, look) = (cx.palette(), cx.look().clone());
            let row = |i: usize| match &*shown {
                Shown::Archive(archive) => {
                    let entry = &archive.entries[i];
                    let (icon, tint) = if entry.folder {
                        (Octicon::FileDirectoryFill, folder_tint(p))
                    } else {
                        (Octicon::File, p.fg_muted)
                    };
                    let size = (!entry.folder).then(|| format_bytes(entry.size));
                    hstack(8.)
                        .w_full()
                        .h(px(33.))
                        .px(side)
                        .border_b_1()
                        .border_color(color(p.border_muted))
                        .child(octicon(icon, tint).flex_none())
                        .child(div().flex_1().min_w_0().truncate().child(entry.name.clone()))
                        .child(div().flex_none().text_size(px(12.)).text_color(color(p.fg_muted)).children(size))
                }
                Shown::Hex(lines) => div()
                    .w_full()
                    .px(side)
                    .font_family(look.code_font.clone())
                    .text_size(look.code_size)
                    .line_height(look.code_size * 1.667)
                    .whitespace_nowrap()
                    .child(lines[i].clone()),
                Shown::Note(_) => div(),
            };
            range.map(row).collect::<Vec<_>>()
        })
        .track_scroll(&self.scroll)
        .size_full();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                hstack(8.)
                    .flex_none()
                    .h(px(48.))
                    .px(side)
                    .border_b_1()
                    .border_color(color(p.border_default))
                    .text_size(px(12.))
                    .text_color(color(p.fg_muted))
                    .child(div().flex_1().min_w_0().truncate().child(self.title.clone()))
                    .children(saved.map(|note| note.flex_none()))
                    .when(ui::quick_look::HERE, |d| {
                        d.child(
                            Button::new("quick-look")
                                .small()
                                .icon(Octicon::Eye)
                                .label("Quick Look")
                                .on_click(cx.listener(|this, _, window, _| this.quick_look(window))),
                        )
                    })
                    .when(can_open_with_default(ui::quick_look::HERE, self.file.is_some()), |d| {
                        d.child(
                            Button::new("open-default-app")
                                .small()
                                .icon(Octicon::LinkExternal)
                                .label("Open with default app")
                                .on_click(cx.listener(|this, _, _, cx| this.open_with_default(cx))),
                        )
                    })
                    .child(
                        Button::new("download-file")
                            .small()
                            .icon(Octicon::Download)
                            .label("Download")
                            .on_click(cx.listener(|this, _, _, cx| this.download(cx))),
                    ),
            )
            .child(div().relative().flex_1().min_h_0().child(rows).child(Scrollbar::vertical(&self.scroll)))
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn a_file_is_listed_or_shown_as_bytes() {
        let (shown, title, _) = read("a.bin", r#"{"size": 5, "content": "aGVs\nbG8=\n"}"#);
        assert!(matches!(shown, Shown::Hex(lines) if lines[0].ends_with("hello")));
        assert_eq!(title, "The bytes of this file");
        let (shown, title, _) = read("a.zip", r#"{"size": 5, "content": "aGVsbG8="}"#);
        assert!(matches!(shown, Shown::Hex(_)) && title.starts_with("This archive is damaged"));
    }

    #[test]
    fn a_download_takes_a_free_name() {
        let folder = tempfile::tempdir().unwrap();
        let save = |name: &str| {
            let file = save(folder.path(), name, b"x").unwrap();
            assert_eq!(file.parent(), Some(folder.path()));
            file.file_name().unwrap().to_string_lossy().into_owned()
        };
        assert_eq!([save("a.zip"), save("a.zip"), save("a")], ["a.zip", "a 2.zip", "a"]);
        assert_eq!(save("../../.b"), "-..-.b");
    }

    #[test]
    fn broken_contents_are_never_offered_as_a_download() {
        for body in [r#"{"size": 1, "content": "!bad"}"#, r#"{"size": 9, "content": "aGVsbG8="}"#] {
            let (shown, _, bytes) = read("broken.bin", body);
            assert!(matches!(shown, Shown::Note(note) if !note.contains("larger than")));
            assert!(bytes.is_empty());
        }
    }

    #[test]
    fn a_file_without_content_says_why() {
        let note = |contents: &str| match read("a.bin", contents).0 {
            Shown::Note(note) => note,
            _ => panic!("shown"),
        };
        assert!(note(r#"{"size": 5000000, "content": "", "encoding": "none"}"#).contains("larger than 1 MB"));
        assert!(note(r#"{"size": 0, "content": ""}"#).contains("empty"));
        assert!(note("<html>").contains("can't be read"));
    }

    #[test]
    fn default_app_button_is_offered_only_without_quick_look_for_cached_files() {
        assert!(!can_open_with_default(true, true));
        assert!(!can_open_with_default(true, false));
        assert!(!can_open_with_default(false, false));
        assert!(can_open_with_default(false, true));
    }
}
