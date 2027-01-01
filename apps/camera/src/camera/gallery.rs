//! The gallery: the photos and videos one by one, swiped sideways, with their
//! date, EXIF/media details, share/open actions (when unlocked) and Delete;
//! and all of them as a virtualized grid by day. Media is bare on black; the
//! bars and panels are smoke over the backdrop blur, so a photo zoomed or
//! scrolled under them shows through.
//!
//! A double tap or two-finger pinch zooms a photo in around the focal point,
//! and out again. A zoomed photo claims the touch as a free drag (GPUI's
//! touch drag, which still reports taps), so it pans on both axes and keeps
//! going after a fling.

use std::collections::HashMap;
use std::fs::File;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use denial_look::mobile::{CONTENT_EDGE, GESTURE_INSET, GROUP_HEIGHT, bottom_inset};
use denial_look::words::{fill, tr};
use denial_look::{
    INSET, Look, MIN_RADIUS, Tween, decelerate, floating, lerp, motion, on, palette,
};
use denial_look_gpui::{
    Icon, chip, color, icon, island, keep_count, modal_layer, modal_sheet, shadow, solid,
};
use gpui::{
    AnyElement, AsyncApp, ClickEvent, Context, DispatchPhase, Div, FontWeight, HitboxBehavior,
    IntoElement, ObjectFit, PinchEvent, Pixels, Point, ScrollEvent, SharedString, Stateful, Task,
    TouchDragEvent, TouchPhase, Window, canvas, div, img, list, prelude::*, px,
};

use super::{Camera, Screen};
use crate::exif_read::ExifSummary;
use crate::library::{self, Info};

/// Space between items while they are swiped, lp.
const GAP: f32 = 16.0;
/// A swipe past this part of the width turns the page.
const TURN: f32 = 0.18;
/// Past the first and the last item the page follows the finger this much.
const EDGE_GIVE: f32 = 0.35;
/// The bottom bar's height.
const BOTTOM_BAR: f32 = 56.0;
/// Between grid tiles.
const TILE_GAP: f32 = 1.5;
const TILES_A_ROW: usize = 3;
/// The confirmation dims what is under it to this.
const DIM: f32 = 0.6;
/// A double tap zooms to this, around where it lands.
const ZOOM_IN: f32 = 2.5;
/// Maximum pinch zoom scale.
const MAX_ZOOM: f32 = 5.0;
/// Soft rubber-band limits while a pinch is active.
const MIN_PINCH_SCALE: f32 = 0.75;
const MAX_PINCH_SCALE: f32 = MAX_ZOOM * 1.2;
/// A single tap waits this long for a second one before it hides the bars.
const DOUBLE_TAP: Duration = Duration::from_millis(300);
/// A zoomed photo flung keeps going this many seconds' worth of its speed:
/// `decelerate` starts at four times its mean speed, so over a slide the
/// photo leaves the finger at the finger's speed.
const FLING: f32 = motion::SLIDE as f32 / 1000.0 / 4.0;
/// A finger still this long before it lifts flings nothing.
const STILL: Duration = Duration::from_millis(60);
/// How long an in-viewer notice chip stays visible.
const VIEWER_NOTICE: Duration = Duration::from_millis(motion::NOTICE);

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// A row of the grid, as the grid list draws it.
#[derive(Clone)]
pub(super) enum GridRow {
    /// The day the media under it was taken.
    Day(SharedString),
    /// Up to `TILES_A_ROW` items, as indices into `self.photos`, with a
    /// bitmask marking tiles that have a sibling `.dng` file.
    Tiles {
        range: std::ops::Range<usize>,
        raw_mask: u8,
    },
}

/// How the shown photo is zoomed: its scale over fitting the window, and
/// how far its centre is from the window's, lp.
#[derive(Clone, Copy)]
struct View {
    scale: f32,
    x: f32,
    y: f32,
}

impl Default for View {
    fn default() -> Self {
        Self {
            scale: 1.0,
            x: 0.0,
            y: 0.0,
        }
    }
}

impl View {
    fn zoomed(&self) -> bool {
        self.scale > 1.01
    }

    fn toward(self, to: View, t: f32) -> View {
        View {
            scale: lerp(self.scale, to.scale, t),
            x: lerp(self.x, to.x, t),
            y: lerp(self.y, to.y, t),
        }
    }

    /// Kept so the scale stays in `[1.0, MAX_ZOOM]` and the photo covers the
    /// window where it is larger than it.
    fn held(self, fitted: (f32, f32), window: (f32, f32)) -> View {
        let scale = self.scale.clamp(1.0, MAX_ZOOM);
        let room = |fitted: f32, window: f32| ((fitted * scale - window) / 2.0).max(0.0);
        let (x_room, y_room) = (room(fitted.0, window.0), room(fitted.1, window.1));
        View {
            scale,
            x: self.x.clamp(-x_room, x_room),
            y: self.y.clamp(-y_room, y_room),
        }
    }

    /// Applies one incremental pinch step around the finger midpoint with
    /// simultaneous two-finger pan and soft resistance outside `[1.0, MAX_ZOOM]`.
    fn pinch_step(
        self,
        prev_at: (f32, f32),
        next_at: (f32, f32),
        delta: f32,
        fitted: Option<(f32, f32)>,
        area: (f32, f32),
    ) -> View {
        let factor = (1.0 + delta).clamp(0.5, 2.0);
        let raw_scale = self.scale * factor;
        let next_scale = if raw_scale < 1.0 && factor < 1.0 {
            let resist = ((self.scale - MIN_PINCH_SCALE) / (1.0 - MIN_PINCH_SCALE)).clamp(0.0, 1.0);
            (self.scale * (1.0 + delta * (0.25 + 0.55 * resist))).max(MIN_PINCH_SCALE)
        } else if raw_scale > MAX_ZOOM && factor > 1.0 {
            let resist =
                ((MAX_PINCH_SCALE - self.scale) / (MAX_PINCH_SCALE - MAX_ZOOM)).clamp(0.0, 1.0);
            (self.scale * (1.0 + delta * (0.2 + 0.5 * resist))).min(MAX_PINCH_SCALE)
        } else {
            raw_scale.clamp(MIN_PINCH_SCALE, MAX_PINCH_SCALE)
        };
        let prev_m = (prev_at.0 - area.0 / 2.0, prev_at.1 - area.1 / 2.0);
        let next_m = (next_at.0 - area.0 / 2.0, next_at.1 - area.1 / 2.0);
        let grow = next_scale / self.scale.max(0.01);
        if next_scale <= 1.0 {
            View {
                scale: next_scale,
                x: (self.x + (next_m.0 - prev_m.0) * 0.45).clamp(-area.0 * 0.2, area.0 * 0.2),
                y: (self.y + (next_m.1 - prev_m.1) * 0.45).clamp(-area.1 * 0.2, area.1 * 0.2),
            }
        } else {
            let x = next_m.0 - (prev_m.0 - self.x) * grow;
            let y = next_m.1 - (prev_m.1 - self.y) * grow;
            match fitted {
                Some(f) => {
                    let room = |fs: f32, w: f32| ((fs * next_scale - w) / 2.0).max(0.0);
                    let (rx, ry) = (room(f.0, area.0), room(f.1, area.1));
                    View {
                        scale: next_scale,
                        x: x.clamp(-rx, rx),
                        y: y.clamp(-ry, ry),
                    }
                }
                None => View {
                    scale: next_scale,
                    x,
                    y,
                },
            }
        }
    }
}

