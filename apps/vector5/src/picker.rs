//! What a page's date, time and color fields open on the sheet: a month to
//! pick a day of, the hours and minutes, or colors.

use denial_look::PRESSED_FILL;
use denial_look::mobile::TOUCH;
use denial_look_gpui::{Icon, color, control_radius, icon, list_state, solid};
use gpui::{
    AnyElement, Context, FontWeight, ListState, SharedString, div, hsla, list, prelude::*, px,
};

use crate::browser::Browser;

/// The colors, across and down.
const HUES: usize = 9;
const SHADES: usize = 5;
/// How many hours and minutes are seen at once.
const TIMES: f32 = 5.0;
const TIME: f32 = 44.0;

/// What a field takes, as Firefox says it.
#[derive(Clone, Default)]
pub struct Pick {
    /// As the field has it: "2026-12-22", "15:30", both with a T between, or
    /// "#39c5bb".
    pub value: String,
    pub date: bool,
    pub time: bool,
    /// The first and the last day there are.
    pub min: Option<Day>,
    pub max: Option<Day>,
    /// Their names, the weekdays from the first of the week.
    pub months: Vec<SharedString>,
    pub weekdays: Vec<SharedString>,
    /// The weekday the week starts with, 0 for Sunday.
    pub first: i64,
}

/// Year, month from 1, day.
pub type Day = (i64, i64, i64);

pub struct Picker {
    pick: Pick,
    day: Day,
    /// The month that shows.
    shown: (i64, i64),
    hour: usize,
    minute: usize,
    /// Red, green and blue.
    color: u32,
    hours: ListState,
    minutes: ListState,
}

