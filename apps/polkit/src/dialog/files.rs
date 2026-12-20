//! denial-portal's file chooser: the files or the folder an app opens, the
//! file it saves, or the folder it saves several files into. Schema 1 of
//! its dialog socket; the portal's `file_chooser.rs` describes the request
//! and the answer. The dialog reads the folders itself, off the main
//! thread, and never writes a file: it answers with paths, and the app
//! writes them.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use denial_look_gpui::input::{Submitted, TextInput};
use denial_look_gpui::{Icon, color, icon, say, solid};
use gpui::{
    App, ClickEvent, Context, Div, ElementId, Entity, FocusHandle, Focusable, FontWeight,
    KeyBinding, ScrollStrategy, SharedString, Stateful, Task, UniformListScrollHandle, Window,
    actions, div, prelude::*, px, uniform_list,
};
use serde_json::{Map, Value, json};

use super::choice::Choice;
use super::link::Link;
use super::{Cancel, Confirm, Frame, Receive};
use crate::apps;

actions!(file_chooser, [Up, ToggleHidden]);

/// The desktop window's width: wider than the other dialogs, for names.
pub const DESKTOP_WIDTH: f32 = 640.0;
const ROW: f32 = 44.0;
/// Rows the list shows: on the desktop, on a phone, and on a phone while
/// the keyboard may be up under the card.
const ROWS_DESKTOP: f32 = 8.0;
const ROWS_PHONE: f32 = 6.0;
const ROWS_PHONE_TYPING: f32 = 4.0;
const CHIP: f32 = 34.0;
const FIELD_HEIGHT: f32 = 44.0;
/// The user folders shown after Home, in this order, by their
/// `user-dirs.dirs` keys and the names they have without one.
const PLACES: [(&str, &str); 6] = [
    ("XDG_DOCUMENTS_DIR", "Documents"),
    ("XDG_DOWNLOAD_DIR", "Downloads"),
    ("XDG_PICTURES_DIR", "Pictures"),
    ("XDG_MUSIC_DIR", "Music"),
    ("XDG_VIDEOS_DIR", "Videos"),
    ("XDG_DESKTOP_DIR", "Desktop"),
];

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("alt-up", Up, Some("Dialog")),
        KeyBinding::new("backspace", Up, Some("Dialog")),
        KeyBinding::new("ctrl-h", ToggleHidden, Some("Dialog")),
    ]);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Open,
    Save,
    SaveFiles,
}

/// One of the app's filters: a file fits when a glob matches its name or
/// one of its MIME types matches.
struct Filter {
    name: SharedString,
    globs: Vec<String>,
    mimes: Vec<String>,
}

impl Filter {
    fn fits(&self, name: &str, mimes: Option<&Mimes>) -> bool {
        if self.globs.iter().any(|pattern| glob(pattern, name)) {
            return true;
        }
        let Some(mimes) = mimes.filter(|_| !self.mimes.is_empty()) else {
            return false;
        };
        let types = mimes.of(name);
        self.mimes
            .iter()
            .any(|pattern| mime_matches(pattern, &types))
    }
}

/// One entry of a folder: a folder or a regular file.
struct Entry {
    name: SharedString,
    folder: bool,
    hidden: bool,
    /// The file's size as shown; empty for a folder.
    size: SharedString,
}

pub struct Files {
    frame: Frame,
    link: Link,
    focus: FocusHandle,
    field: Entity<TextInput>,
    scroll: UniformListScrollHandle,
    asking: bool,
    answered: bool,
    mode: Mode,
    multiple: bool,
    directory: bool,
    title: SharedString,
    app: SharedString,
    accept_label: SharedString,
    filters: Vec<Filter>,
    filter: Option<usize>,
    choices: Vec<Choice>,
    /// The names to save into the folder picked.
    files: Vec<String>,
    mimes: Option<Arc<Mimes>>,
    home: PathBuf,
    places: Vec<(SharedString, PathBuf)>,
    folder: PathBuf,
    /// The folder as shown, `~` for home.
    folder_label: SharedString,
    /// The folder's entries: folders first, then by name.
    entries: Vec<Entry>,
    /// Indices into `entries` that the list shows.
    shown: Vec<usize>,
    /// Indices into `entries`.
    selected: BTreeSet<usize>,
    show_hidden: bool,
    loading: bool,
    unreadable: bool,
    /// The name to save is a valid one.
    name_ok: bool,
    /// The name to save, which the folder has: the next press replaces it.
    replace: Option<String>,
    listing: Task<()>,
    _tasks: Vec<Task<()>>,
}

