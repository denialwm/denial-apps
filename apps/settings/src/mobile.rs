//! The mobile network through dmail, Phonewave's modem service (`org.dmail`
//! on the system bus, phonewave/services/modem/dmail/DESIGN.md). Its modem
//! and data are read whole at start and again after every change it
//! signals; what the user does goes to it through a `Link`.

use std::collections::HashMap;
use std::time::Duration;

use async_channel::Sender;
use futures_lite::{FutureExt, StreamExt};
use zbus::fdo::DBusProxy;
use zbus::zvariant::OwnedValue;
use zbus::{Connection, MatchRule, MessageStream};

const NAME: &str = "org.dmail";
const PATH: &str = "/org/dmail";
const MODEM: &str = "org.dmail.Modem1";
const DATA: &str = "org.dmail.Data1";
/// Every SIM in the phone; a dmail before two SIMs has none of it.
const SIMS: &str = "org.dmail.Sims1";
/// A burst of changes is read once, this long after the first.
const SETTLE: Duration = Duration::from_millis(150);
const RETRY: Duration = Duration::from_secs(2);

/// Where the modem is, as dmail names it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Modem {
    #[default]
    Off,
    Starting,
    NoSim,
    /// The SIM waits for its PIN.
    Locked,
    Searching,
    Registered,
    Failed,
    /// Of a SIM only: it is in the phone and not used.
    Disabled,
}

impl Modem {
    fn parse(state: &str) -> Self {
        match state {
            "starting" => Modem::Starting,
            "no-sim" => Modem::NoSim,
            "locked" => Modem::Locked,
            "searching" => Modem::Searching,
            "registered" => Modem::Registered,
            "failed" => Modem::Failed,
            "disabled" => Modem::Disabled,
            _ => Modem::Off,
        }
    }
}

/// Where mobile data is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Data {
    #[default]
    Off,
    Connecting,
    Connected,
    /// The network turned the session down; dmail tries again once packet
    /// service comes back.
    Failed,
}

impl Data {
    fn parse(state: &str) -> Self {
        match state {
            "connecting" => Data::Connecting,
            "connected" => Data::Connected,
            "failed" => Data::Failed,
            _ => Data::Off,
        }
    }
}

/// A SIM in the phone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sim {
    /// 1 or 2.
    pub slot: u8,
    pub modem: Modem,
    /// As `State`'s.
    pub technology: String,
    pub signal: u8,
    pub operator: String,
    pub roaming: bool,
    pub pin_retries: u32,
    pub number: String,
}

impl Sim {
    fn read(props: &Props) -> Self {
        Self {
            slot: get(props, "Slot").unwrap_or(1),
            modem: Modem::parse(&get::<String>(props, "State").unwrap_or_default()),
            technology: get(props, "Technology").unwrap_or_default(),
            signal: get(props, "Signal").unwrap_or(0),
            operator: get(props, "Operator").unwrap_or_default(),
            roaming: get(props, "Roaming").unwrap_or(false),
            pin_retries: get(props, "PinRetries").unwrap_or(0),
            number: get(props, "Number").unwrap_or_default(),
        }
    }

    pub fn used(&self) -> bool {
        self.modem != Modem::Disabled
    }
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub modem: Modem,
    /// none, 2g, 3g, 4g or 5g.
    pub technology: String,
    /// Percent.
    pub signal: u8,
    pub operator: String,
    pub roaming: bool,
    pub pin_retries: u32,
    /// 1 or 2: the main SIM, which data goes over and everything here is
    /// about.
    pub sim_slot: u8,
    /// Every SIM in the phone, by slot; none from a dmail that does not say.
    pub sims: Vec<Sim>,
    /// The slots calls and new conversations go out on.
    pub call_slot: u8,
    pub message_slot: u8,
    /// The SIM's own number as it holds it; empty when it holds none.
    pub number: String,
    /// Registered with packet service: data can start.
    pub attached: bool,
    /// The last registration the network refused, in dmail's words, and
    /// when (Unix time, 0 for none).
    pub last_reject: (String, i64),
    /// VoLTE: off, registering or registered; empty from a dmail without it.
    pub ims: String,
    /// Preferred network mode: "5g", "4g", or "4g-only"; empty while the modem
    /// starts and on one without the choice.
    pub preferred_mode: String,
    /// Whether mobile data is on, and where its session is.
    pub data_enabled: bool,
    pub data: Data,
    pub interface: String,
    pub apn: String,
    /// "10.0.0.2/30", while connected.
    pub address: String,
    pub dns: Vec<String>,
    pub mtu: u32,
    /// When the session came up, Unix time; 0 unless connected.
    pub since: i64,
    /// When dmail tries again, Unix time; 0 for no waiting try.
    pub retry_at: i64,
    /// Sessions the network ended since dmail started.
    pub drops: u32,
    /// Why the last session ended or did not start, and when.
    pub last_failure: (String, i64),
}

