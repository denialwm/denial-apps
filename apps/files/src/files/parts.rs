//! Shared GPUI building blocks for Files: buttons, file-kind icon tiles,
//! thumbnail tiles, long-press / right-click wrappers, section headers,
//! capacity bars and blocking notice islands.

use std::time::Instant;

use denial_look::mobile::TOUCH;
use denial_look::words::tr;
use denial_look::{HOVER_FILL, INSET, Look, PRESSED_FILL, lerp_rgb, on, palette};
use denial_look_gpui::{
    Icon, chip, color, control_fill, control_radius, icon, island, solid,
};
use gpui::{
    ClickEvent, Context, Div, ElementId, FontWeight, HitboxBehavior, Hsla, LongPressEvent,
    MouseButton, ObjectFit, SharedString, Stateful, TouchPhase, Window, canvas, div, img,
    prelude::*, px, relative,
};

use super::Files;
use crate::model::{Entry, FileKind};

pub const ICON: f32 = 20.0;
pub const ROW_ICON: f32 = 38.0;
pub const ROW_PAD: f32 = 12.0;
pub const ROW_GAP: f32 = 12.0;
/// Where a list row's text starts: hairlines between rows start here too.
pub const ROW_TEXT: f32 = ROW_PAD + ROW_ICON + ROW_GAP;

#[derive(Clone, Copy)]
pub enum Fill {
    Clear,
    Danger,
    Control,
    Accent,
    Destructive,
}

#[derive(Clone, Copy)]
pub enum Face<'a> {
    Icon(Icon),
    Label(&'a str),
    Both(Icon, &'a str),
}

fn fill_rgb(look: &Look, fill: Fill) -> Option<u32> {
    match fill {
        Fill::Clear | Fill::Danger | Fill::Control => None,
        Fill::Accent => Some(look.accent),
        Fill::Destructive => Some(palette::DESTRUCTIVE),
    }
}

/// Touch-sized button (48 lp tall on mobile, 40 lp compact option on desktop).
#[allow(clippy::too_many_arguments)]
pub fn button<V: 'static>(
    look: &Look,
    id: impl Into<ElementId>,
    face: Face<'_>,
    fill: Fill,
    compact: bool,
    live: bool,
    cx: &mut Context<V>,
    action: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Stateful<Div> {
    let foreground = look.palette.foreground;
    let ink = match (fill_rgb(look, fill), fill) {
        (Some(rgb), _) if rgb == look.accent => look.on_accent,
        (Some(rgb), _) => on(rgb),
        (None, Fill::Danger) => look.palette.error,
        (None, _) => foreground,
    };
    let (glyph, label) = match face {
        Face::Icon(glyph) => (Some(glyph), None),
        Face::Label(label) => (None, Some(label.to_owned())),
        Face::Both(glyph, label) => (Some(glyph), Some(label.to_owned())),
    };
    let height = if compact { 40.0 } else { TOUCH };
    let mut btn = div()
        .id(id)
        .flex_none()
        .h(px(height))
        .min_w(px(height))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .rounded(control_radius(look))
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(solid(ink))
        .children(glyph.map(|glyph| icon(glyph, px(ICON), solid(ink))))
        .children(label.clone());
    if label.is_some() {
        btn = btn.px(px(if compact { 14. } else { 18. }));
    }
    match (fill_rgb(look, fill), fill) {
        (Some(rgb), _) => btn = btn.bg(solid(rgb)),
        (None, Fill::Control) => btn = btn.bg(control_fill(look)),
        _ => {}
    }
    if !live {
        return btn.opacity(0.42);
    }
    let hover = match fill_rgb(look, fill) {
        Some(rgb) => solid(lerp_rgb(rgb, foreground, HOVER_FILL)),
        None => color(foreground, HOVER_FILL),
    };
    let pressed = match fill_rgb(look, fill) {
        Some(rgb) => solid(lerp_rgb(rgb, foreground, PRESSED_FILL)),
        None => color(foreground, PRESSED_FILL),
    };
    btn.cursor_pointer()
        .when(compact, |b| b.hover(move |s| s.bg(hover)))
        .active(move |s| s.bg(pressed))
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            action(this, window, cx);
        }))
}

pub fn secondary(look: &Look) -> Hsla {
    solid(look.palette.secondary)
}

/// Section chip on mobile Browse screens (`MOBILE_APP_MATERIALS.md`).
pub fn section_heading(look: &Look, label: &'static str) -> Div {
    div()
        .pt(px(4.))
        .pb(px(2.))
        .flex()
        .child(chip(look).child(tr(label)))
}

