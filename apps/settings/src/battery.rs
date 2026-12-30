//! The battery through UPower (`org.freedesktop.UPower` on the system bus).
//! Its devices are read whole at start and again after every change it
//! signals. Only batteries that report how much energy they hold when full
//! count: a firmware battery that reports a level and nothing else (the Ace
//! 3's battery manager says 50% and charging, always) is left out.
//!
//! Whether a battery can hold its charge with the charger attached is read
//! from its `charge_behaviour` in sysfs with each reading: UPower does not
//! carry it. Denial holds it, as the user asks on the Battery page.
//!
//! The current and the charger are the kernel's too (`Readings`), read while
//! the Battery page is open. What a driver leaves out stays unsaid.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use async_channel::Sender;
use futures_lite::{FutureExt, StreamExt};
use zbus::fdo::DBusProxy;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};
use zbus::{Connection, MatchRule, MessageStream};

const NAME: &str = "org.freedesktop.UPower";
const PATH: &str = "/org/freedesktop/UPower";
const DEVICE: &str = "org.freedesktop.UPower.Device";
/// A burst of changes is read once, this long after the first.
const SETTLE: Duration = Duration::from_millis(150);
const RETRY: Duration = Duration::from_secs(2);
const SUPPLIES: &str = "/sys/class/power_supply";

/// UPower's device types and states.
const LINE_POWER: u32 = 1;
const BATTERY: u32 = 2;
const CHARGING: u32 = 1;
const FULL: u32 = 4;
const PENDING_CHARGE: u32 = 5;

/// What the battery is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Charge {
    Charging,
    Draining,
    Full,
    /// Plugged in, but the charger holds it where it is.
    Held,
}

/// The phone's batteries, as one.
#[derive(Clone, Debug)]
pub struct Battery {
    /// Percent.
    pub level: f64,
    pub charge: Charge,
    /// Until full while charging, until empty otherwise.
    pub until: Option<Duration>,
    /// Watts in or out.
    pub power: f64,
    /// What it holds when full, in percent of what it held new.
    pub health: Option<f64>,
    pub cycles: Option<u32>,
    /// °C.
    pub temperature: Option<f64>,
    /// Its name among the kernel's supplies; None for several batteries,
    /// which have no one voltage or current.
    pub supply: Option<String>,
}

/// What the kernel says of the battery and its charger right now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Readings {
    /// Volts across the battery.
    pub volts: Option<f64>,
    /// Amperes; negative when they leave the battery, though not every driver
    /// says so.
    pub amps: Option<f64>,
    /// Watts in or out. UPower's are the current times the voltage the
    /// battery was designed for, where the driver gives no power.
    pub watts: Option<f64>,
    pub charger: Option<Charger>,
}

/// What a USB charger and the device agreed on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Charger {
    pub kind: Option<&'static str>,
    pub volts: Option<f64>,
    /// The most the device may draw.
    pub amps: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct ChargeLimit {
    pub path: OwnedObjectPath,
    pub name: String,
    pub enabled: bool,
    pub start: Option<u32>,
    pub end: Option<u32>,
    pub firmware_optimized: bool,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    /// None on mains power only.
    pub battery: Option<Battery>,
    /// Whether a charger is connected.
    pub plugged: bool,
    pub charge_limits: Vec<ChargeLimit>,
    /// Whether a battery's driver can hold its charge with the charger
    /// attached: the device then runs from the charger and the battery is
    /// left as it is.
    pub can_hold: bool,
}

/// One UPower device's properties.
struct Device {
    path: OwnedObjectPath,
    properties: HashMap<String, OwnedValue>,
}

impl Device {
    fn get<T: TryFrom<OwnedValue>>(&self, name: &str) -> Option<T> {
        self.properties
            .get(name)
            .and_then(|value| value.try_clone().ok()?.try_into().ok())
    }

    fn number(&self, name: &str) -> f64 {
        self.get(name).unwrap_or(0.0)
    }
}

