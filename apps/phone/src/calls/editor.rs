//! Creating and editing contacts, picking a phone or email label, choosing a
//! contact photo, picking an existing contact to add a number to, and
//! importing or exporting vCard files. A contact is kept on the phone or, with
//! a name and one number, on the SIM.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Instant;

use denial_contacts::sim;
use denial_contacts::{
    Contact, Contacts, Email, EmailKind, Kind, Phone, dialable, same_number, vcard,
};
use denial_look::mobile::{CONTENT_EDGE, ISLAND_GAP, TOUCH};
use denial_look::words::{fill, tr};
use denial_look::{INSET, Look, motion, on, palette};
use denial_look_gpui::input::{Submitted, TextInput, press_anywhere};
use denial_look_gpui::{
    Icon, color, control_fill, control_radius, icon, island, modal_layer, modal_sheet, shadow,
    solid,
};
use gpui::{
    AnyElement, App, Context, Div, Entity, Focusable, FontWeight, ImageSource, ObjectFit,
    PathPromptOptions, SharedString, Stateful, Subscription, Window, div, img, list, prelude::*,
    px,
};

use super::contacts::LARGE_AVATAR;
use super::parts::{Face, Fill, ICON, Pieces, ROW_AVATAR, ROW_PAD, Segment, place};
use super::{Calls, Confirm, Layer, Overlay, Screen, Who};
use crate::data;
use crate::people::{self, People};

/// Maximum width/height (in pixels) for contact photos stored in vCards.
const PHOTO_SIZE: u32 = 384;
/// JPEG quality for opaque contact photos stored in vCards.
const PHOTO_JPEG_QUALITY: u8 = 85;
/// Maximum lines the multiline Notes field grows to before scrolling inside.
const NOTE_LINES: usize = 4;

/// One editable phone number row in the contact form.
pub(super) struct PhoneRow {
    pub(super) id: usize,
    pub(super) input: Entity<TextInput>,
    pub(super) kind: Kind,
}

/// One editable email address row in the contact form.
pub(super) struct EmailRow {
    pub(super) id: usize,
    pub(super) input: Entity<TextInput>,
    pub(super) kind: EmailKind,
}

/// Which kind picker sheet is currently open over the editor.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum KindTarget {
    Phone(usize),
    Email(usize),
}

/// Active state of the New / Edit contact screen.
pub(super) struct ContactEditor {
    /// Existing contact being edited (`None` when creating a new contact).
    pub(super) existing: Option<Contact>,
    /// Key of the existing contact before editing, for favourite and trail
    /// migration if its UID or name changes.
    pub(super) old_key: Option<String>,
    /// Kept on the SIM, which holds its name and first number only.
    pub(super) on_sim: bool,
    /// The raw vCard block a new contact was opened from, for what the form
    /// does not show.
    card: Vec<String>,
    /// Unknown number this editor was opened from, if any.
    pub(super) from_number: Option<String>,
    next_row_id: usize,
    pub(super) name: Entity<TextInput>,
    pub(super) organization: Entity<TextInput>,
    pub(super) phones: Vec<PhoneRow>,
    pub(super) emails: Vec<EmailRow>,
    pub(super) birthday: Entity<TextInput>,
    pub(super) note: Entity<TextInput>,
    photo_bytes: Option<Vec<u8>>,
    photo_preview: Option<ImageSource>,
    /// Kept from Android apps.
    private: bool,
    pub(super) busy: bool,
    _subscriptions: Vec<Subscription>,
}

impl ContactEditor {
    /// Updates colors on all text fields when Denial's look changes live.
    pub(super) fn restyle(&self, look: &Look, cx: &mut App) {
        for input in [&self.name, &self.organization, &self.birthday, &self.note] {
            input.update(cx, |field, cx| field.restyle(look, cx));
        }
        for row in &self.phones {
            row.input.update(cx, |field, cx| field.restyle(look, cx));
        }
        for row in &self.emails {
            row.input.update(cx, |field, cx| field.restyle(look, cx));
        }
    }

    pub(super) fn is_editing(&self) -> bool {
        self.existing.is_some()
    }

    pub(super) fn can_save(&self, cx: &App) -> bool {
        !self.busy && !self.name.read(cx).text().trim().is_empty()
    }
}

/// Loads an image file, thumbnails it to `PHOTO_SIZE`, and encodes it as PNG
/// (when it has transparency) or JPEG (otherwise) for inline vCard storage.
fn encode_contact_photo(path: &Path) -> image::ImageResult<Vec<u8>> {
    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let photo = reader.decode()?.thumbnail(PHOTO_SIZE, PHOTO_SIZE);
    let mut out = Vec::new();
    if photo.color().has_alpha() {
        let mut cursor = Cursor::new(&mut out);
        photo.write_to(&mut cursor, image::ImageFormat::Png)?;
    } else {
        let rgb = photo.to_rgb8();
        let mut encoder =
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, PHOTO_JPEG_QUALITY);
        encoder.encode_image(&rgb)?;
    }
    Ok(out)
}

/// Initial directory for the Export contacts save dialog.
fn export_directory() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let documents = home.join("Documents");
        if documents.is_dir() {
            return documents;
        }
        if home.is_dir() {
            return home;
        }
    }
    PathBuf::from("/")
}

impl Calls {
    /// Opens the editor to create a new contact, optionally pre-filled with
    /// `number`.
    pub(super) fn new_contact(
        &mut self,
        number: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let look = &self.look;
        let name = cx.new(|cx| TextInput::new(tr("Name"), look, 1, cx));
        let organization = cx.new(|cx| TextInput::new(tr("Company"), look, 1, cx));
        let birthday = cx.new(|cx| TextInput::new(tr("Birthday (YYYY-MM-DD)"), look, 1, cx));
        let note = cx.new(|cx| TextInput::new(tr("Notes"), look, NOTE_LINES, cx));
        let first_phone = cx.new(|cx| {
            let mut input = TextInput::new(tr("Phone number"), look, 1, cx);
            if let Some(number) = number.as_ref() {
                input.set_text(number.clone(), cx);
            }
            input
        });
        let phone_focus = first_phone.focus_handle(cx);
        let subscriptions = vec![
            cx.observe(&name, |_, _, cx| cx.notify()),
            cx.subscribe_in(&name, window, move |_, _, _: &Submitted, window, cx| {
                window.focus(&phone_focus, cx);
            }),
        ];
        let name_focus = name.focus_handle(cx);
        self.editor = Some(ContactEditor {
            existing: None,
            old_key: None,
            on_sim: false,
            card: Vec::new(),
            from_number: number,
            next_row_id: 1,
            name,
            organization,
            phones: vec![PhoneRow {
                id: 0,
                input: first_phone,
                kind: Kind::Mobile,
            }],
            emails: Vec::new(),
            birthday,
            note,
            photo_bytes: None,
            photo_preview: None,
            private: false,
            busy: false,
            _subscriptions: subscriptions,
        });
        self.open(Screen::Edit, window, cx);
        window.focus(&name_focus, cx);
    }

