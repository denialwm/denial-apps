//! The apps picked for a place: the lock screen's button at the bottom left
//! and at the bottom right, each the flashlight, the camera, an app or
//! nothing, and the app the camera button opens. Each has a picker: a
//! virtual list of the installed apps with a field to search it.

use denial_look_gpui::{Icon, Item, Segment, icon, say, solid};
use gpui::{Context, Focusable, SharedString, div, prelude::*, px};
use serde_json::{Value, json};

use super::parts::{ICON, ROW_GAP, ROW_PAD};
use super::system::APP_ICON;
use super::{Screen, Settings};
use crate::apps::App;
use crate::denial;

/// A place that takes an app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::settings) enum Slot {
    Left,
    Right,
    Camera,
}

const SLOTS: [Slot; 3] = [Slot::Left, Slot::Right, Slot::Camera];

impl Slot {
    /// The slot whose row has the key `key`.
    pub(super) fn of(key: &str) -> Option<Self> {
        SLOTS.into_iter().find(|slot| slot.key() == key)
    }

    /// Its row's key.
    pub(super) fn key(self) -> &'static str {
        match self {
            Slot::Left => "security.shortcutLeft",
            Slot::Right => "security.shortcutRight",
            Slot::Camera => "apps.camera",
        }
    }

    pub(super) fn title(self) -> &'static str {
        match self {
            Slot::Left => "Left shortcut",
            Slot::Right => "Right shortcut",
            Slot::Camera => "Camera app",
        }
    }

    /// The page its row is on.
    pub(super) fn page(self) -> &'static str {
        match self {
            Slot::Left | Slot::Right => "security",
            Slot::Camera => "apps",
        }
    }

    /// Where Denial's settings keep it, and what a missing one is.
    fn kept(self) -> (&'static str, &'static str) {
        match self {
            Slot::Left => ("lockScreen.shortcutLeft", "flashlight"),
            Slot::Right => ("lockScreen.shortcutRight", "camera"),
            Slot::Camera => ("lockScreen.cameraApp", "org.denialwm.Camera"),
        }
    }

    /// Its value in `document`.
    fn value(self, document: &Value) -> String {
        let (path, start) = self.kept();
        match denial::at(document, path).as_str() {
            Some(value) if self.understands(value) => value.to_owned(),
            _ => start.to_owned(),
        }
    }

    fn understands(self, value: &str) -> bool {
        match self {
            Slot::Camera => !value.is_empty(),
            Slot::Left | Slot::Right => {
                FIXED.iter().any(|(word, ..)| *word == value)
                    || value.strip_prefix("app:").is_some_and(|id| !id.is_empty())
            }
        }
    }

    /// The value that names the app `id`, an entry's id without `.desktop`.
    fn app(self, id: &str) -> String {
        match self {
            Slot::Camera => id.to_owned(),
            Slot::Left | Slot::Right => format!("app:{id}"),
        }
    }

    /// The app `value` names, if it names one.
    fn app_in(self, value: &str) -> Option<&str> {
        match self {
            Slot::Camera => Some(value),
            Slot::Left | Slot::Right => value.strip_prefix("app:"),
        }
    }
}

/// What a button can be besides an app: its word in Denial's settings, its
/// name and its picture.
const FIXED: [(&str, &str, Icon); 3] = [
    ("none", "Nothing", Icon::Block),
    ("flashlight", "Flashlight", Icon::Sun),
    ("camera", "Camera", Icon::Image),
];