impl Files {
    pub fn new(frame: Frame, link: Link, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut field = TextInput::new(say("Name"), &frame.look, 1, cx);
            field.set_text_size(15.0, cx);
            field
        });
        cx.observe(&field, |this, field, cx| {
            let name = field.read(cx).text();
            let ok = valid_name(name);
            let stale = this.replace.as_deref().is_some_and(|old| old != name);
            if stale {
                this.replace = None;
            }
            if stale || ok != this.name_ok {
                this.name_ok = ok;
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(&field, window, |this, _, _: &Submitted, window, cx| {
            this.accept(window, cx)
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let home = std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map_or_else(|| PathBuf::from("/"), PathBuf::from);
        let places_home = home.clone();
        let places = cx.spawn(async move |this, cx| {
            let places = cx
                .background_spawn(async move { places(&places_home) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.places = places;
                cx.notify();
            });
        });
        Self {
            frame,
            link,
            focus,
            field,
            scroll: UniformListScrollHandle::new(),
            asking: false,
            answered: false,
            mode: Mode::Open,
            multiple: false,
            directory: false,
            title: SharedString::default(),
            app: SharedString::default(),
            accept_label: SharedString::default(),
            filters: Vec::new(),
            filter: None,
            choices: Vec::new(),
            files: Vec::new(),
            mimes: None,
            folder: home.clone(),
            folder_label: SharedString::default(),
            home,
            places: Vec::new(),
            entries: Vec::new(),
            shown: Vec::new(),
            selected: BTreeSet::new(),
            show_hidden: false,
            loading: true,
            unreadable: false,
            name_ok: false,
            replace: None,
            listing: Task::ready(()),
            _tasks: vec![places],
        }
    }

    /// Only folders show: the answer is a folder.
    fn folders_only(&self) -> bool {
        self.directory || self.mode == Mode::SaveFiles
    }

    /// Shows `folder`, read off the main thread. `fallback` opens home
    /// instead when it cannot be read: for the folder the app asked for.
    fn open_folder(&mut self, folder: PathBuf, fallback: bool, cx: &mut Context<Self>) {
        self.folder_label = shown_path(&folder, &self.home).into();
        self.folder = folder.clone();
        self.entries.clear();
        self.shown.clear();
        self.selected.clear();
        self.replace = None;
        self.loading = true;
        self.unreadable = false;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.listing = cx.spawn(async move |this, cx| {
            let reading = folder.clone();
            let entries = cx.background_spawn(async move { read(&reading) }).await;
            let _ = this.update(cx, |this, cx| this.listed(folder, entries, fallback, cx));
        });
        cx.notify();
    }

    fn listed(
        &mut self,
        folder: PathBuf,
        entries: Option<Vec<Entry>>,
        fallback: bool,
        cx: &mut Context<Self>,
    ) {
        if folder != self.folder {
            return;
        }
        match entries {
            Some(entries) => {
                self.entries = entries;
                self.refresh_shown();
            }
            None if fallback && folder != self.home => {
                return self.open_folder(self.home.clone(), false, cx);
            }
            None => self.unreadable = true,
        }
        self.loading = false;
        cx.notify();
    }

    /// What the list shows, after the entries, the filter or the hidden
    /// files changed.
    fn refresh_shown(&mut self) {
        let folders_only = self.folders_only();
        let filter = self.filter.and_then(|index| self.filters.get(index));
        let mimes = self.mimes.as_deref();
        self.shown = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                (self.show_hidden || !entry.hidden)
                    && (entry.folder
                        || !folders_only
                            && filter.is_none_or(|filter| filter.fits(&entry.name, mimes)))
            })
            .map(|(index, _)| index)
            .collect();
        let shown = &self.shown;
        self.selected
            .retain(|index| shown.binary_search(index).is_ok());
    }

    fn up(&mut self, cx: &mut Context<Self>) {
        if let Some(parent) = self.folder.parent() {
            self.open_folder(parent.to_path_buf(), false, cx);
        }
    }

    fn toggle_hidden(&mut self, cx: &mut Context<Self>) {
        self.show_hidden = !self.show_hidden;
        self.refresh_shown();
        cx.notify();
    }

    fn pick_filter(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.filter != Some(index) {
            self.filter = Some(index);
            self.refresh_shown();
            cx.notify();
        }
    }

    fn choose(&mut self, index: usize, value: String, cx: &mut Context<Self>) {
        if let Some(choice) = self.choices.get_mut(index) {
            choice.value = value;
            cx.notify();
        }
    }

    /// A click on entry `index`: a folder opens, a file is picked; a
    /// second click on a file takes it.
    fn activate(
        &mut self,
        index: usize,
        clicks: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.entries.get(index) else {
            return;
        };
        if entry.folder {
            let folder = self.folder.join(entry.name.as_ref());
            return self.open_folder(folder, false, cx);
        }
        match self.mode {
            Mode::Open if self.multiple && clicks == 1 => {
                if !self.selected.remove(&index) {
                    self.selected.insert(index);
                }
            }
            Mode::Open => {
                if !self.multiple {
                    self.selected.clear();
                }
                self.selected.insert(index);
            }
            Mode::Save => {
                self.selected.clear();
                self.selected.insert(index);
                let name = entry.name.to_string();
                self.field.update(cx, |field, cx| field.set_text(name, cx));
            }
            Mode::SaveFiles => return,
        }
        cx.notify();
        if clicks > 1 {
            self.accept(window, cx);
        }
    }

    /// Accept can be pressed.
    fn ready(&self) -> bool {
        if !self.asking || self.answered {
            return false;
        }
        match self.mode {
            Mode::Open if self.directory => true,
            Mode::Open => !self.selected.is_empty(),
            Mode::Save => !self.loading && !self.unreadable && self.name_ok,
            Mode::SaveFiles => !self.loading && !self.unreadable,
        }
    }

    fn accept(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        let paths: Vec<PathBuf> = match self.mode {
            Mode::Open if self.directory => vec![self.folder.clone()],
            Mode::Open => self
                .selected
                .iter()
                .filter_map(|index| self.entries.get(*index))
                .map(|entry| self.folder.join(entry.name.as_ref()))
                .collect(),
            Mode::Save => {
                let name = self.field.read(cx).text().to_owned();
                if let Some(entry) = self.entries.iter().find(|entry| *entry.name == *name) {
                    // A folder's name opens it, as a click does.
                    if entry.folder {
                        let folder = self.folder.join(&name);
                        self.field.update(cx, |field, cx| field.clear(cx));
                        return self.open_folder(folder, false, cx);
                    }
                    if self.replace.as_deref() != Some(name.as_str()) {
                        self.replace = Some(name);
                        return cx.notify();
                    }
                }
                vec![self.folder.join(name)]
            }
            Mode::SaveFiles => {
                let mut taken: HashSet<String> = self
                    .entries
                    .iter()
                    .map(|entry| entry.name.to_string())
                    .collect();
                self.files
                    .iter()
                    .map(|file| self.folder.join(unique(file, &mut taken)))
                    .collect()
            }
        };
        let Some(paths) = paths
            .iter()
            .map(|path| path.to_str().map(str::to_owned))
            .collect::<Option<Vec<String>>>()
        else {
            return;
        };
        if paths.is_empty() {
            return;
        }
        let choices: Map<String, Value> = self
            .choices
            .iter()
            .map(|choice| (choice.id.clone(), Value::String(choice.value.clone())))
            .collect();
        self.answered = true;
        let message = json!({
            "type": "answer",
            "grant": true,
            "paths": paths,
            "choices": choices,
            "filter": self.filter,
        });
        // The portal ends this process once it has the answer.
        if self.link.send(&message).is_err() {
            cx.quit();
        }
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.answered {
            return;
        }
        if !self.asking || self.link.send(&json!({"type": "cancel"})).is_err() {
            return cx.quit();
        }
        self.answered = true;
        cx.notify();
    }

    fn rows(&self) -> f32 {
        match (self.frame.phone, self.mode) {
            (false, _) => ROWS_DESKTOP,
            (true, Mode::Save) => ROWS_PHONE_TYPING,
            (true, _) => ROWS_PHONE,
        }
    }

    /// A pill on the toolbar material; `picked` tints it.
    fn chip(
        &self,
        id: impl Into<ElementId>,
        glyph: Option<Icon>,
        label: SharedString,
        picked: bool,
    ) -> Stateful<Div> {
        let look = &self.frame.look;
        let foreground = look.palette.foreground;
        let face = div()
            .id("face")
            .size_full()
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded_full()
            .whitespace_nowrap()
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .when(picked, |face| face.bg(color(look.accent, 0.28)))
            .hover(move |style| style.bg(color(foreground, Frame::HOVERED)))
            .active(move |style| style.bg(color(foreground, Frame::PRESSED)))
            .children(glyph.map(|glyph| icon(glyph, px(16.), solid(foreground))))
            .child(label);
        self.frame
            .toolbar(div().id(id))
            .rounded_full()
            .h(px(CHIP))
            .flex_none()
            .cursor_pointer()
            .child(face)
    }

    fn places_row(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let chips = self
            .places
            .iter()
            .enumerate()
            .map(|(index, (label, path))| {
                let glyph = if index == 0 { Icon::Home } else { Icon::Folder };
                let path = path.clone();
                self.chip(
                    ("place", index),
                    Some(glyph),
                    label.clone(),
                    self.folder == path,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.open_folder(path.clone(), false, cx)
                }))
            });
        div()
            .id("places")
            .flex()
            .gap(px(8.))
            .overflow_x_scroll()
            .children(chips)
    }

    fn path_row(&self, cx: &mut Context<Self>) -> Div {
        let look = &self.frame.look;
        let foreground = look.palette.foreground;
        let has_parent = self.folder.parent().is_some();
        let up = self
            .frame
            .toolbar(div().id("up"))
            .size(px(CHIP))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .when(has_parent, |up| {
                up.cursor_pointer()
                    .hover(move |style| style.bg(color(foreground, Frame::HOVERED)))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.up(cx)))
            })
            .child(icon(
                Icon::Back,
                px(18.),
                color(foreground, if has_parent { 1.0 } else { 0.45 }),
            ));
        div().flex().items_center().gap(px(10.)).child(up).child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis_start()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(self.folder_label.clone()),
        )
    }

    /// Row `ix` of the list; `None` past its end.
    fn row(&self, ix: usize, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let look = &self.frame.look;
        let foreground = look.palette.foreground;
        let index = *self.shown.get(ix)?;
        let entry = self.entries.get(index)?;
        let selected = self.selected.contains(&index);
        let row = div()
            .id(("entry", ix))
            .h(px(ROW))
            .w_full()
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(12.))
            .cursor_pointer()
            .when(selected, |row| row.bg(color(look.accent, 0.18)))
            .hover(move |style| style.bg(color(foreground, Frame::HOVERED)))
            .active(move |style| style.bg(color(foreground, Frame::PRESSED)))
            .child(icon(
                if entry.folder {
                    Icon::Folder
                } else {
                    Icon::File
                },
                px(20.),
                solid(if entry.folder {
                    look.accent_text
                } else {
                    look.palette.secondary
                }),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_middle()
                    .text_size(px(14.))
                    .text_color(solid(if selected {
                        look.accent_text
                    } else {
                        foreground
                    }))
                    .child(entry.name.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(solid(look.palette.secondary))
                    .child(entry.size.clone()),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.activate(index, event.click_count(), window, cx)
            }));
        Some(row)
    }

    fn list(&self, cx: &mut Context<Self>) -> Div {
        let look = &self.frame.look;
        let frame = self
            .frame
            .toolbar(div())
            .w_full()
            .h(px(ROW * self.rows()))
            .overflow_hidden();
        let message = |text: SharedString| {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .px(px(16.))
                .text_size(px(14.))
                .text_color(solid(look.palette.secondary))
                .child(text)
        };
        if self.unreadable {
            return frame.child(message(say("This folder cannot be opened.")));
        }
        if self.loading {
            return frame;
        }
        if self.shown.is_empty() {
            return frame.child(message(if self.entries.is_empty() {
                say("This folder is empty.")
            } else {
                say("Nothing here to show.")
            }));
        }
        frame.child(
            uniform_list(
                "entries",
                self.shown.len(),
                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                    range.filter_map(|ix| this.row(ix, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full(),
        )
    }

    fn filters_row(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let chips = self.filters.iter().enumerate().map(|(index, filter)| {
            self.chip(
                ("filter", index),
                None,
                filter.name.clone(),
                self.filter == Some(index),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_filter(index, cx)))
        });
        div()
            .id("filters")
            .flex()
            .gap(px(8.))
            .overflow_x_scroll()
            .children(chips)
    }

    fn name_field(&self) -> Div {
        self.frame
            .toolbar(div())
            .w_full()
            .h(px(FIELD_HEIGHT))
            .flex()
            .items_center()
            .px(px(16.))
            .child(div().flex_1().min_w_0().child(self.field.clone()))
    }
}

impl Receive for Files {
    fn receive(&mut self, message: Value, window: &mut Window, cx: &mut Context<Self>) {
        if message["type"] != "request" || self.asking {
            return;
        }
        let text = |key: &str| message[key].as_str().unwrap_or_default().to_owned();
        self.mode = match message["mode"].as_str() {
            Some("save") => Mode::Save,
            Some("saveFiles") => Mode::SaveFiles,
            _ => Mode::Open,
        };
        self.multiple = message["multiple"].as_bool().unwrap_or(false);
        self.directory = message["directory"].as_bool().unwrap_or(false);
        let strings = |value: &Value| -> Vec<String> {
            value
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        };
        self.filters = message["filters"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|filter| Filter {
                name: filter["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
                    .into(),
                globs: strings(&filter["globs"]),
                mimes: strings(&filter["mimes"]),
            })
            .collect();
        // The first filter applies when the app names none.
        self.filter = message["filter"]
            .as_u64()
            .and_then(|index| usize::try_from(index).ok())
            .filter(|index| *index < self.filters.len())
            .or_else(|| (!self.filters.is_empty()).then_some(0));
        self.choices = Choice::parse(&message["choices"]);
        self.files = strings(&message["files"]);
        let title = text("title");
        self.title = if title.is_empty() {
            match self.mode {
                Mode::Open if self.directory => say("Choose a folder"),
                Mode::Open => say("Open file"),
                Mode::Save => say("Save file"),
                Mode::SaveFiles => say("Save files"),
            }
        } else {
            title.into()
        };
        self.app = apps::find(&text("appId"))
            .map(|app| app.name)
            .filter(|name| !name.is_empty())
            .unwrap_or_default()
            .into();
        let accept = text("acceptLabel");
        self.accept_label = if accept.is_empty() {
            match self.mode {
                Mode::Open if self.directory => say("Choose"),
                Mode::Open => say("Open"),
                Mode::Save | Mode::SaveFiles => say("Save"),
            }
        } else {
            accept.into()
        };
        if self.mode == Mode::Save {
            let name = text("name");
            self.name_ok = valid_name(&name);
            self.field.update(cx, |field, cx| field.set_text(name, cx));
            // Typing lands in the name once the dialog has the keyboard. Not
            // on a phone: there it would bring the keyboard up at the first
            // tap anywhere.
            if !self.frame.phone {
                let focus = self.field.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
        }
        if self.filters.iter().any(|filter| !filter.mimes.is_empty()) {
            self._tasks.push(cx.spawn(async move |this, cx| {
                let mimes = cx.background_spawn(async { Arc::new(Mimes::load()) }).await;
                let _ = this.update(cx, |this, cx| {
                    this.mimes = Some(mimes);
                    this.refresh_shown();
                    cx.notify();
                });
            }));
        }
        let folder = text("folder");
        let start = if folder.starts_with('/') {
            PathBuf::from(folder)
        } else {
            self.home.clone()
        };
        self.asking = true;
        self.open_folder(start, true, cx);
    }
}

impl Render for Files {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = &self.frame.look;
        let ready = self.ready();
        let mut content = div().flex().flex_col().gap(px(10.)).child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(self.title.clone()),
                )
                .when(!self.app.is_empty(), |title| {
                    title.child(
                        div()
                            .text_size(px(13.))
                            .text_color(solid(look.palette.secondary))
                            .truncate()
                            .child(self.app.clone()),
                    )
                }),
        );
        if !self.places.is_empty() {
            content = content.child(self.places_row(cx));
        }
        content = content.child(self.path_row(cx)).child(self.list(cx));
        if self.mode == Mode::Save {
            content = content.child(self.name_field());
            if let Some(name) = &self.replace {
                content = content.child(
                    div()
                        .text_size(px(13.))
                        .text_color(solid(look.palette.secondary))
                        .child(denial_look::words::fill(
                            "{name} is already here. Replace it?",
                            &[("name", name)],
                        )),
                );
            }
        }
        if self.filters.len() > 1 {
            content = content.child(self.filters_row(cx));
        }
        for (index, choice) in self.choices.iter().enumerate() {
            content = content.child(self.frame.choice(index, choice, cx, Self::choose));
        }
        let accept = if self.replace.is_some() {
            say("Replace")
        } else {
            self.accept_label.clone()
        };
        let buttons = [
            self.frame
                .button("cancel", say("Cancel"), false, true)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cancel(cx))),
            self.frame
                .button("accept", accept, true, ready)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.accept(window, cx))),
        ];
        let buttons: Vec<Stateful<Div>> = if self.frame.phone {
            buttons
                .into_iter()
                .map(|button| button.flex_1().min_w_0())
                .collect()
        } else {
            buttons.into()
        };
        content = content.child(self.frame.buttons(buttons));
        self.frame
            .canvas(0.0, content, window)
            .track_focus(&self.focus)
            .key_context("Dialog")
            .on_action(cx.listener(|this, _: &Cancel, _, cx| this.cancel(cx)))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.accept(window, cx)))
            .on_action(cx.listener(|this, _: &Up, _, cx| this.up(cx)))
            .on_action(cx.listener(|this, _: &ToggleHidden, _, cx| this.toggle_hidden(cx)))
    }
}