/// A finger panning a zoomed photo.
struct Pan {
    last: (f32, f32),
    at: Instant,
    /// lp a second.
    velocity: (f32, f32),
}

#[derive(Default)]
pub(super) struct Viewer {
    pub(super) index: usize,
    pub(super) from_grid: bool,
    /// The bars are hidden; a tap on the photo brings them back.
    bare: bool,
    bars: Option<Tween>,
    info: Option<Info>,
    info_loading: bool,
    _info_task: Option<Task<()>>,
    confirm: bool,
    dragging: bool,
    /// How far the items are moved sideways, lp.
    drag: f32,
    /// Coming back to rest from this offset.
    settle: Option<(f32, Tween)>,
    /// Where the zoom is going, from where, and when it gets there.
    view: View,
    view_from: View,
    view_tween: Option<Tween>,
    pan: Option<Pan>,
    pinching: Option<(f32, f32)>,
    /// In-viewer notice chip (e.g. Opening..., Cannot open, Photo deleted).
    notice: Option<(SharedString, Instant)>,
    _notice_timer: Option<Task<()>>,
    /// A single tap waiting to see whether a second one follows.
    _single_tap: Option<Task<()>>,
    /// Generation and background scan state for Grid RAW badges.
    grid_raw_gen: u64,
    grid_raw_scanned: bool,
    _raw_scan: Option<Task<()>>,
}

impl Viewer {
    pub(super) fn at(index: usize, from_grid: bool) -> Self {
        Self {
            index,
            from_grid,
            ..Self::default()
        }
    }

    pub(super) fn animating(&self, now: Instant) -> bool {
        self.bars.is_some_and(|bars| bars.running(now))
            || self.settle.is_some_and(|(_, settle)| settle.running(now))
            || self.view_tween.is_some_and(|tween| tween.running(now))
    }

    fn clear_info(&mut self) {
        self.info = None;
        self.info_loading = false;
        self._info_task = None;
    }

    fn reset_view(&mut self) {
        self.view = View::default();
        self.view_from = View::default();
        self.view_tween = None;
        self.pan = None;
        self.pinching = None;
        self._single_tap = None;
    }

    fn view_at(&self, now: Instant) -> View {
        match self.view_tween {
            Some(tween) => self
                .view_from
                .toward(self.view, decelerate(tween.progress(now))),
            None => self.view,
        }
    }

    /// Moves the zoom to `to` over the slide's time.
    fn animate_view(&mut self, to: View, look: &Look) {
        self.view_from = self.view_at(Instant::now());
        self.view = to;
        self.view_tween = Some(look.tween(motion::SLIDE));
    }

    fn offset(&self, now: Instant) -> f32 {
        if self.dragging {
            return self.drag;
        }
        self.settle.map_or(0.0, |(from, settle)| {
            from * (1.0 - decelerate(settle.progress(now)))
        })
    }

    /// How much the bars show.
    fn bars_shown(&self, now: Instant) -> f32 {
        let t = self.bars.map_or(1.0, |bars| bars.progress(now));
        if self.bare { 1.0 - t } else { t }
    }
}

/// The gallery's bars and panels: the glass tint at the island floor over
/// the backdrop blur, with the floating edge and shadow. It takes the
/// touches over the photo under it.
fn smoke(look: &Look) -> Div {
    div()
        .occlude()
        .backdrop_blur(px(floating::BACKDROP_BLUR))
        .bg(color(look.palette.glass, look.palette.island_floor))
        .rounded(px(look.group_radius()))
        .border(px(floating::EDGE_WIDTH))
        .border_color(color(look.palette.foreground, look.palette.edge_alpha))
        .shadow(shadow(look))
}

impl Camera {
    pub(super) fn open_viewer(
        &mut self,
        index: usize,
        from_grid: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if index >= self.photos.len() {
            return;
        }
        let grid_raw_gen = self.viewer.grid_raw_gen;
        let grid_raw_scanned = self.viewer.grid_raw_scanned;
        self.viewer = Viewer::at(index, from_grid);
        self.viewer.grid_raw_gen = grid_raw_gen;
        self.viewer.grid_raw_scanned = grid_raw_scanned;
        self.go(Screen::Viewer, window, cx);
        self.keep_screens(window);
    }

    pub(super) fn open_grid(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Today and Yesterday may have moved on since the photos changed.
        self.regroup();
        self.go(Screen::Grid, window, cx);
        self.scan_grid_raw(cx);
    }

