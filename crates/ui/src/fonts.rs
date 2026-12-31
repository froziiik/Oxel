//! Installed font families: discovered once off the main thread, with fixed-width detection.

use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{App, Global, SharedString, TextSystem};

/// One installed font family on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontFamily {
    pub name: SharedString,
    pub fixed_width: bool,
}

type OnReady = Box<dyn FnOnce(&mut App)>;

enum State {
    Loading(Vec<OnReady>),
    Ready { fonts: Arc<Vec<FontFamily>>, elapsed: Duration },
}

struct Catalog(State);
impl Global for Catalog {}

/// The display name of the built-in interface font.
pub fn default_ui_label() -> &'static str {
    if cfg!(target_os = "macos") { "SF Pro" } else { "System UI" }
}

/// The display name of the built-in code font.
pub fn default_code_label() -> &'static str {
    default_code_font()
}

/// Linux has no code font that is always there: see `usual_code_font`.
pub fn default_code_font() -> &'static str {
    if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(windows) {
        "Consolas"
    } else {
        "DejaVu Sans Mono"
    }
}

/// The code font when none is chosen. On Linux it's the first of the usual ones that is installed, or any other of
/// one width, once the fonts are known.
pub fn usual_code_font(cx: &App) -> SharedString {
    match catalog(cx) {
        Some(fonts) if cfg!(not(any(target_os = "macos", windows))) => first_code_font(&fonts),
        _ => default_code_font().into(),
    }
}

fn first_code_font(fonts: &[FontFamily]) -> SharedString {
    let usual = ["DejaVu Sans Mono", "Adwaita Mono", "Noto Sans Mono", "Ubuntu Mono", "Liberation Mono", "Hack"];
    let name = usual.into_iter().find_map(|name| fonts.iter().find(|f| f.name == name));
    let name = name.or_else(|| fonts.iter().find(|f| f.fixed_width));
    name.map_or_else(|| default_code_font().into(), |f| f.name.clone())
}

/// The loaded font catalog, if discovery has finished.
pub fn catalog(cx: &App) -> Option<Arc<Vec<FontFamily>>> {
    match cx.try_global::<Catalog>() {
        Some(Catalog(State::Ready { fonts, .. })) => Some(fonts.clone()),
        _ => None,
    }
}

/// How long font discovery took, once finished.
pub fn discovery_elapsed(cx: &App) -> Option<Duration> {
    match cx.try_global::<Catalog>() {
        Some(Catalog(State::Ready { elapsed, .. })) => Some(*elapsed),
        _ => None,
    }
}

/// Whether `name` is installed on this machine. `None` while the list is still loading.
pub fn is_installed(name: &str, cx: &App) -> Option<bool> {
    // macOS keeps its own fonts, which start with a dot, out of the list.
    if name.is_empty() || name.starts_with('.') {
        return Some(true);
    }
    let fonts = catalog(cx)?;
    let name = name.to_lowercase();
    Some(fonts.iter().any(|f| f.name.to_lowercase() == name))
}

/// Returns `name` if it is set and known not to be installed.
pub fn missing<'a>(chosen: Option<&'a str>, cx: &App) -> Option<&'a str> {
    let name = chosen.filter(|s| !s.is_empty())?;
    (is_installed(name, cx) == Some(false)).then_some(name)
}

/// Resolves a configured font family, falling back to `default` when unset or not installed.
pub fn resolve(chosen: Option<&str>, default: SharedString, cx: &App) -> SharedString {
    match chosen.filter(|s| !s.is_empty()) {
        Some(name) if is_installed(name, cx) != Some(false) => SharedString::from(name.to_string()),
        _ => default,
    }
}

/// Replaces the installed font list directly. Intended for tests where the test text system has no fonts.
pub fn set_installed(fonts: Vec<FontFamily>, cx: &mut App) {
    let waiters = if cx.has_global::<Catalog>() {
        match &mut cx.global_mut::<Catalog>().0 {
            State::Loading(waiters) => std::mem::take(waiters),
            State::Ready { .. } => vec![],
        }
    } else {
        vec![]
    };
    cx.set_global(Catalog(State::Ready { fonts: Arc::new(fonts), elapsed: Duration::ZERO }));
    for notify in waiters {
        notify(cx);
    }
}

