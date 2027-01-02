//! The first picture of a video. macOS uses AVFoundation, Windows and Linux `crates/media`.

/// A picture as PNG, with its width and height in pixels.
pub(crate) type Frame = (Vec<u8>, f32, f32);

/// The longest side of the picture.
#[cfg(target_os = "macos")]
const SIDE: f64 = 1440.;

#[cfg(target_os = "macos")]
pub(crate) fn first_frame(url: &str) -> Result<Frame, String> {
    use objc2::{AnyThread, rc::autoreleasepool};
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    use objc2_av_foundation::{AVAssetImageGenerator, AVURLAsset};
    use objc2_core_foundation::CGSize;
    use objc2_core_graphics::CGImage;
    use objc2_core_media::CMTime;
    use objc2_foundation::{NSDictionary, NSString, NSURL};

    autoreleasepool(|_| {
        let url = NSURL::URLWithString(&NSString::from_str(url)).ok_or("its address is wrong")?;
        // SAFETY: These are plain calls of AVFoundation that any thread may make. The time that is
        // passed out may be null, and the picture is ours: it comes from a `copy` method.
        unsafe {
            let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
            let maker = AVAssetImageGenerator::initWithAsset(AVAssetImageGenerator::alloc(), &asset);
            maker.setAppliesPreferredTrackTransform(true);
            maker.setMaximumSize(CGSize::new(SIDE, SIDE));
            #[expect(deprecated, reason = "the new one needs a callback, and this has a thread of its own")]
            let image = maker
                .copyCGImageAtTime_actualTime_error(CMTime::new(0, 1), std::ptr::null_mut())
                .map_err(|_| "macOS can't read it".to_string())?;
            let size = (CGImage::width(Some(&image)) as f32, CGImage::height(Some(&image)) as f32);
            let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
            let png = bitmap
                .representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
                .ok_or("its first picture can't be saved")?;
            Ok((png.to_vec(), size.0, size.1))
        }
    })
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn first_frame(url: &str) -> Result<Frame, String> {
    report::crash::try_decode(|| media::first_frame(url)).ok_or("the video is damaged")?
}
