//! Non-destructive photo editing model and off-thread image transform pipeline:
//! 90-degree rotations, horizontal and vertical flips, and aspect-locked or
//! freeform crop.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageDecoder, ImageFormat};

/// Minimum normalized crop span on each axis so the selection never collapses.
pub const MIN_CROP: f32 = 0.08;

/// Aspect ratio presets for the crop tool.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AspectRatio {
    #[default]
    Free,
    Original,
    Square,
    FourThree,
    ThreeTwo,
    SixteenNine,
}

impl AspectRatio {
    pub const ALL: [AspectRatio; 6] = [
        AspectRatio::Free,
        AspectRatio::Original,
        AspectRatio::Square,
        AspectRatio::FourThree,
        AspectRatio::ThreeTwo,
        AspectRatio::SixteenNine,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AspectRatio::Free => "Free",
            AspectRatio::Original => "Original",
            AspectRatio::Square => "1:1",
            AspectRatio::FourThree => "4:3",
            AspectRatio::ThreeTwo => "3:2",
            AspectRatio::SixteenNine => "16:9",
        }
    }

    /// Desired `width / height` ratio for a photo with pixel aspect `image_aspect`.
    pub fn ratio(self, image_aspect: f32) -> Option<f32> {
        match self {
            AspectRatio::Free => None,
            AspectRatio::Original => Some(image_aspect.max(0.01)),
            AspectRatio::Square => Some(1.0),
            AspectRatio::FourThree => Some(if image_aspect >= 1.0 { 4.0 / 3.0 } else { 3.0 / 4.0 }),
            AspectRatio::ThreeTwo => Some(if image_aspect >= 1.0 { 3.0 / 2.0 } else { 2.0 / 3.0 }),
            AspectRatio::SixteenNine => {
                Some(if image_aspect >= 1.0 { 16.0 / 9.0 } else { 9.0 / 16.0 })
            }
        }
    }
}

/// Normalized crop rectangle in `[0.0, 1.0]` over the rotated and flipped image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CropRect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Default for CropRect {
    fn default() -> Self {
        Self::FULL
    }
}

impl CropRect {
    pub const FULL: Self = Self {
        left: 0.0,
        top: 0.0,
        right: 1.0,
        bottom: 1.0,
    };

    pub fn is_full(&self) -> bool {
        self.left <= 0.002 && self.top <= 0.002 && self.right >= 0.998 && self.bottom >= 0.998
    }

    pub fn width(&self) -> f32 {
        (self.right - self.left).max(0.0)
    }

    pub fn height(&self) -> f32 {
        (self.bottom - self.top).max(0.0)
    }

    /// Largest centered crop inside `0..1` that matches `target_aspect` on an
    /// image whose pixel `width / height` is `image_aspect`.
    pub fn centered_for_aspect(image_aspect: f32, target_aspect: f32) -> Self {
        let image_aspect = image_aspect.max(0.01);
        let target_aspect = target_aspect.max(0.01);
        let (w, h) = if target_aspect > image_aspect {
            (1.0, (image_aspect / target_aspect).clamp(MIN_CROP, 1.0))
        } else {
            ((target_aspect / image_aspect).clamp(MIN_CROP, 1.0), 1.0)
        };
        let dx = (1.0 - w) / 2.0;
        let dy = (1.0 - h) / 2.0;
        Self {
            left: dx,
            top: dy,
            right: 1.0 - dx,
            bottom: 1.0 - dy,
        }
    }

    /// Transforms the crop rectangle when rotating the image 90 degrees clockwise.
    pub fn rotated_cw(self) -> Self {
        Self {
            left: 1.0 - self.bottom,
            top: self.left,
            right: 1.0 - self.top,
            bottom: self.right,
        }
    }

    /// Transforms the crop rectangle when rotating 90 degrees counter-clockwise.
    pub fn rotated_ccw(self) -> Self {
        Self {
            left: self.top,
            top: 1.0 - self.right,
            right: self.bottom,
            bottom: 1.0 - self.left,
        }
    }

    pub fn flipped_h(self) -> Self {
        Self {
            left: 1.0 - self.right,
            right: 1.0 - self.left,
            ..self
        }
    }

    pub fn flipped_v(self) -> Self {
        Self {
            top: 1.0 - self.bottom,
            bottom: 1.0 - self.top,
            ..self
        }
    }

