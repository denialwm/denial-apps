//! The Firefox that draws the pages: started with the first window, told what
//! to open over a Unix socket for each, one JSON object per line each way. The
//! other end is firefox/content/window.js.

use std::cell::{Cell, RefCell};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use denial_look::Look;
use denial_look_gpui::Icon;
use gpui::{Image, SharedString};
use serde_json::{Value, json};

use crate::carried;
use crate::picker::{Pick, parse_day};
use crate::tabs::{Face, Tab, data_directory, site_icon};

/// What Firefox says of its tabs.
pub enum Event {
    Location {
        tab: i64,
        url: String,
        /// The extension whose page it is.
        site: Option<String>,
        /// It is a web app's window, and this is not its website.
        outside: bool,
        back: bool,
        forward: bool,
    },
    /// What a tab shows is in a file, as rows of RGBA.
    Preview {
        tab: i64,
        path: PathBuf,
        width: u32,
        height: u32,
    },
    Title {
        tab: i64,
        title: String,
    },
    Loading {
        tab: i64,
        on: bool,
    },
    /// The icon of a tab's site, as a PNG.
    Icon {
        tab: i64,
        png: Vec<u8>,
    },
    /// The selected tab can be seen.
    Shown(i64),
    /// A page opened a tab of its own.
    Opened {
        tab: i64,
        from: Option<i64>,
        /// An extension's, for the tab it is over.
        popup: bool,
        /// It is for later.
        behind: bool,
    },
    /// A page closed its tab.
    Closed(i64),
    /// Firefox or an extension wants it shown.
    Front(i64),
    /// A tab's process died: its page has to load again.
    Gone(i64),
    Settings(Settings),
    /// What was typed is no address: this was searched for.
    Searched(String),
    /// The icon found for a site, and whether it is a shape and not a whole
    /// tile.
    SiteIcon {
        url: String,
        png: Vec<u8>,
        inset: bool,
    },
    /// A website is to be an app: its name, where it starts and its icon.
    WebApp {
        name: String,
        url: String,
        png: Vec<u8>,
    },
    /// The visited websites that go with this text.
    Suggested(String, Vec<Visited>),
    /// A tab as a pointer carries it, drawn into a file.
    Carried {
        tab: i64,
        path: PathBuf,
        width: u32,
        height: u32,
    },
    /// The browsing data is deleted.
    Cleared,
    /// A page or Firefox asks something, or asks it otherwise.
    Ask(Box<Ask>),
    /// It needs no answer any more.
    Unask(i64),
    /// The page takes the whole screen, or gives it back.
    Fullscreen(bool),
    /// What a list has in it now.
    List(List, Vec<Entry>),
    /// The first rows of the list under its button, as they are now.
    Brief(List, Vec<Entry>),
    /// A list is to be looked at.
    ShowList(List),
    Open {
        url: String,
        how: How,
    },
    /// For the clipboard.
    Copy(String),
    /// A file or an address another app opens.
    Launch(String),
    /// A file to reveal and focus in the default file manager.
    Reveal(String),
    /// Whether a tab's page is a bookmark.
    Starred {
        tab: i64,
        on: bool,
    },
    /// Whether a tab has an eligible video or an active Picture-in-Picture window.
    Pip {
        tab: i64,
        available: bool,
        active: bool,
    },
    /// An extension's popup opened over the page, or closed.
    Popup(bool),
    /// How large a tab's page is, and whether that was asked for just now.
    Zoomed {
        tab: i64,
        percent: u16,
        /// Most websites have that size.
        usual: bool,
        asked: bool,
    },
    /// What a tab's page gets of the screen, the camera or the microphone now.
    Sharing {
        tab: i64,
        what: Option<Sharing>,
    },
    /// What is looked for in a tab's page is there `of` times, and the one
    /// shown is the `at`th.
    Found {
        tab: i64,
        at: i64,
        of: i64,
    },
    /// Something happened: its text and its button, which `Engine::noticed`
    /// tells Firefox of.
    Notice {
        id: i64,
        text: SharedString,
        button: Option<SharedString>,
    },
    /// A finger scrolled a tab's page on, which has the bar go `away`, or
    /// back.
    Scrolled {
        tab: i64,
        away: bool,
    },
    /// A tab's page is drawn at the greater height it was given.
    Grown(i64),
    /// Firefox is gone.
    Stopped,
}

/// One search engine Firefox knows. `url` is present for custom engines added
/// by the user, with `%s` where the search words go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchEngine {
    pub name: SharedString,
    pub url: Option<SharedString>,
}

/// The settings, which Firefox keeps.
pub struct Settings {
    pub engines: Vec<SearchEngine>,
    pub engine: SharedString,
    /// Strict tracking protection.
    pub strict: bool,
    pub https_only: bool,
    /// How large websites are that were given no other size, in percent.
    pub zoom: u64,
    pub version: SharedString,
}

/// What Firefox keeps and we show as a list. See content/lists.js.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Bookmarks,
    History,
    Downloads,
    Passwords,
    Extensions,
}

