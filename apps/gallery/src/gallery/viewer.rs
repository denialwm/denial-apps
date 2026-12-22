//! Full-screen photo and video viewer:
//! - Mobile: touch swipe between items, tap to toggle chrome, double-tap to
//!   zoom around tap, free 2D touch-drag pan with fling deceleration.
//! - Desktop: keyboard arrows, hoverable prev/next chevrons, mouse wheel zoom
//!   around cursor, trackpad pinch zoom, mouse drag pan when zoomed, zoom bar
//!   controls and a non-blocking side Info panel.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use denial_look::mobile::{GESTURE_INSET, GROUP_HEIGHT};
use denial_look::words::{fill, tr};
use denial_look::{INSET, Look, Tween, decelerate, lerp, motion, palette};
use denial_look_gpui::{Icon, color, icon, solid};
use gpui::{
    ClickEvent, Context, DispatchPhase, Div, FontWeight, HitboxBehavior, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, PinchEvent, Pixels, Point,
    ScrollEvent, ScrollSource, Task, TouchDragEvent, TouchPhase, Window, canvas, div, img,
    prelude::*, px,
};

use super::parts::{dark_glyph_button, dark_icon_button, dark_smoke};
use super::{Gallery, Sheet};
use crate::exif::{day_label, file_size, long_date};
use crate::icons::{Glyph, glyph};
use crate::library::{DecodeRequest, MediaItem, MediaKind};

const GAP: f32 = 20.0;
const TURN_FRACTION: f32 = 0.16;
const EDGE_GIVE: f32 = 0.32;
const BOTTOM_BAR: f32 = 56.0;
const DOUBLE_TAP_ZOOM: f32 = 2.5;
const MAX_ZOOM: f32 = 6.0;
const DOUBLE_TAP_WINDOW: Duration = Duration::from_millis(270);
const FLING_SECS: f32 = motion::SLIDE as f32 / 1000.0 / 4.0;
const STILL_THRESHOLD: Duration = Duration::from_millis(60);
const SIDE_INFO_WIDTH: f32 = 310.0;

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
}

struct PanTrack {
    last: (f32, f32),
    at: Instant,
    velocity: (f32, f32),
}

pub(super) struct ViewerState {
    pub(super) index: usize,
    pub(super) info_open: bool,
    bare: bool,
    bars_tween: Option<Tween>,
    dragging_swipe: bool,
    swipe_offset: f32,
    swipe_settle: Option<(f32, Tween)>,
    zoom: ZoomView,
    zoom_from: ZoomView,
    zoom_tween: Option<Tween>,
    touch_pan: Option<PanTrack>,
    mouse_pan: Option<(f32, f32)>,
    mouse_dragged: bool,
    _single_tap: Option<Task<()>>,
}

impl ViewerState {
    fn new(index: usize) -> Self {
        Self {
            index,
            info_open: false,
            bare: false,
            bars_tween: None,
            dragging_swipe: false,
            swipe_offset: 0.0,
            swipe_settle: None,
            zoom: ZoomView::default(),
            zoom_from: ZoomView::default(),
            zoom_tween: None,
            touch_pan: None,
            mouse_pan: None,
            mouse_dragged: false,
            _single_tap: None,
        }
    }

    pub(super) fn reset_zoom(&mut self) {
        self.zoom = ZoomView::default();
        self.zoom_from = ZoomView::default();
        self.zoom_tween = None;
        self.touch_pan = None;
        self.mouse_pan = None;
    }

    pub(super) fn animating(&self, now: Instant) -> bool {
        self.bars_tween.is_some_and(|t| t.running(now))
            || self.swipe_settle.is_some_and(|(_, t)| t.running(now))
            || self.zoom_tween.is_some_and(|t| t.running(now))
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
    pub(super) fn open_viewer(
        &mut self,
        vis_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if vis_index >= self.visible.len() {
            return;
        }
        self.viewer = Some(ViewerState::new(vis_index));
        self.sheet = None;
        window.focus(&self.focus_handle, cx);
        self.sync_viewer_images(window);
        if let Some(path) = self.viewer_current_path() {
            self.load_details(path, cx);
        }
        cx.notify();
    }

    pub(super) fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.viewer = None;
        self.sheet = None;
        self.sync_viewer_images(window);
        cx.notify();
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
            .filter(|item| item.kind == MediaKind::Photo)
            .map(|item| item.path.clone())
            .collect()
    }