/// One item of a picker.
#[derive(Clone, Debug, PartialEq)]
enum Row {
    Search,
    Title(&'static str),
    /// One of `FIXED`.
    Fixed(usize, Segment),
    /// An installed app, by its place in the apps.
    App(usize, Segment),
    Nothing,
}

/// The rows of the picker of `slot` that have `query`, in lower case. The
/// flashlight is among them with a `torch`.
fn rows(slot: Slot, apps: &[App], query: &str, torch: bool) -> Vec<Row> {
    let mut rows = vec![Row::Search];
    let has = |text: &str| query.is_empty() || text.to_lowercase().contains(query);
    if slot != Slot::Camera {
        let fixed: Vec<usize> = (0..FIXED.len())
            .filter(|ix| torch || FIXED[*ix].0 != "flashlight")
            .filter(|ix| has(FIXED[*ix].1) || has(&say(FIXED[*ix].1)))
            .collect();
        let count = fixed.len();
        rows.extend(
            fixed
                .into_iter()
                .enumerate()
                .map(|(at, ix)| Row::Fixed(ix, Segment::at(at, count))),
        );
    }
    let mut island = |title: Option<&'static str>, keep: &dyn Fn(&App) -> bool| {
        let found: Vec<usize> = (0..apps.len())
            .filter(|ix| keep(&apps[*ix]) && (has(&apps[*ix].name) || has(&apps[*ix].id)))
            .collect();
        if found.is_empty() {
            return;
        }
        rows.extend(title.map(Row::Title));
        let count = found.len();
        rows.extend(
            found
                .into_iter()
                .enumerate()
                .map(|(at, ix)| Row::App(ix, Segment::at(at, count))),
        );
    };
    match slot {
        Slot::Camera => {
            island(Some("Open over the lock screen"), &|app| app.over_lock);
            island(Some("Ask for the PIN first"), &|app| !app.over_lock);
        }
        Slot::Left | Slot::Right => island(Some("Ask for the PIN first"), &|_| true),
    }
    if rows.len() == 1 {
        rows.push(Row::Nothing);
    }
    rows
}

/// The slots as Settings knows them.
#[derive(Default)]
pub(in crate::settings) struct Slots {
    /// What each slot's row says.
    shown: [SharedString; 3],
    /// The picker's slot, what it has, and its rows.
    open: Option<Slot>,
    value: String,
    rows: Vec<Row>,
    /// The device has a flashlight.
    torch: bool,
}

impl Settings {
    pub(super) fn slot_shown(&self, slot: Slot) -> SharedString {
        self.slots.shown[slot as usize].clone()
    }

    pub(super) fn open_slot(
        &mut self,
        slot: Slot,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.app_field.update(cx, |input, cx| input.clear(cx));
        self.open(Screen::Slot(slot), window, cx);
    }

    /// Works out what the slots' rows and their picker say: when one of
    /// their screens opens, and as Denial's settings and the apps change.
    pub(super) fn follow_slots(&mut self, cx: &mut Context<Self>) {
        let open = match self.screen {
            Screen::Slot(slot) => Some(slot),
            _ => None,
        };
        if open.is_none() && !self.screen.is_page("security") && !self.screen.is_page("apps") {
            self.slots.open = None;
            return;
        }
        let document = self.denial.document.as_ref().unwrap_or(&Value::Null);
        for slot in SLOTS {
            let value = slot.value(document);
            let shown = match slot.app_in(&value) {
                Some(id) => self
                    .installed
                    .apps
                    .iter()
                    .find(|app| app.short_id() == id)
                    .map(|app| app.name.clone().into())
                    // Its id once the apps are read and it is not among them.
                    .unwrap_or_else(|| match self.installed.apps.is_empty() {
                        true => SharedString::default(),
                        false => id.to_owned().into(),
                    }),
                None => FIXED
                    .iter()
                    .find(|(word, ..)| *word == value)
                    .map(|(_, name, _)| say(*name))
                    .unwrap_or_default(),
            };
            self.slots.shown[slot as usize] = shown;
        }
        if let Some(slot) = open {
            self.slots.value = slot.value(document);
            if self.slots.open != open {
                self.slots.torch = crate::lights::flashlight();
            }
            self.slots.open = open;
            self.fill_slot(cx);
        } else {
            self.slots.open = None;
        }
    }

    /// Finds the picker's rows for what its field holds; at the top again
    /// when they changed.
    pub(super) fn fill_slot(&mut self, cx: &mut Context<Self>) {
        let Some(slot) = self.slots.open else {
            return;
        };
        let query = self.app_field.read(cx).text().trim().to_lowercase();
        let rows = rows(slot, &self.installed.apps, &query, self.slots.torch);
        if self.slots.rows != rows {
            self.slots.rows = rows;
            if let Some(list) = self.lists.get(Screen::Slot(slot).key()) {
                list.reset(self.slots.rows.len());
            }
            cx.notify();
        }
    }

    pub(super) fn slots_len(&self) -> usize {
        self.slots.rows.len()
    }

