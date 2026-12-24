//! Dedicated Timers GPUI entity.
//!
//! Ticks at 200 ms ONLY while at least one daemon-backed countdown timer is
//! running; zero redraws while idle or paused. Starting, pausing, resuming,
//! adding a minute, resetting, and deleting are emitted up to `Clock` so
//! `denial-clockd` owns every timer and arms `s2idle` hardware RTC wake.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use denial_clock::model::{AlarmTone, BuiltInTone, TimerEntry};
use denial_clock::schedule::{format_duration_ms, format_time, now_epoch_ms};
use denial_clock::tz::local_datetime;
use denial_look::mobile::{CONTENT_EDGE, ISLAND_GAP, TOUCH};
use denial_look::words::{fill, tr};
use denial_look::{Look, Tween, ease_out_cubic, lerp, lerp_rgb, motion as look_motion};
use denial_look_gpui::input::{TextInput, press_anywhere};
use denial_look_gpui::{
    Icon, Item, control_fill, control_radius, island, island_list, keep_count, list_state, motion,
    solid,
};
use gpui::{
    Context, Entity, EventEmitter, FontWeight, ListState, SharedString, Task, Window, canvas, div,
    prelude::*, px,
};

use super::parts::{ButtonTone, Glyph, icon_button, ink, secondary, text_button};
use crate::assets::ClockIcon;
use crate::draw;
use crate::haptics::Haptics;

pub enum TimerEvent {
    Start {
        label: String,
        duration_ms: u64,
        tone: AlarmTone,
        vibrate: bool,
    },
    Pause(String),
    Resume(String),
    Reset(String),
    AddMinute(String),
    Delete(String),
}

const PRESETS: [(&str, u64); 6] = [
    ("1 min", 60),
    ("3 min", 3 * 60),
    ("5 min", 5 * 60),
    ("10 min", 10 * 60),
    ("15 min", 15 * 60),
    ("30 min", 30 * 60),
];

pub struct TimersView {
    pub look: Rc<Look>,
    pub wide: bool,
    pub twenty_four: bool,
    pub top_pad: f32,
    pub bottom_pad: f32,
    haptics: Haptics,
    timers: Vec<TimerEntry>,
    appear: HashMap<String, Tween>,
    list: ListState,
    hours: u8,
    minutes: u8,
    seconds: u8,
    label_input: Entity<TextInput>,
    ticker: Option<Task<()>>,
}

impl EventEmitter<TimerEvent> for TimersView {}

impl TimersView {
    pub fn new(
        look: Rc<Look>,
        twenty_four: bool,
        haptics: Haptics,
        cx: &mut Context<Self>,
    ) -> Self {
        let label_input = cx.new(|cx| TextInput::new(tr("Timer label (optional)"), &look, 1, cx));
        Self {
            look,
            wide: false,
            twenty_four,
            top_pad: 0.0,
            bottom_pad: 0.0,
            haptics,
            timers: Vec::new(),
            appear: HashMap::new(),
            list: list_state(1),
            hours: 0,
            minutes: 5,
            seconds: 0,
            label_input,
            ticker: None,
        }
    }

    pub fn restyle(&mut self, look: Rc<Look>, twenty_four: bool, cx: &mut Context<Self>) {
        self.label_input
            .update(cx, |input, cx| input.restyle(&look, cx));
        self.look = look;
        self.twenty_four = twenty_four;
        cx.notify();
    }

    pub fn set_timers(&mut self, timers: Vec<TimerEntry>, cx: &mut Context<Self>) {
        if self.timers == timers {
            return;
        }
        let had_any = !self.timers.is_empty();
        for timer in &timers {
            if had_any && !self.timers.iter().any(|old| old.id == timer.id) {
                self.appear
                    .insert(timer.id.clone(), self.look.tween(look_motion::NEW_MESSAGE));
            }
        }
        self.appear
            .retain(|id, _| timers.iter().any(|t| &t.id == id));
        let any_running = timers.iter().any(|t| t.running);
        self.timers = timers;
        // Item 0..timers.len() are active timers; last item is the creator card.
        keep_count(&self.list, self.timers.len() + 1);
        if any_running {
            if self.ticker.is_none() {
                self.start_ticker(cx);
            }
        } else {
            self.ticker = None;
        }
        cx.notify();
    }

