//! The scroll bar of a list that a mouse works: a thumb in the gutter at the
//! list's right, as long as the share of the list on screen. It is dragged,
//! and a press beside it brings it there. A phone's lists go without: the
//! finger is on the list itself.

use std::cell::Cell;
use std::rc::Rc;

use denial_look::Look;
use denial_look::mobile::CONTENT_EDGE;
use gpui::{
    App, Bounds, CursorStyle, DispatchPhase, Element, ElementId, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, InspectorElementId, LayoutId, ListState, MouseButton, MouseDownEvent,
    MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels, Position, ScrollHandle, Style,
    UniformListScrollHandle, Window, fill, point, px, relative, size,
};

use crate::color;

/// The thumb never gets shorter than this, so it stays easy to grab in a
/// list of thousands.
const SHORTEST: f32 = 36.0;
/// Clear above and below the track.
const ENDS: f32 = 3.0;
/// The thumb's width at rest, and under the pointer.
const THIN: f32 = 5.0;
const WIDE: f32 = 8.0;
/// The thumb's share of the foreground at rest, under the pointer and held.
const REST: f32 = 0.24;
const HOVERED: f32 = 0.42;
const HELD: f32 = 0.56;

/// What a [`scroll_bar`] shows and moves.
pub trait Scrolled: Clone + 'static {
    /// How much of the list is on screen.
    fn shown(&self) -> f32;
    /// How far the list scrolls from its first item to its last, 0 when all
    /// of it is on screen.
    fn reach(&self) -> f32;
    /// How far it is scrolled.
    fn at(&self) -> f32;
    /// Scrolls to `at`, or to the very end.
    fn go(&self, at: f32, end: bool);
    /// The thumb was taken, or let go.
    fn held(&self, _held: bool) {}
}

impl Scrolled for ListState {
    fn shown(&self) -> f32 {
        f32::from(self.viewport_bounds().size.height)
    }

    fn reach(&self) -> f32 {
        f32::from(self.max_offset_for_scrollbar().y)
    }

    fn at(&self) -> f32 {
        -f32::from(self.scroll_px_offset_for_scrollbar().y)
    }

    fn go(&self, at: f32, end: bool) {
        // The rows at the end may be taller than the list took them for.
        if end {
            self.scroll_to_end();
        } else {
            self.set_offset_from_scrollbar(point(px(0.), px(-at)));
        }
    }

    fn held(&self, held: bool) {
        if held {
            self.scrollbar_drag_started();
        } else {
            self.scrollbar_drag_ended();
        }
    }
}

impl Scrolled for ScrollHandle {
    fn shown(&self) -> f32 {
        f32::from(self.bounds().size.height)
    }

    fn reach(&self) -> f32 {
        f32::from(self.max_offset().y)
    }

    fn at(&self) -> f32 {
        -f32::from(self.offset().y)
    }

    fn go(&self, at: f32, _end: bool) {
        self.set_offset(point(self.offset().x, px(-at)));
    }
}

impl Scrolled for UniformListScrollHandle {
    fn shown(&self) -> f32 {
        self.0.borrow().base_handle.shown()
    }

    fn reach(&self) -> f32 {
        self.0.borrow().base_handle.reach()
    }

    fn at(&self) -> f32 {
        self.0.borrow().base_handle.at()
    }

    fn go(&self, at: f32, end: bool) {
        self.0.borrow().base_handle.go(at, end);
    }
}

/// Where the thumb is on a track of `track`: its start and its length.
/// None when the whole list is on screen, or the track has no room.
fn thumb(track: f32, shown: f32, reach: f32, at: f32) -> Option<(f32, f32)> {
    if reach < 1.0 || shown <= 0.0 || track < SHORTEST * 1.5 {
        return None;
    }
    let length = (track * shown / (shown + reach)).max(SHORTEST);
    let start = (track - length) * (at / reach).clamp(0.0, 1.0);
    Some((start, length))
}

/// How far a list of `reach` is scrolled with its thumb, `length` long, at
/// `start` on a track of `track`, and whether that is the end.
fn scrolled(track: f32, length: f32, start: f32, reach: f32) -> (f32, bool) {
    let room = (track - length).max(1.0);
    let share = (start / room).clamp(0.0, 1.0);
    (share * reach, share >= 1.0)
}

/// The scroll bar of `list`, over the list's right gutter. Put it in the
/// list's own box after the list, so it reads what the list just laid out;
/// `top` and `bottom` lp stay clear of it, where bars float over the list.
pub fn scroll_bar<S: Scrolled>(
    id: impl Into<ElementId>,
    list: &S,
    look: &Look,
    top: f32,
    bottom: f32,
) -> ScrollBar<S> {
    ScrollBar {
        id: id.into(),
        list: list.clone(),
        ink: color(look.palette.foreground, 1.0),
        top,
        bottom,
    }
}

pub struct ScrollBar<S> {
    id: ElementId,
    list: S,
    ink: Hsla,
    top: f32,
    bottom: f32,
}

/// What a bar keeps between frames.
#[derive(Default)]
struct Hand {
    /// While the thumb is held: how far down it the pointer took it, and
    /// where its start is. The list measures its rows as they come by, so
    /// the thumb follows the pointer and not the list.
    held: Cell<Option<(f32, f32)>>,
    hovered: Cell<bool>,
}

#[doc(hidden)]
pub struct Drawn {
    hand: Rc<Hand>,
    hitbox: Hitbox,
    /// The track's top in the window and its height, and the thumb's length.
    origin: f32,
    track: f32,
    start: f32,
    length: f32,
}

