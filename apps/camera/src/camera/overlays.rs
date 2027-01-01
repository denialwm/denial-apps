//! Viewfinder overlays: the dedicated `LiveHud` entity for high-frequency live
//! readouts (peaking/zebra overlay image, spirit level, RGB + luma histogram,
//! exposure telemetry HUD, video REC timer) plus stateless helpers for framing
//! grids, tap-to-focus with vertical EV slider and AE/AF lock chip, and front
//! screen flash.
//!
//! `LiveHud` lives as its own GPUI entity so 15-60 Hz sensor, analysis, and
//! telemetry updates only re-render the HUD layer and never the root `Camera`
//! view. Every setter compares visible state before calling `cx.notify()`, and
//! GPU `RenderImage` overlays are always dropped via `window.drop_image(...)`.

use std::cell::Cell;
use std::sync::{Arc, OnceLock};

use braun::proto::Telemetry;
use denial_look::words::tr;
use denial_look::{Look, palette};
use denial_look_gpui::{Icon, color, icon, solid};
use gpui::{
    AnyElement, App, Bounds, Context, DispatchPhase, FontFeatureTag, FontFeatures, FontWeight,
    HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit,
    PathBuilder, Pixels, Point, Render, RenderImage, SharedString, TextAlign, TextRun,
    TouchDragEvent, TouchPhase, Transformation, Window, canvas, div, fill as quad_fill, point,
    prelude::*, px, radians, size,
};

use crate::analysis::FrameAnalysis;
use crate::level::LevelReading;
use crate::prefs::GridStyle;
use crate::video::VideoStatus;

/// Framing gridline opacity over the live preview.
const GRID_ALPHA: f32 = 0.42;
/// Subtle dark backing behind thin lines so they stay visible on bright skies.
const LINE_SHADOW_ALPHA: f32 = 0.28;

/// Focus ring base diameter, lp.
const FOCUS_RING: f32 = 64.0;
/// Interactive vertical EV slider touch width and height, lp (>= 44 lp touch width).
const EV_BAR_TOUCH_W: f32 = 44.0;
const EV_BAR_PILL_W: f32 = 28.0;
const EV_BAR_H: f32 = 148.0;
const EV_TRACK_PAD: f32 = 16.0;
const EV_MIN: f32 = -3.0;
const EV_MAX: f32 = 3.0;
/// Vertical room reserved at the bottom of the preview for the lens selector.
const PREVIEW_BOTTOM_GUARD: f32 = 58.0;
/// AE/AF lock chip touch target dimensions, lp.
const LOCK_CHIP_W: f32 = 104.0;
const LOCK_CHIP_TOUCH_H: f32 = 44.0;

/// Live histogram card dimensions, lp.
const HIST_W: f32 = 132.0;
const HIST_H: f32 = 52.0;
/// Highlight clipping threshold (%) that triggers the amber warning dot.
const CLIP_WARNING_PCT: f32 = 2.0;
/// Amber warning / pause color over the dark viewfinder.
const AMBER: u32 = 0xFFB74D;

/// Minimum angular change (degrees) that triggers a horizon level repaint.
const LEVEL_DEG_EPS: f32 = 0.15;
/// Minimum normalized bubble shift that triggers a flat-lay level repaint.
const LEVEL_FLAT_EPS: f32 = 0.008;
/// Maximum flat-lay bubble travel from center, lp.
const FLAT_BUBBLE_TRAVEL: f32 = 28.0;

