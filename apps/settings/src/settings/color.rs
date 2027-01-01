//! The Colour page: a grade for the desktop or for one app, through Denial's
//! `color.grade.*` methods, and where each display does the desktop's. Its
//! sections hold the controls of one stage of Denial's grade each, and say
//! where that stage runs: in the display hardware, at no rendering cost, or
//! on the GPU, which copies the whole screen through the grade on every
//! frame. An app's grade is drawn into its own frames as they arrive.

use std::f32::consts::PI;
use std::rc::Rc;
use std::time::Duration;

use denial_look::words::tr;
use denial_look_gpui::{Icon, color as tint, control_fill, island, say, solid};
use gpui::{
    AnyElement, Context, DispatchPhase, Div, ElementId, FontWeight, HitboxBehavior, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Stateful, Task,
    TouchDragEvent, TouchPhase, canvas, div, hsla, prelude::*, px,
};

use super::parts::Fill;
use super::power::app_id;
use super::{Dialog, Layer, Settings};
use crate::color::{self, Control, Grade, Place, Tone};

/// White balance, exposure and saturation: the matrix stage.
const MATRIX: &[Control] = &[
    Control::Temperature,
    Control::Tint,
    Control::Exposure,
    Control::Saturation,
];

/// The tone wheels, darkest first.
const TONES: [Tone; 3] = [Tone::Lift, Tone::Gamma, Tone::Gain];

/// A colour wheel's diameter.
const WHEEL: f32 = 96.;
/// How far in from the wheel's edge the puck's centre may go.
const WHEEL_INSET: f32 = 14.;
const PUCK: f32 = 20.;
/// Hue dots around a wheel.
const HUES: usize = 24;

/// What a finger or the mouse does on a pad.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pad {
    Down,
    Move,
    Up,
}

/// What a pad does with where the finger is, as fractions of its size.
pub(super) type OnPad = Rc<dyn Fn(&mut Settings, (f32, f32), Pad, &mut Context<Settings>)>;

#[derive(Default)]
pub(super) struct ColorPage {
    /// The app graded instead of the desktop: its app ID and name.
    app: Option<(String, SharedString)>,
    /// What is graded, and how; None until Denial answers.
    target: Option<color::Target>,
    outputs: Vec<color::Output>,
    /// Denial did not answer.
    failed: bool,
    reading: Option<Task<()>>,
    /// The newest grade waiting while one is sent: for which app, and
    /// whether to save it.
    queued: Option<(Option<String>, Grade, bool)>,
    sending: bool,
    /// The target shows without its grade while Compare is held.
    comparing: bool,
}

impl ColorPage {
    fn app_id(&self) -> Option<String> {
        self.app.as_ref().map(|(id, _)| id.clone())
    }
}

/// Where a stage runs over every display, as a short badge, and whether it
/// costs a copy; None with no display.
fn stage_badge(
    outputs: &[color::Output],
    stage: impl Fn(&color::Output) -> Place,
) -> Option<(&'static str, bool)> {
    let all = |place: Place| outputs.iter().all(|output| stage(output) == place);
    if outputs.is_empty() {
        None
    } else if all(Place::Display) {
        Some(("Display hardware", false))
    } else if all(Place::Gpu) {
        Some(("GPU copy", true))
    } else if all(Place::Unavailable) {
        Some(("Not shown", true))
    } else {
        Some(("Depends on the display", true))
    }
}

