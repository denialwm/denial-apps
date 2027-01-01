//! `denial-clock-wake`: minimal system D-Bus service (`org.denialwm.ClockWake1`)
//! holding `CAP_WAKE_ALARM` so scheduled alarms and timers wake the device from
//! `s2idle` through Linux's `CLOCK_REALTIME_ALARM` / hardware RTC alarm.
//!
//! Responsibilities:
//! - Accepts per-UID UTC wake deadlines (`SetWake`, `ClearWake`) from local
//!   users or root, persists them under `STATE_DIRECTORY`, and arms a single
//!   `CLOCK_REALTIME_ALARM` timerfd 2 seconds before the earliest deadline.
//! - Immediately acquires a `systemd-logind` `sleep` block inhibitor upon wake
//!   for a 20-second handoff window so the SoC cannot slip back into `s2idle`
//!   before `denial-clockd` wakes and starts ringing.
//! - Holds a `systemd-logind` `sleep` block inhibitor while any caller marks
//!   `SetRinging(true)`, automatically releasing it if the caller disconnects
//!   from the system bus or after a safety ceiling.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use async_io::Timer;
use clock_service::{
    arm_abs_secs, create_clock_jump_watch, create_timerfd, rearm_clock_jump_watch, wait_timerfd,
};
use denial_clock::dbus::{WAKE_PATH, WAKE_SERVICE};
use denial_clock::schedule::now_epoch_secs;
use futures_lite::{StreamExt, future};
use zbus::fdo::DBusProxy;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedFd, OwnedObjectPath};
use zbus::{Connection, fdo};

/// Wake the SoC this many seconds before the target alarm second so `s2idle`
/// resume and audio DSP bring-up complete before the alarm rings.
const WAKE_LEAD_SECS: i64 = 2;
/// Keep the device awake for this long after an RTC wake while `denial-clockd`
/// takes over ringing and its own inhibitors.
const HANDOFF_HOLD: Duration = Duration::from_secs(20);
/// Safety cap on a caller-held ringing sleep inhibitor.
const MAX_RINGING_HOLD: Duration = Duration::from_secs(20 * 60);

enum Command {
    SetWake {
        uid: u32,
        epoch_secs: i64,
        reply: Sender<Result<(), String>>,
    },
    ClearWake {
        uid: u32,
        reply: Sender<()>,
    },
    SetRinging {
        sender: String,
        ringing: bool,
        reply: Sender<()>,
    },
    Status {
        uid: u32,
        reply: Sender<(bool, i64)>,
    },
    SenderGone(String),
}

struct WakeInterface {
    tx: Sender<Command>,
}

impl WakeInterface {
    async fn authorize(
        &self,
        connection: &Connection,
        header: &Header<'_>,
    ) -> fdo::Result<(u32, String)> {
        let sender = header
            .sender()
            .ok_or_else(|| fdo::Error::AccessDenied("missing bus sender".into()))?
            .to_string();
        let bus = DBusProxy::new(connection).await?;
        let uid = bus
            .get_connection_unix_user(
                sender
                    .clone()
                    .try_into()
                    .map_err(|_| fdo::Error::AccessDenied("invalid bus sender name".into()))?,
            )
            .await?;
        if uid == 0
            || local_user_has_session(connection, uid)
                .await
                .unwrap_or(false)
        {
            return Ok((uid, sender));
        }
        Err(fdo::Error::AccessDenied(
            "requires a local user session or root".into(),
        ))
    }
}

