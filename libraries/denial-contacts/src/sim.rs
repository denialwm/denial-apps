//! The contacts on the phone's SIM, through dmail's `org.dmail.Contacts1`
//! (Phonewave's services/modem/dmail/DESIGN.md, SIM contacts): a name with
//! one number each, kept on the SIM only.

use futures_lite::{Stream, StreamExt};
use zbus::proxy;

use crate::{Contact, Contacts, Kind, Phone, same_number};

#[proxy(
    interface = "org.dmail.Contacts1",
    default_service = "org.dmail",
    default_path = "/org/dmail"
)]
trait Contacts1 {
    /// Id, name and number of each, and how many the SIM has room for.
    fn list(&self) -> zbus::Result<(Vec<(u32, String, String)>, u32)>;

    fn add(&self, name: &str, number: &str) -> zbus::Result<u32>;

    fn update(&self, id: u32, name: &str, number: &str) -> zbus::Result<()>;

    fn delete(&self, id: u32) -> zbus::Result<()>;

    /// A contact changed, or another SIM, or none, is open.
    #[zbus(signal)]
    fn changed(&self) -> zbus::Result<()>;
}

/// Why the SIM did not take a contact.
#[derive(Debug)]
pub enum Error {
    /// The name or the number is longer than the SIM holds.
    TooLong,
    /// The SIM has no room for another contact.
    Full,
    NotANumber,
    Other(zbus::Error),
}

impl From<zbus::Error> for Error {
    fn from(error: zbus::Error) -> Self {
        if let zbus::Error::MethodError(name, ..) = &error {
            match name.as_str() {
                "org.dmail.Error.TooLong" => return Error::TooLong,
                "org.dmail.Error.Full" => return Error::Full,
                "org.dmail.Error.InvalidArgs" => return Error::NotANumber,
                _ => {}
            }
        }
        Error::Other(error)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::TooLong => f.write_str("too long for the SIM"),
            Error::Full => f.write_str("the SIM is full"),
            Error::NotANumber => f.write_str("not a phone number"),
            Error::Other(error) => write!(f, "{error}"),
        }
    }
}

/// The SIM's phone book, wherever dmail and a SIM are.
#[derive(Clone)]
pub struct Sim(Contacts1Proxy<'static>);

impl Sim {
    pub async fn connect() -> zbus::Result<Self> {
        Self::on(&zbus::Connection::system().await?).await
    }

    /// On a system bus connection there already is.
    pub async fn on(bus: &zbus::Connection) -> zbus::Result<Self> {
        Ok(Self(Contacts1Proxy::new(bus).await?))
    }

    /// The contacts on the open SIM; None without one that holds any, or
    /// without dmail. Waits for dmail to read a SIM that just opened.
    pub async fn read(&self) -> Option<Vec<Contact>> {
        let (rows, capacity) = self.0.list().await.ok()?;
        let contacts = rows
            .into_iter()
            .map(|(id, name, number)| on_sim(id, &name, &number));
        (capacity > 0).then(|| contacts.collect())
    }

    /// Each time `read` may answer something else: a change, another SIM,
    /// dmail coming or going.
    pub async fn changes(&self) -> zbus::Result<impl Stream<Item = ()> + Unpin + use<>> {
        let owners = self.0.inner().receive_owner_changed().await?.map(|_| ());
        let changed = self.0.receive_changed().await?.map(|_| ());
        Ok(owners.or(changed))
    }

    /// Writes a contact over the one with `id`, or adds it.
    pub async fn save(&self, id: Option<u32>, name: &str, number: &str) -> Result<Contact, Error> {
        let id = match id {
            Some(id) => {
                self.0.update(id, name, number).await?;
                id
            }
            None => self.0.add(name, number).await?,
        };
        Ok(on_sim(id, name, number))
    }

    pub async fn delete(&self, id: u32) -> Result<(), Error> {
        Ok(self.0.delete(id).await?)
    }
}

/// The start of a SIM contact's UID.
const UID: &str = "sim:";

/// Whether `uid` is one of a contact on a SIM, there now or not.
pub fn is_sim_uid(uid: &str) -> bool {
    uid.starts_with(UID)
}

/// A contact on the SIM. Its UID says who it is, not which record it is in:
/// another SIM has someone else there.
fn on_sim(id: u32, name: &str, number: &str) -> Contact {
    // As the SIM keeps it, without the marks people write in it.
    let number: String = number
        .chars()
        .filter(|c| c.is_ascii_digit() || "+*#,".contains(*c))
        .collect();
    let shown = if name.is_empty() { &number } else { name }.to_owned();
    let phone = Phone {
        number: number.clone(),
        kind: Kind::Other,
    };
    Contact {
        uid: Some(format!("{UID}{number}:{name}")),
        name: shown,
        phones: (!number.is_empty()).then_some(phone).into_iter().collect(),
        emails: Vec::new(),
        organization: None,
        birthday: None,
        note: None,
        private: false,
        photo: None,
        source: None,
        sim: Some(id),
    }
}

/// Copies contacts of the SIM into `folder`, leaving out those it has: the
/// same name with the same number. Returns how many were added.
pub fn copy_to(folder: &std::path::Path, contacts: &[Contact]) -> std::io::Result<usize> {
    let there = Contacts::load(folder);
    let has = |contact: &Contact| {
        there.all().iter().any(|other| {
            other.name == contact.name
                && contact.phones.iter().all(|phone| {
                    let same = |p: &Phone| same_number(&p.number, &phone.number);
                    other.phones.iter().any(same)
                })
        })
    };
    let mut copied = 0;
    for contact in contacts.iter().filter(|contact| !has(contact)) {
        let card = Contact {
            uid: None,
            sim: None,
            ..contact.clone()
        };
        Contacts::save(folder, &card)?;
        copied += 1;
    }
    Ok(copied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_contact_is_the_same_in_another_record() {
        let ada = on_sim(1, "Ada", "+447700900123");
        assert_eq!(ada.uid, on_sim(7, "Ada", "+44 7700 900123").uid);
        assert_ne!(ada.uid, on_sim(1, "Bea", "+447700900123").uid);
        assert!(ada.is_saved() && !ada.is_card());
        assert!(is_sim_uid(ada.uid.as_deref().unwrap()));
        assert_eq!(on_sim(2, "", "121").name, "121");
    }

    #[test]
    fn the_phones_own_contact_names_a_number_first() {
        let card = Contact {
            uid: Some("card".into()),
            sim: None,
            ..on_sim(0, "Zoe from work", "+447700900123")
        };
        let mut contacts = Contacts::default();
        contacts.extend([card, on_sim(1, "Ada", "07700900123")]);
        let found = contacts.find("+447700900123").unwrap();
        assert_eq!(contacts.all()[found].name, "Zoe from work");
    }

    #[test]
    fn copies_each_contact_once() {
        let folder = std::env::temp_dir().join(format!("denial-sim-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let sim = [on_sim(1, "Ada", "+447700900123"), on_sim(2, "Bea", "121")];
        assert_eq!(copy_to(&folder, &sim).unwrap(), 2);
        assert_eq!(copy_to(&folder, &sim).unwrap(), 0);
        let copied = Contacts::load(&folder);
        assert!(copied.all().iter().all(|c| c.is_card() && c.sim.is_none()));
        assert_eq!(copied.all()[0].phones[0].number, "+447700900123");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
