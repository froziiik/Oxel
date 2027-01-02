//! Where the samples of the video are in an MP4 or MOV.
//!
//! Reads only what playing needs, and passes over the rest: QuickTime, phones and browsers each write the other parts in
//! ways of their own.

use std::{
    io::{Read, Seek, SeekFrom},
    ops::Range,
};

/// A whole day at 12 pictures a second. What a file claims beyond that isn't allocated.
const MAX_SAMPLES: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sample {
    pub at: u64,
    pub size: u32,
    /// The tick at which its picture shows. Samples are in the order of decoding, which can be another one.
    pub shown: i64,
    /// It can be decoded without the ones before it.
    pub key: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Track {
    pub size: (usize, usize),
    /// Where `(1, 0)` of the picture is on the screen, with down as positive: how a phone was held.
    pub across: (i32, i32),
    /// Ticks in a second.
    pub scale: u32,
    /// From the first picture to the end of the last one, in ticks.
    pub length: i64,
    pub samples: Vec<Sample>,
    /// What the decoder needs first, as units with a start code.
    pub config: Vec<u8>,
    /// How many bytes say how long a unit in a sample is.
    pub prefix: usize,
}

/// Name, and where its content is.
type Part = ([u8; 4], Range<u64>);

/// The boxes of a file or of a box.
fn parts<R: Read + Seek>(file: &mut R, within: Range<u64>) -> Vec<Part> {
    let (mut at, end) = (within.start, within.end);
    let mut found = vec![];
    while at.saturating_add(8) <= end && found.len() < MAX_SAMPLES {
        let mut head = [0; 8];
        if file.seek(SeekFrom::Start(at)).is_err() || file.read_exact(&mut head).is_err() {
            break;
        }
        let [a, b, c, d, name @ ..] = head;
        let (size, skip) = match u32::from_be_bytes([a, b, c, d]) {
            0 => (end - at, 8),
            1 => {
                let mut long = [0; 8];
                if file.read_exact(&mut long).is_err() {
                    break;
                }
                (u64::from_be_bytes(long), 16)
            }
            size => (size.into(), 8),
        };
        if size < skip || size > end - at {
            break;
        }
        found.push((name, at + skip..at + size));
        at += size;
    }
    found
}

/// The content of one box, read from front to back. It is empty once it ends.
struct Content(Vec<u8>, usize);

impl Content {
    fn read<R: Read + Seek>(file: &mut R, part: Range<u64>) -> Option<Self> {
        file.seek(SeekFrom::Start(part.start)).ok()?;
        let mut content = vec![];
        file.take(part.end - part.start).read_to_end(&mut content).ok()?;
        Some(Self(content, 0))
    }

    fn take(&mut self, count: usize) -> Option<&[u8]> {
        let from = self.1;
        let taken = self.0.get(from..from.checked_add(count)?)?;
        self.1 += count;
        Some(taken)
    }

    fn number(&mut self, bytes: usize) -> Option<u64> {
        Some(self.take(bytes)?.iter().fold(0, |number, &byte| number << 8 | u64::from(byte)))
    }

    fn u32(&mut self) -> Option<u32> {
        self.number(4).map(|number| number as u32)
    }

    /// Version and flags.
    fn head(&mut self) -> Option<(u8, u32)> {
        self.u32().map(|head| ((head >> 24) as u8, head & 0xff_ffff))
    }
}

/// The first video that is H.264. Says why there is none.
pub(crate) fn find<R: Read + Seek>(file: &mut R, size: u64) -> Result<Track, String> {
    let top = parts(file, 0..size);
    let Some(movie) = part(&top, b"moov") else { return Err("its format isn't supported".into()) };
    let movie = parts(file, movie);
    let mut why = "it has no video";
    for (_, track) in movie.iter().filter(|(name, _)| name == b"trak") {
        let inside = parts(file, track.clone());
        match read(file, &inside) {
            Some(Kind::H264(id, mut track)) => {
                fragments(file, &top, &movie, id, &mut track);
                // The biggest sizes that a broken file claims lead to reads that fail, one by one.
                track.samples.retain(|s| s.at.checked_add(s.size.into()).is_some_and(|end| end <= size));
                let first = track.samples.iter().map(|s| s.shown).min().unwrap_or_default();
                track.samples.iter_mut().for_each(|s| s.shown = s.shown.saturating_sub(first));
                return Ok(track);
            }
            Some(Kind::Video) => why = "only H.264 video can be played",
            Some(Kind::Other) => {}
            None => why = "it is damaged",
        }
    }
    Err(why.into())
}

/// Where the names of the parts for titles, places and the like are. QuickTime may end them with a zero, which
/// `symphonia` takes for damage, and then refuses the whole file.
pub(crate) fn notes<R: Read + Seek>(file: &mut R, size: u64) -> Vec<u64> {
    let top = parts(file, 0..size);
    let Some(movie) = part(&top, b"moov") else { return vec![] };
    let mut notes = vec![];
    let mut look = |inside: &[Part]| {
        notes.extend(inside.iter().filter(|(name, _)| name == b"udta").map(|(_, at)| at.start - 4));
    };
    let inside = parts(file, movie);
    look(&inside);
    for (_, track) in inside.into_iter().filter(|(name, _)| name == b"trak") {
        look(&parts(file, track));
    }
    notes
}

fn part(parts: &[Part], name: &[u8; 4]) -> Option<Range<u64>> {
    parts.iter().find(|(of, _)| of == name).map(|(_, at)| at.clone())
}

enum Kind {
    H264(u32, Track),
    Video,
    Other,
}

fn read<R: Read + Seek>(file: &mut R, inside: &[Part]) -> Option<Kind> {
    let media = parts(file, part(inside, b"mdia")?);
    let mut handler = Content::read(file, part(&media, b"hdlr")?)?;
    handler.take(8)?;
    if handler.take(4)? != b"vide" {
        return Some(Kind::Other);
    }
    let media_info = parts(file, part(&media, b"minf")?);
    let table = parts(file, part(&media_info, b"stbl")?);

    // The first description says how it is coded. Two in one track are as good as unknown.
    let descriptions = part(&table, b"stsd")?;
    let (name, about) = parts(file, descriptions.start + 8..descriptions.end).into_iter().next()?;
    if !matches!(&name, b"avc1" | b"avc3") {
        return Some(Kind::Video);
    }
    let mut track = Track { prefix: 4, ..Track::default() };
    let mut fixed = Content::read(file, about.start..about.end.min(about.start + 78))?;
    fixed.take(24)?;
    track.size = (fixed.number(2)? as usize, fixed.number(2)? as usize);
    if let Some(config) = part(&parts(file, about.start + 78..about.end), b"avcC") {
        let mut config = Content::read(file, config)?;
        config.take(4)?;
        track.prefix = (config.number(1)? & 3) as usize + 1;
        for mask in [0x1f, 0xff] {
            for _ in 0..config.number(1)? & mask {
                let length = config.number(2)? as usize;
                track.config.extend([0, 0, 0, 1]);
                let unit = config.take(length)?;
                track.config.extend(unit);
            }
        }
    }

    let mut header = Content::read(file, part(inside, b"tkhd")?)?;
    let long = header.head()?.0 == 1;
    header.take(if long { 16 } else { 8 })?;
    let id = header.u32()?;
    header.take(if long { 12 } else { 8 } + 16)?;
    track.across = (header.u32()? as i32, header.u32()? as i32);
    let mut header = Content::read(file, part(&media, b"mdhd")?)?;
    let long = header.head()?.0 == 1;
    header.take(if long { 16 } else { 8 })?;
    track.scale = header.u32().filter(|&scale| scale > 0)?;

    samples(file, &table, &mut track)?;
    Some(Kind::H264(id, track))
}

/// The list in the head of the file. It is empty if the file is in fragments.
fn samples<R: Read + Seek>(file: &mut R, table: &[Part], track: &mut Track) -> Option<()> {
    let mut content = |name| Content::read(file, part(table, name)?);
    let mut sizes = content(b"stsz")?;
    sizes.head()?;
    let same = sizes.u32()?;
    let count = sizes.u32()? as usize;
    if count > MAX_SAMPLES {
        return None;
    }
    let sizes = (0..count).map(|_| if same > 0 { Some(same) } else { sizes.u32() }).collect::<Option<Vec<_>>>()?;

    let mut places = Vec::with_capacity(count);
    if count > 0 {
        let (mut chunks, bytes) = match content(b"stco") {
            Some(chunks) => (chunks, 4),
            None => (content(b"co64")?, 8),
        };
        chunks.take(8)?;
        let mut runs = content(b"stsc")?;
        runs.take(8)?;
        let mut run = || Some((runs.u32()?, runs.u32()?, runs.u32()?));
        let (mut each, mut next) = (run()?.1, run());
        let mut chunk = 1;
        while places.len() < count {
            if let Some((first, more, _)) = next
                && first <= chunk
            {
                (each, next) = (more, run());
            }
            let mut at = chunks.number(bytes)?;
            for &size in sizes.iter().skip(places.len()).take(each as usize) {
                places.push(at);
                at = at.checked_add(size.into())?;
            }
            chunk += 1;
        }
    }

    let mut steps = content(b"stts")?;
    steps.take(8)?;
    let mut later = content(b"ctts");
    later.as_mut().and_then(|later| later.take(8).map(drop));
    let keys = content(b"stss").and_then(|mut keys| {
        keys.take(8)?;
        Some(std::iter::from_fn(|| keys.u32()).collect::<Vec<_>>())
    });
    let (mut step, mut offset) = ((0, 0), (0, 0));
    let mut time = 0_i64;
    for (i, (at, size)) in places.into_iter().zip(sizes).enumerate() {
        while step.0 == 0 {
            // The last step goes on if there are too few.
            step = steps.u32().zip(steps.u32()).unwrap_or((u32::MAX, step.1));
        }
        while offset.0 == 0 {
            offset = later.as_mut().and_then(|l| l.u32().zip(l.u32())).unwrap_or((u32::MAX, 0));
        }
        step.0 -= 1;
        offset.0 -= 1;
        let key = keys.as_ref().is_none_or(|keys| keys.binary_search(&(i as u32 + 1)).is_ok());
        track.samples.push(Sample { at, size, shown: time.saturating_add((offset.1 as i32).into()), key });
        time = time.saturating_add(step.1.into());
    }
    track.length = time;
    Some(())
}

/// Browsers and streams write a file in fragments, each of them with a list of its own.
fn fragments<R: Read + Seek>(file: &mut R, top: &[Part], movie: &[Part], id: u32, track: &mut Track) {
    let Some(extends) = part(movie, b"mvex") else { return };
    let mut usual = [0; 3];
    for (_, at) in parts(file, extends).into_iter().filter(|(name, _)| name == b"trex") {
        let found = Content::read(file, at).and_then(|mut about| {
            about.head()?;
            let of = about.u32()?;
            about.u32()?;
            Some((of, [about.u32()?, about.u32()?, about.u32()?]))
        });
        if let Some((of, all)) = found
            && of == id
        {
            usual = all;
        }
    }
    let mut time = track.length;
    for (_, fragment) in top.iter().filter(|(name, _)| name == b"moof") {
        for (_, run) in parts(file, fragment.clone()).into_iter().filter(|(name, _)| name == b"traf") {
            let run = parts(file, run);
            // A broken one doesn't end the others.
            let _ = add(file, &run, (fragment.start - 8, id, usual), &mut time, track);
        }
    }
    track.length = time;
}

fn add<R: Read + Seek>(
    file: &mut R,
    fragment: &[Part],
    (start, id, [mut step, mut size, mut flags]): (u64, u32, [u32; 3]),
    time: &mut i64,
    track: &mut Track,
) -> Option<()> {
    let mut about = Content::read(file, part(fragment, b"tfhd")?)?;
    let has = about.head()?.1;
    if about.u32()? != id {
        return None;
    }
    let base = if has & 1 != 0 { about.number(8)? } else { start };
    if has & 2 != 0 {
        about.u32()?;
    }
    for (bit, usual) in [(8, &mut step), (16, &mut size), (32, &mut flags)] {
        if has & bit != 0 {
            *usual = about.u32()?;
        }
    }
    if let Some(at) = part(fragment, b"tfdt") {
        let mut at = Content::read(file, at)?;
        let bytes = if at.head()?.0 == 1 { 8 } else { 4 };
        *time = i64::try_from(at.number(bytes)?).ok()?;
    }
    let mut at = base;
    for (_, run) in fragment.iter().filter(|(name, _)| name == b"trun") {
        let mut run = Content::read(file, run.clone())?;
        let has = run.head()?.1;
        let count = run.u32()? as usize;
        if count > MAX_SAMPLES - track.samples.len().min(MAX_SAMPLES) {
            return None;
        }
        if has & 1 != 0 {
            at = base.checked_add_signed((run.u32()? as i32).into())?;
        }
        let mut first = if has & 4 != 0 { run.u32() } else { None };
        for _ in 0..count {
            let mut or = |bit, usual| if has & bit != 0 { run.u32() } else { Some(usual) };
            let (step, size, flags) = (or(0x100, step)?, or(0x200, size)?, or(0x400, first.take().unwrap_or(flags))?);
            let shown = time.saturating_add((or(0x800, 0)? as i32).into());
            track.samples.push(Sample { at, size, shown, key: flags & 0x1_0000 == 0 });
            at = at.checked_add(size.into())?;
            *time = time.saturating_add(step.into());
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use super::*;
    use crate::clip;

    fn found(name: &str) -> Track {
        let mut file = File::open(clip(name)).unwrap();
        let size = file.metadata().unwrap().len();
        find(&mut file, size).unwrap()
    }

    /// The same pictures, in files that are laid out in all ways there are.
    #[test]
    fn the_layout_of_the_file_makes_no_difference() {
        let plain = found("clip.mp4");
        assert_eq!((plain.size, plain.samples.len(), plain.prefix), ((96, 64), 30, 4));
        let about = |track: &Track| {
            let times = track.samples.iter().map(|s| (s.size, s.shown * 30 / i64::from(track.scale), s.key));
            (times.collect::<Vec<_>>(), track.config.clone(), track.length / i64::from(track.scale))
        };
        for name in ["clip.mov", "quicktime.mov", "fragments.mp4", "upright.mp4"] {
            assert_eq!(about(&found(name)), about(&plain), "{name}");
        }
        assert_eq!(found("upright.mp4").across, (0, 0x1_0000));
    }

    #[test]
    fn it_says_why_there_is_no_video() {
        let mut file = File::open(clip("sound.m4a")).unwrap();
        let size = file.metadata().unwrap().len();
        assert_eq!(find(&mut file, size).unwrap_err(), "it has no video");
        assert!(find(&mut std::io::Cursor::new(b"RIFF....WAVE"), 12).unwrap_err().contains("format"));
    }
}
