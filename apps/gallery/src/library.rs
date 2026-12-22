//! Media library scanning, albums, favorites, live inotify watching,
//! disk-cached thumbnailing and priority off-thread image decoding.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::CString;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{self, BufWriter};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use async_io::Async;
use gpui::{RenderImage, SharedString};
use image::codecs::gif::GifDecoder;
use image::imageops::FilterType;
use image::{AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::exif::ExifInfo;

/// Square thumbnail edge in physical pixels (crisp at 2x scale up to ~180 lp tiles).
const THUMB_SIDE: u32 = 360;
const THUMB_QUALITY: u8 = 84;
/// Longest edge of screen-sized viewer images.
const SCREEN_SIDE: u32 = 2048;
/// Longest edge of the editor's live preview image.
const EDIT_PREVIEW_SIDE: u32 = 1600;
/// Cap pending thumbnail requests so fast scrolling always serves visible rows first.
const MAX_PENDING_THUMBS: usize = 96;
/// Cap animated GIF frames decoded for the viewer so huge GIFs do not exhaust RAM.
const MAX_GIF_FRAMES: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Photo,
    Video,
}

#[derive(Clone, Debug)]
pub struct MediaItem {
    pub path: PathBuf,
    pub name: SharedString,
    pub name_lower: String,
    pub album_path: PathBuf,
    pub album_name: SharedString,
    pub album_lower: String,
    pub kind: MediaKind,
    /// `[year, month, day, hour, minute]` in local time.
    pub taken: [u32; 5],
    /// Unix seconds for sorting.
    pub timestamp: i64,
    pub bytes: u64,
    /// Oriented pixel dimensions when known (0 when unknown, e.g. videos).
    pub width: u32,
    pub height: u32,
    pub favorite: bool,
}

#[derive(Clone, Debug)]
pub struct Album {
    pub path: PathBuf,
    pub name: SharedString,
    pub cover: Option<PathBuf>,
    pub cover_kind: MediaKind,
    pub count: usize,
    pub newest: i64,
}

/// Complete snapshot produced by a background scan.
#[derive(Clone, Debug, Default)]
pub struct LibrarySnapshot {
    pub items: Vec<MediaItem>,
    pub albums: Vec<Album>,
    pub watched_dirs: Vec<PathBuf>,
}

pub enum DecodeRequest {
    Thumbnail(PathBuf, MediaKind),
    Screen(PathBuf),
    Full(PathBuf),
    EditPreview(PathBuf),
    /// Clears stale queued thumbnail work when the user jumps screens or filters.
    ClearThumbnails,
}

pub enum DecodeResult {
    Thumbnail(PathBuf, Arc<RenderImage>),
    Screen(PathBuf, Arc<RenderImage>),
    Full(PathBuf, Arc<RenderImage>),
    EditPreview(PathBuf, Arc<DynamicImage>, Arc<RenderImage>),
    NoThumbnail(PathBuf),
    Failed(PathBuf),
}

/// Classifies a file extension into `Photo` or `Video`.
pub fn media_kind(path: &Path) -> Option<MediaKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "tif" | "tiff" => Some(MediaKind::Photo),
        "mp4" | "mkv" | "webm" | "mov" | "m4v" | "avi" | "3gp" => Some(MediaKind::Video),
        _ => None,
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn cache_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".cache")))
        .map(|dir| dir.join("denial-gallery"))
}

fn state_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".local/state")))
        .map(|dir| dir.join("denial-gallery"))
}

fn favorites_file() -> Option<PathBuf> {
    state_dir().map(|d| d.join("favorites.json"))
}

fn index_cache_file() -> Option<PathBuf> {
    cache_dir().map(|d| d.join("index-v1.json"))
}

/// Default media roots: XDG Pictures and Videos (or `~/Pictures` and `~/Videos`).
pub fn default_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let xdg = read_xdg_user_dirs();
    for key in ["XDG_PICTURES_DIR", "XDG_VIDEOS_DIR"] {
        if let Some(dir) = xdg.get(key)
            && dir.is_dir()
        {
            roots.push(dir.clone());
        }
    }
    if let Some(home) = home_dir() {
        for sub in ["Pictures", "Videos"] {
            let dir = home.join(sub);
            if dir.is_dir() {
                roots.push(dir);
            }
        }
    }
    dedup_paths(roots)
}

