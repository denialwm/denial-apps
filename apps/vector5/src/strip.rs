//! The tabs of a wide window, side by side, and how they move: one that opens
//! grows out of its neighbour, one that closes gives its place to the others,
//! one that is dragged takes the places it comes to, and the light under the
//! one on screen slides from tab to tab. Only numbers are here; `wide` draws
//! them.

use std::time::Instant;

use denial_look::{Look, Spring, SpringParams, springs};

use crate::tabs::{Face, Tab};

/// A tab is no wider, and no narrower: more of them than fit are scrolled.
const WIDEST: f32 = 240.0;
const NARROWEST: f32 = 112.0;
/// The pointer drags a tab once it went this far.
const DRAGS_FROM: f32 = 5.0;

const MOVES: SpringParams = springs::SNAPPY;

pub struct Place {
    pub id: i64,
    pub face: Face,
    /// Its left end, from the first tab's.
    x: Spring,
    across: Spring,
}

impl Place {
    pub fn left(&self) -> f32 {
        self.x.value()
    }

    pub fn width(&self) -> f32 {
        self.across.value().max(0.0)
    }

    fn head_for(&mut self, x: f32, across: f32, now: Instant) {
        aim(&mut self.x, x, now);
        aim(&mut self.across, across, now);
    }

    fn advance(&mut self, now: Instant) {
        self.x.advance(now);
        self.across.advance(now);
    }

    fn moving(&self) -> bool {
        !(self.x.at_rest() && self.across.at_rest())
    }
}

/// Heads for `to`, and stays at rest where it is there.
fn aim(spring: &mut Spring, to: f32, now: Instant) {
    if spring.target() != to {
        spring.set_target(to, now);
    }
}

struct Drag {
    id: i64,
    /// Where on the tab the pointer took it.
    grip: f32,
    from: f32,
    to: f32,
    moved: bool,
}

pub struct Strip {
    /// In the order of the tabs.
    pub places: Vec<Place>,
    /// Those that were closed, until nothing of them is left.
    pub leaving: Vec<Place>,
    /// How far the tabs are scrolled.
    scroll: Spring,
    /// The room there is for them.
    room: f32,
    drag: Option<Drag>,
    /// Tabs keep this width while the pointer closes one after the other, so
    /// that the next cross comes to where it is.
    held: Option<f32>,
    current: i64,
    /// How far the light is from the tab on screen, and how much wider.
    off: Spring,
    wider: Spring,
}

impl Strip {
    pub fn new(look: &Look) -> Self {
        let still = || look.spring(MOVES, 0.0).pixels();
        Self {
            places: Vec::new(),
            leaving: Vec::new(),
            scroll: still(),
            room: 0.0,
            drag: None,
            held: None,
            current: 0,
            off: still(),
            wider: still(),
        }
    }

    fn width(&self, count: usize) -> f32 {
        let fits = self.room / count.max(1) as f32;
        self.held
            .unwrap_or(WIDEST)
            .min(fits)
            .clamp(NARROWEST, WIDEST)
    }