    /// Back in the viewer: the innermost thing first.
    pub(super) fn viewer_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.confirm {
            self.viewer.confirm = false;
        } else if self.viewer.info.is_some() || self.viewer.info_loading {
            self.viewer.clear_info();
        } else {
            self.leave_viewer(window, cx);
            return;
        }
        cx.notify();
    }

    /// Steps forward (`+1`) or backward (`-1`) in the Viewer via keyboard.
    pub(super) fn viewer_step(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.screen != Screen::Viewer || self.viewer.confirm || delta == 0 {
            return;
        }
        let Some(next) = self.viewer.index.checked_add_signed(delta) else {
            return;
        };
        if next >= self.photos.len() {
            return;
        }
        let width = f32::from(window.viewport_size().width) + GAP;
        let prev_offset = self.viewer.offset(Instant::now());
        self.viewer.index = next;
        self.viewer.clear_info();
        self.viewer.reset_view();
        self.viewer.dragging = false;
        let start = (prev_offset + delta.signum() as f32 * width).clamp(-width, width);
        self.viewer.drag = start;
        self.viewer.settle = Some((start, self.look.tween(motion::SLIDE)));
        self.keep_screens(window);
        cx.notify();
    }

    fn leave_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let to = if self.viewer.from_grid {
            Screen::Grid
        } else {
            Screen::Camera
        };
        self.go(to, window, cx);
        self.keep_screens(window);
        if to == Screen::Grid && !self.viewer.grid_raw_scanned {
            self.scan_grid_raw(cx);
        }
    }

    fn viewer_note(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        self.note(text.clone());
        let at = Instant::now();
        self.viewer.notice = Some((text, at));
        self.viewer._notice_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(VIEWER_NOTICE).await;
            let _ = this.update(cx, |view, cx| {
                if view
                    .viewer
                    .notice
                    .as_ref()
                    .is_some_and(|(_, shown)| *shown == at)
                {
                    view.viewer.notice = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    /// The screen-sized photos the viewer wants: the one shown and its
    /// neighbours.
    pub(super) fn wanted_screens(&self) -> Vec<PathBuf> {
        if self.screen != Screen::Viewer {
            return Vec::new();
        }
        let index = self.viewer.index;
        (index.saturating_sub(1)..=index + 1)
            .filter_map(|at| self.photos.get(at).cloned())
            .collect()
    }

    /// Lets go of the screen-sized photos no longer wanted and asks for the
    /// wanted ones, the shown one first.
    pub(super) fn keep_screens(&mut self, window: &mut Window) {
        let mut wanted = self.wanted_screens();
        let gone: Vec<PathBuf> = self
            .screens
            .keys()
            .filter(|path| !wanted.contains(path))
            .cloned()
            .collect();
        for path in gone {
            if let Some(image) = self.screens.remove(&path) {
                let _ = window.drop_image(image);
            }
            self.asked_screens.remove(&path);
        }
        if let Some(shown) = self.photos.get(self.viewer.index) {
            wanted.sort_by_key(|path| path != shown);
        }
        for path in wanted {
            if self.asked_screens.insert(path.clone()) {
                let _ = self.library.try_send(library::Request::Screen(path));
            }
        }
        self.keep_full(window);
    }

    /// The photo the viewer wants at full size: the shown photo while zoomed.
    pub(super) fn wanted_full(&self) -> Option<PathBuf> {
        (self.screen == Screen::Viewer && self.viewer.view.zoomed())
            .then(|| {
                self.photos
                    .get(self.viewer.index)
                    .filter(|path| !library::is_video(path))
                    .cloned()
            })
            .flatten()
    }

    fn keep_full(&mut self, window: &mut Window) {
        let wanted = self.wanted_full();
        if self.full.as_ref().map(|(path, _)| path) != wanted.as_ref()
            && let Some((_, image)) = self.full.take()
        {
            let _ = window.drop_image(image);
        }
        if let Some(path) = wanted {
            if self.full.is_none() && self.asked_full.as_ref() != Some(&path) {
                self.asked_full = Some(path.clone());
                let _ = self.library.try_send(library::Request::Full(path));
            }
        } else {
            self.asked_full = None;
        }
    }

    /// The shown item fitted to the window, lp, once it is loaded.
    fn fitted(&self, window: (f32, f32)) -> Option<(f32, f32)> {
        let path = self.photos.get(self.viewer.index)?;
        let image = self.screens.get(path)?;
        let size = image.size(0);
        let (width, height) = (size.width.0 as f32, size.height.0 as f32);
        let fit = (window.0 / width).min(window.1 / height);
        Some((width * fit, height * fit))
    }

    fn photo_tap(&mut self, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.click_count().is_multiple_of(2) {
            self.viewer._single_tap = None;
            self.double_tap(event.position(), window, cx);
            return;
        }
        // A tap hides the bars, unless it is the first of a double tap.
        self.viewer._single_tap = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DOUBLE_TAP).await;
            let _ = this.update(cx, |view, cx| view.toggle_bars(cx));
        }));
    }

    /// Zooms in around `at`, or back out to the whole photo.
    fn double_tap(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let size = window.viewport_size();
        let area = (f32::from(size.width), f32::from(size.height));
        let Some(fitted) = self.fitted(area) else {
            return;
        };
        let now = self.viewer.view_at(Instant::now());
        let to = if now.zoomed() {
            View::default()
        } else {
            // The point under the finger stays under it.
            let (x, y) = (
                f32::from(at.x) - area.0 / 2.0,
                f32::from(at.y) - area.1 / 2.0,
            );
            let grow = ZOOM_IN / now.scale;
            View {
                scale: ZOOM_IN,
                x: x - (x - now.x) * grow,
                y: y - (y - now.y) * grow,
            }
            .held(fitted, area)
        };
        self.viewer.animate_view(to, &self.look);
        self.keep_full(window);
        cx.notify();
    }

    /// Two-finger pinch zoom around the midpoint, clamped to `[1.0, MAX_ZOOM]`.
    fn on_pinch(&mut self, event: &PinchEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.confirm {
            return;
        }
        let size = window.viewport_size();
        let area = (f32::from(size.width), f32::from(size.height));
        let fitted = self.fitted(area);
        let now = Instant::now();
        let at = (f32::from(event.position.x), f32::from(event.position.y));
        match event.phase {
            TouchPhase::Started => {
                self.viewer.view = self.viewer.view_at(now);
                self.viewer.view_tween = None;
                self.viewer._single_tap = None;
                self.viewer.pan = None;
                self.viewer.dragging = false;
                self.viewer.pinching = Some(at);
            }
            TouchPhase::Moved => {
                let prev = self.viewer.pinching.unwrap_or(at);
                self.viewer.pinching = Some(at);
                let cur = self.viewer.view_at(now);
                self.viewer.view = cur.pinch_step(prev, at, event.delta, fitted, area);
                self.viewer.view_tween = None;
                self.keep_full(window);
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if self.viewer.pinching.take().is_none() {
                    return;
                }
                let target = if self.viewer.view.scale <= 1.02 {
                    View::default()
                } else if let Some(fitted) = fitted {
                    self.viewer.view.held(fitted, area)
                } else {
                    View {
                        scale: self.viewer.view.scale.clamp(1.0, MAX_ZOOM),
                        ..self.viewer.view
                    }
                };
                let needs_settle = (target.scale - self.viewer.view.scale).abs() > 0.002
                    || (target.x - self.viewer.view.x).abs() > 0.5
                    || (target.y - self.viewer.view.y).abs() > 0.5;
                if needs_settle {
                    self.viewer.animate_view(target, &self.look);
                } else {
                    self.viewer.view = target;
                    self.viewer.view_tween = None;
                }
                self.keep_full(window);
            }
        }
        cx.notify();
    }

    /// The free drag of a zoomed photo; true while it is ours.
    fn touch_drag(
        &mut self,
        event: &TouchDragEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.viewer.pinching.is_some() {
            return false;
        }
        let now = Instant::now();
        let at = (f32::from(event.position.x), f32::from(event.position.y));
        let size = window.viewport_size();
        let area = (f32::from(size.width), f32::from(size.height));
        let fitted = self.fitted(area);
        let viewer = &mut self.viewer;
        match event.phase {
            TouchPhase::Started => {
                if !viewer.view.zoomed() || viewer.confirm {
                    return false;
                }
                viewer.view = viewer.view_at(now);
                viewer.view_tween = None;
                viewer.pan = Some(Pan {
                    last: at,
                    at: now,
                    velocity: (0.0, 0.0),
                });
            }
            TouchPhase::Moved => {
                let Some(pan) = &mut viewer.pan else {
                    return false;
                };
                let (dx, dy) = (at.0 - pan.last.0, at.1 - pan.last.1);
                let dt = (now - pan.at).as_secs_f32().max(0.001);
                // Weighted toward the newest movement, as a finger speeds up
                // and slows down.
                pan.velocity = (
                    lerp(pan.velocity.0, dx / dt, 0.7),
                    lerp(pan.velocity.1, dy / dt, 0.7),
                );
                pan.last = at;
                pan.at = now;
                let moved = View {
                    x: viewer.view.x + dx,
                    y: viewer.view.y + dy,
                    ..viewer.view
                };
                viewer.view = match fitted {
                    Some(fitted) => moved.held(fitted, area),
                    None => moved,
                };
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let Some(pan) = viewer.pan.take() else {
                    return false;
                };
                let velocity = if now - pan.at > STILL {
                    (0.0, 0.0)
                } else {
                    pan.velocity
                };
                let flung = View {
                    x: viewer.view.x + velocity.0 * FLING,
                    y: viewer.view.y + velocity.1 * FLING,
                    ..viewer.view
                };
                if let Some(fitted) = fitted {
                    viewer.animate_view(flung.held(fitted, area), &self.look);
                }
            }
        }
        cx.notify();
        true
    }

    fn swipe(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.confirm || self.viewer.view.zoomed() || self.viewer.pinching.is_some() {
            return;
        }
        let width = f32::from(window.viewport_size().width) + GAP;
        let viewer = &mut self.viewer;
        match event.touch_phase {
            TouchPhase::Started => {
                viewer.drag = viewer.offset(Instant::now());
                viewer.dragging = true;
                viewer.settle = None;
            }
            TouchPhase::Moved if viewer.dragging => {
                let dx = f32::from(event.delta.pixel_delta(px(20.)).x);
                let last = self.photos.len().saturating_sub(1);
                let past_edge = (viewer.drag + dx > 0.0 && viewer.index == 0)
                    || (viewer.drag + dx < 0.0 && viewer.index == last);
                viewer.drag = (viewer.drag + if past_edge { dx * EDGE_GIVE } else { dx })
                    .clamp(-width, width);
            }
            TouchPhase::Moved => return,
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if !viewer.dragging {
                    return;
                }
                viewer.dragging = false;
                let turn = event.touch_phase == TouchPhase::Ended;
                let mut turned = false;
                if turn && viewer.drag < -width * TURN && viewer.index + 1 < self.photos.len() {
                    viewer.index += 1;
                    viewer.drag += width;
                    turned = true;
                } else if turn && viewer.drag > width * TURN && viewer.index > 0 {
                    viewer.index -= 1;
                    viewer.drag -= width;
                    turned = true;
                }
                if turned {
                    viewer.clear_info();
                }
                viewer.settle = Some((viewer.drag, self.look.tween(motion::SLIDE)));
                self.keep_screens(window);
            }
        }
        cx.notify();
    }

    fn toggle_bars(&mut self, cx: &mut Context<Self>) {
        let viewer = &mut self.viewer;
        viewer.bare = !viewer.bare;
        viewer.clear_info();
        viewer.bars = Some(self.look.tween(motion::GROUP_FADE));
        cx.notify();
    }

    /// Loads EXIF / media info off the main thread so tapping Info never stalls a frame.
    fn toggle_info(&mut self, cx: &mut Context<Self>) {
        if self.viewer.info.is_some() || self.viewer.info_loading {
            self.viewer.clear_info();
            cx.notify();
            return;
        }
        let Some(path) = self.photos.get(self.viewer.index).cloned() else {
            return;
        };
        self.viewer.info_loading = true;
        let expected = path.clone();
        self.viewer._info_task = Some(cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move { library::info(&path) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if !view.viewer.info_loading
                    || view.photos.get(view.viewer.index) != Some(&expected)
                {
                    return;
                }
                view.viewer.info_loading = false;
                view.viewer.info = loaded;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Opens the shown photo or video in Denial Gallery (or xdg-open fallback).
    /// Strictly refused while the phone is locked.
    fn open_shown_in_gallery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.photos.locked() {
            return;
        }
        let Some(path) = self.photos.get(self.viewer.index).cloned() else {
            return;
        };
        self.viewer_note(tr("Opening..."), cx);
        let token_rx = window.request_activation_token();
        cx.spawn(async move |this, cx| {
            let token = resolve_activation_token(token_rx, cx).await;
            // Re-check lock state right before launching any external app.
            if this
                .read_with(cx, |view, _| view.photos.locked())
                .unwrap_or(true)
            {
                return;
            }
            let result = cx
                .background_spawn(async move { open_in_gallery_bg(&path, token.as_deref()) })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |view, cx| {
                    view.viewer_note(
                        fill("Cannot open: {error}", &[("error", &error.to_string())]),
                        cx,
                    );
                });
            }
        })
        .detach();
    }

    /// Shares / opens the shown media via XDG Desktop Portal OpenURI (ask=true)
    /// with gio/xdg-open fallback. Strictly refused while the phone is locked.
    fn share_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.photos.locked() {
            return;
        }
        let Some(path) = self.photos.get(self.viewer.index).cloned() else {
            return;
        };
        self.viewer_note(tr("Opening..."), cx);
        let token_rx = window.request_activation_token();
        cx.spawn(async move |this, cx| {
            let token = resolve_activation_token(token_rx, cx).await;
            // Re-check lock state right before launching any external portal/app.
            if this
                .read_with(cx, |view, _| view.photos.locked())
                .unwrap_or(true)
            {
                return;
            }
            let result = cx
                .background_spawn(async move { share_file_bg(&path, token.as_deref()) })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |view, cx| {
                    view.viewer_note(
                        fill("Cannot open: {error}", &[("error", &error.to_string())]),
                        cx,
                    );
                });
            }
        })
        .detach();
    }

    fn delete_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.viewer.confirm = false;
        let Some(path) = self.photos.get(self.viewer.index).cloned() else {
            return;
        };
        let was_video = library::is_video(&path);
        if let Err(error) = library::delete(&path) {
            self.viewer_note(
                fill("Not deleted: {error}", &[("error", &error.to_string())]),
                cx,
            );
            return;
        }
        self.photos.remove(self.viewer.index);
        self.regroup();
        if let Some(image) = self.thumbnails.remove(&path) {
            let _ = window.drop_image(image);
        }
        self.asked_thumbnails.remove(&path);
        self.viewer.clear_info();
        self.viewer.reset_view();
        let deleted_msg = if was_video {
            tr("Video deleted")
        } else {
            tr("Photo deleted")
        };
        self.viewer_note(deleted_msg, cx);
        if self.photos.is_empty() {
            self.viewer.from_grid = false;
            self.leave_viewer(window, cx);
            return;
        }
        // The next older item takes its place; after the oldest, the one before.
        self.viewer.index = self.viewer.index.min(self.photos.len() - 1);
        self.keep_screens(window);
        if let Some(newest) = self.photos.first().cloned() {
            self.ask_thumbnail(newest);
        }
        cx.notify();
    }

    /// A raised bar along the top: Back, then what the screen shows.
    fn top_group(&self, title: String, detail: String, cx: &mut Context<Self>) -> impl IntoElement {
        let look = &self.look;
        smoke(look)
            .absolute()
            .top(px(self.status_top + INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .px(px(4.))
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                self.bar_button("back", Icon::Back, look.palette.foreground)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.back(&super::Back, window, cx)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(solid(look.palette.foreground))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(solid(look.palette.secondary))
                            .child(detail),
                    ),
            )
    }

    fn bar_button(&self, id: &'static str, glyph: Icon, ink: u32) -> Stateful<gpui::Div> {
        let pressed = solid(self.look.palette.control);
        div()
            .id(id)
            .flex_none()
            .size(px(48.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .active(move |button| button.bg(pressed))
            .child(icon(glyph, px(24.), solid(ink)))
    }

    pub(super) fn viewer_screen(
        &self,
        window: &Window,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let look = &self.look;
        let viewer = &self.viewer;
        let unlocked = !self.photos.locked();
        let current_path = self.photos.get(viewer.index);
        let is_video = current_path.is_some_and(|path| library::is_video(path));
        let size = window.viewport_size();
        let area = (f32::from(size.width), f32::from(size.height));
        let width = area.0;
        let offset = viewer.offset(now);
        let view = viewer.view_at(now);
        let fitted = self.fitted(area);
        let pages = (-1isize..=1).filter_map(|step| {
            let at = viewer.index.checked_add_signed(step)?;
            let path = self.photos.get(at)?;
            let screen = self.screens.get(path).cloned();
            let fallback = self.thumbnails.get(path).cloned();
            let page = div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(offset + step as f32 * (width + GAP)))
                .w(px(width));
            // The shown photo is placed by its zoom, from the whole photo
            // once it is decoded; the others fit the window.
            Some(match (step, fitted) {
                (0, Some((fitted_width, fitted_height))) => {
                    let image = self
                        .full
                        .as_ref()
                        .filter(|(full, _)| full == path)
                        .map(|(_, image)| image.clone())
                        .or(screen)
                        .or(fallback);
                    let (shown_width, shown_height) =
                        (fitted_width * view.scale, fitted_height * view.scale);
                    page.children(image.map(|image| {
                        img(image)
                            .absolute()
                            .left(px((width - shown_width) / 2.0 + view.x))
                            .top(px((area.1 - shown_height) / 2.0 + view.y))
                            .w(px(shown_width))
                            .h(px(shown_height))
                    }))
                }
                _ => page.children(
                    screen
                        .or(fallback)
                        .map(|image| img(image).size_full().object_fit(ObjectFit::Contain)),
                ),
            })
        });
        let this_touch = cx.entity().downgrade();
        let this_pinch = cx.entity().downgrade();
        // Claims the touch while the photo is zoomed, so it pans freely, and
        // listens for two-finger pinch zoom; the bars occlude it, so their
        // buttons keep their taps.
        let pan_and_pinch = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                let hb_touch = hitbox.clone();
                window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble
                        || (event.phase == TouchPhase::Started && !hb_touch.is_hovered(window))
                    {
                        return;
                    }
                    let claimed = this_touch
                        .update(cx, |view, cx| view.touch_drag(event, window, cx))
                        .unwrap_or(false);
                    if claimed && event.phase == TouchPhase::Started {
                        window.prevent_default();
                    }
                });
                let hb_pinch = hitbox.clone();
                window.on_mouse_event(move |event: &PinchEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble
                        || (event.phase == TouchPhase::Started && !hb_pinch.is_hovered(window))
                    {
                        return;
                    }
                    let _ = this_pinch.update(cx, |view, cx| view.on_pinch(event, window, cx));
                });
            },
        )
        .absolute()
        .size_full();
        let photos = div()
            .id("photos")
            .absolute()
            .inset_0()
            .overflow_hidden()
            .children(pages)
            .child(pan_and_pinch)
            .on_scroll(
                cx.listener(|this, event: &ScrollEvent, window, cx| this.swipe(event, window, cx)),
            )
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                this.photo_tap(event, window, cx)
            }));

        let shown = viewer.bars_shown(now);
        let video_overlay = (is_video
            && shown > 0.0
            && viewer.info.is_none()
            && !view.zoomed()
            && !viewer.confirm
            && offset.abs() < 1.0)
            .then(|| {
                if unlocked {
                    const PLAY_SIZE: f32 = 72.0;
                    smoke(look)
                        .id("video-play")
                        .absolute()
                        .left(px((area.0 - PLAY_SIZE) / 2.0))
                        .top(px((area.1 - PLAY_SIZE) / 2.0))
                        .size(px(PLAY_SIZE))
                        .rounded_full()
                        .opacity(shown)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .active(|button| button.opacity(0.75))
                        .child(icon(Icon::Play, px(32.), solid(look.palette.foreground)))
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_shown_in_gallery(window, cx);
                        }))
                        .into_any_element()
                } else {
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(area.1 * 0.5 - 20.0))
                        .opacity(shown)
                        .flex()
                        .justify_center()
                        .child(
                            smoke(look)
                                .px(px(16.))
                                .py(px(10.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(icon(Icon::Lock, px(16.), solid(look.palette.secondary)))
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .text_color(solid(look.palette.foreground))
                                        .child(tr("Unlock phone to play video")),
                                ),
                        )
                        .into_any_element()
                }
            });

        let bars = (shown > 0.0).then(|| {
            let taken = current_path.and_then(|path| library::taken(path));
            let fallback_title = if is_video { tr("Video") } else { tr("Photo") };
            let title = taken.map_or_else(|| fallback_title.to_string(), day);
            let place = fill(
                "{index} of {count}",
                &[
                    ("index", &(viewer.index + 1).to_string()),
                    ("count", &self.photos.len().to_string()),
                ],
            );
            let detail = match taken {
                Some([.., hour, minute]) => format!("{hour:02}:{minute:02} · {place}"),
                None => place,
            };
            let info_active = viewer.info.is_some() || viewer.info_loading;
            let info_ink = if info_active {
                look.accent
            } else {
                look.palette.foreground
            };
            let bottom = smoke(look)
                .absolute()
                .left(px(INSET))
                .right(px(INSET))
                .bottom(px(GESTURE_INSET))
                .h(px(BOTTOM_BAR))
                .flex()
                .items_center()
                .justify_around()
                .child(
                    self.bar_button("all", Icon::Photos, look.palette.foreground)
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_grid(window, cx);
                        })),
                )
                .when(unlocked, |bar| {
                    bar.child(
                        self.bar_button("share", Icon::Share, look.palette.foreground)
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.share_shown(window, cx);
                            })),
                    )
                    .child(
                        self.bar_button(
                            "open-gallery",
                            Icon::ExternalLink,
                            look.palette.foreground,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_shown_in_gallery(window, cx);
                        })),
                    )
                })
                .child(
                    self.bar_button("info", Icon::Info, info_ink)
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_info(cx);
                        })),
                )
                .child(
                    self.bar_button("delete", Icon::Delete, look.palette.foreground)
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.viewer.confirm = true;
                            this.viewer.clear_info();
                            cx.notify();
                        })),
                );
            div()
                .absolute()
                .inset_0()
                .opacity(shown)
                .child(self.top_group(title, detail, cx))
                .children(viewer.info.as_ref().map(|info| self.info_panel(info)))
                .child(bottom)
        });

        let notice = viewer
            .notice
            .as_ref()
            .filter(|(_, at)| now.saturating_duration_since(*at) < VIEWER_NOTICE)
            .map(|(text, _)| {
                let chip_el = chip(look)
                    .bg(solid(look.palette.raised))
                    .child(text.clone());
                let holder = div().absolute().left_0().right_0().flex().justify_center();
                if viewer.info.is_some() {
                    holder
                        .top(px(self.status_top + INSET + GROUP_HEIGHT + INSET))
                        .child(chip_el)
                } else {
                    holder
                        .bottom(px(GESTURE_INSET + BOTTOM_BAR + INSET))
                        .child(chip_el)
                }
            });

        div()
            .size_full()
            .relative()
            .child(photos)
            .children(video_overlay)
            .children(bars)
            .children(notice)
            .children(viewer.confirm.then(|| self.confirmation(cx)))
    }

    fn info_panel(&self, info: &Info) -> impl IntoElement {
        let look = &self.look;
        let Some(path) = self.photos.get(self.viewer.index) else {
            return smoke(look).id("info-panel");
        };
        let row = |label: &'static str, value: String| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(solid(look.palette.secondary))
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(15.))
                        .text_color(solid(look.palette.foreground))
                        .child(value),
                )
        };
        let taken = library::taken(path).or_else(|| {
            info.exif
                .as_ref()
                .and_then(|exif| exif.date_time.as_deref())
                .and_then(parse_exif_date_time)
        });
        let name = path
            .file_name()
            .map_or(String::new(), |name| name.to_string_lossy().into_owned());
        let mut panel = smoke(look)
            .id("info-panel")
            .absolute()
            .left(px(INSET))
            .right(px(INSET))
            .bottom(px(GESTURE_INSET + BOTTOM_BAR + INSET))
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .on_click(|_, _, cx| cx.stop_propagation())
            .children(taken.map(|taken| row(tr("Taken"), long_date(taken))));

        if info.is_video {
            if let Some(secs) = info.duration_secs {
                let mut detail = format_duration(secs);
                if info.width > 0 && info.height > 0 {
                    detail.push_str(&format!(" · {} × {}", info.width, info.height));
                }
                panel = panel.child(row(tr("Duration"), detail));
            } else if info.width > 0 && info.height > 0 {
                panel = panel.child(row(tr("Size"), format!("{} × {}", info.width, info.height)));
            }
        } else {
            let megapixels = info.width as f32 * info.height as f32 / 1e6;
            panel = panel.child(row(
                tr("Size"),
                format!("{} × {} · {megapixels:.1} MP", info.width, info.height),
            ));
        }

        let file_label = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(solid(look.palette.secondary))
                    .child(tr("File")),
            )
            .when(info.has_dng, |header| {
                header.child(
                    div()
                        .px(px(6.))
                        .py(px(1.5))
                        .rounded(px(5.))
                        .bg(color(look.accent, 0.2))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(icon(Icon::Raw, px(12.), solid(look.accent)))
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(solid(look.accent))
                                .child(tr("RAW + JPEG")),
                        ),
                )
            });
        panel = panel.child(
            div().flex().flex_col().gap(px(2.)).child(file_label).child(
                div()
                    .text_size(px(15.))
                    .text_color(solid(look.palette.foreground))
                    .child(format!("{name} · {}", file_size(info.bytes))),
            ),
        );

        if let Some(exif) = &info.exif {
            if let Some(camera_name) =
                format_camera_name(exif.make.as_deref(), exif.model.as_deref())
            {
                panel = panel.child(row(tr("Camera"), camera_name));
            }
            if let Some(exposure_line) = format_exif_exposure(exif) {
                panel = panel.child(row(tr("Exposure"), exposure_line));
            } else if let Some(exposure_line) = format_raw_exposure(&info.exposure) {
                panel = panel.child(row(tr("Exposure"), exposure_line));
            }
            if let Some((lat, lon)) = exif.gps {
                panel = panel.child(row(tr("Location"), format_gps(lat, lon)));
            }
        } else if let Some(exposure_line) = format_raw_exposure(&info.exposure) {
            panel = panel.child(row(tr("Exposure"), exposure_line));
        }

        panel
    }

    /// Delete's confirmation: a sheet on the window's bottom edge, the
    /// whole width, running on under the gesture zone while what it shows
    /// stays above it, the rest dimmed and taking the touches around it.
    fn confirmation(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let look = &self.look;
        let is_video = self
            .photos
            .get(self.viewer.index)
            .is_some_and(|path| library::is_video(path));
        let question = if is_video {
            tr("Delete this video?")
        } else {
            tr("Delete this photo?")
        };
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .flex_1()
                .h(px(48.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .child(label)
        };
        let control = look.palette.control;
        let destructive = palette::DESTRUCTIVE;
        modal_layer(DIM)
            .id("dim")
            .flex()
            .flex_col()
            .justify_end()
            .on_click(cx.listener(|this, _, _, cx| {
                this.viewer.confirm = false;
                cx.notify();
            }))
            .child(
                modal_sheet(look)
                    .id("confirm")
                    .px(px(INSET + 20.))
                    .pt(px(20.))
                    .pb(px(bottom_inset(0.0) + 20.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(question),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(solid(look.palette.secondary))
                            .child(tr(
                                "It is removed from Pictures/Camera. This cannot be undone.",
                            )),
                    )
                    .child(
                        div()
                            .mt(px(14.))
                            .flex()
                            .gap(px(8.))
                            .child(
                                button("cancel", tr("Cancel"))
                                    .bg(solid(control))
                                    .text_color(solid(look.palette.foreground))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.viewer.confirm = false;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                button("confirm-delete", tr("Delete"))
                                    .bg(solid(destructive))
                                    .text_color(solid(on(destructive)))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.delete_shown(window, cx);
                                    })),
                            ),
                    ),
            )
    }

    /// Works out the grid's rows from the photos/videos: by the day they were
    /// taken, newest first, a caption over each day's rows.
    pub(super) fn regroup(&mut self) {
        let labels: Vec<String> = self
            .photos
            .iter()
            .map(|path| library::taken(path).map_or_else(|| tr("Earlier").to_string(), day))
            .collect();
        let mut rows = Vec::new();
        let mut index = 0;
        while index < labels.len() {
            let label = &labels[index];
            let end = (index + 1..labels.len())
                .find(|&next| labels[next] != *label)
                .unwrap_or(labels.len());
            rows.push(GridRow::Day(label.clone().into()));
            for start in (index..end).step_by(TILES_A_ROW) {
                rows.push(GridRow::Tiles {
                    range: start..(start + TILES_A_ROW).min(end),
                    raw_mask: 0,
                });
            }
            index = end;
        }
        self.grid_rows = rows;
        self.viewer.grid_raw_gen = self.viewer.grid_raw_gen.wrapping_add(1);
        self.viewer.grid_raw_scanned = false;
        self.viewer._raw_scan = None;
        keep_count(&self.grid_list, self.grid_rows.len());
    }

    /// Scans companion `.dng` presence once off the UI thread so grid tiles can
    /// show a `RAW` badge without ever touching the filesystem inside `render()`.
    fn scan_grid_raw(&mut self, cx: &mut Context<Self>) {
        self.viewer.grid_raw_scanned = true;
        if self.photos.is_empty() {
            self.viewer._raw_scan = None;
            return;
        }
        let generation = self.viewer.grid_raw_gen;
        let paths: Vec<PathBuf> = self.photos.iter().cloned().collect();
        self.viewer._raw_scan = Some(cx.spawn(async move |this, cx| {
            let flags = cx
                .background_spawn(async move { library::companion_dng_flags(&paths) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.viewer.grid_raw_gen != generation || view.photos.len() != flags.len() {
                    return;
                }
                let mut changed = false;
                for row in &mut view.grid_rows {
                    if let GridRow::Tiles { range, raw_mask } = row {
                        let mut mask = 0u8;
                        for (bit, index) in range.clone().enumerate() {
                            if flags.get(index).copied().unwrap_or(false) {
                                mask |= 1u8 << bit;
                            }
                        }
                        if *raw_mask != mask {
                            *raw_mask = mask;
                            changed = true;
                        }
                    }
                }
                if changed {
                    cx.notify();
                }
            });
        }));
    }

    /// Row `ix` of the grid, its thumbnails asked for as it comes near the
    /// screen.
    fn grid_row(&mut self, ix: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.viewer.grid_raw_scanned {
            self.scan_grid_raw(cx);
        }
        let Some(row) = self.grid_rows.get(ix).cloned() else {
            return div().into_any_element();
        };
        let last = ix + 1 == self.grid_rows.len();
        // The first row starts under the status bar and the top group.
        let top = if ix == 0 {
            self.status_top + INSET + GROUP_HEIGHT
        } else {
            0.0
        };
        let item = div()
            .px(px(CONTENT_EDGE))
            .pt(px(top))
            .when(last, |item| item.pb(px(GESTURE_INSET + INSET)));
        let (tiles, raw_mask) = match row {
            GridRow::Day(label) => {
                return item
                    .pt(px(top + 16.))
                    .pb(px(8. + TILE_GAP))
                    .child(
                        div()
                            .px(px(4.))
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label),
                    )
                    .into_any_element();
            }
            GridRow::Tiles { range, raw_mask } => (range, raw_mask),
        };
        for index in tiles.clone() {
            self.ask_thumbnail(self.photos[index].clone());
        }
        let width = f32::from(window.viewport_size().width) - 2.0 * CONTENT_EDGE;
        let tile = (width - TILE_GAP * (TILES_A_ROW - 1) as f32) / TILES_A_ROW as f32;
        let radius = px(MIN_RADIUS);
        let raised = solid(self.look.palette.raised);
        let next_is_tiles = matches!(self.grid_rows.get(ix + 1), Some(GridRow::Tiles { .. }));
        item.when(next_is_tiles, |item| item.pb(px(TILE_GAP)))
            .child(
                div()
                    .flex()
                    .gap(px(TILE_GAP))
                    .children(tiles.enumerate().map(|(bit, index)| {
                        let path = &self.photos[index];
                        let is_video = library::is_video(path);
                        let has_raw = !is_video && (raw_mask & (1u8 << bit)) != 0;
                        div()
                            .id(("tile", index))
                            .relative()
                            .overflow_hidden()
                            .flex_none()
                            .size(px(tile))
                            .rounded(radius)
                            .bg(raised)
                            .cursor_pointer()
                            .active(|tile| tile.opacity(0.7))
                            .children(self.thumbnails.get(path).map(|thumbnail| {
                                img(thumbnail.clone())
                                    .size_full()
                                    .rounded(radius)
                                    .object_fit(ObjectFit::Cover)
                            }))
                            .when(is_video, |tile| {
                                tile.child(
                                    div()
                                        .absolute()
                                        .right(px(6.))
                                        .bottom(px(6.))
                                        .size(px(24.))
                                        .rounded_full()
                                        .bg(color(0x000000, 0.58))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(Icon::Play, px(12.), solid(0xffffff))),
                                )
                            })
                            .when(has_raw, |tile| {
                                tile.child(
                                    div()
                                        .absolute()
                                        .right(px(6.))
                                        .bottom(px(6.))
                                        .px(px(5.))
                                        .py(px(1.5))
                                        .rounded(px(5.))
                                        .bg(color(0x000000, 0.58))
                                        .text_size(px(10.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(solid(0xffffff))
                                        .child("RAW"),
                                )
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_viewer(index, true, window, cx)
                            }))
                    })),
            )
            .into_any_element()
    }

    pub(super) fn grid_screen(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let look = &self.look;
        let has_videos = self.photos.iter().any(|path| library::is_video(path));
        let count = match (self.photos.len(), has_videos) {
            (1, true) => tr("1 video").to_string(),
            (1, false) => tr("1 photo").to_string(),
            (count, true) => fill("{count} items", &[("count", &count.to_string())]),
            (count, false) => fill("{count} photos", &[("count", &count.to_string())]),
        };
        let content = if self.photos.is_empty() {
            div()
                .absolute()
                .inset_0()
                .px(px(CONTENT_EDGE))
                .pt(px(self.status_top + INSET + GROUP_HEIGHT + 16.))
                .child(
                    island(look)
                        .p(px(16.))
                        .text_size(px(15.))
                        .child(tr("No photos yet. The ones you take appear here.")),
                )
                .into_any_element()
        } else {
            list(
                self.grid_list.clone(),
                cx.processor(|this, ix: usize, window, cx| this.grid_row(ix, window, cx)),
            )
            .absolute()
            .inset_0()
            .into_any_element()
        };
        div()
            .size_full()
            .relative()
            .child(content)
            .child(self.top_group(tr("Photos").to_string(), count, cx))
    }
}

