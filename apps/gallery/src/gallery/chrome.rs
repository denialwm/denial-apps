//! Responsive browse chrome:
//! - Mobile (< 800 lp): floating top glass group (search or title + back) and
//!   anchored frosted bottom tab bar with sliding accent pill.
//! - Desktop (>= 800 lp): two-pane layout on window frost with left sidebar
//!   (search, library sections, virtualized albums) and top toolbar over the grid.

use std::time::Instant;

use denial_look::mobile::{GESTURE_INSET, GROUP_HEIGHT, TAB_BAR, TOUCH};
use denial_look::words::tr;
use denial_look::{INSET, decelerate, floating, lerp_rgb, motion};
use denial_look_gpui::input::press_anywhere;
use denial_look_gpui::{
    Icon, bar_fill, color, control_fill, control_radius, glass_group, icon, island, solid,
};
use gpui::{Context, Div, FontWeight, ObjectFit, div, img, list, prelude::*, px};

use super::parts::{
    ICON_SIZE, glyph_button, hover_bg, icon_button, item_count_label, media_summary, pressed_bg,
    secondary,
};
use super::{BrowseKind, Density, Gallery, SIDEBAR_WIDTH, Section, Tab};
use crate::icons::{Glyph, glyph};

const PILL_WIDTH: f32 = 62.0;
const PILL_HEIGHT: f32 = 32.0;
const TAB_ICON_SIZE: f32 = 24.0;
const TAB_GESTURE_PAD: f32 = 16.0;
const PILL_TOP: f32 = 20.0;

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
        let (dx, dy) = self.section_enter.offset(now);
        let opacity = self.section_enter.opacity(now);
        div()
            .size_full()
            .flex()
            .child(self.render_sidebar(now, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .relative()
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .left(px(dx))
                            .top(px(dy))
                            .opacity(opacity)
                            .child(self.render_main_content(main_width, now, cx)),
                    )
                    .child(self.render_wide_top_bar(cx)),
            )
    }

    fn render_sidebar(&self, now: Instant, cx: &mut Context<Self>) -> Div {
        const LIB_ROW_H: f32 = 42.0;
        const LIB_GAP: f32 = 2.0;
        const LIB_PAD: f32 = 6.0;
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
                press_anywhere(div(), &self.search)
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

        let no_query = self.query.is_empty();
        let pill_pos = self.sidebar_indicator.value();
        let pill_alpha = if no_query {
            self.sidebar_lib_reveal.progress(now)
        } else {
            0.0
        };
        let nav_row = |id: &'static str,
                       index: usize,
                       active: bool,
                       leading: gpui::AnyElement,
                       label: &'static str,
                       count: usize,
                       target: Section,
                       cx: &mut Context<Self>| {
            let hover = hover_bg(&look);
            let pressed = pressed_bg(&look);
            let under = ((1.0 - (pill_pos - index as f32).abs()).clamp(0.0, 1.0)) * pill_alpha;
            let text_ink = solid(lerp_rgb(look.palette.foreground, look.accent_text, under));
            let count_ink = solid(lerp_rgb(look.palette.secondary, look.accent_text, under));
            div()
                .id(id)
                .relative()
                .h(px(LIB_ROW_H))
                .px(px(10.))
                .rounded(control_radius(&look))
                .flex()
                .items_center()
                .gap(px(10.))
                .cursor_pointer()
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
                        .text_color(count_ink)
                        .child(count.to_string()),
                )
        };

        let photos_active = no_query && self.section == Section::Photos;
        let favs_active = no_query && self.section == Section::Favorites;
        let videos_active = no_query && self.section == Section::Videos;
        let lib_pill = (pill_alpha > 0.001).then(|| {
            div()
                .absolute()
                .left(px(LIB_PAD))
                .right(px(LIB_PAD))
                .top(px(LIB_PAD + pill_pos * (LIB_ROW_H + LIB_GAP)))
                .h(px(LIB_ROW_H))
                .rounded(control_radius(&look))
                .bg(color(look.accent, 0.16 * pill_alpha))
                .child(
                    div()
                        .absolute()
                        .left(px(3.))
                        .top(px(9.))
                        .bottom(px(9.))
                        .w(px(3.))
                        .rounded_full()
                        .bg(solid(look.accent))
                        .opacity(pill_alpha),
                )
        });
        let photos_under = (1.0 - pill_pos.abs()).clamp(0.0, 1.0) * pill_alpha;
        let favs_under = (1.0 - (pill_pos - 1.0).abs()).clamp(0.0, 1.0) * pill_alpha;
        let videos_under = (1.0 - (pill_pos - 2.0).abs()).clamp(0.0, 1.0) * pill_alpha;

        let library_island = island(&look)
            .relative()
            .p(px(LIB_PAD))
            .flex()
            .flex_col()
            .gap(px(LIB_GAP))
            .children(lib_pill)
            .child(nav_row(
                "nav-photos",
                0,
                photos_active,
                icon(
                    Icon::Photos,
                    px(19.),
                    solid(lerp_rgb(
                        look.palette.secondary,
                        look.accent_text,
                        photos_under,
                    )),
                )
                .into_any_element(),
                "Photos",
                total,
                Section::Photos,
                cx,
            ))
            .child(nav_row(
                "nav-favorites",
                1,
                favs_active,
                if favs_active {
                    glyph(
                        Glyph::HeartFilled,
                        px(19.),
                        solid(lerp_rgb(
                            look.palette.secondary,
                            look.accent_text,
                            favs_under,
                        )),
                    )
                    .into_any_element()
                } else {
                    icon(
                        Icon::Heart,
                        px(19.),
                        solid(lerp_rgb(
                            look.palette.secondary,
                            look.accent_text,
                            favs_under,
                        )),
                    )
                    .into_any_element()
                },
                "Favorites",
                fav_count,
                Section::Favorites,
                cx,
            ))
            .child(nav_row(
                "nav-videos",
                2,
                videos_active,
                glyph(
                    Glyph::Video,
                    px(19.),
                    solid(lerp_rgb(
                        look.palette.secondary,
                        look.accent_text,
                        videos_under,
                    )),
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
            .px(px(INSET))
            .pt(px(self.status_top + INSET))
            .pb(px(self.gesture_zone + INSET))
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
                            .size(px(32.))
                            .aspect_square()
                            .rounded(px(7.))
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
            .top(px(self.status_top + INSET))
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
        let mut screens = Vec::new();
        if let Some(moving) = &self.browse_move {
            let ((lx, lop), (sx, sop), shown_over) = moving.places(now);
            let leaving_pane = div()
                .id("browse-leaving")
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(lx * width))
                .w(px(width))
                .opacity(lop)
                .child(self.render_leaving_browse(&moving.leaving, width, now, cx));
            let shown_pane = div()
                .id("browse-shown")
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(sx * width))
                .w(px(width))
                .opacity(sop)
                .child(self.render_main_content(width, now, cx));
            if shown_over {
                screens.extend([leaving_pane, shown_pane]);
            } else {
                screens.extend([shown_pane, leaving_pane]);
            }
        } else {
            let (dx, dy) = self.section_enter.offset(now);
            let opacity = self.section_enter.opacity(now);
            screens.push(
                div()
                    .id("browse-shown")
                    .absolute()
                    .inset_0()
                    .left(px(dx))
                    .top(px(dy))
                    .opacity(opacity)
                    .child(self.render_main_content(width, now, cx)),
            );
        }

        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .children(screens)
            .child(self.render_mobile_top_bar(now, cx))
            .children(self.render_mobile_tab_bar(width, now, cx))
    }

    fn mobile_top_contents(&self, section: &Section, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        match section {
            Section::Album(_) => {
                let (title, subtitle) = self.section_header_for(section);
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
                let (_, subtitle) = self.section_header_for(section);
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
                    press_anywhere(div(), &self.search)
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
        }
    }

    fn render_mobile_top_bar(&self, now: Instant, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let away = if self.query.is_empty() && !matches!(self.section, Section::Album(_)) {
            self.scroll_away.away()
        } else {
            0.0
        };

        let mut group = glass_group(&look).size_full().relative().overflow_hidden();
        if let Some(moving) = &self.browse_move {
            let out = moving.clock.segment(0, motion::GROUP_OUT).progress(now);
            let come = decelerate(
                moving
                    .clock
                    .segment(motion::GROUP_IN_DELAY, motion::GROUP_IN)
                    .progress(now),
            );
            group = group
                .child(
                    div()
                        .id("top-leaving")
                        .absolute()
                        .inset_0()
                        .opacity(1.0 - out)
                        .child(self.mobile_top_contents(&moving.leaving_section, cx)),
                )
                .child(
                    div()
                        .id("top-shown")
                        .absolute()
                        .inset_0()
                        .opacity(come)
                        .child(self.mobile_top_contents(&self.section, cx)),
                );
        } else {
            group = group.child(
                div()
                    .id("top-shown")
                    .absolute()
                    .inset_0()
                    .child(self.mobile_top_contents(&self.section, cx)),
            );
        }

        div()
            .absolute()
            .top(px(self.status_top + INSET - away))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .child(group)
    }

    fn render_mobile_tab_bar(&self, width: f32, now: Instant, cx: &mut Context<Self>) -> Option<Div> {
        let on_tabs = !matches!(self.section, Section::Album(_));
        let down = match &self.browse_move {
            Some(moving) => match moving.kind {
                BrowseKind::OpenAlbum => moving.done(now),
                BrowseKind::BackFromAlbum => 1.0 - moving.done(now),
                BrowseKind::Tabs { .. } => 0.0,
            },
            None => {
                if on_tabs {
                    0.0
                } else {
                    1.0
                }
            }
        };
        if down >= 1.0 {
            return None;
        }

        let look = self.look.clone();
        let palette = &look.palette;
        let pill = self.tab_indicator.value();
        let cell = width / TABS.len() as f32;
        let tab_area = TAB_BAR + GESTURE_INSET - TAB_GESTURE_PAD;
        let mut tabs = div().relative().h(px(tab_area)).flex().child(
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
            let label_ink = lerp_rgb(palette.secondary, palette.foreground, under);
            tabs = tabs.child(
                div()
                    .id(label)
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .pt(px(PILL_TOP))
                    .gap(px(3.))
                    .text_size(px(11.))
                    .line_height(px(14.))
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
                            .child(icon(ic, px(TAB_ICON_SIZE), solid(glyph_ink))),
                    )
                    .child(div().max_w_full().truncate().child(tr(label))),
            );
        }

        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(-(TAB_BAR + GESTURE_INSET) * down))
                .occlude()
                .backdrop_blur(px(floating::BACKDROP_BLUR))
                .bg(bar_fill(&look))
                .border_t(px(floating::EDGE_WIDTH))
                .border_color(color(palette.foreground, palette.edge_alpha))
                .pb(px(TAB_GESTURE_PAD))
                .child(tabs),
        )
    }

    pub(super) fn section_header(&self) -> (String, String) {
        self.section_header_for(&self.section)
    }

    fn section_header_for(&self, section: &Section) -> (String, String) {
        if !self.query.is_empty() {
            return (
                tr("Search").to_owned(),
                media_summary(&self.items, &self.visible),
            );
        }
        let title = match section {
            Section::Photos => tr("Photos").to_owned(),
            Section::Favorites => tr("Favorites").to_owned(),
            Section::Videos => tr("Videos").to_owned(),
            Section::Albums => tr("Albums").to_owned(),
            Section::Album(path) => self
                .albums
                .iter()
                .find(|a| &a.path == path)
                .map(|a| a.name.to_string())
                .or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_else(|| tr("Albums").to_owned()),
        };
        let subtitle = if *section == Section::Albums {
            item_count_label(self.albums.len())
        } else {
            media_summary(&self.items, &self.visible)
        };
        (title, subtitle)
    }
}
