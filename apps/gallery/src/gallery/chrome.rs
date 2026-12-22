//! Responsive browse chrome:
//! - Mobile (< 800 lp): floating top glass group (search or title + back) and
//!   anchored frosted bottom tab bar with sliding accent pill.
//! - Desktop (>= 800 lp): two-pane layout on window frost with left sidebar
//!   (search, library sections, virtualized albums) and top toolbar over the grid.

use std::time::Instant;

use denial_look::mobile::{GESTURE_INSET, GROUP_HEIGHT, TAB_BAR, TOUCH};
use denial_look::words::tr;
use denial_look::{INSET, floating, lerp_rgb};
use denial_look_gpui::{
    Icon, bar_fill, color, control_fill, control_radius, glass_group, icon, island, solid,
};
use gpui::{Context, Div, FontWeight, ObjectFit, div, img, list, prelude::*, px};

use super::parts::{
    ICON_SIZE, glyph_button, hover_bg, icon_button, item_count_label, media_summary, pressed_bg,
    secondary,
};
use super::{Density, Gallery, SIDEBAR_WIDTH, Section, Tab};
use crate::icons::{Glyph, glyph};

const PILL_WIDTH: f32 = 56.0;
const PILL_HEIGHT: f32 = 28.0;
const PILL_TOP: f32 = 6.0;

const TABS: [(Tab, Icon, &str); 3] = [
    (Tab::Photos, Icon::Photos, "Photos"),
    (Tab::Albums, Icon::Folder, "Albums"),
    (Tab::Favorites, Icon::Heart, "Favorites"),
];

impl Gallery {
    /// Wide desktop two-pane browse layout on the window's frost.
    pub(super) fn render_wide_browse(
        &mut self,
        width: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let main_width = (width - SIDEBAR_WIDTH).max(320.0);
        div()
            .size_full()
            .flex()
            .child(self.render_sidebar(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .relative()
                    .overflow_hidden()
                    .child(self.render_main_content(main_width, now, cx))
                    .child(self.render_wide_top_bar(cx)),
            )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let total = self.items.len();
        let fav_count = self.items.iter().filter(|i| i.favorite).count();
        let video_count = self
            .items
            .iter()
            .filter(|i| i.kind == crate::library::MediaKind::Video)
            .count();

        let search_bar = glass_group(&look)
            .h(px(GROUP_HEIGHT))
            .px(px(6.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(42.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .rounded(control_radius(&look))
                    .bg(control_fill(&look))
                    .child(icon(Icon::Search, px(18.), secondary(&look)))
                    .child(div().flex_1().min_w_0().child(self.search.clone())),
            )
            .children((!self.query.is_empty()).then(|| {
                icon_button(&look, "sidebar-clear", Icon::Close, look.palette.foreground)
                    .size(px(36.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.search.update(cx, |input, cx| input.clear(cx));
                    }))
            }));

        let nav_row = |id: &'static str,
                       active: bool,
                       leading: gpui::AnyElement,
                       label: &'static str,
                       count: usize,
                       target: Section,
                       cx: &mut Context<Self>| {
            let hover = hover_bg(&look);
            let pressed = pressed_bg(&look);
            let active_bg = color(look.accent, 0.16);
            let text_ink = if active {
                solid(look.accent_text)
            } else {
                solid(look.palette.foreground)
            };
            div()
                .id(id)
                .h(px(42.))
                .px(px(10.))
                .rounded(control_radius(&look))
                .flex()
                .items_center()
                .gap(px(10.))
                .cursor_pointer()
                .when(active, |row| row.bg(active_bg))
                .when(!active, move |row| {
                    row.hover(move |r| r.bg(hover))
                        .active(move |r| r.bg(pressed))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_section(target.clone(), cx);
                }))
                .child(leading)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(14.))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(text_ink)
                        .child(tr(label)),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(if active { text_ink } else { secondary(&look) })
                        .child(count.to_string()),
                )
        };

