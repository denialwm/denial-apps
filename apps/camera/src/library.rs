//! The media in ~/Pictures/Camera (photos and videos), newest first, and
//! their images for the gallery: square thumbnails cached in
//! ~/.cache/denial-camera/thumbnails, screen-sized photos and video poster
//! frames, and the whole photo while it is zoomed, decoded on a thread of
//! their own so the window never waits on disk or ffmpeg.

use std::collections::{HashSet, VecDeque};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::RenderImage;
use image::{DynamicImage, Frame, ImageDecoder, ImageReader, RgbImage, RgbaImage};

/// Side of a thumbnail, px: a third of the 12R's width.
const THUMBNAIL: u32 = 420;
/// Longest side of a photo or video poster as the viewer shows it, px.
const SCREEN: u32 = 2048;
const THUMBNAIL_QUALITY: u8 = 85;

static POSTER_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub enum Request {
    Thumbnail(PathBuf),
    Screen(PathBuf),
    Full(PathBuf),
}

pub enum Loaded {
    Thumbnail(PathBuf, Arc<RenderImage>),
    Screen(PathBuf, Arc<RenderImage>),
    Full(PathBuf, Arc<RenderImage>),
    Failed(PathBuf),
}

pub fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join("Pictures/Camera"))
}

/// True when `path` is a recorded `.mp4` video (case-insensitive).
pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
}

fn is_photo(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jpg"))
}

/// Returns the sibling `.dng` path for a `.jpg` photo when that DNG file exists.
pub fn companion_dng(path: &Path) -> Option<PathBuf> {
    if !is_photo(path) {
        return None;
    }
    let dng = path.with_extension("dng");
    dng.is_file().then_some(dng)
}

/// Checks which entries in `paths` have a sibling `.dng` file.
/// Designed to run off the UI thread; uses a single directory scan for large rolls.
pub(crate) fn companion_dng_flags(paths: &[PathBuf]) -> Vec<bool> {
    if paths.is_empty() {
        return Vec::new();
    }
    if paths.len() <= 16 {
        return paths
            .iter()
            .map(|path| companion_dng(path).is_some())
            .collect();
    }
    let mut dirs = HashSet::new();
    for path in paths {
        if let Some(parent) = path.parent() {
            dirs.insert(parent.to_path_buf());
        }
    }
    let mut dngs = HashSet::new();
    for dir in dirs {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("dng"))
                {
                    dngs.insert(path);
                }
            }
        }
    }
    paths
        .iter()
        .map(|path| is_photo(path) && dngs.contains(&path.with_extension("dng")))
        .collect()
}

/// The photos and videos in ~/Pictures/Camera, newest first by capture timestamp.
pub fn photos() -> Vec<PathBuf> {
    let Some(folder) = folder() else {
        return Vec::new();
    };
    list_media_in(&folder)
}

fn list_media_in(folder: &Path) -> Vec<PathBuf> {
    let mut media: Vec<PathBuf> = std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| is_listed_media(path))
                .collect()
        })
        .unwrap_or_default();
    sort_media(&mut media);
    media
}

fn is_listed_media(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if name.starts_with('.') || name.ends_with(".partial") {
        return false;
    }
    is_photo(path) || is_video(path)
}

pub(crate) fn sort_media(paths: &mut [PathBuf]) {
    paths.sort_by(|a, b| media_sort_key(b).cmp(&media_sort_key(a)));
}

fn media_sort_key(path: &Path) -> (bool, &str, u32, &OsStr) {
    let name = path.file_name().unwrap_or_default();
    let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
        return (false, "", 0, name);
    };
    let Some(rest) = strip_media_prefix(stem) else {
        return (false, "", 0, name);
    };
    if is_timestamp_prefix(rest) {
        let timestamp = &rest[..15];
        let seq = rest
            .get(15..)
            .and_then(|tail| tail.strip_prefix('_'))
            .and_then(|digits| digits.parse::<u32>().ok())
            .unwrap_or(0);
        return (true, timestamp, seq, name);
    }
    (false, "", 0, name)
}

