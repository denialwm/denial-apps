//! Reusable Islands UI parts shared by browse, viewer, editor and sheets.

use denial_look::words::{fill, tr};
use denial_look::{HOVER_FILL, Look, PRESSED_FILL, floating, palette};
use denial_look_gpui::{Icon, color, control_fill, icon, island, shadow, solid};
use gpui::{Div, ElementId, FontWeight, Hsla, Stateful, div, prelude::*, px};

use crate::icons::{Glyph, glyph};
use crate::library::{MediaItem, MediaKind};

pub(super) const ICON_SIZE: f32 = 22.0;

pub(super) fn secondary(look: &Look) -> Hsla {
    solid(look.palette.secondary)
}

pub(super) fn hover_bg(look: &Look) -> Hsla {
    color(look.palette.foreground, HOVER_FILL)
}

pub(super) fn pressed_bg(look: &Look) -> Hsla {
    color(look.palette.foreground, PRESSED_FILL)
}

/// Dark smoke glass for viewer and editor floating chrome, matching Camera's
/// gallery so controls stay legible over bright or dark photos alike.
pub(super) fn dark_smoke(look: &Look) -> Div {
    let dark = palette::DARK;
    div()
        .occlude()
        .backdrop_blur(px(floating::BACKDROP_BLUR))
        .bg(color(dark.glass, dark.island_floor))
        .rounded(px(look.group_radius()))
        .border(px(floating::EDGE_WIDTH))
        .border_color(color(dark.foreground, dark.edge_alpha))
        .shadow(shadow(look))
}

/// Round icon button for floating top and bottom glass bars.
pub(super) fn icon_button(
    look: &Look,
    id: impl Into<ElementId>,
    ic: Icon,
    ink: u32,
) -> Stateful<Div> {
    let hover = hover_bg(look);
    let pressed = pressed_bg(look);
    div()
        .id(id)
        .flex_none()
        .size(px(44.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |b| b.bg(hover))
        .active(move |b| b.bg(pressed))
        .child(icon(ic, px(ICON_SIZE), solid(ink)))
}

/// Round glyph button for gallery-specific icons.
pub(super) fn glyph_button(
    look: &Look,
    id: impl Into<ElementId>,
    g: Glyph,
    ink: u32,
) -> Stateful<Div> {
    let hover = hover_bg(look);
    let pressed = pressed_bg(look);
    div()
        .id(id)
        .flex_none()
        .size(px(44.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |b| b.bg(hover))
        .active(move |b| b.bg(pressed))
        .child(glyph(g, px(ICON_SIZE), solid(ink)))
}

/// Round button on dark viewer/editor smoke chrome.
pub(super) fn dark_icon_button(id: impl Into<ElementId>, ic: Icon, ink: u32) -> Stateful<Div> {
    let hover = color(palette::DARK.foreground, 0.10);
    let pressed = color(palette::DARK.foreground, 0.20);
    div()
        .id(id)
        .flex_none()
        .size(px(46.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |b| b.bg(hover))
        .active(move |b| b.bg(pressed))
        .child(icon(ic, px(22.), solid(ink)))
}

/// Round glyph button on dark viewer/editor smoke chrome.
pub(super) fn dark_glyph_button(id: impl Into<ElementId>, g: Glyph, ink: u32) -> Stateful<Div> {
    let hover = color(palette::DARK.foreground, 0.10);
    let pressed = color(palette::DARK.foreground, 0.20);
    div()
        .id(id)
        .flex_none()
        .size(px(46.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |b| b.bg(hover))
        .active(move |b| b.bg(pressed))
        .child(glyph(g, px(22.), solid(ink)))
}

/// Blocking empty-state island matching `MOBILE_APP_MATERIALS.md`.
pub(super) fn empty_island(look: &Look, ic: Icon, title: &'static str, body: &'static str) -> Div {
    island(look)
        .p(px(24.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(10.))
        .child(
            div()
                .size(px(52.))
                .rounded_full()
                .bg(control_fill(look))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(ic, px(26.), solid(look.palette.secondary))),
        )
        .child(
            div()
                .text_size(px(17.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(solid(look.palette.foreground))
                .child(tr(title)),
        )
        .child(
            div()
                .text_size(px(14.))
                .text_color(secondary(look))
                .child(tr(body)),
        )
}

/// Summarises a slice of visible media indices as e.g. `"24 photos · 3 videos"`.
pub(super) fn media_summary(items: &[MediaItem], visible: &[usize]) -> String {
    let mut photos = 0usize;
    let mut videos = 0usize;
    for &idx in visible {
        match items[idx].kind {
            MediaKind::Photo => photos += 1,
            MediaKind::Video => videos += 1,
        }
    }
    let photo_str = match photos {
        0 => None,
        1 => Some(tr("1 photo").to_owned()),
        n => Some(fill("{count} photos", &[("count", &n.to_string())])),
    };
    let video_str = match videos {
        0 => None,
        1 => Some(tr("1 video").to_owned()),
        n => Some(fill("{count} videos", &[("count", &n.to_string())])),
    };
    match (photo_str, video_str) {
        (Some(p), Some(v)) => format!("{p} · {v}"),
        (Some(p), None) => p,
        (None, Some(v)) => v,
        (None, None) => fill("{count} items", &[("count", "0")]),
    }
}

pub(super) fn item_count_label(count: usize) -> String {
    match count {
        1 => tr("1 item").to_owned(),
        n => fill("{count} items", &[("count", &n.to_string())]),
    }
}
