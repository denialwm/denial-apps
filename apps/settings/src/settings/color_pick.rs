//! The dialog that picks a colour: a wheel of hues, fading to white in the
//! middle, and a bar from black to full brightness. Black and white, which are
//! hard to hit on those, have a button each.

use std::f32::consts::PI;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use denial_look::mobile::TOUCH;
use denial_look_gpui::{color as tint, solid};
use gpui::{
    Context, Div, RenderImage, SharedString, Stateful, div, img, linear_color_stop,
    linear_gradient, prelude::*, px, relative,
};
use image::{Frame, RgbaImage};

use super::color::Pad;
use super::parts::Fill;
use super::{Dialog, Settings};
use crate::color::wheel_hue;

/// The wheel's diameter, less in a low window.
const WHEEL: f32 = 224.;
const PUCK: f32 = 30.;
/// The wheel's picture, which is smooth enough to be drawn larger.
const PICTURE: u32 = 256;
/// The brightness bar's height, and its handle's.
const BAR: f32 = 30.;
/// The share of the bar its handle's middle stays away from each end.
const BAR_END: f32 = 0.045;
/// Black and white as `0xrrggbb`.
const BLACK: u32 = 0;
const WHITE: u32 = 0xFF_FFFF;

/// What a colour dialog does with its colour; None is no colour of its own.
pub(super) type OnColor = Rc<dyn Fn(&mut Settings, Option<u32>, &mut Context<Settings>)>;

/// A colour on the wheel and the bar, each 0 to 1. It is kept as these, not as
/// a colour: black and white have no hue to find their place by again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Picked {
    hue: f32,
    saturation: f32,
    brightness: f32,
}

impl Picked {
    fn of(rgb: u32) -> Self {
        let [r, g, b] = [16, 8, 0].map(|shift| (rgb >> shift & 0xFF) as f32 / 255.);
        let brightness = r.max(g).max(b);
        let range = brightness - r.min(g).min(b);
        let hue = if range == 0. {
            0.
        } else if brightness == r {
            (g - b) / range
        } else if brightness == g {
            (b - r) / range + 2.
        } else {
            (r - g) / range + 4.
        };
        Self {
            hue: (hue / 6.).rem_euclid(1.),
            saturation: if brightness == 0. {
                0.
            } else {
                range / brightness
            },
            brightness,
        }
    }

    /// The colour as `0xrrggbb`.
    fn rgb(self) -> u32 {
        [5., 3., 1.].into_iter().fold(0, |rgb, start| {
            let part = (start + self.hue * 6.) % 6.;
            let missing = self.saturation * part.min(4. - part).clamp(0., 1.);
            rgb << 8 | (self.brightness * (1. - missing) * 255.).round() as u32
        })
    }

    /// Where it is on the wheel, from the middle, the edge 1 away.
    fn puck(self) -> (f32, f32) {
        let angle = self.hue * 2. * PI;
        (
            self.saturation * angle.sin(),
            -self.saturation * angle.cos(),
        )
    }

    /// This colour moved to `puck` on the wheel. From black it comes back to
    /// full brightness, or every place on the wheel would be black.
    fn on_wheel(self, puck: (f32, f32)) -> Self {
        let (hue, saturation) = wheel_hue(puck);
        Self {
            hue,
            // The very middle is hard to hit with a finger.
            saturation: if saturation < 0.05 { 0. } else { saturation },
            brightness: if self.brightness == 0. {
                1.
            } else {
                self.brightness
            },
        }
    }
}

/// The wheel at full brightness, made once.
fn wheel_picture() -> Arc<RenderImage> {
    static MADE: OnceLock<Arc<RenderImage>> = OnceLock::new();
    MADE.get_or_init(|| {
        let half = PICTURE as f32 / 2.;
        let picture = RgbaImage::from_fn(PICTURE, PICTURE, |x, y| {
            let from_middle = |at: u32| (at as f32 + 0.5 - half) / half;
            let (hue, saturation) = wheel_hue((from_middle(x), from_middle(y)));
            let [_, r, g, b] = Picked {
                hue,
                saturation,
                brightness: 1.,
            }
            .rgb()
            .to_be_bytes();
            // GPUI takes blue first.
            image::Rgba([b, g, r, 255])
        });
        Arc::new(RenderImage::new([Frame::new(picture)]))
    })
    .clone()
}

impl Settings {
    /// Asks for a colour, starting from `now`. `none` is what the user can go
    /// back to instead of a colour, nothing where they cannot.
    pub(super) fn ask_color(
        &mut self,
        title: SharedString,
        none: SharedString,
        now: Option<u32>,
        save: OnColor,
        cx: &mut Context<Self>,
    ) {
        self.color_picked = now.map(Picked::of);
        self.show(Dialog::Color { title, none, save }, cx);
    }

    /// The colour the dialog has now.
    pub(super) fn picked_color(&self) -> Option<u32> {
        self.color_picked.map(Picked::rgb)
    }

