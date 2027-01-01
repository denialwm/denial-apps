//! Full-screen ringing alert view for alarms and finished timers.
//!
//! Works over the mobile lock screen when Denial shows Clock above the lock
//! layer, and full-window on desktop. Owns its own entity so the subtle
//! breathing pulse animation only redraws this view.

use std::rc::Rc;
use std::time::Instant;

use denial_clock::model::{AlertKind, RingingAlert};
use denial_clock::schedule::{format_time, now_epoch_secs};
use denial_clock::tz::local_datetime;
use denial_look::mobile::{GESTURE_INSET, TOUCH};
use denial_look::words::{fill, tr};
use denial_look::{Look, Tween, decelerate, motion as look_motion, palette};
use denial_look_gpui::{Icon, backing, control_fill, icon, island, motion, solid};
use gpui::{Context, EventEmitter, FontWeight, Window, canvas, div, prelude::*, px};

use super::parts::ink;
use crate::draw;

pub enum RingingEvent {
    Snooze(String),
    AddMinute(String),
    Dismiss(String),
    DismissAll,
}

pub struct RingingView {
    pub look: Rc<Look>,
    pub twenty_four: bool,
    pub locked: bool,
    pub status_top: f32,
    pub alerts: Vec<RingingAlert>,
    started: Instant,
    entered: Tween,
}

impl EventEmitter<RingingEvent> for RingingView {}

impl RingingView {
    pub fn new(look: Rc<Look>, twenty_four: bool) -> Self {
        let entered = look.tween(look_motion::IN);
        Self {
            look,
            twenty_four,
            locked: false,
            status_top: 0.0,
            alerts: Vec::new(),
            started: Instant::now(),
            entered,
        }
    }

    pub fn set_alerts(&mut self, alerts: Vec<RingingAlert>, cx: &mut Context<Self>) {
        if self.alerts != alerts {
            if self.alerts.is_empty() && !alerts.is_empty() {
                self.started = Instant::now();
                self.entered = self.look.tween(look_motion::IN);
            }
            self.alerts = alerts;
            cx.notify();
        }
    }
}

impl Render for RingingView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look.clone();
        let Some(alert) = self.alerts.first().cloned() else {
            return div().size_full();
        };

        let now_instant = Instant::now();
        let animated = !look.reduced_motion();
        let elapsed = self.started.elapsed().as_secs_f32();
        let phase = if animated {
            (elapsed / 2.6).fract()
        } else {
            0.35
        };
        let enter = decelerate(self.entered.progress(now_instant));
        let rise = look_motion::IN_RISE * (1.0 - enter);
        motion::drive(window, animated || self.entered.running(now_instant));

        let now = local_datetime(now_epoch_secs());
        let big_time = match alert.kind {
            AlertKind::Alarm => format_time(alert.hour, alert.minute, self.twenty_four),
            AlertKind::Timer => format_time(now.hour, now.minute, self.twenty_four),
        };
        let title: String = match alert.kind {
            AlertKind::Alarm => {
                if alert.label.is_empty() {
                    tr("Alarm").to_owned()
                } else {
                    alert.label.clone()
                }
            }
            AlertKind::Timer => {
                if alert.label.is_empty() {
                    tr("Timer finished").to_owned()
                } else {
                    format!("{} · {}", tr("Timer finished"), alert.label)
                }
            }
        };
        let glyph = match alert.kind {
            AlertKind::Alarm => Icon::Bell,
            AlertKind::Timer => Icon::Timer,
        };

        let draw_ink = ink(&look);
        let id_primary = alert.id.clone();
        let id_dismiss = alert.id.clone();
        let extra_count = self.alerts.len().saturating_sub(1);

        let snooze_label = match alert.kind {
            AlertKind::Alarm => fill(
                "Snooze ({min} min)",
                &[("min", &alert.snooze_minutes.max(1).to_string())],
            ),
            AlertKind::Timer => tr("+1 min").to_owned(),
        };

        let primary_action = div()
            .id("ringing-snooze")
            .w_full()
            .max_w(px(340.))
            .h(px(62.))
            .rounded_full()
            .bg(control_fill(&look))
            .border_1()
            .border_color(solid(look.palette.foreground).opacity(0.14))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(18.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(solid(look.palette.foreground))
            .cursor_pointer()
            .active(|s| s.opacity(0.75))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                match alert.kind {
                    AlertKind::Alarm => cx.emit(RingingEvent::Snooze(id_primary.clone())),
                    AlertKind::Timer => cx.emit(RingingEvent::AddMinute(id_primary.clone())),
                }
            }))
            .child(snooze_label);

        let dismiss_action = div()
            .id("ringing-dismiss")
            .w_full()
            .max_w(px(340.))
            .h(px(66.))
            .rounded_full()
            .bg(solid(look.accent))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(19.))
            .font_weight(FontWeight::BOLD)
            .text_color(solid(look.on_accent))
            .cursor_pointer()
            .active(|s| s.opacity(0.8))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(RingingEvent::Dismiss(id_dismiss.clone()));
            }))
            .child(tr("Dismiss"));

        let dismiss_all = (extra_count > 0).then(|| {
            div()
                .id("ringing-dismiss-all")
                .h(px(TOUCH))
                .px(px(20.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(solid(palette::DESTRUCTIVE))
                .cursor_pointer()
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(RingingEvent::DismissAll);
                }))
                .child(format!("{} (+{extra_count})", tr("Dismiss all")))
        });

        div()
            .size_full()
            .relative()
            .bg(backing(&look))
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .pt(px(self.status_top + 36.))
            .pb(px(GESTURE_INSET + 28.))
            .px(px(24.))
            .child(
                // Ambient breathing wave rings behind the clock readout.
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                draw::ringing_waves(bounds, phase, draw_ink, window);
                            },
                        )
                        .size(px(420.)),
                    ),
            )
            .child(
                // Top badge.
                div()
                    .relative()
                    .top(px(-rise))
                    .opacity(enter)
                    .child(
                        island(&look)
                            .px(px(18.))
                            .py(px(10.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(icon(glyph, px(20.), solid(look.accent_text)))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(solid(look.palette.foreground))
                                    .child(title),
                            ),
                    ),
            )
            .child(
                // Center huge time display.
                div()
                    .relative()
                    .top(px(rise * 0.6))
                    .opacity(enter)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(76.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(solid(look.palette.foreground))
                            .child(big_time),
                    )
                    .child(
                        div()
                            .text_size(px(16.))
                            .text_color(solid(look.palette.secondary))
                            .child(format!(
                                "{}, {} {}",
                                now.weekday_name(),
                                now.month_short(),
                                now.day
                            )),
                    ),
            )
            .child(
                // Bottom action stack.
                div()
                    .relative()
                    .top(px(look_motion::BOTTOM_TRAVEL * (1.0 - enter)))
                    .opacity(enter)
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(14.))
                    .child(primary_action)
                    .child(dismiss_action)
                    .children(dismiss_all),
            )
    }
}
