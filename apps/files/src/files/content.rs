//! Virtual file views: List mode (`island_list`) and Grid mode (bare previews
//! and centered filenames inside one unified virtual island, with no cards
//! around individual files and no redundant Folder or size subtitles), plus
//! empty, loading and unreadable notices.

use std::time::Instant;

use denial_look::mobile::{CONTENT_EDGE, ISLAND_GAP, TOUCH};
use denial_look::words::{fill, tr};
use denial_look::{HOVER_FILL, INSET, PRESSED_FILL, decelerate};
use denial_look_gpui::{
    Icon, Item, ScrollBar, Segment, chip, color, control_radius, grid_row, grid_rows, icon,
    island_list, scroll_bar, shadow, solid,
};
use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, ListState, ObjectFit, Stateful, Window, div, img,
    prelude::*, px,
};

use super::{DropTarget, Files, LeavingFiles};
use super::parts::{
    Face, Fill, ROW_GAP, ROW_ICON, ROW_PAD, ROW_TEXT, button, notice_island, secondary,
};
use crate::model::{Entry, FileKind, Location, ViewMode};

/// Horizontal gap between bare grid items.
const GRID_GAP: f32 = 8.0;
/// Preferred minimum item width in Grid view.
pub const GRID_CELL_MIN: f32 = 122.0;
/// The narrowest pane whose list has size and date columns.
const WIDE_COLUMNS: f32 = 420.0;

impl Files {
    /// Renders the active virtual file listing (List or Grid) for the current
    /// location or search query.
    pub(super) fn file_view(
        &self,
        top: f32,
        bottom: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = self.look.clone();

        // Unreadable folder notice.
        if let Some(error) = &self.error {
            let error = error.clone();
            let has_parent = self.location.folder().and_then(|p| p.parent()).is_some();
            return div()
                .size_full()
                .px(px(CONTENT_EDGE))
                .pt(px(top))
                .pb(px(bottom))
                .child(notice_island(
                    &look,
                    Icon::Alert,
                    tr("Cannot open folder"),
                    error,
                    has_parent.then(|| {
                        button(
                            &look,
                            "err-up",
                            Face::Both(Icon::ArrowUp, tr("Parent folder")),
                            Fill::Control,
                            self.wide,
                            true,
                            cx,
                            |this, _, cx| this.go_up(cx),
                        )
                    }),
                ))
                .into_any_element();
        }

        // Empty state notice (only once loading/searching has finished so
        // fast folder switches never flash a loading or empty card).
        if self.active_shown().is_empty() {
            if self.loading || (self.searching && self.search_busy) {
                return div().size_full().into_any_element();
            }
            let (glyph, title, body, action) = if self.searching {
                (
                    Icon::Search,
                    tr("Nothing found"),
                    fill("No files matching {query}", &[("query", &self.search_query)]),
                    None,
                )
            } else if self.location == Location::Trash {
                (
                    Icon::Delete,
                    tr("Trash is empty"),
                    tr("Items you delete appear here until you empty Trash.").to_owned(),
                    None,
                )
            } else if self.location == Location::Recent {
                (
                    Icon::Recent,
                    tr("No recent files"),
                    tr("Files you open or save will appear here.").to_owned(),
                    None,
                )
            } else if !self.entries.is_empty() && !self.prefs.show_hidden {
                (
                    Icon::EyeOff,
                    tr("Only hidden items here"),
                    fill(
                        "{count} hidden items in this folder",
                        &[("count", &self.entries.len().to_string())],
                    ),
                    Some(button(
                        &look,
                        "empty-show-hidden",
                        Face::Both(Icon::Eye, tr("Show hidden files")),
                        Fill::Control,
                        self.wide,
                        true,
                        cx,
                        |this, _, cx| this.toggle_hidden(cx),
                    )),
                )
            } else {
                (
                    Icon::Folder,
                    tr("This folder is empty"),
                    tr("Create a new folder or paste items here.").to_owned(),
                    Some(button(
                        &look,
                        "empty-new-folder",
                        Face::Both(Icon::FolderPlus, tr("New folder")),
                        Fill::Control,
                        self.wide,
                        true,
                        cx,
                        |this, window, cx| this.open_new_folder(window, cx),
                    )),
                )
            };
            return div()
                .size_full()
                .px(px(CONTENT_EDGE))
                .pt(px(top))
                .pb(px(bottom))
                .child(notice_island(&look, glyph, title, body, action))
                .into_any_element();
        }

        match self.prefs.view_mode {
            ViewMode::List => self.virtual_list_view(top, bottom, now, cx),
            ViewMode::Grid => self.virtual_grid_view(top, bottom, now, cx),
        }
    }