impl List {
    const ALL: [Self; 5] = [
        Self::Bookmarks,
        Self::History,
        Self::Downloads,
        Self::Passwords,
        Self::Extensions,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Bookmarks => "bookmarks",
            Self::History => "history",
            Self::Downloads => "downloads",
            Self::Passwords => "passwords",
            Self::Extensions => "extensions",
        }
    }

    fn from(name: &Value) -> Option<Self> {
        Self::ALL.into_iter().find(|list| name == list.name())
    }
}

/// A row of a list.
#[derive(Clone, Default)]
pub struct Entry {
    pub id: i64,
    pub title: SharedString,
    pub detail: SharedString,
    pub icon: Option<Icon>,
    /// Its own, in place of that.
    pub picture: Option<Arc<Image>>,
    /// What stands at its end.
    pub end: Option<Icon>,
    /// How far it is, 0 to 1.
    pub progress: Option<f32>,
    /// Over the ones after it, and no row itself.
    pub heading: bool,
}

/// Where the page is blurred, in the screen's pixels. See content/glass.js.
#[derive(Clone, Copy, PartialEq)]
pub struct Pane {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
    pub blur: f32,
    pub dark: bool,
    pub shadow: f32,
    pub shadow_y: f32,
    pub shadow_blur: f32,
    pub shown: f32,
}

/// A website of the history, or a bookmark. See content/suggest.js.
#[derive(Clone)]
pub struct Visited {
    pub url: SharedString,
    pub bookmark: bool,
    /// The bookmark's title, or that of the website's first page, if it is
    /// known.
    pub title: SharedString,
    /// Its name and its icon.
    pub face: Face,
}

/// What a page gets of the device: the most there is to see or hear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sharing {
    Screen,
    Camera,
    Microphone,
}

impl Sharing {
    pub fn face(self) -> (&'static str, Icon) {
        match self {
            Self::Screen => ("Sharing the screen", Icon::Computer),
            Self::Camera => ("Using the camera", Icon::Video),
            Self::Microphone => ("Using the microphone", Icon::Microphone),
        }
    }
}

/// Where an address opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Here,
    NewTab,
    Private,
}

/// A question for the person. See content/asks.js.
#[derive(Clone, Default)]
pub struct Ask {
    pub id: i64,
    /// The tab it is asked at, or none: wherever they are.
    pub tab: Option<i64>,
    pub title: SharedString,
    pub text: SharedString,
    /// One of these. Without buttons a tap on one is the answer.
    pub options: Vec<Choice>,
    pub chosen: Option<i64>,
    pub fields: Vec<Field>,
    /// A day, a time or a color, which is the first of the answer's fields.
    pub pick: Option<Pick>,
    /// It is for the field of the page that is typed in, which keeps the
    /// keyboard.
    pub in_field: bool,
    pub check: Option<(SharedString, bool)>,
    /// The one that agrees is first. One without a label is OK, or Cancel.
    pub buttons: Vec<Option<SharedString>>,
}

impl Ask {
    /// It is only a list.
    pub fn is_plain(&self) -> bool {
        self.title.is_empty() && self.text.is_empty() && self.fields.is_empty()
    }
}

#[derive(Clone, Default)]
pub struct Choice {
    pub label: SharedString,
    /// What it is now, at its end.
    pub detail: SharedString,
    pub value: i64,
    pub icon: Option<Icon>,
    /// Over the ones after it, and no choice itself.
    pub heading: bool,
    /// A horizontal divider between groups, and no choice itself.
    pub separator: bool,
    /// A destructive action tinted with the palette's error color.
    pub danger: bool,
    pub disabled: bool,
}

#[derive(Clone)]
pub struct Field {
    pub label: SharedString,
    pub value: String,
    pub secret: bool,
}

/// What the person said. Neither a button nor an option: they turned away.
pub struct Answer {
    pub button: Option<usize>,
    pub option: Option<i64>,
    pub fields: Vec<String>,
    pub check: bool,
}

/// The one Firefox of all our windows. Its last window closes it.
pub struct Firefox {
    sockets: Sockets,
    phone: bool,
    /// How many windows there were, which numbers them.
    windows: Cell<u64>,
    /// Closed once Firefox is gone.
    running: async_channel::Receiver<()>,
    /// The way to each window that is open.
    engines: RefCell<Vec<Weak<Sender<Value>>>>,
    /// Kept until it is started.
    gone: Cell<Option<async_channel::Sender<()>>>,
}

/// Firefox's window for one of ours. It closes when its socket does.
pub struct Engine {
    requests: Rc<Sender<Value>>,
    /// The name of its window.
    name: String,
    /// Where its previews go.
    previews: PathBuf,
    /// How many were asked for: each has a file of its own.
    preview: Cell<u64>,
}

/// The sockets of this browser, in the session's runtime directory, which is
/// the user's alone.
pub struct Sockets {
    directory: PathBuf,
}

impl Sockets {
    pub fn new() -> io::Result<Self> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR is not set"))?;
        // One browser runs at a time: what is there is a dead one's.
        let directory = PathBuf::from(runtime).join("vector5");
        match std::fs::remove_dir_all(&directory) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        std::fs::create_dir(&directory)?;
        Ok(Self { directory })
    }

    /// The display Firefox opens its window on.
    pub fn display(&self) -> PathBuf {
        self.directory.join("wayland")
    }

    fn control(&self, name: &str) -> PathBuf {
        self.directory.join(name)
    }
}

