//! Horizon and flat-lay spirit level driven by Phonewave's `steinerd`
//! (`org.steinerd`, `/org/steinerd`, `org.steinerd.Sensors1`).
//!
//! Axis convention from `phonewave/services/sensors/steinerd/README.md`:
//! - `x`: toward the right edge of the screen
//! - `y`: toward the top edge of the screen
//! - `z`: out of the screen (toward the viewer)
//! - At rest, proper acceleration reads about `+9.81 m/s^2` along whichever
//!   axis points upward (e.g. `(0, +9.81, 0)` upright, `(0, 0, +9.81)` flat
//!   face-up, `(0, 0, -9.81)` flat face-down for overhead shooting).
//!
//! `"accel"` is claimed on `steinerd` only while active, and immediately
//! released (and the D-Bus connection dropped) when deactivated or dropped.
//! On desktops without `steinerd`, this silently reports `available: false`.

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
const SENSOR: &str = "accel";

/// How often `follow` checks the `AtomicBool` active flag while idle or active.
const ACTIVE_POLL: Duration = Duration::from_millis(200);
/// Backoff after a system bus failure.
const RETRY: Duration = Duration::from_secs(3);
/// Exponential low-pass filter smoothing factor (at 30 Hz from steinerd).
const SMOOTH_ALPHA: f64 = 0.28;
/// Degrees within a 90-degree cardinal (or flat) considered level.
const LEVEL_TOLERANCE_DEG: f32 = 1.2;
/// `|z| / norm` threshold above which the phone is treated as flat-lay.
const FLAT_Z_THRESHOLD: f32 = 0.85;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LevelReading {
    /// Clockwise rotation of the phone from upright, looking at the screen,
    /// in degrees (`-180..=180`; 0 upright, +90 left-edge up, -90 right-edge up,
    /// +/-180 upside down).
    pub roll_deg: f32,
    /// Forward/backward tilt from vertical in degrees (`0` vertical, `+90`
    /// screen facing sky, `-90` screen facing ground for overhead shots).
    pub pitch_deg: f32,
    /// Signed offset in degrees from the nearest 90-degree cardinal
    /// (`-45.0..=45.0`).
    pub offset_from_cardinal: f32,
    /// True when within 1.2 degrees of the nearest cardinal (or within 1.2
    /// degrees of completely flat when `is_flat` is true).
    pub is_level: bool,
    /// True when `|z| / norm > 0.85` (phone held nearly flat, face-up or
    /// overhead face-down).
    pub is_flat: bool,
    /// Horizontal bubble offset along screen `+x` (right edge), clamped to
    /// `-1.0..=1.0` (~30 degrees reaches the edge).
    pub flat_dx: f32,
    /// Horizontal bubble offset along screen `+y` (top edge), clamped to
    /// `-1.0..=1.0` (~30 degrees reaches the edge).
    pub flat_dy: f32,
    /// True when `steinerd` is running and reporting accelerometer samples.
    pub available: bool,
}

/// Computes a `LevelReading` from raw `steinerd` accelerometer coordinates
/// `(x, y, z)` in m/s^2 (x right, y top, z out of screen; +9.81 along up).
pub fn from_accel(x: f64, y: f64, z: f64) -> LevelReading {
    let norm = (x * x + y * y + z * z).sqrt();
    if !norm.is_finite() || norm < 0.5 {
        return LevelReading::default();
    }

    let nx = (x / norm) as f32;
    let ny = (y / norm) as f32;
    let nz = (z / norm) as f32;

    // When rotated clockwise by `theta` looking at the screen, the phone's
    // +y points `theta` clockwise from up (ay = +g*cos(theta)) and +x points
    // `theta` below horizontal (ax = -g*sin(theta)), so theta = atan2(-ax, ay).
    let roll_deg = (-nx).atan2(ny).to_degrees();
    let xy = (nx * nx + ny * ny).sqrt();
    let pitch_deg = nz.atan2(xy).to_degrees();

    let nearest = (roll_deg / 90.0).round() * 90.0;
    let mut offset_from_cardinal = roll_deg - nearest;
    if offset_from_cardinal > 45.0 {
        offset_from_cardinal -= 90.0;
    } else if offset_from_cardinal < -45.0 {
        offset_from_cardinal += 90.0;
    }

    let is_flat = nz.abs() > FLAT_Z_THRESHOLD;
    // Half a g (~30 degrees) reaches the edge of the flat-lay bubble ring.
    let flat_dx = (nx * 2.0).clamp(-1.0, 1.0);
    let flat_dy = (ny * 2.0).clamp(-1.0, 1.0);

    let is_level = if is_flat {
        xy.atan2(nz.abs()).to_degrees() <= LEVEL_TOLERANCE_DEG
    } else {
        offset_from_cardinal.abs() <= LEVEL_TOLERANCE_DEG
    };

    LevelReading {
        roll_deg,
        pitch_deg,
        offset_from_cardinal,
        is_level,
        is_flat,
        flat_dx,
        flat_dy,
        available: true,
    }
}

