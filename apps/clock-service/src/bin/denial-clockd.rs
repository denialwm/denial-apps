//! `denial-clockd`: user session daemon (`org.denialwm.Clock1`) that persists
//! alarms, timers, and world clock cities; synchronizes the earliest deadline
//! with `denial-clock-wake` for `s2idle` hardware RTC wake; plays synthesized
//! alarm audio and `hapticd` vibrations; wakes the display and posts urgent
//! notifications; and handles Snooze/Dismiss actions.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::{Child, Command as ProcessCommand, ExitCode, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use async_io::Timer;
use clock_service::{
    arm_abs_ns, create_clock_jump_watch, create_timerfd, rearm_clock_jump_watch, wait_timerfd,
};
use denial_clock::audio::synthesize_wav;
use denial_clock::dbus::{
    CLOCK_APP_ID, CLOCK_PATH, CLOCK_SERVICE, ClockWake1Proxy, load_state, save_state, state_path,
};
use denial_clock::model::{
    Alarm, AlarmTone, AlertKind, ClockSnapshot, ClockState, RingingAlert, TimerEntry, WorldCity,
};
use denial_clock::schedule::{
    earliest_wake_epoch, format_duration_ms, format_time, next_alarm_fire, next_upcoming_alarm,
    now_epoch_ms, now_epoch_secs, read_twenty_four_hour_clock, read_vibration_strength,
};
use futures_lite::{StreamExt, future};
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedObjectPath, Value};
use zbus::{Connection, fdo};

/// Automatically silence an unanswered alarm after 15 minutes so a forgotten
/// alarm never drains the battery.
const AUTO_SILENCE_SECS: i64 = 15 * 60;
/// Catch up an alarm that fired up to 5 minutes ago (e.g. slight wake latency).
const FIRE_GRACE_SECS: i64 = 5 * 60;
/// Vibration pattern chunk duration (~28 s, under hapticd's 30 s limit).
const HAPTIC_BEATS: u32 = 14;

// --- D-Bus proxies for notifications, haptics, screen wake, and session lock ---

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
trait Notifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Value<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;
    fn close_notification(&self, id: u32) -> zbus::Result<()>;

    #[zbus(signal)]
    fn action_invoked(&self, id: u32, action_key: String) -> zbus::Result<()>;

    #[zbus(signal)]
    fn activation_token(&self, id: u32, activation_token: String) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.freedesktop.ScreenSaver",
    default_service = "org.freedesktop.ScreenSaver",
    default_path = "/org/freedesktop/ScreenSaver"
)]
trait ScreenSaver {
    fn inhibit(&self, application_name: &str, reason_for_inhibit: &str) -> zbus::Result<u32>;
    fn un_inhibit(&self, cookie: u32) -> zbus::Result<()>;
    fn simulate_user_activity(&self) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.hapticd.Haptics1",
    default_service = "org.hapticd",
    default_path = "/org/hapticd/Haptics"
)]
trait Haptics1 {
    fn play_pattern(&self, device: &str, steps: &[(u32, f64)]) -> zbus::Result<u64>;
    fn cancel(&self, effect_id: u64) -> zbus::Result<()>;
}

// --- Background audio playback controller ---

/// Generation-safe looping and preview audio player using `pw-play`, `paplay`,
/// or `aplay`.
#[derive(Clone)]
struct TonePlayback {
    inner: Arc<Mutex<PlaybackInner>>,
    runtime_dir: PathBuf,
}

struct PlaybackInner {
    generation: u64,
    child: Option<Child>,
}

impl TonePlayback {
    fn new() -> Self {
        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("denial-clock");
        let _ = std::fs::create_dir_all(&runtime_dir);
        Self {
            inner: Arc::new(Mutex::new(PlaybackInner {
                generation: 0,
                child: None,
            })),
            runtime_dir,
        }
    }

    fn stop(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.generation = guard.generation.wrapping_add(1);
        if let Some(mut child) = guard.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn ensure_wav(&self, tone: AlarmTone, gradual: bool, preview: bool) -> Option<PathBuf> {
        let kind = if preview {
            "preview"
        } else if gradual {
            "ramp"
        } else {
            "full"
        };
        let path = self.runtime_dir.join(format!("{}-{kind}.wav", tone.id()));
        if !path.exists() {
            let wav = synthesize_wav(tone, gradual, preview);
            let tmp = path.with_extension("wav.tmp");
            std::fs::write(&tmp, &wav).ok()?;
            std::fs::rename(&tmp, &path).ok()?;
        }
        Some(path)
    }

    fn play_preview(&self, tone: AlarmTone) {
        let serial = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.generation = guard.generation.wrapping_add(1);
            if let Some(mut child) = guard.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            guard.generation
        };
        let this = self.clone();
        std::thread::spawn(move || {
            let Some(wav) = this.ensure_wav(tone, false, true) else {
                return;
            };
            this.play_file_once(&wav, serial);
        });
    }

    fn start_ringing(&self, tone: AlarmTone, gradual: bool) {
        let serial = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.generation = guard.generation.wrapping_add(1);
            if let Some(mut child) = guard.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            guard.generation
        };
        let this = self.clone();
        std::thread::spawn(move || {
            let ramp_wav = if gradual {
                this.ensure_wav(tone, true, false)
            } else {
                None
            };
            let Some(full_wav) = this.ensure_wav(tone, false, false) else {
                return;
            };
            if let Some(ramp) = ramp_wav
                && !this.play_file_once(&ramp, serial)
            {
                return;
            }
            while this.is_generation(serial) {
                if !this.play_file_once(&full_wav, serial) {
                    // Brief pause before retry if PipeWire is still resuming.
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
        });
    }

    fn is_generation(&self, serial: u64) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .generation
            == serial
    }

    fn play_file_once(&self, path: &PathBuf, serial: u64) -> bool {
        if !self.is_generation(serial) {
            return false;
        }
        let Some(child) = spawn_audio_player(path) else {
            return false;
        };
        let pid = child.id();
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.generation != serial {
                let mut child = child;
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
            guard.child = Some(child);
        }
        loop {
            if !self.is_generation(serial) {
                return false;
            }
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.generation != serial {
                return false;
            }
            match guard.child.as_mut() {
                Some(child) if child.id() == pid => match child.try_wait() {
                    Ok(Some(status)) => {
                        guard.child = None;
                        return status.success();
                    }
                    Ok(None) => {}
                    Err(_) => {
                        guard.child = None;
                        return false;
                    }
                },
                _ => return false,
            }
            drop(guard);
            std::thread::sleep(Duration::from_millis(60));
        }
    }
}

