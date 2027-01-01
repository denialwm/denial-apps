//! Modal sheets, context action menus, text-entry dialogs, confirmations, and
//! the dedicated `Transfer` progress entity. Everything floating over the file
//! list rides on `modal_layer` + `modal_sheet` / `modal_island`, and `Transfer`
//! is its own entity so progress ticks never redraw the file list underneath.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use denial_look::mobile::{GESTURE_INSET, TOUCH, bottom_inset};
use denial_look::words::{fill, tr};
use denial_look::{
    HOVER_FILL, INSET, Look, PRESSED_FILL, Spring, Tween, decelerate, motion, springs,
};
use denial_look_gpui::input::press_anywhere;
use denial_look_gpui::{
    Icon, color, control_fill, control_radius, icon, modal_island, modal_layer, modal_sheet, solid,
};
use gpui::{
    AnyElement, ClipboardItem, Context, Div, EventEmitter, FontWeight, MouseButton, Pixels, Point,
    SharedString, Stateful, Task, Window, div, prelude::*, px, relative,
};

use super::parts::{Face, Fill, ICON, button, secondary};
use super::{FileClipboard, Files};
use crate::extract::is_archive;
use crate::model::{Entry, Location, SortField, ViewMode, format_size};
use crate::ops::{TransferKind, TransferOutcome, TransferProgress};

/// Cursor-anchored desktop right-click menu.
#[derive(Clone)]
pub struct ContextMenu {
    pub position: Point<Pixels>,
    pub target: ContextTarget,
}

#[derive(Clone)]
pub enum ContextTarget {
    Item(Box<Entry>),
    EmptySpace,
}

/// Every sheet or dialog Files can open over its screens.
#[derive(Clone)]
pub enum Sheet {
    /// Context / long-press actions for one entry.
    Actions(Entry),
    /// Folder & view actions menu.
    MoreMenu,
    /// Sort field & direction picker.
    SortMenu,
    NewFolder,
    NewFile,
    Rename(Entry),
    GoToPath,
    ConfirmDelete(Vec<PathBuf>),
    ConfirmEmptyTrash,
}

impl Sheet {
    pub fn has_input(&self) -> bool {
        matches!(
            self,
            Sheet::NewFolder | Sheet::NewFile | Sheet::Rename(_) | Sheet::GoToPath
        )
    }
}

