//! The folders the wallpapers are kept in.

use std::path::{Path, PathBuf};

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn base(variable: &str, inside_home: &str) -> Option<PathBuf> {
    std::env::var_os(variable)
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join(inside_home)))
}

/// The shell's wallpaper file.
pub fn state_file() -> Option<PathBuf> {
    base("XDG_STATE_HOME", ".local/state").map(|dir| dir.join("denial/wallpaper"))
}

/// What the video player reads.
pub fn video_config() -> Option<PathBuf> {
    base("XDG_CONFIG_HOME", ".config").map(|dir| dir.join("denial/video-wallpaper.conf"))
}

/// Where the videos' stills go.
pub fn stills() -> Option<PathBuf> {
    base("XDG_DATA_HOME", ".local/share").map(|dir| dir.join("denial/live-wallpaper"))
}

/// Gallery's thumbnails.
pub fn gallery_thumbnails() -> Option<PathBuf> {
    base("XDG_CACHE_HOME", ".cache").map(|dir| dir.join("denial-gallery/thumbnails-v2"))
}

/// Writes `bytes` beside `file` and renames them over it, making its folder
/// when missing.
pub fn write_whole(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    // The shell watches for exactly this name beside its file.
    let temporary = file.with_extension("tmp");
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(&temporary, file)
}
