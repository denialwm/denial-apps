//! Floating glass chrome: the full-width top toolbar on wide desktop windows,
//! clickable breadcrumbs (empty space switches to path editing), inline search,
//! mobile top group and anchored bottom tab bar, floating clipboard/selection
//! action bar, and the desktop status strip aligned to the content edges.

use std::time::Instant;

use denial_look::floating;
use denial_look::mobile::{CONTENT_EDGE, GESTURE_INSET, GROUP_HEIGHT, TAB_BAR, TOUCH};
use denial_look::words::{fill, tr};
use denial_look::{HOVER_FILL, INSET, PRESSED_FILL, lerp_rgb};
use denial_look_gpui::{
    Icon, bar_fill, chip, color, control_fill, control_radius, glass_group, icon, solid,
};
use gpui::{Context, Div, FontWeight, Window, div, prelude::*, px};

use super::parts::{Face, Fill, button, secondary};
use super::{FileClipboard, Files, MobileTab, Sheet};
use crate::model::{Location, ViewMode};

const PILL_WIDTH: f32 = 56.0;
const PILL_HEIGHT: f32 = 28.0;
const PILL_TOP: f32 = 6.0;

const MOBILE_TABS: [(MobileTab, Icon, &str); 3] = [
    (MobileTab::Browse, Icon::Storage, "Browse"),
    (MobileTab::Files, Icon::Folder, "Files"),
    (MobileTab::Recent, Icon::Recent, "Recent"),
];

impl Files {
    /// Full-width desktop glass toolbar spanning the whole window top, aligned
    /// with the `CONTENT_EDGE` outer grid.
    pub(super) fn desktop_top_bar(&self, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let can_back = !self.history_back.is_empty();
        let can_forward = !self.history_forward.is_empty();
        let can_up = self
            .location
            .folder()
            .and_then(|f| f.parent())
            .is_some();

        let center: Div = if self.searching {
            self.search_box(true, cx)
        } else if self.editing_path {
            self.path_box(cx)
        } else {
            self.desktop_breadcrumbs(cx)
        };

        let view_icon = match self.prefs.view_mode {
            ViewMode::List => Icon::Photos,
            ViewMode::Grid => Icon::List,
        };
        let is_folder = self.location.folder().is_some();

        let mut bar = glass_group(&look)
            .h(px(GROUP_HEIGHT))
            .w_full()
            .px(px(6.))
            .flex()
            .items_center()
            .gap(px(4.))
            .child(button(
                &look,
                "nav-back",
                Face::Icon(Icon::Back),
                Fill::Clear,
                true,
                can_back,
                cx,
                |this, _, cx| this.go_history_back(cx),
            ))
            .child(button(
                &look,
                "nav-forward",
                Face::Icon(Icon::Chevron),
                Fill::Clear,
                true,
                can_forward,
                cx,
                |this, _, cx| this.go_history_forward(cx),
            ))
            .child(button(
                &look,
                "nav-up",
                Face::Icon(Icon::ArrowUp),
                Fill::Clear,
                true,
                can_up,
                cx,
                |this, _, cx| this.go_up(cx),
            ))
            .child(div().flex_1().min_w_0().px(px(4.)).child(center));

        if !self.searching {
            bar = bar.child(button(
                &look,
                "toggle-search",
                Face::Icon(Icon::Search),
                Fill::Clear,
                true,
                is_folder,
                cx,
                |this, window, cx| this.start_search(window, cx),
            ));
        }

        bar = bar
            .child(button(
                &look,
                "toggle-view",
                Face::Icon(view_icon),
                Fill::Clear,
                true,
                true,
                cx,
                |this, _, cx| this.toggle_view_mode(cx),
            ))
            .child(button(
                &look,
                "open-sort",
                Face::Icon(Icon::Sort),
                Fill::Clear,
                true,
                true,
                cx,
                |this, _, cx| this.open_sheet(Sheet::SortMenu, cx),
            ))
            .when(is_folder, |bar| {
                bar.child(button(
                    &look,
                    "new-folder",
                    Face::Icon(Icon::FolderPlus),
                    Fill::Clear,
                    true,
                    true,
                    cx,
                    |this, window, cx| this.open_new_folder(window, cx),
                ))
            })
            .child(button(
                &look,
                "toggle-inspector",
                Face::Icon(Icon::Info),
                if self.inspector_open {
                    Fill::Control
                } else {
                    Fill::Clear
                },
                true,
                true,
                cx,
                |this, _, cx| this.toggle_inspector(cx),
            ))
            .child(button(
                &look,
                "more-menu",
                Face::Icon(Icon::More),
                Fill::Clear,
                true,
                true,
                cx,
                |this, _, cx| this.open_sheet(Sheet::MoreMenu, cx),
            ));

        div()
            .flex_none()
            .px(px(CONTENT_EDGE))
            .pt(px(10.))
            .child(bar)
    }

