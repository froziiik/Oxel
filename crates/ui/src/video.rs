//! macOS' own player for video and sound, which lies over the window. Windows and Linux use `crates/media`.

use gpui_kit::{Bounds, Pixels, Window};

/// Plays until it is dropped.
pub struct Video {
    view: objc2::rc::Retained<objc2_av_kit::AVPlayerView>,
}

impl Video {
    /// `None` if there is no window to show it in.
    pub fn play(url: &str, window: &Window) -> Option<Self> {
        use objc2::MainThreadMarker;
        use objc2_app_kit::NSView;
        use objc2_av_foundation::AVPlayer;
        use objc2_av_kit::AVPlayerView;
        use objc2_foundation::{NSString, NSURL};
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};

        let main = MainThreadMarker::new()?;
        if !url.starts_with("https://") && !url.starts_with("file://") {
            return None;
        }
        let window_handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(handle) = window_handle.as_raw() else {
            return None;
        };
        let url = NSURL::URLWithString(&NSString::from_str(url))?;
        // SAFETY: This is the main thread, and `window_handle` keeps the window view valid.
        unsafe {
            let parent: &NSView = handle.ns_view.cast().as_ref();
            let player = AVPlayer::playerWithURL(&url, main);
            let view = AVPlayerView::new(main);
            view.setPlayer(Some(&player));
            parent.addSubview(&view);
            player.play();
            Some(Self { view })
        }
    }

    pub fn place(&self, bounds: Bounds<Pixels>) {
        use objc2_foundation::{NSPoint, NSRect, NSSize};
        // SAFETY: Views belong to the main thread, and so does this struct, which can't be sent.
        let Some(parent) = (unsafe { self.view.superview() }) else { return };
        let (width, height) = (f64::from(bounds.size.width), f64::from(bounds.size.height));
        let top = f64::from(bounds.origin.y);
        let y = if parent.isFlipped() { top } else { parent.bounds().size.height - top - height };
        let frame = NSRect::new(NSPoint::new(f64::from(bounds.origin.x), y), NSSize::new(width, height));
        if self.view.frame() != frame {
            self.view.setFrame(frame);
        }
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        // SAFETY: As above.
        unsafe {
            if let Some(player) = self.view.player() {
                player.pause();
            }
            self.view.setPlayer(None);
        }
        self.view.removeFromSuperview();
    }
}
