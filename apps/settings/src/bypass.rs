//! The charging bypass service (`org.chargebypass` on the system bus), which
//! holds the battery's charge while a charger powers the phone. It is read
//! whole at start and again after every change it signals. It runs only on
//! a phone whose kernel can hold the charge: where it is missing, the
//! Battery page keeps UPower's charge limit.

use std::collections::HashMap;
use std::time::Duration;

use async_channel::Sender;
use futures_lite::{FutureExt, StreamExt};
use zbus::fdo::DBusProxy;
use zbus::zvariant::OwnedValue;
use zbus::{Connection, MatchRule, MessageStream};

const NAME: &str = "org.chargebypass";
const PATH: &str = "/org/chargebypass";
const INTERFACE: &str = "org.chargebypass.Bypass1";
/// A burst of changes is read once, this long after the first.
const SETTLE: Duration = Duration::from_millis(100);
const RETRY: Duration = Duration::from_secs(2);

/// A chosen app on the bus: name, units, programs and window app ids.
type App = (String, Vec<String>, Vec<String>, Vec<String>);

/// The manual switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Manual {
    /// The open apps and the charge limit decide.
    Automatic,
    /// Held from the floor until reset, an unplug or the master switch.
    On,
    /// Never held, until the same.
    Off,
}

/// What the bypass is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Off,
    /// Waiting for the battery to reach this level, for the floor.
    WaitingFloor(u8),
    /// Waiting for the battery to reach this level, for the charge limit.
    WaitingLimit(u8),
    On,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    /// Nothing holds while this is off, and nothing else can be changed.
    pub master: bool,
    pub floor: u8,
    pub limit_enabled: bool,
    pub limit: u8,
    pub margin: u8,
    pub manual: Manual,
    pub phase: Phase,
    pub plugged: bool,
    pub level: u8,
    /// The names of the chosen apps that are open.
    pub open: Vec<String>,
    /// The chosen apps.
    pub apps: Vec<Chosen>,
    /// The level below which the kernel never holds.
    pub backstop: u8,
}

/// A chosen app: its name and the window app ids of its rule, which are
/// its desktop entry's id and class, and so find its icon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chosen {
    pub name: String,
    pub windows: Vec<String>,
}

impl State {
    /// The state from the service's properties, or `None` when one is
    /// missing or of another kind.
    pub fn from_properties(properties: &HashMap<String, OwnedValue>) -> Option<Self> {
        fn get<T: TryFrom<OwnedValue>>(
            properties: &HashMap<String, OwnedValue>,
            name: &str,
        ) -> Option<T> {
            properties.get(name)?.try_clone().ok()?.try_into().ok()
        }
        let waiting: u8 = get(properties, "WaitingLevel")?;
        let phase = match get::<String>(properties, "State")?.as_str() {
            "off" => Phase::Off,
            "waiting-floor" => Phase::WaitingFloor(waiting),
            "waiting-charge-limit" => Phase::WaitingLimit(waiting),
            "on" => Phase::On,
            _ => return None,
        };
        let manual = match get::<String>(properties, "Manual")?.as_str() {
            "automatic" => Manual::Automatic,
            "on" => Manual::On,
            "off" => Manual::Off,
            _ => return None,
        };
        let apps: Vec<App> = get(properties, "Apps")?;
        Some(Self {
            master: get(properties, "Master")?,
            floor: get(properties, "Floor")?,
            limit_enabled: get(properties, "ChargeLimitEnabled")?,
            limit: get(properties, "ChargeLimit")?,
            margin: get(properties, "Margin")?,
            manual,
            phase,
            plugged: get(properties, "Plugged")?,
            level: get(properties, "Level")?,
            open: get(properties, "OpenApps")?,
            apps: apps
                .into_iter()
                .map(|app| Chosen {
                    name: app.0,
                    windows: app.3,
                })
                .collect(),
            backstop: get(properties, "Backstop")?,
        })
    }

    /// The lowest level that the floor and the charge limit can be set to:
    /// a margin above the kernel's own floor.
    pub fn lowest(&self) -> u8 {
        self.backstop.saturating_add(self.margin).min(100)
    }
}

