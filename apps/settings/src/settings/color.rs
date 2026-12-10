//! The Colour page: the desktop's grade, through Denial's `color.grade.*`
//! methods, and where each display does it. Each section holds the controls
//! one stage of Denial's grade runs, and says where that stage runs: in the
//! display hardware, at no rendering cost, or on the GPU, which copies the
//! whole screen through the grade on every frame.

use std::rc::Rc;
use std::time::Duration;

use denial_look::words::tr;
use denial_look_gpui::{Icon, island, solid};
use gpui::{Context, Div, MouseButton, SharedString, Task, div, prelude::*, px};

use super::parts::Fill;
use super::{Dialog, Layer, Settings};
use crate::color::{self, Control, Grade, Place, Tone};

/// White balance, exposure and saturation: the matrix stage.
const MATRIX: &[Control] = &[
    Control::Temperature,
    Control::Tint,
    Control::Exposure,
    Control::Saturation,
];

/// Contrast and the tone wheels' levels: the curve stage.
const CURVES: &[Control] = &[
    Control::Contrast,
    Control::Tone(Tone::Lift),
    Control::Tone(Tone::Gamma),
    Control::Tone(Tone::Gain),
];

#[derive(Default)]
pub(super) struct ColorPage {
    /// The desktop's grade and base look; None until Denial answers.
    target: Option<color::Target>,
    outputs: Vec<color::Output>,
    /// Denial did not answer.
    failed: bool,
    reading: Option<Task<()>>,
    /// The newest grade waiting while one is sent, and whether to save it.
    queued: Option<(Grade, bool)>,
    sending: bool,
    /// The desktop shows without its grade while Compare is held.
    comparing: bool,
}

