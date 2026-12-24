//! What just happened, said at the bottom for a few seconds, with a button to
//! do something about it. It is a popup window, since Firefox's
//! page lies over ours.

use std::rc::Rc;
use std::time::{Duration, Instant};

use denial_look::mobile::{GESTURE_INSET, GROUP_HEIGHT, TOUCH};
use denial_look::{INSET, Look, PRESSED_FILL, Tween, ease_out_cubic};
use denial_look_gpui::{color, control_radius, motion, say, shadow, solid};
use gpui::{
    AnyWindowHandle, Bounds, Context, Font, FontWeight, SharedString, WeakEntity, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point,
    popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions},
    prelude::*,
    px, size,
};

use crate::browser::Browser;
use crate::home::sheet_fill;
use crate::hover::glows;

/// How long one stays.
pub const STAYS: Duration = Duration::from_secs(5);
/// How wide it gets.
const WIDEST: f32 = 480.0;
/// On a phone it comes from so far below, for which its window has room.
const RISES: f32 = 12.0;

/// What its button does.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Firefox knows.
    Firefox(i64),
    /// Brings back the tab that was closed.
    Undo,
    /// Brings back the shortcut that was removed.
    Shortcut,
    /// Opens the web app that was added.
    WebApp,
    Nothing,
}

pub struct Notice {
    pub look: Rc<Look>,
    pub font: Font,
    pub browser: WeakEntity<Browser>,
    pub parent: AnyWindowHandle,
    pub text: SharedString,
    pub button: Option<(SharedString, Act)>,
    /// There is a pointer to show.
    pub desk: bool,
    pub appeared: Tween,
    /// It is on its way out.
    pub goes: Option<Tween>,
}

/// The window it is in, over whatever is at the bottom of `parent`.
pub fn window_options(parent: &Window, keyboard: f32, desk: bool) -> WindowOptions {
    let room = if desk { 0.0 } else { RISES };
    let over = parent.viewport_size();
    let width = (f32::from(over.width) - 2.0 * INSET).min(WIDEST);
    let left = (f32::from(over.width) - width) / 2.0;
    let bottom = if keyboard > 0.0 {
        keyboard
    } else {
        GESTURE_INSET
    };
    let top = f32::from(over.height) - bottom - INSET - GROUP_HEIGHT;
    // The anchor is in the screen's units.
    let zoom = gpui::app_zoom();
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(width), px(GROUP_HEIGHT + room)),
        ))),
        window_background: WindowBackgroundAppearance::Transparent,
        titlebar: None,
        focus: false,
        kind: WindowKind::AnchoredPopup(PopupOptions {
            parent: parent.window_handle(),
            anchor_rect: Bounds::new(point(px(left * zoom), px(top * zoom)), size(px(1.), px(1.))),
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
        let shown = ease_out_cubic(self.appeared.progress(now));
        let left = self.goes.map_or(0.0, |goes| goes.progress(now));
        let running = self.goes.unwrap_or(self.appeared).running(now);
        motion::drive(window, running);
        let below = if self.desk {
            0.0
        } else {
            (1.0 - shown).max(left) * RISES
        };
        let going = self.goes.is_some();
        let palette = &self.look.palette;
        let pressed = color(palette.foreground, PRESSED_FILL);
        div()
            .size_full()
            .font(self.font.clone())
            .text_size(px(15.))
            .text_color(solid(palette.foreground))
            .child(
                div()
                    .relative()
                    .top(px(below))
                    .w_full()
                    .h(px(GROUP_HEIGHT))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(16.))
                    .pr(px((GROUP_HEIGHT - TOUCH) / 2.0))
                    .opacity(shown * (1.0 - left))
                    .rounded(px(self.look.group_radius()))
                    .bg(if self.desk {
                        sheet_fill(&self.look)
                    } else {
                        color(palette.glass, 0.97)
                    })
                    .border(px(denial_look::floating::EDGE_WIDTH))
                    .border_color(color(palette.foreground, palette.edge_alpha))
                    .shadow(shadow(&self.look))
                    .child(div().flex_1().min_w_0().truncate().child(self.text.clone()))
                    .children(self.button.clone().map(|(label, act)| {
                        div()
                            .id("act")
                            .flex_none()
                            .h(px(TOUCH))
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
                            .on_click(cx.listener(move |_, _, window, cx| {
                                if going {
                                    return;
                                }
                                cx.defer_in(window, move |this: &mut Self, _, cx| {
                                    let browser = this.browser.clone();
                                    let _ = this.parent.update(cx, |_, window, cx| {
                                        let _ = browser
                                            .update(cx, |browser, cx| browser.act(act, window, cx));
                                    });
                                });
                            }))
                            .child(say(label))
                    })),
            )
    }
}