thread_local! {
    /// Tracks an active mouse or touch drag on the focus overlay's EV slider.
    static EV_SLIDER_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

fn tabular_nums() -> FontFeatures {
    static TABULAR: OnceLock<FontFeatures> = OnceLock::new();
    TABULAR
        .get_or_init(|| FontFeatures::new([(FontFeatureTag::expect_valid(*b"tnum"), 1)]))
        .clone()
}

fn look_eq(a: &Look, b: &Look) -> bool {
    a.appearance == b.appearance
        && a.palette == b.palette
        && a.accent == b.accent
        && a.on_accent == b.on_accent
        && a.accent_text == b.accent_text
        && a.interface_radius == b.interface_radius
        && a.window_alpha == b.window_alpha
        && a.panel_alpha == b.panel_alpha
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct HudDisplay {
    shutter: Option<SharedString>,
    iso: Option<SharedString>,
    kelvin: Option<SharedString>,
    ev: Option<SharedString>,
    locks: Option<SharedString>,
    raw_dng: bool,
}

impl HudDisplay {
    fn build(telemetry: Option<&Telemetry>, raw_dng: bool) -> Self {
        let Some(t) = telemetry else {
            return Self {
                raw_dng,
                ..Self::default()
            };
        };
        let shutter =
            (t.exposure_us > 0).then(|| SharedString::from(format_shutter(t.exposure_us)));
        let iso = (t.gain.is_finite() && t.gain > 0.0)
            .then(|| SharedString::from(format_iso(t.gain, t.digital_gain)));
        let kelvin = (t.wb_kelvin > 0).then(|| SharedString::from(format_kelvin(t.wb_kelvin)));
        let ev =
            (t.ev.is_finite() && t.ev.abs() >= 0.05).then(|| SharedString::from(format_ev(t.ev)));
        let locks = format_locks(t.ae_locked, t.af_locked, t.awb_locked).map(SharedString::from);
        Self {
            shutter,
            iso,
            kelvin,
            ev,
            locks,
            raw_dng,
        }
    }

    fn is_empty(&self) -> bool {
        self.shutter.is_none()
            && self.iso.is_none()
            && self.kelvin.is_none()
            && self.ev.is_none()
            && self.locks.is_none()
            && !self.raw_dng
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RecordingDisplay {
    paused: bool,
    secs: u64,
    has_audio: bool,
    elapsed_text: SharedString,
}

impl RecordingDisplay {
    fn from_status(status: VideoStatus) -> Self {
        let secs = status.elapsed.as_secs();
        Self {
            paused: status.paused,
            secs,
            has_audio: status.has_audio,
            elapsed_text: SharedString::from(format_duration(secs)),
        }
    }
}

/// Dedicated entity owning all high-frequency viewfinder overlays so updates
/// never force a re-render of the outer `Camera` window.
pub(super) struct LiveHud {
    look: Look,
    show_level: bool,
    show_histogram: bool,
    show_hud: bool,
    raw_dng: bool,
    ui_angle_deg: f32,
    level: LevelReading,
    level_label: SharedString,
    analysis: Option<FrameAnalysis>,
    telemetry: Option<Telemetry>,
    hud_display: HudDisplay,
    recording: Option<RecordingDisplay>,
}

impl LiveHud {
    pub(super) fn new(look: Look) -> Self {
        Self {
            look,
            show_level: false,
            show_histogram: false,
            show_hud: false,
            raw_dng: false,
            ui_angle_deg: 0.0,
            level: LevelReading::default(),
            level_label: SharedString::from("0°"),
            analysis: None,
            telemetry: None,
            hud_display: HudDisplay::default(),
            recording: None,
        }
    }

    pub(super) fn set_orientation_angle(&mut self, angle_deg: f32, cx: &mut Context<Self>) {
        if (angle_deg - self.ui_angle_deg).abs() < 0.25 {
            return;
        }
        self.ui_angle_deg = angle_deg;
        if self.show_level && self.level.available {
            cx.notify();
        }
    }

    pub(super) fn set_look(&mut self, look: Look, cx: &mut Context<Self>) {
        if look_eq(&self.look, &look) {
            return;
        }
        self.look = look;
        cx.notify();
    }

    pub(super) fn set_prefs(
        &mut self,
        show_level: bool,
        show_histogram: bool,
        show_hud: bool,
        raw_dng: bool,
        cx: &mut Context<Self>,
    ) {
        if self.show_level == show_level
            && self.show_histogram == show_histogram
            && self.show_hud == show_hud
            && self.raw_dng == raw_dng
        {
            return;
        }
        self.show_level = show_level;
        self.show_histogram = show_histogram;
        self.show_hud = show_hud;
        self.raw_dng = raw_dng;
        self.hud_display = HudDisplay::build(self.telemetry.as_ref(), self.raw_dng);
        cx.notify();
    }

    pub(super) fn set_level(&mut self, reading: LevelReading, cx: &mut Context<Self>) {
        if !self.show_level {
            self.level = reading;
            self.level_label = SharedString::from(format_level_deg(reading.offset_from_cardinal));
            return;
        }
        if !reading.available && !self.level.available {
            return;
        }
        let changed = reading.available != self.level.available
            || reading.is_flat != self.level.is_flat
            || reading.is_level != self.level.is_level
            || if reading.is_flat {
                (reading.flat_dx - self.level.flat_dx).abs() >= LEVEL_FLAT_EPS
                    || (reading.flat_dy - self.level.flat_dy).abs() >= LEVEL_FLAT_EPS
            } else {
                (reading.offset_from_cardinal - self.level.offset_from_cardinal).abs()
                    >= LEVEL_DEG_EPS
            };
        if !changed {
            return;
        }
        self.level = reading;
        self.level_label = SharedString::from(format_level_deg(reading.offset_from_cardinal));
        cx.notify();
    }

    pub(super) fn set_analysis(
        &mut self,
        analysis: Option<FrameAnalysis>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_overlay = self.analysis.as_ref().is_some_and(|a| a.overlay.is_some());
        let had_analysis = self.analysis.is_some();
        if let Some(old_overlay) = self.analysis.take().and_then(|a| a.overlay) {
            let _ = window.drop_image(old_overlay);
        }
        let has_new_overlay = analysis.as_ref().is_some_and(|a| a.overlay.is_some());
        let has_new_analysis = analysis.is_some();
        self.analysis = analysis;
        if had_overlay
            || has_new_overlay
            || (self.show_histogram && (had_analysis || has_new_analysis))
        {
            cx.notify();
        }
    }

    pub(super) fn set_telemetry(&mut self, telemetry: Option<Telemetry>, cx: &mut Context<Self>) {
        if self.telemetry == telemetry {
            return;
        }
        self.telemetry = telemetry;
        if !self.show_hud {
            return;
        }
        let next = HudDisplay::build(self.telemetry.as_ref(), self.raw_dng);
        if next != self.hud_display {
            self.hud_display = next;
            cx.notify();
        }
    }

    pub(super) fn set_recording(&mut self, status: Option<VideoStatus>, cx: &mut Context<Self>) {
        let next = status.map(RecordingDisplay::from_status);
        if next == self.recording {
            return;
        }
        self.recording = next;
        cx.notify();
    }

    pub(super) fn clear_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(old_overlay) = self.analysis.as_mut().and_then(|a| a.overlay.take()) {
            let _ = window.drop_image(old_overlay);
            cx.notify();
        }
    }

    fn render_overlay_image(&self) -> Option<AnyElement> {
        let overlay: Arc<RenderImage> = self.analysis.as_ref()?.overlay.clone()?;
        let radius = px(self.look.group_radius());
        Some(
            gpui::img(overlay)
                .absolute()
                .inset_0()
                .size_full()
                .rounded(radius)
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
        )
    }

    fn render_spirit_level(&self) -> Option<AnyElement> {
        if !self.show_level || !self.level.available {
            return None;
        }
        let reading = self.level;
        let accent = solid(self.look.accent);
        let active_ink = if reading.is_level {
            accent
        } else {
            color(0xffffff, 0.85)
        };
        let ref_ink = if reading.is_level {
            accent
        } else {
            color(0xffffff, 0.55)
        };
        let shadow_ink = color(0x000000, 0.42);
        let label = self.level_label.clone();
        let ui_angle_rad = self.ui_angle_deg.to_radians();

        let dial = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let center = bounds.center();
                if reading.is_flat {
                    paint_flat_level(center, reading, active_ink, ref_ink, shadow_ink, window);
                } else {
                    paint_horizon_level(
                        center,
                        reading,
                        ui_angle_rad,
                        &label,
                        active_ink,
                        ref_ink,
                        shadow_ink,
                        window,
                        cx,
                    );
                }
            },
        )
        .absolute()
        .inset_0();

        Some(div().absolute().inset_0().child(dial).into_any_element())
    }

    fn render_histogram(&self) -> Option<AnyElement> {
        if !self.show_histogram {
            return None;
        }
        let analysis = self.analysis.as_ref()?;
        let luma = analysis.luma;
        let red = analysis.red;
        let green = analysis.green;
        let blue = analysis.blue;
        let clipped = analysis.clipped_pct > CLIP_WARNING_PCT;

        let chart = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                paint_histogram(bounds, &luma, &red, &green, &blue, clipped, window);
            },
        )
        .size_full();

        Some(
            div()
                .absolute()
                .top(px(10.))
                .right(px(10.))
                .w(px(HIST_W))
                .h(px(HIST_H))
                .rounded(px(10.))
                .bg(color(0x000000, 0.55))
                .border(px(0.5))
                .border_color(color(0xffffff, 0.14))
                .overflow_hidden()
                .child(chart)
                .into_any_element(),
        )
    }

    fn render_telemetry_hud(&self) -> Option<AnyElement> {
        if !self.show_hud || self.hud_display.is_empty() {
            return None;
        }
        let hud = &self.hud_display;
        let accent = self.look.accent;
        // Drop below the top-center REC badge while recording so narrow phones never overlap.
        let top = if self.recording.is_some() { 44.0 } else { 10.0 };
        let mut pill = div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(8.))
            .bg(color(0x000000, 0.52))
            .border(px(0.5))
            .border_color(color(0xffffff, 0.12))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .font_features(tabular_nums())
            .text_color(color(0xffffff, 0.92));

        if let Some(shutter) = &hud.shutter {
            pill = pill.child(shutter.clone());
        }
        if let Some(iso) = &hud.iso {
            pill = pill.child(iso.clone());
        }
        if let Some(kelvin) = &hud.kelvin {
            pill = pill.child(
                div()
                    .text_color(color(0xffffff, 0.72))
                    .child(kelvin.clone()),
            );
        }
        if let Some(ev) = &hud.ev {
            pill = pill.child(div().text_color(solid(accent)).child(ev.clone()));
        }
        if let Some(locks) = &hud.locks {
            pill = pill.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .text_color(solid(accent))
                    .child(div().size(px(5.)).rounded_full().bg(solid(accent)))
                    .child(locks.clone()),
            );
        }
        if hud.raw_dng {
            pill = pill.child(
                div()
                    .px(px(4.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(color(accent, 0.22))
                    .text_size(px(10.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(solid(accent))
                    .child(tr("RAW")),
            );
        }

        Some(
            div()
                .absolute()
                .top(px(top))
                .left(px(10.))
                .child(pill)
                .into_any_element(),
        )
    }

    fn render_recording_badge(&self) -> Option<AnyElement> {
        let rec = self.recording.as_ref()?;
        let indicator = if rec.paused {
            icon(Icon::Hold, px(12.), solid(AMBER)).into_any_element()
        } else {
            let dot_alpha = if rec.secs.is_multiple_of(2) {
                1.0
            } else {
                0.45
            };
            div()
                .size(px(8.))
                .rounded_full()
                .bg(color(palette::DESTRUCTIVE, dot_alpha))
                .into_any_element()
        };
        let mic = if rec.has_audio {
            icon(Icon::Microphone, px(13.), color(0xffffff, 0.82))
        } else {
            icon(Icon::Mute, px(13.), solid(self.look.palette.error))
        };

        Some(
            div()
                .absolute()
                .top(px(10.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .px(px(10.))
                        .py(px(4.))
                        .rounded_full()
                        .bg(color(0x000000, 0.62))
                        .border(px(0.5))
                        .border_color(color(0xffffff, 0.16))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(indicator)
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .font_features(tabular_nums())
                                .text_color(solid(0xffffff))
                                .child(rec.elapsed_text.clone()),
                        )
                        .child(mic),
                )
                .into_any_element(),
        )
    }
}

impl Render for LiveHud {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // Deliberately non-occluding so tap-to-focus and pinch gestures pass
        // straight through to the preview underneath.
        div()
            .absolute()
            .inset_0()
            .children(self.render_overlay_image())
            .children(self.render_spirit_level())
            .children(self.render_telemetry_hud())
            .children(self.render_histogram())
            .children(self.render_recording_badge())
    }
}

/// Renders framing gridlines (`Thirds`, `FourByTwo`, `Golden` at 0.382/0.618,
/// `Crosshair`). Returns `None` for `GridStyle::Off`.
pub(super) fn grid_overlay(style: GridStyle, width: f32, height: f32) -> Option<AnyElement> {
    if style == GridStyle::Off || width <= 0.0 || height <= 0.0 {
        return None;
    }
    let layer = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            paint_grid(style, bounds, width, height, window);
        },
    )
    .absolute()
    .inset_0();
    Some(layer.into_any_element())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FocusOverlayState {
    pub x: f32,
    pub y: f32,
    pub alpha: f32,
    pub scale: f32,
    pub ev: f32,
    pub locked: bool,
    pub show_ev_bar: bool,
}

