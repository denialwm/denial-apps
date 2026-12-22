//! The tabs, a row each: a tap shows one, its cross closes it.

use denial_look::PRESSED_FILL;
use denial_look::mobile::{GESTURE_INSET, ISLAND_GAP};
use denial_look_gpui::{Icon, color, control_fill, control_radius, island_list, say, solid};
use denial_look_gpui::{Item, Segment};
use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, img, prelude::*, px};

use crate::browser::Browser;
use crate::tabs::Tab;

/// The tile at a row's start.
const TILE: f32 = 36.0;
const PAD: f32 = 12.0;

impl Browser {
    pub(crate) fn tabs_screen(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.tabs.is_empty() {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(solid(self.look.palette.secondary))
                .child(say("No tabs open"))
                .into_any_element();
        }
        island_list(
            &self.tab_list,
            &self.look,
            self.screen_top(),
            GESTURE_INSET + ISLAND_GAP,
            cx,
            |this, ix, _, cx| match this.tabs.get(ix) {
                Some(tab) => Item::row(
                    Segment::at(ix, this.tabs.len()),
                    Some(PAD + TILE + PAD),
                    this.tab_row(tab, Segment::at(ix, this.tabs.len()), cx),
                ),
                None => Item::None,
            },
        )
        .into_any_element()
    }

    fn tab_row(&self, tab: &Tab, segment: Segment, cx: &mut Context<Self>) -> AnyElement {
        let id = tab.id;
        let radius = px(self.look.group_radius());
        let pressed = color(self.look.palette.foreground, PRESSED_FILL);
        let current = self.current == Some(id);
        div()
            .id(("tab", id as u64))
            .flex()
            .items_center()
            .gap(px(PAD))
            .pl(px(PAD))
            .pr(px(6.))
            .py(px(10.))
            .when(segment.first, |row| row.rounded_t(radius))
            .when(segment.last, |row| row.rounded_b(radius))
            .when(current, |row| row.bg(control_fill(&self.look)))
            .cursor_pointer()
            .active(move |style| style.bg(pressed))
            .on_click(cx.listener(move |this, _, window, cx| this.select(id, window, cx)))
            .child(self.tab_tile(tab))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .when(current, |name| {
                                name.font_weight(FontWeight::SEMIBOLD)
                                    .text_color(solid(self.look.accent_text))
                            })
                            .child(tab.name()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(solid(self.look.palette.secondary))
                            .child(tab.host.clone()),
                    ),
            )
            .child(self.button(
                ("close-tab", id as u64),
                Icon::Close,
                cx,
                move |this, window, cx| this.close_tab(id, window, cx),
            ))
            .into_any_element()
    }

    /// The icon of a site among the suggestions, or the first letter of any
    /// other.
    fn tab_tile(&self, tab: &Tab) -> Div {
        let radius = control_radius(&self.look).min(px(TILE / 3.0));
        let tile = div()
            .flex_none()
            .size(px(TILE))
            .flex()
            .items_center()
            .justify_center()
            .rounded(radius);
        match self.sites.iter().find(|site| site.is_at(&tab.host)) {
            Some(site) => {
                let side = if site.inset { TILE - 12.0 } else { TILE };
                tile.bg(gpui::white())
                    .child(img(site.icon.clone()).size(px(side)).rounded(radius))
            }
            None => {
                let letter: String = tab.host.chars().take(1).collect();
                tile.bg(control_fill(&self.look))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(SharedString::from(letter.to_uppercase()))
            }
        }
    }
}