impl Firefox {
    /// One whose pages are a `phone`'s or a computer's, on the display at
    /// `sockets`.
    pub fn new(sockets: Sockets, phone: bool) -> Self {
        let (gone, running) = async_channel::bounded(1);
        Self {
            sockets,
            phone,
            windows: Cell::new(0),
            running,
            engines: RefCell::default(),
            gone: Cell::new(Some(gone)),
        }
    }

    /// The name of the next window, for its page and its engine.
    pub fn name(&self) -> String {
        let number = self.windows.get() + 1;
        self.windows.set(number);
        format!("{}{number}", crate::page::NAME)
    }

    /// Opens a window of Firefox's, for the web app that starts at `app` if
    /// that is one. The first starts Firefox, and one that is open has it
    /// open the next.
    pub fn open(
        &self,
        name: &str,
        app: Option<&str>,
        events: async_channel::Sender<Event>,
    ) -> io::Result<Engine> {
        let control = self.sockets.control(name);
        let listener = UnixListener::bind(&control)?;
        let window = window(&control, self.phone, app);
        let mut engines = self.engines.borrow_mut();
        engines.retain(|engine| engine.strong_count() > 0);
        match (self.gone.take(), engines.iter().find_map(Weak::upgrade)) {
            (Some(gone), _) => {
                let mut firefox = launch(&self.sockets, &window)?;
                std::thread::Builder::new()
                    .name("firefox".into())
                    .spawn(move || {
                        match firefox.wait() {
                            Ok(status) if status.success() => {}
                            Ok(status) => eprintln!("vector5: Firefox: {status}"),
                            Err(error) => eprintln!("vector5: Firefox: {error}"),
                        }
                        drop(gone);
                    })?;
            }
            (None, Some(other)) => {
                let _ = other.send(json!({ "cmd": "window", "text": window }));
            }
            (None, None) => return Err(io::Error::other("Firefox has stopped")),
        }
        let (requests, wanted) = channel();
        let running = self.running.clone();
        std::thread::Builder::new()
            .name("engine".into())
            .spawn(move || {
                if let Err(error) = talk(listener, wanted, &events, &running) {
                    eprintln!("vector5: Firefox: {error}");
                }
                let _ = events.send_blocking(Event::Stopped);
            })?;
        let requests = Rc::new(requests);
        engines.push(Rc::downgrade(&requests));
        Ok(Engine {
            requests,
            name: name.to_owned(),
            previews: self.sockets.directory.join(format!("{name}-preview")),
            preview: Cell::new(0),
        })
    }

    /// Whether it ran and is gone.
    pub fn stopped(&self) -> bool {
        self.running.is_closed()
    }

    /// Waits until Firefox is gone, which its last window has it go: it writes
    /// its profile down.
    pub async fn gone(&self) {
        let _ = self.running.recv().await;
    }
}

impl Engine {
    /// Opens an address in a tab, or looks the words up. Makes the tab if it
    /// is new.
    pub fn load(&self, tab: &Tab, text: &str) {
        self.send(json!({
            "cmd": "load",
            "tab": tab.id,
            "text": text,
            "private": tab.private,
            "desktop": tab.desktop,
        }));
    }

    /// Its window's name, by which others adopt its tabs.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Makes `tab` of the tab `old` of the window named `from`, which loses
    /// it: its page goes on here as it is.
    pub fn adopt(&self, tab: &Tab, from: &str, old: i64) {
        self.send(json!({
            "cmd": "adopt",
            "tab": tab.id,
            "from": from,
            "old": old,
            "text": tab.url,
            "private": tab.private,
            "desktop": tab.desktop,
        }));
    }

    /// Makes `tab`, which is as the tab `old` is and was.
    pub fn duplicate(&self, tab: &Tab, old: i64) {
        self.send(json!({
            "cmd": "duplicate",
            "tab": tab.id,
            "old": old,
            "text": tab.url,
            "private": tab.private,
            "desktop": tab.desktop,
        }));
    }

    /// Has a tab drawn as a pointer carries it: `Event::Carried`.
    pub fn draw_carried(&self, tab: &Tab, look: &Look, font: &str, scale: f32) {
        let hex = |color: u32| format!("#{color:06x}");
        let icon = tab.icon.as_ref().map(|icon| STANDARD.encode(icon.bytes()));
        self.send(json!({
            "cmd": "dragPicture",
            "tab": tab.id,
            "path": self.picture_path(),
            "scale": scale,
            "across": carried::ACROSS,
            "head": carried::HEAD,
            "high": carried::HIGH,
            "radius": carried::RADIUS,
            "name": tab.name().as_ref(),
            "icon": icon,
            "font": font,
            "back": hex(look.palette.raised),
            "fore": hex(look.palette.foreground),
            "line": hex(look.palette.separator),
        }));
    }