/// Renders the animated tap-to-focus ring at `(x * width, y * height)`, plus
/// when `show_ev_bar`:
/// - An interactive vertical EV slider (`-3.0..=+3.0` EV, sun icon + track +
///   thumb, placed to the right of the ring, or left if near the right edge)
///   with `.occlude()` and click/drag handling calling `on_ev(new_ev, window, cx)`.
/// - A clickable `AE/AF` lock pill chip (`Icon::Lock` / `Icon::Unlock`) below
///   the ring calling `on_toggle_lock(window, cx)` (stopping propagation so
///   tapping it does not re-trigger preview tap-to-focus).
pub(super) fn focus_overlay<FEv, FLock>(
    look: &Look,
    width: f32,
    height: f32,
    state: &FocusOverlayState,
    on_ev: FEv,
    on_toggle_lock: FLock,
) -> AnyElement
where
    FEv: Fn(f32, &mut Window, &mut App) + Clone + 'static,
    FLock: Fn(&mut Window, &mut App) + Clone + 'static,
{
    let alpha = state.alpha.clamp(0.0, 1.0);
    let cx_px = state.x.clamp(0.0, 1.0) * width;
    let cy_px = state.y.clamp(0.0, 1.0) * height;
    let ring_size = (FOCUS_RING * state.scale).max(20.0);
    let ring_color = if state.locked {
        solid(look.accent)
    } else {
        color(0xffffff, 0.92)
    };
    let ring_border = if state.locked { 2.0 } else { 1.5 };

    let ring = div()
        .absolute()
        .left(px(cx_px - ring_size / 2.0))
        .top(px(cy_px - ring_size / 2.0))
        .size(px(ring_size))
        .rounded_full()
        .border(px(ring_border))
        .border_color(ring_color)
        .flex()
        .items_center()
        .justify_center()
        .when(state.locked, |ring| {
            ring.child(div().size(px(5.)).rounded_full().bg(solid(look.accent)))
        });

    let mut root = div().absolute().inset_0().opacity(alpha).child(ring);

    if state.show_ev_bar {
        root = root
            .child(ev_slider(
                look, width, height, cx_px, cy_px, state.ev, on_ev,
            ))
            .child(ae_af_lock_chip(
                look,
                width,
                height,
                cx_px,
                cy_px,
                state.locked,
                on_toggle_lock,
            ));
    }

    root.into_any_element()
}

