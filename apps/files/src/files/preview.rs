//! File preview and properties inspector: shown as a floating side island on
//! wide desktop windows, and as a bottom modal sheet on narrow phones.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use denial_look::mobile::{CONTENT_EDGE, GESTURE_INSET, ISLAND_GAP};
use denial_look::words::{fill, tr};
use denial_look::{Tween, decelerate, motion};
use denial_look_gpui::{
    Icon, control_fill, control_radius, icon, island, modal_layer, modal_sheet, solid,
};
use gpui::{
    ClipboardItem, Context, Div, FontWeight, ObjectFit, RenderImage, SharedString, div, img,
    prelude::*, px,
};

use super::Files;
use super::parts::{Face, Fill, button, secondary};
use crate::model::{
    DateClock, Entry, Location, format_permissions, format_size, is_text_previewable,
};

pub const INSPECTOR_WIDTH: f32 = 304.0;

#[derive(Default)]
pub struct PreviewState {
    pub entry: Option<Entry>,
    pub image: Option<(Arc<RenderImage>, u32, u32)>,
    pub image_loading: bool,
    pub text: Option<(SharedString, bool)>,
    pub text_loading: bool,
    /// Async recursive folder statistics: (bytes, files, folders).
    pub folder_stats: Option<(u64, usize, usize)>,
    pub folder_stats_loading: bool,
    pub media_fade: Option<Tween>,
}

impl PreviewState {
    pub fn path(&self) -> Option<&PathBuf> {
        self.entry.as_ref().map(|e| &e.path)
    }

    pub fn clear(&mut self) {
        self.entry = None;
        self.image = None;
        self.image_loading = false;
        self.text = None;
        self.text_loading = false;
        self.folder_stats = None;
        self.folder_stats_loading = false;
        self.media_fade = None;
    }
}

impl Files {
    /// Desktop right-hand floating inspector island, gliding smoothly in and
    /// out as `inspector_reveal` opens or closes.
    pub(super) fn desktop_inspector(&self, now: Instant, cx: &mut Context<Self>) -> Option<Div> {
        if !self.wide || !self.inspector_reveal.visible(now) {
            return None;
        }
        let p = self.inspector_reveal.progress(now);
        let look = self.look.clone();
        let (enter_dx, enter_dy) = self.preview_enter.offset(now);
        let enter_op = self.preview_enter.opacity(now);
        let body = match &self.preview.entry {
            Some(entry) => self.inspector_body(entry.clone(), true, now, cx),
            None => div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .p(px(20.))
                .child(icon(Icon::Info, px(28.), secondary(&look)))
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(secondary(&look))
                        .child(tr("Select an item to preview")),
                ),
        };