    /// A file of its own for one more picture.
    fn picture_path(&self) -> PathBuf {
        let number = self.preview.get();
        self.preview.set(number + 1);
        self.previews.with_added_extension(number.to_string())
    }

    /// Has a tab ask for the pages of a computer, or of a phone.
    pub fn desktop(&self, tab: i64, on: bool) {
        self.send(json!({ "cmd": "desktop", "tab": tab, "value": on }));
    }

    /// Offers what can be done with the address of a tab's page.
    pub fn share(&self, tab: i64) {
        self.send(json!({ "cmd": "share", "tab": tab }));
    }

    /// Finds `text` in a tab's page: `Event::Found`. Again with the same text
    /// goes on to the next, or the one before. No text ends it.
    pub fn find(&self, tab: i64, text: &str, before: bool) {
        self.send(json!({ "cmd": "find", "tab": tab, "text": text, "before": before }));
    }

    /// The tab on screen, or none; the others rest.
    pub fn select(&self, tab: Option<i64>) {
        self.send(json!({ "cmd": "select", "tab": tab }));
    }

    pub fn close(&self, tab: i64) {
        self.send(json!({ "cmd": "close", "tab": tab }));
    }

    pub fn back(&self, tab: i64) {
        self.send(json!({ "cmd": "back", "tab": tab }));
    }

    pub fn forward(&self, tab: i64) {
        self.send(json!({ "cmd": "forward", "tab": tab }));
    }

    /// Asks for `Event::Preview`, at `scale` of the screen's resolution.
    pub fn preview(&self, tab: i64, scale: f32) {
        let path = self.picture_path();
        self.send(json!({ "cmd": "preview", "tab": tab, "path": path, "scale": scale }));
    }

    /// Has the page blurred where a menu's glass is over it, or no longer.
    pub fn glass(&self, name: &str, pane: Option<&Pane>) {
        let pane = pane.map(|pane| {
            json!({
                "x": pane.x,
                "y": pane.y,
                "width": pane.width,
                "height": pane.height,
                "radius": pane.radius,
                "blur": pane.blur,
                "dark": pane.dark,
                "shadow": pane.shadow,
                "shadowY": pane.shadow_y,
                "shadowBlur": pane.shadow_blur,
                "shown": pane.shown,
            })
        });
        self.send(json!({ "cmd": "glass", "name": name, "pane": pane }));
    }

    /// Clicks the page with the right button, at a point of it in the screen's
    /// pixels.
    pub fn press(&self, x: f32, y: f32) {
        self.send(json!({ "cmd": "press", "x": x, "y": y }));
    }

    /// Makes a tab's page a step larger or smaller, or as it is.
    pub fn zoom(&self, tab: i64, by: i32) {
        self.send(json!({ "cmd": "zoom", "tab": tab, "value": by }));
    }

    pub fn reload(&self, tab: i64) {
        self.send(json!({ "cmd": "reload", "tab": tab }));
    }

    pub fn stop(&self, tab: i64) {
        self.send(json!({ "cmd": "stop", "tab": tab }));
    }

    /// Asks for `Event::Settings`.
    pub fn ask_settings(&self) {
        self.send(json!({ "cmd": "settings" }));
    }

    /// Changes a setting; the settings come back as they are then.
    pub fn set(&self, name: &str, value: impl Into<Value>) {
        self.send(json!({ "cmd": "set", "name": name, "value": value.into() }));
    }

    /// Adds a custom search engine and makes it the default; the settings come
    /// back as they are then.
    pub fn add_engine(&self, name: &str, url: &str) {
        self.send(json!({ "cmd": "addEngine", "name": name, "url": url }));
    }

    /// Updates an existing custom search engine; the settings come back as they
    /// are then.
    pub fn edit_engine(&self, was: &str, name: &str, url: &str) {
        self.send(json!({ "cmd": "editEngine", "was": was, "name": name, "url": url }));
    }

    /// Removes a custom search engine; the settings come back as they are then.
    pub fn remove_engine(&self, name: &str) {
        self.send(json!({ "cmd": "removeEngine", "name": name }));
    }

    /// Follows the first rows of a list, so many of them: `Event::Brief`. None is
    /// followed after 0.
    pub fn brief(&self, list: Option<List>, most: usize) {
        self.send(json!({ "cmd": "brief", "list": list.map(List::name), "most": most }));
    }

    /// A tap on one of those, as `row`.
    pub fn brief_row(&self, id: i64, end: bool) {
        let action = if end { "end" } else { "open" };
        self.send(json!({ "cmd": "row", "id": id, "action": action, "brief": true }));
    }

    /// Shows a list with `text` in its rows, and follows it: `Event::List`.
    /// None is followed after `None`.
    pub fn list(&self, list: Option<List>, text: &str) {
        self.send(json!({ "cmd": "list", "list": list.map(List::name), "text": text }));
    }

    /// Asks for the visited websites and the bookmarks that go with `text`:
    /// `Event::Suggested`.
    pub fn suggest(&self, text: &str) {
        self.send(json!({ "cmd": "suggest", "text": text }));
    }

    /// Asks whether to take a website out of the history.
    pub fn forget(&self, host: &str) {
        self.send(json!({ "cmd": "forget", "text": host }));
    }

