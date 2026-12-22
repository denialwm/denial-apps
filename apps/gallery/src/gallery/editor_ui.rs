//! Basic photo editor UI: rotate left/right, flip horizontal/vertical,
//! interactive crop (working with both mouse and touch drag) with aspect
//! presets, Save copy / Replace original, and a prominent button to launch an
//! external editor.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use denial_look::mobile::{GESTURE_INSET, GROUP_HEIGHT};
use denial_look::words::tr;
use denial_look::{INSET, palette};
use denial_look_gpui::{Icon, color, motion as gpui_motion, solid};
use gpui::{
    Bounds, Context, DispatchPhase, Div, FontWeight, HitboxBehavior, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, RenderImage, TouchDragEvent, TouchPhase, Window, canvas,
    div, img, prelude::*, px,
};
use image::DynamicImage;

use super::parts::{dark_glyph_button, dark_icon_button, dark_smoke};
use super::{Gallery, Sheet};
use crate::editor::{AspectRatio, CropHandle, CropRect, EditSpec};
use crate::icons::{Glyph, glyph};
use crate::library;

const HANDLE_HIT_RADIUS: f32 = 28.0;

struct CropDrag {
    handle: CropHandle,
    start_rect: CropRect,
    start_pos: (f32, f32),
}

pub(super) struct EditorState {
    pub(super) source: PathBuf,
    pub(super) spec: EditSpec,
    pub(super) crop_mode: bool,
    pub(super) saving: bool,
    base_image: Option<Arc<DynamicImage>>,
    preview_render: Option<Arc<RenderImage>>,
    preview_dims: (u32, u32),
    /// Last painted image rectangle inside the window, for accurate drag mapping.
    image_bounds: Option<Bounds<Pixels>>,
    drag: Option<CropDrag>,
}

impl EditorState {
    fn new(source: PathBuf, fallback: Option<Arc<RenderImage>>) -> Self {
        let preview_dims = fallback
            .as_ref()
            .map(|i| {
                let s = i.size(0);
                (s.width.0.max(1) as u32, s.height.0.max(1) as u32)
            })
            .unwrap_or((1, 1));
        Self {
            source,
            spec: EditSpec::default(),
            crop_mode: true,
            saving: false,
            base_image: None,
            preview_render: fallback,
            preview_dims,
            image_bounds: None,
            drag: None,
        }
    }

    pub(super) fn set_base_image(
        &mut self,
        base: Arc<DynamicImage>,
        initial_render: Arc<RenderImage>,
        window: &mut Window,
    ) {
        self.base_image = Some(base);
        if self.spec.quarter_turns == 0 && !self.spec.flip_h && !self.spec.flip_v {
            let s = initial_render.size(0);
            self.preview_dims = (s.width.0.max(1) as u32, s.height.0.max(1) as u32);
            if let Some(old) = self.preview_render.replace(initial_render) {
                let _ = window.drop_image(old);
            }
        } else {
            let _ = window.drop_image(initial_render);
            self.refresh_preview(window);
        }
    }

    fn refresh_preview(&mut self, window: &mut Window) {
        let Some(base) = &self.base_image else {
            return;
        };
        let transformed = self.spec.apply_orientation((**base).clone());
        self.preview_dims = (transformed.width().max(1), transformed.height().max(1));
        let render = library::to_render_image(&transformed);
        if let Some(old) = self.preview_render.replace(render) {
            let _ = window.drop_image(old);
        }
    }

    fn aspect(&self) -> f32 {
        self.preview_dims.0 as f32 / self.preview_dims.1.max(1) as f32
    }

    pub(super) fn drop_resources(&mut self, window: &mut Window) {
        if let Some(old) = self.preview_render.take() {
            let _ = window.drop_image(old);
        }
        self.base_image = None;
    }
}

