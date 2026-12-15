//! Discover: the pick of the week, the updates waiting, and shelves of
//! apps; with a search, what it found. A shelf's See all opens its apps
//! one a row.

use denial_look::mobile::content_top;
use denial_look::words::{fill, tr};
use denial_look::{INSET, PRESSED_FILL, lerp_rgb, on, palette};
use denial_look_gpui::{Icon, Item, Segment, color, control_fill, island, solid};
use denial_packages::{Found, Kind};
use gpui::{
    AnyElement, Context, Div, FontWeight, div, linear_color_stop, linear_gradient, prelude::*, px,
};

use super::parts::{
    Face, Fill, ROW_GAP, ROW_PAD, ROW_TEXT, ROW_TILE, button, notice, pressable, secondary,
    trailing, two_lines,
};
use super::{DiscoverItem, Packages, Page, Tab, Updates};
use crate::store::SHELF_TILES;

/// A tile on a shelf.
const SHELF_TILE: f32 = 58.0;
const SHELF_CELL: f32 = 72.0;
const PICK_TILE: f32 = 92.0;
/// A tile in See all's rows.
const LIST_TILE: f32 = 52.0;

impl Packages {
    /// Discover: a fixed set of islands in a scroll view that culls what
    /// is far off screen and, while only the scroll moves, shows the last
    /// frame moved instead of drawing again (GPUI's scroll replay, as
    /// Settings scrolls). Its shelves are too many tiles to lay out and
    /// paint each frame of a swipe.
    pub(super) fn discover_list(&self, bottom: f32, cx: &mut Context<Self>) -> AnyElement {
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
                DiscoverItem::Shelf(shelf) => Some(self.shelf_island(shelf, cx).into_any_element()),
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
            .px(px(INSET))
            .pt(px(content_top()))
            .pb(px(bottom))
            .flex()
            .flex_col()
            .gap(px(INSET))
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

    /// A shelf: its title and See all, and its first apps side by side.
    fn shelf_island(&self, shelf: usize, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let Some(kind) = self.shelves.get(shelf) else {
            return div();
        };
        let tiles = kind
            .apps
            .iter()
            .take(SHELF_TILES)
            .enumerate()
            .map(|(ix, package)| self.app_cell(("shelf-app", shelf * 1000 + ix), package, cx))
            .collect::<Vec<_>>();
        island(&look)
            .flex()
            .flex_col()
            .gap(px(8.))
            .pt(px(12.))
            .pb(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pl(px(16.))
                    .pr(px(INSET))
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_weight(FontWeight::BOLD)
                            .child(tr(kind.title)),
                    )
                    .children((kind.apps.len() > SHELF_TILES).then(|| {
                        div()
                            .id(("see-all", shelf))
                            .px(px(10.))
                            .py(px(6.))
                            .rounded_full()
                            .cursor_pointer()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(solid(look.accent_text))
                            .on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.show(Page::Shelf(shelf), cx)
                                }),
                            )
                            .child(tr("See all"))
                    })),
            )
            .child(
                div()
                    // Sideways, the last frame is shown with the row moved,
                    // inside Discover's own replay.
                    .replay_scroll(|_, _, _| false)
                    .id(("shelf-row", shelf))
                    .overflow_x_scroll()
                    // A vertical swipe over the row scrolls Discover, not
                    // the row: GPUI turns it sideways otherwise.
                    .restrict_scroll_to_axis()
                    .flex()
                    .gap(px(2.))
                    .px(px(8.))
                    .children(
                        tiles
                            .into_iter()
                            .map(|tile| tile.w(px(SHELF_CELL)).flex_none()),
                    ),
            )
    }

    /// An app as a tile with its name under it; a tap opens its page.
    fn app_cell(
        &self,
        id: impl Into<gpui::ElementId>,
        package: &str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let look = self.look.clone();
        let name = self
            .catalog
            .app(package)
            .map(|app| app.name.clone())
            .unwrap_or_else(|| package.to_owned());
        let opened = package.to_owned();
        let pressed = color(look.palette.foreground, PRESSED_FILL);
        div()
            .id(id)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .py(px(4.))
            .rounded(px(14.))
            .cursor_pointer()
            .active(move |s| s.bg(pressed))
            .on_click(cx.listener(move |this, _, _, cx| this.open(opened.clone(), None, cx)))
            .child(self.tile(package, SHELF_TILE))
            .child(
                div()
                    .w_full()
                    .px(px(2.))
                    .truncate()
                    .text_center()
                    .text_size(px(12.))
                    .child(name),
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