        let no_query = self.query.is_empty();
        let photos_active = no_query && self.section == Section::Photos;
        let favs_active = no_query && self.section == Section::Favorites;
        let videos_active = no_query && self.section == Section::Videos;

        let library_island = island(&look)
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(nav_row(
                "nav-photos",
                photos_active,
                icon(
                    Icon::Photos,
                    px(19.),
                    solid(if photos_active {
                        look.accent_text
                    } else {
                        look.palette.secondary
                    }),
                )
                .into_any_element(),
                "Photos",
                total,
                Section::Photos,
                cx,
            ))
            .child(nav_row(
                "nav-favorites",
                favs_active,
                if favs_active {
                    glyph(Glyph::HeartFilled, px(19.), solid(look.accent_text)).into_any_element()
                } else {
                    icon(Icon::Heart, px(19.), solid(look.palette.secondary)).into_any_element()
                },
                "Favorites",
                fav_count,
                Section::Favorites,
                cx,
            ))
            .child(nav_row(
                "nav-videos",
                videos_active,
                glyph(
                    Glyph::Video,
                    px(19.),
                    solid(if videos_active {
                        look.accent_text
                    } else {
                        look.palette.secondary
                    }),
                )
                .into_any_element(),
                "Videos",
                video_count,
                Section::Videos,
                cx,
            ));

        let albums_caption = div()
            .px(px(10.))
            .pt(px(8.))
            .pb(px(2.))
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(solid(look.accent_text))
            .child(tr("Albums").to_uppercase());

        let albums_island = island(&look)
            .flex_1()
            .min_h_0()
            .p(px(6.))
            .overflow_hidden()
            .child(if self.albums.is_empty() {
                div()
                    .p(px(12.))
                    .text_size(px(13.))
                    .text_color(secondary(&look))
                    .child(tr("No albums yet"))
                    .into_any_element()
            } else {
                list(
                    self.sidebar_albums_list.clone(),
                    cx.processor(|this, ix: usize, _, cx| this.sidebar_album_row(ix, cx)),
                )
                .size_full()
                .into_any_element()
            });