impl<S: Scrolled> Element for ScrollBar<S> {
    type RequestLayoutState = ();
    type PrepaintState = Option<Drawn>;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        style.inset.top = px(0.).into();
        style.inset.right = px(0.).into();
        style.size.width = px(CONTENT_EDGE).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        _cx: &mut App,
    ) -> Option<Drawn> {
        let hand = window.with_element_state(id?, |hand: Option<Rc<Hand>>, _| {
            let hand = hand.unwrap_or_default();
            (hand.clone(), hand)
        });
        let origin = f32::from(bounds.top()) + self.top + ENDS;
        let track = f32::from(bounds.size.height) - self.top - self.bottom - 2.0 * ENDS;
        let Some((start, length)) =
            thumb(track, self.list.shown(), self.list.reach(), self.list.at())
        else {
            hand.held.set(None);
            hand.hovered.set(false);
            return None;
        };
        let start = hand
            .held
            .get()
            .map_or(start, |(_, start)| start.clamp(0.0, track - length));
        let strip = Bounds::new(
            point(bounds.left(), px(origin - ENDS)),
            size(bounds.size.width, px(track + 2.0 * ENDS)),
        );
        Some(Drawn {
            hitbox: window.insert_hitbox(strip, HitboxBehavior::BlockMouseExceptScroll),
            hand,
            origin,
            track,
            start,
            length,
        })
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        drawn: &mut Option<Drawn>,
        window: &mut Window,
        _cx: &mut App,
    ) {
        let Some(drawn) = drawn.take() else {
            return;
        };
        let Drawn {
            hand,
            hitbox,
            origin,
            track,
            start,
            length,
        } = drawn;
        let held = hand.held.get().is_some();
        let hovered = held || hand.hovered.get();
        let width = if hovered { WIDE } else { THIN };
        let alpha = match (held, hovered) {
            (true, _) => HELD,
            (_, true) => HOVERED,
            _ => REST,
        };
        let left = f32::from(bounds.left()) + (f32::from(bounds.size.width) - width) / 2.0;
        window.paint_quad(
            fill(
                Bounds::new(
                    point(px(left), px(origin + start)),
                    size(px(width), px(length)),
                ),
                self.ink.opacity(alpha),
            )
            .corner_radii(px(width / 2.0)),
        );
        window.set_cursor_style(CursorStyle::Arrow, &hitbox);

        let view = window.current_view();
        // Brings the thumb's start to `to` and the list with it.
        let place = {
            let list = self.list.clone();
            let hand = hand.clone();
            move |grip: f32, to: f32| {
                let to = to.clamp(0.0, (track - length).max(0.0));
                hand.held.set(Some((grip, to)));
                let (at, end) = scrolled(track, length, to, list.reach());
                list.go(at, end);
            }
        };

        window.on_mouse_event({
            let hitbox = hitbox.clone();
            let list = self.list.clone();
            let place = place.clone();
            move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble
                    || event.button != MouseButton::Left
                    || !hitbox.is_hovered(window)
                {
                    return;
                }
                let y = f32::from(event.position.y) - origin;
                let grip = y - start;
                list.held(true);
                if (0.0..=length).contains(&grip) {
                    place(grip, start);
                } else {
                    place(length / 2.0, y - length / 2.0);
                }
                window.prevent_default();
                cx.stop_propagation();
                cx.notify(view);
            }
        });
        window.on_mouse_event({
            let hand = hand.clone();
            let list = self.list.clone();
            move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                if let Some((grip, before)) = hand.held.get() {
                    if event.pressed_button != Some(MouseButton::Left) {
                        // The button came up where the window did not see it.
                        hand.held.set(None);
                        list.held(false);
                        cx.notify(view);
                        return;
                    }
                    place(grip, f32::from(event.position.y) - origin - grip);
                    if hand.held.get() != Some((grip, before)) {
                        cx.notify(view);
                    }
                    cx.stop_propagation();
                    return;
                }
                let hovered = hitbox.is_hovered(window);
                if hand.hovered.replace(hovered) != hovered {
                    cx.notify(view);
                }
            }
        });
        window.on_mouse_event({
            let hand = hand.clone();
            move |_: &MouseExitEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture
                    && hand.held.get().is_none()
                    && hand.hovered.replace(false)
                {
                    cx.notify(view);
                }
            }
        });
        window.on_mouse_event({
            let list = self.list.clone();
            move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture
                    && event.button == MouseButton::Left
                    && hand.held.take().is_some()
                {
                    list.held(false);
                    cx.stop_propagation();
                    cx.notify(view);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thumb_shows_the_share_on_screen() {
        assert_eq!(thumb(400.0, 400.0, 0.0, 0.0), None);
        assert_eq!(thumb(40.0, 40.0, 4000.0, 0.0), None);
        assert_eq!(thumb(400.0, 400.0, 400.0, 0.0), Some((0.0, 200.0)));
        assert_eq!(thumb(400.0, 400.0, 400.0, 400.0), Some((200.0, 200.0)));
        // A long list keeps a thumb that can be grabbed, and it still
        // reaches both ends.
        let (start, length) = thumb(400.0, 400.0, 400_000.0, 400_000.0).unwrap();
        assert_eq!(length, SHORTEST);
        assert_eq!(start + length, 400.0);
    }

    #[test]
    fn the_list_goes_where_the_thumb_is() {
        for at in [0.0, 100.0, 2500.0, 9000.0] {
            let (start, length) = thumb(600.0, 600.0, 9000.0, at).unwrap();
            let (back, end) = scrolled(600.0, length, start, 9000.0);
            assert!((back - at).abs() < 0.1, "{at} came back as {back}");
            assert_eq!(end, at == 9000.0);
        }
    }
}