impl Focusable for Files {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// A name a file can have in a folder.
fn valid_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

/// `file`'s own name, made one `taken` does not have yet ("name (1).ext"),
/// and taken from then on.
fn unique(file: &str, taken: &mut HashSet<String>) -> String {
    let name = Path::new(file)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| valid_name(name))
        .unwrap_or("Untitled")
        .to_owned();
    if taken.insert(name.clone()) {
        return name;
    }
    let (stem, extension) = match name.rfind('.') {
        Some(at) if at > 0 => name.split_at(at),
        _ => (name.as_str(), ""),
    };
    (1..)
        .map(|count| format!("{stem} ({count}){extension}"))
        .find(|candidate| taken.insert(candidate.clone()))
        .expect("an unused name")
}

/// `folder` as shown: `~` for home.
fn shown_path(folder: &Path, home: &Path) -> String {
    match folder.strip_prefix(home) {
        Ok(rest) if home != Path::new("/") => {
            if rest.as_os_str().is_empty() {
                "~".to_owned()
            } else {
                format!("~/{}", rest.display())
            }
        }
        _ => folder.display().to_string(),
    }
}

/// `folder`'s folders and regular files, folders first, then by name;
/// `None` when it cannot be read. A name that is not UTF-8 is left out:
/// the answer is text.
fn read(folder: &Path) -> Option<Vec<Entry>> {
    let mut entries: Vec<(String, Entry)> = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let kind = entry.file_type().ok()?;
            let metadata = if kind.is_symlink() {
                std::fs::metadata(entry.path()).ok()?
            } else {
                entry.metadata().ok()?
            };
            let folder = metadata.is_dir();
            if !folder && !metadata.is_file() {
                return None;
            }
            Some((
                name.to_lowercase(),
                Entry {
                    hidden: name.starts_with('.'),
                    size: if folder {
                        SharedString::default()
                    } else {
                        size_text(metadata.len()).into()
                    },
                    name: name.into(),
                    folder,
                },
            ))
        })
        .collect();
    entries.sort_by(|(a_key, a), (b_key, b)| {
        b.folder
            .cmp(&a.folder)
            .then_with(|| a_key.cmp(b_key))
            .then_with(|| a.name.cmp(&b.name))
    });
    Some(entries.into_iter().map(|(_, entry)| entry).collect())
}

fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["kB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

/// Home, then the user folders that are there and are not home.
fn places(home: &Path) -> Vec<(SharedString, PathBuf)> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|config| !config.is_empty())
        .map_or_else(|| home.join(".config"), PathBuf::from);
    let configured: HashMap<String, PathBuf> =
        std::fs::read_to_string(config.join("user-dirs.dirs"))
            .map(|text| {
                text.lines()
                    .filter_map(|line| {
                        let (key, value) = line.trim().split_once('=')?;
                        let value = value.trim().trim_matches('"');
                        let path = match value.strip_prefix("$HOME") {
                            Some(rest) => home.join(rest.trim_start_matches('/')),
                            None if value.starts_with('/') => PathBuf::from(value),
                            None => return None,
                        };
                        Some((key.to_owned(), path))
                    })
                    .collect()
            })
            .unwrap_or_default();
    let mut places = vec![(say("Home"), home.to_path_buf())];
    for (key, name) in PLACES {
        let path = configured
            .get(key)
            .cloned()
            .unwrap_or_else(|| home.join(name));
        if path == home || places.iter().any(|(_, place)| *place == path) || !path.is_dir() {
            continue;
        }
        let Some(label) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        places.push((label.to_owned().into(), path));
    }
    places
}

/// `name` matches the shell glob `pattern`: `*`, `?` and `[...]` classes,
/// case-sensitive, as the portal's filters are.
fn glob(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    let (mut p, mut n) = (0, 0);
    // Where the last `*` was, and where in the name it matched up to.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        let step = match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
                continue;
            }
            Some('?') => Some(p + 1),
            Some('[') => match class(&pattern[p..], name[n]) {
                Some((true, length)) => Some(p + length),
                Some((false, _)) => None,
                // Without its `]`, a `[` is itself.
                None => (name[n] == '[').then_some(p + 1),
            },
            Some(c) => (*c == name[n]).then_some(p + 1),
            None => None,
        };
        if let Some(next) = step {
            p = next;
            n += 1;
            continue;
        }
        let Some((star_p, star_n)) = star else {
            return false;
        };
        p = star_p + 1;
        n = star_n + 1;
        star = Some((star_p, star_n + 1));
    }
    pattern[p..].iter().all(|c| *c == '*')
}

