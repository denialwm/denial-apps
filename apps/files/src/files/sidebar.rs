//! Places, Bookmarks and Storage volumes: drawn as the left sidebar pane in
//! wide desktop windows, and as the Browse tab on mobile phones. Both share
//! the same data and bounded replaying scroll views.

use std::path::PathBuf;

use denial_look::mobile::{CONTENT_EDGE, GROUP_HEIGHT, ISLAND_GAP, TOUCH};
use denial_look::words::tr;
use denial_look::{HOVER_FILL, INSET, PRESSED_FILL};
use denial_look_gpui::{Icon, color, control_fill, control_radius, icon, island, solid};
use gpui::{AnyElement, Context, Div, FontWeight, SharedString, Stateful, div, prelude::*, px};

use super::Files;
use super::parts::{capacity_bar, secondary, section_heading};
use crate::model::Location;

pub const SIDEBAR_WIDTH: f32 = 256.0;

impl Files {
    /// Desktop left sidebar pane on the frosted window backing.
    pub(super) fn desktop_sidebar(&self, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        let sections = self.navigation_sections(true, cx);
        div()
            .w(px(SIDEBAR_WIDTH))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex_none()
                    .h(px(GROUP_HEIGHT + INSET))
                    .px(px(CONTENT_EDGE + 4.))
                    .pt(px(INSET))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(icon(Icon::Folder, px(22.), solid(look.accent_text)))
                    .child(
                        div()
                            .text_size(px(19.))
                            .font_weight(FontWeight::BOLD)
                            .child(tr("Files")),
                    ),
            )
            .child(
                div()
                    .cull_offscreen()
                    .replay_scroll(|_, _, _| false)
                    .id("desktop-sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.sidebar_scroll)
                    .px(px(INSET))
                    .pt(px(INSET))
                    .pb(px(18.))
                    .flex()
                    .flex_col()
                    .gap(px(ISLAND_GAP))
                    .children(sections),
            )
    }

    /// Mobile Browse tab: storage overview, places, bookmarks and volumes.
    pub(super) fn mobile_browse_screen(&self, bottom: f32, cx: &mut Context<Self>) -> AnyElement {
        let sections = self.navigation_sections(false, cx);
        div()
            .cull_offscreen()
            .replay_scroll(|_, _, _| false)
            .id("mobile-browse-scroll")
            .size_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.browse_scroll)
            .px(px(CONTENT_EDGE))
            .pt(px(self.mobile_screen_top()))
            .pb(px(bottom))
            .flex()
            .flex_col()
            .gap(px(ISLAND_GAP))
            .children(sections)
            .into_any_element()
    }

    fn navigation_sections(&self, wide: bool, cx: &mut Context<Self>) -> Vec<Div> {
        let look = &self.look;
        let sep = color(look.palette.separator, look.palette.separator_alpha);
        let mut sections = Vec::new();

        // 1. Places island (Home, user folders, Recent, Trash).
        let mut places_rows: Vec<Stateful<Div>> = Vec::new();
        let total_places = self.places.len() + 2;
        for (ix, place) in self.places.iter().enumerate() {
            let loc = Location::Folder(place.path.clone());
            let active = wide && self.location == loc;
            places_rows.push(self.nav_row(
                ("place", ix),
                place.icon,
                place.label.clone(),
                None,
                active,
                ix == 0,
                ix + 1 == total_places,
                wide,
                cx,
                move |this, cx| this.open_from_sidebar(loc.clone(), cx),
            ));
        }
        places_rows.push(self.nav_row(
            "place-recent",
            Icon::Recent,
            tr("Recent").into(),
            None,
            wide && self.location == Location::Recent,
            false,
            false,
            wide,
            cx,
            |this, cx| this.open_from_sidebar(Location::Recent, cx),
        ));
        let trash_badge = (self.trash_count > 0).then(|| self.trash_count.to_string().into());
        places_rows.push(self.nav_row(
            "place-trash",
            Icon::Delete,
            tr("Trash").into(),
            trash_badge,
            wide && self.location == Location::Trash,
            false,
            true,
            wide,
            cx,
            |this, cx| this.open_from_sidebar(Location::Trash, cx),
        ));

        sections.push(
            div()
                .flex()
                .flex_col()
                .gap(px(INSET))
                .child(section_heading(look, wide, "Places"))
                .child(build_nav_island(look, sep, places_rows)),
        );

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
                let remove_path = bookmark.clone();
                let row = self
                    .nav_row(
                        ("bookmark", ix),
                        Icon::Starred,
                        label,
                        None,
                        active,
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
            sections.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(INSET))
                    .child(section_heading(look, wide, "Bookmarks"))
                    .child(build_nav_island(look, sep, rows)),
            );
        }

        // 3. Storage / Mounted volumes island.
        if !self.mounts.is_empty() {
            let count = self.mounts.len();
            let mut mount_island = island(look).flex().flex_col().overflow_hidden();
            for (ix, mount) in self.mounts.iter().enumerate() {
                if ix > 0 {
                    mount_island = mount_island.child(div().h(px(1.)).ml(px(46.)).bg(sep));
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
                let row = div()
                    .id(("mount", ix))
                    .px(px(12.))
                    .py(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .cursor_pointer()
                    .when(active, |r| r.bg(color(look.accent, 0.16)))
                    .when(wide && !active, |r| r.hover(move |s| s.bg(hover)))
                    .active(move |s| s.bg(pressed))
                    .when(ix == 0, |r| r.rounded_t(px(look.group_radius())))
                    .when(ix + 1 == count, |r| r.rounded_b(px(look.group_radius())))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_from_sidebar(Location::Folder(target.clone()), cx);
                    }))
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
                mount_island = mount_island.child(row);
            }
            sections.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(INSET))
                    .child(section_heading(look, wide, "Storage"))
                    .child(mount_island),
            );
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
        div()
            .id(id)
            .h(px(row_h))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(12.))
            .cursor_pointer()
            .when(active, |r| r.bg(color(look.accent, 0.18)))
            .when(wide && !active, |r| r.hover(move |s| s.bg(hover)))
            .active(move |s| s.bg(pressed))
            .when(first, |r| r.rounded_t(px(look.group_radius())))
            .when(last, |r| r.rounded_b(px(look.group_radius())))
            .on_click(cx.listener(move |this, _, _, cx| {
                action(this, cx);
            }))
            .child(icon(
                glyph,
                px(19.),
                solid(if active {
                    look.accent_text
                } else {
                    look.palette.foreground
                }),
            ))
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
                    .text_color(solid(if active {
                        look.accent_text
                    } else {
                        look.palette.foreground
                    }))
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

fn build_nav_island(look: &denial_look::Look, sep: gpui::Hsla, rows: Vec<Stateful<Div>>) -> Div {
    let mut card = island(look).flex().flex_col().overflow_hidden();
    for (ix, row) in rows.into_iter().enumerate() {
        if ix > 0 {
            card = card.child(div().h(px(1.)).ml(px(43.)).bg(sep));
        }
        card = card.child(row);
    }
    card
}
