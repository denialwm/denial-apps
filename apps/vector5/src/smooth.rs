//! Sites' icons, as smooth as they get: the renderer reads four pixels of a
//! picture for each it draws, which leaves the edges of one that is much
//! larger ragged. Each is made as large as it is drawn first.

use std::cell::RefCell;
use std::sync::Arc;

use gpui::{App, Image, IntoElement, Pixels, RenderImage, RenderOnce, Window, img, prelude::*, px};
use image::imageops::{FilterType, resize};
use image::{Frame, ImageBuffer, Rgba, RgbaImage};

/// How many are kept.
const KEPT: usize = 128;

thread_local! {
    /// By picture and side in pixels, the last used at the end.
    static MADE: RefCell<Vec<(u64, u32, Arc<RenderImage>)>> = const { RefCell::new(Vec::new()) };
}

/// A square picture `side` large. Where that changes from frame to frame,
/// `largest` is the most it gets to: it is made that large, or half of that
/// and so on, and not anew for each.
#[derive(IntoElement)]
pub struct Smooth {
    pub image: Arc<Image>,
    pub side: Pixels,
    pub largest: Pixels,
    pub radius: Pixels,
}

impl RenderOnce for Smooth {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scale = window.scale_factor();
        let side = level(self.side.into(), self.largest.into());
        let side = ((side * scale).round() as u32).max(1);
        let made = made(&self.image, side, window, cx);
        gpui::div()
            .size(self.side)
            .children(made.map(|made| img(made).size_full().rounded(self.radius)))
    }
}

/// The smallest of `largest`, its half and so on that `side` fits in.
fn level(side: f32, largest: f32) -> f32 {
    let mut level = largest.max(side);
    while level / 2.0 >= side.max(1.0) {
        level /= 2.0;
    }
    level
}

fn made(
    image: &Arc<Image>,
    side: u32,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let id = image.id();
    let found = MADE.with_borrow_mut(|made| {
        let at = made.iter().position(|one| (one.0, one.1) == (id, side))?;
        let one = made.remove(at);
        let picture = one.2.clone();
        made.push(one);
        Some(picture)
    });
    if found.is_some() {
        return found;
    }
    let whole = match image.to_image_data(cx.svg_renderer()) {
        Ok(whole) => whole,
        Err(error) => {
            eprintln!("vector5: a site's icon: {error}");
            return None;
        }
    };
    let picture = smaller(&whole, side).unwrap_or(whole);
    let old = MADE.with_borrow_mut(|made| {
        made.push((id, side, picture.clone()));
        (made.len() > KEPT).then(|| made.remove(0).2)
    });
    if let Some(old) = old {
        cx.drop_image(old, Some(window));
    }
    Some(picture)
}

/// The picture at `side` pixels, or none if it is no larger than that.
fn smaller(whole: &RenderImage, side: u32) -> Option<Arc<RenderImage>> {
    let size = whole.size(0);
    let (width, height) = (size.width.0 as u32, size.height.0 as u32);
    if width.max(height) <= side {
        return None;
    }
    let small = shrink(width, height, whole.as_bytes(0)?, side)?;
    Some(Arc::new(RenderImage::new([Frame::new(small)])))
}

fn shrink(width: u32, height: u32, pixels: &[u8], side: u32) -> Option<RgbaImage> {
    // A clear pixel's color counts for nothing: it would be a rim otherwise.
    let weighed = pixels.chunks_exact(4).flat_map(|pixel| {
        let alpha = f32::from(pixel[3]) / 255.0;
        let color = |at: usize| f32::from(pixel[at]) / 255.0 * alpha;
        [color(0), color(1), color(2), alpha]
    });
    let whole = ImageBuffer::<Rgba<f32>, _>::from_raw(width, height, weighed.collect::<Vec<_>>())?;
    let scale = side as f32 / width.max(height) as f32;
    let to = |length: u32| ((length as f32 * scale).round() as u32).max(1);
    let small = resize(&whole, to(width), to(height), FilterType::CatmullRom);
    let bytes = small.pixels().flat_map(|Rgba([a, b, c, alpha])| {
        let alpha = alpha.clamp(0.0, 1.0);
        let color = |of: &f32| (of / alpha.max(1e-4)).clamp(0.0, 1.0);
        [color(a), color(b), color(c), alpha].map(|part| (part * 255.0).round() as u8)
    });
    RgbaImage::from_raw(small.width(), small.height(), bytes.collect())
}

/// `image` at one size.
pub fn smooth(image: &Arc<Image>, side: f32, radius: Pixels) -> Smooth {
    Smooth {
        image: image.clone(),
        side: px(side),
        largest: px(side),
        radius,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clear_pixel_leaves_no_rim() {
        // White, beside clear black.
        let pixels: Vec<u8> = (0..16)
            .flat_map(|at| if at % 4 < 2 { [255; 4] } else { [0; 4] })
            .collect();
        let small = shrink(4, 4, &pixels, 2).unwrap();
        for pixel in small.pixels().filter(|pixel| pixel[3] > 0) {
            assert_eq!(pixel.0[..3], [255; 3]);
        }
        assert!(small.get_pixel(0, 0)[3] > 200);
        assert!(small.get_pixel(1, 0)[3] < 55);
    }

    #[test]
    fn it_is_made_for_few_sizes() {
        assert_eq!(level(60.0, 67.0), 67.0);
        assert_eq!(level(33.0, 67.0), 33.5);
        assert_eq!(level(10.0, 67.0), 16.75);
        assert_eq!(level(20.0, 20.0), 20.0);
        assert!(level(0.0, 20.0) >= 1.0);
    }
}