/// Exponential low-pass filter on `(ax, ay, az)` to remove sensor jitter.
#[derive(Clone, Copy, Debug, Default)]
struct AccelFilter {
    state: Option<[f64; 3]>,
}

impl AccelFilter {
    fn reset(&mut self) {
        self.state = None;
    }

    fn push(&mut self, sample: [f64; 3]) -> [f64; 3] {
        let next = match self.state {
            None => sample,
            Some(prev) => [
                prev[0] + SMOOTH_ALPHA * (sample[0] - prev[0]),
                prev[1] + SMOOTH_ALPHA * (sample[1] - prev[1]),
                prev[2] + SMOOTH_ALPHA * (sample[2] - prev[2]),
            ],
        };
        self.state = Some(next);
        next
    }
}

/// Follows `steinerd`'s accelerometer whenever `active` is true, sending
/// smoothed `LevelReading`s on `tx`.
///
/// While `active` is false, no D-Bus connection is held and `"accel"` is not
/// claimed. Dropping the returned future drops the D-Bus connection, which
/// also causes `steinerd` to release the claim immediately.
pub async fn follow(active: Arc<AtomicBool>, tx: Sender<LevelReading>) {
    let mut notified_unavailable = false;
    loop {
        if tx.is_closed() {
            return;
        }
        if !active.load(Ordering::Relaxed) {
            notified_unavailable = false;
            async_io::Timer::after(ACTIVE_POLL).await;
            continue;
        }
        match run_active_atomic(&active, &tx, &mut notified_unavailable).await {
            Ok(()) => {}
            Err(()) if tx.is_closed() => return,
            Err(()) => {
                if !notified_unavailable {
                    let _ = send_latest(&tx, LevelReading::default());
                    notified_unavailable = true;
                }
                async_io::Timer::after(RETRY).await;
            }
        }
    }
}

enum Wake {
    Changed(Option<[f64; 3]>, Option<bool>),
    StreamEnded,
    Owner,
    Poll,
}