impl Files {
    /// Cursor-anchored desktop right-click context menu: tailored differently
    /// for files, folders, multi-selections, Trash items, and empty space.
    pub(super) fn context_menu_overlay(
        &self,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let menu = self.context_menu.shown()?.clone();
        let p = self.context_menu.progress(now);
        let live = self.context_menu.is_open();
        let look = self.look.clone();
        let sep = color(look.palette.separator, look.palette.separator_alpha);
        let divider = || {
            div()
                .my(px(4.))
                .mx(px(8.))
                .h(px(1.))
                .bg(sep)
                .into_any_element()
        };

        let mut items: Vec<AnyElement> = Vec::new();
        let mut row_count = 0usize;

        match &menu.target {
            ContextTarget::Item(entry) => {
                let entry = entry.as_ref();
                let in_trash = self.location == Location::Trash;
                let multi = self.selected.len() > 1 && self.selected.contains(&entry.path);
                let targets: Vec<PathBuf> = if multi {
                    self.selected_paths()
                } else {
                    vec![entry.path.clone()]
                };

                if multi {
                    items.push(
                        div()
                            .px(px(12.))
                            .py(px(6.))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(secondary(&look))
                            .child(fill(
                                "{count} items selected",
                                &[("count", &targets.len().to_string())],
                            ))
                            .into_any_element(),
                    );
                    row_count += 1;
                }

                if in_trash {
                    let restore_targets = targets.clone();
                    items.push(
                        self.ctx_row("ctx-restore", Icon::Retry, tr("Restore"), false, cx, move |this, _, cx| {
                            this.close_context_menu(cx);
                            this.start_transfer(TransferKind::Restore, restore_targets.clone(), None, cx);
                        })
                        .into_any_element(),
                    );
                    row_count += 1;
                    if !multi {
                        let info_entry = entry.clone();
                        items.push(
                            self.ctx_row("ctx-props", Icon::Info, tr("Properties"), false, cx, move |this, _, cx| {
                                this.close_context_menu(cx);
                                this.inspect_entry(info_entry.clone(), cx);
                            })
                            .into_any_element(),
                        );
                        row_count += 1;
                    }
                    items.push(divider());
                    let del_targets = targets;
                    items.push(
                        self.ctx_row(
                            "ctx-del-perm",
                            Icon::Delete,
                            tr("Delete permanently"),
                            true,
                            cx,
                            move |this, _, cx| {
                                this.close_context_menu(cx);
                                this.open_sheet(Sheet::ConfirmDelete(del_targets.clone()), cx);
                            },
                        )
                        .into_any_element(),
                    );
                    row_count += 1;
                } else {
                    if !multi {
                        let open_entry = entry.clone();
                        items.push(
                            self.ctx_row(
                                "ctx-open",
                                if entry.is_dir {
                                    Icon::Folder
                                } else {
                                    Icon::ExternalLink
                                },
                                tr("Open"),
                                false,
                                cx,
                                move |this, window, cx| {
                                    this.close_context_menu(cx);
                                    this.open_entry(open_entry.clone(), window, cx);
                                },
                            )
                            .into_any_element(),
                        );
                        row_count += 1;

                        let info_entry = entry.clone();
                        items.push(
                            self.ctx_row(
                                "ctx-preview",
                                Icon::Info,
                                if entry.is_dir {
                                    tr("Properties")
                                } else {
                                    tr("Preview")
                                },
                                false,
                                cx,
                                move |this, _, cx| {
                                    this.close_context_menu(cx);
                                    this.inspect_entry(info_entry.clone(), cx);
                                },
                            )
                            .into_any_element(),
                        );
                        row_count += 1;
                    }
                    let extracts = !entry.is_dir && targets.iter().all(|path| is_archive(path));
                    if extracts {
                        let archives = targets.clone();
                        items.push(
                            self.ctx_row(
                                "ctx-extract",
                                Icon::Unarchive,
                                tr("Extract here"),
                                false,
                                cx,
                                move |this, _, cx| {
                                    this.close_context_menu(cx);
                                    this.start_transfer(
                                        TransferKind::Extract,
                                        archives.clone(),
                                        None,
                                        cx,
                                    );
                                },
                            )
                            .into_any_element(),
                        );
                        row_count += 1;
                    }
                    if !multi || extracts {
                        items.push(divider());
                    }

                    let copy_targets = targets.clone();
                    items.push(
                        self.ctx_row("ctx-copy", Icon::Copy, tr("Copy"), false, cx, move |this, _, cx| {
                            this.close_context_menu(cx);
                            this.set_clipboard(FileClipboard::Copy(copy_targets.clone()), cx);
                        })
                        .into_any_element(),
                    );
                    let cut_targets = targets.clone();
                    items.push(
                        self.ctx_row("ctx-cut", Icon::Cut, tr("Cut"), false, cx, move |this, _, cx| {
                            this.close_context_menu(cx);
                            this.set_clipboard(FileClipboard::Cut(cut_targets.clone()), cx);
                        })
                        .into_any_element(),
                    );
                    row_count += 2;

                    if !multi {
                        let rename_entry = entry.clone();
                        items.push(
                            self.ctx_row("ctx-rename", Icon::New, tr("Rename"), false, cx, move |this, window, cx| {
                                this.close_context_menu(cx);
                                this.open_rename(rename_entry.clone(), window, cx);
                            })
                            .into_any_element(),
                        );
                        row_count += 1;

                        if entry.is_dir {
                            let bookmarked = self.prefs.bookmarks.contains(&entry.path);
                            let bm_path = entry.path.clone();
                            items.push(
                                self.ctx_row(
                                    "ctx-bm",
                                    if bookmarked { Icon::Starred } else { Icon::Star },
                                    if bookmarked {
                                        tr("Remove bookmark")
                                    } else {
                                        tr("Add to bookmarks")
                                    },
                                    false,
                                    cx,
                                    move |this, _, cx| {
                                        this.close_context_menu(cx);
                                        if bookmarked {
                                            this.remove_bookmark(&bm_path, cx);
                                        } else {
                                            this.add_bookmark(bm_path.clone(), cx);
                                        }
                                    },
                                )
                                .into_any_element(),
                            );
                            let term_dir = entry.path.clone();
                            items.push(
                                self.ctx_row(
                                    "ctx-dir-term",
                                    Icon::Code,
                                    tr("Open in terminal"),
                                    false,
                                    cx,
                                    move |this, _, cx| {
                                        this.close_context_menu(cx);
                                        this.open_in_terminal(term_dir.clone(), cx);
                                    },
                                )
                                .into_any_element(),
                            );
                            row_count += 2;
                        }

                        let path_str = entry.path.display().to_string();
                        items.push(
                            self.ctx_row("ctx-copy-path", Icon::File, tr("Copy path"), false, cx, move |this, _, cx| {
                                this.close_context_menu(cx);
                                cx.write_to_clipboard(ClipboardItem::new_string(path_str.clone()));
                                this.show_notice(tr("Path copied"), false, cx);
                            })
                            .into_any_element(),
                        );
                        row_count += 1;
                    }

                    items.push(divider());
                    let trash_targets = targets.clone();
                    items.push(
                        self.ctx_row(
                            "ctx-trash",
                            Icon::Delete,
                            tr("Move to Trash"),
                            false,
                            cx,
                            move |this, _, cx| {
                                this.close_context_menu(cx);
                                this.start_transfer(TransferKind::Trash, trash_targets.clone(), None, cx);
                            },
                        )
                        .into_any_element(),
                    );
                    let del_targets = targets;
                    items.push(
                        self.ctx_row(
                            "ctx-del-perm",
                            Icon::Delete,
                            tr("Delete permanently"),
                            true,
                            cx,
                            move |this, _, cx| {
                                this.close_context_menu(cx);
                                this.open_sheet(Sheet::ConfirmDelete(del_targets.clone()), cx);
                            },
                        )
                        .into_any_element(),
                    );
                    row_count += 2;
                }
            }
            ContextTarget::EmptySpace => match &self.location {
                Location::Folder(folder) => {
                    let term_folder = folder.clone();
                    items.push(
                        self.ctx_row("ctx-new-folder", Icon::FolderPlus, tr("New folder"), false, cx, |this, window, cx| {
                            this.close_context_menu(cx);
                            this.open_new_folder(window, cx);
                        })
                        .into_any_element(),
                    );
                    items.push(
                        self.ctx_row("ctx-new-file", Icon::File, tr("New file"), false, cx, |this, window, cx| {
                            this.close_context_menu(cx);
                            this.open_new_file(window, cx);
                        })
                        .into_any_element(),
                    );
                    row_count += 2;

                    if let Some(clip) = &self.clipboard {
                        let paste_label = match clip {
                            FileClipboard::Copy(_) => tr("Paste"),
                            FileClipboard::Cut(_) => tr("Move here"),
                        };
                        items.push(
                            self.ctx_row("ctx-paste", Icon::Paste, paste_label, false, cx, |this, _, cx| {
                                this.close_context_menu(cx);
                                this.paste_clipboard(cx);
                            })
                            .into_any_element(),
                        );
                        row_count += 1;
                    }

                    items.push(divider());
                    if !self.active_shown().is_empty() {
                        items.push(
                            self.ctx_row("ctx-sel-all", Icon::Delivered, tr("Select all"), false, cx, |this, _, cx| {
                                this.close_context_menu(cx);
                                this.select_all(cx);
                            })
                            .into_any_element(),
                        );
                        row_count += 1;
                    }
                    items.push(
                        self.ctx_row("ctx-sort", Icon::Sort, tr("Sort by"), false, cx, |this, _, cx| {
                            this.close_context_menu(cx);
                            this.open_sheet(Sheet::SortMenu, cx);
                        })
                        .into_any_element(),
                    );
                    items.push(
                        self.ctx_row(
                            "ctx-view",
                            match self.prefs.view_mode {
                                ViewMode::List => Icon::Photos,
                                ViewMode::Grid => Icon::List,
                            },
                            match self.prefs.view_mode {
                                ViewMode::List => tr("Grid view"),
                                ViewMode::Grid => tr("List view"),
                            },
                            false,
                            cx,
                            |this, _, cx| {
                                this.close_context_menu(cx);
                                this.toggle_view_mode(cx);
                            },
                        )
                        .into_any_element(),
                    );
                    items.push(
                        self.ctx_row(
                            "ctx-hidden",
                            if self.prefs.show_hidden {
                                Icon::EyeOff
                            } else {
                                Icon::Eye
                            },
                            if self.prefs.show_hidden {
                                tr("Hide hidden files")
                            } else {
                                tr("Show hidden files")
                            },
                            false,
                            cx,
                            |this, _, cx| {
                                this.close_context_menu(cx);
                                this.toggle_hidden(cx);
                            },
                        )
                        .into_any_element(),
                    );
                    row_count += 3;

                    items.push(divider());
                    items.push(
                        self.ctx_row("ctx-term", Icon::Code, tr("Open in terminal"), false, cx, move |this, _, cx| {
                            this.close_context_menu(cx);
                            this.open_in_terminal(term_folder.clone(), cx);
                        })
                        .into_any_element(),
                    );
                    items.push(
                        self.ctx_row("ctx-refresh", Icon::Retry, tr("Refresh"), false, cx, |this, _, cx| {
                            this.close_context_menu(cx);
                            this.reload(cx);
                        })
                        .into_any_element(),
                    );
                    row_count += 2;
                }
                Location::Trash => {
                    if !self.entries.is_empty() {
                        items.push(
                            self.ctx_row("ctx-empty-trash", Icon::Delete, tr("Empty Trash"), true, cx, |this, _, cx| {
                                this.close_context_menu(cx);
                                this.open_sheet(Sheet::ConfirmEmptyTrash, cx);
                            })
                            .into_any_element(),
                        );
                        items.push(
                            self.ctx_row("ctx-sel-all", Icon::Delivered, tr("Select all"), false, cx, |this, _, cx| {
                                this.close_context_menu(cx);
                                this.select_all(cx);
                            })
                            .into_any_element(),
                        );
                        row_count += 2;
                    }
                    items.push(
                        self.ctx_row("ctx-refresh", Icon::Retry, tr("Refresh"), false, cx, |this, _, cx| {
                            this.close_context_menu(cx);
                            this.reload(cx);
                        })
                        .into_any_element(),
                    );
                    row_count += 1;
                }
                Location::Recent => {
                    items.push(
                        self.ctx_row(
                            "ctx-view",
                            match self.prefs.view_mode {
                                ViewMode::List => Icon::Photos,
                                ViewMode::Grid => Icon::List,
                            },
                            match self.prefs.view_mode {
                                ViewMode::List => tr("Grid view"),
                                ViewMode::Grid => tr("List view"),
                            },
                            false,
                            cx,
                            |this, _, cx| {
                                this.close_context_menu(cx);
                                this.toggle_view_mode(cx);
                            },
                        )
                        .into_any_element(),
                    );
                    items.push(
                        self.ctx_row("ctx-refresh", Icon::Retry, tr("Refresh"), false, cx, |this, _, cx| {
                            this.close_context_menu(cx);
                            this.reload(cx);
                        })
                        .into_any_element(),
                    );
                    row_count += 2;
                }
            },
        }

        const MENU_W: f32 = 224.0;
        let top = self.status_top + 8.0;
        let bottom = self.viewport_height - self.gesture_zone - 8.0;
        let est_h = (row_count as f32 * 34.0 + 36.0).min(bottom - top);
        let x = f32::from(menu.position.x)
            .min((self.viewport_width - MENU_W - 8.0).max(8.0))
            .max(8.0);
        let y = f32::from(menu.position.y).min(bottom - est_h).max(top);

        let card = modal_island(&look)
            .id("context-menu-card")
            .absolute()
            .left(px(x))
            .top(px(y - 6.0 * (1.0 - p)))
            .opacity(p)
            .w(px(MENU_W))
            .p(px(5.))
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .children(items);

        Some(
            modal_layer(0.0)
                .when(live, |layer| {
                    layer
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.close_context_menu(cx)),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, _, cx| this.close_context_menu(cx)),
                        )
                })
                .child(card),
        )
    }

    fn ctx_row(
        &self,
        id: &'static str,
        glyph: Icon,
        label: &'static str,
        danger: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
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
            if danger { 0.12 } else { HOVER_FILL },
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
            .h(px(34.))
            .px(px(10.))
            .rounded(px((look.group_radius() - 6.0).max(6.0)))
            .flex()
            .items_center()
            .gap(px(10.))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(pressed))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                action(this, window, cx);
            }))
            .child(icon(glyph, px(16.), solid(ink)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(solid(ink))
                    .child(label),
            )
    }

    /// Renders the active modal sheet (if any) on `modal_layer`, positioned as
    /// a bottom sheet on phones (riding on the keyboard when typing) and as a
    /// centered `modal_island` (or bottom confirmation sheet) on wide desktop.
    pub(super) fn modal_sheet_overlay(
        &self,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let sheet = self.sheet.shown()?.clone();
        let look = self.look.clone();
        let progress = self.sheet.progress(now);
        let live = self.sheet.is_open();
        let shade = motion::DIM_ALPHA * progress;
        let kb = self.keyboard.height(now);
        let bottom_pad = if self.wide {
            16.0
        } else if sheet.has_input() {
            bottom_inset(kb) + 8.0
        } else {
            GESTURE_INSET + 10.0
        };

        let content = match &sheet {
            Sheet::Actions(entry) => self.actions_sheet_body(entry.clone(), now, cx),
            Sheet::MoreMenu => self.more_menu_body(cx),
            Sheet::SortMenu => self.sort_menu_body(cx),
            Sheet::NewFolder => self.input_sheet_body(
                tr("New folder"),
                tr("Create"),
                None,
                cx,
            ),
            Sheet::NewFile => self.input_sheet_body(
                tr("New file"),
                tr("Create"),
                None,
                cx,
            ),
            Sheet::Rename(entry) => self.input_sheet_body(
                tr("Rename"),
                tr("Rename"),
                Some(entry.name.clone()),
                cx,
            ),
            Sheet::GoToPath => self.input_sheet_body(
                tr("Go to folder"),
                tr("Open"),
                None,
                cx,
            ),
            Sheet::ConfirmDelete(paths) => self.confirm_delete_body(paths.clone(), cx),
            Sheet::ConfirmEmptyTrash => self.confirm_empty_trash_body(cx),
        };

        let is_confirm = matches!(sheet, Sheet::ConfirmDelete(_) | Sheet::ConfirmEmptyTrash);
        let dim_click = div()
            .id("sheet-dim")
            .absolute()
            .inset_0()
            .when(live, |d| {
                d.on_click(cx.listener(|this, _, window, cx| this.close_sheet(window, cx)))
            });

        if self.wide && !is_confirm {
            let card = modal_island(&look)
                .id("sheet-card")
                .w(px(420.))
                .max_w(relative(0.92))
                .max_h(px((self.viewport_height * 0.82).max(260.0)))
                .overflow_hidden()
                .relative()
                .top(px(14.0 * (1.0 - progress)))
                .opacity(progress)
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(content);
            Some(
                modal_layer(shade)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(dim_click)
                    .child(card),
            )
        } else {
            let mut card = modal_sheet(&look)
                .id("sheet-card")
                .w_full()
                .when(self.wide, |c| c.max_w(px(520.)).mx_auto())
                .max_h(px((self.viewport_height * 0.86).max(260.0)))
                .overflow_hidden()
                .relative()
                .top(px(motion::BOTTOM_TRAVEL * (1.0 - progress)))
                .opacity(progress)
                .pb(px(bottom_pad))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(content);
            if self.wide {
                card = card
                    .rounded(px(look.group_radius()))
                    .mb(px(16. + self.gesture_zone));
            }
            Some(
                modal_layer(shade)
                    .flex()
                    .flex_col()
                    .justify_end()
                    .child(dim_click)
                    .child(card),
            )
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sheet_row(
        &self,
        id: impl Into<gpui::ElementId>,
        glyph: Icon,
        label: impl Into<SharedString>,
        danger: bool,
        trailing: Option<SharedString>,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let look = &self.look;
        let ink = if danger {
            look.palette.error
        } else {
            look.palette.foreground
        };
        let hover = color(look.palette.foreground, HOVER_FILL);
        let pressed = color(look.palette.foreground, PRESSED_FILL);
        div()
            .id(id)
            .h(px(if self.wide { 44.0 } else { TOUCH }))
            .px(px(14.))
            .rounded(control_radius(look))
            .flex()
            .items_center()
            .gap(px(12.))
            .cursor_pointer()
            .when(self.wide, |r| r.hover(move |s| s.bg(hover)))
            .active(move |s| s.bg(pressed))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                action(this, window, cx);
            }))
            .child(icon(glyph, px(ICON), solid(ink)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(15.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(solid(ink))
                    .child(label.into()),
            )
            .children(trailing.map(|t| {
                div()
                    .flex_none()
                    .text_size(px(13.))
                    .text_color(secondary(look))
                    .child(t)
            }))
    }

    fn actions_sheet_body(&self, entry: Entry, now: Instant, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        let in_trash = self.location == Location::Trash;
        let multi = self.selected.len() > 1 && self.selected.contains(&entry.path);
        let targets: Vec<PathBuf> = if multi {
            self.selected_paths()
        } else {
            vec![entry.path.clone()]
        };
        let heading: SharedString = if multi {
            fill(
                "{count} items selected",
                &[("count", &targets.len().to_string())],
            )
            .into()
        } else {
            entry.name.clone()
        };

        let mut rows: Vec<Stateful<Div>> = Vec::new();
        if in_trash {
            let restore_targets = targets.clone();
            rows.push(self.sheet_row(
                "act-restore",
                Icon::Retry,
                tr("Restore"),
                false,
                None,
                cx,
                move |this, window, cx| {
                    this.close_sheet(window, cx);
                    this.start_transfer(TransferKind::Restore, restore_targets.clone(), None, cx);
                },
            ));
            if !multi {
                let info_entry = entry.clone();
                rows.push(self.sheet_row(
                    "act-info",
                    Icon::Info,
                    tr("Properties"),
                    false,
                    None,
                    cx,
                    move |this, window, cx| {
                        this.close_sheet(window, cx);
                        this.inspect_entry(info_entry.clone(), cx);
                    },
                ));
            }
            let del_targets = targets.clone();
            rows.push(self.sheet_row(
                "act-del-perm",
                Icon::Delete,
                tr("Delete permanently"),
                true,
                None,
                cx,
                move |this, _, cx| {
                    this.open_sheet(Sheet::ConfirmDelete(del_targets.clone()), cx);
                },
            ));
        } else {
            if !multi {
                let open_entry = entry.clone();
                rows.push(self.sheet_row(
                    "act-open",
                    if entry.is_dir {
                        Icon::Folder
                    } else {
                        Icon::ExternalLink
                    },
                    tr("Open"),
                    false,
                    None,
                    cx,
                    move |this, window, cx| {
                        this.close_sheet(window, cx);
                        this.open_entry(open_entry.clone(), window, cx);
                    },
                ));
                let info_entry = entry.clone();
                rows.push(self.sheet_row(
                    "act-preview",
                    Icon::Info,
                    tr("Preview and properties"),
                    false,
                    None,
                    cx,
                    move |this, window, cx| {
                        this.close_sheet(window, cx);
                        this.inspect_entry(info_entry.clone(), cx);
                    },
                ));
            }

            if !entry.is_dir && targets.iter().all(|path| is_archive(path)) {
                let archives = targets.clone();
                rows.push(self.sheet_row(
                    "act-extract",
                    Icon::Unarchive,
                    tr("Extract here"),
                    false,
                    None,
                    cx,
                    move |this, window, cx| {
                        this.close_sheet(window, cx);
                        this.start_transfer(TransferKind::Extract, archives.clone(), None, cx);
                    },
                ));
            }

            if !self.selection_mode {
                let sel_path = entry.path.clone();
                rows.push(self.sheet_row(
                    "act-select",
                    Icon::Delivered,
                    tr("Select items"),
                    false,
                    None,
                    cx,
                    move |this, window, cx| {
                        this.close_sheet(window, cx);
                        this.enter_selection_mode(Some(sel_path.clone()), cx);
                    },
                ));
            }

            let copy_targets = targets.clone();
            rows.push(self.sheet_row(
                "act-copy",
                Icon::Copy,
                tr("Copy"),
                false,
                None,
                cx,
                move |this, window, cx| {
                    this.close_sheet(window, cx);
                    this.set_clipboard(super::FileClipboard::Copy(copy_targets.clone()), cx);
                },
            ));

            let cut_targets = targets.clone();
            rows.push(self.sheet_row(
                "act-cut",
                Icon::Cut,
                tr("Move"),
                false,
                None,
                cx,
                move |this, window, cx| {
                    this.close_sheet(window, cx);
                    this.set_clipboard(super::FileClipboard::Cut(cut_targets.clone()), cx);
                },
            ));

            if !multi {
                let rename_entry = entry.clone();
                rows.push(self.sheet_row(
                    "act-rename",
                    Icon::New,
                    tr("Rename"),
                    false,
                    None,
                    cx,
                    move |this, window, cx| {
                        this.open_rename(rename_entry.clone(), window, cx);
                    },
                ));

                if entry.is_dir {
                    let bookmarked = self.prefs.bookmarks.contains(&entry.path);
                    let bm_path = entry.path.clone();
                    rows.push(self.sheet_row(
                        "act-bookmark",
                        if bookmarked { Icon::Starred } else { Icon::Star },
                        if bookmarked {
                            tr("Remove bookmark")
                        } else {
                            tr("Add to bookmarks")
                        },
                        false,
                        None,
                        cx,
                        move |this, window, cx| {
                            this.close_sheet(window, cx);
                            if bookmarked {
                                this.remove_bookmark(&bm_path, cx);
                            } else {
                                this.add_bookmark(bm_path.clone(), cx);
                            }
                        },
                    ));
                }

                let path_str = entry.path.display().to_string();
                rows.push(self.sheet_row(
                    "act-copy-path",
                    Icon::File,
                    tr("Copy path"),
                    false,
                    None,
                    cx,
                    move |this, window, cx| {
                        this.close_sheet(window, cx);
                        cx.write_to_clipboard(ClipboardItem::new_string(path_str.clone()));
                        this.show_notice(tr("Path copied"), false, cx);
                    },
                ));
            }

            let trash_targets = targets.clone();
            rows.push(self.sheet_row(
                "act-trash",
                Icon::Delete,
                tr("Move to Trash"),
                false,
                None,
                cx,
                move |this, window, cx| {
                    this.close_sheet(window, cx);
                    this.start_transfer(TransferKind::Trash, trash_targets.clone(), None, cx);
                },
            ));

            let del_targets = targets;
            rows.push(self.sheet_row(
                "act-del-perm",
                Icon::Delete,
                tr("Delete permanently"),
                true,
                None,
                cx,
                move |this, _, cx| {
                    this.open_sheet(Sheet::ConfirmDelete(del_targets.clone()), cx);
                },
            ));
        }

        div()
            .flex()
            .flex_col()
            .p(px(8.))
            .child(
                div()
                    .px(px(14.))
                    .pt(px(10.))
                    .pb(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .when(!multi, |hdr| {
                        hdr.child(self.entry_tile(&entry, 34.0, 18.0, now))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(heading),
                            )
                            .when(!multi && !entry.meta_line.is_empty(), |col| {
                                col.child(
                                    div()
                                        .truncate()
                                        .text_size(px(12.))
                                        .text_color(secondary(look))
                                        .child(entry.meta_line.clone()),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .id("actions-scroll")
                    .max_h(px((self.viewport_height * 0.62).max(200.0)))
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .flex()
                    .flex_col()
                    .children(rows),
            )
    }

    fn more_menu_body(&self, cx: &mut Context<Self>) -> Div {
        let is_folder = self.location.folder().is_some();
        let current_folder = self.location.folder().map(PathBuf::from);
        let is_bookmarked = current_folder
            .as_ref()
            .is_some_and(|f| self.prefs.bookmarks.contains(f));
        let mut rows: Vec<Stateful<Div>> = Vec::new();

        if is_folder {
            rows.push(self.sheet_row(
                "m-new-folder",
                Icon::FolderPlus,
                tr("New folder"),
                false,
                None,
                cx,
                |this, window, cx| this.open_new_folder(window, cx),
            ));
            rows.push(self.sheet_row(
                "m-new-file",
                Icon::File,
                tr("New file"),
                false,
                None,
                cx,
                |this, window, cx| this.open_new_file(window, cx),
            ));
        }

        if !self.wide {
            rows.push(self.sheet_row(
                "m-view",
                match self.prefs.view_mode {
                    ViewMode::List => Icon::Photos,
                    ViewMode::Grid => Icon::List,
                },
                match self.prefs.view_mode {
                    ViewMode::List => tr("Grid view"),
                    ViewMode::Grid => tr("List view"),
                },
                false,
                None,
                cx,
                |this, window, cx| {
                    this.close_sheet(window, cx);
                    this.toggle_view_mode(cx);
                },
            ));
            rows.push(self.sheet_row(
                "m-sort",
                Icon::Sort,
                tr("Sort"),
                false,
                Some(self.prefs.sort.field.label().into()),
                cx,
                |this, _, cx| this.open_sheet(Sheet::SortMenu, cx),
            ));
            rows.push(self.sheet_row(
                "m-select",
                Icon::Delivered,
                tr("Select items"),
                false,
                None,
                cx,
                |this, window, cx| {
                    this.close_sheet(window, cx);
                    this.enter_selection_mode(None, cx);
                },
            ));
        }

        rows.push(self.sheet_row(
            "m-hidden",
            if self.prefs.show_hidden {
                Icon::EyeOff
            } else {
                Icon::Eye
            },
            if self.prefs.show_hidden {
                tr("Hide hidden files")
            } else {
                tr("Show hidden files")
            },
            false,
            None,
            cx,
            |this, window, cx| {
                this.close_sheet(window, cx);
                this.toggle_hidden(cx);
            },
        ));

        if let Some(folder) = current_folder {
            let bm_folder = folder.clone();
            rows.push(self.sheet_row(
                "m-bookmark",
                if is_bookmarked {
                    Icon::Starred
                } else {
                    Icon::Star
                },
                if is_bookmarked {
                    tr("Remove bookmark")
                } else {
                    tr("Bookmark this folder")
                },
                false,
                None,
                cx,
                move |this, window, cx| {
                    this.close_sheet(window, cx);
                    if is_bookmarked {
                        this.remove_bookmark(&bm_folder, cx);
                    } else {
                        this.add_bookmark(bm_folder.clone(), cx);
                    }
                },
            ));
            rows.push(self.sheet_row(
                "m-goto",
                Icon::Folder,
                tr("Go to folder"),
                false,
                None,
                cx,
                |this, window, cx| this.open_go_to_path(window, cx),
            ));
            if self.wide {
                let term_folder = folder.clone();
                rows.push(self.sheet_row(
                    "m-terminal",
                    Icon::Code,
                    tr("Open in terminal"),
                    false,
                    None,
                    cx,
                    move |this, window, cx| {
                        this.close_sheet(window, cx);
                        this.open_in_terminal(term_folder.clone(), cx);
                    },
                ));
            }
        }

        rows.push(self.sheet_row(
            "m-refresh",
            Icon::Retry,
            tr("Refresh"),
            false,
            None,
            cx,
            |this, window, cx| {
                this.close_sheet(window, cx);
                this.reload(cx);
            },
        ));

        div()
            .flex()
            .flex_col()
            .p(px(8.))
            .child(
                div()
                    .px(px(14.))
                    .pt(px(10.))
                    .pb(px(6.))
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Options")),
            )
            .child(
                div()
                    .id("more-scroll")
                    .max_h(px((self.viewport_height * 0.65).max(200.0)))
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .flex()
                    .flex_col()
                    .children(rows),
            )
    }

    fn sort_menu_body(&self, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        let sort = self.prefs.sort;
        let mut rows: Vec<Stateful<Div>> = Vec::new();

        for field in SortField::ALL {
            let active = sort.field == field;
            let suffix = active.then(|| {
                if sort.ascending {
                    tr("Ascending").into()
                } else {
                    tr("Descending").into()
                }
            });
            rows.push(self.sheet_row(
                ("sort-field", field as usize),
                if active { Icon::Delivered } else { Icon::Sort },
                field.label(),
                false,
                suffix,
                cx,
                move |this, _, cx| this.pick_sort(field, cx),
            ));
        }

        rows.push(self.sheet_row(
            "sort-order",
            Icon::Flip,
            if sort.ascending {
                tr("Order: ascending")
            } else {
                tr("Order: descending")
            },
            false,
            None,
            cx,
            |this, _, cx| this.toggle_sort_order(cx),
        ));

        rows.push(self.sheet_row(
            "sort-folders-first",
            Icon::Folder,
            tr("Folders first"),
            false,
            Some(if sort.folders_first {
                tr("On").into()
            } else {
                tr("Off").into()
            }),
            cx,
            |this, _, cx| this.toggle_folders_first(cx),
        ));

        div()
            .flex()
            .flex_col()
            .p(px(8.))
            .child(
                div()
                    .px(px(14.))
                    .pt(px(10.))
                    .pb(px(6.))
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(solid(look.palette.foreground))
                    .child(tr("Sort by")),
            )
            .children(rows)
    }

    fn input_sheet_body(
        &self,
        title: &'static str,
        confirm_label: &'static str,
        subtitle: Option<SharedString>,
        cx: &mut Context<Self>,
    ) -> Div {
        let look = &self.look;
        let typed = !self.sheet_input.read(cx).text().trim().is_empty();
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(20.))
            .pt(px(20.))
            .pb(px(16.))
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .children(subtitle.map(|sub| {
                div()
                    .truncate()
                    .text_size(px(13.))
                    .text_color(secondary(look))
                    .child(sub)
            }))
            .child(
                press_anywhere(div(), &self.sheet_input)
                    .w_full()
                    .min_h(px(46.))
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(control_radius(look))
                    .bg(control_fill(look))
                    .border(px(1.))
                    .border_color(color(look.accent, 0.55))
                    .flex()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(self.sheet_input.clone())),
            )
            .children(self.sheet_error.as_ref().map(|err| {
                div()
                    .text_size(px(13.))
                    .text_color(solid(look.palette.error))
                    .child(err.clone())
            }))
            .child(
                div()
                    .pt(px(6.))
                    .flex()
                    .justify_end()
                    .gap(px(INSET))
                    .child(button(
                        look,
                        "sheet-cancel",
                        Face::Label(tr("Cancel")),
                        Fill::Control,
                        self.wide,
                        true,
                        cx,
                        |this, window, cx| this.close_sheet(window, cx),
                    ))
                    .child(button(
                        look,
                        "sheet-confirm",
                        Face::Label(confirm_label),
                        Fill::Accent,
                        self.wide,
                        typed,
                        cx,
                        |this, window, cx| this.submit_sheet_input(window, cx),
                    )),
            )
    }

    fn confirm_delete_body(&self, paths: Vec<PathBuf>, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        let title = if paths.len() == 1 {
            let name = paths[0]
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| paths[0].display().to_string());
            fill("Delete {name}?", &[("name", &name)])
        } else {
            fill(
                "Delete {count} items?",
                &[("count", &paths.len().to_string())],
            )
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(20.))
            .pt(px(20.))
            .pb(px(14.))
            .child(
                div()
                    .text_size(px(19.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .text_color(secondary(look))
                    .child(tr("This cannot be undone. The files are removed permanently.")),
            )
            .child(
                div()
                    .pt(px(10.))
                    .flex()
                    .justify_end()
                    .gap(px(INSET))
                    .child(button(
                        look,
                        "del-cancel",
                        Face::Label(tr("Cancel")),
                        Fill::Control,
                        self.wide,
                        true,
                        cx,
                        |this, window, cx| this.close_sheet(window, cx),
                    ))
                    .child(button(
                        look,
                        "del-confirm",
                        Face::Both(Icon::Delete, tr("Delete")),
                        Fill::Destructive,
                        self.wide,
                        true,
                        cx,
                        move |this, window, cx| {
                            this.close_sheet(window, cx);
                            this.start_transfer(TransferKind::Delete, paths.clone(), None, cx);
                        },
                    )),
            )
    }

    fn confirm_empty_trash_body(&self, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(20.))
            .pt(px(20.))
            .pb(px(14.))
            .child(
                div()
                    .text_size(px(19.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Empty Trash?")),
            )
            .child(
                div()
                    .text_color(secondary(look))
                    .child(tr("Every item in Trash is permanently removed.")),
            )
            .child(
                div()
                    .pt(px(10.))
                    .flex()
                    .justify_end()
                    .gap(px(INSET))
                    .child(button(
                        look,
                        "empty-cancel",
                        Face::Label(tr("Cancel")),
                        Fill::Control,
                        self.wide,
                        true,
                        cx,
                        |this, window, cx| this.close_sheet(window, cx),
                    ))
                    .child(button(
                        look,
                        "empty-confirm",
                        Face::Both(Icon::Delete, tr("Empty Trash")),
                        Fill::Destructive,
                        self.wide,
                        true,
                        cx,
                        |this, window, cx| {
                            this.close_sheet(window, cx);
                            this.start_transfer(TransferKind::EmptyTrash, Vec::new(), None, cx);
                        },
                    )),
            )
    }
}

/// Emitted by `Transfer` when its background file operation finishes.
pub struct TransferDone {
    pub kind: TransferKind,
    pub outcome: TransferOutcome,
}

/// Dedicated GPUI entity for a running copy / move / trash / restore / delete
/// transfer. Progress updates redraw only this overlay, never the file list.
pub struct Transfer {
    pub look: Rc<Look>,
    pub wide: bool,
    kind: TransferKind,
    progress: TransferProgress,
    entered: Tween,
    bar: Spring,
    cancel: Arc<AtomicBool>,
    cancelling: bool,
    _task: Task<()>,
}

impl EventEmitter<TransferDone> for Transfer {}

impl Transfer {
    pub fn start(
        look: Rc<Look>,
        wide: bool,
        kind: TransferKind,
        sources: Vec<PathBuf>,
        destination: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = async_channel::unbounded::<TransferProgress>();
        let worker_cancel = cancel.clone();
        let initial = TransferProgress {
            current: String::new(),
            done_items: 0,
            total_items: sources.len().max(1),
            done_bytes: 0,
            total_bytes: 0,
        };
        let entered = look.tween(motion::IN);
        let bar = look.spring(springs::SNAPPY, 0.03);
        let task = cx.spawn(async move |this, cx| {
            let job = cx.background_spawn(async move {
                let _awake = crate::awake::hold().await;
                crate::ops::run_transfer(kind, sources, destination, worker_cancel, tx)
            });
            // Drain progress events while the background job runs.
            let this_progress = this.clone();
            let listener = cx.spawn(async move |cx| {
                while let Ok(progress) = rx.recv().await {
                    let updated = this_progress.update(cx, |transfer, cx| {
                        let frac = progress.fraction().clamp(0.03, 1.0);
                        transfer.progress = progress;
                        transfer.bar.set_target(frac, Instant::now());
                        cx.notify();
                    });
                    if updated.is_err() {
                        break;
                    }
                }
            });
            let outcome = job.await;
            drop(listener);
            let _ = this.update(cx, |_, cx| {
                cx.emit(TransferDone { kind, outcome });
            });
        });
        Self {
            look,
            wide,
            kind,
            progress: initial,
            entered,
            bar,
            cancel,
            cancelling: false,
            _task: task,
        }
    }

    pub fn restyle(&mut self, look: Rc<Look>, now: Instant) {
        let value = self.bar.value();
        let target = self.bar.target();
        let moving = !self.bar.at_rest();
        self.bar = look.spring(springs::SNAPPY, value);
        if moving {
            self.bar.set_target(target, now);
        } else {
            self.bar.jump(target);
        }
        self.look = look;
    }

    pub fn request_cancel(&mut self, cx: &mut Context<Self>) {
        self.cancelling = true;
        self.cancel.store(true, Ordering::Relaxed);
        cx.notify();
    }
}

impl gpui::Render for Transfer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let enter_p = decelerate(self.entered.progress(now));
        let frac = self.bar.advance(now).clamp(0.03, 1.0);
        denial_look_gpui::motion::drive(
            window,
            self.entered.running(now) || !self.bar.at_rest(),
        );
        let look = self.look.clone();
        let detail: SharedString = if self.progress.total_bytes > 0 {
            format!(
                "{} / {}",
                format_size(self.progress.done_bytes),
                format_size(self.progress.total_bytes)
            )
            .into()
        } else {
            fill(
                "{current} of {total}",
                &[
                    ("current", &self.progress.done_items.to_string()),
                    ("total", &self.progress.total_items.to_string()),
                ],
            )
            .into()
        };

        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(20.))
            .pt(px(20.))
            .pb(px(if self.wide { 18.0 } else { GESTURE_INSET + 14.0 }))
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.kind.title()),
            )
            .when(!self.progress.current.is_empty(), |col| {
                col.child(
                    div()
                        .truncate()
                        .text_size(px(14.))
                        .text_color(secondary(&look))
                        .child(self.progress.current.clone()),
                )
            })
            .child(
                div()
                    .h(px(6.))
                    .w_full()
                    .rounded_full()
                    .overflow_hidden()
                    .bg(control_fill(&look))
                    .child(
                        div()
                            .h_full()
                            .w(relative(frac))
                            .rounded_full()
                            .bg(solid(look.accent)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(secondary(&look))
                            .child(detail),
                    )
                    .child(button(
                        &look,
                        "transfer-cancel",
                        Face::Label(if self.cancelling {
                            tr("Cancelling")
                        } else {
                            tr("Cancel")
                        }),
                        Fill::Control,
                        self.wide,
                        !self.cancelling,
                        cx,
                        |this, _, cx| this.request_cancel(cx),
                    )),
            );

        let card = if self.wide {
            modal_island(&look)
                .relative()
                .top(px(motion::IN_RISE * (1.0 - enter_p)))
                .opacity(enter_p)
                .w(px(420.))
                .max_w(relative(0.92))
                .child(body)
        } else {
            modal_sheet(&look)
                .relative()
                .top(px(motion::BOTTOM_TRAVEL * (1.0 - enter_p)))
                .opacity(enter_p)
                .w_full()
                .child(body)
        };

        modal_layer(motion::DIM_ALPHA * enter_p)
            .flex()
            .when(self.wide, |layer| layer.items_center().justify_center())
            .when(!self.wide, |layer| layer.flex_col().justify_end())
            .child(card)
    }
}