    /// Item `ix` of the picker of `slot`.
    pub(super) fn slots_item(
        &self,
        slot: Slot,
        ix: usize,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Item {
        let Some(row) = self.slots.rows.get(ix) else {
            return Item::None;
        };
        let separator = Some(ROW_PAD + APP_ICON + ROW_GAP);
        match row {
            Row::Search => Item::apart(
                div()
                    .id("app-field")
                    .flex()
                    .child(self.field(
                        icon(Icon::Search, px(ICON), solid(self.look.palette.secondary)),
                        &self.app_field,
                    ))
                    .on_click(cx.listener(|this, _, window, cx| {
                        window.focus(&this.app_field.focus_handle(cx), cx);
                    })),
            ),
            Row::Title(title) => Item::apart(self.chip_row(*title)),
            Row::Nothing => Item::apart(self.notice_row("Nothing found")),
            Row::Fixed(ix, segment) => {
                let (word, name, glyph) = FIXED[*ix];
                let picked = self.slots.value == word;
                let row = self
                    .row(word, Some(glyph), name, None, (segment.first, segment.last))
                    .child(self.radio(picked));
                let row = self.live(row, live, cx, move |this, window, cx| {
                    this.pick_slot(slot, word.to_owned(), window, cx)
                });
                Item::row(*segment, separator, row)
            }
            Row::App(ix, segment) => {
                let Some(app) = self.installed.apps.get(*ix) else {
                    return Item::None;
                };
                let picked = slot.app_in(&self.slots.value) == Some(app.short_id());
                let value = slot.app(app.short_id());
                let row = self
                    .app_row(app, (segment.first, segment.last))
                    .child(self.radio(picked));
                let row = self.live(row, live, cx, move |this, window, cx| {
                    this.pick_slot(slot, value.clone(), window, cx)
                });
                Item::row(*segment, separator, row)
            }
        }
    }

    /// Keeps `value` for `slot`, and goes back to its row.
    fn pick_slot(
        &mut self,
        slot: Slot,
        value: String,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let (path, _) = slot.kept();
        self.change(
            slot.title(),
            move |document| denial::put(document, path, json!(value)),
            cx,
        );
        let back = Self::parent(&self.screen);
        self.open_at(back, true, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, over_lock: bool) -> App {
        App {
            id: format!("org.example.{name}.desktop"),
            name: name.to_owned(),
            startup_wm_class: None,
            desktop_file: Default::default(),
            icon: None,
            android: None,
            over_lock,
        }
    }

    #[test]
    fn a_button_is_a_word_or_an_app() {
        let left = |value: Value| Slot::Left.value(&json!({"lockScreen": {"shortcutLeft": value}}));
        assert_eq!(left(json!("none")), "none");
        assert_eq!(
            left(json!("app:org.example.Notes")),
            "app:org.example.Notes"
        );
        // What Denial does not understand is its default there too.
        for wrong in [json!("app:"), json!("torch"), json!(3), Value::Null] {
            assert_eq!(left(wrong), "flashlight");
        }
        assert_eq!(Slot::Right.value(&Value::Null), "camera");
        assert_eq!(Slot::Camera.value(&Value::Null), "org.denialwm.Camera");
        assert_eq!(Slot::Left.app("a.b"), "app:a.b");
        assert_eq!(Slot::Left.app_in("app:a.b"), Some("a.b"));
        assert_eq!(Slot::Left.app_in("camera"), None);
        assert_eq!(Slot::Camera.app_in("a.b"), Some("a.b"));
    }

    #[test]
    fn a_picker_lists_what_the_search_finds() {
        let apps = [app("Camera", true), app("Notes", false)];
        let found = |slot, query| rows(slot, &apps, query, true);
        assert_eq!(found(Slot::Left, "").len(), 1 + 3 + 1 + 2);
        assert_eq!(
            found(Slot::Left, "cam"),
            [
                Row::Search,
                Row::Fixed(2, Segment::ALONE),
                Row::Title("Ask for the PIN first"),
                Row::App(0, Segment::ALONE),
            ]
        );
        assert_eq!(
            found(Slot::Camera, ""),
            [
                Row::Search,
                Row::Title("Open over the lock screen"),
                Row::App(0, Segment::ALONE),
                Row::Title("Ask for the PIN first"),
                Row::App(1, Segment::ALONE),
            ]
        );
        assert_eq!(found(Slot::Right, "zzz"), [Row::Search, Row::Nothing]);
        // No flashlight, no such row.
        assert_eq!(rows(Slot::Left, &[], "", false).len(), 1 + 2);
    }
}
