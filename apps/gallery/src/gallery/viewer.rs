//! Full-screen photo and video viewer:
//! - Hero open and close animations flying between the photo's grid tile and
//!   its fitted stage rectangle.
//! - Mobile: touch swipe between items, tap to toggle chrome, double-tap and
//!   two-finger pinch to zoom, free 2D touch-drag pan with fling deceleration.
//! - Desktop: keyboard arrows, hoverable prev/next chevrons, mouse wheel zoom
//!   around cursor, trackpad pinch zoom, mouse drag pan when zoomed, zoom bar
//!   controls and a frosted glass Info panel sliding in as an overlay on the
//!   right without shrinking the image space.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use denial_look::mobile::{GESTURE_INSET, GROUP_HEIGHT, TAB_BAR};
use denial_look::words::{fill, tr};
use denial_look::{
    INSET, Look, MIN_RADIUS, Spring, SpringParams, Tween, decelerate, lerp, motion, palette,
};
use denial_look_gpui::{Icon, color, glass_group, icon, solid};
use gpui::{
    Bounds, ClickEvent, Corners, Context, DispatchPhase, Div, FontWeight, HitboxBehavior,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, PinchEvent, Pixels,
    Point, ScrollEvent, ScrollSource, Task, TouchDragEvent, TouchPhase, Window, canvas, div, img,
    point, prelude::*, px, size,
};

use super::playback::{self, Hole};
use super::parts::{dark_glyph_button, dark_icon_button, dark_smoke};
use super::{Gallery, SIDEBAR_WIDTH, Section, Sheet};
use crate::exif::{day_label, file_size, long_date};
use crate::icons::Glyph;
use crate::library::{DecodeRequest, MediaItem, MediaKind};

const GAP: f32 = 20.0;
pub(super) const BACKDROP: u32 = 0x0A0A0A;
const TURN_FRACTION: f32 = 0.16;
const EDGE_GIVE: f32 = 0.32;
const BOTTOM_BAR: f32 = 56.0;
const DOUBLE_TAP_ZOOM: f32 = 2.5;
const MAX_ZOOM: f32 = 6.0;
const MIN_PINCH_SCALE: f32 = 0.72;
const MAX_PINCH_SCALE: f32 = MAX_ZOOM * 1.25;
const DOUBLE_TAP_WINDOW: Duration = Duration::from_millis(270);
const FLING_SECS: f32 = motion::SLIDE as f32 / 1000.0 / 4.0;
const STILL_THRESHOLD: Duration = Duration::from_millis(60);
const SIDE_INFO_WIDTH: f32 = 310.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum HeroPhase {
    Opening,
    Closing,
}

/// Critically damped spring for hero open/close flights: quick to move,
/// settles cleanly with zero overshoot or hard cutoff.
fn hero_spring() -> SpringParams {
    SpringParams::ratio(640.0, 1.0)
}

/// Shared-element flight between a grid tile and the full-screen stage.
#[derive(Clone, Copy)]
struct HeroAnim {
    phase: HeroPhase,
    /// Tile rectangle in window logical pixels `(x, y, w, h)` when visible on screen.
    tile_rect: Option<(f32, f32, f32, f32)>,
    tile_radius: f32,
    /// Exact photo rectangle on screen at the moment closing started.
    from_rect: Option<(f32, f32, f32, f32)>,
    /// 0.0 at the grid tile, 1.0 at the full-screen stage.
    spring: Spring,
    /// Waiting one frame after landing for the cached browse layer to paint
    /// the tile back before unmounting the viewer.
    finishing: bool,
}

#[derive(Clone, Copy)]
struct ZoomView {
    scale: f32,
    x: f32,
    y: f32,
}

impl Default for ZoomView {
    fn default() -> Self {
        Self {
            scale: 1.0,
            x: 0.0,
            y: 0.0,
        }
    }
}

impl ZoomView {
    fn zoomed(self) -> bool {
        self.scale > 1.02
    }

    fn toward(self, target: Self, t: f32) -> Self {
        Self {
            scale: lerp(self.scale, target.scale, t),
            x: lerp(self.x, target.x, t),
            y: lerp(self.y, target.y, t),
        }
    }

    fn clamped(self, fitted: (f32, f32), area: (f32, f32)) -> Self {
        let scale = self.scale.clamp(1.0, MAX_ZOOM);
        let room = |f: f32, w: f32| ((f * scale - w) / 2.0).max(0.0);
        let (rx, ry) = (room(fitted.0, area.0), room(fitted.1, area.1));
        Self {
            scale,
            x: self.x.clamp(-rx, rx),
            y: self.y.clamp(-ry, ry),
        }
    }

    /// Applies one incremental pinch step with simultaneous two-finger pan
    /// around the finger midpoint and soft rubber-band resistance outside
    /// `[1.0, MAX_ZOOM]`.
    fn pinch_step(
        self,
        prev_at: (f32, f32),
        next_at: (f32, f32),
        delta: f32,
        fitted: Option<(f32, f32)>,
        area: (f32, f32),
    ) -> Self {
        let factor = (1.0 + delta).clamp(0.5, 2.0);
        let raw_scale = self.scale * factor;
        let next_scale = if raw_scale < 1.0 && factor < 1.0 {
            let resist =
                ((self.scale - MIN_PINCH_SCALE) / (1.0 - MIN_PINCH_SCALE)).clamp(0.0, 1.0);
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
            Self {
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
                    Self {
                        scale: next_scale,
                        x: x.clamp(-rx, rx),
                        y: y.clamp(-ry, ry),
                    }
                }
                None => Self {
                    scale: next_scale,
                    x,
                    y,
                },
            }
        }
    }
}

struct PanTrack {
    last: (f32, f32),
    at: Instant,
    velocity: (f32, f32),
}

pub(super) struct ViewerState {
    pub(super) index: usize,
    pub(super) info_open: bool,
    info_tween: Option<Tween>,
    hero: Option<HeroAnim>,
    bare: bool,
    bars_tween: Option<Tween>,
    dragging_swipe: bool,
    swipe_offset: f32,
    swipe_settle: Option<(f32, Tween)>,
    zoom: ZoomView,
    zoom_from: ZoomView,
    zoom_tween: Option<Tween>,
    touch_pan: Option<PanTrack>,
    pinching: Option<(f32, f32)>,
    mouse_pan: Option<(f32, f32)>,
    mouse_dragged: bool,
    /// A video opened from outside plays without a tap.
    pub(super) play_when_open: bool,
    _single_tap: Option<Task<()>>,
}

impl ViewerState {
    fn new(index: usize, hero: Option<HeroAnim>) -> Self {
        Self {
            index,
            info_open: false,
            info_tween: None,
            hero,
            bare: false,
            bars_tween: None,
            dragging_swipe: false,
            swipe_offset: 0.0,
            swipe_settle: None,
            zoom: ZoomView::default(),
            zoom_from: ZoomView::default(),
            zoom_tween: None,
            touch_pan: None,
            pinching: None,
            mouse_pan: None,
            mouse_dragged: false,
            play_when_open: false,
            _single_tap: None,
        }
    }

    pub(super) fn is_closing(&self) -> bool {
        self.hero
            .is_some_and(|hero| hero.phase == HeroPhase::Closing)
    }

