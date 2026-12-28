//! Virtualized photo timeline grid and albums grid.
//!
//! Every scrollable view goes through GPUI's `list(...)` so thousands of
//! photos cost no more CPU than one screenful (`denial-apps/AGENTS.md`, rule 1).

use std::time::Instant;

use denial_look::mobile::{CONTENT_EDGE, GROUP_HEIGHT, TAB_BAR, content_bottom};
use denial_look::{INSET, MIN_RADIUS, decelerate, palette};
use denial_look_gpui::{Icon, chip, color, control_fill, icon, island_run, solid};
use gpui::{
    AnyElement, Context, Div, FontWeight, ObjectFit, canvas, div, img, list, prelude::*, px,
};

use super::parts::{empty_island, item_count_label, secondary};
use super::{Gallery, GridRow, LeavingBrowse, Section};
use crate::icons::{Glyph, glyph};
use crate::library::MediaKind;

const MOBILE_TILE_GAP: f32 = 2.0;
const DESKTOP_TILE_GAP: f32 = 6.0;
const ALBUM_GAP: f32 = 12.0;

impl Gallery {
    pub(super) fn render_main_content(
        &self,
        pane_width: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let look = &self.look;
        let top_pad = self.content_top_inset();
        let bottom_pad = self.content_bottom_inset(now);

        if self.section == Section::Albums && self.query.is_empty() && !self.wide {
            if self.albums.is_empty() && !self.scanning {
                return div()
                    .absolute()
                    .inset_0()
                    .px(px(CONTENT_EDGE))
                    .pt(px(top_pad + 12.0))
                    .child(empty_island(
                        look,
                        Icon::Folder,
                        "No albums yet",
                        "Photos and videos from Pictures and Videos appear here.",
                    ));
            }
            return div().absolute().inset_0().child(
                list(
                    self.albums_list.clone(),
                    cx.processor(move |this, ix: usize, _, cx| {
                        this.render_albums_row(ix, pane_width, top_pad, bottom_pad, cx)
                    }),
                )
                .size_full(),
            );
        }

        if self.visible.is_empty() && !self.scanning {
            let (ic, title, body) = if !self.query.is_empty() {
                (
                    Icon::Search,
                    "No matching photos",
                    "Try another filename, folder or date.",
                )
            } else {
                match self.section {
                    Section::Favorites => (
                        Icon::Heart,
                        "No favorites yet",
                        "Mark photos or videos with the heart button to find them quickly.",
                    ),
                    Section::Videos => (
                        Icon::Photos,
                        "No videos yet",
                        "Photos and videos from Pictures and Videos appear here.",
                    ),
                    _ => (
                        Icon::Photos,
                        "No photos yet",
                        "Photos and videos from Pictures and Videos appear here.",
                    ),
                }
            };
            return div()
                .absolute()
                .inset_0()
                .px(px(CONTENT_EDGE))
                .pt(px(top_pad + 12.0))
                .flex()
                .justify_center()
                .child(div().w_full().max_w(px(440.)).child(empty_island(
                    look, ic, title, body,
                )));
        }

        div().absolute().inset_0().child(
            list(
                self.grid_list.clone(),
                cx.processor(move |this, ix: usize, _, cx| {
                    this.render_grid_row(ix, pane_width, top_pad, bottom_pad, now, cx)
                }),
            )
            .size_full(),
        )
    }

    /// Renders the leaving mobile tab/album snapshot while a transition slides.
    pub(super) fn render_leaving_browse(
        &self,
        leaving: &LeavingBrowse,
        pane_width: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let look = &self.look;
        let top_pad = self.content_top_inset();
        let bottom_pad = self.content_bottom_inset(now);
        match leaving {
            LeavingBrowse::Albums => {
                if self.albums.is_empty() && !self.scanning {
                    return div()
                        .absolute()
                        .inset_0()
                        .px(px(CONTENT_EDGE))
                        .pt(px(top_pad + 12.0))
                        .child(empty_island(
                            look,
                            Icon::Folder,
                            "No albums yet",
                            "Photos and videos from Pictures and Videos appear here.",
                        ));
                }
                div().absolute().inset_0().child(
                    list(
                        self.albums_list.clone(),
                        cx.processor(move |this, ix: usize, _, cx| {
                            this.render_albums_row(ix, pane_width, top_pad, bottom_pad, cx)
                        }),
                    )
                    .size_full(),
                )
            }
            LeavingBrowse::Grid { list: list_state, .. } => div().absolute().inset_0().child(
                list(
                    list_state.clone(),
                    cx.processor(move |this, ix: usize, _, cx| {
                        this.render_leaving_grid_row(ix, pane_width, top_pad, bottom_pad, now, cx)
                    }),
                )
                .size_full(),
            ),
        }
    }

