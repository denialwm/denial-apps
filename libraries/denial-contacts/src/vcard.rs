//! vCard 3.0 (RFC 2426) and 4.0 (RFC 6350): parsing, formatting, and
//! in-place updating that preserves unknown properties.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::alphabet::STANDARD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};

use crate::{Contact, Email, EmailKind, Kind, Phone, Source};

/// Cards in the wild pad base64 or leave it unpadded.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// RFC 2426 / 6350 maximum line length in octets before folding.
const MAX_LINE_OCTETS: usize = 75;

/// The cards in a file's text that have a name.
pub fn parse(text: &str) -> Vec<Contact> {
    parse_with_source(text, None)
}

/// The cards in a file's text that have a name, each tagged with `path` and
/// its raw block index in the file.
pub fn parse_with_source(text: &str, path: Option<&Path>) -> Vec<Contact> {
    split_cards(text)
        .into_iter()
        .enumerate()
        .filter_map(|(index, lines)| {
            let mut contact = parse_block(&lines)?;
            contact.source = path.map(|path| Source {
                path: path.to_owned(),
                index,
            });
            Some(contact)
        })
        .collect()
}

/// Splits a vCard file's text into raw card blocks, each holding the unfolded
/// logical lines between `BEGIN:VCARD` and `END:VCARD`.
pub fn split_cards(text: &str) -> Vec<Vec<String>> {
    let mut blocks = Vec::new();
    let mut current: Option<Vec<String>> = None;
    for line in unfold(text) {
        if let Some(property) = Property::parse(&line) {
            let vcard = property.value.trim().eq_ignore_ascii_case("VCARD");
            match property.name.as_str() {
                "BEGIN" if vcard => {
                    current = Some(Vec::new());
                    continue;
                }
                "END" if vcard => {
                    if let Some(lines) = current.take() {
                        blocks.push(lines);
                    }
                    continue;
                }
                _ => {}
            }
        }
        if let Some(lines) = &mut current
            && !line.trim().is_empty()
        {
            lines.push(line);
        }
    }
    blocks
}

/// Parses one raw card block (lines between BEGIN:VCARD and END:VCARD).
pub fn parse_block(lines: &[String]) -> Option<Contact> {
    Some(parse_draft(lines)).filter(|contact| !contact.name.is_empty())
}

/// Parses one raw card block for a contact that is yet to be saved: its name
/// is empty when the card has none.
pub fn parse_draft(lines: &[String]) -> Contact {
    let mut card = Card::default();
    for line in lines {
        if let Some(property) = Property::parse(line) {
            card.take(property);
        }
    }
    card.finish()
}

/// Formats `contact` as a new vCard 3.0 block.
pub fn format(contact: &Contact) -> String {
    let lines = update_block(&[], contact);
    render_block(&lines)
}

/// Renders one raw card block with RFC line folding and CRLF endings.
pub fn render_block(lines: &[String]) -> String {
    let mut out = String::from("BEGIN:VCARD\r\n");
    for line in lines {
        push_folded(&mut out, line);
    }
    out.push_str("END:VCARD\r\n");
    out
}

/// Renders multiple raw card blocks into one `.vcf` file body.
pub fn render_blocks(blocks: &[Vec<String>]) -> String {
    let mut out = String::new();
    for block in blocks {
        out.push_str(&render_block(block));
    }
    out
}

/// Injects `uid` into a raw card block if it does not already carry one.
pub fn ensure_uid(lines: &mut Vec<String>, uid: &str) {
    let has_uid = lines.iter().any(|line| {
        Property::parse(line)
            .is_some_and(|p| p.name == "UID" && !unescape(p.value).trim().is_empty())
    });
    if !has_uid {
        lines.push(format!("UID:{}", sanitize_inline(uid)));
    }
}