    /// Whether it is on its way between a tile and the whole window.
    pub(super) fn flying(&self, _now: Instant) -> bool {
        self.hero.is_some()
    }

    /// Whether a finger or the mouse holds the page.
    pub(super) fn held(&self) -> bool {
        self.dragging_swipe
            || self.touch_pan.is_some()
            || self.pinching.is_some()
            || self.mouse_pan.is_some()
    }

    pub(super) fn reset_zoom(&mut self) {
        self.zoom = ZoomView::default();
        self.zoom_from = ZoomView::default();
        self.zoom_tween = None;
        self.touch_pan = None;
        self.pinching = None;
        self.mouse_pan = None;
    }

    pub(super) fn animating(&self, now: Instant) -> bool {
        self.hero.is_some_and(|h| !h.spring.at_rest() || h.finishing)
            || self.info_tween.is_some_and(|t| t.running(now))
            || self.bars_tween.is_some_and(|t| t.running(now))
            || self.swipe_settle.is_some_and(|(_, t)| t.running(now))
            || self.zoom_tween.is_some_and(|t| t.running(now))
    }

    fn info_progress(&self, now: Instant) -> f32 {
        match self.info_tween {
            Some(tween) => {
                let t = decelerate(tween.progress(now));
                if self.info_open { t } else { 1.0 - t }
            }
            None => {
                if self.info_open {
                    1.0
                } else {
                    0.0
                }
            }
        }
    }

    fn zoom_at(&self, now: Instant) -> ZoomView {
        match self.zoom_tween {
            Some(tween) => self.zoom_from.toward(self.zoom, decelerate(tween.progress(now))),
            None => self.zoom,
        }
    }

    fn animate_zoom(&mut self, to: ZoomView, look: &Look) {
        self.zoom_from = self.zoom_at(Instant::now());
        self.zoom = to;
        self.zoom_tween = Some(look.tween(motion::SLIDE));
    }

    fn current_swipe_offset(&self, now: Instant) -> f32 {
        if self.dragging_swipe {
            return self.swipe_offset;
        }
        self.swipe_settle
            .map_or(0.0, |(from, tween)| from * (1.0 - decelerate(tween.progress(now))))
    }

    fn bars_opacity(&self, now: Instant) -> f32 {
        let t = self.bars_tween.map_or(1.0, |tween| tween.progress(now));
        if self.bare { 1.0 - t } else { t }
    }
}

impl Gallery {
    /// How far the bars over a photo, in the viewer and the editor, sit from
    /// the window's top and bottom.
    pub(super) fn bar_insets(&self) -> (f32, f32) {
        let bottom = if self.wide {
            self.gesture_zone.max(16.0)
        } else {
            GESTURE_INSET
        };
        (self.status_top + INSET, bottom)
    }

    fn visible_tile_rect(&self, path: &Path, window: &Window) -> Option<(f32, f32, f32, f32)> {
        let (bounds_gen, bounds) = self.tile_bounds.borrow().get(path).copied()?;
        if bounds_gen != self.tile_bounds_gen {
            return None;
        }
        let vp = window.viewport_size();
        let vp_w = f32::from(vp.width);
        let vp_h = f32::from(vp.height);
        let x = f32::from(bounds.origin.x);
        let y = f32::from(bounds.origin.y);
        let w = f32::from(bounds.size.width);
        let h = f32::from(bounds.size.height);
        let min_x = if self.wide { SIDEBAR_WIDTH - 4.0 } else { -w };
        let mut top_cover = self.status_top + INSET + GROUP_HEIGHT;
        if !self.wide && self.query.is_empty() && !matches!(self.section, Section::Album(_)) {
            top_cover = (top_cover - self.scroll_away.away()).max(0.0);
        }
        let bottom_cover = if !self.wide && !matches!(self.section, Section::Album(_)) {
            vp_h - (TAB_BAR + GESTURE_INSET)
        } else {
            vp_h
        };
        if w > 8.0
            && h > 8.0
            && y + h > top_cover
            && y < bottom_cover
            && x + w > min_x
            && x < vp_w
        {
            Some((x, y, w, h))
        } else {
            None
        }
    }

    /// Grid tile path currently flying in a hero open/close transition so the
    /// slot beneath waits empty instead of showing a duplicate thumbnail.
    pub(super) fn hero_hidden_tile(&self) -> Option<&Path> {
        let viewer = self.viewer.as_ref()?;
        let hero = viewer.hero?;
        if hero.tile_rect.is_none() || hero.finishing {
            return None;
        }
        self.viewer_current_item().map(|item| item.path.as_path())
    }

