mod browser;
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
mod wide;
mod words;

use std::time::{Duration, Instant};

use futures_lite::future;
use gpui::{
    App, Bounds, KeyBinding, QuitMode, TitlebarOptions, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, prelude::*, px, size,
};
use gpui_platform::application;
use zbus::fdo::RequestNameFlags;

use crate::browser::{Back, Browser, Escape};
use crate::instance::{InstanceProxy, Opener, Request};

/// How long a browser that is quitting may hold up the next one.
const QUITS_WITHIN: Duration = Duration::from_secs(6);

fn main() {
    let address = std::env::args().nth(1).map(address).unwrap_or_default();
    denial_look::words::register_chinese(words::CHINESE);
    let (opener, opens) = async_channel::unbounded();
    let start = Instant::now();
    // The bus name is held for as long as this connection lives.
    let bus = loop {
        match future::block_on(claim(opener.clone())) {
            Ok(bus) => break Some(bus),
            Err(zbus::Error::NameTaken) => match forward(&address) {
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
    drop(opener);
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
        // Firefox leaves after the window: see `Browser::close`.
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

            let bounds = Bounds::centered(None, size(px(1280.), px(860.)), cx);
            let window_background = if browser::load_look().window_alpha >= 1.0 {
                WindowBackgroundAppearance::Opaque
            } else {
                WindowBackgroundAppearance::Transparent
            };
            let open_window = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_background,
                    titlebar: Some(TitlebarOptions {
                        title: Some("Vector5 Beta".into()),
                        ..Default::default()
                    }),
                    app_id: Some(instance::NAME.into()),
                    ..Default::default()
                },
                move |window, cx| {
                    let browser = cx.new(|cx| Browser::new(&address, window, cx));
                    let closing = browser.downgrade();
                    window.on_window_should_close(cx, move |_, cx| {
                        let _ = closing.update(cx, |browser, cx| browser.close(cx));
                        true
                    });
                    browser
                },
            );
            let quitting = opens.clone();
            cx.spawn(async move |cx| {
                let window = open_window.await.unwrap();
                window
                    .update(cx, |view, window, cx| {
                        view.focus(window, cx);
                    })
                    .unwrap();
                while let Ok(Request { token, address }) = opens.recv().await {
                    let shown = window.update(cx, |browser, window, cx| {
                        if !address.is_empty() {
                            browser.open_from_outside(&address, window, cx);
                        }
                        if token.is_empty() {
                            window.activate_window();
                        } else {
                            window.activate_window_with_token(token);
                        }
                    });
                    if shown.is_err() {
                        return;
                    }
                }
            })
            .detach();
            // A notice is a window too. From here on the browser is quitting.
            cx.on_window_closed(move |cx, _| {
                if cx.windows().is_empty() {
                    quitting.close();
                }
            })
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

/// What the browser was started with, as Firefox opens it: a file by its
/// address.
fn address(argument: String) -> String {
    match std::path::absolute(&argument) {
        Ok(path) if path.is_file() => format!("file://{}", path.display()),
        _ => argument,
    }
}

/// Hands this start's activation token and address to the running Vector5.
fn forward(address: &str) -> zbus::Result<()> {
    let token = std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default();
    future::block_on(async {
        let bus = zbus::Connection::session().await?;
        InstanceProxy::new(&bus).await?.open(&token, address).await
    })
}