/// Where the kernel lists its power supplies.
const POWER_SUPPLY: &str = "/sys/class/power_supply";

/// Whether this phone's kernel can hold the battery's charge: a power
/// supply that has `charge_hold_floor`, the level below which it never
/// holds. The service runs on exactly such phones, so UPower's charge
/// limit is not offered on them, whether or not the service runs.
pub fn capable() -> bool {
    capable_in(std::path::Path::new(POWER_SUPPLY))
}

fn capable_in(root: &std::path::Path) -> bool {
    std::fs::read_dir(root).is_ok_and(|supplies| {
        supplies.flatten().any(|supply| {
            std::fs::read_to_string(supply.path().join("charge_hold_floor"))
                .ok()
                .and_then(|floor| floor.trim().parse::<u8>().ok())
                .is_some_and(|floor| (1..=100).contains(&floor))
        })
    })
}

async fn read(bus: &Connection) -> zbus::Result<State> {
    let reply = bus
        .call_method(
            Some(NAME),
            PATH,
            Some("org.freedesktop.DBus.Properties"),
            "GetAll",
            &(INTERFACE,),
        )
        .await?;
    let properties: HashMap<String, OwnedValue> = reply.body().deserialize()?;
    State::from_properties(&properties)
        .ok_or_else(|| zbus::Error::Failure("the bypass service sent odd properties".into()))
}

/// Whether the error says that the service is not on the bus.
fn missing(error: &zbus::Error) -> bool {
    matches!(
        error,
        zbus::Error::MethodError(name, _, _)
            if matches!(
                name.as_str(),
                "org.freedesktop.DBus.Error.ServiceUnknown"
                    | "org.freedesktop.DBus.Error.NameHasNoOwner"
            )
    )
}

/// Follows the service for as long as `updates` is heard: what it reports,
/// or None while it does not run.
pub async fn follow(updates: Sender<Option<State>>) {
    loop {
        if let Err(error) = follow_service(&updates).await {
            if updates.is_closed() {
                return;
            }
            eprintln!("settings: following the charging bypass: {error}");
            let _ = updates.send(None).await;
            async_io::Timer::after(RETRY).await;
        }
    }
}

/// Follows the service until it stops. Where the kernel cannot hold the
/// charge it never runs, and this waits for it to appear.
async fn follow_service(updates: &Sender<Option<State>>) -> zbus::Result<()> {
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
        Err(error) if missing(&error) => {
            send(None).await?;
            owners.next().await;
            return Ok(());
        }
        first => first?,
    };
    send(Some(first)).await?;
    loop {
        // The next change, or the service stopping.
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

async fn call<B>(method: &str, body: &B) -> zbus::Result<zbus::Message>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let bus = Connection::system().await?;
    bus.call_method(Some(NAME), PATH, Some(INTERFACE), method, body)
        .await
}

pub async fn set_master(on: bool) -> zbus::Result<()> {
    call("SetMaster", &(on,)).await.map(drop)
}

pub async fn set_floor(level: u8) -> zbus::Result<()> {
    call("SetFloor", &(level,)).await.map(drop)
}

pub async fn set_limit_enabled(on: bool) -> zbus::Result<()> {
    call("SetChargeLimitEnabled", &(on,)).await.map(drop)
}

pub async fn set_limit(level: u8) -> zbus::Result<()> {
    call("SetChargeLimit", &(level,)).await.map(drop)
}

pub async fn set_margin(points: u8) -> zbus::Result<()> {
    call("SetMargin", &(points,)).await.map(drop)
}

/// The manual switch: held from the floor for `true`, never held for
/// `false`.
pub async fn set_manual(on: bool) -> zbus::Result<()> {
    call("SetManual", &(on,)).await.map(drop)
}

/// Back to automatic mode.
pub async fn reset() -> zbus::Result<()> {
    call("Reset", &()).await.map(drop)
}

/// The apps that can be chosen: the id of their launcher and their name.
pub async fn launchers() -> zbus::Result<Vec<(String, String)>> {
    call("ListLaunchers", &()).await?.body().deserialize()
}

/// Chooses an app by the id of its launcher.
pub async fn add_launcher(id: &str) -> zbus::Result<()> {
    call("AddDesktopApp", &(id,)).await.map(drop)
}

