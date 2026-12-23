//! The tabs as cards, each with what its page showed last. A tap opens one,
//! its cross closes it.

use std::sync::Arc;

use denial_look::PRESSED_FILL;
use denial_look::mobile::{CONTENT_EDGE, GESTURE_INSET, ISLAND_GAP};
use denial_look_gpui::{
    Icon, Item, color, control_fill, control_radius, grid_row, icon, island, island_list, solid,
};
use gpui::{
    AnyElement, Context, Div, FontWeight, ListOffset, RenderImage, SharedString, Window, canvas,
    div, img, prelude::*, px,
};

use crate::browser::Browser;
use crate::hero;
use crate::home;
use crate::tabs::Tab;

/// The narrowest card, and one in a wide window, whose pages are wide too.
const CARD: f32 = 180.0;
const WIDE_CARD: f32 = 260.0;
/// A picture's height, of its width. In a wide window it is the page's own,
/// down to that of a very wide one.
const SHAPE: f32 = 1.3;
const WIDEST_SHAPE: f32 = 0.35;
/// The picture's distance from the card's edge.
const EDGE: f32 = 6.0;
const HEADER: f32 = 40.0;
const TILE: f32 = 22.0;

impl Browser {
    /// How many cards are side by side.
    pub(crate) fn columns(window: &Window) -> usize {
        let across = f32::from(window.viewport_size().width) - 2.0 * CONTENT_EDGE;
        let card = if Self::is_wide(window) {
            WIDE_CARD
        } else {
            CARD
        };
        (((across + ISLAND_GAP) / (card + ISLAND_GAP)) as usize).max(2)
    }

    /// How high the cards' pictures are.
    pub(crate) fn picture_height(&self, columns: usize, window: &Window) -> f32 {
        let size = window.viewport_size().map(f32::from);
        let across = size.width - 2.0 * CONTENT_EDGE;
        let width = (across - ISLAND_GAP * (columns - 1) as f32) / columns as f32;
        let shape = if self.wide {
            ((size.height - self.page_top()) / size.width).clamp(WIDEST_SHAPE, SHAPE)
        } else {
            SHAPE
        };
        ((width - 2.0 * EDGE) * shape).round()
    }

    /// Scrolls to the current tab's card, for a zoom to have a place to go to.
    /// The list cannot tell where a card is that it has not drawn yet.
    pub(crate) fn reveal_card(&self, window: &Window) {
        let Some(at) = self.tabs.iter().position(|tab| tab.id == self.current) else {
            return;
        };
        let (item_ix, offset) = middle(
            at / self.columns,
            self.tab_list.item_count(),
            HEADER + self.picture_height + EDGE,
            self.screen_top(),
            GESTURE_INSET + ISLAND_GAP,
            window.viewport_size().height.into(),
        );
        self.tab_list.scroll_to(ListOffset {
            item_ix,
            offset_in_item: px(offset),
        });
    }

    pub(crate) fn tabs_screen(&self, cx: &mut Context<Self>) -> AnyElement {
        let (columns, height) = (self.columns, self.picture_height);
        island_list(
            &self.tab_list,
            &self.look,
            self.screen_top(),
            GESTURE_INSET + ISLAND_GAP,
            cx,
            move |this, row, window, cx| {
                let first = row * columns;
                let last = (first + columns).min(this.tabs.len());
                // From one card to the next, and from a row to the next.
                let across = f32::from(window.viewport_size().width) - 2.0 * CONTENT_EDGE;
                let right = (across + ISLAND_GAP) / columns as f32;
                let down = HEADER + height + EDGE + ISLAND_GAP;
                let shuffle = this.shuffle.as_ref();
                let gone = shuffle.and_then(|shuffle| {
                    let (at, tab) = shuffle
                        .gone
                        .as_ref()
                        .filter(|(at, _)| at / columns == row)?;
                    let fades = (1.0 - (1.0 - shuffle.left()) * 2.0).max(0.0);
                    let card = this.card(tab, height, window, cx);
                    let place = div()
                        .absolute()
                        .left(px((at % columns) as f32 * right))
                        .w(px(right - ISLAND_GAP));
                    Some(place.opacity(fades).child(card))
                });
                if first >= last {
                    // A row whose cards went up closes with them.
                    let Some(shuffle) = shuffle else {
                        return Item::None;
                    };
                    let high = (down * shuffle.left() - ISLAND_GAP).max(0.0);
                    return Item::apart(div().relative().h(px(high)).children(gone));
                }
                let cards: Vec<_> = this.tabs[first..last]
                    .iter()
                    .map(|tab| {
                        let card = this.card(tab, height, window, cx);
                        let Some(shuffle) = shuffle else {
                            return card;
                        };
                        let place = div().relative();
                        match shuffle.offset(tab.id) {
                            Some((x, y)) => place.left(px(x * right)).top(px(y * down)),
                            None => place.opacity(1.0 - shuffle.left()),
                        }
                        .child(card)
                        .into_any_element()
                    })
                    .collect();
                Item::apart(
                    div()
                        .relative()
                        .children(gone)
                        .child(grid_row(columns, ISLAND_GAP, cards)),
                )
            },
        )
        .into_any_element()
    }

    /// What there is to show of a tab, the newest first.
    pub(crate) fn picture(&self, tab: &Tab) -> Option<Arc<RenderImage>> {
        if tab.at_home {
            return None;
        }
        match &self.whole {
            Some((id, whole)) if *id == tab.id => Some(whole.clone()),
            _ => tab.preview.clone(),
        }
    }