fn strip_media_prefix(stem: &str) -> Option<&str> {
    stem.strip_prefix("IMG_")
        .or_else(|| stem.strip_prefix("VID_"))
}

fn is_timestamp_prefix(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    bytes.len() >= 15
        && bytes[0..8].iter().all(u8::is_ascii_digit)
        && bytes[8] == b'_'
        && bytes[9..15].iter().all(u8::is_ascii_digit)
}

/// Removes `photo` (or video), its cached thumbnail/poster, and its sibling
/// `<stem>.dng` in `Pictures/Camera/` if present. The `raw/<stem>.raw` and
/// `raw/<stem>.txt` tuning notes stay untouched.
pub fn delete(photo: &Path) -> std::io::Result<()> {
    std::fs::remove_file(photo)?;
    if is_video(photo) {
        if let Some(thumbnail) = crate::video::thumbnail_cache_path(photo) {
            let _ = std::fs::remove_file(thumbnail);
        }
        if let Some(poster) = poster_cache_path(photo) {
            let _ = std::fs::remove_file(poster);
        }
    } else {
        if let Some(thumbnail) = thumbnail_path(photo) {
            let _ = std::fs::remove_file(thumbnail);
        }
        if let Some(dng) = companion_dng(photo) {
            let _ = std::fs::remove_file(dng);
        }
    }
    Ok(())
}

fn cache_root() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
}

fn thumbnail_path(photo: &Path) -> Option<PathBuf> {
    Some(
        cache_root()?
            .join("denial-camera/thumbnails")
            .join(photo.file_name()?),
    )
}

fn poster_cache_path(video: &Path) -> Option<PathBuf> {
    let mut name = video.file_name()?.to_os_string();
    name.push(".jpg");
    Some(cache_root()?.join("denial-camera/posters").join(name))
}

/// Serves `requests` until the window goes away: the zoomed photo first,
/// then screen photos, as someone is looking at them, then thumbnails in the
/// order asked. Only the latest zoomed photo asked for is decoded.
pub fn run(requests: async_channel::Receiver<Request>, loaded: async_channel::Sender<Loaded>) {
    let mut full = None;
    let mut screens = VecDeque::new();
    let mut thumbnails = VecDeque::new();
    loop {
        let wait = full.is_none() && screens.is_empty() && thumbnails.is_empty();
        let next = if wait {
            requests.recv_blocking().ok()
        } else {
            requests.try_recv().ok()
        };
        let mut take = |request| match request {
            Request::Full(path) => full = Some(path),
            Request::Screen(path) => screens.push_back(path),
            Request::Thumbnail(path) => thumbnails.push_back(path),
        };
        match next {
            Some(request) => take(request),
            None if wait => return,
            None => {}
        }
        // Take everything asked meanwhile before choosing.
        while let Ok(request) = requests.try_recv() {
            take(request);
        }
        let event = if let Some(path) = full.take() {
            if is_video(&path) {
                match screen(&path) {
                    Some(image) => Loaded::Full(path, image),
                    None => Loaded::Failed(path),
                }
            } else {
                match open_upright_rgb(&path) {
                    Some(rgb) => Loaded::Full(path, render(&rgb)),
                    None => Loaded::Failed(path),
                }
            }
        } else if let Some(path) = screens.pop_front() {
            match screen(&path) {
                Some(image) => Loaded::Screen(path, image),
                None => Loaded::Failed(path),
            }
        } else if let Some(path) = thumbnails.pop_front() {
            match thumbnail(&path) {
                Some(image) => Loaded::Thumbnail(path, image),
                None => Loaded::Failed(path),
            }
        } else {
            continue;
        };
        if loaded.send_blocking(event).is_err() {
            return;
        }
    }
}

fn open_upright_rgb(path: &Path) -> Option<RgbImage> {
    let mut decoder = ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    Some(image.into_rgb8())
}

