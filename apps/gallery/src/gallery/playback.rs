//! A video playing in the viewer. The picture is a surface under the window
//! (`crate::video`), so while it shows the viewer leaves its place empty and
//! paints only around it. The controls are a pill over the bottom bar.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use denial_look::palette;
use denial_look::words::fill;
use denial_look_gpui::{Icon, color, solid};
use gpui::{
    Context, DispatchPhase, Div, Entity, HitboxBehavior, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Task, TouchDragEvent, TouchPhase, Window, canvas, div,
    prelude::*, px, relative,
};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};

use super::parts::{dark_glyph_button, dark_icon_button, dark_smoke};
use super::viewer::BACKDROP;
use super::{Gallery, MutePlayback, SeekBack, SeekForward, TogglePlayback};
use crate::icons::Glyph;
use crate::library::MediaKind;
use crate::video::{Edges, Event, Player};

pub(super) const TRANSPORT_HEIGHT: f32 = 52.0;
/// What the arrow keys move by, in microseconds.
const STEP: i64 = 5_000_000;
/// The bars go this long after the last touch while a video plays.
const HIDE_AFTER: Duration = Duration::from_secs(3);
/// A player goes away once the window has surely covered its place.
const COVERED_AFTER: Duration = Duration::from_millis(150);
const BAR: f32 = 4.0;
const HANDLE: f32 = 14.0;
/// How far under the picture's edge the paint around it reaches.
const OVERLAP: f32 = 0.5;

pub(super) struct Playback {
    pub(super) path: PathBuf,
    player: Player,
    /// Upright pixels, once the file is open.
    pub(super) size: Option<(f32, f32)>,
    duration: i64,
    has_sound: bool,
    /// The picture is there, so the window can leave its place empty.
    ready: bool,
    /// Where the finger holds the handle, and whether it played before.
    scrubbing: Option<(f32, bool)>,
    _events: Task<()>,
    _ticks: Task<()>,
}

/// Where the video is in this frame, in the window's own units.
#[derive(Clone, Copy)]
pub(super) struct Hole {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Gallery {
    fn current_video(&self) -> Option<&Path> {
        self.viewer_current_item()
            .filter(|item| item.kind == MediaKind::Video)
            .map(|item| item.path.as_path())
    }

    /// The playback of the item the viewer is at.
    fn current_playback(&self) -> Option<&Playback> {
        let playback = self.playback.as_ref()?;
        (self.current_video() == Some(playback.path.as_path())).then_some(playback)
    }

    pub(super) fn playing(&self) -> bool {
        self.current_playback()
            .is_some_and(|playback| playback.player.playing())
    }

    /// A video that waits for a tap to play.
    pub(super) fn offers_play(&self) -> bool {
        !self
            .current_playback()
            .is_some_and(|playback| playback.player.playing() || playback.scrubbing.is_some())
    }

