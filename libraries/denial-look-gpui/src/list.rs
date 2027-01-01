//! A screen's scrolling column of islands, virtual (denial-apps AGENTS.md,
//! "Lists are virtual"): GPUI lays out and paints only the items on screen
//! and [`OVERDRAW`] around them, so a list of a thousand rows costs what a
//! screenful does. An item is an island on its own, or one row of an island
//! that the list draws a row at a time, so a long island is virtual too.

use denial_look::mobile::{CONTENT_EDGE, ISLAND_GAP};
use denial_look::{Look, floating};
use gpui::{
    AnyElement, Context, Div, Hsla, List, ListAlignment, ListState, Pixels, Window, div, list,
    prelude::*, px,
};

use crate::{color, island_edge, island_fill};

/// How far past the screen's edges a list lays out its items, so rows
/// don't pop in at the edge while it scrolls.
pub const OVERDRAW: f32 = 400.0;

/// The state of a list that reads from the top; keep it in the view, and
/// `reset` it when what the list shows changes.
pub fn list_state(count: usize) -> ListState {
    ListState::new(count, ListAlignment::Top, px(OVERDRAW))
}

/// Resets `state` to `count` items, back at the top, unless it already has
/// `count`: for a list whose items keep their places.
pub fn keep_count(state: &ListState, count: usize) {
    if state.item_count() != count {
        state.reset(count);
    }
}

/// [`keep_count`] for a list with a scroll bar: its items are about `height`
/// tall, so the bar is right before the list has laid them all out.
pub fn keep_count_of(state: &ListState, count: usize, height: f32) {
    if state.item_count() != count {
        state.reset_with_uniform_height(count, px(height));
    }
}

/// Brings `state` to `count` items by adding or taking them at its end, so
/// what is on screen stays: for a list that grows as its things are found.
pub fn grow_count(state: &ListState, count: usize) {
    let had = state.item_count();
    match count.cmp(&had) {
        std::cmp::Ordering::Equal => {}
        std::cmp::Ordering::Greater => state.splice(had..had, count - had),
        std::cmp::Ordering::Less => state.splice(count..had, 0),
    }
}

/// Where a row sits in its island.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub first: bool,
    pub last: bool,
}

impl Segment {
    /// Item `ix` of `count`, whose items fall into islands by `key`.
    pub fn of<K: PartialEq>(ix: usize, count: usize, key: impl Fn(usize) -> K) -> Self {
        Self {
            first: ix == 0 || key(ix - 1) != key(ix),
            last: ix + 1 == count || key(ix + 1) != key(ix),
        }
    }

    /// Row `ix` of an island of `count` rows.
    pub fn at(ix: usize, count: usize) -> Self {
        Self {
            first: ix == 0,
            last: ix + 1 == count,
        }
    }

    pub const ALONE: Segment = Segment {
        first: true,
        last: true,
    };
}

/// One item of an [`island_list`].
pub enum Item {
    /// An island of its own, or anything else that stands apart: the
    /// gutter above it.
    Apart(AnyElement),
    /// A row of an island: the island's smoke, edge and corners around it,
    /// the gutter above its first row, and between rows a separator from
    /// `separator` lp in, where the row's text starts; none without it.
    Row {
        segment: Segment,
        separator: Option<f32>,
        row: AnyElement,
    },
    /// An item on its way in or out, its share of the island with it: moved
    /// by so many lp right and down, and faded.
    Moved {
        item: Box<Item>,
        offset: (f32, f32),
        opacity: f32,
    },
    /// Nothing: an index the list no longer has.
    None,
}

impl Item {
    pub fn apart(element: impl IntoElement) -> Item {
        Item::Apart(element.into_any_element())
    }

    pub fn row(segment: Segment, separator: Option<f32>, row: impl IntoElement) -> Item {
        Item::Row {
            segment,
            separator,
            row: row.into_any_element(),
        }
    }

    /// This item, `offset` from its place and faded; itself at rest.
    pub fn moved(self, offset: (f32, f32), opacity: f32) -> Item {
        if offset == (0.0, 0.0) && opacity >= 1.0 {
            return self;
        }
        Item::Moved {
            item: Box::new(self),
            offset,
            opacity,
        }
    }
}

/// What a row's share of an island is drawn with, taken from the look when
/// the list is built.
#[derive(Clone, Copy)]
struct Smoke {
    fill: Hsla,
    edge: Option<Hsla>,
    radius: Pixels,
    separator: Hsla,
}

