//! The pictures and videos the wallpaper screens offer, and small copies of
//! them. The pictures are Denial's own and the ones in the wallpaper folder,
//! as the shell's picker offers them; the videos are the ones there and in
//! `~/Videos`. What shows where, and setting it, is `denial-wallpaper`'s.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

pub use denial_wallpaper::{DENIAL, name, resource};
use image::imageops::FilterType;

/// Thumbnails keep the picture's shape, their shorter side this long in
/// pixels, so a tile of either screen's shape crops one to cover it.
const THUMB_SIDE: u32 = 585;
/// The previews' picture, uncropped: its longer side, in pixels.
const PREVIEW_SIDE: u32 = 900;

/// A wallpaper to pick: how the shell names it, and a picture of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub resource: String,
    pub name: String,
    /// The picture itself, or None for Denial's own when its file is not
    /// found.
    pub file: Option<PathBuf>,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// Where the shell keeps the colours the wallpaper offers as the accent:
/// `$XDG_STATE_HOME/denial/wallpaper-accents.json`, else under
/// `~/.local/state`.
pub fn accents_file() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join(".local/state")))
        .map(|dir| dir.join("denial/wallpaper-accents.json"))
}

/// The colours the wallpaper offers as the accent, its own first: ARGB, as
/// Denial's settings keep colours. None while the accent is not the
/// wallpaper's.
pub fn accents() -> Vec<u32> {
    accents_file()
        .and_then(|file| std::fs::read(file).ok())
        .map(|bytes| accents_in(&bytes))
        .unwrap_or_default()
}

fn accents_in(bytes: &[u8]) -> Vec<u32> {
    let kept: serde_json::Value = serde_json::from_slice(bytes).unwrap_or_default();
    kept["colors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|color| u32::try_from(color.as_u64()?).ok())
        .collect()
}

fn cache() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join(".cache")))
        .map(|dir| dir.join("denial/settings/wallpapers"))
}

/// The wallpaper folder, as the shell finds it: `$DENIAL_WALLPAPER_DIR`,
/// else `~/Pictures/Wallpapers`. Downloaded wallpapers go there too.
pub fn folder() -> Option<PathBuf> {
    std::env::var_os("DENIAL_WALLPAPER_DIR")
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join("Pictures/Wallpapers")))
}

/// Denial's own wallpaper and the pictures in the wallpaper folder.
pub fn choices() -> Vec<Choice> {
    let mut files: Vec<PathBuf> = folder()
        .and_then(|folder| std::fs::read_dir(folder).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| {
                    matches!(
                        extension.to_ascii_lowercase().as_str(),
                        "jpg" | "jpeg" | "png" | "webp"
                    )
                })
        })
        .collect();
    files.sort();
    let denial = Choice {
        resource: DENIAL.to_owned(),
        name: "Denial".to_owned(),
        file: denial_file(),
    };
    std::iter::once(denial)
        .chain(files.into_iter().map(|file| {
            let resource = resource(&file);
            Choice {
                name: name(&resource),
                resource,
                file: Some(file),
            }
        }))
        .collect()
}

/// The videos in the wallpaper folder and in `~/Videos`, by name, with
/// `playing` first when it is in neither.
pub fn videos(playing: Option<&Path>) -> Vec<PathBuf> {
    let folders = [folder(), home().map(|home| home.join("Videos"))];
    videos_in(folders.iter().flatten().map(PathBuf::as_path), playing)
}

fn videos_in<'a>(folders: impl Iterator<Item = &'a Path>, playing: Option<&Path>) -> Vec<PathBuf> {
    let mut videos: Vec<PathBuf> = folders
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|file| denial_wallpaper::video::is_video(file) && file.is_file())
        .collect();
    videos.sort_by_cached_key(|file| {
        let name = file
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase());
        (name, file.clone())
    });
    videos.dedup();
    if let Some(playing) = playing
        && playing.is_file()
        && !videos.iter().any(|video| video == playing)
    {
        videos.insert(0, playing.to_path_buf());
    }
    videos
}

/// Denial's own wallpaper in the shell's bundle.
pub fn denial_file() -> Option<PathBuf> {
    shell_asset(DENIAL.strip_prefix("asset:")?)
}

/// The file of the picture the shell names `resource`.
pub fn file(resource: &str) -> Option<PathBuf> {
    match resource.strip_prefix("file:") {
        Some(file) => Some(file.into()),
        None => shell_asset(resource.strip_prefix("asset:")?),
    }
}

/// A file of the shell's bundle. A package puts the bundle in
/// `lib/denial/flutter` under the prefix that holds `bin/deniald`, the
/// compositor that started Settings; a phone that runs Denial from a folder
/// has it in `shell` there.
pub fn shell_asset(asset: &str) -> Option<PathBuf> {
    let prefix = std::env::var_os("DENIAL_COMPOSITOR_BINARY")
        .map(PathBuf::from)
        .and_then(|binary| Some(binary.parent()?.parent()?.to_path_buf()));
    prefix
        .iter()
        .flat_map(|prefix| [prefix.join("lib/denial/flutter"), prefix.join("shell")])
        .chain([
            PathBuf::from("/usr/lib/denial/flutter"),
            PathBuf::from("/usr/lib/denial/shell"),
            PathBuf::from("/usr/share/denial/shell"),
        ])
        .map(|bundle| bundle.join("data/flutter_assets").join(asset))
        .find(|file| file.is_file())
}