/// Where one stage runs, over every display; None with no display.
fn stage_line(
    outputs: &[color::Output],
    stage: impl Fn(&color::Output) -> Place,
) -> Option<SharedString> {
    let all = |place: Place| outputs.iter().all(|output| stage(output) == place);
    if outputs.is_empty() {
        return None;
    }
    let line = if all(Place::Display) {
        tr("Runs in the display hardware, at no rendering cost.").to_owned()
    } else if all(Place::Gpu) {
        tr("The GPU copies the whole screen through it on every frame.").to_owned()
    } else if all(Place::Unavailable) {
        tr("The display cannot show it.").to_owned()
    } else {
        let named = |place: Place| {
            outputs
                .iter()
                .filter(|output| stage(output) == place)
                .map(|output| output.output.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        tr("In the display hardware on {display}; the GPU copies the screen on {gpu}.")
            .replace("{display}", &named(Place::Display))
            .replace("{gpu}", &named(Place::Gpu))
    };
    Some(line.into())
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
        let link = self.denial.link.clone();
        self.color.reading = Some(cx.spawn(async move |this, cx| {
            let mut target = Some(link.color_target().await);
            loop {
                let outputs = link.color_outputs().await;
                let target = target.take();
                let alive = this.update(cx, |view, cx| {
                    match target {
                        Some(Ok(target)) => view.color.target = Some(target),
                        Some(Err(_)) => view.color.failed = true,
                        None => {}
                    }
                    if let Ok(outputs) = outputs
                        && view.color.outputs != outputs
                    {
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
        let mut parts = vec![self.color_cost(layer, cx)];
        parts.push(self.chip_row("White balance and light"));
        parts.push(
            self.color_controls(MATRIX, &grade, live, cx).children(
                stage_line(&self.color.outputs, |output| output.matrix)
                    .map(|line| self.stage_note(line)),
            ),
        );
        parts.push(self.chip_row("Tone"));
        parts.push(
            self.color_controls(CURVES, &grade, live, cx).children(
                stage_line(&self.color.outputs, |output| output.curves)
                    .map(|line| self.stage_note(line)),
            ),
        );
        parts.push(self.chip_row("Look table"));
        parts.push(self.color_table(target, live, cx));
        parts
    }

    /// What the grade costs now, with Compare, Reset and the shipped looks.
    fn color_cost(&self, layer: Layer, cx: &mut Context<Self>) -> Div {
        let outputs = &self.color.outputs;
        let on_gpu: Vec<&str> = outputs
            .iter()
            .filter(|output| output.now == Place::Gpu)
            .map(|output| output.output.as_str())
            .collect();
        let neutral = self
            .color
            .target
            .as_ref()
            .is_none_or(|target| target.grade.is_neutral() && target.base.is_none());
        let (glyph, title, detail): (Icon, &str, String) = if !on_gpu.is_empty() {
            let mut detail = tr("The GPU copies the whole screen through this grade on every frame. It costs battery and can slow a lower-end device.").to_owned();
            if on_gpu.len() < outputs.len() {
                detail = format!(
                    "{} {}",
                    tr("On {outputs}.").replace("{outputs}", &on_gpu.join(", ")),
                    detail
                );
            }
            if outputs
                .iter()
                .filter(|output| output.now == Place::Gpu)
                .all(|output| output.matrix == Place::Display)
            {
                detail.push(' ');
                detail.push_str(tr("White balance, exposure and saturation on their own run in the display hardware here."));
            }
            (Icon::Alert, "Drawn by the GPU", detail)
        } else if outputs.iter().any(|output| output.now == Place::Display) {
            (
                Icon::Display,
                "In the display hardware",
                tr("The display grades the screen as it sends it, at no rendering cost.")
                    .to_owned(),
            )
        } else if outputs
            .iter()
            .any(|output| output.now == Place::Unavailable)
        {
            (
                Icon::Alert,
                "Not shown",
                tr("The screen reaches this display through another GPU, which cannot grade it.")
                    .to_owned(),
            )
        } else {
            (
                Icon::Palette,
                if neutral { "No grade" } else { "Colour" },
                tr("Each section says where its controls run.").to_owned(),
            )
        };
        let live = layer.live();
        let status = self.row(
            "color-cost",
            Some(glyph),
            title,
            Some(detail.into()),
            (true, false),
        );
        let look = self
            .row(
                "color-preset",
                Some(Icon::Star),
                "Start from a look",
                None,
                (false, false),
            )
            .child(self.chevron());
        let look = self.live(look, live && !self.color.comparing, cx, |this, _, cx| {
            this.show(
                Dialog::Pick {
                    title: "Start from a look".into(),
                    options: color::PRESETS
                        .iter()
                        .map(|name| SharedString::from(*name))
                        .collect(),
                    picked: color::PRESETS.len(),
                    pick: Rc::new(|this, option, _, cx| {
                        let grade = color::preset(option);
                        this.set_color_grade(grade, true, cx);
                    }),
                },
                cx,
            );
        });
        let compare = self
            .button(
                "color-compare",
                "Hold to compare",
                Fill::Control,
                live && !neutral,
                cx,
                |_, _, _| {},
            )
            .when(live && !neutral, |button| {
                button
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.compare(true, cx)),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.compare(false, cx)),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.compare(false, cx)),
                    )
            });
        let grade_neutral = self
            .color
            .target
            .as_ref()
            .is_none_or(|target| target.grade.is_neutral());
        let reset = self.button(
            "color-reset",
            "Reset",
            Fill::Control,
            live && !grade_neutral && !self.color.comparing,
            cx,
            |this, _, cx| this.set_color_grade(Grade::default(), true, cx),
        );
        island(&self.look)
            .child(status)
            .child(self.separator(0.))
            .child(look)
            .child(
                self.buttons([compare, reset])
                    .px(px(16.))
                    .pt(px(4.))
                    .pb(px(14.)),
            )
    }

    /// One stage's sliders.
    fn color_controls(
        &self,
        controls: &'static [Control],
        grade: &Grade,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        self.rows_island(controls.iter(), 0., |&control, ends| {
            self.color_slider(control, grade, live, ends, cx)
        })
    }

    fn color_slider(
        &self,
        control: Control,
        grade: &Grade,
        live: bool,
        ends: (bool, bool),
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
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
                target.grade.slide(control, level);
                let grade = target.grade;
                this.set_color_grade(grade, done, cx);
            }),
        )
    }

    /// The base look and vibrance: what only a 3D table does.
    fn color_table(&self, target: &color::Target, live: bool, cx: &mut Context<Self>) -> Div {
        let bases = color::bases();
        let base_value: SharedString = target
            .base
            .clone()
            .unwrap_or_else(|| tr("None").to_owned())
            .into();
        let detail = (bases.is_empty() && target.base.is_none()).then(|| {
            SharedString::from(tr(
                "Put .cube files in ~/.local/share/denial/luts to pick one here.",
            ))
        });
        let base = self
            .row(
                "color-base",
                Some(Icon::Photos),
                "Base look",
                detail,
                (true, false),
            )
            .child(self.value(base_value))
            .when(!bases.is_empty() || target.base.is_some(), |row| {
                row.child(self.chevron())
            });
        let has_base = target.base.is_some();
        let base = self.live(
            base,
            live && (!bases.is_empty() || has_base),
            cx,
            move |this, _, cx| {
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
            },
        );
        island(&self.look)
            .child(base)
            .child(self.separator(0.))
            .child(self.color_slider(Control::Vibrance, &target.grade, live, (false, true), cx))
            .children(
                stage_line(&self.color.outputs, |output| output.table)
                    .map(|line| self.stage_note(line)),
            )
    }

    /// Where a section's controls run, under them.
    fn stage_note(&self, line: SharedString) -> Div {
        div()
            .px(px(16.))
            .pb(px(14.))
            .text_size(px(13.))
            .text_color(solid(self.look.palette.secondary))
            .child(line)
    }

    /// Shows `grade` at once; saved once `save`, when the finger lets go.
    pub(super) fn set_color_grade(&mut self, grade: Grade, save: bool, cx: &mut Context<Self>) {
        if let Some(target) = self.color.target.as_mut() {
            target.grade = grade;
        }
        cx.notify();
        if !self.color.comparing {
            self.send_grade(grade, save, cx);
        }
    }

    /// While held, the desktop shows without its grade; nothing is saved.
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
        self.send_grade(grade, false, cx);
    }

    /// One request at a time; while one is out only the newest grade waits,
    /// and a save rides on it.
    fn send_grade(&mut self, grade: Grade, save: bool, cx: &mut Context<Self>) {
        let save = save || self.color.queued.is_some_and(|(_, queued)| queued);
        self.color.queued = Some((grade, save));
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
                let Ok(Some((grade, save))) = next else {
                    break;
                };
                if let Err(refusal) = link.set_grade(&grade, save).await {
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
        cx.spawn(async move |this, cx| {
            let result = link.set_base(path.as_deref()).await;
            let target = link.color_target().await;
            let outputs = link.color_outputs().await;
            let _ = this.update(cx, |view, cx| {
                if let Err(refusal) = result {
                    view.note(
                        tr("Could not use the look: {why}").replace("{why}", &refusal.0),
                        cx,
                    );
                }
                if let Ok(target) = target {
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
