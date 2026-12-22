//! The Firefox that draws the pages: started with the browser, told what to
//! open over a Unix socket, one JSON object per line each way. The other end
//! is browser/denial/content/window.js in our Firefox.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::{Receiver, Sender, channel};

use serde_json::{Value, json};

/// What Firefox says of its page.
pub enum Event {
    Location {
        url: String,
        back: bool,
    },
    Loading(bool),
    /// Firefox is gone.
    Closed,
}

/// Closing it closes Firefox: it leaves when its socket does.
pub struct Engine {
    requests: Sender<Value>,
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
        std::thread::Builder::new()
            .name("engine".into())
            .spawn(move || {
                if let Err(error) = talk(listener, wanted, &events, firefox) {
                    eprintln!("browser: Firefox: {error}");
                }
                let _ = events.send_blocking(Event::Closed);
            })?;
        Ok(Self { requests })
    }

    /// Opens an address, or looks the words up.
    pub fn load(&self, text: &str) {
        self.send(json!({ "cmd": "load", "text": text }));
    }

    pub fn back(&self) {
        self.send(json!({ "cmd": "back" }));
    }

    pub fn reload(&self) {
        self.send(json!({ "cmd": "reload" }));
    }

    pub fn stop(&self) {
        self.send(json!({ "cmd": "stop" }));
    }

    /// Whether the page is on screen; one that is not rests.
    pub fn active(&self, on: bool) {
        self.send(json!({ "cmd": "active", "on": on }));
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
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))
        .ok_or_else(|| io::Error::other("HOME is not set"))?;
    let profile = data.join("denial-browser/profile");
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
    match value["event"].as_str()? {
        "location" => Some(Event::Location {
            url: value["url"].as_str()?.to_owned(),
            back: value["back"].as_bool()?,
        }),
        "loading" => Some(Event::Loading(value["on"].as_bool()?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_firefox_says() {
        assert!(matches!(
            parse(r#"{"event":"location","url":"https://a.b/","back":true}"#),
            Some(Event::Location { url, back: true }) if url == "https://a.b/"
        ));
        assert!(matches!(
            parse(r#"{"event":"loading","on":false}"#),
            Some(Event::Loading(false))
        ));
        assert!(parse(r#"{"event":"title","title":"x"}"#).is_none());
        assert!(parse("nonsense").is_none());
    }
}
