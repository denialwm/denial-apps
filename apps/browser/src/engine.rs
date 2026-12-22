//! The Firefox that draws the pages: started with the browser, told what to
//! open over a Unix socket, one JSON object per line each way. The other end
//! is browser/denial/content/window.js in our Firefox.

use std::cell::Cell;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::{Receiver, Sender, channel};

use denial_look_gpui::Icon;
use gpui::SharedString;
use serde_json::{Value, json};

use crate::tabs::data_directory;

/// What Firefox says of its tabs.
pub enum Event {
    Location {
        tab: i64,
        url: String,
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
    /// The selected tab can be seen.
    Shown(i64),
    /// A page opened a tab of its own.
    Opened {
        tab: i64,
        from: Option<i64>,
    },
    /// A page closed its tab.
    Closed(i64),
    /// A tab's process died: its page has to load again.
    Gone(i64),
    Settings(Settings),
    /// What was typed is no address: this was searched for.
    Searched(String),
    /// The browsing data is deleted.
    Cleared,
    /// A page or Firefox asks something, or asks it otherwise.
    Ask(Ask),
    /// It needs no answer any more.
    Unask(i64),
    /// The page takes the whole screen, or gives it back.
    Fullscreen(bool),
    /// Firefox is gone.
    Stopped,
}

/// The settings, which Firefox keeps.
pub struct Settings {
    pub engines: Vec<SharedString>,
    pub engine: SharedString,
    /// Strict tracking protection.
    pub strict: bool,
    pub https_only: bool,
    pub version: SharedString,
}

/// A question for the person, at a tab. See content/asks.js.
#[derive(Clone, Default)]
pub struct Ask {
    pub id: i64,
    pub tab: i64,
    pub title: SharedString,
    pub text: SharedString,
    /// One of these. Without buttons a tap on one is the answer.
    pub options: Vec<Choice>,
    pub chosen: Option<i64>,
    pub fields: Vec<Field>,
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
    pub value: i64,
    pub icon: Option<Icon>,
    /// Over the ones after it, and no choice itself.
    pub heading: bool,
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

/// Closing it closes Firefox: it leaves when its socket does.
pub struct Engine {
    requests: Sender<Value>,
    directory: PathBuf,
    /// How many previews were asked for: each has a file of its own.
    previews: Cell<u64>,
    /// Closed once Firefox is gone.
    running: async_channel::Receiver<()>,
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
        let directory = PathBuf::from(runtime).join("denial-browser");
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

    fn control(&self) -> PathBuf {
        self.directory.join("control")
    }
}

impl Engine {
    /// Starts Firefox on the display at `sockets`, its pages at `density`
    /// device pixels per CSS pixel, or Firefox's own choice.
    pub fn start(
        sockets: &Sockets,
        density: Option<f32>,
        events: async_channel::Sender<Event>,
    ) -> io::Result<Self> {
        let listener = UnixListener::bind(sockets.control())?;
        let firefox = launch(sockets, density)?;
        let (requests, wanted) = channel();
        let (gone, running) = async_channel::bounded(1);
        std::thread::Builder::new()
            .name("engine".into())
            .spawn(move || {
                if let Err(error) = talk(listener, wanted, &events, firefox) {
                    eprintln!("browser: Firefox: {error}");
                }
                let _ = events.send_blocking(Event::Stopped);
                drop(gone);
            })?;
        Ok(Self {
            requests,
            directory: sockets.directory.clone(),
            previews: Cell::new(0),
            running,
        })
    }

    /// Has Firefox leave, and waits until it has: it writes its profile down.
    pub async fn leave(self) {
        let Self {
            requests, running, ..
        } = self;
        // It leaves as the socket closes, which this does.
        drop(requests);
        let _ = running.recv().await;
    }