fn spawn_audio_player(path: &PathBuf) -> Option<Child> {
    // 1. PipeWire native player (installed on all Phonewave images & modern desktops).
    if let Ok(child) = ProcessCommand::new("pw-play")
        .args(["--media-role=Alarm", "--volume=1.0"])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        return Some(child);
    }
    // 2. PulseAudio / pipewire-pulse player.
    if let Ok(child) = ProcessCommand::new("paplay")
        .args(["--property=media.role=alarm", "--client-name=Clock"])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        return Some(child);
    }
    // 3. ALSA fallback.
    ProcessCommand::new("aplay")
        .arg("-q")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

// --- D-Bus command channel ---

enum Cmd {
    GetState(Sender<String>),
    UpsertAlarm(String, Sender<Result<String, String>>),
    DeleteAlarm(String, Sender<()>),
    SetAlarmEnabled(String, bool, Sender<()>),
    Snooze(String, Sender<()>),
    Dismiss(String, Sender<()>),
    DismissAll(Sender<()>),
    StartTimer {
        label: String,
        duration_ms: u64,
        tone: String,
        vibrate: bool,
        reply: Sender<Result<String, String>>,
    },
    PauseTimer(String, Sender<()>),
    ResumeTimer(String, Sender<()>),
    ResetTimer(String, Sender<()>),
    AddTimerMinute(String, Sender<()>),
    DeleteTimer(String, Sender<()>),
    SetCities(String, Sender<Result<(), String>>),
    PreviewTone(String),
    StopPreview,
}

struct ClockInterface {
    tx: Sender<Cmd>,
}

#[zbus::interface(name = "org.denialwm.Clock1")]
impl ClockInterface {
    async fn get_state(&self) -> fdo::Result<String> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = self.tx.send(Cmd::GetState(tx)).await;
        rx.recv()
            .await
            .map_err(|_| fdo::Error::Failed("clock daemon stopped".into()))
    }

    async fn upsert_alarm(&self, alarm_json: String) -> fdo::Result<String> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = self.tx.send(Cmd::UpsertAlarm(alarm_json, tx)).await;
        rx.recv()
            .await
            .map_err(|_| fdo::Error::Failed("clock daemon stopped".into()))?
            .map_err(fdo::Error::InvalidArgs)
    }

    async fn delete_alarm(&self, id: String) -> fdo::Result<()> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = self.tx.send(Cmd::DeleteAlarm(id, tx)).await;
        let _ = rx.recv().await;
        Ok(())
    }

    async fn set_alarm_enabled(&self, id: String, enabled: bool) -> fdo::Result<()> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = self.tx.send(Cmd::SetAlarmEnabled(id, enabled, tx)).await;
        let _ = rx.recv().await;
        Ok(())
    }

    async fn snooze(&self, id: String) -> fdo::Result<()> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = self.tx.send(Cmd::Snooze(id, tx)).await;
        let _ = rx.recv().await;
        Ok(())
    }

    async fn dismiss(&self, id: String) -> fdo::Result<()> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = self.tx.send(Cmd::Dismiss(id, tx)).await;
        let _ = rx.recv().await;
        Ok(())
    }

    async fn dismiss_all(&self) -> fdo::Result<()> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = self.tx.send(Cmd::DismissAll(tx)).await;
        let _ = rx.recv().await;
        Ok(())
    }

    async fn start_timer(
        &self,
        label: String,
        duration_ms: u64,
        tone: String,
        vibrate: bool,
    ) -> fdo::Result<String> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = self
            .tx
            .send(Cmd::StartTimer {
                label,
                duration_ms,
                tone,
                vibrate,
                reply: tx,
            })
            .await;
        rx.recv()
            .await
            .map_err(|_| fdo::Error::Failed("clock daemon stopped".into()))?
            .map_err(fdo::Error::InvalidArgs)
    }

    async fn pause_timer(&self, id: String) -> fdo::Result<()> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = self.tx.send(Cmd::PauseTimer(id, tx)).await;
        let _ = rx.recv().await;
        Ok(())
    }

    async fn resume_timer(&self, id: String) -> fdo::Result<()> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = self.tx.send(Cmd::ResumeTimer(id, tx)).await;
        let _ = rx.recv().await;
        Ok(())
    }

    async fn reset_timer(&self, id: String) -> fdo::Result<()> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = self.tx.send(Cmd::ResetTimer(id, tx)).await;
        let _ = rx.recv().await;
        Ok(())
    }

    async fn add_timer_minute(&self, id: String) -> fdo::Result<()> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = self.tx.send(Cmd::AddTimerMinute(id, tx)).await;
        let _ = rx.recv().await;
        Ok(())
    }

    async fn delete_timer(&self, id: String) -> fdo::Result<()> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = self.tx.send(Cmd::DeleteTimer(id, tx)).await;
        let _ = rx.recv().await;
        Ok(())
    }

    async fn set_cities(&self, cities_json: String) -> fdo::Result<()> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = self.tx.send(Cmd::SetCities(cities_json, tx)).await;
        rx.recv()
            .await
            .map_err(|_| fdo::Error::Failed("clock daemon stopped".into()))?
            .map_err(fdo::Error::InvalidArgs)
    }

    async fn preview_tone(&self, tone: String) -> fdo::Result<()> {
        let _ = self.tx.send(Cmd::PreviewTone(tone)).await;
        Ok(())
    }

    async fn stop_preview(&self) -> fdo::Result<()> {
        let _ = self.tx.send(Cmd::StopPreview).await;
        Ok(())
    }

    #[zbus(signal)]
    async fn state_changed(emitter: &SignalEmitter<'_>, snapshot_json: String) -> zbus::Result<()>;
}

enum LoopEvent {
    Cmd(Cmd),
    TimerTick,
    ClockJumped,
    WakeServiceEvent,
    WakeWoke,
    NotifAction(u32, String),
    NotifToken(u32, String),
    HapticsRenew,
}

struct Daemon {
    path: PathBuf,
    state: ClockState,
    ringing: Vec<RingingAlert>,
    /// Tracks `(alarm_id -> scheduled_epoch)` already fired to prevent duplicate
    /// triggers within the same minute.
    last_fired: HashMap<String, i64>,
    /// Tracks active ringing notification id and the alert id it belongs to.
    ringing_notif: Option<(u32, String, AlertKind)>,
    /// Tracks quiet snoozed notifications `(alarm_id -> notif_id)`.
    snooze_notifs: HashMap<String, u32>,
    /// Last activation token received from notifications.
    activation_token: Option<(u32, String)>,
    /// Whether `denial-clock-wake` currently reports `CLOCK_REALTIME_ALARM` ready.
    s2idle_wake_available: bool,
    /// Earliest wake epoch currently armed with `denial-clock-wake`.
    next_wake_epoch: i64,
    /// `org.freedesktop.ScreenSaver` cookie held while ringing.
    screensaver_cookie: Option<u32>,
    /// Current `hapticd` effect id and when it needs renewing.
    haptic_playing: Option<(u64, Instant)>,
    /// Whether audio is currently playing for a ringing alert.
    audio_ringing_key: Option<(AlarmTone, bool)>,
    playback: TonePlayback,
    next_id_seq: u64,
}

