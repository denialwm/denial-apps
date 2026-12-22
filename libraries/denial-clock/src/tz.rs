//! Local and IANA timezone lookup without external crates.
//!
//! System local time uses POSIX `tzset()` + `localtime_r()` + `mktime()`, so it
//! always tracks `/etc/localtime` changes from `systemd-timedated`. Arbitrary
//! world clock timezones are resolved directly from `/usr/share/zoneinfo/`
//! (TZif v1/v2/v3 binary files with POSIX TZ footer support), avoiding any
//! unsafe process-global `TZ` mutation.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use crate::model::WeekdaySet;

/// Broken-down civil date and time in a timezone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: i32,
    /// 1..=12
    pub month: u8,
    /// 1..=31
    pub day: u8,
    /// 0..=23
    pub hour: u8,
    /// 0..=59
    pub minute: u8,
    /// 0..=59
    pub second: u8,
    /// 0 = Monday .. 6 = Sunday
    pub weekday_mon0: u8,
    /// Offset from UTC in seconds (east positive).
    pub utc_offset_secs: i32,
    pub is_dst: bool,
}

impl LocalDateTime {
    pub fn weekday_name(&self) -> &'static str {
        const NAMES: [&str; 7] = [
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
            "Sunday",
        ];
        NAMES[self.weekday_mon0 as usize % 7]
    }

    pub fn weekday_short(&self) -> &'static str {
        WeekdaySet::SHORT_NAMES[self.weekday_mon0 as usize % 7]
    }

    pub fn month_short(&self) -> &'static str {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        MONTHS[(self.month.saturating_sub(1) as usize) % 12]
    }

    pub fn date_days(&self) -> i64 {
        days_from_civil(self.year, self.month as u32, self.day as u32)
    }

    pub fn utc_offset_label(&self) -> String {
        let sign = if self.utc_offset_secs >= 0 { '+' } else { '-' };
        let abs = self.utc_offset_secs.unsigned_abs();
        let hours = abs / 3600;
        let minutes = (abs % 3600) / 60;
        if minutes == 0 {
            format!("UTC{sign}{hours}")
        } else {
            format!("UTC{sign}{hours}:{minutes:02}")
        }
    }
}

