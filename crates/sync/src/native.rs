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

#[cfg(any(not(target_os = "macos"), test))]
mod pdf {
    use hayro::{
        PixmapSettings, RenderCache, RenderSettings,
        hayro_interpret::{
            BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps, InterpreterCache,
            InterpreterSettings, SoftMask, font::GlyphRun, hayro_cmap::BfString, interpret_page, util::TransformExt,
        },
        hayro_syntax::{LoadPdfError, Pdf},
        kurbo::{BezPath, Point, Rect},
        vello_cpu::color::palette::css::WHITE,
    };

    use super::*;

    /// The widest or tallest rendered page raster in pixels.
    const MAX_PAGE_SIDE: f32 = 16_384.;
    /// Cap text extracted from a single page so pathological PDFs can't exhaust memory.
    const MAX_PAGE_TEXT_BYTES: usize = 4 * 1024 * 1024;

    fn open(file: &Path) -> Result<Pdf, String> {
        let bytes = std::fs::read(file).map_err(|_| "This PDF is damaged.".to_string())?;
        Pdf::new(bytes).map_err(|err| match err {
            LoadPdfError::Decryption(_) => "This PDF needs a password.".into(),
            LoadPdfError::Invalid => "This PDF is damaged.".into(),
        })
    }

    pub fn pdf_pages(file: &Path) -> Result<Vec<PageSize>, String> {
        let document = open(file)?;
        let pages: Vec<PageSize> =
            document.pages().iter().take(MAX_PAGES).map(|page| page.render_dimensions()).collect();
        if pages.is_empty() { Err("This PDF has no pages.".into()) } else { Ok(pages) }
    }

    pub fn pdf_page(file: &Path, page: usize, width: f32) -> Result<Vec<u8>, String> {
        if !width.is_finite() || width <= 0. {
            return Err("This page can't be drawn.".into());
        }
        let document = open(file)?;
        let page = document.pages().get(page).ok_or("This page is missing.")?;
        let (page_w, page_h) = page.render_dimensions();
        if !page_w.is_finite() || !page_h.is_finite() || page_w <= 0. || page_h <= 0. {
            return Err("This page can't be drawn.".into());
        }
        let mut scale = (width / page_w).min(width * 20. / page_h);
        if !scale.is_finite() || scale <= 0. {
            return Err("This page can't be drawn.".into());
        }
        scale = scale.min(MAX_PAGE_SIDE / page_w).min(MAX_PAGE_SIDE / page_h);
        let pixels = ((page_w * scale) as u64).saturating_mul((page_h * scale) as u64);
        if pixels == 0 {
            return Err("This page can't be drawn.".into());
        }
        if pixels > MAX_PIXELS {
            scale *= (MAX_PIXELS as f64 / pixels as f64).sqrt() as f32;
        }
        if (page_w * scale) as u16 == 0 || (page_h * scale) as u16 == 0 {
            return Err("This page can't be drawn.".into());
        }
        let cache = RenderCache::new();
        let pixmap = hayro::render(
            page,
            &cache,
            &InterpreterSettings::default(),
            &RenderSettings::default(),
            &PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE },
        );
        pixmap.into_png().map_err(|_| "This page can't be drawn.".into())
    }

    struct TextCollector {
        text: String,
        prev_end_x: Option<f64>,
        prev_y: Option<f64>,
    }

    impl TextCollector {
        fn push_sep(&mut self, sep: char) {
            if !self.text.is_empty() && !self.text.ends_with(char::is_whitespace) {
                self.text.push(sep);
            }
        }
    }

    impl Device<'_> for TextCollector {
        fn draw_path(&mut self, _: &BezPath, _: DrawProps<'_>, _: &DrawMode) {}
        fn push_clip_path(&mut self, _: &ClipPath) {}
        fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'_>>, _: BlendMode, _: bool, _: bool) {}
        fn draw_image(&mut self, _: Image<'_, '_>, _: ImageDrawProps<'_>) {}
        fn pop_clip(&mut self) {}
        fn pop_transparency_group(&mut self) {}

        fn draw_glyph_run(&mut self, glyph_run: &GlyphRun<'_, '_>, props: DrawProps<'_>, _: &DrawMode) {
            for glyph in glyph_run.glyphs() {
                if self.text.len() >= MAX_PAGE_TEXT_BYTES {
                    return;
                }
                let Some(unicode) = glyph.as_unicode() else { continue };
                let transform = props.transform * glyph.transform();
                let origin = transform * Point::ZERO;
                let coeffs = transform.as_coeffs();
                // `glyph.transform()` scales by `1 / UNITS_PER_EM` (1000), so multiply back to page points.
                let em = (coeffs[0].hypot(coeffs[1]).max(coeffs[2].hypot(coeffs[3])) * 1000.0).max(1.0);
                if let (Some(prev_x), Some(prev_y)) = (self.prev_end_x, self.prev_y) {
                    if (origin.y - prev_y).abs() > em * 0.5 {
                        self.push_sep('\n');
                    } else if origin.x - prev_x > em * 1.05 {
                        self.push_sep(' ');
                    }
                }
                match unicode {
                    BfString::Char(ch) => self.text.push(ch),
                    BfString::String(s) => self.text.push_str(&s),
                }
                self.prev_end_x = Some(origin.x);
                self.prev_y = Some(origin.y);
            }
        }
    }

    pub fn pdf_text(file: &Path, page: usize) -> String {
        let Ok(document) = open(file) else { return String::new() };
        let Some(page) = document.pages().get(page) else { return String::new() };
        let (w, h) = page.render_dimensions();
        if !w.is_finite() || !h.is_finite() || w <= 0. || h <= 0. {
            return String::new();
        }
        let cache = InterpreterCache::new();
        let mut ctx = Context::new(
            page.initial_transform(true).to_kurbo(),
            Rect::new(0.0, 0.0, f64::from(w), f64::from(h)),
            &cache,
            page.xref(),
            InterpreterSettings::default(),
        );
        let mut collector = TextCollector { text: String::new(), prev_end_x: None, prev_y: None };
        interpret_page(page, &mut ctx, &mut collector);
        collector.text
    }
}