/// Returns the block's UID if present and non-empty.
pub fn block_uid(lines: &[String]) -> Option<String> {
    for line in lines {
        if let Some(property) = Property::parse(line)
            && property.name == "UID"
        {
            let uid = unescape(property.value).trim().to_owned();
            if !uid.is_empty() {
                return Some(uid);
            }
        }
    }
    None
}

/// Updates an existing card's lines with `contact`, keeping its version,
/// untouched `N` / `CLASS` / `PHOTO`, and all unmanaged properties (such as `ADR`,
/// `URL`, `X-*`). Passing `&[]` builds a fresh vCard 3.0.
pub fn update_block(existing: &[String], contact: &Contact) -> Vec<String> {
    let old = (!existing.is_empty())
        .then(|| parse_block(existing))
        .flatten();
    let version = existing
        .iter()
        .find_map(|line| {
            let prop = Property::parse(line)?;
            (prop.name == "VERSION").then(|| prop.value.trim().to_owned())
        })
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "3.0".to_owned());
    let v4 = version.starts_with("4.");

    let name = contact.name.trim();
    let name_changed = old.as_ref().is_none_or(|old| old.name != name);
    let class_changed = parse_draft(existing).private != contact.private;
    let photo_unchanged = old.as_ref().is_some_and(|old| old.photo == contact.photo);
    let has_n = existing
        .iter()
        .any(|line| Property::parse(line).is_some_and(|p| p.name == "N"));

    let mut preserved = Vec::new();
    for line in existing {
        let Some(prop) = Property::parse(line) else {
            continue;
        };
        let drop = match prop.name.as_str() {
            "VERSION" | "UID" | "FN" | "TEL" | "EMAIL" | "ORG" | "BDAY" | "NOTE" | "REV" => true,
            "N" => name_changed,
            "CLASS" => class_changed,
            "PHOTO" => !photo_unchanged,
            _ => false,
        };
        if !drop {
            preserved.push(line.clone());
        }
    }

    let mut out = Vec::new();
    out.push(format!("VERSION:{version}"));
    if let Some(uid) = contact
        .uid
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        out.push(format!("UID:{}", sanitize_inline(uid)));
    }
    out.push(format!("FN:{}", escape_text(name)));
    if name_changed || !has_n {
        out.push(format!("N:;{};;;", escape_text(name)));
    }
    if let Some(org) = contact
        .organization
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push(format!("ORG:{}", escape_text(org)));
    }
    for phone in &contact.phones {
        let number = sanitize_inline(phone.number.trim());
        if number.is_empty() {
            continue;
        }
        let kind_param = phone_type(phone.kind, v4);
        if let Some(param) = kind_param {
            out.push(format!("TEL;TYPE={param}:{number}"));
        } else {
            out.push(format!("TEL:{number}"));
        }
    }
    for email in &contact.emails {
        let address = sanitize_inline(email.address.trim());
        if address.is_empty() {
            continue;
        }
        let kind_param = email_type(email.kind, v4);
        if let Some(param) = kind_param {
            out.push(format!("EMAIL;TYPE={param}:{address}"));
        } else {
            out.push(format!("EMAIL:{address}"));
        }
    }
    if let Some(birthday) = contact
        .birthday
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let normalized = normalize_birthday(birthday).unwrap_or_else(|| sanitize_inline(birthday));
        out.push(format!("BDAY:{normalized}"));
    }
    if let Some(note) = contact
        .note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push(format!("NOTE:{}", escape_text(note)));
    }
    if class_changed && contact.private {
        out.push("CLASS:PRIVATE".to_owned());
    }
    if !photo_unchanged && let Some(bytes) = contact.photo.as_deref().filter(|b| !b.is_empty()) {
        let encoded = BASE64.encode(bytes);
        let (v3_type, mime) = photo_format(bytes);
        if v4 {
            out.push(format!("PHOTO:data:{mime};base64,{encoded}"));
        } else {
            out.push(format!("PHOTO;ENCODING=b;TYPE={v3_type}:{encoded}"));
        }
    }
    out.extend(preserved);
    out.push(format!("REV:{}", rev_timestamp()));
    out
}

