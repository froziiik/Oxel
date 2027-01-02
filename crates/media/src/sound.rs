//! The sound of a file as samples, from any point on.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    time::Duration,
};

use symphonia::core::{
    audio::SampleBuffer,
    codecs::{CODEC_TYPE_NULL, Decoder, DecoderOptions},
    errors::Error,
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo},
    io::{MediaSource, MediaSourceStream},
    meta::MetadataOptions,
    probe::Hint,
    units::{Time, TimeBase},
};

/// Damaged parts in a row that are left out before it is given up.
const MAX_MISTAKES: usize = 50;

/// A file in which the names of the parts at `hidden` read as `free`, which every reader passes over.
struct Masked {
    file: File,
    at: u64,
    hidden: Vec<u64>,
}

impl Read for Masked {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(to)?;
        for &name in &self.hidden {
            for (place, byte) in (name..).zip(*b"free") {
                if let Some(here) = place.checked_sub(self.at).filter(|&here| here < n as u64) {
                    to[here as usize] = byte;
                }
            }
        }
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for Masked {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.at = self.file.seek(to)?;
        Ok(self.at)
    }
}

impl MediaSource for Masked {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        self.file.metadata().ok().map(|about| about.len())
    }
}

pub(crate) struct Sound {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    /// A video has other tracks too, and their packets come in between.
    track: u32,
    base: TimeBase,
    /// Where it starts, in the units of `base`.
    from: u64,
    pub rate: u32,
    pub channels: u16,
    pub duration: Option<Duration>,
    /// Never empty before the end.
    samples: Vec<i16>,
    at: usize,
}

impl Sound {
    /// `None` if the file has no sound that can be played, or ends before `from`.
    pub fn open(path: &Path, from: Duration) -> Option<Self> {
        let mut sound = Self::start(path)?;
        if !from.is_zero() {
            let time = Time::from(from.as_secs_f64());
            let to = SeekTo::Time { time, track_id: Some(sound.track) };
            if sound.format.seek(SeekMode::Accurate, to).is_err() {
                // MP4 refuses if any other track ends earlier. Then it's read from the start, without decoding.
                sound = Self::start(path)?;
            }
            sound.decoder.reset();
            sound.from = sound.base.calc_timestamp(time);
        }
        sound.fill();
        (!sound.samples.is_empty()).then_some(sound)
    }

    fn start(path: &Path) -> Option<Self> {
        let mut file = File::open(path).ok()?;
        let size = file.metadata().ok()?.len();
        let hidden = crate::track::notes(&mut file, size);
        file.rewind().ok()?;
        let stream = MediaSourceStream::new(Box::new(Masked { file, at: 0, hidden }), Default::default());
        let options = FormatOptions { enable_gapless: true, ..Default::default() };
        let found = symphonia::default::get_probe().format(&Hint::new(), stream, &options, &MetadataOptions::default());
        let format = found.ok()?.format;
        let (track, base, duration, decoder) = format.tracks().iter().find_map(|track| {
            let about = &track.codec_params;
            if about.codec == CODEC_TYPE_NULL {
                return None;
            }
            let decoder = symphonia::default::get_codecs().make(about, &DecoderOptions::default()).ok()?;
            let base = about.time_base.or_else(|| Some(TimeBase::new(1, about.sample_rate?)))?;
            let length = about.n_frames.map(|n| base.calc_time(n));
            let duration = length.and_then(|t| Duration::try_from_secs_f64(t.seconds as f64 + t.frac).ok());
            Some((track.id, base, duration, decoder))
        })?;
        let (samples, at) = (vec![], 0);
        Some(Self { format, decoder, track, base, from: 0, rate: 0, channels: 0, duration, samples, at })
    }

