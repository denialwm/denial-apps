//! Dedicated Stopwatch GPUI entity.
//!
//! Only ticks while actively running (~30 Hz for centiseconds + sweep hand),
//! emitting zero frames while paused or reset. Recorded laps render in a
//! virtual `island_list` highlighting fastest and slowest splits.

use std::rc::Rc;
use std::time::{Duration, Instant};

use denial_clock::schedule::format_stopwatch_ms;
use denial_look::mobile::{CONTENT_EDGE, ISLAND_GAP, TOUCH};
use denial_look::words::{fill, tr};
use denial_look::{Look, Tween, ease_out_cubic, motion as look_motion};
use denial_look_gpui::{
    Icon, Item, Segment, island, island_list, keep_count, list_state, motion, solid,
};
use gpui::{Context, FontWeight, ListState, Task, Window, canvas, div, prelude::*, px};

use super::parts::{ButtonTone, Glyph, icon_button, ink, secondary, text_button};
use crate::assets::ClockIcon;
use crate::draw;
use crate::haptics::Haptics;

struct LapEntry {
    number: usize,
    split_ms: u64,
    split_text: String,
    total_text: String,
    appear: Option<Tween>,
}

pub struct StopwatchView {
    pub look: Rc<Look>,
    pub wide: bool,
    pub top_pad: f32,
    pub bottom_pad: f32,
    haptics: Haptics,
    accumulated_ms: u64,
    started: Option<Instant>,
    laps: Vec<LapEntry>,
    fastest_idx: Option<usize>,
    slowest_idx: Option<usize>,
    lap_list: ListState,
    ticker: Option<Task<()>>,
}