impl Gallery {
    pub(super) fn open_editor(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fallback = self
            .screens
            .get(&path)
            .cloned()
            .or_else(|| self.thumbnails.get(&path).cloned());
        if let Some(mut old) = self.editor.dismiss_now() {
            old.drop_resources(window);
        }
        self.editor
            .open(EditorState::new(path.clone(), fallback), &self.look);
        self.sheet.close(&self.look);
        self.request_edit_preview(path);
        cx.notify();
    }

    pub(super) fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut closed) = self.editor.close(&self.look) {
            closed.drop_resources(window);
        }
        cx.notify();
    }

    fn editor_rotate_ccw(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.active_mut() {
            editor.spec.rotate_ccw();
            editor.refresh_preview(window);
            cx.notify();
        }
    }

    fn editor_rotate_cw(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.active_mut() {
            editor.spec.rotate_cw();
            editor.refresh_preview(window);
            cx.notify();
        }
    }

    fn editor_flip_h(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.active_mut() {
            editor.spec.flip_horizontal();
            editor.refresh_preview(window);
            cx.notify();
        }
    }

    fn editor_flip_v(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.active_mut() {
            editor.spec.flip_vertical();
            editor.refresh_preview(window);
            cx.notify();
        }
    }

    fn editor_set_aspect(&mut self, aspect: AspectRatio, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.active_mut() {
            editor.spec.aspect = aspect;
            editor.crop_mode = true;
            if let Some(ratio) = aspect.ratio(editor.aspect()) {
                editor.spec.crop = CropRect::centered_for_aspect(editor.aspect(), ratio);
            }
            cx.notify();
        }
    }

    fn editor_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.active_mut() {
            editor.spec.reset();
            editor.refresh_preview(window);
            cx.notify();
        }
    }

    fn crop_drag_start(&mut self, pos: (f32, f32), cx: &mut Context<Self>) -> bool {
        if self.sheet.is_open() {
            return false;
        }
        let Some(editor) = self.editor.active_mut() else {
            return false;
        };
        if !editor.crop_mode {
            return false;
        }
        let Some(bounds) = editor.image_bounds else {
            return false;
        };
        let bx = f32::from(bounds.origin.x);
        let by = f32::from(bounds.origin.y);
        let bw = f32::from(bounds.size.width).max(1.0);
        let bh = f32::from(bounds.size.height).max(1.0);
        let c = editor.spec.crop;
        let left = bx + c.left * bw;
        let right = bx + c.right * bw;
        let top = by + c.top * bh;
        let bottom = by + c.bottom * bh;

        let near = |a: f32, b: f32| (a - b).abs() <= HANDLE_HIT_RADIUS;
        let handle = if near(pos.0, left) && near(pos.1, top) {
            Some(CropHandle::TopLeft)
        } else if near(pos.0, right) && near(pos.1, top) {
            Some(CropHandle::TopRight)
        } else if near(pos.0, left) && near(pos.1, bottom) {
            Some(CropHandle::BottomLeft)
        } else if near(pos.0, right) && near(pos.1, bottom) {
            Some(CropHandle::BottomRight)
        } else if near(pos.0, left) && pos.1 >= top && pos.1 <= bottom {
            Some(CropHandle::Left)
        } else if near(pos.0, right) && pos.1 >= top && pos.1 <= bottom {
            Some(CropHandle::Right)
        } else if near(pos.1, top) && pos.0 >= left && pos.0 <= right {
            Some(CropHandle::Top)
        } else if near(pos.1, bottom) && pos.0 >= left && pos.0 <= right {
            Some(CropHandle::Bottom)
        } else if pos.0 >= left && pos.0 <= right && pos.1 >= top && pos.1 <= bottom {
            Some(CropHandle::Move)
        } else {
            None
        };

        let Some(handle) = handle else {
            return false;
        };
        editor.drag = Some(CropDrag {
            handle,
            start_rect: c,
            start_pos: pos,
        });
        cx.notify();
        true
    }

    fn crop_drag_move(&mut self, pos: (f32, f32), cx: &mut Context<Self>) {
        let Some(editor) = self.editor.active_mut() else {
            return;
        };
        let (Some(bounds), Some(drag)) = (editor.image_bounds, &editor.drag) else {
            return;
        };
        let bw = f32::from(bounds.size.width).max(1.0);
        let bh = f32::from(bounds.size.height).max(1.0);
        let dx = (pos.0 - drag.start_pos.0) / bw;
        let dy = (pos.1 - drag.start_pos.1) / bh;
        let aspect = editor.aspect();
        let target_ratio = editor.spec.aspect.ratio(aspect);
        editor.spec.crop = drag
            .start_rect
            .dragged(drag.handle, dx, dy, aspect, target_ratio);
        cx.notify();
    }

    fn crop_drag_end(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.active_mut()
            && editor.drag.take().is_some()
        {
            cx.notify();
        }
    }

    pub(super) fn render_editor(
        &mut self,
        window: &Window,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let progress = self.editor.progress(now);
        let Some(editor) = self.editor.shown_mut() else {
            return div();
        };
        let look = self.look.clone();
        let dark = palette::DARK;
        let fg = dark.foreground;
        let sec = dark.secondary;

        let vp = window.viewport_size();
        let vp_w = f32::from(vp.width);
        let vp_h = f32::from(vp.height);
        let top_y = if self.wide {
            INSET
        } else {
            self.status_top + INSET
        };
        let bottom_y = if self.wide { 16.0 } else { GESTURE_INSET };
        let dock_h = if editor.crop_mode { 114.0 } else { 64.0 };
        let stage_top = top_y + GROUP_HEIGHT + 16.0;
        let stage_bottom = bottom_y + dock_h + 16.0;
        let stage_pad_x = if self.wide { 40.0 } else { 18.0 };
        let avail_w = (vp_w - 2.0 * stage_pad_x).max(120.0);
        let avail_h = (vp_h - stage_top - stage_bottom).max(120.0);

        let (pw, ph) = (editor.preview_dims.0 as f32, editor.preview_dims.1 as f32);
        let fit = (avail_w / pw).min(avail_h / ph);
        let img_w = (pw * fit).max(1.0);
        let img_h = (ph * fit).max(1.0);
        let img_x = (vp_w - img_w) / 2.0;
        let img_y = stage_top + (avail_h - img_h) / 2.0;
        editor.image_bounds = Some(Bounds {
            origin: gpui::point(px(img_x), px(img_y)),
            size: gpui::size(px(img_w), px(img_h)),
        });

        let crop = editor.spec.crop;
        let crop_mode = editor.crop_mode;
        let modified = !editor.spec.is_identity();
        let saving = editor.saving;
        let source_path = editor.source.clone();
        let preview_img = editor.preview_render.clone();
        let active_aspect = editor.spec.aspect;

        // Compute estimated output dimensions for display in the header.
        let (orig_w, orig_h) = self
            .details_cache
            .get(&source_path)
            .and_then(|d| d.width.zip(d.height))
            .unwrap_or(editor.preview_dims);
        let (rot_w, rot_h) = if editor.spec.quarter_turns % 2 == 1 {
            (orig_h, orig_w)
        } else {
            (orig_w, orig_h)
        };
        let out_w = ((rot_w as f32 * crop.width()).round() as u32).max(1);
        let out_h = ((rot_h as f32 * crop.height()).round() as u32).max(1);
        let dims_label = format!("{out_w} × {out_h}");

        // Interactive crop frame over the exact fitted image bounds.
        let cx_l = crop.left * img_w;
        let cx_r = crop.right * img_w;
        let cy_t = crop.top * img_h;
        let cy_b = crop.bottom * img_h;
        let cw = (cx_r - cx_l).max(12.0);
        let ch = (cy_b - cy_t).max(12.0);
        let shade = color(0x000000, 0.58);
        let line_color = color(0xFFFFFF, 0.35);
        let corner_color = solid(0xFFFFFF);

        let crop_overlay = crop_mode.then(|| {
            let corner_len = px(18.);
            let corner_t = px(3.);
            div()
                .absolute()
                .left(px(img_x))
                .top(px(img_y))
                .w(px(img_w))
                .h(px(img_h))
                // 4 dimmed surround rects outside the active crop rectangle.
                .child(div().absolute().left_0().top_0().w_full().h(px(cy_t)).bg(shade))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(cy_b))
                        .w_full()
                        .h(px((img_h - cy_b).max(0.0)))
                        .bg(shade),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(cy_t))
                        .w(px(cx_l))
                        .h(px(ch))
                        .bg(shade),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(cx_r))
                        .top(px(cy_t))
                        .w(px((img_w - cx_r).max(0.0)))
                        .h(px(ch))
                        .bg(shade),
                )
                // Active crop frame + rule-of-thirds + corner brackets.
                .child(
                    div()
                        .absolute()
                        .left(px(cx_l))
                        .top(px(cy_t))
                        .w(px(cw))
                        .h(px(ch))
                        .border(px(1.5))
                        .border_color(color(0xFFFFFF, 0.9))
                        // Vertical thirds
                        .child(
                            div()
                                .absolute()
                                .left(px(cw / 3.0))
                                .top_0()
                                .bottom_0()
                                .w(px(1.))
                                .bg(line_color),
                        )
                        .child(
                            div()
                                .absolute()
                                .left(px(cw * 2.0 / 3.0))
                                .top_0()
                                .bottom_0()
                                .w(px(1.))
                                .bg(line_color),
                        )
                        // Horizontal thirds
                        .child(
                            div()
                                .absolute()
                                .top(px(ch / 3.0))
                                .left_0()
                                .right_0()
                                .h(px(1.))
                                .bg(line_color),
                        )
                        .child(
                            div()
                                .absolute()
                                .top(px(ch * 2.0 / 3.0))
                                .left_0()
                                .right_0()
                                .h(px(1.))
                                .bg(line_color),
                        )
                        // Top-left L
                        .child(
                            div()
                                .absolute()
                                .left(px(-1.5))
                                .top(px(-1.5))
                                .w(corner_len)
                                .h(corner_t)
                                .bg(corner_color),
                        )
                        .child(
                            div()
                                .absolute()
                                .left(px(-1.5))
                                .top(px(-1.5))
                                .w(corner_t)
                                .h(corner_len)
                                .bg(corner_color),
                        )
                        // Top-right L
                        .child(
                            div()
                                .absolute()
                                .right(px(-1.5))
                                .top(px(-1.5))
                                .w(corner_len)
                                .h(corner_t)
                                .bg(corner_color),
                        )
                        .child(
                            div()
                                .absolute()
                                .right(px(-1.5))
                                .top(px(-1.5))
                                .w(corner_t)
                                .h(corner_len)
                                .bg(corner_color),
                        )
                        // Bottom-left L
                        .child(
                            div()
                                .absolute()
                                .left(px(-1.5))
                                .bottom(px(-1.5))
                                .w(corner_len)
                                .h(corner_t)
                                .bg(corner_color),
                        )
                        .child(
                            div()
                                .absolute()
                                .left(px(-1.5))
                                .bottom(px(-1.5))
                                .w(corner_t)
                                .h(corner_len)
                                .bg(corner_color),
                        )
                        // Bottom-right L
                        .child(
                            div()
                                .absolute()
                                .right(px(-1.5))
                                .bottom(px(-1.5))
                                .w(corner_len)
                                .h(corner_t)
                                .bg(corner_color),
                        )
                        .child(
                            div()
                                .absolute()
                                .right(px(-1.5))
                                .bottom(px(-1.5))
                                .w(corner_t)
                                .h(corner_len)
                                .bg(corner_color),
                        ),
                )
        });

        let this_md = cx.entity().downgrade();
        let this_mm = cx.entity().downgrade();
        let this_mu = cx.entity().downgrade();
        let this_td = cx.entity().downgrade();
        let drag_capture = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                let hb = hitbox.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && event.button == MouseButton::Left
                        && hb.is_hovered(window)
                    {
                        let pos = (f32::from(event.position.x), f32::from(event.position.y));
                        let _ = this_md.update(cx, |v, cx| v.crop_drag_start(pos, cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let pos = (f32::from(event.position.x), f32::from(event.position.y));
                        let _ = this_mm.update(cx, |v, cx| v.crop_drag_move(pos, cx));
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = this_mu.update(cx, |v, cx| v.crop_drag_end(cx));
                    }
                });
                let hb2 = hitbox.clone();
                window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let pos = (f32::from(event.position.x), f32::from(event.position.y));
                    match event.phase {
                        TouchPhase::Started if hb2.is_hovered(window) => {
                            let claimed = this_td
                                .update(cx, |v, cx| v.crop_drag_start(pos, cx))
                                .unwrap_or(false);
                            if claimed {
                                window.prevent_default();
                            }
                        }
                        TouchPhase::Moved => {
                            let _ = this_td.update(cx, |v, cx| v.crop_drag_move(pos, cx));
                        }
                        TouchPhase::Ended | TouchPhase::Cancelled => {
                            let _ = this_td.update(cx, |v, cx| v.crop_drag_end(cx));
                        }
                        _ => {}
                    }
                });
            },
        )
        .absolute()
        .inset_0();

        let ext_path_top = source_path.clone();
        let ext_path_bot = source_path.clone();

        let top_bar = dark_smoke(&look)
            .absolute()
            .top(px(top_y - 22.0 * (1.0 - progress)))
            .left(px(INSET))
            .right(px(INSET))
            .opacity(progress)
            .h(px(GROUP_HEIGHT))
            .px(px(6.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                dark_icon_button("edit-close", Icon::Close, fg).on_click(cx.listener(
                    |this, _, window, cx| {
                        cx.stop_propagation();
                        this.back(&super::Back, window, cx);
                    },
                )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(solid(fg))
                            .child(tr("Edit")),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(solid(sec))
                            .child(if saving {
                                tr("Saving...").to_owned()
                            } else {
                                dims_label
                            }),
                    ),
            )
            // Prominent "External editor" button in top bar on wide desktop
            // (on narrow mobile it sits in the thumb-reachable bottom tool dock).
            .children(self.wide.then(|| {
                div()
                    .id("editor-external-btn")
                    .h(px(36.))
                    .px(px(12.))
                    .rounded_full()
                    .bg(color(fg, 0.12))
                    .hover(|b| b.bg(color(fg, 0.20)))
                    .active(|b| b.bg(color(fg, 0.28)))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_external_editors_sheet(ext_path_top.clone(), cx);
                    }))
                    .child(glyph(Glyph::External, px(16.), solid(fg)))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(solid(fg))
                            .child(tr("External editor")),
                    )
            }))
            .children(modified.then(|| {
                div()
                    .id("editor-reset")
                    .h(px(36.))
                    .px(px(12.))
                    .rounded_full()
                    .hover(|b| b.bg(color(fg, 0.12)))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(solid(fg))
                    .child(tr("Reset"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.editor_reset(window, cx);
                    }))
            }))
            .child(
                div()
                    .id("editor-save")
                    .h(px(36.))
                    .px(px(16.))
                    .rounded_full()
                    .bg(if modified && !saving {
                        solid(look.accent)
                    } else {
                        color(fg, 0.12)
                    })
                    .text_color(if modified && !saving {
                        solid(look.on_accent)
                    } else {
                        solid(sec)
                    })
                    .flex()
                    .items_center()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(modified && !saving, |b| {
                        b.cursor_pointer()
                            .hover(|b| b.opacity(0.9))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.open_sheet(Sheet::SaveChoice, cx);
                            }))
                    })
                    .child(tr("Save")),
            );

        let aspect_strip = crop_mode.then(|| {
            let accent = look.accent;
            let on_accent = look.on_accent;
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_wrap()
                .gap(px(6.))
                .children(AspectRatio::ALL.into_iter().map(|ar| {
                    let selected = ar == active_aspect;
                    div()
                        .id(("aspect-btn", ar as usize))
                        .cursor_pointer()
                        .hover(|b| b.opacity(0.9))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.editor_set_aspect(ar, cx);
                        }))
                        .child(gpui_motion::eased(
                            ("aspect", ar as usize),
                            &look,
                            selected,
                            move |t| {
                                let bg = if t > 0.01 {
                                    color(fg, 0.10 * (1.0 - t)).blend(color(accent, t))
                                } else {
                                    color(fg, 0.10)
                                };
                                let ink = color(fg, 1.0 - t).blend(color(on_accent, t));
                                div()
                                    .px(px(12.))
                                    .h(px(30.))
                                    .rounded_full()
                                    .bg(bg)
                                    .text_color(ink)
                                    .flex()
                                    .items_center()
                                    .text_size(px(12.))
                                    .font_weight(if selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .child(tr(ar.label()))
                            },
                        ))
                }))
        });

        let tools_row = div()
            .flex()
            .items_center()
            .justify_around()
            .gap(px(4.))
            .child(
                dark_glyph_button("edit-rot-l", Glyph::RotateLeft, fg).on_click(cx.listener(
                    |this, _, window, cx| {
                        cx.stop_propagation();
                        this.editor_rotate_ccw(window, cx);
                    },
                )),
            )
            .child(
                dark_glyph_button("edit-rot-r", Glyph::RotateRight, fg).on_click(cx.listener(
                    |this, _, window, cx| {
                        cx.stop_propagation();
                        this.editor_rotate_cw(window, cx);
                    },
                )),
            )
            .child(
                dark_glyph_button("edit-flip-h", Glyph::FlipHorizontal, fg).on_click(cx.listener(
                    |this, _, window, cx| {
                        cx.stop_propagation();
                        this.editor_flip_h(window, cx);
                    },
                )),
            )
            .child(
                dark_glyph_button("edit-flip-v", Glyph::FlipVertical, fg).on_click(cx.listener(
                    |this, _, window, cx| {
                        cx.stop_propagation();
                        this.editor_flip_v(window, cx);
                    },
                )),
            )
            .child(
                dark_glyph_button(
                    "edit-crop-toggle",
                    Glyph::Crop,
                    if crop_mode { look.accent } else { fg },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(ed) = this.editor.active_mut() {
                        ed.crop_mode = !ed.crop_mode;
                        cx.notify();
                    }
                })),
            )
            .children((!self.wide).then(|| {
                dark_glyph_button("edit-ext-mobile", Glyph::External, fg).on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_external_editors_sheet(ext_path_bot.clone(), cx);
                    },
                ))
            }));

        let bottom_dock = div()
            .absolute()
            .left(px(INSET))
            .right(px(INSET))
            .bottom(px(bottom_y - 26.0 * (1.0 - progress)))
            .opacity(progress)
            .flex()
            .justify_center()
            .child(
                dark_smoke(&look)
                    .px(px(12.))
                    .py(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .when(self.wide, |d| d.w(px(480.)))
                    .when(!self.wide, |d| d.w_full())
                    .children(aspect_strip)
                    .child(tools_row),
            );

        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(color(0x0A0A0A, progress))
            .children(preview_img.map(|image| {
                img(image)
                    .absolute()
                    .left(px(img_x))
                    .top(px(img_y + 12.0 * (1.0 - progress)))
                    .w(px(img_w))
                    .h(px(img_h))
                    .opacity(progress)
            }))
            .children(crop_overlay.map(|overlay| overlay.opacity(progress)))
            .child(drag_capture)
            .child(top_bar)
            .child(bottom_dock)
    }
}