/// Whether `uid` owns a non-remote seat session in `systemd-logind`.
async fn local_user_has_session(connection: &Connection, uid: u32) -> zbus::Result<bool> {
    const LOGIN: &str = "org.freedesktop.login1";
    let manager = zbus::Proxy::new(
        connection,
        LOGIN,
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await?;
    let sessions: Vec<(String, u32, String, String, OwnedObjectPath)> =
        manager.call("ListSessions", &()).await?;
    for (_, owner, _, seat, path) in sessions {
        if owner != uid || seat.is_empty() {
            continue;
        }
        let session =
            zbus::Proxy::new(connection, LOGIN, path, "org.freedesktop.login1.Session").await?;
        let remote: bool = session.get_property("Remote").await.unwrap_or(true);
        if !remote {
            return Ok(true);
        }
    }
    Ok(false)
}

#[zbus::interface(name = "org.denialwm.ClockWake1")]
impl WakeInterface {
    async fn set_wake(
        &self,
        epoch_secs: i64,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<()> {
        let (uid, _) = self.authorize(connection, &header).await?;
        let (reply_tx, reply_rx) = async_channel::bounded(1);
        self.tx
            .send(Command::SetWake {
                uid,
                epoch_secs,
                reply: reply_tx,
            })
            .await
            .map_err(|_| fdo::Error::Failed("wake loop stopped".into()))?;
        reply_rx
            .recv()
            .await
            .map_err(|_| fdo::Error::Failed("wake loop dropped reply".into()))?
            .map_err(fdo::Error::Failed)
    }

    async fn clear_wake(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<()> {
        let (uid, _) = self.authorize(connection, &header).await?;
        let (reply_tx, reply_rx) = async_channel::bounded(1);
        let _ = self
            .tx
            .send(Command::ClearWake {
                uid,
                reply: reply_tx,
            })
            .await;
        let _ = reply_rx.recv().await;
        Ok(())
    }

    async fn set_ringing(
        &self,
        ringing: bool,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<()> {
        let (_, sender) = self.authorize(connection, &header).await?;
        let (reply_tx, reply_rx) = async_channel::bounded(1);
        let _ = self
            .tx
            .send(Command::SetRinging {
                sender,
                ringing,
                reply: reply_tx,
            })
            .await;
        let _ = reply_rx.recv().await;
        Ok(())
    }

    async fn status(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<(bool, i64)> {
        let bus = DBusProxy::new(connection).await?;
        let uid = match header.sender() {
            Some(sender) => bus
                .get_connection_unix_user(sender.clone().into())
                .await
                .unwrap_or(0),
            None => 0,
        };
        let (reply_tx, reply_rx) = async_channel::bounded(1);
        let _ = self
            .tx
            .send(Command::Status {
                uid,
                reply: reply_tx,
            })
            .await;
        Ok(reply_rx.recv().await.unwrap_or((false, 0)))
    }

    #[zbus(signal)]
    async fn woke(
        emitter: &SignalEmitter<'_>,
        uid: u32,
        target_epoch_secs: i64,
    ) -> zbus::Result<()>;
}

fn state_file() -> PathBuf {
    let dir = std::env::var_os("STATE_DIRECTORY")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/lib/denial-clock-wake"));
    dir.join("wakes.json")
}

fn load_wakes() -> HashMap<u32, i64> {
    let Ok(bytes) = std::fs::read(state_file()) else {
        return HashMap::new();
    };
    let parsed: HashMap<String, i64> = serde_json::from_slice(&bytes).unwrap_or_default();
    let now = now_epoch_secs();
    parsed
        .into_iter()
        .filter_map(|(k, v)| {
            let uid = k.parse::<u32>().ok()?;
            // Drop stale alarms from long before this boot.
            (v > now - 60).then_some((uid, v))
        })
        .collect()
}

fn save_wakes(wakes: &HashMap<u32, i64>) {
    let path = state_file();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let map: HashMap<String, i64> = wakes
        .iter()
        .map(|(uid, ts)| (uid.to_string(), *ts))
        .collect();
    if let Ok(json) = serde_json::to_vec(&map) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, &json).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

async fn acquire_sleep_inhibitor(connection: &Connection, reason: &str) -> Option<OwnedFd> {
    let proxy = zbus::Proxy::new(
        connection,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await
    .ok()?;
    match proxy
        .call::<_, _, OwnedFd>("Inhibit", &("sleep", "denial-clock-wake", reason, "block"))
        .await
    {
        Ok(fd) => Some(fd),
        Err(error) => {
            eprintln!("denial-clock-wake: acquiring logind sleep inhibitor: {error}");
            None
        }
    }
}

enum Event {
    Cmd(Command),
    AlarmFired,
    ClockJumped,
    HoldExpired,
    ResumedFromSleep,
}

fn main() -> ExitCode {
    match future::block_on(run()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("denial-clock-wake: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let (tx, rx): (Sender<Command>, Receiver<Command>) = async_channel::unbounded();

    let connection = zbus::connection::Builder::system()?
        .name(WAKE_SERVICE)?
        .serve_at(WAKE_PATH, WakeInterface { tx: tx.clone() })?
        .build()
        .await?;

    // Watch bus disconnects so any ringing inhibitor held by a crashed daemon is released.
    let bus_proxy = DBusProxy::new(&connection).await?;
    let mut name_changes = bus_proxy
        .receive_name_owner_changed_with_args(&[(2, "")])
        .await?;
    let tx_disconnect = tx.clone();
    std::thread::spawn(move || {
        future::block_on(async move {
            while let Some(signal) = name_changes.next().await {
                if let Ok(args) = signal.args()
                    && args.new_owner().is_none()
                {
                    let _ = tx_disconnect
                        .send(Command::SenderGone(args.name().to_string()))
                        .await;
                }
            }
        });
    });

    // Listen to logind PrepareForSleep(false) so we re-check deadlines after any resume.
    let (resume_tx, resume_rx) = async_channel::unbounded::<()>();
    let conn_resume = connection.clone();
    std::thread::spawn(move || {
        future::block_on(async move {
            let Ok(login) = zbus::Proxy::new(
                &conn_resume,
                "org.freedesktop.login1",
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
            )
            .await
            else {
                return;
            };
            let Ok(mut stream) = login.receive_signal("PrepareForSleep").await else {
                return;
            };
            while let Some(msg) = stream.next().await {
                if let Ok(going_to_sleep) = msg.body().deserialize::<bool>()
                    && !going_to_sleep
                {
                    let _ = resume_tx.send(()).await;
                }
            }
        });
    });

    let alarm_timer = match create_timerfd(libc::CLOCK_REALTIME_ALARM) {
        Ok(fd) => {
            eprintln!("denial-clock-wake: CLOCK_REALTIME_ALARM ready");
            Some(fd)
        }
        Err(error) => {
            eprintln!(
                "denial-clock-wake: CLOCK_REALTIME_ALARM unavailable ({error}); s2idle wake disabled"
            );
            None
        }
    };
    let jump_watch = create_clock_jump_watch().ok();

    let mut wakes = load_wakes();
    let mut ringing_senders: HashSet<String> = HashSet::new();
    let mut handoff_until: Option<Instant> = None;
    let mut ringing_until: Option<Instant> = None;
    let mut sleep_inhibitor: Option<OwnedFd> = None;

    arm_next(alarm_timer.as_ref(), &wakes);

    let iface_ref = connection
        .object_server()
        .interface::<_, WakeInterface>(WAKE_PATH)
        .await?;

    loop {
        // Synchronize sleep inhibitor with handoff + ringing state.
        let now_inst = Instant::now();
        if handoff_until.is_some_and(|until| now_inst >= until) {
            handoff_until = None;
        }
        if ringing_until.is_some_and(|until| now_inst >= until) {
            ringing_senders.clear();
            ringing_until = None;
        }
        let should_inhibit = handoff_until.is_some() || !ringing_senders.is_empty();
        if should_inhibit && sleep_inhibitor.is_none() {
            let reason = if !ringing_senders.is_empty() {
                "Alarm ringing"
            } else {
                "Scheduled alarm waking device"
            };
            sleep_inhibitor = acquire_sleep_inhibitor(&connection, reason).await;
        } else if !should_inhibit && sleep_inhibitor.is_some() {
            sleep_inhibitor = None;
        }

        let next_hold_expiry = match (handoff_until, ringing_until) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        let cmd_fut = async { rx.recv().await.ok().map(Event::Cmd) };
        let alarm_fut = async {
            match alarm_timer.as_ref() {
                Some(fd) => {
                    let _ = wait_timerfd(fd).await;
                    Some(Event::AlarmFired)
                }
                None => future::pending().await,
            }
        };
        let jump_fut = async {
            match jump_watch.as_ref() {
                Some(fd) => {
                    let _ = wait_timerfd(fd).await;
                    Some(Event::ClockJumped)
                }
                None => future::pending().await,
            }
        };
        let hold_fut = async {
            match next_hold_expiry {
                Some(at) => {
                    Timer::at(at).await;
                    Some(Event::HoldExpired)
                }
                None => future::pending().await,
            }
        };
        let resume_fut = async {
            resume_rx
                .recv()
                .await
                .ok()
                .map(|()| Event::ResumedFromSleep)
        };

        let event = future::or(
            future::or(cmd_fut, alarm_fut),
            future::or(future::or(jump_fut, hold_fut), resume_fut),
        )
        .await;

        let Some(event) = event else {
            return Ok(());
        };

        match event {
            Event::Cmd(Command::SetWake {
                uid,
                epoch_secs,
                reply,
            }) => {
                if epoch_secs <= 0 {
                    wakes.remove(&uid);
                } else {
                    wakes.insert(uid, epoch_secs);
                }
                save_wakes(&wakes);
                let result = if alarm_timer.is_some() {
                    arm_next(alarm_timer.as_ref(), &wakes);
                    Ok(())
                } else {
                    Err("CLOCK_REALTIME_ALARM is not supported in this environment".into())
                };
                let _ = reply.send(result).await;
            }
            Event::Cmd(Command::ClearWake { uid, reply }) => {
                wakes.remove(&uid);
                save_wakes(&wakes);
                arm_next(alarm_timer.as_ref(), &wakes);
                let _ = reply.send(()).await;
            }
            Event::Cmd(Command::SetRinging {
                sender,
                ringing,
                reply,
            }) => {
                if ringing {
                    ringing_senders.insert(sender);
                    ringing_until = Some(Instant::now() + MAX_RINGING_HOLD);
                } else {
                    ringing_senders.remove(&sender);
                    if ringing_senders.is_empty() {
                        ringing_until = None;
                    }
                }
                let _ = reply.send(()).await;
            }
            Event::Cmd(Command::Status { uid, reply }) => {
                let armed = wakes.get(&uid).copied().unwrap_or(0);
                let _ = reply.send((alarm_timer.is_some(), armed)).await;
            }
            Event::Cmd(Command::SenderGone(sender)) => {
                ringing_senders.remove(&sender);
                if ringing_senders.is_empty() {
                    ringing_until = None;
                }
            }
            Event::AlarmFired | Event::ClockJumped | Event::ResumedFromSleep => {
                if matches!(event, Event::ClockJumped)
                    && let Some(fd) = jump_watch.as_ref()
                {
                    let _ = rearm_clock_jump_watch(fd);
                }
                let now = now_epoch_secs();
                let due: Vec<(u32, i64)> = wakes
                    .iter()
                    .filter(|&(_, &target)| target <= now + WAKE_LEAD_SECS + 1)
                    .map(|(&uid, &target)| (uid, target))
                    .collect();
                if !due.is_empty() {
                    // Hold sleep inhibitor immediately before emitting signal.
                    handoff_until = Some(Instant::now() + HANDOFF_HOLD);
                    if sleep_inhibitor.is_none() {
                        sleep_inhibitor =
                            acquire_sleep_inhibitor(&connection, "Scheduled alarm waking device")
                                .await;
                    }
                    let emitter = iface_ref.signal_emitter();
                    for (uid, target) in due {
                        wakes.remove(&uid);
                        if let Err(error) = WakeInterface::woke(emitter, uid, target).await {
                            eprintln!("denial-clock-wake: emitting Woke signal: {error}");
                        }
                    }
                    save_wakes(&wakes);
                }
                arm_next(alarm_timer.as_ref(), &wakes);
            }
            Event::HoldExpired => {}
        }
    }
}

fn arm_next(timer: Option<&async_io::Async<std::os::fd::OwnedFd>>, wakes: &HashMap<u32, i64>) {
    let Some(timer) = timer else {
        return;
    };
    let now = now_epoch_secs();
    let earliest = wakes.values().copied().min();
    let arm_at = earliest.map(|target| (target - WAKE_LEAD_SECS).max(now + 1));
    if let Err(error) = arm_abs_secs(timer, arm_at) {
        eprintln!("denial-clock-wake: arming CLOCK_REALTIME_ALARM: {error}");
    }
}