async fn resolve_activation_token<F, E>(rx: Option<F>, cx: &AsyncApp) -> Option<String>
where
    F: std::future::Future<Output = Result<String, E>>,
{
    let rx = rx?;
    futures_lite::future::or(async move { rx.await.ok() }, async {
        cx.background_executor()
            .timer(Duration::from_millis(150))
            .await;
        None
    })
    .await
}

/// Calls running Denial Gallery over D-Bus (`org.denialwm.GalleryApp1.OpenPath`),
/// falling back to spawning `gallery <path>` and finally `xdg-open <path>`.
fn open_in_gallery_bg(path: &Path, activation_token: Option<&str>) -> std::io::Result<()> {
    let token = activation_token.filter(|token| !token.is_empty());
    let path_str = path.to_string_lossy().into_owned();
    if let Ok(bus) = zbus::blocking::Connection::session()
        && bus
            .call_method(
                Some("org.denialwm.Gallery"),
                "/org/denialwm/Gallery",
                Some("org.denialwm.GalleryApp1"),
                "OpenPath",
                &(path_str.as_str(), token.unwrap_or("")),
            )
            .is_ok()
    {
        return Ok(());
    }
    if let Some(sibling) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("gallery")))
        .filter(|candidate| candidate.is_file())
        && spawn_detached(
            &sibling.to_string_lossy(),
            std::slice::from_ref(&path_str),
            token,
        )
        .is_ok()
    {
        return Ok(());
    }
    let system_gallery = Path::new("/usr/lib/denial-apps/gallery");
    if system_gallery.is_file()
        && spawn_detached(
            "/usr/lib/denial-apps/gallery",
            std::slice::from_ref(&path_str),
            token,
        )
        .is_ok()
    {
        return Ok(());
    }
    if spawn_detached("gallery", std::slice::from_ref(&path_str), token).is_ok() {
        return Ok(());
    }
    if spawn_detached("gio", &["open".to_owned(), path_str.clone()], token).is_ok() {
        return Ok(());
    }
    spawn_detached("xdg-open", std::slice::from_ref(&path_str), token)
}