    /// Adjusts `self` by dragging `handle` by normalized `(dx, dy)`, clamping
    /// inside `[0, 1]` and keeping `target_aspect` (if set) on an image of
    /// `image_aspect = width / height`.
    pub fn dragged(
        self,
        handle: CropHandle,
        dx: f32,
        dy: f32,
        image_aspect: f32,
        target_aspect: Option<f32>,
    ) -> Self {
        if handle == CropHandle::Move {
            let w = self.width();
            let h = self.height();
            let left = (self.left + dx).clamp(0.0, (1.0 - w).max(0.0));
            let top = (self.top + dy).clamp(0.0, (1.0 - h).max(0.0));
            return Self {
                left,
                top,
                right: left + w,
                bottom: top + h,
            };
        }

        let mut next = self;
        match handle {
            CropHandle::TopLeft => {
                next.left = (self.left + dx).clamp(0.0, self.right - MIN_CROP);
                next.top = (self.top + dy).clamp(0.0, self.bottom - MIN_CROP);
            }
            CropHandle::TopRight => {
                next.right = (self.right + dx).clamp(self.left + MIN_CROP, 1.0);
                next.top = (self.top + dy).clamp(0.0, self.bottom - MIN_CROP);
            }
            CropHandle::BottomLeft => {
                next.left = (self.left + dx).clamp(0.0, self.right - MIN_CROP);
                next.bottom = (self.bottom + dy).clamp(self.top + MIN_CROP, 1.0);
            }
            CropHandle::BottomRight => {
                next.right = (self.right + dx).clamp(self.left + MIN_CROP, 1.0);
                next.bottom = (self.bottom + dy).clamp(self.top + MIN_CROP, 1.0);
            }
            CropHandle::Left => {
                next.left = (self.left + dx).clamp(0.0, self.right - MIN_CROP);
            }
            CropHandle::Right => {
                next.right = (self.right + dx).clamp(self.left + MIN_CROP, 1.0);
            }
            CropHandle::Top => {
                next.top = (self.top + dy).clamp(0.0, self.bottom - MIN_CROP);
            }
            CropHandle::Bottom => {
                next.bottom = (self.bottom + dy).clamp(self.top + MIN_CROP, 1.0);
            }
            CropHandle::Move => unreachable!(),
        }

        let Some(target) = target_aspect else {
            return next;
        };

        // Enforce `w * image_aspect / h == target`, so `w / h == norm_ratio`.
        let norm_ratio = (target / image_aspect.max(0.01)).max(0.01);
        match handle {
            CropHandle::TopLeft => {
                let mut w = next.right - next.left;
                let mut h = w / norm_ratio;
                if h > next.bottom {
                    h = next.bottom;
                    w = h * norm_ratio;
                }
                if h < MIN_CROP {
                    h = MIN_CROP;
                    w = (h * norm_ratio).min(next.right);
                }
                next.left = (next.right - w).max(0.0);
                next.top = (next.bottom - h).max(0.0);
            }
            CropHandle::TopRight => {
                let mut w = next.right - next.left;
                let mut h = w / norm_ratio;
                if h > next.bottom {
                    h = next.bottom;
                    w = h * norm_ratio;
                }
                if h < MIN_CROP {
                    h = MIN_CROP;
                    w = (h * norm_ratio).min(1.0 - next.left);
                }
                next.right = (next.left + w).min(1.0);
                next.top = (next.bottom - h).max(0.0);
            }
            CropHandle::BottomLeft => {
                let mut w = next.right - next.left;
                let mut h = w / norm_ratio;
                if next.top + h > 1.0 {
                    h = 1.0 - next.top;
                    w = h * norm_ratio;
                }
                if h < MIN_CROP {
                    h = MIN_CROP;
                    w = (h * norm_ratio).min(next.right);
                }
                next.left = (next.right - w).max(0.0);
                next.bottom = (next.top + h).min(1.0);
            }
            CropHandle::BottomRight => {
                let mut w = next.right - next.left;
                let mut h = w / norm_ratio;
                if next.top + h > 1.0 {
                    h = 1.0 - next.top;
                    w = h * norm_ratio;
                }
                if h < MIN_CROP {
                    h = MIN_CROP;
                    w = (h * norm_ratio).min(1.0 - next.left);
                }
                next.right = (next.left + w).min(1.0);
                next.bottom = (next.top + h).min(1.0);
            }
            CropHandle::Left | CropHandle::Right => {
                let cy = (self.top + self.bottom) / 2.0;
                let mut w = next.right - next.left;
                let mut h = (w / norm_ratio).max(MIN_CROP);
                if h > 1.0 {
                    h = 1.0;
                    w = h * norm_ratio;
                    if handle == CropHandle::Left {
                        next.left = (next.right - w).max(0.0);
                    } else {
                        next.right = (next.left + w).min(1.0);
                    }
                }
                let half = h / 2.0;
                let top = (cy - half).clamp(0.0, 1.0 - h);
                next.top = top;
                next.bottom = top + h;
            }
            CropHandle::Top | CropHandle::Bottom => {
                let cx = (self.left + self.right) / 2.0;
                let mut h = next.bottom - next.top;
                let mut w = (h * norm_ratio).max(MIN_CROP);
                if w > 1.0 {
                    w = 1.0;
                    h = w / norm_ratio;
                    if handle == CropHandle::Top {
                        next.top = (next.bottom - h).max(0.0);
                    } else {
                        next.bottom = (next.top + h).min(1.0);
                    }
                }
                let half = w / 2.0;
                let left = (cx - half).clamp(0.0, 1.0 - w);
                next.left = left;
                next.right = left + w;
            }
            CropHandle::Move => unreachable!(),
        }
        next
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CropHandle {
    Move,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Left,
    Right,
    Top,
    Bottom,
}

/// Complete set of edits pending in the basic editor.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EditSpec {
    /// Clockwise 90-degree turns (`0..4`).
    pub quarter_turns: u8,
    pub flip_h: bool,
    pub flip_v: bool,
    pub crop: CropRect,
    pub aspect: AspectRatio,
}

impl EditSpec {
    pub fn is_identity(&self) -> bool {
        self.quarter_turns.is_multiple_of(4) && !self.flip_h && !self.flip_v && self.crop.is_full()
    }