fn phone_type(kind: Kind, v4: bool) -> Option<&'static str> {
    match (kind, v4) {
        (Kind::Mobile, false) => Some("CELL"),
        (Kind::Mobile, true) => Some("cell"),
        (Kind::Home, false) => Some("HOME"),
        (Kind::Home, true) => Some("home"),
        (Kind::Work, false) => Some("WORK"),
        (Kind::Work, true) => Some("work"),
        (Kind::Main, false) => Some("MAIN"),
        (Kind::Main, true) => Some("main"),
        (Kind::Fax, false) => Some("FAX"),
        (Kind::Fax, true) => Some("fax"),
        (Kind::Pager, false) => Some("PAGER"),
        (Kind::Pager, true) => Some("pager"),
        (Kind::Other, _) => None,
    }
}

fn email_type(kind: EmailKind, v4: bool) -> Option<&'static str> {
    match (kind, v4) {
        (EmailKind::Home, false) => Some("HOME"),
        (EmailKind::Home, true) => Some("home"),
        (EmailKind::Work, false) => Some("WORK"),
        (EmailKind::Work, true) => Some("work"),
        (EmailKind::Other, _) => None,
    }
}

/// Detects an image's vCard 3.0 TYPE and MIME type from its magic bytes.
fn photo_format(bytes: &[u8]) -> (&'static str, &'static str) {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => ("PNG", "image/png"),
        [b'G', b'I', b'F', b'8', ..] => ("GIF", "image/gif"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => ("WEBP", "image/webp"),
        [b'B', b'M', ..] => ("BMP", "image/bmp"),
        _ => ("JPEG", "image/jpeg"),
    }
}

/// Current UTC timestamp as `YYYYMMDDTHHMMSSZ` for a card's `REV` line.
fn rev_timestamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as libc::time_t);
    // SAFETY: gmtime_r only writes the tm struct passed to it.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::gmtime_r(&now, &mut tm);
        tm
    };
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
    )
}

/// Escapes a vCard text value (`\`, `,`, `;`, newlines).
fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            ',' => out.push_str("\\,"),
            ';' => out.push_str("\\;"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

/// Strips line breaks from a non-multiline value such as a phone number or UID.
fn sanitize_inline(text: &str) -> String {
    text.chars().filter(|&c| c != '\r' && c != '\n').collect()
}

/// Appends `line` to `out`, folding at 75 octets on UTF-8 character boundaries
/// and ending with `\r\n`.
fn push_folded(out: &mut String, line: &str) {
    let mut rest = line;
    let mut first = true;
    while !rest.is_empty() {
        let limit = if first {
            MAX_LINE_OCTETS
        } else {
            MAX_LINE_OCTETS - 1
        };
        if !first {
            out.push(' ');
        }
        if rest.len() <= limit {
            out.push_str(rest);
            out.push_str("\r\n");
            return;
        }
        let mut split = 0;
        for (at, c) in rest.char_indices() {
            let end = at + c.len_utf8();
            if end > limit {
                if split == 0 {
                    split = end;
                }
                break;
            }
            split = end;
        }
        out.push_str(&rest[..split]);
        out.push_str("\r\n");
        rest = &rest[split..];
        first = false;
    }
    if first {
        out.push_str("\r\n");
    }
}

/// Normalizes common vCard BDAY formats (`YYYYMMDD`, `YYYY-MM-DDTHH:MM:SSZ`,
/// `--MMDD`, `--MM-DD`, `YYYY-MM-DD`) to `YYYY-MM-DD` or `--MM-DD`.
fn normalize_birthday(raw: &str) -> Option<String> {
    let value = sanitize_inline(raw.trim());
    if value.is_empty() {
        return None;
    }
    let bytes = value.as_bytes();
    // YYYY-MM-DD (optionally followed by T...)
    if bytes.len() >= 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..10].iter().all(u8::is_ascii_digit)
        && (bytes.len() == 10 || bytes[10] == b'T' || bytes[10] == b't')
    {
        return Some(value[..10].to_owned());
    }
    // YYYYMMDD (optionally followed by T...)
    if bytes.len() >= 8
        && bytes[0..8].iter().all(u8::is_ascii_digit)
        && (bytes.len() == 8 || bytes[8] == b'T' || bytes[8] == b't')
    {
        return Some(format!(
            "{}-{}-{}",
            &value[0..4],
            &value[4..6],
            &value[6..8]
        ));
    }
    // --MMDD
    if bytes.len() == 6 && bytes[0..2] == *b"--" && bytes[2..6].iter().all(u8::is_ascii_digit) {
        return Some(format!("--{}-{}", &value[2..4], &value[4..6]));
    }
    // --MM-DD
    if bytes.len() == 7
        && bytes[0..2] == *b"--"
        && bytes[4] == b'-'
        && bytes[2..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
    {
        return Some(value);
    }
    Some(value)
}

/// Logical lines: a line break followed by a space or a tab continues the
/// line before it.
fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        match (raw.strip_prefix([' ', '\t']), lines.last_mut()) {
            (Some(rest), Some(line)) => line.push_str(rest),
            _ => lines.push(raw.to_owned()),
        }
    }
    lines
}