async fn run_active_atomic(
    active: &AtomicBool,
    tx: &Sender<LevelReading>,
    notified_unavailable: &mut bool,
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
        if !*notified_unavailable {
            send_latest(tx, LevelReading::default())?;
            *notified_unavailable = true;
        }
        // Wait for steinerd to appear or for `active` to turn false.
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
    let all = props.get_all(iface).await.map_err(|_| ())?;

    let mut has_accel = false;
    let mut initial_accel = None;
    for (name, value) in &all {
        match name.as_str() {
            "HasAccel" => has_accel = value.downcast_ref::<bool>().unwrap_or(false),
            "Acceleration" => initial_accel = parse_vector(value),
            _ => {}
        }
    }

    if !has_accel && !*notified_unavailable {
        send_latest(tx, LevelReading::default())?;
        *notified_unavailable = true;
    }

    let mut claimed = false;
    if has_accel && active.load(Ordering::Relaxed) && claim(&bus, true).await {
        claimed = true;
        *notified_unavailable = false;
    }

    let mut filter = AccelFilter::default();
    if claimed
        && let Some(sample) = initial_accel
        && is_nonzero(sample)
    {
        let smooth = filter.push(sample);
        send_latest(tx, from_accel(smooth[0], smooth[1], smooth[2]))?;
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
                    let mut accel = None;
                    let mut avail = None;
                    if let Ok(args) = signal.args() {
                        for (name, value) in args.changed_properties() {
                            match *name {
                                "Acceleration" => accel = parse_vector(value),
                                "HasAccel" => avail = value.downcast_ref::<bool>().ok(),
                                _ => {}
                            }
                        }
                    }
                    Wake::Changed(accel, avail)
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
            Wake::Changed(accel, avail) => {
                if let Some(now_has) = avail {
                    has_accel = now_has;
                    if has_accel && !claimed && active.load(Ordering::Relaxed) {
                        claimed = claim(&bus, true).await;
                        filter.reset();
                        *notified_unavailable = false;
                    } else if !has_accel {
                        if claimed {
                            let _ = claim(&bus, false).await;
                            claimed = false;
                        }
                        filter.reset();
                        if !*notified_unavailable {
                            send_latest(tx, LevelReading::default())?;
                            *notified_unavailable = true;
                        }
                    }
                }
                if claimed && let Some(sample) = accel && is_nonzero(sample) {
                    let smooth = filter.push(sample);
                    send_latest(tx, from_accel(smooth[0], smooth[1], smooth[2]))?;
                }
            }
            Wake::StreamEnded | Wake::Owner => {
                if claimed {
                    let _ = claim(&bus, false).await;
                }
                return Ok(());
            }
            Wake::Poll => {}
        }
    }
}

async fn claim(bus: &Connection, on: bool) -> bool {
    let method = if on { "Claim" } else { "Release" };
    bus.call_method(Some(NAME), PATH, Some(INTERFACE), method, &(SENSOR,))
        .await
        .is_ok()
}

fn parse_vector(value: &Value<'_>) -> Option<[f64; 3]> {
    let (x, y, z) = value
        .try_clone()
        .ok()
        .and_then(|v| <(f64, f64, f64)>::try_from(v).ok())?;
    Some([x, y, z])
}

fn is_nonzero(sample: [f64; 3]) -> bool {
    (sample[0] * sample[0] + sample[1] * sample[1] + sample[2] * sample[2]) > 0.25
}

