//! The call log, and how its numbers, times and lengths read.

use crate::voice::LoggedCall;
use denial_look::clock;
use denial_look::words::{Language, fill, language, tr};
use gpui::SharedString;

/// What happened to a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Outgoing,
    Incoming,
    /// Rang here and was not answered.
    Missed,
    /// Rang here and was turned down.
    Declined,
}

impl Direction {
    pub fn label(self) -> &'static str {
        match self {
            Direction::Outgoing => tr("Outgoing"),
            Direction::Incoming => tr("Incoming"),
            Direction::Missed => tr("Missed"),
            Direction::Declined => tr("Declined"),
        }
    }
}

/// One call in the log.
#[derive(Clone)]
pub struct Call {
    pub id: u64,
    /// As dialled, or as the caller's number came in.
    pub number: String,
    pub direction: Direction,
    /// Unix time it started ringing.
    pub time: i64,
    pub written: Written,
    /// Seconds talked; 0 for one that was never answered.
    pub talked: u64,
    /// The slot of the SIM it was on, 0 where unknown.
    pub slot: u8,
    /// One of the made-up calls of `samples`.
    pub sample: bool,
}

/// A call of dmail's log, on the SIM in `slot`, as the app shows it.
pub fn logged(row: LoggedCall, slot: u8) -> Call {
    let (id, number, direction, outcome, started, connected, ended) = row;
    let direction = match (direction.as_str(), outcome.as_str()) {
        ("out", _) => Direction::Outgoing,
        (_, "missed") => Direction::Missed,
        (_, "declined") => Direction::Declined,
        _ => Direction::Incoming,
    };
    let talked = if connected > 0 { ended - connected } else { 0 };
    Call {
        id,
        number,
        direction,
        time: started,
        written: Written::new(started),
        talked: talked.max(0) as u64,
        slot,
        sample: false,
    }
}

impl Call {
    /// "Outgoing call, 4 min", "Missed call", as a call's history reads.
    pub fn summary(&self) -> String {
        match (self.direction, self.talked) {
            (Direction::Missed, _) => tr("Missed call").into(),
            (Direction::Declined, _) => tr("Declined call").into(),
            (Direction::Outgoing, 0) => tr("Outgoing call, not answered").into(),
            (direction, talked) => fill(
                "{direction} call, {length}",
                &[
                    ("direction", direction.label()),
                    ("length", &length(talked)),
                ],
            ),
        }
    }
}

/// A call's length: "35 s", "4 min", "1 h 12 min".
pub fn length(seconds: u64) -> String {
    match seconds {
        0..60 => fill("{seconds} s", &[("seconds", &seconds.to_string())]),
        60..3600 => fill("{minutes} min", &[("minutes", &(seconds / 60).to_string())]),
        _ if seconds % 3600 < 60 => fill("{hours} h", &[("hours", &(seconds / 3600).to_string())]),
        _ => fill(
            "{hours} h {minutes} min",
            &[
                ("hours", &(seconds / 3600).to_string()),
                ("minutes", &(seconds % 3600 / 60).to_string()),
            ],
        ),
    }
}

/// A running call's clock: "02:14", "1:02:14".
pub fn timer(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// A name's initials; a number has none.
pub fn initials(name: &str) -> String {
    if !name.chars().any(char::is_alphabetic) {
        return "#".into();
    }
    name.split_whitespace()
        .filter_map(|word| word.chars().next())
        .take(2)
        .collect()
}

/// The letter a name lists under: its first letter, upper case, or # when
/// it starts with none.
pub fn letter(name: &str) -> String {
    match name.chars().next() {
        Some(first) if first.is_alphabetic() => first.to_uppercase().collect(),
        _ => "#".into(),
    }
}

/// The digits of a number as typed, for matching part of one.
pub fn digits(number: &str) -> String {
    number.chars().filter(char::is_ascii_digit).collect()
}

/// A Unix time in the phone's time zone.
struct Local {
    /// Days since 1970-01-01 in local time.
    day: i64,
    weekday: usize,
    month: usize,
    month_day: i32,
    year: i32,
    hour: i32,
    minute: i32,
}

fn local(time: i64) -> Local {
    // SAFETY: localtime_r only writes the tm it is given.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&(time as libc::time_t), &mut tm);
        tm
    };
    Local {
        day: (time + tm.tm_gmtoff).div_euclid(86_400),
        weekday: tm.tm_wday.clamp(0, 6) as usize,
        month: tm.tm_mon.clamp(0, 11) as usize,
        month_day: tm.tm_mday,
        year: tm.tm_year + 1900,
        hour: tm.tm_hour,
        minute: tm.tm_min,
    }
}

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub fn same_day(a: i64, b: i64) -> bool {
    local(a).day == local(b).day
}

/// Days from `time` to `now`, by the calendar: 0 today, 1 yesterday.
pub fn days_ago(time: i64, now: i64) -> i64 {
    local(now).day - local(time).day
}

/// A time as the screens write it. It is written as the time comes in, and
/// again once `Today` is another, so that drawing only reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Written {
    /// "18:02", or "6:02 PM".
    pub clock: SharedString,
    /// Today, Yesterday, a weekday within the week, else the date.
    pub day: SharedString,
    /// The clock for today, the day otherwise.
    pub short: SharedString,
    /// "Today 18:02", or "21 Oct 2026, 18:02" beyond the week.
    pub full: SharedString,
}

