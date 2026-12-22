//! Alarm occurrence calculations, earliest wake selection, and time formatting.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::model::{Alarm, TimerEntry, WeekdaySet};
use crate::tz::{self, LocalDateTime};

/// Current UTC Unix timestamp in seconds.
pub fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Current UTC Unix timestamp in milliseconds.
pub fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Computes the next UTC epoch second at which `alarm` should ring, using the
/// system local timezone. Includes active snooze deadlines.
pub fn next_alarm_fire(alarm: &Alarm, now_epoch: i64) -> Option<i64> {
    next_alarm_fire_with(alarm, now_epoch, tz::local_datetime, tz::local_to_epoch)
}

/// Computes the next regular (non-snoozed) UTC epoch second for `alarm` if enabled.
pub fn next_regular_fire(alarm: &Alarm, now_epoch: i64) -> Option<i64> {
    if !alarm.enabled {
        return None;
    }
    next_regular_fire_with(alarm, now_epoch, tz::local_datetime, tz::local_to_epoch)
}

/// Generic version parameterized by timezone conversion functions for deterministic
/// unit testing across DST and midnight boundaries.
pub fn next_alarm_fire_with<FNow, FToEpoch>(
    alarm: &Alarm,
    now_epoch: i64,
    to_local: FNow,
    to_epoch: FToEpoch,
) -> Option<i64>
where
    FNow: Fn(i64) -> LocalDateTime,
    FToEpoch: Fn(i32, u8, u8, u8, u8, u8) -> i64,
{
    let snooze = alarm.snoozed_until.filter(|&ts| ts > now_epoch);
    let regular = if alarm.enabled {
        next_regular_fire_with(alarm, now_epoch, to_local, to_epoch)
    } else {
        None
    };
    match (snooze, regular) {
        (Some(s), Some(r)) => Some(s.min(r)),
        (Some(s), None) => Some(s),
        (None, Some(r)) => Some(r),
        (None, None) => None,
    }
}

fn next_regular_fire_with<FNow, FToEpoch>(
    alarm: &Alarm,
    now_epoch: i64,
    to_local: FNow,
    to_epoch: FToEpoch,
) -> Option<i64>
where
    FNow: Fn(i64) -> LocalDateTime,
    FToEpoch: Fn(i32, u8, u8, u8, u8, u8) -> i64,
{
    let now_local = to_local(now_epoch);
    let base_days = now_local.date_days();
    let repeat = WeekdaySet::new(alarm.days);

    // Search today through 8 days ahead (handles repeating on the same weekday
    // next week as well as DST edge cases).
    for offset_days in 0..=8i64 {
        let day_num = base_days + offset_days;
        let (year, month, day) = tz::civil_from_days(day_num);
        let weekday_mon0 = (day_num + 3).rem_euclid(7) as u8;
        if !repeat.is_empty() && !repeat.contains(weekday_mon0) {
            continue;
        }
        let candidate = to_epoch(year, month as u8, day as u8, alarm.hour, alarm.minute, 0);
        if candidate > now_epoch {
            return Some(candidate);
        }
    }
    None
}

/// Finds the soonest upcoming alarm `(alarm_id, epoch_secs)` across `alarms`.
pub fn next_upcoming_alarm(alarms: &[Alarm], now_epoch: i64) -> Option<(String, i64)> {
    alarms
        .iter()
        .filter_map(|alarm| next_alarm_fire(alarm, now_epoch).map(|ts| (alarm.id.clone(), ts)))
        .min_by_key(|(_, ts)| *ts)
}

/// Earliest UTC Unix second that should wake the system from `s2idle`, covering
/// both active/snoozed alarms and running countdown timers.
pub fn earliest_wake_epoch(alarms: &[Alarm], timers: &[TimerEntry], now_epoch: i64) -> Option<i64> {
    let alarm_ts = alarms
        .iter()
        .filter_map(|alarm| next_alarm_fire(alarm, now_epoch))
        .min();
    let timer_ts = timers
        .iter()
        .filter(|t| t.running)
        .filter_map(|t| t.end_epoch_ms)
        .map(|ms| ms.div_euclid(1000))
        .filter(|&ts| ts > now_epoch)
        .min();
    match (alarm_ts, timer_ts) {
        (Some(a), Some(t)) => Some(a.min(t)),
        (Some(a), None) => Some(a),
        (None, Some(t)) => Some(t),
        (None, None) => None,
    }
}

