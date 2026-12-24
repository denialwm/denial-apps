//! The small things that move on a phone besides its screens: what says that a
//! page is on its way, and what would otherwise change from one frame to the
//! next.

use std::rc::Rc;
use std::time::{Duration, Instant};

use denial_look::motion::{IN, IN_RISE};
use denial_look::{Look, Spring, Tween, decelerate, springs};
use denial_look_gpui::{color, control_fill, motion, solid};
use gpui::{
    AnyElement, App, Div, FontWeight, IntoElement, RenderOnce, SharedString, Svg,
    TimedTransformation, Transformation, Window, div, prelude::*, px, svg,
};

/// A page that is there within this time is not waited for on screen.
const PATIENCE: u64 = 180;
/// What stands where a page will be, and the site's icon in it.
const RING: f32 = 92.0;
const FACE: f32 = 48.0;
const TURN: Duration = Duration::from_millis(1100);

const TRACK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 92 92" fill="none" stroke="#000" stroke-width="3"><circle cx="46" cy="46" r="43"/></svg>"##;
const ARC: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 92 92" fill="none" stroke="#000" stroke-width="3" stroke-linecap="round"><path d="M46 3a43 43 0 0 1 43 43"/></svg>"##;

/// The side of the site's icon in `ring`.
pub const RING_FACE: f32 = FACE;

/// When what stands for a page that is not there yet comes.
pub fn waits(look: &Look) -> Tween {
    look.tween(0).segment(PATIENCE, IN)
}

/// What stands where a page will be: `face`, the site's icon, in a ring that
/// turns. The window turns it by itself, as `hover::spinner`.
pub fn ring(look: &Look, face: Div, waits: Tween) -> Div {
    let come = decelerate(waits.progress(Instant::now()));
    let part =
        |data: &'static [u8]| -> Svg { svg().data(data).absolute().inset_0().size(px(RING)) };
    let turning = TimedTransformation::rotation(TURN, Transformation::default()).with_max_fps(60.0);
    div()
        .flex_none()
        .relative()
        .top(px((1.0 - come) * IN_RISE))
        .opacity(come)
        .size(px(RING))
        .flex()
        .items_center()
        .justify_center()
        .child(part(TRACK).text_color(color(look.palette.foreground, 0.10)))
        .child(
            part(ARC)
                .text_color(solid(look.accent_text))
                .with_timed_transformation(turning),
        )
        .child(face)
}

/// One of several things in the same place: another `kind` than before fades
/// in. It is in an element with an id of its own.
#[derive(IntoElement)]
pub struct Swap {
    look: Rc<Look>,
    kind: usize,
    child: AnyElement,
}

impl Swap {
    pub fn new(look: Rc<Look>, kind: usize, child: impl IntoElement) -> Self {
        Self {
            look,
            kind,
            child: child.into_any_element(),
        }
    }
}

impl RenderOnce for Swap {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state("swap", cx, |_, _| (self.kind, self.look.tween(0)));
        let came = state.update(cx, |(kind, came), _| {
            if std::mem::replace(kind, self.kind) != self.kind {
                *came = self.look.tween(IN);
            }
            *came
        });
        let now = Instant::now();
        motion::drive(window, came.running(now));
        div()
            .flex_none()
            .opacity(decelerate(came.progress(now)))
            .child(self.child)
    }
}

/// How many tabs there are, in its frame: another number rolls in, from below
/// when there are more.
#[derive(IntoElement)]
pub struct Count {
    look: Rc<Look>,
    count: usize,
}

struct Rolls {
    from: usize,
    to: usize,
    motion: Tween,
}

impl Count {
    pub fn new(look: Rc<Look>, count: usize) -> Self {
        Self { look, count }
    }
}

impl RenderOnce for Count {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        const SIDE: f32 = 20.0;
        const EDGE: f32 = 1.8;
        let (look, count) = (&self.look, self.count);
        let state = window.use_keyed_state("count", cx, |_, _| Rolls {
            from: count,
            to: count,
            motion: look.tween(0),
        });
        let (from, motion) = state.update(cx, |rolls, _| {
            if rolls.to != count {
                rolls.from = std::mem::replace(&mut rolls.to, count);
                rolls.motion = look.tween(IN);
            }
            (rolls.from, rolls.motion)
        });
        let now = Instant::now();
        let left = 1.0 - decelerate(motion.progress(now));
        motion::drive(window, motion.running(now));
        let inside = SIDE - 2.0 * EDGE;
        let from_below = if count > from { 1.0 } else { -1.0 };
        let number = |count: usize, at: f32| {
            let text: SharedString = count.min(99).to_string().into();
            div()
                .absolute()
                .left_0()
                .top(px(at * from_below * inside))
                .size(px(inside))
                .flex()
                .items_center()
                .justify_center()
                .child(text)
        };
        div()
            .relative()
            .size(px(SIDE))
            .overflow_hidden()
            .rounded(px(6.))
            .border(px(EDGE))
            .border_color(solid(look.palette.foreground))
            .text_size(px(10.5))
            .font_weight(FontWeight::BOLD)
            .when(left > 0.0, |frame| frame.child(number(from, left - 1.0)))
            .child(number(count, left))
    }
}

/// How far a download is. It glides from what Firefox said last to what it
/// says now. It is in an element with an id of its own.
#[derive(IntoElement)]
pub struct Progress {
    look: Rc<Look>,
    at: f32,
}

impl Progress {
    pub fn new(look: Rc<Look>, at: f32) -> Self {
        Self {
            look,
            at: at.clamp(0.0, 1.0),
        }
    }
}

impl RenderOnce for Progress {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = &self.look;
        let state =
            window.use_keyed_state("progress", cx, |_, _| look.spring(springs::SETTLE, self.at));
        let (at, moving) = state.update(cx, |spring: &mut Spring, _| {
            let (now, to) = (Instant::now(), self.at);
            if spring.target() != to {
                spring.set_target(to, now);
            }
            (spring.advance(now), !spring.at_rest())
        });
        motion::drive(window, moving);
        div()
            .mt(px(4.))
            .h(px(4.))
            .rounded_full()
            .bg(control_fill(look))
            .child(
                div()
                    .h_full()
                    .w(gpui::relative(at.clamp(0.0, 1.0)))
                    .rounded_full()
                    .bg(solid(look.accent)),
            )
    }
}
