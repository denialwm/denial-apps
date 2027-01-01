//! The change at the bottom of the window, from its plan to its end: what
//! it adds, updates and removes before anything runs, the sign-in, the
//! progress and the end. It is its own entity, so the progress of a running
//! change redraws the sheet and nothing under it (denial-apps AGENTS.md,
//! "State that changes often gets its own entity").

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use denial_look::mobile::GESTURE_INSET;
use denial_look::words::{fill, tr};
use denial_look::{INSET, Look, Tween, decelerate, ease_in, lerp, motion};
use denial_look_gpui::{
    Icon, control_fill, icon, keep_count, list_state, modal_layer, modal_sheet, solid,
};
use denial_packages::{CHANGED, Kind, Packages1Proxy, Plan};
use gpui::{
    Context, Div, EventEmitter, FontWeight, ListState, Stateful, Task, Window, div, list,
    prelude::*, px, relative,
};

use super::parts::{
    CHANGE_LINE, Face, Fill, ICON, button, change_line, secondary, size, size_change, stage_line,
};
use crate::service::{self, Event};

/// The sheet asks to be closed.
pub struct Closed;

enum State {
    Planning,
    /// The plan, with a note when it was made again.
    Ready(Plan, Option<&'static str>),
    /// Polkit asks for the password.
    SigningIn(Plan),
    Running {
        stage: String,
        package: String,
        percent: u32,
        current: u32,
        total: u32,
    },
    Done {
        ok: bool,
        text: String,
        changed: usize,
    },
    /// No plan: what the service said.
    Failed(String),
}

pub struct Sheet {
    pub look: Rc<Look>,
    proxy: Packages1Proxy<'static>,
    kind: Kind,
    names: Vec<String>,
    title: String,
    state: State,
    /// What pacman printed meanwhile.
    lines: Vec<String>,
    /// Another change runs.
    busy: bool,
    changes: ListState,
    motion: Motion,
    _task: Task<()>,
}

/// How a sheet comes and goes: it waits under the window's edge until what
/// it shows first was laid out, slides up at that height, follows its
/// contents' height as they change, and slides back down when closed,
/// `Closed` following. The kernel's sheet moves the same way.
pub struct Motion {
    /// When it opened.
    opened: Instant,
    /// Sliding up from under the window's edge, once what it shows first
    /// was laid out: before that it waits under the edge.
    rising: Option<Tween>,
    /// Sliding back down, since it was closed; `Closed` follows.
    leaving: Option<Tween>,
    closed: bool,
    /// The height its contents took when last laid out, 0 before that, and
    /// whether they were laid out with what it waits for (the plan).
    laid_out: Rc<Cell<(f32, bool)>>,
    /// The island's height going from one to the other, as what it shows
    /// arrives: a plan read after the sheet opened grows it.
    height: Option<(f32, f32, Tween)>,
}

impl EventEmitter<Closed> for Sheet {}

impl Sheet {
    /// A sheet that shows what `kind` of `names` does: `plan` when the
    /// window already has it, or what the service works out.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        look: Rc<Look>,
        proxy: Packages1Proxy<'static>,
        kind: Kind,
        names: Vec<String>,
        title: String,
        plan: Option<Plan>,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let changes = list_state(plan.as_ref().map_or(0, |plan| plan.changes.len()));
        let mut sheet = Sheet {
            look,
            proxy,
            kind,
            names,
            title,
            state: State::Planning,
            lines: Vec::new(),
            busy,
            changes,
            motion: Motion::new(),
            _task: Task::ready(()),
        };
        match plan {
            Some(plan) => sheet.state = State::Ready(plan, None),
            None => sheet.plan(None, cx),
        }
        sheet
    }

    /// The change is ours and runs: the sheet stays until it ends.
    fn ours(&self) -> bool {
        matches!(self.state, State::SigningIn(_) | State::Running { .. })
    }

    pub fn closable(&self) -> bool {
        !self.ours()
    }

    pub fn take(&mut self, event: &Event, cx: &mut Context<Self>) {
        match event {
            Event::Busy(busy) => {
                if self.busy == *busy {
                    return;
                }
                self.busy = *busy;
            }
            Event::Message(text) if self.ours() => self.lines.push(text.clone()),
            Event::Progress {
                stage,
                package,
                percent,
                current,
                total,
            } if self.ours() => {
                self.state = State::Running {
                    stage: stage.clone(),
                    package: package.clone(),
                    percent: *percent,
                    current: *current,
                    total: *total,
                };
            }
            Event::Finished { ok, text, changed } if self.ours() => {
                if !ok && text == CHANGED {
                    self.state = State::Planning;
                    self.lines.clear();
                    self.plan(
                        Some("The repositories changed. This is what the change does now."),
                        cx,
                    );
                } else {
                    self.state = State::Done {
                        ok: *ok,
                        text: text.clone(),
                        changed: changed.len(),
                    };
                }
            }
            _ => return,
        }
        cx.notify();
    }

