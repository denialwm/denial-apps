//! Animation for GPUI views, on `denial-look`'s timings, curves and springs.
//!
//! A view keeps its animations as plain values (`denial_look::Tween`,
//! `denial_look::Spring` and the types here) and draws from them with the
//! frame's `Instant`. At the end of `render`, `drive` asks the window for
//! the next frame only while one of them runs: a still view draws nothing.
//! Denial's duration scale applies throughout; with reduced motion each
//! animation is finished as it starts.
//!
//! GPUI moves, fades and resizes elements but scales only images and what a
//! canvas paints. Things that grow or shrink, such as `Presence`'s items,
//! are painted; whole elements slide and fade.

use std::time::{Duration, Instant};

use denial_look::motion::{
    APPEAR, APPEAR_FROM, BLINK, CHIP_FADE, GROUP_FADE, IN, IN_RISE, LAUNCH, LAUNCH_DELAY,
    LAUNCH_RISE, LAUNCH_STEP, OUT, SHAKE, SHAKE_DISTANCE, VANISH, VANISH_STAGGER, VANISH_STEP,
};
use denial_look::{
    Look, Spring, Tween, decelerate, ease_in, ease_out_back, ease_out_cubic, lerp, springs, stagger,
};
use gpui::{
    AnimationExt, AnyElement, Context, Div, ElementId, IntoElement, SpringAnimation, SpringConfig,
    Task, Window, div,
};

/// Asks for the next frame while `running`. Call it once a render, with
/// every animation the view has.
pub fn drive(window: &mut Window, running: bool) {
    if running {
        window.request_animation_frame();
    }
}

/// Critically damped GPUI spring for controls (toggles, segmented pills,
/// sidebar highlights): settles in about 200 ms without overshoot, scaled by
/// Denial's duration scale. None with reduced motion.
pub fn spring_control(look: &Look) -> Option<SpringConfig> {
    let scale = look.duration_scale;
    (scale > 0.0).then(|| SpringConfig::new(900.0 / (scale * scale), 60.0 / scale, 1.0))
}

/// Slightly livelier GPUI spring for sliding pills and indicators, keeping
/// velocity when retargeted quickly. None with reduced motion.
pub fn spring_tab(look: &Look) -> Option<SpringConfig> {
    let scale = look.duration_scale;
    (scale > 0.0).then(|| SpringConfig::new(520.0 / (scale * scale), 42.0 / scale, 1.0))
}

/// Renders what `draw` makes of `target`, springing smoothly when `target`
/// changes. Use outside `.cached(...)` views so GPUI's animation frames
/// redraw it until settled.
pub fn sprung(
    id: impl Into<ElementId>,
    look: &Look,
    target: f32,
    draw: impl FnOnce(f32) -> Div + 'static,
) -> AnyElement {
    match spring_control(look) {
        None => draw(target).into_any_element(),
        Some(spring) => div()
            .with_spring(
                id,
                SpringAnimation::new(spring).to(target),
                move |_, at: f32| draw(at),
            )
            .into_any_element(),
    }
}

/// Renders what `draw` makes of `0..=1` for `on`, springing smoothly when
/// `on` flips. Use outside `.cached(...)` views.
pub fn eased(
    id: impl Into<ElementId>,
    look: &Look,
    on: bool,
    draw: impl FnOnce(f32) -> Div + 'static,
) -> AnyElement {
    sprung(id, look, if on { 1.0 } else { 0.0 }, move |at| {
        draw(at.clamp(0.0, 1.0))
    })
}

/// A spring-driven indicator position (tab bar pill, sidebar highlight rail)
/// that preserves velocity across rapid retargets and works inside or outside
/// `.cached(...)` views.
#[derive(Clone, Copy, Debug)]
pub struct Indicator {
    spring: Spring,
}

impl Indicator {
    pub fn new(index: usize, look: &Look) -> Self {
        Self {
            spring: look.spring(springs::SNAPPY, index as f32),
        }
    }