/// One content line: `group.NAME;PARAM=a,b;PARAM="c":value`.
struct Property<'a> {
    /// Upper case, without its group.
    name: String,
    /// Each parameter value with its upper-case name. A bare value, as in
    /// `TEL;CELL:`, is a TYPE.
    params: Vec<(String, String)>,
    value: &'a str,
}

impl<'a> Property<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        let colon = split_unquoted(line, ':').next()?.len();
        let value = line.get(colon + 1..)?;
        let mut head = split_unquoted(&line[..colon], ';');
        let name = head.next()?;
        let name = name.rsplit('.').next().unwrap_or(name).to_ascii_uppercase();
        let mut params = Vec::new();
        for param in head {
            let (key, values) = param.split_once('=').unwrap_or(("TYPE", param));
            // 4.0 quotes lists: TYPE="voice,cell".
            for value in values.trim_matches('"').split(',') {
                params.push((key.to_ascii_uppercase(), value.to_owned()));
            }
        }
        Some(Self {
            name,
            params,
            value,
        })
    }

    fn param(&self, key: &str) -> impl Iterator<Item = &str> {
        self.params
            .iter()
            .filter(move |(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

/// Splits `text` at each `separator` outside double quotes.
fn split_unquoted(text: &str, separator: char) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    text.split(move |c| {
        if c == '"' {
            quoted = !quoted;
        }
        c == separator && !quoted
    })
}

/// Splits a text value at each unescaped `separator`, keeping the escapes.
fn split_escaped(text: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut escaped) = (0, false);
    for (at, c) in text.char_indices() {
        if c == separator && !escaped {
            parts.push(&text[start..at]);
            start = at + c.len_utf8();
        }
        escaped = c == '\\' && !escaped;
    }
    parts.push(&text[start..]);
    parts
}

/// A text value with `\n`, `\,`, `\;` and `\\` turned back into what they
/// stand for.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(c) => out.push(c),
            None => {}
        }
    }
    out
}

#[derive(Default)]
struct Card {
    uid: Option<String>,
    full_name: String,
    /// N's five parts: family, given, additional, prefixes, suffixes.
    name: Vec<String>,
    phones: Vec<Phone>,
    emails: Vec<Email>,
    organization: Option<String>,
    birthday: Option<String>,
    note: Option<String>,
    private: bool,
    photo: Option<Vec<u8>>,
}

