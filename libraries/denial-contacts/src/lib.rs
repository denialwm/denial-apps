//! The phone's contacts: a folder of vCard files, `~/.local/share/contacts`.
//! Messages names its peers with them; Calls reads and writes them, and
//! vdirsyncer can sync the folder with a CardDAV server. `sim` has the ones on
//! the SIM.
//!
//! Numbers match as dmail files conversations, so a contact names the
//! conversation its number lands in.

pub mod sim;
pub mod vcard;
mod watch;

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub use vcard::{format as format_vcard, parse as parse_vcards};
pub use watch::Watch;

/// Numbers name the same phone when this many last digits match, as on
/// Android and in dmail: the network sends +39 333…, the SIM's own number can
/// lack the plus, and people type 333….
const MATCH_DIGITS: usize = 9;
/// Numbers shorter than this must match whole.
const MIN_DIGITS: usize = 7;

/// Monotonic fallback counter for unique temp names and fallback UIDs.
static UNIQUE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Where a contact's vCard lives on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// The `.vcf` file this contact was read from.
    pub path: PathBuf,
    /// Zero-based index of this card block within `path`.
    pub index: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contact {
    /// The card's UID: the same contact in two collections has the same one.
    pub uid: Option<String>,
    /// FN, or the parts of N when a card has no FN. Never empty.
    pub name: String,
    pub phones: Vec<Phone>,
    pub emails: Vec<Email>,
    pub organization: Option<String>,
    /// Date from BDAY, normalized to `YYYY-MM-DD` or `--MM-DD` when ISO.
    pub birthday: Option<String>,
    pub note: Option<String>,
    /// Marked private or confidential (`CLASS`): Droidloom keeps the card
    /// from Android apps.
    pub private: bool,
    /// The picture's file as stored: a JPEG or PNG, usually. Read from the
    /// card, or from the file its URI names.
    pub photo: Option<Vec<u8>>,
    /// Where this card lives on disk; `None` for contacts on the SIM and
    /// in-memory ones (samples).
    pub source: Option<Source>,
    /// dmail's id of a contact on the SIM.
    pub sim: Option<u32>,
}

impl Contact {
    /// Whether this contact is kept somewhere, on disk or on the SIM (not a
    /// sample).
    pub fn is_saved(&self) -> bool {
        self.is_card() || self.sim.is_some()
    }

    /// Whether this contact comes from a vCard file on disk.
    pub fn is_card(&self) -> bool {
        self.source.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Phone {
    /// As written in the card.
    pub number: String,
    pub kind: Kind,
}

/// What a number is for, from the card's TYPE.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Mobile,
    Home,
    Work,
    Main,
    Fax,
    Pager,
    Other,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::Mobile,
        Kind::Home,
        Kind::Work,
        Kind::Main,
        Kind::Fax,
        Kind::Pager,
        Kind::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Mobile => "Mobile",
            Kind::Home => "Home",
            Kind::Work => "Work",
            Kind::Main => "Main",
            Kind::Fax => "Fax",
            Kind::Pager => "Pager",
            Kind::Other => "Other",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Email {
    pub address: String,
    pub kind: EmailKind,
}

/// What an email address is for, from the card's TYPE.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmailKind {
    Home,
    Work,
    Other,
}

impl EmailKind {
    pub const ALL: [EmailKind; 3] = [EmailKind::Home, EmailKind::Work, EmailKind::Other];

    pub fn label(self) -> &'static str {
        match self {
            EmailKind::Home => "Home",
            EmailKind::Work => "Work",
            EmailKind::Other => "Other",
        }
    }
}

/// Every contact in the folder, by name, with their numbers indexed.
#[derive(Default)]
pub struct Contacts {
    list: Vec<Contact>,
    /// Indices into `list`, by `key` of each of their numbers.
    numbers: HashMap<String, Vec<usize>>,
}