/// Where the cache keeps `kind` of picture of `file`, its ending included,
/// under the file's name, size and time, so a changed file gets a new one.
fn cached(file: &Path, kind: &str) -> Option<PathBuf> {
    let metadata = std::fs::metadata(file).ok()?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (file, metadata.len(), metadata.modified().ok()).hash(&mut hasher);
    Some(cache()?.join(format!("{:016x}{kind}", hasher.finish())))
}

fn decode(file: &Path) -> Option<image::DynamicImage> {
    image::ImageReader::open(file)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .map_err(|error| eprintln!("settings: reading {}: {error}", file.display()))
        .ok()
}

/// Saves `picture` as `to`, through a file beside it.
fn save(picture: &image::RgbImage, to: &Path) -> Option<()> {
    std::fs::create_dir_all(to.parent()?)
        .map_err(|error| eprintln!("settings: making {}: {error}", to.display()))
        .ok()?;
    let temporary = to.with_extension("new");
    picture
        .save_with_format(&temporary, image::ImageFormat::Jpeg)
        .ok()?;
    std::fs::rename(&temporary, to).ok()
}

/// `file` whole and smaller, for the placement preview, with its size:
/// made once and kept in the cache.
pub fn preview(file: &Path) -> Option<(PathBuf, (u32, u32))> {
    let preview = cached(file, "-whole.jpg")?;
    if preview.is_file() {
        return Some((preview.clone(), image::image_dimensions(&preview).ok()?));
    }
    let picture = decode(file)?
        .thumbnail(PREVIEW_SIDE, PREVIEW_SIDE)
        .into_rgb8();
    save(&picture, &preview)?;
    Some((preview, picture.dimensions()))
}

/// A small picture of `file`, whole, made once and kept in the cache.
pub fn thumbnail(file: &Path) -> Option<PathBuf> {
    let thumb = cached(file, "-whole-small.jpg")?;
    if thumb.is_file() {
        return Some(thumb);
    }
    let picture = decode(file)?;
    let shorter = f64::from(picture.width().min(picture.height()).max(1));
    let side = |length: u32, by: f64| (f64::from(length) * by).ceil() as u32;
    // Shrinks fast to twice the size first: wallpapers run to 40 megapixels.
    let fast = (f64::from(THUMB_SIDE * 2) / shorter).min(1.0);
    let fine = (f64::from(THUMB_SIDE) / shorter).min(1.0);
    let picture = picture
        .thumbnail(side(picture.width(), fast), side(picture.height(), fast))
        .resize(
            side(picture.width(), fine),
            side(picture.height(), fine),
            FilterType::Triangle,
        )
        .into_rgb8();
    save(&picture, &thumb)?;
    Some(thumb)
}

/// A small picture of the video `file`, from one there is already: its still
/// or Gallery's thumbnail.
pub fn video_thumbnail(file: &Path) -> Option<PathBuf> {
    thumbnail(&denial_wallpaper::video::picture(file)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wallpaper_s_accents_are_read_in_order() {
        let kept = br#"{"version":1,"colors":[4289080107,4281019302]}"#;
        assert_eq!(accents_in(kept), [0xFFA6_2B2B, 0xFF2B_2BA6]);
        assert!(accents_in(b"{\"colors\"").is_empty());
    }

    #[test]
    fn videos_are_listed_once_and_the_one_playing_first() {
        let root = std::env::temp_dir().join(format!("settings-videos-{}", std::process::id()));
        let folders = [root.join("Wallpapers"), root.join("Videos")];
        for folder in &folders {
            std::fs::create_dir_all(folder).unwrap();
        }
        for file in [
            "Wallpapers/rain.MP4",
            "Wallpapers/dunes.jpg",
            "Videos/Aurora.mov",
        ] {
            std::fs::write(root.join(file), "").unwrap();
        }
        std::fs::create_dir_all(root.join("Videos/folder.mp4")).unwrap();
        let elsewhere = root.join("elsewhere.mp4");
        std::fs::write(&elsewhere, "").unwrap();
        let listed = |playing: Option<&Path>| {
            videos_in(folders.iter().map(PathBuf::as_path), playing)
                .iter()
                .map(|file| file.file_name().unwrap().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(listed(None), ["Aurora.mov", "rain.MP4"]);
        assert_eq!(
            listed(Some(&root.join("Wallpapers/rain.MP4"))),
            ["Aurora.mov", "rain.MP4"]
        );
        assert_eq!(
            listed(Some(&elsewhere)),
            ["elsewhere.mp4", "Aurora.mov", "rain.MP4"]
        );
        assert_eq!(
            listed(Some(&root.join("gone.mp4"))),
            ["Aurora.mov", "rain.MP4"]
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