#[cfg(not(target_os = "macos"))]
mod mac {
    use super::*;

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

    pub fn pdf_pages(file: &Path) -> Result<Vec<PageSize>, String> {
        pdf::pdf_pages(file)
    }

    pub fn pdf_page(file: &Path, page: usize, width: f32) -> Result<Vec<u8>, String> {
        pdf::pdf_page(file, page, width)
    }

    pub fn pdf_text(file: &Path, page: usize) -> String {
        pdf::pdf_text(file, page)
    }
}

/// A picture of a kind that only the system knows, as PNG.
pub fn system_picture(bytes: &[u8]) -> Option<Vec<u8>> {
    report::crash::try_decode(|| mac::picture(bytes)).flatten()
}

/// The sizes of all pages of a PDF, or why it can't be read.
pub fn pdf_pages(file: &Path) -> Result<Vec<PageSize>, String> {
    let pages = report::crash::try_decode(|| mac::pdf_pages(file)).ok_or("This PDF is damaged.")??;
    if pages.iter().any(|&(w, h)| !w.is_finite() || !h.is_finite() || w <= 0. || h <= 0. || h / w > 1000.) {
        return Err("This PDF has invalid page dimensions.".into());
    }
    Ok(pages)
}

/// A page as PNG, about `width` pixels wide.
pub fn pdf_page(file: &Path, page: usize, width: f32) -> Result<Vec<u8>, String> {
    report::crash::try_decode(|| mac::pdf_page(file, page, width)).ok_or("This page can’t be drawn.")?
}

pub fn pdf_text(file: &Path, page: usize) -> String {
    report::crash::try_decode(|| mac::pdf_text(file, page)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const AVIF: &[u8] = include_bytes!("../../testkit/src/demo/samples/pad.avif");
    const PDF: &[u8] = include_bytes!("../../testkit/src/demo/samples/flight-plan.pdf");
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

    #[test]
    fn empty_broken_and_password_protected_documents_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("test.pdf");
        for (kids, extra, encrypt) in [
            ("", "", ""),
            ("3 0 R", "", ""),
            (
                "3 0 R",
                "3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >> endobj\n4 0 obj << /Filter /Standard /V 1 /R 2 /P -4 /O (12345678901234567890123456789012) /U (12345678901234567890123456789012) >> endobj",
                "/Encrypt 4 0 R /ID [<01234567><01234567>]",
            ),
        ] {
            let count = usize::from(!kids.is_empty());
            let mut body = format!(
                "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Count {count} /Kids [{kids}] >> endobj\n{extra}\n"
            );
            let xref = body.len();
            let mut table = String::from("xref\n0 5\n0000000000 65535 f \n");
            for id in 1..=4 {
                if let Some(offset) = body.find(&format!("{id} 0 obj")) {
                    table.push_str(&format!("{offset:010} 00000 n \n"));
                } else {
                    table.push_str("0000000000 00000 f \n");
                }
            }
            body.push_str(&format!("{table}trailer\n<< /Root 1 0 R /Size 5 {encrypt} >>\nstartxref\n{xref}\n%%EOF"));
            std::fs::write(&file, body).unwrap();
            if !encrypt.is_empty() {
                assert!(pdf::pdf_pages(&file).unwrap_err().contains("password"));
            } else if kids.is_empty() {
                assert!(pdf::pdf_pages(&file).is_err());
            } else {
                assert!(pdf::pdf_page(&file, 0, 200.).is_err());
            }
        }
    }

    #[test]
    fn portable_pdf_has_pages_and_text() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.pdf");
        std::fs::write(&file, PDF).unwrap();
        let pages = pdf::pdf_pages(&file).unwrap();
        assert_eq!(pages.len(), 3);
        assert!(pages.iter().all(|(w, h)| *w > 100. && *h > 100.));
        let png = pdf::pdf_page(&file, 1, 600.).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        let size = imagesize::blob_size(&png).unwrap();
        assert!((500..=1300).contains(&size.width), "{size:?}");
        let text = pdf::pdf_text(&file, 0);
        assert!(text.contains("Flight plan"), "extracted text: {text:?}");
        assert!(pdf::pdf_page(&file, 9, 600.).is_err());
        assert!(pdf::pdf_page(&file, 0, 0.).is_err());
        assert!(pdf::pdf_page(&file, 0, f32::NAN).is_err());
        assert!(pdf::pdf_text(&file, 9).is_empty());
    }

    #[test]
    fn what_is_cut_off_is_refused_and_harms_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.pdf");
        for part in 0..12 {
            std::fs::write(&file, &PDF[..PDF.len() * part / 12]).unwrap();
            if let Ok(pages) = pdf_pages(&file) {
                (0..pages.len()).for_each(|page| drop((pdf_page(&file, page, 200.), pdf_text(&file, page))));
            }
            if let Ok(pages) = pdf::pdf_pages(&file) {
                (0..pages.len()).for_each(|page| drop((pdf::pdf_page(&file, page, 200.), pdf::pdf_text(&file, page))));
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