    /// The scroll bar of the listing on screen, clear of what floats over its
    /// top and bottom; none over a notice.
    pub(super) fn file_scroll_bar(&self, top: f32, bottom: f32) -> Option<ScrollBar<ListState>> {
        if self.error.is_some() || self.active_shown().is_empty() {
            return None;
        }
        Some(match self.prefs.view_mode {
            ViewMode::List => {
                scroll_bar("list-scroll-bar", &self.list_state, &self.look, top, bottom)
            }
            ViewMode::Grid => {
                scroll_bar("grid-scroll-bar", &self.grid_state, &self.look, top, bottom)
            }
        })
    }

    /// About how tall a row of the list is, its separator with it. The list
    /// takes the rows it has not laid out yet for this, so the scroll bar is
    /// right from the first frame.
    pub(super) fn list_row_height(&self) -> f32 {
        let two_lines = self
            .active_shown()
            .first()
            .and_then(|&ix| self.active_entries().get(ix))
            .is_some_and(|entry| !entry.subtitle_prefix.is_empty() || entry.trash.is_some());
        match (self.wide, self.content_width >= WIDE_COLUMNS) {
            (true, true) if !two_lines => 51.0,
            (true, true) => 56.0,
            (true, false) => 58.0,
            (false, _) => 63.5,
        }
    }

    /// [`Self::list_row_height`] for a row of tiles.
    pub(super) fn grid_row_height(&self) -> f32 {
        if self.wide { 147.0 } else { 155.0 }
    }

    /// Renders a frozen snapshot of the outgoing file listing during a mobile
    /// `Files` <-> `Recent` slide so the leaving tab stays visible until off-screen.
    pub(super) fn leaving_file_view(
        &self,
        leaving: &LeavingFiles,
        top: f32,
        bottom: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if leaving.shown.is_empty() {
            return div().size_full().into_any_element();
        }
        let has_mobile_crumbs = !self.wide && matches!(leaving.location, Location::Folder(_));
        match leaving.view_mode {
            ViewMode::List => island_list(
                &leaving.list_state,
                &self.look,
                top,
                bottom,
                cx,
                move |view, ix, _, _| view.leaving_list_item(ix, has_mobile_crumbs, now),
            )
            .into_any_element(),
            ViewMode::Grid => island_list(
                &leaving.grid_state,
                &self.look,
                top,
                bottom,
                cx,
                move |view, ix, _, _| view.leaving_grid_item(ix, has_mobile_crumbs, now),
            )
            .into_any_element(),
        }
    }

