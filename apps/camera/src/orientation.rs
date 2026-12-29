//! Physical device orientation from Phonewave's `steinerd`
//! (`org.steinerd`, `/org/steinerd`, `org.steinerd.Sensors1`).
//!
//! Camera keeps its Wayland surface locked to the device's natural portrait
//! orientation so the viewfinder never tears down or collapses when turning
//! the phone. This module tracks the physical edge pointing up so Camera can
//! rotate compact chrome in place and tell `braun` / the video recorder the
//! capture orientation.
//!
//! `"orientation"` is claimed only while `active` is true, and immediately
//! released when deactivated or dropped. When the phone lies flat
//! (`"undefined"`), the last known orientation is preserved.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_channel::Sender;
use futures_lite::{FutureExt, StreamExt};
use zbus::Connection;
use zbus::fdo::{DBusProxy, PropertiesProxy};
use zbus::names::InterfaceName;
use zbus::zvariant::Value;

const NAME: &str = "org.steinerd";
const PATH: &str = "/org/steinerd";
const INTERFACE: &str = "org.steinerd.Sensors1";
const SENSOR: &str = "orientation";

const ACTIVE_POLL: Duration = Duration::from_millis(200);
const RETRY: Duration = Duration::from_secs(3);

/// Physical edge of the device currently pointing up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeviceOrientation {
    /// Natural upright orientation (top edge up).
    #[default]
    Normal,
    /// Turned 90 degrees clockwise looking at the screen (left edge up).
    LeftUp,
    /// Turned 180 degrees (bottom edge up).
    BottomUp,
    /// Turned 90 degrees counter-clockwise looking at the screen (right edge up).
    RightUp,
}

impl DeviceOrientation {
    /// Parses a `steinerd` `Orientation` string. Returns `None` for
    /// `"undefined"` (phone flat) or unknown values so callers keep the last
    /// valid orientation.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "normal" => Some(Self::Normal),
            "left-up" => Some(Self::LeftUp),
            "bottom-up" => Some(Self::BottomUp),
            "right-up" => Some(Self::RightUp),
            _ => None,
        }
    }

    /// Clockwise turn of the phone from upright looking at the screen, in
    /// degrees (`0`, `90`, `180`, `270`).
    pub fn device_turn(self) -> u16 {
        match self {
            Self::Normal => 0,
            Self::LeftUp => 90,
            Self::BottomUp => 180,
            Self::RightUp => 270,
        }
    }

    /// Clockwise counter-rotation in screen coordinates (degrees) that keeps
    /// compact icons and labels upright for the user holding the phone.
    pub fn ui_angle_deg(self) -> f32 {
        match self {
            Self::Normal => 0.0,
            Self::LeftUp => -90.0,
            Self::BottomUp => 180.0,
            Self::RightUp => 90.0,
        }
    }

    /// True when the phone is held sideways (90 or 270 degrees from natural).
    pub fn is_landscape(self) -> bool {
        matches!(self, Self::LeftUp | Self::RightUp)
    }
}

/// Shortest signed angular delta in degrees (`[-180, 180)`).
pub fn short_way(delta_deg: f32) -> f32 {
    (delta_deg + 180.0).rem_euclid(360.0) - 180.0
}

/// Follows `steinerd`'s `"orientation"` sensor while `active` is true, sending
/// updates on `tx` whenever the physical orientation changes.
pub async fn follow(active: Arc<AtomicBool>, tx: Sender<DeviceOrientation>) {
    let mut last_sent = None;
    loop {
        if tx.is_closed() {
            return;
        }
        if !active.load(Ordering::Relaxed) {
            async_io::Timer::after(ACTIVE_POLL).await;
            continue;
        }
        match run_active(&active, &tx, &mut last_sent).await {
            Ok(()) => {}
            Err(()) if tx.is_closed() => return,
            Err(()) => {
                async_io::Timer::after(RETRY).await;
            }
        }
    }
}

enum Wake {
    Changed {
        orientation: Option<DeviceOrientation>,
        has_orientation: Option<bool>,
    },
    StreamEnded,
    Owner,
    Poll,
}

