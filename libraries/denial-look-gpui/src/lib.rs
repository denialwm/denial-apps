//! Denial's mobile materials as GPUI elements: islands, glass groups and
//! chips with the fills, edges and shadows of docs/MOBILE_APP_MATERIALS.md,
//! and the text field, icons and virtual island list the apps share. The
//! values come from `denial-look`; this crate only builds elements from
//! them.

mod icons;
pub mod input;
mod list;
pub mod motion;
mod scroll_bar;

use denial_look::{CONTROL_FILL, INSET, Look, floating, mobile, nested_radius};
use gpui::{BoxShadow, Div, Hsla, Pixels, Styled, div, point, prelude::*, px, relative, rgba};

pub use icons::{Assets, Icon, icon};
pub use list::{
    Item, OVERDRAW, Segment, grid_row, grid_rows, grow_count, island_list, keep_count,
    keep_count_of, list_state,
};
pub use scroll_bar::{ScrollBar, Scrolled, scroll_bar};

/// Lays the app's windows out at Denial's app size
/// ([`denial_look::app_zoom`]) for what they are. Call it before the app
/// opens its first window, and never `gpui::set_app_zoom` directly.
pub fn zoom_app(surface: denial_look::Surface) {
    gpui::set_app_zoom(denial_look::app_zoom(surface));
}

/// On a phone, lays `window` out under Denial's status bar: the window
/// reaches the screen's top, its top group sits below the bar, and what
/// scrolls passes under both. Call it while building the window's root
/// view, before its first frame. Returns the bar's height now, 0 where the
/// window stays below it, and a subscription that keeps `top(view)` at
/// the bar's height and notifies when it changes.
pub fn under_status_bar<V: 'static>(
    window: &mut gpui::Window,
    cx: &mut gpui::Context<V>,
    top: fn(&mut V) -> &mut f32,
) -> (f32, Option<gpui::Subscription>) {
    if !window.handle_system_insets() {
        return (0.0, None);
    }
    let subscription = cx.observe_system_insets(window, move |view, window, cx| {
        let height = f32::from(window.system_insets().top);
        let top = top(view);
        if *top != height {
            *top = height;
            cx.notify();
        }
    });
    (f32::from(window.system_insets().top), Some(subscription))
}

/// What a wide layout leaves free at the bottom of `window` beside its own
/// margins: the gesture zone where Denial's home pill lies over the window, on
/// a tablet or a phone turned on its side, and nothing on a desktop. Narrow
/// layouts leave `mobile::GESTURE_INSET` free everywhere. Read it while
/// rendering: the window draws again when the bars change.
pub fn gesture_zone(window: &gpui::Window) -> f32 {
    if window.system_insets().bottom > px(0.) {
        mobile::GESTURE_INSET
    } else {
        0.0
    }
}

/// `text` in the app's language, when the app translates it
/// (`denial_look::words`); other text, as a network's name, as it is.
pub fn say(text: impl Into<gpui::SharedString>) -> gpui::SharedString {
    let text = text.into();
    match denial_look::words::translate(&text) {
        Some(translated) => translated.into(),
        None => text,
    }
}

pub fn color(rgb: u32, alpha: f32) -> Hsla {
    rgba((rgb << 8) | (alpha.clamp(0.0, 1.0) * 255.0).round() as u32).into()
}

pub fn solid(rgb: u32) -> Hsla {
    color(rgb, 1.0)
}

/// The window backing everything else floats on.
pub fn backing(look: &Look) -> Hsla {
    let (rgb, alpha) = look.backing();
    color(rgb, alpha)
}

/// The floating shadow of groups and lone islands.
pub fn shadow(look: &Look) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: color(0x000000, look.palette.shadow_alpha),
        offset: point(px(0.), px(floating::SHADOW_OFFSET_Y)),
        blur_radius: px(floating::SHADOW_BLUR),
        spread_radius: px(0.),
        inset: false,
    }]
}

/// The shadow of an island lifted by a long press, `t` of the way up from no
/// shadow, as in a run.
pub fn lifted(t: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: color(0x000000, floating::LIFT_SHADOW_ALPHA * t),
        offset: point(px(0.), px(floating::LIFT_SHADOW_OFFSET_Y * t)),
        blur_radius: px(floating::LIFT_SHADOW_BLUR * t),
        spread_radius: px(0.),
        inset: false,
    }]
}

/// An island's fill: the smoke glass of `Look::island_fill`, or opaque
/// raised in an opaque window.
pub fn island_fill(look: &Look) -> Hsla {
    let (rgb, alpha) = look.island_fill();
    color(rgb, alpha)
}