    /// The radius of a card's picture.
    pub(crate) fn picture_radius(&self) -> gpui::Pixels {
        px(denial_look::nested_radius(self.look.group_radius(), EDGE))
    }

    /// What an empty tab's card is filled with.
    pub(crate) fn pane(&self) -> gpui::Hsla {
        control_fill(&self.look)
    }

    fn card(&self, tab: &Tab, height: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let id = tab.id;
        let current = self.current == id;
        let pressed = color(self.look.palette.foreground, PRESSED_FILL);
        // While it zooms, the zoom draws it.
        let zooming = self.hero.as_ref().is_some_and(|hero| hero.tab == id);
        let radius = self.picture_radius();
        let place = zooming.then(|| {
            let place = self.card_place.clone();
            canvas(move |bounds, _, _| place.set(Some(bounds)), |_, _, _, _| {})
                .absolute()
                .inset_0()
        });
        let inside = if let Some(picture) = self.picture(tab) {
            if zooming {
                div().size_full().into_any_element()
            } else {
                hero::still(picture, radius).into_any_element()
            }
        } else {
            let pane = div()
                .size_full()
                .relative()
                .overflow_hidden()
                .rounded(radius);
            match (tab.at_home, zooming) {
                // The zoom draws all of it.
                (true, true) => pane.into_any_element(),
                (true, false) => pane
                    .bg(self.pane())
                    .child(
                        home::small(
                            self.look.clone(),
                            self.sites.clone(),
                            window.viewport_size(),
                            0.0,
                            |card| card,
                        )
                        .into_any_element(),
                    )
                    .into_any_element(),
                (false, _) => pane
                    .when(!zooming, |pane| pane.bg(self.pane()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(
                        Icon::Language,
                        px(30.),
                        solid(self.look.palette.secondary),
                    ))
                    .into_any_element(),
            }
        };
        island(&self.look)
            .id(("tab", id as u64))
            .cursor_pointer()
            .map(|card| self.hovers(card))
            .active(move |style| style.bg(pressed))
            .on_click(cx.listener(move |this, _, window, cx| this.zoom_in(id, window, cx)))
            .when(current, |card| {
                card.border(px(2.)).border_color(solid(self.look.accent))
            })
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(HEADER))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(10.))
                    .child(self.tab_tile(tab))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .when(current, |name| name.font_weight(FontWeight::SEMIBOLD))
                            .child(tab.name()),
                    )
                    .child(
                        self.press(("close-tab", id as u64), cx, move |this, window, cx| {
                            this.close_tab(id, window, cx)
                        })
                        .size(px(HEADER))
                        .child(icon(
                            Icon::Close,
                            px(17.),
                            solid(self.look.palette.secondary),
                        )),
                    ),
            )
            .child(
                div()
                    .relative()
                    .h(px(height))
                    .mx(px(EDGE))
                    .mb(px(EDGE))
                    .child(inside)
                    .children(place),
            )
            .into_any_element()
    }

    /// The icon of a site among the suggestions, or the first letter of any
    /// other.
    pub(crate) fn tab_tile(&self, tab: &Tab) -> Div {
        let radius = control_radius(&self.look).min(px(TILE / 3.0));
        let tile = div()
            .flex_none()
            .size(px(TILE))
            .flex()
            .items_center()
            .justify_center()
            .rounded(radius);
        if tab.at_home || tab.private {
            return tile.child(icon(
                if tab.private {
                    Icon::Private
                } else {
                    Icon::Home
                },
                px(18.),
                solid(self.look.palette.secondary),
            ));
        }
        match self.sites.iter().find(|site| site.is_at(&tab.host)) {
            Some(site) => {
                let side = if site.inset { TILE - 6.0 } else { TILE };
                tile.bg(gpui::white())
                    .child(img(site.icon.clone()).size(px(side)).rounded(radius))
            }
            None => {
                let letter: String = tab.host.chars().take(1).collect();
                tile.bg(control_fill(&self.look))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(SharedString::from(letter.to_uppercase()))
            }
        }
    }
}

/// The row a list of `rows`, each `height` high, starts with in a window `view`
/// high for `row` to be in the middle, and how much of that one is above it.
/// `top` and `bottom` are what the list leaves free at its ends.
fn middle(row: usize, rows: usize, height: f32, top: f32, bottom: f32, view: f32) -> (usize, f32) {
    let step = height + ISLAND_GAP;
    let all = top + rows as f32 * step - ISLAND_GAP + bottom;
    let wanted = row as f32 * step + (top + height - view) / 2.0;
    let scroll = wanted.min(all - view).max(0.0);
    // The first row has `top` over it, the others the gap.
    let past = scroll - top - height;
    if past < 0.0 {
        return (0, scroll);
    }
    let first = (past / step).floor();
    (first as usize + 1, past - first * step)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_is_scrolled_to_the_middle() {
        let height = 200.0 - ISLAND_GAP;
        let at = |row, rows| middle(row, rows, height, 100.0, 20.0, 800.0);
        // All fit, or it is near the start.
        assert_eq!(at(1, 2), (0, 0.0));
        assert_eq!(at(1, 20), (0, 0.0));
        // Its middle is that of what is under the bar.
        let (first, above) = at(10, 20);
        let place = 100.0 + 10.0 * 200.0 - (100.0 + first as f32 * 200.0 - ISLAND_GAP + above);
        assert_eq!(place + height / 2.0, 450.0);
        // The last one is over the end.
        let (first, above) = at(19, 20);
        let place = 20.0 * 200.0 - (first as f32 * 200.0 + above);
        assert_eq!(place + 20.0, 800.0);
    }
}