/// Whether the class at the start of `pattern` (`[...]`, `[!...]` or
/// `[^...]`) holds `c`, and how long the class is; `None` without its `]`.
fn class(pattern: &[char], c: char) -> Option<(bool, usize)> {
    let mut i = 1;
    let negate = matches!(pattern.get(i), Some('!' | '^'));
    if negate {
        i += 1;
    }
    let start = i;
    let mut hit = false;
    while let Some(&first) = pattern.get(i) {
        if first == ']' && i > start {
            return Some((hit != negate, i + 1));
        }
        match (pattern.get(i + 1), pattern.get(i + 2)) {
            (Some('-'), Some(&last)) if last != ']' => {
                hit |= first <= c && c <= last;
                i += 3;
            }
            _ => {
                hit |= first == c;
                i += 1;
            }
        }
    }
    None
}

/// Whether the MIME pattern `pattern` (a type, `major/*`, or `*/*`) covers
/// one of `types`. Every file is `application/octet-stream`.
fn mime_matches(pattern: &str, types: &[&str]) -> bool {
    if pattern == "*/*" || pattern == "application/octet-stream" {
        return true;
    }
    match pattern.strip_suffix("/*") {
        Some(major) => types
            .iter()
            .any(|kind| kind.split('/').next() == Some(major)),
        None => types.contains(&pattern),
    }
}

