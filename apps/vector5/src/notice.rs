//! What just happened, said at the bottom for a few seconds, with a button to
//! do something about it. It is a popup window, since Firefox's
//! page lies over ours.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use denial_look::mobile::{GESTURE_INSET, GROUP_HEIGHT, TOUCH};
use denial_look::{INSET, Look, PRESSED_FILL, Spring, SpringParams};
use denial_look_gpui::{color, control_radius, motion, say, shadow, solid};
use gpui::{
    AnyWindowHandle, Bounds, Context, Font, FontWeight, Pixels, SharedString, Size, WeakEntity,
    Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, canvas, div,
    point,
    popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions},
    prelude::*,
    px, size,
};

use crate::browser::Browser;
use crate::home::sheet_fill;
use crate::hover::glows;

/// How long one stays.
pub const STAYS: Duration = Duration::from_secs(5);
/// How wide it gets on a phone or tablet.
const WIDEST: f32 = 480.0;
/// On a computer: how wide, how high, its button, and its distance from the
/// corner.
const DESK_WIDEST: f32 = 360.0;
const DESK_MIN_WIDTH: f32 = 220.0;
const DESK_PLAIN_MIN_WIDTH: f32 = 120.0;
const DESK_HEIGHT: f32 = 48.0;
const DESK_BUTTON: f32 = 36.0;
const DESK_EDGE: f32 = 24.0;
/// Room around the card in its popup window so its shadow is never cut off.
const SHADOW_PAD: f32 = 24.0;
/// How far it rises as it comes in, and drops as it leaves.
const TRAVEL: f32 = 24.0;
/// A small downward kick when a fresh notice replaces one that is already up.
const REPLACE_KICK: f32 = -6.0;

/// From the edge, with a small overshoot, as LIQUID_MOTION.md tunes it.
fn spring_params() -> SpringParams {
    SpringParams::ratio(520.0, 0.74)
}

/// What its button does.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Firefox knows.
    Firefox(i64),
    /// Brings back the tab that was closed.
    Undo,
    /// Brings back the shortcut that was removed.
    Shortcut,
    Nothing,
}

/// Where the popup window sits over its parent, and where the card rests in it
/// with room around it for its shadow and its motion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub window_left: f32,
    pub window_top: f32,
    pub window_width: f32,
    pub window_height: f32,
    pub card_max_width: f32,
    pub card_height: f32,
    pub pad_left: f32,
    pub pad_right: f32,
    pub pad_top: f32,
    pub pad_bottom: f32,
}

impl Layout {
    pub fn for_viewport(viewport: Size<Pixels>, keyboard: f32, desk: bool) -> Self {
        let over_w = f32::from(viewport.width).max(1.0);
        let over_h = f32::from(viewport.height).max(1.0);
        let (card_max_width, card_height, card_slot_left, bottom) = if desk {
            let edge = DESK_EDGE;
            let width = (over_w - 2.0 * edge).clamp(1.0, DESK_WIDEST);
            let left = (over_w - edge - width).max(0.0);
            let bottom = if keyboard > 0.0 {
                keyboard + INSET
            } else {
                edge
            };
            (width, DESK_HEIGHT, left, bottom)
        } else {
            let width = (over_w - 2.0 * INSET).clamp(1.0, WIDEST);
            let left = ((over_w - width) / 2.0).max(0.0);
            let bottom = if keyboard > 0.0 {
                keyboard
            } else {
                GESTURE_INSET
            } + INSET;
            (width, GROUP_HEIGHT, left, bottom)
        };
        let card_right = (card_slot_left + card_max_width).min(over_w);
        let card_top = (over_h - bottom - card_height).max(0.0);
        let pad_left = card_slot_left.min(SHADOW_PAD);
        let pad_right = (over_w - card_right).clamp(0.0, SHADOW_PAD);
        let pad_top = card_top.min(SHADOW_PAD);
        let pad_bottom = (over_h - (card_top + card_height)).clamp(0.0, TRAVEL.max(SHADOW_PAD));
        Self {
            window_left: card_slot_left - pad_left,
            window_top: card_top - pad_top,
            window_width: pad_left + card_max_width + pad_right,
            window_height: pad_top + card_height + pad_bottom,
            card_max_width,
            card_height,
            pad_left,
            pad_right,
            pad_top,
            pad_bottom,
        }
    }
}

pub struct Notice {
    look: Rc<Look>,
    font: Font,
    browser: WeakEntity<Browser>,
    parent: AnyWindowHandle,
    text: SharedString,
    button: Option<(SharedString, Act)>,
    /// There is a pointer to show.
    desk: bool,
    layout: Layout,
    /// 0 is out below, 1 in place.
    at: Spring,
    /// The first frame has drawn, so the enter spring has started.
    started: bool,
    leaving: bool,
    removing: bool,
    /// The card's resting rectangle, last published as the window's input
    /// region so the transparent margin passes clicks through to the page.
    input_rect: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Notice {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        look: Rc<Look>,
        font: Font,
        browser: WeakEntity<Browser>,
        parent: AnyWindowHandle,
        text: SharedString,
        button: Option<(SharedString, Act)>,
        desk: bool,
        layout: Layout,
    ) -> Self {
        let at = look.spring(spring_params(), 0.0);
        Self {
            look,
            font,
            browser,
            parent,
            text,
            button,
            desk,
            layout,
            at,
            started: false,
            leaving: false,
            removing: false,
            input_rect: Rc::new(Cell::new(None)),
        }
    }