/// Curated world cities (`(city, region, iana_zone)`), ordered west to east.
pub const WORLD_CITIES: &[(&str, &str, &str)] = &[
    ("Honolulu", "United States", "Pacific/Honolulu"),
    ("Anchorage", "United States", "America/Anchorage"),
    ("Vancouver", "Canada", "America/Vancouver"),
    ("San Francisco", "United States", "America/Los_Angeles"),
    ("Los Angeles", "United States", "America/Los_Angeles"),
    ("Phoenix", "United States", "America/Phoenix"),
    ("Denver", "United States", "America/Denver"),
    ("Mexico City", "Mexico", "America/Mexico_City"),
    ("Chicago", "United States", "America/Chicago"),
    ("Bogota", "Colombia", "America/Bogota"),
    ("Lima", "Peru", "America/Lima"),
    ("Toronto", "Canada", "America/Toronto"),
    ("New York", "United States", "America/New_York"),
    ("Santiago", "Chile", "America/Santiago"),
    (
        "Buenos Aires",
        "Argentina",
        "America/Argentina/Buenos_Aires",
    ),
    ("Sao Paulo", "Brazil", "America/Sao_Paulo"),
    ("Reykjavik", "Iceland", "Atlantic/Reykjavik"),
    ("UTC", "Universal Time", "UTC"),
    ("Dublin", "Ireland", "Europe/Dublin"),
    ("Lisbon", "Portugal", "Europe/Lisbon"),
    ("London", "United Kingdom", "Europe/London"),
    ("Casablanca", "Morocco", "Africa/Casablanca"),
    ("Lagos", "Nigeria", "Africa/Lagos"),
    ("Madrid", "Spain", "Europe/Madrid"),
    ("Paris", "France", "Europe/Paris"),
    ("Amsterdam", "Netherlands", "Europe/Amsterdam"),
    ("Zurich", "Switzerland", "Europe/Zurich"),
    ("Berlin", "Germany", "Europe/Berlin"),
    ("Rome", "Italy", "Europe/Rome"),
    ("Stockholm", "Sweden", "Europe/Stockholm"),
    ("Warsaw", "Poland", "Europe/Warsaw"),
    ("Vienna", "Austria", "Europe/Vienna"),
    ("Prague", "Czechia", "Europe/Prague"),
    ("Cairo", "Egypt", "Africa/Cairo"),
    ("Johannesburg", "South Africa", "Africa/Johannesburg"),
    ("Athens", "Greece", "Europe/Athens"),
    ("Helsinki", "Finland", "Europe/Helsinki"),
    ("Kyiv", "Ukraine", "Europe/Kyiv"),
    ("Jerusalem", "Israel", "Asia/Jerusalem"),
    ("Istanbul", "Turkey", "Europe/Istanbul"),
    ("Nairobi", "Kenya", "Africa/Nairobi"),
    ("Riyadh", "Saudi Arabia", "Asia/Riyadh"),
    ("Moscow", "Russia", "Europe/Moscow"),
    ("Dubai", "United Arab Emirates", "Asia/Dubai"),
    ("Karachi", "Pakistan", "Asia/Karachi"),
    ("Mumbai", "India", "Asia/Kolkata"),
    ("Bengaluru", "India", "Asia/Kolkata"),
    ("New Delhi", "India", "Asia/Kolkata"),
    ("Kathmandu", "Nepal", "Asia/Kathmandu"),
    ("Dhaka", "Bangladesh", "Asia/Dhaka"),
    ("Bangkok", "Thailand", "Asia/Bangkok"),
    ("Jakarta", "Indonesia", "Asia/Jakarta"),
    ("Ho Chi Minh City", "Vietnam", "Asia/Ho_Chi_Minh"),
    ("Singapore", "Singapore", "Asia/Singapore"),
    ("Kuala Lumpur", "Malaysia", "Asia/Kuala_Lumpur"),
    ("Hong Kong", "China", "Asia/Hong_Kong"),
    ("Shanghai", "China", "Asia/Shanghai"),
    ("Beijing", "China", "Asia/Shanghai"),
    ("Taipei", "Taiwan", "Asia/Taipei"),
    ("Manila", "Philippines", "Asia/Manila"),
    ("Perth", "Australia", "Australia/Perth"),
    ("Seoul", "South Korea", "Asia/Seoul"),
    ("Tokyo", "Japan", "Asia/Tokyo"),
    ("Adelaide", "Australia", "Australia/Adelaide"),
    ("Brisbane", "Australia", "Australia/Brisbane"),
    ("Sydney", "Australia", "Australia/Sydney"),
    ("Melbourne", "Australia", "Australia/Melbourne"),
    ("Auckland", "New Zealand", "Pacific/Auckland"),
];

unsafe extern "C" {
    fn tzset();
}

/// Converts a UTC Unix timestamp (seconds) into system local date and time.
pub fn local_datetime(epoch_secs: i64) -> LocalDateTime {
    let ts = epoch_secs as libc::time_t;
    // SAFETY: tzset refreshes timezone info; localtime_r writes into our stack `tm`.
    let tm = unsafe {
        tzset();
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&ts, &mut tm);
        tm
    };
    LocalDateTime {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1).clamp(1, 12) as u8,
        day: tm.tm_mday.clamp(1, 31) as u8,
        hour: tm.tm_hour.clamp(0, 23) as u8,
        minute: tm.tm_min.clamp(0, 59) as u8,
        second: tm.tm_sec.clamp(0, 59) as u8,
        weekday_mon0: WeekdaySet::from_tm_wday(tm.tm_wday),
        utc_offset_secs: tm.tm_gmtoff as i32,
        is_dst: tm.tm_isdst > 0,
    }
}