    /// Opens the editor for saved contact `index`, optionally appending
    /// `add_number` as a new phone row.
    pub(super) fn edit_contact(
        &mut self,
        index: usize,
        add_number: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(contact) = self.people.all().get(index).cloned() else {
            return;
        };
        if !contact.is_saved() {
            return self.note(tr("Sample contacts cannot be edited"), cx);
        }
        let old_key = self.people.key(index).to_owned();
        let editor = self.form(&contact, add_number, cx);
        self.editor = Some(ContactEditor {
            on_sim: contact.sim.is_some(),
            existing: Some(contact),
            old_key: Some(old_key),
            ..editor
        });
        self.open(Screen::Edit, window, cx);
    }

    /// Opens the editor on a new contact with what `card`, a raw vCard block,
    /// says of it.
    pub(super) fn new_from_card(
        &mut self,
        card: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let contact = vcard::parse_draft(&card);
        let editor = self.form(&contact, None, cx);
        let name_focus = editor.name.focus_handle(cx);
        self.editor = Some(ContactEditor { card, ..editor });
        self.overlay = None;
        self.open(Screen::Edit, window, cx);
        if contact.name.is_empty() {
            window.focus(&name_focus, cx);
        }
        cx.notify();
    }

    /// The editor for a new contact with what `contact` says, optionally with
    /// `add_number` as one more phone row.
    fn form(
        &self,
        contact: &Contact,
        add_number: Option<String>,
        cx: &mut Context<Self>,
    ) -> ContactEditor {
        let look = &self.look;
        let name = cx.new(|cx| {
            let mut input = TextInput::new(tr("Name"), look, 1, cx);
            input.set_text(contact.name.clone(), cx);
            input
        });
        let organization = cx.new(|cx| {
            let mut input = TextInput::new(tr("Company"), look, 1, cx);
            if let Some(org) = &contact.organization {
                input.set_text(org.clone(), cx);
            }
            input
        });
        let birthday = cx.new(|cx| {
            let mut input = TextInput::new(tr("Birthday (YYYY-MM-DD)"), look, 1, cx);
            if let Some(bday) = &contact.birthday {
                input.set_text(bday.clone(), cx);
            }
            input
        });
        let note = cx.new(|cx| {
            let mut input = TextInput::new(tr("Notes"), look, NOTE_LINES, cx);
            if let Some(note) = &contact.note {
                input.set_text(note.clone(), cx);
            }
            input
        });

        let mut next_row_id = 0usize;
        let mut phones: Vec<PhoneRow> = contact
            .phones
            .iter()
            .map(|phone| {
                let id = next_row_id;
                next_row_id += 1;
                let number = phone.number.clone();
                let input = cx.new(|cx| {
                    let mut input = TextInput::new(tr("Phone number"), look, 1, cx);
                    input.set_text(number, cx);
                    input
                });
                PhoneRow {
                    id,
                    input,
                    kind: phone.kind,
                }
            })
            .collect();
        if let Some(extra) = add_number.as_ref() {
            let already = contact
                .phones
                .iter()
                .any(|phone| same_number(&phone.number, extra));
            if !already {
                let id = next_row_id;
                next_row_id += 1;
                let extra_text = extra.clone();
                let input = cx.new(|cx| {
                    let mut input = TextInput::new(tr("Phone number"), look, 1, cx);
                    input.set_text(extra_text, cx);
                    input
                });
                phones.push(PhoneRow {
                    id,
                    input,
                    kind: Kind::Mobile,
                });
            }
        }
        if phones.is_empty() {
            let id = next_row_id;
            next_row_id += 1;
            let input = cx.new(|cx| TextInput::new(tr("Phone number"), look, 1, cx));
            phones.push(PhoneRow {
                id,
                input,
                kind: Kind::Mobile,
            });
        }

        let emails: Vec<EmailRow> = contact
            .emails
            .iter()
            .map(|email| {
                let id = next_row_id;
                next_row_id += 1;
                let address = email.address.clone();
                let input = cx.new(|cx| {
                    let mut input = TextInput::new(tr("Email address"), look, 1, cx);
                    input.set_text(address, cx);
                    input
                });
                EmailRow {
                    id,
                    input,
                    kind: email.kind,
                }
            })
            .collect();

        let photo_bytes = contact.photo.clone();
        let photo_preview = photo_bytes.as_deref().and_then(people::image_source);
        let subscriptions = vec![cx.observe(&name, |_, _, cx| cx.notify())];

        ContactEditor {
            existing: None,
            old_key: None,
            on_sim: false,
            card: Vec::new(),
            from_number: add_number,
            next_row_id,
            name,
            organization,
            phones,
            emails,
            birthday,
            note,
            photo_bytes,
            photo_preview,
            private: contact.private,
            busy: false,
            _subscriptions: subscriptions,
        }
    }

