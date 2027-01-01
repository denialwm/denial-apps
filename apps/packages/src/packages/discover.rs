//! Discover: the pick of the week, the updates waiting, Featured, Essentials,
//! and the shelves as a grid of cards; with a search, what it found. A card
//! opens its apps one a row.

use std::time::Instant;

use denial_look::mobile::{CONTENT_EDGE, ISLAND_GAP};
use denial_look::words::{fill, tr};
use denial_look::{INSET, PRESSED_FILL, lerp_rgb, on, palette};
use denial_look_gpui::{Icon, Item, Segment, color, control_fill, island, solid};
use denial_packages::{Found, Kind};
use gpui::{
    AnyElement, Context, Div, FontWeight, Stateful, div, linear_color_stop, linear_gradient,
    prelude::*, px,
};

use super::parts::{
    Face, Fill, ROW_GAP, ROW_PAD, ROW_TEXT, ROW_TILE, button, notice, pressable, secondary,
    trailing, two_lines,
};
use super::{DiscoverItem, Packages, Page, Tab, Updates};
use crate::store::CARD_FACES;

/// A tile in Featured and Essentials.
const ESSENTIAL_TILE: f32 = 48.0;
/// A category card, its apps' tiles, and its first app large behind them.
const CARD_HEIGHT: f32 = 144.0;
/// Inside a card, and between cards: the gap stays under Discover's edge,
/// or the grid reads wider than the screen.
const CARD_PAD: f32 = 18.0;
const CARD_GAP: f32 = ISLAND_GAP;
/// How far a card's color moves toward its own gray.
const CARD_MUTE: f32 = 0.3;
const CARD_FACE: f32 = 34.0;
const CARD_GHOST: f32 = 84.0;
const PICK_TILE: f32 = 92.0;
/// A tile in See all's rows.
const LIST_TILE: f32 = 52.0;

impl Packages {
    /// Discover: a fixed set of islands in a scroll view that culls what
    /// is far off screen and, while only the scroll moves, shows the last
    /// frame moved instead of drawing again (GPUI's scroll replay, as
    /// Settings scrolls). Its shelves are too many tiles to lay out and
    /// paint each frame of a swipe.
    pub(super) fn discover_list(
        &self,
        bottom: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let items: Vec<AnyElement> = self
            .discover
            .iter()
            .filter_map(|&item| match item {
                DiscoverItem::Unavailable => {
                    let text = match &self.link {
                        super::Link::Unavailable(text) => text.clone(),
                        _ => String::new(),
                    };
                    Some(
                        notice(&self.look, Icon::Alert, tr("Packages cannot start"), text)
                            .into_any_element(),
                    )
                }
                DiscoverItem::Pick => self.pick_island(cx).map(IntoElement::into_any_element),
                DiscoverItem::Updates => Some(self.updates_strip(cx).into_any_element()),
                DiscoverItem::Featured => Some(
                    self.apps_island("featured", tr("Featured"), &self.featured, cx)
                        .into_any_element(),
                ),
                DiscoverItem::Essentials => Some(
                    self.apps_island("essential", tr("Essentials"), &self.essentials, cx)
                        .into_any_element(),
                ),
                DiscoverItem::Shelves => Some(self.shelf_grid(cx).into_any_element()),
            })
            .enumerate()
            .map(|(ix, item)| {
                let (op, dy) = self.launch.item(ix, now);
                div()
                    .relative()
                    .top(px(dy))
                    .opacity(op)
                    .child(item)
                    .into_any_element()
            })
            .collect();
        div()
            .cull_offscreen()
            .replay_scroll(|_, _, _| false)
            .id("discover")
            .size_full()
            .overflow_y_scroll()
            // Every scroller under the finger takes a swipe: locked to the
            // axis a swipe starts on, a sideways swipe on a shelf moves the
            // shelf and not Discover, as a vertical one moves only Discover.
            .restrict_scroll_to_axis()
            .track_scroll(&self.discover_scroll)
            .px(px(CONTENT_EDGE))
            .pt(px(self.screen_top()))
            .pb(px(bottom))
            .flex()
            .flex_col()
            .gap(px(ISLAND_GAP))
            .children(items)
            .into_any_element()
    }

