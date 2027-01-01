//! Dedicated worker thread for image thumbnails, screen-sized image previews,
//! and UTF-8 text previews. Everything runs off the main thread; thumbnails
//! are scaled to at most 240 px and cached in `~/.cache/denial-files/thumbnails`
//! so a folder of photos is decoded only once.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use gpui::RenderImage;
use image::{DynamicImage, Frame, ImageDecoder, ImageReader, RgbaImage};

use crate::model::cache_dir;

/// Max side of a list or grid thumbnail (roughly 2x drawn size on a phone).
const THUMB_MAX: u32 = 240;
/// Max side of an inspector or full preview image.
const PREVIEW_MAX: u32 = 1280;
/// Max source image file size we decode for thumbnails (40 MiB).
const MAX_THUMB_BYTES: u64 = 40 * 1024 * 1024;
/// Max bytes read for a quick text preview.
const MAX_TEXT_BYTES: usize = 32 * 1024;

pub enum Request {
    Thumbnail(PathBuf),
    Preview(PathBuf),
    TextPreview(PathBuf),
    /// Clears queued thumbnail work when navigating to another folder.
    ClearThumbnails,
}

pub enum Loaded {
    Thumbnail(PathBuf, Arc<RenderImage>),
    ThumbnailFailed(PathBuf),
    Preview {
        path: PathBuf,
        image: Arc<RenderImage>,
        width: u32,
        height: u32,
    },
    PreviewFailed(PathBuf),
    Text {
        path: PathBuf,
        text: String,
        truncated: bool,
    },
    TextFailed(PathBuf),
}

pub fn spawn() -> (async_channel::Sender<Request>, async_channel::Receiver<Loaded>) {
    let (req_tx, req_rx) = async_channel::unbounded();
    let (res_tx, res_rx) = async_channel::unbounded();
    let _ = std::thread::Builder::new()
        .name("files-thumbs".into())
        .spawn(move || run(req_rx, res_tx));
    (req_tx, res_rx)
}

fn run(requests: async_channel::Receiver<Request>, loaded: async_channel::Sender<Loaded>) {
    let mut preview: Option<PathBuf> = None;
    let mut text: Option<PathBuf> = None;
    let mut thumbnails: VecDeque<PathBuf> = VecDeque::new();

    loop {
        let wait = preview.is_none() && text.is_none() && thumbnails.is_empty();
        let next = if wait {
            requests.recv_blocking().ok()
        } else {
            requests.try_recv().ok()
        };
        let mut take = |request| match request {
            Request::Preview(path) => preview = Some(path),
            Request::TextPreview(path) => text = Some(path),
            Request::Thumbnail(path) => {
                // Keep queue bounded during very rapid scrolling.
                if thumbnails.len() >= 120 {
                    thumbnails.pop_front();
                }
                thumbnails.push_back(path);
            }
            Request::ClearThumbnails => thumbnails.clear(),
        };
        match next {
            Some(request) => take(request),
            None if wait => return,
            None => {}
        }
        while let Ok(request) = requests.try_recv() {
            take(request);
        }

        let event = if let Some(path) = preview.take() {
            match decode_preview(&path) {
                Some((image, width, height)) => Loaded::Preview {
                    path,
                    image,
                    width,
                    height,
                },
                None => Loaded::PreviewFailed(path),
            }
        } else if let Some(path) = text.take() {
            match read_text_preview(&path) {
                Some((content, truncated)) => Loaded::Text {
                    path,
                    text: content,
                    truncated,
                },
                None => Loaded::TextFailed(path),
            }
        } else if let Some(path) = thumbnails.pop_back() {
            // LIFO: whatever scrolled onto screen most recently decodes first.
            match decode_thumbnail(&path) {
                Some(image) => Loaded::Thumbnail(path, image),
                None => Loaded::ThumbnailFailed(path),
            }
        } else {
            continue;
        };

        if loaded.send_blocking(event).is_err() {
            return;
        }
    }
}

fn open_oriented(path: &Path) -> Option<(DynamicImage, u32, u32)> {
    let reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().ok();
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(orientation) = orientation {
        image.apply_orientation(orientation);
    }
    let width = image.width();
    let height = image.height();
    Some((image, width, height))
}

fn to_render_image(image: DynamicImage) -> Arc<RenderImage> {
    let mut rgba: RgbaImage = image.into_rgba8();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Arc::new(RenderImage::new([Frame::new(rgba)]))
}

fn decode_preview(path: &Path) -> Option<(Arc<RenderImage>, u32, u32)> {
    let (image, orig_w, orig_h) = open_oriented(path)?;
    let scaled = if orig_w > PREVIEW_MAX || orig_h > PREVIEW_MAX {
        image.thumbnail(PREVIEW_MAX, PREVIEW_MAX)
    } else {
        image
    };
    Some((to_render_image(scaled), orig_w, orig_h))
}

fn decode_thumbnail(path: &Path) -> Option<Arc<RenderImage>> {
    let meta = fs::metadata(path).ok()?;
    if meta.len() > MAX_THUMB_BYTES {
        return None;
    }
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let cached = thumbnail_cache_path(path, mtime, meta.len());
    if let Some(cache_path) = &cached
        && let Ok(img) = image::open(cache_path)
    {
        return Some(to_render_image(img));
    }

    let (image, w, h) = open_oriented(path)?;
    let small = if w > THUMB_MAX || h > THUMB_MAX {
        image.thumbnail(THUMB_MAX, THUMB_MAX)
    } else {
        image
    };
    if let Some(cache_path) = cached
        && let Some(dir) = cache_path.parent()
        && fs::create_dir_all(dir).is_ok()
    {
        let tmp = cache_path.with_extension("png.new");
        if small.save_with_format(&tmp, image::ImageFormat::Png).is_ok() {
            let _ = fs::rename(&tmp, &cache_path);
        } else {
            let _ = fs::remove_file(&tmp);
        }
    }
    Some(to_render_image(small))
}

fn thumbnail_cache_path(path: &Path, mtime: u64, size: u64) -> Option<PathBuf> {
    let cache = cache_dir()?;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let feed = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    feed(&mut hash, path.as_os_str().as_bytes());
    feed(&mut hash, &mtime.to_le_bytes());
    feed(&mut hash, &size.to_le_bytes());
    Some(
        cache
            .join("denial-files/thumbnails")
            .join(format!("{hash:016x}.png")),
    )
}

fn read_text_preview(path: &Path) -> Option<(String, bool)> {
    let mut file = File::open(path).ok()?;
    let mut buf = vec![0u8; MAX_TEXT_BYTES + 1];
    let mut total = 0;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(_) => return None,
        }
    }
    let truncated = total > MAX_TEXT_BYTES;
    buf.truncate(total.min(MAX_TEXT_BYTES));
    // Skip binary files containing NUL bytes.
    if buf.contains(&0) {
        return None;
    }
    let text = match String::from_utf8(buf) {
        Ok(s) => s,
        Err(err) => {
            let valid = err.utf8_error().valid_up_to();
            if valid == 0 && !err.as_bytes().is_empty() {
                return None;
            }
            let bytes = err.into_bytes();
            String::from_utf8_lossy(&bytes[..valid]).into_owned()
        }
    };
    Some((text, truncated))
}