    fn start_playback(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_playback(cx);
        let display = HasDisplayHandle::display_handle(window).map(|handle| handle.as_raw());
        let surface = HasWindowHandle::window_handle(window).map(|handle| handle.as_raw());
        let started = match (display, surface) {
            (Ok(RawDisplayHandle::Wayland(display)), Ok(RawWindowHandle::Wayland(surface))) => {
                // SAFETY: both are GPUI's, and `close_playback` ends the player
                // before the window closes.
                unsafe {
                    Player::new(
                        path.clone(),
                        display.display.as_ptr(),
                        surface.surface.as_ptr(),
                        self.video_muted,
                    )
                }
            }
            _ => Err(std::io::Error::other("videos need Wayland")),
        };
        let (player, events) = match started {
            Ok(started) => started,
            Err(error) => return self.playback_failed(&error.to_string(), cx),
        };
        let _events = cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this
                    .update(cx, |view, cx| view.on_playback(event, cx))
                    .is_err()
                {
                    return;
                }
            }
        });
        self.playback = Some(Playback {
            path,
            player,
            size: None,
            duration: 0,
            has_sound: false,
            ready: false,
            scrubbing: None,
            _events,
            _ticks: Task::ready(()),
        });
        self.hide_bars_later(cx);
        cx.notify();
    }

    fn on_playback(&mut self, event: Event, cx: &mut Context<Self>) {
        let Some(playback) = &mut self.playback else {
            return;
        };
        match event {
            Event::Opened(info) => {
                playback.size = Some((info.width.max(1) as f32, info.height.max(1) as f32));
                playback.duration = info.duration;
                playback.has_sound = info.has_audio();
                // The handle moves about half a unit at a time.
                let every =
                    Duration::from_micros((info.duration / 600).clamp(33_000, 250_000) as u64);
                playback._ticks = cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(every).await;
                        let alive = this.update(cx, |view, cx| {
                            if view.playing() && view.bars_shown() {
                                cx.notify();
                            }
                        });
                        if alive.is_err() {
                            return;
                        }
                    }
                });
            }
            Event::Ready => playback.ready = true,
            Event::Ended => self.show_bars(true, cx),
            Event::Failed(error) => {
                self.stop_playback(cx);
                self.playback_failed(&error, cx);
            }
        }
        cx.notify();
    }

    fn playback_failed(&mut self, error: &str, cx: &mut Context<Self>) {
        eprintln!("gallery: playing a video: {error}");
        self.show_bars(true, cx);
        self.show_notice(
            fill("Could not play this video: {error}", &[("error", error)]),
            cx,
        );
    }

    /// Silences a video whose page is no longer the current one, and ends it
    /// once that page is out of sight.
    pub(super) fn leave_playback(&mut self, cx: &mut Context<Self>) {
        let Some(playback) = &self.playback else {
            return;
        };
        if self.current_playback().is_some() {
            return;
        }
        playback.player.play(false);
        if !self.has_page(&playback.path) {
            self.stop_playback(cx);
        }
        // They hid for this video; the next one needs its play button.
        self.show_bars(true, cx);
    }

    /// Ends the video. Its place is covered first, since the picture goes at
    /// once.
    pub(super) fn stop_playback(&mut self, cx: &mut Context<Self>) {
        let Some(playback) = self.playback.take() else {
            return;
        };
        playback.player.play(false);
        self.retired.push(playback.player);
        self._retire = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COVERED_AFTER).await;
            let Ok(retired) = this.update(cx, |view, _| std::mem::take(&mut view.retired)) else {
                return;
            };
            // It waits for the decoder.
            cx.background_spawn(async move { drop(retired) }).await;
        });
        cx.notify();
    }

    /// Takes every video out of the window, which is about to close.
    pub(crate) fn close_playback(&mut self) {
        self.playback = None;
        self.retired.clear();
    }

    pub(super) fn toggle_playback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.current_video().map(Path::to_path_buf) else {
            return;
        };
        match self.current_playback() {
            Some(playback) => {
                let play = !playback.player.playing();
                playback.player.play(play);
                if play {
                    self.hide_bars_later(cx);
                } else {
                    self.show_bars(true, cx);
                }
            }
            None => self.start_playback(path, window, cx),
        }
        cx.notify();
    }

    /// Plays the video the viewer was opened for, once it has flown in.
    pub(super) fn play_opened(
        &mut self,
        now: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        if viewer.play_when_open && !viewer.flying(now) {
            viewer.play_when_open = false;
            if self.current_playback().is_none() {
                self.toggle_playback(window, cx);
            }
        }
    }

    pub(super) fn pause_playback(&mut self, cx: &mut Context<Self>) {
        if self.playing() {
            if let Some(playback) = &self.playback {
                playback.player.play(false);
            }
            self.show_bars(true, cx);
        }
    }

    /// Hides the bars a while after the last touch, if the video still plays.
    pub(super) fn hide_bars_later(&mut self, cx: &mut Context<Self>) {
        self._hide_bars = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HIDE_AFTER).await;
            let _ = this.update(cx, |view, cx| {
                if view.playing() && !view.sheet.is_open() && !view.info_shown() {
                    view.show_bars(false, cx);
                }
            });
        });
    }

    fn step_playback(&mut self, by: i64, cx: &mut Context<Self>) {
        if let Some(playback) = self.current_playback() {
            let last = playback.duration.max(0);
            let time = (playback.player.time() + by).clamp(0, last);
            playback.player.seek(time);
            self.show_bars(true, cx);
            self.hide_bars_later(cx);
            cx.notify();
        }
    }

    pub(super) fn toggle_playback_action(
        &mut self,
        _: &TogglePlayback,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_playback(window, cx);
    }

    pub(super) fn seek_back_action(
        &mut self,
        _: &SeekBack,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_playback(-STEP, cx);
    }

    pub(super) fn seek_forward_action(
        &mut self,
        _: &SeekForward,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_playback(STEP, cx);
    }

    pub(super) fn mute_action(&mut self, _: &MutePlayback, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_mute(cx);
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.video_muted = !self.video_muted;
        if let Some(playback) = &self.playback {
            playback.player.mute(self.video_muted);
        }
        self.hide_bars_later(cx);
        cx.notify();
    }

    fn scrub(&mut self, level: f32, done: bool, cx: &mut Context<Self>) {
        let level = level.clamp(0.0, 1.0);
        let Some(playback) = &mut self.playback else {
            return;
        };
        let played = match playback.scrubbing {
            Some((_, played)) => played,
            None => {
                let played = playback.player.playing();
                playback.player.play(false);
                played
            }
        };
        playback
            .player
            .seek((level as f64 * playback.duration as f64) as i64);
        playback.scrubbing = (!done).then_some((level, played));
        if done {
            playback.player.play(played);
            self.hide_bars_later(cx);
        }
        cx.notify();
    }

    /// Puts the video where its page is in this frame, and says where that
    /// is. None while the window has to paint over it: before the first
    /// picture, and while the viewer flies in or out.
    pub(super) fn video_hole(&mut self, now: Instant, window: &mut Window) -> Option<Hole> {
        if !self.playback.as_ref()?.ready || self.editor.is_visible() {
            return None;
        }
        let rect = self.playback_rect(now, window)?;
        let zoom = gpui::app_zoom();
        let whole = Edges::around((rect.0 * zoom, rect.1 * zoom, rect.2 * zoom, rect.3 * zoom));
        let size = window.viewport_size();
        let window_size = (
            (f32::from(size.width) * zoom).round() as i32,
            (f32::from(size.height) * zoom).round() as i32,
        );
        let shown = whole.within(window_size)?;
        let moving = self.playback.as_ref()?.player.place(whole, window_size);
        // While a finger holds the page still, the picture goes on with the
        // window's frames.
        if moving || self.viewer.as_ref().is_some_and(|viewer| viewer.held()) {
            window.request_animation_frame();
        }
        Some(Hole {
            left: shown.left as f32 / zoom,
            top: shown.top as f32 / zoom,
            right: shown.right as f32 / zoom,
            bottom: shown.bottom as f32 / zoom,
        })
    }

    /// The pill with the play button, the time and the sound.
    pub(super) fn render_transport(&self, cx: &mut Context<Self>) -> Option<Div> {
        let playback = self.current_playback()?;
        let foreground = palette::DARK.foreground;
        let duration = playback.duration.max(0);
        let time = match playback.scrubbing {
            Some((level, _)) => (level as f64 * duration as f64) as i64,
            None => playback.player.time().clamp(0, duration.max(1)),
        };
        let level = time as f32 / duration.max(1) as f32;
        let time_label = |time: i64| {
            div()
                .flex_none()
                .text_size(px(12.))
                .text_color(solid(foreground))
                .child(clock_label(time))
        };
        let pause =
            playback.player.playing() || playback.scrubbing.is_some_and(|(_, played)| played);
        Some(
            dark_smoke(&self.look)
                .h(px(TRANSPORT_HEIGHT))
                .pl(px(4.))
                .pr(px(if playback.has_sound { 4. } else { 18. }))
                .flex()
                .items_center()
                .gap(px(8.))
                .when(self.wide, |bar| bar.w(px(560.)).max_w_full().rounded_full())
                .when(!self.wide, |bar| bar.w_full())
                .child(
                    dark_glyph_button(
                        "video-play",
                        if pause { Glyph::Pause } else { Glyph::Play },
                        foreground,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.toggle_playback(window, cx);
                    })),
                )
                .child(time_label(time))
                .child(scrubber(level.clamp(0.0, 1.0), cx.entity()))
                .child(time_label(duration))
                .children(playback.has_sound.then(|| {
                    let press = cx.listener(|this: &mut Self, _: &gpui::ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.toggle_mute(cx);
                    });
                    if self.video_muted {
                        dark_glyph_button("video-sound", Glyph::SoundOff, foreground)
                            .on_click(press)
                    } else {
                        dark_icon_button("video-sound", Icon::Speaker, foreground).on_click(press)
                    }
                })),
        )
    }

    /// The round button in the middle of a video that does not play.
    pub(super) fn render_big_play(&self, cx: &mut Context<Self>) -> Div {
        const SIZE: f32 = 76.0;
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(
                dark_smoke(&self.look)
                    .id("video-big-play")
                    .size(px(SIZE))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|button| button.opacity(0.9))
                    .child(crate::icons::glyph(
                        Glyph::Play,
                        px(34.),
                        solid(palette::DARK.foreground),
                    ))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.toggle_playback(window, cx);
                    })),
            )
    }
}