impl Daemon {
    fn new() -> Self {
        let path = state_path();
        let mut state = load_state(&path);
        for alarm in &mut state.alarms {
            alarm.normalize();
        }
        Self {
            path,
            state,
            ringing: Vec::new(),
            last_fired: HashMap::new(),
            ringing_notif: None,
            snooze_notifs: HashMap::new(),
            activation_token: None,
            s2idle_wake_available: false,
            next_wake_epoch: 0,
            screensaver_cookie: None,
            haptic_playing: None,
            audio_ringing_key: None,
            playback: TonePlayback::new(),
            next_id_seq: (now_epoch_ms() as u64) & 0xFFFF_FFFF,
        }
    }

    fn alloc_id(&mut self, prefix: &str) -> String {
        self.next_id_seq = self.next_id_seq.wrapping_add(1);
        format!("{prefix}-{:x}", self.next_id_seq)
    }

    fn persist(&self) {
        if let Err(error) = save_state(&self.path, &self.state) {
            eprintln!("denial-clockd: saving state: {error}");
        }
    }

    fn active_alarms_for_schedule(&self) -> Vec<Alarm> {
        let ringing_alarms: HashSet<&str> = self
            .ringing
            .iter()
            .filter(|r| r.kind == AlertKind::Alarm)
            .map(|r| r.id.as_str())
            .collect();
        self.state
            .alarms
            .iter()
            .filter(|a| !(a.days == 0 && ringing_alarms.contains(a.id.as_str())))
            .cloned()
            .collect()
    }

    fn snapshot(&self) -> ClockSnapshot {
        let now = now_epoch_secs();
        let sched_alarms = self.active_alarms_for_schedule();
        let next = next_upcoming_alarm(&sched_alarms, now);
        ClockSnapshot {
            alarms: self.state.alarms.clone(),
            timers: self.state.timers.clone(),
            ringing: self.ringing.clone(),
            cities: self.state.cities.clone(),
            s2idle_wake_available: self.s2idle_wake_available,
            next_wake_epoch: self.next_wake_epoch,
            next_alarm_id: next.as_ref().map(|(id, _)| id.clone()),
            next_alarm_epoch: next.map_or(0, |(_, ts)| ts),
        }
    }

    fn snapshot_json(&self) -> String {
        serde_json::to_string(&self.snapshot()).unwrap_or_else(|_| "{}".to_owned())
    }

    fn sort_alarms(&mut self) {
        self.state
            .alarms
            .sort_by_key(|a| (a.hour, a.minute, a.id.clone()));
    }

    /// Evaluates due alarms, due timers, and auto-silence timeouts.
    /// Returns `(changed, newly_ringing, auto_silenced_labels)`.
    fn tick_due(&mut self) -> (bool, bool, Vec<String>) {
        let now = now_epoch_secs();
        let now_ms = now_epoch_ms();
        let mut changed = false;
        let mut newly_ringing = false;
        let mut missed = Vec::new();

        // 1. Auto-silence unanswered alerts after AUTO_SILENCE_SECS.
        let mut still_ringing = Vec::with_capacity(self.ringing.len());
        for alert in std::mem::take(&mut self.ringing) {
            if now - alert.fired_at >= AUTO_SILENCE_SECS {
                changed = true;
                let label = if alert.label.is_empty() {
                    format_time(alert.hour, alert.minute, read_twenty_four_hour_clock())
                } else {
                    alert.label.clone()
                };
                missed.push(label);
                if alert.kind == AlertKind::Alarm
                    && let Some(alarm) = self.state.alarms.iter_mut().find(|a| a.id == alert.id)
                {
                    alarm.snoozed_until = None;
                    if alarm.days == 0 {
                        alarm.enabled = false;
                    }
                }
            } else {
                still_ringing.push(alert);
            }
        }
        self.ringing = still_ringing;

        // 2. Check due alarms (regular schedule and active snoozes).
        let already_ringing: HashSet<String> = self
            .ringing
            .iter()
            .filter(|r| r.kind == AlertKind::Alarm)
            .map(|r| r.id.clone())
            .collect();

        for alarm in &mut self.state.alarms {
            if already_ringing.contains(&alarm.id) {
                continue;
            }
            let mut due_target: Option<i64> = None;

            // Snooze due check.
            if let Some(snooze_ts) = alarm.snoozed_until
                && snooze_ts <= now
            {
                if now - snooze_ts <= FIRE_GRACE_SECS {
                    due_target = Some(snooze_ts);
                } else {
                    // Stale snooze from long ago.
                    alarm.snoozed_until = None;
                    changed = true;
                }
            }

            // Regular schedule check: look back up to FIRE_GRACE_SECS.
            if due_target.is_none() && alarm.enabled {
                let probe_from = now - FIRE_GRACE_SECS;
                if let Some(candidate) = next_alarm_fire(alarm, probe_from)
                    && candidate <= now
                    && self.last_fired.get(&alarm.id).copied() != Some(candidate)
                {
                    due_target = Some(candidate);
                }
            }

            if let Some(target) = due_target {
                self.last_fired.insert(alarm.id.clone(), target);
                alarm.snoozed_until = None;
                self.ringing.push(RingingAlert {
                    kind: AlertKind::Alarm,
                    id: alarm.id.clone(),
                    label: alarm.label.clone(),
                    fired_at: now,
                    hour: alarm.hour,
                    minute: alarm.minute,
                    tone: alarm.tone,
                    vibrate: alarm.vibrate,
                    snooze_minutes: alarm.snooze_minutes,
                    gradual_volume: alarm.gradual_volume,
                });
                changed = true;
                newly_ringing = true;
            }
        }

        // 3. Check due timers.
        for timer in &mut self.state.timers {
            if timer.running
                && let Some(end_ms) = timer.end_epoch_ms
                && end_ms <= now_ms
            {
                timer.running = false;
                timer.remaining_ms = 0;
                timer.end_epoch_ms = None;
                let overdue_secs = (now_ms - end_ms) / 1000;
                changed = true;
                if overdue_secs <= FIRE_GRACE_SECS {
                    self.ringing.push(RingingAlert {
                        kind: AlertKind::Timer,
                        id: timer.id.clone(),
                        label: if timer.label.is_empty() {
                            format_duration_ms(timer.duration_ms)
                        } else {
                            timer.label.clone()
                        },
                        fired_at: now,
                        hour: 0,
                        minute: 0,
                        tone: timer.tone,
                        vibrate: timer.vibrate,
                        snooze_minutes: 0,
                        gradual_volume: false,
                    });
                    newly_ringing = true;
                }
            }
        }

        if changed {
            self.persist();
        }
        (changed, newly_ringing, missed)
    }