impl Device {
    fn charge_limit(&self) -> Option<ChargeLimit> {
        if self.get::<u32>("Type") != Some(BATTERY)
            || self.get("PowerSupply") != Some(true)
            || self.get("IsPresent") == Some(false)
            || self.get("ChargeThresholdSupported") != Some(true)
        {
            return None;
        }
        let settings = self
            .get::<u32>("ChargeThresholdSettingsSupported")
            .unwrap_or(0);
        let threshold = |bit, key| {
            (settings & bit != 0)
                .then(|| self.get::<u32>(key))
                .flatten()
                .filter(|&percentage| percentage <= 100)
        };
        let name = self
            .get::<String>("Model")
            .filter(|name| !name.trim().is_empty())
            .or_else(|| self.get("NativePath"))
            .unwrap_or_default();
        Some(ChargeLimit {
            path: self.path.clone(),
            name,
            enabled: self.get("ChargeThresholdEnabled").unwrap_or(false),
            start: threshold(1_u32, "ChargeStartThreshold"),
            end: threshold(2_u32, "ChargeEndThreshold"),
            firmware_optimized: settings & 4 != 0,
        })
    }
}

/// The batteries in `devices` as one, if there are any.
fn battery(devices: &[Device]) -> Option<Battery> {
    let batteries: Vec<&Device> = devices
        .iter()
        .filter(|device| {
            device.get::<u32>("Type") == Some(BATTERY)
                && device.get("PowerSupply").unwrap_or(false)
                && device.get("IsPresent").unwrap_or(false)
                && device.number("EnergyFull") > 0.0
        })
        .collect();
    if batteries.is_empty() {
        return None;
    }
    let sum = |name: &str| {
        batteries
            .iter()
            .map(|device| device.number(name))
            .sum::<f64>()
    };
    let (energy, full, design, power) = (
        sum("Energy"),
        sum("EnergyFull"),
        sum("EnergyFullDesign"),
        sum("EnergyRate"),
    );
    let states: Vec<u32> = batteries
        .iter()
        .map(|device| device.get("State").unwrap_or(0))
        .collect();
    let charge = if states.contains(&CHARGING) {
        Charge::Charging
    } else if states.iter().all(|&state| state == FULL) {
        Charge::Full
    } else if states.contains(&PENDING_CHARGE) {
        Charge::Held
    } else {
        Charge::Draining
    };
    let hours = match charge {
        Charge::Charging => (full - energy) / power,
        // Full and off the charger, it drains like any other.
        Charge::Draining | Charge::Full => energy / power,
        Charge::Held => f64::NAN,
    };
    Some(Battery {
        // Each battery's own level, weighed by its size: the gauge's figure
        // when there is one battery.
        level: batteries
            .iter()
            .map(|device| device.number("Percentage") * device.number("EnergyFull"))
            .sum::<f64>()
            / full,
        charge,
        until: (hours.is_finite() && hours > 0.0).then(|| Duration::from_secs_f64(hours * 3600.0)),
        power,
        health: (design > 0.0).then(|| (full / design * 100.0).min(100.0)),
        cycles: batteries
            .iter()
            .filter_map(|device| device.get::<i32>("ChargeCycles"))
            .filter(|&cycles| cycles >= 0)
            .max()
            .map(|cycles| cycles as u32),
        temperature: batteries
            .iter()
            .map(|device| device.number("Temperature"))
            .filter(|&celsius| celsius != 0.0)
            .reduce(f64::max),
        supply: match batteries[..] {
            [battery] => battery.get("NativePath"),
            _ => None,
        },
    })
}

async fn read(bus: &Connection) -> zbus::Result<State> {
    let reply = bus
        .call_method(Some(NAME), PATH, Some(NAME), "EnumerateDevices", &())
        .await?;
    let paths: Vec<OwnedObjectPath> = reply.body().deserialize()?;
    let mut devices = Vec::new();
    for path in paths {
        let reply = bus
            .call_method(
                Some(NAME),
                &path,
                Some("org.freedesktop.DBus.Properties"),
                "GetAll",
                &(DEVICE,),
            )
            .await?;
        devices.push(Device {
            path,
            properties: reply.body().deserialize()?,
        });
    }
    let plugged = devices.iter().any(|device| {
        device.get::<u32>("Type") == Some(LINE_POWER)
            && device.get("PowerSupply").unwrap_or(false)
            && device.get("Online").unwrap_or(false)
    });
    Ok(State {
        battery: battery(&devices),
        plugged,
        charge_limits: devices.iter().filter_map(Device::charge_limit).collect(),
        can_hold: can_hold(),
    })
}