        div()
            .w(px(SIDEBAR_WIDTH))
            .flex_none()
            .h_full()
            .p(px(INSET))
            .flex()
            .flex_col()
            .gap(px(INSET + 2.0))
            .child(search_bar)
            .child(library_island)
            .child(albums_caption)
            .child(albums_island)
    }

    fn sidebar_album_row(&self, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(album) = self.albums.get(ix) else {
            return div().into_any_element();
        };
        let look = &self.look;
        if let Some(cover) = &album.cover {
            self.request_thumbnail(cover, album.cover_kind);
        }
        let thumb = album
            .cover
            .as_ref()
            .and_then(|c| self.thumbnails.get(c))
            .cloned();
        let active = self.query.is_empty() && self.section == Section::Album(album.path.clone());
        let hover = hover_bg(look);
        let pressed = pressed_bg(look);
        let active_bg = color(look.accent, 0.16);
        let text_ink = if active {
            solid(look.accent_text)
        } else {
            solid(look.palette.foreground)
        };
        let path = album.path.clone();

        div()
            .id(("sidebar-album", ix))
            .h(px(46.))
            .px(px(6.))
            .rounded(control_radius(look))
            .flex()
            .items_center()
            .gap(px(10.))
            .cursor_pointer()
            .when(active, |row| row.bg(active_bg))
            .when(!active, move |row| {
                row.hover(move |r| r.bg(hover))
                    .active(move |r| r.bg(pressed))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_section(Section::Album(path.clone()), cx);
            }))
            .child(
                div()
                    .flex_none()
                    .size(px(32.))
                    .rounded(px(7.))
                    .overflow_hidden()
                    .bg(control_fill(look))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(match thumb {
                        Some(image) => img(image)
                            .size_full()
                            .object_fit(ObjectFit::Cover)
                            .into_any_element(),
                        None => icon(Icon::Folder, px(16.), secondary(look)).into_any_element(),
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(14.))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(text_ink)
                    .child(album.name.clone()),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(if active { text_ink } else { secondary(look) })
                    .child(album.count.to_string()),
            )
            .into_any_element()
    }

    fn render_wide_top_bar(&self, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let (title, subtitle) = self.section_header();
        let can_shrink = self.density != Density::Compact;
        let can_grow = self.density != Density::Large;

        div()
            .absolute()
            .top(px(INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .child(
                glass_group(&look)
                    .size_full()
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_baseline()
                            .gap(px(10.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(19.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(secondary(&look))
                                    .child(subtitle),
                            ),
                    )
                    .child(
                        glyph_button(
                            &look,
                            "wide-sort",
                            Glyph::Sort,
                            if self.newest_first {
                                look.palette.foreground
                            } else {
                                look.accent_text
                            },
                        )
                        .size(px(38.))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_sort(cx))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .px(px(4.))
                            .h(px(36.))
                            .rounded_full()
                            .bg(control_fill(&look))
                            .child(
                                icon_button(
                                    &look,
                                    "density-smaller",
                                    Icon::Minus,
                                    if can_shrink {
                                        look.palette.foreground
                                    } else {
                                        look.palette.secondary
                                    },
                                )
                                .size(px(30.))
                                .when(can_shrink, |b| {
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.set_density(this.density.smaller(), cx);
                                    }))
                                }),
                            )
                            .child(
                                icon_button(
                                    &look,
                                    "density-larger",
                                    Icon::Plus,
                                    if can_grow {
                                        look.palette.foreground
                                    } else {
                                        look.palette.secondary
                                    },
                                )
                                .size(px(30.))
                                .when(can_grow, |b| {
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.set_density(this.density.larger(), cx);
                                    }))
                                }),
                            ),
                    )
                    .child(
                        icon_button(&look, "wide-refresh", Icon::Retry, look.palette.foreground)
                            .size(px(38.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_scan(window, cx);
                            })),
                    ),
            )
    }

    /// Narrow mobile browse layout following `MOBILE_APP_MATERIALS.md`.
    pub(super) fn render_mobile_browse(
        &mut self,
        width: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        self.follow_scroll();
        let on_tabs = !matches!(self.section, Section::Album(_));
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .child(self.render_main_content(width, now, cx))
            .child(self.render_mobile_top_bar(cx))
            .children(on_tabs.then(|| self.render_mobile_tab_bar(width, now, cx)))
    }

    fn render_mobile_top_bar(&self, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let away = if self.query.is_empty() && !matches!(self.section, Section::Album(_)) {
            self.scroll_away.away()
        } else {
            0.0
        };

        let content = match &self.section {
            Section::Album(_) => {
                let (title, subtitle) = self.section_header();
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(4.))
                    .child(
                        icon_button(&look, "mob-back", Icon::Back, look.palette.foreground)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.back(&super::Back, window, cx);
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(17.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(secondary(&look))
                                    .child(subtitle),
                            ),
                    )
                    .child(
                        glyph_button(
                            &look,
                            "mob-album-sort",
                            Glyph::Sort,
                            if self.newest_first {
                                look.palette.foreground
                            } else {
                                look.accent_text
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_sort(cx))),
                    )
            }
            Section::Albums if self.query.is_empty() => div()
                .size_full()
                .flex()
                .items_center()
                .gap(px(6.))
                .pl(px(16.))
                .pr(px(4.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(19.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tr("Albums")),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(secondary(&look))
                                .child(item_count_label(self.albums.len())),
                        ),
                )
                .child(
                    icon_button(&look, "mob-refresh", Icon::Retry, look.palette.foreground)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.start_scan(window, cx);
                        })),
                ),
            Section::Favorites if self.query.is_empty() => {
                let (_, subtitle) = self.section_header();
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .pl(px(16.))
                    .pr(px(4.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(19.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(tr("Favorites")),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(secondary(&look))
                                    .child(subtitle),
                            ),
                    )
                    .child(
                        glyph_button(
                            &look,
                            "mob-fav-sort",
                            Glyph::Sort,
                            if self.newest_first {
                                look.palette.foreground
                            } else {
                                look.accent_text
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_sort(cx))),
                    )
            }
            _ => div()
                .size_full()
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(4.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(TOUCH))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(11.))
                        .rounded(control_radius(&look))
                        .bg(control_fill(&look))
                        .child(icon(Icon::Search, px(ICON_SIZE), secondary(&look)))
                        .child(div().flex_1().min_w_0().child(self.search.clone())),
                )
                .children((!self.query.is_empty()).then(|| {
                    icon_button(&look, "mob-clear", Icon::Close, look.palette.foreground)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.search.update(cx, |input, cx| input.clear(cx));
                        }))
                }))
                .children(self.query.is_empty().then(|| {
                    glyph_button(
                        &look,
                        "mob-sort",
                        Glyph::Sort,
                        if self.newest_first {
                            look.palette.foreground
                        } else {
                            look.accent_text
                        },
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_sort(cx)))
                })),
        };

        div()
            .absolute()
            .top(px(self.status_top + INSET - away))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .child(glass_group(&look).size_full().child(content))
    }

    fn render_mobile_tab_bar(&self, width: f32, now: Instant, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let palette = &look.palette;
        let pill = match self.tab_slide_progress(now) {
            Some((from, to, t)) => from as f32 + (to as f32 - from as f32) * t,
            None => self.tab.index() as f32,
        };
        let cell = width / TABS.len() as f32;
        let mut tabs = div().relative().h(px(TAB_BAR)).flex().child(
            div()
                .absolute()
                .top(px(PILL_TOP))
                .left(px(pill * cell + (cell - PILL_WIDTH) / 2.0))
                .w(px(PILL_WIDTH))
                .h(px(PILL_HEIGHT))
                .rounded_full()
                .bg(solid(look.accent)),
        );

        for (index, (tab, ic, label)) in TABS.into_iter().enumerate() {
            let selected = self.tab == tab;
            let under = (1.0 - (pill - index as f32).abs()).clamp(0.0, 1.0);
            let glyph_ink = lerp_rgb(palette.secondary, look.on_accent, under);
            let label_ink = if selected {
                palette.foreground
            } else {
                palette.secondary
            };
            tabs = tabs.child(
                div()
                    .id(label)
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .pt(px(PILL_TOP))
                    .gap(px(2.))
                    .text_size(px(11.))
                    .font_weight(if selected {
                        FontWeight::BOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(solid(label_ink))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.switch_tab(tab, cx);
                    }))
                    .child(
                        div()
                            .w(px(PILL_WIDTH))
                            .h(px(PILL_HEIGHT))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .child(icon(ic, px(20.), solid(glyph_ink))),
                    )
                    .child(div().max_w_full().truncate().child(tr(label))),
            );
        }

        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .occlude()
            .backdrop_blur(px(floating::BACKDROP_BLUR))
            .bg(bar_fill(&look))
            .border_t(px(floating::EDGE_WIDTH))
            .border_color(color(palette.foreground, palette.edge_alpha))
            .pb(px(GESTURE_INSET))
            .child(tabs)
    }

    pub(super) fn section_header(&self) -> (String, String) {
        if !self.query.is_empty() {
            return (
                tr("Search").to_owned(),
                media_summary(&self.items, &self.visible),
            );
        }
        let title = match &self.section {
            Section::Photos => tr("Photos").to_owned(),
            Section::Favorites => tr("Favorites").to_owned(),
            Section::Videos => tr("Videos").to_owned(),
            Section::Albums => tr("Albums").to_owned(),
            Section::Album(path) => self
                .albums
                .iter()
                .find(|a| &a.path == path)
                .map(|a| a.name.to_string())
                .or_else(|| {
                    path.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                })
                .unwrap_or_else(|| tr("Albums").to_owned()),
        };
        let subtitle = if self.section == Section::Albums {
            item_count_label(self.albums.len())
        } else {
            media_summary(&self.items, &self.visible)
        };
        (title, subtitle)
    }
}
