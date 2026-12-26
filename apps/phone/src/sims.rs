//! dmail's `org.dmail.Sims1`: the SIMs in the phone, and which one calls and
//! messages go out on. See Phonewave's services/modem/dmail/DESIGN.md. A
//! dmail without it, or one SIM, reads as no choice to make.

use std::collections::HashMap;

use denial_look::words::fill;
use futures_lite::{Stream, StreamExt};
use zbus::proxy;
use zbus::zvariant::OwnedValue;

type Rows = Vec<HashMap<String, OwnedValue>>;

#[proxy(
    interface = "org.dmail.Sims1",
    default_service = "org.dmail",
    default_path = "/org/dmail"
)]
pub trait Sims1 {
    /// By slot. Of each, Phone reads Slot (y) and State (s): as Modem1's, or
    /// `disabled` for a SIM that is not used.
    #[zbus(property)]
    fn sims(&self) -> zbus::Result<Rows>;

    /// The slot calls go out on.
    #[zbus(property)]
    fn call_slot(&self) -> zbus::Result<u8>;

    /// The slot new conversations go out on.
    #[zbus(property)]
    fn message_slot(&self) -> zbus::Result<u8>;

    /// Saved.
    fn set_message_slot(&self, slot: u8) -> zbus::Result<()>;
}

/// A SIM in use.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Card {
    slot: u8,
    /// As `org.dmail.Modem1` names it.
    state: String,
}

/// The SIMs to choose from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sims {
    /// The SIMs in use, by slot.
    used: Vec<Card>,
    /// The slots calls and new conversations go out on.
    pub call: u8,
    pub message: u8,
}

impl Sims {
    fn new(rows: &Rows, call: u8, message: u8) -> Self {
        let card = |row: &HashMap<String, OwnedValue>| {
            Some(Card {
                slot: u8::try_from(row.get("Slot")?).ok()?,
                state: <&str>::try_from(row.get("State")?).ok()?.to_owned(),
            })
        };
        let used = |card: &Card| !matches!(card.state.as_str(), "disabled" | "no-sim");
        Self {
            used: rows.iter().filter_map(card).filter(used).collect(),
            call,
            message,
        }
    }

    /// Whether there is a SIM to choose: two are in use.
    pub fn choice(&self) -> bool {
        self.used.len() > 1
    }

    /// The state of the SIM in `slot`, if it is in use.
    pub fn state(&self, slot: u8) -> Option<&str> {
        let card = self.used.iter().find(|card| card.slot == slot)?;
        Some(&card.state)
    }

    /// The other SIM than the one in `slot`.
    pub fn other(&self, slot: u8) -> u8 {
        let other = self.used.iter().find(|card| card.slot != slot);
        other.map_or(slot, |card| card.slot)
    }

    /// The name of the SIM in `slot`, where naming it says something: there
    /// are two, and it is known.
    pub fn name(&self, slot: u8) -> Option<String> {
        (self.choice() && slot > 0).then(|| fill("SIM {slot}", &[("slot", &slot.to_string())]))
    }

    /// The SIMs now; none without dmail or its `Sims1`.
    async fn read(sims: &Sims1Proxy<'_>) -> Self {
        // Read afresh: a dmail that came back has its own.
        let read = async {
            let sims = sims.inner();
            zbus::Result::Ok(Self::new(
                &sims.get_property::<Rows>("Sims").await?,
                sims.get_property::<u8>("CallSlot").await?,
                sims.get_property::<u8>("MessageSlot").await?,
            ))
        };
        read.await.unwrap_or_default()
    }

    /// The SIMs, now and after each change, across dmail's restarts.
    pub async fn follow() -> zbus::Result<impl Stream<Item = Self>> {
        let bus = zbus::Connection::system().await?;
        let sims = Sims1Proxy::new(&bus).await?;
        let owners = sims.inner().receive_owner_changed().await?.map(|_| ());
        let cards = sims.receive_sims_changed().await.map(|_| ());
        let calls = sims.receive_call_slot_changed().await.map(|_| ());
        let messages = sims.receive_message_slot_changed().await.map(|_| ());
        let changes = owners.or(cards).or(calls).or(messages);
        Ok(futures_lite::stream::once(())
            .chain(changes)
            .then(move |()| {
                let sims = sims.clone();
                async move { Self::read(&sims).await }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::Value;

    fn row(slot: u8, state: &'static str) -> HashMap<String, OwnedValue> {
        let owned = |value: Value<'static>| OwnedValue::try_from(value).unwrap();
        HashMap::from([
            ("Slot".to_owned(), owned(slot.into())),
            ("State".to_owned(), owned(state.into())),
        ])
    }

    #[test]
    fn two_sims_in_use_are_a_choice() {
        let sims = Sims::new(&vec![row(1, "registered"), row(2, "locked")], 1, 2);
        assert!(sims.choice());
        assert_eq!((sims.other(1), sims.other(2)), (2, 1));
        assert_eq!(sims.state(2), Some("locked"));
        assert_eq!(sims.name(2).as_deref(), Some("SIM 2"));
        // A message from before dmail kept the SIM.
        assert_eq!(sims.name(0), None);
    }

    #[test]
    fn one_sim_in_use_is_none() {
        for rows in [
            vec![],
            vec![row(1, "registered")],
            vec![row(1, "registered"), row(2, "disabled")],
            vec![row(1, "no-sim"), row(2, "registered")],
        ] {
            let sims = Sims::new(&rows, 1, 1);
            assert!(!sims.choice(), "{rows:?}");
            assert_eq!(sims.name(1), None);
        }
    }
}