    /// Advances the active hero spring once per frame. Returns true when the
    /// cached browse layer needs to redraw (restoring a landed or hidden tile).
    pub(super) fn advance_viewer_hero(
        &mut self,
        now: Instant,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> bool {
        let Some(viewer) = &mut self.viewer else {
            return false;
        };
        let Some(hero) = &mut viewer.hero else {
            return false;
        };
        if hero.finishing {
            self.finish_close_viewer(window);
            return false;
        }
        hero.spring.advance(now);
        if !hero.spring.at_rest() {
            return false;
        }
        match hero.phase {
            HeroPhase::Opening => {
                let had_tile = hero.tile_rect.is_some();
                viewer.hero = None;
                had_tile
            }
            HeroPhase::Closing => {
                if hero.tile_rect.is_some() && !self.look.reduced_motion() {
                    hero.finishing = true;
                    true
                } else {
                    self.finish_close_viewer(window);
                    true
                }
            }
        }
    }

    fn tile_corner_radius(&self) -> f32 {
        if self.wide { 8.0 } else { MIN_RADIUS + 1.0 }
    }

    pub(super) fn open_viewer(
        &mut self,
        vis_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if vis_index >= self.visible.len() {
            return;
        }
        let tile_rect = self
            .visible
            .get(vis_index)
            .and_then(|&idx| self.items.get(idx))
            .and_then(|item| self.visible_tile_rect(&item.path, window));
        let mut spring = self.look.spring(hero_spring(), 0.0);
        spring.set_target(1.0, Instant::now());
        let hero = (!spring.at_rest()).then_some(HeroAnim {
            phase: HeroPhase::Opening,
            tile_rect,
            tile_radius: self.tile_corner_radius(),
            from_rect: None,
            spring,
            finishing: false,
        });
        let hides_tile = hero.is_some_and(|h| h.tile_rect.is_some());
        self.viewer = Some(ViewerState::new(vis_index, hero));
        self.sheet.dismiss_now();
        window.focus(&self.focus_handle, cx);
        self.sync_viewer_images(window);
        if let Some(path) = self.viewer_current_path() {
            self.load_details(path, cx);
        }
        if hides_tile {
            self.notify_browse(cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Pressing Back a second time while closing finishes immediately.
        if self.viewer.as_ref().is_some_and(ViewerState::is_closing) {
            self.finish_close_viewer(window);
            self.notify_browse(cx);
            return;
        }
        self.stop_playback(cx);
        let now = Instant::now();
        let area = self.stage_area(window);
        let current_path = self.viewer_current_path();
        let tile_rect = current_path
            .as_deref()
            .and_then(|p| self.visible_tile_rect(p, window));
        let from_rect = self.displayed_photo_rect(area, now);
        let tile_radius = self.tile_corner_radius();

        self.sheet.close(&self.look);
        let mut hides_tile = false;
        if let Some(viewer) = &mut self.viewer {
            if viewer.info_open {
                viewer.info_open = false;
                viewer.info_tween = Some(self.look.tween(motion::OUT));
            }
            viewer._single_tap = None;
            viewer.touch_pan = None;
            viewer.pinching = None;
            viewer.mouse_pan = None;
            viewer.dragging_swipe = false;

            let reversing = viewer
                .hero
                .filter(|h| h.phase == HeroPhase::Opening && h.tile_rect == tile_rect);
            let mut spring = match reversing {
                Some(mut opening) => {
                    opening.spring.advance(now);
                    opening.spring
                }
                None => self.look.spring(hero_spring(), 1.0),
            };
            spring.set_target(0.0, now);
            if spring.at_rest() {
                self.finish_close_viewer(window);
                self.notify_browse(cx);
                return;
            }
            hides_tile = tile_rect.is_some();
            viewer.hero = Some(HeroAnim {
                phase: HeroPhase::Closing,
                tile_rect,
                tile_radius,
                from_rect: if reversing.is_some() { None } else { from_rect },
                spring,
                finishing: false,
            });
        }
        if hides_tile {
            self.notify_browse(cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn finish_close_viewer(&mut self, window: &mut Window) {
        self.viewer = None;
        self.sheet.dismiss_now();
        self.sync_viewer_images(window);
    }

    pub(super) fn viewer_current_item(&self) -> Option<&MediaItem> {
        let viewer = self.viewer.as_ref()?;
        let &item_idx = self.visible.get(viewer.index)?;
        self.items.get(item_idx)
    }

    pub(super) fn viewer_current_path(&self) -> Option<PathBuf> {
        self.viewer_current_item().map(|item| item.path.clone())
    }

    pub(super) fn wanted_screens(&self) -> Vec<PathBuf> {
        let Some(viewer) = &self.viewer else {
            return Vec::new();
        };
        let index = viewer.index;
        (index.saturating_sub(1)..=index + 1)
            .filter_map(|at| self.visible.get(at))
            .filter_map(|&idx| self.items.get(idx))
            .map(|item| item.path.clone())
            .collect()
    }

    pub(super) fn wanted_full(&self) -> Option<PathBuf> {
        let viewer = self.viewer.as_ref()?;
        if !viewer.zoom.zoomed() || viewer.is_closing() {
            return None;
        }
        let item = self.viewer_current_item()?;
        (item.kind == MediaKind::Photo).then(|| item.path.clone())
    }

    pub(super) fn sync_viewer_images(&mut self, window: &mut Window) {
        let mut wanted = self.wanted_screens();
        let gone: Vec<PathBuf> = self
            .screens
            .keys()
            .filter(|p| !wanted.contains(p))
            .cloned()
            .collect();
        for path in gone {
            if let Some(image) = self.screens.remove(&path) {
                let _ = window.drop_image(image);
            }
            self.asked_screens.remove(&path);
        }
        if let Some(current) = self.viewer_current_path() {
            wanted.sort_by_key(|p| p != &current);
        }
        // Push neighbors first, current last (decoder uses LIFO for Screen so current decodes first).
        for path in wanted.into_iter().rev() {
            if self.asked_screens.insert(path.clone()) {
                let _ = self.decoder.try_send(DecodeRequest::Screen(path));
            }
        }
        self.sync_full_image(window);
    }

    fn sync_full_image(&mut self, window: &mut Window) {
        let wanted = self.wanted_full();
        if self.full.as_ref().map(|(p, _)| p) != wanted.as_ref()
            && let Some((_, image)) = self.full.take()
        {
            let _ = window.drop_image(image);
        }
        if let Some(path) = wanted {
            if self.full.is_none() && self.asked_full.as_ref() != Some(&path) {
                self.asked_full = Some(path.clone());
                let _ = self.decoder.try_send(DecodeRequest::Full(path));
            }
        } else {
            self.asked_full = None;
        }
    }

    pub(super) fn viewer_step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let width = self.stage_area(window).0 + GAP;
        let now = Instant::now();
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        if viewer.is_closing() {
            return;
        }
        let Some(next) = viewer.index.checked_add_signed(delta) else {
            return;
        };
        if next >= self.visible.len() {
            return;
        }
        let prev_offset = viewer.current_swipe_offset(now);
        viewer.index = next;
        let cleared_hero = viewer.hero.take().is_some();
        viewer.reset_zoom();
        viewer.dragging_swipe = false;
        let start = (prev_offset + delta.signum() as f32 * width).clamp(-width, width);
        viewer.swipe_offset = start;
        viewer.swipe_settle = Some((start, self.look.tween(motion::SLIDE)));
        self.sync_viewer_images(window);
        if let Some(path) = self.viewer_current_path() {
            self.load_details(path, cx);
        }
        if cleared_hero {
            self.notify_browse(cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn toggle_viewer_info(&mut self, cx: &mut Context<Self>) {
        if self.viewer.as_ref().is_none_or(ViewerState::is_closing) {
            return;
        }
        let Some(path) = self.viewer_current_path() else {
            return;
        };
        self.load_details(path.clone(), cx);
        if self.wide {
            if let Some(viewer) = &mut self.viewer {
                viewer.info_open = !viewer.info_open;
                viewer.info_tween = Some(self.look.tween(motion::SLIDE));
                cx.notify();
            }
        } else {
            if matches!(self.sheet.active(), Some(Sheet::Info(_))) {
                self.close_sheet(cx);
            } else {
                self.open_sheet(Sheet::Info(path), cx);
            }
        }
    }

    pub(super) fn close_viewer_info(&mut self, cx: &mut Context<Self>) {
        if let Some(viewer) = &mut self.viewer
            && viewer.info_open
        {
            viewer.info_open = false;
            viewer.info_tween = Some(self.look.tween(motion::SLIDE));
            cx.notify();
        }
    }

    /// Full viewport stage: the right Info panel is an overlay and never
    /// reduces the space available to the photo.
    fn stage_area(&self, window: &Window) -> (f32, f32) {
        let vp = window.viewport_size();
        (
            f32::from(vp.width).max(200.0),
            f32::from(vp.height).max(200.0),
        )
    }

    fn fitted_current(&self, area: (f32, f32)) -> Option<(f32, f32)> {
        let item = self.viewer_current_item()?;
        let path = &item.path;
        let playing = self.playback.as_ref().filter(|playback| &playback.path == path);
        let (w, h) = if let Some(size) = playing.and_then(|playback| playback.size) {
            size
        } else if let Some(image) = self.screens.get(path) {
            let size = image.size(0);
            (size.width.0.max(1) as f32, size.height.0.max(1) as f32)
        } else if item.width > 0 && item.height > 0 {
            (item.width as f32, item.height as f32)
        } else if let Some((dw, dh)) = self
            .details_cache
            .get(path)
            .and_then(|d| d.width.zip(d.height))
        {
            (dw.max(1) as f32, dh.max(1) as f32)
        } else if let Some(thumb) = self.thumbnails.get(path) {
            let size = thumb.size(0);
            (size.width.0.max(1) as f32, size.height.0.max(1) as f32)
        } else {
            return None;
        };
        let fit = (area.0 / w).min(area.1 / h);
        Some((w * fit, h * fit))
    }

    /// How many pages from the current one `path` is, if it is beside it.
    fn page_of(&self, path: &Path) -> Option<isize> {
        let index = self.viewer.as_ref()?.index;
        [0, -1, 1].into_iter().find(|&step| {
            index
                .checked_add_signed(step)
                .and_then(|at| self.visible.get(at))
                .and_then(|&item| self.items.get(item))
                .is_some_and(|item| item.path == path)
        })
    }

    /// Whether the viewer shows `path`: its page, or a neighbor's that is
    /// still sliding out.
    pub(super) fn has_page(&self, path: &Path) -> bool {
        let Some(viewer) = &self.viewer else {
            return false;
        };
        match self.page_of(path) {
            Some(0) => true,
            Some(_) => viewer.held() || viewer.current_swipe_offset(Instant::now()).abs() > 0.5,
            None => false,
        }
    }

    /// Where the playing video's page puts it.
    pub(super) fn playback_rect(
        &self,
        now: Instant,
        window: &Window,
    ) -> Option<(f32, f32, f32, f32)> {
        let playback = self.playback.as_ref()?;
        let viewer = self.viewer.as_ref()?;
        if viewer.flying(now) {
            return None;
        }
        let area = self.stage_area(window);
        let step = self.page_of(&playback.path)?;
        if step == 0 {
            return self.displayed_photo_rect(area, now);
        }
        let (w, h) = playback.size?;
        let fit = (area.0 / w).min(area.1 / h);
        let (w, h) = (w * fit, h * fit);
        let offset = viewer.current_swipe_offset(now) + step as f32 * (area.0 + GAP);
        Some((offset + (area.0 - w) / 2.0, (area.1 - h) / 2.0, w, h))
    }

    pub(super) fn info_shown(&self) -> bool {
        self.viewer.as_ref().is_some_and(|viewer| viewer.info_open)
    }

    pub(super) fn bars_shown(&self) -> bool {
        self.viewer.as_ref().is_some_and(|viewer| !viewer.bare)
    }

    pub(super) fn show_bars(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.bars_shown() != shown {
            self.toggle_viewer_bars(cx);
        }
    }

    /// Current screen-space `(x, y, w, h)` of the displayed photo, accounting
    /// for zoom, pan and any active opening hero flight.
    fn displayed_photo_rect(&self, area: (f32, f32), now: Instant) -> Option<(f32, f32, f32, f32)> {
        let viewer = self.viewer.as_ref()?;
        let (fw, fh) = self.fitted_current(area)?;
        let target = ((area.0 - fw) / 2.0, (area.1 - fh) / 2.0, fw, fh);
        if let Some(hero) = viewer.hero
            && hero.phase == HeroPhase::Opening
            && let Some((sx, sy, sw, sh)) = hero.tile_rect
        {
            let t = hero.spring.value().clamp(0.0, 1.0);
            return Some((
                lerp(sx, target.0, t),
                lerp(sy, target.1, t),
                lerp(sw, target.2, t),
                lerp(sh, target.3, t),
            ));
        }
        let z = viewer.zoom_at(now);
        let sw = fw * z.scale;
        let sh = fh * z.scale;
        let offset = viewer.current_swipe_offset(now);
        Some((
            (area.0 - sw) / 2.0 + z.x + offset,
            (area.1 - sh) / 2.0 + z.y,
            sw,
            sh,
        ))
    }

    pub(super) fn viewer_zoom_step(
        &mut self,
        factor: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.viewer.as_ref().is_none_or(ViewerState::is_closing) {
            return;
        }
        let area = self.stage_area(window);
        let Some(fitted) = self.fitted_current(area) else {
            return;
        };
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        let cur = viewer.zoom_at(Instant::now());
        let next_scale = (cur.scale * factor).clamp(1.0, MAX_ZOOM);
        let grow = next_scale / cur.scale;
        let to = if next_scale <= 1.02 {
            ZoomView::default()
        } else {
            ZoomView {
                scale: next_scale,
                x: cur.x * grow,
                y: cur.y * grow,
            }
            .clamped(fitted, area)
        };
        viewer.animate_zoom(to, &self.look);
        self.sync_full_image(window);
        cx.notify();
    }

    pub(super) fn viewer_zoom_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(viewer) = &mut self.viewer
            && !viewer.is_closing()
        {
            viewer.animate_zoom(ZoomView::default(), &self.look);
        }
        self.sync_full_image(window);
        cx.notify();
    }

    fn zoom_around(
        &mut self,
        target_scale: f32,
        at: Point<Pixels>,
        animate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.viewer.as_ref().is_none_or(ViewerState::is_closing) {
            return;
        }
        let area = self.stage_area(window);
        let Some(fitted) = self.fitted_current(area) else {
            return;
        };
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        let cur = viewer.zoom_at(Instant::now());
        let next_scale = target_scale.clamp(1.0, MAX_ZOOM);
        let to = if next_scale <= 1.02 {
            ZoomView::default()
        } else {
            let (px_x, px_y) = (f32::from(at.x) - area.0 / 2.0, f32::from(at.y) - area.1 / 2.0);
            let grow = next_scale / cur.scale;
            ZoomView {
                scale: next_scale,
                x: px_x - (px_x - cur.x) * grow,
                y: px_y - (px_y - cur.y) * grow,
            }
            .clamped(fitted, area)
        };
        if animate {
            viewer.animate_zoom(to, &self.look);
        } else {
            viewer.zoom = to;
            viewer.zoom_tween = None;
        }
        self.sync_full_image(window);
        cx.notify();
    }

    fn on_viewer_click(&mut self, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.sheet.is_open() || self.viewer.as_ref().is_none_or(ViewerState::is_closing) {
            return;
        }
        if let Some(viewer) = &mut self.viewer
            && std::mem::take(&mut viewer.mouse_dragged)
        {
            return;
        }
        if event.click_count().is_multiple_of(2) {
            if let Some(viewer) = &mut self.viewer {
                viewer._single_tap = None;
            }
            let currently_zoomed = self
                .viewer
                .as_ref()
                .is_some_and(|v| v.zoom_at(Instant::now()).zoomed());
            let target = if currently_zoomed {
                1.0
            } else {
                DOUBLE_TAP_ZOOM
            };
            self.zoom_around(target, event.position(), true, window, cx);
            return;
        }
        if let Some(viewer) = &mut self.viewer {
            viewer._single_tap = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DOUBLE_TAP_WINDOW).await;
                let _ = this.update(cx, |view, cx| {
                    view.toggle_viewer_bars(cx);
                    view.hide_bars_later(cx);
                });
            }));
        }
    }

    fn toggle_viewer_bars(&mut self, cx: &mut Context<Self>) {
        if let Some(viewer) = &mut self.viewer
            && !viewer.is_closing()
        {
            viewer.bare = !viewer.bare;
            viewer.bars_tween = Some(self.look.tween(motion::GROUP_FADE));
            cx.notify();
        }
    }

    fn on_viewer_pinch(&mut self, event: &PinchEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.sheet.is_open() || self.viewer.as_ref().is_none_or(ViewerState::is_closing) {
            return;
        }
        let area = self.stage_area(window);
        let fitted = self.fitted_current(area);
        let now = Instant::now();
        let at = (f32::from(event.position.x), f32::from(event.position.y));
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        match event.phase {
            TouchPhase::Started => {
                viewer.zoom = viewer.zoom_at(now);
                viewer.zoom_tween = None;
                viewer._single_tap = None;
                viewer.touch_pan = None;
                viewer.mouse_pan = None;
                viewer.dragging_swipe = false;
                viewer.pinching = Some(at);
            }
            TouchPhase::Moved => {
                let prev = viewer.pinching.unwrap_or(at);
                viewer.pinching = Some(at);
                let cur = viewer.zoom_at(now);
                viewer.zoom = cur.pinch_step(prev, at, event.delta, fitted, area);
                viewer.zoom_tween = None;
                self.sync_full_image(window);
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if viewer.pinching.take().is_none() {
                    return;
                }
                let target = if viewer.zoom.scale <= 1.02 {
                    ZoomView::default()
                } else if let Some(f) = fitted {
                    viewer.zoom.clamped(f, area)
                } else {
                    viewer.zoom
                };
                let needs_settle = (target.scale - viewer.zoom.scale).abs() > 0.002
                    || (target.x - viewer.zoom.x).abs() > 0.5
                    || (target.y - viewer.zoom.y).abs() > 0.5;
                if needs_settle {
                    viewer.animate_zoom(target, &self.look);
                } else {
                    viewer.zoom = target;
                    viewer.zoom_tween = None;
                }
                self.sync_full_image(window);
            }
        }
        cx.notify();
    }

    fn on_viewer_scroll(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sheet.is_open() || self.viewer.as_ref().is_none_or(ViewerState::is_closing) {
            return;
        }
        // Desktop pointer wheel (or Ctrl+scroll) zooms cleanly around cursor.
        if event.source == ScrollSource::Pointer
            && (!event.delta.precise() || event.modifiers.control)
        {
            let dy = f32::from(event.delta.pixel_delta(px(36.)).y);
            if dy.abs() > 0.01 {
                let cur = self
                    .viewer
                    .as_ref()
                    .map_or(1.0, |v| v.zoom_at(Instant::now()).scale);
                let factor = (1.0 + dy * 0.0045).clamp(0.75, 1.35);
                self.zoom_around(cur * factor, event.position, false, window, cx);
            }
            return;
        }

        // Trackpad precise two-finger scroll while zoomed pans the photo.
        if event.source == ScrollSource::Pointer
            && event.delta.precise()
            && self.viewer.as_ref().is_some_and(|v| v.zoom.zoomed())
        {
            let area = self.stage_area(window);
            let fitted = self.fitted_current(area);
            let delta = event.delta.pixel_delta(px(20.));
            if let Some(viewer) = &mut self.viewer {
                let moved = ZoomView {
                    x: viewer.zoom.x + f32::from(delta.x),
                    y: viewer.zoom.y + f32::from(delta.y),
                    ..viewer.zoom
                };
                viewer.zoom = match fitted {
                    Some(f) => moved.clamped(f, area),
                    None => moved,
                };
                viewer.zoom_tween = None;
                cx.notify();
            }
            return;
        }

        // Touch swipe (or trackpad horizontal swipe at 1x) navigates prev/next.
        if self
            .viewer
            .as_ref()
            .is_some_and(|v| v.zoom.zoomed() || v.pinching.is_some())
        {
            return;
        }
        let width = self.stage_area(window).0 + GAP;
        let total = self.visible.len();
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        match event.touch_phase {
            TouchPhase::Started => {
                viewer.swipe_offset = viewer.current_swipe_offset(Instant::now());
                viewer.dragging_swipe = true;
                viewer.swipe_settle = None;
            }
            TouchPhase::Moved if viewer.dragging_swipe => {
                let dx = f32::from(event.delta.pixel_delta(px(20.)).x);
                let last = total.saturating_sub(1);
                let past_edge = (viewer.swipe_offset + dx > 0.0 && viewer.index == 0)
                    || (viewer.swipe_offset + dx < 0.0 && viewer.index == last);
                let step = if past_edge { dx * EDGE_GIVE } else { dx };
                viewer.swipe_offset = (viewer.swipe_offset + step).clamp(-width, width);
            }
            TouchPhase::Moved => return,
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if !viewer.dragging_swipe {
                    return;
                }
                viewer.dragging_swipe = false;
                let commit = event.touch_phase == TouchPhase::Ended;
                if commit
                    && viewer.swipe_offset < -width * TURN_FRACTION
                    && viewer.index + 1 < total
                {
                    viewer.index += 1;
                    viewer.swipe_offset += width;
                    viewer.hero = None;
                    viewer.reset_zoom();
                } else if commit
                    && viewer.swipe_offset > width * TURN_FRACTION
                    && viewer.index > 0
                {
                    viewer.index -= 1;
                    viewer.swipe_offset -= width;
                    viewer.hero = None;
                    viewer.reset_zoom();
                }
                viewer.swipe_settle = Some((viewer.swipe_offset, self.look.tween(motion::SLIDE)));
                self.sync_viewer_images(window);
                if let Some(path) = self.viewer_current_path() {
                    self.load_details(path, cx);
                }
            }
        }
        cx.notify();
    }

    fn on_viewer_touch_drag(
        &mut self,
        event: &TouchDragEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.sheet.is_open() || self.viewer.as_ref().is_none_or(ViewerState::is_closing) {
            return false;
        }
        let area = self.stage_area(window);
        let fitted = self.fitted_current(area);
        let now = Instant::now();
        let at = (f32::from(event.position.x), f32::from(event.position.y));
        let Some(viewer) = &mut self.viewer else {
            return false;
        };
        match event.phase {
            TouchPhase::Started => {
                if !viewer.zoom.zoomed() {
                    return false;
                }
                viewer.zoom = viewer.zoom_at(now);
                viewer.zoom_tween = None;
                viewer.touch_pan = Some(PanTrack {
                    last: at,
                    at: now,
                    velocity: (0.0, 0.0),
                });
            }
            TouchPhase::Moved => {
                let Some(pan) = &mut viewer.touch_pan else {
                    return false;
                };
                let (dx, dy) = (at.0 - pan.last.0, at.1 - pan.last.1);
                let dt = (now - pan.at).as_secs_f32().max(0.001);
                pan.velocity = (
                    lerp(pan.velocity.0, dx / dt, 0.7),
                    lerp(pan.velocity.1, dy / dt, 0.7),
                );
                pan.last = at;
                pan.at = now;
                let moved = ZoomView {
                    x: viewer.zoom.x + dx,
                    y: viewer.zoom.y + dy,
                    ..viewer.zoom
                };
                viewer.zoom = match fitted {
                    Some(f) => moved.clamped(f, area),
                    None => moved,
                };
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let Some(pan) = viewer.touch_pan.take() else {
                    return false;
                };
                if event.phase == TouchPhase::Ended {
                    let vel = if now - pan.at > STILL_THRESHOLD {
                        (0.0, 0.0)
                    } else {
                        pan.velocity
                    };
                    if let Some(f) = fitted {
                        let flung = ZoomView {
                            x: viewer.zoom.x + vel.0 * FLING_SECS,
                            y: viewer.zoom.y + vel.1 * FLING_SECS,
                            ..viewer.zoom
                        }
                        .clamped(f, area);
                        viewer.animate_zoom(flung, &self.look);
                    }
                }
            }
        }
        cx.notify();
        true
    }

    fn on_viewer_mouse_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if event.button != MouseButton::Left
            || self.sheet.is_open()
            || self.viewer.as_ref().is_none_or(ViewerState::is_closing)
        {
            return;
        }
        if let Some(viewer) = &mut self.viewer
            && viewer.zoom.zoomed()
        {
            viewer.zoom = viewer.zoom_at(Instant::now());
            viewer.zoom_tween = None;
            viewer.mouse_pan = Some((f32::from(event.position.x), f32::from(event.position.y)));
            viewer.mouse_dragged = false;
            cx.notify();
        }
    }

    fn on_viewer_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.viewer.as_ref().is_none_or(|v| v.mouse_pan.is_none()) {
            return;
        }
        let area = self.stage_area(window);
        let fitted = self.fitted_current(area);
        let at = (f32::from(event.position.x), f32::from(event.position.y));
        if let Some(viewer) = &mut self.viewer
            && let Some(last) = viewer.mouse_pan
        {
            let dx = at.0 - last.0;
            let dy = at.1 - last.1;
            if dx.abs() > 2.0 || dy.abs() > 2.0 {
                viewer.mouse_dragged = true;
            }
            viewer.mouse_pan = Some(at);
            let moved = ZoomView {
                x: viewer.zoom.x + dx,
                y: viewer.zoom.y + dy,
                ..viewer.zoom
            };
            viewer.zoom = match fitted {
                Some(f) => moved.clamped(f, area),
                None => moved,
            };
            cx.notify();
        }
    }

