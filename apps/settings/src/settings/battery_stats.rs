//! Battery usage screens backed by Phonewave's `battery-statsd`.
//!
//! Only appears on devices where `battery-statsd` is running or has recorded
//! data. Polling and aggregation run on a background thread every 10 seconds
//! while a Battery screen is open; render only reads the precomputed snapshot.

use std::rc::Rc;
use std::time::Duration;

use denial_look::words::{fill as format_words, tr};
use denial_look_gpui::{Icon, Item, Segment, color, control_fill, control_radius, island, say, solid};
use gpui::{
    Bounds, Context, Div, FontWeight, Hsla, PathBuilder, Pixels, SharedString, Task, canvas, div,
    fill as quad_fill, point, prelude::*, px, relative, size,
};

use super::parts::{CARD_INSET, ROW_GAP, ROW_PAD, TILE};
use super::{Layer, Screen, Settings};
use crate::battery_stats::{
    self, BuildRow, Chart, ChartSlot, HardwareReport, HourRow, PercentRow, Range, RangeReport,
    Snapshot, State, StateSummary,
};
use crate::catalog;

/// Matches `battery-statsd`'s 10-second awake sampling tick.
const REFRESH: Duration = Duration::from_secs(10);
const CHART_HEIGHT: f32 = 132.0;

#[derive(Default)]
pub(in crate::settings) struct BatteryStats {
    snapshot: Snapshot,
    range: Range,
    selected_slot: Option<usize>,
    reading: Option<Task<()>>,
    hour_rows: Vec<HourListRow>,
}

#[derive(Clone, Debug, PartialEq)]
enum HourListRow {
    RangePicker,
    Empty,
    Day(SharedString),
    Hour { row: HourRow, segment: Segment },
}

impl Screen {
    pub(super) fn shows_battery_stats(&self) -> bool {
        self.is_page("battery")
            || matches!(
                self,
                Screen::BatteryHardware { .. } | Screen::BatteryHours | Screen::BatteryBuilds
            )
    }
}

impl Settings {
    fn twenty_four_clock(&self) -> bool {
        catalog::find("time.24").is_none_or(|item| self.on(item))
    }

    /// Reads `battery-statsd` immediately when a Battery screen opens and
    /// refreshes every 10 seconds while one stays open; stops when leaving.
    pub(super) fn follow_battery_stats(&mut self, cx: &mut Context<Self>) {
        if !self.screen.shows_battery_stats() {
            self.battery_stats.reading = None;
            return;
        }
        if self.battery_stats.reading.is_some() {
            return;
        }
        self.battery_stats.reading = Some(cx.spawn(async move |this, cx| {
            let mut reader = battery_stats::Reader::default();
            loop {
                let Ok(twenty_four) = this.update(cx, |view, _| view.twenty_four_clock()) else {
                    return;
                };
                let (next_reader, snapshot) = cx
                    .background_spawn(async move {
                        let snapshot = reader.read(twenty_four).await;
                        (reader, snapshot)
                    })
                    .await;
                reader = next_reader;
                let taken = this.update(cx, |view, cx| {
                    view.take_battery_stats(snapshot, cx);
                });
                if taken.is_err() {
                    return;
                }
                cx.background_executor().timer(REFRESH).await;
            }
        }));
    }

    fn take_battery_stats(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        if self.battery_stats.snapshot == snapshot {
            return;
        }
        self.battery_stats.snapshot = snapshot;
        self.rebuild_battery_hour_rows();
        if let Some(ix) = self.battery_stats.selected_slot {
            let valid = self
                .battery_stats
                .snapshot
                .range(self.battery_stats.range)
                .chart
                .slots
                .get(ix)
                .is_some_and(|slot| slot.has_data);
            if !valid {
                self.battery_stats.selected_slot = None;
            }
        }
        cx.notify();
    }

    fn pick_battery_range(&mut self, range: Range, cx: &mut Context<Self>) {
        if self.battery_stats.range == range {
            return;
        }
        self.battery_stats.range = range;
        self.battery_stats.selected_slot = None;
        self.lists.remove("battery-hours");
        self.rebuild_battery_hour_rows();
        cx.notify();
    }

    fn select_battery_slot(&mut self, ix: usize, cx: &mut Context<Self>) {
        let has_data = self
            .battery_stats
            .snapshot
            .range(self.battery_stats.range)
            .chart
            .slots
            .get(ix)
            .is_some_and(|slot| slot.has_data);
        let next = if !has_data || self.battery_stats.selected_slot == Some(ix) {
            None
        } else {
            Some(ix)
        };
        if self.battery_stats.selected_slot != next {
            self.battery_stats.selected_slot = next;
            cx.notify();
        }
    }