    /// Goes on to `now`, for `tabs` in `room`. True while anything moves.
    pub fn advance(
        &mut self,
        tabs: &[Tab],
        current: i64,
        room: f32,
        look: &Look,
        now: Instant,
    ) -> bool {
        let resized = self.room != room;
        self.room = room;
        let before = self.light();
        let had = self.places.len();
        let first = had == 0;
        let width = self.width(tabs.len());

        let mut old = std::mem::take(&mut self.places);
        let mut end = 0.0;
        for (index, tab) in tabs.iter().enumerate() {
            let x = index as f32 * width;
            let mut place = match old.iter().position(|place| place.id == tab.id) {
                Some(at) => old.swap_remove(at),
                None => {
                    // It opens where the one before it ends.
                    let from = if first { (x, width) } else { (end, 0.0) };
                    let spring = |value| look.spring(MOVES, value).pixels();
                    Place {
                        id: tab.id,
                        face: tab.face(),
                        x: spring(from.0),
                        across: spring(from.1),
                    }
                }
            };
            place.face = tab.face();
            if resized {
                place.x.jump(x);
                place.across.jump(width);
            }
            place.head_for(x, width, now);
            place.advance(now);
            end = place.left() + place.width();
            self.places.push(place);
        }
        for mut place in old {
            let x = place.x.target();
            place.head_for(x, 0.0, now);
            self.leaving.push(place);
        }
        self.leaving.retain_mut(|place| {
            place.advance(now);
            place.width() > 1.0
        });

        let whole = tabs.len() as f32 * width;
        let most = (whole - room).max(0.0);
        let mut scroll = self.scroll.target();
        if current != self.current || tabs.len() > had {
            // The tab on screen is in sight.
            if let Some(at) = tabs.iter().position(|tab| tab.id == current) {
                let x = at as f32 * width;
                scroll = scroll.clamp((x + width - room).min(x), x);
            }
        }
        aim(&mut self.scroll, scroll.clamp(0.0, most), now);
        self.scroll.advance(now);

        if let Some(drag) = self.drag.as_ref().filter(|drag| drag.moved) {
            let x = (drag.to - drag.grip + self.scroll.value()).clamp(0.0, whole - width);
            if let Some(place) = self.places.iter_mut().find(|place| place.id == drag.id) {
                place.x.jump(x);
            }
        }

        if current != self.current {
            self.current = current;
            if let (Some((x, across)), Some(place)) = (before, self.place(current)) {
                let (off, wider) = (x - place.left(), across - place.width());
                self.off.jump(off);
                self.wider.jump(wider);
                aim(&mut self.off, 0.0, now);
                aim(&mut self.wider, 0.0, now);
            }
        }
        self.off.advance(now);
        self.wider.advance(now);
        self.moving()
    }

    fn moving(&self) -> bool {
        self.places.iter().any(Place::moving)
            || !self.leaving.is_empty()
            || [&self.scroll, &self.off, &self.wider]
                .iter()
                .any(|spring| !spring.at_rest())
    }

    fn place(&self, id: i64) -> Option<&Place> {
        self.places.iter().find(|place| place.id == id)
    }

    /// The left end and the width of what is lit, from the first tab's.
    pub fn light(&self) -> Option<(f32, f32)> {
        let place = self.place(self.current)?;
        Some((
            place.left() + self.off.value(),
            (place.width() + self.wider.value()).max(0.0),
        ))
    }

    pub fn scrolled(&self) -> f32 {
        self.scroll.value()
    }

    pub fn room(&self) -> f32 {
        self.room
    }

    /// Where the last tab ends on screen.
    pub fn end(&self) -> f32 {
        let place = self.places.last();
        let end = place.map_or(0.0, |place| place.left() + place.width());
        (end - self.scrolled()).min(self.room)
    }

    pub fn scroll_by(&mut self, by: f32) {
        // `advance` keeps it within the tabs.
        self.scroll
            .set_target(self.scroll.target() + by, Instant::now());
    }

    /// A tab was closed at its cross: the others keep their width.
    pub fn hold(&mut self) {
        self.held = Some(self.width(self.places.len()));
    }

    /// The pointer left. True if that moves anything.
    pub fn let_go(&mut self) -> bool {
        self.held.take().is_some()
    }