/// Starts font discovery once on the background executor, calling `on_ready` when finished.
pub fn load(cx: &mut App, on_ready: impl FnOnce(&mut App) + 'static) {
    if cx.has_global::<Catalog>() {
        match &mut cx.global_mut::<Catalog>().0 {
            State::Ready { .. } => {
                cx.defer(on_ready);
                return;
            }
            State::Loading(waiters) => {
                waiters.push(Box::new(on_ready));
                return;
            }
        }
    }
    cx.set_global(Catalog(State::Loading(vec![Box::new(on_ready)])));
    let text_system = cx.text_system().clone();
    cx.spawn(async move |cx| {
        let (fonts, elapsed) = cx.background_executor().spawn(async move { discover(&text_system) }).await;
        cx.update(|cx| {
            // Do not overwrite a catalog that a test installed while this ran.
            let waiters = if cx.has_global::<Catalog>() {
                match &mut cx.global_mut::<Catalog>().0 {
                    State::Loading(waiters) => std::mem::take(waiters),
                    State::Ready { .. } => return,
                }
            } else {
                return;
            };
            cx.set_global(Catalog(State::Ready { fonts: Arc::new(fonts), elapsed }));
            for notify in waiters {
                notify(cx);
            }
        });
    })
    .detach();
}

/// Queries the text system for installed font family names and fixed-width traits.
pub fn discover(text_system: &TextSystem) -> (Vec<FontFamily>, Duration) {
    let start = Instant::now();
    let names = text_system.all_font_names();
    let mono = fixed_width_families(text_system, &names);
    let mut fonts: Vec<FontFamily> = names
        .into_iter()
        .filter(|name| !name.is_empty() && !name.starts_with('.'))
        .map(|name| {
            let fixed_width = mono.contains(&name);
            FontFamily { name: name.into(), fixed_width }
        })
        .collect();
    fonts.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name)));
    fonts.dedup_by(|a, b| a.name == b.name);
    (fonts, start.elapsed())
}

#[cfg(target_os = "macos")]
fn fixed_width_families(_text_system: &TextSystem, _names: &[String]) -> HashSet<String> {
    macos_monospace_families()
}