    fn rebuild_battery_hour_rows(&mut self) {
        let hours = &self
            .battery_stats
            .snapshot
            .range(self.battery_stats.range)
            .hours;
        let mut rows = vec![HourListRow::RangePicker];
        if hours.is_empty() {
            rows.push(HourListRow::Empty);
            self.battery_stats.hour_rows = rows;
            return;
        }
        for group in hours.chunk_by(|a, b| a.day_label == b.day_label) {
            let day = group[0].day_label.clone();
            rows.push(HourListRow::Day(day.into()));
            let count = group.len();
            for (ix, row) in group.iter().enumerate() {
                rows.push(HourListRow::Hour {
                    row: row.clone(),
                    segment: Segment::at(ix, count),
                });
            }
        }
        self.battery_stats.hour_rows = rows;
    }

    fn state_color(&self, state: State) -> Hsla {
        match state {
            State::ScreenOn => solid(self.look.accent),
            State::ScreenOff => color(self.look.accent, 0.45),
            State::Asleep => color(self.look.palette.foreground, 0.25),
            State::Charging => solid(self.look.palette.success),
        }
    }

    /// The Battery usage islands appended to the Battery page when
    /// `battery-statsd` is available on the device.
    pub(super) fn battery_stats_islands(&self, layer: Layer, cx: &mut Context<Self>) -> Vec<Div> {
        let snapshot = &self.battery_stats.snapshot;
        if !snapshot.available {
            return Vec::new();
        }
        let range = self.battery_stats.range;
        let report = snapshot.range(range);
        let mut parts = vec![self.chip_row("Battery usage")];
        parts.push(self.battery_overview_island(report, snapshot.running, layer, cx));
        if !report.states.is_empty() {
            parts.push(self.battery_states_island(report, layer, cx));
        }
        if let Some(links) = self.battery_links_island(report, snapshot, layer, cx) {
            parts.push(links);
        }
        parts
    }

