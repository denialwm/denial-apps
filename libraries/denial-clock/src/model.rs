//! Data types shared by the Clock UI, the session alarm daemon, and persisted
//! state on disk.

use serde::{Deserialize, Serialize};

/// The tones built in: an alarm can always ring with these.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BuiltInTone {
    #[default]
    Dawn,
    Chime,
    Bells,
    Pulse,
    Classic,
}

impl BuiltInTone {
    pub const ALL: [BuiltInTone; 5] = [
        BuiltInTone::Dawn,
        BuiltInTone::Chime,
        BuiltInTone::Bells,
        BuiltInTone::Pulse,
        BuiltInTone::Classic,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            BuiltInTone::Dawn => "dawn",
            BuiltInTone::Chime => "chime",
            BuiltInTone::Bells => "bells",
            BuiltInTone::Pulse => "pulse",
            BuiltInTone::Classic => "classic",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            BuiltInTone::Dawn => "Dawn",
            BuiltInTone::Chime => "Chime",
            BuiltInTone::Bells => "Bells",
            BuiltInTone::Pulse => "Pulse",
            BuiltInTone::Classic => "Classic",
        }
    }
}

/// What an alarm or timer rings with. Stored and sent as a string: a built-in
/// tone's id, `none`, or a file's absolute path. Any other string is the
/// default tone, so no state on disk is ever refused for its tone.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "serde_json::Value", into = "String")]
pub enum AlarmTone {
    BuiltIn(BuiltInTone),
    Silent,
    File(String),
}

impl Default for AlarmTone {
    fn default() -> Self {
        Self::BuiltIn(BuiltInTone::default())
    }
}

impl AlarmTone {
    pub fn id(&self) -> &str {
        match self {
            Self::BuiltIn(tone) => tone.id(),
            Self::Silent => "none",
            Self::File(path) => path,
        }
    }

    pub fn from_id(id: &str) -> Self {
        if id == "none" {
            return Self::Silent;
        }
        if let Some(tone) = BuiltInTone::ALL.into_iter().find(|tone| tone.id() == id) {
            return Self::BuiltIn(tone);
        }
        if !id.starts_with('/') {
            return Self::default();
        }
        // The installed files of the built-in tones are the same tones; the
        // id also rings where they are not installed.
        let installed = id
            .strip_prefix(crate::tones::INSTALLED)
            .and_then(|name| name.strip_prefix('/')?.strip_suffix(".wav"))
            .and_then(|name| BuiltInTone::ALL.into_iter().find(|t| t.label() == name));
        match installed {
            Some(tone) => Self::BuiltIn(tone),
            None => Self::File(id.to_owned()),
        }
    }

    /// The tone's name, in English for the tones built in.
    pub fn label(&self) -> &str {
        match self {
            Self::BuiltIn(tone) => tone.label(),
            Self::Silent => "None",
            Self::File(path) => std::path::Path::new(path)
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or(path),
        }
    }
}

impl From<serde_json::Value> for AlarmTone {
    fn from(value: serde_json::Value) -> Self {
        Self::from_id(value.as_str().unwrap_or_default())
    }
}

impl From<AlarmTone> for String {
    fn from(tone: AlarmTone) -> Self {
        tone.id().to_owned()
    }
}

/// Bitmask of weekdays, Monday = bit 0 through Sunday = bit 6.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WeekdaySet(pub u8);

impl WeekdaySet {
    pub const NONE: Self = Self(0);
    pub const WEEKDAYS: Self = Self(0b001_1111);
    pub const WEEKENDS: Self = Self(0b110_0000);
    pub const EVERY_DAY: Self = Self(0b111_1111);

    pub const SHORT_NAMES: [&'static str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    pub const INITIALS: [&'static str; 7] = ["M", "T", "W", "T", "F", "S", "S"];

    pub const fn new(mask: u8) -> Self {
        Self(mask & 0x7F)
    }

    pub const fn is_empty(self) -> bool {
        (self.0 & 0x7F) == 0
    }

    pub const fn contains(self, weekday_mon0: u8) -> bool {
        weekday_mon0 < 7 && (self.0 & (1 << weekday_mon0)) != 0
    }

    pub fn toggle(&mut self, weekday_mon0: u8) {
        if weekday_mon0 < 7 {
            self.0 ^= 1 << weekday_mon0;
            self.0 &= 0x7F;
        }
    }

