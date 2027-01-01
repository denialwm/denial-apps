//! The tabs' cards on their way to new places, after one was closed or came
//! back.

use std::collections::HashMap;
use std::time::Instant;

use denial_look::{Look, Tween, decelerate, motion};

use crate::tabs::Tab;

/// A place in the grid, in columns and rows.
pub type Slot = (f32, f32);

/// Where card `index` is in a grid.
pub fn slot(index: usize, columns: usize) -> Slot {
    ((index % columns) as f32, (index / columns) as f32)
}

pub struct Shuffle {
    /// How far each card that was there was from its new place.
    from: HashMap<i64, Slot>,
    motion: Tween,
    /// The one that was closed, which fades where it was.
    pub gone: Option<(usize, Tab)>,
    /// How many rows there were: those that are too many go with the motion,
    /// not at once, which would throw the scroll.
    pub rows: usize,
}

impl Shuffle {
    /// `places` is where the cards were on screen, `tabs` those there are now.
    pub fn new(
        places: &HashMap<i64, Slot>,
        tabs: &[Tab],
        columns: usize,
        rows: usize,
        gone: Option<(usize, Tab)>,
        look: &Look,
    ) -> Self {
        let from = tabs
            .iter()
            .enumerate()
            .filter_map(|(index, tab)| {
                let (was, now) = (places.get(&tab.id)?, slot(index, columns));
                Some((tab.id, (was.0 - now.0, was.1 - now.1)))
            })
            .collect();
        Self {
            from,
            motion: look.tween(motion::SLIDE),
            gone,
            rows,
        }
    }

    /// How much of the way is left, 1 to 0.
    pub fn left(&self) -> f32 {
        1.0 - decelerate(self.motion.progress(Instant::now()))
    }

    pub fn running(&self) -> bool {
        self.motion.running(Instant::now())
    }

    /// How far a card is from its place now, or none where it is new.
    pub fn offset(&self, tab: i64) -> Option<Slot> {
        let left = self.left();
        let from = self.from.get(&tab)?;
        Some((from.0 * left, from.1 * left))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_come_from_where_they_were() {
        let look = Look::from_settings(&serde_json::Value::Null);
        let tabs: Vec<_> = [1, 3, 4].map(|id| Tab::new(id, "https://a.b/")).into();
        let places = (0..4)
            .map(|index| (index as i64 + 1, slot(index, 2)))
            .collect();
        let shuffle = Shuffle::new(&places, &tabs, 2, 2, None, &look);
        assert_eq!(shuffle.from[&1], (0.0, 0.0));
        // The second row's first goes to the end of the first.
        assert_eq!(shuffle.from[&3], (-1.0, 1.0));
        assert_eq!(shuffle.from[&4], (1.0, 0.0));
        assert!(shuffle.offset(9).is_none());
    }
}
