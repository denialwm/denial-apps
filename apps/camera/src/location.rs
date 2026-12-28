//! Lightweight async GPS tracker talking to Phonewave's `dmail`
//! (`org.dmail`, `/org/dmail`, `org.dmail.Location1` on the system bus).
//!
//! `dmail` powers the GNSS engine only while a client requests it via `Start`.
//! `LocationController` never calls `Start` while disabled, and immediately
//! calls `Stop` (and drops the D-Bus connection) whenever disabled or dropped.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_channel::{Receiver, Sender};
use futures_lite::{FutureExt, StreamExt};
use zbus::fdo::DBusProxy;
use zbus::zvariant::OwnedValue;
use zbus::{Connection, MatchRule, MessageStream};

const NAME: &str = "org.dmail";
const PATH: &str = "/org/dmail";
const LOCATION: &str = "org.dmail.Location1";
const SETTLE: Duration = Duration::from_millis(150);
const RETRY: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpsFix {
    pub latitude: f64,
    pub longitude: f64,
    /// Metres above ellipsoid, when present.
    pub altitude: Option<f64>,
    /// Horizontal accuracy radius in metres, when present.
    pub accuracy: Option<f64>,
    /// Unix timestamp in seconds.
    pub timestamp: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum GpsStatus {
    #[default]
    Off = 0,
    Searching = 1,
    Fixed = 2,
    Unavailable = 3,
}

impl GpsStatus {
    #[cfg(test)]
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Searching,
            2 => Self::Fixed,
            3 => Self::Unavailable,
            _ => Self::Off,
        }
    }

    fn parse(state: &str) -> Self {
        match state {
            "off" => Self::Off,
            "searching" => Self::Searching,
            "fixed" => Self::Fixed,
            _ => Self::Unavailable,
        }
    }
}

/// Controls Camera's `dmail` GPS geotagging session.
///
/// Dropping the controller signals the background task to call `Stop` and
/// close its D-Bus connection immediately.
pub struct LocationController {
    cmd: Sender<bool>,
    enabled: Arc<AtomicBool>,
    latest: Arc<Mutex<Option<GpsFix>>>,
    status: Arc<AtomicU8>,
}

impl LocationController {
    /// Creates a `LocationController`, a status notification receiver, and the
    /// background async driver future.
    pub fn start(
        initial_enabled: bool,
    ) -> (
        Self,
        Receiver<GpsStatus>,
        impl Future<Output = ()> + Send + 'static,
    ) {
        let (cmd_tx, cmd_rx) = async_channel::unbounded();
        let (status_tx, status_rx) = async_channel::bounded(8);
        let enabled = Arc::new(AtomicBool::new(initial_enabled));
        let latest = Arc::new(Mutex::new(None));
        let status = Arc::new(AtomicU8::new(GpsStatus::Off as u8));

        let controller = Self {
            cmd: cmd_tx,
            enabled: enabled.clone(),
            latest: latest.clone(),
            status: status.clone(),
        };
        let fut = run(initial_enabled, cmd_rx, latest, status, status_tx);
        (controller, status_rx, fut)
    }