    /// Converts POSIX `tm_wday` (0 = Sunday .. 6 = Saturday) to 0 = Monday .. 6 = Sunday.
    pub const fn from_tm_wday(tm_wday: i32) -> u8 {
        match tm_wday {
            1 => 0,
            2 => 1,
            3 => 2,
            4 => 3,
            5 => 4,
            6 => 5,
            _ => 6,
        }
    }

    pub fn summary(self) -> String {
        let mask = self.0 & 0x7F;
        match mask {
            0 => "Once".to_owned(),
            0b111_1111 => "Every day".to_owned(),
            0b001_1111 => "Weekdays".to_owned(),
            0b110_0000 => "Weekends".to_owned(),
            _ => (0..7u8)
                .filter(|&day| self.contains(day))
                .map(|day| Self::SHORT_NAMES[day as usize])
                .collect::<Vec<_>>()
                .join(", "),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_snooze_minutes() -> u8 {
    9
}

/// A configured alarm.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alarm {
    pub id: String,
    pub hour: u8,
    pub minute: u8,
    pub enabled: bool,
    #[serde(default)]
    pub label: String,
    /// Bitmask of repeat days (Monday = bit 0 .. Sunday = bit 6). Zero means one-shot.
    #[serde(default)]
    pub days: u8,
    #[serde(default)]
    pub tone: AlarmTone,
    #[serde(default = "default_true")]
    pub vibrate: bool,
    #[serde(default = "default_snooze_minutes")]
    pub snooze_minutes: u8,
    #[serde(default = "default_true")]
    pub gradual_volume: bool,
    /// UTC Unix timestamp (seconds) when a snoozed occurrence is scheduled to ring again.
    #[serde(default)]
    pub snoozed_until: Option<i64>,
}

impl Alarm {
    pub fn new(id: String, hour: u8, minute: u8) -> Self {
        Self {
            id,
            hour: hour % 24,
            minute: minute % 60,
            enabled: true,
            label: String::new(),
            days: 0,
            tone: AlarmTone::default(),
            vibrate: true,
            snooze_minutes: 9,
            gradual_volume: true,
            snoozed_until: None,
        }
    }

    pub fn weekdays(&self) -> WeekdaySet {
        WeekdaySet::new(self.days)
    }

    pub fn normalize(&mut self) {
        self.hour %= 24;
        self.minute %= 60;
        self.days &= 0x7F;
        self.snooze_minutes = self.snooze_minutes.clamp(1, 60);
        self.label = self.label.trim().chars().take(80).collect();
    }
}

/// A countdown timer managed by the daemon so it survives app close and s2idle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimerEntry {
    pub id: String,
    #[serde(default)]
    pub label: String,
    /// Original total duration in milliseconds.
    pub duration_ms: u64,
    /// Remaining milliseconds when paused (or initial duration before start).
    pub remaining_ms: u64,
    /// UTC epoch milliseconds when the timer completes while running.
    #[serde(default)]
    pub end_epoch_ms: Option<i64>,
    pub running: bool,
    #[serde(default)]
    pub tone: AlarmTone,
    #[serde(default = "default_true")]
    pub vibrate: bool,
}

impl TimerEntry {
    pub fn remaining_at(&self, now_epoch_ms: i64) -> u64 {
        if self.running
            && let Some(end_ms) = self.end_epoch_ms
        {
            return (end_ms - now_epoch_ms).max(0) as u64;
        }
        self.remaining_ms
    }

    pub fn progress_at(&self, now_epoch_ms: i64) -> f32 {
        if self.duration_ms == 0 {
            return 0.0;
        }
        let rem = self.remaining_at(now_epoch_ms) as f32;
        (rem / self.duration_ms as f32).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AlertKind {
    Alarm,
    Timer,
}

/// An alarm or timer that is currently ringing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RingingAlert {
    pub kind: AlertKind,
    pub id: String,
    pub label: String,
    /// UTC Unix timestamp (seconds) when this alert started ringing.
    pub fired_at: i64,
    pub hour: u8,
    pub minute: u8,
    pub tone: AlarmTone,
    pub vibrate: bool,
    pub snooze_minutes: u8,
    pub gradual_volume: bool,
}

/// A world clock city entry saved by the user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldCity {
    pub city: String,
    pub zone: String,
}

fn default_version() -> u32 {
    1
}

/// Persistent state stored on disk by `denial-clockd`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockState {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub alarms: Vec<Alarm>,
    #[serde(default)]
    pub timers: Vec<TimerEntry>,
    #[serde(default)]
    pub cities: Vec<WorldCity>,
}