impl Settings {
    /// Reads the grade when the page opens, and where the displays do it
    /// every few seconds while it shows: a display may come or go.
    pub(super) fn follow_color(&mut self, cx: &mut Context<Self>) {
        if !self.screen.is_page("color") {
            if self.color.reading.take().is_some() && self.color.comparing {
                self.compare(false, cx);
            }
            return;
        }
        if self.color.reading.is_some() {
            return;
        }
        if self.installed.apps.is_empty() {
            self.read_apps(cx);
        }
        let link = self.denial.link.clone();
        let app = self.color.app_id();
        self.color.reading = Some(cx.spawn(async move |this, cx| {
            let mut target = Some(link.color_target(app.as_deref()).await);
            loop {
                let outputs = link.color_outputs().await;
                let target = target.take();
                let alive = this.update(cx, |view, cx| {
                    match target {
                        Some(Ok(target)) => view.color.target = Some(target),
                        Some(Err(_)) => view.color.failed = true,
                        None => {}
                    }
                    if let Ok(outputs) = outputs {
                        view.color.outputs = outputs;
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        }));
    }

    pub(super) fn color_page(&self, layer: Layer, cx: &mut Context<Self>) -> Vec<Div> {
        let Some(target) = self.color.target.as_ref() else {
            return vec![if self.color.failed {
                self.missing(
                    Icon::Palette,
                    "Colour is not available",
                    "Denial, which grades the screen, does not answer",
                )
            } else {
                self.notice_row("Reading the grade…")
            }];
        };
        let live = layer.live() && !self.color.comparing;
        let grade = target.grade;
        vec![
            self.color_top(layer, cx),
            self.color_heading("White balance and light", |output| output.matrix),
            self.rows_island(MATRIX.iter(), 0., |&control, ends| {
                self.color_slider(control, &grade, live, ends, cx)
            }),
            self.color_heading("Tone", |output| output.curves),
            self.color_tone(&grade, live, cx),
            self.color_heading("Look table", |output| output.table),
            self.color_table(target, live, cx),
        ]
    }

    /// A section's name, and where its stage runs for the desktop.
    fn color_heading(&self, label: &'static str, stage: impl Fn(&color::Output) -> Place) -> Div {
        let badge = self
            .color
            .app
            .is_none()
            .then(|| stage_badge(&self.color.outputs, stage))
            .flatten()
            .map(|(text, costly)| self.badge(text, costly));
        self.heading_row(label, badge)
    }

    fn badge(&self, text: &'static str, costly: bool) -> AnyElement {
        let (fill, ink) = if costly {
            (
                tint(self.look.palette.error, 0.18),
                solid(self.look.palette.error),
            )
        } else {
            (solid(self.look.accent), solid(self.look.on_accent))
        };
        div()
            .flex_none()
            .px(px(10.))
            .py(px(4.))
            .mb(px(2.))
            .rounded_full()
            .bg(fill)
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ink)
            .child(say(text))
            .into_any_element()
    }

    /// What is graded, what it costs, the shipped looks, Compare and Reset.
    fn color_top(&self, layer: Layer, cx: &mut Context<Self>) -> Div {
        let live = layer.live() && !self.color.comparing;
        let name: SharedString = match &self.color.app {
            Some((_, name)) => name.clone(),
            None => tr("Whole screen").into(),
        };
        let target = self
            .row(
                "color-target",
                Some(Icon::Apps),
                "Applies to",
                None,
                (true, false),
            )
            .child(self.value(name))
            .child(self.chevron());
        let target = self.live(target, live, cx, |this, _, cx| this.pick_color_target(cx));
        let (glyph, title, detail) = self.color_cost();
        let status = self.row(
            "color-cost",
            Some(glyph),
            title,
            Some(detail.into()),
            (false, false),
        );
        let grade = self
            .color
            .target
            .as_ref()
            .map(|target| target.grade)
            .unwrap_or_default();
        let looks = (0..color::PRESETS.len())
            .map(|index| {
                let picked = grade == color::preset(index);
                let chip = div()
                    .id(SharedString::from(format!("color-look:{index}")))
                    .flex_none()
                    .h(px(36.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(picked, |chip| {
                        chip.bg(solid(self.look.accent))
                            .text_color(solid(self.look.on_accent))
                    })
                    .when(!picked, |chip| chip.bg(control_fill(&self.look)))
                    .child(say(color::PRESETS[index]));
                if live {
                    self.tappable(chip, cx, move |this, _, cx| {
                        this.set_color_grade(color::preset(index), true, cx)
                    })
                } else {
                    chip
                }
            })
            .collect::<Vec<_>>();
        let neutral = self
            .color
            .target
            .as_ref()
            .is_none_or(|target| target.grade.is_neutral() && target.base.is_none());
        let can_compare = layer.live() && !neutral;
        let compare = self
            .button(
                "color-compare",
                "Hold to compare",
                Fill::Control,
                can_compare,
                cx,
                |_, _, _| {},
            )
            .relative()
            .when(can_compare, |button| {
                button.child(self.pad(
                    "color-compare-pad".into(),
                    cx,
                    Rc::new(|this, _, pad, cx| match pad {
                        Pad::Down => this.compare(true, cx),
                        Pad::Up => this.compare(false, cx),
                        Pad::Move => {}
                    }),
                ))
            });
        let reset = self.button(
            "color-reset",
            "Reset",
            Fill::Control,
            live && !grade.is_neutral(),
            cx,
            |this, _, cx| this.set_color_grade(Grade::default(), true, cx),
        );
        island(&self.look)
            .child(target)
            .child(self.separator(0.))
            .child(status)
            .child(self.separator(0.))
            .child(
                div()
                    .px(px(16.))
                    .pt(px(12.))
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .children(looks),
            )
            .child(
                self.buttons([compare, reset])
                    .px(px(16.))
                    .pt(px(12.))
                    .pb(px(14.)),
            )
    }

    /// Where the grade shown now is done, and what that costs.
    fn color_cost(&self) -> (Icon, &'static str, String) {
        if self.color.app.is_some() {
            return (
                Icon::Apps,
                "In the app's own frames",
                tr("The GPU grades the app's frames as they arrive, once for each frame it draws. Screenshots show the grade.").to_owned(),
            );
        }
        let outputs = &self.color.outputs;
        let on_gpu: Vec<&color::Output> = outputs
            .iter()
            .filter(|output| output.now == Place::Gpu)
            .collect();
        if !on_gpu.is_empty() {
            let mut detail = tr("The GPU copies the whole screen through this grade on every frame. It costs battery and can slow a lower-end device.").to_owned();
            if on_gpu.len() < outputs.len() {
                let names: Vec<&str> = on_gpu.iter().map(|output| output.output.as_str()).collect();
                detail = format!(
                    "{} {detail}",
                    tr("On {outputs}.").replace("{outputs}", &names.join(", "))
                );
            }
            if on_gpu.iter().all(|output| output.matrix == Place::Display) {
                detail.push(' ');
                detail.push_str(tr("White balance, exposure and saturation on their own run in the display hardware here."));
            }
            return (Icon::Alert, "Drawn by the GPU", detail);
        }
        if outputs.iter().any(|output| output.now == Place::Display) {
            return (
                Icon::Display,
                "In the display hardware",
                tr("The display grades the screen as it sends it, at no rendering cost.")
                    .to_owned(),
            );
        }
        if outputs
            .iter()
            .any(|output| output.now == Place::Unavailable)
        {
            return (
                Icon::Alert,
                "Not shown",
                tr("The screen reaches this display through another GPU, which cannot grade it.")
                    .to_owned(),
            );
        }
        (
            Icon::Palette,
            "No grade",
            tr("Each section says where its controls run.").to_owned(),
        )
    }

    /// Picks the desktop or an installed app to grade.
    fn pick_color_target(&mut self, cx: &mut Context<Self>) {
        let mut apps: Vec<(SharedString, Option<std::path::PathBuf>, String)> = self
            .installed
            .apps
            .iter()
            .map(|app| (app.name.clone().into(), app.icon.clone(), app_id(app)))
            .collect();
        apps.sort_by_cached_key(|(name, _, _)| name.to_lowercase());
        let mut offered = vec![(SharedString::from(tr("Whole screen")), None)];
        offered.extend(
            apps.iter()
                .map(|(name, icon, _)| (name.clone(), icon.clone())),
        );
        self.show(
            Dialog::PickApp {
                title: "Applies to".into(),
                apps: offered,
                pick: Rc::new(move |this, index, _, cx| {
                    let app = index
                        .checked_sub(1)
                        .and_then(|index| apps.get(index))
                        .map(|(name, _, id)| (id.clone(), name.clone()));
                    this.set_color_app(app, cx);
                }),
            },
            cx,
        );
    }

    fn set_color_app(&mut self, app: Option<(String, SharedString)>, cx: &mut Context<Self>) {
        if self.color.comparing {
            self.compare(false, cx);
        }
        self.color.app = app;
        self.color.target = None;
        self.color.failed = false;
        // The next follow reads the new target.
        self.color.reading = None;
        self.follow_color(cx);
        cx.notify();
    }

    fn color_slider(
        &self,
        control: Control,
        grade: &Grade,
        live: bool,
        ends: (bool, bool),
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.slider_row(
            control.key(),
            None,
            control.title(),
            None,
            control.shown(grade.get(control)).into(),
            grade.level(control),
            live,
            ends,
            cx,
            Rc::new(move |this, level, done, cx| {
                let Some(target) = this.color.target.as_mut() else {
                    return;
                };
                let mut grade = target.grade;
                grade.slide(control, level);
                this.set_color_grade(grade, done, cx);
            }),
        )
    }

    /// Contrast, the three colour wheels, and their levels.
    fn color_tone(&self, grade: &Grade, live: bool, cx: &mut Context<Self>) -> Div {
        let wheels = TONES.map(|tone| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.))
                .child(self.color_wheel(tone, grade, live, cx))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(solid(self.look.palette.secondary))
                        .child(say(Control::Tone(tone).title())),
                )
        });
        island(&self.look)
            .child(self.color_slider(Control::Contrast, grade, live, (true, false), cx))
            .child(self.separator(0.))
            .child(div().flex().px(px(8.)).py(px(14.)).children(wheels))
            .child(self.separator(0.))
            .children(TONES.iter().enumerate().map(|(ix, &tone)| {
                self.color_slider(
                    Control::Tone(tone),
                    grade,
                    live,
                    (false, ix == TONES.len() - 1),
                    cx,
                )
            }))
    }

    /// One colour wheel: hue dots around its edge and a puck the finger
    /// drags. The further out, the stronger the push towards its hue.
    fn color_wheel(&self, tone: Tone, grade: &Grade, live: bool, cx: &mut Context<Self>) -> Div {
        let ((x, y), _) = grade.wheel(tone);
        let half = WHEEL / 2.;
        let reach = half - WHEEL_INSET;
        let dots = (0..HUES).map(|index| {
            let hue = index as f32 / HUES as f32;
            let angle = hue * 2. * PI;
            let ring = half - 6.;
            div()
                .absolute()
                .left(px(half + ring * angle.sin() - 3.))
                .top(px(half - ring * angle.cos() - 3.))
                .size(px(6.))
                .rounded_full()
                .bg(hsla(hue, 0.8, 0.55, 1.))
        });
        let (hue, amount) = color::wheel_hue((x, y));
        let puck = div()
            .absolute()
            .left(px(half + x * reach - PUCK / 2.))
            .top(px(half + y * reach - PUCK / 2.))
            .size(px(PUCK))
            .rounded_full()
            .border_2()
            .border_color(solid(self.look.palette.foreground))
            .bg(hsla(hue, amount, 0.5, 1.));
        let centre = div()
            .absolute()
            .left(px(half - 2.))
            .top(px(half - 2.))
            .size(px(4.))
            .rounded_full()
            .bg(tint(self.look.palette.foreground, 0.4));
        div()
            .relative()
            .flex_none()
            .size(px(WHEEL))
            .rounded_full()
            .bg(control_fill(&self.look))
            .children(dots)
            .child(centre)
            .child(puck)
            .when(live, |wheel| {
                wheel.child(self.pad(
                    SharedString::from(format!("color-wheel:{tone:?}")).into(),
                    cx,
                    Rc::new(move |this, (fx, fy), pad, cx| {
                        let Some(target) = this.color.target.as_ref() else {
                            return;
                        };
                        let scale = half / reach;
                        let mut puck = ((fx * 2. - 1.) * scale, (fy * 2. - 1.) * scale);
                        // Near the middle it snaps to none, so a finger can
                        // find it.
                        if puck.0.hypot(puck.1) < 0.08 {
                            puck = (0., 0.);
                        }
                        let mut grade = target.grade;
                        grade.set_wheel(tone, puck);
                        this.set_color_grade(grade, pad == Pad::Up, cx);
                    }),
                ))
            })
    }

    /// The base look and vibrance: what only a 3D table does.
    fn color_table(&self, target: &color::Target, live: bool, cx: &mut Context<Self>) -> Div {
        let bases = color::bases();
        let has_base = target.base.is_some();
        let base_value: SharedString = target
            .base
            .clone()
            .unwrap_or_else(|| tr("None").to_owned())
            .into();
        let detail = (bases.is_empty() && !has_base).then(|| {
            SharedString::from(tr(
                "Put .cube files in ~/.local/share/denial/luts to pick one here.",
            ))
        });
        let opens = !bases.is_empty() || has_base;
        let base = self
            .row(
                "color-base",
                Some(Icon::Photos),
                "Base look",
                detail,
                (true, false),
            )
            .child(self.value(base_value))
            .when(opens, |row| row.child(self.chevron()));
        let base = self.live(base, live && opens, cx, move |this, _, cx| {
            let bases = color::bases();
            let mut options: Vec<SharedString> =
                bases.iter().map(|(name, _)| name.clone().into()).collect();
            if has_base {
                options.push(tr("None").into());
            }
            let picked = options.len();
            this.show(
                Dialog::Pick {
                    title: "Base look".into(),
                    options,
                    picked,
                    pick: Rc::new(move |this, option, _, cx| {
                        this.set_color_base(bases.get(option).map(|(_, path)| path.clone()), cx)
                    }),
                },
                cx,
            );
        });
        island(&self.look)
            .child(base)
            .child(self.separator(0.))
            .child(self.color_slider(Control::Vibrance, &target.grade, live, (false, true), cx))
    }

    /// A surface over `key`'s element that follows one finger or the mouse
    /// from press to release, claiming the touch so the page does not
    /// scroll under it.
    pub(super) fn pad(
        &self,
        key: ElementId,
        cx: &mut Context<Self>,
        on: OnPad,
    ) -> impl IntoElement {
        let view = cx.weak_entity();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                let at = move |point: Point<Pixels>| {
                    (
                        (point.x - bounds.left()) / bounds.size.width,
                        (point.y - bounds.top()) / bounds.size.height,
                    )
                };
                let (touch_view, touch_hitbox, touch_key, touch_on) =
                    (view.clone(), hitbox.clone(), key.clone(), on.clone());
                window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let started = event.phase == TouchPhase::Started;
                    if started && !touch_hitbox.is_hovered(window) {
                        return;
                    }
                    let pad = match event.phase {
                        TouchPhase::Started => Pad::Down,
                        TouchPhase::Ended | TouchPhase::Cancelled => Pad::Up,
                        _ => Pad::Move,
                    };
                    let taken = touch_view.update(cx, |this, cx| {
                        if started {
                            this.sliding = Some(touch_key.clone());
                        } else if this.sliding.as_ref() != Some(&touch_key) {
                            return false;
                        }
                        if pad == Pad::Up {
                            this.sliding = None;
                        }
                        touch_on(this, at(event.position), pad, cx);
                        true
                    });
                    if started && taken.unwrap_or(false) {
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                });
                let (down_view, down_key, down_on) = (view.clone(), key.clone(), on.clone());
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase.bubble()
                        && event.button == MouseButton::Left
                        && hitbox.is_hovered(window)
                    {
                        let _ = down_view.update(cx, |this, cx| {
                            this.sliding = Some(down_key.clone());
                            down_on(this, at(event.position), Pad::Down, cx);
                        });
                    }
                });
                let (move_view, move_key, move_on) = (view.clone(), key.clone(), on.clone());
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase.bubble() && event.pressed_button == Some(MouseButton::Left) {
                        let _ = move_view.update(cx, |this, cx| {
                            if this.sliding.as_ref() == Some(&move_key) {
                                move_on(this, at(event.position), Pad::Move, cx);
                            }
                        });
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase.bubble() && event.button == MouseButton::Left {
                        let _ = view.update(cx, |this, cx| {
                            if this.sliding.as_ref() == Some(&key) {
                                this.sliding = None;
                                on(this, at(event.position), Pad::Up, cx);
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    /// Shows `grade` at once; saved once `save`, when the finger lets go.
    pub(super) fn set_color_grade(&mut self, grade: Grade, save: bool, cx: &mut Context<Self>) {
        if let Some(target) = self.color.target.as_mut() {
            target.grade = grade;
        }
        cx.notify();
        if !self.color.comparing {
            self.send_grade(self.color.app_id(), grade, save, cx);
        }
    }

    /// While held, the target shows without its grade; nothing is saved.
    fn compare(&mut self, holding: bool, cx: &mut Context<Self>) {
        if holding == self.color.comparing {
            return;
        }
        self.color.comparing = holding;
        cx.notify();
        let grade = match (&self.color.target, holding) {
            (Some(target), false) => target.grade,
            _ => Grade::default(),
        };
        self.send_grade(self.color.app_id(), grade, false, cx);
    }

    /// One request at a time; while one is out only the newest grade waits,
    /// and a save for the same target rides on it.
    fn send_grade(
        &mut self,
        app: Option<String>,
        grade: Grade,
        save: bool,
        cx: &mut Context<Self>,
    ) {
        let save = save
            || self
                .color
                .queued
                .as_ref()
                .is_some_and(|(queued_app, _, queued_save)| *queued_app == app && *queued_save);
        self.color.queued = Some((app, grade, save));
        if self.color.sending {
            return;
        }
        self.color.sending = true;
        let link = self.denial.link.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let next = this.update(cx, |view, _| {
                    let next = view.color.queued.take();
                    view.color.sending = next.is_some();
                    next
                });
                let Ok(Some((app, grade, save))) = next else {
                    break;
                };
                if let Err(refusal) = link.set_grade(app.as_deref(), &grade, save).await {
                    let _ = this.update(cx, |view, cx| {
                        view.note(
                            tr("Could not grade the screen: {why}").replace("{why}", &refusal.0),
                            cx,
                        )
                    });
                }
            }
            let outputs = link.color_outputs().await;
            let _ = this.update(cx, |view, cx| {
                if let Ok(outputs) = outputs {
                    view.color.outputs = outputs;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_color_base(&mut self, path: Option<std::path::PathBuf>, cx: &mut Context<Self>) {
        let link = self.denial.link.clone();
        let app = self.color.app_id();
        cx.spawn(async move |this, cx| {
            let result = link.set_base(app.as_deref(), path.as_deref()).await;
            let target = link.color_target(app.as_deref()).await;
            let outputs = link.color_outputs().await;
            let _ = this.update(cx, |view, cx| {
                if let Err(refusal) = result {
                    view.note(
                        tr("Could not use the look: {why}").replace("{why}", &refusal.0),
                        cx,
                    );
                }
                if view.color.app_id() == app
                    && let Ok(target) = target
                {
                    view.color.target = Some(target);
                }
                if let Ok(outputs) = outputs {
                    view.color.outputs = outputs;
                }
                cx.notify();
            });
        })
        .detach();
    }
}