/// The shared MIME database's names and parents: enough to tell a file's
/// types by its name.
#[derive(Default)]
struct Mimes {
    /// Lowercase extension, without its dot, to types.
    extensions: HashMap<String, Vec<String>>,
    /// Lowercase whole names to types.
    names: HashMap<String, Vec<String>>,
    /// A type to the types it is a kind of.
    parents: HashMap<String, Vec<String>>,
}

impl Mimes {
    fn load() -> Self {
        let mut mimes = Self::default();
        let home = std::env::var_os("XDG_DATA_HOME")
            .filter(|data| !data.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
            });
        let system = std::env::var("XDG_DATA_DIRS")
            .ok()
            .filter(|dirs| !dirs.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
        let dirs = home.into_iter().chain(system.split(':').map(PathBuf::from));
        for dir in dirs {
            if let Ok(text) = std::fs::read_to_string(dir.join("mime/globs2")) {
                mimes.read_globs(&text);
            }
            if let Ok(text) = std::fs::read_to_string(dir.join("mime/subclasses")) {
                mimes.read_subclasses(&text);
            }
        }
        mimes
    }

    /// `globs2`: `weight:type:glob[:flags]` lines.
    fn read_globs(&mut self, text: &str) {
        const WILD: [char; 3] = ['*', '?', '['];
        for line in text.lines().filter(|line| !line.starts_with('#')) {
            let mut parts = line.splitn(4, ':');
            let (Some(_), Some(kind), Some(pattern)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let table = match pattern.strip_prefix("*.") {
                Some(extension) if !extension.contains(WILD) => {
                    (&mut self.extensions, extension.to_lowercase())
                }
                _ if !pattern.contains(WILD) && pattern != "__NOGLOBS__" => {
                    (&mut self.names, pattern.to_lowercase())
                }
                _ => continue,
            };
            let types = table.0.entry(table.1).or_default();
            if !types.iter().any(|known| known == kind) {
                types.push(kind.to_owned());
            }
        }
    }

    /// `subclasses`: `type parent` lines.
    fn read_subclasses(&mut self, text: &str) {
        for line in text.lines() {
            let Some((kind, parent)) = line.split_once(' ') else {
                continue;
            };
            let parents = self.parents.entry(kind.to_owned()).or_default();
            if !parents.iter().any(|known| known == parent) {
                parents.push(parent.to_owned());
            }
        }
    }

    /// The types a file named `name` has, and the types those are kinds of.
    fn of<'a>(&'a self, name: &str) -> Vec<&'a str> {
        let lower = name.to_lowercase();
        let mut types: Vec<&str> = Vec::new();
        let add = |found: Option<&'a Vec<String>>, types: &mut Vec<&'a str>| {
            for kind in found.into_iter().flatten() {
                if !types.contains(&kind.as_str()) {
                    types.push(kind);
                }
            }
        };
        add(self.names.get(&lower), &mut types);
        for (at, _) in lower.match_indices('.') {
            add(self.extensions.get(&lower[at + 1..]), &mut types);
        }
        let mut next = 0;
        while next < types.len() {
            if types[next].starts_with("text/") && !types.contains(&"text/plain") {
                types.push("text/plain");
            }
            add(self.parents.get(types[next]), &mut types);
            next += 1;
        }
        types
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_as_the_shell_does() {
        assert!(glob("*.png", "a.png"));
        assert!(!glob("*.png", "a.PNG"));
        assert!(glob("*.[pP][nN][gG]", "a.PNG"));
        assert!(glob("file?.txt", "file1.txt"));
        assert!(!glob("file?.txt", "file10.txt"));
        assert!(glob("*", ".hidden"));
        assert!(glob("a*b*c", "a-b-b-c"));
        assert!(!glob("a*b*c", "a-b-b-d"));
        assert!(glob("[!a]x", "bx"));
        assert!(!glob("[!a]x", "ax"));
        assert!(glob("[a-c]", "b"));
        assert!(glob("[", "["));
        assert!(glob("[]]", "]"));
    }