    fn render_leaving_grid_row(
        &self,
        ix: usize,
        pane_width: f32,
        top_pad: f32,
        bottom_pad: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(LeavingBrowse::Grid {
            visible, grid_rows, ..
        }) = self.browse_move.as_ref().map(|m| &m.leaving)
        else {
            return div().into_any_element();
        };
        self.render_grid_row_from(
            visible, grid_rows, ix, pane_width, top_pad, bottom_pad, now, false, cx,
        )
    }

    fn content_top_inset(&self) -> f32 {
        if self.wide {
            INSET + GROUP_HEIGHT + 8.0
        } else {
            self.status_top + INSET + GROUP_HEIGHT + 8.0
        }
    }

    fn content_bottom_inset(&self, now: Instant) -> f32 {
        if self.wide {
            INSET + 14.0
        } else {
            let tab_h = if matches!(self.section, Section::Album(_)) {
                0.0
            } else {
                TAB_BAR
            };
            content_bottom(self.keyboard_height(now), tab_h, 0.0)
        }
    }

    fn render_grid_row(
        &self,
        ix: usize,
        pane_width: f32,
        top_pad: f32,
        bottom_pad: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_grid_row_from(
            &self.visible,
            &self.grid_rows,
            ix,
            pane_width,
            top_pad,
            bottom_pad,
            now,
            true,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_grid_row_from(
        &self,
        visible: &[usize],
        grid_rows: &[GridRow],
        ix: usize,
        pane_width: f32,
        top_pad: f32,
        bottom_pad: f32,
        now: Instant,
        live: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = grid_rows.get(ix) else {
            return div().into_any_element();
        };
        let look = &self.look;
        let last = ix + 1 == grid_rows.len();
        let edge = if self.wide { INSET + 6.0 } else { CONTENT_EDGE };
        let gap = if self.wide {
            DESKTOP_TILE_GAP
        } else {
            MOBILE_TILE_GAP
        };
        let top = if ix == 0 { top_pad } else { 0.0 };

        let container = div()
            .px(px(edge))
            .pt(px(top))
            .when(last, |el| el.pb(px(bottom_pad)));

        match row {
            GridRow::Day { label, count } => {
                let header = if self.wide {
                    div()
                        .pt(px(if ix == 0 { 4.0 } else { 18.0 }))
                        .pb(px(8.0))
                        .px(px(2.0))
                        .flex()
                        .items_baseline()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(solid(look.palette.foreground))
                                .child(label.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(secondary(look))
                                .child(item_count_label(*count)),
                        )
                } else {
                    div()
                        .pt(px(if ix == 0 { 4.0 } else { 16.0 }))
                        .pb(px(8.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(chip(look).child(label.clone()))
                        .child(
                            div()
                                .pr(px(4.))
                                .text_size(px(12.))
                                .text_color(secondary(look))
                                .child(count.to_string()),
                        )
                };
                container.child(header).into_any_element()
            }
            GridRow::Tiles(range) => {
                let cols = self.grid_columns.max(1);
                let inner_w = (pane_width - 2.0 * edge).max(120.0);
                let tile_side = ((inner_w - gap * (cols - 1) as f32) / cols as f32).max(48.0);
                let radius = px(if self.wide { 8.0 } else { MIN_RADIUS + 1.0 });
                let placeholder_bg = control_fill(look);
                let next_is_tiles = matches!(grid_rows.get(ix + 1), Some(GridRow::Tiles(_)));

                let mut cells = Vec::with_capacity(range.len());
                for vis_idx in range.clone() {
                    let Some(&item_idx) = visible.get(vis_idx) else {
                        continue;
                    };
                    let Some(item) = self.items.get(item_idx) else {
                        continue;
                    };
                    self.request_thumbnail(&item.path, item.kind);
                    let thumb = self.thumbnails.get(&item.path).cloned();
                    let thumb_alpha = self
                        .thumb_fade
                        .get(&item.path)
                        .map_or(1.0, |tween| decelerate(tween.progress(now)));
                    let is_video = item.kind == MediaKind::Video;
                    let is_fav = item.favorite;
                    let badge_bg = color(0x000000, 0.56);
                    let hidden_for_hero =
                        live && self.hero_hidden_tile() == Some(item.path.as_path());
                    let bounds_tracker = live.then(|| {
                        let bounds_map = self.tile_bounds.clone();
                        let tile_path = item.path.clone();
                        let bounds_gen = self.tile_bounds_gen;
                        canvas(
                            move |bounds, _, _| {
                                bounds_map
                                    .borrow_mut()
                                    .insert(tile_path.clone(), (bounds_gen, bounds));
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0()
                    });

                    let cell = div()
                        .id((if live { "tile" } else { "tile-leaving" }, vis_idx))
                        .relative()
                        .flex_none()
                        .size(px(tile_side))
                        .rounded(radius)
                        .overflow_hidden()
                        .bg(placeholder_bg)
                        .when(live, |tile| {
                            tile.cursor_pointer()
                                .hover(|t| t.opacity(0.92))
                                .active(|t| t.opacity(0.75))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_viewer(vis_idx, window, cx);
                                }))
                        })
                        .children(bounds_tracker)
                        .child(if hidden_for_hero {
                            div().size_full().into_any_element()
                        } else {
                            match thumb {
                                Some(image) => div()
                                    .size_full()
                                    .opacity(thumb_alpha)
                                    .child(
                                        img(image)
                                            .size(px(tile_side))
                                            .aspect_square()
                                            .rounded(radius)
                                            .object_fit(ObjectFit::Cover),
                                    )
                                    .into_any_element(),
                                None if is_video => div()
                                    .size_full()
                                    .bg(color(palette::DARK.raised, 0.9))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(glyph(
                                        Glyph::Video,
                                        px(28.),
                                        solid(palette::DARK.secondary),
                                    ))
                                    .into_any_element(),
                                None => div().size_full().into_any_element(),
                            }
                        })
                        .children((!hidden_for_hero && is_video).then(|| {
                            div()
                                .absolute()
                                .bottom(px(6.))
                                .right(px(6.))
                                .px(px(6.))
                                .py(px(3.))
                                .rounded_full()
                                .bg(badge_bg)
                                .flex()
                                .items_center()
                                .gap(px(3.))
                                .child(glyph(Glyph::Play, px(11.), solid(0xFFFFFF)))
                        }))
                        .children((!hidden_for_hero && is_fav).then(|| {
                            div()
                                .absolute()
                                .top(px(6.))
                                .right(px(6.))
                                .size(px(22.))
                                .rounded_full()
                                .bg(badge_bg)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(glyph(Glyph::HeartFilled, px(12.), solid(look.accent)))
                        }));
                    cells.push(cell);
                }

                container
                    .when(next_is_tiles, |el| el.pb(px(gap)))
                    .child(div().flex().gap(px(gap)).children(cells))
                    .into_any_element()
            }
        }
    }

    fn render_albums_row(
        &self,
        row_ix: usize,
        pane_width: f32,
        top_pad: f32,
        bottom_pad: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cols = self.albums_columns.max(1);
        let start = row_ix * cols;
        if start >= self.albums.len() {
            return div().into_any_element();
        }
        let end = (start + cols).min(self.albums.len());
        let total_rows = self.albums.len().div_ceil(cols);
        let last = row_ix + 1 == total_rows;
        let edge = CONTENT_EDGE;
        let inner_w = (pane_width - 2.0 * edge).max(160.0);
        let card_w = ((inner_w - ALBUM_GAP * (cols - 1) as f32) / cols as f32).max(100.0);
        let look = &self.look;
        let top = if row_ix == 0 { top_pad + 4.0 } else { 0.0 };

        let mut cards = Vec::with_capacity(end - start);
        for album_ix in start..end {
            let album = &self.albums[album_ix];
            if let Some(cover) = &album.cover {
                self.request_thumbnail(cover, album.cover_kind);
            }
            let thumb = album
                .cover
                .as_ref()
                .and_then(|c| self.thumbnails.get(c))
                .cloned();
            let path = album.path.clone();
            let card_radius = px(look.group_radius());
            let card = island_run(look)
                .id(("album-card", album_ix))
                .flex_none()
                .w(px(card_w))
                .overflow_hidden()
                .cursor_pointer()
                .hover(|c| c.opacity(0.94))
                .active(|c| c.opacity(0.8))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_section(Section::Album(path.clone()), cx);
                }))
                .child(
                    div()
                        .w(px(card_w))
                        .h(px(card_w * 0.82))
                        .bg(control_fill(look))
                        .overflow_hidden()
                        .rounded_t(card_radius)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(match thumb {
                            Some(image) => img(image)
                                .w(px(card_w))
                                .h(px(card_w * 0.82))
                                .aspect_ratio(1.0 / 0.82)
                                .rounded_t(card_radius)
                                .object_fit(ObjectFit::Cover)
                                .into_any_element(),
                            None => icon(Icon::Folder, px(34.), secondary(look)).into_any_element(),
                        }),
                )
                .child(
                    div()
                        .px(px(12.))
                        .py(px(10.))
                        .flex()
                        .items_baseline()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(solid(look.palette.foreground))
                                .child(album.name.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .whitespace_nowrap()
                                .text_size(px(12.))
                                .text_color(secondary(look))
                                .child(item_count_label(album.count)),
                        ),
                );
            cards.push(card);
        }

        div()
            .px(px(edge))
            .pt(px(top))
            .pb(px(if last { bottom_pad } else { ALBUM_GAP }))
            .child(div().flex().gap(px(ALBUM_GAP)).children(cards))
            .into_any_element()
    }
}