    fn start_ticker(&mut self, cx: &mut Context<Self>) {
        self.ticker = Some(cx.spawn(async |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let keep = this
                    .update(cx, |view, cx| {
                        let any = view.timers.iter().any(|t| t.running);
                        if any {
                            cx.notify();
                        }
                        any
                    })
                    .unwrap_or(false);
                if !keep {
                    return;
                }
            }
        }));
    }

    fn adjust_hours(&mut self, delta: i32, cx: &mut Context<Self>) {
        self.haptics.tick();
        self.hours = (self.hours as i32 + delta).rem_euclid(24) as u8;
        cx.notify();
    }

    fn adjust_minutes(&mut self, delta: i32, cx: &mut Context<Self>) {
        self.haptics.tick();
        self.minutes = (self.minutes as i32 + delta).rem_euclid(60) as u8;
        cx.notify();
    }

    fn adjust_seconds(&mut self, delta: i32, cx: &mut Context<Self>) {
        self.haptics.tick();
        self.seconds = (self.seconds as i32 + delta).rem_euclid(60) as u8;
        cx.notify();
    }

    fn apply_preset(&mut self, secs: u64, cx: &mut Context<Self>) {
        self.haptics.tick();
        self.hours = ((secs / 3600) % 24) as u8;
        self.minutes = ((secs % 3600) / 60) as u8;
        self.seconds = (secs % 60) as u8;
        cx.notify();
    }

    fn submit_new(&mut self, cx: &mut Context<Self>) {
        let total_secs =
            u64::from(self.hours) * 3600 + u64::from(self.minutes) * 60 + u64::from(self.seconds);
        if total_secs == 0 {
            return;
        }
        self.haptics.click();
        let label = self.label_input.read(cx).text().trim().to_owned();
        self.label_input.update(cx, |input, cx| input.clear(cx));
        cx.emit(TimerEvent::Start {
            label,
            duration_ms: total_secs * 1000,
            tone: AlarmTone::BuiltIn(BuiltInTone::Chime),
            vibrate: true,
        });
    }

    fn timer_card(&self, timer: &TimerEntry, now: Instant, cx: &mut Context<Self>) -> gpui::Div {
        let look = self.look.clone();
        let appear = self
            .appear
            .get(&timer.id)
            .map_or(1.0, |tween| ease_out_cubic(tween.progress(now)));
        let now_ms = now_epoch_ms();
        let rem_ms = timer.remaining_at(now_ms);
        let frac = timer.progress_at(now_ms);
        let running = timer.running;
        let draw_ink = ink(&look);
        let time_text = format_duration_ms(rem_ms);

        let end_note = if running {
            timer.end_epoch_ms.map(|end_ms| {
                let dt = local_datetime(end_ms / 1000);
                fill(
                    "Ends at {time}",
                    &[("time", &format_time(dt.hour, dt.minute, self.twenty_four))],
                )
            })
        } else {
            Some(tr("Pause").to_owned())
        };

        let id_toggle = timer.id.clone();
        let id_plus = timer.id.clone();
        let id_reset = timer.id.clone();
        let id_del = timer.id.clone();

        let ring = div()
            .relative()
            .size(px(112.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        draw::timer_ring(bounds, frac, running, draw_ink, window);
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .text_size(px(if rem_ms >= 3_600_000 { 16. } else { 20. }))
                    .font_weight(FontWeight::BOLD)
                    .text_color(solid(look.palette.foreground))
                    .child(time_text),
            );

        let title = if timer.label.is_empty() {
            format_duration_ms(timer.duration_ms)
        } else {
            timer.label.clone()
        };

        let actions = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(8.))
            .child(icon_button(
                SharedString::from(format!("timer-toggle-{}", timer.id)),
                &look,
                if running {
                    Glyph::Std(Icon::Hold)
                } else {
                    Glyph::Clock(ClockIcon::Play)
                },
                ButtonTone::Accent,
                true,
                self.wide,
                cx,
                move |this, _, cx| {
                    this.haptics.click();
                    if running {
                        cx.emit(TimerEvent::Pause(id_toggle.clone()));
                    } else {
                        cx.emit(TimerEvent::Resume(id_toggle.clone()));
                    }
                },
            ))
            .child(text_button(
                SharedString::from(format!("timer-plus-{}", timer.id)),
                &look,
                tr("+1 min"),
                ButtonTone::Control,
                true,
                self.wide,
                cx,
                move |this, _, cx| {
                    this.haptics.tick();
                    cx.emit(TimerEvent::AddMinute(id_plus.clone()));
                },
            ))
            .child(icon_button(
                SharedString::from(format!("timer-reset-{}", timer.id)),
                &look,
                Glyph::Std(Icon::Retry),
                ButtonTone::Control,
                true,
                self.wide,
                cx,
                move |this, _, cx| {
                    this.haptics.tick();
                    cx.emit(TimerEvent::Reset(id_reset.clone()));
                },
            ))
            .child(icon_button(
                SharedString::from(format!("timer-del-{}", timer.id)),
                &look,
                Glyph::Std(Icon::Delete),
                ButtonTone::Clear,
                true,
                self.wide,
                cx,
                move |this, _, cx| {
                    this.haptics.tick();
                    cx.emit(TimerEvent::Delete(id_del.clone()));
                },
            ));

        div()
            .relative()
            .top(px(look_motion::NEW_MESSAGE_RISE * (1.0 - appear)))
            .opacity(appear)
            .child(
                island(&look)
                    .p(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(ring)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .text_color(solid(look.palette.foreground))
                                    .child(title),
                            )
                            .children(end_note.map(|note| {
                                div()
                                    .text_size(px(13.))
                                    .text_color(secondary(&look))
                                    .child(note)
                            }))
                            .child(div().pt(px(4.)).child(actions)),
                    ),
            )
    }

    fn stepper_col(
        &self,
        id_prefix: &'static str,
        label: &'static str,
        value: u8,
        on_inc: fn(&mut Self, i32, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let look = self.look.clone();
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(secondary(&look))
                    .child(tr(label)),
            )
            .child(icon_button(
                (id_prefix, 1u32),
                &look,
                Glyph::Std(Icon::Plus),
                ButtonTone::Control,
                false,
                self.wide,
                cx,
                move |this, _, cx| on_inc(this, 1, cx),
            ))
            .child(
                div()
                    .text_size(px(32.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(solid(look.palette.foreground))
                    .child(format!("{value:02}")),
            )
            .child(icon_button(
                (id_prefix, 2u32),
                &look,
                Glyph::Std(Icon::Minus),
                ButtonTone::Control,
                false,
                self.wide,
                cx,
                move |this, _, cx| on_inc(this, -1, cx),
            ))
    }

    fn creator_card(&self, cx: &mut Context<Self>) -> gpui::Div {
        let look = self.look.clone();
        let can_start = self.hours > 0 || self.minutes > 0 || self.seconds > 0;
        let current_secs =
            u64::from(self.hours) * 3600 + u64::from(self.minutes) * 60 + u64::from(self.seconds);

        let mut presets = div().flex().flex_wrap().gap(px(8.));
        let pill_h = if self.wide { 34.0 } else { 40.0 };
        let ctrl = control_fill(&look);
        let accent = look.accent;
        let on_accent = look.on_accent;
        let fg = look.palette.foreground;
        for (label, secs) in PRESETS {
            let selected = current_secs == secs;
            let pill = motion::eased(("preset-fill", secs), &look, selected, move |t| {
                let a = ctrl.to_rgb();
                let b = solid(accent).to_rgb();
                let bg: gpui::Hsla = gpui::Rgba {
                    r: lerp(a.r, b.r, t),
                    g: lerp(a.g, b.g, t),
                    b: lerp(a.b, b.b, t),
                    a: lerp(a.a, b.a, t),
                }
                .into();
                div()
                    .h(px(pill_h))
                    .px(px(14.))
                    .rounded_full()
                    .bg(bg)
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(solid(lerp_rgb(fg, on_accent, t)))
                    .flex()
                    .items_center()
                    .child(label)
            });
            presets = presets.child(
                div()
                    .id(("preset", secs))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.apply_preset(secs, cx);
                    }))
                    .child(pill),
            );
        }

        island(&look)
            .p(px(18.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(solid(look.palette.foreground))
                    .child(tr("New timer")),
            )
            .child(presets)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .child(self.stepper_col("t-hr", "Hours", self.hours, Self::adjust_hours, cx))
                    .child(
                        div()
                            .pt(px(14.))
                            .text_size(px(28.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(secondary(&look))
                            .child(":"),
                    )
                    .child(self.stepper_col(
                        "t-min",
                        "Minutes",
                        self.minutes,
                        Self::adjust_minutes,
                        cx,
                    ))
                    .child(
                        div()
                            .pt(px(14.))
                            .text_size(px(28.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(secondary(&look))
                            .child(":"),
                    )
                    .child(self.stepper_col(
                        "t-sec",
                        "Seconds",
                        self.seconds,
                        Self::adjust_seconds,
                        cx,
                    )),
            )
            .child(
                press_anywhere(div(), &self.label_input)
                    .h(px(TOUCH))
                    .px(px(14.))
                    .rounded(control_radius(&look))
                    .bg(control_fill(&look))
                    .flex()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(self.label_input.clone())),
            )
            .child(
                text_button(
                    "timer-start",
                    &look,
                    tr("Start"),
                    ButtonTone::Accent,
                    can_start,
                    self.wide,
                    cx,
                    |this, _, cx| this.submit_new(cx),
                )
                .w_full(),
            )
    }
}

impl Render for TimersView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        self.appear.retain(|_, tween| tween.running(now));
        motion::drive(window, !self.appear.is_empty());

        let look = self.look.clone();
        if self.wide {
            let left = div()
                .w(px(330.))
                .flex_none()
                .pt(px(self.top_pad))
                .pl(px(CONTENT_EDGE))
                .child(self.creator_card(cx));
            let right = div().flex_1().min_w_0().h_full().child(island_list(
                &self.list,
                &look,
                self.top_pad,
                self.bottom_pad,
                cx,
                move |view, ix, _, cx| match view.timers.get(ix) {
                    Some(timer) => Item::apart(view.timer_card(timer, now, cx)),
                    None => Item::None,
                },
            ));
            return div()
                .size_full()
                .flex()
                .gap(px(ISLAND_GAP))
                .child(left)
                .child(right);
        }

        div().size_full().child(island_list(
            &self.list,
            &look,
            self.top_pad,
            self.bottom_pad,
            cx,
            move |view, ix, _, cx| {
                if let Some(timer) = view.timers.get(ix) {
                    Item::apart(view.timer_card(timer, now, cx))
                } else if ix == view.timers.len() {
                    Item::apart(view.creator_card(cx))
                } else {
                    Item::None
                }
            },
        ))
    }
}