/// Converts a local calendar date and time into UTC Unix seconds using `mktime`.
/// `tm_isdst = -1` lets glibc resolve DST transitions cleanly.
pub fn local_to_epoch(year: i32, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> i64 {
    // SAFETY: tzset refreshes local timezone; mktime normalizes our stack `tm`.
    unsafe {
        tzset();
        let mut tm: libc::tm = std::mem::zeroed();
        tm.tm_year = year - 1900;
        tm.tm_mon = month as i32 - 1;
        tm.tm_mday = day as i32;
        tm.tm_hour = hour as i32;
        tm.tm_min = minute as i32;
        tm.tm_sec = second as i32;
        tm.tm_isdst = -1;
        libc::mktime(&mut tm) as i64
    }
}

/// Best-effort IANA name of the system timezone (e.g. `"Europe/Rome"`).
pub fn local_timezone_name() -> String {
    if let Ok(tz) = std::env::var("TZ") {
        let trimmed = tz.trim().trim_start_matches(':');
        if !trimmed.is_empty() && !trimmed.starts_with('/') {
            return trimmed.to_owned();
        }
    }
    if let Ok(target) = std::fs::read_link("/etc/localtime") {
        let s = target.to_string_lossy();
        if let Some((_, rest)) = s.split_once("zoneinfo/") {
            let clean = rest
                .trim_start_matches("posix/")
                .trim_start_matches("right/");
            if !clean.is_empty() {
                return clean.to_owned();
            }
        }
    }
    if let Ok(text) = std::fs::read_to_string("/etc/timezone") {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    "Local".to_owned()
}

/// Human-friendly city label for an IANA timezone name.
pub fn city_name_for_zone(zone: &str) -> String {
    if let Some((city, _, _)) = WORLD_CITIES.iter().find(|(_, _, z)| *z == zone) {
        return (*city).to_owned();
    }
    zone.rsplit('/').next().unwrap_or(zone).replace('_', " ")
}

/// Converts a UTC Unix timestamp into `LocalDateTime` for an arbitrary IANA
/// timezone (reading `/usr/share/zoneinfo/<zone>` with caching). Falls back to
/// UTC if the zone file cannot be read.
pub fn zone_datetime(zone: &str, epoch_secs: i64) -> LocalDateTime {
    if zone == "UTC" || zone == "Etc/UTC" || zone == "GMT" {
        return datetime_with_offset(epoch_secs, 0, false);
    }
    let (offset, is_dst) = zone_offset(zone, epoch_secs).unwrap_or((0, false));
    datetime_with_offset(epoch_secs, offset, is_dst)
}

/// Converts a UTC timestamp with a known UTC offset (seconds) to `LocalDateTime`.
pub fn datetime_with_offset(epoch_secs: i64, utc_offset_secs: i32, is_dst: bool) -> LocalDateTime {
    let shifted = epoch_secs + i64::from(utc_offset_secs);
    let days = shifted.div_euclid(86_400);
    let secs_of_day = shifted.rem_euclid(86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    // 1970-01-01 was Thursday (weekday_mon0 = 3).
    let weekday_mon0 = (days + 3).rem_euclid(7) as u8;
    LocalDateTime {
        year,
        month: month as u8,
        day: day as u8,
        hour: (secs_of_day / 3600) as u8,
        minute: ((secs_of_day % 3600) / 60) as u8,
        second: (secs_of_day % 60) as u8,
        weekday_mon0,
        utc_offset_secs,
        is_dst,
    }
}

/// Howard Hinnant's algorithm: days since 1970-01-01 -> `(year, month 1..=12, day 1..=31)`.
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + i64::from(m <= 2)) as i32;
    (year, m, d)
}

/// Howard Hinnant's algorithm: `(year, month 1..=12, day 1..=31)` -> days since 1970-01-01.
pub fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + u64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

// --- TZif binary parser (RFC 8536) ---

#[derive(Clone, Debug)]
struct TzType {
    utoff: i32,
    is_dst: bool,
}

#[derive(Clone, Debug)]
struct PosixRule {
    std_offset: i32,
    dst_offset: Option<i32>,
    start: Option<PosixTransition>,
    end: Option<PosixTransition>,
}

#[derive(Clone, Debug)]
enum PosixDate {
    /// `Mm.w.d` (month 1..=12, week 1..=5 where 5=last, weekday 0=Sun..6=Sat)
    MonthWeekDay { month: u32, week: u32, weekday: u32 },
    /// `Jn` (1..=365, ignoring leap day)
    Julian1(u32),
    /// `n` (0..=365, counting leap day)
    Julian0(u32),
}

#[derive(Clone, Debug)]
struct PosixTransition {
    date: PosixDate,
    time_secs: i32,
}

#[derive(Clone, Debug)]
struct TzData {
    transitions: Vec<i64>,
    type_indices: Vec<u8>,
    types: Vec<TzType>,
    footer: Option<PosixRule>,
}

impl TzData {
    fn offset_at(&self, epoch_secs: i64) -> (i32, bool) {
        if self.transitions.is_empty() {
            if let Some(rule) = &self.footer {
                return rule.offset_at(epoch_secs);
            }
            return self
                .types
                .first()
                .map_or((0, false), |t| (t.utoff, t.is_dst));
        }
        if let Some(&last) = self.transitions.last()
            && epoch_secs >= last
            && let Some(rule) = &self.footer
        {
            return rule.offset_at(epoch_secs);
        }
        let pos = self.transitions.partition_point(|&t| t <= epoch_secs);
        if pos == 0 {
            let first_std = self
                .types
                .iter()
                .find(|t| !t.is_dst)
                .or_else(|| self.types.first());
            return first_std.map_or((0, false), |t| (t.utoff, t.is_dst));
        }
        let idx = self.type_indices.get(pos - 1).copied().unwrap_or(0) as usize;
        self.types
            .get(idx)
            .map_or((0, false), |t| (t.utoff, t.is_dst))
    }
}

impl PosixRule {
    fn offset_at(&self, epoch_secs: i64) -> (i32, bool) {
        let Some(dst_offset) = self.dst_offset else {
            return (self.std_offset, false);
        };
        let (Some(start), Some(end)) = (&self.start, &self.end) else {
            return (self.std_offset, false);
        };
        let approx = datetime_with_offset(epoch_secs, self.std_offset, false);
        let year = approx.year;
        let start_utc = start.to_utc(year, self.std_offset);
        let end_utc = end.to_utc(year, dst_offset);
        let in_dst = if start_utc < end_utc {
            epoch_secs >= start_utc && epoch_secs < end_utc
        } else {
            // Southern hemisphere: DST wraps across New Year.
            epoch_secs >= start_utc || epoch_secs < end_utc
        };
        if in_dst {
            (dst_offset, true)
        } else {
            (self.std_offset, false)
        }
    }
}

impl PosixTransition {
    fn to_utc(&self, year: i32, active_offset: i32) -> i64 {
        let day_epoch = match self.date {
            PosixDate::MonthWeekDay {
                month,
                week,
                weekday,
            } => {
                let first_days = days_from_civil(year, month, 1);
                // 1970-01-01 was Thursday (4 in 0=Sun..6=Sat).
                let first_wday = (first_days + 4).rem_euclid(7) as u32;
                let delta = (weekday + 7 - first_wday) % 7;
                let mut day = 1 + delta + (week - 1) * 7;
                let max_day = days_in_month(year, month);
                while day > max_day {
                    day -= 7;
                }
                days_from_civil(year, month, day) * 86_400
            }
            PosixDate::Julian1(n) => {
                let mut zero_based = n.saturating_sub(1);
                if is_leap_year(year) && n >= 60 {
                    zero_based += 1;
                }
                (days_from_civil(year, 1, 1) + i64::from(zero_based)) * 86_400
            }
            PosixDate::Julian0(n) => (days_from_civil(year, 1, 1) + i64::from(n)) * 86_400,
        };
        day_epoch + i64::from(self.time_secs) - i64::from(active_offset)
    }
}

fn zone_offset(zone: &str, epoch_secs: i64) -> Option<(i32, bool)> {
    if zone.is_empty() || zone.starts_with('/') || zone.contains("..") {
        return None;
    }
    static CACHE: OnceLock<Mutex<HashMap<String, Option<TzData>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
    let entry = map.entry(zone.to_owned()).or_insert_with(|| {
        let path = Path::new("/usr/share/zoneinfo").join(zone);
        let bytes = std::fs::read(path).ok()?;
        parse_tzif(&bytes)
    });
    entry.as_ref().map(|tz| tz.offset_at(epoch_secs))
}

fn read_be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice: [u8; 4] = bytes.get(offset..offset + 4)?.try_into().ok()?;
    Some(u32::from_be_bytes(slice))
}