/// Reads the battery named `supply`, and the charger. It blocks: some
/// drivers ask the battery's firmware.
pub fn readings(supply: Option<&str>) -> Readings {
    let supplies = Path::new(SUPPLIES);
    Readings {
        charger: charger(supplies),
        ..supply
            .map(|name| cell(&supplies.join(name)))
            .unwrap_or_default()
    }
}

/// What the kernel says of a supply's `property`.
fn said(supply: &Path, property: &str) -> Option<String> {
    let text = std::fs::read_to_string(supply.join(property)).ok()?;
    Some(text.trim().to_owned())
}

/// A supply's `property` that is counted in millionths.
fn millionths(supply: &Path, property: &str) -> Option<f64> {
    Some(said(supply, property)?.parse::<f64>().ok()? / 1e6)
}

fn cell(battery: &Path) -> Readings {
    let positive = |property| millionths(battery, property).filter(|&value| value > 0.0);
    // Some gauges of a battery with cells in series measure one of them. No
    // battery is so far under the voltages it was designed for, so that is
    // not the battery's.
    let volts = positive("voltage_now").filter(|volts| {
        positive("voltage_min_design").is_none_or(|least| volts / least > 0.7)
            && positive("voltage_max_design").is_none_or(|most| volts / most > 0.6)
    });
    let amps = millionths(battery, "current_now");
    Readings {
        volts,
        amps,
        watts: millionths(battery, "power_now")
            .filter(|&watts| watts != 0.0)
            .or_else(|| Some(volts? * amps?))
            .map(f64::abs),
        charger: None,
    }
}

/// The charger on USB. A port and the chip behind it can both be a supply:
/// the one that settled on USB PD knows what was agreed.
fn charger(supplies: &Path) -> Option<Charger> {
    let mut folders: Vec<_> = std::fs::read_dir(supplies)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    folders.sort();
    folders
        .iter()
        .filter(|folder| {
            said(folder, "type").as_deref() == Some("USB")
                && said(folder, "online").is_some_and(|online| online != "0")
        })
        .map(|folder| {
            let positive = |property| millionths(folder, property).filter(|&value| value > 0.0);
            Charger {
                kind: said(folder, "usb_type").and_then(|types| usb_kind(&types)),
                volts: positive("voltage_now"),
                amps: positive("current_max"),
            }
        })
        .filter(|charger| *charger != Charger::default())
        .min_by_key(|charger| match charger.kind {
            Some(USB_PD) => 0,
            Some(_) => 1,
            None => 2,
        })
}

const USB_PD: &str = "USB PD";

/// What is attached, from a `usb_type` such as `SDP DCP [PD] PD_PPS`.
fn usb_kind(types: &str) -> Option<&'static str> {
    let chosen = types
        .split_whitespace()
        .find_map(|each| each.strip_prefix('[')?.strip_suffix(']'))?;
    match chosen {
        "C" => Some("USB-C"),
        "DCP" => Some("USB charger"),
        "SDP" | "CDP" => Some("USB port"),
        "BrickID" => Some("Apple charger"),
        kind if kind.starts_with("PD") => Some(USB_PD),
        _ => None,
    }
}

/// Whether any battery can hold its charge.
fn can_hold() -> bool {
    let Ok(entries) = std::fs::read_dir(SUPPLIES) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let folder = entry.path();
        std::fs::read_to_string(folder.join("type")).is_ok_and(|kind| kind.trim() == "Battery")
            && std::fs::read_to_string(folder.join("charge_behaviour"))
                .is_ok_and(|behaviour| holding(&behaviour).is_some())
    })
}

/// From a `charge_behaviour` such as `auto [inhibit-charge]`: whether the
/// charge is held, or None when holding it is not offered.
fn holding(behaviour: &str) -> Option<bool> {
    let mut offered = false;
    let mut chosen = None;
    for each in behaviour.split_whitespace() {
        let name = each.trim_matches(['[', ']']);
        if name == "inhibit-charge" {
            offered = true;
        }
        if each.starts_with('[') {
            chosen = Some(name);
        }
    }
    offered.then_some(chosen == Some("inhibit-charge"))
}

