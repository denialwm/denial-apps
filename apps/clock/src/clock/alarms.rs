//! Alarms tab rendering and Alarm Editor modal (bottom `modal_sheet` on mobile,
//! centered `modal_island` on wide desktop).

use std::time::Instant;

use denial_clock::model::{Alarm, AlarmTone, WeekdaySet};
use denial_clock::schedule::{
    format_countdown, format_time, next_alarm_fire, now_epoch_secs, to_12h,
};
use denial_clock::tz::local_datetime;
use denial_look::mobile::{GESTURE_INSET, TOUCH};
use denial_look::words::{fill, tr};
use denial_look::{Look, lerp, lerp_rgb, motion};
use denial_look_gpui::input::{TextInput, press_anywhere};
use denial_look_gpui::motion as gpui_motion;
use denial_look_gpui::{
    Icon, Item, Segment, control_fill, control_radius, icon, island, island_list, modal_island,
    modal_layer, modal_sheet, solid,
};
use gpui::{Context, Div, Entity, FontWeight, SharedString, Stateful, div, prelude::*, px};

use super::Clock;
use super::parts::{ButtonTone, Glyph, hoverable, icon_button, secondary, text_button, toggle};
use crate::assets::ClockIcon;

/// Pre-computed display fields for an alarm row so `render()` never formats.
pub(super) struct AlarmRow {
    pub(super) id: String,
    pub(super) time_text: String,
    pub(super) period: Option<&'static str>,
    pub(super) label: String,
    pub(super) schedule_text: String,
    pub(super) countdown: Option<String>,
    pub(super) snoozed_text: Option<String>,
    pub(super) enabled: bool,
}

/// Editable draft open inside the Alarm Editor modal.
pub(super) struct AlarmEditor {
    pub(super) editing_id: Option<String>,
    pub(super) hour: u8,
    pub(super) minute: u8,
    pub(super) days: u8,
    pub(super) tone: AlarmTone,
    pub(super) vibrate: bool,
    pub(super) snooze_minutes: u8,
    pub(super) gradual_volume: bool,
    pub(super) previewing: Option<AlarmTone>,
    pub(super) label_input: Entity<TextInput>,
}

impl AlarmEditor {
    pub(super) fn new_blank(look: &Look, cx: &mut Context<Clock>) -> Self {
        let now = local_datetime(now_epoch_secs() + 60);
        let label_input = cx.new(|cx| TextInput::new(tr("Alarm label"), look, 1, cx));
        Self {
            editing_id: None,
            hour: now.hour,
            minute: now.minute,
            days: 0,
            tone: AlarmTone::Dawn,
            vibrate: true,
            snooze_minutes: 9,
            gradual_volume: true,
            previewing: None,
            label_input,
        }
    }

    pub(super) fn from_alarm(alarm: &Alarm, look: &Look, cx: &mut Context<Clock>) -> Self {
        let label = alarm.label.clone();
        let label_input = cx.new(|cx| {
            let mut input = TextInput::new(tr("Alarm label"), look, 1, cx);
            if !label.is_empty() {
                input.set_text(label, cx);
            }
            input
        });
        Self {
            editing_id: Some(alarm.id.clone()),
            hour: alarm.hour,
            minute: alarm.minute,
            days: alarm.days,
            tone: alarm.tone,
            vibrate: alarm.vibrate,
            snooze_minutes: alarm.snooze_minutes,
            gradual_volume: alarm.gradual_volume,
            previewing: None,
            label_input,
        }
    }

    pub(super) fn to_alarm(&self, cx: &Context<Clock>) -> Alarm {
        let mut alarm = Alarm {
            id: self.editing_id.clone().unwrap_or_default(),
            hour: self.hour,
            minute: self.minute,
            enabled: true,
            label: self.label_input.read(cx).text().trim().to_owned(),
            days: self.days,
            tone: self.tone,
            vibrate: self.vibrate,
            snooze_minutes: self.snooze_minutes,
            gradual_volume: self.gradual_volume,
            snoozed_until: None,
        };
        alarm.normalize();
        alarm
    }
}