fn read_be_i32(bytes: &[u8], offset: usize) -> Option<i32> {
    let slice: [u8; 4] = bytes.get(offset..offset + 4)?.try_into().ok()?;
    Some(i32::from_be_bytes(slice))
}

fn read_be_i64(bytes: &[u8], offset: usize) -> Option<i64> {
    let slice: [u8; 8] = bytes.get(offset..offset + 8)?.try_into().ok()?;
    Some(i64::from_be_bytes(slice))
}

fn parse_tzif_block(bytes: &[u8], start: usize, v2: bool) -> Option<(TzData, usize)> {
    if bytes.get(start..start + 4)? != b"TZif" {
        return None;
    }
    let isutcnt = read_be_u32(bytes, start + 20)? as usize;
    let isstdcnt = read_be_u32(bytes, start + 24)? as usize;
    let leapcnt = read_be_u32(bytes, start + 28)? as usize;
    let timecnt = read_be_u32(bytes, start + 32)? as usize;
    let typecnt = read_be_u32(bytes, start + 36)? as usize;
    let charcnt = read_be_u32(bytes, start + 40)? as usize;

    let time_size = if v2 { 8 } else { 4 };
    let leap_size = if v2 { 12 } else { 8 };
    let mut pos = start + 44;

    let mut transitions = Vec::with_capacity(timecnt);
    for _ in 0..timecnt {
        let t = if v2 {
            read_be_i64(bytes, pos)?
        } else {
            i64::from(read_be_i32(bytes, pos)?)
        };
        transitions.push(t);
        pos += time_size;
    }

    let type_indices = bytes.get(pos..pos + timecnt)?.to_vec();
    pos += timecnt;

    let mut types = Vec::with_capacity(typecnt);
    for _ in 0..typecnt {
        let utoff = read_be_i32(bytes, pos)?;
        let is_dst = *bytes.get(pos + 4)? != 0;
        types.push(TzType { utoff, is_dst });
        pos += 6;
    }

    pos = pos
        .checked_add(charcnt)?
        .checked_add(leapcnt.checked_mul(leap_size)?)?
        .checked_add(isstdcnt)?
        .checked_add(isutcnt)?;
    if pos > bytes.len() {
        return None;
    }
    Some((
        TzData {
            transitions,
            type_indices,
            types,
            footer: None,
        },
        pos,
    ))
}