    pub fn set(&mut self, index: usize, now: Instant) {
        let target = index as f32;
        if (self.spring.target() - target).abs() > f32::EPSILON {
            self.spring.set_target(target, now);
        }
    }

    pub fn jump(&mut self, index: usize) {
        self.spring.jump(index as f32);
    }

    pub fn restyle(&mut self, look: &Look, now: Instant) {
        let value = self.spring.value();
        let target = self.spring.target();
        let moving = !self.spring.at_rest();
        self.spring = look.spring(springs::SNAPPY, value);
        if moving {
            self.spring.set_target(target, now);
        } else {
            self.spring.jump(target);
        }
    }

    pub fn advance(&mut self, now: Instant) -> f32 {
        self.spring.advance(now)
    }

    pub fn value(&self) -> f32 {
        self.spring.value()
    }

    pub fn target(&self) -> f32 {
        self.spring.target()
    }

    pub fn running(&self) -> bool {
        !self.spring.at_rest()
    }
}

/// Open and close animation state for a modal sheet, dialog, popover, or
/// overlay. Keeps its payload mounted until the exit animation completes, and
/// reverses smoothly without jumping if closed mid-open or reopened mid-close.
#[derive(Clone)]
pub struct Overlay<T> {
    item: Option<T>,
    from: f32,
    closing: bool,
    tween: Option<Tween>,
}

impl<T> Default for Overlay<T> {
    fn default() -> Self {
        Self {
            item: None,
            from: 0.0,
            closing: false,
            tween: None,
        }
    }
}

impl<T> Overlay<T> {
    pub fn open(&mut self, item: T, look: &Look) {
        self.open_with(item, IN, look);
    }

    pub fn open_with(&mut self, item: T, millis: u64, look: &Look) {
        let now = Instant::now();
        let from = if self.item.is_some() {
            self.progress(now)
        } else {
            0.0
        };
        self.item = Some(item);
        self.closing = false;
        if look.reduced_motion() || millis == 0 || (1.0 - from).abs() < 0.001 {
            self.from = 1.0;
            self.tween = None;
        } else {
            self.from = from;
            self.tween = Some(look.tween(millis));
        }
    }

    pub fn close(&mut self, look: &Look) -> Option<T> {
        self.close_with(OUT, look)
    }

    pub fn close_with(&mut self, millis: u64, look: &Look) -> Option<T> {
        if self.item.is_none() || self.closing {
            return None;
        }
        let now = Instant::now();
        let from = self.progress(now);
        if look.reduced_motion() || millis == 0 || from <= 0.001 {
            self.from = 0.0;
            self.closing = false;
            self.tween = None;
            self.item.take()
        } else {
            self.from = from;
            self.closing = true;
            self.tween = Some(look.tween(millis));
            None
        }
    }

    pub fn dismiss_now(&mut self) -> Option<T> {
        self.from = 0.0;
        self.closing = false;
        self.tween = None;
        self.item.take()
    }

    /// True while logically open (not closing or closed).
    pub fn is_open(&self) -> bool {
        self.item.is_some() && !self.closing
    }

    pub fn is_closing(&self) -> bool {
        self.item.is_some() && self.closing
    }

    /// True while rendered on screen (open or playing its exit animation).
    pub fn is_visible(&self) -> bool {
        self.item.is_some()
    }

    /// The active payload while logically open (None once closing starts).
    pub fn active(&self) -> Option<&T> {
        if self.closing {
            None
        } else {
            self.item.as_ref()
        }
    }

    pub fn active_mut(&mut self) -> Option<&mut T> {
        if self.closing {
            None
        } else {
            self.item.as_mut()
        }
    }

    /// The rendered payload, present both while open and while animating out.
    pub fn shown(&self) -> Option<&T> {
        self.item.as_ref()
    }

    pub fn shown_mut(&mut self) -> Option<&mut T> {
        self.item.as_mut()
    }