impl Card {
    fn take(&mut self, property: Property) {
        match property.name.as_str() {
            "UID" => {
                let uid = unescape(property.value).trim().to_owned();
                self.uid = (!uid.is_empty()).then_some(uid);
            }
            "FN" => self.full_name = unescape(property.value).trim().to_owned(),
            "N" => {
                self.name = split_escaped(property.value, ';')
                    .into_iter()
                    .map(|part| {
                        let values = split_escaped(part, ',').into_iter().map(unescape);
                        values.collect::<Vec<_>>().join(" ").trim().to_owned()
                    })
                    .collect()
            }
            "TEL" => {
                // 4.0 writes a tel: URI, maybe with ;ext= after the number.
                let value = property.value.trim();
                let number = value
                    .get(..4)
                    .filter(|scheme| scheme.eq_ignore_ascii_case("tel:"))
                    .map_or(value, |_| &value[4..]);
                let number = number.split(';').next().unwrap_or(number).trim();
                if !number.is_empty() {
                    self.phones.push(Phone {
                        number: number.to_owned(),
                        kind: kind(property.param("TYPE")),
                    });
                }
            }
            "EMAIL" => {
                let value = unescape(property.value);
                let value = value.trim();
                let address = value
                    .get(..7)
                    .filter(|scheme| scheme.eq_ignore_ascii_case("mailto:"))
                    .map_or(value, |_| &value[7..])
                    .trim();
                if !address.is_empty() {
                    self.emails.push(Email {
                        address: address.to_owned(),
                        kind: email_kind(property.param("TYPE")),
                    });
                }
            }
            "ORG" => {
                let parts: Vec<String> = split_escaped(property.value, ';')
                    .into_iter()
                    .map(|part| unescape(part).trim().to_owned())
                    .filter(|part| !part.is_empty())
                    .collect();
                if !parts.is_empty() {
                    self.organization = Some(parts.join(", "));
                }
            }
            "BDAY" => {
                self.birthday = normalize_birthday(&unescape(property.value));
            }
            "NOTE" => {
                let note = unescape(property.value).trim().to_owned();
                self.note = (!note.is_empty()).then_some(note);
            }
            "CLASS" => {
                let class = property.value.trim();
                self.private = class.eq_ignore_ascii_case("PRIVATE")
                    || class.eq_ignore_ascii_case("CONFIDENTIAL");
            }
            "PHOTO" if self.photo.is_none() => self.photo = photo(&property),
            _ => {}
        }
    }

    fn finish(self) -> Contact {
        let name = if self.full_name.is_empty() {
            // Prefixes, given, additional, family, suffixes.
            [3, 1, 2, 0, 4]
                .iter()
                .filter_map(|&i| self.name.get(i).filter(|part| !part.is_empty()))
                .cloned()
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            self.full_name
        };
        Contact {
            uid: self.uid,
            name,
            phones: self.phones,
            emails: self.emails,
            organization: self.organization,
            birthday: self.birthday,
            note: self.note,
            private: self.private,
            photo: self.photo,
            source: None,
            sim: None,
        }
    }
}

/// An email's kind from its TYPE values.
fn email_kind<'a>(types: impl Iterator<Item = &'a str>) -> EmailKind {
    let types: Vec<String> = types.map(str::to_ascii_lowercase).collect();
    if types.iter().any(|t| t == "work") {
        EmailKind::Work
    } else if types.iter().any(|t| t == "home") {
        EmailKind::Home
    } else {
        EmailKind::Other
    }
}

/// A number's kind from its TYPE values; voice, text, pref and the like say
/// nothing about it.
fn kind<'a>(types: impl Iterator<Item = &'a str>) -> Kind {
    let types: Vec<String> = types.map(str::to_ascii_lowercase).collect();
    let has = |names: &[&str]| types.iter().any(|t| names.contains(&t.as_str()));
    if has(&["fax"]) {
        Kind::Fax
    } else if has(&["pager"]) {
        Kind::Pager
    } else if has(&["cell", "mobile", "iphone"]) {
        Kind::Mobile
    } else if has(&["work"]) {
        Kind::Work
    } else if has(&["home"]) {
        Kind::Home
    } else if has(&["main"]) {
        Kind::Main
    } else {
        Kind::Other
    }
}