impl State {
    /// The SIM in `slot`, where dmail lists them.
    pub fn sim(&self, slot: u8) -> Option<&Sim> {
        self.sims.iter().find(|sim| sim.slot == slot)
    }

    /// The PIN tries the SIM in `slot` has left.
    pub fn tries(&self, slot: u8) -> u32 {
        self.sim(slot)
            .map_or(self.pin_retries, |sim| sim.pin_retries)
    }
}

/// The network type as people say it: "4G", or none.
pub fn technology(technology: &str) -> Option<String> {
    (technology != "none" && !technology.is_empty()).then(|| technology.to_uppercase())
}

/// Why dmail said no.
pub enum Refusal {
    WrongPin,
    /// Anything else, as dmail put it.
    Other(String),
}

impl From<zbus::Error> for Refusal {
    fn from(error: zbus::Error) -> Self {
        match error {
            zbus::Error::MethodError(name, said, _) => {
                if name.as_str() == "org.dmail.Error.WrongPin" {
                    Refusal::WrongPin
                } else {
                    Refusal::Other(said.unwrap_or_else(|| name.to_string()))
                }
            }
            error => Refusal::Other(error.to_string()),
        }
    }
}

/// The way to dmail.
#[derive(Clone)]
pub struct Link {
    bus: Connection,
}

impl Link {
    async fn call<B>(&self, interface: &str, method: &str, body: &B) -> Result<(), Refusal>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.bus
            .call_method(Some(NAME), PATH, Some(interface), method, body)
            .await?;
        Ok(())
    }

    pub async fn set_data(&self, on: bool) -> Result<(), Refusal> {
        self.call(DATA, "SetEnabled", &(on,)).await
    }

    /// One attempt for the main SIM, or for the one in `other`; dmail counts
    /// the tries left.
    pub async fn unlock(&self, other: Option<u8>, pin: String) -> Result<(), Refusal> {
        match other {
            Some(slot) => self.call(SIMS, "UnlockPin", &(slot, pin)).await,
            None => self.call(MODEM, "UnlockPin", &(pin,)).await,
        }
    }

    /// Makes the SIM in `slot` the main one, at once.
    pub async fn set_sim_slot(&self, slot: u8) -> Result<(), Refusal> {
        self.call(MODEM, "SetSimSlot", &(slot,)).await
    }

    /// Sets the preferred cellular mode: `"5g"`, `"4g"`, or `"4g-only"`.
    pub async fn set_preferred_mode(&self, mode: &str) -> Result<(), Refusal> {
        self.call(MODEM, "SetPreferredMode", &(mode,)).await
    }

    /// Whether the SIM in `slot` is used.
    pub async fn set_sim_used(&self, slot: u8, used: bool) -> Result<(), Refusal> {
        self.call(SIMS, "SetEnabled", &(slot, used)).await
    }

    pub async fn set_call_slot(&self, slot: u8) -> Result<(), Refusal> {
        self.call(SIMS, "SetCallSlot", &(slot,)).await
    }

    pub async fn set_message_slot(&self, slot: u8) -> Result<(), Refusal> {
        self.call(SIMS, "SetMessageSlot", &(slot,)).await
    }

    /// A new data session at once, also after the network refused one.
    pub async fn reconnect(&self) -> Result<(), Refusal> {
        self.call(DATA, "Reconnect", &()).await
    }

    /// Radio off and on: the phone registers anew. Answers once the radio
    /// is back on.
    pub async fn restart_radio(&self) -> Result<(), Refusal> {
        self.call(MODEM, "RestartRadio", &()).await
    }

    /// dmail sets the modem up again from the start.
    pub async fn restart(&self) -> Result<(), Refusal> {
        self.call(MODEM, "Restart", &()).await
    }

    async fn read(&self) -> zbus::Result<State> {
        let all = |interface: &'static str| async move {
            let reply = self
                .bus
                .call_method(
                    Some(NAME),
                    PATH,
                    Some("org.freedesktop.DBus.Properties"),
                    "GetAll",
                    &(interface,),
                )
                .await?;
            reply.body().deserialize::<Props>()
        };
        let (modem, data) = (all(MODEM).await?, all(DATA).await?);
        let sims = all(SIMS).await.unwrap_or_default();
        let listed: Vec<Props> = get(&sims, "Sims").unwrap_or_default();
        Ok(State {
            modem: Modem::parse(&get::<String>(&modem, "State").unwrap_or_default()),
            technology: get(&modem, "Technology").unwrap_or_default(),
            signal: get(&modem, "Signal").unwrap_or(0),
            operator: get(&modem, "Operator").unwrap_or_default(),
            roaming: get(&modem, "Roaming").unwrap_or(false),
            pin_retries: get(&modem, "PinRetries").unwrap_or(0),
            sim_slot: get(&modem, "SimSlot").unwrap_or(1),
            sims: listed.iter().map(Sim::read).collect(),
            call_slot: get(&sims, "CallSlot").unwrap_or(0),
            message_slot: get(&sims, "MessageSlot").unwrap_or(0),
            number: get(&modem, "Number").unwrap_or_default(),
            attached: get(&modem, "Attached").unwrap_or(false),
            last_reject: get(&modem, "LastReject").unwrap_or_default(),
            ims: get(&modem, "Ims").unwrap_or_default(),
            preferred_mode: get(&modem, "PreferredMode").unwrap_or_default(),
            data_enabled: get(&data, "Enabled").unwrap_or(false),
            data: Data::parse(&get::<String>(&data, "State").unwrap_or_default()),
            interface: get(&data, "Interface").unwrap_or_default(),
            apn: get(&data, "Apn").unwrap_or_default(),
            address: get(&data, "Address").unwrap_or_default(),
            dns: get(&data, "Dns").unwrap_or_default(),
            mtu: get(&data, "Mtu").unwrap_or(0),
            since: get(&data, "Since").unwrap_or(0),
            retry_at: get(&data, "RetryAt").unwrap_or(0),
            drops: get(&data, "Drops").unwrap_or(0),
            last_failure: get(&data, "LastFailure").unwrap_or_default(),
        })
    }
}

