//! Shared data model, timezone reader, alarm scheduling math, alarm
//! tones, and D-Bus contracts for Denial's Clock app and its background
//! services (`denial-clockd` and `denial-clock-wake`).

pub mod audio;
pub mod dbus;
pub mod model;
pub mod schedule;
pub mod tones;
pub mod tz;

pub use model::{
    Alarm, AlarmTone, AlertKind, BuiltInTone, ClockSnapshot, ClockState, RingingAlert, TimerEntry,
    WeekdaySet, WorldCity,
};
