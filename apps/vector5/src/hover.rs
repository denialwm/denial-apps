//! What a pointer does to what is under it: it lights up and fades again,
//! where GPUI's own hover style would switch.

use std::rc::Rc;
use std::time::{Duration, Instant};

use denial_look::{Look, Spring, SpringParams, lerp, lerp_rgb, springs};
use denial_look_gpui::{Icon, color, control_fill, icon, motion, solid};
use gpui::{
    AbsoluteLength, App, CornersRefinement, Div, Entity, Hsla, IntoElement, Pixels, RenderOnce,
    Stateful, Svg, TimedTransformation, Transformation, Window, div, prelude::*, px,
};

/// The foreground at this alpha is over what the pointer is on.
pub const HOVER: f32 = 0.11;
/// It comes and goes within about 150 ms.
const LIGHTS: SpringParams = SpringParams::new(900.0, 60.0);
/// A turn of what says that a page loads.
const TURN: Duration = Duration::from_millis(900);

/// How much the pointer is on an element: 0 not at all, 1 for a while.
pub struct Over(Spring);

/// The state of the element that draws this, kept under `id` in it, and how
/// far it is. Asks for frames until it is there.
pub fn over(look: &Look, window: &mut Window, cx: &mut App) -> (Entity<Over>, f32) {
    let state = window.use_keyed_state("over", cx, |_, _| Over(look.spring(LIGHTS, 0.0)));
    let (at, moving) = state.update(cx, |over, _| {
        let at = over.0.advance(Instant::now());
        (at, !over.0.at_rest())
    });
    motion::drive(window, moving);
    (state, at.clamp(0.0, 1.0))
}

/// Has `element` tell `state` of the pointer.
pub fn follows(element: Stateful<Div>, state: Entity<Over>) -> Stateful<Div> {
    element.on_hover(move |on, _, cx| {
        let to = if *on { 1.0 } else { 0.0 };
        state.update(cx, |over, cx| {
            over.0.set_target(to, Instant::now());
            cx.notify();
        });
    })
}

/// The light itself, over the whole of the element it is the first child of.
#[derive(IntoElement)]
pub struct Glow {
    look: Rc<Look>,
    corners: CornersRefinement<AbsoluteLength>,
}

impl Glow {
    pub fn new(look: Rc<Look>, corners: CornersRefinement<AbsoluteLength>) -> Self {
        Self { look, corners }
    }
}

impl RenderOnce for Glow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (state, at) = over(&self.look, window, cx);
        let mut light = div()
            .id("light")
            .absolute()
            .inset_0()
            .bg(color(self.look.palette.foreground, HOVER * at));
        light.style().corner_radii = self.corners;
        follows(light, state)
    }
}

/// Puts the light under what `element` gets from here on, as round as it is.
pub fn glows(mut element: Stateful<Div>, look: &Rc<Look>) -> Stateful<Div> {
    let corners = element.style().corner_radii.clone();
    element.child(Glow::new(look.clone(), corners))
}

/// The turning icon of what loads. The window turns it by itself: nothing is
/// drawn anew for it.
pub fn spinner(size: Pixels, tint: Hsla) -> Svg {
    icon(Icon::Progress, size, tint).with_timed_transformation(
        TimedTransformation::rotation(TURN, Transformation::default()).with_max_fps(60.0),
    )
}

/// A switch, whose knob slides. It is in an element with an id of its own.
#[derive(IntoElement)]
pub struct Toggle {
    look: Rc<Look>,
    on: bool,
}

impl Toggle {
    pub fn new(look: Rc<Look>, on: bool) -> Self {
        Self { look, on }
    }
}

impl RenderOnce for Toggle {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = &self.look;
        let to = if self.on { 1.0 } else { 0.0 };
        let state = window.use_keyed_state("toggle", cx, |_, _| look.spring(springs::SNAPPY, to));
        let (at, moving) = state.update(cx, |spring, _| {
            let now = Instant::now();
            if spring.target() != to {
                spring.set_target(to, now);
            }
            (spring.advance(now), !spring.at_rest())
        });
        motion::drive(window, moving);
        let at = at.clamp(0.0, 1.0);
        let knob = lerp_rgb(look.palette.secondary, look.on_accent, at);
        div()
            .relative()
            .w(px(45.))
            .h(px(26.))
            .rounded_full()
            .bg(control_fill(look))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded_full()
                    .bg(color(look.accent, at)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(3.))
                    .left(px(lerp(3.0, 22.0, at)))
                    .size(px(20.))
                    .rounded_full()
                    .bg(solid(knob)),
            )
    }
}