impl Written {
    pub fn new(time: i64) -> Self {
        Self::on(&local(time), &local(now()))
    }

    fn on(t: &Local, today: &Local) -> Self {
        let clock = clock::time(t.hour, t.minute);
        let ago = today.day - t.day;
        let month_day = t.month_day.to_string();
        let month = tr(MONTHS[t.month]);
        let year = t.year.to_string();
        let day = match ago {
            0 => tr("Today").into(),
            1 => tr("Yesterday").into(),
            2..=6 => tr(WEEKDAYS[t.weekday]).into(),
            _ if t.year == today.year => {
                fill("{day} {month}", &[("day", &month_day), ("month", month)])
            }
            _ => fill(
                "{day} {month} {year}",
                &[("day", &month_day), ("month", month), ("year", &year)],
            ),
        };
        let full = if ago <= 6 {
            format!("{day} {clock}")
        } else {
            fill(
                "{day} {month} {year}, {time}",
                &[
                    ("day", &month_day),
                    ("month", month),
                    ("year", &year),
                    ("time", &clock),
                ],
            )
        };
        let (clock, day) = (SharedString::from(clock), SharedString::from(day));
        Self {
            short: if ago == 0 { clock.clone() } else { day.clone() },
            clock,
            day,
            full: full.into(),
        }
    }
}

/// What a written time follows besides the time itself.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Today {
    day: i64,
    twenty_four_hour: bool,
    language: Language,
}

impl Today {
    pub fn now() -> Self {
        Self {
            day: local(now()).day,
            twenty_four_hour: clock::twenty_four_hour(),
            language: language(),
        }
    }
}

/// Formats an ISO birthday (`YYYY-MM-DD` or `--MM-DD`) in the app's locale;
/// non-ISO strings pass through as written.
pub fn birthday(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("--")
        && let Some((m, d)) = rest.split_once('-')
        && let (Ok(month), Ok(day)) = (m.parse::<usize>(), d.parse::<u32>())
        && (1..=12).contains(&month)
        && (1..=31).contains(&day)
    {
        return fill(
            "{day} {month}",
            &[("day", &day.to_string()), ("month", tr(MONTHS[month - 1]))],
        );
    }
    let mut parts = trimmed.split('-');
    if let (Some(y), Some(m), Some(d), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
        && y.len() == 4
        && let (Ok(year), Ok(month), Ok(day)) =
            (y.parse::<i32>(), m.parse::<usize>(), d.parse::<u32>())
        && (1..=12).contains(&month)
        && (1..=31).contains(&day)
    {
        return fill(
            "{day} {month} {year}",
            &[
                ("day", &day.to_string()),
                ("month", tr(MONTHS[month - 1])),
                ("year", &year.to_string()),
            ],
        );
    }
    trimmed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_and_timers_read_as_on_a_phone() {
        assert_eq!(length(35), "35 s");
        assert_eq!(length(245), "4 min");
        assert_eq!(length(3600), "1 h");
        assert_eq!(length(4330), "1 h 12 min");
        assert_eq!(timer(134), "02:14");
        assert_eq!(timer(3734), "1:02:14");
    }

    #[test]
    fn times_are_written_by_how_long_ago_they_are() {
        // Wednesday 30 December 2026, 17:59.
        let at = |days_before: i64, weekday, month_day, month, year| Local {
            day: 20_817 - days_before,
            weekday,
            month,
            month_day,
            year,
            hour: 17,
            minute: 59,
        };
        let today = at(0, 3, 30, 11, 2026);
        let written = |t: Local| {
            let written = Written::on(&t, &today);
            assert_eq!(written.clock, "17:59");
            [written.short, written.day, written.full].map(String::from)
        };
        assert_eq!(
            written(at(0, 3, 30, 11, 2026)),
            ["17:59", "Today", "Today 17:59"]
        );
        assert_eq!(
            written(at(1, 2, 29, 11, 2026)),
            ["Yesterday", "Yesterday", "Yesterday 17:59"]
        );
        assert_eq!(written(at(6, 4, 24, 11, 2026)), ["Thu", "Thu", "Thu 17:59"]);
        assert_eq!(
            written(at(70, 3, 21, 9, 2026)),
            ["21 Oct", "21 Oct", "21 Oct 2026, 17:59"]
        );
        assert_eq!(
            written(at(364, 3, 31, 11, 2025)),
            ["31 Dec 2025", "31 Dec 2025", "31 Dec 2025, 17:59"]
        );
    }

    #[test]
    fn names_list_under_their_first_letter() {
        assert_eq!(letter("élodie"), "É");
        assert_eq!(letter("+44 7700"), "#");
        assert_eq!(initials("Giulia Rinaldi"), "GR");
        assert_eq!(initials("+447700900123"), "#");
    }

    #[test]
    fn formats_iso_birthdays_and_keeps_others() {
        assert_eq!(birthday("1992-05-14"), "14 May 1992");
        assert_eq!(birthday("--05-14"), "14 May");
        assert_eq!(birthday("May 14"), "May 14");
    }
}