    pub fn rotate_cw(&mut self) {
        self.quarter_turns = (self.quarter_turns + 1) % 4;
        self.crop = self.crop.rotated_cw();
    }

    pub fn rotate_ccw(&mut self) {
        self.quarter_turns = (self.quarter_turns + 3) % 4;
        self.crop = self.crop.rotated_ccw();
    }

    pub fn flip_horizontal(&mut self) {
        if self.quarter_turns.is_multiple_of(2) {
            self.flip_h = !self.flip_h;
        } else {
            self.flip_v = !self.flip_v;
        }
        self.crop = self.crop.flipped_h();
    }

    pub fn flip_vertical(&mut self) {
        if self.quarter_turns.is_multiple_of(2) {
            self.flip_v = !self.flip_v;
        } else {
            self.flip_h = !self.flip_h;
        }
        self.crop = self.crop.flipped_v();
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Applies only rotation and flip (for the live editor preview behind the
    /// crop frame).
    pub fn apply_orientation(&self, mut img: DynamicImage) -> DynamicImage {
        if self.flip_h {
            img = img.fliph();
        }
        if self.flip_v {
            img = img.flipv();
        }
        match self.quarter_turns % 4 {
            1 => img.rotate90(),
            2 => img.rotate180(),
            3 => img.rotate270(),
            _ => img,
        }
    }

    /// Applies rotation, flips, and crop to produce the final saved image.
    pub fn apply_all(&self, img: DynamicImage) -> DynamicImage {
        let oriented = self.apply_orientation(img);
        if self.crop.is_full() {
            return oriented;
        }
        let (w, h) = (oriented.width(), oriented.height());
        let x = ((self.crop.left * w as f32).round() as u32).min(w.saturating_sub(1));
        let y = ((self.crop.top * h as f32).round() as u32).min(h.saturating_sub(1));
        let right = ((self.crop.right * w as f32).round() as u32).clamp(x + 1, w);
        let bottom = ((self.crop.bottom * h as f32).round() as u32).clamp(y + 1, h);
        oriented.crop_imm(x, y, right - x, bottom - y)
    }
}

/// Decodes `source` with its EXIF orientation applied, runs `spec`, and saves
/// atomically either as a new copy beside `source` or replacing `source`.
pub fn save_edited(source: &Path, spec: &EditSpec, replace: bool) -> std::io::Result<PathBuf> {
    let reader = image::ImageReader::open(source)?
        .with_guessed_format()
        .map_err(std::io::Error::other)?;
    let source_format = reader.format();
    let mut decoder = reader.into_decoder().map_err(std::io::Error::other)?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(std::io::Error::other)?;
    img.apply_orientation(orientation);

    let edited = spec.apply_all(img);
    let (out_format, default_ext) = match source_format {
        Some(ImageFormat::Png) => (ImageFormat::Png, "png"),
        Some(ImageFormat::Bmp) => (ImageFormat::Bmp, "bmp"),
        Some(ImageFormat::Jpeg) => (ImageFormat::Jpeg, "jpg"),
        // WebP/GIF/TIFF save cleanly as PNG if alpha is present, else JPEG.
        _ if edited.color().has_alpha() => (ImageFormat::Png, "png"),
        _ => (ImageFormat::Jpeg, "jpg"),
    };

    let target = if replace {
        source.to_path_buf()
    } else {
        next_copy_path(source, default_ext)
    };

    let parent = target
        .parent()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no parent folder"))?;
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("edited");
    let temp = parent.join(format!(".{file_name}.tmp.{}", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let file = File::create(&temp)?;
        let mut writer = BufWriter::new(file);
        match out_format {
            ImageFormat::Jpeg => {
                let rgb = edited.to_rgb8();
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut writer, 92)
                    .encode_image(&rgb)
                    .map_err(std::io::Error::other)?;
            }
            ImageFormat::Png => {
                edited
                    .write_to(&mut writer, ImageFormat::Png)
                    .map_err(std::io::Error::other)?;
            }
            other => {
                edited
                    .write_to(&mut writer, other)
                    .map_err(std::io::Error::other)?;
            }
        }
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&temp);
        return Err(err);
    }
    std::fs::rename(&temp, &target)?;
    Ok(target)
}

fn next_copy_path(source: &Path, fallback_ext: &str) -> PathBuf {
    let parent = source.parent().unwrap_or_else(|| Path::new("."));
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("photo");
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| matches!(e.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png" | "bmp"))
        .unwrap_or(fallback_ext);
    let candidate = parent.join(format!("{stem}_edited.{ext}"));
    if !candidate.exists() {
        return candidate;
    }
    for n in 2..10_000 {
        let candidate = parent.join(format!("{stem}_edited_{n}.{ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem}_edited_{}.{ext}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    #[test]
    fn four_rotations_return_to_original_crop() {
        let rect = CropRect {
            left: 0.1,
            top: 0.2,
            right: 0.7,
            bottom: 0.85,
        };
        let spun = rect.rotated_cw().rotated_cw().rotated_cw().rotated_cw();
        assert!((spun.left - rect.left).abs() < 1e-5);
        assert!((spun.top - rect.top).abs() < 1e-5);
        assert!((spun.right - rect.right).abs() < 1e-5);
        assert!((spun.bottom - rect.bottom).abs() < 1e-5);
    }

    #[test]
    fn crop_drag_respects_square_aspect_and_bounds() {
        let start = CropRect::centered_for_aspect(2.0, 1.0);
        assert!((start.width() - 0.5).abs() < 1e-4);
        assert!((start.height() - 1.0).abs() < 1e-4);
        let shrunk = start.dragged(CropHandle::BottomRight, -0.2, 0.0, 2.0, Some(1.0));
        let pixel_aspect = (shrunk.width() * 2.0) / shrunk.height();
        assert!((pixel_aspect - 1.0).abs() < 1e-3);
        assert!(shrunk.left >= 0.0 && shrunk.right <= 1.0);
        assert!(shrunk.top >= 0.0 && shrunk.bottom <= 1.0);
    }

    #[test]
    fn save_edited_rotates_and_crops_cleanly() {
        let dir = std::env::temp_dir().join(format!("denial-gallery-edit-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let src = dir.join("sample.png");
        let img = RgbImage::from_pixel(100, 60, Rgb([40, 120, 220]));
        img.save(&src).unwrap();

        let mut spec = EditSpec::default();
        spec.rotate_cw();
        spec.crop = CropRect {
            left: 0.0,
            top: 0.0,
            right: 0.5,
            bottom: 0.5,
        };
        let out = save_edited(&src, &spec, false).unwrap();
        assert!(out.file_name().unwrap().to_str().unwrap().contains("_edited"));
        let (w, h) = image::image_dimensions(&out).unwrap();
        // Original 100x60 rotated 90 CW -> 60x100, cropped to half -> 30x50.
        assert_eq!((w, h), (30, 50));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