    /// What the dialog holds between its title and its answers.
    pub(super) fn color_controls(&self, none: &SharedString, cx: &mut Context<Self>) -> Div {
        let now = self.picked_color();
        let choice = |id, label: SharedString, choice: Option<u32>, cx: &mut Context<Self>| {
            let fill = if now == choice {
                Fill::Accent
            } else {
                Fill::Control
            };
            self.button(id, label, fill, true, cx, move |this, _, cx| {
                this.color_picked = choice.map(Picked::of);
                cx.notify();
            })
        };
        let choices: Vec<Stateful<Div>> = (!none.is_empty())
            .then(|| choice("color-none", none.clone(), None, cx))
            .into_iter()
            .chain([
                choice("color-black", "Black".into(), Some(BLACK), cx),
                choice("color-white", "White".into(), Some(WHITE), cx),
            ])
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .pt(px(9.))
            .child(div().flex().justify_center().child(self.pick_wheel(cx)))
            .child(self.pick_brightness(cx))
            .child(self.buttons(choices))
    }

    fn pick_wheel(&self, cx: &mut Context<Self>) -> Div {
        let height = self.window_pixels.1 as f32 / self.scale;
        let size = WHEEL.min(height * 0.36);
        let half = size / 2.;
        let puck = self.color_picked.map(|picked| {
            let (x, y) = picked.puck();
            div()
                .absolute()
                .left(px(half + x * half - PUCK / 2.))
                .top(px(half + y * half - PUCK / 2.))
                .size(px(PUCK))
                .rounded_full()
                .border_1()
                .border_color(gpui::black().opacity(0.35))
                .bg(gpui::white())
                .p(px(3.))
                .child(div().size_full().rounded_full().bg(solid(picked.rgb())))
        });
        div()
            .relative()
            .flex_none()
            .size(px(size))
            .child(
                img(wheel_picture())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .rounded_full(),
            )
            .children(puck)
            .child(self.pad(
                "color-pick-wheel".into(),
                cx,
                Rc::new(move |this, (x, y), _: Pad, cx| {
                    let picked = this.color_picked.unwrap_or(Picked::of(WHITE));
                    this.color_picked = Some(picked.on_wheel((x * 2. - 1., y * 2. - 1.)));
                    cx.notify();
                }),
            ))
    }

    fn pick_brightness(&self, cx: &mut Context<Self>) -> Div {
        let picked = self.color_picked.unwrap_or(Picked::of(WHITE));
        let full = Picked {
            brightness: 1.,
            ..picked
        };
        let handle = self.color_picked.map(|picked| {
            div()
                .absolute()
                .left(relative(BAR_END + picked.brightness * (1. - 2. * BAR_END)))
                .top(-px(1.))
                .ml(-px(BAR / 2.))
                .size(px(BAR))
                .rounded_full()
                .border_1()
                .border_color(gpui::black().opacity(0.35))
                .bg(gpui::white())
                .p(px(3.))
                .child(div().size_full().rounded_full().bg(solid(picked.rgb())))
        });
        div()
            .relative()
            .h(px(TOUCH))
            .flex()
            .items_center()
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(BAR))
                    .rounded_full()
                    .border_1()
                    .border_color(tint(self.look.palette.foreground, 0.2))
                    .bg(linear_gradient(
                        90.,
                        linear_color_stop(solid(BLACK), 0.),
                        linear_color_stop(solid(full.rgb()), 1.),
                    ))
                    .children(handle),
            )
            .child(self.pad(
                "color-pick-brightness".into(),
                cx,
                Rc::new(move |this, (x, _), _: Pad, cx| {
                    let picked = this.color_picked.unwrap_or(Picked::of(WHITE));
                    this.color_picked = Some(Picked {
                        brightness: ((x - BAR_END) / (1. - 2. * BAR_END)).clamp(0., 1.),
                        ..picked
                    });
                    cx.notify();
                }),
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_comes_back_as_it_was() {
        for rgb in [
            BLACK, WHITE, 0xFF0000, 0x00FF00, 0x0000FF, 0x8B6AD6, 0x3584E4, 0x123456, 0x808080,
            0xFFFF01, 0x01FEFF, 0xFE00A0,
        ] {
            assert_eq!(Picked::of(rgb).rgb(), rgb, "{rgb:06x}");
        }
    }

    #[test]
    fn the_wheel_has_red_on_top_and_white_in_the_middle() {
        let black = Picked::of(BLACK);
        assert_eq!(black.on_wheel((0., -1.)).rgb(), 0xFF0000);
        assert_eq!(black.on_wheel((0.02, 0.01)).rgb(), WHITE);
        // Beyond the edge is the edge.
        assert_eq!(black.on_wheel((0., 3.)).rgb(), 0x00FFFF);
        let dim = Picked::of(0x800000).on_wheel((0., 1.));
        assert_eq!(dim.rgb(), 0x008080);
    }

    #[test]
    fn a_colour_is_on_the_wheel_where_it_was_picked() {
        let puck = (0.3, 0.6);
        let (x, y) = Picked::of(WHITE).on_wheel(puck).puck();
        assert!((x - puck.0).abs() < 1e-3 && (y - puck.1).abs() < 1e-3);
    }
}
