//! Floating glass chrome: the full-width top toolbar on wide desktop windows,
//! clickable breadcrumbs (empty space switches to path editing), inline search,
//! mobile top group and anchored bottom tab bar, floating clipboard/selection
//! action bar, and the desktop status strip aligned to the content edges.

use std::time::Instant;

use denial_look::floating;
use denial_look::mobile::{CONTENT_EDGE, GESTURE_INSET, GROUP_HEIGHT, TAB_BAR, TOUCH};
use denial_look::words::{fill, tr};
use denial_look::{HOVER_FILL, INSET, PRESSED_FILL, decelerate, lerp_rgb};
use denial_look_gpui::input::press_anywhere;
use denial_look_gpui::{
    Icon, bar_fill, chip, color, control_fill, control_radius, glass_group, icon, solid,
};
use gpui::{
    Context, Div, FontWeight, Transformation, Window, canvas, div, prelude::*, px, radians,
    relative,
};

use super::parts::{Face, Fill, button, secondary};
use super::{DropTarget, FileClipboard, Files, MobileTab, Sheet};
use crate::model::{Location, ViewMode};

const PILL_WIDTH: f32 = 62.0;
const PILL_HEIGHT: f32 = 32.0;
const TAB_ICON_SIZE: f32 = 24.0;
const TAB_GESTURE_PAD: f32 = 16.0;
const PILL_TOP: f32 = 20.0;

const MOBILE_TABS: [(MobileTab, Icon, &str); 3] = [
    (MobileTab::Browse, Icon::Storage, "Browse"),
    (MobileTab::Files, Icon::Folder, "Files"),
    (MobileTab::Recent, Icon::Recent, "Recent"),
];