    fn plan(&mut self, note: Option<&'static str>, cx: &mut Context<Self>) {
        let proxy = self.proxy.clone();
        let kind = self.kind;
        let names = self.names.clone();
        self._task = cx.spawn(async move |this, cx| {
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            // A plan made again follows the repositories as they are now.
            if note.is_some() {
                let _ = proxy.refresh().await;
            }
            let plan = proxy.plan(kind.as_str(), &names).await;
            let _ = this.update(cx, |sheet, cx| {
                if let Ok(plan) = &plan {
                    keep_count(&sheet.changes, plan.changes.len());
                }
                sheet.state = match plan {
                    Ok(plan) => State::Ready(plan, note),
                    Err(error) => State::Failed(service::said(&error)),
                };
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Runs the planned change: Polkit asks for the password first.
    fn apply(&mut self, cx: &mut Context<Self>) {
        let State::Ready(plan, _) = &self.state else {
            return;
        };
        let plan = plan.clone();
        let proxy = self.proxy.clone();
        let kind = self.kind;
        let names = self.names.clone();
        self.state = State::SigningIn(plan.clone());
        self._task = cx.spawn(async move |this, cx| {
            let applied = service::apply(&proxy, kind.as_str(), &names, &plan).await;
            let _ = this.update(cx, |sheet, cx| {
                match applied {
                    Ok(()) => {
                        if matches!(sheet.state, State::SigningIn(_)) {
                            sheet.state = State::Running {
                                stage: "refresh".into(),
                                package: String::new(),
                                percent: 0,
                                current: 0,
                                total: 0,
                            };
                        }
                    }
                    Err(error) if service::refused(&error) => {
                        sheet.state = State::Ready(plan, Some("Not signed in. Nothing changed."));
                    }
                    Err(error) => {
                        sheet.state = State::Done {
                            ok: false,
                            text: service::said(&error),
                            changed: 0,
                        };
                    }
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    /// The plan's changes, a line each, in a list no taller than `height`.
    fn change_list(&self, plan: &Plan, height: f32, cx: &mut Context<Self>) -> Div {
        let shown = (plan.changes.len() as f32 * CHANGE_LINE).min(height);
        div().h(px(shown)).child(
            list(
                self.changes.clone(),
                cx.processor(|sheet, ix: usize, _, _| {
                    let plan = match &sheet.state {
                        State::Ready(plan, _) | State::SigningIn(plan) => plan,
                        _ => return div().into_any_element(),
                    };
                    match plan.changes.get(ix) {
                        Some(change) => change_line(&sheet.look, change).into_any_element(),
                        None => div().into_any_element(),
                    }
                }),
            )
            .size_full(),
        )
    }

    /// Slides the sheet away; `Closed` follows once it is gone.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.motion.close(&self.look) {
            cx.emit(Closed);
        } else {
            cx.notify();
        }
    }
}

impl Motion {
    pub fn new() -> Motion {
        Motion {
            opened: Instant::now(),
            rising: None,
            leaving: None,
            closed: false,
            laid_out: Rc::new(Cell::new((0.0, false))),
            height: None,
        }
    }

    /// Starts sliding away. True when the sheet never rose, so `Closed`
    /// is due at once.
    pub fn close(&mut self, look: &Look) -> bool {
        // Still under the window's edge: nothing to slide down.
        if self.rising.is_none() {
            let due = !self.closed;
            self.closed = true;
            return due;
        }
        if self.leaving.is_none() {
            self.leaving = Some(look.tween(motion::IN));
        }
        false
    }

    /// Starts the slide up once the contents were laid out, so the sheet
    /// rises at the height it keeps; contents that take longer than
    /// `PLAN_WAIT` arrive while it shows that it works them out.
    fn rise(&mut self, look: &Look, now: Instant) {
        if self.rising.is_some() || self.leaving.is_some() {
            return;
        }
        let (laid_out, ready) = self.laid_out.get();
        let waited = now.duration_since(self.opened) >= PLAN_WAIT;
        if laid_out > 0.0 && (ready || waited) {
            self.rising = Some(look.tween(motion::SLIDE));
        }
    }

    /// The island's height now, None until its contents were laid out:
    /// it follows what they take, growing or shrinking on the decelerate
    /// curve, so contents that arrive late never make it jump.
    fn height(&mut self, look: &Look, now: Instant) -> Option<f32> {
        let (laid_out, _) = self.laid_out.get();
        if laid_out <= 0.0 {
            return None;
        }
        // Under the window's edge it takes its height at once.
        if self.rising.is_none() {
            self.height = None;
        }
        let shown = match &self.height {
            Some((from, to, tween)) => lerp(*from, *to, decelerate(tween.progress(now))),
            None => laid_out,
        };
        let target = self.height.as_ref().map(|(_, to, _)| *to);
        if target.is_none_or(|to| (to - laid_out).abs() > 0.5) {
            let tween = look.tween(motion::IN);
            self.height = Some((shown, laid_out, tween));
        }
        Some(shown)
    }

    /// How far the sheet is pushed down from its place, and how dark the
    /// window is under it, 0 to 1.
    fn travel(&self, height: f32, window_height: f32, now: Instant) -> (f32, f32) {
        // Below the window's edge: its height and its shadow, or the whole
        // window before it was laid out.
        let away = if height > 0.0 {
            height + INSET
        } else {
            window_height
        };
        match &self.leaving {
            Some(leaving) => {
                let t = ease_in(leaving.progress(now));
                (away * t, 1.0 - t)
            }
            None => {
                let t = self
                    .rising
                    .as_ref()
                    .map_or(0.0, |rising| decelerate(rising.progress(now)));
                (away * (1.0 - t), t)
            }
        }
    }

    fn moving(&self, now: Instant) -> bool {
        self.rising
            .as_ref()
            .is_none_or(|rising| rising.running(now))
            || self.leaving.is_some_and(|leaving| leaving.running(now))
            || self
                .height
                .as_ref()
                .is_some_and(|(_, _, tween)| tween.running(now))
    }

    /// `body` on the sheet's island over the dimmed window, where it is in
    /// its motion. `ready`: the contents are what it waited for. A tap on
    /// the dimmed window runs `dismiss` while the sheet is `closable`.
    #[allow(clippy::too_many_arguments)]
    pub fn frame<V: EventEmitter<Closed> + 'static>(
        &mut self,
        look: &Look,
        body: Div,
        ready: bool,
        closable: bool,
        window: &mut Window,
        cx: &mut Context<V>,
        dismiss: fn(&mut V, &mut Context<V>),
    ) -> Div {
        let height = f32::from(window.viewport_size().height);
        let now = Instant::now();
        self.rise(look, now);
        let shown = self.height(look, now);
        let (down, shade) = self.travel(shown.unwrap_or(0.0), height, now);
        if self.leaving.is_some_and(|leaving| !leaving.running(now)) && !self.closed {
            self.closed = true;
            cx.defer_in(window, |_, _, cx| cx.emit(Closed));
        }
        denial_look_gpui::motion::drive(window, self.moving(now));
        let laid_out = self.laid_out.clone();
        let island = modal_sheet(look)
            .on_children_prepainted(move |bounds, _, _| {
                if let Some(bounds) = bounds.first() {
                    laid_out.set((f32::from(bounds.size.height), ready));
                }
            })
            .when_some(shown, |island, shown| island.h(px(shown)).overflow_hidden())
            .relative()
            .top(px(down))
            .id("sheet")
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(body);
        modal_layer(motion::DIM_ALPHA * shade)
            .flex()
            .flex_col()
            .justify_end()
            .child(div().id("dim").absolute().inset_0().when(closable, |dim| {
                dim.on_click(cx.listener(move |view, _, _, cx| dismiss(view, cx)))
            }))
            .child(island)
    }
}

impl Render for Sheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look.clone();
        let height = f32::from(window.viewport_size().height);
        let closable = self.closable();
        // What the island shows, at the height it takes.
        let mut body = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(18.))
            .pt(px(18.))
            // The sheet runs under the gesture zone.
            .pb(px(14. + GESTURE_INSET))
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title.clone()),
            );
        let mut buttons: Vec<Stateful<Div>> = Vec::new();
        match &self.state {
            State::Planning => {
                body = body.child(
                    div()
                        .text_color(secondary(&look))
                        .child(tr("Working out what changes")),
                );
            }
            State::Failed(text) => {
                body = body.child(
                    div()
                        .text_color(solid(look.palette.error))
                        .child(text.clone()),
                );
            }
            State::Ready(plan, _) | State::SigningIn(plan) => {
                let note = match &self.state {
                    State::Ready(_, note) => *note,
                    _ => None,
                };
                body = body.children(
                    note.map(|note| div().text_color(solid(look.palette.error)).child(tr(note))),
                );
                if plan.changes.is_empty() {
                    body = body.child(
                        div()
                            .text_color(secondary(&look))
                            .child(tr("Nothing to change")),
                    );
                } else {
                    body = body
                        .child(div().text_color(secondary(&look)).child(fill(
                            "{count} packages · {download} to download · {size} on disk",
                            &[
                                ("count", &plan.changes.len().to_string()),
                                ("download", &size(plan.download)),
                                ("size", &size_change(plan.size_change)),
                            ],
                        )))
                        .child(self.change_list(plan, (height * 0.45).max(120.), cx));
                }
                if matches!(self.state, State::SigningIn(_)) {
                    body = body.child(
                        div()
                            .text_color(secondary(&look))
                            .child(tr("Waiting for your password")),
                    );
                } else if !plan.changes.is_empty() {
                    let (label, fill_kind) = match self.kind {
                        Kind::Remove => (tr("Remove"), Fill::Destructive),
                        Kind::Install => (tr("Install"), Fill::Accent),
                        Kind::Upgrade => (tr("Update"), Fill::Accent),
                    };
                    buttons.push(button(
                        &look,
                        "apply",
                        Face::Label(label),
                        fill_kind,
                        !self.busy,
                        cx,
                        |sheet, _, cx| sheet.apply(cx),
                    ));
                }
            }
            State::Running {
                stage,
                package,
                percent,
                current,
                total,
            } => {
                let count = (*total > 0).then(|| {
                    fill(
                        "{current} of {total}",
                        &[
                            ("current", &current.to_string()),
                            ("total", &total.to_string()),
                        ],
                    )
                });
                body = body
                    .child(div().truncate().child(stage_line(stage, package)))
                    .child(
                        div()
                            .h(px(6.))
                            .w_full()
                            .rounded_full()
                            .bg(control_fill(&look))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative((*percent).min(100) as f32 / 100.0))
                                    .rounded_full()
                                    .bg(solid(look.accent)),
                            ),
                    )
                    .children(count.map(|count| {
                        div()
                            .text_size(px(13.))
                            .text_color(secondary(&look))
                            .child(count)
                    }))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(secondary(&look))
                            .child(tr("The change finishes even if you close Packages")),
                    );
            }
            State::Done { ok, text, changed } => {
                let line = if *ok {
                    fill(
                        "{count} packages changed",
                        &[("count", &changed.to_string())],
                    )
                } else {
                    text.clone()
                };
                let ink = if *ok {
                    look.palette.foreground
                } else {
                    look.palette.error
                };
                body = body
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon(
                                if *ok { Icon::Delivered } else { Icon::Alert },
                                px(ICON),
                                solid(ink),
                            ))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(if *ok {
                                tr("Done")
                            } else {
                                tr("The change failed")
                            })),
                    )
                    .child(div().text_color(secondary(&look)).child(line));
            }
        }
        if !self.lines.is_empty() {
            // The last lines pacman printed; the change has them all. After a
            // failure whole: why a download failed is at a line's end.
            let failed = matches!(self.state, State::Done { ok: false, .. });
            let from = self.lines.len().saturating_sub(LINES_SHOWN);
            body = body.child(
                div()
                    .text_size(px(12.))
                    .text_color(secondary(&look))
                    .children(
                        self.lines[from..]
                            .iter()
                            .map(|line| div().when(!failed, Div::truncate).child(line.clone())),
                    ),
            );
        }
        if closable {
            let label = if matches!(self.state, State::Done { .. }) {
                tr("Close")
            } else {
                tr("Cancel")
            };
            buttons.insert(
                0,
                button(
                    &look,
                    "close",
                    Face::Label(label),
                    Fill::Control,
                    true,
                    cx,
                    |sheet, _, cx| sheet.close(cx),
                ),
            );
        }
        if !buttons.is_empty() {
            body = body.child(
                div()
                    .pt(px(6.))
                    .flex()
                    .justify_end()
                    .gap(px(INSET))
                    .children(buttons),
            );
        }
        let planned = !matches!(self.state, State::Planning);
        let look = self.look.clone();
        self.motion
            .frame(&look, body, planned, closable, window, cx, |sheet, cx| {
                sheet.close(cx)
            })
    }
}

/// How long a sheet waits under the window's edge for its plan before it
/// rises without it.
const PLAN_WAIT: std::time::Duration = std::time::Duration::from_millis(150);

/// pacman's lines the sheet shows, the last ones.
const LINES_SHOWN: usize = 4;
