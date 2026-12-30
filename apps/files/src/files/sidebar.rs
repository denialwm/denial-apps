//! Places, Bookmarks and Storage volumes: drawn as the left sidebar pane in
//! wide desktop windows (aligned flush with the file area without section
//! titles), and as the Browse tab on mobile phones (with section chips).

use std::path::PathBuf;
use std::time::Instant;

use denial_look::mobile::{CONTENT_EDGE, GROUP_HEIGHT, ISLAND_GAP, TOUCH};
use denial_look::words::tr;
use denial_look::{HOVER_FILL, INSET, PRESSED_FILL, lerp_rgb};
use denial_look_gpui::{Icon, color, control_fill, control_radius, icon, island, solid};
use gpui::{AnyElement, Context, Div, FontWeight, SharedString, Stateful, canvas, div, prelude::*, px};

use super::{DropTarget, Files};
use super::parts::{capacity_bar, secondary, section_heading};
use crate::model::Location;

/// Width of the desktop sidebar including its left `CONTENT_EDGE` padding.
pub const SIDEBAR_WIDTH: f32 = 252.0;

impl Files {
    /// Desktop left sidebar pane aligned flush with the top bar's left edge
    /// (`CONTENT_EDGE`) and top-aligned with the file list/grid island.
    pub(super) fn desktop_sidebar(&self, now: Instant, cx: &mut Context<Self>) -> Div {
        let total_places = self.places.len() + 2;
        let places_h =
            (total_places as f32) * 42.0 + (total_places.saturating_sub(1) as f32) + 1.0;
        let bm_shown = self.prefs.bookmarks.len().min(4);
        let bm_h = if bm_shown == 0 {
            0.0
        } else {
            (bm_shown as f32) * 42.0 + (bm_shown.saturating_sub(1) as f32) + 1.0 + ISLAND_GAP
        };
        let min_drives_h = if self.mounts.is_empty() {
            0.0
        } else {
            ISLAND_GAP + 112.0
        };
        let sidebar_h = self.viewport_height
            - self.status_top
            - self.gesture_zone
            - (10.0 + GROUP_HEIGHT + ISLAND_GAP)
            - 12.0;
        let outer_scroll = sidebar_h < places_h + bm_h + min_drives_h;

        let sections = self.navigation_sections(true, outer_scroll, now, cx);
        let outer = div()
            .w(px(SIDEBAR_WIDTH))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden();
        if outer_scroll {
            // Very short window: let the whole sidebar scroll instead of
            // shrinking Places or starving Drives.
            outer.child(
                div()
                    .cull_offscreen()
                    .replay_scroll(|_, _, _| false)
                    .id("desktop-sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.sidebar_scroll)
                    .child(
                        div()
                            .w_full()
                            .pl(px(CONTENT_EDGE))
                            .pr_0()
                            .pt_0()
                            .pb(px(12.))
                            .flex()
                            .flex_col()
                            .gap(px(ISLAND_GAP))
                            .children(sections),
                    ),
            )
        } else {
            // Normal desktop height: Places stays fixed at full height and the
            // Drives card fills only up to the remaining space and scrolls
            // internally, so the outer column never jiggles by a pixel.
            outer.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .pl(px(CONTENT_EDGE))
                    .pr_0()
                    .pt_0()
                    .pb(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(ISLAND_GAP))
                    .overflow_hidden()
                    .children(sections),
            )
        }
    }