impl Clock {
    pub(super) fn restock_alarms(&mut self) {
        let now = now_epoch_secs();
        let twenty_four = self.twenty_four;
        self.alarm_rows = self
            .snapshot
            .alarms
            .iter()
            .map(|alarm| {
                let (time_text, period) = if twenty_four {
                    (format!("{:02}:{:02}", alarm.hour, alarm.minute), None)
                } else {
                    let (h12, suffix) = to_12h(alarm.hour);
                    (format!("{h12}:{:02}", alarm.minute), Some(suffix))
                };
                let snoozed_text = alarm.snoozed_until.filter(|&ts| ts > now).map(|ts| {
                    let dt = local_datetime(ts);
                    fill(
                        "Snoozed until {time}",
                        &[("time", &format_time(dt.hour, dt.minute, twenty_four))],
                    )
                });
                let countdown = next_alarm_fire(alarm, now).map(|ts| format_countdown(ts - now));
                let schedule_text = WeekdaySet::new(alarm.days).summary();
                AlarmRow {
                    id: alarm.id.clone(),
                    time_text,
                    period,
                    label: alarm.label.clone(),
                    schedule_text,
                    countdown,
                    snoozed_text,
                    enabled: alarm.enabled,
                }
            })
            .collect();

        // Hero summary text.
        if self.snapshot.next_alarm_epoch > now {
            let delta = self.snapshot.next_alarm_epoch - now;
            let dt = local_datetime(self.snapshot.next_alarm_epoch);
            let at = format_time(dt.hour, dt.minute, twenty_four);
            self.next_alarm_headline =
                fill("Next alarm {when}", &[("when", &format_countdown(delta))]);
            self.next_alarm_detail = format!("{} · {at}", dt.weekday_name());
        } else {
            self.next_alarm_headline = tr("No upcoming alarms").to_owned();
            self.next_alarm_detail = String::new();
        }

        // List items: 0 = hero summary card, 1.. = alarms (or empty state card).
        let count = 1 + self.alarm_rows.len().max(1);
        denial_look_gpui::keep_count(&self.alarm_list, count);
    }

    pub(super) fn alarms_screen(
        &self,
        top_pad: f32,
        bottom_pad: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let look = self.look.clone();
        island_list(
            &self.alarm_list,
            &look,
            top_pad,
            bottom_pad,
            cx,
            move |view, ix, _, cx| {
                let (opacity, offset) = view.launch.item(ix, now);
                if ix == 0 {
                    return Item::apart(
                        div()
                            .relative()
                            .top(px(offset))
                            .opacity(opacity)
                            .child(view.next_alarm_hero()),
                    );
                }
                if view.alarm_rows.is_empty() {
                    if ix == 1 {
                        return Item::apart(
                            div()
                                .relative()
                                .top(px(offset))
                                .opacity(opacity)
                                .child(view.empty_alarms_card()),
                        );
                    }
                    return Item::None;
                }
                match view.alarm_row_item(ix - 1, cx) {
                    Item::Row {
                        segment,
                        separator,
                        row,
                    } => Item::row(
                        segment,
                        separator,
                        div()
                            .relative()
                            .top(px(offset))
                            .opacity(opacity)
                            .child(row),
                    ),
                    other => other,
                }
            },
        )
        .into_any_element()
    }