/// Shares/opens `path` via XDG Desktop Portal `OpenURI.OpenFile` (`ask = true`),
/// falling back to `gio open` and `xdg-open`.
fn share_file_bg(path: &Path, activation_token: Option<&str>) -> std::io::Result<()> {
    let token = activation_token.filter(|token| !token.is_empty());
    if open_via_portal(path, token, true).is_ok() {
        return Ok(());
    }
    let target = path.to_string_lossy().into_owned();
    if spawn_detached("gio", &["open".to_owned(), target.clone()], token).is_ok() {
        return Ok(());
    }
    spawn_detached("xdg-open", std::slice::from_ref(&target), token)
}

fn open_via_portal(path: &Path, activation_token: Option<&str>, ask: bool) -> std::io::Result<()> {
    let file = File::open(path)?;
    let fd = zbus::zvariant::Fd::from(file.as_fd());
    let mut options: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
    if ask {
        options.insert("ask", zbus::zvariant::Value::from(true));
    }
    if let Some(token) = activation_token {
        options.insert("activation_token", zbus::zvariant::Value::from(token));
    }
    let bus = zbus::blocking::Connection::session().map_err(std::io::Error::other)?;
    bus.call_method(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some("org.freedesktop.portal.OpenURI"),
        "OpenFile",
        &("", fd, options),
    )
    .map_err(std::io::Error::other)?;
    Ok(())
}