/// The viewer's black around the video.
pub(super) fn around(hole: Hole) -> impl Iterator<Item = Div> {
    let black = || div().absolute().bg(solid(BACKDROP));
    let (left, right) = (hole.left + OVERLAP, hole.right - OVERLAP);
    let (top, bottom) = (hole.top + OVERLAP, hole.bottom - OVERLAP);
    [
        black().left_0().right_0().top_0().h(px(top)),
        black().left_0().right_0().top(px(bottom)).bottom_0(),
        black()
            .left_0()
            .w(px(left))
            .top(px(top))
            .h(px(bottom - top)),
        black()
            .left(px(right))
            .right_0()
            .top(px(top))
            .h(px(bottom - top)),
    ]
    .into_iter()
}

/// `1:05`, or `1:01:05` from an hour up.
fn clock_label(time: i64) -> String {
    let seconds = time / 1_000_000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// The line with the handle. A touch on it claims the drag, so the page does
/// not turn under the finger.
fn scrubber(level: f32, view: Entity<Gallery>) -> Div {
    let foreground = palette::DARK.foreground;
    let line = |fill: f32| {
        div()
            .absolute()
            .left_0()
            .top(px((TRANSPORT_HEIGHT - BAR) / 2.))
            .h(px(BAR))
            .rounded_full()
            .bg(color(foreground, fill))
    };
    let travel = div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(px(HANDLE / 2.))
        .right(px(HANDLE / 2.))
        .child(line(0.25).right_0())
        .child(line(1.0).w(relative(level)))
        .child(
            div()
                .absolute()
                .left(relative(level))
                .ml(-px(HANDLE / 2.))
                .top(px((TRANSPORT_HEIGHT - HANDLE) / 2.))
                .size(px(HANDLE))
                .rounded_full()
                .bg(solid(foreground)),
        );
    let touches = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            let level_at = move |x: Pixels| {
                (x - bounds.left() - px(HANDLE / 2.)) / (bounds.size.width - px(HANDLE))
            };
            let held = |view: &Gallery| {
                view.playback
                    .as_ref()
                    .is_some_and(|playback| playback.scrubbing.is_some())
            };
            let (touched, hovered) = (view.clone(), hitbox.clone());
            window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                let started = event.phase == TouchPhase::Started;
                if phase != DispatchPhase::Bubble || (started && !hovered.is_hovered(window)) {
                    return;
                }
                let done = matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled);
                touched.update(cx, |view, cx| {
                    if started || held(view) {
                        view.scrub(level_at(event.position.x), done, cx);
                    }
                });
                if started {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
            let pressed = view.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase.bubble() && event.button == MouseButton::Left && hitbox.is_hovered(window)
                {
                    pressed.update(cx, |view, cx| {
                        view.scrub(level_at(event.position.x), false, cx)
                    });
                }
            });
            let moved = view.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase.bubble() && event.pressed_button == Some(MouseButton::Left) {
                    moved.update(cx, |view, cx| {
                        if held(view) {
                            view.scrub(level_at(event.position.x), false, cx);
                        }
                    });
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase.bubble() && event.button == MouseButton::Left {
                    view.update(cx, |view, cx| {
                        if held(view) {
                            view.scrub(level_at(event.position.x), true, cx);
                        }
                    });
                }
            });
        },
    )
    .absolute()
    .inset_0();
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .cursor_pointer()
        .child(travel)
        .child(touches)
}

#[cfg(test)]
mod tests {
    use super::clock_label;

    #[test]
    fn times_read_as_on_a_clock() {
        assert_eq!(clock_label(0), "0:00");
        assert_eq!(clock_label(65_900_000), "1:05");
        assert_eq!(clock_label(3_665_000_000), "1:01:05");
    }
}
