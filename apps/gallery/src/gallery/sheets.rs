//! Modal sheets (`modal_sheet` on `modal_layer`) for confirmations, photo info
//! on narrow screens, extra actions, external editor selection, and editor save
//! choices. Follows `denial/docs/MOBILE_APP_MATERIALS.md`.

use std::path::PathBuf;
use std::time::Instant;

use denial_look::mobile::bottom_inset;
use denial_look::words::tr;
use denial_look::{INSET, motion, on, palette};
use denial_look_gpui::{
    Icon, control_fill, control_radius, icon, modal_island, modal_layer, modal_sheet, solid,
};
use denial_wallpaper::{Places, Want};
use gpui::{ClipboardItem, Context, Div, FontWeight, div, prelude::*, px};

use super::parts::{hover_bg, pressed_bg, secondary};
use super::{Gallery, Sheet};
use crate::exif::{file_size, long_date};
use crate::icons::{Glyph, glyph};
use crate::library::MediaKind;

impl Gallery {
    pub(super) fn render_sheet(&self, now: Instant, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(sheet) = self.sheet.shown().cloned() else {
            return div().into_any_element();
        };
        let look = &self.look;
        let progress = self.sheet.progress(now);
        let live = self.sheet.is_open();

        let content = match sheet {
            Sheet::Delete(path) => self.sheet_delete(path, cx),
            Sheet::More(path) => self.sheet_more(path, cx),
            Sheet::Wallpaper(want) => self.sheet_wallpaper(want, cx),
            Sheet::Info(path) => self.sheet_info(path, cx),
            Sheet::ExternalEditors { path, apps } => self.sheet_external_editors(path, apps, cx),
            Sheet::SaveChoice => self.sheet_save_choice(cx),
            Sheet::ConfirmReplace => self.sheet_confirm_replace(cx),
            Sheet::ConfirmDiscard => self.sheet_confirm_discard(cx),
        };

        // The blur does not reach a playing video, which is under the window:
        // a sheet over one lets nothing through.
        let over_video = self.playback.is_some();
        let opaque = solid(look.palette.glass);

        let container = if self.wide {
            modal_island(look)
                .when(over_video, |sheet| sheet.bg(opaque))
                .id("modal-card")
                .relative()
                .top(px(motion::IN_RISE * (1.0 - progress)))
                .opacity(progress)
                .w(px(420.))
                .max_w(px(460.))
                .p(px(20.))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(content)
        } else {
            modal_sheet(look)
                .when(over_video, |sheet| sheet.bg(opaque))
                .id("modal-sheet")
                .relative()
                .top(px(motion::BOTTOM_TRAVEL * 1.6 * (1.0 - progress)))
                .opacity(progress)
                .w_full()
                .px(px(INSET + 16.))
                .pt(px(20.))
                .pb(px(bottom_inset(0.0) + 16.))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(content)
        };

        modal_layer((motion::DIM_ALPHA + 0.25) * progress)
            .id("sheet-backdrop")
            .flex()
            .flex_col()
            .when(self.wide, |layer| layer.items_center().justify_center())
            .when(!self.wide, |layer| layer.justify_end())
            .when(live, |layer| {
                layer.on_click(cx.listener(|this, _, _, cx| {
                    this.close_sheet(cx);
                }))
            })
            .child(container)
            .into_any_element()
    }