#[cfg(any(target_os = "linux", windows))]
fn fixed_width_families(_text_system: &TextSystem, _names: &[String]) -> HashSet<String> {
    // Resolving a family in GPUI keeps every face mapped for the rest of the
    // process. Use a short-lived metadata index instead of measuring glyphs.
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    db.faces()
        .filter(|face| face.monospaced)
        .flat_map(|face| face.families.iter().map(|(name, _)| name.clone()))
        .collect()
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn fixed_width_families(text_system: &TextSystem, names: &[String]) -> HashSet<String> {
    names
        .iter()
        .filter(|name| !name.starts_with('.') && is_fixed_width_by_advance(text_system, name))
        .cloned()
        .collect()
}

/// Measures `'i'` and `'m'` advances in `family` to test whether it is fixed-width.
#[cfg(any(not(target_os = "macos"), test))]
pub fn is_fixed_width_by_advance(text_system: &TextSystem, family: &str) -> bool {
    let id = text_system.resolve_font(&gpui_kit::font(family.to_string()));
    let Ok(i) = text_system.advance(id, gpui_kit::px(14.), 'i') else { return false };
    let Ok(m) = text_system.advance(id, gpui_kit::px(14.), 'm') else { return false };
    i.width > gpui_kit::px(0.) && (f32::from(i.width) - f32::from(m.width)).abs() < 0.5
}

/// Reads CoreText's monospace trait bit across available font descriptors without loading glyph tables.
#[cfg(target_os = "macos")]
fn macos_monospace_families() -> HashSet<String> {
    use std::ffi::{CStr, c_char, c_void};

    type CFTypeRef = *const c_void;
    type CFArrayRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFNumberRef = *const c_void;
    type CTFontCollectionRef = *const c_void;
    type CTFontDescriptorRef = *const c_void;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_SINT64_TYPE: isize = 4;
    const K_CT_FONT_MONO_SPACE_TRAIT: u64 = 1 << 10;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: CFTypeRef);
        fn CFArrayGetCount(arr: CFArrayRef) -> isize;
        fn CFArrayGetValueAtIndex(arr: CFArrayRef, idx: isize) -> CFTypeRef;
        fn CFDictionaryGetValue(dict: CFDictionaryRef, key: CFTypeRef) -> CFTypeRef;
        fn CFNumberGetValue(num: CFNumberRef, the_type: isize, value_ptr: *mut c_void) -> u8;
        fn CFStringGetCStringPtr(s: CFStringRef, encoding: u32) -> *const c_char;
        fn CFStringGetCString(s: CFStringRef, buf: *mut c_char, buf_size: isize, encoding: u32) -> u8;
        fn CFStringGetLength(s: CFStringRef) -> isize;
        fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    }

    #[link(name = "CoreText", kind = "framework")]
    unsafe extern "C" {
        static kCTFontFamilyNameAttribute: CFStringRef;
        static kCTFontTraitsAttribute: CFStringRef;
        static kCTFontSymbolicTrait: CFStringRef;
        fn CTFontCollectionCreateFromAvailableFonts(options: CFDictionaryRef) -> CTFontCollectionRef;
        fn CTFontCollectionCreateMatchingFontDescriptors(collection: CTFontCollectionRef) -> CFArrayRef;
        fn CTFontDescriptorCopyAttribute(descriptor: CTFontDescriptorRef, attribute: CFStringRef) -> CFTypeRef;
    }

    unsafe fn cf_string_to_rust(s: CFStringRef) -> Option<String> {
        if s.is_null() {
            return None;
        }
        let ptr = unsafe { CFStringGetCStringPtr(s, K_CF_STRING_ENCODING_UTF8) };
        if !ptr.is_null() {
            return unsafe { CStr::from_ptr(ptr) }.to_str().ok().map(String::from);
        }
        let len = unsafe { CFStringGetLength(s) };
        let max = unsafe { CFStringGetMaximumSizeForEncoding(len, K_CF_STRING_ENCODING_UTF8) } + 1;
        if max <= 1 {
            return None;
        }
        let mut buf = vec![0u8; max as usize];
        let ok = unsafe { CFStringGetCString(s, buf.as_mut_ptr().cast(), max, K_CF_STRING_ENCODING_UTF8) };
        if ok == 0 {
            return None;
        }
        CStr::from_bytes_until_nul(&buf).ok()?.to_str().ok().map(String::from)
    }

    let mut mono = HashSet::new();
    unsafe {
        let collection = CTFontCollectionCreateFromAvailableFonts(std::ptr::null());
        if collection.is_null() {
            return mono;
        }
        let descriptors = CTFontCollectionCreateMatchingFontDescriptors(collection);
        CFRelease(collection);
        if descriptors.is_null() {
            return mono;
        }
        let count = CFArrayGetCount(descriptors);
        for i in 0..count {
            let desc = CFArrayGetValueAtIndex(descriptors, i);
            if desc.is_null() {
                continue;
            }
            let traits = CTFontDescriptorCopyAttribute(desc, kCTFontTraitsAttribute);
            if traits.is_null() {
                continue;
            }
            let sym = CFDictionaryGetValue(traits, kCTFontSymbolicTrait);
            let mut bits: i64 = 0;
            let is_mono = !sym.is_null()
                && CFNumberGetValue(sym, K_CF_NUMBER_SINT64_TYPE, (&raw mut bits).cast()) != 0
                && (bits as u64 & K_CT_FONT_MONO_SPACE_TRAIT) != 0;
            CFRelease(traits);
            if !is_mono {
                continue;
            }
            let family = CTFontDescriptorCopyAttribute(desc, kCTFontFamilyNameAttribute);
            if !family.is_null() {
                if let Some(name) = cf_string_to_rust(family)
                    && !name.starts_with('.')
                {
                    mono.insert(name);
                }
                CFRelease(family);
            }
        }
        CFRelease(descriptors);
    }
    mono
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn a_linux_without_the_usual_code_fonts_gets_one_of_one_width() {
        let font = |name: &'static str, fixed_width| FontFamily { name: name.into(), fixed_width };
        assert_eq!(first_code_font(&[font("Arial", false), font("Odd Mono", true)]), "Odd Mono");
        assert_eq!(first_code_font(&[font("Odd Mono", true), font("Noto Sans Mono", true)]), "Noto Sans Mono");
        assert_eq!(first_code_font(&[]), default_code_font());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_finds_menlo_as_monospace_and_helvetica_as_proportional() {
        let start = Instant::now();
        let mono = macos_monospace_families();
        let elapsed = start.elapsed();
        assert!(mono.contains("Menlo"), "expected Menlo in monospace set ({} families in {elapsed:?})", mono.len());
        assert!(!mono.contains("Helvetica"), "Helvetica should not be monospace");
    }

    #[gpui_kit::test]
    fn missing_font_resolves_to_default(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            set_installed(
                vec![
                    FontFamily { name: "Helvetica".into(), fixed_width: false },
                    FontFamily { name: "Menlo".into(), fixed_width: true },
                ],
                cx,
            );
            assert_eq!(is_installed("Helvetica", cx), Some(true));
            assert_eq!(is_installed("NoSuchFont", cx), Some(false));
            assert_eq!(missing(Some("menlo"), cx), None);
            assert_eq!(missing(Some(".SF NS Mono"), cx), None);
            assert_eq!(missing(Some("NoSuchFont"), cx), Some("NoSuchFont"));
            assert_eq!(missing(Some("Helvetica"), cx), None);
            assert_eq!(missing(None, cx), None);
            assert_eq!(resolve(Some("NoSuchFont"), ".SystemUIFont".into(), cx), SharedString::from(".SystemUIFont"));
            assert_eq!(resolve(Some("Helvetica"), ".SystemUIFont".into(), cx), SharedString::from("Helvetica"));
            assert_eq!(resolve(None, "Menlo".into(), cx), SharedString::from("Menlo"));
        });
    }
}