    fn battery_overview_island(
        &self,
        report: &RangeReport,
        running: bool,
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> Div {
        let range = self.battery_stats.range;
        let picker = self.segmented(
            &Range::LABELS,
            range.index(),
            layer.live(),
            cx,
            Rc::new(|this, ix, _, cx| this.pick_battery_range(Range::from_index(ix), cx)),
        );
        let mut card = island(&self.look)
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(ROW_PAD))
            .child(picker);

        if !report.has_data {
            let detail = if running {
                "Data appears as the battery is used."
            } else {
                "The battery recorder is not running."
            };
            return card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .py(px(6.))
                    .child(say("No usage recorded yet"))
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(solid(self.look.palette.secondary))
                            .child(say(detail)),
                    ),
            );
        }

        let used_text = format_words("{wh} Wh used", &[("wh", &format!("{:.2}", report.used_wh))]);
        let charged_text = (report.charged_wh >= 0.05).then(|| {
            format_words(
                "+{wh} Wh charged",
                &[("wh", &format!("{:.2}", report.charged_wh))],
            )
        });
        let level_badge = report
            .level
            .map(|(a, b)| format!("{:.0}% → {:.0}%", a.round(), b.round()));

        let headline = div()
            .flex()
            .items_baseline()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(used_text),
                    )
                    .when(charged_text.is_some() || !running, |col| {
                        col.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_x(px(8.))
                                .text_size(px(13.))
                                .children(charged_text.map(|text| {
                                    div()
                                        .text_color(solid(self.look.palette.success))
                                        .child(text)
                                }))
                                .when(!running, |row| {
                                    row.child(
                                        div()
                                            .text_color(solid(self.look.palette.secondary))
                                            .child(say("Recorder stopped")),
                                    )
                                }),
                        )
                    }),
            )
            .children(level_badge.map(|text| {
                div()
                    .flex_none()
                    .text_size(px(14.))
                    .text_color(solid(self.look.palette.secondary))
                    .child(text)
            }));

        card = card
            .child(headline)
            .child(self.battery_chart(&report.chart, layer, cx));

        if let Some(slot) = self
            .battery_stats
            .selected_slot
            .and_then(|ix| report.chart.slots.get(ix))
            .filter(|slot| slot.has_data)
        {
            card = card.child(self.selected_slot_panel(slot, layer.live(), cx));
        }
        card
    }

    fn battery_chart(&self, chart: &Chart, layer: Layer, cx: &mut Context<Self>) -> Div {
        let slots = chart.slots.clone();
        let slot_count = slots.len();
        let selected = self.battery_stats.selected_slot;
        let has_level = chart.has_level;

        let accent = self.look.accent;
        let success = self.look.palette.success;
        let foreground = self.look.palette.foreground;
        let separator = color(
            self.look.palette.separator,
            self.look.palette.separator_alpha,
        );
        let max_wh = slots
            .iter()
            .map(|s| s.used_wh.max(s.charged_wh.max(0.0)))
            .fold(0.0f64, f64::max)
            .max(0.01);

        let plot = canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                let width: f32 = bounds.size.width.into();
                let height: f32 = bounds.size.height.into();
                if width <= 2.0 || height <= 2.0 || slots.is_empty() {
                    return;
                }
                let left: f32 = bounds.left().into();
                let top: f32 = bounds.top().into();
                let pad_y = 6.0;
                let plot_top = top + pad_y;
                let plot_bottom = top + height - pad_y;
                let plot_h = (plot_bottom - plot_top).max(1.0);
                let step = width / slots.len() as f32;

                // Subtle 100%, 50%, 0% reference lines.
                for frac in [0.0f32, 0.5, 1.0] {
                    let y = plot_top + frac * plot_h;
                    window.paint_quad(quad_fill(
                        Bounds::new(point(px(left), px(y)), size(px(width), px(1.0))),
                        separator,
                    ));
                }

                // Per-slot charging wash, selection highlight, and screen-on micro-bars.
                for (ix, slot) in slots.iter().enumerate() {
                    let x0 = left + ix as f32 * step;
                    if selected == Some(ix) {
                        window.paint_quad(
                            quad_fill(
                                Bounds::new(
                                    point(px(x0), px(plot_top)),
                                    size(px(step), px(plot_h)),
                                ),
                                color(foreground, 0.08),
                            )
                            .corner_radii(px(4.0)),
                        );
                    } else if slot.charging {
                        window.paint_quad(quad_fill(
                            Bounds::new(point(px(x0), px(plot_top)), size(px(step), px(plot_h))),
                            color(success, 0.08),
                        ));
                    }

                    if !has_level && slot.has_data {
                        let val = if slot.charging && slot.charged_wh > slot.used_wh {
                            slot.charged_wh
                        } else {
                            slot.used_wh
                        };
                        let bar_h = ((val / max_wh) as f32 * plot_h).max(3.0);
                        let inset = (step * 0.18).min(3.0);
                        let bar_w = (step - 2.0 * inset).max(2.0);
                        let fill = if slot.charging && slot.charged_wh > slot.used_wh {
                            solid(success)
                        } else {
                            solid(accent)
                        };
                        window.paint_quad(
                            quad_fill(
                                Bounds::new(
                                    point(px(x0 + inset), px(plot_bottom - bar_h)),
                                    size(px(bar_w), px(bar_h)),
                                ),
                                fill,
                            )
                            .corner_radii(px(3.0)),
                        );
                    } else if slot.active_fraction > 0.01 {
                        let bar_h = (slot.active_fraction * 22.0).max(3.0);
                        let inset = (step * 0.22).min(3.0);
                        let bar_w = (step - 2.0 * inset).max(2.0);
                        let alpha = if selected == Some(ix) { 0.65 } else { 0.32 };
                        window.paint_quad(
                            quad_fill(
                                Bounds::new(
                                    point(px(x0 + inset), px(plot_bottom - bar_h)),
                                    size(px(bar_w), px(bar_h)),
                                ),
                                color(accent, alpha),
                            )
                            .corner_radii(px(2.0)),
                        );
                    }
                }

                if !has_level {
                    return;
                }

                let y_for = |pct: f64| -> f32 {
                    let clamped = (pct as f32 / 100.0).clamp(0.0, 1.0);
                    plot_bottom - clamped * plot_h
                };

                // Area fill and stroke per populated slot, connecting smoothly
                // across consecutive slots and highlighting charging spans.
                let mut prev_end: Option<(usize, f32, f32)> = None;
                let mut marker: Option<(f32, f32, Hsla)> = None;

                for (ix, slot) in slots.iter().enumerate() {
                    let Some((start_pct, end_pct)) = slot.level else {
                        continue;
                    };
                    let x0 = left + ix as f32 * step;
                    let x1 = x0 + step;
                    let y0 = y_for(start_pct);
                    let y1 = y_for(end_pct);
                    let stroke_ink = if slot.charging {
                        solid(success)
                    } else {
                        solid(accent)
                    };
                    let area_ink = if slot.charging {
                        color(success, 0.16)
                    } else {
                        color(accent, 0.14)
                    };

                    let mut area = PathBuilder::fill();
                    let start_y = match prev_end {
                        Some((prev_ix, _, py)) if prev_ix + 1 == ix => py,
                        _ => y0,
                    };
                    area.move_to(point(px(x0), px(plot_bottom)));
                    area.line_to(point(px(x0), px(start_y)));
                    area.line_to(point(px(x1), px(y1)));
                    area.line_to(point(px(x1), px(plot_bottom)));
                    area.close();
                    if let Ok(path) = area.build() {
                        window.paint_path(path, area_ink);
                    }

                    let mut line = PathBuilder::stroke(px(2.2));
                    if let Some((prev_ix, px_prev, py_prev)) = prev_end
                        && prev_ix + 1 == ix
                    {
                        line.move_to(point(px(px_prev), px(py_prev)));
                        line.line_to(point(px(x1), px(y1)));
                    } else {
                        line.move_to(point(px(x0), px(y0)));
                        line.line_to(point(px(x1), px(y1)));
                    }
                    if let Ok(path) = line.build() {
                        window.paint_path(path, stroke_ink);
                    }

                    if selected == Some(ix) {
                        marker = Some(((x0 + x1) * 0.5, (start_y + y1) * 0.5, stroke_ink));
                    } else if selected.is_none() {
                        marker = Some((x1, y1, stroke_ink));
                    }
                    prev_end = Some((ix, x1, y1));
                }

                if let Some((mx, my, ink)) = marker {
                    let outer = 8.0;
                    window.paint_quad(
                        quad_fill(
                            Bounds::new(
                                point(px(mx - outer * 0.5), px(my - outer * 0.5)),
                                size(px(outer), px(outer)),
                            ),
                            ink,
                        )
                        .corner_radii(px(outer * 0.5)),
                    );
                }
            },
        )
        .size_full();

        // Invisible clickable hit columns for tapping a slot without claiming
        // vertical scroll gestures.
        let hit_columns = (0..slot_count).map(|ix| {
            let col = div().id(("battery-slot", ix)).flex_1().h_full();
            if layer.live() {
                col.cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if this.dialog.is_open() {
                            return this.dismiss(window, cx);
                        }
                        this.select_battery_slot(ix, cx);
                    }))
            } else {
                col
            }
        });

        let labels_col = has_level.then(|| {
            div()
                .flex_none()
                .w(px(34.))
                .h(px(CHART_HEIGHT))
                .flex()
                .flex_col()
                .justify_between()
                .items_end()
                .text_size(px(11.))
                .text_color(solid(self.look.palette.secondary))
                .child("100%")
                .child("50%")
                .child("0%")
        });

        let axis = div()
            .flex()
            .justify_between()
            .when(has_level, |row| row.pr(px(40.)))
            .text_size(px(11.))
            .text_color(solid(self.look.palette.secondary))
            .children(chart.axis_labels.iter().map(|label| say(label.clone())));

        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_stretch()
                    .gap(px(6.))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h(px(CHART_HEIGHT))
                            .child(plot)
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .children(hit_columns),
                            ),
                    )
                    .children(labels_col),
            )
            .child(axis)
    }

    fn selected_slot_panel(
        &self,
        slot: &ChartSlot,
        live: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let level = slot
            .level
            .map(|(a, b)| format!("{:.0}% → {:.0}%", a.round(), b.round()));
        let mut items: Vec<(State, String)> = Vec::new();
        if slot.screen_on_s >= 1.0 {
            items.push((
                State::ScreenOn,
                format!(
                    "{} {} ({:.2} W)",
                    tr("Screen on"),
                    battery_stats::duration(slot.screen_on_s),
                    slot.screen_on_w
                ),
            ));
        }
        if slot.screen_off_s >= 1.0 {
            items.push((
                State::ScreenOff,
                format!(
                    "{} {} ({:.2} W)",
                    tr("Screen off"),
                    battery_stats::duration(slot.screen_off_s),
                    slot.screen_off_w
                ),
            ));
        }
        if slot.asleep_s >= 1.0 {
            items.push((
                State::Asleep,
                format!(
                    "{} {} ({:.2} W)",
                    tr("Asleep"),
                    battery_stats::duration(slot.asleep_s),
                    slot.asleep_w
                ),
            ));
        }
        if slot.charging_s >= 1.0 {
            let wh = clean_zero(slot.charged_wh);
            let sign = if wh >= 0.0 { "+" } else { "" };
            items.push((
                State::Charging,
                format!(
                    "{} {} ({sign}{wh:.2} Wh)",
                    tr("Charging"),
                    battery_stats::duration(slot.charging_s),
                ),
            ));
        }

        let panel = self
            .panel()
            .id("battery-slot-detail")
            .px(px(12.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(14.))
                            .child(slot.label.clone()),
                    )
                    .children(level.map(|text| {
                        div()
                            .text_size(px(13.))
                            .text_color(if slot.charging {
                                solid(self.look.palette.success)
                            } else {
                                solid(self.look.palette.secondary)
                            })
                            .child(text)
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(12.))
                    .gap_y(px(4.))
                    .children(items.into_iter().map(|(state, text)| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(13.))
                            .text_color(solid(self.look.palette.secondary))
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(7.))
                                    .rounded_full()
                                    .bg(self.state_color(state)),
                            )
                            .child(text)
                    })),
            );
        if live {
            self.tappable(panel, cx, |this, _, cx| {
                this.battery_stats.selected_slot = None;
                cx.notify();
            })
        } else {
            panel
        }
    }

    fn battery_states_island(
        &self,
        report: &RangeReport,
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut card = island(&self.look);
        let has_bar = report.used_wh > 0.0
            && report
                .states
                .iter()
                .any(|s| s.state != State::Charging && s.share > 0.005);

        if has_bar {
            let bar = div()
                .px(px(ROW_PAD))
                .pt(px(14.))
                .pb(px(10.))
                .child(
                    div()
                        .w_full()
                        .h(px(8.))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(control_fill(&self.look))
                        .flex()
                        .children(
                            report
                                .states
                                .iter()
                                .filter(|s| s.state != State::Charging && s.share > 0.005)
                                .map(|s| {
                                    div()
                                        .h_full()
                                        .w(relative(s.share))
                                        .bg(self.state_color(s.state))
                                }),
                        ),
                );
            card = card.child(bar);
        }

        let count = report.states.len();
        for (ix, summary) in report.states.iter().enumerate() {
            if ix > 0 {
                card = card.child(self.separator(ROW_PAD + 10.0 + ROW_GAP));
            }
            let ends = (!has_bar && ix == 0, ix + 1 == count);
            card = card.child(self.battery_state_row(summary, ends, layer, cx));
        }
        card
    }

    fn battery_state_row(
        &self,
        summary: &StateSummary,
        ends: (bool, bool),
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let radius = self.row_radius();
        let detail = state_summary_detail(summary);
        let right = if summary.state == State::Charging {
            let wh = clean_zero(summary.wh);
            let sign = if wh >= 0.0 { "+" } else { "" };
            div()
                .flex_none()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if wh >= 0.0 {
                    solid(self.look.palette.success)
                } else {
                    solid(self.look.palette.secondary)
                })
                .child(format!("{sign}{wh:.2} Wh"))
        } else {
            let pct = format!("{:.0}%", (summary.share * 100.0).round());
            div()
                .flex_none()
                .flex()
                .flex_col()
                .items_end()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(15.))
                        .child(pct),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(solid(self.look.palette.secondary))
                        .child(format!("{:.2} Wh", summary.wh)),
                )
        };

        let row = div()
            .id(SharedString::from(format!(
                "battery-state:{}",
                summary.state.label()
            )))
            .flex()
            .items_center()
            .gap(px(ROW_GAP))
            .px(px(ROW_PAD))
            .py(px(12.))
            .when(ends.0, |row| row.rounded_t(radius))
            .when(ends.1, |row| row.rounded_b(radius))
            .child(
                div()
                    .flex_none()
                    .size(px(10.))
                    .rounded_full()
                    .bg(self.state_color(summary.state)),
            )
            .child(self.text_column(summary.state.label(), Some(detail.into())))
            .child(right)
            .when(summary.has_hardware, |row| row.child(self.chevron()));

        if summary.has_hardware {
            let state = summary.state;
            self.live(row, layer.live(), cx, move |this, window, cx| {
                this.open(Screen::BatteryHardware { state }, window, cx)
            })
        } else {
            row
        }
    }

    fn battery_links_island(
        &self,
        report: &RangeReport,
        snapshot: &Snapshot,
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let mut links: Vec<(&'static str, Icon, &'static str, SharedString, Screen)> = Vec::new();
        if let Some(first) = report.hardware.first() {
            links.push((
                "battery-hardware",
                Icon::Sliders,
                "Hardware activity",
                say("CPU, memory, sleep states, wakeups"),
                Screen::BatteryHardware { state: first.state },
            ));
        }
        if !report.hours.is_empty() {
            let count = report.hours.len();
            let detail = if count == 1 {
                tr("1 hour recorded").to_owned()
            } else {
                format_words("{count} hours recorded", &[("count", &count.to_string())])
            };
            links.push((
                "battery-hours",
                Icon::Timer,
                "Hourly history",
                detail.into(),
                Screen::BatteryHours,
            ));
        }
        if !snapshot.builds.is_empty() {
            let detail = if snapshot.builds.len() == 1 {
                snapshot.builds[0].build.clone()
            } else {
                format_words(
                    "{count} builds · {latest}",
                    &[
                        ("count", &snapshot.builds.len().to_string()),
                        ("latest", &snapshot.builds[0].build),
                    ],
                )
            };
            links.push((
                "battery-builds",
                Icon::Code,
                "Compare builds",
                detail.into(),
                Screen::BatteryBuilds,
            ));
        }
        if links.is_empty() {
            return None;
        }
        let indent = ROW_PAD + TILE + ROW_GAP;
        Some(self.rows_island(
            links.into_iter(),
            indent,
            |(id, glyph, title, detail, target), ends| {
                let row = self
                    .row(id, Some(glyph), title, Some(detail), ends)
                    .child(self.chevron());
                self.live(row, layer.live(), cx, move |this, window, cx| {
                    this.open(target.clone(), window, cx)
                })
            },
        ))
    }

    /// Subscreen: hardware counters for one phone state over the selected
    /// range, plus a state switcher and gauge accuracy check.
    pub(super) fn battery_hardware_screen(
        &self,
        state: State,
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let report = self.battery_stats.snapshot.range(self.battery_stats.range);
        let mut parts = Vec::new();

        // Top selector island: switch states without backing out.
        let mut top = island(&self.look)
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(ROW_PAD))
            .child(self.state_tabs(state, layer.live(), cx));

        if let Some(hw) = report.hardware_for(state) {
            let mut summary_bits = vec![
                tr(self.battery_stats.range.label()).to_owned(),
                battery_stats::duration(hw.seconds),
            ];
            if state == State::Charging {
                let wh = clean_zero(hw.wh);
                let sign = if wh >= 0.0 { "+" } else { "" };
                summary_bits.push(format!("{sign}{wh:.2} Wh"));
            } else {
                summary_bits.push(format!("{:.2} Wh", hw.wh));
                summary_bits.push(format!("{:.2} W", hw.watts));
            }
            if let Some(b) = hw.brightness {
                summary_bits.push(format_words(
                    "{pct}% brightness",
                    &[("pct", &format!("{:.0}", (b * 100.0).round()))],
                ));
            }
            top = top.child(
                div()
                    .text_size(px(14.))
                    .text_color(solid(self.look.palette.secondary))
                    .child(summary_bits.join(" · ")),
            );
            parts.push(top);
            parts.extend(self.hardware_report_islands(hw));
        } else {
            top = top.child(
                div()
                    .text_size(px(14.))
                    .text_color(solid(self.look.palette.secondary))
                    .child(say("No hardware activity recorded for this state.")),
            );
            parts.push(top);
        }

        if report.used_wh > 0.0 || report.gauge_wh.abs() >= 0.01 {
            parts.push(self.chip_row("Fuel gauge"));
            let gauge_rows = [
                ("Booked energy", format!("{:.2} Wh", report.used_wh)),
                ("Gauge count", format!("{:.2} Wh", report.gauge_wh)),
            ];
            parts.push(
                self.rows_island(gauge_rows.into_iter(), 0., |(title, value), ends| {
                    self.row(title, None, title, None, ends)
                        .child(self.value(value))
                }),
            );
        }
        parts
    }

    /// Compact 4-state selector sized to fit comfortably on narrow phones.
    fn state_tabs(&self, active: State, live: bool, cx: &mut Context<Self>) -> Div {
        let radius = px(denial_look::nested_radius(
            control_radius(&self.look).as_f32(),
            3.0,
        ));
        let accent = solid(self.look.accent);
        let on_accent = solid(self.look.on_accent);
        let tabs = State::ALL.into_iter().map(|state| {
            let picked = state == active;
            let tab = div()
                .id(SharedString::from(format!("hw-tab:{}", state.label())))
                .flex_1()
                .min_w_0()
                .h(px(34.))
                .px(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(radius)
                .truncate()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .when(picked, |tab| tab.bg(accent).text_color(on_accent))
                .child(say(state.label()));
            if picked || !live {
                tab
            } else {
                self.tappable(tab, cx, move |this, window, cx| {
                    this.screen = Screen::BatteryHardware { state };
                    cx.notify();
                    let _ = window;
                })
            }
        });
        div()
            .flex()
            .p(px(3.))
            .gap(px(3.))
            .rounded(control_radius(&self.look))
            .bg(control_fill(&self.look))
            .children(tabs)
    }

    fn hardware_report_islands(&self, hw: &HardwareReport) -> Vec<Div> {
        let mut parts = Vec::new();

        if !hw.cpu.is_empty() {
            parts.push(self.chip_row("Processor"));
            let mut card = island(&self.look);
            let total_rows = hw.cpu.len() + usize::from(hw.cpu_model_w.is_some());
            for (ix, cluster) in hw.cpu.iter().enumerate() {
                if ix > 0 {
                    card = card.child(self.separator(0.));
                }
                let pct = format!("{:.0}%", (cluster.busy_fraction * 100.0).round());
                let freq = format_words(
                    "Mean {ghz} GHz",
                    &[("ghz", &format!("{:.2}", cluster.mean_ghz))],
                );
                card = card.child(self.meter_row(
                    format!("cpu:{}", cluster.name),
                    cluster.name.clone(),
                    Some(freq.into()),
                    pct,
                    cluster.busy_fraction,
                    (ix == 0, ix + 1 == total_rows),
                ));
            }
            if let Some(model_w) = hw.cpu_model_w {
                card = card.child(self.separator(0.)).child(
                    self.row(
                        "cpu-model-power",
                        None,
                        "Estimated CPU power",
                        None,
                        (false, true),
                    )
                    .child(self.value(format!("{model_w:.2} W"))),
                );
            }
            parts.push(card);
        }

        if !hw.powered.is_empty() {
            parts.push(self.chip_row("Powered hardware"));
            parts.push(self.percent_rows_island("powered", &hw.powered));
        }

        if let Some(ddr) = &hw.ddr {
            parts.push(self.chip_row("Memory"));
            let mut rows = vec![("Mean frequency", format!("{:.2} GHz", ddr.mean_ghz))];
            rows.push((
                "Lowest frequency",
                format!(
                    "{} MHz · {:.0}%",
                    ddr.lowest_mhz,
                    (ddr.lowest_fraction * 100.0).round()
                ),
            ));
            if let Some((peak_mhz, peak_frac)) = ddr.peak {
                rows.push((
                    "Peak frequency",
                    format!("{peak_mhz} MHz · {:.0}%", (peak_frac * 100.0).round()),
                ));
            }
            parts.push(
                self.rows_island(rows.into_iter(), 0., |(title, value), ends| {
                    self.row(title, None, title, None, ends)
                        .child(self.value(value))
                }),
            );
        }

        if !hw.sleep.is_empty() {
            let heading = if hw.sleep_is_system {
                "System sleep"
            } else {
                "Subsystems asleep"
            };
            parts.push(self.chip_row(heading));
            parts.push(self.percent_rows_island("sleep", &hw.sleep));
        }

        if let Some(total) = hw.total_wakeups {
            parts.push(self.chip_row("Wakeups"));
            let mut rows: Vec<(String, String)> =
                vec![(tr("Total wakeups").to_owned(), total.to_string())];
            for (name, count) in &hw.wakeups {
                rows.push((name.clone(), count.to_string()));
            }
            parts.push(
                self.rows_island(rows.into_iter(), 0., |(title, value), ends| {
                    self.row(
                        SharedString::from(format!("wakeup:{title}")),
                        None,
                        title,
                        None,
                        ends,
                    )
                    .child(self.value(value))
                }),
            );
        }

        if !hw.held_by.is_empty() {
            parts.push(self.chip_row("Held awake by"));
            parts.push(self.rows_island(hw.held_by.iter(), 0., |(name, secs), ends| {
                self.row(
                    SharedString::from(format!("held:{name}")),
                    None,
                    name.clone(),
                    None,
                    ends,
                )
                .child(self.value(battery_stats::duration(*secs)))
            }));
        }

        if !hw.network.is_empty() {
            parts.push(self.chip_row("Network traffic"));
            parts.push(self.rows_island(hw.network.iter(), 0., |net, ends| {
                let detail = format!(
                    "↓ {} · ↑ {}",
                    battery_stats::bytes(net.rx),
                    battery_stats::bytes(net.tx)
                );
                self.row(
                    SharedString::from(format!("net:{}", net.name)),
                    None,
                    net.name.clone(),
                    Some(detail.into()),
                    ends,
                )
                .child(self.value(battery_stats::bytes(net.rx + net.tx)))
            }));
        }

        parts
    }

    fn percent_rows_island(&self, prefix: &'static str, rows: &[PercentRow]) -> Div {
        let count = rows.len();
        let mut card = island(&self.look);
        for (ix, entry) in rows.iter().enumerate() {
            if ix > 0 {
                card = card.child(self.separator(0.));
            }
            let pct = format!("{:.0}%", (entry.fraction * 100.0).round());
            card = card.child(self.meter_row(
                format!("{prefix}:{}", entry.name),
                entry.name.clone(),
                None,
                pct,
                entry.fraction,
                (ix == 0, ix + 1 == count),
            ));
        }
        card
    }

    fn meter_row(
        &self,
        id: String,
        title: String,
        detail: Option<SharedString>,
        value: String,
        fraction: f32,
        ends: (bool, bool),
    ) -> gpui::Stateful<Div> {
        let radius = self.row_radius();
        div()
            .id(SharedString::from(id))
            .px(px(ROW_PAD))
            .py(px(12.))
            .when(ends.0, |row| row.rounded_t(radius))
            .when(ends.1, |row| row.rounded_b(radius))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(ROW_GAP))
                    .child(self.text_column(title, detail))
                    .child(self.value(value)),
            )
            .child(
                div()
                    .w_full()
                    .h(px(4.))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(control_fill(&self.look))
                    .child(
                        div()
                            .h_full()
                            .w(relative(fraction.clamp(0.0, 1.0)))
                            .rounded_full()
                            .bg(solid(self.look.accent)),
                    ),
            )
    }

    /// Virtual list length for `Screen::BatteryHours`.
    pub(super) fn battery_hours_len(&self) -> usize {
        self.battery_stats.hour_rows.len().max(1)
    }

    /// Virtual list item `ix` for `Screen::BatteryHours`.
    pub(super) fn battery_hours_item(
        &self,
        ix: usize,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Item {
        let Some(entry) = self.battery_stats.hour_rows.get(ix) else {
            if ix == 0 {
                return Item::apart(self.battery_hours_range_island(live, cx));
            }
            return Item::None;
        };
        match entry {
            HourListRow::RangePicker => Item::apart(self.battery_hours_range_island(live, cx)),
            HourListRow::Empty => Item::apart(self.notice_row("No usage recorded yet")),
            HourListRow::Day(label) => Item::apart(self.chip_row(label.clone())),
            HourListRow::Hour { row, segment } => {
                Item::row(*segment, Some(0.), self.battery_hour_row(row))
            }
        }
    }

    fn battery_hours_range_island(&self, live: bool, cx: &mut Context<Self>) -> Div {
        island(&self.look).p(px(ROW_PAD)).child(self.segmented(
            &Range::LABELS,
            self.battery_stats.range.index(),
            live,
            cx,
            Rc::new(|this, ix, _, cx| this.pick_battery_range(Range::from_index(ix), cx)),
        ))
    }

    fn battery_hour_row(&self, row: &HourRow) -> Div {
        let level_text = row
            .level
            .map(|(a, b)| format!("{:.0}% → {:.0}%", a.round(), b.round()));
        let charged_up = row
            .charging
            .is_some_and(|(_, wh)| wh >= 0.05)
            && row.level.is_some_and(|(a, b)| b >= a);

        let mut pills: Vec<(State, String)> = Vec::new();
        if let Some((secs, w)) = row.screen_on {
            pills.push((
                State::ScreenOn,
                format!("{} · {:.2} W", battery_stats::duration(secs), w),
            ));
        }
        if let Some((secs, w)) = row.screen_off {
            pills.push((
                State::ScreenOff,
                format!("{} · {:.2} W", battery_stats::duration(secs), w),
            ));
        }
        if let Some((secs, w)) = row.asleep {
            pills.push((
                State::Asleep,
                format!("{} · {:.2} W", battery_stats::duration(secs), w),
            ));
        }
        if let Some((secs, wh)) = row.charging {
            let wh = clean_zero(wh);
            let sign = if wh >= 0.0 { "+" } else { "" };
            pills.push((
                State::Charging,
                format!("{} · {sign}{wh:.1} Wh", battery_stats::duration(secs)),
            ));
        }

        div()
            .px(px(ROW_PAD))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(row.time_label.clone()),
                    )
                    .children(level_text.map(|text| {
                        div()
                            .text_size(px(14.))
                            .text_color(if charged_up {
                                solid(self.look.palette.success)
                            } else {
                                solid(self.look.palette.secondary)
                            })
                            .child(text)
                    })),
            )
            .when(!pills.is_empty(), |col| {
                col.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x(px(12.))
                        .gap_y(px(4.))
                        .children(pills.into_iter().map(|(state, text)| {
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .text_size(px(13.))
                                .text_color(solid(self.look.palette.secondary))
                                .child(
                                    div()
                                        .flex_none()
                                        .size(px(7.))
                                        .rounded_full()
                                        .bg(self.state_color(state)),
                                )
                                .child(text)
                        })),
                )
            })
    }

    /// Virtual list length for `Screen::BatteryBuilds`.
    pub(super) fn battery_builds_len(&self) -> usize {
        let count = self.battery_stats.snapshot.builds.len();
        if count == 0 { 1 } else { count + 1 }
    }

    /// Virtual list item `ix` for `Screen::BatteryBuilds`.
    pub(super) fn battery_builds_item(&self, ix: usize) -> Item {
        let builds = &self.battery_stats.snapshot.builds;
        if builds.is_empty() {
            return if ix == 0 {
                Item::apart(self.notice_row("No usage recorded yet"))
            } else {
                Item::None
            };
        }
        if ix == 0 {
            return Item::apart(self.chip_row("Last 31 days"));
        }
        let build_ix = ix - 1;
        let Some(build) = builds.get(build_ix) else {
            return Item::None;
        };
        let segment = Segment::at(build_ix, builds.len());
        Item::row(segment, Some(0.), self.battery_build_row(build))
    }

    fn battery_build_row(&self, build: &BuildRow) -> Div {
        let badge = build.latest.then(|| {
            div()
                .flex_none()
                .px(px(8.))
                .py(px(2.))
                .rounded_full()
                .bg(solid(self.look.accent))
                .text_color(solid(self.look.on_accent))
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(say("Current"))
        });

        let metric = |state: State, data: Option<(f64, f64)>| {
            let (watts, dur) = match data {
                Some((w, secs)) => (format!("{w:.2} W"), battery_stats::duration(secs)),
                None => ("–".to_owned(), String::new()),
            };
            div()
                .flex_1()
                .min_w_0()
                .p(px(8.))
                .rounded(px(denial_look::nested_radius(
                    self.look.group_radius(),
                    CARD_INSET,
                )))
                .bg(color(self.look.palette.foreground, 0.05))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(px(11.))
                        .text_color(solid(self.look.palette.secondary))
                        .child(
                            div()
                                .flex_none()
                                .size(px(6.))
                                .rounded_full()
                                .bg(self.state_color(state)),
                        )
                        .child(div().truncate().child(say(state.label()))),
                )
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(watts),
                )
                .when(!dur.is_empty(), |col| {
                    col.child(
                        div()
                            .text_size(px(12.))
                            .text_color(solid(self.look.palette.secondary))
                            .child(dur),
                    )
                })
        };

        div()
            .px(px(ROW_PAD))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(build.build.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(solid(self.look.palette.secondary))
                                    .child(format_words(
                                        "Since {time}",
                                        &[("time", &build.first_label)],
                                    )),
                            ),
                    )
                    .children(badge),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(metric(State::ScreenOn, build.screen_on))
                    .child(metric(State::ScreenOff, build.screen_off))
                    .child(metric(State::Asleep, build.asleep)),
            )
    }
}

fn clean_zero(v: f64) -> f64 {
    if v.abs() < 0.005 { 0.0 } else { v }
}

fn state_summary_detail(summary: &StateSummary) -> String {
    let mut parts = vec![battery_stats::duration(summary.seconds)];
    if summary.state == State::Charging {
        if summary.watts > 0.05 {
            parts.push(format!("{:.2} W", summary.watts));
        }
    } else {
        parts.push(format!("{:.2} W", summary.watts));
        if let Some(brightness) = summary.brightness {
            parts.push(format_words(
                "{pct}% brightness",
                &[("pct", &format!("{:.0}", (brightness * 100.0).round()))],
            ));
        }
        if let Some(deep_sleep) = summary.deep_sleep {
            parts.push(format_words(
                "{pct}% deep sleep",
                &[("pct", &format!("{:.0}", (deep_sleep * 100.0).round()))],
            ));
        }
    }
    parts.join(" · ")
}