    /// Adds a blank phone row to the active editor and focuses it.
    fn add_phone_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_none() {
            return;
        }
        let input = cx.new(|cx| TextInput::new(tr("Phone number"), &self.look, 1, cx));
        let focus = input.focus_handle(cx);
        let editor = self.editor.as_mut().unwrap();
        let id = editor.next_row_id;
        editor.next_row_id += 1;
        editor.phones.push(PhoneRow {
            id,
            input,
            kind: Kind::Mobile,
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    fn remove_phone_row(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut() {
            editor.phones.retain(|row| row.id != id);
            cx.notify();
        }
    }

    pub(super) fn set_phone_kind(&mut self, id: usize, kind: Kind, cx: &mut Context<Self>) {
        self.overlay = None;
        if let Some(editor) = self.editor.as_mut()
            && let Some(row) = editor.phones.iter_mut().find(|row| row.id == id)
        {
            row.kind = kind;
        }
        cx.notify();
    }

    /// Adds a blank email row to the active editor and focuses it.
    fn add_email_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_none() {
            return;
        }
        let input = cx.new(|cx| TextInput::new(tr("Email address"), &self.look, 1, cx));
        let focus = input.focus_handle(cx);
        let editor = self.editor.as_mut().unwrap();
        let id = editor.next_row_id;
        editor.next_row_id += 1;
        editor.emails.push(EmailRow {
            id,
            input,
            kind: EmailKind::Home,
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    fn remove_email_row(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut() {
            editor.emails.retain(|row| row.id != id);
            cx.notify();
        }
    }

    pub(super) fn set_email_kind(&mut self, id: usize, kind: EmailKind, cx: &mut Context<Self>) {
        self.overlay = None;
        if let Some(editor) = self.editor.as_mut()
            && let Some(row) = editor.emails.iter_mut().find(|row| row.id == id)
        {
            row.kind = kind;
        }
        cx.notify();
    }

    /// Opens the system file picker to choose a photo for the contact being edited.
    fn choose_contact_photo(&mut self, cx: &mut Context<Self>) {
        if self.editor.as_ref().is_none_or(|editor| editor.busy) {
            return;
        }
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Choose photo").into()),
        });
        cx.spawn(async move |this, cx| {
            let path = match prompt.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) => return,
                _ => {
                    let _ = this.update(cx, |view, cx| {
                        view.note(tr("Could not open file picker"), cx)
                    });
                    return;
                }
            };
            let Some(path) = path else {
                return;
            };
            let encoded = cx
                .background_spawn(async move { encode_contact_photo(&path) })
                .await;
            let _ = this.update(cx, |view, cx| match encoded {
                Ok(bytes) => {
                    let preview = people::image_source(&bytes);
                    if let Some(editor) = view.editor.as_mut() {
                        editor.photo_bytes = Some(bytes);
                        editor.photo_preview = preview;
                        cx.notify();
                    }
                }
                Err(error) => {
                    eprintln!("phone: loading contact photo: {error}");
                    view.note(tr("Could not read photo"), cx);
                }
            });
        })
        .detach();
    }

    fn remove_contact_photo(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut() {
            editor.photo_bytes = None;
            editor.photo_preview = None;
            cx.notify();
        }
    }

