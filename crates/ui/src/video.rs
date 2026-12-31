//! Video and audio playback. macOS overlays `AVPlayerView`; Windows and Linux decode H.264 MP4/MOV video
//! into GPUI `RenderImage` frames and play audio via `rodio` (`symphonia`).

use gpui_kit::{Bounds, Pixels, Window};

/// Whether this platform uses a native window-overlay player (`AVPlayerView`).
pub const NATIVE_OVERLAY: bool = cfg!(target_os = "macos");

/// Plays until it is dropped.
pub struct Video {
    #[cfg(target_os = "macos")]
    view: objc2::rc::Retained<objc2_av_kit::AVPlayerView>,
}

#[cfg(target_os = "macos")]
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

#[cfg(target_os = "macos")]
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

#[cfg(not(target_os = "macos"))]
impl Video {
    pub fn play(_: &str, _: &Window) -> Option<Self> {
        None
    }

    pub fn place(&self, _: Bounds<Pixels>) {}
}

#[cfg(not(target_os = "macos"))]
pub use decode::{clamp_volume, format_time, seek_fraction_to_duration};
#[cfg(not(target_os = "macos"))]
pub use player::{MediaPlayer, PlayerState, WakeReceiver};

#[cfg(any(not(target_os = "macos"), test))]
mod decode {
    use std::{
        io::{Read, Seek},
        path::PathBuf,
        time::Duration,
    };

    use image::{Frame, RgbaImage, imageops};
    use openh264::formats::YUVSource;

    /// Hard safety bounds before allocating decoded RGBA/BGRA frame buffers.
    pub const MAX_DECODE_DIM: usize = 8192;
    pub const MAX_DECODE_PIXELS: usize = 33_554_432;

    /// Metadata extracted from an MP4 H.264 video track.
    pub struct H264TrackInfo {
        pub track_id: u32,
        pub timescale: u32,
        pub sample_count: u32,
        pub duration: Duration,
        pub nal_len_size: usize,
        pub config_annex_b: Vec<u8>,
        pub stts: Vec<(u32, u32)>,
        pub sync_samples: Option<Vec<u32>>,
    }

    /// Formats a playback timestamp as `M:SS` or `H:MM:SS`.
    pub fn format_time(duration: Duration) -> String {
        let total = duration.as_secs();
        let hours = total / 3600;
        let minutes = (total % 3600) / 60;
        let seconds = total % 60;
        if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
    }