    fn leaving_list_item(&self, ix: usize, has_mobile_crumbs: bool, now: Instant) -> Item {
        let Some(leaving) = self.moving.as_ref().and_then(|m| m.leaving_files.as_ref()) else {
            return Item::None;
        };
        let offset = usize::from(has_mobile_crumbs);
        if has_mobile_crumbs && ix == 0 {
            return Item::apart(self.leaving_breadcrumbs_strip(&leaving.breadcrumbs));
        }
        let row_ix = ix - offset;
        let count = leaving.shown.len();
        let Some(&entry_ix) = leaving.shown.get(row_ix) else {
            return Item::None;
        };
        let Some(entry) = leaving.entries.get(entry_ix) else {
            return Item::None;
        };
        let segment = Segment::at(row_ix, count);
        let look = &self.look;
        let row = div()
            .id(("leaving-row", row_ix))
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .min_h(px(58.0))
            .px(px(ROW_PAD))
            .py(px(8.0))
            .flex()
            .items_center()
            .gap(px(ROW_GAP))
            .when(segment.first, |r| r.rounded_t(px(look.group_radius())))
            .when(segment.last, |r| r.rounded_b(px(look.group_radius())))
            .child(self.entry_tile(entry, ROW_ICON, 20.0, now))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis_middle()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(solid(look.palette.foreground))
                            .child(entry.name.clone()),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.5))
                            .text_color(secondary(look))
                            .child(entry.meta_line.clone()),
                    ),
            );
        Item::row(segment, Some(ROW_TEXT), row)
    }

    fn leaving_grid_item(&self, ix: usize, has_mobile_crumbs: bool, now: Instant) -> Item {
        let Some(leaving) = self.moving.as_ref().and_then(|m| m.leaving_files.as_ref()) else {
            return Item::None;
        };
        let offset = usize::from(has_mobile_crumbs);
        if has_mobile_crumbs && ix == 0 {
            return Item::apart(self.leaving_breadcrumbs_strip(&leaving.breadcrumbs));
        }
        let row_ix = ix - offset;
        let cols = self.grid_columns.max(2);
        let start = row_ix * cols;
        if start >= leaving.shown.len() {
            return Item::None;
        }
        let total_rows = grid_rows(leaving.shown.len(), cols);
        let segment = Segment::at(row_ix, total_rows);
        let end = (start + cols).min(leaving.shown.len());
        let look = &self.look;
        let max_w: f32 = 104.0;
        let max_h: f32 = 96.0;
        let mut cells: Vec<AnyElement> = Vec::with_capacity(cols);
        for (shown_ix, &entry_ix) in leaving.shown.iter().enumerate().take(end).skip(start) {
            if let Some(entry) = leaving.entries.get(entry_ix) {
                let visual: AnyElement = if entry.can_thumbnail() {
                    if let Some(thumb) = self.thumbnails.get(&entry.path) {
                        let raw = thumb.size(0);
                        let (rw, rh) = (raw.width.0.max(1) as f32, raw.height.0.max(1) as f32);
                        let scale = (max_w / rw).min(max_h / rh);
                        let fit_w = (rw * scale).round().clamp(24.0, max_w);
                        let fit_h = (rh * scale).round().clamp(24.0, max_h);
                        div()
                            .w(px(fit_w))
                            .h(px(fit_h))
                            .rounded(px(8.))
                            .overflow_hidden()
                            .shadow(shadow(look))
                            .relative()
                            .child(
                                img(thumb.clone())
                                    .w(px(fit_w))
                                    .h(px(fit_h))
                                    .aspect_ratio(fit_w / fit_h)
                                    .rounded(px(8.))
                                    .object_fit(ObjectFit::Cover)
                                    .opacity(self.thumb_opacity(&entry.path, now)),
                            )
                            .into_any_element()
                    } else {
                        self.bare_grid_icon(entry).into_any_element()
                    }
                } else {
                    self.bare_grid_icon(entry).into_any_element()
                };
                cells.push(
                    div()
                        .id(("leaving-tile", shown_ix))
                        .w_full()
                        .min_w_0()
                        .overflow_hidden()
                        .px(px(6.))
                        .py(px(10.))
                        .border(px(1.))
                        .border_color(gpui::transparent_black())
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .w_full()
                                .h(px(max_h))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(visual),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_center()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis_middle()
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(solid(look.palette.foreground))
                                .child(entry.name.clone()),
                        )
                        .into_any_element(),
                );
            }
        }
        let row = div()
            .px(px(10.))
            .pt(px(if segment.first { 12.0 } else { 4.0 }))
            .pb(px(if segment.last { 12.0 } else { 4.0 }))
            .child(grid_row(cols, GRID_GAP, cells));
        Item::row(segment, None, row)
    }

    fn leaving_breadcrumbs_strip(
        &self,
        crumbs: &[(gpui::SharedString, std::path::PathBuf)],
    ) -> Div {
        let look = &self.look;
        let last = crumbs.len().saturating_sub(1);
        let mut strip = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .overflow_hidden();
        for (ix, (label, _)) in crumbs.iter().enumerate() {
            let current = ix == last;
            strip = strip.child(
                chip(look)
                    .py(px(6.))
                    .px(px(12.))
                    .text_size(px(13.))
                    .when(current, |c| {
                        c.bg(color(look.accent, 0.24))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(label.clone()),
            );
        }
        strip
    }

    fn virtual_list_view(
        &self,
        top: f32,
        bottom: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let has_mobile_crumbs =
            !self.wide && !self.searching && matches!(self.location, Location::Folder(_));
        island_list(
            &self.list_state,
            &self.look,
            top,
            bottom,
            cx,
            move |view, ix, window, cx| {
                let item = view.list_item(ix, has_mobile_crumbs, now, window, cx);
                view.flush_thumbs();
                item
            },
        )
        .into_any_element()
    }

    fn virtual_grid_view(
        &self,
        top: f32,
        bottom: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let has_mobile_crumbs =
            !self.wide && !self.searching && matches!(self.location, Location::Folder(_));
        island_list(
            &self.grid_state,
            &self.look,
            top,
            bottom,
            cx,
            move |view, ix, window, cx| {
                let item = view.grid_item(ix, has_mobile_crumbs, now, window, cx);
                view.flush_thumbs();
                item
            },
        )
        .into_any_element()
    }

    /// Mobile scrollable breadcrumb chip strip rendered as virtual item 0 so it
    /// scrolls smoothly with the list.
    fn mobile_breadcrumbs_strip(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let look = &self.look;
        let last = self.breadcrumbs.len().saturating_sub(1);
        let mut strip = div()
            .id("mobile-crumbs")
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.breadcrumb_scroll);

        for (ix, (label, path)) in self.breadcrumbs.iter().enumerate() {
            let current = ix == last;
            let target = path.clone();
            strip = strip.child(
                chip(look)
                    .id(("mcrumb", ix))
                    .py(px(6.))
                    .px(px(12.))
                    .text_size(px(13.))
                    .when(current, |c| {
                        c.bg(color(look.accent, 0.24))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.navigate(Location::Folder(target.clone()), cx);
                    }))
                    .child(label.clone()),
            );
        }
        strip
    }

    fn list_item(
        &mut self,
        ix: usize,
        has_mobile_crumbs: bool,
        now: Instant,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Item {
        let offset = usize::from(has_mobile_crumbs);
        if has_mobile_crumbs && ix == 0 {
            return Item::apart(self.mobile_breadcrumbs_strip(cx));
        }
        let row_ix = ix - offset;
        let shown = self.active_shown();
        let count = shown.len();
        let Some(&entry_ix) = shown.get(row_ix) else {
            return Item::None;
        };
        let Some(entry) = self.active_entries().get(entry_ix).cloned() else {
            return Item::None;
        };
        let segment = Segment::at(row_ix, count);
        let row = self.file_list_row(row_ix, entry, segment, now, cx);
        Item::row(segment, Some(ROW_TEXT), row)
    }

    fn grid_item(
        &mut self,
        ix: usize,
        has_mobile_crumbs: bool,
        now: Instant,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Item {
        let offset = usize::from(has_mobile_crumbs);
        if has_mobile_crumbs && ix == 0 {
            return Item::apart(self.mobile_breadcrumbs_strip(cx));
        }
        let row_ix = ix - offset;
        let cols = self.grid_columns.max(2);
        let start = row_ix * cols;
        let shown = self.active_shown();
        if start >= shown.len() {
            return Item::None;
        }
        let total_rows = grid_rows(shown.len(), cols);
        let segment = Segment::at(row_ix, total_rows);
        let end = (start + cols).min(shown.len());
        let mut cells: Vec<AnyElement> = Vec::with_capacity(cols);
        for (shown_ix, &entry_ix) in shown.iter().enumerate().take(end).skip(start) {
            if let Some(entry) = self.active_entries().get(entry_ix).cloned() {
                cells.push(self.file_grid_tile(shown_ix, entry, now, cx).into_any_element());
            }
        }
        let row = div()
            .px(px(10.))
            .pt(px(if segment.first { 12.0 } else { 4.0 }))
            .pb(px(if segment.last { 12.0 } else { 4.0 }))
            .child(grid_row(cols, GRID_GAP, cells));
        Item::row(segment, None, row)
    }

    fn file_list_row(
        &self,
        shown_ix: usize,
        entry: Entry,
        segment: Segment,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let look = self.look.clone();
        let selected = self.selected.contains(&entry.path);
        let focused = self.focused_index == Some(shown_ix);
        let is_cut = self.is_cut(&entry.path) || self.is_dragging(&entry.path);
        let drop_hot = entry.is_dir && self.is_drop_hover(&DropTarget::Folder(entry.path.clone()));
        let hover = color(look.palette.foreground, HOVER_FILL);
        let pressed = color(look.palette.foreground, PRESSED_FILL);

        let click_entry = entry.clone();
        let menu_entry = entry.clone();
        let hold_entry = entry.clone();

        let mut row = div()
            .id(("file-row", shown_ix))
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .min_h(px(if self.wide { 50.0 } else { 58.0 }))
            .px(px(ROW_PAD))
            .py(px(if self.wide { 6.0 } else { 8.0 }))
            .flex()
            .items_center()
            .gap(px(ROW_GAP))
            .cursor_pointer()
            .when(is_cut, |r| r.opacity(0.45))
            .when(drop_hot, |r| {
                r.bg(color(look.accent, 0.28))
                    .border(px(1.5))
                    .border_color(solid(look.accent))
            })
            .when(!drop_hot && selected, |r| r.bg(color(look.accent, 0.18)))
            .when(!drop_hot && focused && !selected && self.wide, |r| {
                r.bg(color(look.palette.foreground, 0.04))
            })
            .when(self.wide && !selected && !drop_hot, |r| {
                r.hover(move |s| s.bg(hover))
            })
            .active(move |s| s.bg(pressed))
            .when(segment.first, |r| r.rounded_t(px(look.group_radius())))
            .when(segment.last, |r| r.rounded_b(px(look.group_radius())))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.click_entry(shown_ix, click_entry.clone(), event, window, cx);
            }));

        // Selection check circle in mobile selection mode.
        if !self.wide && self.selection_mode {
            row = row.child(
                div()
                    .flex_none()
                    .size(px(22.))
                    .rounded_full()
                    .border(px(1.5))
                    .border_color(solid(if selected {
                        look.accent
                    } else {
                        look.palette.secondary
                    }))
                    .when(selected, |c| {
                        c.bg(solid(look.accent))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(Icon::Read, px(13.), solid(look.on_accent)))
                    }),
            );
        }

        row = row.child(self.entry_tile(&entry, ROW_ICON, 20.0, now));

        // Responsive list columns: drop extra right columns before text can
        // ever crowd or overflow when the pane narrows (such as with the
        // Preview inspector open).
        let show_wide_cols = self.wide && self.content_width >= WIDE_COLUMNS;
        let show_date_col = self.wide && self.content_width >= 560.0;

        if show_wide_cols {
            row = row
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis_middle()
                                .text_size(px(14.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(solid(if selected {
                                    look.accent_text
                                } else {
                                    look.palette.foreground
                                }))
                                .child(entry.name.clone()),
                        )
                        .when(!entry.subtitle_prefix.is_empty(), |col| {
                            col.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(secondary(&look))
                                    .child(entry.subtitle_prefix.clone()),
                            )
                        })
                        .when_some(entry.trash.as_ref(), |col, trash| {
                            col.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(secondary(&look))
                                    .child(trash.original_display.clone()),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(74.))
                        .overflow_hidden()
                        .flex()
                        .justify_end()
                        .child(
                            div()
                                .max_w_full()
                                .truncate()
                                .text_size(px(12.5))
                                .text_color(secondary(&look))
                                .child(entry.size_text.clone()),
                        ),
                )
                .when(show_date_col, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .w(px(92.))
                            .overflow_hidden()
                            .flex()
                            .justify_end()
                            .child(
                                div()
                                    .max_w_full()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .text_color(secondary(&look))
                                    .child(
                                        entry
                                            .trash
                                            .as_ref()
                                            .map(|t| t.deleted.clone())
                                            .unwrap_or_else(|| entry.date_text.clone()),
                                    ),
                            ),
                    )
                });
        } else {
            row = row
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis_middle()
                                .text_size(px(if self.wide { 14.0 } else { 15.0 }))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(solid(if selected {
                                    look.accent_text
                                } else {
                                    look.palette.foreground
                                }))
                                .child(entry.name.clone()),
                        )
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.5))
                                .text_color(secondary(&look))
                                .child(entry.meta_line.clone()),
                        ),
                )
                .when(!self.wide && !self.selection_mode, |r| {
                    r.child(
                        div()
                            .id(("row-more", shown_ix))
                            .flex_none()
                            .size(px(40.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .active(move |s| s.bg(pressed))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_item_menu(menu_entry.clone(), None, window, cx);
                            }))
                            .child(icon(Icon::More, px(18.), secondary(&look))),
                    )
                });
        }

        self.holdable(row, hold_entry, cx)
    }

    /// Bare grid item: aspect-fitted thumbnail or clean icon floating with no
    /// card frame, and only the filename underneath.
    fn file_grid_tile(
        &self,
        shown_ix: usize,
        entry: Entry,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let look = self.look.clone();
        let selected = self.selected.contains(&entry.path);
        let is_cut = self.is_cut(&entry.path) || self.is_dragging(&entry.path);
        let drop_hot = entry.is_dir && self.is_drop_hover(&DropTarget::Folder(entry.path.clone()));
        let hover = color(look.palette.foreground, HOVER_FILL);
        let pressed = color(look.palette.foreground, PRESSED_FILL);

        let click_entry = entry.clone();
        let hold_entry = entry.clone();

        let max_w: f32 = if self.wide { 96.0 } else { 104.0 };
        let max_h: f32 = if self.wide { 88.0 } else { 96.0 };

        let visual: AnyElement = if entry.can_thumbnail() {
            if let Some(thumb) = self.thumbnails.get(&entry.path) {
                let raw = thumb.size(0);
                let (rw, rh) = (raw.width.0.max(1) as f32, raw.height.0.max(1) as f32);
                let scale = (max_w / rw).min(max_h / rh);
                let fit_w = (rw * scale).round().clamp(24.0, max_w);
                let fit_h = (rh * scale).round().clamp(24.0, max_h);
                div()
                    .w(px(fit_w))
                    .h(px(fit_h))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .shadow(shadow(&look))
                    .relative()
                    .child(
                        img(thumb.clone())
                            .w(px(fit_w))
                            .h(px(fit_h))
                            .aspect_ratio(fit_w / fit_h)
                            .rounded(px(8.))
                            .object_fit(ObjectFit::Cover)
                            .opacity(self.thumb_opacity(&entry.path, now)),
                    )
                    .into_any_element()
            } else {
                if !self.thumb_failed.contains(&entry.path)
                    && !self.thumb_pending.contains(&entry.path)
                {
                    self.thumb_wanted.borrow_mut().push(entry.path.clone());
                }
                self.bare_grid_icon(&entry).into_any_element()
            }
        } else {
            self.bare_grid_icon(&entry).into_any_element()
        };

        // Always reserve the 1 px border so selecting or drag-hovering never
        // shifts tile height.
        let tile = div()
            .id(("file-tile", shown_ix))
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .px(px(6.))
            .py(px(10.))
            .rounded(control_radius(&look))
            .border(px(1.))
            .border_color(if drop_hot {
                solid(look.accent)
            } else if selected {
                color(look.accent, 0.7)
            } else {
                gpui::transparent_black()
            })
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .when(is_cut, |t| t.opacity(0.45))
            .when(drop_hot, |t| t.bg(color(look.accent, 0.28)))
            .when(!drop_hot && selected, |t| t.bg(color(look.accent, 0.22)))
            .when(self.wide && !selected && !drop_hot, |t| {
                t.hover(move |s| s.bg(hover))
            })
            .active(move |s| s.bg(pressed))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.click_entry(shown_ix, click_entry.clone(), event, window, cx);
            }))
            .child(
                div()
                    .w_full()
                    .h(px(max_h))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(visual),
            )
            .child(
                div()
                    .w_full()
                    .text_center()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_middle()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(solid(if selected {
                        look.accent_text
                    } else {
                        look.palette.foreground
                    }))
                    .child(entry.name.clone()),
            );

        self.holdable(tile, hold_entry, cx)
    }

    fn bare_grid_icon(&self, entry: &Entry) -> Div {
        let look = &self.look;
        let tint = match entry.kind {
            FileKind::Folder => solid(look.accent_text),
            FileKind::BrokenLink => solid(look.palette.error),
            other => match other.tint() {
                Some(rgb) => solid(rgb),
                None => secondary(look),
            },
        };
        let symlink_dot = entry.is_symlink.then(|| {
            div()
                .absolute()
                .right(px(0.))
                .bottom(px(0.))
                .size(px(16.))
                .rounded_full()
                .bg(solid(look.palette.raised))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(
                    Icon::ExternalLink,
                    px(10.),
                    solid(look.palette.foreground),
                ))
        });
        div()
            .relative()
            .size(px(58.))
            .flex()
            .items_center()
            .justify_center()
            .child(icon(entry.kind.icon(), px(50.), tint))
            .children(symlink_dot)
    }

    pub(super) fn thumb_opacity(&self, path: &std::path::Path, now: Instant) -> f32 {
        self.thumb_fade
            .get(path)
            .map_or(1.0, |tween| decelerate(tween.progress(now)))
    }

    pub(super) fn grid_columns_for(content_width: f32) -> usize {
        let usable = (content_width - 2.0 * CONTENT_EDGE - 20.0).max(200.0);
        ((usable + GRID_GAP) / (GRID_CELL_MIN + GRID_GAP))
            .floor()
            .clamp(2.0, 9.0) as usize
    }

    pub(super) fn mobile_screen_top(&self) -> f32 {
        self.status_top + INSET + denial_look::mobile::content_top()
    }

    /// Top padding inside the desktop virtual list: zero so the file list/grid
    /// aligns pixel-for-pixel with the left sidebar below the full-width bar.
    pub(super) fn desktop_content_top(&self) -> f32 {
        0.0
    }

    pub(super) fn mobile_list_bottom(&self) -> f32 {
        let has_banner = self.clipboard.is_some()
            || (self.location == Location::Trash && !self.entries.is_empty());
        let extra = if self.selection_mode {
            TOUCH + ISLAND_GAP
        } else if has_banner {
            denial_look::mobile::TAB_BAR + TOUCH + 2.0 * ISLAND_GAP
        } else {
            denial_look::mobile::TAB_BAR
        };
        denial_look::mobile::content_bottom(0.0, extra, 0.0)
    }
}