    /// Presentation progress from 0 (hidden) to 1 (fully shown).
    pub fn progress(&self, now: Instant) -> f32 {
        if self.item.is_none() {
            return 0.0;
        }
        let Some(tween) = self.tween else {
            return if self.closing { 0.0 } else { 1.0 };
        };
        let t = tween.progress(now);
        if self.closing {
            lerp(self.from, 0.0, ease_in(t))
        } else {
            lerp(self.from, 1.0, decelerate(t))
        }
    }

    pub fn running(&self, now: Instant) -> bool {
        self.item.is_some() && self.tween.is_some_and(|t| t.running(now))
    }

    /// Advances settled state. Returns the removed item when a close animation
    /// finishes so callers can release GPU or system resources.
    pub fn tick(&mut self, now: Instant) -> Option<T> {
        if self.tween.is_some_and(|t| !t.running(now)) {
            self.tween = None;
            if self.closing {
                self.closing = false;
                self.from = 0.0;
                return self.item.take();
            }
            self.from = 1.0;
        }
        None
    }
}

/// Reversible 0..=1 show/hide state for FABs, side drawers, banners, and bars
/// that slide in and out without owning a payload.
#[derive(Clone, Copy)]
pub struct Reveal {
    shown: bool,
    from: f32,
    tween: Option<Tween>,
}

impl Default for Reveal {
    fn default() -> Self {
        Self::hidden()
    }
}

impl Reveal {
    pub fn shown() -> Self {
        Self {
            shown: true,
            from: 1.0,
            tween: None,
        }
    }

    pub fn hidden() -> Self {
        Self {
            shown: false,
            from: 0.0,
            tween: None,
        }
    }

    pub fn set(&mut self, shown: bool, look: &Look) {
        self.set_with(shown, IN, OUT, look);
    }

    pub fn set_with(&mut self, shown: bool, in_ms: u64, out_ms: u64, look: &Look) {
        if self.shown == shown {
            return;
        }
        let now = Instant::now();
        let from = self.progress(now);
        self.shown = shown;
        let millis = if shown { in_ms } else { out_ms };
        if look.reduced_motion() || millis == 0 {
            self.from = if shown { 1.0 } else { 0.0 };
            self.tween = None;
        } else {
            self.from = from;
            self.tween = Some(look.tween(millis));
        }
    }

    pub fn jump(&mut self, shown: bool) {
        self.shown = shown;
        self.from = if shown { 1.0 } else { 0.0 };
        self.tween = None;
    }

    pub fn is_shown(&self) -> bool {
        self.shown
    }

    pub fn progress(&self, now: Instant) -> f32 {
        let Some(tween) = self.tween else {
            return if self.shown { 1.0 } else { 0.0 };
        };
        let t = tween.progress(now);
        if self.shown {
            lerp(self.from, 1.0, decelerate(t))
        } else {
            lerp(self.from, 0.0, ease_in(t))
        }
    }

    pub fn visible(&self, now: Instant) -> bool {
        self.shown || self.progress(now) > 0.001
    }

    pub fn running(&self, now: Instant) -> bool {
        self.tween.is_some_and(|t| t.running(now))
    }

    pub fn tick(&mut self, now: Instant) {
        if self.tween.is_some_and(|t| !t.running(now)) {
            self.tween = None;
            self.from = if self.shown { 1.0 } else { 0.0 };
        }
    }
}

/// Directional entrance for a content pane whose screen, section, folder, or
/// layout just changed: slides subtly from `(dx, dy)` and fades into place.
#[derive(Clone, Copy, Default)]
pub struct ContentEnter {
    tween: Option<Tween>,
    dx: f32,
    dy: f32,
    alpha_floor: f32,
}

impl ContentEnter {
    /// Rises `IN_RISE` lp while fading in over `IN`, matching Islands' screen
    /// arrival motion.
    pub fn rise(&mut self, look: &Look) {
        self.start(0.0, IN_RISE, 0.0, IN, look);
    }