    /// The pointer went down on a tab, at `x` on the strip.
    pub fn take(&mut self, id: i64, x: f32) {
        let Some(left) = self.place(id).map(Place::left) else {
            return;
        };
        self.drag = Some(Drag {
            id,
            grip: x + self.scrolled() - left,
            from: x,
            to: x,
            moved: false,
        });
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// The tab the pointer has, and where on it.
    pub fn held(&self) -> Option<(i64, f32)> {
        self.drag.as_ref().map(|drag| (drag.id, drag.grip))
    }

    /// Which place `x` on the strip is over, for one more tab.
    pub fn place_at(&self, x: f32) -> usize {
        let count = self.places.len();
        let at = (x + self.scrolled()) / self.width(count + 1);
        (at.max(0.0) as usize).min(count)
    }

    /// The pointer came back to `x` with the tab it had taken at `grip`.
    pub fn resume(&mut self, id: i64, grip: f32, x: f32) {
        self.drag = Some(Drag {
            id,
            grip,
            from: x,
            to: x,
            moved: true,
        });
    }

    /// The tab that is off its place.
    pub fn dragged(&self) -> Option<i64> {
        let drag = self.drag.as_ref().filter(|drag| drag.moved)?;
        Some(drag.id)
    }

    /// The pointer is at `x` with the tab it took: which one that is, and the
    /// place it is over now.
    pub fn drag(&mut self, x: f32) -> Option<(i64, usize)> {
        let count = self.places.len();
        let width = self.width(count);
        let scrolled = self.scrolled();
        let drag = self.drag.as_mut()?;
        drag.to = x;
        drag.moved |= (x - drag.from).abs() > DRAGS_FROM;
        if !drag.moved || count == 0 {
            return None;
        }
        let middle = x - drag.grip + scrolled + width / 2.0;
        let at = (middle / width).max(0.0) as usize;
        Some((drag.id, at.min(count - 1)))
    }

    pub fn drop(&mut self) {
        self.drag = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;

    fn tabs(ids: &[i64]) -> Vec<Tab> {
        ids.iter().map(|id| Tab::new(*id, "https://a.b/")).collect()
    }

    fn settled(strip: &mut Strip, tabs: &[Tab], current: i64, room: f32, look: &Look) {
        let mut now = Instant::now();
        while strip.advance(tabs, current, room, look, now) {
            now += Duration::from_millis(8);
        }
    }

    #[test]
    fn tabs_open_close_and_stay_in_sight() {
        let look = Look::from_settings(&json!({}));
        let mut strip = Strip::new(&look);
        // The first are there at once.
        assert!(!strip.advance(&tabs(&[1, 2]), 1, 1000.0, &look, Instant::now()));
        assert_eq!(strip.light(), Some((0.0, WIDEST)));
        // One more grows, and the light goes there without a jump.
        let three = tabs(&[1, 2, 3]);
        assert!(strip.advance(&three, 3, 1000.0, &look, Instant::now()));
        assert!(strip.places[2].width() < 1.0);
        assert_eq!(strip.light().map(|(x, _)| x.round()), Some(0.0));
        settled(&mut strip, &three, 3, 1000.0, &look);
        assert_eq!(strip.light(), Some((2.0 * WIDEST, WIDEST)));
        // One that closes leaves its place to the next.
        settled(&mut strip, &tabs(&[1, 3]), 3, 1000.0, &look);
        assert!(strip.leaving.is_empty());
        assert_eq!(strip.places[1].left(), WIDEST);
        // More than fit are scrolled to the one on screen.
        let many = tabs(&(1..=20).collect::<Vec<_>>());
        settled(&mut strip, &many, 20, 1000.0, &look);
        assert_eq!(strip.scrolled(), 20.0 * NARROWEST - 1000.0);
        assert_eq!(strip.end(), 1000.0);
    }

    #[test]
    fn a_dragged_tab_takes_the_place_it_is_over() {
        let look = Look::from_settings(&json!({}));
        let mut strip = Strip::new(&look);
        let three = tabs(&[1, 2, 3]);
        settled(&mut strip, &three, 1, 1000.0, &look);
        strip.take(1, 20.0);
        assert_eq!(strip.drag(22.0), None);
        assert_eq!(strip.drag(20.0 + WIDEST), Some((1, 1)));
        assert_eq!(strip.drag(5000.0), Some((1, 2)));
        assert_eq!(strip.drag(-50.0), Some((1, 0)));
        strip.drop();
        assert!(!strip.dragging());
        // It is taken out, and comes back over the last one.
        let two = tabs(&[2, 3]);
        settled(&mut strip, &two, 2, 1000.0, &look);
        assert_eq!(strip.place_at(WIDEST + 30.0), 1);
        assert_eq!(strip.place_at(5000.0), 2);
        assert_eq!(strip.place_at(-9.0), 0);
        strip.resume(1, 20.0, WIDEST + 30.0);
        strip.advance(&tabs(&[2, 1, 3]), 1, 1000.0, &look, Instant::now());
        assert_eq!(strip.dragged(), Some(1));
        assert_eq!(strip.places[1].left(), WIDEST + 10.0);
    }
}