    pub fn set_enabled(&self, enabled: bool) {
        let prev = self.enabled.swap(enabled, Ordering::Relaxed);
        if !enabled {
            if let Ok(mut guard) = self.latest.lock() {
                *guard = None;
            }
            self.status.store(GpsStatus::Off as u8, Ordering::Relaxed);
        }
        if prev != enabled {
            let _ = self.cmd.try_send(enabled);
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn latest(&self) -> Option<GpsFix> {
        if !self.is_enabled() {
            return None;
        }
        self.latest.lock().ok().and_then(|guard| *guard)
    }

    #[cfg(test)]
    pub fn status(&self) -> GpsStatus {
        GpsStatus::from_u8(self.status.load(Ordering::Relaxed))
    }
}

impl Drop for LocationController {
    fn drop(&mut self) {
        self.enabled.store(false, Ordering::Relaxed);
        let _ = self.cmd.try_send(false);
        self.cmd.close();
    }
}

struct Shared {
    latest: Arc<Mutex<Option<GpsFix>>>,
    status: Arc<AtomicU8>,
    status_tx: Sender<GpsStatus>,
}

impl Shared {
    fn set_fix(&self, fix: Option<GpsFix>) {
        if let Ok(mut guard) = self.latest.lock() {
            *guard = fix;
        }
    }

    fn set_status(&self, next: GpsStatus) {
        let prev = self.status.swap(next as u8, Ordering::Relaxed);
        if prev != next as u8 {
            let _ = self.status_tx.try_send(next);
        }
    }
}

async fn run(
    initial_enabled: bool,
    cmd: Receiver<bool>,
    latest: Arc<Mutex<Option<GpsFix>>>,
    status: Arc<AtomicU8>,
    status_tx: Sender<GpsStatus>,
) {
    let shared = Shared {
        latest,
        status,
        status_tx,
    };
    let mut active = initial_enabled;

    loop {
        // Coalesce any queued enable/disable toggles to the newest state.
        while let Ok(next) = cmd.try_recv() {
            active = next;
        }
        if !active {
            shared.set_fix(None);
            shared.set_status(GpsStatus::Off);
            match cmd.recv().await {
                Ok(next) => {
                    active = next;
                    continue;
                }
                Err(_) => return,
            }
        }

        match follow_once(&cmd, &shared).await {
            Outcome::Disabled => {
                active = false;
                shared.set_fix(None);
                shared.set_status(GpsStatus::Off);
            }
            Outcome::Closed => {
                shared.set_fix(None);
                shared.set_status(GpsStatus::Off);
                return;
            }
            Outcome::Reconnect => {}
            Outcome::Error => {
                shared.set_fix(None);
                shared.set_status(GpsStatus::Unavailable);
                // Wait for retry backoff or a disable/drop command.
                let next = async {
                    async_io::Timer::after(RETRY).await;
                    None
                }
                .or(async { Some(cmd.recv().await) })
                .await;
                match next {
                    Some(Ok(false)) => active = false,
                    Some(Err(_)) => return,
                    _ => {}
                }
            }
        }
    }
}

enum Outcome {
    Disabled,
    Closed,
    Reconnect,
    Error,
}

enum Wake {
    Signal(bool),
    Owner,
    Cmd(Option<bool>),
}

async fn follow_once(cmd: &Receiver<bool>, shared: &Shared) -> Outcome {
    let Ok(bus) = Connection::system().await else {
        return Outcome::Error;
    };
    let Ok(dbus) = DBusProxy::new(&bus).await else {
        return Outcome::Error;
    };
    let Ok(mut owners) = dbus
        .receive_name_owner_changed_with_args(&[(0, NAME)])
        .await
    else {
        return Outcome::Error;
    };
    let Ok(name) = NAME.try_into() else {
        return Outcome::Error;
    };
    let Ok(running) = dbus.name_has_owner(name).await else {
        return Outcome::Error;
    };

    if !running {
        shared.set_fix(None);
        shared.set_status(GpsStatus::Unavailable);
        return wait_for_owner_or_cmd(&mut owners, cmd).await;
    }

    let Ok(rule) = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(NAME)
        .and_then(|b| b.path(PATH))
        .and_then(|b| b.interface("org.freedesktop.DBus.Properties"))
        .and_then(|b| b.member("PropertiesChanged"))
        .and_then(|b| b.arg(0, LOCATION))
        .map(|b| b.build())
    else {
        return Outcome::Error;
    };
    let Ok(mut signals) = MessageStream::for_match_rule(rule, &bus, Some(32)).await else {
        return Outcome::Error;
    };

    // Probe Location1 before calling Start so older dmail versions degrade cleanly.
    match read_state(&bus).await {
        Ok(Some((st, fix))) => {
            shared.set_fix(fix);
            shared.set_status(st);
        }
        Ok(None) => {
            shared.set_fix(None);
            shared.set_status(GpsStatus::Unavailable);
            return wait_for_owner_or_cmd(&mut owners, cmd).await;
        }
        Err(_) => return Outcome::Error,
    }

    if call_location(&bus, "Start").await.is_err() {
        shared.set_status(GpsStatus::Unavailable);
        return Outcome::Error;
    }

    // Re-read after Start to pick up the Searching/Fixed transition immediately.
    if let Ok(Some((st, fix))) = read_state(&bus).await {
        shared.set_fix(fix);
        shared.set_status(st);
    }

    loop {
        let wake = async { Wake::Signal(signals.next().await.is_some()) }
            .or(async {
                owners.next().await;
                Wake::Owner
            })
            .or(async { Wake::Cmd(cmd.recv().await.ok()) })
            .await;

        match wake {
            Wake::Signal(true) => {
                async_io::Timer::after(SETTLE).await;
                while let Some(Some(_)) = futures_lite::future::poll_once(signals.next()).await {}
                match read_state(&bus).await {
                    Ok(Some((st, fix))) => {
                        shared.set_fix(fix);
                        shared.set_status(st);
                    }
                    Ok(None) => {
                        let _ = call_location(&bus, "Stop").await;
                        shared.set_fix(None);
                        shared.set_status(GpsStatus::Unavailable);
                        return Outcome::Reconnect;
                    }
                    Err(_) => {
                        let _ = call_location(&bus, "Stop").await;
                        return Outcome::Error;
                    }
                }
            }
            Wake::Signal(false) | Wake::Owner => {
                let _ = call_location(&bus, "Stop").await;
                shared.set_fix(None);
                return Outcome::Reconnect;
            }
            Wake::Cmd(Some(true)) => {}
            Wake::Cmd(Some(false)) => {
                let _ = call_location(&bus, "Stop").await;
                return Outcome::Disabled;
            }
            Wake::Cmd(None) => {
                let _ = call_location(&bus, "Stop").await;
                return Outcome::Closed;
            }
        }
    }
}

async fn wait_for_owner_or_cmd(
    owners: &mut zbus::fdo::NameOwnerChangedStream,
    cmd: &Receiver<bool>,
) -> Outcome {
    loop {
        let wake = async {
            owners.next().await;
            Wake::Owner
        }
        .or(async { Wake::Cmd(cmd.recv().await.ok()) })
        .await;
        match wake {
            Wake::Owner => return Outcome::Reconnect,
            Wake::Cmd(Some(true)) => {}
            Wake::Cmd(Some(false)) => return Outcome::Disabled,
            Wake::Cmd(None) => return Outcome::Closed,
            Wake::Signal(_) => {}
        }
    }
}

async fn call_location(bus: &Connection, method: &str) -> zbus::Result<()> {
    bus.call_method(Some(NAME), PATH, Some(LOCATION), method, &())
        .await
        .map(drop)
}

async fn read_state(bus: &Connection) -> zbus::Result<Option<(GpsStatus, Option<GpsFix>)>> {
    let reply = bus
        .call_method(
            Some(NAME),
            PATH,
            Some("org.freedesktop.DBus.Properties"),
            "GetAll",
            &(LOCATION,),
        )
        .await;
    let props = match reply {
        Ok(reply) => reply.body().deserialize::<HashMap<String, OwnedValue>>()?,
        Err(zbus::Error::MethodError(..)) => return Ok(None),
        Err(error) => return Err(error),
    };
    let status = get_prop::<String>(&props, "State")
        .map(|s| GpsStatus::parse(&s))
        .unwrap_or(GpsStatus::Unavailable);
    let pos: Option<(f64, f64, f64, f64, f64, f64, i64)> = get_prop(&props, "Position");
    let fix = pos.and_then(parse_position);
    Ok(Some((status, fix)))
}

fn get_prop<T: TryFrom<OwnedValue>>(
    props: &HashMap<String, OwnedValue>,
    name: &str,
) -> Option<T> {
    props
        .get(name)
        .and_then(|value| value.try_clone().ok()?.try_into().ok())
}

/// Parses `dmail`'s `Position` tuple `(lat, lon, accuracy, altitude, speed, heading, time_ms)`.
/// Non-finite (`NaN`) values become `None`.
pub fn parse_position(
    (latitude, longitude, accuracy, altitude, _speed, _heading, time_ms): (
        f64,
        f64,
        f64,
        f64,
        f64,
        f64,
        i64,
    ),
) -> Option<GpsFix> {
    let known = |value: f64| value.is_finite().then_some(value);
    Some(GpsFix {
        latitude: known(latitude)?,
        longitude: known(longitude)?,
        altitude: known(altitude),
        accuracy: known(accuracy),
        timestamp: time_ms / 1000,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_position_with_and_without_altitude() {
        let nan = f64::NAN;
        assert_eq!(parse_position((nan, nan, nan, nan, nan, nan, 0)), None);

        let full = parse_position((37.7749, -122.4194, 8.5, 42.3, 0.2, 180.0, 1_795_000_000_999))
            .expect("valid fix");
        assert_eq!(full.latitude, 37.7749);
        assert_eq!(full.longitude, -122.4194);
        assert_eq!(full.altitude, Some(42.3));
        assert_eq!(full.accuracy, Some(8.5));
        assert_eq!(full.timestamp, 1_795_000_000);

        let no_alt = parse_position((45.5, 9.2, 12.0, nan, 0.0, nan, 1_700_000_000_000))
            .expect("fix without altitude");
        assert_eq!(no_alt.altitude, None);
        assert_eq!(no_alt.accuracy, Some(12.0));
        assert_eq!(no_alt.timestamp, 1_700_000_000);
    }

    #[test]
    fn parses_gps_status_strings() {
        assert_eq!(GpsStatus::parse("off"), GpsStatus::Off);
        assert_eq!(GpsStatus::parse("searching"), GpsStatus::Searching);
        assert_eq!(GpsStatus::parse("fixed"), GpsStatus::Fixed);
        assert_eq!(GpsStatus::parse("unavailable"), GpsStatus::Unavailable);
        assert_eq!(GpsStatus::parse(""), GpsStatus::Unavailable);
    }

    #[test]
    fn controller_disabled_returns_none_and_off() {
        let (ctrl, _rx, _fut) = LocationController::start(false);
        assert!(!ctrl.is_enabled());
        assert_eq!(ctrl.status(), GpsStatus::Off);
        assert_eq!(ctrl.latest(), None);
    }
}