/// Formats `hour:minute` in 24-hour (`"07:05"`) or 12-hour (`"7:05 AM"`).
pub fn format_time(hour: u8, minute: u8, twenty_four: bool) -> String {
    let hour = hour % 24;
    let minute = minute % 60;
    if twenty_four {
        format!("{hour:02}:{minute:02}")
    } else {
        let (h12, suffix) = to_12h(hour);
        format!("{h12}:{minute:02} {suffix}")
    }
}

/// Splits `hour` (0..=23) into `(1..=12, "AM" | "PM")`.
pub const fn to_12h(hour: u8) -> (u8, &'static str) {
    let h = hour % 24;
    let suffix = if h < 12 { "AM" } else { "PM" };
    let h12 = match h % 12 {
        0 => 12,
        v => v,
    };
    (h12, suffix)
}

/// Formats `hour:minute:second` in 24-hour (`"07:05:09"`) or 12-hour (`"7:05:09 AM"`).
pub fn format_time_with_seconds(hour: u8, minute: u8, second: u8, twenty_four: bool) -> String {
    let hour = hour % 24;
    let minute = minute % 60;
    let second = second % 60;
    if twenty_four {
        format!("{hour:02}:{minute:02}:{second:02}")
    } else {
        let (h12, suffix) = to_12h(hour);
        format!("{h12}:{minute:02}:{second:02} {suffix}")
    }
}

/// Formats remaining time until an alarm (e.g. `"in 7h 14m"`, `"in 42 min"`).
pub fn format_countdown(delta_secs: i64) -> String {
    if delta_secs <= 0 {
        return "now".to_owned();
    }
    if delta_secs < 60 {
        return "in less than a minute".to_owned();
    }
    // Round up partial minutes past the first minute only when >= 30s so
    // an alarm set 1 min from now reads "in 1 min" cleanly.
    let total_mins = (delta_secs + 59) / 60;
    let days = total_mins / (24 * 60);
    let hours = (total_mins % (24 * 60)) / 60;
    let mins = total_mins % 60;
    if days > 0 {
        if hours > 0 {
            format!("in {days}d {hours}h")
        } else {
            format!("in {days}d")
        }
    } else if hours > 0 {
        if mins > 0 {
            format!("in {hours}h {mins}m")
        } else {
            format!("in {hours}h")
        }
    } else {
        format!("in {mins} min")
    }
}

/// Formats a timer duration in milliseconds (`"05:00"` or `"1:05:30"`).
pub fn format_duration_ms(ms: u64) -> String {
    let total_secs = ms.div_ceil(1000);
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

/// Formats a stopwatch elapsed duration in milliseconds (`"01:23.45"` or `"1:01:23.45"`).
pub fn format_stopwatch_ms(ms: u64) -> String {
    let centis = (ms / 10) % 100;
    let total_secs = ms / 1000;
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}.{centis:02}")
    } else {
        format!("{mins:02}:{secs:02}.{centis:02}")
    }
}

/// Reads Denial's `localization.twentyFourHourClock` setting (defaults to true).
pub fn read_twenty_four_hour_clock() -> bool {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("denial/settings.json"));
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|dir| dir.join("denial/settings.json"));
    for path in [runtime, config].into_iter().flatten() {
        if let Ok(bytes) = std::fs::read(path)
            && let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && let Some(flag) = json["localization"]["twentyFourHourClock"].as_bool()
        {
            return flag;
        }
    }
    true
}