fn parse_tzif(bytes: &[u8]) -> Option<TzData> {
    if bytes.len() < 44 || &bytes[0..4] != b"TZif" {
        return None;
    }
    let version = bytes[4];
    let (v1_data, next_offset) = parse_tzif_block(bytes, 0, false)?;
    if version == b'2' || version == b'3' {
        let (mut v2_data, footer_start) = parse_tzif_block(bytes, next_offset, true)?;
        if let Some(footer_bytes) = bytes.get(footer_start..)
            && let Ok(text) = std::str::from_utf8(footer_bytes)
        {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                v2_data.footer = parse_posix_tz(trimmed);
            }
        }
        Some(v2_data)
    } else {
        Some(v1_data)
    }
}

fn parse_posix_name(s: &str) -> Option<&str> {
    if let Some(rest) = s.strip_prefix('<') {
        let end = rest.find('>')?;
        Some(&rest[end + 1..])
    } else {
        let count = s.bytes().take_while(|b| b.is_ascii_alphabetic()).count();
        if count == 0 { None } else { Some(&s[count..]) }
    }
}

fn parse_posix_offset(s: &str) -> Option<(i32, &str)> {
    // POSIX TZ offsets have inverted sign relative to UTC: "EST5" means UTC-5.
    let mut rest = s;
    let mut sign = 1i32;
    if let Some(r) = rest.strip_prefix('+') {
        rest = r;
    } else if let Some(r) = rest.strip_prefix('-') {
        sign = -1;
        rest = r;
    }
    let (hours, rest) = parse_uint(rest)?;
    let (minutes, rest) = if let Some(r) = rest.strip_prefix(':') {
        parse_uint(r)?
    } else {
        (0, rest)
    };
    let (seconds, rest) = if let Some(r) = rest.strip_prefix(':') {
        parse_uint(r)?
    } else {
        (0, rest)
    };
    let posix_secs = sign * (hours as i32 * 3600 + minutes as i32 * 60 + seconds as i32);
    // Invert sign for UTC offset (east positive).
    Some((-posix_secs, rest))
}

fn parse_signed_time_secs(s: &str) -> Option<(i32, &str)> {
    let mut rest = s;
    let mut sign = 1i32;
    if let Some(r) = rest.strip_prefix('+') {
        rest = r;
    } else if let Some(r) = rest.strip_prefix('-') {
        sign = -1;
        rest = r;
    }
    let (hours, rest) = parse_uint(rest)?;
    let (minutes, rest) = if let Some(r) = rest.strip_prefix(':') {
        parse_uint(r)?
    } else {
        (0, rest)
    };
    let (seconds, rest) = if let Some(r) = rest.strip_prefix(':') {
        parse_uint(r)?
    } else {
        (0, rest)
    };
    Some((
        sign * (hours as i32 * 3600 + minutes as i32 * 60 + seconds as i32),
        rest,
    ))
}