    /// Mobile Browse tab: storage overview, places, bookmarks and volumes.
    pub(super) fn mobile_browse_screen(
        &self,
        bottom: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sections = self.navigation_sections(false, true, now, cx);
        div()
            .cull_offscreen()
            .replay_scroll(|_, _, _| false)
            .id("mobile-browse-scroll")
            .size_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.browse_scroll)
            .child(
                div()
                    .w_full()
                    .px(px(CONTENT_EDGE))
                    .pt(px(self.mobile_screen_top()))
                    .pb(px(bottom))
                    .flex()
                    .flex_col()
                    .gap(px(ISLAND_GAP))
                    .children(sections),
            )
            .into_any_element()
    }

    fn navigation_sections(
        &self,
        wide: bool,
        outer_scroll: bool,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let look = &self.look;
        let sep = color(look.palette.separator, look.palette.separator_alpha);
        let mut sections = Vec::new();
        let pill = self.places_indicator.value();
        let highlight_p = if wide {
            self.places_highlight.progress(now)
        } else {
            0.0
        };

        // 1. Places island (Home, user folders, Recent, Trash).
        let mut places_rows: Vec<Stateful<Div>> = Vec::new();
        let total_places = self.places.len() + 2;
        for (ix, place) in self.places.iter().enumerate() {
            let loc = Location::Folder(place.path.clone());
            let active = wide && self.location == loc;
            let under = if wide {
                (1.0 - (pill - ix as f32).abs()).clamp(0.0, 1.0) * highlight_p
            } else {
                0.0
            };
            let drop = wide.then(|| DropTarget::Folder(place.path.clone()));
            places_rows.push(self.nav_row(
                ("place", ix),
                place.icon,
                place.label.clone(),
                None,
                active,
                under,
                wide,
                drop,
                ix == 0,
                ix + 1 == total_places,
                wide,
                cx,
                move |this, cx| this.open_from_sidebar(loc.clone(), cx),
            ));
        }
        let recent_ix = self.places.len();
        let recent_under = if wide {
            (1.0 - (pill - recent_ix as f32).abs()).clamp(0.0, 1.0) * highlight_p
        } else {
            0.0
        };
        places_rows.push(self.nav_row(
            "place-recent",
            Icon::Recent,
            tr("Recent").into(),
            None,
            wide && self.location == Location::Recent,
            recent_under,
            wide,
            None,
            false,
            false,
            wide,
            cx,
            |this, cx| this.open_from_sidebar(Location::Recent, cx),
        ));
        let trash_ix = self.places.len() + 1;
        let trash_under = if wide {
            (1.0 - (pill - trash_ix as f32).abs()).clamp(0.0, 1.0) * highlight_p
        } else {
            0.0
        };
        let trash_badge = (self.trash_count > 0).then(|| self.trash_count.to_string().into());
        places_rows.push(self.nav_row(
            "place-trash",
            Icon::Delete,
            tr("Trash").into(),
            trash_badge,
            wide && self.location == Location::Trash,
            trash_under,
            wide,
            wide.then_some(DropTarget::Trash),
            false,
            true,
            wide,
            cx,
            |this, cx| this.open_from_sidebar(Location::Trash, cx),
        ));

        let places_card = build_places_island(
            look,
            sep,
            places_rows,
            (wide && highlight_p > 0.005).then_some((pill, highlight_p)),
        );
        let (op0, dy0) = self.launch.item(0, now);
        if wide {
            sections.push(places_card.flex_none().relative().top(px(dy0)).opacity(op0));
        } else {
            sections.push(
                div()
                    .flex_none()
                    .relative()
                    .top(px(dy0))
                    .opacity(op0)
                    .flex()
                    .flex_col()
                    .gap(px(INSET))
                    .child(section_heading(look, "Places"))
                    .child(places_card),
            );
        }

        // 2. Bookmarks island (if any).
        if !self.prefs.bookmarks.is_empty() {
            let count = self.prefs.bookmarks.len();
            let mut rows = Vec::with_capacity(count);
            for (ix, bookmark) in self.prefs.bookmarks.iter().enumerate() {
                let label: SharedString = bookmark
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| bookmark.display().to_string())
                    .into();
                let loc = Location::Folder(bookmark.clone());
                let active = wide && self.location == loc;
                let drop = wide.then(|| DropTarget::Folder(bookmark.clone()));
                let remove_path = bookmark.clone();
                let row = self
                    .nav_row(
                        ("bookmark", ix),
                        Icon::Starred,
                        label,
                        None,
                        active,
                        if active { 1.0 } else { 0.0 },
                        false,
                        drop,
                        ix == 0,
                        ix + 1 == count,
                        wide,
                        cx,
                        move |this, cx| this.open_from_sidebar(loc.clone(), cx),
                    )
                    .child(
                        div()
                            .id(("unbookmark", ix))
                            .flex_none()
                            .size(px(28.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.remove_bookmark(&remove_path, cx);
                            }))
                            .child(icon(Icon::Close, px(14.), secondary(look))),
                    );
                rows.push(row);
            }
            let bm_card = if wide && count > 4 {
                let mut inner = div().w_full().flex().flex_col();
                for (ix, row) in rows.into_iter().enumerate() {
                    if ix > 0 {
                        inner = inner.child(div().flex_none().h(px(1.)).ml(px(43.)).bg(sep));
                    }
                    inner = inner.child(row);
                }
                island(look).flex_none().overflow_hidden().child(
                    div()
                        .cull_offscreen()
                        .replay_scroll(|_, _, _| false)
                        .id("desktop-bookmarks-scroll")
                        .w_full()
                        .max_h(px(4.0 * 42.0 + 3.0))
                        .overflow_y_scroll()
                        .restrict_scroll_to_axis()
                        .track_scroll(&self.bookmarks_scroll)
                        .child(inner),
                )
            } else {
                build_nav_island(look, sep, rows)
            };
            let (op, dy) = self.launch.item(sections.len(), now);
            if wide {
                sections.push(bm_card.flex_none().relative().top(px(dy)).opacity(op));
            } else {
                sections.push(
                    div()
                        .flex_none()
                        .relative()
                        .top(px(dy))
                        .opacity(op)
                        .flex()
                        .flex_col()
                        .gap(px(INSET))
                        .child(section_heading(look, "Bookmarks"))
                        .child(bm_card),
                );
            }
        }

        // 3. Storage / Mounted volumes island.
        if !self.mounts.is_empty() {
            let count = self.mounts.len();
            let mut mount_list = div().w_full().flex().flex_col();
            for (ix, mount) in self.mounts.iter().enumerate() {
                if ix > 0 {
                    mount_list = mount_list.child(div().flex_none().h(px(1.)).ml(px(46.)).bg(sep));
                }
                let loc = Location::Folder(mount.mount_point.clone());
                let active = wide && self.location == loc;
                let hover = color(look.palette.foreground, HOVER_FILL);
                let pressed = color(look.palette.foreground, PRESSED_FILL);
                let glyph = if mount.removable {
                    Icon::Device
                } else {
                    Icon::Storage
                };
                let target: PathBuf = mount.mount_point.clone();
                let drop_target = DropTarget::Folder(mount.mount_point.clone());
                let drop_hot = wide && self.is_drop_hover(&drop_target);
                let drop_targets = self.drop_targets.clone();
                let row = div()
                    .id(("mount", ix))
                    .flex_none()
                    .relative()
                    .px(px(12.))
                    .py(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .cursor_pointer()
                    .when(drop_hot, |r| {
                        r.bg(color(look.accent, 0.28))
                            .border(px(1.5))
                            .border_color(solid(look.accent))
                    })
                    .when(!drop_hot && active, |r| r.bg(color(look.accent, 0.16)))
                    .when(wide && !active && !drop_hot, |r| r.hover(move |s| s.bg(hover)))
                    .active(move |s| s.bg(pressed))
                    .when(ix == 0, |r| r.rounded_t(px(look.group_radius())))
                    .when(ix + 1 == count, |r| r.rounded_b(px(look.group_radius())))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_from_sidebar(Location::Folder(target.clone()), cx);
                    }))
                    .when(wide, |r| {
                        r.child(
                            canvas(
                                move |bounds, _, _| {
                                    drop_targets
                                        .borrow_mut()
                                        .push((drop_target.clone(), bounds));
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0()
                            .size_full(),
                        )
                    })
                    .child(
                        div()
                            .flex_none()
                            .size(px(32.))
                            .rounded(control_radius(look))
                            .bg(if active {
                                color(look.accent, 0.22)
                            } else {
                                control_fill(look)
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(
                                glyph,
                                px(18.),
                                solid(if active {
                                    look.accent_text
                                } else {
                                    look.palette.foreground
                                }),
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(mount.label.clone()),
                            )
                            .child(capacity_bar(look, mount.used_ratio))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(secondary(look))
                                    .child(mount.usage_text.clone()),
                            ),
                    );
                mount_list = mount_list.child(row);
            }
            let (op, dy) = self.launch.item(sections.len(), now);
            if wide {
                let scroller = div()
                    .cull_offscreen()
                    .replay_scroll(|_, _, _| false)
                    .id("desktop-mounts-scroll")
                    .w_full()
                    .min_h_0()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.mounts_scroll)
                    .child(mount_list);
                let mount_island = if outer_scroll {
                    island(look)
                        .flex_none()
                        .overflow_hidden()
                        .child(scroller.max_h(px(152.)))
                } else {
                    // Hug content when drives fit, or clamp to the exact
                    // remaining sidebar height via Taffy flex shrinking and
                    // scroll internally with zero pixel rounding drift.
                    island(look)
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .child(scroller)
                };
                sections.push(mount_island.relative().top(px(dy)).opacity(op));
            } else {
                let mount_island = island(look).flex_none().overflow_hidden().child(mount_list);
                sections.push(
                    div()
                        .flex_none()
                        .relative()
                        .top(px(dy))
                        .opacity(op)
                        .flex()
                        .flex_col()
                        .gap(px(INSET))
                        .child(section_heading(look, "Storage"))
                        .child(mount_island),
                );
            }
        }

        sections
    }

    #[allow(clippy::too_many_arguments)]
    fn nav_row(
        &self,
        id: impl Into<gpui::ElementId>,
        glyph: Icon,
        label: SharedString,
        badge: Option<SharedString>,
        active: bool,
        under: f32,
        pill_driven: bool,
        drop: Option<DropTarget>,
        first: bool,
        last: bool,
        wide: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let look = &self.look;
        let hover = color(look.palette.foreground, HOVER_FILL);
        let pressed = color(look.palette.foreground, PRESSED_FILL);
        let row_h = if wide { 42.0 } else { TOUCH };
        let drop_hot = drop
            .as_ref()
            .is_some_and(|target| self.is_drop_hover(target));
        let drop_targets = self.drop_targets.clone();
        let ink = lerp_rgb(look.palette.foreground, look.accent_text, under);
        div()
            .id(id)
            .flex_none()
            .relative()
            .h(px(row_h))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(12.))
            .cursor_pointer()
            .when(drop_hot, |r| {
                r.bg(color(look.accent, 0.28))
                    .border(px(1.5))
                    .border_color(solid(look.accent))
            })
            .when(!drop_hot && !pill_driven && active, |r| {
                r.bg(color(look.accent, 0.18))
            })
            .when(wide && !active && !drop_hot, |r| {
                r.hover(move |s| s.bg(hover))
            })
            .active(move |s| s.bg(pressed))
            .when(first, |r| r.rounded_t(px(look.group_radius())))
            .when(last, |r| r.rounded_b(px(look.group_radius())))
            .on_click(cx.listener(move |this, _, _, cx| {
                action(this, cx);
            }))
            .when_some(drop, |r, target| {
                r.child(
                    canvas(
                        move |bounds, _, _| {
                            drop_targets.borrow_mut().push((target.clone(), bounds));
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                )
            })
            .child(icon(glyph, px(19.), solid(ink)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(14.))
                    .font_weight(if active || under > 0.5 {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(solid(ink))
                    .child(label),
            )
            .children(badge.map(|text| {
                div()
                    .flex_none()
                    .px(px(8.))
                    .py(px(2.))
                    .rounded_full()
                    .bg(control_fill(look))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(secondary(look))
                    .child(text)
            }))
            .when(!wide, |r| {
                r.child(icon(Icon::Chevron, px(16.), secondary(look)))
            })
    }
}

fn build_places_island(
    look: &denial_look::Look,
    sep: gpui::Hsla,
    rows: Vec<Stateful<Div>>,
    pill: Option<(f32, f32)>,
) -> Div {
    let mut card = island(look)
        .flex_none()
        .relative()
        .flex()
        .flex_col()
        .overflow_hidden();
    if let Some((pos, alpha)) = pill {
        card = card.child(
            div()
                .absolute()
                .left(px(4.))
                .right(px(4.))
                .top(px(pos * 43.0 + 3.0))
                .h(px(36.))
                .rounded(control_radius(look))
                .bg(color(look.accent, 0.18 * alpha)),
        );
    }
    for (ix, row) in rows.into_iter().enumerate() {
        if ix > 0 {
            card = card.child(div().flex_none().h(px(1.)).ml(px(43.)).bg(sep));
        }
        card = card.child(row);
    }
    card
}

fn build_nav_island(look: &denial_look::Look, sep: gpui::Hsla, rows: Vec<Stateful<Div>>) -> Div {
    let mut card = island(look).flex_none().flex().flex_col().overflow_hidden();
    for (ix, row) in rows.into_iter().enumerate() {
        if ix > 0 {
            card = card.child(div().flex_none().h(px(1.)).ml(px(43.)).bg(sep));
        }
        card = card.child(row);
    }
    card
}
