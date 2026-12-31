//! The first picture of a video. macOS uses AVFoundation; Windows and Linux decode MP4/MOV H.264 frames directly.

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
    report::crash::try_decode(|| portable::first_frame(url)).ok_or("The video is damaged.")?
}

#[cfg(any(not(target_os = "macos"), test))]
mod portable {
    use std::{
        fs::File,
        io::{BufReader, Cursor, Read, Seek, Write},
        path::PathBuf,
        time::Duration,
    };

    use image::{DynamicImage, ImageFormat, RgbaImage, imageops};
    use openh264::{decoder::Decoder, formats::YUVSource};

    use super::Frame;

    /// Longest side of the output thumbnail, matching macOS.
    const MAX_SIDE: u32 = 1440;
    /// Hard safety bounds before allocating decoded RGBA frame buffers.
    const MAX_DECODE_DIM: usize = 8192;
    const MAX_DECODE_PIXELS: usize = 33_554_432;
    /// Cap remote video downloads to match `whole::LARGEST` (100 MB).
    const MAX_VIDEO_BYTES: u64 = 100 << 20;
    /// Cap any single video sample to avoid allocating huge buffers from malformed boxes.
    const MAX_SAMPLE_BYTES: usize = 16 << 20;
    /// Limit how many initial samples we scan to produce the first keyframe.
    const MAX_SAMPLES_TO_SCAN: u32 = 120;
    /// Maximum time to wait when downloading a remote video for thumbnail extraction.
    const FETCH_TIMEOUT: Duration = Duration::from_secs(20);