fn parse_uint(s: &str) -> Option<(u32, &str)> {
    let count = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if count == 0 {
        return None;
    }
    let value: u32 = s[..count].parse().ok()?;
    Some((value, &s[count..]))
}

fn parse_posix_transition(s: &str) -> Option<(PosixTransition, &str)> {
    let (date, rest) = if let Some(r) = s.strip_prefix('M') {
        let (month, r) = parse_uint(r)?;
        let r = r.strip_prefix('.')?;
        let (week, r) = parse_uint(r)?;
        let r = r.strip_prefix('.')?;
        let (weekday, r) = parse_uint(r)?;
        if !(1..=12).contains(&month) || !(1..=5).contains(&week) || weekday > 6 {
            return None;
        }
        (
            PosixDate::MonthWeekDay {
                month,
                week,
                weekday,
            },
            r,
        )
    } else if let Some(r) = s.strip_prefix('J') {
        let (n, r) = parse_uint(r)?;
        (PosixDate::Julian1(n), r)
    } else {
        let (n, r) = parse_uint(s)?;
        (PosixDate::Julian0(n), r)
    };
    let (time_secs, rest) = if let Some(r) = rest.strip_prefix('/') {
        parse_signed_time_secs(r)?
    } else {
        (2 * 3600, rest)
    };
    Some((PosixTransition { date, time_secs }, rest))
}

fn parse_posix_tz(spec: &str) -> Option<PosixRule> {
    let rest = parse_posix_name(spec)?;
    let (std_offset, rest) = parse_posix_offset(rest)?;
    if rest.is_empty() {
        return Some(PosixRule {
            std_offset,
            dst_offset: None,
            start: None,
            end: None,
        });
    }
    let rest = parse_posix_name(rest)?;
    let (dst_offset, rest) = if rest.starts_with(',') || rest.is_empty() {
        (std_offset + 3600, rest)
    } else {
        parse_posix_offset(rest)?
    };
    let (start, end) = if let Some(r) = rest.strip_prefix(',') {
        let (start, r) = parse_posix_transition(r)?;
        let r = r.strip_prefix(',')?;
        let (end, _) = parse_posix_transition(r)?;
        (Some(start), Some(end))
    } else {
        (None, None)
    };
    Some(PosixRule {
        std_offset,
        dst_offset: Some(dst_offset),
        start,
        end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_roundtrip() {
        for &(y, m, d, expected_days) in &[
            (1970, 1, 1, 0),
            (2000, 2, 29, 11016),
            (2026, 12, 22, 20809),
            (2024, 3, 1, 19783),
        ] {
            let days = days_from_civil(y, m, d);
            assert_eq!(days, expected_days);
            assert_eq!(civil_from_days(days), (y, m, d));
        }
    }

    #[test]
    fn posix_tz_rules_evaluate_dst() {
        let cet = parse_posix_tz("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
        // 2026-01-15 12:00 UTC -> winter CET (UTC+1)
        let winter = days_from_civil(2026, 1, 15) * 86_400 + 12 * 3600;
        assert_eq!(cet.offset_at(winter), (3600, false));
        // 2026-07-15 12:00 UTC -> summer CEST (UTC+2)
        let summer = days_from_civil(2026, 7, 15) * 86_400 + 12 * 3600;
        assert_eq!(cet.offset_at(summer), (7200, true));

        let jst = parse_posix_tz("JST-9").unwrap();
        assert_eq!(jst.offset_at(winter), (9 * 3600, false));
        assert_eq!(jst.offset_at(summer), (9 * 3600, false));
    }

    #[test]
    fn zoneinfo_tokyo_and_new_york() {
        // 2026-07-15 12:00:00 UTC
        let summer = days_from_civil(2026, 7, 15) * 86_400 + 12 * 3600;
        if Path::new("/usr/share/zoneinfo/Asia/Tokyo").exists() {
            let tokyo = zone_datetime("Asia/Tokyo", summer);
            assert_eq!(tokyo.utc_offset_secs, 9 * 3600);
            assert_eq!(tokyo.hour, 21);
            assert_eq!(tokyo.minute, 0);
        }
        if Path::new("/usr/share/zoneinfo/America/New_York").exists() {
            let ny = zone_datetime("America/New_York", summer);
            assert_eq!(ny.utc_offset_secs, -4 * 3600);
            assert!(ny.is_dst);
            assert_eq!(ny.hour, 8);
        }
    }
}