    #[test]
    fn mime_types_come_from_names_and_parents() {
        let mut mimes = Mimes::default();
        mimes.read_globs(
            "# comment\n50:image/png:*.png\n50:application/x-compressed-tar:*.tar.gz\n50:application/gzip:*.gz\n50:text/x-makefile:Makefile\n50:text/x-csrc:*.c\n",
        );
        mimes.read_subclasses("application/x-compressed-tar application/gzip\n");
        assert_eq!(mimes.of("A.PNG"), ["image/png"]);
        assert!(
            mimes
                .of("x.tar.gz")
                .contains(&"application/x-compressed-tar")
        );
        assert!(mimes.of("x.tar.gz").contains(&"application/gzip"));
        assert!(mimes.of("makefile").contains(&"text/plain"));
        assert!(mime_matches("text/plain", &mimes.of("main.c")));
        assert!(mime_matches("image/*", &mimes.of("a.png")));
        assert!(!mime_matches("image/*", &mimes.of("a.c")));
    }

    #[test]
    fn names_to_save_never_take_one_the_folder_has() {
        let mut taken: HashSet<String> = ["a.txt", "a (1).txt", "b"].map(str::to_owned).into();
        assert_eq!(unique("a.txt", &mut taken), "a (2).txt");
        assert_eq!(unique("a.txt", &mut taken), "a (3).txt");
        assert_eq!(unique("b", &mut taken), "b (1)");
        assert_eq!(unique(".rc", &mut taken), ".rc");
        assert_eq!(unique(".rc", &mut taken), ".rc (1)");
        assert_eq!(unique("../c", &mut taken), "c");
        assert_eq!(unique("..", &mut taken), "Untitled");
    }

    #[test]
    fn paths_show_home_as_a_tilde() {
        let home = Path::new("/home/me");
        assert_eq!(shown_path(home, home), "~");
        assert_eq!(
            shown_path(Path::new("/home/me/Documents"), home),
            "~/Documents"
        );
        assert_eq!(shown_path(Path::new("/home/meow"), home), "/home/meow");
        assert_eq!(shown_path(Path::new("/etc"), home), "/etc");
    }

    #[test]
    fn names_to_save_are_plain() {
        assert!(valid_name("notes.txt"));
        assert!(valid_name(" spaced "));
        assert!(!valid_name(""));
        assert!(!valid_name(".."));
        assert!(!valid_name("a/b"));
    }
}