    /// Has a site's icon looked for: `Event::SiteIcon`.
    pub fn site_icon(&self, url: &str) {
        self.send(json!({ "cmd": "siteIcon", "text": url }));
    }

    /// Asks what a tab's page is called as a web app, under `title`:
    /// `Event::WebApp`.
    pub fn web_app(&self, tab: i64, title: &str) {
        self.send(json!({ "cmd": "webApp", "tab": tab, "text": title }));
    }

    /// A tap on a row of the list, or on what is at its end.
    pub fn row(&self, id: i64, end: bool) {
        let action = if end { "end" } else { "open" };
        self.send(json!({ "cmd": "row", "id": id, "action": action }));
    }

    /// Shows what there is to know and to decide about a tab's website.
    pub fn site(&self, tab: i64) {
        self.send(json!({ "cmd": "site", "tab": tab }));
    }

    /// Makes a tab's page a bookmark, or none any more.
    pub fn star(&self, tab: i64) {
        self.send(json!({ "cmd": "star", "tab": tab }));
    }

    /// A notice's button.
    pub fn noticed(&self, id: i64) {
        self.send(json!({ "cmd": "noticed", "id": id }));
    }

    /// Nobody looks at the browser: the system shows the notice.
    pub fn alert(&self, id: i64) {
        self.send(json!({ "cmd": "alert", "id": id }));
    }

    /// A tab is closed for now, or is not after all.
    pub fn hold(&self, tab: i64, on: bool) {
        self.send(json!({ "cmd": "hold", "tab": tab, "value": on }));
    }

    /// Has the page give the screen back.
    pub fn leave_fullscreen(&self) {
        self.send(json!({ "cmd": "leaveFullscreen" }));
    }

    /// Toggles Picture-in-Picture for a tab's video.
    pub fn pip(&self, tab: i64) {
        self.send(json!({ "cmd": "pip", "tab": tab }));
    }

    /// Closes the open extension popup, if any.
    pub fn close_popup(&self) {
        self.send(json!({ "cmd": "closePopup" }));
    }

    pub fn answer(&self, id: i64, answer: Answer) {
        self.send(json!({
            "cmd": "answer",
            "id": id,
            "button": answer.button,
            "option": answer.option,
            "fields": answer.fields,
            "check": answer.check,
        }));
    }

    /// Deletes cookies, site data, caches and history.
    pub fn clear(&self) {
        self.send(json!({ "cmd": "clear" }));
    }

    fn send(&self, request: Value) {
        // Held until Firefox is there; lost only when it is gone, which the
        // browser is told of.
        let _ = self.requests.send(request);
    }
}

/// Our Firefox, beside this program: `firefox/firefox`.
fn program() -> io::Result<PathBuf> {
    let browser = std::env::current_exe()?;
    Ok(browser
        .parent()
        .unwrap_or(Path::new("/"))
        .join("firefox/firefox"))
}

/// `text` as a part of an address.
fn encoded(text: &[u8]) -> String {
    text.iter()
        .map(|byte| match byte {
            b'/' | b'-' | b'.' | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => {
                char::from(*byte).into()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// The window of ours that Firefox opens. See content/window.js.
fn window(control: &Path, phone: bool, app: Option<&str>) -> String {
    let control = encoded(control.as_os_str().as_encoded_bytes());
    let phone = if phone { "&phone" } else { "" };
    let app = app.map_or(String::new(), |url| {
        format!("&app={}", encoded(url.as_bytes()))
    });
    format!("chrome://denial/content/window.xhtml?control={control}{phone}{app}")
}

fn launch(sockets: &Sockets, window: &str) -> io::Result<Child> {
    let profile = data_directory()?.join("profile");
    std::fs::create_dir_all(&profile)?;
    let program = program()?;
    let mut command = Command::new(&program);
    // Firefox keeps what it made of its scripts until its version changes.
    // Ours are among them, and change without it. When the file was put there
    // tells: its own date is the commit's, also for a build of changes to it.
    let scripts = std::fs::metadata(program.with_file_name("browser/omni.ja"))?
        .ctime()
        .to_string();
    let known = profile.join("denial-scripts");
    if std::fs::read_to_string(&known).ok().as_ref() != Some(&scripts) {
        command.arg("--purgecaches");
        std::fs::write(&known, scripts)?;
    }
    command
        .arg("--no-remote")
        // Its question about a profile from a newer Firefox could not be seen.
        .arg("--allow-downgrade")
        .arg("--profile")
        .arg(profile)
        .arg("--chrome")
        .arg(window);
    command
        .env("WAYLAND_DISPLAY", sockets.display())
        .env("GDK_BACKEND", "wayland")
        // Firefox's own go-between, for compositors that stall: ours is one
        // already.
        .env("MOZ_DISABLE_WAYLAND_PROXY", "1")
        // Mozilla is not told of what goes wrong in a Firefox we changed.
        .env("MOZ_CRASHREPORTER_DISABLE", "1")
        // Do not connect to AT-SPI2 / load ATK bridge libraries when unneeded.
        .env("NO_AT_BRIDGE", "1")
        .env_remove("DISPLAY")
        .env_remove("XDG_ACTIVATION_TOKEN")
        .env_remove("DESKTOP_STARTUP_ID")
        .spawn()
        .map_err(|error| io::Error::other(format!("{}: {error}", program.display())))
}

fn talk(
    listener: UnixListener,
    wanted: Receiver<Value>,
    events: &async_channel::Sender<Event>,
    running: &async_channel::Receiver<()>,
) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error),
        }
        if running.is_closed() {
            return Err(io::Error::other("left before it was ready"));
        }
        let wait = rustix::event::Timespec {
            tv_sec: 0,
            tv_nsec: 100_000_000,
        };
        let mut fds = [rustix::event::PollFd::new(
            &listener,
            rustix::event::PollFlags::IN,
        )];
        rustix::event::poll(&mut fds, Some(&wait))?;
    };
    stream.set_nonblocking(false)?;
    let mut output = stream.try_clone()?;
    std::thread::Builder::new()
        .name("engine-out".into())
        .spawn(move || {
            for request in wanted {
                if writeln!(output, "{request}").is_err() {
                    return;
                }
            }
            // Our window is closing.
            let _ = output.shutdown(std::net::Shutdown::Both);
        })?;
    for line in BufReader::new(stream).lines() {
        let Some(event) = parse(&line?) else {
            continue;
        };
        if events.send_blocking(event).is_err() {
            break;
        }
    }
    Ok(())
}