    /// Slides horizontally from `direction * distance` lp while fading in from
    /// `alpha_floor` over `millis`.
    pub fn slide(&mut self, direction: f32, distance: f32, millis: u64, look: &Look) {
        self.start(direction * distance, 0.0, 0.25, millis, look);
    }

    pub fn start(&mut self, dx: f32, dy: f32, alpha_floor: f32, millis: u64, look: &Look) {
        if look.reduced_motion() || millis == 0 {
            self.tween = None;
            self.dx = 0.0;
            self.dy = 0.0;
            self.alpha_floor = 1.0;
        } else {
            self.tween = Some(look.tween(millis));
            self.dx = dx;
            self.dy = dy;
            self.alpha_floor = alpha_floor.clamp(0.0, 1.0);
        }
    }

    pub fn tick(&mut self, now: Instant) {
        if self.tween.is_some_and(|t| !t.running(now)) {
            self.tween = None;
        }
    }

    pub fn running(&self, now: Instant) -> bool {
        self.tween.is_some_and(|t| t.running(now))
    }

    pub fn offset(&self, now: Instant) -> (f32, f32) {
        let Some(tween) = self.tween else {
            return (0.0, 0.0);
        };
        let rest = 1.0 - decelerate(tween.progress(now));
        (self.dx * rest, self.dy * rest)
    }

    pub fn opacity(&self, now: Instant) -> f32 {
        let Some(tween) = self.tween else {
            return 1.0;
        };
        let t = decelerate(tween.progress(now));
        lerp(self.alpha_floor, 1.0, t)
    }
}

/// Fade-in and fade-out motion for short notice chips / toasts. Requests zero
/// animation frames while sitting still between enter and exit.
#[derive(Clone)]
pub struct Notice<T = gpui::SharedString> {
    value: Option<T>,
    fade_in: Option<Tween>,
    fade_out: Option<Tween>,
    from: f32,
}

impl<T> Default for Notice<T> {
    fn default() -> Self {
        Self {
            value: None,
            fade_in: None,
            fade_out: None,
            from: 0.0,
        }
    }
}

impl<T> Notice<T> {
    pub fn show(&mut self, value: T, look: &Look) {
        self.value = Some(value);
        self.fade_out = None;
        if look.reduced_motion() {
            self.fade_in = None;
            self.from = 1.0;
        } else {
            self.fade_in = Some(look.tween(CHIP_FADE));
            self.from = 0.0;
        }
    }

    pub fn dismiss(&mut self, look: &Look) {
        if self.value.is_none() || self.fade_out.is_some() {
            return;
        }
        let now = Instant::now();
        let current = self.progress(now);
        if look.reduced_motion() || current <= 0.001 {
            self.clear();
        } else {
            self.from = current;
            self.fade_in = None;
            self.fade_out = Some(look.tween(OUT));
        }
    }

    pub fn clear(&mut self) {
        self.value = None;
        self.fade_in = None;
        self.fade_out = None;
        self.from = 0.0;
    }

    pub fn value(&self) -> Option<&T> {
        self.value.as_ref()
    }

    pub fn is_active(&self) -> bool {
        self.value.is_some() && self.fade_out.is_none()
    }

    pub fn progress(&self, now: Instant) -> f32 {
        if self.value.is_none() {
            return 0.0;
        }
        if let Some(out) = self.fade_out {
            lerp(self.from, 0.0, ease_in(out.progress(now)))
        } else if let Some(fade_in) = self.fade_in {
            decelerate(fade_in.progress(now))
        } else {
            1.0
        }
    }

    /// Subtle vertical travel in lp: rises 8 lp into place, eases 5 lp down on exit.
    pub fn offset(&self, now: Instant) -> f32 {
        let p = self.progress(now);
        if self.fade_out.is_some() {
            5.0 * (1.0 - p)
        } else {
            8.0 * (1.0 - p)
        }
    }