        Some(
            div()
                .w(px((INSPECTOR_WIDTH * p).max(0.0)))
                .flex_none()
                .h_full()
                .overflow_hidden()
                .pr(px(CONTENT_EDGE * p))
                .pt_0()
                .pb(px(46.))
                .child(
                    island(&look)
                        .relative()
                        .left(px(24.0 * (1.0 - p)))
                        .opacity(p)
                        .w(px(INSPECTOR_WIDTH - CONTENT_EDGE))
                        .h_full()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex_none()
                                .h(px(46.))
                                .px(px(14.))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(tr("Preview")),
                                )
                                .child(button(
                                    &look,
                                    "close-inspector",
                                    Face::Icon(Icon::Close),
                                    Fill::Clear,
                                    true,
                                    true,
                                    cx,
                                    |this, _, cx| this.close_inspector(cx),
                                )),
                        )
                        .child(
                            div()
                                .id("desktop-inspector-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .restrict_scroll_to_axis()
                                .px(px(14.))
                                .pb(px(16.))
                                .child(
                                    div()
                                        .relative()
                                        .left(px(enter_dx))
                                        .top(px(enter_dy))
                                        .opacity(enter_op)
                                        .child(body),
                                ),
                        ),
                ),
        )
    }

    /// Mobile bottom modal sheet for file preview and properties.
    pub(super) fn mobile_preview_sheet(
        &self,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if self.wide || !self.inspector_reveal.visible(now) {
            return None;
        }
        let entry = self.preview.entry.clone()?;
        let p = self.inspector_reveal.progress(now);
        let live = self.inspector_reveal.is_shown();
        let look = self.look.clone();
        let max_h = (self.viewport_height * 0.84).max(320.0);

        let sheet = modal_sheet(&look)
            .id("mobile-preview-sheet")
            .relative()
            .top(px(motion::BOTTOM_TRAVEL * 1.6 * (1.0 - p)))
            .opacity(p)
            .w_full()
            .max_h(px(max_h))
            .flex()
            .flex_col()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex_none()
                    .px(px(16.))
                    .pt(px(14.))
                    .pb(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(entry.name.clone()),
                    )
                    .child(button(
                        &look,
                        "close-mobile-preview",
                        Face::Icon(Icon::Close),
                        Fill::Clear,
                        false,
                        true,
                        cx,
                        |this, _, cx| this.close_inspector(cx),
                    )),
            )
            .child(
                div()
                    .id("mobile-preview-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .px(px(16.))
                    .pb(px(GESTURE_INSET + 16.))
                    .child(self.inspector_body(entry, false, now, cx)),
            );

        Some(
            modal_layer(motion::DIM_ALPHA * p)
                .flex()
                .flex_col()
                .justify_end()
                .child(
                    div()
                        .id("preview-dim")
                        .absolute()
                        .inset_0()
                        .when(live, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| this.close_inspector(cx)))
                        }),
                )
                .child(sheet),
        )
    }

    fn inspector_body(
        &self,
        entry: Entry,
        compact: bool,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let look = self.look.clone();
        let in_trash = self.location == Location::Trash;
        let media_op = self
            .preview
            .media_fade
            .map_or(1.0, |tween| decelerate(tween.progress(now)));

        // Visual preview area: decoded image, UTF-8 text snippet, or icon badge.
        let preview_visual = if let Some((image, w, h)) = &self.preview.image {
            let box_h = if compact { 188.0 } else { 240.0 };
            let box_w = if compact {
                (INSPECTOR_WIDTH - 28.0).max(160.0)
            } else {
                (self.viewport_width - 32.0).max(160.0)
            };
            let (iw, ih) = ((*w).max(1) as f32, (*h).max(1) as f32);
            let scale = (box_w / iw).min(box_h / ih).min(1.0);
            let fit_w = (iw * scale).round().max(1.0);
            let fit_h = (ih * scale).round().max(1.0);
            div()
                .w_full()
                .opacity(media_op)
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .w_full()
                        .h(px(box_h))
                        .rounded(control_radius(&look))
                        .overflow_hidden()
                        .bg(control_fill(&look))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            img(image.clone())
                                .w(px(fit_w))
                                .h(px(fit_h))
                                .aspect_ratio(fit_w / fit_h)
                                .object_fit(ObjectFit::Contain),
                        ),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(secondary(&look))
                        .child(format!("{w} × {h}")),
                )
        } else if let Some((text, truncated)) = &self.preview.text {
            div()
                .w_full()
                .opacity(media_op)
                .rounded(control_radius(&look))
                .bg(control_fill(&look))
                .p(px(10.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .id("text-preview-box")
                        .max_h(px(if compact { 200.0 } else { 260.0 }))
                        .overflow_y_scroll()
                        .restrict_scroll_to_axis()
                        .text_size(px(12.))
                        .line_height(gpui::relative(1.4))
                        .text_color(solid(look.palette.foreground))
                        .child(text.clone()),
                )
                .when(*truncated, |box_el| {
                    box_el.child(
                        div()
                            .text_size(px(11.))
                            .text_color(secondary(&look))
                            .child(tr("Showing first 32 kB")),
                    )
                })
        } else {
            let note = if self.preview.image_loading || self.preview.text_loading {
                Some(tr("Loading preview"))
            } else {
                None
            };
            div()
                .w_full()
                .py(px(18.))
                .rounded(control_radius(&look))
                .bg(control_fill(&look))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(self.entry_tile(&entry, 64.0, 32.0, now))
                .children(note.map(|n| div().text_size(px(12.)).text_color(secondary(&look)).child(n)))
        };

        // Size value (supports async folder totals).
        let size_value: SharedString = if entry.is_dir {
            if let Some((bytes, files, folders)) = self.preview.folder_stats {
                fill(
                    "{size} · {files} files, {folders} folders",
                    &[
                        ("size", &format_size(bytes)),
                        ("files", &files.to_string()),
                        ("folders", &folders.to_string()),
                    ],
                )
                .into()
            } else if self.preview.folder_stats_loading {
                tr("Calculating").into()
            } else {
                tr("Folder").into()
            }
        } else {
            entry.size_text.clone()
        };

        let open_entry = entry.clone();
        let copy_path = entry.path.display().to_string();
        let rename_entry = entry.clone();
        let trash_path = entry.path.clone();
        let restore_path = entry.path.clone();

        let mut action_row = div().flex().flex_wrap().gap(px(6.));
        if in_trash {
            action_row = action_row
                .child(button(
                    &look,
                    "insp-restore",
                    Face::Both(Icon::Retry, tr("Restore")),
                    Fill::Accent,
                    compact,
                    true,
                    cx,
                    move |this, _, cx| {
                        this.close_inspector(cx);
                        this.start_transfer(
                            crate::ops::TransferKind::Restore,
                            vec![restore_path.clone()],
                            None,
                            cx,
                        );
                    },
                ))
                .child(button(
                    &look,
                    "insp-delete",
                    Face::Both(Icon::Delete, tr("Delete")),
                    Fill::Danger,
                    compact,
                    true,
                    cx,
                    move |this, _, cx| {
                        this.close_inspector(cx);
                        this.open_sheet(
                            super::Sheet::ConfirmDelete(vec![trash_path.clone()]),
                            cx,
                        );
                    },
                ));
        } else {
            action_row = action_row
                .child(button(
                    &look,
                    "insp-open",
                    Face::Both(Icon::ExternalLink, tr("Open")),
                    Fill::Accent,
                    compact,
                    true,
                    cx,
                    move |this, window, cx| {
                        if !this.wide {
                            this.close_inspector(cx);
                        }
                        this.open_entry(open_entry.clone(), window, cx);
                    },
                ))
                .child(button(
                    &look,
                    "insp-rename",
                    Face::Label(tr("Rename")),
                    Fill::Control,
                    compact,
                    true,
                    cx,
                    move |this, window, cx| {
                        if !this.wide {
                            this.close_inspector(cx);
                        }
                        this.open_rename(rename_entry.clone(), window, cx);
                    },
                ))
                .child(button(
                    &look,
                    "insp-copy-path",
                    Face::Icon(Icon::Copy),
                    Fill::Control,
                    compact,
                    true,
                    cx,
                    move |this, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_path.clone()));
                        this.show_notice(tr("Path copied"), false, cx);
                    },
                ));
        }

        let mut props = div()
            .w_full()
            .rounded(control_radius(&look))
            .bg(control_fill(&look))
            .px(px(12.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(prop_row(&look, tr("Type"), entry.kind.label().into()))
            .child(prop_row(&look, tr("Size"), size_value));

        let modified = DateClock::format_full(entry.modified_secs);
        if !modified.is_empty() {
            props = props.child(prop_row(&look, tr("Modified"), modified.into()));
        }
        props = props.child(prop_row(
            &look,
            tr("Permissions"),
            format_permissions(entry.mode).into(),
        ));
        if let Some(target) = &entry.symlink_target {
            props = props.child(prop_row(&look, tr("Target"), target.clone()));
        }
        if let Some(trash) = &entry.trash {
            props = props.child(prop_row(
                &look,
                tr("Original location"),
                trash.original.display().to_string().into(),
            ));
        } else {
            props = props.child(prop_row(
                &look,
                tr("Location"),
                entry
                    .path
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "/".to_owned())
                    .into(),
            ));
        }

        div()
            .flex()
            .flex_col()
            .gap(px(ISLAND_GAP + 2.))
            .child(preview_visual)
            .when(compact, |col| {
                col.child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(entry.name.clone()),
                )
            })
            .child(action_row)
            .child(props)
    }

    /// Starts loading preview (image, UTF-8 text, or folder size) for `entry`.
    pub(super) fn load_preview(&mut self, entry: Entry, cx: &mut Context<Self>) {
        if self.preview.path() == Some(&entry.path) {
            return;
        }
        self.folder_stats_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let had_entry = self.preview.entry.is_some();
        self.preview.clear();
        let path = entry.path.clone();
        let is_img = entry.can_thumbnail();
        let is_text = !entry.is_dir && !is_img && is_text_previewable(entry.kind, &entry.ext, &entry.name);
        let is_dir = entry.is_dir;
        self.preview.entry = Some(entry);
        if had_entry && self.wide {
            self.preview_enter.start(0.0, 10.0, 0.25, 160, &self.look);
        }

        if is_img {
            self.preview.image_loading = true;
            let _ = self.thumb_tx.try_send(crate::thumbs::Request::Preview(path));
        } else if is_text {
            self.preview.text_loading = true;
            let _ = self
                .thumb_tx
                .try_send(crate::thumbs::Request::TextPreview(path));
        } else if is_dir {
            self.preview.folder_stats_loading = true;
            let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
            self.folder_stats_cancel = cancel.clone();
            let target = path.clone();
            self._folder_stats = cx.spawn(async move |this, cx| {
                let stats = cx
                    .background_spawn(async move { crate::ops::folder_stats(&target, &cancel) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    if view.preview.path() == Some(&path) {
                        view.preview.folder_stats = Some(stats);
                        view.preview.folder_stats_loading = false;
                        cx.notify();
                    }
                });
            });
        }
        cx.notify();
    }
}

fn prop_row(look: &denial_look::Look, label: &'static str, value: SharedString) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(1.))
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(secondary(look))
                .child(label),
        )
        .child(
            div()
                .text_size(px(13.))
                .text_color(solid(look.palette.foreground))
                .child(value),
        )
}