impl Contacts {
    /// `$XDG_DATA_HOME/contacts`, else `~/.local/share/contacts`.
    pub fn folder() -> Option<PathBuf> {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
            })
            .map(|dir| dir.join("contacts"))
    }

    /// Reads every `.vcf` file in `folder` and in its subfolders, one level
    /// down: vdirsyncer keeps a collection per subfolder. A contact in two
    /// collections, by UID, is taken once. A missing folder holds no one; a
    /// file that cannot be read is skipped.
    pub fn load(folder: &Path) -> Self {
        let mut list = Vec::new();
        let mut uids = HashSet::new();
        for path in cards(folder) {
            match std::fs::read(&path) {
                Ok(bytes) => list.extend(
                    vcard::parse_with_source(&String::from_utf8_lossy(&bytes), Some(&path))
                        .into_iter()
                        .filter(|contact| {
                            contact
                                .uid
                                .as_ref()
                                .is_none_or(|uid| uids.insert(uid.clone()))
                        }),
                ),
                Err(error) => eprintln!("denial-contacts: {}: {error}", path.display()),
            }
        }
        Self::new(list)
    }

    /// Creates or updates `contact` as a `.vcf` file in `folder`, returning
    /// the saved contact with its UID and on-disk `Source`.
    ///
    /// When `contact.source` points to an existing `.vcf` file, that card is
    /// updated in place while preserving its vCard version, any other cards
    /// in the same file, and unmanaged properties (such as `ADR`, `URL`, `X-*`).
    pub fn save(folder: &Path, contact: &Contact) -> io::Result<Contact> {
        Self::save_from(folder, contact, &[])
    }

    /// As `save`, for a contact made from `card`, a raw card block: a new file
    /// keeps the block's unmanaged properties too.
    pub fn save_from(folder: &Path, contact: &Contact, card: &[String]) -> io::Result<Contact> {
        let name = contact.name.trim();
        if name.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "contact name cannot be empty",
            ));
        }
        let mut saved = contact.clone();
        saved.name = name.to_owned();
        if saved.uid.as_deref().is_none_or(|uid| uid.trim().is_empty()) {
            saved.uid = Some(generate_uid());
        }

        if let Some(source) = &contact.source
            && source.path.exists()
        {
            let bytes = std::fs::read(&source.path)?;
            let text = String::from_utf8_lossy(&bytes);
            let mut blocks = vcard::split_cards(&text);
            let target = find_block(&blocks, contact.uid.as_deref(), source.index);
            if let Some(index) = target {
                blocks[index] = vcard::update_block(&blocks[index], &saved);
                write_atomic(&source.path, vcard::render_blocks(&blocks).as_bytes())?;
                saved.source = Some(Source {
                    path: source.path.clone(),
                    index,
                });
                return Ok(saved);
            }
        }

        std::fs::create_dir_all(folder)?;
        let uid = saved.uid.as_deref().unwrap();
        let path = unique_card_path(folder, uid);
        let body = vcard::render_block(&vcard::update_block(card, &saved));
        write_atomic(&path, body.as_bytes())?;
        saved.source = Some(Source { path, index: 0 });
        Ok(saved)
    }

    /// Removes `contact` from its `.vcf` file on disk. If it was the only
    /// card in that file, the file is deleted; otherwise the other cards in
    /// the file are preserved. Returns `Ok(false)` for in-memory contacts or
    /// cards that are already gone.
    pub fn delete(contact: &Contact) -> io::Result<bool> {
        let Some(source) = &contact.source else {
            return Ok(false);
        };
        let bytes = match std::fs::read(&source.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        let text = String::from_utf8_lossy(&bytes);
        let mut blocks = vcard::split_cards(&text);
        let Some(index) = find_block(&blocks, contact.uid.as_deref(), source.index) else {
            return Ok(false);
        };
        blocks.remove(index);
        if blocks.is_empty() {
            match std::fs::remove_file(&source.path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(error),
            }
        } else {
            write_atomic(&source.path, vcard::render_blocks(&blocks).as_bytes())?;
        }
        Ok(true)
    }

    /// The raw blocks of the cards in the file at `path`.
    pub fn read_file(path: &Path) -> io::Result<Vec<Vec<String>>> {
        let bytes = std::fs::read(path)?;
        Ok(vcard::split_cards(&String::from_utf8_lossy(&bytes)))
    }

    /// Imports every named vCard from `source_file` into `folder`, skipping
    /// cards whose UID already exists in `folder`. Preserves all original
    /// properties of each imported card. Returns how many cards were added.
    pub fn import_file(folder: &Path, source_file: &Path) -> io::Result<usize> {
        let blocks = Self::read_file(source_file)?;
        let existing = Self::load(folder);
        let mut seen_uids: HashSet<String> = existing
            .all()
            .iter()
            .filter_map(|contact| contact.uid.clone())
            .collect();
        let mut imported = 0;
        for mut block in blocks {
            if vcard::parse_block(&block).is_none() {
                continue;
            }
            let uid = match vcard::block_uid(&block) {
                Some(uid) => {
                    if !seen_uids.insert(uid.clone()) {
                        continue;
                    }
                    uid
                }
                None => {
                    let uid = generate_uid();
                    vcard::ensure_uid(&mut block, &uid);
                    seen_uids.insert(uid.clone());
                    uid
                }
            };
            std::fs::create_dir_all(folder)?;
            let path = unique_card_path(folder, &uid);
            write_atomic(&path, vcard::render_block(&block).as_bytes())?;
            imported += 1;
        }
        Ok(imported)
    }

    /// Writes every named vCard in `folder` (deduplicated by UID) into a
    /// single `.vcf` file at `destination`. Returns how many cards were
    /// written.
    pub fn export_file(folder: &Path, destination: &Path) -> io::Result<usize> {
        let mut uids = HashSet::new();
        let mut blocks = Vec::new();
        for path in cards(folder) {
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            for block in vcard::split_cards(&text) {
                let Some(contact) = vcard::parse_block(&block) else {
                    continue;
                };
                if contact
                    .uid
                    .as_ref()
                    .is_some_and(|uid| !uids.insert(uid.clone()))
                {
                    continue;
                }
                blocks.push(block);
            }
        }
        if let Some(parent) = destination.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        write_atomic(destination, vcard::render_blocks(&blocks).as_bytes())?;
        Ok(blocks.len())
    }

    fn new(mut list: Vec<Contact>) -> Self {
        list.sort_by_cached_key(|contact| contact.name.to_lowercase());
        let mut numbers: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, contact) in list.iter().enumerate() {
            for phone in &contact.phones {
                if let Some(key) = key(&phone.number) {
                    numbers.entry(key).or_default().push(index);
                }
            }
        }
        Self { list, numbers }
    }

    pub fn all(&self) -> &[Contact] {
        &self.list
    }

    /// Adds `more` to the contacts, such as made-up ones to try an app with,
    /// in name order with the rest.
    pub fn extend(&mut self, more: impl IntoIterator<Item = Contact>) {
        let mut list = std::mem::take(&mut self.list);
        list.extend(more);
        *self = Self::new(list);
    }

    /// The contact with `number`, as an index into `all()`: the phone's own
    /// before one on the SIM. A sender name finds no one.
    pub fn find(&self, number: &str) -> Option<usize> {
        self.numbers
            .get(&key(number)?)?
            .iter()
            .copied()
            .filter(|&index| {
                self.list[index]
                    .phones
                    .iter()
                    .any(|phone| same_number(&phone.number, number))
            })
            .min_by_key(|&index| self.list[index].sim.is_some())
    }
}