fn spawn_detached(
    program: &str,
    args: &[String],
    activation_token: Option<&str>,
) -> std::io::Result<()> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(token) = activation_token.filter(|token| !token.is_empty()) {
        cmd.env("XDG_ACTIVATION_TOKEN", token);
    }
    let mut child = cmd.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn format_camera_name(make: Option<&str>, model: Option<&str>) -> Option<String> {
    match (
        make.map(str::trim).filter(|s| !s.is_empty()),
        model.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(make), Some(model)) => {
            if model
                .to_ascii_lowercase()
                .starts_with(&make.to_ascii_lowercase())
            {
                Some(model.to_owned())
            } else {
                Some(format!("{make} {model}"))
            }
        }
        (None, Some(model)) => Some(model.to_owned()),
        (Some(make), None) => Some(make.to_owned()),
        (None, None) => None,
    }
}

fn format_exif_exposure(exif: &ExifSummary) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(micros) = exif.exposure_us {
        parts.push(shutter_speed(micros));
    }
    if let Some(iso) = exif.iso {
        parts.push(format!("ISO {iso}"));
    }
    if let Some(ev) = exif.ev_bias
        && ev.abs() >= 0.05
    {
        parts.push(format!("{ev:+.1} EV"));
    }
    if let Some(zoom) = exif.digital_zoom
        && zoom > 1.05
    {
        parts.push(format!("{zoom:.1}×"));
    }
    if let Some(wb_auto) = exif.wb_auto {
        parts.push(
            if wb_auto {
                tr("Auto WB")
            } else {
                tr("Manual WB")
            }
            .to_owned(),
        );
    }
    if exif.flash_fired == Some(true) {
        parts.push(tr("Flash").to_owned());
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn format_raw_exposure(exposure: &Option<(String, f32, f32, f32)>) -> Option<String> {
    let (sensor, micros, gain, digital) = exposure.as_ref()?;
    let mut text = fill(
        "{sensor} · {speed} · gain {gain}×",
        &[
            ("sensor", sensor),
            ("speed", &shutter_speed(*micros)),
            ("gain", &format!("{gain:.1}")),
        ],
    );
    if *digital > 1.0 {
        text.push_str(&fill(
            " · digital {digital}×",
            &[("digital", &format!("{digital:.1}"))],
        ));
    }
    Some(text)
}

fn format_gps(lat: f64, lon: f64) -> String {
    let lat_dir = if lat >= 0.0 { 'N' } else { 'S' };
    let lon_dir = if lon >= 0.0 { 'E' } else { 'W' };
    format!(
        "{:.4}° {}, {:.4}° {}",
        lat.abs(),
        lat_dir,
        lon.abs(),
        lon_dir
    )
}

fn format_duration(secs: f32) -> String {
    let total = secs.max(0.0).round() as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// Parses EXIF `YYYY:MM:DD HH:MM:SS` into `[year, month, day, hour, minute]`.
fn parse_exif_date_time(raw: &str) -> Option<[u32; 5]> {
    let (date, time) = raw.split_once(' ')?;
    let mut d = date.split(':');
    let mut t = time.split(':');
    let year: u32 = d.next()?.parse().ok()?;
    let month: u32 = d.next()?.parse().ok()?;
    let day: u32 = d.next()?.parse().ok()?;
    let hour: u32 = t.next()?.parse().ok()?;
    let minute: u32 = t.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour >= 24 || minute >= 60 {
        return None;
    }
    Some([year, month, day, hour, minute])
}

/// "Today", "Yesterday", "21 October", or with the year when it is not this
/// one.
fn day([year, month, date, ..]: [u32; 5]) -> String {
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    if local_date(now) == [year, month, date] {
        return tr("Today").into();
    }
    if local_date(now - 24 * 60 * 60) == [year, month, date] {
        return tr("Yesterday").into();
    }
    let name = tr(MONTHS[(month as usize).clamp(1, 12) - 1]);
    let this_year = local_date(now)[0] == year;
    let (date, year) = (date.to_string(), year.to_string());
    let values = [
        ("day", date.as_str()),
        ("month", name),
        ("year", year.as_str()),
    ];
    if this_year {
        fill("{day} {month}", &values)
    } else {
        fill("{day} {month} {year}", &values)
    }
}

fn long_date([year, month, date, hour, minute]: [u32; 5]) -> String {
    let name = tr(MONTHS[(month as usize).clamp(1, 12) - 1]);
    fill(
        "{day} {month} {year}, {time}",
        &[
            ("day", &date.to_string()),
            ("month", name),
            ("year", &year.to_string()),
            ("time", &format!("{hour:02}:{minute:02}")),
        ],
    )
}

fn local_date(time: libc::time_t) -> [u32; 3] {
    // SAFETY: localtime_r fills `tm` from `time`.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&time, &mut tm) };
    [
        (tm.tm_year + 1900) as u32,
        (tm.tm_mon + 1) as u32,
        tm.tm_mday as u32,
    ]
}

fn shutter_speed(micros: f32) -> String {
    if micros >= 1e6 {
        format!("{:.1} s", micros / 1e6)
    } else {
        format!("1/{} s", (1e6 / micros.max(1.0)).round())
    }
}

fn file_size(bytes: u64) -> String {
    if bytes >= 1 << 20 {
        format!("{:.1} MB", bytes as f32 / (1 << 20) as f32)
    } else {
        format!("{} KB", bytes.div_ceil(1 << 10))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinch_step_anchors_focal_point_and_clamps_on_held() {
        let area = (400.0, 800.0);
        let fitted = (400.0, 600.0);
        let start = View {
            scale: 2.0,
            x: 0.0,
            y: 0.0,
        };
        let prev = (250.0, 450.0);
        let next = (270.0, 440.0);
        let stepped = start.pinch_step(prev, next, 0.5, Some(fitted), area);
        assert!((stepped.scale - 3.0).abs() < 1e-4);
        let before = (
            (prev.0 - area.0 / 2.0 - start.x) / start.scale,
            (prev.1 - area.1 / 2.0 - start.y) / start.scale,
        );
        let after = (
            (next.0 - area.0 / 2.0 - stepped.x) / stepped.scale,
            (next.1 - area.1 / 2.0 - stepped.y) / stepped.scale,
        );
        assert!((before.0 - after.0).abs() < 1e-3);
        assert!((before.1 - after.1).abs() < 1e-3);

        // Over-zoom clamps to MAX_ZOOM on held().
        let over = View {
            scale: MAX_ZOOM,
            x: 0.0,
            y: 0.0,
        }
        .pinch_step((200.0, 400.0), (200.0, 400.0), 0.6, Some(fitted), area);
        assert!(over.scale > MAX_ZOOM && over.scale <= MAX_PINCH_SCALE);
        assert_eq!(over.held(fitted, area).scale, MAX_ZOOM);

        // Under-zoom resists above MIN_PINCH_SCALE and snaps to 1.0 on held().
        let under =
            View::default().pinch_step((200.0, 400.0), (200.0, 400.0), -0.4, Some(fitted), area);
        assert!(under.scale < 1.0 && under.scale >= MIN_PINCH_SCALE);
        assert_eq!(under.held(fitted, area).scale, 1.0);
    }

    #[test]
    fn formats_gps_duration_and_camera_name() {
        assert_eq!(format_gps(45.5012, 9.1900), "45.5012° N, 9.1900° E");
        assert_eq!(format_gps(-34.6037, -58.3816), "34.6037° S, 58.3816° W");
        assert_eq!(format_duration(0.0), "00:00");
        assert_eq!(format_duration(65.4), "01:05");
        assert_eq!(format_duration(3661.0), "1:01:01");
        assert_eq!(
            format_camera_name(Some("Denial"), Some("Edge 70")).as_deref(),
            Some("Denial Edge 70")
        );
        assert_eq!(
            format_camera_name(Some("OnePlus"), Some("OnePlus 12R")).as_deref(),
            Some("OnePlus 12R")
        );
        assert_eq!(
            parse_exif_date_time("2026:12:28 17:45:10"),
            Some([2026, 12, 28, 17, 45])
        );
    }
}