    fn action_row(
        &self,
        id: &'static str,
        leading: gpui::AnyElement,
        label: String,
        sub: Option<String>,
    ) -> gpui::Stateful<Div> {
        let look = &self.look;
        let hover = hover_bg(look);
        let pressed = pressed_bg(look);
        div()
            .id(id)
            .min_h(px(48.))
            .px(px(12.))
            .py(px(8.))
            .rounded(control_radius(look))
            .flex()
            .items_center()
            .gap(px(12.))
            .cursor_pointer()
            .hover(move |r| r.bg(hover))
            .active(move |r| r.bg(pressed))
            .child(leading)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(15.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(solid(look.palette.foreground))
                            .child(label),
                    )
                    .children(sub.map(|s| {
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(secondary(look))
                            .child(s)
                    })),
            )
    }

    fn pill_button(
        &self,
        id: &'static str,
        label: &'static str,
        bg: u32,
        fg: u32,
    ) -> gpui::Stateful<Div> {
        div()
            .id(id)
            .flex_1()
            .h(px(46.))
            .rounded_full()
            .bg(solid(bg))
            .text_color(solid(fg))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(15.))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(|b| b.opacity(0.92))
            .active(|b| b.opacity(0.8))
            .child(tr(label))
    }

    fn sheet_delete(&self, path: PathBuf, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        let is_video = crate::library::media_kind(&path) == Some(MediaKind::Video);
        let title = if is_video {
            "Delete this video?"
        } else {
            "Delete this photo?"
        };
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let destructive = palette::DESTRUCTIVE;

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr(title)),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(secondary(look))
                    .child(format!(
                        "{file_name}\n{}",
                        tr("This removes the file from disk and cannot be undone.")
                    )),
            )
            .child(
                div()
                    .mt(px(12.))
                    .flex()
                    .gap(px(8.))
                    .child(
                        self.pill_button(
                            "cancel-delete",
                            "Cancel",
                            look.palette.control,
                            look.palette.foreground,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_sheet(cx);
                        })),
                    )
                    .child(
                        self.pill_button("confirm-delete", "Delete", destructive, on(destructive))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.delete_path(path.clone(), window, cx);
                            })),
                    ),
            )
    }

    fn sheet_more(&self, path: PathBuf, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        let is_photo = crate::library::media_kind(&path) == Some(MediaKind::Photo);
        let fg = solid(look.palette.foreground);
        let wp_path = path.clone();
        let ext_path = path.clone();
        let open_path = path.clone();
        let copy_path = path.clone();

        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .px(px(12.))
                    .pb(px(6.))
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("More")),
            )
            .children(self.may_be_wallpaper(&path).then(|| {
                self.action_row(
                    "more-wallpaper",
                    glyph(Glyph::Wallpaper, px(20.), fg).into_any_element(),
                    tr("Set as wallpaper").to_owned(),
                    None,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_sheet(cx);
                    this.ask_wallpaper(wp_path.clone(), cx);
                }))
            }))
            .children(is_photo.then(|| {
                self.action_row(
                    "more-external-editor",
                    glyph(Glyph::External, px(20.), fg).into_any_element(),
                    tr("Open in external editor").to_owned(),
                    None,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.open_external_editors_sheet(ext_path.clone(), cx);
                }))
            }))
            .child(
                self.action_row(
                    "more-system-open",
                    glyph(Glyph::External, px(20.), fg).into_any_element(),
                    tr("Open with system app").to_owned(),
                    None,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_sheet(cx);
                    this.open_in_system_app(open_path.clone(), window, cx);
                })),
            )
            .child(
                self.action_row(
                    "more-copy-path",
                    icon(Icon::Copy, px(20.), fg).into_any_element(),
                    tr("Copy path").to_owned(),
                    Some(path.display().to_string()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        copy_path.display().to_string(),
                    ));
                    this.close_sheet(cx);
                    this.show_notice(tr("Path copied"), cx);
                })),
            )
    }

    /// Where a photo or video goes as a wallpaper.
    fn sheet_wallpaper(&self, want: Want, cx: &mut Context<Self>) -> Div {
        let fg = solid(self.look.palette.foreground);
        let home = if denial_wallpaper::mobile() {
            (Icon::Home, "Home screen")
        } else {
            (Icon::Computer, "Desktop")
        };
        let places = [
            ("wallpaper-home", home, Places::Home),
            ("wallpaper-lock", (Icon::Lock, "Lock screen"), Places::Lock),
            ("wallpaper-both", (Icon::Photos, "Both"), Places::Both),
        ];
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .px(px(12.))
                    .pb(px(6.))
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Set as wallpaper")),
            )
            .children(places.map(|(id, (glyph, label), places)| {
                let want = want.clone();
                self.action_row(
                    id,
                    icon(glyph, px(20.), fg).into_any_element(),
                    tr(label).to_owned(),
                    None,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_sheet(cx);
                    this.set_wallpaper(want.clone(), places, cx);
                }))
            }))
    }

    fn sheet_info(&self, path: PathBuf, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        let item = self.items.iter().find(|i| i.path == path);
        let details = self.details_cache.get(&path);
        let row = |label: &'static str, value: String| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(secondary(look))
                        .child(tr(label)),
                )
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(solid(look.palette.foreground))
                        .child(value),
                )
        };

        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("Info")),
                    )
                    .child(
                        div()
                            .id("sheet-info-close")
                            .px(px(12.))
                            .py(px(6.))
                            .rounded_full()
                            .bg(control_fill(look))
                            .cursor_pointer()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr("Close"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_sheet(cx);
                            })),
                    ),
            );

        if let Some(item) = item {
            col = col
                .child(row("Taken", long_date(item.taken)))
                .child(row(
                    "File",
                    format!("{} · {}", item.name, file_size(item.bytes)),
                ))
                .child(row("Folder", item.album_path.display().to_string()));
        }
        if let Some(d) = details {
            if let (Some(w), Some(h)) = (d.width, d.height) {
                let mp = w as f32 * h as f32 / 1e6;
                let mut dim = format!("{w} × {h} · {mp:.1} MP");
                if let Some(fmt) = &d.format {
                    dim.push_str(&format!(" · {fmt}"));
                }
                col = col.child(row("Dimensions", dim));
            }
            if let Some(cam) = d.exif.camera_name() {
                col = col.child(row("Camera", cam));
            }
            if let Some(lens) = &d.exif.lens {
                col = col.child(row("Lens", lens.clone()));
            }
            if let Some(exp) = d.exif.exposure_line() {
                col = col.child(row("Exposure", exp));
            }
        }
        col
    }

    fn sheet_external_editors(
        &self,
        path: PathBuf,
        apps: Vec<crate::external::ExternalApp>,
        cx: &mut Context<Self>,
    ) -> Div {
        let look = &self.look;
        let fg = solid(look.palette.foreground);
        let default_path = path.clone();

        let mut list_col = div().flex().flex_col().gap(px(4.));
        if apps.is_empty() {
            list_col = list_col.child(
                div()
                    .px(px(12.))
                    .py(px(8.))
                    .text_size(px(13.))
                    .text_color(secondary(look))
                    .child(tr(
                        "No image editors were found in your applications. You can still open the file with the system default handler.",
                    )),
            );
        } else {
            for (idx, app) in apps.into_iter().take(8).enumerate() {
                let p = path.clone();
                let name = app.name.clone();
                let subtitle = if app.is_editor {
                    Some(tr("External editor").to_owned())
                } else {
                    None
                };
                let app_clone = app.clone();
                list_col = list_col.child(
                    self.action_row(
                        match idx {
                            0 => "ext-app-0",
                            1 => "ext-app-1",
                            2 => "ext-app-2",
                            3 => "ext-app-3",
                            4 => "ext-app-4",
                            5 => "ext-app-5",
                            6 => "ext-app-6",
                            _ => "ext-app-7",
                        },
                        glyph(Glyph::External, px(20.), fg).into_any_element(),
                        name,
                        subtitle,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_sheet(cx);
                        this.open_external_app(app_clone.clone(), p.clone(), window, cx);
                    })),
                );
            }
        }

        list_col = list_col.child(
            self.action_row(
                "ext-system-default",
                icon(Icon::Apps, px(20.), fg).into_any_element(),
                tr("Open with system app").to_owned(),
                None,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.close_sheet(cx);
                this.open_in_system_app(default_path.clone(), window, cx);
            })),
        );

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .px(px(12.))
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Choose an external editor")),
            )
            .child(list_col)
    }

    fn sheet_save_choice(&self, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        let fg = solid(look.palette.foreground);
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .px(px(12.))
                    .pb(px(4.))
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Save")),
            )
            .child(
                self.action_row(
                    "save-copy-choice",
                    icon(Icon::Copy, px(20.), solid(look.accent_text)).into_any_element(),
                    tr("Save copy").to_owned(),
                    None,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    if let Some(editor) = this.editor.active() {
                        let (src, spec) = (editor.source.clone(), editor.spec.clone());
                        this.run_save_edit(src, spec, false, window, cx);
                    }
                })),
            )
            .child(
                self.action_row(
                    "save-replace-choice",
                    glyph(Glyph::Check, px(20.), fg).into_any_element(),
                    tr("Replace").to_owned(),
                    None,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.open_sheet(Sheet::ConfirmReplace, cx);
                })),
            )
    }

    fn sheet_confirm_replace(&self, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        let destructive = palette::DESTRUCTIVE;
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Replace the original photo?")),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(secondary(look))
                    .child(tr("The original file will be overwritten with your edits.")),
            )
            .child(
                div()
                    .mt(px(12.))
                    .flex()
                    .gap(px(8.))
                    .child(
                        self.pill_button(
                            "cancel-replace",
                            "Cancel",
                            look.palette.control,
                            look.palette.foreground,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_sheet(cx);
                        })),
                    )
                    .child(
                        self.pill_button("confirm-replace", "Replace", destructive, on(destructive))
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                if let Some(editor) = this.editor.active() {
                                    let (src, spec) = (editor.source.clone(), editor.spec.clone());
                                    this.run_save_edit(src, spec, true, window, cx);
                                }
                            })),
                    ),
            )
    }

    fn sheet_confirm_discard(&self, cx: &mut Context<Self>) -> Div {
        let look = &self.look;
        let destructive = palette::DESTRUCTIVE;
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Discard edits?")),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(secondary(look))
                    .child(tr("Your unsaved crop or rotation changes will be lost.")),
            )
            .child(
                div()
                    .mt(px(12.))
                    .flex()
                    .gap(px(8.))
                    .child(
                        self.pill_button(
                            "keep-editing",
                            "Keep editing",
                            look.palette.control,
                            look.palette.foreground,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_sheet(cx);
                        })),
                    )
                    .child(
                        self.pill_button("discard-edits", "Discard", destructive, on(destructive))
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.sheet.close(&this.look);
                                this.close_editor(window, cx);
                            })),
                    ),
            )
    }
}
