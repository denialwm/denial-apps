//! A video's still, for its thumbnail and its page until it plays.

use std::io;
use std::path::Path;

use image::RgbaImage;

use super::media::{Frame, Info, Media, Next};

/// A first picture darker than this, of 255, is a fade from black.
const DARK: u64 = 18;
/// Where to look instead, in microseconds.
const LATER: i64 = 1_500_000;

/// The picture a video starts with, or one a little later when that is black,
/// upright and with its longest side at most `longest`. The bytes are BGRA,
/// as GPUI takes them.
pub fn still(path: &Path, longest: u32) -> io::Result<RgbaImage> {
    let mut media = Media::open_for_still(path)?;
    let info = media.info();
    let frame = next(&mut media, i64::MIN)?.ok_or_else(|| io::Error::other("no picture in it"))?;
    let first = draw(&mut media, &frame, &info, longest)?;
    if brightness(&first) >= DARK || info.duration < LATER * 2 {
        return Ok(first);
    }
    let later = media
        .seek(LATER)
        .and_then(|()| next(&mut media, LATER))
        .ok()
        .flatten()
        .and_then(|frame| draw(&mut media, &frame, &info, longest).ok());
    Ok(later.unwrap_or(first))
}

fn next(media: &mut Media, from: i64) -> io::Result<Option<Frame>> {
    loop {
        match media.video()? {
            Next::Got(frame) if frame.pts().is_none_or(|pts| pts >= from) => {
                return Ok(Some(frame));
            }
            Next::Got(_) => {}
            Next::Hungry => {
                media.read()?;
            }
            Next::End => return Ok(None),
        }
    }
}

fn draw(media: &mut Media, frame: &Frame, info: &Info, longest: u32) -> io::Result<RgbaImage> {
    let scale = (longest as f32 / info.width.max(info.height).max(1) as f32).min(1.0);
    let side = |length: i32| ((length as f32 * scale).round() as i32).max(1);
    let (mut width, mut height) = (side(info.width), side(info.height));
    if info.rotation % 180 != 0 {
        std::mem::swap(&mut width, &mut height);
    }
    let mut pixels = vec![0; width as usize * height as usize * 4];
    media.convert(frame, &mut pixels, (width, height), true)?;
    for pixel in pixels.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    let stored = RgbaImage::from_raw(width as u32, height as u32, pixels).expect("its own size");
    Ok(match info.rotation {
        90 => image::imageops::rotate90(&stored),
        180 => image::imageops::rotate180(&stored),
        270 => image::imageops::rotate270(&stored),
        _ => stored,
    })
}

fn brightness(image: &RgbaImage) -> u64 {
    let (sum, count) =
        image
            .as_raw()
            .chunks_exact(4)
            .step_by(31)
            .fold((0, 0), |(sum, count), pixel| {
                let light = pixel[..3]
                    .iter()
                    .map(|&value| u64::from(value))
                    .sum::<u64>()
                    / 3;
                (sum + light, count + 1)
            });
    sum / count.max(1)
}