/// An island's edge: the floating edge on smoke glass, as groups have it;
/// on an opaque island only in the light appearance.
pub fn island_edge(look: &Look) -> Option<Hsla> {
    let alpha = if look.island_fill().1 < 1.0 {
        look.palette.edge_alpha
    } else {
        look.palette.island_edge_alpha
    };
    (alpha > 0.0).then(|| color(look.palette.foreground, alpha))
}

/// An island in a run of three or more, such as a bubble or a conversation:
/// smoke, the group radius and the island edge. Runs drop the shadow;
/// twenty of them would read as dirt on the frost.
pub fn island_run(look: &Look) -> Div {
    let island = div().bg(island_fill(look)).rounded(px(look.group_radius()));
    match island_edge(look) {
        Some(edge) => island.border(px(floating::EDGE_WIDTH)).border_color(edge),
        None => island,
    }
}

/// An island on its own: a run's island with the floating shadow.
pub fn island(look: &Look) -> Div {
    island_run(look).shadow(shadow(look))
}

/// A dialog or a sheet: an island on its own over the backdrop blur, as
/// glass groups are, since the screen reads through smoke islands. It takes
/// every touch over it, so a drag on its list never scrolls the screen
/// under it. Put it on a [`modal_layer`].
pub fn modal_island(look: &Look) -> Div {
    island(look)
        .backdrop_blur(px(floating::BACKDROP_BLUR))
        .occlude()
}

/// A sheet that slides in from the window's bottom edge: a modal island
/// anchored to that edge, the whole width, its top corners rounded and its
/// edge only along the top. It runs under the gesture zone, so what it
/// shows keeps `mobile::GESTURE_INSET` clear at its bottom. Put it on a
/// [`modal_layer`] with its content at the bottom.
pub fn modal_sheet(look: &Look) -> Div {
    let sheet = div()
        .bg(island_fill(look))
        .rounded_t(px(look.group_radius()))
        .shadow(shadow(look))
        .backdrop_blur(px(floating::BACKDROP_BLUR))
        .occlude();
    match island_edge(look) {
        Some(edge) => sheet.border_t(px(floating::EDGE_WIDTH)).border_color(edge),
        None => sheet,
    }
}

/// What a dialog or a sheet rides on: the whole window, dimmed by `dim`
/// (`motion::DIM_ALPHA` when shown), taking every touch, so nothing under
/// it scrolls or answers while it is up.
pub fn modal_layer(dim: f32) -> Div {
    div()
        .absolute()
        .inset_0()
        .occlude()
        .bg(color(0x000000, dim))
}

/// The fill of what stays in place while content scrolls under it, over
/// the backdrop blur: a tab bar, a text field, its Send. The glass groups'
/// tint, smoke whatever islands are, so a lit pane under it never turns
/// it milky; opaque raised in an opaque window.
pub fn bar_fill(look: &Look) -> Hsla {
    if look.window_alpha >= 1.0 {
        island_fill(look)
    } else {
        color(look.palette.glass, look.group_alpha())
    }
}

/// A run's island over the backdrop blur, for what stays in place while
/// content scrolls under it: a text field, its Send, a bar.
pub fn glass_island(look: &Look) -> Div {
    island_run(look)
        .bg(bar_fill(look))
        .backdrop_blur(px(floating::BACKDROP_BLUR))
}

/// A glass group for navigation and commands that stay in place: the glass
/// tint, never below the group floor, over the backdrop blur, with the
/// floating edge and shadow. It takes the touches over content scrolling
/// under it.
pub fn glass_group(look: &Look) -> Div {
    div()
        .occlude()
        .backdrop_blur(px(floating::BACKDROP_BLUR))
        .bg(color(look.palette.glass, look.group_alpha()))
        .rounded(px(look.group_radius()))
        .border(px(floating::EDGE_WIDTH))
        .border_color(color(look.palette.foreground, look.palette.edge_alpha))
        .shadow(shadow(look))
}

/// A chip: one short line about what is around it, on a fully round pill of
/// glass tint never below the chip floor. Its text is the foreground, or the
/// error color with an icon; never the secondary color.
pub fn chip(look: &Look) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(11.))
        .py(px(3.))
        .rounded_full()
        .bg(color(look.palette.glass, look.chip_alpha()))
        .border(px(floating::EDGE_WIDTH))
        .border_color(color(look.palette.foreground, look.palette.edge_alpha))
        .text_size(px(mobile::CHIP_TEXT))
        .line_height(relative(1.3))
        .text_color(solid(look.palette.foreground))
        .whitespace_nowrap()
}

/// The fill of a control inside an island or group: the foreground at
/// `CONTROL_FILL`, so it takes the tint of what it sits on.
pub fn control_fill(look: &Look) -> Hsla {
    color(look.palette.foreground, CONTROL_FILL)
}

/// Radius of a control inset by `INSET` inside an island or group.
pub fn control_radius(look: &Look) -> Pixels {
    px(nested_radius(look.group_radius(), INSET))
}