/// Sends the newest reading without stalling if the receiver uses a small
/// bounded channel. Returns `Err(())` only if the receiver is closed.
fn send_latest(tx: &Sender<LevelReading>, reading: LevelReading) -> Result<(), ()> {
    match tx.try_send(reading) {
        Ok(()) | Err(async_channel::TrySendError::Full(_)) => Ok(()),
        Err(async_channel::TrySendError::Closed(_)) => Err(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: f64 = 9.81;

    #[test]
    fn upright_is_zero_and_level() {
        let r = from_accel(0.0, G, 0.0);
        assert!(r.available);
        assert!(r.roll_deg.abs() < 0.01);
        assert!(r.pitch_deg.abs() < 0.01);
        assert!(r.offset_from_cardinal.abs() < 0.01);
        assert!(r.is_level);
        assert!(!r.is_flat);
    }

    #[test]
    fn tilted_ten_degrees_clockwise_and_counterclockwise() {
        let rad = 10.0f64.to_radians();
        // 10 deg clockwise: top edge tilts right, so ax = -g*sin(10), ay = +g*cos(10).
        let cw = from_accel(-G * rad.sin(), G * rad.cos(), 0.0);
        assert!(cw.available);
        assert!((cw.roll_deg - 10.0).abs() < 0.05, "roll={}", cw.roll_deg);
        assert!(
            (cw.offset_from_cardinal - 10.0).abs() < 0.05,
            "offset={}",
            cw.offset_from_cardinal
        );
        assert!(!cw.is_level);
        assert!(!cw.is_flat);

        // 10 deg counter-clockwise: ax = +g*sin(10), ay = +g*cos(10).
        let ccw = from_accel(G * rad.sin(), G * rad.cos(), 0.0);
        assert!((ccw.roll_deg + 10.0).abs() < 0.05, "roll={}", ccw.roll_deg);
        assert!((ccw.offset_from_cardinal + 10.0).abs() < 0.05);
        assert!(!ccw.is_level);

        // 1.0 deg tilt is within 1.2 deg tolerance -> level.
        let tiny = 1.0f64.to_radians();
        let near = from_accel(-G * tiny.sin(), G * tiny.cos(), 0.0);
        assert!(near.is_level);
    }

    #[test]
    fn landscape_ninety_degrees_both_ways() {
        // 90 deg CW (left edge pointing up): (-g, 0, 0).
        let left_up = from_accel(-G, 0.0, 0.0);
        assert!((left_up.roll_deg - 90.0).abs() < 0.05);
        assert!(left_up.offset_from_cardinal.abs() < 0.05);
        assert!(left_up.is_level);
        assert!(!left_up.is_flat);

        // 90 deg CCW (right edge pointing up): (+g, 0, 0).
        let right_up = from_accel(G, 0.0, 0.0);
        assert!((right_up.roll_deg + 90.0).abs() < 0.05);
        assert!(right_up.offset_from_cardinal.abs() < 0.05);
        assert!(right_up.is_level);

        // 88 deg CW (2 deg short of landscape): offset = -2.0 deg.
        let rad = 88.0f64.to_radians();
        let almost = from_accel(-G * rad.sin(), G * rad.cos(), 0.0);
        assert!(
            (almost.offset_from_cardinal + 2.0).abs() < 0.05,
            "offset={}",
            almost.offset_from_cardinal
        );
        assert!(!almost.is_level);
    }

    #[test]
    fn upside_down_is_level_at_180() {
        let r = from_accel(0.0, -G, 0.0);
        assert!(r.available);
        assert!((r.roll_deg.abs() - 180.0).abs() < 0.05);
        assert!(r.offset_from_cardinal.abs() < 0.05);
        assert!(r.is_level);
        assert!(!r.is_flat);
    }

    #[test]
    fn flat_on_table_face_up_and_overhead_face_down() {
        // Face-up on table.
        let up = from_accel(0.0, 0.0, G);
        assert!(up.available);
        assert!(up.is_flat);
        assert!(up.is_level);
        assert!((up.pitch_deg - 90.0).abs() < 0.05);
        assert!(up.flat_dx.abs() < 0.01);
        assert!(up.flat_dy.abs() < 0.01);

        // Overhead flat-lay (screen pointing down).
        let down = from_accel(0.0, 0.0, -G);
        assert!(down.is_flat);
        assert!(down.is_level);
        assert!((down.pitch_deg + 90.0).abs() < 0.05);

        // Flat-ish but tilted 10 degrees toward +x: still flat mode, NOT level!
        let tilt = 10.0f64.to_radians();
        let tilted_flat = from_accel(G * tilt.sin(), 0.0, G * tilt.cos());
        assert!(tilted_flat.is_flat);
        assert!(!tilted_flat.is_level);
        assert!(tilted_flat.flat_dx > 0.25 && tilted_flat.flat_dx < 0.5);
        assert!(tilted_flat.flat_dy.abs() < 0.01);
    }

    #[test]
    fn zero_accel_is_unavailable() {
        let r = from_accel(0.0, 0.0, 0.0);
        assert!(!r.available);
    }

    #[test]
    fn low_pass_filter_smooths_step() {
        let mut f = AccelFilter::default();
        assert_eq!(f.push([0.0, G, 0.0]), [0.0, G, 0.0]);
        let next = f.push([-G, 0.0, 0.0]);
        assert!((next[0] + G * SMOOTH_ALPHA).abs() < 1e-6);
        assert!((next[1] - G * (1.0 - SMOOTH_ALPHA)).abs() < 1e-6);
    }
}