    pub(super) fn wanted_full(&self) -> Option<PathBuf> {
        let viewer = self.viewer.as_ref()?;
        if !viewer.zoom.zoomed() {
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
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        let Some(next) = viewer.index.checked_add_signed(delta) else {
            return;
        };
        if next >= self.visible.len() {
            return;
        }
        viewer.index = next;
        viewer.reset_zoom();
        viewer.dragging_swipe = false;
        viewer.swipe_offset = 0.0;
        viewer.swipe_settle = None;
        self.sync_viewer_images(window);
        if let Some(path) = self.viewer_current_path() {
            self.load_details(path, cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_viewer_info(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.viewer_current_path() else {
            return;
        };
        self.load_details(path.clone(), cx);
        if self.wide {
            if let Some(viewer) = &mut self.viewer {
                viewer.info_open = !viewer.info_open;
                cx.notify();
            }
        } else {
            if matches!(self.sheet, Some(Sheet::Info(_))) {
                self.sheet = None;
            } else {
                self.sheet = Some(Sheet::Info(path));
            }
            cx.notify();
        }
    }

    fn stage_area(&self, window: &Window) -> (f32, f32) {
        let vp = window.viewport_size();
        let info_w = if self.wide && self.viewer.as_ref().is_some_and(|v| v.info_open) {
            SIDE_INFO_WIDTH
        } else {
            0.0
        };
        ((f32::from(vp.width) - info_w).max(200.0), f32::from(vp.height).max(200.0))
    }

    fn fitted_current(&self, area: (f32, f32)) -> Option<(f32, f32)> {
        let path = self.viewer_current_path()?;
        let image = self.screens.get(&path)?;
        let size = image.size(0);
        let (w, h) = (size.width.0.max(1) as f32, size.height.0.max(1) as f32);
        let fit = (area.0 / w).min(area.1 / h);
        Some((w * fit, h * fit))
    }

    pub(super) fn viewer_zoom_step(
        &mut self,
        factor: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        if let Some(viewer) = &mut self.viewer {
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
        if self.sheet.is_some() {
            return;
        }
        if let Some(viewer) = &mut self.viewer
            && std::mem::take(&mut viewer.mouse_dragged)
        {
            return;
        }
        let is_video = self
            .viewer_current_item()
            .is_some_and(|item| item.kind == MediaKind::Video);
        if event.click_count().is_multiple_of(2) && !is_video {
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
                let _ = this.update(cx, |view, cx| view.toggle_viewer_bars(cx));
            }));
        }
    }

    fn toggle_viewer_bars(&mut self, cx: &mut Context<Self>) {
        if let Some(viewer) = &mut self.viewer {
            viewer.bare = !viewer.bare;
            viewer.bars_tween = Some(self.look.tween(motion::GROUP_FADE));
            cx.notify();
        }
    }

    fn on_viewer_pinch(&mut self, event: &PinchEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.sheet.is_some() {
            return;
        }
        let Some(viewer) = &self.viewer else {
            return;
        };
        if event.phase == TouchPhase::Moved {
            let cur = viewer.zoom_at(Instant::now()).scale;
            let next = (cur * (1.0 + event.delta)).clamp(1.0, MAX_ZOOM);
            self.zoom_around(next, event.position, false, window, cx);
        }
    }

    fn on_viewer_scroll(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sheet.is_some() {
            return;
        }
        let is_photo = self
            .viewer_current_item()
            .is_some_and(|item| item.kind == MediaKind::Photo);

        // Desktop pointer wheel (or Ctrl+scroll) zooms cleanly around cursor.
        if event.source == ScrollSource::Pointer
            && is_photo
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
        if self.viewer.as_ref().is_some_and(|v| v.zoom.zoomed()) {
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
                    viewer.reset_zoom();
                } else if commit
                    && viewer.swipe_offset > width * TURN_FRACTION
                    && viewer.index > 0
                {
                    viewer.index -= 1;
                    viewer.swipe_offset -= width;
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
        if self.sheet.is_some() {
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
        cx.notify();
        true
    }

    fn on_viewer_mouse_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if event.button != MouseButton::Left || self.sheet.is_some() {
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

            if item.kind == MediaKind::Video {
                let thumb = self.thumbnails.get(&item.path).cloned();
                let video_path = item.path.clone();
                let play_card = div()
                    .size_full()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(thumb.map(|image| {
                        img(image)
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .opacity(0.85)
                    }))
                    .child(
                        dark_smoke(look)
                            .id(("play-video", at))
                            .px(px(22.))
                            .py(px(14.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .cursor_pointer()
                            .hover(|b| b.opacity(0.9))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Err(error) = crate::external::open_system_default(&video_path)
                                {
                                    this.show_notice(
                                        fill(
                                            "Could not open app: {error}",
                                            &[("error", &error.to_string())],
                                        ),
                                        cx,
                                    );
                                }
                            }))
                            .child(glyph(Glyph::Play, px(22.), solid(palette::DARK.foreground)))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(solid(palette::DARK.foreground))
                                    .child(tr("Play video")),
                            ),
                    );
                return Some(page.child(play_card));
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
                let hb2 = hitbox.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && hb2.is_hovered(window) {
                        let _ = this_mouse_down.update(cx, |v, cx| v.on_viewer_mouse_down(event, cx));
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

        let stage = div()
            .id("viewer-stage")
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .overflow_hidden()
            .children(pages)
            .child(drag_surface)
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                this.on_viewer_scroll(event, window, cx);
            }))
            .on_pinch(cx.listener(|this, event: &PinchEvent, window, cx| {
                this.on_viewer_pinch(event, window, cx);
            }))
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                this.on_viewer_click(event, window, cx);
            }));

        let opacity = viewer.bars_opacity(now);
        let has_prev = viewer.index > 0;
        let has_next = viewer.index + 1 < self.visible.len();
        let current_item = self.viewer_current_item();
        let is_photo = current_item.is_some_and(|i| i.kind == MediaKind::Photo);
        let is_fav = current_item.is_some_and(|i| i.favorite);
        let current_path = current_item.map(|i| i.path.clone());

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

            let top_y = if self.wide {
                INSET
            } else {
                self.status_top + INSET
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
                .children((self.wide && is_photo).then(|| {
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

            let bottom_y = if self.wide { 16.0 } else { GESTURE_INSET };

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
                .children((self.wide && is_photo).then(|| {
                    let wp = current_item.map(|i| i.path.clone());
                    dark_glyph_button("viewer-wp", Glyph::Wallpaper, fg).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(ref p) = wp {
                                this.set_wallpaper_for(p.clone(), cx);
                            }
                        },
                    ))
                }))
                .child(
                    dark_icon_button(
                        "viewer-info",
                        Icon::Info,
                        if viewer.info_open || matches!(self.sheet, Some(Sheet::Info(_))) {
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
                                this.sheet = Some(Sheet::More(p.clone()));
                                cx.notify();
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
                                this.sheet = Some(Sheet::Delete(p.clone()));
                                cx.notify();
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
                .justify_center()
                .child(bottom_bar);

            // Desktop left/right edge navigation arrows when not zoomed.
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
                let next = has_next.then(|| {
                    dark_smoke(look)
                        .id("viewer-next-btn")
                        .absolute()
                        .right(px(16.))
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
                .child(top_bar)
                .child(bottom_wrap);
            if let Some((prev, next)) = nav_arrows {
                overlay = overlay.children(prev).children(next);
            }
            overlay
        });

        let side_info = (self.wide && viewer.info_open)
            .then(|| self.viewer_current_item().map(|item| self.render_info_sidebar(item, cx)))
            .flatten();

        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(solid(0x0A0A0A))
            .flex()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .relative()
                    .child(stage)
                    .children(bars),
            )
            .children(side_info)
    }

    fn render_info_sidebar(&self, item: &MediaItem, cx: &mut Context<Self>) -> Div {
        let dark = palette::DARK;
        let details = self.details_cache.get(&item.path);
        let row = |label: &'static str, value: String| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(solid(dark.secondary))
                        .child(tr(label)),
                )
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(solid(dark.foreground))
                        .child(value),
                )
        };

        let mut body = div()
            .flex_1()
            .min_h_0()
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

        div()
            .w(px(SIDE_INFO_WIDTH))
            .flex_none()
            .h_full()
            .occlude()
            .bg(solid(dark.canvas))
            .border_l(px(1.))
            .border_color(color(dark.foreground, 0.10))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(GROUP_HEIGHT + INSET))
                    .px(px(16.))
                    .pt(px(INSET))
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b(px(1.))
                    .border_color(color(dark.foreground, 0.08))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(solid(dark.foreground))
                            .child(tr("Info")),
                    )
                    .child(
                        dark_icon_button("close-side-info", Icon::Close, dark.foreground)
                            .size(px(36.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(v) = &mut this.viewer {
                                    v.info_open = false;
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .child(body)
    }
}