/// Full-window bright white overlay for front-camera screen flash (`opacity` in `0.0..=1.0`).
pub(super) fn screen_flash_overlay(opacity: f32) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .bg(color(0xffffff, opacity.clamp(0.0, 1.0)))
        .into_any_element()
}

fn ev_slider<FEv>(
    look: &Look,
    width: f32,
    height: f32,
    cx_px: f32,
    cy_px: f32,
    ev: f32,
    on_ev: FEv,
) -> AnyElement
where
    FEv: Fn(f32, &mut Window, &mut App) + Clone + 'static,
{
    let right_x = cx_px + FOCUS_RING / 2.0 + 10.0;
    let bar_x = if right_x + EV_BAR_TOUCH_W + 6.0 <= width {
        right_x
    } else {
        (cx_px - FOCUS_RING / 2.0 - 10.0 - EV_BAR_TOUCH_W).max(6.0)
    }
    .clamp(6.0, (width - EV_BAR_TOUCH_W - 6.0).max(6.0));

    let max_y = (height - EV_BAR_H - PREVIEW_BOTTOM_GUARD).max(12.0);
    let bar_y = (cy_px - EV_BAR_H / 2.0).clamp(12.0, max_y);

    let clamped_ev = ev.clamp(EV_MIN, EV_MAX);
    // +3 EV sits at the top of the track, -3 EV at the bottom.
    let frac = (EV_MAX - clamped_ev) / (EV_MAX - EV_MIN);
    let track_span = EV_BAR_H - 2.0 * EV_TRACK_PAD;
    let thumb_cy = EV_TRACK_PAD + frac * track_span;
    let mid_y = EV_TRACK_PAD + track_span * 0.5;
    let fill_top = thumb_cy.min(mid_y);
    let fill_h = (thumb_cy - mid_y).abs();
    let accent = look.accent;
    let thumb_tint = if clamped_ev.abs() >= 0.05 {
        solid(accent)
    } else {
        solid(0xffffff)
    };

    let interaction = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            let touch_hitbox = hitbox.clone();
            let touch_cb = on_ev.clone();
            window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let started = event.phase == TouchPhase::Started;
                if started {
                    if !touch_hitbox.is_hovered(window) {
                        return;
                    }
                    EV_SLIDER_ACTIVE.with(|flag| flag.set(true));
                    window.prevent_default();
                    cx.stop_propagation();
                } else if !EV_SLIDER_ACTIVE.with(Cell::get) {
                    return;
                }
                let done = matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled);
                if done {
                    EV_SLIDER_ACTIVE.with(|flag| flag.set(false));
                }
                let next_ev = ev_from_pointer_y(event.position.y, bounds);
                touch_cb(next_ev, window, cx);
            });

            let down_hitbox = hitbox.clone();
            let down_cb = on_ev.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase.bubble()
                    && event.button == MouseButton::Left
                    && down_hitbox.is_hovered(window)
                {
                    EV_SLIDER_ACTIVE.with(|flag| flag.set(true));
                    cx.stop_propagation();
                    let next_ev = ev_from_pointer_y(event.position.y, bounds);
                    down_cb(next_ev, window, cx);
                }
            });

            let move_cb = on_ev.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase.bubble()
                    && event.pressed_button == Some(MouseButton::Left)
                    && EV_SLIDER_ACTIVE.with(Cell::get)
                {
                    let next_ev = ev_from_pointer_y(event.position.y, bounds);
                    move_cb(next_ev, window, cx);
                }
            });

            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, _| {
                if phase.bubble() && event.button == MouseButton::Left {
                    EV_SLIDER_ACTIVE.with(|flag| flag.set(false));
                }
            });
        },
    )
    .absolute()
    .inset_0();

    let mut container = div()
        .id("focus-ev-slider")
        .occlude()
        .absolute()
        .left(px(bar_x))
        .top(px(bar_y))
        .w(px(EV_BAR_TOUCH_W))
        .h(px(EV_BAR_H))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(
            div()
                .relative()
                .w(px(EV_BAR_PILL_W))
                .h_full()
                .rounded_full()
                .bg(color(0x000000, 0.44))
                .border(px(0.5))
                .border_color(color(0xffffff, 0.16))
                // Full track.
                .child(
                    div()
                        .absolute()
                        .left(px((EV_BAR_PILL_W - 2.5) / 2.0))
                        .top(px(EV_TRACK_PAD))
                        .w(px(2.5))
                        .h(px(track_span))
                        .rounded_full()
                        .bg(color(0xffffff, 0.34)),
                )
                // Active accent segment between 0 EV and current EV.
                .when(fill_h > 0.5, |pill| {
                    pill.child(
                        div()
                            .absolute()
                            .left(px((EV_BAR_PILL_W - 3.0) / 2.0))
                            .top(px(fill_top))
                            .w(px(3.0))
                            .h(px(fill_h))
                            .rounded_full()
                            .bg(solid(accent)),
                    )
                })
                // Center 0 EV tick.
                .child(
                    div()
                        .absolute()
                        .left(px((EV_BAR_PILL_W - 10.0) / 2.0))
                        .top(px(mid_y - 0.75))
                        .w(px(10.0))
                        .h(px(1.5))
                        .rounded_full()
                        .bg(color(0xffffff, 0.55)),
                )
                // Sun thumb.
                .child(
                    div()
                        .absolute()
                        .left(px((EV_BAR_PILL_W - 22.0) / 2.0))
                        .top(px(thumb_cy - 11.0))
                        .size(px(22.0))
                        .rounded_full()
                        .bg(color(0x000000, 0.72))
                        .border(px(1.0))
                        .border_color(thumb_tint)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(Icon::Sun, px(13.0), thumb_tint)),
                ),
        )
        .child(interaction);

    if clamped_ev.abs() >= 0.05 {
        container = container.child(
            div()
                .absolute()
                .top(px(-22.0))
                .px(px(6.))
                .py(px(2.))
                .rounded_full()
                .bg(color(0x000000, 0.62))
                .text_size(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .font_features(tabular_nums())
                .text_color(solid(accent))
                .whitespace_nowrap()
                .child(format_ev_short(clamped_ev)),
        );
    }

    container.into_any_element()
}