fn screen(photo: &Path) -> Option<Arc<RenderImage>> {
    if is_video(photo) {
        return video_poster(photo);
    }
    let rgb = open_upright_rgb(photo)?;
    let (width, height) = rgb.dimensions();
    let scale = (SCREEN as f32 / width.max(height) as f32).min(1.0);
    let rgb = if scale < 1.0 {
        image::imageops::thumbnail(
            &rgb,
            (width as f32 * scale).round() as u32,
            (height as f32 * scale).round() as u32,
        )
    } else {
        rgb
    };
    Some(render(&rgb))
}

/// The middle square of `photo` (or video poster thumbnail), from the cache
/// when it is as new as the source file.
fn thumbnail(photo: &Path) -> Option<Arc<RenderImage>> {
    if is_video(photo) {
        return video_thumbnail(photo);
    }
    let cached = thumbnail_path(photo);
    if let Some(cached) = &cached
        && is_cache_fresh(cached, photo)
        && let Ok(image) = image::open(cached)
    {
        return Some(render(&image.into_rgb8()));
    }
    let rgb = open_upright_rgb(photo)?;
    let (width, height) = rgb.dimensions();
    let side = width.min(height);
    let square =
        image::imageops::crop_imm(&rgb, (width - side) / 2, (height - side) / 2, side, side)
            .to_image();
    let small = image::imageops::thumbnail(&square, THUMBNAIL, THUMBNAIL);
    if let Some(cached) = cached {
        let saved = cached
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::File::create(&cached))
            .and_then(|file| {
                image::codecs::jpeg::JpegEncoder::new_with_quality(
                    std::io::BufWriter::new(file),
                    THUMBNAIL_QUALITY,
                )
                .encode_image(&small)
                .map_err(std::io::Error::other)
            });
        if let Err(error) = saved {
            eprintln!(
                "camera: caching the thumbnail of {}: {error}",
                photo.display()
            );
        }
    }
    Some(render(&small))
}

fn video_thumbnail(video: &Path) -> Option<Arc<RenderImage>> {
    let cached = crate::video::thumbnail_cache_path(video)?;
    if is_cache_fresh(&cached, video)
        && let Ok(image) = image::open(&cached)
    {
        return Some(render(&image.into_rgb8()));
    }
    if let Err(error) = crate::video::extract_thumbnail(video, &cached, THUMBNAIL) {
        eprintln!(
            "camera: extracting thumbnail of {}: {error}",
            video.display()
        );
        return None;
    }
    let rgb = image::open(&cached).ok()?.into_rgb8();
    Some(render(&rgb))
}

fn video_poster(video: &Path) -> Option<Arc<RenderImage>> {
    if let Some(cached) = poster_cache_path(video) {
        if is_cache_fresh(&cached, video)
            && let Ok(image) = image::open(&cached)
        {
            return Some(render(&image.into_rgb8()));
        }
        if extract_video_poster(video, &cached, SCREEN).is_ok()
            && let Ok(image) = image::open(&cached)
        {
            return Some(render(&image.into_rgb8()));
        }
    }
    // Fall back to the square cached thumbnail when poster extraction fails.
    video_thumbnail(video)
}

fn is_cache_fresh(cached: &Path, source: &Path) -> bool {
    let modified = |path: &Path| {
        std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
    };
    modified(cached).is_some_and(|cache_mtime| {
        modified(source).is_none_or(|src_mtime| cache_mtime >= src_mtime)
    })
}