    /// Replaces what the notice says in place, catching it mid-exit or giving
    /// it a small nudge when it is already resting. Returns false once the
    /// window is already being removed.
    pub fn replace(
        &mut self,
        look: Rc<Look>,
        text: SharedString,
        button: Option<(SharedString, Act)>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.removing {
            return false;
        }
        let now = Instant::now();
        if self.look.duration_scale != look.duration_scale {
            self.at = look.spring(spring_params(), self.at.value());
        }
        self.look = look;
        self.text = text;
        self.button = button;
        self.input_rect.set(None);
        let was_leaving = std::mem::replace(&mut self.leaving, false);
        if self.started {
            self.at.set_target(1.0, now);
            if !was_leaving && self.at.value() > 0.85 {
                self.at.kick(REPLACE_KICK, now);
            }
        }
        cx.notify();
        true
    }

    /// Starts the exit motion and lets pointer input pass through at once.
    pub fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.leaving {
            return;
        }
        self.leaving = true;
        if !self.started {
            self.removing = true;
            window.remove_window();
            return;
        }
        self.input_rect.set(None);
        window.set_input_region(Some(&[]));
        self.at.set_target(0.0, Instant::now());
        if self.gone() {
            self.removing = true;
            window.remove_window();
            return;
        }
        cx.notify();
    }

    fn gone(&self) -> bool {
        self.leaving && (self.at.at_rest() || self.at.value() <= 0.004)
    }
}

/// The window it is in, over whatever is at the bottom of `parent`.
pub fn window_options(parent: &Window, layout: Layout) -> WindowOptions {
    // The anchor is in the screen's units.
    let zoom = gpui::app_zoom();
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(layout.window_width), px(layout.window_height)),
        ))),
        window_background: WindowBackgroundAppearance::Transparent,
        titlebar: None,
        focus: false,
        // An unfocused popup still animates at the display's full rate.
        inactive_frame_interval: None,
        kind: WindowKind::AnchoredPopup(PopupOptions {
            parent: parent.window_handle(),
            anchor_rect: Bounds::new(
                point(
                    px((layout.window_left * zoom).round()),
                    px((layout.window_top * zoom).round()),
                ),
                size(px(1.), px(1.)),
            ),
            anchor: PopupAnchor::TopLeft,
            gravity: PopupGravity::BottomRight,
            constraint_adjustment: PopupConstraintAdjustment::empty(),
            offset: point(px(0.), px(0.)),
            grab: false,
        }),
        ..Default::default()
    }
}