/// The vCard files in `folder` and in its subfolders one level down, hidden
/// ones left out. Sorted, so a contact in two collections is taken from the
/// same one every time.
fn cards(folder: &Path) -> Vec<PathBuf> {
    let entries = |dir: &Path| {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| !hidden(&entry.file_name()))
            .map(|entry| entry.path())
            .collect::<Vec<_>>()
    };
    let mut cards: Vec<PathBuf> = entries(folder)
        .into_iter()
        .flat_map(|path| {
            if path.is_dir() {
                entries(&path)
            } else {
                vec![path]
            }
        })
        .filter(|path| is_card(path))
        .collect();
    cards.sort();
    cards
}

/// Whether a file or folder is hidden, as a dot starts its name.
fn hidden(name: &OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b".")
}

/// Whether `path` names a vCard file.
fn is_card(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("vcf"))
}

/// The digits of a phone number, without its plus and the spaces, dashes,
/// dots, parentheses and slashes people write in it; None for anything else,
/// such as a sender name.
fn digits(text: &str) -> Option<String> {
    let number = text.trim();
    let digits: String = number
        .strip_prefix('+')
        .unwrap_or(number)
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '.' | '(' | ')' | '/'))
        .collect();
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
}

/// What every number `same_number` matches with `text` has in common: its
/// last `MIN_DIGITS` digits, or all of them when it is shorter.
fn key(text: &str) -> Option<String> {
    let digits = digits(text)?;
    Some(digits[digits.len().saturating_sub(MIN_DIGITS)..].to_owned())
}

/// A written number as dmail takes it, an optional plus and up to 20
/// digits; None when it is not a number.
pub fn dialable(text: &str) -> Option<String> {
    let digits = digits(text).filter(|digits| digits.len() <= 20)?;
    Some(if text.trim().starts_with('+') {
        format!("+{digits}")
    } else {
        digits
    })
}