/// A blocking or empty state island with icon, title, message and optional action.
pub fn notice_island(
    look: &Look,
    glyph: Icon,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    action: Option<Stateful<Div>>,
) -> Div {
    island(look)
        .flex()
        .flex_col()
        .items_start()
        .gap(px(9.))
        .px(px(21.))
        .pt(px(24.))
        .pb(px(20.))
        .child(
            div()
                .size(px(46.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(control_radius(look))
                .bg(control_fill(look))
                .child(icon(glyph, px(22.), solid(look.palette.foreground))),
        )
        .child(
            div()
                .text_size(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
        .child(div().text_color(secondary(look)).child(body.into()))
        .children(action.map(|btn| div().pt(px(6.)).child(btn)))
}

/// Thin horizontal storage fill bar.
pub fn capacity_bar(look: &Look, ratio: f32) -> Div {
    let bar_color = if ratio > 0.9 {
        solid(look.palette.error)
    } else {
        solid(look.accent)
    };
    div()
        .h(px(5.))
        .w_full()
        .rounded_full()
        .overflow_hidden()
        .bg(control_fill(look))
        .child(
            div()
                .h_full()
                .w(relative(ratio.clamp(0.02, 1.0)))
                .rounded_full()
                .bg(bar_color),
        )
}

/// File or folder icon badge (or tightly clipped thumbnail if decoded).
impl Files {
    pub(super) fn entry_tile(&self, entry: &Entry, side: f32, icon_size: f32, now: Instant) -> Div {
        let look = &self.look;
        let radius = px((side * 0.22).clamp(6.0, 14.0));
        let frame = div()
            .flex_none()
            .size(px(side))
            .rounded(radius)
            .overflow_hidden()
            .relative();
        if entry.can_thumbnail() {
            if let Some(thumb) = self.thumbnails.get(&entry.path) {
                return frame.child(
                    img(thumb.clone())
                        .size(px(side))
                        .aspect_square()
                        .rounded(radius)
                        .object_fit(ObjectFit::Cover)
                        .opacity(self.thumb_opacity(&entry.path, now)),
                );
            }
            if !self.thumb_failed.contains(&entry.path) && !self.thumb_pending.contains(&entry.path)
            {
                self.thumb_wanted.borrow_mut().push(entry.path.clone());
            }
        }
        let (bg, fg) = match entry.kind {
            FileKind::Folder => (color(look.accent, 0.18), solid(look.accent_text)),
            FileKind::BrokenLink => (color(look.palette.error, 0.16), solid(look.palette.error)),
            other => match other.tint() {
                Some(tint) => (color(tint, 0.22), solid(look.palette.foreground)),
                None => (control_fill(look), solid(look.palette.secondary)),
            },
        };
        let symlink_dot = entry.is_symlink.then(|| {
            div()
                .absolute()
                .right(px(2.))
                .bottom(px(2.))
                .size(px(14.))
                .rounded_full()
                .bg(solid(look.palette.raised))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(
                    Icon::ExternalLink,
                    px(9.),
                    solid(look.palette.foreground),
                ))
        });
        frame
            .bg(bg)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(entry.kind.icon(), px(icon_size), fg))
            .children(symlink_dot)
    }

    /// Wraps an entry element so right-click (desktop) or touch long-press
    /// (mobile) opens its menu, left mouse down starts a drag-to-move on
    /// desktop, and prepaint records window-space bounds for marquee selection
    /// and folder drop targeting.
    pub(super) fn holdable(
        &self,
        element: Stateful<Div>,
        entry: Entry,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let view = cx.weak_entity();
        let right_entry = entry.clone();
        let drag_entry = entry.clone();
        let bounds_map = self.item_bounds.clone();
        let drop_targets = self.drop_targets.clone();
        let bounds_path = entry.path.clone();
        let is_folder_drop = entry.is_dir && self.location != crate::model::Location::Trash;
        element
            .relative()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    if this.wide {
                        cx.stop_propagation();
                        this.on_item_mouse_down(drag_entry.clone(), event, window, cx);
                    }
                }),
            )
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if let ClickEvent::Mouse(mouse) = event
                    && mouse.up.button == MouseButton::Right
                {
                    cx.stop_propagation();
                    this.open_item_menu(right_entry.clone(), Some(mouse.up.position), window, cx);
                }
            }))
            .child(
                canvas(
                    move |bounds, window, _| {
                        bounds_map.borrow_mut().insert(bounds_path.clone(), bounds);
                        if is_folder_drop {
                            drop_targets
                                .borrow_mut()
                                .push((super::DropTarget::Folder(bounds_path.clone()), bounds));
                        }
                        window.insert_hitbox(bounds, HitboxBehavior::Normal)
                    },
                    move |_, hitbox, window, _| {
                        window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                            if phase.bubble()
                                && event.phase == TouchPhase::Started
                                && hitbox.is_hovered(window)
                            {
                                window.prevent_default();
                                cx.stop_propagation();
                                let entry = entry.clone();
                                let _ = view.update(cx, |this, cx| {
                                    this.open_item_menu(entry, None, window, cx);
                                });
                            }
                        });
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
    }

    /// Floating toast chip shown briefly after an action or error.
    pub(super) fn toast(&self, now: Instant) -> Option<Div> {
        let (text, is_error) = self.notice.value()?;
        let p = self.notice.progress(now);
        let dy = self.notice.offset(now);
        let look = &self.look;
        let ink = if *is_error {
            look.palette.error
        } else {
            look.palette.foreground
        };
        let glyph = if *is_error {
            Icon::Alert
        } else {
            Icon::Delivered
        };
        let bottom = if self.wide {
            54.0 + self.gesture_zone
        } else {
            denial_look::mobile::TAB_BAR + denial_look::mobile::GESTURE_INSET + 14.0
        };
        Some(
            div()
                .absolute()
                .left(px(INSET))
                .right(px(INSET))
                .bottom(px(bottom - dy))
                .opacity(p)
                .flex()
                .justify_center()
                .child(
                    chip(look)
                        .px(px(14.))
                        .py(px(7.))
                        .text_size(px(13.))
                        .text_color(solid(ink))
                        .child(icon(glyph, px(15.), solid(ink)))
                        .child(text.clone()),
                ),
        )
    }
}
