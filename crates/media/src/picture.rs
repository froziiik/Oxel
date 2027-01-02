//! The pictures of an H.264 video in an MP4 or MOV.

use std::{
    cmp::Reverse,
    collections::{BinaryHeap, VecDeque},
    fs::File,
    io::{BufReader, Cursor, Read, Seek, SeekFrom},
    path::Path,
    time::Duration,
};

use image::{Frame, ImageFormat, RgbaImage, imageops};
use openh264::{
    decoder::{DecodeOptions, DecodedYUV, Decoder, Flush},
    formats::YUVSource,
};

use crate::{
    MAX_BYTES,
    source::MediaSource,
    track::{Sample, Track},
};

/// The longest side of a preview, as on macOS.
const PREVIEW_SIDE: u32 = 1440;
/// The longest side while it plays, which bounds the memory of each picture.
const PLAYING_SIDE: u32 = 1280;
/// What a file may ask for before anything is allocated.
const MAX_SIDE: usize = 8192;
const MAX_PIXELS: usize = 33_554_432;
const MAX_SAMPLE: usize = 16 << 20;
/// The time that loading a video for its preview may take.
const PREVIEW_TIME: Duration = Duration::from_secs(60);
/// So many pictures are left out at most before one shows, when decoding is slower than the video.
const MAX_SKIPPED: u32 = 30;

/// How a phone was held. The pictures are always stored as the camera sees them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    None,
    Right,
    Around,
    Left,
}

impl Turn {
    /// `(1, 0)` of the picture is at `(a, b)` of the screen, where down is positive.
    fn of(a: i32, b: i32) -> Self {
        match (a.signum(), b.signum()) {
            (0, 1) => Self::Right,
            (0, -1) => Self::Left,
            (-1, 0) => Self::Around,
            _ => Self::None,
        }
    }

    fn apply(self, picture: RgbaImage) -> RgbaImage {
        match self {
            Self::None => picture,
            Self::Right => imageops::rotate90(&picture),
            Self::Around => imageops::rotate180(&picture),
            Self::Left => imageops::rotate270(&picture),
        }
    }
}

/// Length-prefixed units, as in an MP4, to ones with a start code, as the decoder wants them.
fn with_start_codes(sample: &[u8], length: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(sample.len() + 16);
    let mut rest = sample;
    while !rest.is_empty() {
        let (size, after) = rest.split_at_checked(length)?;
        let size = size.iter().fold(0, |size, &byte| size << 8 | usize::from(byte));
        let (unit, after) = after.split_at_checked(size)?;
        if !unit.is_empty() {
            out.extend([0, 0, 0, 1]);
            out.extend(unit);
        }
        rest = after;
    }
    (!out.is_empty()).then_some(out)
}

/// The size to show, at most `side` long. `None` if it's nothing that should be decoded.
fn fitting(width: usize, height: usize, side: u32) -> Option<(u32, u32)> {
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE || width * height > MAX_PIXELS {
        return None;
    }
    let scale = (f64::from(side) / width.max(height) as f64).min(1.);
    let scaled = |length: usize| ((length as f64 * scale).round() as u32).max(1);
    Some((scaled(width), scaled(height)))
}

fn picture(yuv: &DecodedYUV<'_>, side: u32, turn: Turn) -> Option<RgbaImage> {
    let size = yuv.dimensions();
    let (width, height) = fitting(size.0, size.1, side)?;
    let strides = yuv.strides();
    let mut pixels = vec![0; width as usize * height as usize * 4];
    shrink([yuv.y(), yuv.u(), yuv.v()], [strides.0, strides.1, strides.2], size, width as usize, &mut pixels);
    Some(turn.apply(RgbaImage::from_raw(width, height, pixels)?))
}