    /// Opens an address in a tab, or looks the words up. Makes the tab if it
    /// is new.
    pub fn load(&self, tab: i64, text: &str) {
        self.send(json!({ "cmd": "load", "tab": tab, "text": text }));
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
        let number = self.previews.get();
        self.previews.set(number + 1);
        let path = self.directory.join(format!("preview-{number}"));
        self.send(json!({ "cmd": "preview", "tab": tab, "path": path, "scale": scale }));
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

    /// Has the page give the screen back.
    pub fn leave_fullscreen(&self) {
        self.send(json!({ "cmd": "leaveFullscreen" }));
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

fn launch(sockets: &Sockets, density: Option<f32>) -> io::Result<Child> {
    let profile = data_directory()?.join("profile");
    std::fs::create_dir_all(&profile)?;
    let program = program()?;
    let mut command = Command::new(&program);
    command
        .arg("--no-remote")
        .arg("--profile")
        .arg(profile)
        .arg("--denial")
        .arg(sockets.control());
    if let Some(density) = density {
        command.arg("--denial-density").arg(density.to_string());
    }
    command
        .env("WAYLAND_DISPLAY", sockets.display())
        .env("GDK_BACKEND", "wayland")
        // Firefox's own go-between, for compositors that stall: ours is one
        // already.
        .env("MOZ_DISABLE_WAYLAND_PROXY", "1")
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
    mut firefox: Child,
) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error),
        }
        if let Some(status) = firefox.try_wait()? {
            return Err(io::Error::other(format!(
                "left before it was ready: {status}"
            )));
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
            // The browser is closing.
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
    let _ = firefox.wait();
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
            back: on("back")?,
            forward: on("forward")?,
        },
        "preview" => Event::Preview {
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
        "shown" => Event::Shown(tab()?),
        "opened" => Event::Opened {
            tab: tab()?,
            from: value["from"].as_i64(),
        },
        "closed" => Event::Closed(tab()?),
        "gone" => Event::Gone(tab()?),
        "settings" => Event::Settings(Settings {
            engines: value["engines"]
                .as_array()?
                .iter()
                .filter_map(|engine| Some(engine.as_str()?.to_owned().into()))
                .collect(),
            engine: text("engine")?.into(),
            strict: on("strict")?,
            https_only: on("httpsOnly")?,
            version: text("version")?.into(),
        }),
        "searched" => Event::Searched(text("text")?),
        "cleared" => Event::Cleared,
        "ask" => Event::Ask(parse_ask(&value)?),
        "fullscreen" => Event::Fullscreen(on("on")?),
        "unask" => Event::Unask(value["id"].as_i64()?),
        _ => return None,
    })
}

fn parse_ask(value: &Value) -> Option<Ask> {
    let text = |value: &Value| SharedString::from(value.as_str().unwrap_or_default().to_owned());
    let list = |name: &str| value[name].as_array().into_iter().flatten();
    Some(Ask {
        id: value["id"].as_i64()?,
        tab: value["tab"].as_i64()?,
        title: text(&value["title"]),
        text: text(&value["text"]),
        options: list("options")
            .map(|option| Choice {
                label: text(&option["label"]),
                value: option["value"].as_i64().unwrap_or(-1),
                icon: None,
                heading: option["heading"] == true,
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
    fn reads_what_firefox_says() {
        assert!(matches!(
            parse(r#"{"event":"location","tab":1,"url":"https://a.b/","back":true,"forward":false}"#),
            Some(Event::Location { tab: 1, url, back: true, forward: false }) if url == "https://a.b/"
        ));
        assert!(matches!(
            parse(r#"{"event":"opened","tab":-1,"from":null}"#),
            Some(Event::Opened {
                tab: -1,
                from: None
            })
        ));
        assert!(matches!(
            parse(
                r#"{"event":"settings","engines":["A","B"],"engine":"B","strict":false,
                "httpsOnly":true,"version":"1.0"}"#
            ),
            Some(Event::Settings(Settings { engines, engine, https_only: true, .. }))
                if engines.len() == 2 && engine == "B"
        ));
        assert!(matches!(
            parse(
                r#"{"event":"ask","id":4,"tab":1,"title":"a.b","text":"Sure?","chosen":null,
                "options":[{"label":"One","value":0}],"buttons":[null,"No"],
                "fields":[{"label":"Password","value":"","secret":true}],
                "check":{"label":"Again","on":true}}"#
            ),
            Some(Event::Ask(Ask { id: 4, tab: 1, options, chosen: None, fields, check: Some((_, true)), buttons, .. }))
                if options.len() == 1 && fields[0].secret && buttons[0].is_none()
                    && buttons[1].as_deref() == Some("No")
        ));
        assert!(parse(r#"{"event":"loading","on":false}"#).is_none());
        assert!(parse("nonsense").is_none());
    }
}