    /// Validates and saves the active editor's contact to disk, off the main
    /// thread, or to the SIM, then refreshes `self.people` and navigates to the contact.
    pub(super) fn save_contact(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.folder.clone() else {
            return self.note(tr("Could not save contact"), cx);
        };
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if editor.busy {
            return;
        }
        let name = editor.name.read(cx).text().trim().to_owned();
        if name.is_empty() {
            return self.note(tr("Enter a name"), cx);
        }
        let phones: Vec<Phone> = editor
            .phones
            .iter()
            .filter_map(|row| {
                let number = row.input.read(cx).text().trim().to_owned();
                (!number.is_empty()).then_some(Phone {
                    number,
                    kind: row.kind,
                })
            })
            .collect();
        let emails: Vec<Email> = editor
            .emails
            .iter()
            .filter_map(|row| {
                let address = row.input.read(cx).text().trim().to_owned();
                (!address.is_empty()).then_some(Email {
                    address,
                    kind: row.kind,
                })
            })
            .collect();
        let organization = {
            let text = editor.organization.read(cx).text().trim().to_owned();
            (!text.is_empty()).then_some(text)
        };
        let birthday = {
            let text = editor.birthday.read(cx).text().trim().to_owned();
            (!text.is_empty()).then_some(text)
        };
        let note = {
            let text = editor.note.read(cx).text().trim().to_owned();
            (!text.is_empty()).then_some(text)
        };
        let card = editor.card.clone();
        let draft = Contact {
            uid: match &editor.existing {
                Some(existing) => existing.uid.clone(),
                None => vcard::block_uid(&card),
            },
            name,
            phones,
            emails,
            organization,
            birthday,
            note,
            private: editor.private,
            photo: editor.photo_bytes.clone(),
            source: editor.existing.as_ref().and_then(|c| c.source.clone()),
            sim: editor.existing.as_ref().and_then(|c| c.sim),
        };
        let sim = if editor.on_sim {
            let number = editor.phones.first().map(|row| row.input.read(cx).text());
            let number = number.unwrap_or_default().trim().to_owned();
            if number.is_empty() {
                return self.note(tr("Enter a number"), cx);
            }
            let Some(sim) = self.sim.clone() else {
                return self.note(tr("Could not save contact"), cx);
            };
            Some((sim, number))
        } else {
            None
        };
        let old_key = editor.old_key.clone();
        let from_number = editor.from_number.clone();
        let samples = self.samples_shown.on();
        editor.busy = true;
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let on_sim = match sim {
                Some((sim, number)) => {
                    let saved = sim.save(draft.sim, &draft.name, &number).await;
                    saved.map(Some).map_err(|error| {
                        let note = match error {
                            sim::Error::TooLong => tr("The name or number is too long for the SIM"),
                            sim::Error::Full => tr("The SIM is full"),
                            sim::Error::NotANumber => tr("Not a phone number"),
                            sim::Error::Other(_) => tr("Could not save contact"),
                        };
                        (error.to_string(), note)
                    })
                }
                None => Ok(None),
            };
            let result = match on_sim {
                Ok(on_sim) => {
                    cx.background_spawn(async move {
                        let saved =
                            match on_sim {
                                Some(saved) => saved,
                                None => Contacts::save_from(&folder, &draft, &card).map_err(
                                    |error| (error.to_string(), tr("Could not save contact")),
                                )?,
                            };
                        let contacts = People::load_contacts(Some(&folder), samples);
                        Ok((saved, contacts))
                    })
                    .await
                }
                Err(error) => Err(error),
            };
            let _ = this.update_in(cx, |view, window, cx| match result {
                Ok((saved, contacts)) => {
                    let new_key = saved.uid.clone().unwrap_or_else(|| saved.name.clone());
                    if saved.sim.is_some() {
                        // As dmail will list it.
                        let contacts = view.sim_contacts.get_or_insert_default();
                        match contacts.iter_mut().find(|c| c.sim == saved.sim) {
                            Some(contact) => *contact = saved,
                            None => contacts.push(saved),
                        }
                    }
                    if let Some(old) = old_key.as_deref()
                        && old != new_key
                        && view.favourites.contains(old)
                    {
                        view.favourites.set(old, false);
                        view.favourites.set(&new_key, true);
                    }
                    if view.samples_shown.on() == samples {
                        view.take_contacts(contacts, cx);
                    } else {
                        view.reread_people(cx);
                    }
                    if let Some(editor) = view.editor.as_mut() {
                        editor.busy = false;
                    }
                    // Keep navigation history pointing at the saved contact
                    // rather than an outdated key, number, or picker screen.
                    view.trail
                        .retain(|screen| !matches!(screen, Screen::PickContact(_)));
                    for screen in &mut view.trail {
                        match screen {
                            Screen::Person(Who::Contact(key))
                                if old_key.as_deref() == Some(key.as_str()) =>
                            {
                                *key = new_key.clone();
                            }
                            Screen::Person(Who::Number(number))
                                if from_number
                                    .as_deref()
                                    .is_some_and(|n| same_number(n, number)) =>
                            {
                                *screen = Screen::Person(Who::Contact(new_key.clone()));
                            }
                            _ => {}
                        }
                    }
                    if view.screen == Screen::Edit {
                        let target = Screen::Person(Who::Contact(new_key));
                        if view.trail.last() == Some(&target) {
                            view.go_back(window, cx);
                        } else {
                            view.switch(target, false, window, cx);
                        }
                    }
                    view.note(tr("Contact saved"), cx);
                }
                Err((error, note)) => {
                    eprintln!("phone: saving contact: {error}");
                    if let Some(editor) = view.editor.as_mut() {
                        editor.busy = false;
                    }
                    view.note(note, cx);
                }
            });
        })
        .detach();
    }

    /// Deletes the saved contact with `key`, from disk off the main thread or
    /// from the SIM, cleans up
    /// favourites and navigation history, and refreshes `self.people`.
    pub(super) fn delete_contact(
        &mut self,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.people.by_key(&key) else {
            return;
        };
        let contact = self.people.all()[index].clone();
        if !contact.is_saved() {
            return self.note(tr("Sample contacts cannot be deleted"), cx);
        }
        let folder = self.folder.clone();
        let samples = self.samples_shown.on();
        if let Some(editor) = self.editor.as_mut()
            && editor.old_key.as_deref() == Some(key.as_str())
        {
            editor.busy = true;
            cx.notify();
        }
        let on_sim = contact.sim;
        let sim = self.sim.clone();
        cx.spawn_in(window, async move |this, cx| {
            let gone = match (on_sim, sim) {
                (Some(id), Some(sim)) => sim.delete(id).await.map_err(|e| e.to_string()),
                (Some(_), None) => Err("dmail was not reached".to_owned()),
                (None, _) => Ok(()),
            };
            let result = match gone {
                Ok(()) => {
                    cx.background_spawn(async move {
                        let deleted = on_sim.is_some()
                            || Contacts::delete(&contact).map_err(|e| e.to_string())?;
                        let contacts = People::load_contacts(folder.as_deref(), samples);
                        Ok((deleted, contacts))
                    })
                    .await
                }
                Err(error) => Err(error),
            };
            let _ = this.update_in(cx, |view, window, cx| match result {
                Ok((true, contacts)) => {
                    if let (Some(id), Some(contacts)) = (on_sim, &mut view.sim_contacts) {
                        contacts.retain(|contact| contact.sim != Some(id));
                    }
                    view.favourites.set(&key, false);
                    if view.samples_shown.on() == samples {
                        view.take_contacts(contacts, cx);
                    } else {
                        view.reread_people(cx);
                    }
                    let editing_deleted = view.screen == Screen::Edit
                        && view.editor.as_ref().and_then(|e| e.old_key.as_deref())
                            == Some(key.as_str());
                    let viewing_deleted =
                        matches!(&view.screen, Screen::Person(Who::Contact(k)) if k == &key);
                    view.trail.retain(|screen| match screen {
                        Screen::Edit | Screen::PickContact(_) => false,
                        Screen::Person(Who::Contact(k)) => k != &key,
                        _ => true,
                    });
                    if editing_deleted || viewing_deleted {
                        view.go_back(window, cx);
                    }
                    view.note(tr("Contact deleted"), cx);
                }
                Ok((false, contacts)) => {
                    if view.samples_shown.on() == samples {
                        view.take_contacts(contacts, cx);
                    }
                    if let Some(editor) = view.editor.as_mut() {
                        editor.busy = false;
                    }
                    view.note(tr("Could not delete contact"), cx);
                }
                Err(error) => {
                    eprintln!("phone: deleting contact: {error}");
                    if let Some(editor) = view.editor.as_mut() {
                        editor.busy = false;
                    }
                    view.note(tr("Could not delete contact"), cx);
                }
            });
        })
        .detach();
    }

    /// Prompts for one or more `.vcf` files and imports their contacts.
    pub(super) fn import_contacts(&mut self, cx: &mut Context<Self>) {
        self.overlay = None;
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr("Import contacts").into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = match prompt.await {
                Ok(Ok(Some(paths))) if !paths.is_empty() => paths,
                Ok(Ok(_)) => return,
                _ => {
                    let _ = this.update(cx, |view, cx| {
                        view.note(tr("Could not open file picker"), cx)
                    });
                    return;
                }
            };
            let _ = this.update(cx, |view, cx| view.import_files(paths, cx));
        })
        .detach();
    }

    /// Imports the contacts of these `.vcf` files.
    pub(super) fn import_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(folder) = self.folder.clone() else {
            return self.note(tr("Could not import contacts"), cx);
        };
        let samples = self.samples_shown.on();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let mut total = 0usize;
                    let mut any_ok = false;
                    let mut last_err = None;
                    for path in paths {
                        match Contacts::import_file(&folder, &path) {
                            Ok(count) => {
                                total += count;
                                any_ok = true;
                            }
                            Err(error) => last_err = Some(error),
                        }
                    }
                    if !any_ok && let Some(error) = last_err {
                        return Err(error);
                    }
                    let contacts = People::load_contacts(Some(&folder), samples);
                    Ok((total, contacts))
                })
                .await;
            let _ = this.update(cx, |view, cx| match result {
                Ok((count, contacts)) => {
                    if view.samples_shown.on() == samples {
                        view.take_contacts(contacts, cx);
                    } else {
                        view.reread_people(cx);
                    }
                    let note: SharedString = match count {
                        0 => tr("No new contacts found").into(),
                        1 => tr("1 contact imported").into(),
                        n => fill("{count} contacts imported", &[("count", &n.to_string())]).into(),
                    };
                    view.note(note, cx);
                }
                Err(error) => {
                    eprintln!("phone: importing contacts: {error}");
                    view.note(tr("Could not import contacts"), cx);
                }
            });
        })
        .detach();
    }

    /// Copies contacts of the SIM into the contacts folder, those it does not
    /// have.
    pub(super) fn copy_to_phone(&mut self, contacts: Vec<Contact>, cx: &mut Context<Self>) {
        self.overlay = None;
        let Some(folder) = self.folder.clone() else {
            return self.note(tr("Could not copy contacts"), cx);
        };
        let samples = self.samples_shown.on();
        cx.spawn(async move |this, cx| {
            let (copied, contacts) = cx
                .background_spawn(async move {
                    let copied = sim::copy_to(&folder, &contacts);
                    (copied, People::load_contacts(Some(&folder), samples))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.samples_shown.on() == samples {
                    view.take_contacts(contacts, cx);
                } else {
                    view.reread_people(cx);
                }
                let note: SharedString = match copied {
                    Ok(0) => tr("Already on this phone").into(),
                    Ok(1) => tr("1 contact copied").into(),
                    Ok(n) => fill("{count} contacts copied", &[("count", &n.to_string())]).into(),
                    Err(error) => {
                        eprintln!("phone: copying the SIM's contacts: {error}");
                        tr("Could not copy contacts").into()
                    }
                };
                view.note(note, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// Keeps the new contact on the SIM or on the phone.
    fn set_on_sim(&mut self, on_sim: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        editor.on_sim = on_sim;
        if on_sim && editor.phones.is_empty() {
            self.add_phone_row(window, cx);
        }
        cx.notify();
    }

    /// Prompts for a `.vcf` destination path and exports all saved contacts.
    pub(super) fn export_contacts(&mut self, cx: &mut Context<Self>) {
        self.overlay = None;
        let Some(folder) = self.folder.clone() else {
            return self.note(tr("Could not export contacts"), cx);
        };
        let directory = export_directory();
        let prompt = cx.prompt_for_new_path(&directory, Some("contacts.vcf"));
        cx.spawn(async move |this, cx| {
            let destination = match prompt.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => return,
                _ => {
                    let _ = this.update(cx, |view, cx| {
                        view.note(tr("Could not open file picker"), cx)
                    });
                    return;
                }
            };
            let result = cx
                .background_spawn(async move { Contacts::export_file(&folder, &destination) })
                .await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(0) => view.note(tr("No contacts to export"), cx),
                Ok(1) => view.note(tr("1 contact exported"), cx),
                Ok(count) => view.note(
                    fill(
                        "{count} contacts exported",
                        &[("count", &count.to_string())],
                    ),
                    cx,
                ),
                Err(error) => {
                    eprintln!("phone: exporting contacts: {error}");
                    view.note(tr("Could not export contacts"), cx);
                }
            });
        })
        .detach();
    }

    /// Whether there is at least one saved contact on disk.
    pub(super) fn has_saved_contacts(&self) -> bool {
        self.people.all().iter().any(Contact::is_card)
    }

    /// Top group on `Screen::Edit`: Back, title, and Save.
    pub(super) fn edit_top(&self, layer: Layer, cx: &mut Context<Self>) -> Div {
        let editing = self.editor.as_ref().is_some_and(ContactEditor::is_editing);
        let can_save = layer.live()
            && self
                .editor
                .as_ref()
                .is_some_and(|editor| editor.can_save(cx));
        let title = if editing {
            tr("Edit contact")
        } else {
            tr("New contact")
        };
        let mut save = self.button(
            "save-contact",
            Face::Label(tr("Save")),
            Fill::Accent,
            can_save,
            cx,
            |this, window, cx| this.save_contact(window, cx),
        );
        if !can_save {
            save = save.opacity(0.45);
        }
        self.titled_top(title, layer, cx).child(save)
    }

    /// The New / Edit contact screen: where a new contact is kept, when there
    /// is a SIM to keep it on, avatar + photo actions, name and
    /// company, phone rows, email rows, birthday and notes, and Delete when
    /// editing an existing contact. One on the SIM has its name and number.
    pub(super) fn edit_screen(
        &self,
        layer: Layer,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(editor) = &self.editor else {
            return div().into_any_element();
        };
        let live = layer.live() && !editor.busy;
        let on_sim = editor.on_sim;
        let mut parts: Vec<Div> = Vec::new();

        // Where a new contact is kept: first, so that choosing moves only what
        // is under it.
        if !editor.is_editing() && (on_sim || self.sim_contacts.is_some()) {
            let choice = |id: &'static str, label, sim: bool, cx: &mut Context<Self>| {
                self.radio_row(id, label, on_sim == sim, cx, move |this, window, cx| {
                    if live {
                        this.set_on_sim(sim, window, cx)
                    }
                })
            };
            parts.push(
                island(&self.look)
                    .flex()
                    .flex_col()
                    .child(self.island_label(tr("Save to")))
                    .child(
                        div()
                            .p(px(6.))
                            .child(choice("keep-on-phone", tr("This phone"), false, cx))
                            .child(choice("keep-on-sim", tr("SIM card"), true, cx)),
                    )
                    .when(on_sim, |island| {
                        island.child(
                            div()
                                .px(px(ROW_PAD))
                                .pb(px(14.))
                                .text_color(solid(self.look.palette.secondary))
                                .child(tr("A SIM contact holds a name and one number.")),
                        )
                    }),
            );
        }

        // 1. Photo + Name + Company island (avatar overlapping top edge, as on Contact detail).
        let live_name = editor.name.read(cx).text().trim().to_owned();
        let first_number = editor
            .phones
            .first()
            .map(|row| row.input.read(cx).text().trim().to_owned())
            .unwrap_or_default();
        let avatar_view = self.editor_avatar(
            editor.photo_preview.clone().filter(|_| !on_sim),
            &live_name,
            &first_number,
            live && !on_sim,
            cx,
        );
        let photo_label = if editor.photo_bytes.is_some() {
            tr("Change photo")
        } else {
            tr("Add photo")
        };
        let mut photo_actions = div()
            .flex()
            .flex_wrap()
            .justify_center()
            .gap(px(INSET))
            .pb(px(6.))
            .child(self.button(
                "edit-photo",
                Face::Both(Icon::Photos, photo_label),
                Fill::Control,
                live,
                cx,
                |this, _, cx| this.choose_contact_photo(cx),
            ));
        if editor.photo_bytes.is_some() {
            photo_actions = photo_actions.child(self.button(
                "remove-photo",
                Face::Both(Icon::Delete, tr("Remove")),
                Fill::Danger,
                live,
                cx,
                |this, _, cx| this.remove_contact_photo(cx),
            ));
        }

        let half = LARGE_AVATAR / 2.0;
        let identity = div().pt(px(half)).child(
            island(&self.look)
                .relative()
                .flex()
                .flex_col()
                .gap(px(10.))
                .px(px(ROW_PAD))
                .pt(px(half + 14.))
                .pb(px(16.))
                .child(
                    div()
                        .absolute()
                        .top(-px(half))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(avatar_view),
                )
                .when(!on_sim, |island| island.child(photo_actions))
                .child(self.editor_field("field-name", &editor.name, live, cx))
                .when(!on_sim, |island| {
                    island.child(self.editor_field("field-org", &editor.organization, live, cx))
                }),
        );
        parts.push(identity);

        // 2. Phone numbers island.
        let mut phones_island = island(&self.look)
            .flex()
            .flex_col()
            .child(self.island_label(tr("Phone")));
        let mut phone_rows = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(12.))
            .pt(px(6.))
            .pb(px(6.));
        let shown = if on_sim { 1 } else { editor.phones.len() };
        for row in editor.phones.iter().take(shown) {
            let id = row.id;
            let kind_btn = self.kind_pill(
                ("phone-kind", id),
                tr(row.kind.label()),
                live,
                cx,
                move |this, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    this.show(Overlay::PickKind(KindTarget::Phone(id)), cx);
                },
            );
            let remove_btn = self.button(
                ("remove-phone", id),
                Face::Icon(Icon::Close),
                Fill::Clear,
                live,
                cx,
                move |this, _, cx| this.remove_phone_row(id, cx),
            );
            phone_rows = phone_rows.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(!on_sim, |line| line.child(kind_btn))
                    .child(
                        self.editor_field(("phone-input", id), &row.input, live, cx)
                            .flex_1(),
                    )
                    .when(!on_sim, |line| line.child(remove_btn)),
            );
        }
        let add_phone = self
            .button(
                "add-phone",
                Face::Both(Icon::Plus, tr("Add phone")),
                Fill::Link,
                live,
                cx,
                |this, window, cx| this.add_phone_row(window, cx),
            )
            .w_full()
            .justify_start();
        phones_island = phones_island.child(phone_rows).child(
            div()
                .px(px(6.))
                .pb(px(6.))
                .when(!on_sim, |foot| foot.child(add_phone)),
        );
        parts.push(phones_island);

        if !on_sim {
            // 3. Email addresses island.
            let mut emails_island = island(&self.look)
                .flex()
                .flex_col()
                .child(self.island_label(tr("Email")));
            if !editor.emails.is_empty() {
                let mut email_rows = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .px(px(12.))
                    .pt(px(6.))
                    .pb(px(6.));
                for row in &editor.emails {
                    let id = row.id;
                    let kind_btn = self.kind_pill(
                        ("email-kind", id),
                        tr(row.kind.label()),
                        live,
                        cx,
                        move |this, window, cx| {
                            window.focus(&this.focus_handle, cx);
                            this.show(Overlay::PickKind(KindTarget::Email(id)), cx);
                        },
                    );
                    let remove_btn = self.button(
                        ("remove-email", id),
                        Face::Icon(Icon::Close),
                        Fill::Clear,
                        live,
                        cx,
                        move |this, _, cx| this.remove_email_row(id, cx),
                    );
                    email_rows = email_rows.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(kind_btn)
                            .child(
                                self.editor_field(("email-input", id), &row.input, live, cx)
                                    .flex_1(),
                            )
                            .child(remove_btn),
                    );
                }
                emails_island = emails_island.child(email_rows);
            }
            emails_island = emails_island.child(
                div().px(px(6.)).pb(px(6.)).child(
                    self.button(
                        "add-email",
                        Face::Both(Icon::Plus, tr("Add email")),
                        Fill::Link,
                        live,
                        cx,
                        |this, window, cx| this.add_email_row(window, cx),
                    )
                    .w_full()
                    .justify_start(),
                ),
            );
            parts.push(emails_island);

            // 4. Details island (Birthday and Notes).
            let details = island(&self.look)
                .flex()
                .flex_col()
                .child(self.island_label(tr("Details")))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .px(px(ROW_PAD))
                        .pt(px(6.))
                        .pb(px(16.))
                        .child(self.editor_field("field-birthday", &editor.birthday, live, cx))
                        .child(self.multiline_field("field-note", &editor.note, live, cx)),
                );
            parts.push(details);

            // 5. Whether Android apps see it, where there are any.
            if self.android {
                let private = editor.private;
                let mut row = div()
                    .id("hide-from-android")
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .p(px(ROW_PAD))
                    .cursor_pointer()
                    .child(self.row_text(
                        tr("Hide from Android apps"),
                        None,
                        tr("Keeps this contact out of Droidloom"),
                    ))
                    .child(self.toggle("private-toggle", private));
                if live {
                    row = row.on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(editor) = this.editor.as_mut() {
                            editor.private = !private;
                            cx.notify();
                        }
                    }));
                }
                parts.push(island(&self.look).child(row));
            }
        }

        // 6. Delete contact island when editing an existing contact.
        if let Some(old_key) = editor.old_key.clone() {
            let contact_name = editor
                .existing
                .as_ref()
                .map(|c| c.name.clone())
                .unwrap_or_else(|| live_name.clone());
            let delete_row = island(&self.look).p(px(6.)).child(
                self.button(
                    "edit-delete-contact",
                    Face::Both(Icon::Delete, tr("Delete contact")),
                    Fill::Danger,
                    live,
                    cx,
                    move |this, window, cx| {
                        window.focus(&this.focus_handle, cx);
                        this.show(
                            Overlay::Confirm(Confirm::DeleteContact {
                                key: old_key.clone(),
                                name: contact_name.clone(),
                                on_sim,
                            }),
                            cx,
                        );
                    },
                )
                .w_full()
                .justify_start(),
            );
            parts.push(delete_row);
        }

        div()
            .cull_offscreen()
            .id("edit-contact")
            .size_full()
            .overflow_y_scroll()
            .px(px(CONTENT_EDGE))
            .pt(px(self.screen_top()))
            .pb(px(self.bottom_padding(&Screen::Edit, now)))
            .flex()
            .flex_col()
            .gap(px(ISLAND_GAP))
            .children(
                parts
                    .into_iter()
                    .enumerate()
                    .map(|(ix, part)| place(part, self.item_motion(layer, ix, false, now))),
            )
            .into_any_element()
    }

    /// Live preview avatar at the top of the Contact Editor; tapping opens
    /// the photo picker.
    fn editor_avatar(
        &self,
        preview: Option<ImageSource>,
        name: &str,
        number: &str,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut circle = div()
            .id("editor-avatar")
            .flex_none()
            .size(px(LARGE_AVATAR))
            .rounded_full()
            .shadow(shadow(&self.look))
            .overflow_hidden();
        if let Some(photo) = preview {
            circle = circle.child(
                img(photo)
                    .size_full()
                    .rounded_full()
                    .object_fit(ObjectFit::Cover),
            );
        } else if name.is_empty() {
            circle = circle
                .flex()
                .items_center()
                .justify_center()
                .bg(solid(self.look.accent))
                .child(icon(Icon::Person, px(34.), solid(self.look.on_accent)));
        } else {
            let key = dialable(number).unwrap_or_else(|| name.to_owned());
            let fill = palette::avatar(&key);
            circle = circle
                .flex()
                .items_center()
                .justify_center()
                .bg(solid(fill))
                .text_size(px(LARGE_AVATAR * 0.36))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(solid(on(fill)))
                .child(data::initials(name));
        }
        if live {
            circle = circle
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.choose_contact_photo(cx);
                }));
        }
        circle
    }

    /// Single-line text field box inside an editor island.
    fn editor_field(
        &self,
        id: impl Into<gpui::ElementId>,
        input: &Entity<TextInput>,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut box_div = div()
            .id(id)
            .min_w_0()
            .h(px(TOUCH))
            .flex()
            .items_center()
            .px(px(14.))
            .rounded(control_radius(&self.look))
            .bg(control_fill(&self.look))
            .child(div().flex_1().min_w_0().child(input.clone()));
        if live {
            let input = input.clone();
            box_div = press_anywhere(box_div, &input).on_click(cx.listener(
                move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.dismiss(cx);
                    window.focus(&input.focus_handle(cx), cx);
                },
            ));
        }
        box_div
    }

    /// Multiline text field box inside an editor island (Notes).
    fn multiline_field(
        &self,
        id: impl Into<gpui::ElementId>,
        input: &Entity<TextInput>,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut box_div = div()
            .id(id)
            .min_w_0()
            .min_h(px(TOUCH * 1.5))
            .flex()
            .items_start()
            .px(px(14.))
            .py(px(12.))
            .rounded(control_radius(&self.look))
            .bg(control_fill(&self.look))
            .child(div().flex_1().min_w_0().child(input.clone()));
        if live {
            let input = input.clone();
            box_div = press_anywhere(box_div, &input).on_click(cx.listener(
                move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.dismiss(cx);
                    window.focus(&input.focus_handle(cx), cx);
                },
            ));
        }
        box_div
    }

    /// Compact kind selector pill inside a phone or email row.
    fn kind_pill(
        &self,
        id: impl Into<gpui::ElementId>,
        label: &'static str,
        live: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let button = div()
            .id(id)
            .flex_none()
            .h(px(TOUCH))
            .min_w(px(76.))
            .px(px(12.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(control_radius(&self.look))
            .bg(control_fill(&self.look))
            .text_size(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(solid(self.look.palette.foreground))
            .child(label);
        if !live {
            return button;
        }
        self.press(button, Fill::Control)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                action(this, window, cx);
            }))
    }

    /// Bottom sheet to choose the label of a phone number or email address.
    pub(super) fn kind_picker_sheet(
        &self,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let Some((Overlay::PickKind(target), lift)) = &self.overlay else {
            return None;
        };
        let editor = self.editor.as_ref()?;
        let appear = denial_look::decelerate(lift.segment(0, motion::DIM).progress(now));
        let (title, rows): (&'static str, Vec<Stateful<Div>>) = match *target {
            KindTarget::Phone(row_id) => {
                let current = editor
                    .phones
                    .iter()
                    .find(|row| row.id == row_id)
                    .map(|row| row.kind);
                let rows = Kind::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(ix, kind)| {
                        let picked = current == Some(kind);
                        self.radio_row(
                            ("pick-phone-kind", ix),
                            tr(kind.label()),
                            picked,
                            cx,
                            move |this, _, cx| this.set_phone_kind(row_id, kind, cx),
                        )
                    })
                    .collect();
                (tr("Phone label"), rows)
            }
            KindTarget::Email(row_id) => {
                let current = editor
                    .emails
                    .iter()
                    .find(|row| row.id == row_id)
                    .map(|row| row.kind);
                let rows = EmailKind::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(ix, kind)| {
                        let picked = current == Some(kind);
                        self.radio_row(
                            ("pick-email-kind", ix),
                            tr(kind.label()),
                            picked,
                            cx,
                            move |this, _, cx| this.set_email_kind(row_id, kind, cx),
                        )
                    })
                    .collect();
                (tr("Email label"), rows)
            }
        };
        Some(
            modal_layer(0.0)
                .id("pick-kind")
                .flex()
                .flex_col()
                .justify_end()
                .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx)))
                .child(
                    modal_sheet(&self.look)
                        .id("pick-kind-sheet")
                        .relative()
                        .top(px(motion::BOTTOM_TRAVEL * (1.0 - appear)))
                        .opacity(appear)
                        .px(px(INSET))
                        .pb(px(denial_look::mobile::bottom_inset(
                            self.keyboard.height(now),
                        )))
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .p(px(6.))
                                .child(
                                    div()
                                        .px(px(12.))
                                        .pt(px(12.))
                                        .pb(px(8.))
                                        .text_size(px(20.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .cull_offscreen()
                                        .id("pick-kind-options")
                                        .max_h(px(400.))
                                        .overflow_y_scroll()
                                        .children(rows),
                                ),
                        ),
                ),
        )
    }

    /// One radio-choice row inside a bottom picker sheet.
    fn radio_row(
        &self,
        id: impl Into<gpui::ElementId>,
        label: &'static str,
        picked: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let ring = if picked {
            solid(self.look.accent)
        } else {
            color(self.look.palette.foreground, 0.35)
        };
        let radio = div()
            .flex_none()
            .size(px(20.))
            .rounded_full()
            .border(px(2.))
            .border_color(ring)
            .flex()
            .items_center()
            .justify_center()
            .when(picked, |dot| {
                dot.child(
                    div()
                        .size(px(10.))
                        .rounded_full()
                        .bg(solid(self.look.accent)),
                )
            });
        let row = div()
            .id(id)
            .h(px(TOUCH))
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(12.))
            .rounded(control_radius(&self.look))
            .child(radio)
            .child(label);
        self.press(row, Fill::Clear)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                action(this, window, cx);
            }))
    }

    /// The phone's contacts matching the picker's search field; one on the
    /// SIM has no room for another number.
    pub(super) fn pick_contact_items(&self, cx: &App) -> Vec<usize> {
        let query = self.picker_search.read(cx).text().trim().to_lowercase();
        let digits = data::digits(&query);
        self.people
            .all()
            .iter()
            .enumerate()
            .filter(|(_, contact)| {
                if !contact.is_card() {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                contact.name.to_lowercase().contains(&query)
                    || contact
                        .organization
                        .as_deref()
                        .is_some_and(|org| org.to_lowercase().contains(&query))
                    || contact
                        .emails
                        .iter()
                        .any(|email| email.address.to_lowercase().contains(&query))
                    || (!digits.is_empty()
                        && contact
                            .phones
                            .iter()
                            .any(|phone| data::digits(&phone.number).contains(&digits)))
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// Top group on `Screen::PickContact`: Back, search field, and Clear.
    pub(super) fn pick_contact_top(&self, layer: Layer, cx: &mut Context<Self>) -> Div {
        let live = layer.live();
        let has_query = !self.picker_search.read(cx).text().trim().is_empty();
        let clear = (live && has_query).then(|| {
            self.button(
                "clear-picker-search",
                Face::Icon(Icon::Close),
                Fill::Clear,
                true,
                cx,
                |this, window, cx| this.end_picker_search(window, cx),
            )
        });
        let mut field = div()
            .id("picker-search-field")
            .flex_1()
            .min_w_0()
            .h(px(TOUCH))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(11.))
            .rounded(control_radius(&self.look))
            .bg(control_fill(&self.look))
            .child(icon(
                Icon::Search,
                px(ICON),
                solid(self.look.palette.secondary),
            ))
            .child(div().flex_1().min_w_0().child(self.picker_search.clone()));
        if live {
            field = press_anywhere(field, &self.picker_search).on_click(cx.listener(
                |this, _, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.picker_search.focus_handle(cx), cx);
                },
            ));
        }
        self.top_row()
            .child(self.back_button(layer, cx))
            .child(field)
            .children(clear)
    }

    /// Virtual list of saved contacts to add `number` to.
    pub(super) fn pick_contact_list(
        &self,
        number: &str,
        layer: Layer,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.picker_items.is_empty() {
            let island = self.state_island(
                Icon::Person,
                tr("No contact matches"),
                tr("Add a new contact for this number instead."),
                Some(
                    self.button(
                        "picker-new-contact",
                        Face::Both(Icon::Plus, tr("New contact")),
                        Fill::Accent,
                        layer.live(),
                        cx,
                        {
                            let number = number.to_owned();
                            move |this, window, cx| {
                                this.new_contact(Some(number.clone()), window, cx)
                            }
                        },
                    )
                    .into_any_element(),
                ),
            );
            return div()
                .px(px(CONTENT_EDGE))
                .pt(px(self.screen_top()))
                .child(place(island, self.item_motion(layer, 0, false, now)))
                .into_any_element();
        }
        let number = number.to_owned();
        let first = self.picker_list.logical_scroll_top().item_ix;
        let bottom = self.bottom_padding(&Screen::PickContact(number.clone()), now);
        list(
            self.picker_list.clone(),
            cx.processor(move |this, ix: usize, _, cx| {
                let items = &this.picker_items;
                let count = items.len();
                let Some(&index) = items.get(ix) else {
                    return div().into_any_element();
                };
                let segment = Segment::at(ix, count);
                let label = segment
                    .first
                    .then(|| fill("Add {number} to", &[("number", &number)]));
                let contact = &this.people.all()[index];
                let mut row = this
                    .segment_row(("pick-contact", index), segment)
                    .py(px(8.))
                    .child(this.avatar(Some(index), "", ROW_AVATAR))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(contact.name.clone()),
                    );
                if layer.live() {
                    let add_number = number.clone();
                    row = row.on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.edit_contact(index, Some(add_number.clone()), window, cx);
                    }));
                }
                let motion = this.item_motion(layer, ix.saturating_sub(first), false, now);
                place(
                    div()
                        .px(px(CONTENT_EDGE))
                        .when(ix == 0, |item| item.pt(px(this.first_item_top())))
                        .when(ix + 1 == count, |item| item.pb(px(bottom)))
                        .child(this.segment(segment, label, None, None, row)),
                    motion,
                )
                .into_any_element()
            }),
        )
        .size_full()
        .into_any_element()
    }
}