/// Reads Denial's `sound.vibration` / `sound.vibrationStrength` settings (0..=200).
pub fn read_vibration_strength() -> u8 {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("denial/settings.json"));
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|dir| dir.join("denial/settings.json"));
    for path in [runtime, config].into_iter().flatten() {
        if let Ok(bytes) = std::fs::read(path)
            && let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes)
        {
            let sound = &json["sound"];
            if sound["vibration"].as_bool() == Some(false) {
                return 0;
            }
            if let Some(strength) = sound["vibrationStrength"].as_f64()
                && strength.is_finite()
            {
                return (strength.clamp(0.0, 2.0) * 100.0).round() as u8;
            }
            return 100;
        }
    }
    100
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tz::{datetime_with_offset, days_from_civil};

    fn utc_local(epoch: i64) -> LocalDateTime {
        datetime_with_offset(epoch, 0, false)
    }

    fn utc_epoch(y: i32, m: u8, d: u8, h: u8, min: u8, s: u8) -> i64 {
        days_from_civil(y, m as u32, d as u32) * 86_400
            + i64::from(h) * 3600
            + i64::from(min) * 60
            + i64::from(s)
    }

    #[test]
    fn oneshot_alarm_fires_today_or_tomorrow() {
        // 2026-12-22 10:00:00 UTC (Tuesday)
        let now = utc_epoch(2026, 12, 22, 10, 0, 0);

        let later_today = Alarm::new("1".into(), 14, 30);
        assert_eq!(
            next_alarm_fire_with(&later_today, now, utc_local, utc_epoch),
            Some(utc_epoch(2026, 12, 22, 14, 30, 0))
        );

        let already_passed = Alarm::new("2".into(), 7, 0);
        assert_eq!(
            next_alarm_fire_with(&already_passed, now, utc_local, utc_epoch),
            Some(utc_epoch(2026, 12, 23, 7, 0, 0))
        );

        // Exact current second must roll to tomorrow so we never double-fire.
        let exact_now = Alarm::new("3".into(), 10, 0);
        assert_eq!(
            next_alarm_fire_with(&exact_now, now, utc_local, utc_epoch),
            Some(utc_epoch(2026, 12, 23, 10, 0, 0))
        );
    }

    #[test]
    fn repeating_alarm_picks_matching_weekday() {
        // 2026-12-22 is Tuesday (weekday_mon0 = 1), 10:00 UTC.
        let now = utc_epoch(2026, 12, 22, 10, 0, 0);
        let mut alarm = Alarm::new("1".into(), 7, 0);
        // Monday (bit 0) and Friday (bit 4).
        alarm.days = (1 << 0) | (1 << 4);
        // Next matching is Friday 2026-12-25 07:00.
        assert_eq!(
            next_alarm_fire_with(&alarm, now, utc_local, utc_epoch),
            Some(utc_epoch(2026, 12, 25, 7, 0, 0))
        );

        // If only Tuesday and already passed at 10:00, next is next Tuesday Dec 29.
        alarm.days = 1 << 1;
        assert_eq!(
            next_alarm_fire_with(&alarm, now, utc_local, utc_epoch),
            Some(utc_epoch(2026, 12, 29, 7, 0, 0))
        );
    }

    #[test]
    fn snoozed_alarm_takes_precedence() {
        let now = utc_epoch(2026, 12, 22, 7, 0, 0);
        let mut alarm = Alarm::new("1".into(), 7, 0);
        alarm.snoozed_until = Some(now + 540);
        assert_eq!(
            next_alarm_fire_with(&alarm, now, utc_local, utc_epoch),
            Some(now + 540)
        );

        // Disabled alarm with active snooze still fires its snooze.
        alarm.enabled = false;
        assert_eq!(
            next_alarm_fire_with(&alarm, now, utc_local, utc_epoch),
            Some(now + 540)
        );
    }

    #[test]
    fn formatting_helpers() {
        assert_eq!(format_time(0, 5, true), "00:05");
        assert_eq!(format_time(0, 5, false), "12:05 AM");
        assert_eq!(format_time(13, 45, false), "1:45 PM");
        assert_eq!(format_countdown(30), "in less than a minute");
        assert_eq!(format_countdown(60), "in 1 min");
        assert_eq!(format_countdown(3600 * 7 + 60 * 14), "in 7h 14m");
        assert_eq!(format_duration_ms(300_000), "05:00");
        assert_eq!(format_duration_ms(3_665_000), "1:01:05");
        assert_eq!(format_stopwatch_ms(83_450), "01:23.45");
    }
}