    pub fn running(&self, now: Instant) -> bool {
        self.value.is_some()
            && (self.fade_in.is_some_and(|t| t.running(now))
                || self.fade_out.is_some_and(|t| t.running(now)))
    }

    /// Prunes settled enter/exit tweens; returns true when the notice unmounts.
    pub fn tick(&mut self, now: Instant) -> bool {
        if self.fade_in.is_some_and(|t| !t.running(now)) {
            self.fade_in = None;
            self.from = 1.0;
        }
        if self.fade_out.is_some_and(|t| !t.running(now)) {
            self.clear();
            return true;
        }
        false
    }
}

/// Staggered Islands launch motion (`LAUNCH_DELAY` + `LAUNCH_STEP` per item,
/// rising `LAUNCH_RISE` lp over `LAUNCH` on ease-out cubic; chrome fading over
/// `GROUP_FADE`).
#[derive(Clone, Copy)]
pub struct Launch {
    clock: Tween,
    staggered: usize,
}

impl Launch {
    pub fn start(look: &Look, staggered: usize) -> Self {
        Self {
            clock: look.tween(0),
            staggered,
        }
    }

    /// Returns `(opacity, offset_y)` for island `index`.
    pub fn item(&self, index: usize, now: Instant) -> (f32, f32) {
        let delay = stagger(LAUNCH_DELAY, LAUNCH_STEP, index.min(self.staggered));
        let t = ease_out_cubic(self.clock.segment(delay, LAUNCH).progress(now));
        (t, LAUNCH_RISE * (1.0 - t))
    }

    pub fn group(&self, now: Instant) -> f32 {
        self.clock.segment(0, GROUP_FADE).progress(now)
    }

    pub fn running(&self, now: Instant) -> bool {
        let end = stagger(LAUNCH_DELAY, LAUNCH_STEP, self.staggered) + LAUNCH;
        self.clock.segment(end, 0).running(now)
    }
}

/// The items of a row that grow and shrink at its end, such as a password's
/// dots or a row of chips: when each appeared, and which are leaving.
#[derive(Clone, Default)]
pub struct Presence {
    born: Vec<Tween>,
    /// Index and shrink of the items that left.
    leaving: Vec<(usize, Tween)>,
}

impl Presence {
    /// `count` items already in place.
    pub fn settled(count: usize, look: &Look) -> Self {
        Self {
            born: vec![look.tween(0); count],
            leaving: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.born.len()
    }

    pub fn is_empty(&self) -> bool {
        self.born.is_empty()
    }

    /// Follows the row to `count` items: new ones appear, the ones past it
    /// leave, last first.
    pub fn sync(&mut self, count: usize, look: &Look) {
        let now = Instant::now();
        self.leaving.retain(|(_, tween)| tween.running(now));
        let had = self.born.len();
        if count > had {
            self.born.resize(count, look.tween(APPEAR));
        } else if count < had {
            for (order, index) in (count..had).rev().enumerate() {
                let delay = (VANISH_STEP * order as u64).min(VANISH_STAGGER);
                self.leaving
                    .push((index, look.tween(0).segment(delay, VANISH)));
            }
            self.born.truncate(count);
        }
    }

    /// The size of item `index`, from `APPEAR_FROM` through a small
    /// overshoot to 1.
    pub fn size(&self, index: usize, now: Instant) -> f32 {
        let t = self
            .born
            .get(index)
            .map_or(1.0, |tween| tween.progress(now));
        APPEAR_FROM + (1.0 - APPEAR_FROM) * ease_out_back(t)
    }

    /// The items that left and are still shrinking: index and size.
    pub fn leaving(&self, now: Instant) -> impl Iterator<Item = (usize, f32)> + '_ {
        self.leaving.iter().filter_map(move |(index, tween)| {
            let t = tween.progress(now);
            (t < 1.0).then(|| (*index, 1.0 - ease_in(t)))
        })
    }