async fn run_active(
    active: &AtomicBool,
    tx: &Sender<DeviceOrientation>,
    last_sent: &mut Option<DeviceOrientation>,
) -> Result<(), ()> {
    let bus = Connection::system().await.map_err(|_| ())?;
    let dbus = DBusProxy::new(&bus).await.map_err(|_| ())?;
    let mut owners = dbus
        .receive_name_owner_changed_with_args(&[(0, NAME)])
        .await
        .map_err(|_| ())?;

    let running = dbus
        .name_has_owner(NAME.try_into().map_err(|_| ())?)
        .await
        .map_err(|_| ())?;

    if !running {
        loop {
            if !active.load(Ordering::Relaxed) || tx.is_closed() {
                return Ok(());
            }
            let woke_by_owner = async {
                owners.next().await;
                true
            }
            .or(async {
                async_io::Timer::after(ACTIVE_POLL).await;
                false
            })
            .await;
            if woke_by_owner {
                return Ok(());
            }
        }
    }

    let props = PropertiesProxy::builder(&bus)
        .destination(NAME)
        .map_err(|_| ())?
        .path(PATH)
        .map_err(|_| ())?
        .build()
        .await
        .map_err(|_| ())?;

    let mut changes = props.receive_properties_changed().await.map_err(|_| ())?;
    let iface = InterfaceName::try_from(INTERFACE).map_err(|_| ())?;
    let all = props.get_all(iface.clone()).await.map_err(|_| ())?;

    let mut has_orientation = false;
    let mut initial = None;
    for (name, value) in &all {
        match name.as_str() {
            "HasOrientation" => has_orientation = value.downcast_ref::<bool>().unwrap_or(false),
            "Orientation" => initial = parse_value(value),
            _ => {}
        }
    }

    let mut claimed = false;
    if has_orientation && active.load(Ordering::Relaxed) && claim(&bus, true).await {
        claimed = true;
        if let Ok(val) = props.get(iface.clone(), "Orientation").await
            && let Some(parsed) = parse_value(&Value::from(val))
        {
            initial = Some(parsed);
        }
    }
    if claimed && let Some(orient) = initial {
        emit(tx, last_sent, orient).await?;
    }

    loop {
        if !active.load(Ordering::Relaxed) || tx.is_closed() {
            if claimed {
                let _ = claim(&bus, false).await;
            }
            return Ok(());
        }

        let wake = async {
            match changes.next().await {
                Some(signal) => {
                    let mut orientation = None;
                    let mut has_orient = None;
                    if let Ok(args) = signal.args() {
                        for (name, value) in args.changed_properties() {
                            match *name {
                                "Orientation" => orientation = parse_value(value),
                                "HasOrientation" => has_orient = value.downcast_ref::<bool>().ok(),
                                _ => {}
                            }
                        }
                    }
                    Wake::Changed {
                        orientation,
                        has_orientation: has_orient,
                    }
                }
                None => Wake::StreamEnded,
            }
        }
        .or(async {
            owners.next().await;
            Wake::Owner
        })
        .or(async {
            async_io::Timer::after(ACTIVE_POLL).await;
            Wake::Poll
        })
        .await;

        match wake {
            Wake::Poll => {}
            Wake::StreamEnded | Wake::Owner => {
                if claimed {
                    let _ = claim(&bus, false).await;
                }
                return Ok(());
            }
            Wake::Changed {
                orientation,
                has_orientation: avail,
            } => {
                if let Some(now_avail) = avail {
                    if now_avail && !claimed && active.load(Ordering::Relaxed) {
                        claimed = claim(&bus, true).await;
                    } else if !now_avail && claimed {
                        let _ = claim(&bus, false).await;
                        claimed = false;
                    }
                }
                if claimed && let Some(orient) = orientation {
                    emit(tx, last_sent, orient).await?;
                }
            }
        }
    }
}

fn parse_value(value: &Value<'_>) -> Option<DeviceOrientation> {
    value
        .downcast_ref::<&str>()
        .ok()
        .and_then(DeviceOrientation::parse)
}

async fn claim(bus: &Connection, on: bool) -> bool {
    let method = if on { "Claim" } else { "Release" };
    bus.call_method(Some(NAME), PATH, Some(INTERFACE), method, &(SENSOR,))
        .await
        .is_ok()
}

async fn emit(
    tx: &Sender<DeviceOrientation>,
    last_sent: &mut Option<DeviceOrientation>,
    orient: DeviceOrientation,
) -> Result<(), ()> {
    if *last_sent == Some(orient) {
        return Ok(());
    }
    *last_sent = Some(orient);
    tx.send(orient).await.map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_known_orientations_and_ignores_undefined() {
        assert_eq!(
            DeviceOrientation::parse("normal"),
            Some(DeviceOrientation::Normal)
        );
        assert_eq!(
            DeviceOrientation::parse("left-up"),
            Some(DeviceOrientation::LeftUp)
        );
        assert_eq!(
            DeviceOrientation::parse("bottom-up"),
            Some(DeviceOrientation::BottomUp)
        );
        assert_eq!(
            DeviceOrientation::parse("right-up"),
            Some(DeviceOrientation::RightUp)
        );
        assert_eq!(DeviceOrientation::parse("undefined"), None);
        assert_eq!(DeviceOrientation::parse(""), None);
    }

    #[test]
    fn maps_turns_angles_and_landscape_flags() {
        let cases = [
            (DeviceOrientation::Normal, 0, 0.0, false),
            (DeviceOrientation::LeftUp, 90, -90.0, true),
            (DeviceOrientation::BottomUp, 180, 180.0, false),
            (DeviceOrientation::RightUp, 270, 90.0, true),
        ];
        for (orient, turn, ui_deg, landscape) in cases {
            assert_eq!(orient.device_turn(), turn);
            assert_eq!(orient.ui_angle_deg(), ui_deg);
            assert_eq!(orient.is_landscape(), landscape);
        }
    }

    #[test]
    fn short_way_picks_shortest_rotation_path() {
        assert!((short_way(90.0) - 90.0).abs() < 1e-4);
        assert!((short_way(-90.0) - -90.0).abs() < 1e-4);
        assert!((short_way(270.0) - -90.0).abs() < 1e-4);
        assert!((short_way(-270.0) - 90.0).abs() < 1e-4);
        assert!((short_way(360.0)).abs() < 1e-4);
    }
}