fn parse(line: &str) -> Option<Event> {
    let value: Value = serde_json::from_str(line).ok()?;
    let tab = || value["tab"].as_i64();
    let text = |name: &str| Some(value[name].as_str()?.to_owned());
    let on = |name: &str| value[name].as_bool();
    Some(match value["event"].as_str()? {
        "location" => Event::Location {
            tab: tab()?,
            url: text("url")?,
            site: text("site"),
            outside: value["outside"] == true,
            back: on("back")?,
            forward: on("forward")?,
        },
        "preview" => Event::Preview {
            tab: tab()?,
            path: text("path")?.into(),
            width: value["width"].as_u64()?.try_into().ok()?,
            height: value["height"].as_u64()?.try_into().ok()?,
        },
        "dragPicture" => Event::Carried {
            tab: tab()?,
            path: text("path")?.into(),
            width: value["width"].as_u64()?.try_into().ok()?,
            height: value["height"].as_u64()?.try_into().ok()?,
        },
        "title" => Event::Title {
            tab: tab()?,
            title: text("title")?,
        },
        "loading" => Event::Loading {
            tab: tab()?,
            on: on("on")?,
        },
        "icon" => Event::Icon {
            tab: tab()?,
            png: STANDARD.decode(value["png"].as_str()?).ok()?,
        },
        "shown" => Event::Shown(tab()?),
        "scrolled" => Event::Scrolled {
            tab: tab()?,
            away: on("away")?,
        },
        "grown" => Event::Grown(tab()?),
        "opened" => Event::Opened {
            tab: tab()?,
            from: value["from"].as_i64(),
            popup: value["popup"] == true,
            behind: value["behind"] == true,
        },
        "front" => Event::Front(tab()?),
        "closed" => Event::Closed(tab()?),
        "gone" => Event::Gone(tab()?),
        "settings" => Event::Settings(Settings {
            engines: value["engines"]
                .as_array()?
                .iter()
                .filter_map(|engine| {
                    if let Some(name) = engine.as_str() {
                        Some(SearchEngine {
                            name: name.to_owned().into(),
                            url: None,
                        })
                    } else {
                        Some(SearchEngine {
                            name: engine["name"].as_str()?.to_owned().into(),
                            url: engine["url"].as_str().map(|url| url.to_owned().into()),
                        })
                    }
                })
                .collect(),
            engine: text("engine")?.into(),
            strict: on("strict")?,
            https_only: on("httpsOnly")?,
            zoom: value["zoom"].as_u64()?,
            version: text("version")?.into(),
        }),
        "searched" => Event::Searched(text("text")?),
        "suggested" => Event::Suggested(
            text("text")?,
            value["sites"]
                .as_array()?
                .iter()
                .map(parse_visited)
                .collect(),
        ),
        "siteIcon" => Event::SiteIcon {
            url: text("url")?,
            png: STANDARD.decode(value["png"].as_str()?).ok()?,
            inset: on("inset")?,
        },
        "webApp" => Event::WebApp {
            name: text("name")?,
            url: text("url")?,
            png: STANDARD.decode(value["png"].as_str()?).ok()?,
        },
        "cleared" => Event::Cleared,
        "ask" => Event::Ask(Box::new(parse_ask(&value)?)),
        "fullscreen" => Event::Fullscreen(on("on")?),
        "unask" => Event::Unask(value["id"].as_i64()?),
        "list" => Event::List(
            List::from(&value["list"])?,
            value["rows"].as_array()?.iter().map(parse_entry).collect(),
        ),
        "brief" => Event::Brief(
            List::from(&value["list"])?,
            value["rows"].as_array()?.iter().map(parse_entry).collect(),
        ),
        "show" => Event::ShowList(List::from(&value["list"])?),
        "open" => Event::Open {
            url: text("url")?,
            how: match value["how"].as_str()? {
                "new" => How::NewTab,
                "private" => How::Private,
                _ => How::Here,
            },
        },
        "copy" => Event::Copy(text("text")?),
        "launch" => Event::Launch(text("what")?),
        "reveal" => Event::Reveal(text("path")?),
        "starred" => Event::Starred {
            tab: tab()?,
            on: on("on")?,
        },
        "pip" => Event::Pip {
            tab: tab()?,
            available: on("available")?,
            active: on("active")?,
        },
        "popup" => Event::Popup(on("open")?),
        "zoom" => Event::Zoomed {
            tab: tab()?,
            percent: value["percent"].as_u64()?.try_into().ok()?,
            usual: on("usual")?,
            asked: on("asked")?,
        },
        "sharing" => Event::Sharing {
            tab: tab()?,
            what: match value["what"].as_str() {
                Some("screen") => Some(Sharing::Screen),
                Some("camera") => Some(Sharing::Camera),
                Some(_) => Some(Sharing::Microphone),
                None => None,
            },
        },
        "found" => Event::Found {
            tab: tab()?,
            at: value["at"].as_i64()?,
            of: value["of"].as_i64()?,
        },
        "notice" => Event::Notice {
            id: value["id"].as_i64()?,
            text: text("text")?.into(),
            button: text("button").map(SharedString::from),
        },
        _ => return None,
    })
}

