//! The settings and the lists come in from the side, and push what was there
//! out: the home, or a picture of the page. Back brings that in again, from
//! wherever the two are.

use std::sync::Arc;
use std::time::Instant;

use denial_look::{Look, Spring, springs};
use gpui::RenderImage;

use crate::browser::View;

pub struct Slide {
    /// The one that comes from the right.
    pub screen: View,
    /// What it takes the place of: the home, or a tab's page.
    pub base: View,
    pub tab: i64,
    /// What that page looks like, if there is a picture of it.
    pub picture: Option<Arc<RenderImage>>,
    /// 0 is the base, 1 the screen.
    at: Spring,
    /// The page is still over its picture, which no frame has shown yet.
    pub starting: bool,
}

impl Slide {
    pub fn new(screen: View, base: View, tab: i64, look: &Look, there: bool) -> Self {
        Self {
            screen,
            base,
            tab,
            picture: None,
            at: look.spring(springs::SETTLE, if there { 1.0 } else { 0.0 }),
            starting: false,
        }
    }

    pub fn head_for(&mut self, screen: bool) {
        self.at
            .set_target(if screen { 1.0 } else { 0.0 }, Instant::now());
    }

    pub fn advance(&mut self, now: Instant) {
        self.at.advance(now);
    }

    pub fn at(&self) -> f32 {
        self.at.value().clamp(0.0, 1.0)
    }

    pub fn moving(&self) -> bool {
        !self.at.at_rest()
    }

    /// It has arrived where it came from.
    pub fn at_base(&self) -> bool {
        !self.starting && !self.moving() && self.at.target() == 0.0
    }
}
