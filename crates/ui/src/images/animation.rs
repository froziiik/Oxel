//! GPUI collects every frame before the cache sees the image. Stop at the
//! display budget instead, even for extensionless files already on disk.
use std::{
    fs::File,
    io::{BufRead, BufReader, Seek},
    path::Path,
};

use image::{
    AnimationDecoder, Frame, ImageDecoder, ImageFormat, ImageResult, Rgba,
    codecs::{gif::GifDecoder, webp::WebPDecoder},
};

pub(super) fn load(path: &Path, limit: usize, animate: bool) -> ImageResult<Option<Vec<Frame>>> {
    let file = File::open(path)?;
    // Keep GPUI's local file size limit.
    if file.metadata()?.len() > 128 << 20 {
        return Err(too_large());
    }
    decode(BufReader::new(file), limit, animate)
}

fn too_large() -> image::ImageError {
    image::ImageError::Limits(image::error::LimitError::from_kind(image::error::LimitErrorKind::InsufficientMemory))
}

fn decode(mut reader: impl BufRead + Seek, limit: usize, animate: bool) -> ImageResult<Option<Vec<Frame>>> {
    match image::guess_format(reader.fill_buf()?).ok() {
        Some(ImageFormat::Gif) => frames(GifDecoder::new(reader)?, limit, animate).map(Some),
        Some(ImageFormat::WebP) => {
            let mut decoder = WebPDecoder::new(reader)?;
            if !decoder.has_animation() {
                return Ok(None);
            }
            decoder.set_background_color(Rgba([0; 4]))?;
            frames(decoder, limit, animate).map(Some)
        }
        _ => Ok(None),
    }
}

fn frames<'a>(
    mut decoder: impl ImageDecoder + AnimationDecoder<'a>,
    limit: usize,
    animate: bool,
) -> ImageResult<Vec<Frame>> {
    let (w, h) = decoder.dimensions();
    let size = (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(4))
        .filter(|&n| n > 0 && n <= limit)
        .ok_or_else(too_large)?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(limit as u64);
    decoder.set_limits(limits)?;
    // Also bound the per-frame metadata for tiny animations. Reserve space
    // for the next frame before asking the decoder to allocate its canvas.
    let capacity = (limit / size).min(1024);
    let mut result = Vec::new();
    for frame in decoder.into_frames() {
        let mut frame = frame?;
        for pixel in frame.buffer_mut().as_chunks_mut::<4>().0 {
            pixel.swap(0, 2); // GPUI expects BGRA.
        }
        result.push(frame);
        if !animate {
            break;
        }
        if result.len() == capacity {
            result.truncate(1);
            break;
        }
    }
    if result.is_empty() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "No image frames").into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{
        RgbaImage,
        codecs::{gif::GifEncoder, webp::WebPEncoder},
    };

    fn gif(count: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = GifEncoder::new(&mut bytes);
        for i in 0..count {
            encoder.encode_frame(Frame::new(RgbaImage::from_pixel(4, 4, Rgba([255, i as u8, 0, 255])))).unwrap();
        }
        drop(encoder);
        bytes
    }

    #[gpui_kit::test]
    fn cache_loads_a_preview_and_still_delegates_png(cx: &mut gpui_kit::TestAppContext) {
        use super::super::{Item, bytes};
        let dir = tempfile::tempdir().unwrap();
        let animated = dir.path().join("cached");
        std::fs::write(&animated, gif(10)).unwrap();
        let still = dir.path().join("image.png");
        RgbaImage::new(2, 3).save(&still).unwrap();
        let dirty = std::rc::Rc::new(std::cell::Cell::new(false));
        let preview = cx.update(|cx| Item::new(&animated.into(), 256, dirty.clone(), cx));
        let png = cx.update(|cx| Item::new(&still.into(), 256, dirty, cx));
        cx.run_until_parked();
        assert_eq!(bytes(&preview), 64);
        assert_eq!(bytes(&png), 24);
        let weak = std::sync::Arc::downgrade(&preview.get().unwrap().unwrap());
        drop(preview);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn small_gif_keeps_frames_and_swaps_red_and_blue() {
        let frames = decode(std::io::Cursor::new(gif(2).as_slice()), 1024, true).unwrap().unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].buffer().get_pixel(0, 0).0, [0, 0, 255, 255]);
    }

    #[test]
    fn static_mode_keeps_only_the_first_frame_for_gif_and_webp() {
        let gif_frames = decode(std::io::Cursor::new(gif(4).as_slice()), 1024, false).unwrap().unwrap();
        assert_eq!(gif_frames.len(), 1);
        assert_eq!(gif_frames[0].buffer().get_pixel(0, 0).0, [0, 0, 255, 255]);

        let mut still = Vec::new();
        WebPEncoder::new_lossless(&mut still).encode(&[255, 0, 0, 255], 1, 1, image::ExtendedColorType::Rgba8).unwrap();
        let mut data = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x02".to_vec();
        data.extend([0; 9]);
        data.extend(b"ANIM\x06\0\0\0");
        data.extend([0; 6]);
        for _ in 0..3 {
            data.extend(b"ANMF");
            data.extend(((16 + still.len() - 12) as u32).to_le_bytes());
            data.extend([0; 16]);
            data.extend(&still[12..]);
        }
        let size = (data.len() - 8) as u32;
        data[4..8].copy_from_slice(&size.to_le_bytes());
        assert_eq!(decode(std::io::Cursor::new(data.as_slice()), 128, false).unwrap().unwrap().len(), 1);
    }

    #[test]
    fn cached_gif_stops_before_the_tail_and_leaves_the_file_intact() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("abcdef");
        let mut data = gif(30);
        data.truncate(data.len() / 2);
        std::fs::write(&file, &data).unwrap();
        let frames = load(&file, 4 * 64, true).unwrap().unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(std::fs::read(file).unwrap(), data);
    }

    #[test]
    fn oversized_canvas_is_rejected_before_decoding() {
        let mut data = gif(1);
        data[6..10].fill(255);
        assert!(matches!(
            decode(std::io::Cursor::new(data.as_slice()), 48 << 20, true),
            Err(image::ImageError::Limits(_))
        ));
    }

    #[test]
    fn webp_uses_the_same_budget_and_static_images_use_gpui() {
        let mut still = Vec::new();
        WebPEncoder::new_lossless(&mut still).encode(&[255, 0, 0, 255], 1, 1, image::ExtendedColorType::Rgba8).unwrap();
        assert!(decode(std::io::Cursor::new(still.as_slice()), 128, true).unwrap().is_none());
        // A 1x1 animated canvas with three copies of the lossless image chunk.
        let mut data = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x02".to_vec();
        data.extend([0; 9]);
        data.extend(b"ANIM\x06\0\0\0");
        data.extend([0; 6]);
        for _ in 0..3 {
            data.extend(b"ANMF");
            data.extend(((16 + still.len() - 12) as u32).to_le_bytes());
            data.extend([0; 16]);
            data.extend(&still[12..]);
        }
        let size = (data.len() - 8) as u32;
        data[4..8].copy_from_slice(&size.to_le_bytes());
        assert_eq!(decode(std::io::Cursor::new(data.as_slice()), 128, true).unwrap().unwrap().len(), 3);
        assert_eq!(decode(std::io::Cursor::new(data.as_slice()), 8, true).unwrap().unwrap().len(), 1);
    }
}