    /// Breadcrumb bar: clicking any segment navigates there; clicking any
    /// empty space in the bar switches to direct path editing.
    fn desktop_breadcrumbs(&self, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        let foreground = look.palette.foreground;
        let hover = color(foreground, HOVER_FILL);
        let pressed = color(foreground, PRESSED_FILL);

        if !matches!(self.location, Location::Folder(_)) {
            return div().w_full().child(
                div()
                    .id("special-location-bar")
                    .h(px(40.))
                    .w_full()
                    .px(px(12.))
                    .rounded(control_radius(look))
                    .bg(control_fill(look))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_text()
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.start_edit_path(window, cx);
                    }))
                    .child(icon(
                        match self.location {
                            Location::Recent => Icon::Recent,
                            Location::Trash => Icon::Delete,
                            Location::Folder(_) => Icon::Folder,
                        },
                        px(18.),
                        solid(look.accent_text),
                    ))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(14.))
                            .child(self.location.title(&self.home)),
                    ),
            );
        }

        let last = self.breadcrumbs.len().saturating_sub(1);
        let mut row = div()
            .id("desktop-crumbs")
            .flex_none()
            .max_w_full()
            .h(px(40.))
            .flex()
            .items_center()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.breadcrumb_scroll)
            .pl(px(6.))
            .gap(px(2.));

        for (ix, (label, path)) in self.breadcrumbs.iter().enumerate() {
            if ix > 0 {
                row = row.child(icon(Icon::Chevron, px(14.), secondary(look)));
            }
            let target = path.clone();
            let current = ix == last;
            row = row.child(
                div()
                    .id(("crumb", ix))
                    .flex_none()
                    .h(px(32.))
                    .px(px(10.))
                    .rounded(control_radius(look))
                    .flex()
                    .items_center()
                    .text_size(px(14.))
                    .font_weight(if current {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(solid(if current {
                        foreground
                    } else {
                        look.palette.secondary
                    }))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .active(move |s| s.bg(pressed))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.navigate(Location::Folder(target.clone()), cx);
                    }))
                    .child(label.clone()),
            );
        }

        // Clicking any empty space to the right of (or around) the breadcrumbs
        // switches to editable path mode without needing an edit icon.
        let empty_spacer = div()
            .id("crumbs-empty-edit")
            .flex_1()
            .min_w(px(24.))
            .h_full()
            .cursor_text()
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.start_edit_path(window, cx);
            }));

        div()
            .h(px(40.))
            .w_full()
            .rounded(control_radius(look))
            .bg(control_fill(look))
            .flex()
            .items_center()
            .overflow_hidden()
            .child(row)
            .child(empty_spacer)
    }

    fn path_box(&self, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        div()
            .h(px(40.))
            .w_full()
            .rounded(control_radius(look))
            .bg(control_fill(look))
            .border(px(1.))
            .border_color(color(look.accent, 0.7))
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(12.))
            .pr(px(4.))
            .child(icon(Icon::Folder, px(16.), solid(look.accent_text)))
            .child(div().flex_1().min_w_0().child(self.path_input.clone()))
            .child(button(
                look,
                "cancel-path",
                Face::Icon(Icon::Close),
                Fill::Clear,
                true,
                true,
                cx,
                |this, window, cx| this.cancel_edit_path(window, cx),
            ))
    }

    fn search_box(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        let height = if compact { 40.0 } else { TOUCH };
        div()
            .h(px(height))
            .w_full()
            .rounded(control_radius(look))
            .bg(control_fill(look))
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(12.))
            .pr(px(4.))
            .child(icon(Icon::Search, px(18.), secondary(look)))
            .child(div().flex_1().min_w_0().child(self.search_input.clone()))
            .child(button(
                look,
                "close-search",
                Face::Icon(Icon::Close),
                Fill::Clear,
                compact,
                true,
                cx,
                |this, window, cx| this.stop_search(window, cx),
            ))
    }

    /// Mobile top floating glass group under the status bar.
    pub(super) fn mobile_top_group(&self, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let mut inner = div()
            .size_full()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(4.));

        if self.searching {
            inner = inner.child(div().flex_1().min_w_0().child(self.search_box(false, cx)));
        } else if self.selection_mode {
            let count = self.selected.len();
            inner = inner
                .child(button(
                    &look,
                    "exit-select",
                    Face::Icon(Icon::Close),
                    Fill::Clear,
                    false,
                    true,
                    cx,
                    |this, _, cx| this.clear_selection(cx),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(18.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(fill(
                            "{count} selected",
                            &[("count", &count.to_string())],
                        )),
                )
                .child(button(
                    &look,
                    "select-all-mobile",
                    Face::Label(tr("All")),
                    Fill::Clear,
                    false,
                    true,
                    cx,
                    |this, _, cx| this.select_all(cx),
                ));
        } else {
            let show_back = self.mobile_tab == MobileTab::Files
                && (self.location.folder().and_then(|f| f.parent()).is_some()
                    || !self.history_back.is_empty());
            let title: gpui::SharedString = match self.mobile_tab {
                MobileTab::Browse => tr("Files").into(),
                MobileTab::Recent => tr("Recent").into(),
                MobileTab::Files => self.location.title(&self.home),
            };
            if show_back {
                inner = inner.child(button(
                    &look,
                    "mobile-back",
                    Face::Icon(Icon::Back),
                    Fill::Clear,
                    false,
                    true,
                    cx,
                    |this, window, cx| this.go_back_or_up(window, cx),
                ));
            } else {
                inner = inner.pl(px(12.));
            }
            inner = inner.child(
                div()
                    .id("mobile-title")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(
                        self.mobile_tab == MobileTab::Files
                            && self.location.folder().is_some(),
                        |t| {
                            t.cursor_pointer().on_click(cx.listener(|this, _, window, cx| {
                                this.open_go_to_path(window, cx);
                            }))
                        },
                    )
                    .child(title),
            );
            if self.mobile_tab == MobileTab::Files && self.location.folder().is_some() {
                inner = inner.child(button(
                    &look,
                    "mobile-search",
                    Face::Icon(Icon::Search),
                    Fill::Clear,
                    false,
                    true,
                    cx,
                    |this, window, cx| this.start_search(window, cx),
                ));
            }
            if self.mobile_tab == MobileTab::Files {
                inner = inner.child(button(
                    &look,
                    "mobile-more",
                    Face::Icon(Icon::More),
                    Fill::Clear,
                    false,
                    true,
                    cx,
                    |this, _, cx| this.open_sheet(Sheet::MoreMenu, cx),
                ));
            }
        }

        div()
            .absolute()
            .top(px(self.status_top + INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .child(glass_group(&look).size_full().child(inner))
    }

    /// Floating action strip when there are items on the clipboard, or in
    /// mobile multi-select mode, or when Trash has items (Empty Trash).
    pub(super) fn action_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let look = self.look.clone();

        // 1. Mobile multi-select action bar.
        if !self.wide && self.selection_mode {
            let has_sel = !self.selected.is_empty();
            let in_trash = self.location == Location::Trash;
            let mut row = glass_group(&look)
                .px(px(6.))
                .py(px(4.))
                .flex()
                .items_center()
                .justify_around()
                .gap(px(4.));
            if in_trash {
                row = row
                    .child(button(
                        &look,
                        "sel-restore",
                        Face::Both(Icon::Retry, tr("Restore")),
                        Fill::Accent,
                        false,
                        has_sel,
                        cx,
                        |this, _, cx| this.restore_selected(cx),
                    ))
                    .child(button(
                        &look,
                        "sel-delete-perm",
                        Face::Both(Icon::Delete, tr("Delete")),
                        Fill::Danger,
                        false,
                        has_sel,
                        cx,
                        |this, _, cx| this.confirm_delete_selected(cx),
                    ));
            } else {
                row = row
                    .child(button(
                        &look,
                        "sel-copy",
                        Face::Icon(Icon::Copy),
                        Fill::Clear,
                        false,
                        has_sel,
                        cx,
                        |this, _, cx| this.copy_selected(cx),
                    ))
                    .child(button(
                        &look,
                        "sel-cut",
                        Face::Icon(Icon::Cut),
                        Fill::Clear,
                        false,
                        has_sel,
                        cx,
                        |this, _, cx| this.cut_selected(cx),
                    ))
                    .child(button(
                        &look,
                        "sel-trash",
                        Face::Icon(Icon::Delete),
                        Fill::Danger,
                        false,
                        has_sel,
                        cx,
                        |this, _, cx| this.trash_selected(cx),
                    ));
            }
            return Some(
                div()
                    .absolute()
                    .left(px(CONTENT_EDGE))
                    .right(px(CONTENT_EDGE))
                    .bottom(px(GESTURE_INSET + INSET))
                    .child(row),
            );
        }

        // 2. Active clipboard banner (Copy / Move pending paste).
        if let Some(clip) = &self.clipboard {
            let can_paste = self.location.folder().is_some();
            let count = clip.paths().len();
            let label = match clip {
                FileClipboard::Copy(_) => fill(
                    "{count} to copy",
                    &[("count", &count.to_string())],
                ),
                FileClipboard::Cut(_) => fill(
                    "{count} to move",
                    &[("count", &count.to_string())],
                ),
            };
            let paste_label = match clip {
                FileClipboard::Copy(_) => tr("Paste here"),
                FileClipboard::Cut(_) => tr("Move here"),
            };
            let bar = glass_group(&look)
                .px(px(12.))
                .py(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(
                    match clip {
                        FileClipboard::Copy(_) => Icon::Copy,
                        FileClipboard::Cut(_) => Icon::Cut,
                    },
                    px(18.),
                    solid(look.accent_text),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(14.))
                        .child(label),
                )
                .child(button(
                    &look,
                    "paste-banner",
                    Face::Both(Icon::Paste, paste_label),
                    Fill::Accent,
                    self.wide,
                    can_paste,
                    cx,
                    |this, _, cx| this.paste_clipboard(cx),
                ))
                .child(button(
                    &look,
                    "clear-clipboard",
                    Face::Icon(Icon::Close),
                    Fill::Clear,
                    self.wide,
                    true,
                    cx,
                    |this, _, cx| this.clear_clipboard(cx),
                ));
            let bottom = if self.wide {
                44.0
            } else {
                TAB_BAR + GESTURE_INSET + INSET
            };
            let left = if self.wide {
                super::SIDEBAR_WIDTH + CONTENT_EDGE
            } else {
                CONTENT_EDGE
            };
            return Some(
                div()
                    .absolute()
                    .left(px(left))
                    .right(px(CONTENT_EDGE))
                    .bottom(px(bottom))
                    .child(bar),
            );
        }

        // 3. Trash banner when viewing non-empty Trash.
        if self.location == Location::Trash
            && !self.entries.is_empty()
            && (self.wide || self.mobile_tab == MobileTab::Files)
        {
            let bar = glass_group(&look)
                .px(px(14.))
                .py(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(Icon::Delete, px(18.), secondary(&look)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(14.))
                        .child(fill(
                            "{count} items in Trash",
                            &[("count", &self.entries.len().to_string())],
                        )),
                )
                .child(button(
                    &look,
                    "empty-trash-btn",
                    Face::Label(tr("Empty Trash")),
                    Fill::Danger,
                    self.wide,
                    true,
                    cx,
                    |this, _, cx| this.open_sheet(Sheet::ConfirmEmptyTrash, cx),
                ));
            let bottom = if self.wide {
                44.0
            } else {
                TAB_BAR + GESTURE_INSET + INSET
            };
            let left = if self.wide {
                super::SIDEBAR_WIDTH + CONTENT_EDGE
            } else {
                CONTENT_EDGE
            };
            return Some(
                div()
                    .absolute()
                    .left(px(left))
                    .right(px(CONTENT_EDGE))
                    .bottom(px(bottom))
                    .child(bar),
            );
        }

        None
    }

    /// Mobile anchored bottom tab bar with sliding accent pill.
    pub(super) fn mobile_tab_bar(
        &self,
        width: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if self.wide || self.selection_mode {
            return None;
        }
        let look = self.look.clone();
        let palette = &look.palette;
        let pill = match &self.moving {
            Some(moving) => {
                let t = moving.done(now);
                moving.from as f32 + (moving.to as f32 - moving.from as f32) * t
            }
            None => self.mobile_tab.index() as f32,
        };
        let cell = width / MOBILE_TABS.len() as f32;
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
        for (index, (tab, glyph, label)) in MOBILE_TABS.into_iter().enumerate() {
            let selected = self.mobile_tab == tab;
            let under = (1.0 - (pill - index as f32).abs()).clamp(0.0, 1.0);
            let glyph_ink = lerp_rgb(palette.secondary, look.on_accent, under);
            let label_ink = if selected {
                palette.foreground
            } else {
                palette.secondary
            };
            let icon_pill = div()
                .w(px(PILL_WIDTH))
                .h(px(PILL_HEIGHT))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .child(icon(glyph, px(20.), solid(glyph_ink)));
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
                        this.switch_mobile_tab(tab, cx);
                    }))
                    .child(icon_pill)
                    .child(div().max_w_full().truncate().child(tr(label))),
            );
        }
        Some(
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
                .child(tabs),
        )
    }

    /// Desktop footer aligned cleanly to the content island's exact left and
    /// right edges (`CONTENT_EDGE`): item/selection pill on the left, free
    /// space pill on the right.
    pub(super) fn desktop_status_bar(&self, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        let has_sel = !self.selected.is_empty();
        let in_trash = self.location == Location::Trash;

        let mut actions = div().flex().items_center().gap(px(6.));
        if has_sel {
            if in_trash {
                actions = actions
                    .child(self.status_action(
                        "st-restore",
                        Icon::Retry,
                        tr("Restore"),
                        cx,
                        |this, _, cx| this.restore_selected(cx),
                    ))
                    .child(self.status_action(
                        "st-del",
                        Icon::Delete,
                        tr("Delete"),
                        cx,
                        |this, _, cx| this.confirm_delete_selected(cx),
                    ));
            } else {
                actions = actions
                    .child(self.status_action(
                        "st-copy",
                        Icon::Copy,
                        tr("Copy"),
                        cx,
                        |this, _, cx| this.copy_selected(cx),
                    ))
                    .child(self.status_action(
                        "st-cut",
                        Icon::Cut,
                        tr("Cut"),
                        cx,
                        |this, _, cx| this.cut_selected(cx),
                    ))
                    .child(self.status_action(
                        "st-trash",
                        Icon::Delete,
                        tr("Trash"),
                        cx,
                        |this, _, cx| this.trash_selected(cx),
                    ));
            }
        }

        div()
            .flex_none()
            .h(px(38.))
            .px(px(CONTENT_EDGE))
            .pb(px(8.))
            .pt(px(4.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(chip(look).child(self.status_summary.clone()))
                    .child(actions),
            )
            .children(
                self.free_label
                    .as_ref()
                    .map(|free| chip(look).child(free.clone())),
            )
    }

    fn status_action(
        &self,
        id: &'static str,
        glyph: Icon,
        label: &'static str,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<Div> {
        let look = &self.look;
        let hover = color(look.palette.foreground, HOVER_FILL);
        let pressed = color(look.palette.foreground, PRESSED_FILL);
        chip(look)
            .id(id)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(pressed))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                action(this, window, cx);
            }))
            .child(icon(glyph, px(13.), solid(look.palette.foreground)))
            .child(label)
    }
}