impl Render for Notice {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        if !self.started {
            self.started = true;
            if !self.leaving {
                self.at.set_target(1.0, now);
            }
        }
        let at = self.at.advance(now);
        if self.gone() {
            if !self.removing {
                self.removing = true;
                cx.defer_in(window, |_, window, _| window.remove_window());
            }
        } else {
            motion::drive(window, !self.at.at_rest());
        }
        let shown = at.clamp(0.0, 1.0);
        let travel = self.layout.pad_bottom.min(TRAVEL);
        let offset_y = (1.0 - at) * travel;
        let palette = &self.look.palette;
        let pressed = color(palette.foreground, PRESSED_FILL);
        let height = self.layout.card_height;
        let button_height = if self.desk { DESK_BUTTON } else { TOUCH };
        let button_pad = (height - button_height) / 2.0;
        let card_right_pad = if self.button.is_some() {
            button_pad
        } else {
            16.0
        };
        let min_width = if self.button.is_some() {
            DESK_MIN_WIDTH
        } else {
            DESK_PLAIN_MIN_WIDTH
        };
        let notice = cx.entity().downgrade();
        let input_rect = self.input_rect.clone();
        let pad_top = self.layout.pad_top;
        let leaving = self.leaving;
        let track = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                if leaving {
                    return;
                }
                let resting = Bounds::new(point(bounds.origin.x, px(pad_top)), bounds.size);
                if input_rect.get() != Some(resting) {
                    input_rect.set(Some(resting));
                    let notice = notice.clone();
                    window.defer(cx, move |window, cx| {
                        if notice
                            .read_with(cx, |this, _| !this.leaving)
                            .unwrap_or(false)
                        {
                            window.set_input_region(Some(&[resting]));
                        }
                    });
                }
            },
        )
        .absolute()
        .inset_0();
        let card = div()
            .relative()
            .h(px(height))
            .when(self.desk, |card| {
                card.min_w(px(min_width.min(self.layout.card_max_width)))
                    .max_w(px(self.layout.card_max_width))
            })
            .when(!self.desk, |card| card.w_full())
            .flex()
            .items_center()
            .gap(px(if self.desk { 14. } else { 8. }))
            .pl(px(16.))
            .pr(px(card_right_pad))
            .opacity(shown)
            .rounded(px(self.look.group_radius()))
            .bg(if self.desk {
                sheet_fill(&self.look)
            } else {
                color(palette.glass, 0.97)
            })
            .border(px(denial_look::floating::EDGE_WIDTH))
            .border_color(color(palette.foreground, palette.edge_alpha))
            .shadow(shadow(&self.look))
            .child(track)
            .child(
                div()
                    .flex_auto()
                    .min_w_0()
                    .truncate()
                    .child(self.text.clone()),
            )
            .children(self.button.clone().map(|(label, act)| {
                div()
                    .id("act")
                    .flex_none()
                    .h(px(button_height))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .rounded(control_radius(&self.look))
                    .cursor_pointer()
                    .map(|button| {
                        if self.desk {
                            glows(button, &self.look)
                        } else {
                            button
                        }
                    })
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(solid(self.look.accent_text))
                    .active(move |style| style.bg(pressed))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.leaving {
                            return;
                        }
                        let browser = this.browser.clone();
                        let parent = this.parent;
                        this.leave(window, cx);
                        cx.defer(move |cx| {
                            let _ = parent.update(cx, |_, window, cx| {
                                let _ =
                                    browser.update(cx, |browser, cx| browser.act(act, window, cx));
                            });
                        });
                    }))
                    .child(say(label))
            }));
        div()
            .size_full()
            .relative()
            .font(self.font.clone())
            .text_size(px(if self.desk { 14. } else { 15. }))
            .text_color(solid(palette.foreground))
            .child(
                div()
                    .absolute()
                    .left(px(self.layout.pad_left))
                    .right(px(self.layout.pad_right))
                    .top(px(self.layout.pad_top + offset_y))
                    .h(px(height))
                    .flex()
                    .when(self.desk, |slot| slot.justify_end())
                    .child(card),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_places_notice_at_bottom_right_inside_parent() {
        let viewport = size(px(1280.0), px(860.0));
        let layout = Layout::for_viewport(viewport, 0.0, true);
        let card_right = layout.window_left + layout.window_width - layout.pad_right;
        let card_bottom = layout.window_top + layout.pad_top + layout.card_height;
        assert_eq!(card_right, 1280.0 - DESK_EDGE);
        assert_eq!(card_bottom, 860.0 - DESK_EDGE);
        assert_eq!(layout.card_max_width, DESK_WIDEST);
        assert_eq!(layout.card_height, DESK_HEIGHT);
        assert!(layout.window_left >= 0.0);
        assert!(layout.window_top >= 0.0);
        assert!(layout.window_left + layout.window_width <= 1280.0);
        assert!(layout.window_top + layout.window_height <= 860.0);
        assert_eq!(layout.pad_bottom, TRAVEL);
    }

    #[test]
    fn mobile_keeps_notice_centered_above_gesture_inset() {
        let viewport = size(px(412.0), px(915.0));
        let layout = Layout::for_viewport(viewport, 0.0, false);
        let card_left = layout.window_left + layout.pad_left;
        let card_right = card_left + layout.card_max_width;
        let card_bottom = layout.window_top + layout.pad_top + layout.card_height;
        assert!((card_left - INSET).abs() < 0.01);
        assert!(((412.0 - card_right) - INSET).abs() < 0.01);
        assert!((card_bottom - (915.0 - GESTURE_INSET - INSET)).abs() < 0.01);
        assert!(layout.window_left >= 0.0);
        assert!(layout.window_left + layout.window_width <= 412.0);
        assert!(layout.window_top + layout.window_height <= 915.0);
        assert_eq!(layout.pad_bottom, TRAVEL);
    }

    #[test]
    fn spring_enters_and_exits_smoothly() {
        let look = Look::from_settings(&serde_json::Value::Null);
        let start = Instant::now();
        let mut spring = look.spring(spring_params(), 0.0);
        spring.set_target(1.0, start);
        let mut peak = 0.0_f32;
        let mut elapsed = 0u64;
        for step in 1..=60 {
            elapsed = step * 8;
            let v = spring.advance(start + Duration::from_millis(elapsed));
            peak = peak.max(v);
            if spring.at_rest() {
                break;
            }
        }
        assert!(spring.at_rest(), "did not settle within {elapsed} ms");
        assert!(peak > 1.01 && peak < 1.08, "unexpected overshoot {peak}");

        let leave_at = start + Duration::from_millis(elapsed);
        spring.set_target(0.0, leave_at);
        let mut gone_ms = None;
        for step in 1..=60 {
            let v = spring.advance(leave_at + Duration::from_millis(step * 8));
            if v <= 0.004 || spring.at_rest() {
                gone_ms = Some(step * 8);
                break;
            }
        }
        let gone_ms = gone_ms.expect("exit spring did not reach zero");
        assert!(
            (100..=240).contains(&gone_ms),
            "unexpected exit duration {gone_ms} ms"
        );
    }
}