    /// Computes the next local timerfd wake target `(epoch_secs, nanos)` covering
    /// alarms, running timers, and ringing auto-silence.
    fn next_local_target(&self) -> Option<(i64, i64)> {
        let now = now_epoch_secs();
        let now_ms = now_epoch_ms();
        let mut best_ms: Option<i64> = None;
        let mut consider = |ms: i64| {
            best_ms = Some(match best_ms {
                Some(prev) => prev.min(ms),
                None => ms,
            });
        };
        for alarm in &self.state.alarms {
            if let Some(ts) = next_alarm_fire(alarm, now) {
                consider(ts * 1000);
            }
        }
        for timer in &self.state.timers {
            if timer.running
                && let Some(end_ms) = timer.end_epoch_ms
            {
                consider(end_ms.max(now_ms + 50));
            }
        }
        for alert in &self.ringing {
            consider((alert.fired_at + AUTO_SILENCE_SECS) * 1000);
        }
        best_ms.map(|ms| {
            let secs = ms.div_euclid(1000);
            let nanos = ms.rem_euclid(1000) * 1_000_000;
            (secs, nanos)
        })
    }
}

fn main() -> ExitCode {
    match future::block_on(run()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("denial-clockd: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let (cmd_tx, cmd_rx): (Sender<Cmd>, Receiver<Cmd>) = async_channel::unbounded();

    let session = zbus::connection::Builder::session()?
        .name(CLOCK_SERVICE)?
        .serve_at(CLOCK_PATH, ClockInterface { tx: cmd_tx })?
        .build()
        .await?;

    let system = Connection::system().await.ok();
    let notifications = NotificationsProxy::new(&session).await.ok();
    let screensaver = ScreenSaverProxy::new(&session).await.ok();
    let haptics = match system.as_ref() {
        Some(sys) => Haptics1Proxy::new(sys).await.ok(),
        None => None,
    };
    let wake_proxy = match system.as_ref() {
        Some(sys) => ClockWake1Proxy::new(sys).await.ok(),
        None => None,
    };

    // Bridge external async streams into channels so the main select stays simple.
    let (ext_tx, ext_rx) = async_channel::unbounded::<LoopEvent>();

    if let Some(notifs) = notifications.clone() {
        let tx = ext_tx.clone();
        let notifs_actions = notifs.clone();
        std::thread::spawn(move || {
            future::block_on(async move {
                let Ok(mut actions) = notifs_actions.receive_action_invoked().await else {
                    return;
                };
                while let Some(sig) = actions.next().await {
                    if let Ok(args) = sig.args() {
                        let _ = tx
                            .send(LoopEvent::NotifAction(
                                *args.id(),
                                args.action_key().clone(),
                            ))
                            .await;
                    }
                }
            });
        });
        let tx = ext_tx.clone();
        std::thread::spawn(move || {
            future::block_on(async move {
                let Ok(mut tokens) = notifs.receive_activation_token().await else {
                    return;
                };
                while let Some(sig) = tokens.next().await {
                    if let Ok(args) = sig.args() {
                        let _ = tx
                            .send(LoopEvent::NotifToken(
                                *args.id(),
                                args.activation_token().clone(),
                            ))
                            .await;
                    }
                }
            });
        });
    }

    if let Some(wake) = wake_proxy.clone() {
        let tx = ext_tx.clone();
        let wake_for_woke = wake.clone();
        std::thread::spawn(move || {
            future::block_on(async move {
                let Ok(mut stream) = wake_for_woke.receive_woke().await else {
                    return;
                };
                // SAFETY: getuid cannot fail.
                let my_uid = unsafe { libc::getuid() };
                while let Some(sig) = stream.next().await {
                    if let Ok(args) = sig.args()
                        && *args.uid() == my_uid
                    {
                        let _ = tx.send(LoopEvent::WakeWoke).await;
                    }
                }
            });
        });
        let tx = ext_tx.clone();
        std::thread::spawn(move || {
            future::block_on(async move {
                let Ok(mut owners) = wake.inner().receive_owner_changed().await else {
                    return;
                };
                while owners.next().await.is_some() {
                    let _ = tx.send(LoopEvent::WakeServiceEvent).await;
                }
            });
        });
    }

    // Watch timedated timezone changes so repeating alarms reschedule immediately.
    if let Some(sys) = system.clone() {
        let tx = ext_tx.clone();
        std::thread::spawn(move || {
            future::block_on(async move {
                let Ok(proxy) = zbus::Proxy::new(
                    &sys,
                    "org.freedesktop.timedate1",
                    "/org/freedesktop/timedate1",
                    "org.freedesktop.timedate1",
                )
                .await
                else {
                    return;
                };
                let mut changes = proxy.receive_property_changed::<String>("Timezone").await;
                while changes.next().await.is_some() {
                    let _ = tx.send(LoopEvent::ClockJumped).await;
                }
            });
        });
    }

    let local_timer = create_timerfd(libc::CLOCK_REALTIME)?;
    let jump_watch = create_clock_jump_watch().ok();

    let mut daemon = Daemon::new();
    let iface_ref = session
        .object_server()
        .interface::<_, ClockInterface>(CLOCK_PATH)
        .await?;

    // Initial sync with wake service and arm local timer.
    sync_wake(&mut daemon, wake_proxy.as_ref()).await;
    let _ = arm_abs_ns(&local_timer, daemon.next_local_target());

    loop {
        let cmd_fut = async { cmd_rx.recv().await.ok().map(LoopEvent::Cmd) };
        let ext_fut = async { ext_rx.recv().await.ok() };
        let timer_fut = async {
            let _ = wait_timerfd(&local_timer).await;
            Some(LoopEvent::TimerTick)
        };
        let jump_fut = async {
            match jump_watch.as_ref() {
                Some(fd) => {
                    let _ = wait_timerfd(fd).await;
                    Some(LoopEvent::ClockJumped)
                }
                None => future::pending().await,
            }
        };
        let haptic_fut = async {
            match daemon.haptic_playing {
                Some((_, until)) => {
                    Timer::at(until).await;
                    Some(LoopEvent::HapticsRenew)
                }
                None => future::pending().await,
            }
        };

        let event = future::or(
            future::or(cmd_fut, ext_fut),
            future::or(future::or(timer_fut, jump_fut), haptic_fut),
        )
        .await;

        let Some(event) = event else {
            daemon.playback.stop();
            return Ok(());
        };

        let mut broadcast = false;
        let mut launch_ringing_ui = false;
        let mut missed_labels: Vec<String> = Vec::new();

        match event {
            LoopEvent::Cmd(Cmd::GetState(reply)) => {
                let _ = reply.send(daemon.snapshot_json()).await;
            }
            LoopEvent::Cmd(Cmd::UpsertAlarm(json, reply)) => {
                match serde_json::from_str::<Alarm>(&json) {
                    Ok(mut alarm) => {
                        if alarm.id.is_empty() {
                            alarm.id = daemon.alloc_id("alarm");
                        }
                        alarm.normalize();
                        // Editing clears any stale fired mark or snooze.
                        daemon.last_fired.remove(&alarm.id);
                        alarm.snoozed_until = None;
                        close_snooze_notif(&mut daemon, &alarm.id, notifications.as_ref()).await;
                        let id = alarm.id.clone();
                        if let Some(existing) = daemon.state.alarms.iter_mut().find(|a| a.id == id)
                        {
                            *existing = alarm;
                        } else {
                            daemon.state.alarms.push(alarm);
                        }
                        daemon.sort_alarms();
                        daemon.persist();
                        broadcast = true;
                        let _ = reply.send(Ok(id)).await;
                    }
                    Err(error) => {
                        let _ = reply.send(Err(error.to_string())).await;
                    }
                }
            }
            LoopEvent::Cmd(Cmd::DeleteAlarm(id, reply)) => {
                daemon.state.alarms.retain(|a| a.id != id);
                daemon
                    .ringing
                    .retain(|r| !(r.kind == AlertKind::Alarm && r.id == id));
                daemon.last_fired.remove(&id);
                close_snooze_notif(&mut daemon, &id, notifications.as_ref()).await;
                daemon.persist();
                broadcast = true;
                let _ = reply.send(()).await;
            }
            LoopEvent::Cmd(Cmd::SetAlarmEnabled(id, enabled, reply)) => {
                if let Some(alarm) = daemon.state.alarms.iter_mut().find(|a| a.id == id) {
                    alarm.enabled = enabled;
                    if !enabled {
                        alarm.snoozed_until = None;
                        daemon
                            .ringing
                            .retain(|r| !(r.kind == AlertKind::Alarm && r.id == id));
                        close_snooze_notif(&mut daemon, &id, notifications.as_ref()).await;
                    } else {
                        daemon.last_fired.remove(&id);
                    }
                    daemon.persist();
                    broadcast = true;
                }
                let _ = reply.send(()).await;
            }
            LoopEvent::Cmd(Cmd::Snooze(id, reply)) => {
                snooze_alert(&mut daemon, &id, notifications.as_ref()).await;
                broadcast = true;
                let _ = reply.send(()).await;
            }
            LoopEvent::Cmd(Cmd::Dismiss(id, reply)) => {
                dismiss_alert(&mut daemon, &id, notifications.as_ref()).await;
                broadcast = true;
                let _ = reply.send(()).await;
            }
            LoopEvent::Cmd(Cmd::DismissAll(reply)) => {
                let ids: Vec<String> = daemon.ringing.iter().map(|r| r.id.clone()).collect();
                for id in ids {
                    dismiss_alert(&mut daemon, &id, notifications.as_ref()).await;
                }
                broadcast = true;
                let _ = reply.send(()).await;
            }
            LoopEvent::Cmd(Cmd::StartTimer {
                label,
                duration_ms,
                tone,
                vibrate,
                reply,
            }) => {
                if duration_ms == 0 {
                    let _ = reply
                        .send(Err("duration must be greater than zero".into()))
                        .await;
                } else {
                    let id = daemon.alloc_id("timer");
                    let now_ms = now_epoch_ms();
                    let entry = TimerEntry {
                        id: id.clone(),
                        label: label.trim().chars().take(60).collect(),
                        duration_ms,
                        remaining_ms: duration_ms,
                        end_epoch_ms: Some(now_ms + duration_ms as i64),
                        running: true,
                        tone: AlarmTone::from_id(&tone),
                        vibrate,
                    };
                    daemon.state.timers.push(entry);
                    daemon.persist();
                    broadcast = true;
                    let _ = reply.send(Ok(id)).await;
                }
            }
            LoopEvent::Cmd(Cmd::PauseTimer(id, reply)) => {
                let now_ms = now_epoch_ms();
                if let Some(timer) = daemon.state.timers.iter_mut().find(|t| t.id == id)
                    && timer.running
                {
                    timer.remaining_ms = timer.remaining_at(now_ms);
                    timer.end_epoch_ms = None;
                    timer.running = false;
                    daemon.persist();
                    broadcast = true;
                }
                let _ = reply.send(()).await;
            }
            LoopEvent::Cmd(Cmd::ResumeTimer(id, reply)) => {
                let now_ms = now_epoch_ms();
                if let Some(timer) = daemon.state.timers.iter_mut().find(|t| t.id == id)
                    && !timer.running
                {
                    if timer.remaining_ms == 0 {
                        timer.remaining_ms = timer.duration_ms;
                    }
                    timer.end_epoch_ms = Some(now_ms + timer.remaining_ms as i64);
                    timer.running = true;
                    daemon
                        .ringing
                        .retain(|r| !(r.kind == AlertKind::Timer && r.id == id));
                    daemon.persist();
                    broadcast = true;
                }
                let _ = reply.send(()).await;
            }
            LoopEvent::Cmd(Cmd::ResetTimer(id, reply)) => {
                if let Some(timer) = daemon.state.timers.iter_mut().find(|t| t.id == id) {
                    timer.running = false;
                    timer.remaining_ms = timer.duration_ms;
                    timer.end_epoch_ms = None;
                    daemon
                        .ringing
                        .retain(|r| !(r.kind == AlertKind::Timer && r.id == id));
                    daemon.persist();
                    broadcast = true;
                }
                let _ = reply.send(()).await;
            }
            LoopEvent::Cmd(Cmd::AddTimerMinute(id, reply)) => {
                add_timer_minute(&mut daemon, &id);
                broadcast = true;
                let _ = reply.send(()).await;
            }
            LoopEvent::Cmd(Cmd::DeleteTimer(id, reply)) => {
                daemon.state.timers.retain(|t| t.id != id);
                daemon
                    .ringing
                    .retain(|r| !(r.kind == AlertKind::Timer && r.id == id));
                daemon.persist();
                broadcast = true;
                let _ = reply.send(()).await;
            }
            LoopEvent::Cmd(Cmd::SetCities(json, reply)) => {
                match serde_json::from_str::<Vec<WorldCity>>(&json) {
                    Ok(cities) => {
                        daemon.state.cities = cities;
                        daemon.persist();
                        broadcast = true;
                        let _ = reply.send(Ok(())).await;
                    }
                    Err(error) => {
                        let _ = reply.send(Err(error.to_string())).await;
                    }
                }
            }
            LoopEvent::Cmd(Cmd::PreviewTone(tone)) => {
                if daemon.ringing.is_empty() {
                    daemon.playback.play_preview(AlarmTone::from_id(&tone));
                }
            }
            LoopEvent::Cmd(Cmd::StopPreview) => {
                if daemon.ringing.is_empty() {
                    daemon.playback.stop();
                }
            }
            LoopEvent::TimerTick | LoopEvent::WakeWoke => {
                let (changed, newly, missed) = daemon.tick_due();
                broadcast |= changed;
                launch_ringing_ui |= newly;
                missed_labels = missed;
            }
            LoopEvent::ClockJumped => {
                if let Some(fd) = jump_watch.as_ref() {
                    let _ = rearm_clock_jump_watch(fd);
                }
                let (_, newly, missed) = daemon.tick_due();
                launch_ringing_ui |= newly;
                missed_labels = missed;
                // Force wake resync even if state didn't change, since local
                // timezone or clock offset may have shifted next fire timestamps.
                broadcast = true;
            }
            LoopEvent::WakeServiceEvent => {
                broadcast = true;
            }
            LoopEvent::NotifToken(id, token) => {
                daemon.activation_token = Some((id, token));
            }
            LoopEvent::NotifAction(id, action) => {
                let token = daemon
                    .activation_token
                    .take()
                    .filter(|(of, _)| *of == id)
                    .map(|(_, tok)| tok);
                if let Some((_, alert_id, kind)) = daemon
                    .ringing_notif
                    .as_ref()
                    .filter(|(nid, _, _)| *nid == id)
                    .cloned()
                {
                    match action.as_str() {
                        "snooze" => {
                            snooze_alert(&mut daemon, &alert_id, notifications.as_ref()).await;
                            broadcast = true;
                        }
                        "dismiss" => {
                            dismiss_alert(&mut daemon, &alert_id, notifications.as_ref()).await;
                            broadcast = true;
                        }
                        "add_minute" if kind == AlertKind::Timer => {
                            add_timer_minute(&mut daemon, &alert_id);
                            broadcast = true;
                        }
                        "default" => {
                            launch_clock_app(true, token);
                        }
                        _ => {}
                    }
                } else if let Some(alarm_id) = daemon
                    .snooze_notifs
                    .iter()
                    .find_map(|(aid, &nid)| (nid == id).then(|| aid.clone()))
                {
                    match action.as_str() {
                        "dismiss" => {
                            dismiss_alert(&mut daemon, &alarm_id, notifications.as_ref()).await;
                            broadcast = true;
                        }
                        "default" => {
                            launch_clock_app(false, token);
                        }
                        _ => {}
                    }
                }
            }
            LoopEvent::HapticsRenew => {
                if daemon.ringing.iter().any(|r| r.vibrate) {
                    daemon.haptic_playing = start_haptic_ring(haptics.as_ref()).await;
                } else {
                    daemon.haptic_playing = None;
                }
            }
        }

        // Post missed-alarm notices if any timed out.
        for label in missed_labels {
            post_missed_notif(&label, notifications.as_ref()).await;
        }

        // Reconcile ringing side effects (audio, haptics, screen wake, inhibitors, notification).
        reconcile_ringing(
            &mut daemon,
            wake_proxy.as_ref(),
            screensaver.as_ref(),
            haptics.as_ref(),
            notifications.as_ref(),
            system.as_ref(),
            launch_ringing_ui,
        )
        .await;

        if broadcast {
            sync_wake(&mut daemon, wake_proxy.as_ref()).await;
            let _ = arm_abs_ns(&local_timer, daemon.next_local_target());
            let emitter = iface_ref.signal_emitter();
            let _ = ClockInterface::state_changed(emitter, daemon.snapshot_json()).await;
        } else {
            let _ = arm_abs_ns(&local_timer, daemon.next_local_target());
        }
    }
}

async fn snooze_alert(
    daemon: &mut Daemon,
    id: &str,
    notifications: Option<&NotificationsProxy<'_>>,
) {
    let alert = daemon.ringing.iter().find(|r| r.id == id).cloned();
    daemon.ringing.retain(|r| r.id != id);
    if let Some(alert) = alert
        && alert.kind == AlertKind::Alarm
    {
        let snoozed = daemon
            .state
            .alarms
            .iter_mut()
            .find(|a| a.id == id)
            .map(|alarm| {
                let snooze_until = now_epoch_secs() + i64::from(alarm.snooze_minutes.max(1)) * 60;
                alarm.snoozed_until = Some(snooze_until);
                (alarm.id.clone(), alarm.label.clone(), snooze_until)
            });
        if let Some((alarm_id, label, snooze_until)) = snoozed {
            daemon.persist();
            post_snooze_notif(daemon, alarm_id, &label, snooze_until, notifications).await;
        }
    }
}

async fn dismiss_alert(
    daemon: &mut Daemon,
    id: &str,
    notifications: Option<&NotificationsProxy<'_>>,
) {
    let was_ringing = daemon.ringing.iter().any(|r| r.id == id);
    daemon.ringing.retain(|r| r.id != id);
    if let Some(alarm) = daemon.state.alarms.iter_mut().find(|a| a.id == id) {
        let was_snoozed = alarm.snoozed_until.take().is_some();
        if (was_ringing || was_snoozed) && alarm.days == 0 {
            alarm.enabled = false;
        }
        close_snooze_notif(daemon, id, notifications).await;
    }
    daemon.persist();
}

fn add_timer_minute(daemon: &mut Daemon, id: &str) {
    let now_ms = now_epoch_ms();
    daemon
        .ringing
        .retain(|r| !(r.kind == AlertKind::Timer && r.id == id));
    if let Some(timer) = daemon.state.timers.iter_mut().find(|t| t.id == id) {
        if timer.running {
            let rem = timer.remaining_at(now_ms) + 60_000;
            timer.duration_ms = timer.duration_ms.max(rem);
            timer.remaining_ms = rem;
            timer.end_epoch_ms = Some(now_ms + rem as i64);
        } else {
            let rem = timer.remaining_ms + 60_000;
            timer.duration_ms = timer.duration_ms.max(rem);
            timer.remaining_ms = rem;
            timer.end_epoch_ms = Some(now_ms + rem as i64);
            timer.running = true;
        }
        daemon.persist();
    }
}

async fn sync_wake(daemon: &mut Daemon, wake: Option<&ClockWake1Proxy<'_>>) {
    let now = now_epoch_secs();
    let sched_alarms = daemon.active_alarms_for_schedule();
    let earliest = earliest_wake_epoch(&sched_alarms, &daemon.state.timers, now);
    let Some(wake) = wake else {
        daemon.s2idle_wake_available = false;
        daemon.next_wake_epoch = 0;
        return;
    };
    let res = match earliest {
        Some(ts) => wake.set_wake(ts).await,
        None => wake.clear_wake().await,
    };
    match wake.status().await {
        Ok((supported, armed)) => {
            daemon.s2idle_wake_available = supported && res.is_ok();
            daemon.next_wake_epoch = if daemon.s2idle_wake_available {
                armed
            } else {
                0
            };
        }
        Err(_) => {
            daemon.s2idle_wake_available = false;
            daemon.next_wake_epoch = 0;
        }
    }
}

async fn reconcile_ringing(
    daemon: &mut Daemon,
    wake: Option<&ClockWake1Proxy<'_>>,
    screensaver: Option<&ScreenSaverProxy<'_>>,
    haptics: Option<&Haptics1Proxy<'_>>,
    notifications: Option<&NotificationsProxy<'_>>,
    system: Option<&Connection>,
    newly_ringing: bool,
) {
    if let Some(alert) = daemon.ringing.first().cloned() {
        // 1. Keep system awake via denial-clock-wake's logind sleep inhibitor.
        if let Some(wake) = wake {
            let _ = wake.set_ringing(true).await;
        }
        // 2. Wake display and keep screen on via org.freedesktop.ScreenSaver.
        if let Some(ss) = screensaver {
            if daemon.screensaver_cookie.is_none() {
                daemon.screensaver_cookie = ss.inhibit("Clock", "Alarm ringing").await.ok();
            }
            if newly_ringing {
                let _ = ss.simulate_user_activity().await;
            }
        }
        // 3. Play looping alarm tone.
        let desired_audio = Some((alert.tone, alert.gradual_volume));
        if daemon.audio_ringing_key != desired_audio {
            daemon
                .playback
                .start_ringing(alert.tone, alert.gradual_volume);
            daemon.audio_ringing_key = desired_audio;
        }
        // 4. Vibrate via hapticd if requested.
        let wants_vibrate = daemon.ringing.iter().any(|r| r.vibrate);
        match (wants_vibrate, daemon.haptic_playing) {
            (true, None) => daemon.haptic_playing = start_haptic_ring(haptics).await,
            (false, Some((effect, _))) => {
                if let Some(h) = haptics {
                    let _ = h.cancel(effect).await;
                }
                daemon.haptic_playing = None;
            }
            _ => {}
        }
        // 5. Post / refresh the urgent ringing notification (`category = "alarm.ringing"`).
        let needs_post = newly_ringing
            || daemon
                .ringing_notif
                .as_ref()
                .is_none_or(|(_, aid, _)| *aid != alert.id);
        if needs_post {
            close_snooze_notif(daemon, &alert.id, notifications).await;
            post_ringing_notif(daemon, &alert, notifications).await;
        }
        // 6. Launch Clock over the lock screen when locked on mobile.
        if newly_ringing && session_locked(system).await {
            launch_clock_app(true, None);
        }
    } else {
        // Nothing ringing: release audio, haptics, inhibitors, and ringing notification.
        if daemon.audio_ringing_key.is_some() {
            daemon.playback.stop();
            daemon.audio_ringing_key = None;
        }
        if let Some((effect, _)) = daemon.haptic_playing.take()
            && let Some(h) = haptics
        {
            let _ = h.cancel(effect).await;
        }
        if let Some(cookie) = daemon.screensaver_cookie.take()
            && let Some(ss) = screensaver
        {
            let _ = ss.un_inhibit(cookie).await;
        }
        if let Some(wake) = wake {
            let _ = wake.set_ringing(false).await;
        }
        if let Some((nid, _, _)) = daemon.ringing_notif.take()
            && let Some(notifs) = notifications
        {
            let _ = notifs.close_notification(nid).await;
        }
    }
}

async fn start_haptic_ring(haptics: Option<&Haptics1Proxy<'_>>) -> Option<(u64, Instant)> {
    let haptics = haptics?;
    let strength = read_vibration_strength();
    if strength == 0 {
        return None;
    }
    let level = (f64::from(strength) / 100.0).clamp(0.2, 1.0);
    // Rhythmic double-pulse alarm cadence: 500ms on, 250ms off, 500ms on, 750ms off (2s/beat).
    let steps: Vec<(u32, f64)> = (0..HAPTIC_BEATS)
        .flat_map(|_| [(500, level), (250, 0.0), (500, level), (750, 0.0)])
        .collect();
    let total_ms = u64::from(HAPTIC_BEATS) * 2000;
    match haptics.play_pattern("", &steps).await {
        Ok(id) => Some((id, Instant::now() + Duration::from_millis(total_ms))),
        Err(_) => None,
    }
}

async fn post_ringing_notif(
    daemon: &mut Daemon,
    alert: &RingingAlert,
    notifications: Option<&NotificationsProxy<'_>>,
) {
    let Some(notifs) = notifications else {
        return;
    };
    let twenty_four = read_twenty_four_hour_clock();
    let (summary, body, actions): (String, String, Vec<&str>) = match alert.kind {
        AlertKind::Alarm => {
            let title = if alert.label.is_empty() {
                "Alarm".to_owned()
            } else {
                alert.label.clone()
            };
            let body = format_time(alert.hour, alert.minute, twenty_four);
            (
                title,
                body,
                vec!["snooze", "Snooze", "dismiss", "Dismiss", "default", "Open"],
            )
        }
        AlertKind::Timer => (
            "Timer finished".to_owned(),
            alert.label.clone(),
            vec![
                "add_minute",
                "+1 min",
                "dismiss",
                "Dismiss",
                "default",
                "Open",
            ],
        ),
    };
    let replaces = daemon.ringing_notif.as_ref().map_or(0, |(nid, _, _)| *nid);
    let hints = HashMap::from([
        ("desktop-entry", Value::from(CLOCK_APP_ID)),
        ("category", Value::from("alarm.ringing")),
        ("urgency", Value::from(2u8)),
        ("x-denial-alert", Value::from(true)),
        ("x-denial-clearable", Value::from(false)),
    ]);
    if let Ok(nid) = notifs
        .notify(
            "Clock",
            replaces,
            CLOCK_APP_ID,
            &summary,
            &body,
            &actions,
            hints,
            0,
        )
        .await
    {
        daemon.ringing_notif = Some((nid, alert.id.clone(), alert.kind));
    }
}

async fn post_snooze_notif(
    daemon: &mut Daemon,
    alarm_id: String,
    label: &str,
    until_epoch: i64,
    notifications: Option<&NotificationsProxy<'_>>,
) {
    let Some(notifs) = notifications else {
        return;
    };
    let dt = denial_clock::tz::local_datetime(until_epoch);
    let until_str = format_time(dt.hour, dt.minute, read_twenty_four_hour_clock());
    let summary = if label.is_empty() {
        format!("Snoozed until {until_str}")
    } else {
        format!("{label} · Snoozed until {until_str}")
    };
    let replaces = daemon.snooze_notifs.get(&alarm_id).copied().unwrap_or(0);
    let hints = HashMap::from([
        ("desktop-entry", Value::from(CLOCK_APP_ID)),
        ("category", Value::from("alarm")),
        ("resident", Value::from(true)),
        ("x-denial-alert", Value::from(false)),
    ]);
    if let Ok(nid) = notifs
        .notify(
            "Clock",
            replaces,
            CLOCK_APP_ID,
            &summary,
            "Alarm snoozed",
            &["dismiss", "Dismiss", "default", "Open"],
            hints,
            -1,
        )
        .await
    {
        daemon.snooze_notifs.insert(alarm_id, nid);
    }
}

async fn close_snooze_notif(
    daemon: &mut Daemon,
    alarm_id: &str,
    notifications: Option<&NotificationsProxy<'_>>,
) {
    if let Some(nid) = daemon.snooze_notifs.remove(alarm_id)
        && let Some(notifs) = notifications
    {
        let _ = notifs.close_notification(nid).await;
    }
}

async fn post_missed_notif(label: &str, notifications: Option<&NotificationsProxy<'_>>) {
    let Some(notifs) = notifications else {
        return;
    };
    let hints = HashMap::from([
        ("desktop-entry", Value::from(CLOCK_APP_ID)),
        ("category", Value::from("alarm")),
    ]);
    let _ = notifs
        .notify(
            "Clock",
            0,
            CLOCK_APP_ID,
            "Missed alarm",
            label,
            &["default", "Open"],
            hints,
            -1,
        )
        .await;
}

async fn session_locked(system: Option<&Connection>) -> bool {
    let Some(bus) = system else {
        return false;
    };
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    let Ok(manager) = zbus::Proxy::new(
        bus,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await
    else {
        return false;
    };
    let Ok(user_path) = manager
        .call::<_, _, OwnedObjectPath>("GetUser", &(uid,))
        .await
    else {
        return false;
    };
    let Ok(user) = zbus::Proxy::new(
        bus,
        "org.freedesktop.login1",
        user_path,
        "org.freedesktop.login1.User",
    )
    .await
    else {
        return false;
    };
    let Ok((_, session_path)) = user
        .get_property::<(String, OwnedObjectPath)>("Display")
        .await
    else {
        return false;
    };
    let Ok(session) = zbus::Proxy::new(
        bus,
        "org.freedesktop.login1",
        session_path,
        "org.freedesktop.login1.Session",
    )
    .await
    else {
        return false;
    };
    session
        .get_property::<bool>("LockedHint")
        .await
        .unwrap_or(false)
}

fn launch_clock_app(ringing: bool, token: Option<String>) {
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join("clock")))
        .filter(|p| p.exists());
    let installed = PathBuf::from("/usr/lib/denial-apps/clock");
    let program = if let Some(path) = sibling {
        path
    } else if installed.exists() {
        installed
    } else {
        PathBuf::from("clock")
    };
    let mut cmd = ProcessCommand::new(program);
    if ringing {
        cmd.arg("--ringing");
    }
    if let Some(token) = token {
        cmd.env("XDG_ACTIVATION_TOKEN", token);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Ok(mut child) = cmd.spawn() {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_daemon() -> Daemon {
        let dir = std::env::temp_dir().join(format!(
            "denial-clockd-test-{}-{}",
            std::process::id(),
            now_epoch_ms()
        ));
        let _ = std::fs::create_dir_all(&dir);
        Daemon {
            path: dir.join("state.json"),
            state: ClockState::default(),
            ringing: Vec::new(),
            last_fired: HashMap::new(),
            ringing_notif: None,
            snooze_notifs: HashMap::new(),
            activation_token: None,
            s2idle_wake_available: false,
            next_wake_epoch: 0,
            screensaver_cookie: None,
            haptic_playing: None,
            audio_ringing_key: None,
            playback: TonePlayback::new(),
            next_id_seq: 1,
        }
    }

    #[test]
    fn snooze_and_dismiss_update_alarm_state() {
        let mut d = test_daemon();
        let now = now_epoch_secs();
        let mut alarm = Alarm::new("a1".into(), 7, 0);
        alarm.snooze_minutes = 5;
        d.state.alarms.push(alarm);
        d.ringing.push(RingingAlert {
            kind: AlertKind::Alarm,
            id: "a1".into(),
            label: "Wake up".into(),
            fired_at: now,
            hour: 7,
            minute: 0,
            tone: AlarmTone::Dawn,
            vibrate: true,
            snooze_minutes: 5,
            gradual_volume: true,
        });

        // Snooze clears ringing and schedules snoozed_until ~5 min ahead.
        future::block_on(snooze_alert(&mut d, "a1", None));
        assert!(d.ringing.is_empty());
        let snooze_ts = d.state.alarms[0].snoozed_until.expect("snooze timestamp");
        assert!(snooze_ts >= now + 295 && snooze_ts <= now + 305);
        assert!(d.state.alarms[0].enabled);

        // Dismiss clears snooze and disables a one-shot alarm.
        future::block_on(dismiss_alert(&mut d, "a1", None));
        assert!(d.state.alarms[0].snoozed_until.is_none());
        assert!(!d.state.alarms[0].enabled);

        let _ = std::fs::remove_file(&d.path);
    }

    #[test]
    fn timer_completes_and_add_minute_restarts() {
        let mut d = test_daemon();
        let now_ms = now_epoch_ms();
        d.state.timers.push(TimerEntry {
            id: "t1".into(),
            label: "Tea".into(),
            duration_ms: 180_000,
            remaining_ms: 180_000,
            end_epoch_ms: Some(now_ms - 1000),
            running: true,
            tone: AlarmTone::Chime,
            vibrate: true,
        });

        let (changed, newly, _) = d.tick_due();
        assert!(changed);
        assert!(newly);
        assert_eq!(d.ringing.len(), 1);
        assert_eq!(d.ringing[0].kind, AlertKind::Timer);
        assert!(!d.state.timers[0].running);

        add_timer_minute(&mut d, "t1");
        assert!(d.ringing.is_empty());
        assert!(d.state.timers[0].running);
        assert!(d.state.timers[0].remaining_at(now_epoch_ms()) > 55_000);

        let _ = std::fs::remove_file(&d.path);
    }
}