    pub(super) fn first_frame(url: &str) -> Result<Frame, String> {
        let file = open_source(url)?;
        let size = file.metadata().map_err(|_| "the video can't be read".to_string())?.len();
        first_frame_from_reader(BufReader::new(file), size)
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

    pub(super) fn file_path_from_url(url: &str) -> Option<PathBuf> {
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

    fn open_source(url: &str) -> Result<File, String> {
        if url.starts_with("file://") {
            let path = file_path_from_url(url).ok_or("its address is wrong")?;
            return File::open(path).map_err(|_| "the video file can't be opened".to_string());
        }
        if !url.starts_with("https://") {
            return Err("unsupported video address".into());
        }
        let config =
            ureq::Agent::config_builder().https_only(true).timeout_global(Some(FETCH_TIMEOUT)).max_redirects(5).build();
        let agent = ureq::Agent::new_with_config(config);
        let response = agent.get(url).call().map_err(|_| "the video couldn't be downloaded".to_string())?;
        let mut temp = tempfile::tempfile().map_err(|_| "temporary file couldn't be created".to_string())?;
        let mut reader = response.into_body().into_reader().take(MAX_VIDEO_BYTES + 1);
        let copied = std::io::copy(&mut reader, &mut temp).map_err(|_| "the video couldn't be read".to_string())?;
        if copied > MAX_VIDEO_BYTES {
            return Err("the video is too large".into());
        }
        temp.flush().map_err(|_| "the video couldn't be saved".to_string())?;
        temp.rewind().map_err(|_| "the video couldn't be read".to_string())?;
        Ok(temp)
    }

    /// Converts length-prefixed AVCC NAL units into Annex-B start-code delimited bytes.
    pub(super) fn avcc_to_annex_b(sample: &[u8], nal_len_size: usize) -> Option<Vec<u8>> {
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

    fn encode_yuv_png(yuv: &openh264::decoder::DecodedYUV<'_>) -> Result<Frame, String> {
        let (w, h) = yuv.dimensions();
        let pixels = w.checked_mul(h).ok_or("invalid video dimensions")?;
        if w == 0 || h == 0 || w > MAX_DECODE_DIM || h > MAX_DECODE_DIM || pixels > MAX_DECODE_PIXELS {
            return Err("the video dimensions are unsupported".into());
        }
        let buf_len = pixels.checked_mul(4).ok_or("invalid video dimensions")?;
        let mut rgba = vec![0u8; buf_len];
        yuv.write_rgba8(&mut rgba);
        let img = RgbaImage::from_raw(w as u32, h as u32, rgba).ok_or("frame buffer mismatch")?;
        let longest = img.width().max(img.height());
        let img = if longest > MAX_SIDE {
            let scale = f64::from(MAX_SIDE) / f64::from(longest);
            let nw = ((f64::from(img.width()) * scale).round() as u32).max(1);
            let nh = ((f64::from(img.height()) * scale).round() as u32).max(1);
            imageops::resize(&img, nw, nh, imageops::FilterType::Triangle)
        } else {
            img
        };
        let (fw, fh) = (img.width() as f32, img.height() as f32);
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .map_err(|_| "its first picture can't be saved".to_string())?;
        Ok((png, fw, fh))
    }

    pub(super) fn first_frame_from_reader<R: Read + Seek>(reader: R, size: u64) -> Result<Frame, String> {
        if size == 0 || size > MAX_VIDEO_BYTES {
            return Err("the video size is unsupported".into());
        }
        let mut mp4 =
            mp4::Mp4Reader::read_header(reader, size).map_err(|_| "the video format isn't supported".to_string())?;

        let mut video_track = None;
        let mut saw_other_video = false;
        for (&id, track) in mp4.tracks() {
            if track.track_type().ok() == Some(mp4::TrackType::Video) {
                if track.media_type().ok() == Some(mp4::MediaType::H264) {
                    video_track = Some(id);
                    break;
                }
                saw_other_video = true;
            }
        }
        let track_id = match video_track {
            Some(id) => id,
            None if saw_other_video => return Err("only H.264 video thumbnails are supported".into()),
            None => return Err("no video track found".into()),
        };

        let (nal_len_size, config_annex_b, sample_count) = {
            let track = mp4.tracks().get(&track_id).ok_or("no video track found")?;
            let (w, h) = (usize::from(track.width()), usize::from(track.height()));
            let sizes = &track.trak.mdia.minf.stbl.stsz;
            if w == 0
                || h == 0
                || w > MAX_DECODE_DIM
                || h > MAX_DECODE_DIM
                || w * h > MAX_DECODE_PIXELS
                || sizes.sample_size as usize > MAX_SAMPLE_BYTES
                || sizes.sample_sizes.iter().any(|&n| n as usize > MAX_SAMPLE_BYTES)
            {
                return Err("Unsupported video dimensions or sample size".into());
            }
            let avc1 = track.trak.mdia.minf.stbl.stsd.avc1.as_ref().ok_or("missing H.264 configuration")?;
            let nal_len_size = usize::from((avc1.avcc.length_size_minus_one & 0x03) + 1);
            let mut cfg = Vec::new();
            for sps in &avc1.avcc.sequence_parameter_sets {
                cfg.extend_from_slice(&[0, 0, 0, 1]);
                cfg.extend_from_slice(&sps.bytes);
            }
            for pps in &avc1.avcc.picture_parameter_sets {
                cfg.extend_from_slice(&[0, 0, 0, 1]);
                cfg.extend_from_slice(&pps.bytes);
            }
            (nal_len_size, cfg, track.sample_count())
        };

        if sample_count == 0 {
            return Err("the video has no frames".into());
        }

        let mut decoder = Decoder::new().map_err(|_| "video decoder failed to start".to_string())?;
        if !config_annex_b.is_empty() {
            let _ = decoder.decode(&config_annex_b);
        }

        let limit = sample_count.min(MAX_SAMPLES_TO_SCAN);
        for sample_id in 1..=limit {
            let Ok(Some(sample)) = mp4.read_sample(track_id, sample_id) else { continue };
            if sample.bytes.len() > MAX_SAMPLE_BYTES {
                continue;
            }
            let Some(annex_b) = avcc_to_annex_b(&sample.bytes, nal_len_size) else { continue };
            if let Ok(Some(yuv)) = decoder.decode(&annex_b) {
                return encode_yuv_png(&yuv);
            }
        }

        if let Ok(flushed) = decoder.flush_remaining()
            && let Some(yuv) = flushed.first()
        {
            return encode_yuv_png(yuv);
        }

        Err("the first picture couldn't be decoded".into())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use openh264::{encoder::Encoder, formats::YUVBuffer};

    use super::portable::{avcc_to_annex_b, file_path_from_url, first_frame, first_frame_from_reader};

    /// Splits Annex-B bitstream into individual NAL units (without start codes).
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

    fn make_synthetic_mp4(width: u16, height: u16) -> Vec<u8> {
        let rgb = vec![64u8; usize::from(width) * usize::from(height) * 3];
        let yuv = YUVBuffer::from_rgb_source(openh264::formats::RgbSliceU8::new(&rgb, (width.into(), height.into())));
        let mut encoder = Encoder::new().unwrap();
        let bitstream = encoder.encode(&yuv).unwrap().to_vec();
        let nals = split_annex_b(&bitstream);

        let mut sps = Vec::new();
        let mut pps = Vec::new();
        let mut avcc_sample = Vec::new();
        for nal in nals {
            let nal_type = nal[0] & 0x1f;
            match nal_type {
                7 => sps = nal.to_vec(),
                8 => pps = nal.to_vec(),
                _ => {
                    avcc_sample.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                    avcc_sample.extend_from_slice(nal);
                }
            }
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
        writer
            .write_sample(
                1,
                &mp4::Mp4Sample {
                    start_time: 0,
                    duration: 33,
                    rendering_offset: 0,
                    is_sync: true,
                    bytes: avcc_sample.into(),
                },
            )
            .unwrap();
        writer.write_end().unwrap();
        out.into_inner()
    }

    #[test]
    fn avcc_to_annex_b_converts_length_prefixed_nals_and_rejects_truncated() {
        let sample = [0, 0, 0, 2, 0x65, 0x88, 0, 0, 0, 1, 0x41];
        assert_eq!(avcc_to_annex_b(&sample, 4), Some(vec![0, 0, 0, 1, 0x65, 0x88, 0, 0, 0, 1, 0x41]));

        let two_byte = [0, 2, 0x65, 0x88];
        assert_eq!(avcc_to_annex_b(&two_byte, 2), Some(vec![0, 0, 0, 1, 0x65, 0x88]));

        // Truncated length or payload returns None instead of panicking.
        assert_eq!(avcc_to_annex_b(&[0, 0, 0, 10, 0x65], 4), None);
        assert_eq!(avcc_to_annex_b(&[0, 0], 4), None);
        assert_eq!(avcc_to_annex_b(&[0, 0, 0, 1, 0x65], 0), None);
        assert_eq!(avcc_to_annex_b(&[], 4), None);
    }

    #[test]
    fn file_path_from_url_decodes_and_rejects_invalid_addresses() {
        let path = file_path_from_url("file:///tmp/my%20video.mp4").unwrap();
        assert!(path.to_string_lossy().ends_with("my video.mp4"));
        assert!(file_path_from_url("file:///tmp/bad%00.mp4").is_none());
        assert!(file_path_from_url("https://example.com/v.mp4").is_none());
        assert!(file_path_from_url("javascript:alert(1)").is_none());
    }

    #[test]
    fn extracts_first_frame_png_from_h264_mp4() {
        let bytes = make_synthetic_mp4(64, 48);
        let len = bytes.len() as u64;
        let (png, w, h) = first_frame_from_reader(Cursor::new(bytes), len).unwrap();
        assert_eq!((w, h), (64., 48.));
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let decoded = image::load_from_memory(&png).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (64, 48));
    }

    #[test]
    fn truncated_and_misreported_video_is_refused() {
        let bytes = make_synthetic_mp4(64, 48);
        let refused = |data: &[u8]| {
            assert!(
                report::crash::try_decode(|| first_frame_from_reader(Cursor::new(data), data.len() as u64))
                    .is_none_or(|r| r.is_err())
            )
        };
        for part in 0..12 {
            refused(&bytes[..bytes.len() * part / 12]);
        }
        for (kind, offset, value) in
            [(b"avc1", 28, 0), (b"avc1", 28, u32::MAX), (b"stsz", 12, 0), (b"stsz", 8, u32::MAX)]
        {
            let mut bad = bytes.clone();
            let pos = bad.windows(4).rposition(|w| w == kind).unwrap() + offset;
            bad[pos..pos + 4].copy_from_slice(&value.to_be_bytes());
            refused(&bad);
        }
    }

    #[test]
    fn rejects_corrupt_mp4_and_disallowed_schemes() {
        assert!(first_frame_from_reader(Cursor::new(b"not an mp4".as_slice()), 10).is_err());
        assert!(first_frame_from_reader(Cursor::new(b"".as_slice()), 0).is_err());
        assert!(first_frame("ftp://example.com/video.mp4").is_err());
        assert!(first_frame("javascript:alert(1)").is_err());
    }
}
