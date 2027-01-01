//! The contacts: the folder's, and the samples while they are shown, with
//! their photos ready to draw.

use denial_look::words::tr;
use std::path::Path;
use std::sync::Arc;

use denial_contacts::{Contact, Contacts, Kind, dialable, same_number};
use gpui::{Image, ImageFormat, ImageSource};

#[derive(Default)]
pub struct People {
    contacts: Contacts,
    /// Each contact's photo, ready to draw, in `contacts.all()` order.
    photos: Vec<Option<ImageSource>>,
}

impl People {
    /// Reads the contacts in `folder`, with the samples added when `samples`
    /// is on. Safe to run on a background thread.
    pub fn load_contacts(folder: Option<&Path>, samples: bool) -> Contacts {
        let mut contacts = folder.map(Contacts::load).unwrap_or_default();
        if samples {
            contacts.extend(crate::samples::contacts());
        }
        contacts
    }

    /// The contacts in `folder`, with the samples added when `samples` is on.
    pub fn read(folder: Option<&Path>, samples: bool) -> Self {
        Self::new(Self::load_contacts(folder, samples))
    }

    pub fn new(contacts: Contacts) -> Self {
        let photos = contacts
            .all()
            .iter()
            .map(|contact| contact.photo.as_deref().and_then(image_source))
            .collect();
        Self { contacts, photos }
    }

    pub fn all(&self) -> &[Contact] {
        self.contacts.all()
    }

    /// The contact `number` reaches, as an index into `all()`.
    pub fn find(&self, number: &str) -> Option<usize> {
        self.contacts.find(number)
    }

    /// Whether `number` can be added to the contacts: a number no contact
    /// has. A sender's name, such as a carrier's, is none.
    pub fn addable(&self, number: &str) -> bool {
        dialable(number).is_some() && self.find(number).is_none()
    }

    /// What a contact is known by from one reading of the folder to the
    /// next: its UID, else its name.
    pub fn key(&self, index: usize) -> &str {
        let contact = &self.all()[index];
        contact.uid.as_deref().unwrap_or(&contact.name)
    }

    /// The contact with `key`.
    pub fn by_key(&self, key: &str) -> Option<usize> {
        (0..self.all().len()).find(|&index| self.key(index) == key)
    }

    /// The name of whom `number` reaches, else the number. A caller who
    /// withheld theirs has none.
    pub fn name<'a>(&'a self, number: &'a str) -> &'a str {
        if number.is_empty() {
            return tr("Unknown caller");
        }
        match self.find(number) {
            Some(index) => &self.all()[index].name,
            None => number,
        }
    }

    /// What `number` is for, in the card of whom it reaches.
    pub fn kind(&self, number: &str) -> Option<Kind> {
        let contact = &self.all()[self.find(number)?];
        contact
            .phones
            .iter()
            .find(|phone| same_number(&phone.number, number))
            .map(|phone| phone.kind)
    }

    pub fn photo(&self, index: usize) -> Option<ImageSource> {
        self.photos[index].clone()
    }
}

/// Decodes raw image bytes into a GPUI `ImageSource` by sniffing magic bytes.
pub(crate) fn image_source(bytes: &[u8]) -> Option<ImageSource> {
    let image = Image::from_bytes(format(bytes)?, bytes.to_vec());
    Some(ImageSource::Image(Arc::new(image)))
}

/// A picture's format from its first bytes; cards seldom say it right.
pub(crate) fn format(bytes: &[u8]) -> Option<ImageFormat> {
    match bytes {
        [0xFF, 0xD8, ..] => Some(ImageFormat::Jpeg),
        [0x89, b'P', b'N', b'G', ..] => Some(ImageFormat::Png),
        [b'G', b'I', b'F', b'8', ..] => Some(ImageFormat::Gif),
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
        ] => Some(ImageFormat::Webp),
        [b'B', b'M', ..] => Some(ImageFormat::Bmp),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers no contact has can be added; those of contacts, however they
    /// are written, and senders that are no number cannot.
    #[test]
    fn unknown_numbers_can_be_added() {
        let people = People::read(None, true);
        for unknown in ["+447700900975", "07700 900975", "40404"] {
            assert!(people.addable(unknown), "{unknown}");
        }
        for not in [
            "+447700900123",
            "07700 900123",
            "Parcel Point",
            "someone@example.org",
            "",
        ] {
            assert!(!people.addable(not), "{not}");
        }
    }
}