/// Brightness and color to red, green and blue, at the size of `to`. Doing that in full first takes longer than a
/// picture of a large video may.
fn shrink(
    [light, blue, red]: [&[u8]; 3],
    strides: [usize; 3],
    (from_width, from_height): (usize, usize),
    width: usize,
    to: &mut [u8],
) {
    let height = to.len() / 4 / width;
    // Larger videos have the colors of television in HD. In 1/1024.
    let (rv, gu, gv, bu) =
        if from_height.min(from_width) >= 720 { (1836, 218, 546, 2163) } else { (1634, 401, 832, 2066) };
    // The next pixel over is taken in where some are left out, so that thin lines stay.
    let across = usize::from(from_width > width);
    let down = usize::from(from_height > height);
    let columns: Vec<usize> = (0..width).map(|x| x * from_width / width).collect();
    for (y, row) in to.chunks_exact_mut(width * 4).enumerate() {
        let at = y * from_height / height;
        let upper = &light[at * strides[0]..][..from_width];
        let lower = &light[(at + down).min(from_height - 1) * strides[0]..][..from_width];
        let (blues, reds) = (&blue[at / 2 * strides[1]..], &red[at / 2 * strides[2]..]);
        for (pixel, &x) in row.as_chunks_mut::<4>().0.iter_mut().zip(&columns) {
            let beside = (x + across).min(from_width - 1);
            let sum = [upper[x], upper[beside], lower[x], lower[beside]].into_iter().map(i32::from).sum::<i32>();
            let bright = (sum - 4 * 16) * 298;
            let (u, v) = (i32::from(blues[x / 2]) - 128, i32::from(reds[x / 2]) - 128);
            let color = |tint: i32| ((bright + tint + 512) >> 10).clamp(0, 255) as u8;
            pixel.copy_from_slice(&[color(rv * v), color(-gu * u - gv * v), color(bu * u), 255]);
        }
    }
}

pub(crate) struct Video {
    file: BufReader<File>,
    track: Track,
    decoder: Decoder,
    /// The sample to decode next.
    next: usize,
    turn: Turn,
    /// Pictures can depend on later ones, so they aren't stored in the order in which they show. The decoder sorts them,
    /// and the earliest of the times that went in belongs to the next one that comes out.
    times: BinaryHeap<Reverse<i64>>,
    /// What the decoder held at the end.
    last: VecDeque<(Duration, RgbaImage)>,
    pub duration: Duration,
}

impl Video {
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|_| "it can't be opened")?;
        let size = file.metadata().map_err(|_| "it can't be read")?.len();
        if size == 0 || size > MAX_BYTES {
            return Err("its size isn't supported".into());
        }
        let mut file = BufReader::new(file);
        let track = crate::track::find(&mut file, size)?;
        if fitting(track.size.0, track.size.1, PLAYING_SIDE).is_none()
            || track.samples.is_empty()
            || track.samples.iter().any(|s| s.size as usize > MAX_SAMPLE)
        {
            return Err("its pictures aren't supported".into());
        }
        let (times, last) = (BinaryHeap::new(), VecDeque::new());
        let (turn, duration) = (Turn::of(track.across.0, track.across.1), time_of(track.length, track.scale));
        let decoder = Decoder::new().map_err(|_| "the decoder didn't start")?;
        let mut video = Self { file, track, decoder, next: 0, turn, times, last, duration };
        video.go_to(0).ok_or("the decoder didn't start")?;
        Ok(video)
    }

    fn go_to(&mut self, sample: usize) -> Option<()> {
        self.decoder = Decoder::new().ok()?;
        if !self.track.config.is_empty() {
            let _ = self.decoder.decode(&self.track.config);
        }
        self.times.clear();
        self.last.clear();
        self.next = sample;
        Some(())
    }

    fn read(&mut self, sample: Sample) -> Option<Vec<u8>> {
        let mut bytes = vec![0; sample.size as usize];
        self.file.seek(SeekFrom::Start(sample.at)).ok()?;
        self.file.read_exact(&mut bytes).ok()?;
        with_start_codes(&bytes, self.track.prefix)
    }

    /// The next picture that shows at `after` or later, or the one after `patience` others. `None` at the end.
    fn find(&mut self, after: Duration, patience: u32, side: u32) -> Option<(Duration, RgbaImage)> {
        let mut skipped = 0;
        while let Some(&sample) = self.track.samples.get(self.next) {
            self.next += 1;
            let Some(units) = self.read(sample) else { continue };
            self.times.push(Reverse(sample.shown));
            // Emptying the decoder after each one, as it does by default, ruins all that depend on later ones.
            let options = DecodeOptions::new().flush_after_decode(Flush::NoFlush);
            let yuv = match self.decoder.decode_with_options(&units, options) {
                Ok(Some(yuv)) => yuv,
                Ok(None) => continue,
                Err(_) => {
                    self.times.retain(|time| time.0 != sample.shown);
                    continue;
                }
            };
            let time = time_of(self.times.pop().map_or(sample.shown, |time| time.0), self.track.scale);
            if time < after && skipped < patience {
                skipped += 1;
                continue;
            }
            return Some((time, picture(&yuv, side, self.turn)?));
        }
        // The decoder still holds the last ones.
        if !self.times.is_empty() {
            let times = std::iter::from_fn(|| self.times.pop()).map(|time| time_of(time.0, self.track.scale));
            let pictures = self.decoder.flush_remaining().unwrap_or_default();
            self.last = times.zip(pictures.iter().filter_map(|yuv| picture(yuv, side, self.turn))).collect();
        }
        while self.last.len() > 1 && self.last[0].0 < after {
            self.last.pop_front();
        }
        self.last.pop_front()
    }

    /// The next picture, without those before `late`, which are over already.
    pub fn next(&mut self, late: Duration) -> Option<(Duration, Frame)> {
        self.find(late, MAX_SKIPPED, PLAYING_SIDE).map(|(time, picture)| (time, for_screen(picture)))
    }

    /// The picture that shows at `to`.
    pub fn seek(&mut self, to: Duration) -> Option<(Duration, Frame)> {
        let before = |s: &Sample| s.key && time_of(s.shown, self.track.scale) <= to;
        self.go_to(self.track.samples.iter().rposition(before).unwrap_or_default())?;
        self.find(to, u32::MAX, PLAYING_SIDE).map(|(time, picture)| (time, for_screen(picture)))
    }
}