fn extract_video_poster(video: &Path, dest: &Path, max_side: u32) -> std::io::Result<()> {
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let seq = POSTER_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut tmp_name = dest
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_else(|| "poster".into());
    tmp_name.push(format!(".poster.{}.{seq}.partial", std::process::id()));
    let tmp = dest.with_file_name(tmp_name);

    let vf = format!(
        "scale='min({max_side},iw)':'min({max_side},ih)':force_original_aspect_ratio=decrease"
    );
    let output = Command::new("ffmpeg")
        .args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(video)
        .args(["-frames:v", "1", "-vf"])
        .arg(&vf)
        .args(["-q:v", "3", "-f", "image2", "-c:v", "mjpeg"])
        .arg(&tmp)
        .stdin(Stdio::null())
        .output();

    let output = match output {
        Ok(out) => out,
        Err(err) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
    };
    if !output.status.success() {
        let _ = std::fs::remove_file(&tmp);
        return Err(std::io::Error::other(format!(
            "ffmpeg poster extraction failed ({})",
            output.status
        )));
    }
    let len = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
    if len == 0 {
        let _ = std::fs::remove_file(&tmp);
        return Err(std::io::Error::other("ffmpeg wrote an empty poster"));
    }
    if let Err(err) = std::fs::rename(&tmp, dest) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

/// GPUI takes BGRA.
fn render(rgb: &RgbImage) -> Arc<RenderImage> {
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

/// When a photo or video was taken, from its name: year, month, day, hour, minute.
pub fn taken(photo: &Path) -> Option<[u32; 5]> {
    let stem = photo.file_stem()?.to_str()?;
    let digits = strip_media_prefix(stem)?;
    if digits.as_bytes().get(8) != Some(&b'_') {
        return None;
    }
    let number = |range: std::ops::Range<usize>| digits.get(range)?.parse::<u32>().ok();
    let year = number(0..4)?;
    let month = number(4..6)?;
    let day = number(6..8)?;
    let hour = number(9..11)?;
    let minute = number(11..13)?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour >= 24 || minute >= 60 {
        return None;
    }
    Some([year, month, day, hour, minute])
}

/// What the gallery tells about a photo or video.
pub struct Info {
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub is_video: bool,
    pub duration_secs: Option<f32>,
    pub has_dng: bool,
    /// From the raw notes kept beside the photo, if any: the sensor, the
    /// exposure in us, the analogue and digital gain.
    pub exposure: Option<(String, f32, f32, f32)>,
    pub exif: Option<crate::exif_read::ExifSummary>,
}

pub fn info(photo: &Path) -> Option<Info> {
    let bytes = std::fs::metadata(photo).ok()?.len();
    if is_video(photo) {
        let duration_secs = crate::video::probe_duration_secs(photo);
        let (width, height) = poster_cache_path(photo)
            .and_then(|poster| image::image_dimensions(poster).ok())
            .or_else(|| {
                crate::video::thumbnail_cache_path(photo)
                    .and_then(|thumb| image::image_dimensions(thumb).ok())
            })
            .unwrap_or((0, 0));
        return Some(Info {
            width,
            height,
            bytes,
            is_video: true,
            duration_secs,
            has_dng: false,
            exposure: None,
            exif: None,
        });
    }

    let (width, height) = image::image_dimensions(photo).ok()?;
    let exif = crate::exif_read::read_jpeg_exif(photo);
    let has_dng = companion_dng(photo).is_some();
    let exposure = photo
        .parent()
        .zip(photo.file_stem())
        .and_then(|(folder, stem)| {
            std::fs::read_to_string(folder.join("raw").join(stem).with_extension("txt")).ok()
        })
        .and_then(|notes| {
            let field = |name: &str| {
                notes
                    .lines()
                    .find_map(|line| line.strip_prefix(name)?.strip_prefix(' '))
                    .map(str::to_owned)
            };
            let number = |name: &str| field(name)?.parse::<f32>().ok();
            Some((
                field("sensor")?,
                number("exposure_us")?,
                number("gain")?,
                number("digital").unwrap_or(1.0),
            ))
        });
    Some(Info {
        width,
        height,
        bytes,
        is_video: false,
        duration_secs: None,
        has_dng,
        exposure,
        exif,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let seq = POSTER_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "denial-camera-library-test-{label}-{}-{seq}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn detects_mp4_videos_case_insensitively() {
        assert!(is_video(Path::new("/tmp/VID_20261228_173000.mp4")));
        assert!(is_video(Path::new("/tmp/VID_20261228_173000.MP4")));
        assert!(is_video(Path::new("/tmp/clip.Mp4")));
        assert!(!is_video(Path::new("/tmp/IMG_20261228_173000.jpg")));
        assert!(!is_video(Path::new("/tmp/VID_20261228_173000.mp4.partial")));
        assert!(!is_video(Path::new("/tmp/VID_20261228_173000")));
    }

    #[test]
    fn parses_taken_for_both_img_and_vid_prefixes() {
        assert_eq!(
            taken(Path::new("/pics/IMG_20261228_173045.jpg")),
            Some([2026, 12, 28, 17, 30])
        );
        assert_eq!(
            taken(Path::new("/pics/VID_20261228_091502_1.mp4")),
            Some([2026, 12, 28, 9, 15])
        );
        assert_eq!(taken(Path::new("/pics/OTHER_20261228_173000.jpg")), None);
        assert_eq!(taken(Path::new("/pics/IMG_20261328_173000.jpg")), None);
        assert_eq!(taken(Path::new("/pics/VID_short.mp4")), None);
    }

    #[test]
    fn sorts_interleaved_photos_and_videos_chronologically_newest_first() {
        let mut items = vec![
            PathBuf::from("/cam/IMG_20261228_173000.jpg"),
            PathBuf::from("/cam/VID_20261228_173002.mp4"),
            PathBuf::from("/cam/IMG_20261228_173005.jpg"),
            PathBuf::from("/cam/VID_20261228_173000_2.mp4"),
            PathBuf::from("/cam/VID_20261228_173000_1.mp4"),
            PathBuf::from("/cam/VID_20261227_080000.mp4"),
            PathBuf::from("/cam/custom_photo.jpg"),
        ];
        sort_media(&mut items);
        let names: Vec<&str> = items
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "IMG_20261228_173005.jpg",
                "VID_20261228_173002.mp4",
                "VID_20261228_173000_2.mp4",
                "VID_20261228_173000_1.mp4",
                "IMG_20261228_173000.jpg",
                "VID_20261227_080000.mp4",
                "custom_photo.jpg",
            ]
        );
    }

    #[test]
    fn lists_media_skips_partial_and_dng_and_finds_companion_dng() {
        let dir = TempDir::new("list-and-dng");
        let jpg_with_dng = dir.path().join("IMG_20261228_173000.jpg");
        let dng = dir.path().join("IMG_20261228_173000.dng");
        let jpg_only = dir.path().join("IMG_20261228_173002.jpg");
        let mp4 = dir.path().join("VID_20261228_173001.mp4");
        let partial_mp4 = dir.path().join("VID_20261228_173003.mp4.partial");
        let partial_jpg = dir.path().join("IMG_20261228_173004.jpg.partial");
        let hidden = dir.path().join(".IMG_20261228_173005.jpg");

        for file in [
            &jpg_with_dng,
            &dng,
            &jpg_only,
            &mp4,
            &partial_mp4,
            &partial_jpg,
            &hidden,
        ] {
            std::fs::write(file, b"test").expect("write fixture");
        }

        let listed = list_media_in(dir.path());
        assert_eq!(
            listed,
            vec![jpg_only.clone(), mp4.clone(), jpg_with_dng.clone()]
        );

        assert_eq!(companion_dng(&jpg_with_dng), Some(dng.clone()));
        assert_eq!(companion_dng(&jpg_only), None);
        assert_eq!(companion_dng(&mp4), None);

        let flags = companion_dng_flags(&listed);
        assert_eq!(flags, vec![false, false, true]);
    }

    #[test]
    fn delete_removes_companion_dng_but_preserves_raw_tuning_notes() {
        let dir = TempDir::new("delete-dng");
        let raw_dir = dir.path().join("raw");
        std::fs::create_dir_all(&raw_dir).expect("raw dir");

        let jpg = dir.path().join("IMG_20261228_180000.jpg");
        let dng = dir.path().join("IMG_20261228_180000.dng");
        let raw_file = raw_dir.join("IMG_20261228_180000.raw");
        let raw_txt = raw_dir.join("IMG_20261228_180000.txt");

        std::fs::write(&jpg, b"jpg").expect("write jpg");
        std::fs::write(&dng, b"dng").expect("write dng");
        std::fs::write(&raw_file, b"raw").expect("write raw");
        std::fs::write(&raw_txt, b"sensor imx\n").expect("write txt");

        delete(&jpg).expect("delete jpg");
        assert!(!jpg.exists());
        assert!(!dng.exists());
        assert!(raw_file.exists());
        assert!(raw_txt.exists());
    }
}