impl Smoke {
    fn of(look: &Look) -> Self {
        Smoke {
            fill: island_fill(look),
            edge: island_edge(look),
            radius: px(look.group_radius()),
            separator: color(look.palette.separator, look.palette.separator_alpha),
        }
    }

    fn around(self, segment: Segment, separator: Option<f32>, row: AnyElement) -> Div {
        let mut island = div().bg(self.fill);
        if segment.first {
            island = island.rounded_t(self.radius);
        }
        if segment.last {
            island = island.rounded_b(self.radius);
        }
        if let Some(edge) = self.edge {
            let width = px(floating::EDGE_WIDTH);
            island = island
                .border_color(edge)
                .border_l(width)
                .border_r(width)
                .when(segment.first, |island| island.border_t(width))
                .when(segment.last, |island| island.border_b(width));
        }
        island
            .children(
                separator
                    .filter(|_| !segment.first)
                    .map(|indent| div().h(px(1.)).ml(px(indent)).bg(self.separator)),
            )
            .child(row)
    }
}

/// Whether `item` starts an island, a gutter above it, and what it draws.
fn drawn(item: Item, smoke: Smoke) -> Option<(bool, AnyElement)> {
    Some(match item {
        Item::Apart(element) => (true, element),
        Item::Row {
            segment,
            separator,
            row,
        } => (
            segment.first,
            smoke.around(segment, separator, row).into_any_element(),
        ),
        Item::Moved {
            item,
            offset: (right, down),
            opacity,
        } => {
            let (gap, element) = drawn(*item, smoke)?;
            let moved = div()
                .relative()
                .left(px(right))
                .top(px(down))
                .opacity(opacity)
                .child(element);
            (gap, moved.into_any_element())
        }
        Item::None => return None,
    })
}

/// The scrolling column of a screen: `item` builds item `ix` of the
/// state's count when it comes near the screen, and never the others. The
/// list fills its viewport; `top` lp stay clear over the first item (from
/// the top group's upper edge, `content_top`, or more where the viewport
/// starts above it, under a status bar) and `bottom` lp under the last
/// (`content_bottom`).
pub fn island_list<V: 'static>(
    state: &ListState,
    look: &Look,
    top: f32,
    bottom: f32,
    cx: &Context<V>,
    item: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) -> Item + 'static,
) -> List {
    let count = state.item_count();
    let smoke = Smoke::of(look);
    list(
        state.clone(),
        cx.processor(move |view, ix: usize, window, cx| {
            let Some((gap, element)) = drawn(item(view, ix, window, cx), smoke) else {
                return div().into_any_element();
            };
            let top = if ix == 0 {
                top
            } else if gap {
                ISLAND_GAP
            } else {
                0.0
            };
            div()
                .px(px(CONTENT_EDGE))
                .pt(px(top))
                .when(ix + 1 == count, |item| item.pb(px(bottom)))
                .child(element)
                .into_any_element()
        }),
    )
    .size_full()
}

/// How many rows a grid of `count` cells, `columns` to a row, takes.
pub fn grid_rows(count: usize, columns: usize) -> usize {
    count.div_ceil(columns.max(1))
}

/// One row of a grid: `cells` side by side in `columns` equal columns, the
/// row's empty columns left empty.
pub fn grid_row(columns: usize, gap: f32, cells: impl IntoIterator<Item = AnyElement>) -> Div {
    let mut row = div().flex().gap(px(gap));
    let mut placed = 0;
    for cell in cells.into_iter().take(columns) {
        row = row.child(div().flex_1().min_w_0().child(cell));
        placed += 1;
    }
    for _ in placed..columns {
        row = row.child(div().flex_1().min_w_0());
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_follow_their_key() {
        let keys = [1, 1, 2, 3, 3, 3];
        let at = |ix| Segment::of(ix, keys.len(), |ix| keys[ix]);
        assert_eq!(
            at(0),
            Segment {
                first: true,
                last: false
            }
        );
        assert_eq!(
            at(1),
            Segment {
                first: false,
                last: true
            }
        );
        assert_eq!(at(2), Segment::ALONE);
        assert_eq!(
            at(4),
            Segment {
                first: false,
                last: false
            }
        );
        assert_eq!(
            at(5),
            Segment {
                first: false,
                last: true
            }
        );
    }

    #[test]
    fn grids_round_their_rows_up() {
        assert_eq!(grid_rows(0, 4), 0);
        assert_eq!(grid_rows(4, 4), 1);
        assert_eq!(grid_rows(9, 4), 3);
    }
}