    fn on_viewer_mouse_up(&mut self, cx: &mut Context<Self>) {
        if let Some(viewer) = &mut self.viewer
            && viewer.mouse_pan.take().is_some()
        {
            cx.notify();
        }
    }

    pub(super) fn render_viewer(
        &self,
        hole: Option<Hole>,
        window: &Window,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(viewer) = &self.viewer else {
            return div();
        };
        let look = &self.look;
        let area = self.stage_area(window);
        let width = area.0;
        let offset = viewer.current_swipe_offset(now);
        let zview = viewer.zoom_at(now);
        let fitted = self.fitted_current(area);

        // Compute active hero flight parameters if opening or closing.
        let active_hero = viewer.hero;
        let (backdrop_alpha, hero_bars_alpha) = match active_hero {
            Some(hero) => {
                let t = hero.spring.value().clamp(0.0, 1.0);
                match hero.phase {
                    HeroPhase::Opening => (t, ((t - 0.35) / 0.65).clamp(0.0, 1.0)),
                    HeroPhase::Closing => (t, ((t - 0.55) / 0.45).clamp(0.0, 1.0)),
                }
            }
            None => (1.0, 1.0),
        };

        let stage_content = if let Some(hero) = active_hero {
            let t = hero.spring.value().clamp(0.0, 1.0);
            let current_item = self.viewer_current_item();
            let image = current_item.and_then(|item| {
                self.full
                    .as_ref()
                    .filter(|(p, _)| p == &item.path)
                    .map(|(_, img)| img.clone())
                    .or_else(|| self.screens.get(&item.path).cloned())
                    .or_else(|| self.thumbnails.get(&item.path).cloned())
            });
            let (fw, fh) = fitted.unwrap_or((area.0 * 0.8, area.1 * 0.8));
            let fitted_rect = ((area.0 - fw) / 2.0, (area.1 - fh) / 2.0, fw, fh);
            let stage_rect = hero.from_rect.unwrap_or(fitted_rect);

            let (rect, radius, item_opacity) = match hero.tile_rect {
                Some((tx, ty, tw, th)) => (
                    (
                        lerp(tx, stage_rect.0, t),
                        lerp(ty, stage_rect.1, t),
                        lerp(tw, stage_rect.2, t),
                        lerp(th, stage_rect.3, t),
                    ),
                    lerp(hero.tile_radius, 0.0, t),
                    1.0,
                ),
                None => {
                    let min_scale = if hero.phase == HeroPhase::Opening {
                        0.90
                    } else {
                        0.88
                    };
                    let scale = lerp(min_scale, 1.0, t);
                    let (w, h) = (stage_rect.2 * scale, stage_rect.3 * scale);
                    let cx_mid = stage_rect.0 + stage_rect.2 / 2.0;
                    let cy_mid = stage_rect.1 + stage_rect.3 / 2.0;
                    ((cx_mid - w / 2.0, cy_mid - h / 2.0, w, h), 0.0, t)
                }
            };

            let bounds = Bounds::new(
                point(px(rect.0), px(rect.1)),
                size(px(rect.2.max(1.0)), px(rect.3.max(1.0))),
            );
            let corners = Corners::all(px(radius.max(0.0)));

            div()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .opacity(item_opacity)
                .children(image.map(|image| {
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            let image_bounds = ObjectFit::Cover.get_bounds(bounds, image.size(0));
                            let _ = window.paint_image(
                                bounds,
                                image_bounds,
                                corners,
                                image,
                                0,
                                false,
                            );
                        },
                    )
                    .size_full()
                }))
                .into_any_element()
        } else {
            let pages = (-1isize..=1).filter_map(|step| {
                let at = viewer.index.checked_add_signed(step)?;
                let &item_idx = self.visible.get(at)?;
                let item = self.items.get(item_idx)?;
                let page = div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(offset + step as f32 * (width + GAP)))
                    .w(px(width));

                if hole.is_some()
                    && self
                        .playback
                        .as_ref()
                        .is_some_and(|playback| playback.path == item.path)
                {
                    // The video itself is there, under the window.
                    return Some(page);
                }

                let screen = self.screens.get(&item.path).cloned();
                let fallback = self.thumbnails.get(&item.path).cloned();
                Some(match (step, fitted) {
                    (0, Some((fw, fh))) => {
                        let image = self
                            .full
                            .as_ref()
                            .filter(|(p, _)| p == &item.path)
                            .map(|(_, img)| img.clone())
                            .or(screen)
                            .or(fallback);
                        let (sw, sh) = (fw * zview.scale, fh * zview.scale);
                        page.children(image.map(|image| {
                            img(image)
                                .absolute()
                                .left(px((width - sw) / 2.0 + zview.x))
                                .top(px((area.1 - sh) / 2.0 + zview.y))
                                .w(px(sw))
                                .h(px(sh))
                                .aspect_ratio(sw / sh.max(1.0))
                                .object_fit(ObjectFit::Cover)
                        }))
                    }
                    _ => page.children(screen.or(fallback).map(|image| {
                        img(image)
                            .w(px(width))
                            .h(px(area.1))
                            .aspect_ratio(width / area.1.max(1.0))
                            .object_fit(ObjectFit::Contain)
                    })),
                })
            });

            let this_touch = cx.entity().downgrade();
            let this_pinch = cx.entity().downgrade();
            let this_mouse_down = cx.entity().downgrade();
            let this_mouse_move = cx.entity().downgrade();
            let this_mouse_up = cx.entity().downgrade();
            let drag_surface = canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |_, hitbox, window, _| {
                    let hb = hitbox.clone();
                    window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble
                            || (event.phase == TouchPhase::Started && !hb.is_hovered(window))
                        {
                            return;
                        }
                        let claimed = this_touch
                            .update(cx, |view, cx| view.on_viewer_touch_drag(event, window, cx))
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
                        let _ =
                            this_pinch.update(cx, |view, cx| view.on_viewer_pinch(event, window, cx));
                    });
                    let hb2 = hitbox.clone();
                    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble && hb2.is_hovered(window) {
                            let _ = this_mouse_down
                                .update(cx, |v, cx| v.on_viewer_mouse_down(event, cx));
                        }
                    });
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble {
                            let _ = this_mouse_move
                                .update(cx, |v, cx| v.on_viewer_mouse_move(event, window, cx));
                        }
                    });
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble {
                            let _ = this_mouse_up.update(cx, |v, cx| v.on_viewer_mouse_up(cx));
                        }
                    });
                },
            )
            .absolute()
            .size_full();

            div()
                .id("viewer-stage")
                .absolute()
                .inset_0()
                .overflow_hidden()
                .children(pages)
                .child(drag_surface)
                .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                    this.on_viewer_scroll(event, window, cx);
                }))
                .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                    this.on_viewer_click(event, window, cx);
                }))
                .into_any_element()
        };

        let opacity = viewer.bars_opacity(now) * hero_bars_alpha;
        let info_p = if self.wide {
            viewer.info_progress(now)
        } else {
            0.0
        };
        let has_prev = viewer.index > 0;
        let has_next = viewer.index + 1 < self.visible.len();
        let current_item = self.viewer_current_item();
        let is_photo = current_item.is_some_and(|i| i.kind == MediaKind::Photo);
        let may_be_wallpaper = current_item.is_some_and(|i| self.may_be_wallpaper(&i.path));
        let is_fav = current_item.is_some_and(|i| i.favorite);
        let current_path = current_item.map(|i| i.path.clone());
        let (top_y, bottom_y) = self.bar_insets();

        let bars = (opacity > 0.01).then(|| {
            let fg = palette::DARK.foreground;
            let sec = palette::DARK.secondary;
            let (title, subtitle) = match current_item {
                Some(item) => {
                    let date = day_label(item.taken);
                    let place = fill(
                        "{index} of {count}",
                        &[
                            ("index", &(viewer.index + 1).to_string()),
                            ("count", &self.visible.len().to_string()),
                        ],
                    );
                    let time = format!("{:02}:{:02}", item.taken[3], item.taken[4]);
                    (
                        if self.wide {
                            item.name.to_string()
                        } else {
                            date
                        },
                        if self.wide {
                            format!("{} · {place}", long_date(item.taken))
                        } else {
                            format!("{time} · {place}")
                        },
                    )
                }
                None => (String::new(), String::new()),
            };
            let zoom_pct = format!("{}%", (zview.scale * 100.0).round() as u32);

            let top_bar = dark_smoke(look)
                .absolute()
                .top(px(top_y))
                .left(px(INSET))
                .right(px(INSET))
                .h(px(GROUP_HEIGHT))
                .px(px(6.))
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    dark_icon_button("viewer-back", Icon::Back, fg).on_click(cx.listener(
                        |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_viewer(window, cx);
                        },
                    )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(solid(fg))
                                .child(title),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(solid(sec))
                                .child(subtitle),
                        ),
                )
                .children(self.wide.then(|| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(
                            dark_glyph_button("v-zoom-out", Glyph::ZoomOut, fg)
                                .size(px(38.))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.viewer_zoom_step(1.0 / 1.35, window, cx);
                                })),
                        )
                        .child(
                            div()
                                .id("v-zoom-reset")
                                .px(px(8.))
                                .h(px(30.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .hover(|b| b.bg(color(fg, 0.12)))
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(solid(fg))
                                .child(zoom_pct)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.viewer_zoom_reset(window, cx);
                                })),
                        )
                        .child(
                            dark_glyph_button("v-zoom-in", Glyph::ZoomIn, fg)
                                .size(px(38.))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.viewer_zoom_step(1.35, window, cx);
                                })),
                        )
                }));

            let bottom_bar = dark_smoke(look)
                .h(px(BOTTOM_BAR))
                .px(px(8.))
                .flex()
                .items_center()
                .justify_around()
                .gap(px(4.))
                .when(self.wide, |bar| bar.w(px(380.)).rounded_full())
                .when(!self.wide, |bar| bar.w_full())
                .child(if is_fav {
                    dark_glyph_button("viewer-fav", Glyph::HeartFilled, look.accent).on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(ref p) = current_path {
                                this.toggle_favorite_path(p, cx);
                            }
                        }),
                    )
                } else {
                    let fp = current_path.clone();
                    dark_icon_button("viewer-fav", Icon::Heart, fg).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(ref p) = fp {
                                this.toggle_favorite_path(p, cx);
                            }
                        },
                    ))
                })
                .children(is_photo.then(|| {
                    let ep = current_item.map(|i| i.path.clone());
                    dark_icon_button("viewer-edit", Icon::New, fg).on_click(cx.listener(
                        move |this, _, window, cx| {
                            cx.stop_propagation();
                            if let Some(ref p) = ep {
                                this.open_editor(p.clone(), window, cx);
                            }
                        },
                    ))
                }))
                .children((self.wide && may_be_wallpaper).then(|| {
                    let wp = current_item.map(|i| i.path.clone());
                    dark_glyph_button("viewer-wp", Glyph::Wallpaper, fg).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(ref p) = wp {
                                this.ask_wallpaper(p.clone(), cx);
                            }
                        },
                    ))
                }))
                .child(
                    dark_icon_button(
                        "viewer-info",
                        Icon::Info,
                        if viewer.info_open || matches!(self.sheet.active(), Some(Sheet::Info(_))) {
                            look.accent
                        } else {
                            fg
                        },
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_viewer_info(cx);
                    })),
                )
                .child({
                    let mp = current_item.map(|i| i.path.clone());
                    dark_icon_button("viewer-more", Icon::More, fg).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(ref p) = mp {
                                this.open_sheet(Sheet::More(p.clone()), cx);
                            }
                        },
                    ))
                })
                .child({
                    let dp = current_item.map(|i| i.path.clone());
                    dark_icon_button("viewer-delete", Icon::Delete, fg).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(ref p) = dp {
                                this.open_sheet(Sheet::Delete(p.clone()), cx);
                            }
                        },
                    ))
                });

            let bottom_wrap = div()
                .absolute()
                .left(px(INSET))
                .right(px(INSET))
                .bottom(px(bottom_y))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.))
                .children(self.render_transport(cx))
                .child(bottom_bar);

            // Desktop left/right edge navigation arrows when not zoomed;
            // the right arrow glides smoothly beside the sliding Info overlay.
            let nav_arrows = (self.wide && !zview.zoomed()).then(|| {
                let prev = has_prev.then(|| {
                    dark_smoke(look)
                        .id("viewer-prev-btn")
                        .absolute()
                        .left(px(16.))
                        .top(px((area.1 - 48.0) / 2.0))
                        .size(px(48.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|b| b.opacity(0.95))
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.viewer_step(-1, window, cx);
                        }))
                        .child(icon(Icon::Back, px(22.), solid(fg)))
                });
                let next_right = 16.0 + info_p * (SIDE_INFO_WIDTH + INSET);
                let next = has_next.then(|| {
                    dark_smoke(look)
                        .id("viewer-next-btn")
                        .absolute()
                        .right(px(next_right))
                        .top(px((area.1 - 48.0) / 2.0))
                        .size(px(48.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|b| b.opacity(0.95))
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.viewer_step(1, window, cx);
                        }))
                        .child(icon(Icon::Chevron, px(22.), solid(fg)))
                });
                (prev, next)
            });

            let mut overlay = div()
                .absolute()
                .inset_0()
                .opacity(opacity)
                .children(
                    (current_item.is_some_and(|item| item.kind == MediaKind::Video)
                        && self.offers_play())
                    .then(|| self.render_big_play(cx)),
                )
                .child(top_bar)
                .child(bottom_wrap);
            if let Some((prev, next)) = nav_arrows {
                overlay = overlay.children(prev).children(next);
            }
            overlay
        });

        let info_overlay = (self.wide && info_p > 0.005)
            .then(|| {
                current_item.map(|item| {
                    self.render_info_overlay(
                        item,
                        top_y + GROUP_HEIGHT + INSET,
                        bottom_y + BOTTOM_BAR + INSET,
                        info_p * hero_bars_alpha,
                        cx,
                    )
                })
            })
            .flatten();

        div()
            .absolute()
            .inset_0()
            .occlude()
            .when(hole.is_none(), |viewer| {
                viewer.bg(color(BACKDROP, backdrop_alpha))
            })
            .children(hole.into_iter().flat_map(playback::around))
            .child(stage_content)
            .children(bars)
            .children(info_overlay)
    }

    /// Frosted glass Info card sliding in from the right edge as an overlay,
    /// blurring the photo behind it without changing the photo's size.
    fn render_info_overlay(
        &self,
        item: &MediaItem,
        top: f32,
        bottom: f32,
        progress: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let look = &self.look;
        let palette = &look.palette;
        let details = self.details_cache.get(&item.path);
        let row = |label: &'static str, value: String| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(solid(palette.secondary))
                        .child(tr(label)),
                )
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(solid(palette.foreground))
                        .child(value),
                )
        };

        // It scrolls where the card is short, and takes the touches over it, so
        // the photo behind does not move with it.
        let mut body = div()
            .id("viewer-info-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .occlude()
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(row("Taken", long_date(item.taken)))
            .child(row(
                "File",
                format!("{} · {}", item.name, file_size(item.bytes)),
            ))
            .child(row("Folder", item.album_path.display().to_string()));

        if let Some(d) = details {
            if let (Some(w), Some(h)) = (d.width, d.height) {
                let mp = w as f32 * h as f32 / 1e6;
                let mut dim = format!("{w} × {h} · {mp:.1} MP");
                if let Some(fmt) = &d.format {
                    dim.push_str(&format!(" · {fmt}"));
                }
                body = body.child(row("Dimensions", dim));
            }
            if let Some(cam) = d.exif.camera_name() {
                body = body.child(row("Camera", cam));
            }
            if let Some(lens) = &d.exif.lens {
                body = body.child(row("Lens", lens.clone()));
            }
            if let Some(exp) = d.exif.exposure_line() {
                body = body.child(row("Exposure", exp));
            }
        }

        let slide_x = (1.0 - progress) * (SIDE_INFO_WIDTH + 24.0);

        glass_group(look)
            .id("viewer-info-overlay")
            // The blur does not reach a playing video, under the window.
            .bg(if self.playback.is_some() {
                solid(palette.glass)
            } else {
                color(palette.glass, look.chip_alpha())
            })
            .absolute()
            .top(px(top))
            .bottom(px(bottom))
            .right(px(INSET - slide_x))
            .w(px(SIDE_INFO_WIDTH))
            .opacity(progress)
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(px(52.))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b(px(1.))
                    .border_color(color(palette.separator, palette.separator_alpha))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(solid(palette.foreground))
                            .child(tr("Info")),
                    )
                    .child(
                        super::parts::icon_button(
                            look,
                            "close-side-info",
                            Icon::Close,
                            palette.foreground,
                        )
                        .size(px(36.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_viewer_info(cx);
                        })),
                    ),
            )
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hero_spring_settles_without_overshoot_and_reverses_smoothly() {
        let start = Instant::now();
        let mut spring = Spring::new(hero_spring(), 0.0, 1.0);
        spring.set_target(1.0, start);
        let mut peak = 0.0f32;
        for frame in 1..=120 {
            let v = spring.advance(start + Duration::from_millis(frame * 8));
            peak = peak.max(v);
        }
        assert!(spring.at_rest());
        assert_eq!(spring.value(), 1.0);
        assert!(peak <= 1.001, "opening peak {peak}");

        // Mid-flight reversal preserves momentum and settles back to 0.0.
        let rev_start = Instant::now();
        let mut rev = Spring::new(hero_spring(), 0.0, 1.0);
        rev.set_target(1.0, rev_start);
        let mid_time = rev_start + Duration::from_millis(64);
        for frame in 1..=8 {
            rev.advance(rev_start + Duration::from_millis(frame * 8));
        }
        let vel_before = rev.velocity();
        assert!(vel_before > 0.0);
        rev.set_target(0.0, mid_time);
        assert_eq!(rev.velocity(), vel_before);
        for frame in 1..=120 {
            rev.advance(mid_time + Duration::from_millis(frame * 8));
        }
        assert!(rev.at_rest());
        assert_eq!(rev.value(), 0.0);
    }

    #[test]
    fn pinch_step_keeps_focal_point_under_fingers_and_resists_bounds() {
        let area = (400.0, 800.0);
        let fitted = Some((400.0, 600.0));
        // Zooming 2x around (300, 500) while panning the midpoint by (+20, -10).
        let start = ZoomView {
            scale: 2.0,
            x: 0.0,
            y: 0.0,
        };
        let prev = (250.0, 450.0);
        let next_mid = (270.0, 440.0);
        let stepped = start.pinch_step(prev, next_mid, 0.5, fitted, area);
        assert!((stepped.scale - 3.0).abs() < 1e-4);
        // Photo coordinate under `prev` before step must sit under `next_mid` after.
        let photo_before = (
            (prev.0 - area.0 / 2.0 - start.x) / start.scale,
            (prev.1 - area.1 / 2.0 - start.y) / start.scale,
        );
        let photo_after = (
            (next_mid.0 - area.0 / 2.0 - stepped.x) / stepped.scale,
            (next_mid.1 - area.1 / 2.0 - stepped.y) / stepped.scale,
        );
        assert!((photo_before.0 - photo_after.0).abs() < 1e-3);
        assert!((photo_before.1 - photo_after.1).abs() < 1e-3);

        // Under-pinching at 1x gives soft resistance above MIN_PINCH_SCALE.
        let under = ZoomView::default().pinch_step((200.0, 400.0), (200.0, 400.0), -0.3, fitted, area);
        assert!(under.scale < 1.0 && under.scale >= MIN_PINCH_SCALE);

        // Over-pinching past MAX_ZOOM resists below MAX_PINCH_SCALE.
        let over = ZoomView {
            scale: MAX_ZOOM,
            x: 0.0,
            y: 0.0,
        }
        .pinch_step((200.0, 400.0), (200.0, 400.0), 0.5, fitted, area);
        assert!(over.scale > MAX_ZOOM && over.scale <= MAX_PINCH_SCALE);
    }
}