    pub fn running(&self, now: Instant) -> bool {
        self.born.iter().any(|tween| tween.running(now))
            || self.leaving.iter().any(|(_, tween)| tween.running(now))
    }
}

/// A refusal's sideways shake, such as a wrong password's.
#[derive(Clone, Copy, Default)]
pub struct Shake(Option<Tween>);

impl Shake {
    pub fn start(&mut self, look: &Look) {
        self.0 = Some(look.tween(SHAKE));
    }

    /// How far to move the shaken thing sideways, in logical pixels.
    pub fn offset(&self, now: Instant) -> f32 {
        self.0
            .filter(|tween| tween.running(now))
            .map_or(0.0, |tween| {
                SHAKE_DISTANCE * denial_look::motion::shake(tween.progress(now))
            })
    }

    pub fn running(&self, now: Instant) -> bool {
        self.0.is_some_and(|tween| tween.running(now))
    }
}

/// A wave along a row of items while something is awaited, such as a
/// password being checked. It runs until stopped.
#[derive(Clone, Copy, Default)]
pub struct Pulse {
    since: Option<Instant>,
    scale: f32,
}

impl Pulse {
    /// Starts the wave, or stops it. Reduced motion never starts it.
    pub fn set(&mut self, on: bool, look: &Look) {
        if !on || look.reduced_motion() {
            self.since = None;
        } else if self.since.is_none() {
            self.since = Some(Instant::now());
            self.scale = look.duration_scale;
        }
    }

    /// The size of item `index`, 1 while the wave is off.
    pub fn size(&self, index: usize, now: Instant) -> f32 {
        self.since.map_or(1.0, |since| {
            let seconds = now.saturating_duration_since(since).as_secs_f32() / self.scale;
            denial_look::motion::pulse(seconds, index)
        })
    }

    pub fn running(&self) -> bool {
        self.since.is_some()
    }
}

/// A text cursor's blink: shown, then hidden, `BLINK` milliseconds each,
/// from when the text last changed. It costs two frames a second, which
/// `keep_blinking` asks for; `drive` needs not know about it.
#[derive(Clone, Copy)]
pub struct Blink {
    since: Instant,
}

impl Default for Blink {
    fn default() -> Self {
        Self {
            since: Instant::now(),
        }
    }
}

impl Blink {
    /// Shows the cursor from now on: typing keeps it lit.
    pub fn restart(&mut self) {
        self.since = Instant::now();
    }

    pub fn visible(&self, now: Instant) -> bool {
        (self.elapsed(now) / BLINK).is_multiple_of(2)
    }

    /// How long until it next shows or hides.
    pub fn until_change(&self, now: Instant) -> Duration {
        Duration::from_millis(BLINK - self.elapsed(now) % BLINK)
    }

    fn elapsed(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.since).as_millis() as u64
    }
}

