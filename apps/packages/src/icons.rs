//! The catalog's icons as GPUI draws them. Arch's AppStream data ships its
//! cached icons as JPEG XL, which GPUI does not read: each is decoded once,
//! when first shown, into a PNG in `~/.cache/denial-packages/icons`, kept
//! until its source changes. PNG icons are drawn as they are.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use jxl_oxide::{JxlImage, PixelFormat};

/// The file GPUI draws for `icon`, decoding it first when it is JPEG XL;
/// None when it cannot be read.
pub fn drawable(icon: &Path) -> Option<PathBuf> {
    if icon.extension().is_none_or(|extension| extension != "jxl") {
        return Some(icon.to_path_buf());
    }
    let cached = cached(icon)?;
    let modified = |path: &Path| fs::metadata(path).and_then(|m| m.modified()).ok();
    if let (Some(done), Some(source)) = (modified(&cached), modified(icon))
        && done >= source
    {
        return Some(cached);
    }
    if let Some(dir) = cached.parent() {
        fs::create_dir_all(dir).ok()?;
    }
    let new = cached.with_extension("new");
    if let Err(error) = decode(icon, &new) {
        let _ = fs::remove_file(&new);
        eprintln!("packages: icon {}: {error}", icon.display());
        return None;
    }
    fs::rename(&new, &cached).ok()?;
    Some(cached)
}

/// Where the PNG of `icon` is kept: its origin, size and name in one file
/// name, as `.../icons/<origin>/<size>/<name>.jxl` is unique.
fn cached(icon: &Path) -> Option<PathBuf> {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?;
    let name = icon.file_stem()?.to_str()?;
    let size = icon.parent()?;
    let origin = size.parent()?;
    let file = format!(
        "{}_{}_{name}.png",
        origin.file_name()?.to_str()?,
        size.file_name()?.to_str()?
    );
    Some(cache.join("denial-packages/icons").join(file))
}

fn decode(icon: &Path, out: &Path) -> Result<(), String> {
    let image = JxlImage::open_with_defaults(icon).map_err(|error| error.to_string())?;
    let color = match image.pixel_format() {
        PixelFormat::Gray => png::ColorType::Grayscale,
        PixelFormat::Graya => png::ColorType::GrayscaleAlpha,
        PixelFormat::Rgb => png::ColorType::Rgb,
        PixelFormat::Rgba => png::ColorType::Rgba,
        other => return Err(format!("unsupported pixels {other:?}")),
    };
    let render = image.render_frame(0).map_err(|error| error.to_string())?;
    let mut stream = render.stream();
    let (width, height) = (stream.width(), stream.height());
    let mut pixels = vec![0u8; (width * height * stream.channels()) as usize];
    stream.write_to_buffer(&mut pixels);
    let file = File::create(out).map_err(|error| error.to_string())?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    encoder.set_color(color);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
    writer
        .write_image_data(&pixels)
        .map_err(|error| error.to_string())?;
    writer.finish().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_names_keep_origin_and_size() {
        let cached = cached(Path::new(
            "/usr/share/swcatalog/icons/archlinux-arch-extra/64x64/firefox_firefox.jxl",
        ))
        .unwrap();
        assert!(
            cached
                .ends_with("denial-packages/icons/archlinux-arch-extra_64x64_firefox_firefox.png")
        );
    }

    #[test]
    fn png_icons_are_drawn_as_they_are() {
        let icon = Path::new("/usr/share/swcatalog/icons/o/64x64/app.png");
        assert_eq!(drawable(icon), Some(icon.to_path_buf()));
    }
}
