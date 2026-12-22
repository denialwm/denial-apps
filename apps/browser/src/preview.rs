//! What a tab looks like when it is not on screen: Firefox draws it once,
//! and it fills the tab's card and the zoom between the card and the page.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::RenderImage;
use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, Frame, RgbImage, RgbaImage};

use crate::tabs::data_directory;

/// How much of the screen's own resolution a picture has. Drawing it in full
/// takes a third longer, and it is only seen moving or small.
pub const SCALE: f32 = 0.75;
/// A card's picture, in pixels across.
const CARD: u32 = 600;

/// GPUI's picture of rows of BGRA.
fn picture(width: u32, height: u32, bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    let image = RgbaImage::from_raw(width, height, bgra)?;
    Some(Arc::new(RenderImage::new([Frame::new(image)])))
}

/// Swaps red and blue, which turns RGBA to BGRA and back.
fn swap(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
}

/// The picture Firefox left at `path`, which goes away.
pub fn take(path: &Path, width: u32, height: u32) -> io::Result<Arc<RenderImage>> {
    let read = std::fs::read(path);
    let _ = std::fs::remove_file(path);
    let mut pixels = read?;
    swap(&mut pixels);
    picture(width, height, pixels).ok_or_else(|| io::Error::other("a preview cut short"))
}

/// The card's picture of a whole one, kept under `key` for the next time if
/// there is one.
pub fn card(whole: &RenderImage, key: Option<u64>) -> Option<Arc<RenderImage>> {
    let size = whole.size(0);
    let (width, height) = (size.width.0 as u32, size.height.0 as u32);
    let bgra =
        image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(width, height, whole.as_bytes(0)?)?;
    let across = CARD.min(width);
    let small = image::imageops::thumbnail(&bgra, across, (height * across / width).max(1));
    if let Some(key) = key
        && let Err(error) = keep(&small, key)
    {
        eprintln!("browser: keeping a preview: {error}");
    }
    let (width, height) = small.dimensions();
    picture(width, height, small.into_raw())
}

fn keep(bgra: &RgbaImage, key: u64) -> io::Result<()> {
    let (width, height) = bgra.dimensions();
    let rgb: Vec<u8> = bgra
        .pixels()
        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0]])
        .collect();
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 80)
        .encode(&rgb, width, height, ExtendedColorType::Rgb8)
        .map_err(io::Error::other)?;
    let path = file(key)?;
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new("/")))?;
    std::fs::write(path, jpeg)
}

fn directory() -> io::Result<PathBuf> {
    Ok(data_directory()?.join("previews"))
}

fn file(key: u64) -> io::Result<PathBuf> {
    Ok(directory()?.join(format!("{key}.jpg")))
}

/// The card's picture of the last time.
pub fn kept(key: u64) -> Option<Arc<RenderImage>> {
    let bytes = std::fs::read(file(key).ok()?).ok()?;
    let rgb: RgbImage = image::load_from_memory(&bytes).ok()?.into_rgb8();
    let (width, height) = rgb.dimensions();
    let bgra = rgb
        .pixels()
        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], 255])
        .collect();
    picture(width, height, bgra)
}

/// Deletes the pictures of all tabs but `keys`.
pub fn keep_only(keys: &[u64]) {
    let Ok(entries) = directory().and_then(std::fs::read_dir) else {
        // There are none yet.
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let key = name
            .to_str()
            .and_then(|name| name.strip_suffix(".jpg")?.parse().ok());
        if key.is_some_and(|key: u64| !keys.contains(&key)) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}