/// Redraws the view each time its cursor shows or hides, while `blink`
/// gives a blink: none while it shows no cursor. Keep the task while the
/// view lives.
pub fn keep_blinking<V: 'static>(cx: &mut Context<V>, blink: fn(&V) -> Option<Blink>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            let Ok(wait) = this.read_with(cx, |view, _| {
                blink(view).map_or(Duration::from_millis(BLINK), |blink| {
                    blink.until_change(Instant::now())
                })
            }) else {
                break;
            };
            cx.background_executor().timer(wait).await;
            let shown = this.update(cx, |view, cx| {
                if blink(view).is_some() {
                    cx.notify();
                }
            });
            if shown.is_err() {
                break;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(scale: f32) -> Look {
        let mut look = Look::from_settings(&Default::default());
        look.duration_scale = scale;
        look
    }

    #[test]
    fn items_appear_and_leave_last_first() {
        let look = look(1.0);
        let mut presence = Presence::settled(2, &look);
        let now = Instant::now();
        assert!(!presence.running(now));
        presence.sync(5, &look);
        assert!(presence.running(Instant::now()));
        assert!(presence.size(4, Instant::now()) < 0.5);
        presence.sync(1, &look);
        let leaving: Vec<usize> = presence
            .leaving(Instant::now())
            .map(|(index, _)| index)
            .collect();
        assert_eq!(leaving, [4, 3, 2, 1]);
        assert_eq!(presence.len(), 1);
    }

    #[test]
    fn reduced_motion_finishes_at_once() {
        let look = look(0.0);
        let mut presence = Presence::default();
        presence.sync(3, &look);
        presence.sync(0, &look);
        let now = Instant::now();
        assert!(!presence.running(now));
        assert_eq!(presence.leaving(now).count(), 0);
        let mut shake = Shake::default();
        shake.start(&look);
        assert_eq!(shake.offset(now), 0.0);
        let mut pulse = Pulse::default();
        pulse.set(true, &look);
        assert!(!pulse.running());
    }

    #[test]
    fn a_cursor_blinks_from_the_last_change() {
        let blink = Blink::default();
        let start = blink.since;
        assert!(blink.visible(start));
        assert!(!blink.visible(start + Duration::from_millis(BLINK + 1)));
        assert_eq!(
            blink.until_change(start + Duration::from_millis(100)),
            Duration::from_millis(BLINK - 100)
        );
    }

    #[test]
    fn overlay_opens_closes_and_unmounts_on_tick() {
        let look = look(1.0);
        let mut overlay = Overlay::default();
        assert!(!overlay.is_visible());
        overlay.open(42u32, &look);
        assert!(overlay.is_open());
        assert!(overlay.is_visible());
        assert_eq!(overlay.active(), Some(&42));
        let later = Instant::now() + Duration::from_millis(IN + 20);
        assert_eq!(overlay.tick(later), None);
        assert!(!overlay.running(later));
        assert!((overlay.progress(later) - 1.0).abs() < 0.001);

        overlay.close(&look);
        assert!(!overlay.is_open());
        assert!(overlay.is_closing());
        assert!(overlay.is_visible());
        assert_eq!(overlay.active(), None);
        assert_eq!(overlay.shown(), Some(&42));

        let finished = Instant::now() + Duration::from_millis(OUT + 20);
        assert_eq!(overlay.tick(finished), Some(42));
        assert!(!overlay.is_visible());
        assert_eq!(overlay.progress(finished), 0.0);
    }

    #[test]
    fn overlay_and_notice_reduced_motion_are_instant() {
        let look = look(0.0);
        let now = Instant::now();

        let mut overlay = Overlay::default();
        overlay.open("sheet", &look);
        assert!(!overlay.running(now));
        assert_eq!(overlay.progress(now), 1.0);
        overlay.close(&look);
        assert!(!overlay.is_visible());

        let mut reveal = Reveal::hidden();
        reveal.set(true, &look);
        assert!(!reveal.running(now));
        assert_eq!(reveal.progress(now), 1.0);
        reveal.set(false, &look);
        assert!(!reveal.visible(now));

        let mut notice = Notice::default();
        notice.show("Saved", &look);
        assert!(!notice.running(now));
        assert_eq!(notice.progress(now), 1.0);
        notice.dismiss(&look);
        assert!(notice.value().is_none());

        let mut enter = ContentEnter::default();
        enter.rise(&look);
        assert!(!enter.running(now));
        assert_eq!(enter.offset(now), (0.0, 0.0));
        assert_eq!(enter.opacity(now), 1.0);
    }

    #[test]
    fn indicator_springs_toward_target_and_rests() {
        let look = look(1.0);
        let start = Instant::now();
        let mut ind = Indicator::new(0, &look);
        assert!(!ind.running());
        ind.set(2, start);
        assert!(ind.running());
        for frame in 1..=200 {
            ind.advance(start + Duration::from_millis(frame * 8));
        }
        assert!(!ind.running());
        assert!((ind.value() - 2.0).abs() < 0.001);
    }
}