fn time_of(ticks: i64, scale: u32) -> Duration {
    Duration::try_from_secs_f64(ticks.max(0) as f64 / f64::from(scale.max(1))).unwrap_or(Duration::MAX)
}

/// GPUI wants blue first.
fn for_screen(mut picture: RgbaImage) -> Frame {
    for pixel in picture.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Frame::new(picture)
}

/// The first picture of a video as PNG, with its width and height in pixels.
pub fn first_frame(url: &str) -> Result<(Vec<u8>, f32, f32), String> {
    let source = MediaSource::open(url, Some(PREVIEW_TIME), || false)?;
    let mut video = Video::open(source.path())?;
    let (_, picture) = video.find(Duration::ZERO, 0, PREVIEW_SIDE).ok_or("its first picture can't be decoded")?;
    let (width, height) = (picture.width() as f32, picture.height() as f32);
    let mut png = vec![];
    picture.write_to(&mut Cursor::new(&mut png), ImageFormat::Png).map_err(|_| "its first picture can't be saved")?;
    Ok((png, width, height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip;

    fn address(path: &Path) -> String {
        format!("file:///{}", path.display().to_string().replace('\\', "/").trim_start_matches('/').replace(' ', "%20"))
    }

    fn times(video: &mut Video) -> Vec<u128> {
        std::iter::from_fn(|| video.next(Duration::ZERO)).map(|(time, _)| time.as_millis()).collect()
    }

    #[test]
    fn pictures_come_in_order_and_on_time() {
        for (name, count) in
            [("clip.mp4", 30), ("clip.mov", 30), ("quicktime.mov", 30), ("fragments.mp4", 30), ("long-sound.mp4", 15)]
        {
            let mut video = Video::open(&clip(name)).unwrap();
            let stored: Vec<_> = video.track.samples.iter().map(|s| s.shown).collect();
            assert!(!stored.is_sorted(), "{name} has no pictures out of order, so it doesn't test that");
            let found = times(&mut video);
            assert_eq!(found.len(), count, "{name}: {found:?}");
            assert!(found.is_sorted_by(|a, b| a < b), "{name}: {found:?}");
            assert_eq!(found[..4], [0, 33, 66, 100], "{name}");
            assert_eq!(*found.last().unwrap(), (count as u128 - 1) * 1000 / 30, "{name}");
        }
    }

    #[test]
    fn a_seek_shows_the_picture_of_that_time() {
        let mut video = Video::open(&clip("clip.mp4")).unwrap();
        for to in [700, 200, 0, 500] {
            let (time, _) = video.seek(Duration::from_millis(to)).unwrap();
            assert!((to..to + 34).contains(&(time.as_millis() as u64)), "{to}: {time:?}");
            assert!(video.next(Duration::ZERO).unwrap().0 > time);
        }
        assert!(video.seek(Duration::from_secs(9)).is_some(), "the last one stays");
    }

    #[test]
    fn late_pictures_are_left_out() {
        let mut video = Video::open(&clip("clip.mp4")).unwrap();
        assert!(video.next(Duration::from_millis(500)).unwrap().0 >= Duration::from_millis(500));
    }

    #[test]
    fn a_phone_held_upright_films_upright() {
        let (png, width, height) = first_frame(&address(&clip("upright.mp4"))).unwrap();
        assert_eq!((width, height), (64., 96.));
        let (turned, flat) = (image::load_from_memory(&png).unwrap().to_rgb8(), address(&clip("clip.mp4")));
        let flat = image::load_from_memory(&first_frame(&flat).unwrap().0).unwrap().to_rgb8();
        // The bottom left of what was stored is at the top left now.
        assert_eq!(turned.get_pixel(0, 0), flat.get_pixel(0, 63));
        assert_eq!(turned.get_pixel(63, 95), flat.get_pixel(95, 0));
        assert_eq!(
            [Turn::of(65536, 0), Turn::of(-65536, 0), Turn::of(0, -65536)],
            [Turn::None, Turn::Around, Turn::Left]
        );
    }

    #[test]
    fn damaged_videos_are_refused() {
        let good = std::fs::read(clip("clip.mp4")).unwrap();
        let refused = |bytes: &[u8]| {
            let file = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(file.path(), bytes).unwrap();
            let played =
                report::crash::try_decode(|| Video::open(file.path()).map(|mut video| times(&mut video).len()));
            assert!(!matches!(played, Some(Ok(_))), "{played:?}");
        };
        refused(b"not a video");
        for part in 0..12 {
            refused(&good[..good.len() * part / 12]);
        }
        for (name, offset, value) in
            [(b"avc1", 28, 0), (b"avc1", 28, u32::MAX), (b"stsz", 12, 0), (b"stsz", 8, u32::MAX), (b"trak", -4, 7)]
        {
            let mut bad = good.clone();
            // The video is the first track here, and `avc1` is in the head of the file too.
            let tracks = good.windows(4).position(|w| w == b"moov").unwrap();
            let at = tracks + good[tracks..].windows(4).position(|w| w == name).unwrap();
            let at = at.strict_add_signed(offset);
            bad[at..at + 4].copy_from_slice(&u32::to_be_bytes(value));
            refused(&bad);
        }
    }

    #[test]
    fn start_codes_replace_lengths() {
        assert_eq!(with_start_codes(&[0, 2, 7, 8, 0, 1, 9], 2), Some(vec![0, 0, 0, 1, 7, 8, 0, 0, 0, 1, 9]));
        for (wrong, length) in [(&[0, 0, 0, 10, 7][..], 4), (&[0, 0], 4), (&[], 4)] {
            assert_eq!(with_start_codes(wrong, length), None);
        }
    }

    #[test]
    fn sizes_are_bounded() {
        for (width, height) in [(0, 100), (100, 0), (100_000, 100), (8000, 8000)] {
            assert_eq!(fitting(width, height, 1280), None);
        }
        assert_eq!(fitting(640, 360, 1280), Some((640, 360)));
        assert_eq!(fitting(2560, 1440, 1280), Some((1280, 720)));
    }

    #[test]
    fn colors_are_right_at_any_size() {
        // White, black, red and a gray, in the range that video uses.
        for (yuv, rgb) in [
            ([235, 128, 128], [255, 255, 255]),
            ([16, 128, 128], [0, 0, 0]),
            ([81, 90, 240], [255, 0, 0]),
            ([126, 128, 128], [128, 128, 128]),
        ] {
            let planes = yuv.map(|value: u8| vec![value; 64 * 48]);
            for (width, height) in [(64, 48), (24, 18), (1, 1)] {
                let mut pixels = vec![0; width * height * 4];
                let planes = [&planes[0][..], &planes[1], &planes[2]];
                shrink(planes, [64, 32, 32], (64, 48), width, &mut pixels);
                for pixel in pixels.as_chunks::<4>().0 {
                    let near = pixel.iter().zip(rgb).all(|(a, b)| a.abs_diff(b) <= 2);
                    assert!(near && pixel[3] == 255, "{yuv:?}: {pixel:?}, not {rgb:?}");
                }
            }
        }
    }

    /// `OXEL_VIDEO=file cargo test -p media --release -- --ignored --nocapture speed`
    #[test]
    #[ignore = "measures a video of your own"]
    fn speed() {
        let mut video = Video::open(Path::new(&std::env::var_os("OXEL_VIDEO").unwrap())).unwrap();
        let started = std::time::Instant::now();
        let count = times(&mut video).len();
        println!("{count} pictures, {:.1} ms each", started.elapsed().as_secs_f64() * 1000. / count as f64);
    }
}