pub fn parse_day(text: &str) -> Option<Day> {
    let mut parts = text.splitn(3, '-').map(|part| part.parse().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

/// Days since 1970, of the proleptic Gregorian calendar.
fn days_to(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let of_era = year.rem_euclid(400);
    let of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    year.div_euclid(400) * 146_097 + day_of_era - 719_468
}

fn month_length(year: i64, month: i64) -> i64 {
    let (next_year, next) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    days_to(next_year, next, 1) - days_to(year, month, 1)
}

/// 0 for Sunday.
fn weekday(year: i64, month: i64, day: i64) -> i64 {
    (days_to(year, month, day) + 4).rem_euclid(7)
}

/// The color at a place in the grid: grays in the first column, then the hues.
fn swatch(shade: usize, hue: usize) -> u32 {
    let light = 0.88 - 0.78 * shade as f32 / (SHADES - 1) as f32;
    let color = if hue == 0 {
        hsla(0., 0., 1.0 - shade as f32 / (SHADES - 1) as f32, 1.)
    } else {
        hsla((hue - 1) as f32 / (HUES - 1) as f32, 0.8, light, 1.)
    };
    let gpui::Rgba { r, g, b, .. } = color.into();
    let byte = |part: f32| (part * 255.0).round() as u32;
    byte(r) << 16 | byte(g) << 8 | byte(b)
}

impl Picker {
    pub fn new(pick: Pick) -> Self {
        let (date, time) = match pick.value.split_once('T') {
            Some(both) => both,
            None if pick.date => (pick.value.as_str(), ""),
            None => ("", pick.value.as_str()),
        };
        let day = parse_day(date).unwrap_or((1970, 1, 1));
        let mut clock = time.split(':').map(|part| part.parse().unwrap_or(0));
        let hour = clock.next().unwrap_or(0).min(23);
        let minute = clock.next().unwrap_or(0).min(59);
        let color = pick.value.strip_prefix('#');
        let color = color.and_then(|hex| u32::from_str_radix(hex, 16).ok());
        let around = |at: usize, count| {
            let state = list_state(count);
            state.scroll_to(gpui::ListOffset {
                item_ix: at.saturating_sub(2),
                offset_in_item: px(0.),
            });
            state
        };
        Self {
            day,
            shown: (day.0, day.1),
            hour,
            minute,
            color: color.unwrap_or(0),
            hours: around(hour, 24),
            minutes: around(minute, 60),
            pick,
        }
    }

    /// What the field gets.
    pub fn value(&self) -> String {
        let (year, month, day) = self.day;
        let date = format!("{year:04}-{month:02}-{day:02}");
        let time = format!("{:02}:{:02}", self.hour, self.minute);
        match (self.pick.date, self.pick.time) {
            (true, true) => format!("{date}T{time}"),
            (true, false) => date,
            (false, true) => time,
            (false, false) => format!("#{:06x}", self.color),
        }
    }

    fn turn(&mut self, months: i64) {
        let at = self.shown.0 * 12 + self.shown.1 - 1 + months;
        self.shown = (at.div_euclid(12).clamp(1, 9999), at.rem_euclid(12) + 1);
    }

    fn allows(&self, day: Day) -> bool {
        self.pick.min.is_none_or(|min| day >= min) && self.pick.max.is_none_or(|max| day <= max)
    }
}

impl Browser {
    /// Changes what is picked.
    fn pick(&mut self, change: impl FnOnce(&mut Picker), cx: &mut Context<Self>) {
        if let Some(picker) = self.sheet.as_mut().and_then(|sheet| sheet.picker.as_mut()) {
            change(picker);
            cx.notify();
        }
    }

    pub(crate) fn picker_element(&self, picker: &Picker, cx: &mut Context<Self>) -> AnyElement {
        let Pick { date, time, .. } = picker.pick;
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(16.))
            .when(date, |parts| parts.child(self.month(picker, cx)))
            .when(time, |parts| {
                parts.child(
                    div()
                        .flex()
                        .justify_center()
                        .gap(px(12.))
                        .child(self.clock("hours", &picker.hours, cx))
                        .child(self.clock("minutes", &picker.minutes, cx)),
                )
            })
            .when(!date && !time, |parts| parts.child(self.colors(picker, cx)))
            .into_any_element()
    }

    fn month(&self, picker: &Picker, cx: &mut Context<Self>) -> AnyElement {
        let (year, month) = picker.shown;
        let name = picker.pick.months.get(month as usize - 1);
        let secondary = solid(self.look.palette.secondary);
        let foreground = self.look.palette.foreground;
        let turn = |id, label: Option<&'static str>, months: i64, cx: &mut Context<Self>| {
            let glyph = if months < 0 {
                Icon::Back
            } else {
                Icon::Chevron
            };
            self.press(id, cx, move |this, _, cx| {
                this.pick(|picker| picker.turn(months), cx)
            })
            .map(|button| match label {
                Some(label) => button.text_size(px(20.)).text_color(secondary).child(label),
                None => button.child(icon(glyph, px(20.), secondary)),
            })
        };
        let title = div()
            .flex_1()
            .text_center()
            .font_weight(FontWeight::SEMIBOLD)
            .child(format!("{} {year}", name.cloned().unwrap_or_default()));
        let header = div()
            .flex()
            .items_center()
            .child(turn("year-before", Some("«"), -12, cx))
            .child(turn("month-before", None, -1, cx))
            .child(title)
            .child(turn("month-after", None, 1, cx))
            .child(turn("year-after", Some("»"), 12, cx));
        let cell = || {
            div()
                .flex_1()
                .h(px(40.))
                .flex()
                .items_center()
                .justify_center()
        };
        let blank = (weekday(year, month, 1) - picker.pick.first).rem_euclid(7);
        let length = month_length(year, month);
        let weeks = (0..6).map(|week| {
            div().flex().children((0..7).map(|at| {
                let day = week * 7 + at - blank + 1;
                if !(1..=length).contains(&day) {
                    return cell().into_any_element();
                }
                let at = (year, month, day);
                let chosen = picker.day == at;
                let allowed = picker.allows(at);
                cell()
                    .id(("day", day as usize))
                    .rounded(control_radius(&self.look))
                    .child(day.to_string())
                    .when(!allowed, |cell| cell.opacity(0.3))
                    .when(chosen, |cell| {
                        cell.bg(solid(self.look.accent))
                            .text_color(solid(self.look.on_accent))
                    })
                    .when(allowed, |cell| {
                        self.hovers(cell.cursor_pointer())
                            .active(move |style| style.bg(color(foreground, PRESSED_FILL)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pick(|picker| picker.day = at, cx)
                            }))
                    })
                    .into_any_element()
            }))
        });
        let weekdays = picker.pick.weekdays.iter().map(|name| {
            cell()
                .h(px(24.))
                .text_size(px(12.))
                .text_color(secondary)
                .child(name.clone())
        });
        div()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex().children(weekdays))
            .children(weeks)
            .into_any_element()
    }

    /// The hours or the minutes, to scroll and tap.
    fn clock(&self, name: &'static str, state: &ListState, cx: &mut Context<Self>) -> AnyElement {
        let hours = name == "hours";
        div()
            .w(px(96.))
            .h(px(TIMES * TIME))
            .child(
                list(
                    state.clone(),
                    cx.processor(move |this, at: usize, _, cx| {
                        let picker = this.sheet.as_ref().and_then(|sheet| sheet.picker.as_ref());
                        let chosen = picker.is_some_and(|picker| {
                            at == if hours { picker.hour } else { picker.minute }
                        });
                        div()
                            .id((name, at))
                            .h(px(TIME))
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(control_radius(&this.look))
                            .text_size(px(20.))
                            .cursor_pointer()
                            .when(chosen, |cell| {
                                cell.bg(solid(this.look.accent))
                                    .text_color(solid(this.look.on_accent))
                            })
                            .map(|cell| this.hovers(cell))
                            .child(format!("{at:02}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pick(
                                    |picker| {
                                        if hours {
                                            picker.hour = at;
                                        } else {
                                            picker.minute = at;
                                        }
                                    },
                                    cx,
                                )
                            }))
                            .into_any_element()
                    }),
                )
                .size_full(),
            )
            .into_any_element()
    }

    fn colors(&self, picker: &Picker, cx: &mut Context<Self>) -> AnyElement {
        let radius = control_radius(&self.look);
        let rows = (0..SHADES).map(|shade| {
            div().flex().gap(px(6.)).children((0..HUES).map(|hue| {
                let value = swatch(shade, hue);
                div()
                    .id(("color", shade * HUES + hue))
                    .flex_1()
                    .h(px(36.))
                    .rounded(radius.min(px(10.)))
                    .bg(solid(value))
                    .cursor_pointer()
                    .map(|cell| self.hovers(cell))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pick(|picker| picker.color = value, cx)
                    }))
            }))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .h(px(TOUCH))
                    .mb(px(4.))
                    .rounded(radius)
                    .bg(solid(picker.color)),
            )
            .children(rows)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_calendar_is_right() {
        assert_eq!(days_to(1970, 1, 1), 0);
        assert_eq!(days_to(2000, 3, 1), 11_017);
        assert_eq!(weekday(2026, 12, 22), 2);
        assert_eq!(month_length(2024, 2), 29);
        assert_eq!(month_length(1900, 2), 28);
        assert_eq!(month_length(2026, 12), 31);
    }

    #[test]
    fn a_field_gets_back_what_it_had() {
        for (value, date, time) in [
            ("2026-12-22T09:05", true, true),
            ("2026-02-01", true, false),
            ("23:59", false, true),
            ("#39c5bb", false, false),
        ] {
            let pick = Pick {
                value: value.into(),
                date,
                time,
                ..Default::default()
            };
            assert_eq!(Picker::new(pick).value(), value);
        }
    }

    #[test]
    fn months_turn_over_the_year() {
        let mut picker = Picker::new(Pick {
            value: "2026-12-22".into(),
            date: true,
            ..Default::default()
        });
        picker.turn(1);
        assert_eq!(picker.shown, (2027, 1));
        picker.turn(-13);
        assert_eq!(picker.shown, (2025, 12));
    }
}