    fn next_alarm_hero(&self) -> Div {
        let look = self.look.clone();
        let has_next = self.snapshot.next_alarm_epoch > 0;
        let wake_badge = {
            let (dot_color, text) = if self.snapshot.s2idle_wake_available {
                (solid(look.palette.success), tr("Wakes from sleep"))
            } else {
                (secondary(&look), tr("While awake"))
            };
            div()
                .flex_none()
                .px(px(10.))
                .py(px(5.))
                .rounded_full()
                .bg(control_fill(&look))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().size(px(7.)).rounded_full().bg(dot_color))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(solid(look.palette.foreground))
                        .child(text),
                )
        };

        island(&look)
            .p(px(18.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if has_next {
                                solid(look.palette.foreground)
                            } else {
                                secondary(&look)
                            })
                            .child(self.next_alarm_headline.clone()),
                    )
                    .children((!self.next_alarm_detail.is_empty()).then(|| {
                        div()
                            .text_size(px(13.))
                            .text_color(secondary(&look))
                            .child(self.next_alarm_detail.clone())
                    })),
            )
            .child(wake_badge)
    }

    fn empty_alarms_card(&self) -> Div {
        let look = self.look.clone();
        island(&look)
            .px(px(24.))
            .py(px(36.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .size(px(52.))
                    .rounded_full()
                    .bg(control_fill(&look))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(super::parts::render_glyph(
                        Glyph::Clock(ClockIcon::Alarm),
                        26.0,
                        solid(look.accent_text),
                    )),
            )
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(solid(look.palette.foreground))
                    .child(tr("No alarms yet")),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(secondary(&look))
                    .child(tr("Add an alarm to wake up on time.")),
            )
    }

    fn alarm_row_item(&self, ix: usize, cx: &mut Context<Self>) -> Item {
        let Some(row) = self.alarm_rows.get(ix) else {
            return Item::None;
        };
        let look = self.look.clone();
        let id_open = row.id.clone();
        let id_toggle = row.id.clone();
        let id_snooze = row.id.clone();
        let enabled = row.enabled;
        let active_ink = if enabled || row.snoozed_text.is_some() {
            solid(look.palette.foreground)
        } else {
            secondary(&look)
        };

        let mut meta = Vec::new();
        if !row.label.is_empty() {
            meta.push(row.label.clone());
        }
        meta.push(row.schedule_text.clone());
        if let Some(cd) = &row.countdown
            && row.snoozed_text.is_none()
        {
            meta.push(cd.clone());
        }
        let subtitle = meta.join(" · ");

        let snooze_pill = row.snoozed_text.clone().map(|text| {
            div()
                .pt(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .px(px(10.))
                        .py(px(3.))
                        .rounded_full()
                        .bg(solid(look.accent).opacity(0.18))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(solid(look.accent_text))
                        .child(text),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("dismiss-snooze-{id_snooze}")))
                        .px(px(10.))
                        .py(px(3.))
                        .rounded_full()
                        .bg(control_fill(&look))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(solid(look.palette.foreground))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.dismiss_alert(id_snooze.clone(), cx);
                        }))
                        .child(tr("Dismiss snooze")),
                )
        });

        let content = hoverable(
            div()
                .id(SharedString::from(format!("alarm-row-{}", row.id)))
                .px(px(18.))
                .py(px(14.))
                .flex()
                .items_center()
                .gap(px(14.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(34.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(active_ink)
                                        .child(row.time_text.clone()),
                                )
                                .children(row.period.map(|p| {
                                    div()
                                        .text_size(px(15.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(secondary(&look))
                                        .child(p)
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(secondary(&look))
                                .truncate()
                                .child(subtitle),
                        )
                        .children(snooze_pill),
                )
                .child(toggle(
                    SharedString::from(format!("alarm-toggle-{}", row.id)),
                    &look,
                    enabled,
                    self.wide,
                    cx,
                    move |this, _, cx| this.toggle_alarm(id_toggle.clone(), !enabled, cx),
                )),
            &look,
            self.wide,
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.open_edit_alarm(&id_open, window, cx);
        }));

        Item::row(Segment::at(ix, self.alarm_rows.len()), Some(18.0), content)
    }

    pub(super) fn alarm_editor_overlay(
        &self,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let editor = self.editor.shown()?;
        let progress = self.editor.progress(now);
        let live = self.editor.is_open();
        let look = self.look.clone();
        let is_edit = editor.editing_id.is_some();

        // Time display & steppers.
        let (disp_hour, am_pm) = if self.twenty_four {
            (format!("{:02}", editor.hour), None)
        } else {
            let (h12, suffix) = to_12h(editor.hour);
            (format!("{h12:02}"), Some(suffix))
        };

        let hour_col = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .child(icon_button(
                "ed-h-up",
                &look,
                Glyph::Std(Icon::Plus),
                ButtonTone::Control,
                false,
                self.wide,
                cx,
                |this, _, cx| this.adjust_editor_hour(1, cx),
            ))
            .child(
                div()
                    .w(px(84.))
                    .flex()
                    .justify_center()
                    .text_size(px(48.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(solid(look.palette.foreground))
                    .child(disp_hour),
            )
            .child(icon_button(
                "ed-h-down",
                &look,
                Glyph::Std(Icon::Minus),
                ButtonTone::Control,
                false,
                self.wide,
                cx,
                |this, _, cx| this.adjust_editor_hour(-1, cx),
            ));

        let min_col = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon_button(
                        "ed-m-up1",
                        &look,
                        Glyph::Std(Icon::Plus),
                        ButtonTone::Control,
                        false,
                        self.wide,
                        cx,
                        |this, _, cx| this.adjust_editor_minute(1, cx),
                    ))
                    .child(text_button(
                        "ed-m-up5",
                        &look,
                        "+5",
                        ButtonTone::Control,
                        true,
                        self.wide,
                        cx,
                        |this, _, cx| this.adjust_editor_minute(5, cx),
                    )),
            )
            .child(
                div()
                    .w(px(84.))
                    .flex()
                    .justify_center()
                    .text_size(px(48.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(solid(look.palette.foreground))
                    .child(format!("{:02}", editor.minute)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon_button(
                        "ed-m-dn1",
                        &look,
                        Glyph::Std(Icon::Minus),
                        ButtonTone::Control,
                        false,
                        self.wide,
                        cx,
                        |this, _, cx| this.adjust_editor_minute(-1, cx),
                    ))
                    .child(text_button(
                        "ed-m-dn5",
                        &look,
                        "-5",
                        ButtonTone::Control,
                        true,
                        self.wide,
                        cx,
                        |this, _, cx| this.adjust_editor_minute(-5, cx),
                    )),
            );

        let ampm_col = am_pm.map(|suffix| {
            let is_pm = suffix != "AM";
            let btn_h = if self.wide { 38.0 } else { TOUCH };
            let gap = 6.0;
            let accent = solid(look.accent);
            let track_bg = control_fill(&look);
            let fg = look.palette.foreground;
            let on_accent = look.on_accent;
            let radius = control_radius(&look);
            let pill = gpui_motion::eased("ed-ampm-pill", &look, is_pm, move |t| {
                div()
                    .relative()
                    .w(px(58.))
                    .h(px(btn_h * 2.0 + gap + 6.0))
                    .p(px(3.))
                    .rounded(radius)
                    .bg(track_bg)
                    .child(
                        div()
                            .absolute()
                            .left(px(3.))
                            .right(px(3.))
                            .top(px(3.0 + (btn_h + gap) * t))
                            .h(px(btn_h))
                            .rounded(px(denial_look::nested_radius(radius.as_f32(), 3.0)))
                            .bg(accent),
                    )
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .gap(px(gap))
                            .child(
                                div()
                                    .h(px(btn_h))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(solid(lerp_rgb(on_accent, fg, t)))
                                    .child("AM"),
                            )
                            .child(
                                div()
                                    .h(px(btn_h))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(solid(lerp_rgb(fg, on_accent, t)))
                                    .child("PM"),
                            ),
                    )
            });
            div()
                .pl(px(8.))
                .relative()
                .child(pill)
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .pl(px(8.))
                        .p(px(3.))
                        .flex()
                        .flex_col()
                        .gap(px(gap))
                        .child(
                            div()
                                .id("ed-am")
                                .h(px(btn_h))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.set_editor_pm(false, cx);
                                })),
                        )
                        .child(
                            div()
                                .id("ed-pm")
                                .h(px(btn_h))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.set_editor_pm(true, cx);
                                })),
                        ),
                )
        });

        let time_picker = div()
            .py(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .child(hour_col)
            .child(
                div()
                    .text_size(px(42.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(secondary(&look))
                    .child(":"),
            )
            .child(min_col)
            .children(ampm_col);

        // Weekday repeat pills.
        let weekdays = WeekdaySet::new(editor.days);
        let mut day_row = div().flex().items_center().justify_between().gap(px(6.));
        let ctrl = control_fill(&look);
        let accent = look.accent;
        let on_accent = look.on_accent;
        let fg = look.palette.foreground;
        let pill_blend = move |t: f32| -> gpui::Hsla {
            let a = ctrl.to_rgb();
            let b = solid(accent).to_rgb();
            gpui::Rgba {
                r: lerp(a.r, b.r, t),
                g: lerp(a.g, b.g, t),
                b: lerp(a.b, b.b, t),
                a: lerp(a.a, b.a, t),
            }
            .into()
        };
        for day in 0..7u8 {
            let on = weekdays.contains(day);
            let pill_size = if self.wide { 38.0 } else { 42.0 };
            let glyph = WeekdaySet::INITIALS[day as usize];
            day_row = day_row.child(
                div()
                    .id(("ed-day", day as u32))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_editor_day(day, cx);
                    }))
                    .child(gpui_motion::eased(
                        ("ed-day-fill", day as u32),
                        &look,
                        on,
                        move |t| {
                            div()
                                .size(px(pill_size))
                                .rounded_full()
                                .bg(pill_blend(t))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(solid(lerp_rgb(fg, on_accent, t)))
                                .child(glyph)
                        },
                    )),
            );
        }

        // Quick repeat presets.
        let quick_days = div().flex().flex_wrap().gap(px(6.)).children(
            [
                ("Once", WeekdaySet::NONE.0),
                ("Weekdays", WeekdaySet::WEEKDAYS.0),
                ("Weekends", WeekdaySet::WEEKENDS.0),
                ("Every day", WeekdaySet::EVERY_DAY.0),
            ]
            .into_iter()
            .map(|(label, mask)| {
                let active = editor.days == mask;
                div()
                    .id(("ed-preset-day", mask as u32))
                    .px(px(10.))
                    .py(px(4.))
                    .rounded_full()
                    .bg(if active {
                        solid(look.accent).opacity(0.22)
                    } else {
                        control_fill(&look)
                    })
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if active {
                        solid(look.accent_text)
                    } else {
                        secondary(&look)
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.set_editor_days(mask, cx);
                    }))
                    .child(tr(label))
            }),
        );

        // Tone selector with preview.
        let mut tone_chips = div().flex().flex_wrap().gap(px(8.));
        for (tone_ix, tone) in AlarmTone::ALL.into_iter().enumerate() {
            let selected = editor.tone == tone;
            let label = tr(tone.label());
            tone_chips = tone_chips.child(
                div()
                    .id(("ed-tone", tone_ix))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.set_editor_tone(tone, cx);
                    }))
                    .child(gpui_motion::eased(
                        ("ed-tone-fill", tone_ix),
                        &look,
                        selected,
                        move |t| {
                            div()
                                .h(px(34.))
                                .px(px(12.))
                                .rounded_full()
                                .bg(pill_blend(t))
                                .flex()
                                .items_center()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(solid(lerp_rgb(fg, on_accent, t)))
                                .child(label)
                        },
                    )),
            );
        }

        let preview_running = editor.previewing == Some(editor.tone);
        let preview_btn = text_button(
            "ed-preview",
            &look,
            if preview_running {
                tr("Stop")
            } else {
                tr("Preview")
            },
            ButtonTone::Control,
            true,
            true,
            cx,
            |this, _, cx| this.toggle_editor_preview(cx),
        );

        // Snooze duration pills.
        let mut snooze_row = div().flex().items_center().gap(px(8.));
        for mins in [5u8, 9, 10, 15] {
            let selected = editor.snooze_minutes == mins;
            snooze_row = snooze_row.child(
                div()
                    .id(("ed-snooze", mins as u32))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.set_editor_snooze(mins, cx);
                    }))
                    .child(gpui_motion::eased(
                        ("ed-snooze-fill", mins as u32),
                        &look,
                        selected,
                        move |t| {
                            div()
                                .h(px(34.))
                                .px(px(12.))
                                .rounded_full()
                                .bg(pill_blend(t))
                                .flex()
                                .items_center()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(solid(lerp_rgb(fg, on_accent, t)))
                                .child(format!("{mins} min"))
                        },
                    )),
            );
        }

        let vibrate_row = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(icon(Icon::Vibrate, px(18.), secondary(&look)))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(solid(look.palette.foreground))
                            .child(tr("Vibrate")),
                    ),
            )
            .child(toggle(
                "ed-vibrate",
                &look,
                editor.vibrate,
                self.wide,
                cx,
                |this, _, cx| this.toggle_editor_vibrate(cx),
            ));

        let gradual_row = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(icon(Icon::Speaker, px(18.), secondary(&look)))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(solid(look.palette.foreground))
                            .child(tr("Gradual volume")),
                    ),
            )
            .child(toggle(
                "ed-gradual",
                &look,
                editor.gradual_volume,
                self.wide,
                cx,
                |this, _, cx| this.toggle_editor_gradual(cx),
            ));

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(solid(look.palette.foreground))
                    .child(if is_edit {
                        tr("Edit alarm")
                    } else {
                        tr("New alarm")
                    }),
            )
            .child(icon_button(
                "ed-close",
                &look,
                Glyph::Std(Icon::Close),
                ButtonTone::Clear,
                true,
                self.wide,
                cx,
                |this, _, cx| this.close_editor(cx),
            ));

        let footer = div()
            .pt(px(8.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .child(div().children(is_edit.then(|| {
                text_button(
                    "ed-delete",
                    &look,
                    tr("Delete"),
                    ButtonTone::Destructive,
                    true,
                    self.wide,
                    cx,
                    |this, _, cx| this.delete_editing_alarm(cx),
                )
            })))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(text_button(
                        "ed-cancel",
                        &look,
                        tr("Cancel"),
                        ButtonTone::Control,
                        true,
                        self.wide,
                        cx,
                        |this, _, cx| this.close_editor(cx),
                    ))
                    .child(text_button(
                        "ed-save",
                        &look,
                        tr("Save"),
                        ButtonTone::Accent,
                        true,
                        self.wide,
                        cx,
                        |this, _, cx| this.save_editor(cx),
                    )),
            );

        let scroll_content = div()
            .id("alarm-editor-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(time_picker)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(secondary(&look))
                            .child(tr("Repeat")),
                    )
                    .child(day_row)
                    .child(quick_days),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(secondary(&look))
                            .child(tr("Label")),
                    )
                    .child(
                        press_anywhere(div(), &editor.label_input)
                            .h(px(TOUCH))
                            .px(px(14.))
                            .rounded(control_radius(&look))
                            .bg(control_fill(&look))
                            .flex()
                            .items_center()
                            .child(div().flex_1().min_w_0().child(editor.label_input.clone())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(secondary(&look))
                                    .child(tr("Sound")),
                            )
                            .child(preview_btn),
                    )
                    .child(tone_chips),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(secondary(&look))
                            .child(tr("Snooze")),
                    )
                    .child(snooze_row),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(vibrate_row)
                    .child(gradual_row),
            );

        let container = if self.wide {
            modal_island(&look)
                .id("alarm-editor-card")
                .relative()
                .top(px(motion::IN_RISE * (1.0 - progress)))
                .opacity(progress)
                .on_click(|_, _, cx| cx.stop_propagation())
                .w(px(480.))
                .max_h(px(620.))
                .p(px(20.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(header)
                .child(scroll_content)
                .child(footer)
        } else {
            modal_sheet(&look)
                .id("alarm-editor-card")
                .relative()
                .top(px(motion::BOTTOM_TRAVEL * 1.6 * (1.0 - progress)))
                .opacity(progress)
                .on_click(|_, _, cx| cx.stop_propagation())
                .w_full()
                .max_h(px(660.))
                .px(px(18.))
                .pt(px(16.))
                .pb(px(GESTURE_INSET + 14.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(header)
                .child(scroll_content)
                .child(footer)
        };

        Some(
            modal_layer(motion::DIM_ALPHA * progress)
                .id("alarm-editor-backdrop")
                .flex()
                .when(self.wide, |el| {
                    el.items_center().justify_center().p(px(24.))
                })
                .when(!self.wide, |el| el.items_end().justify_center())
                .when(live, |el| {
                    el.on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_editor(cx);
                    }))
                })
                .child(container),
        )
    }
}