type Props = HashMap<String, OwnedValue>;

fn get<T: TryFrom<OwnedValue>>(props: &Props, name: &str) -> Option<T> {
    props
        .get(name)
        .and_then(|value| value.try_clone().ok()?.try_into().ok())
}

/// Bytes received and sent on `interface` since it came up.
pub fn traffic(interface: &str) -> Option<(u64, u64)> {
    if interface.is_empty() || interface.contains('/') {
        return None;
    }
    let read = |what: &str| {
        let path = format!("/sys/class/net/{interface}/statistics/{what}");
        std::fs::read_to_string(path).ok()?.trim().parse().ok()
    };
    Some((read("rx_bytes")?, read("tx_bytes")?))
}

/// Follows dmail for as long as `updates` is heard: what it reports, or
/// None while it does not run.
pub async fn follow(updates: Sender<Option<(Link, State)>>) {
    loop {
        if let Err(error) = follow_dmail(&updates).await {
            if updates.is_closed() {
                return;
            }
            eprintln!("settings: following dmail: {error}");
            let _ = updates.send(None).await;
            async_io::Timer::after(RETRY).await;
        }
    }
}

/// Follows dmail until it starts or stops.
async fn follow_dmail(updates: &Sender<Option<(Link, State)>>) -> zbus::Result<()> {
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
    if !dbus.name_has_owner(NAME.try_into()?).await? {
        send(None).await?;
        owners.next().await;
        return Ok(());
    }
    // Changes of the modem, the SIMs and data only: dmail's location moves
    // every second while it runs.
    let mut signals = changes(&bus, MODEM)
        .await?
        .or(changes(&bus, SIMS).await?)
        .or(changes(&bus, DATA).await?);
    let link = Link { bus };
    loop {
        send(Some((link.clone(), link.read().await?))).await?;
        // The next change, or dmail starting or stopping.
        let changed = async { signals.next().await.is_some() }
            .or(async { owners.next().await.map(|_| false).unwrap_or(false) })
            .await;
        if !changed {
            return Ok(());
        }
        async_io::Timer::after(SETTLE).await;
        while let Some(Some(_)) = futures_lite::future::poll_once(signals.next()).await {}
    }
}

/// Property changes of one of dmail's interfaces.
async fn changes(bus: &Connection, interface: &str) -> zbus::Result<MessageStream> {
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(NAME)?
        .path(PATH)?
        .interface("org.freedesktop.DBus.Properties")?
        .member("PropertiesChanged")?
        .arg(0, interface)?
        .build();
    MessageStream::for_match_rule(rule, bus, Some(64)).await
}

/// Reads dmail on a phone and prints it: `cargo test -- --ignored
/// --nocapture reads_dmail`.
#[cfg(test)]
#[test]
#[ignore]
fn reads_dmail() {
    let (updates, receiver) = async_channel::unbounded();
    futures_lite::future::block_on(
        async {
            follow_dmail(&updates).await.unwrap();
        }
        .or(async {
            async_io::Timer::after(Duration::from_secs(2)).await;
        }),
    );
    while let Ok(update) = receiver.try_recv() {
        println!("{:#?}", update.map(|(_, state)| state));
    }
}