pub async fn set_charge_limit(path: &OwnedObjectPath, enabled: bool) -> zbus::Result<()> {
    let bus = Connection::system().await?;
    bus.call_method(
        Some(NAME),
        path,
        Some(DEVICE),
        "EnableChargeThreshold",
        &(enabled,),
    )
    .await
    .map(drop)
}

/// Follows UPower for as long as `updates` is heard: what it reports, or
/// None while it does not run.
pub async fn follow(updates: Sender<Option<State>>) {
    loop {
        if let Err(error) = follow_upower(&updates).await {
            if updates.is_closed() {
                return;
            }
            eprintln!("settings: following UPower: {error}");
            let _ = updates.send(None).await;
            async_io::Timer::after(RETRY).await;
        }
    }
}

/// Follows UPower until it stops. It starts when first asked, so it is
/// missing only when it is not installed: then this waits for it to appear.
async fn follow_upower(updates: &Sender<Option<State>>) -> zbus::Result<()> {
    let send = |update| async move {
        updates
            .send(update)
            .await
            .map_err(|_| zbus::Error::Failure("the window is gone".into()))
    };
    let bus = Connection::system().await?;
    let dbus = DBusProxy::new(&bus).await?;
    let mut owners = dbus
        .receive_name_owner_changed_with_args(&[(0, NAME)])
        .await?;
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(NAME)?
        .build();
    let mut signals = MessageStream::for_match_rule(rule, &bus, Some(64)).await?;
    let first = match read(&bus).await {
        Err(zbus::Error::MethodError(name, _, _))
            if name.as_str() == "org.freedesktop.DBus.Error.ServiceUnknown" =>
        {
            send(None).await?;
            owners.next().await;
            return Ok(());
        }
        first => first?,
    };
    send(Some(first)).await?;
    loop {
        // The next change, or UPower stopping.
        let changed = async { signals.next().await.is_some() }
            .or(async { owners.next().await.map(|_| false).unwrap_or(false) })
            .await;
        if !changed {
            return Ok(());
        }
        async_io::Timer::after(SETTLE).await;
        while futures_lite::future::poll_once(signals.next())
            .await
            .is_some()
        {}
        send(Some(read(&bus).await?)).await?;
    }
}

/// Reads UPower and the kernel on a phone and prints them: `cargo test --
/// --ignored --nocapture reads_upower`.
#[cfg(test)]
#[test]
#[ignore]
fn reads_upower() {
    let state = futures_lite::future::block_on(async {
        read(&Connection::system().await.unwrap()).await.unwrap()
    });
    println!("{state:#?}");
    let supply = state.battery.and_then(|battery| battery.supply);
    println!("{:#?}", readings(supply.as_deref()));
}

/// A folder of supplies as the kernel shows them.
#[cfg(test)]
fn supplies(name: &str, supplies: &[(&str, &[(&str, &str)])]) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!(
        "denial-settings-battery-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    for (supply, properties) in supplies {
        std::fs::create_dir_all(root.join(supply)).unwrap();
        for (property, value) in *properties {
            std::fs::write(root.join(supply).join(property), format!("{value}\n")).unwrap();
        }
    }
    root
}

