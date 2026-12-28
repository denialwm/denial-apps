//! The zoom between a tab's card and its page: one picture that moves from
//! the one's place to the other's.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use denial_look::{Look, Spring, lerp, springs};
use gpui::{
    Bounds, Corners, Div, Hsla, Pixels, RenderImage, Window, canvas, div, fill, point, prelude::*,
    px, size,
};

use crate::home;
use crate::sites::Site;

/// Where the card's picture is, as the grid laid it out in this frame.
pub type CardPlace = Rc<Cell<Option<Bounds<Pixels>>>>;

pub struct Hero {
    pub tab: i64,
    /// None for a tab at its home, which is drawn itself, and for a page no
    /// picture was made of yet: a pane that grows into the window.
    pub picture: Option<Arc<RenderImage>>,
    /// 0 is the page, 1 the card.
    at: Spring,
    /// The tab is at its home.
    pub home: bool,
    /// The home was over the page as it left: the picture comes as that goes.
    pub under_home: bool,
    /// The page is still over its picture, which no frame has shown yet.
    pub starting: bool,
    /// Waiting one frame for the cached tab grid to redraw its landed card.
    pub finishing: bool,
}

impl Hero {
    pub fn new(tab: i64, picture: Option<Arc<RenderImage>>, look: &Look, card: bool) -> Self {
        Self {
            tab,
            picture,
            at: look.spring(springs::GENTLE, if card { 1.0 } else { 0.0 }),
            home: false,
            under_home: false,
            starting: false,
            finishing: false,
        }
    }

    pub fn head_for(&mut self, card: bool) {
        self.at
            .set_target(if card { 1.0 } else { 0.0 }, Instant::now());
    }

    pub fn advance(&mut self, now: Instant) {
        self.at.advance(now);
    }

    /// 0 at the page, 1 at the card, a little past them on the way.
    pub fn at(&self) -> f32 {
        self.at.value()
    }

    pub fn moving(&self) -> bool {
        !self.at.at_rest()
    }

    /// It has arrived at its page.
    pub fn at_page(&self) -> bool {
        !self.moving() && self.at.target() == 0.0
    }

    /// It has arrived at a page it has no picture of.
    pub fn is_bare(&self) -> bool {
        self.at_page() && self.picture.is_none() && !self.home
    }

    /// Draws it over the window, between `page` and the card.
    #[allow(clippy::too_many_arguments)]
    pub fn element(
        &self,
        page: Bounds<Pixels>,
        card: CardPlace,
        radius: Pixels,
        pane: Hsla,
        look: Rc<Look>,
        sites: Rc<[Site]>,
        gap: f32,
    ) -> Div {
        let at = self.at();
        let shown = at.clamp(0.0, 1.0);
        let corners = Corners::all(radius * shown);
        let picture = self.picture.clone();
        let place = {
            let card = card.clone();
            // A card out of sight: the page shrinks where it is.
            move || {
                let card = card.get().unwrap_or_else(|| {
                    let small = page.size.map(|side| side * 0.5);
                    Bounds::new(
                        page.center() - point(small.width / 2., small.height / 2.),
                        small,
                    )
                });
                between(page, card, at)
            }
        };
        let layer = div().absolute().inset_0();
        if !self.home
            && let Some(picture) = picture
        {
            let opacity = if self.under_home {
                (3.0 * shown).min(1.0)
            } else {
                1.0
            };
            return layer.opacity(opacity).child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| paint(window, &picture, place(), corners, shown),
                )
                .size_full(),
            );
        }
        let labels = (1.0 - 3.0 * shown).max(0.0);
        let home = self.home.then(|| {
            let place = place.clone();
            home::small(look, sites, page.size, gap, labels, move |_| place())
        });
        layer
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        let mut pane = pane;
                        pane.a *= shown;
                        window.paint_quad(fill(place(), pane).corner_radii(corners));
                    },
                )
                .absolute()
                .inset_0(),
            )
            .children(home)
    }
}

fn between(from: Bounds<Pixels>, to: Bounds<Pixels>, at: f32) -> Bounds<Pixels> {
    let mix = |a: Pixels, b: Pixels| px(lerp(a.into(), b.into(), at));
    Bounds::new(
        point(
            mix(from.origin.x, to.origin.x),
            mix(from.origin.y, to.origin.y),
        ),
        size(
            mix(from.size.width, to.size.width).max(px(1.)),
            mix(from.size.height, to.size.height).max(px(1.)),
        ),
    )
}

/// Paints a page's picture as wide as `bounds`, its top first. One that is too
/// low for it, as of a window that had another shape, is made larger until it
/// fills a card (`filled` 1), and as large as it was on its page (0).
fn paint(
    window: &mut Window,
    picture: &Arc<RenderImage>,
    bounds: Bounds<Pixels>,
    corners: Corners<Pixels>,
    filled: f32,
) {
    let whole = picture.size(0);
    let shape = whole.height.0.max(1) as f32 / whole.width.0.max(1) as f32;
    let image = covering(bounds, shape, filled);
    if image.size.height < bounds.size.height {
        window.paint_quad(fill(bounds, gpui::white()).corner_radii(corners));
    }
    if let Err(error) = window.paint_image(bounds, image, corners, picture.clone(), 0, false) {
        eprintln!("vector5: a preview: {error}");
    }
}

/// Where a picture of that height, of its width, goes in `bounds`.
fn covering(bounds: Bounds<Pixels>, shape: f32, filled: f32) -> Bounds<Pixels> {
    let height = bounds.size.width * shape;
    let larger = (bounds.size.height / height).max(1.0);
    let scale = lerp(1.0, larger, filled);
    let width = bounds.size.width * scale;
    let left = bounds.origin.x - (width - bounds.size.width) / 2.0;
    Bounds::new(point(left, bounds.origin.y), size(width, height * scale))
}

/// A page's picture where the page is, in the window's own place for it.
pub fn page(picture: Arc<RenderImage>, place: Bounds<Pixels>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let place = Bounds::new(bounds.origin + place.origin, place.size);
            paint(window, &picture, place, Corners::default(), 0.0);
        },
    )
    .size_full()
}

/// A page's picture in its card.
pub fn still(picture: Arc<RenderImage>, radius: Pixels) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| paint(window, &picture, bounds, Corners::all(radius), 1.0),
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goes_from_the_page_to_the_card() {
        let bounds =
            |x, y, width, height| Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
        let (page, card) = (bounds(0., 80., 400., 800.), bounds(20., 200., 180., 240.));
        assert_eq!(between(page, card, 0.0), page);
        assert_eq!(between(page, card, 1.0), card);
        assert_eq!(between(page, card, 0.5), bounds(10., 140., 290., 520.));
        // A picture that is too low fills its card and keeps its middle.
        assert_eq!(covering(card, 0.5, 1.0), bounds(-130., 200., 480., 240.));
        assert_eq!(covering(card, 0.5, 0.0), bounds(20., 200., 180., 90.));
        assert_eq!(covering(card, 2.0, 1.0), bounds(20., 200., 180., 360.));
        // A spring's overshoot never turns it inside out.
        assert!(between(page, bounds(0., 0., 1., 1.), 1.1).size.width >= px(1.));
    }
}