pub async fn remove_app(name: &str) -> zbus::Result<()> {
    call("RemoveApp", &(name,)).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn properties() -> HashMap<String, OwnedValue> {
        let mut properties: HashMap<String, OwnedValue> = HashMap::new();
        let mut put = |name: &str, value: OwnedValue| {
            properties.insert(name.to_owned(), value);
        };
        put("Master", OwnedValue::from(true));
        put("Floor", OwnedValue::from(25_u8));
        put("ChargeLimitEnabled", OwnedValue::from(false));
        put("ChargeLimit", OwnedValue::from(80_u8));
        put("Margin", OwnedValue::from(5_u8));
        put(
            "Manual",
            OwnedValue::try_from(zbus::zvariant::Value::from("automatic")).unwrap(),
        );
        put(
            "State",
            OwnedValue::try_from(zbus::zvariant::Value::from("waiting-floor")).unwrap(),
        );
        put("WaitingLevel", OwnedValue::from(25_u8));
        put("Plugged", OwnedValue::from(true));
        put("Level", OwnedValue::from(60_u8));
        put(
            "OpenApps",
            OwnedValue::try_from(zbus::zvariant::Value::from(vec!["Steam".to_owned()])).unwrap(),
        );
        put(
            "Apps",
            OwnedValue::try_from(zbus::zvariant::Value::from(vec![(
                "Steam".to_owned(),
                vec!["steam.service".to_owned()],
                Vec::<String>::new(),
                Vec::<String>::new(),
            )]))
            .unwrap(),
        );
        put("Backstop", OwnedValue::from(15_u8));
        properties
    }

    #[test]
    fn the_properties_make_a_state() {
        let state = State::from_properties(&properties()).unwrap();
        assert!(state.master && state.plugged);
        assert_eq!((state.floor, state.limit, state.margin), (25, 80, 5));
        assert_eq!(state.phase, Phase::WaitingFloor(25));
        assert_eq!(state.manual, Manual::Automatic);
        assert_eq!(state.open, ["Steam"]);
        assert_eq!(state.apps.len(), 1);
        assert_eq!(state.apps[0].name, "Steam");
        assert_eq!(state.lowest(), 20);
    }

    #[test]
    fn each_state_of_the_service_is_known() {
        let phase = |name: &str, waiting: u8| {
            let mut properties = properties();
            properties.insert(
                "State".into(),
                OwnedValue::try_from(zbus::zvariant::Value::from(name)).unwrap(),
            );
            properties.insert("WaitingLevel".into(), OwnedValue::from(waiting));
            State::from_properties(&properties).map(|state| state.phase)
        };
        assert_eq!(phase("off", 0), Some(Phase::Off));
        assert_eq!(
            phase("waiting-charge-limit", 80),
            Some(Phase::WaitingLimit(80))
        );
        assert_eq!(phase("on", 0), Some(Phase::On));
        assert_eq!(phase("something new", 0), None);
    }

    #[test]
    fn a_kernel_that_holds_the_charge_says_so_in_a_supply() {
        let root = std::env::temp_dir().join(format!("settings-bypass-{}", std::process::id()));
        let supply = |name: &str, floor: Option<&str>| {
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            if let Some(floor) = floor {
                std::fs::write(dir.join("charge_hold_floor"), floor).unwrap();
            }
        };
        assert!(!capable_in(&root));
        supply("battery", None);
        supply("usb", None);
        assert!(!capable_in(&root));
        supply("odd", Some("not a level\n"));
        supply("zero", Some("0\n"));
        assert!(!capable_in(&root));
        supply("qcom-battmgr-bat", Some("15\n"));
        assert!(capable_in(&root));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_missing_property_is_no_state() {
        let mut properties = properties();
        properties.remove("Margin");
        assert!(State::from_properties(&properties).is_none());
    }

    #[test]
    fn the_lowest_level_follows_the_margin_and_stays_in_range() {
        let mut state = State::from_properties(&properties()).unwrap();
        state.margin = 20;
        assert_eq!(state.lowest(), 35);
        state.backstop = 95;
        assert_eq!(state.lowest(), 100);
    }
}