fn shared(value: &Value) -> SharedString {
    value.as_str().unwrap_or_default().to_owned().into()
}

fn parse_png(png: &Value) -> Option<Vec<u8>> {
    STANDARD.decode(png.as_str()?).ok()
}

fn parse_visited(site: &Value) -> Visited {
    let png = parse_png(&site["png"]);
    Visited {
        url: shared(&site["url"]),
        bookmark: site["bookmark"] == true,
        title: shared(&site["title"]),
        face: Face {
            host: shared(&site["host"]),
            icon: png.map(site_icon),
            ..Face::default()
        },
    }
}

/// The icons by the names Firefox's side has for them.
fn parse_icon(name: &Value) -> Option<Icon> {
    Some(match name.as_str()? {
        "back" => Icon::Back,
        "bell" => Icon::Bell,
        "block" => Icon::Block,
        "camera" => Icon::Video,
        "close" => Icon::Close,
        "copy" => Icon::Copy,
        "cut" => Icon::Cut,
        "delete" => Icon::Delete,
        "extension" => Icon::Extension,
        "file" => Icon::File,
        "folder" => Icon::Folder,
        "list" => Icon::List,
        "location" => Icon::Location,
        "microphone" => Icon::Microphone,
        "paste" => Icon::Paste,
        "forward" => Icon::Chevron,
        "image" => Icon::Photos,
        "key" => Icon::Key,
        "message" => Icon::Message,
        "more" => Icon::More,
        "site" => Icon::Language,
        "person" => Icon::Person,
        "pip" => Icon::PictureInPicture,
        "plus" => Icon::Plus,
        "power" => Icon::Power,
        "private" => Icon::Private,
        "recent" => Icon::Recent,
        "rename" => Icon::New,
        "search" => Icon::Search,
        "retry" => Icon::Retry,
        "save" => Icon::Update,
        "screen" => Icon::Computer,
        "send" => Icon::Send,
        "settings" => Icon::Settings,
        "share" => Icon::Share,
        "shield" => Icon::Shield,
        "speaker" => Icon::Speaker,
        "star" => Icon::Star,
        "window" => Icon::ExternalLink,
        _ => return None,
    })
}

fn parse_entry(row: &Value) -> Entry {
    Entry {
        id: row["id"].as_i64().unwrap_or(-1),
        title: shared(&row["title"]),
        detail: shared(&row["detail"]),
        icon: parse_icon(&row["icon"]),
        picture: parse_png(&row["png"]).map(site_icon),
        end: parse_icon(&row["end"]),
        progress: row["progress"].as_f64().map(|at| at as f32),
        heading: row["heading"] == true,
    }
}

