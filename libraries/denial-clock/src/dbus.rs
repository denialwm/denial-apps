//! D-Bus constants, proxies, and state persistence helpers shared by the Clock
//! app, `denial-clockd` (session daemon), and `denial-clock-wake` (system
//! `CAP_WAKE_ALARM` wake helper).

use std::path::{Path, PathBuf};

use crate::model::ClockState;

/// Session bus service served by `denial-clockd`.
pub const CLOCK_SERVICE: &str = "org.denialwm.Clock1";
pub const CLOCK_PATH: &str = "/org/denialwm/Clock1";

/// System bus service served by `denial-clock-wake` (holds `CAP_WAKE_ALARM`).
pub const WAKE_SERVICE: &str = "org.denialwm.ClockWake1";
pub const WAKE_PATH: &str = "/org/denialwm/ClockWake1";

/// Desktop entry ID / Wayland app ID of the Clock UI application.
pub const CLOCK_APP_ID: &str = "org.denialwm.Clock";

/// Session bus interface served by `denial-clockd`.
#[zbus::proxy(
    interface = "org.denialwm.Clock1",
    default_service = "org.denialwm.Clock1",
    default_path = "/org/denialwm/Clock1"
)]
pub trait Clock1 {
    /// Returns JSON-encoded `ClockSnapshot`.
    fn get_state(&self) -> zbus::Result<String>;
    /// Creates or updates an alarm (JSON-encoded `Alarm`); returns its ID.
    fn upsert_alarm(&self, alarm_json: &str) -> zbus::Result<String>;
    fn delete_alarm(&self, id: &str) -> zbus::Result<()>;
    fn set_alarm_enabled(&self, id: &str, enabled: bool) -> zbus::Result<()>;
    /// Snoozes a ringing alarm (or dismisses a snoozed alarm if not ringing).
    fn snooze(&self, id: &str) -> zbus::Result<()>;
    /// Dismisses a ringing or snoozed alarm, or a ringing timer.
    fn dismiss(&self, id: &str) -> zbus::Result<()>;
    fn dismiss_all(&self) -> zbus::Result<()>;
    /// Starts a new countdown timer; returns its ID.
    fn start_timer(
        &self,
        label: &str,
        duration_ms: u64,
        tone: &str,
        vibrate: bool,
    ) -> zbus::Result<String>;
    fn pause_timer(&self, id: &str) -> zbus::Result<()>;
    fn resume_timer(&self, id: &str) -> zbus::Result<()>;
    fn reset_timer(&self, id: &str) -> zbus::Result<()>;
    fn add_timer_minute(&self, id: &str) -> zbus::Result<()>;
    fn delete_timer(&self, id: &str) -> zbus::Result<()>;
    /// Replaces the saved world clock cities (JSON-encoded `Vec<WorldCity>`).
    fn set_cities(&self, cities_json: &str) -> zbus::Result<()>;
    fn preview_tone(&self, tone: &str) -> zbus::Result<()>;
    fn stop_preview(&self) -> zbus::Result<()>;

    /// Emitted whenever alarms, timers, ringing alerts, cities, or wake status change.
    #[zbus(signal)]
    fn state_changed(&self, snapshot_json: String) -> zbus::Result<()>;
}

/// System bus interface served by `denial-clock-wake` with `CAP_WAKE_ALARM`.
#[zbus::proxy(
    interface = "org.denialwm.ClockWake1",
    default_service = "org.denialwm.ClockWake1",
    default_path = "/org/denialwm/ClockWake1"
)]
pub trait ClockWake1 {
    /// Arms or updates the caller UID's `CLOCK_REALTIME_ALARM` wake timestamp
    /// (UTC Unix seconds). Passing `0` clears the caller's wake alarm.
    fn set_wake(&self, epoch_secs: i64) -> zbus::Result<()>;
    /// Clears the caller UID's wake alarm.
    fn clear_wake(&self) -> zbus::Result<()>;
    /// Holds or releases a system `systemd-logind` sleep block inhibitor while
    /// the caller's alarm is ringing. Automatically released if the caller
    /// disconnects from the system bus.
    fn set_ringing(&self, ringing: bool) -> zbus::Result<()>;
    /// Returns `(wake_alarm_supported, armed_epoch_secs_for_caller)`.
    fn status(&self) -> zbus::Result<(bool, i64)>;

    /// Emitted when the hardware RTC / `CLOCK_REALTIME_ALARM` wakes the system
    /// for `uid` (while holding a handoff sleep inhibitor).
    #[zbus(signal)]
    fn woke(&self, uid: u32, target_epoch_secs: i64) -> zbus::Result<()>;
}

/// Where `denial-clockd` stores its alarms, timers, and world cities:
/// `$XDG_STATE_HOME/denial/clock/state.json`, else `~/.local/state/denial/clock/state.json`.
pub fn state_path() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("denial/clock/state.json")
}

pub fn load_state(path: &Path) -> ClockState {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(_) => ClockState::default(),
    }
}

pub fn save_state(path: &Path, state: &ClockState) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_vec_pretty(state)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &json)?;
    if let Ok(file) = std::fs::File::open(&tmp) {
        let _ = file.sync_all();
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}
