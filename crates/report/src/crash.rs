//! A report when Oxel crashes, in a folder of its own. It stays on this computer until the user does something with it.
//!
//! The message of a panic can hold anything: the title of a private issue, a path with the user's name, a token. So
//! nothing is taken out of a text here. What goes in is only what was fixed when Oxel was built, or fits a narrow form.

#[cfg(unix)]
mod signals;
#[cfg(windows)]
mod windows;

use crate::date;
use std::any::Any;
use std::backtrace::Backtrace;
use std::cell::Cell;
use std::fs;
use std::panic::{self, PanicHookInfo};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_REPORTS: usize = 10;
const MAX_FRAMES: usize = 60;
const MAX_LEN: usize = 16 << 10;
/// Oxel's own crates.
const CRATES: [&str; 12] =
    ["app", "gh", "git", "github", "render", "report", "settings", "store", "sync", "testkit", "ui", "views"];

struct About {
    folder: PathBuf,
    /// The first lines, made at the start, so that a crash has less to do.
    head: String,
    /// Milliseconds since 1970.
    since: u128,
}

static ABOUT: OnceLock<About> = OnceLock::new();
static PAGE: Mutex<String> = Mutex::new(String::new());
static COUNT: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static CAUGHT: Cell<bool> = const { Cell::new(false) };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub path: PathBuf,
    /// Seconds since 1970.
    pub time: i64,
    pub text: String,
}

/// From now on, a panic leaves a report in `folder`. Works once for each process.
pub fn install(folder: &Path, version: &str, commit: &str) {
    let head = format!("Oxel {version} ({commit})\n{}\n", crate::system());
    if ABOUT.set(About { folder: folder.to_owned(), head, since: now() }).is_err() {
        return;
    }
    #[cfg(unix)]
    if let Some(about) = ABOUT.get() {
        signals::install(about);
    }
    #[cfg(windows)]
    if let Some(about) = ABOUT.get() {
        windows::install(about);
    }
    let before = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        write(info);
        before(info);
    }));
}

/// Runs `f`, whose panics are caught by the caller and expected. They leave no report.
pub fn caught<T>(f: impl FnOnce() -> T) -> T {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            let _ = CAUGHT.try_with(|caught| caught.set(self.0));
        }
    }
    let _back = Back(CAUGHT.replace(true));
    f()
}

/// Discard a failed decoder and its panic payload. The caller supplies the normal preview error.
pub fn try_decode<T>(decode: impl FnOnce() -> T) -> Option<T> {
    panic::catch_unwind(panic::AssertUnwindSafe(|| caught(decode))).ok()
}

#[test]
fn a_decoder_panic_does_not_escape_or_keep_reports_suppressed() {
    assert!(
        try_decode(|| {
            assert!(CAUGHT.with(|flag| flag.get()));
            panic!("bad input")
        })
        .is_none()
    );
    assert!(!CAUGHT.with(|flag| flag.get()));
}

/// The kind of page in front, such as "Issue". Never its address.
pub fn on_page(kind: &str) {
    let kind: String = kind.chars().take_while(char::is_ascii_alphabetic).take(40).collect();
    if let Ok(mut page) = PAGE.lock()
        && *page != kind
    {
        *page = kind;
    }
}

/// Oxel ends in the usual way. A panic before that took only a part of it down, so nothing closed unexpectedly.
pub fn ended() {
    let Some(about) = ABOUT.get() else { return };
    let me = std::process::id().to_string();
    // An earlier Oxel may have had the same number.
    let mine = |name: &str| {
        let mut parts = name.split('-');
        let time = parts.next().and_then(|time| time.parse::<u128>().ok());
        time.is_some_and(|time| time >= about.since) && parts.next() == Some(&me)
    };
    for path in files(&about.folder) {
        if path.file_name().and_then(|n| n.to_str()).is_some_and(mine) {
            let _ = fs::remove_file(path);
        }
    }
}

/// The reports in `folder`, the newest first.
pub fn reports(folder: &Path) -> Vec<Report> {
    let mut all: Vec<Report> = files(folder)
        .into_iter()
        .filter_map(|path| {
            let stem = path.file_stem()?.to_str()?;
            let time = stem.split('-').next()?.parse::<i64>().ok()? / 1000;
            let time = if stem.ends_with("-signal") || stem.ends_with("-exception") {
                path.metadata().ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64
            } else {
                time
            };
            Some(Report { time, text: fs::read_to_string(&path).ok()?, path })
        })
        .collect();
    all.sort_by_key(|r| r.time);
    all.reverse();
    all
}

