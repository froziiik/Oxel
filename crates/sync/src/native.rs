//! PDF rendering & text search, and pictures such as HEIC and AVIF.
//! Every function takes a while, so none belongs on the main thread.

use std::path::Path;

/// The most pages of a PDF that are listed.
pub const MAX_PAGES: usize = 5_000;

/// The most pixels of a picture.
const MAX_PIXELS: u64 = 100_000_000;

/// Width and height of a page in points.
pub type PageSize = (f32, f32);

#[cfg(any(not(target_os = "macos"), test))]
fn rgba_to_png(width: u32, height: u32, rgba: Vec<u8>) -> Option<Vec<u8>> {
    let pixels = u64::from(width).checked_mul(u64::from(height))?;
    if pixels == 0 || pixels > MAX_PIXELS {
        return None;
    }
    let image = image::RgbaImage::from_raw(width, height, rgba)?;
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

#[cfg(any(not(target_os = "macos"), test))]
mod avif {
    use super::*;

    pub fn picture(bytes: &[u8]) -> Option<Vec<u8>> {
        if !oxideav_avif::probe(bytes) {
            return None;
        }
        let info = oxideav_avif::info(bytes).ok()?;
        let pixels = u64::from(info.width).checked_mul(u64::from(info.height))?;
        if pixels == 0 || pixels > MAX_PIXELS {
            return None;
        }
        let mut opts = oxideav_avif::DecodeOptions::default();
        opts.max_pixels = Some(MAX_PIXELS);
        let decoded = oxideav_avif::decode_with(bytes, &opts).ok()?;
        let (width, height) = (decoded.width(), decoded.height());
        let actual = u64::from(width).checked_mul(u64::from(height))?;
        if actual == 0 || actual > MAX_PIXELS {
            return None;
        }
        rgba_to_png(width, height, decoded.to_rgba8())
    }
}

#[cfg(target_os = "windows")]
mod wic {
    use windows::Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        Graphics::Imaging::{
            CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICImagingFactory, WICBitmapDitherTypeNone,
            WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
        },
        System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize},
    };

    use super::*;

    struct ComGuard(bool);

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: Matches the successful CoInitializeEx on this thread after all COM objects are dropped.
                unsafe { CoUninitialize() };
            }
        }
    }

    /// Decodes any image format supported by Windows Imaging Component (including HEIC when the
    /// Windows HEIF Image Extensions are installed).
    pub fn picture(bytes: &[u8]) -> Option<Vec<u8>> {
        if bytes.is_empty() || u32::try_from(bytes.len()).is_err() {
            return None;
        }
        // SAFETY: Worker-thread COM initialization with an RAII guard declared before all COM interfaces.
        let _com = unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            if hr.is_ok() {
                ComGuard(true)
            } else if hr == RPC_E_CHANGED_MODE {
                ComGuard(false)
            } else {
                return None;
            }
        };
        // SAFETY: All COM interfaces are created and used exclusively on this thread and dropped before `_com`.
        unsafe {
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let stream = factory.CreateStream().ok()?;
            stream.InitializeFromMemory(bytes).ok()?;
            let decoder =
                factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
            let frame = decoder.GetFrame(0).ok()?;
            let (mut width, mut height) = (0u32, 0u32);
            frame.GetSize(&mut width, &mut height).ok()?;
            let pixels = u64::from(width).checked_mul(u64::from(height))?;
            if pixels == 0 || pixels > MAX_PIXELS {
                return None;
            }
            let stride = width.checked_mul(4)?;
            let len = usize::try_from(u64::from(stride).checked_mul(u64::from(height))?).ok()?;
            let converter = factory.CreateFormatConverter().ok()?;
            converter
                .Initialize(
                    &frame,
                    &GUID_WICPixelFormat32bppRGBA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .ok()?;
            let mut rgba = Vec::new();
            rgba.try_reserve_exact(len).ok()?;
            rgba.resize(len, 0);
            converter.CopyPixels(std::ptr::null(), stride, &mut rgba).ok()?;
            rgba_to_png(width, height, rgba)
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::{
        AnyThread,
        rc::{Retained, autoreleasepool},
    };
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    use objc2_core_foundation::CGSize;
    use objc2_foundation::{NSData, NSDictionary, NSString, NSURL};
    use objc2_pdf_kit::{PDFDisplayBox, PDFDocument};

    use super::*;

    fn png(bitmap: &NSBitmapImageRep) -> Option<Vec<u8>> {
        // SAFETY: A plain call with an empty dictionary.
        let data =
            unsafe { bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) };
        Some(data?.to_vec())
    }

    pub fn picture(bytes: &[u8]) -> Option<Vec<u8>> {
        autoreleasepool(|_| {
            let bitmap = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(bytes))?;
            let pixels = bitmap.pixelsWide().checked_mul(bitmap.pixelsHigh())?;
            (pixels > 0 && pixels as u64 <= MAX_PIXELS).then(|| png(&bitmap))?
        })
    }

    /// Opened anew each time: a document may only be used by one thread, and opening reads just its directory.
    fn open(file: &Path) -> Result<Retained<PDFDocument>, String> {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&file.to_string_lossy()));
        // SAFETY: Plain calls on a document that only this thread has.
        unsafe {
            let document = PDFDocument::initWithURL(PDFDocument::alloc(), &url).ok_or("This PDF is damaged.")?;
            if document.isLocked() {
                return Err("This PDF needs a password.".into());
            }
            Ok(document)
        }
    }

    pub fn pdf_pages(file: &Path) -> Result<Vec<PageSize>, String> {
        autoreleasepool(|_| {
            let document = open(file)?;
            // SAFETY: As above.
            unsafe {
                let count = document.pageCount().min(MAX_PAGES);
                let mut pages = Vec::with_capacity(count);
                for i in 0..count {
                    let size = autoreleasepool(|_| {
                        let page = document.pageAtIndex(i)?;
                        let size = page.boundsForBox(PDFDisplayBox::CropBox).size;
                        let (w, h) = (size.width as f32, size.height as f32);
                        Some(if page.rotation() % 180 == 0 { (w, h) } else { (h, w) })
                    });
                    if let Some(size) = size {
                        pages.push(size);
                    }
                }
                if pages.is_empty() { Err("This PDF has no pages.".into()) } else { Ok(pages) }
            }
        })
    }

    pub fn pdf_page(file: &Path, page: usize, width: f32) -> Result<Vec<u8>, String> {
        autoreleasepool(|_| {
            let document = open(file)?;
            // SAFETY: As above.
            unsafe {
                let page = document.pageAtIndex(page).ok_or("This page is missing.")?;
                // It keeps the shape of the page.
                let size = CGSize::new(f64::from(width), f64::from(width) * 20.);
                let picture = page.thumbnailOfSize_forBox(size, PDFDisplayBox::CropBox);
                let data = picture.TIFFRepresentation().ok_or("This page can't be drawn.")?;
                let bitmap = NSBitmapImageRep::imageRepWithData(&data).ok_or("This page can't be drawn.")?;
                png(&bitmap).ok_or_else(|| "This page can't be drawn.".into())
            }
        })
    }

    pub fn pdf_text(file: &Path, page: usize) -> String {
        autoreleasepool(|_| {
            let Ok(document) = open(file) else { return String::new() };
            // SAFETY: As above.
            unsafe {
                document.pageAtIndex(page).and_then(|page| page.string()).map(|s| s.to_string()).unwrap_or_default()
            }
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod mac {
    use super::*;

    const ONLY: &str = "Oxel shows PDFs only on a Mac. Download it to read it.";

    pub fn picture(bytes: &[u8]) -> Option<Vec<u8>> {
        if let Some(png) = avif::picture(bytes) {
            return Some(png);
        }
        #[cfg(target_os = "windows")]
        if let Some(png) = wic::picture(bytes) {
            return Some(png);
        }
        None
    }

    pub fn pdf_pages(_: &Path) -> Result<Vec<PageSize>, String> {
        Err(ONLY.into())
    }

    pub fn pdf_page(_: &Path, _: usize, _: f32) -> Result<Vec<u8>, String> {
        Err(ONLY.into())
    }

    pub fn pdf_text(_: &Path, _: usize) -> String {
        String::new()
    }
}

/// A picture of a kind that only the system knows, as PNG.
pub fn system_picture(bytes: &[u8]) -> Option<Vec<u8>> {
    mac::picture(bytes)
}

/// The sizes of all pages of a PDF, or why it can't be read.
pub fn pdf_pages(file: &Path) -> Result<Vec<PageSize>, String> {
    mac::pdf_pages(file)
}

/// A page as PNG, about `width` pixels wide.
pub fn pdf_page(file: &Path, page: usize, width: f32) -> Result<Vec<u8>, String> {
    mac::pdf_page(file, page, width)
}

pub fn pdf_text(file: &Path, page: usize) -> String {
    mac::pdf_text(file, page)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AVIF: &[u8] = include_bytes!("../../testkit/src/demo/samples/pad.avif");
    #[cfg(target_os = "macos")]
    const PDF: &[u8] = include_bytes!("../../testkit/src/demo/samples/flight-plan.pdf");
    #[cfg(target_os = "macos")]
    const HEIC: &[u8] = include_bytes!("../../testkit/src/demo/samples/pad.heic");

    #[test]
    fn avif_becomes_png() {
        let png = avif::picture(AVIF).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        let size = imagesize::blob_size(&png).unwrap();
        assert!(size.width > 0 && size.height > 0);
        let via_system = system_picture(AVIF).unwrap();
        assert!(via_system.starts_with(b"\x89PNG"));
    }

    #[test]
    fn truncated_and_oversized_avif_is_refused() {
        for part in 0..12 {
            let _ = avif::picture(&AVIF[..AVIF.len() * part / 12]);
        }
        assert!(avif::picture(b"").is_none());
        assert!(avif::picture(b"not an avif").is_none());
        // Patch the `ispe` box dimensions (width, height) to exceed MAX_PIXELS (20_000 x 20_000 = 400M).
        let mut huge = AVIF.to_vec();
        if let Some(pos) = huge.windows(4).position(|w| w == b"ispe")
            && pos + 16 <= huge.len()
        {
            huge[pos + 8..pos + 12].copy_from_slice(&20_000u32.to_be_bytes());
            huge[pos + 12..pos + 16].copy_from_slice(&20_000u32.to_be_bytes());
            assert!(avif::picture(&huge).is_none());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_pdf_has_pages_and_text() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.pdf");
        std::fs::write(&file, PDF).unwrap();
        let pages = pdf_pages(&file).unwrap();
        assert_eq!(pages.len(), 3);
        assert!(pages.iter().all(|(w, h)| *w > 100. && *h > 100.));
        let png = pdf_page(&file, 1, 600.).unwrap();
        let size = imagesize::blob_size(&png).unwrap();
        assert!((500..=1300).contains(&size.width), "{size:?}");
        assert!(pdf_text(&file, 0).contains("Flight plan"));
        assert!(pdf_page(&file, 9, 600.).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn what_is_cut_off_is_refused_and_harms_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.pdf");
        for part in 0..12 {
            std::fs::write(&file, &PDF[..PDF.len() * part / 12]).unwrap();
            if let Ok(pages) = pdf_pages(&file) {
                (0..pages.len()).for_each(|page| drop((pdf_page(&file, page, 200.), pdf_text(&file, page))));
            }
            system_picture(&HEIC[..HEIC.len() * part / 12]);
        }
        assert!(system_picture(b"nothing").is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn heic_becomes_png() {
        let png = system_picture(HEIC).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
    }
}