impl StopwatchView {
    pub fn new(look: Rc<Look>, haptics: Haptics) -> Self {
        Self {
            look,
            wide: false,
            top_pad: 0.0,
            bottom_pad: 0.0,
            haptics,
            accumulated_ms: 0,
            started: None,
            laps: Vec::new(),
            fastest_idx: None,
            slowest_idx: None,
            lap_list: list_state(0),
            ticker: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.started.is_some()
    }

    pub fn elapsed_ms(&self) -> u64 {
        let live = self.started.map_or(0, |s| s.elapsed().as_millis() as u64);
        self.accumulated_ms.saturating_add(live)
    }

    pub fn toggle_run(&mut self, cx: &mut Context<Self>) {
        self.haptics.click();
        if let Some(started) = self.started.take() {
            self.accumulated_ms = self
                .accumulated_ms
                .saturating_add(started.elapsed().as_millis() as u64);
            self.ticker = None;
        } else {
            self.started = Some(Instant::now());
            self.start_ticker(cx);
        }
        cx.notify();
    }

    pub fn record_lap(&mut self, cx: &mut Context<Self>) {
        if self.started.is_none() {
            return;
        }
        self.haptics.tick();
        let total = self.elapsed_ms();
        let prev_total: u64 = self.laps.iter().map(|l| l.split_ms).sum();
        let split = total.saturating_sub(prev_total);
        let number = self.laps.len() + 1;
        // Newest lap first in display order.
        self.laps.insert(
            0,
            LapEntry {
                number,
                split_ms: split,
                split_text: format_stopwatch_ms(split),
                total_text: format_stopwatch_ms(total),
                appear: Some(self.look.tween(look_motion::NEW_MESSAGE)),
            },
        );
        self.recompute_extrema();
        keep_count(&self.lap_list, self.laps.len());
        cx.notify();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        if self.accumulated_ms == 0 && self.laps.is_empty() && self.started.is_none() {
            return;
        }
        self.haptics.tick();
        self.started = None;
        self.ticker = None;
        self.accumulated_ms = 0;
        self.laps.clear();
        self.fastest_idx = None;
        self.slowest_idx = None;
        keep_count(&self.lap_list, 0);
        cx.notify();
    }

    fn recompute_extrema(&mut self) {
        if self.laps.len() < 2 {
            self.fastest_idx = None;
            self.slowest_idx = None;
            return;
        }
        let mut fast = 0usize;
        let mut slow = 0usize;
        for (i, lap) in self.laps.iter().enumerate() {
            if lap.split_ms < self.laps[fast].split_ms {
                fast = i;
            }
            if lap.split_ms > self.laps[slow].split_ms {
                slow = i;
            }
        }
        if fast == slow {
            self.fastest_idx = None;
            self.slowest_idx = None;
        } else {
            self.fastest_idx = Some(fast);
            self.slowest_idx = Some(slow);
        }
    }

    fn start_ticker(&mut self, cx: &mut Context<Self>) {
        self.ticker = Some(cx.spawn(async |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(33))
                    .await;
                let keep = this
                    .update(cx, |view, cx| {
                        if view.started.is_some() {
                            cx.notify();
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if !keep {
                    return;
                }
            }
        }));
    }

    fn dial_card(&self, elapsed: u64, cx: &mut Context<Self>) -> gpui::Div {
        let look = self.look.clone();
        let running = self.is_running();
        let draw_ink = ink(&look);
        let dial_size = if self.wide { 248.0 } else { 228.0 };
        let readout = format_stopwatch_ms(elapsed);
        let can_reset = !running && (elapsed > 0 || !self.laps.is_empty());

        let dial = div()
            .relative()
            .size(px(dial_size))
            .flex()
            .items_center()
            .justify_center()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        draw::stopwatch_dial(bounds, elapsed, running, draw_ink, window);
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .text_size(px(if elapsed >= 3_600_000 { 30. } else { 38. }))
                    .font_weight(FontWeight::BOLD)
                    .text_color(solid(look.palette.foreground))
                    .child(readout),
            );

        let controls = div()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(14.))
            .child(if running {
                text_button(
                    "sw-lap",
                    &look,
                    tr("Lap"),
                    ButtonTone::Control,
                    true,
                    self.wide,
                    cx,
                    |this, _, cx| this.record_lap(cx),
                )
            } else {
                icon_button(
                    "sw-reset",
                    &look,
                    Glyph::Std(Icon::Retry),
                    ButtonTone::Control,
                    true,
                    self.wide,
                    cx,
                    |this, _, cx| {
                        if !this.is_running() {
                            this.reset(cx);
                        }
                    },
                )
                .when(!can_reset, |el| el.opacity(0.35))
            })
            .child(
                div()
                    .id("sw-toggle")
                    .min_w(px(128.))
                    .h(px(if self.wide { 46. } else { TOUCH + 4. }))
                    .px(px(24.))
                    .rounded_full()
                    .bg(solid(look.accent))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(solid(look.on_accent))
                    .cursor_pointer()
                    .active(|s| s.opacity(0.84))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_run(cx);
                    }))
                    .child(super::parts::render_glyph(
                        if running {
                            Glyph::Std(Icon::Hold)
                        } else {
                            Glyph::Clock(ClockIcon::Play)
                        },
                        18.0,
                        solid(look.on_accent),
                    ))
                    .child(if running {
                        tr("Pause")
                    } else if elapsed > 0 {
                        tr("Resume")
                    } else {
                        tr("Start")
                    }),
            );

        island(&look)
            .p(px(22.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(18.))
            .child(dial)
            .child(controls)
    }

    fn lap_row(&self, ix: usize, now: Instant) -> Item {
        let Some(lap) = self.laps.get(ix) else {
            return Item::None;
        };
        let look = &self.look;
        let appear = lap
            .appear
            .map_or(1.0, |tween| ease_out_cubic(tween.progress(now)));
        let badge = if self.fastest_idx == Some(ix) {
            Some((tr("Fastest"), solid(look.palette.success)))
        } else if self.slowest_idx == Some(ix) {
            Some((tr("Slowest"), solid(look.palette.error)))
        } else {
            None
        };
        let row = div()
            .relative()
            .top(px(-look_motion::NEW_MESSAGE_RISE * 0.6 * (1.0 - appear)))
            .opacity(appear)
            .px(px(16.))
            .py(px(12.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(solid(look.palette.foreground))
                            .child(fill("Lap {n}", &[("n", &lap.number.to_string())])),
                    )
                    .children(badge.map(|(text, col)| {
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(col)
                            .child(text)
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(secondary(look))
                            .child(format!("+{}", lap.split_text)),
                    )
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(solid(look.palette.foreground))
                            .child(lap.total_text.clone()),
                    ),
            );
        Item::row(Segment::at(ix, self.laps.len()), Some(16.0), row)
    }
}

impl Render for StopwatchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let mut animating_laps = false;
        for lap in &mut self.laps {
            if let Some(tween) = lap.appear {
                if tween.running(now) {
                    animating_laps = true;
                } else {
                    lap.appear = None;
                }
            }
        }
        motion::drive(window, animating_laps);

        let elapsed = self.elapsed_ms();
        let look = self.look.clone();

        if self.wide {
            let left = div()
                .w(px(320.))
                .flex_none()
                .flex()
                .flex_col()
                .pt(px(self.top_pad))
                .pl(px(CONTENT_EDGE))
                .child(self.dial_card(elapsed, cx));

            let right = div().flex_1().min_w_0().h_full().child(island_list(
                &self.lap_list,
                &look,
                self.top_pad,
                self.bottom_pad,
                cx,
                move |view, ix, _, _| view.lap_row(ix, now),
            ));

            return div()
                .size_full()
                .flex()
                .gap(px(ISLAND_GAP))
                .child(left)
                .child(right);
        }

        // Mobile layout: dial card at top, virtual lap list below.
        let dial = div()
            .flex_none()
            .px(px(CONTENT_EDGE))
            .pt(px(self.top_pad))
            .pb(px(ISLAND_GAP))
            .child(self.dial_card(elapsed, cx));

        let laps = div().flex_1().min_h_0().child(island_list(
            &self.lap_list,
            &look,
            0.0,
            self.bottom_pad,
            cx,
            move |view, ix, _, _| view.lap_row(ix, now),
        ));

        div().size_full().flex().flex_col().child(dial).child(laps)
    }
}