fn ae_af_lock_chip<FLock>(
    look: &Look,
    width: f32,
    height: f32,
    cx_px: f32,
    cy_px: f32,
    locked: bool,
    on_toggle_lock: FLock,
) -> AnyElement
where
    FLock: Fn(&mut Window, &mut App) + Clone + 'static,
{
    let chip_x = (cx_px - LOCK_CHIP_W / 2.0).clamp(8.0, (width - LOCK_CHIP_W - 8.0).max(8.0));
    let below_y = cy_px + FOCUS_RING / 2.0 + 4.0;
    let chip_y = if below_y + LOCK_CHIP_TOUCH_H <= height - PREVIEW_BOTTOM_GUARD {
        below_y
    } else {
        (cy_px - FOCUS_RING / 2.0 - 4.0 - LOCK_CHIP_TOUCH_H).max(8.0)
    };

    let (pill_bg, pill_border, ink, glyph) = if locked {
        (
            solid(look.accent),
            solid(look.accent),
            solid(look.on_accent),
            Icon::Lock,
        )
    } else {
        (
            color(0x000000, 0.58),
            color(0xffffff, 0.2),
            solid(0xffffff),
            Icon::Unlock,
        )
    };

    div()
        .id("focus-ae-af-lock")
        .occlude()
        .absolute()
        .left(px(chip_x))
        .top(px(chip_y))
        .w(px(LOCK_CHIP_W))
        .h(px(LOCK_CHIP_TOUCH_H))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_toggle_lock(window, cx);
        })
        .child(
            div()
                .h(px(30.))
                .px(px(10.))
                .rounded_full()
                .bg(pill_bg)
                .border(px(0.5))
                .border_color(pill_border)
                .flex()
                .items_center()
                .justify_center()
                .gap(px(5.))
                .child(icon(glyph, px(13.), ink))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ink)
                        .whitespace_nowrap()
                        .child(tr("AE/AF")),
                ),
        )
        .into_any_element()
}