    /// Converts a scrubber fraction in `0.0..=1.0` into a clamped `Duration`.
    pub fn seek_fraction_to_duration(fraction: f32, duration: Duration) -> Duration {
        if !fraction.is_finite() || duration.is_zero() {
            return Duration::ZERO;
        }
        let clamped = f64::from(fraction.clamp(0.0, 1.0));
        let secs = duration.as_secs_f64() * clamped;
        if !secs.is_finite() || secs <= 0.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(secs.min(duration.as_secs_f64()))
        }
    }

    /// Sanitizes user/UI volume values into `0.0..=1.0`.
    pub fn clamp_volume(volume: f32) -> f32 {
        if !volume.is_finite() { 1.0 } else { volume.clamp(0.0, 1.0) }
    }

    fn percent_decode(s: &str) -> Option<String> {
        let bytes = s.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                let hi = (*bytes.get(i + 1)? as char).to_digit(16)?;
                let lo = (*bytes.get(i + 2)? as char).to_digit(16)?;
                let byte = ((hi << 4) | lo) as u8;
                if byte == 0 {
                    return None;
                }
                out.push(byte);
                i += 3;
            } else {
                if bytes[i] == 0 {
                    return None;
                }
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8(out).ok()
    }

    pub fn file_path_from_url(url: &str) -> Option<PathBuf> {
        let rest = url.strip_prefix("file://")?;
        let path_part = if let Some(after_localhost) = rest.strip_prefix("localhost/") {
            format!("/{after_localhost}")
        } else if rest.starts_with('/') {
            rest.to_string()
        } else {
            return None;
        };
        let decoded = percent_decode(&path_part)?;
        if cfg!(windows) {
            let bytes = decoded.as_bytes();
            if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
                return Some(PathBuf::from(&decoded[1..]));
            }
        }
        Some(PathBuf::from(decoded))
    }

    /// Converts length-prefixed AVCC NAL units into Annex-B start-code delimited bytes.
    pub fn avcc_to_annex_b(sample: &[u8], nal_len_size: usize) -> Option<Vec<u8>> {
        if !(1..=4).contains(&nal_len_size) || sample.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(sample.len().saturating_add(16));
        let mut pos = 0;
        while pos < sample.len() {
            let len_end = pos.checked_add(nal_len_size)?;
            if len_end > sample.len() {
                return None;
            }
            let mut nal_len: usize = 0;
            for &b in &sample[pos..len_end] {
                nal_len = (nal_len << 8) | usize::from(b);
            }
            pos = len_end;
            let nal_end = pos.checked_add(nal_len)?;
            if nal_end > sample.len() {
                return None;
            }
            if nal_len > 0 {
                out.extend_from_slice(&[0, 0, 0, 1]);
                out.extend_from_slice(&sample[pos..nal_end]);
            }
            pos = nal_end;
        }
        (!out.is_empty()).then_some(out)
    }

    /// Validates frame dimensions and computes downscaled dimensions capped at `max_side`.
    pub fn scale_frame_dimensions(w: usize, h: usize, max_side: usize) -> Option<(u32, u32)> {
        let pixels = w.checked_mul(h)?;
        if w == 0 || h == 0 || w > MAX_DECODE_DIM || h > MAX_DECODE_DIM || pixels > MAX_DECODE_PIXELS {
            return None;
        }
        let longest = w.max(h);
        if max_side > 0 && longest > max_side {
            let scale = max_side as f64 / longest as f64;
            let nw = ((w as f64 * scale).round() as u32).max(1);
            let nh = ((h as f64 * scale).round() as u32).max(1);
            Some((nw, nh))
        } else {
            Some((u32::try_from(w).ok()?, u32::try_from(h).ok()?))
        }
    }

    /// Converts a decoded OpenH264 YUV frame into a GPUI-ready BGRA `image::Frame`.
    pub fn yuv_to_bgra_frame(yuv: &openh264::decoder::DecodedYUV<'_>, max_side: usize) -> Option<Frame> {
        let (w, h) = yuv.dimensions();
        let (target_w, target_h) = scale_frame_dimensions(w, h, max_side)?;
        let buf_len = w.checked_mul(h)?.checked_mul(4)?;
        let mut rgba = vec![0u8; buf_len];
        yuv.write_rgba8(&mut rgba);
        let img = RgbaImage::from_raw(u32::try_from(w).ok()?, u32::try_from(h).ok()?, rgba)?;
        let mut img = if img.width() != target_w || img.height() != target_h {
            imageops::resize(&img, target_w, target_h, imageops::FilterType::Triangle)
        } else {
            img
        };
        // GPUI's `RenderImage` expects BGRA channel order.
        for pixel in img.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Some(Frame::new(img))
    }

    /// Inspects an MP4 container for an H.264 video track and extracts its decoder configuration.
    pub fn probe_h264_track<R: Read + Seek>(mp4: &mp4::Mp4Reader<R>) -> Option<H264TrackInfo> {
        let mut found = None;
        for (&id, track) in mp4.tracks() {
            if track.track_type().ok() == Some(mp4::TrackType::Video)
                && track.media_type().ok() == Some(mp4::MediaType::H264)
            {
                found = Some((id, track));
                break;
            }
        }
        let (track_id, track) = found?;
        scale_frame_dimensions(track.width().into(), track.height().into(), 0)?;
        if track.timescale() == 0 || track.sample_count() == 0 {
            return None;
        }
        let avc1 = track.trak.mdia.minf.stbl.stsd.avc1.as_ref()?;
        let nal_len_size = usize::from((avc1.avcc.length_size_minus_one & 0x03) + 1);
        let mut config_annex_b = Vec::new();
        for sps in &avc1.avcc.sequence_parameter_sets {
            config_annex_b.extend_from_slice(&[0, 0, 0, 1]);
            config_annex_b.extend_from_slice(&sps.bytes);
        }
        for pps in &avc1.avcc.picture_parameter_sets {
            config_annex_b.extend_from_slice(&[0, 0, 0, 1]);
            config_annex_b.extend_from_slice(&pps.bytes);
        }
        let stts = track.trak.mdia.minf.stbl.stts.entries.iter().map(|e| (e.sample_count, e.sample_delta)).collect();
        let sync_samples = track.trak.mdia.minf.stbl.stss.as_ref().map(|s| s.entries.clone());
        let timescale = track.timescale().max(1);
        let duration = track.duration();
        let sample_count = track.sample_count();
        Some(H264TrackInfo {
            track_id,
            timescale,
            sample_count,
            duration,
            nal_len_size,
            config_annex_b,
            stts,
            sync_samples,
        })
    }

    /// Converts a sample's presentation timestamp in track ticks to a `Duration`, saturating on overflow.
    pub fn sample_pts(start_time: u64, timescale: u32) -> Duration {
        let scale = f64::from(timescale.max(1));
        Duration::try_from_secs_f64((start_time as f64) / scale).unwrap_or(Duration::MAX)
    }

    /// Finds the 1-indexed keyframe sample ID at or immediately before `target`.
    pub fn find_keyframe_sample(info: &H264TrackInfo, target: Duration) -> u32 {
        if info.sample_count == 0 {
            return 1;
        }
        let target_ticks = (target.as_secs_f64() * f64::from(info.timescale)).max(0.0) as u64;
        let mut sample_id: u32 = 1;
        let mut elapsed: u64 = 0;
        let mut target_sample: u32 = 1;
        'outer: for &(count, delta) in &info.stts {
            let delta = u64::from(delta);
            if delta == 0 {
                sample_id = sample_id.saturating_add(count);
                continue;
            }
            let span = u64::from(count).saturating_mul(delta);
            if elapsed.saturating_add(span) <= target_ticks {
                elapsed = elapsed.saturating_add(span);
                sample_id = sample_id.saturating_add(count);
                target_sample = sample_id.min(info.sample_count);
            } else {
                let offset = ((target_ticks.saturating_sub(elapsed)) / delta) as u32;
                target_sample = sample_id.saturating_add(offset).min(info.sample_count);
                break 'outer;
            }
        }
        let target_sample = target_sample.clamp(1, info.sample_count);
        match &info.sync_samples {
            Some(syncs) if !syncs.is_empty() => {
                let pos = syncs.partition_point(|&id| id <= target_sample);
                if pos == 0 { 1 } else { syncs[pos - 1].clamp(1, info.sample_count) }
            }
            _ => target_sample,
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod player {
    use std::{
        fs::File,
        io::{BufReader, Read, Write},
        path::{Path, PathBuf},
        sync::{Arc, Condvar, Mutex, PoisonError},
        thread,
        time::{Duration, Instant},
    };

    use gpui_kit::RenderImage;
    use openh264::decoder::Decoder;
    use rodio::{OutputStream, Sink, Source};

    use super::decode::{
        H264TrackInfo, avcc_to_annex_b, clamp_volume, file_path_from_url, find_keyframe_sample, probe_h264_track,
        sample_pts, yuv_to_bgra_frame,
    };

    /// Cap decoded playback frame longest side to keep per-frame GPU texture memory bounded (~3.6 MB at 1280x720).
    const MAX_PLAYBACK_SIDE: usize = 1280;
    /// Cap single H.264 sample allocations from untrusted containers.
    const MAX_SAMPLE_BYTES: usize = 16 << 20;

    /// Maximum remote media download size (100 MB, matching GitHub blob cap).
    const MAX_MEDIA_BYTES: u64 = 100 << 20;
    const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
    /// Cap fast-forward frames decoded during a single seek so seeking stays responsive.
    const MAX_SEEK_DECODE_STEPS: u32 = 300;
    /// Audio-only position refresh interval while playing.
    const AUDIO_TICK: Duration = Duration::from_millis(200);

    #[derive(Clone, Debug, PartialEq)]
    pub enum PlayerState {
        Loading,
        Ready {
            playing: bool,
            position: Duration,
            duration: Duration,
            has_video: bool,
            has_audio: bool,
            muted: bool,
            volume: f32,
            ended: bool,
        },
        Failed(String),
    }

    #[derive(Default)]
    struct Control {
        stop: bool,
        playing: bool,
        muted: bool,
        volume: f32,
        pending_seek: Option<Duration>,
        volume_dirty: bool,
        play_dirty: bool,
    }

    struct Shared {
        control: Mutex<Control>,
        wake_worker: Condvar,
        state: Mutex<PlayerState>,
        frame: Mutex<Option<Arc<RenderImage>>>,
    }

    impl Shared {
        fn lock_control(&self) -> std::sync::MutexGuard<'_, Control> {
            self.control.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn lock_state(&self) -> std::sync::MutexGuard<'_, PlayerState> {
            self.state.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn lock_frame(&self) -> std::sync::MutexGuard<'_, Option<Arc<RenderImage>>> {
            self.frame.lock().unwrap_or_else(PoisonError::into_inner)
        }
    }

    /// Wakes the UI entity whenever a new decoded video frame or state update is ready.
    pub type WakeReceiver = async_channel::Receiver<()>;

    /// Cross-platform built-in media player for Windows and Linux.
    /// Shuts down its worker thread, audio sink, and any temporary download on `Drop`.
    pub struct MediaPlayer {
        shared: Arc<Shared>,
    }

    impl MediaPlayer {
        /// Starts loading and playing `url` (`file://` or `https://`).
        /// Returns `None` for disallowed schemes.
        pub fn open(url: &str) -> Option<(Self, WakeReceiver)> {
            if !url.starts_with("https://") && !url.starts_with("file://") {
                return None;
            }
            let url = url.to_owned();
            Self::start(move |shared| acquire_source(&url, shared), AudioStream::open)
        }

        fn start(
            source: impl FnOnce(&Shared) -> Result<MediaSource, String> + Send + 'static,
            audio: fn(&Path) -> Option<AudioStream>,
        ) -> Option<(Self, WakeReceiver)> {
            let (tx, rx) = async_channel::bounded(1);
            let shared = Arc::new(Shared {
                control: Mutex::new(Control { playing: true, volume: 1.0, ..Control::default() }),
                wake_worker: Condvar::new(),
                state: Mutex::new(PlayerState::Loading),
                frame: Mutex::new(None),
            });
            let worker_shared = shared.clone();

            let spawned = thread::Builder::new().name("oxel-media".into()).spawn(move || {
                if report::crash::try_decode(|| run_worker(source(&worker_shared), audio, &worker_shared, &tx))
                    .is_none()
                {
                    publish_state(&worker_shared, &tx, PlayerState::Failed("This media file is damaged.".into()));
                }
            });
            if spawned.is_err() {
                return None;
            }
            Some((Self { shared }, rx))
        }

        pub fn state(&self) -> PlayerState {
            self.shared.lock_state().clone()
        }

        /// Takes the newest decoded video frame, if one arrived since the last call.
        pub fn take_frame(&self) -> Option<Arc<RenderImage>> {
            self.shared.lock_frame().take()
        }

        pub fn toggle_play(&self) {
            let mut ctrl = self.shared.lock_control();
            ctrl.playing = !ctrl.playing;
            ctrl.play_dirty = true;
            drop(ctrl);
            self.shared.wake_worker.notify_one();
        }

        pub fn seek(&self, position: Duration) {
            let mut ctrl = self.shared.lock_control();
            ctrl.pending_seek = Some(position);
            drop(ctrl);
            self.shared.wake_worker.notify_one();
        }

        pub fn set_volume(&self, volume: f32) {
            let mut ctrl = self.shared.lock_control();
            ctrl.volume = clamp_volume(volume);
            if ctrl.volume > 0.0 {
                ctrl.muted = false;
            }
            ctrl.volume_dirty = true;
            drop(ctrl);
            self.shared.wake_worker.notify_one();
        }

        pub fn toggle_mute(&self) {
            let mut ctrl = self.shared.lock_control();
            ctrl.muted = !ctrl.muted;
            ctrl.volume_dirty = true;
            drop(ctrl);
            self.shared.wake_worker.notify_one();
        }
    }

    impl Drop for MediaPlayer {
        fn drop(&mut self) {
            let mut ctrl = self.shared.lock_control();
            ctrl.stop = true;
            drop(ctrl);
            self.shared.wake_worker.notify_one();
        }
    }

    enum MediaSource {
        Local(PathBuf),
        Temp(tempfile::NamedTempFile),
    }

    impl MediaSource {
        fn path(&self) -> &Path {
            match self {
                Self::Local(p) => p,
                Self::Temp(t) => t.path(),
            }
        }
    }

    fn acquire_source(url: &str, shared: &Shared) -> Result<MediaSource, String> {
        if url.starts_with("file://") {
            let path = file_path_from_url(url).ok_or("its address is wrong")?;
            if !path.is_file() {
                return Err("the media file isn't on disk".into());
            }
            return Ok(MediaSource::Local(path));
        }
        let config =
            ureq::Agent::config_builder().https_only(true).timeout_global(Some(FETCH_TIMEOUT)).max_redirects(5).build();
        let agent = ureq::Agent::new_with_config(config);
        let response = agent.get(url).call().map_err(|_| "the media couldn't be downloaded".to_string())?;
        let mut temp = tempfile::NamedTempFile::new().map_err(|_| "temporary file couldn't be created".to_string())?;
        let mut reader = response.into_body().into_reader();
        let mut buf = vec![0u8; 64 * 1024];
        let mut total: u64 = 0;
        loop {
            if shared.lock_control().stop {
                return Err("canceled".into());
            }
            let n = reader.read(&mut buf).map_err(|_| "the media couldn't be read".to_string())?;
            if n == 0 {
                break;
            }
            total = total.saturating_add(n as u64);
            if total > MAX_MEDIA_BYTES {
                return Err("the media is too large".into());
            }
            temp.write_all(&buf[..n]).map_err(|_| "the media couldn't be saved".to_string())?;
        }
        temp.flush().map_err(|_| "the media couldn't be saved".to_string())?;
        Ok(MediaSource::Temp(temp))
    }

    struct VideoStream {
        mp4: mp4::Mp4Reader<BufReader<File>>,
        info: H264TrackInfo,
        decoder: Decoder,
        next_sample: u32,
    }

    impl VideoStream {
        fn open(path: &Path) -> Option<Self> {
            let file = File::open(path).ok()?;
            let size = file.metadata().ok()?.len();
            if size == 0 || size > MAX_MEDIA_BYTES {
                return None;
            }
            let mp4 = mp4::Mp4Reader::read_header(BufReader::new(file), size).ok()?;
            let info = probe_h264_track(&mp4)?;
            let sizes = &mp4.tracks().get(&info.track_id)?.trak.mdia.minf.stbl.stsz;
            if u64::from(info.sample_count) > size
                || sizes.sample_size as usize > MAX_SAMPLE_BYTES
                || sizes.sample_sizes.iter().any(|&n| n as usize > MAX_SAMPLE_BYTES)
            {
                return None;
            }
            let decoder = new_h264_decoder(&info)?;
            Some(Self { mp4, info, decoder, next_sample: 1 })
        }

        /// Decodes the next video frame, returning `(pts, RenderImage)` or `None` at end of stream.
        fn next_frame(&mut self) -> Option<(Duration, Arc<RenderImage>)> {
            let limit = self.info.sample_count.min(self.next_sample.saturating_add(MAX_SEEK_DECODE_STEPS));
            while self.next_sample <= limit {
                let id = self.next_sample;
                self.next_sample += 1;
                let Ok(Some(sample)) = self.mp4.read_sample(self.info.track_id, id) else { continue };
                if sample.bytes.len() > MAX_SAMPLE_BYTES {
                    continue;
                }
                let Some(annex_b) = avcc_to_annex_b(&sample.bytes, self.info.nal_len_size) else { continue };
                if let Ok(Some(yuv)) = self.decoder.decode(&annex_b)
                    && let Some(frame) = yuv_to_bgra_frame(&yuv, MAX_PLAYBACK_SIDE)
                {
                    let pts = sample_pts(sample.start_time, self.info.timescale);
                    return Some((pts, Arc::new(RenderImage::new(vec![frame]))));
                }
            }
            None
        }

        /// Seeks to the nearest keyframe before `target`, decodes forward to `target`, and returns that frame.
        fn seek(&mut self, target: Duration) -> Option<(Duration, Arc<RenderImage>)> {
            let keyframe = find_keyframe_sample(&self.info, target);
            self.decoder = new_h264_decoder(&self.info)?;
            self.next_sample = keyframe;
            let mut best: Option<(Duration, Arc<RenderImage>)> = None;
            let mut steps = 0;
            while self.next_sample <= self.info.sample_count && steps < MAX_SEEK_DECODE_STEPS {
                let id = self.next_sample;
                self.next_sample += 1;
                steps += 1;
                let Ok(Some(sample)) = self.mp4.read_sample(self.info.track_id, id) else { continue };
                if sample.bytes.len() > MAX_SAMPLE_BYTES {
                    continue;
                }
                let Some(annex_b) = avcc_to_annex_b(&sample.bytes, self.info.nal_len_size) else { continue };
                if let Ok(Some(yuv)) = self.decoder.decode(&annex_b) {
                    let pts = sample_pts(sample.start_time, self.info.timescale);
                    if pts >= target || self.next_sample > self.info.sample_count || steps == MAX_SEEK_DECODE_STEPS {
                        if let Some(frame) = yuv_to_bgra_frame(&yuv, MAX_PLAYBACK_SIDE) {
                            best = Some((pts, Arc::new(RenderImage::new(vec![frame]))));
                        }
                        break;
                    } else if best.is_none()
                        && let Some(frame) = yuv_to_bgra_frame(&yuv, MAX_PLAYBACK_SIDE)
                    {
                        best = Some((pts, Arc::new(RenderImage::new(vec![frame]))));
                    }
                }
            }
            best
        }
    }

    fn new_h264_decoder(info: &H264TrackInfo) -> Option<Decoder> {
        let mut decoder = Decoder::new().ok()?;
        if !info.config_annex_b.is_empty() {
            let _ = decoder.decode(&info.config_annex_b);
        }
        Some(decoder)
    }

    struct AudioStream {
        _output: OutputStream,
        sink: Sink,
        duration: Option<Duration>,
        path: PathBuf,
    }

    impl AudioStream {
        fn open(path: &Path) -> Option<Self> {
            let file = File::open(path).ok()?;
            let decoder = rodio::Decoder::new(BufReader::new(file)).ok()?;
            let duration = decoder.total_duration();
            let (output, handle) = OutputStream::try_default().ok()?;
            let sink = Sink::try_new(&handle).ok()?;
            sink.append(decoder);
            Some(Self { _output: output, sink, duration, path: path.to_path_buf() })
        }

        fn reload_at(&mut self, pos: Duration, volume: f32, playing: bool) {
            self.sink.clear();
            if let Ok(file) = File::open(&self.path)
                && let Ok(decoder) = rodio::Decoder::new(BufReader::new(file))
            {
                self.sink.append(decoder);
                let _ = self.sink.try_seek(pos);
                self.sink.set_volume(volume);
                if playing {
                    self.sink.play();
                } else {
                    self.sink.pause();
                }
            }
        }

        fn seek(&mut self, pos: Duration, volume: f32, playing: bool) {
            if self.sink.empty() || self.sink.try_seek(pos).is_err() {
                self.reload_at(pos, volume, playing);
            }
        }
    }

    fn publish_state(shared: &Shared, wake: &async_channel::Sender<()>, state: PlayerState) {
        *shared.lock_state() = state;
        let _ = wake.try_send(());
    }

    fn publish_frame(shared: &Shared, wake: &async_channel::Sender<()>, frame: Arc<RenderImage>) {
        *shared.lock_frame() = Some(frame);
        let _ = wake.try_send(());
    }

    fn run_worker(
        source: Result<MediaSource, String>,
        open_audio: fn(&Path) -> Option<AudioStream>,
        shared: &Shared,
        wake: &async_channel::Sender<()>,
    ) {
        let source = match source {
            Ok(s) => s,
            Err(why) => {
                if !shared.lock_control().stop {
                    publish_state(shared, wake, PlayerState::Failed(why));
                }
                return;
            }
        };

        let mut video = VideoStream::open(source.path());
        let mut audio = open_audio(source.path());
        let first = video.as_mut().and_then(VideoStream::next_frame);
        if first.is_none() {
            video = None;
        }

        if video.is_none() && audio.is_none() {
            publish_state(shared, wake, PlayerState::Failed("this media format isn't supported".into()));
            return;
        }

        let has_video = video.is_some();
        let has_audio = audio.is_some();
        let duration = video
            .as_ref()
            .map(|v| v.info.duration)
            .or_else(|| audio.as_ref().and_then(|a| a.duration))
            .unwrap_or(Duration::ZERO);

        let mut playing = true;
        let mut muted = false;
        let mut volume = 1.0_f32;
        let mut ended = false;
        let mut position = Duration::ZERO;
        let mut clock_anchor = Instant::now();
        let mut clock_base = Duration::ZERO;

        // Decode and publish the first video frame immediately.
        let mut pending_frame: Option<(Duration, Arc<RenderImage>)> = None;
        if let Some(v) = video.as_mut()
            && let Some((pts, frame)) = first
        {
            position = pts;
            publish_frame(shared, wake, frame);
            pending_frame = v.next_frame();
        }

        publish_state(
            shared,
            wake,
            PlayerState::Ready { playing, position, duration, has_video, has_audio, muted, volume, ended },
        );

        loop {
            // 1. Drain any pending UI commands.
            let (stop, seek_req, play_changed, vol_changed, new_playing, new_muted, new_vol) = {
                let mut ctrl = shared.lock_control();
                let res = (
                    ctrl.stop,
                    ctrl.pending_seek.take(),
                    std::mem::take(&mut ctrl.play_dirty),
                    std::mem::take(&mut ctrl.volume_dirty),
                    ctrl.playing,
                    ctrl.muted,
                    ctrl.volume,
                );
                drop(ctrl);
                res
            };

            if stop {
                if let Some(a) = audio.as_ref() {
                    a.sink.stop();
                }
                return;
            }

            if vol_changed {
                muted = new_muted;
                volume = clamp_volume(new_vol);
                let effective = if muted { 0.0 } else { volume };
                if let Some(a) = audio.as_ref() {
                    a.sink.set_volume(effective);
                }
                publish_state(
                    shared,
                    wake,
                    PlayerState::Ready { playing, position, duration, has_video, has_audio, muted, volume, ended },
                );
            }

            if let Some(target) = seek_req {
                let target = target.min(duration);
                ended = false;
                position = target;
                clock_base = target;
                clock_anchor = Instant::now();
                let effective = if muted { 0.0 } else { volume };
                if let Some(a) = audio.as_mut() {
                    a.seek(target, effective, playing);
                }
                if let Some(v) = video.as_mut() {
                    if let Some((pts, frame)) = v.seek(target) {
                        position = pts;
                        publish_frame(shared, wake, frame);
                    }
                    pending_frame = v.next_frame();
                }
                publish_state(
                    shared,
                    wake,
                    PlayerState::Ready { playing, position, duration, has_video, has_audio, muted, volume, ended },
                );
            }

            if play_changed {
                if ended && new_playing {
                    // Restart from beginning on play after end-of-stream.
                    ended = false;
                    playing = true;
                    position = Duration::ZERO;
                    clock_base = Duration::ZERO;
                    clock_anchor = Instant::now();
                    let effective = if muted { 0.0 } else { volume };
                    if let Some(a) = audio.as_mut() {
                        a.reload_at(Duration::ZERO, effective, true);
                    }
                    if let Some(v) = video.as_mut() {
                        if let Some((pts, frame)) = v.seek(Duration::ZERO) {
                            position = pts;
                            publish_frame(shared, wake, frame);
                        }
                        pending_frame = v.next_frame();
                    }
                } else {
                    if playing && !new_playing {
                        clock_base = current_clock(audio.as_ref(), clock_base, clock_anchor);
                        position = clock_base.min(duration);
                        if let Some(a) = audio.as_ref() {
                            a.sink.pause();
                        }
                    } else if !playing && new_playing {
                        clock_anchor = Instant::now();
                        if let Some(a) = audio.as_ref() {
                            a.sink.play();
                        }
                    }
                    playing = new_playing;
                }
                publish_state(
                    shared,
                    wake,
                    PlayerState::Ready { playing, position, duration, has_video, has_audio, muted, volume, ended },
                );
            }

            // 2. When paused or ended, park on Condvar with zero CPU usage.
            if !playing || ended {
                let mut ctrl = shared.lock_control();
                while !ctrl.stop && !ctrl.play_dirty && !ctrl.volume_dirty && ctrl.pending_seek.is_none() {
                    ctrl = shared.wake_worker.wait(ctrl).unwrap_or_else(PoisonError::into_inner);
                }
                continue;
            }

            // 3. Advance video or audio playback.
            if let Some(v) = video.as_mut() {
                if let Some((pts, frame)) = pending_frame.take() {
                    let now_pos = current_clock(audio.as_ref(), clock_base, clock_anchor);
                    if pts > now_pos {
                        let wait = pts.saturating_sub(now_pos).min(Duration::from_millis(100));
                        let ctrl = shared.lock_control();
                        if !ctrl.stop && !ctrl.play_dirty && !ctrl.volume_dirty && ctrl.pending_seek.is_none() {
                            let _ = shared.wake_worker.wait_timeout(ctrl, wait);
                        }
                        // Put the frame back if it's still in the future after waking.
                        let after = current_clock(audio.as_ref(), clock_base, clock_anchor);
                        if pts > after.saturating_add(Duration::from_millis(4)) {
                            pending_frame = Some((pts, frame));
                            continue;
                        }
                    }
                    position = pts.min(duration);
                    publish_frame(shared, wake, frame);
                    publish_state(
                        shared,
                        wake,
                        PlayerState::Ready { playing, position, duration, has_video, has_audio, muted, volume, ended },
                    );
                    pending_frame = v.next_frame();
                } else {
                    // End of video stream.
                    ended = true;
                    playing = false;
                    position = duration;
                    shared.lock_control().playing = false;
                    if let Some(a) = audio.as_ref() {
                        a.sink.pause();
                    }
                    publish_state(
                        shared,
                        wake,
                        PlayerState::Ready { playing, position, duration, has_video, has_audio, muted, volume, ended },
                    );
                }
            } else if let Some(a) = audio.as_ref() {
                // Audio-only playback.
                if a.sink.empty() {
                    ended = true;
                    playing = false;
                    position = duration;
                    shared.lock_control().playing = false;
                    publish_state(
                        shared,
                        wake,
                        PlayerState::Ready { playing, position, duration, has_video, has_audio, muted, volume, ended },
                    );
                } else {
                    position = a.sink.get_pos().min(duration);
                    publish_state(
                        shared,
                        wake,
                        PlayerState::Ready { playing, position, duration, has_video, has_audio, muted, volume, ended },
                    );
                    let ctrl = shared.lock_control();
                    if !ctrl.stop && !ctrl.play_dirty && !ctrl.volume_dirty && ctrl.pending_seek.is_none() {
                        let _ = shared.wake_worker.wait_timeout(ctrl, AUDIO_TICK);
                    }
                }
            }
        }
    }

    #[test]
    fn closing_silent_video_stops_the_worker_and_removes_the_download() {
        let mut temp = tempfile::NamedTempFile::new().unwrap();
        temp.write_all(&super::tests::make_synthetic_mp4(64, 48, 3)).unwrap();
        let path = temp.path().to_owned();
        let (player, wake) = MediaPlayer::start(move |_| Ok(MediaSource::Temp(temp)), |_| None).unwrap();
        while player.state() == PlayerState::Loading {
            wake.recv_blocking().unwrap();
        }
        assert!(matches!(player.state(), PlayerState::Ready { has_video: true, has_audio: false, .. }));
        assert!(player.take_frame().is_some());
        drop(player);
        while wake.recv_blocking().is_ok() {}
        assert!(!path.exists());
    }

    #[test]
    fn decoder_panics_wake_the_view_with_a_failure() {
        let (player, wake) = MediaPlayer::start(|_| panic!("decoder"), |_| None).unwrap();
        wake.recv_blocking().unwrap();
        assert!(matches!(player.state(), PlayerState::Failed(_)));
    }

    #[test]
    fn audio_only_without_a_device_finishes_loading() {
        let mut temp = tempfile::NamedTempFile::new().unwrap();
        temp.write_all(
            b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x02\0\0\0\0\0",
        )
        .unwrap();
        let (player, wake) = MediaPlayer::start(
            move |_| Ok(MediaSource::Temp(temp)),
            |path| {
                assert!(rodio::Decoder::new(BufReader::new(File::open(path).unwrap())).is_ok());
                None
            },
        )
        .unwrap();
        wake.recv_blocking().unwrap();
        assert!(matches!(player.state(),PlayerState::Failed(ref why) if why.contains("supported")));
    }

    fn current_clock(audio: Option<&AudioStream>, clock_base: Duration, clock_anchor: Instant) -> Duration {
        if let Some(a) = audio
            && !a.sink.empty()
        {
            return a.sink.get_pos();
        }
        clock_base.saturating_add(clock_anchor.elapsed())
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use std::{io::Cursor, time::Duration};

    use openh264::{decoder::Decoder, encoder::Encoder, formats::YUVBuffer};

    use super::decode::{
        H264TrackInfo, avcc_to_annex_b, clamp_volume, file_path_from_url, find_keyframe_sample, format_time,
        probe_h264_track, sample_pts, scale_frame_dimensions, seek_fraction_to_duration, yuv_to_bgra_frame,
    };

    fn split_annex_b(data: &[u8]) -> Vec<&[u8]> {
        let mut starts = Vec::new();
        let mut i = 0;
        while i + 3 <= data.len() {
            if i + 4 <= data.len() && data[i..i + 4] == [0, 0, 0, 1] {
                starts.push((i, 4));
                i += 4;
            } else if data[i..i + 3] == [0, 0, 1] {
                starts.push((i, 3));
                i += 3;
            } else {
                i += 1;
            }
        }
        let mut units = Vec::new();
        for (idx, &(pos, sc_len)) in starts.iter().enumerate() {
            let end = starts.get(idx + 1).map_or(data.len(), |&(next, _)| next);
            let nal = &data[pos + sc_len..end];
            if !nal.is_empty() {
                units.push(nal);
            }
        }
        units
    }

    pub(super) fn make_synthetic_mp4(width: u16, height: u16, frames: u32) -> Vec<u8> {
        let rgb = [32u8, 128, 224].repeat(usize::from(width) * usize::from(height));
        let yuv = YUVBuffer::from_rgb_source(openh264::formats::RgbSliceU8::new(&rgb, (width.into(), height.into())));
        let mut encoder = Encoder::new().unwrap();

        let mut sps = Vec::new();
        let mut pps = Vec::new();
        let mut samples = Vec::new();
        for _ in 0..frames {
            let bitstream = encoder.encode(&yuv).unwrap().to_vec();
            let mut avcc = Vec::new();
            for nal in split_annex_b(&bitstream) {
                match nal[0] & 0x1f {
                    7 => sps = nal.to_vec(),
                    8 => pps = nal.to_vec(),
                    _ => {
                        avcc.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                        avcc.extend_from_slice(nal);
                    }
                }
            }
            samples.push(avcc);
        }

        let mut out = Cursor::new(Vec::new());
        let config = mp4::Mp4Config {
            major_brand: str::parse("isom").unwrap(),
            minor_version: 512,
            compatible_brands: vec![str::parse("isom").unwrap(), str::parse("avc1").unwrap()],
            timescale: 1000,
        };
        let mut writer = mp4::Mp4Writer::write_start(&mut out, &config).unwrap();
        let track_cfg = mp4::TrackConfig {
            track_type: mp4::TrackType::Video,
            timescale: 1000,
            language: "und".into(),
            media_conf: mp4::MediaConfig::AvcConfig(mp4::AvcConfig {
                width,
                height,
                seq_param_set: sps,
                pic_param_set: pps,
            }),
        };
        writer.add_track(&track_cfg).unwrap();
        for (i, bytes) in samples.into_iter().enumerate() {
            writer
                .write_sample(
                    1,
                    &mp4::Mp4Sample {
                        start_time: (i as u64) * 100,
                        duration: 100,
                        rendering_offset: 0,
                        is_sync: i == 0,
                        bytes: bytes.into(),
                    },
                )
                .unwrap();
        }
        writer.write_end().unwrap();
        out.into_inner()
    }

    #[test]
    fn formats_playback_timestamps_cleanly() {
        assert_eq!(format_time(Duration::ZERO), "0:00");
        assert_eq!(format_time(Duration::from_secs(9)), "0:09");
        assert_eq!(format_time(Duration::from_secs(125)), "2:05");
        assert_eq!(format_time(Duration::from_secs(3661)), "1:01:01");
    }

    #[test]
    fn seek_and_volume_clamping_guard_non_finite_inputs() {
        let dur = Duration::from_secs(100);
        assert_eq!(seek_fraction_to_duration(0.5, dur), Duration::from_secs(50));
        assert_eq!(seek_fraction_to_duration(-1.0, dur), Duration::ZERO);
        assert_eq!(seek_fraction_to_duration(2.0, dur), dur);
        assert_eq!(seek_fraction_to_duration(f32::NAN, dur), Duration::ZERO);
        assert_eq!(seek_fraction_to_duration(f32::INFINITY, dur), Duration::ZERO);
        assert_eq!(seek_fraction_to_duration(0.5, Duration::ZERO), Duration::ZERO);

        assert_eq!(clamp_volume(0.5), 0.5);
        assert_eq!(clamp_volume(-0.2), 0.0);
        assert_eq!(clamp_volume(5.0), 1.0);
        assert_eq!(clamp_volume(f32::NAN), 1.0);
    }

    #[test]
    fn frame_dimension_scaling_enforces_bounds() {
        assert_eq!(scale_frame_dimensions(0, 100, 1280), None);
        assert_eq!(scale_frame_dimensions(100, 0, 1280), None);
        assert_eq!(scale_frame_dimensions(100_000, 100, 1280), None);
        assert_eq!(scale_frame_dimensions(640, 360, 1280), Some((640, 360)));
        assert_eq!(scale_frame_dimensions(2560, 1440, 1280), Some((1280, 720)));
    }

    #[test]
    fn probes_decodes_bgra_frame_and_seeks_keyframe_in_h264_mp4() {
        let bytes = make_synthetic_mp4(64, 48, 5);
        let len = bytes.len() as u64;
        let mut reader = mp4::Mp4Reader::read_header(Cursor::new(bytes), len).unwrap();
        let info = probe_h264_track(&reader).unwrap();
        assert_eq!(info.sample_count, 5);
        assert_eq!(info.duration, Duration::from_millis(500));
        assert_eq!(find_keyframe_sample(&info, Duration::from_millis(250)), 1);

        let mut decoder = Decoder::new().unwrap();
        let _ = decoder.decode(&info.config_annex_b);
        let sample = reader.read_sample(info.track_id, 1).unwrap().unwrap();
        let annex_b = avcc_to_annex_b(&sample.bytes, info.nal_len_size).unwrap();
        let yuv = decoder.decode(&annex_b).unwrap().unwrap();
        let frame = yuv_to_bgra_frame(&yuv, 1280).unwrap();
        assert_eq!((frame.buffer().width(), frame.buffer().height()), (64, 48));
    }

    #[test]
    fn file_url_decoding_rejects_nul_and_non_file_schemes() {
        assert!(file_path_from_url("file:///tmp/a%20b.mp4").is_some());
        assert!(file_path_from_url("file:///tmp/a%00b.mp4").is_none());
        assert!(file_path_from_url("https://example.com/a.mp4").is_none());
    }

    #[test]
    fn sample_pts_handles_huge_timestamps_without_panicking() {
        assert_eq!(sample_pts(0, 1000), Duration::ZERO);
        assert_eq!(sample_pts(1500, 1000), Duration::from_millis(1500));
        assert_eq!(sample_pts(u64::MAX, 1), Duration::MAX);
        assert_eq!(sample_pts(u64::MAX, 0), Duration::MAX);
    }

    #[test]
    fn find_keyframe_sample_selects_sync_sample_across_stts_and_stss() {
        // Samples 1..=10 have delta 100ms (0..1000ms); samples 11..=20 have delta 200ms (1000..3000ms).
        let mut info = H264TrackInfo {
            track_id: 1,
            timescale: 1000,
            sample_count: 20,
            duration: Duration::from_secs(3),
            nal_len_size: 4,
            config_annex_b: Vec::new(),
            stts: vec![(10, 100), (10, 200)],
            sync_samples: Some(vec![1, 6, 12, 18]),
        };
        assert_eq!(find_keyframe_sample(&info, Duration::ZERO), 1);
        assert_eq!(find_keyframe_sample(&info, Duration::from_millis(450)), 1);
        assert_eq!(find_keyframe_sample(&info, Duration::from_millis(500)), 6);
        assert_eq!(find_keyframe_sample(&info, Duration::from_millis(1150)), 6);
        assert_eq!(find_keyframe_sample(&info, Duration::from_millis(1200)), 12);
        assert_eq!(find_keyframe_sample(&info, Duration::from_millis(2400)), 18);
        assert_eq!(find_keyframe_sample(&info, Duration::from_secs(99)), 18);

        // Without an `stss` box, every sample is a sync sample.
        info.sync_samples = None;
        assert_eq!(find_keyframe_sample(&info, Duration::from_millis(500)), 6);
        assert_eq!(find_keyframe_sample(&info, Duration::from_millis(1200)), 12);
    }
}