/// Finds the card block matching `uid` (when the contact had a UID), or the
/// UID-less block at `fallback_index` when the contact had none. Never falls
/// back to a different card with another UID.
fn find_block(blocks: &[Vec<String>], uid: Option<&str>, fallback_index: usize) -> Option<usize> {
    if let Some(uid) = uid.filter(|u| !u.is_empty()) {
        return blocks
            .iter()
            .position(|block| vcard::block_uid(block).as_deref() == Some(uid));
    }
    blocks
        .get(fallback_index)
        .filter(|block| vcard::block_uid(block).is_none())
        .map(|_| fallback_index)
}

/// Generates a random RFC 4122 UUID v4 string.
fn generate_uid() -> String {
    let mut bytes = [0u8; 16];
    let filled = std::fs::File::open("/dev/urandom")
        .and_then(|mut file| io::Read::read_exact(&mut file, &mut bytes))
        .is_ok();
    if !filled {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let seq = UNIQUE_SEQ.fetch_add(1, Ordering::Relaxed) as u128;
        let pid = std::process::id() as u128;
        let mixed = nanos ^ (seq << 64) ^ (pid << 32);
        bytes = mixed.to_le_bytes();
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

/// Safe filename stem derived from `uid` (ASCII alphanumerics, `-`, `_`).
fn safe_stem(uid: &str) -> String {
    let stem: String = uid
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(96)
        .collect();
    if stem.is_empty() || stem.starts_with('.') {
        generate_uid()
    } else {
        stem
    }
}

/// Picks a `.vcf` path inside `folder` that does not overwrite an existing file.
fn unique_card_path(folder: &Path, uid: &str) -> PathBuf {
    let stem = safe_stem(uid);
    let candidate = folder.join(format!("{stem}.vcf"));
    if !candidate.exists() {
        return candidate;
    }
    for n in 1u64.. {
        let candidate = folder.join(format!("{stem}-{n}.vcf"));
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!()
}

/// Writes `bytes` to a hidden temp file in `path`'s parent directory and
/// atomically renames it over `path`, so readers and inotify watchers never
/// observe a partial file.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let seq = UNIQUE_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(".tmp-{}-{seq}", std::process::id()));
    let written = (|| -> io::Result<()> {
        std::fs::write(&temp, bytes)?;
        std::fs::rename(&temp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

/// Whether two numbers reach the same phone, as dmail files conversations:
/// their last 9 digits match, or the whole numbers when either has fewer than
/// 7. Sender names match only themselves.
pub fn same_number(a: &str, b: &str) -> bool {
    match (digits(a), digits(b)) {
        (Some(a), Some(b)) if a.len().min(b.len()) >= MIN_DIGITS => {
            let n = a.len().min(b.len()).min(MATCH_DIGITS);
            a[a.len() - n..] == b[b.len() - n..]
        }
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_folder(label: &str) -> PathBuf {
        let seq = UNIQUE_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "denial-contacts-{label}-{}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn written_numbers_become_dialable() {
        assert_eq!(
            dialable("+39 351 851-3652").as_deref(),
            Some("+393518513652")
        );
        assert_eq!(dialable("(02) 1234.5678").as_deref(), Some("0212345678"));
        assert_eq!(dialable("Iliad"), None);
        assert_eq!(dialable("+"), None);
        assert_eq!(dialable("123456789012345678901"), None);
    }

    #[test]
    fn numbers_match_on_their_last_nine_digits() {
        assert!(same_number("+393518513652", "3518513652"));
        assert!(same_number("393518513652", "+39 351 851 3652"));
        assert!(same_number("0039 351 851 3652", "+393518513652"));
        assert!(!same_number("+393518513652", "+393518513653"));
        // Seven or eight digits match on all of the shorter number.
        assert!(same_number("8513652", "+393518513652"));
        assert!(!same_number("8513652", "+393518513662"));
        // Below seven, only whole numbers match.
        assert!(!same_number("12345", "912345"));
        assert!(same_number("4040", "4040"));
        assert!(same_number("Iliad", "Iliad"));
        assert!(!same_number("Iliad", "iliad"));
    }

    #[test]
    fn finds_contacts_by_any_of_their_numbers() {
        let contacts = Contacts::new(vcard::parse(
            "BEGIN:VCARD\nVERSION:3.0\nFN:Zoe\nTEL;TYPE=CELL:+39 351 851 3652\n\
             TEL;TYPE=WORK:02 1234 5678\nEND:VCARD\n\
             BEGIN:VCARD\nVERSION:4.0\nFN:Ada\nTEL:4040\nEND:VCARD\n",
        ));
        let name = |number| contacts.find(number).map(|i| &contacts.all()[i].name);
        assert_eq!(name("3518513652").map(String::as_str), Some("Zoe"));
        assert_eq!(name("+390212345678").map(String::as_str), Some("Zoe"));
        assert_eq!(name("4040").map(String::as_str), Some("Ada"));
        assert_eq!(name("14040"), None);
        assert_eq!(name("Iliad"), None);
        // Sorted by name.
        assert_eq!(contacts.all()[0].name, "Ada");
    }

    #[test]
    fn reads_collections_one_level_down_once_per_uid() {
        let folder = temp_folder("load");
        let card = |uid: &str, name: &str| {
            format!("BEGIN:VCARD\nVERSION:3.0\nUID:{uid}\nFN:{name}\nEND:VCARD\n")
        };
        for collection in ["", "default", "work", "work/deeper", ".hidden"] {
            std::fs::create_dir_all(folder.join(collection)).unwrap();
        }
        std::fs::write(folder.join("flat.vcf"), card("1", "Flat")).unwrap();
        std::fs::write(folder.join("default/ada.vcf"), card("2", "Ada")).unwrap();
        std::fs::write(folder.join("work/ada.vcf"), card("2", "Ada")).unwrap();
        std::fs::write(folder.join("work/zoe.vcf"), card("3", "Zoe")).unwrap();
        std::fs::write(folder.join("work/deeper/no.vcf"), card("4", "Deep")).unwrap();
        std::fs::write(folder.join(".hidden/no.vcf"), card("5", "Hidden")).unwrap();
        let contacts = Contacts::load(&folder);
        let names: Vec<&str> = contacts.all().iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Ada", "Flat", "Zoe"]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn saves_edits_and_deletes_single_and_multicard_files() {
        let folder = temp_folder("crud");
        let created = Contacts::save(
            &folder,
            &Contact {
                uid: None,
                name: "Giulia Rinaldi, PhD".into(),
                phones: vec![
                    Phone {
                        number: "+44 7700 900123".into(),
                        kind: Kind::Mobile,
                    },
                    Phone {
                        number: "+44 20 7946 0123".into(),
                        kind: Kind::Work,
                    },
                ],
                emails: vec![
                    Email {
                        address: "giulia@example.org".into(),
                        kind: EmailKind::Home,
                    },
                    Email {
                        address: "g.rinaldi@studio.example".into(),
                        kind: EmailKind::Work,
                    },
                ],
                organization: Some("Studio Rinaldi; Design".into()),
                birthday: Some("19920514".into()),
                note: Some("Line 1\nLine 2; with, escapes\\done".into()),
                private: false,
                photo: Some(b"\x89PNG\r\n\x1a\npicture".to_vec()),
                source: None,
                sim: None,
            },
        )
        .unwrap();
        assert!(created.uid.is_some());
        assert!(created.is_saved());

        let loaded = Contacts::load(&folder);
        assert_eq!(loaded.all().len(), 1);
        let card = &loaded.all()[0];
        assert_eq!(card.uid, created.uid);
        assert_eq!(card.name, "Giulia Rinaldi, PhD");
        assert_eq!(card.phones.len(), 2);
        assert_eq!(card.phones[0].kind, Kind::Mobile);
        assert_eq!(card.phones[1].kind, Kind::Work);
        assert_eq!(card.emails.len(), 2);
        assert_eq!(card.emails[0].address, "giulia@example.org");
        assert_eq!(card.emails[0].kind, EmailKind::Home);
        assert_eq!(card.emails[1].kind, EmailKind::Work);
        assert_eq!(card.organization.as_deref(), Some("Studio Rinaldi; Design"));
        assert_eq!(card.birthday.as_deref(), Some("1992-05-14"));
        assert_eq!(
            card.note.as_deref(),
            Some("Line 1\nLine 2; with, escapes\\done")
        );
        assert_eq!(
            card.photo.as_deref(),
            Some(&b"\x89PNG\r\n\x1a\npicture"[..])
        );

        // Write a multi-card file with unmanaged properties (ADR, X-CUSTOM, N).
        let multi = folder.join("imported.vcf");
        std::fs::write(
            &multi,
            "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:card-a\r\nFN:Ada Lovelace\r\n\
             N:Lovelace;Ada;;;\r\nTEL;TYPE=cell:+44 7700 900111\r\n\
             ADR:;;12 St James's Square;London;;;\r\nX-CUSTOM:keep-me\r\nEND:VCARD\r\n\
             BEGIN:VCARD\r\nVERSION:3.0\r\nUID:card-b\r\nFN:Grace Hopper\r\n\
             TEL;TYPE=WORK:+44 20 7946 0222\r\nEND:VCARD\r\n",
        )
        .unwrap();

        let loaded = Contacts::load(&folder);
        let mut ada = loaded
            .all()
            .iter()
            .find(|c| c.uid.as_deref() == Some("card-a"))
            .unwrap()
            .clone();
        ada.phones.push(Phone {
            number: "+44 20 7946 0999".into(),
            kind: Kind::Home,
        });
        Contacts::save(&folder, &ada).unwrap();

        let raw_multi = std::fs::read_to_string(&multi).unwrap();
        assert!(raw_multi.contains("VERSION:4.0"));
        assert!(raw_multi.contains("ADR:;;12 St James's Square;London;;;"));
        assert!(raw_multi.contains("X-CUSTOM:keep-me"));
        assert!(raw_multi.contains("N:Lovelace;Ada;;;"));
        assert!(raw_multi.contains("Grace Hopper"));

        // Deleting Ada from the multi-card file keeps Grace intact.
        assert!(Contacts::delete(&ada).unwrap());
        assert!(multi.exists());
        let after = Contacts::load(&folder);
        let names: Vec<&str> = after.all().iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Giulia Rinaldi, PhD", "Grace Hopper"]);

        // Deleting Grace (now the only card in imported.vcf) removes the file.
        let grace = after
            .all()
            .iter()
            .find(|c| c.uid.as_deref() == Some("card-b"))
            .unwrap()
            .clone();
        assert!(Contacts::delete(&grace).unwrap());
        assert!(!multi.exists());

        // Export and re-import into a second folder.
        let export_path = folder.join("out/all.vcf");
        assert_eq!(Contacts::export_file(&folder, &export_path).unwrap(), 1);
        let other = temp_folder("import");
        assert_eq!(Contacts::import_file(&other, &export_path).unwrap(), 1);
        // Re-importing the same UID skips duplicates.
        assert_eq!(Contacts::import_file(&other, &export_path).unwrap(), 0);
        assert_eq!(Contacts::load(&other).all().len(), 1);

        std::fs::remove_dir_all(&folder).unwrap();
        std::fs::remove_dir_all(&other).unwrap();
    }

    #[test]
    fn a_contact_made_from_a_card_keeps_the_rest_of_it() {
        let folder = temp_folder("card");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("sent.vcf");
        let card = "BEGIN:VCARD\r\nVERSION:3.0\r\nN:;;;;\r\nFN:\r\nTEL;TYPE=CELL:4040\r\n\
            ADR;TYPE=HOME:;;1 Main St;;;;\r\nEND:VCARD\r\n";
        std::fs::write(&file, card).unwrap();
        let cards = Contacts::read_file(&file).unwrap();
        assert_eq!(cards.len(), 1);
        assert!(vcard::parse_block(&cards[0]).is_none());
        let mut contact = vcard::parse_draft(&cards[0]);
        assert_eq!((contact.name.as_str(), contact.phones.len()), ("", 1));

        contact.name = "Ada Lovelace".into();
        contact.private = true;
        let mut saved = Contacts::save_from(&folder, &contact, &cards[0]).unwrap();
        let written = std::fs::read_to_string(&saved.source.as_ref().unwrap().path).unwrap();
        assert!(written.contains("FN:Ada Lovelace\r\n"), "{written}");
        assert!(written.contains("N:;Ada Lovelace;;;\r\n"), "{written}");
        assert!(
            written.contains("ADR;TYPE=HOME:;;1 Main St;;;;\r\n"),
            "{written}"
        );
        assert!(written.contains("UID:"), "{written}");
        assert!(written.contains("CLASS:PRIVATE\r\n"), "{written}");
        assert!(vcard::parse(&written)[0].private);

        saved.private = false;
        let saved = Contacts::save(&folder, &saved).unwrap();
        let written = std::fs::read_to_string(&saved.source.unwrap().path).unwrap();
        assert!(!written.contains("CLASS"), "{written}");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