fn paint_grid(
    style: GridStyle,
    bounds: Bounds<Pixels>,
    width: f32,
    height: f32,
    window: &mut Window,
) {
    let origin = bounds.origin;
    let w = f32::from(bounds.size.width).max(width);
    let h = f32::from(bounds.size.height).max(height);
    let line_ink = color(0xffffff, GRID_ALPHA);
    let shadow_ink = color(0x000000, LINE_SHADOW_ALPHA);

    let paint_hline = |window: &mut Window, frac: f32| {
        let y = origin.y + px(h * frac);
        window.paint_quad(quad_fill(
            Bounds::new(point(origin.x, y + px(1.)), size(px(w), px(1.))),
            shadow_ink,
        ));
        window.paint_quad(quad_fill(
            Bounds::new(point(origin.x, y), size(px(w), px(1.))),
            line_ink,
        ));
    };
    let paint_vline = |window: &mut Window, frac: f32| {
        let x = origin.x + px(w * frac);
        window.paint_quad(quad_fill(
            Bounds::new(point(x + px(1.), origin.y), size(px(1.), px(h))),
            shadow_ink,
        ));
        window.paint_quad(quad_fill(
            Bounds::new(point(x, origin.y), size(px(1.), px(h))),
            line_ink,
        ));
    };

    match style {
        GridStyle::Off => {}
        GridStyle::Thirds => {
            for f in [1.0 / 3.0, 2.0 / 3.0] {
                paint_hline(window, f);
                paint_vline(window, f);
            }
        }
        GridStyle::FourByTwo => {
            if h >= w {
                for f in [0.25, 0.5, 0.75] {
                    paint_hline(window, f);
                }
                paint_vline(window, 0.5);
            } else {
                for f in [0.25, 0.5, 0.75] {
                    paint_vline(window, f);
                }
                paint_hline(window, 0.5);
            }
        }
        GridStyle::Golden => {
            for f in [0.382, 0.618] {
                paint_hline(window, f);
                paint_vline(window, f);
            }
        }
        GridStyle::Crosshair => {
            let cx = origin.x + px(w * 0.5);
            let cy = origin.y + px(h * 0.5);
            let gap = 6.0;
            let arm = 24.0;
            let strong = color(0xffffff, 0.72);
            let faint = color(0xffffff, 0.22);

            // Subtle full-span center axes.
            window.paint_quad(quad_fill(
                Bounds::new(point(origin.x, cy - px(0.5)), size(px(w), px(1.))),
                faint,
            ));
            window.paint_quad(quad_fill(
                Bounds::new(point(cx - px(0.5), origin.y), size(px(1.), px(h))),
                faint,
            ));

            // Crisp four-arm center reticle with subtle shadow backing.
            let segments = [
                (cx - px(gap + arm), cy - px(0.75), px(arm), px(1.5)),
                (cx + px(gap), cy - px(0.75), px(arm), px(1.5)),
                (cx - px(0.75), cy - px(gap + arm), px(1.5), px(arm)),
                (cx - px(0.75), cy + px(gap), px(1.5), px(arm)),
            ];
            for (sx, sy, sw, sh) in segments {
                window.paint_quad(quad_fill(
                    Bounds::new(point(sx + px(0.75), sy + px(0.75)), size(sw, sh)),
                    shadow_ink,
                ));
                window.paint_quad(quad_fill(Bounds::new(point(sx, sy), size(sw, sh)), strong));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_horizon_level(
    center: Point<Pixels>,
    reading: LevelReading,
    ui_angle_rad: f32,
    label: &SharedString,
    active_ink: gpui::Hsla,
    ref_ink: gpui::Hsla,
    shadow_ink: gpui::Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let (ws, wc) = ui_angle_rad.sin_cos();
    // Stationary left and right reference wings along the active orientation's
    // horizontal axis.
    let mut wings_shadow = PathBuilder::stroke(px(3.5));
    let mut wings = PathBuilder::stroke(px(2.0));
    for (d0, d1) in [(-72.0, -48.0), (48.0, 72.0)] {
        let p0 = point(center.x + px(d0 * wc), center.y + px(d0 * ws));
        let p1 = point(center.x + px(d1 * wc), center.y + px(d1 * ws));
        wings_shadow.move_to(p0);
        wings_shadow.line_to(p1);
        wings.move_to(p0);
        wings.line_to(p1);
    }
    if let Ok(path) = wings_shadow.build() {
        window.paint_path(path, shadow_ink);
    }
    if let Ok(path) = wings.build() {
        window.paint_path(path, ref_ink);
    }

    // Rotating central horizon bar tilted counter to phone roll.
    let angle = ui_angle_rad + (-reading.offset_from_cardinal).to_radians();
    let (sin, cos) = angle.sin_cos();
    let half_len = 40.0;
    let left = point(center.x - px(half_len * cos), center.y - px(half_len * sin));
    let right = point(center.x + px(half_len * cos), center.y + px(half_len * sin));

    let mut bar_shadow = PathBuilder::stroke(px(3.5));
    bar_shadow.move_to(left);
    bar_shadow.line_to(right);
    if let Ok(path) = bar_shadow.build() {
        window.paint_path(path, shadow_ink);
    }

    let mut bar = PathBuilder::stroke(px(2.0));
    bar.move_to(left);
    bar.line_to(right);
    if let Ok(path) = bar.build() {
        window.paint_path(path, active_ink);
    }

    // Degree readout badge tucked below the level along the rotated down axis.
    let badge_center = point(center.x - px(40.0 * ws), center.y + px(40.0 * wc));
    let badge_dia = 34.0;
    let badge_bounds = Bounds::new(
        point(
            badge_center.x - px(badge_dia / 2.0),
            badge_center.y - px(badge_dia / 2.0),
        ),
        size(px(badge_dia), px(badge_dia)),
    );
    window.paint_quad(
        quad_fill(badge_bounds, color(0x000000, 0.52))
            .corner_radii(px(badge_dia / 2.0))
            .border_widths(px(0.5))
            .border_color(color(0xffffff, 0.14)),
    );
    let mut font = window.text_style().font();
    font.weight = FontWeight::SEMIBOLD;
    font.features = tabular_nums();
    let run = TextRun {
        len: label.len(),
        font,
        color: active_ink,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window
        .text_system()
        .shape_line(label.clone(), px(11.0), &[run], None);
    let line_height = px(14.0);
    let origin = point(
        badge_center.x - shaped.width / 2.0,
        badge_center.y - line_height / 2.0,
    );
    let _ = shaped.paint_transformed(
        origin,
        line_height,
        TextAlign::Left,
        None,
        badge_center,
        Transformation::rotate(radians(ui_angle_rad)),
        window,
        cx,
    );
}

fn paint_flat_level(
    center: Point<Pixels>,
    reading: LevelReading,
    active_ink: gpui::Hsla,
    ref_ink: gpui::Hsla,
    shadow_ink: gpui::Hsla,
    window: &mut Window,
) {
    // Fixed target ring and cardinal ticks.
    let mut target_shadow = PathBuilder::stroke(px(3.2));
    let mut target = PathBuilder::stroke(px(1.6));
    add_circle(&mut target_shadow, center, 16.0);
    add_circle(&mut target, center, 16.0);
    for (dx0, dy0, dx1, dy1) in [
        (-25.0, 0.0, -19.0, 0.0),
        (19.0, 0.0, 25.0, 0.0),
        (0.0, -25.0, 0.0, -19.0),
        (0.0, 19.0, 0.0, 25.0),
    ] {
        let p0 = point(center.x + px(dx0), center.y + px(dy0));
        let p1 = point(center.x + px(dx1), center.y + px(dy1));
        target_shadow.move_to(p0);
        target_shadow.line_to(p1);
        target.move_to(p0);
        target.line_to(p1);
    }
    if let Ok(path) = target_shadow.build() {
        window.paint_path(path, shadow_ink);
    }
    if let Ok(path) = target.build() {
        window.paint_path(path, ref_ink);
    }

    // Moving inner bubble ring (`level.rs` +y points toward screen top, which is -y in GPUI).
    let (bx, by) = if reading.is_level {
        (0.0, 0.0)
    } else {
        (
            reading.flat_dx * FLAT_BUBBLE_TRAVEL,
            -reading.flat_dy * FLAT_BUBBLE_TRAVEL,
        )
    };
    let bubble_center = point(center.x + px(bx), center.y + px(by));

    let mut bubble_shadow = PathBuilder::stroke(px(3.5));
    add_circle(&mut bubble_shadow, bubble_center, 12.0);
    if let Ok(path) = bubble_shadow.build() {
        window.paint_path(path, shadow_ink);
    }

    let mut bubble = PathBuilder::stroke(px(2.0));
    add_circle(&mut bubble, bubble_center, 12.0);
    if let Ok(path) = bubble.build() {
        window.paint_path(path, active_ink);
    }

    let mut dot = PathBuilder::fill();
    add_circle(&mut dot, bubble_center, 2.5);
    if let Ok(path) = dot.build() {
        window.paint_path(path, active_ink);
    }
}

fn add_circle(builder: &mut PathBuilder, center: Point<Pixels>, r: f32) {
    let radii = point(px(r), px(r));
    builder.move_to(point(center.x + px(r), center.y));
    builder.arc_to(
        radii,
        px(0.),
        false,
        true,
        point(center.x - px(r), center.y),
    );
    builder.arc_to(
        radii,
        px(0.),
        false,
        true,
        point(center.x + px(r), center.y),
    );
    builder.close();
}

fn paint_histogram(
    bounds: Bounds<Pixels>,
    luma: &[f32; 64],
    red: &[f32; 64],
    green: &[f32; 64],
    blue: &[f32; 64],
    clipped: bool,
    window: &mut Window,
) {
    let pad_x = 4.0;
    let pad_top = 6.0;
    let pad_bottom = 4.0;
    let w = (f32::from(bounds.size.width) - 2.0 * pad_x).max(1.0);
    let h = (f32::from(bounds.size.height) - pad_top - pad_bottom).max(1.0);
    let left = f32::from(bounds.left()) + pad_x;
    let bottom = f32::from(bounds.bottom()) - pad_bottom;

    // Subtle quarter-tone dividers.
    let grid_ink = color(0xffffff, 0.08);
    for q in [0.25, 0.5, 0.75] {
        window.paint_quad(quad_fill(
            Bounds::new(
                point(px(left + w * q), px(f32::from(bounds.top()) + pad_top)),
                size(px(0.5), px(h)),
            ),
            grid_ink,
        ));
    }

    let bar_w = w / 64.0;
    let red_ink = color(0xff5252, 0.34);
    let green_ink = color(0x69f0ae, 0.30);
    let blue_ink = color(0x448aff, 0.34);
    let luma_ink = color(0xffffff, 0.72);

    for i in 0..64 {
        let x0 = left + i as f32 * bar_w;
        let bw = (bar_w + 0.15).max(1.0);
        for (val, ink) in [
            (red[i], red_ink),
            (green[i], green_ink),
            (blue[i], blue_ink),
            (luma[i], luma_ink),
        ] {
            let v = val.clamp(0.0, 1.0);
            if v <= 0.015 {
                continue;
            }
            let bh = (v * h).max(1.0);
            window.paint_quad(quad_fill(
                Bounds::new(point(px(x0), px(bottom - bh)), size(px(bw), px(bh))),
                ink,
            ));
        }
    }

    if clipped {
        let dot = 6.0;
        window.paint_quad(
            quad_fill(
                Bounds::new(
                    point(bounds.right() - px(dot + 4.0), bounds.top() + px(4.0)),
                    size(px(dot), px(dot)),
                ),
                solid(AMBER),
            )
            .corner_radii(px(dot / 2.0)),
        );
    }
}

fn ev_from_pointer_y(y: Pixels, bounds: Bounds<Pixels>) -> f32 {
    let top = f32::from(bounds.top()) + EV_TRACK_PAD;
    let span = (f32::from(bounds.size.height) - 2.0 * EV_TRACK_PAD).max(1.0);
    let frac = ((f32::from(y) - top) / span).clamp(0.0, 1.0);
    let raw = EV_MAX - frac * (EV_MAX - EV_MIN);
    if raw.abs() < 0.08 {
        0.0
    } else {
        (raw * 10.0).round() / 10.0
    }
}

fn format_shutter(exposure_us: u32) -> String {
    if exposure_us >= 1_000_000 {
        let secs = exposure_us as f32 / 1_000_000.0;
        if (secs - secs.round()).abs() < 0.05 {
            format!("{}s", secs.round() as u32)
        } else {
            format!("{secs:.1}s")
        }
    } else if exposure_us >= 250_000 {
        let secs = exposure_us as f32 / 1_000_000.0;
        format!("{secs:.1}s")
    } else {
        let denom = (1_000_000.0 / exposure_us.max(1) as f32).round().max(1.0) as u32;
        format!("1/{denom}s")
    }
}

fn format_iso(gain: f32, digital_gain: f32) -> String {
    let total = gain * digital_gain.max(1.0);
    let iso = (total * 100.0).round().max(1.0) as u32;
    format!("ISO {iso}")
}

fn format_kelvin(kelvin: u32) -> String {
    let rounded = ((kelvin + 25) / 50) * 50;
    format!("{rounded}K")
}

fn format_ev(ev: f32) -> String {
    format!("{ev:+.1} EV")
}

fn format_ev_short(ev: f32) -> String {
    format!("{ev:+.1}")
}

fn format_locks(ae: bool, af: bool, awb: bool) -> Option<String> {
    let mut parts = Vec::with_capacity(3);
    if ae {
        parts.push("AE");
    }
    if af {
        parts.push("AF");
    }
    if awb {
        parts.push("AWB");
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn format_level_deg(offset_deg: f32) -> String {
    let rounded = offset_deg.round() as i32;
    if rounded == 0 {
        "0°".to_string()
    } else {
        format!("{rounded:+}°")
    }
}

fn format_duration(total_secs: u64) -> String {
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_shutter_iso_kelvin_and_locks() {
        assert_eq!(format_shutter(8_000), "1/125s");
        assert_eq!(format_shutter(500_000), "0.5s");
        assert_eq!(format_shutter(1_000_000), "1s");
        assert_eq!(format_shutter(1_500_000), "1.5s");
        assert_eq!(format_iso(2.0, 1.0), "ISO 200");
        assert_eq!(format_iso(4.0, 1.5), "ISO 600");
        assert_eq!(format_kelvin(5210), "5200K");
        assert_eq!(format_ev(0.5), "+0.5 EV");
        assert_eq!(format_ev(-1.0), "-1.0 EV");
        assert_eq!(format_locks(false, false, false), None);
        assert_eq!(format_locks(true, true, false).as_deref(), Some("AE/AF"));
        assert_eq!(format_locks(true, true, true).as_deref(), Some("AE/AF/AWB"));
    }

    #[test]
    fn formats_level_degrees_without_negative_zero() {
        assert_eq!(format_level_deg(-0.2), "0°");
        assert_eq!(format_level_deg(0.0), "0°");
        assert_eq!(format_level_deg(2.6), "+3°");
        assert_eq!(format_level_deg(-4.1), "-4°");
    }

    #[test]
    fn formats_recording_duration() {
        assert_eq!(format_duration(0), "00:00");
        assert_eq!(format_duration(65), "01:05");
        assert_eq!(format_duration(3661), "1:01:01");
    }

    #[test]
    fn maps_ev_slider_y_to_stops() {
        let bounds = Bounds::new(point(px(0.0), px(100.0)), size(px(44.0), px(EV_BAR_H)));
        assert_eq!(ev_from_pointer_y(px(100.0 + EV_TRACK_PAD), bounds), 3.0);
        assert_eq!(
            ev_from_pointer_y(px(100.0 + EV_BAR_H - EV_TRACK_PAD), bounds),
            -3.0
        );
        assert_eq!(ev_from_pointer_y(px(100.0 + EV_BAR_H / 2.0), bounds), 0.0);
    }
}