    /// The pick of the week on its own color, the app's brand when it has
    /// one.
    fn pick_island(&self, cx: &mut Context<Self>) -> Option<gpui::Stateful<Div>> {
        let pick = self.pick.as_ref()?;
        let look = self.look.clone();
        let found = &pick.details.found;
        let package = found.name.clone();
        let app = self.catalog.app(&package)?;
        let brand = app.brand.unwrap_or_else(|| palette::avatar(&package));
        let deep = lerp_rgb(brand, 0x000000, 0.45);
        let ink = on(brand);
        let action: AnyElement = if found.installed.is_empty() {
            let title = fill("Install {name}", &[("name", &app.name)]);
            let names = vec![package.clone()];
            button(
                &look,
                "pick-install",
                Face::Label(tr("Install")),
                Fill::Accent,
                !self.busy && self.proxy().is_some(),
                cx,
                move |this, _, cx| this.ask(Kind::Install, names.clone(), title.clone(), None, cx),
            )
            .into_any_element()
        } else {
            div()
                .px(px(12.))
                .py(px(5.))
                .rounded_full()
                .bg(color(ink, 0.16))
                .font_weight(FontWeight::SEMIBOLD)
                .child(tr("Installed"))
                .into_any_element()
        };
        let opened = found.clone();
        Some(
            div()
                .id("pick")
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(18.))
                .py(px(20.))
                .rounded(px(look.group_radius()))
                .bg(linear_gradient(
                    135.,
                    linear_color_stop(solid(brand), 0.),
                    linear_color_stop(solid(deep), 1.),
                ))
                .shadow(denial_look_gpui::shadow(&look))
                .text_color(solid(ink))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open(opened.name.clone(), Some(opened.clone()), cx)
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_weight(FontWeight::BOLD)
                                .opacity(0.85)
                                .child(tr("Pick of the week").to_uppercase()),
                        )
                        .child(
                            div()
                                .text_size(px(26.))
                                .font_weight(FontWeight::BOLD)
                                .line_height(gpui::relative(1.1))
                                .child(app.name.clone()),
                        )
                        .child(div().opacity(0.85).line_clamp(2).child(app.summary.clone()))
                        .child(
                            div()
                                .pt(px(10.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(action)
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .opacity(0.75)
                                        .child(pick.meta.clone()),
                                ),
                        ),
                )
                .child(self.tile(&package, PICK_TILE)),
        )
    }

    /// The updates in one line: a few of their icons, how many, the
    /// headline, and Update all. A tap shows the Updates tab.
    fn updates_strip(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let look = self.look.clone();
        let count = match &self.updates {
            Updates::Ready(plan) => plan.changes.len(),
            _ => 0,
        };
        let shown = self.headline_apps.len();
        let mut icons = div().flex().items_center().pr(px(8.));
        for package in &self.headline_apps {
            icons = icons.child(div().mr(px(-8.)).child(self.tile(package, 30.)));
        }
        if count > shown {
            icons = icons.child(
                div()
                    .size(px(30.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(30. * 0.28))
                    .bg(solid(lerp_rgb(look.palette.foreground, 0x000000, 0.75)))
                    .text_size(px(11.))
                    .font_weight(FontWeight::BOLD)
                    .child(format!("+{}", count - shown)),
            );
        }
        island(&look)
            .id("updates-strip")
            .flex()
            .items_center()
            .gap(px(10.))
            .pl(px(12.))
            .pr(px(INSET))
            .py(px(INSET))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.switch(Tab::Updates, cx)))
            .child(icons)
            .child(two_lines(
                &look,
                fill("{count} updates", &[("count", &count.to_string())]),
                self.headline.clone(),
            ))
            .child(button(
                &look,
                "update-all",
                Face::Label(tr("Update all")),
                Fill::Accent,
                !self.busy,
                cx,
                |this, _, cx| this.update_all(cx),
            ))
    }

    /// A few apps under a title, one a row with Install: Featured, the apps
    /// by other makers that Denial's list names, and Essentials, a few most
    /// people want, the ones this system lacks first.
    fn apps_island(
        &self,
        id: &'static str,
        title: &'static str,
        packages: &[String],
        cx: &mut Context<Self>,
    ) -> Div {
        let look = self.look.clone();
        let install_id = if id == "featured" {
            "featured-install"
        } else {
            "essential-install"
        };
        let installed: Vec<bool> = packages
            .iter()
            .map(|package| self.installed.iter().any(|found| &found.name == package))
            .collect();
        let rows = packages
            .iter()
            .zip(installed)
            .enumerate()
            .map(|(ix, (package, has))| {
                let app = self.catalog.app(package);
                let name = app.map_or_else(|| package.clone(), |app| app.name.clone());
                let summary = app.map(|app| app.summary.clone()).unwrap_or_default();
                let opened = package.clone();
                let pressed = color(look.palette.foreground, PRESSED_FILL);
                let action: AnyElement = if has {
                    trailing(&look, tr("Installed")).into_any_element()
                } else {
                    let title = fill("Install {name}", &[("name", &name)]);
                    let names = vec![package.clone()];
                    button(
                        &look,
                        (install_id, ix),
                        Face::Label(tr("Install")),
                        Fill::Control,
                        !self.busy && self.proxy().is_some(),
                        cx,
                        move |this, _, cx| {
                            this.ask(Kind::Install, names.clone(), title.clone(), None, cx)
                        },
                    )
                    .into_any_element()
                };
                div()
                    .id((id, ix))
                    .flex()
                    .items_center()
                    .gap(px(ROW_GAP))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(16.))
                    .cursor_pointer()
                    .active(move |s| s.bg(pressed))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.open(opened.clone(), None, cx)),
                    )
                    .child(self.tile(package, ESSENTIAL_TILE))
                    .child(two_lines(&look, name, summary))
                    .child(action)
            });
        island(&look)
            .flex()
            .flex_col()
            .pt(px(14.))
            .pb(px(6.))
            .px(px(6.))
            .child(
                div()
                    .px(px(10.))
                    .pb(px(4.))
                    .text_size(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .child(title),
            )
            .children(rows)
    }

    /// The shelves as cards, two a row and the last alone across when they
    /// are odd: each on its color, with its first apps and how many it has.
    /// A tap lists them all.
    fn shelf_grid(&self, cx: &mut Context<Self>) -> Div {
        let cards: Vec<Stateful<Div>> = (0..self.shelves.len())
            .map(|shelf| self.shelf_card(shelf, cx))
            .collect();
        let mut grid = div().flex().flex_col().gap(px(CARD_GAP));
        let mut cards = cards.into_iter();
        while let Some(first) = cards.next() {
            let mut row = div()
                .flex()
                .gap(px(CARD_GAP))
                .child(first.flex_1().min_w_0());
            if let Some(second) = cards.next() {
                row = row.child(second.flex_1().min_w_0());
            }
            grid = grid.child(row);
        }
        grid
    }

    fn shelf_card(&self, shelf: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let look = self.look.clone();
        let kind = &self.shelves[shelf];
        let tone = muted(kind.color, CARD_MUTE);
        let deep = lerp_rgb(tone, 0x000000, 0.55);
        let ink = on(deep);
        let mut faces = div().flex().items_center().gap(px(8.));
        for package in kind.apps.iter().take(CARD_FACES) {
            faces = faces.child(self.tile(package, CARD_FACE));
        }
        // The first app large, half off the card's side.
        let ghost = kind.apps.first().map(|package| {
            div()
                .absolute()
                .top(px((CARD_HEIGHT - CARD_GHOST) / 2.))
                .right(px(-CARD_GHOST * 0.3))
                .opacity(0.28)
                .child(self.tile(package, CARD_GHOST))
        });
        let count = kind.apps.len().to_string();
        div()
            .id(("shelf-card", shelf))
            .relative()
            .overflow_hidden()
            .h(px(CARD_HEIGHT))
            .p(px(CARD_PAD))
            .flex()
            .flex_col()
            .justify_between()
            .rounded(px(look.group_radius()))
            .bg(linear_gradient(
                150.,
                linear_color_stop(solid(tone), 0.),
                linear_color_stop(solid(deep), 1.),
            ))
            .shadow(denial_look_gpui::shadow(&look))
            .text_color(solid(ink))
            .cursor_pointer()
            .active(|card| card.opacity(0.85))
            .on_click(cx.listener(move |this, _, _, cx| this.show(Page::Shelf(shelf), cx)))
            .children(ghost)
            .child(faces)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(19.))
                            .font_weight(FontWeight::BOLD)
                            .line_height(gpui::relative(1.1))
                            .child(tr(kind.title)),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .opacity(0.8)
                            .child(fill("{count} apps", &[("count", &count)])),
                    ),
            )
    }

    /// A package in a list: its tile, name, summary and what it is to this
    /// system. `label` heads the island it starts.
    pub(super) fn package_row(
        &self,
        id: impl Into<gpui::ElementId>,
        found: &Found,
        segment: Segment,
        label: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> Item {
        let look = self.look.clone();
        let app = self.catalog.app(&found.name);
        let name = app
            .map(|app| app.name.clone())
            .unwrap_or_else(|| found.name.clone());
        let summary = app
            .map(|app| app.summary.clone())
            .filter(|summary| !summary.is_empty())
            .unwrap_or_else(|| found.description.clone());
        let note = if self.upgradable.contains(&found.name) {
            Some(tr("Update"))
        } else if !found.installed.is_empty() && self.tab != Tab::Installed {
            Some(tr("Installed"))
        } else {
            None
        };
        let opened = found.clone();
        let row = pressable(&look, id, segment.last)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open(opened.name.clone(), Some(opened.clone()), cx)
            }))
            .child(self.tile(&found.name, ROW_TILE))
            .child(two_lines(&look, name, summary))
            .children(note.map(|note| trailing(&look, note)));
        Item::row(
            segment,
            Some(ROW_TEXT),
            div()
                .children(label.map(|label| super::parts::group_label(&look, tr(label))))
                .child(row),
        )
    }

    pub(super) fn search_list(&self, bottom: f32, cx: &mut Context<Self>) -> AnyElement {
        self.screen_list(
            &self.lists.search,
            bottom,
            cx,
            |this, ix, _, cx| match &this.hits {
                None => this.notice_item(Icon::Search, "Searching", this.query.clone()),
                Some(hits) if hits.is_empty() => this.notice_item(
                    Icon::Search,
                    "Nothing found",
                    fill("No package is called {query}", &[("query", &this.query)]),
                ),
                Some(hits) => match hits.get(ix) {
                    Some(found) => {
                        let found = found.clone();
                        let segment = Segment::at(ix, hits.len());
                        this.package_row(("hit", ix), &found, segment, None, cx)
                    }
                    None => Item::None,
                },
            },
        )
    }

    /// Every app of a shelf, one a row: its tile, name, what it does, and
    /// what is worth knowing before opening it.
    pub(super) fn shelf_list(
        &self,
        _shelf: usize,
        bottom: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.screen_list(&self.lists.shelf, bottom, cx, move |this, ix, _, cx| {
            let Some(row) = this.shelf_rows.get(ix) else {
                return Item::None;
            };
            let look = this.look.clone();
            let segment = Segment::at(ix, this.shelf_rows.len());
            let opened = row.package.clone();
            let badges = row.badges.iter().map(|badge| {
                let (ground, ink) = if badge.accent {
                    (color(look.accent, 0.22), solid(look.accent_text))
                } else {
                    (control_fill(&look), solid(look.palette.foreground))
                };
                div()
                    .px(px(8.))
                    .py(px(2.))
                    .rounded_full()
                    .bg(ground)
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink)
                    .child(badge.text)
            });
            let item = pressable(&look, ("shelf-row", ix), segment.last)
                .items_start()
                .py(px(12.))
                .on_click(cx.listener(move |this, _, _, cx| this.open(opened.clone(), None, cx)))
                .child(this.tile(&row.package, LIST_TILE))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(row.name.clone()),
                        )
                        .children((!row.summary.is_empty()).then(|| {
                            div()
                                .text_size(px(13.))
                                .text_color(secondary(&look))
                                .line_clamp(2)
                                .child(row.summary.clone())
                        }))
                        .children((!row.badges.is_empty()).then(|| {
                            div()
                                .pt(px(4.))
                                .flex()
                                .flex_wrap()
                                .gap(px(6.))
                                .children(badges)
                        })),
                );
            Item::row(segment, Some(ROW_PAD + LIST_TILE + ROW_GAP), item)
        })
    }
}

/// `rgb` moved `amount` of the way toward the gray of its own lightness.
fn muted(rgb: u32, amount: f32) -> u32 {
    let channel = |shift: u32| ((rgb >> shift) & 0xFF) as f32;
    let (r, g, b) = (channel(16), channel(8), channel(0));
    let gray = 0.299 * r + 0.587 * g + 0.114 * b;
    let mix = |c: f32| (c + (gray - c) * amount).round().clamp(0., 255.) as u32;
    (mix(r) << 16) | (mix(g) << 8) | mix(b)
}
