mod alive;
mod app_view;
mod browser;
mod carried;
mod closed;
mod default;
mod engine;
mod find;
mod hero;
mod home;
mod hover;
mod instance;
mod lists;
mod menu;
mod notice;
mod page;
mod picker;
mod preview;
mod searches;
mod settings_view;
mod sheet;
mod shortcuts;
mod shuffle;
mod sites;
mod slide;
mod smooth;
mod strip;
mod tabs;
mod tabs_view;
mod tray;
mod web_app;
mod wide;
mod windows;
mod words;

use std::time::{Duration, Instant};

use futures_lite::future;
use gpui::{App, KeyBinding, QuitMode};
use gpui_platform::application;
use zbus::fdo::RequestNameFlags;

use crate::browser::{Back, Escape};
use crate::instance::{InstanceProxy, Opener, Request};
use crate::windows::Windows;

/// How long a browser that is quitting may hold up the next one.
const QUITS_WITHIN: Duration = Duration::from_secs(6);

fn main() {
    let first = match std::env::args().nth(1) {
        Some(argument) => match argument.strip_prefix("--remove-app=") {
            Some(id) => {
                if let Err(error) = web_app::remove(id) {
                    eprintln!("vector5: removing the web app {id}: {error}");
                }
                return;
            }
            None => request(argument),
        },
        None => Request::default(),
    };
    denial_look::words::register_chinese(words::CHINESE);
    let (opener, opens) = async_channel::unbounded();
    let start = Instant::now();
    // The bus name is held for as long as this connection lives.
    let bus = loop {
        match future::block_on(claim(opener.clone())) {
            Ok(bus) => break Some(bus),
            Err(zbus::Error::NameTaken) => match forward(&first) {
                Ok(()) => return,
                // It is quitting, and its Firefox still has the profile.
                Err(_) if start.elapsed() < QUITS_WITHIN => {
                    std::thread::sleep(Duration::from_millis(30));
                }
                Err(error) => {
                    return eprintln!("vector5: opening in the running Vector5: {error}");
                }
            },
            Err(error) => {
                eprintln!("vector5: session bus: {error}");
                break None;
            }
        }
    };
    // An old one that still runs has its Firefox writing there.
    if let Some(bus) = &bus
        && future::block_on(old_runs(bus)).unwrap_or(false)
    {
        return eprintln!("vector5: close the old Browser first");
    }
    if let Err(error) = tabs::adopt_old_data() {
        // Starting without it would leave it behind for good.
        return eprintln!("vector5: taking over the old Browser's data: {error}");
    }
    if let Err(error) = tabs::keep_data_private() {
        eprintln!("vector5: keeping others out of its data: {error}");
    }
    application()
        .with_assets(denial_look_gpui::Assets)
        // Firefox leaves after the last window: see `Windows::closed`.
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            denial_look_gpui::zoom_app(denial_look::Surface::Window);
            // The search field's keys: Backspace, Delete, the arrows, paste.
            denial_look_gpui::input::bind_keys(cx);
            // Denial's Back gesture arrives as KEY_BACK, which GPUI names `back`.
            cx.bind_keys([
                KeyBinding::new("back", Back, None),
                KeyBinding::new("escape", Escape, None),
            ]);
            wide::bind_keys(cx);

            cx.set_global(Windows::new(opener, opens));
            cx.spawn(async move |cx| Windows::serve(first, cx).await)
                .detach();
            cx.activate(true);
        });
}

/// Serves `Opener` and takes Vector5's bus name, or fails with NameTaken
/// while another Vector5 runs.
async fn claim(opener: async_channel::Sender<Request>) -> zbus::Result<zbus::Connection> {
    let bus = zbus::connection::Builder::session()?
        .serve_at(instance::PATH, Opener(opener))?
        .build()
        .await?;
    // Not queued behind the running Vector5: refused at once.
    bus.request_name_with_flags(instance::NAME, RequestNameFlags::DoNotQueue.into())
        .await?;
    Ok(bus)
}

/// Whether the browser runs under the name it had before Vector5.
async fn old_runs(bus: &zbus::Connection) -> zbus::Result<bool> {
    let names = zbus::fdo::DBusProxy::new(bus).await?;
    Ok(names.name_has_owner(instance::OLD_NAME.try_into()?).await?)
}

/// What the browser was started with: a web app, or an address as Firefox opens
/// it, which is a file's too.
fn request(argument: String) -> Request {
    if let Some(id) = argument.strip_prefix("--app=") {
        return Request {
            app: Some(id.to_owned()),
            ..Request::default()
        };
    }
    let address = match std::path::absolute(&argument) {
        Ok(path) if path.is_file() => format!("file://{}", path.display()),
        _ => argument,
    };
    Request {
        address,
        ..Request::default()
    }
}

/// Hands this start's activation token and what it is for to the running
/// Vector5.
fn forward(request: &Request) -> zbus::Result<()> {
    let token = std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default();
    future::block_on(async {
        let bus = zbus::Connection::session().await?;
        let running = InstanceProxy::new(&bus).await?;
        match &request.app {
            Some(id) => running.open_app(&token, id).await,
            None => running.open(&token, &request.address).await,
        }
    })
}