/// The oldest first.
fn files(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder) else { return vec![] };
    let paths = entries
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { return false };
            let Some(stem) = name.strip_suffix(".txt") else { return false };
            let mut parts = stem.split('-');
            let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
            parts.next().is_some_and(number)
                && parts.next().is_some_and(number)
                && parts.next().is_some_and(|s| s == "signal" || s == "exception" || number(s))
                && parts.next().is_none()
                && entry.file_type().is_ok_and(|t| t.is_file())
        })
        .map(|entry| entry.path());
    let mut paths: Vec<PathBuf> = paths.collect();
    paths.sort();
    paths
}

/// Runs inside of the panic. A second panic here would end Oxel at once, and a lock might never open.
fn write(info: &PanicHookInfo) {
    let Some(about) = ABOUT.get() else { return };
    let message = message(info.payload());
    // What follows a first panic says nothing new.
    if CAUGHT.try_with(Cell::get).unwrap_or(false) || message.starts_with("panic in a ") {
        return;
    }
    let now = now();
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let place = info
        .location()
        .and_then(|at| Some(format!("{}:{}:{}", own_file(at.file())?, at.line(), at.column())))
        .unwrap_or_else(|| "outside of Oxel's own code".into());
    let page = match PAGE.try_lock() {
        Ok(page) if !page.is_empty() => page.clone(),
        _ => "unknown".into(),
    };
    let main = std::thread::current().name() == Some("main");
    let thread = if main { "the main one" } else { "in the background" };
    let first = format!(
        "{}{} UTC\n\nPlace: {place}\nPage: {page}\nThread: {thread}\nMessage: {message}\n",
        about.head,
        date(now / 1000)
    );

    let _ = fs::create_dir_all(&about.folder);
    let path = about.folder.join(format!("{now:013}-{}-{count}.txt", std::process::id()));
    // Before the names of the functions, which are looked up behind a lock of Rust's own.
    let _ = fs::write(&path, &first);
    let mut old = files(&about.folder);
    let extra = old.len().saturating_sub(MAX_REPORTS);
    for path in old.drain(..extra) {
        let _ = fs::remove_file(path);
    }

    let mut text = format!("{first}\n{}", functions(&Backtrace::force_capture().to_string()));
    // Everything in it is ASCII, so this can't be in the middle of a character. `truncate` would panic there.
    if text.is_ascii() {
        text.truncate(MAX_LEN);
        let _ = fs::write(&path, &text);
    }
}

/// The message, as far as it is a fixed text.
fn message(payload: &dyn Any) -> String {
    // Without values Rust hands over the text from the code itself.
    if let Some(fixed) = payload.downcast_ref::<&'static str>() {
        return fixed.chars().filter(|c| c.is_ascii() && !c.is_ascii_control()).take(300).collect();
    }
    let Some(text) = payload.downcast_ref::<String>() else { return "of an unknown kind".into() };
    // Rust's own, up to where the values begin.
    const KNOWN: [&str; 12] = [
        "called `Result::unwrap()` on an `Err` value",
        "index out of bounds",
        "assertion `left == right` failed",
        "assertion `left != right` failed",
        "byte index",
        "start byte index",
        "end byte index",
        "range start index",
        "range end index",
        "slice index starts at",
        "RefCell already borrowed",
        "RefCell already mutably borrowed",
    ];
    match KNOWN.iter().find(|known| text.starts_with(**known)) {
        Some(known) => format!("{known} (the rest is left out)"),
        None => "left out, since it can hold something private. The place says which one it is.".into(),
    }
}