impl Default for ClockState {
    fn default() -> Self {
        Self {
            version: 1,
            alarms: Vec::new(),
            timers: Vec::new(),
            cities: default_cities(),
        }
    }
}

pub fn default_cities() -> Vec<WorldCity> {
    vec![
        WorldCity {
            city: "London".to_owned(),
            zone: "Europe/London".to_owned(),
        },
        WorldCity {
            city: "New York".to_owned(),
            zone: "America/New_York".to_owned(),
        },
        WorldCity {
            city: "Tokyo".to_owned(),
            zone: "Asia/Tokyo".to_owned(),
        },
    ]
}

/// Live snapshot broadcast by `denial-clockd` over D-Bus.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockSnapshot {
    pub alarms: Vec<Alarm>,
    pub timers: Vec<TimerEntry>,
    pub ringing: Vec<RingingAlert>,
    pub cities: Vec<WorldCity>,
    /// True when `denial-clock-wake` (`CLOCK_REALTIME_ALARM`) is connected and
    /// supports waking the device from `s2idle`.
    pub s2idle_wake_available: bool,
    /// Earliest UTC Unix timestamp armed with `denial-clock-wake` (0 if none).
    pub next_wake_epoch: i64,
    /// ID of the soonest active or snoozed alarm, if any.
    pub next_alarm_id: Option<String>,
    /// UTC Unix timestamp of the soonest active or snoozed alarm (0 if none).
    pub next_alarm_epoch: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_alarms_keep_their_tones() {
        for tone in BuiltInTone::ALL {
            let json = format!(
                r#"{{"id":"a1","hour":7,"minute":30,"enabled":true,"tone":"{}"}}"#,
                tone.id()
            );
            let alarm: Alarm = serde_json::from_str(&json).unwrap();
            assert_eq!(alarm.tone, AlarmTone::BuiltIn(tone));
            let saved = serde_json::to_value(&alarm).unwrap();
            assert_eq!(saved["tone"], tone.id());
        }
        let alarm: Alarm =
            serde_json::from_str(r#"{"id":"a1","hour":7,"minute":0,"enabled":true}"#).unwrap();
        assert_eq!(alarm.tone, AlarmTone::default());
    }

    #[test]
    fn no_tone_loses_the_alarms() {
        for (tone, expected) in [
            (r#""""#, AlarmTone::default()),
            (r#""a tone of the future""#, AlarmTone::default()),
            ("null", AlarmTone::default()),
            ("7", AlarmTone::default()),
            (r#"{"file":"/a.ogg"}"#, AlarmTone::default()),
            (r#""none""#, AlarmTone::Silent),
            (r#""/a b/é.ogg""#, AlarmTone::File("/a b/é.ogg".into())),
        ] {
            let json = format!(
                r#"{{"alarms":[{{"id":"a","hour":7,"minute":0,"enabled":true,"tone":{tone}}}]}}"#
            );
            let state: ClockState = serde_json::from_str(&json).unwrap();
            assert_eq!(state.alarms[0].tone, expected, "{tone}");
            let again: ClockState =
                serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
            assert_eq!(again, state);
        }
    }

    #[test]
    fn an_installed_built_in_tone_is_the_tone_built_in() {
        assert_eq!(
            AlarmTone::from_id("/usr/share/sounds/denial/alarms/Pulse.wav"),
            AlarmTone::BuiltIn(BuiltInTone::Pulse)
        );
        let horizon = AlarmTone::from_id("/usr/share/sounds/denial/alarms/Horizon.wav");
        assert_eq!(horizon.label(), "Horizon");
        assert!(matches!(horizon, AlarmTone::File(_)));
        // Someone's own file of that name is theirs.
        let own = AlarmTone::from_id("/home/user/Pulse.wav");
        assert_eq!((own.label(), own.id()), ("Pulse", "/home/user/Pulse.wav"));
        assert!(matches!(own, AlarmTone::File(_)));
    }
}