/// A PHOTO's bytes: base64 in the card (3.0's ENCODING=b, 4.0's data: URI),
/// or the file a file: URI names. Web URIs are not fetched.
fn photo(property: &Property) -> Option<Vec<u8>> {
    let value = property.value.trim();
    let encoded = if let Some(data) = value.strip_prefix("data:") {
        Some(data.split_once(',')?.1)
    } else if property
        .param("ENCODING")
        .any(|e| e.eq_ignore_ascii_case("b") || e.eq_ignore_ascii_case("base64"))
    {
        Some(value)
    } else {
        None
    };
    if let Some(encoded) = encoded {
        let encoded: String = encoded.split_ascii_whitespace().collect();
        return BASE64.decode(encoded).ok();
    }
    let path = value.strip_prefix("file://")?;
    let path = path.strip_prefix("localhost").unwrap_or(path);
    std::fs::read(PathBuf::from(OsString::from_vec(percent_decode(path)))).ok()
}

/// A URI path with its `%XX` escapes decoded.
fn percent_decode(path: &str) -> Vec<u8> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_three_card_with_folded_lines_and_escapes() {
        let cards = parse(
            "BEGIN:VCARD\r\n\
             VERSION:3.0\r\n\
             FN:Mario Rossi\\, jr.\r\n\
             N:Rossi;Mario;;;jr.\r\n\
             item1.TEL;TYPE=CELL,VOICE:+39 351\r\n \
             851 3652\r\n\
             TEL;TYPE=HOME;TYPE=VOICE:02 1234 5678\r\n\
             TEL;WORK:02 8765 4321\r\n\
             TEL;TYPE=WORK,FAX:02 0000 0000\r\n\
             NOTE:first\\nsecond\\; third\r\n\
             END:VCARD\r\n",
        );
        assert_eq!(cards.len(), 1);
        let card = &cards[0];
        assert_eq!(card.name, "Mario Rossi, jr.");
        let phones: Vec<(&str, Kind)> = card
            .phones
            .iter()
            .map(|p| (p.number.as_str(), p.kind))
            .collect();
        assert_eq!(
            phones,
            [
                ("+39 351851 3652", Kind::Mobile),
                ("02 1234 5678", Kind::Home),
                ("02 8765 4321", Kind::Work),
                ("02 0000 0000", Kind::Fax),
            ]
        );
        assert_eq!(card.photo, None);
    }

    #[test]
    fn reads_a_four_card_with_tel_uris() {
        let cards = parse(
            "BEGIN:VCARD\n\
             VERSION:4.0\n\
             FN:Ada Lovelace\n\
             TEL;VALUE=uri;PREF=1;TYPE=\"voice,cell\":tel:+44-20-7946-0958\n\
             TEL;VALUE=uri;TYPE=work:tel:+44-20-7946-0000;ext=12\n\
             TEL:tel:4040\n\
             END:VCARD\n",
        );
        let numbers: Vec<(&str, Kind)> = cards[0]
            .phones
            .iter()
            .map(|p| (p.number.as_str(), p.kind))
            .collect();
        assert_eq!(
            numbers,
            [
                ("+44-20-7946-0958", Kind::Mobile),
                ("+44-20-7946-0000", Kind::Work),
                ("4040", Kind::Other),
            ]
        );
    }

    #[test]
    fn names_from_n_when_fn_is_missing_and_skips_nameless_cards() {
        let cards = parse(
            "BEGIN:VCARD\nVERSION:3.0\nN:Hopper;Grace;Brewster\\, M.;Dr.;\nEND:VCARD\n\
             BEGIN:VCARD\nVERSION:3.0\nTEL:123\nEND:VCARD\n\
             BEGIN:VCARD\nVERSION:3.0\nFN:  \nN:;;;;\nEND:VCARD\n",
        );
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].name, "Dr. Grace Brewster, M. Hopper");
    }

    #[test]
    fn reads_photos_inline_and_from_files() {
        // "PNG!" in base64, folded the way a writer wraps at 75 characters.
        let cards = parse(
            "BEGIN:VCARD\nVERSION:3.0\nFN:Three\nPHOTO;ENCODING=b;TYPE=PNG:UE5\n HIQ==\nEND:VCARD\n\
             BEGIN:VCARD\nVERSION:4.0\nFN:Four\nPHOTO:data:image/png;base64,UE5HIQ==\nEND:VCARD\n\
             BEGIN:VCARD\nVERSION:4.0\nFN:Web\nPHOTO:https://example.org/a.jpg\nEND:VCARD\n",
        );
        assert_eq!(cards[0].photo.as_deref(), Some(&b"PNG!"[..]));
        assert_eq!(cards[1].photo.as_deref(), Some(&b"PNG!"[..]));
        assert_eq!(cards[2].photo, None);

        let dir = std::env::temp_dir().join(format!("denial-contacts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a photo.jpg");
        std::fs::write(&file, b"JPEG").unwrap();
        let uri = format!("file://{}", dir.display()).replace(' ', "%20") + "/a%20photo.jpg";
        let cards = parse(&format!(
            "BEGIN:VCARD\nVERSION:3.0\nFN:File\nPHOTO;VALUE=uri:{uri}\nEND:VCARD\n"
        ));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(cards[0].photo.as_deref(), Some(&b"JPEG"[..]));
    }

    #[test]
    fn takes_every_card_in_a_file() {
        let text = "BEGIN:VCARD\nFN:A\nEND:VCARD\nBEGIN:vcard\nFN:B\nEND:vcard\n";
        let names: Vec<String> = parse(text).into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["A", "B"]);
    }

    #[test]
    fn folds_long_utf8_lines_and_normalizes_birthdays() {
        let long_note = "Привет мир! ".repeat(20) + "日本語テスト 🎉";
        let contact = Contact {
            uid: Some("uid-utf8".into()),
            name: "Élodie Café".into(),
            phones: vec![],
            emails: vec![Email {
                address: "elodie@example.org".into(),
                kind: EmailKind::Other,
            }],
            organization: Some("Café Lumière".into()),
            birthday: Some("--0514".into()),
            note: Some(long_note.clone()),
            private: false,
            photo: None,
            source: None,
            sim: None,
        };
        let formatted = format(&contact);
        for line in formatted.split("\r\n") {
            assert!(
                line.len() <= MAX_LINE_OCTETS,
                "line exceeded 75 octets ({}): {line:?}",
                line.len()
            );
        }
        let reparsed = parse(&formatted);
        assert_eq!(reparsed.len(), 1);
        assert_eq!(reparsed[0].name, "Élodie Café");
        assert_eq!(reparsed[0].organization.as_deref(), Some("Café Lumière"));
        assert_eq!(reparsed[0].birthday.as_deref(), Some("--05-14"));
        assert_eq!(reparsed[0].note.as_deref(), Some(long_note.as_str()));
        assert_eq!(reparsed[0].emails.len(), 1);
        assert_eq!(reparsed[0].emails[0].address, "elodie@example.org");
        assert_eq!(reparsed[0].emails[0].kind, EmailKind::Other);

        assert_eq!(
            normalize_birthday("1990-05-14T12:00:00Z").as_deref(),
            Some("1990-05-14")
        );
        assert_eq!(
            normalize_birthday("19900514").as_deref(),
            Some("1990-05-14")
        );
        assert_eq!(normalize_birthday("--0514").as_deref(), Some("--05-14"));
    }
}