/// The names of the functions from Rust's text of a backtrace, with the place for those of Oxel.
fn functions(trace: &str) -> String {
    let mut out = String::from("Functions, the last one first:\n");
    let mut count = 0;
    let mut shown = false;
    for line in trace.lines() {
        let line = line.trim();
        if let Some(at) = line.strip_prefix("at ") {
            // `file:line:column` or `file:line`, where the file may begin with `C:`.
            let split = |text: &'_ str| -> Option<(String, u32)> {
                let (rest, number) = text.rsplit_once(':')?;
                Some((rest.to_owned(), number.parse().ok()?))
            };
            let last = split(at);
            let found = last.as_ref().and_then(|(rest, _)| split(rest)).or(last);
            if shown
                && let Some((file, row)) = found
                && let Some(file) = own_file(&file)
            {
                out.push_str(&format!("    {file}:{row}\n"));
            }
            continue;
        }
        shown = false;
        let Some((number, name)) = line.split_once(": ") else { continue };
        if number.parse::<u32>().is_err() || count == MAX_FRAMES || name.contains("report::crash::") {
            continue;
        }
        // No name of a function has these, but a path has. A generic one can be very long.
        let fits = |c: char| c.is_ascii_alphanumeric() || "_:<>{}()[]&*,;=+-.$# '".contains(c);
        let name: String = if name.chars().all(fits) { name.chars().take(200).collect() } else { "(unknown)".into() };
        out.push_str(&format!("  {name}\n"));
        count += 1;
        shown = true;
    }
    out
}

/// A file of Oxel's own code, from `crates/` on. Nothing for all others, whose paths can have the user's name.
fn own_file(path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let inside = match path.strip_prefix("crates/") {
        Some(inside) => inside,
        None => path.rsplit_once("/crates/")?.1,
    };
    let own = CRATES.contains(&inside.split('/').next()?);
    let plain = inside.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_/.".contains(c));
    let code = inside.contains("/src/") || inside.contains("/tests/");
    (own && plain && code && inside.ends_with(".rs") && inside.len() < 120).then(|| format!("crates/{inside}"))
}

/// Formats a Windows SEH exception code as `"Exception: 0xXXXXXXXX\n"` without heap allocation.
#[cfg(any(windows, test))]
pub(crate) fn format_exception(code: u32) -> [u8; 22] {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut buf = *b"Exception: 0x00000000\n";
    for i in 0..8 {
        let nibble = ((code >> (28 - i * 4)) & 0xF) as usize;
        buf[13 + i] = HEX[nibble];
    }
    buf
}

fn now() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_oxels_own_files_are_named() {
        let own = |path: &str| own_file(path);
        assert_eq!(own("crates/views/src/thread/mod.rs").as_deref(), Some("crates/views/src/thread/mod.rs"));
        assert_eq!(own("/Users/mona/Oxel/crates/git/src/undo.rs").as_deref(), Some("crates/git/src/undo.rs"));
        assert_eq!(own(r"C:\Users\mona\crates\git\src\undo.rs").as_deref(), Some("crates/git/src/undo.rs"));
        for other in [
            "/Users/mona/.cargo/registry/src/index-1/gpui-0.3.0/src/window.rs",
            "/Users/mona/crates/secret/src/lib.rs",
            "/Users/mona/crates/git/Mona Lisa/src/lib.rs",
            "/rustc/abc/library/core/src/str/mod.rs",
            "crates/git/src/undo.rs/token",
        ] {
            assert_eq!(own(other), None, "{other}");
        }
    }

    #[test]
    fn a_backtrace_keeps_names_and_own_places() {
        let trace = "   0: report::crash::write\n             at /Users/mona/Oxel/crates/report/src/crash.rs:1:2\n   \
                     1: <views::thread::Thread as gpui::Render>::render::{{closure}}\n             at \
                     /Users/mona/Oxel/crates/views/src/thread/mod.rs:12\n   2: core::ops::call\n             at \
                     /Users/mona/.rustup/core/src/ops.rs:3:4\n   3: /Users/mona/lib.dylib\n";
        assert_eq!(
            functions(trace),
            "Functions, the last one first:\n  <views::thread::Thread as gpui::Render>::render::{{closure}}\n    \
             crates/views/src/thread/mod.rs:12\n  core::ops::call\n  (unknown)\n"
        );
    }

    #[test]
    fn exception_line_is_fixed_uppercase_hex() {
        assert_eq!(&format_exception(0xC000_0005), b"Exception: 0xC0000005\n");
        assert_eq!(&format_exception(0x0000_0000), b"Exception: 0x00000000\n");
        assert_eq!(&format_exception(0xDEAD_BEEF), b"Exception: 0xDEADBEEF\n");
    }

    #[test]
    fn exception_reports_are_discovered() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("0000000000001-42-exception.txt");
        fs::write(&file, "Oxel 0.1.0 (abc)\nWindows 11 (build 26100) (x86_64)\nException: 0xC0000005\n").unwrap();
        let found = reports(dir.path());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, file);
        assert!(found[0].text.contains("Exception: 0xC0000005\n"));
    }
}