/// denialwm/denial-apps#7: a phone nearly charged, on a 20 W charger. Its
/// battery was designed for no less than 3.3 V, which UPower counts with.
#[cfg(test)]
#[test]
fn the_battery_and_its_charger_as_the_kernel_has_them() {
    let root = supplies(
        "pd",
        &[
            (
                "battery",
                &[
                    ("type", "Battery"),
                    ("voltage_now", "4150000"),
                    ("voltage_min_design", "3300000"),
                    ("current_now", "1340000"),
                ],
            ),
            // The charging chip knows less than the port.
            (
                "charger",
                &[
                    ("type", "USB"),
                    ("online", "1"),
                    ("usb_type", "Unknown SDP [DCP] CDP"),
                    ("voltage_now", "8900000"),
                ],
            ),
            (
                "tcpm-source-psy-0",
                &[
                    ("type", "USB"),
                    ("online", "1"),
                    ("usb_type", "C PD [PD_PPS]"),
                    ("voltage_now", "9000000"),
                    ("current_max", "2220000"),
                ],
            ),
            (
                "tcpm-source-psy-1",
                &[
                    ("type", "USB"),
                    ("online", "0"),
                    ("usb_type", "[C] PD PD_PPS"),
                    ("voltage_now", "0"),
                ],
            ),
        ],
    );
    let cell = cell(&root.join("battery"));
    assert_eq!((cell.volts, cell.amps), (Some(4.15), Some(1.34)));
    assert!((cell.watts.unwrap() - 5.561).abs() < 1e-9);
    assert_eq!(
        charger(&root),
        Some(Charger {
            kind: Some("USB PD"),
            volts: Some(9.0),
            amps: Some(2.22),
        })
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(test)]
#[test]
fn what_a_driver_leaves_out_stays_unsaid() {
    let root = supplies(
        "less",
        &[
            ("silent", &[("type", "Battery")]),
            // Two cells in series, one of them measured.
            (
                "one-cell",
                &[
                    ("voltage_now", "4100000"),
                    ("voltage_max_design", "8900000"),
                    ("current_now", "-3000000"),
                ],
            ),
            // The driver's own power is right whatever the voltage is of.
            (
                "powered",
                &[
                    ("voltage_now", "12000000"),
                    ("voltage_min_design", "15400000"),
                    ("current_now", "-500000"),
                    ("power_now", "-6100000"),
                ],
            ),
            (
                "port",
                &[
                    ("type", "USB"),
                    ("online", "1"),
                    ("usb_type", "[Unknown] SDP"),
                ],
            ),
            ("mains", &[("type", "Mains"), ("online", "1")]),
        ],
    );
    assert_eq!(cell(&root.join("silent")), Readings::default());
    let one = cell(&root.join("one-cell"));
    assert_eq!((one.volts, one.amps, one.watts), (None, Some(-3.0), None));
    let powered = cell(&root.join("powered"));
    assert_eq!((powered.volts, powered.watts), (Some(12.0), Some(6.1)));
    assert_eq!(charger(&root), None);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(test)]
#[test]
fn charge_limits_only_use_supported_levels_on_present_system_batteries() {
    let mut device = Device {
        path: OwnedObjectPath::try_from("/org/freedesktop/UPower/devices/battery_BAT0").unwrap(),
        properties: [
            ("Type".to_owned(), OwnedValue::from(BATTERY)),
            ("PowerSupply".to_owned(), OwnedValue::from(true)),
            (
                "ChargeThresholdSupported".to_owned(),
                OwnedValue::from(true),
            ),
            ("ChargeThresholdEnabled".to_owned(), OwnedValue::from(true)),
            (
                "ChargeThresholdSettingsSupported".to_owned(),
                OwnedValue::from(6_u32),
            ),
            ("ChargeStartThreshold".to_owned(), OwnedValue::from(50_u32)),
            ("ChargeEndThreshold".to_owned(), OwnedValue::from(80_u32)),
        ]
        .into(),
    };
    let limit = device.charge_limit().unwrap();
    assert!(limit.enabled);
    assert_eq!(limit.start, None);
    assert_eq!(limit.end, Some(80));
    assert!(limit.firmware_optimized);
    device
        .properties
        .insert("ChargeEndThreshold".into(), OwnedValue::from(u32::MAX));
    assert_eq!(device.charge_limit().unwrap().end, None);
    device
        .properties
        .insert("IsPresent".into(), OwnedValue::from(false));
    assert!(device.charge_limit().is_none());
}

#[cfg(test)]
#[test]
fn a_hold_is_read_from_the_charge_behaviour() {
    assert_eq!(holding("[auto] inhibit-charge"), Some(false));
    assert_eq!(holding("auto [inhibit-charge]"), Some(true));
    assert_eq!(
        holding("auto inhibit-charge [force-discharge]"),
        Some(false)
    );
    assert_eq!(holding("[auto] force-discharge"), None);
    assert_eq!(holding(""), None);
}