impl Files {
    /// Subtle spinning indicator rendered inside a fixed slot in the path or
    /// search bar only while slow loading or recursive search is running.
    fn loading_spinner(&self, now: Instant) -> Option<Div> {
        if !(self.loading_indicator || self.search_busy) {
            return None;
        }
        let look = &self.look;
        let angle = if look.reduced_motion() {
            0.0
        } else {
            let secs = self
                .loading_since
                .map_or(0.0, |since| now.saturating_duration_since(since).as_secs_f32());
            std::f32::consts::TAU * (secs / 0.85).fract()
        };
        Some(
            div()
                .flex_none()
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    icon(Icon::Progress, px(15.), secondary(look))
                        .with_transformation(Transformation::rotate(radians(angle))),
                ),
        )
    }

    /// Full-width desktop glass toolbar spanning the whole window top, aligned
    /// with the `CONTENT_EDGE` outer grid.
    pub(super) fn desktop_top_bar(&self, now: Instant, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let can_back = !self.history_back.is_empty();
        let can_forward = !self.history_forward.is_empty();
        let can_up = self
            .location
            .folder()
            .and_then(|f| f.parent())
            .is_some();

        let center: Div = if self.searching {
            self.search_box(true, now, cx)
        } else if self.editing_path {
            self.path_box(cx)
        } else {
            self.desktop_breadcrumbs(now, cx)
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
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(4.))
                    .opacity(
                        self.top_fade
                            .map_or(1.0, |tween| decelerate(tween.progress(now))),
                    )
                    .child(center),
            );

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
                if self.inspector_reveal.is_shown() {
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
    fn desktop_breadcrumbs(&self, now: Instant, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        let foreground = look.palette.foreground;
        let hover = color(foreground, HOVER_FILL);
        let pressed = color(foreground, PRESSED_FILL);
        let spinner = self.loading_spinner(now);

        if !matches!(self.location, Location::Folder(_)) {
            return div().w_full().child(
                div()
                    .id("special-location-bar")
                    .h(px(40.))
                    .w_full()
                    .pl(px(12.))
                    .pr(px(6.))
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
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(14.))
                            .child(self.location.title(&self.home)),
                    )
                    .children(spinner),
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
            let drop_target = DropTarget::Folder(path.clone());
            let drop_hot = !current && self.is_drop_hover(&drop_target);
            let drop_targets = self.drop_targets.clone();
            row = row.child(
                div()
                    .id(("crumb", ix))
                    .relative()
                    .flex_none()
                    .h(px(32.))
                    .px(px(10.))
                    .rounded(control_radius(look))
                    .flex()
                    .items_center()
                    .text_size(px(14.))
                    .font_weight(if current || drop_hot {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(solid(if drop_hot {
                        look.accent_text
                    } else if current {
                        foreground
                    } else {
                        look.palette.secondary
                    }))
                    .when(drop_hot, |c| {
                        c.bg(color(look.accent, 0.26))
                            .border(px(1.))
                            .border_color(solid(look.accent))
                    })
                    .cursor_pointer()
                    .when(!drop_hot, |c| c.hover(move |s| s.bg(hover)))
                    .active(move |s| s.bg(pressed))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.navigate(Location::Folder(target.clone()), cx);
                    }))
                    .when(!current, |c| {
                        c.child(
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
            .pr(px(6.))
            .rounded(control_radius(look))
            .bg(control_fill(look))
            .flex()
            .items_center()
            .overflow_hidden()
            .child(row)
            .child(empty_spacer)
            .children(spinner)
    }

    fn path_box(&self, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        press_anywhere(div(), &self.path_input)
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
            .child(
                button(
                    look,
                    "cancel-path",
                    Face::Icon(Icon::Close),
                    Fill::Clear,
                    true,
                    true,
                    cx,
                    |this, window, cx| this.cancel_edit_path(window, cx),
                )
                // A press on it is not one on the field around it.
                .block_mouse_except_scroll(),
            )
    }

    fn search_box(&self, compact: bool, now: Instant, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        let height = if compact { 40.0 } else { TOUCH };
        press_anywhere(div(), &self.search_input)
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
            .children(self.loading_spinner(now))
            .child(
                button(
                    look,
                    "close-search",
                    Face::Icon(Icon::Close),
                    Fill::Clear,
                    compact,
                    true,
                    cx,
                    |this, window, cx| this.stop_search(window, cx),
                )
                // A press on it is not one on the field around it.
                .block_mouse_except_scroll(),
            )
    }

    /// Mobile top floating glass group under the status bar.
    pub(super) fn mobile_top_group(&self, now: Instant, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let mut inner = div()
            .size_full()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(4.));

        if self.searching {
            inner = inner.child(div().flex_1().min_w_0().child(self.search_box(false, now, cx)));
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
            let title = self.mobile_tab_title(self.mobile_tab);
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
            let title_slot = if let Some(moving) = &self.moving {
                let t = moving.done(now);
                let side = if moving.to > moving.from { 1.0 } else { -1.0 };
                div()
                    .id("mobile-title-slide")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h(px(28.))
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .left(px(-side * 14.0 * t))
                            .opacity(1.0 - t)
                            .flex()
                            .items_center()
                            .truncate()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(moving.leaving_title.clone()),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .left(px(side * 14.0 * (1.0 - t)))
                            .opacity(t)
                            .flex()
                            .items_center()
                            .truncate()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
            } else {
                div()
                    .id("mobile-title")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(
                        self.mobile_tab == MobileTab::Files && self.location.folder().is_some(),
                        |t| {
                            t.cursor_pointer().on_click(cx.listener(|this, _, window, cx| {
                                this.open_go_to_path(window, cx);
                            }))
                        },
                    )
                    .child(title)
            };
            inner = inner.child(title_slot);
            if self.mobile_tab == MobileTab::Files && self.location.folder().is_some() {
                inner = inner.children(self.loading_spinner(now)).child(button(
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

        let top_op = self
            .top_fade
            .map_or(1.0, |tween| decelerate(tween.progress(now)));
        let launch_op = self.launch.group(now);
        div()
            .absolute()
            .top(px(self.status_top + INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .opacity(launch_op)
            .child(glass_group(&look).size_full().child(inner.opacity(top_op)))
    }

    /// Floating action strip when there are items on the clipboard, or in
    /// mobile multi-select mode, or when Trash has items (Empty Trash).
    pub(super) fn action_banner(&self, now: Instant, cx: &mut Context<Self>) -> Option<Div> {
        let look = self.look.clone();

        // 1. Mobile multi-select action bar (slides up as the tab bar drops away).
        if !self.wide && self.selection_reveal.visible(now) {
            let p = self.selection_reveal.progress(now);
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
                    .bottom(px(GESTURE_INSET + INSET - 44.0 * (1.0 - p)))
                    .opacity(p)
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
                50.0 + self.gesture_zone
            } else {
                TAB_BAR + GESTURE_INSET + INSET
            };
            let left = if self.wide {
                super::SIDEBAR_WIDTH + CONTENT_EDGE
            } else {
                CONTENT_EDGE
            };
            let (_, dy) = self.banner_enter.offset(now);
            let op = self.banner_enter.opacity(now);
            return Some(
                div()
                    .absolute()
                    .left(px(left))
                    .right(px(CONTENT_EDGE))
                    .bottom(px(bottom - dy))
                    .opacity(op)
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
                50.0 + self.gesture_zone
            } else {
                TAB_BAR + GESTURE_INSET + INSET
            };
            let left = if self.wide {
                super::SIDEBAR_WIDTH + CONTENT_EDGE
            } else {
                CONTENT_EDGE
            };
            let (_, dy) = self.banner_enter.offset(now);
            let op = self.banner_enter.opacity(now);
            return Some(
                div()
                    .absolute()
                    .left(px(left))
                    .right(px(CONTENT_EDGE))
                    .bottom(px(bottom - dy))
                    .opacity(op)
                    .child(bar),
            );
        }

        None
    }

    /// Mobile anchored bottom tab bar with spring-driven sliding accent pill.
    pub(super) fn mobile_tab_bar(
        &self,
        width: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if self.wide || !self.tab_bar_reveal.visible(now) {
            return None;
        }
        let bar_p = self.tab_bar_reveal.progress(now);
        let drop = (TAB_BAR + GESTURE_INSET + 12.0) * (1.0 - bar_p);
        let look = self.look.clone();
        let palette = &look.palette;
        let pill = self.tab_indicator.value();
        let cell = width / MOBILE_TABS.len() as f32;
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
        for (index, (tab, glyph, label)) in MOBILE_TABS.into_iter().enumerate() {
            let selected = self.mobile_tab == tab;
            let under = (1.0 - (pill - index as f32).abs()).clamp(0.0, 1.0);
            let glyph_ink = lerp_rgb(palette.secondary, look.on_accent, under);
            let label_ink = lerp_rgb(palette.secondary, palette.foreground, under);
            let icon_pill = div()
                .w(px(PILL_WIDTH))
                .h(px(PILL_HEIGHT))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .child(icon(glyph, px(TAB_ICON_SIZE), solid(glyph_ink)));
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
                .bottom(px(-drop))
                .opacity(bar_p * self.launch.group(now))
                .occlude()
                .backdrop_blur(px(floating::BACKDROP_BLUR))
                .bg(bar_fill(&look))
                .border_t(px(floating::EDGE_WIDTH))
                .border_color(color(palette.foreground, palette.edge_alpha))
                .pb(px(TAB_GESTURE_PAD))
                .child(tabs),
        )
    }

    /// Refined desktop footer aligned flush with the content island's exact
    /// left and right edges (`CONTENT_EDGE`): item/selection pill and grouped
    /// quick actions on the left, storage usage bar + free space pill on the
    /// right.
    pub(super) fn desktop_status_bar(&self, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        let has_sel = !self.selected.is_empty();
        let single_sel = self.selected.len() == 1;
        let in_trash = self.location == Location::Trash;
        let sep = color(look.palette.separator, look.palette.separator_alpha);

        // Left info pill (item count or accent-tinted selection summary).
        let mut info_pill = chip(look)
            .h(px(30.))
            .px(px(12.))
            .py_0()
            .gap(px(7.))
            .text_size(px(12.5))
            .when(has_sel, |p| {
                p.bg(color(look.accent, 0.20))
                    .border_color(color(look.accent, 0.45))
            })
            .child(icon(
                if has_sel {
                    Icon::Delivered
                } else {
                    match self.location {
                        Location::Recent => Icon::Recent,
                        Location::Trash => Icon::Delete,
                        Location::Folder(_) => Icon::Folder,
                    }
                },
                px(14.),
                if has_sel {
                    solid(look.accent_text)
                } else {
                    secondary(look)
                },
            ))
            .child(
                div()
                    .font_weight(if has_sel {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(solid(if has_sel {
                        look.accent_text
                    } else {
                        look.palette.foreground
                    }))
                    .child(self.status_primary.clone()),
            );
        if !self.status_secondary.is_empty() {
            info_pill = info_pill
                .child(div().text_color(secondary(look)).child("·"))
                .child(
                    div()
                        .text_color(secondary(look))
                        .child(self.status_secondary.clone()),
                );
        }

        // Grouped selection actions pill (only shown when items are selected).
        let actions_pill = has_sel.then(|| {
            let mut group = chip(look)
                .h(px(30.))
                .px(px(3.))
                .py_0()
                .gap(px(2.));
            let divider = || div().w(px(1.)).h(px(14.)).bg(sep);
            if in_trash {
                group = group
                    .child(self.status_action(
                        "st-restore",
                        Icon::Retry,
                        tr("Restore"),
                        false,
                        cx,
                        |this, _, cx| this.restore_selected(cx),
                    ))
                    .child(divider())
                    .child(self.status_action(
                        "st-del",
                        Icon::Delete,
                        tr("Delete"),
                        true,
                        cx,
                        |this, _, cx| this.confirm_delete_selected(cx),
                    ));
            } else {
                group = group
                    .child(self.status_action(
                        "st-copy",
                        Icon::Copy,
                        tr("Copy"),
                        false,
                        cx,
                        |this, _, cx| this.copy_selected(cx),
                    ))
                    .child(divider())
                    .child(self.status_action(
                        "st-cut",
                        Icon::Cut,
                        tr("Cut"),
                        false,
                        cx,
                        |this, _, cx| this.cut_selected(cx),
                    ));
                if single_sel {
                    group = group.child(divider()).child(self.status_action(
                        "st-rename",
                        Icon::New,
                        tr("Rename"),
                        false,
                        cx,
                        |this, window, cx| {
                            if let Some(entry) = this.first_selected_entry() {
                                this.open_rename(entry, window, cx);
                            }
                        },
                    ));
                }
                group = group.child(divider()).child(self.status_action(
                    "st-trash",
                    Icon::Delete,
                    tr("Trash"),
                    true,
                    cx,
                    |this, _, cx| this.trash_selected(cx),
                ));
            }
            group
        });

        // Right storage pill with inline mini capacity gauge + free space.
        let volume_pill = self.volume.as_ref().map(|vol| {
            let bar_fill = if vol.used_ratio > 0.9 {
                solid(look.palette.error)
            } else {
                solid(look.accent)
            };
            chip(look)
                .h(px(30.))
                .px(px(12.))
                .py_0()
                .gap(px(8.))
                .text_size(px(12.5))
                .child(icon(Icon::Storage, px(14.), secondary(look)))
                .child(
                    div()
                        .w(px(40.))
                        .h(px(4.))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(control_fill(look))
                        .child(
                            div()
                                .h_full()
                                .w(relative(vol.used_ratio.clamp(0.04, 1.0)))
                                .rounded_full()
                                .bg(bar_fill),
                        ),
                )
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(vol.free_label.clone()),
                )
        });

        div()
            .flex_none()
            .h(px(46.))
            .px(px(CONTENT_EDGE))
            .pt(px(6.))
            .pb(px(10.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .overflow_hidden()
                    .child(info_pill)
                    .children(actions_pill),
            )
            .children(volume_pill)
    }

    fn status_action(
        &self,
        id: &'static str,
        glyph: Icon,
        label: &'static str,
        danger: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<Div> {
        let look = &self.look;
        let ink = if danger {
            look.palette.error
        } else {
            look.palette.foreground
        };
        let hover = color(
            if danger {
                look.palette.error
            } else {
                look.palette.foreground
            },
            0.12,
        );
        let pressed = color(
            if danger {
                look.palette.error
            } else {
                look.palette.foreground
            },
            PRESSED_FILL,
        );
        div()
            .id(id)
            .flex_none()
            .h(px(24.))
            .px(px(9.))
            .rounded_full()
            .flex()
            .items_center()
            .gap(px(5.))
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(solid(ink))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(pressed))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                action(this, window, cx);
            }))
            .child(icon(glyph, px(13.), solid(ink)))
            .child(label)
    }
}