fn parse_ask(value: &Value) -> Option<Ask> {
    let text = shared;
    let list = |name: &str| value[name].as_array().into_iter().flatten();
    Some(Ask {
        id: value["id"].as_i64()?,
        tab: value["tab"].as_i64(),
        title: text(&value["title"]),
        text: text(&value["text"]),
        options: list("options")
            .map(|option| Choice {
                label: text(&option["label"]),
                detail: text(&option["detail"]),
                value: option["value"].as_i64().unwrap_or(-1),
                icon: parse_icon(&option["icon"]),
                heading: option["heading"] == true,
                separator: option["separator"] == true,
                danger: option["danger"] == true,
                disabled: option["disabled"] == true,
            })
            .collect(),
        chosen: value["chosen"].as_i64(),
        fields: list("fields")
            .map(|field| Field {
                label: text(&field["label"]),
                value: field["value"].as_str().unwrap_or_default().to_owned(),
                secret: field["secret"] == true,
            })
            .collect(),
        in_field: value["inField"] == true,
        pick: value["pick"].is_object().then(|| {
            let pick = &value["pick"];
            let names = |name: &str| pick[name].as_array().into_iter().flatten().map(shared);
            Pick {
                value: pick["value"].as_str().unwrap_or_default().to_owned(),
                date: pick["date"] == true,
                time: pick["time"] == true,
                min: pick["min"].as_str().and_then(parse_day),
                max: pick["max"].as_str().and_then(parse_day),
                months: names("months").collect(),
                weekdays: names("weekdays").collect(),
                first: pick["first"].as_i64().unwrap_or(0),
            }
        }),
        check: value["check"]
            .is_object()
            .then(|| (text(&value["check"]["label"]), value["check"]["on"] == true)),
        buttons: list("buttons")
            .map(|button| button.as_str().map(|label| label.to_owned().into()))
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firefox_opens_our_window() {
        let window = |path: &str, phone| window(Path::new(path), phone, None);
        let ours = "chrome://denial/content/window.xhtml?control=";
        assert_eq!(window("/run/a-b/c", false), format!("{ours}/run/a-b/c"));
        assert_eq!(window("/a b&", true), format!("{ours}/a%20b%26&phone"));
        assert_eq!(
            super::window(Path::new("/c"), true, Some("https://a.b/?c=d&e")),
            format!("{ours}/c&phone&app=https%3A//a.b/%3Fc%3Dd%26e")
        );
    }

    #[test]
    fn reads_what_firefox_says() {
        assert!(matches!(
            parse(r#"{"event":"location","tab":1,"url":"https://a.b/","back":true,"forward":false}"#),
            Some(Event::Location { tab: 1, url, back: true, forward: false, site: None, outside: false }) if url == "https://a.b/"
        ));
        assert!(matches!(
            parse(r#"{"event":"opened","tab":-1,"from":null}"#),
            Some(Event::Opened {
                tab: -1,
                from: None,
                popup: false,
                behind: false
            })
        ));
        assert!(matches!(
            parse(
                r#"{"event":"settings","engines":["A",{"name":"B","url":"https://b.c/?q=%s"}],
                "engine":"B","strict":false,"httpsOnly":true,"zoom":110,"version":"1.0"}"#
            ),
            Some(Event::Settings(Settings { engines, engine, https_only: true, zoom: 110, .. }))
                if engines.len() == 2
                    && engines[0].name == "A"
                    && engines[0].url.is_none()
                    && engines[1].name == "B"
                    && engines[1].url.as_deref() == Some("https://b.c/?q=%s")
                    && engine == "B"
        ));
        assert!(matches!(
            parse(
                r#"{"event":"ask","id":4,"tab":1,"title":"a.b","text":"Sure?","chosen":null,
                "options":[{"label":"One","value":0}],"buttons":[null,"No"],
                "fields":[{"label":"Password","value":"","secret":true}],
                "check":{"label":"Again","on":true}}"#
            ),
            Some(Event::Ask(ask))
                if ask.id == 4 && ask.tab == Some(1) && ask.options.len() == 1
                    && ask.chosen.is_none() && ask.fields[0].secret
                    && ask.check.as_ref().is_some_and(|(_, on)| *on)
                    && ask.buttons[0].is_none() && ask.buttons[1].as_deref() == Some("No")
        ));
        assert!(matches!(
            parse(
                r#"{"event":"list","list":"history","rows":[{"id":0,"title":"Today","heading":true},
                {"id":1,"title":"A","detail":"a.b","icon":"recent","end":"close"}]}"#
            ),
            Some(Event::List(List::History, rows))
                if rows[0].heading && rows[1].end == Some(Icon::Close)
        ));
        assert!(matches!(
            parse(r#"{"event":"icon","tab":2,"png":"AQID"}"#),
            Some(Event::Icon { tab: 2, png }) if png == [1, 2, 3]
        ));
        assert!(matches!(
            parse(r#"{"event":"pip","tab":3,"available":true,"active":false}"#),
            Some(Event::Pip {
                tab: 3,
                available: true,
                active: false
            })
        ));
        assert!(matches!(
            parse(r#"{"event":"popup","open":true}"#),
            Some(Event::Popup(true))
        ));
        assert!(matches!(
            parse(r#"{"event":"reveal","path":"/tmp/a.png"}"#),
            Some(Event::Reveal(path)) if path == "/tmp/a.png"
        ));
        assert!(matches!(
            parse(
                r#"{"event":"ask","id":5,"tab":null,"options":[
                {"label":"Show in File Manager","icon":"folder","value":0},
                {"separator":true,"value":-1},
                {"label":"Delete the file","icon":"delete","danger":true,"value":2}]}"#
            ),
            Some(Event::Ask(ask))
                if ask.options.len() == 3
                    && ask.options[0].icon == Some(Icon::Folder)
                    && ask.options[1].separator
                    && ask.options[2].danger
        ));
        assert!(parse(r#"{"event":"loading","on":false}"#).is_none());
        assert!(parse("nonsense").is_none());
    }
}