fn read_xdg_user_dirs() -> HashMap<String, PathBuf> {
    let mut map = HashMap::new();
    let Some(home) = home_dir() else {
        return map;
    };
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let Ok(text) = fs::read_to_string(config.join("user-dirs.dirs")) else {
        return map;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let val = val.trim().trim_matches('"');
        let expanded = if let Some(rest) = val.strip_prefix("$HOME/") {
            home.join(rest)
        } else if val == "$HOME" {
            home.clone()
        } else if val.starts_with('/') {
            PathBuf::from(val)
        } else {
            continue;
        };
        map.insert(key.trim().to_owned(), expanded);
    }
    map
}

fn dedup_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for path in paths {
        let key = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen.insert(key) {
            out.push(path);
        }
    }
    out
}

pub fn load_favorites() -> HashSet<PathBuf> {
    let Some(file) = favorites_file() else {
        return HashSet::new();
    };
    let Ok(bytes) = fs::read(file) else {
        return HashSet::new();
    };
    serde_json::from_slice::<Vec<PathBuf>>(&bytes)
        .map(|list| list.into_iter().collect())
        .unwrap_or_default()
}

pub fn save_favorites(favorites: &HashSet<PathBuf>) {
    let Some(file) = favorites_file() else {
        return;
    };
    if let Some(parent) = file.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut list: Vec<&PathBuf> = favorites.iter().collect();
    list.sort();
    let temp = file.with_extension("tmp");
    if let Ok(bytes) = serde_json::to_vec(&list)
        && fs::write(&temp, bytes).is_ok()
    {
        let _ = fs::rename(&temp, &file);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CachedMeta {
    len: u64,
    mtime: i64,
    taken: [u32; 5],
    timestamp: i64,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
}

fn load_index_cache() -> HashMap<String, CachedMeta> {
    let Some(file) = index_cache_file() else {
        return HashMap::new();
    };
    let Ok(bytes) = fs::read(file) else {
        return HashMap::new();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save_index_cache(cache: &HashMap<String, CachedMeta>) {
    let Some(file) = index_cache_file() else {
        return;
    };
    if let Some(parent) = file.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let temp = file.with_extension("tmp");
    if let Ok(bytes) = serde_json::to_vec(cache)
        && fs::write(&temp, bytes).is_ok()
    {
        let _ = fs::rename(&temp, &file);
    }
}

/// Scans `extra_roots` plus default media roots, returning sorted items
/// (newest first), grouped albums, and directories to watch with inotify.
pub fn scan(extra_roots: &[PathBuf], favorites: &HashSet<PathBuf>) -> LibrarySnapshot {
    let mut roots = default_roots();
    for extra in extra_roots {
        if extra.is_dir() {
            roots.push(extra.clone());
        }
    }
    let roots = dedup_paths(roots);

    let mut visited_dirs = HashSet::new();
    let mut watched_dirs = Vec::new();
    let mut raw_files: Vec<(PathBuf, MediaKind, u64, Option<SystemTime>)> = Vec::new();

    let mut stack = roots;
    while let Some(dir) = stack.pop() {
        let canonical = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if !visited_dirs.insert(canonical) {
            continue;
        }
        watched_dirs.push(dir.clone());
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(file_name) = entry.file_name().into_string().ok() else {
                continue;
            };
            if file_name.starts_with('.') {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                // Skip Denial Camera's raw tuning directory.
                if file_name == "raw" && dir.file_name().and_then(|n| n.to_str()) == Some("Camera")
                {
                    continue;
                }
                stack.push(path);
            } else if meta.is_file()
                && let Some(kind) = media_kind(&path)
            {
                raw_files.push((path, kind, meta.len(), meta.modified().ok()));
            }
        }
    }

    let prev_cache = load_index_cache();
    let mut next_cache: HashMap<String, CachedMeta> = HashMap::with_capacity(raw_files.len());
    let mut cache_dirty = false;
    let mut items = Vec::with_capacity(raw_files.len());

    for (path, kind, bytes, mtime) in raw_files {
        let mtime_secs = mtime
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs() as i64);
        let key = path.to_string_lossy().into_owned();
        let (taken, timestamp, width, height) = match prev_cache.get(&key) {
            Some(hit)
                if hit.len == bytes
                    && hit.mtime == mtime_secs
                    && (kind == MediaKind::Video || (hit.width > 0 && hit.height > 0)) =>
            {
                next_cache.insert(key, hit.clone());
                (hit.taken, hit.timestamp, hit.width, hit.height)
            }
            _ => {
                let (taken, timestamp, orientation) =
                    ExifInfo::fast_timestamp_and_orientation(&path, mtime);
                let (width, height) = if kind == MediaKind::Photo {
                    image::ImageReader::open(&path)
                        .ok()
                        .and_then(|r| r.with_guessed_format().ok())
                        .and_then(|r| r.into_dimensions().ok())
                        .map(|(w, h)| {
                            if matches!(orientation, 5..=8) {
                                (h, w)
                            } else {
                                (w, h)
                            }
                        })
                        .unwrap_or((0, 0))
                } else {
                    (0, 0)
                };
                next_cache.insert(
                    key,
                    CachedMeta {
                        len: bytes,
                        mtime: mtime_secs,
                        taken,
                        timestamp,
                        width,
                        height,
                    },
                );
                cache_dirty = true;
                (taken, timestamp, width, height)
            }
        };
        let name_str = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let album_path = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("/"));
        let album_str = album_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Media".to_owned());
        let favorite = favorites.contains(&path);
        items.push(MediaItem {
            path,
            name_lower: name_str.to_lowercase(),
            name: name_str.into(),
            album_path,
            album_lower: album_str.to_lowercase(),
            album_name: album_str.into(),
            kind,
            taken,
            timestamp,
            bytes,
            width,
            height,
            favorite,
        });
    }

    if cache_dirty || next_cache.len() != prev_cache.len() {
        save_index_cache(&next_cache);
    }

    // Newest first, breaking ties cleanly by path descending.
    items.sort_by(|a, b| b.timestamp.cmp(&a.timestamp).then_with(|| b.path.cmp(&a.path)));

    let albums = build_albums(&items);
    LibrarySnapshot {
        items,
        albums,
        watched_dirs,
    }
}

pub fn build_albums(items: &[MediaItem]) -> Vec<Album> {
    let mut by_path: HashMap<PathBuf, Album> = HashMap::new();
    for item in items {
        let entry = by_path
            .entry(item.album_path.clone())
            .or_insert_with(|| Album {
                path: item.album_path.clone(),
                name: item.album_name.clone(),
                cover: Some(item.path.clone()),
                cover_kind: item.kind,
                count: 0,
                newest: item.timestamp,
            });
        entry.count += 1;
        if item.timestamp > entry.newest {
            entry.newest = item.timestamp;
            entry.cover = Some(item.path.clone());
            entry.cover_kind = item.kind;
        }
    }
    let mut albums: Vec<Album> = by_path.into_values().collect();
    albums.sort_by(|a, b| {
        album_rank(&a.name)
            .cmp(&album_rank(&b.name))
            .then_with(|| b.newest.cmp(&a.newest))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    albums
}

fn album_rank(name: &str) -> u8 {
    match name {
        "Camera" => 0,
        "Screenshots" => 1,
        "Pictures" => 2,
        "Wallpapers" => 3,
        "Videos" => 4,
        _ => 10,
    }
}

/// Removes `path` from disk and deletes its cached thumbnail if present.
pub fn delete_media(path: &Path) -> io::Result<()> {
    if let Some(thumb) = thumbnail_cache_path(path) {
        let _ = fs::remove_file(thumb);
    }
    fs::remove_file(path)
}

fn thumbnail_cache_path(path: &Path) -> Option<PathBuf> {
    let meta = fs::metadata(path).ok()?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (path, meta.len(), meta.modified().ok()).hash(&mut hasher);
    Some(
        cache_dir()?
            .join("thumbnails")
            .join(format!("{:016x}.jpg", hasher.finish())),
    )
}

/// Priority decoder worker loop: runs on a dedicated thread so the GPUI window
/// never blocks on image I/O or JPEG/PNG/WebP decoding.
pub fn run_decoder(
    requests: async_channel::Receiver<DecodeRequest>,
    results: async_channel::Sender<DecodeResult>,
) {
    let mut full: Option<PathBuf> = None;
    let mut edit_preview: Option<PathBuf> = None;
    let mut screens: VecDeque<PathBuf> = VecDeque::new();
    let mut thumbnails: VecDeque<(PathBuf, MediaKind)> = VecDeque::new();

    loop {
        let idle = full.is_none()
            && edit_preview.is_none()
            && screens.is_empty()
            && thumbnails.is_empty();
        let first = if idle {
            requests.recv_blocking().ok()
        } else {
            requests.try_recv().ok()
        };

        let mut enqueue = |req: DecodeRequest| match req {
            DecodeRequest::Full(path) => full = Some(path),
            DecodeRequest::EditPreview(path) => edit_preview = Some(path),
            DecodeRequest::Screen(path) => {
                screens.retain(|p| p != &path);
                screens.push_front(path);
                while screens.len() > 6 {
                    screens.pop_back();
                }
            }
            DecodeRequest::Thumbnail(path, kind) => {
                thumbnails.retain(|(p, _)| p != &path);
                thumbnails.push_front((path, kind));
                while thumbnails.len() > MAX_PENDING_THUMBS {
                    thumbnails.pop_back();
                }
            }
            DecodeRequest::ClearThumbnails => {
                thumbnails.clear();
            }
        };

        match first {
            Some(req) => enqueue(req),
            None if idle => return,
            None => {}
        }
        while let Ok(req) = requests.try_recv() {
            enqueue(req);
        }

        let event = if let Some(path) = full.take() {
            match decode_full(&path) {
                Some(img) => DecodeResult::Full(path, img),
                None => DecodeResult::Failed(path),
            }
        } else if let Some(path) = edit_preview.take() {
            match decode_edit_preview(&path) {
                Some((dyn_img, render)) => DecodeResult::EditPreview(path, dyn_img, render),
                None => DecodeResult::Failed(path),
            }
        } else if let Some(path) = screens.pop_front() {
            match decode_screen(&path) {
                Some(img) => DecodeResult::Screen(path, img),
                None => DecodeResult::Failed(path),
            }
        } else if let Some((path, kind)) = thumbnails.pop_front() {
            match decode_thumbnail(&path, kind) {
                Some(img) => DecodeResult::Thumbnail(path, img),
                None => DecodeResult::NoThumbnail(path),
            }
        } else {
            continue;
        };

        if results.send_blocking(event).is_err() {
            return;
        }
    }
}

/// Opens an image with EXIF orientation already applied.
fn open_oriented(path: &Path) -> Option<DynamicImage> {
    let reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).ok()?;
    img.apply_orientation(orientation);
    Some(img)
}

fn decode_full(path: &Path) -> Option<Arc<RenderImage>> {
    let img = open_oriented(path)?;
    Some(to_render_image(&img))
}

fn decode_edit_preview(path: &Path) -> Option<(Arc<DynamicImage>, Arc<RenderImage>)> {
    let img = open_oriented(path)?;
    let (w, h) = (img.width(), img.height());
    let longest = w.max(h);
    let preview = if longest > EDIT_PREVIEW_SIDE {
        let scale = EDIT_PREVIEW_SIDE as f32 / longest as f32;
        img.resize(
            ((w as f32 * scale).round() as u32).max(1),
            ((h as f32 * scale).round() as u32).max(1),
            FilterType::Triangle,
        )
    } else {
        img
    };
    let render = to_render_image(&preview);
    Some((Arc::new(preview), render))
}

fn decode_screen(path: &Path) -> Option<Arc<RenderImage>> {
    // Support animated GIF playback cleanly in the viewer.
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"))
        && let Some(animated) = decode_gif_frames(path)
    {
        return Some(animated);
    }
    let img = open_oriented(path)?;
    let (w, h) = (img.width(), img.height());
    let longest = w.max(h);
    let scaled = if longest > SCREEN_SIDE {
        let scale = SCREEN_SIDE as f32 / longest as f32;
        let tw = ((w as f32 * scale).round() as u32).max(1);
        let th = ((h as f32 * scale).round() as u32).max(1);
        // Fast box shrink first for very large camera photos, then clean resize.
        let fast = if longest > SCREEN_SIDE * 2 {
            img.thumbnail(tw * 2, th * 2)
        } else {
            img
        };
        fast.resize(tw, th, FilterType::Triangle)
    } else {
        img
    };
    Some(to_render_image(&scaled))
}

fn decode_gif_frames(path: &Path) -> Option<Arc<RenderImage>> {
    let file = File::open(path).ok()?;
    let decoder = GifDecoder::new(io::BufReader::new(file)).ok()?;
    let mut frames = Vec::new();
    for frame_res in decoder.into_frames().take(MAX_GIF_FRAMES) {
        let Ok(frame) = frame_res else {
            break;
        };
        let delay = frame.delay();
        let left = frame.left();
        let top = frame.top();
        let mut rgba = frame.into_buffer();
        rgba_to_bgra(&mut rgba);
        frames.push(Frame::from_parts(rgba, left, top, delay));
    }
    if frames.len() <= 1 {
        return None;
    }
    Some(Arc::new(RenderImage::new(frames)))
}

fn decode_thumbnail(path: &Path, kind: MediaKind) -> Option<Arc<RenderImage>> {
    let cached = thumbnail_cache_path(path);
    if let Some(ref thumb_path) = cached
        && thumb_path.is_file()
        && let Ok(img) = image::open(thumb_path)
    {
        return Some(to_render_image(&img));
    }

    match kind {
        MediaKind::Video => decode_video_thumbnail(path, cached.as_deref()),
        MediaKind::Photo => {
            let img = open_oriented(path)?;
            let (w, h) = (img.width(), img.height());
            let side = w.min(h).max(1);
            let cropped = img.crop_imm((w - side) / 2, (h - side) / 2, side, side);
            // Two-stage downscale: rapid shrink for huge camera JPEGs, then crisp Triangle.
            let pre = if side > THUMB_SIDE * 2 {
                cropped.thumbnail(THUMB_SIDE * 2, THUMB_SIDE * 2)
            } else {
                cropped
            };
            let small = pre
                .resize_exact(THUMB_SIDE, THUMB_SIDE, FilterType::Triangle)
                .to_rgb8();
            if let Some(thumb_path) = cached {
                save_jpeg_atomic(&small, &thumb_path);
            }
            Some(rgb_to_render_image(&small))
        }
    }
}

#[derive(Clone, Copy)]
enum VideoThumbTool {
    FfmpegThumbnailer,
    Ffmpeg,
    None,
}

fn video_thumb_tool() -> VideoThumbTool {
    static TOOL: OnceLock<VideoThumbTool> = OnceLock::new();
    *TOOL.get_or_init(|| {
        let on_path = |bin: &str| {
            std::env::var_os("PATH").is_some_and(|path| {
                std::env::split_paths(&path).any(|dir| dir.join(bin).is_file())
            })
        };
        if on_path("ffmpegthumbnailer") {
            VideoThumbTool::FfmpegThumbnailer
        } else if on_path("ffmpeg") {
            VideoThumbTool::Ffmpeg
        } else {
            VideoThumbTool::None
        }
    })
}

fn decode_video_thumbnail(path: &Path, cached: Option<&Path>) -> Option<Arc<RenderImage>> {
    let tool = video_thumb_tool();
    if matches!(tool, VideoThumbTool::None) {
        return None;
    }
    let out = cached?;
    if let Some(parent) = out.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = out.with_extension("vtmp.jpg");
    let ok = match tool {
        VideoThumbTool::FfmpegThumbnailer => Command::new("ffmpegthumbnailer")
            .arg("-i")
            .arg(path)
            .arg("-o")
            .arg(&tmp)
            .args(["-s", "480", "-q", "8"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success()),
        VideoThumbTool::Ffmpeg => Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-ss", "00:00:01", "-i"])
            .arg(path)
            .args([
                "-vframes",
                "1",
                "-vf",
                "scale='if(gt(iw,ih),-1,360)':'if(gt(iw,ih),360,-1)',crop=360:360",
            ])
            .arg(&tmp)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success()),
        VideoThumbTool::None => false,
    };
    if !ok || !tmp.is_file() {
        let _ = fs::remove_file(&tmp);
        return None;
    }
    let img = image::ImageReader::open(&tmp)
        .ok()
        .and_then(|r| r.with_guessed_format().ok())
        .and_then(|r| r.decode().ok());
    let _ = fs::remove_file(&tmp);
    let img = img?;
    let (w, h) = (img.width(), img.height());
    let side = w.min(h).max(1);
    let cropped = img.crop_imm((w - side) / 2, (h - side) / 2, side, side);
    let small = cropped
        .resize_exact(THUMB_SIDE, THUMB_SIDE, FilterType::Triangle)
        .to_rgb8();
    save_jpeg_atomic(&small, out);
    Some(rgb_to_render_image(&small))
}

fn save_jpeg_atomic(rgb: &image::RgbImage, target: &Path) {
    if let Some(parent) = target.parent()
        && fs::create_dir_all(parent).is_err()
    {
        return;
    }
    let tmp = target.with_extension("new");
    let wrote = File::create(&tmp).and_then(|file| {
        image::codecs::jpeg::JpegEncoder::new_with_quality(BufWriter::new(file), THUMB_QUALITY)
            .encode_image(rgb)
            .map_err(io::Error::other)
    });
    if wrote.is_ok() {
        let _ = fs::rename(&tmp, target);
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

/// Converts any `DynamicImage` into a straight BGRA8 `RenderImage` for GPUI.
pub fn to_render_image(img: &DynamicImage) -> Arc<RenderImage> {
    let mut rgba = img.to_rgba8();
    rgba_to_bgra(&mut rgba);
    Arc::new(RenderImage::new([Frame::new(rgba)]))
}

fn rgb_to_render_image(rgb: &image::RgbImage) -> Arc<RenderImage> {
    let (width, height) = rgb.dimensions();
    let mut bgra = Vec::with_capacity(width as usize * height as usize * 4);
    for pixel in rgb.pixels() {
        let [r, g, b] = pixel.0;
        bgra.extend_from_slice(&[b, g, r, 255]);
    }
    Arc::new(RenderImage::new([Frame::new(
        RgbaImage::from_raw(width, height, bgra).expect("image size"),
    )]))
}

fn rgba_to_bgra(rgba: &mut RgbaImage) {
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
}

/// Lightweight inotify watcher over the library's folders so newly captured
/// photos or external edits appear automatically.
pub struct LibraryWatch {
    inotify: Async<OwnedFd>,
    watched: HashMap<PathBuf, i32>,
}

const WATCH_EVENTS: u32 = libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_CLOSE_WRITE;

impl LibraryWatch {
    pub fn new(dirs: &[PathBuf]) -> io::Result<Self> {
        // SAFETY: inotify_init1 takes flags only and returns a fresh fd.
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fd is exclusively owned here.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut watch = Self {
            inotify: Async::new(owned)?,
            watched: HashMap::new(),
        };
        watch.sync(dirs);
        Ok(watch)
    }

    pub fn sync(&mut self, dirs: &[PathBuf]) {
        let wanted: HashSet<&PathBuf> = dirs.iter().collect();
        let gone: Vec<(PathBuf, i32)> = self
            .watched
            .iter()
            .filter(|(dir, _)| !wanted.contains(dir))
            .map(|(dir, &wd)| (dir.clone(), wd))
            .collect();
        for (dir, wd) in gone {
            // SAFETY: removing a valid watch descriptor from our inotify fd.
            unsafe { libc::inotify_rm_watch(self.inotify.get_ref().as_raw_fd(), wd) };
            self.watched.remove(&dir);
        }
        for dir in dirs {
            if self.watched.contains_key(dir) {
                continue;
            }
            if let Ok(c_path) = CString::new(dir.as_os_str().as_bytes()) {
                // SAFETY: c_path is NUL-terminated and fd is valid.
                let wd = unsafe {
                    libc::inotify_add_watch(
                        self.inotify.get_ref().as_raw_fd(),
                        c_path.as_ptr(),
                        WATCH_EVENTS,
                    )
                };
                if wd >= 0 {
                    self.watched.insert(dir.clone(), wd);
                }
            }
        }
    }

    /// Waits until any watched folder reports a filesystem event, draining all
    /// queued events.
    pub async fn changed(&self) -> io::Result<()> {
        let mut buf = [0u8; 4096];
        self.inotify
            .read_with(|fd| {
                // SAFETY: reading into our valid stack buffer from nonblocking inotify fd.
                let n = unsafe {
                    libc::read(
                        fd.as_raw_fd(),
                        buf.as_mut_ptr().cast(),
                        buf.len(),
                    )
                };
                if n < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(n as usize)
                }
            })
            .await?;
        // Drain any remaining queued events so a burst triggers one reload.
        loop {
            let n = unsafe {
                libc::read(
                    self.inotify.get_ref().as_raw_fd(),
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                )
            };
            if n <= 0 {
                break;
            }
        }
        Ok(())
    }
}

/// Ensures `format` is referenced cleanly for tests and helpers.
#[allow(dead_code)]
fn _supported_formats() -> [ImageFormat; 6] {
    [
        ImageFormat::Jpeg,
        ImageFormat::Png,
        ImageFormat::WebP,
        ImageFormat::Gif,
        ImageFormat::Bmp,
        ImageFormat::Tiff,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_photo_and_video_extensions() {
        assert_eq!(media_kind(Path::new("a.JPG")), Some(MediaKind::Photo));
        assert_eq!(media_kind(Path::new("b.webp")), Some(MediaKind::Photo));
        assert_eq!(media_kind(Path::new("c.mp4")), Some(MediaKind::Video));
        assert_eq!(media_kind(Path::new("d.MKV")), Some(MediaKind::Video));
        assert_eq!(media_kind(Path::new("notes.txt")), None);
        assert_eq!(media_kind(Path::new("frame.raw")), None);
    }

    #[test]
    fn builds_albums_with_camera_first() {
        let mk = |album: &str, name: &str, ts: i64| MediaItem {
            path: PathBuf::from(format!("/Pictures/{album}/{name}")),
            name: name.to_owned().into(),
            name_lower: name.to_lowercase(),
            album_path: PathBuf::from(format!("/Pictures/{album}")),
            album_name: album.to_owned().into(),
            album_lower: album.to_lowercase(),
            kind: MediaKind::Photo,
            taken: [2026, 12, 21, 10, 0],
            timestamp: ts,
            bytes: 1024,
            width: 1920,
            height: 1080,
            favorite: false,
        };
        let items = vec![
            mk("Trip", "a.jpg", 300),
            mk("Camera", "b.jpg", 200),
            mk("Camera", "c.jpg", 100),
            mk("Screenshots", "d.png", 150),
        ];
        let albums = build_albums(&items);
        let names: Vec<&str> = albums.iter().map(|a| a.name.as_ref()).collect();
        assert_eq!(names, ["Camera", "Screenshots", "Trip"]);
        assert_eq!(albums[0].count, 2);
        assert_eq!(
            albums[0].cover.as_deref(),
            Some(Path::new("/Pictures/Camera/b.jpg"))
        );
    }
}