    /// Decodes the next part. Leaves `samples` empty at the end.
    fn fill(&mut self) {
        self.samples.clear();
        self.at = 0;
        let mut mistakes = 0;
        while mistakes < MAX_MISTAKES {
            let Ok(packet) = self.format.next_packet() else { return };
            if packet.track_id() != self.track || packet.ts().saturating_add(packet.dur()) <= self.from {
                continue;
            }
            let decoded = match self.decoder.decode(&packet) {
                Ok(decoded) => decoded,
                Err(Error::DecodeError(_) | Error::IoError(_)) => {
                    mistakes += 1;
                    continue;
                }
                Err(_) => return,
            };
            let spec = *decoded.spec();
            if decoded.frames() == 0 || spec.rate == 0 || spec.channels.count() == 0 {
                continue;
            }
            let mut buffer = SampleBuffer::<i16>::new(decoded.capacity() as u64, spec);
            buffer.copy_interleaved_ref(decoded);
            (self.rate, self.channels) = (spec.rate, spec.channels.count() as u16);
            // The first part begins a little before the point that was asked for.
            let early = self.base.calc_time(self.from.saturating_sub(packet.ts()));
            let early = ((early.seconds as f64 + early.frac) * f64::from(spec.rate)) as usize * spec.channels.count();
            let Some(rest) = buffer.samples().get(early..).filter(|rest| !rest.is_empty()) else { continue };
            self.samples.extend_from_slice(rest);
            return;
        }
    }
}

impl Iterator for Sound {
    type Item = i16;

    fn next(&mut self) -> Option<i16> {
        let sample = *self.samples.get(self.at)?;
        self.at += 1;
        if self.at == self.samples.len() {
            self.fill();
        }
        Some(sample)
    }
}

impl rodio::Source for Sound {
    fn current_frame_len(&self) -> Option<usize> {
        Some(self.samples.len() - self.at)
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn sample_rate(&self) -> u32 {
        self.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip;

    /// Samples of one channel, and how often they jump more than a quiet tone of 440 Hz can.
    fn heard(name: &str, from: f64) -> Option<(usize, usize)> {
        let sound = Sound::open(&clip(name), Duration::from_secs_f64(from))?;
        assert_eq!((sound.rate, sound.channels), (48_000, 1), "{name}");
        let samples: Vec<i32> = sound.map(i32::from).collect();
        assert!(samples.iter().any(|s| s.abs() > 1000), "{name} is silent");
        Some((samples.len(), samples.windows(2).filter(|w| (w[1] - w[0]).abs() > 600).count()))
    }

    #[test]
    fn only_the_sound_of_a_video_is_heard() {
        for name in ["sound.m4a", "clip.mp4", "clip.mov", "quicktime.mov", "long-sound.mp4"] {
            let (samples, jumps) = heard(name, 0.).unwrap();
            assert!((47_000..50_500).contains(&samples), "{name}: {samples}");
            assert_eq!(jumps, 0, "{name}");
            let length = Sound::open(&clip(name), Duration::ZERO).unwrap().duration.unwrap();
            assert!((0.95..1.1).contains(&length.as_secs_f64()), "{name}: {length:?}");
        }
    }

    #[test]
    fn it_starts_where_it_should_also_after_the_last_picture() {
        for name in ["sound.m4a", "clip.mp4", "clip.mov", "quicktime.mov", "long-sound.mp4"] {
            let (all, _) = heard(name, 0.).unwrap();
            for from in [0.25, 0.75] {
                let (rest, _) = heard(name, from).unwrap();
                let wanted = all - (from * 48_000.) as usize;
                assert!(rest.abs_diff(wanted) < 1_200, "{name} from {from}: {rest}, not {wanted}");
            }
            assert!(Sound::open(&clip(name), Duration::from_secs(5)).is_none(), "{name}");
        }
    }

    #[test]
    fn files_without_sound_have_none() {
        assert!(Sound::open(&clip("upright.mp4"), Duration::ZERO).is_none());
        assert!(Sound::open(Path::new("none.mp3"), Duration::ZERO).is_none());
    }
}
