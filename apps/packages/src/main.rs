//! Packages: Denial's package manager. It finds, installs, updates and
//! removes the repositories' packages through the `denial-packages`
//! service, and shows them as the AppStream catalog names them.
//!
//! `packages NAME` opens on that package's page: the shell's App info opens
//! it there to uninstall an app pacman installed.

mod catalog;
mod icons;
mod instance;
mod packages;
mod service;
mod store;
mod words;

use futures_lite::future;
use gpui::{
    App, Bounds, Focusable, KeyBinding, TitlebarOptions, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, prelude::*, px, size,
};
use gpui_platform::application;
use zbus::fdo::RequestNameFlags;

use crate::instance::{InstanceProxy, Open, Opener};
use crate::packages::{Back, Packages};

fn main() {
    denial_look::words::register_chinese(words::CHINESE);
    let package = std::env::args()
        .nth(1)
        .filter(|name| !name.starts_with('-'));
    let (opener, opens) = async_channel::unbounded::<Open>();
    // The bus name is held for as long as this connection lives.
    let bus = match future::block_on(claim(opener)) {
        Ok(bus) => Some(bus),
        Err(zbus::Error::NameTaken) => return forward(package.as_deref()),
        Err(error) => {
            eprintln!("packages: session bus: {error}");
            None
        }
    };
    application()
        .with_assets(denial_look_gpui::Assets)
        .run(move |cx: &mut App| {
            denial_look_gpui::zoom_app(denial_look::Surface::Window);
            // The search field's keys: Backspace, Delete, the arrows, paste.
            denial_look_gpui::input::bind_keys(cx);
            // Denial's Back gesture arrives as KEY_BACK, which GPUI names `back`.
            cx.bind_keys([
                KeyBinding::new("back", Back, None),
                KeyBinding::new("escape", Back, None),
            ]);

            let bounds = Bounds::centered(None, size(px(540.), px(1100.)), cx);
            let open_window = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_background: WindowBackgroundAppearance::Transparent,
                    titlebar: Some(TitlebarOptions {
                        title: Some("Packages".into()),
                        ..Default::default()
                    }),
                    app_id: Some(instance::NAME.into()),
                    ..Default::default()
                },
                |window, cx| cx.new(|cx| Packages::new(window, cx)),
            );
            cx.spawn(async move |cx| {
                let _bus = bus;
                let window = open_window.await.unwrap();
                window
                    .update(cx, |view, window, cx| {
                        window.focus(&view.focus_handle(cx), cx);
                        if let Some(package) = package {
                            view.open_package(package, cx);
                        }
                    })
                    .unwrap();
                while let Ok(open) = opens.recv().await {
                    let shown = window.update(cx, |view, window, cx| {
                        if let Some(package) = open.package {
                            view.open_package(package, cx);
                        }
                        if open.token.is_empty() {
                            window.activate_window();
                        } else {
                            window.activate_window_with_token(open.token);
                        }
                    });
                    if shown.is_err() {
                        return;
                    }
                }
            })
            .detach();
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.activate(true);
        });
}

/// Serves `Opener` and takes Packages' bus name, or fails with NameTaken
/// while another Packages runs.
async fn claim(opener: async_channel::Sender<Open>) -> zbus::Result<zbus::Connection> {
    let bus = zbus::connection::Builder::session()?
        .serve_at(instance::PATH, Opener(opener))?
        .build()
        .await?;
    // Not queued behind the running Packages: refused at once.
    bus.request_name_with_flags(instance::NAME, RequestNameFlags::DoNotQueue.into())
        .await?;
    Ok(bus)
}

/// Hands this start's activation token, and the package it names, to the
/// running Packages.
fn forward(package: Option<&str>) {
    let token = std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default();
    let opened = future::block_on(async {
        let bus = zbus::Connection::session().await?;
        let instance = InstanceProxy::new(&bus).await?;
        match package {
            Some(package) => instance.open_package(package, &token).await,
            None => instance.open(&token).await,
        }
    });
    if let Err(error) = opened {
        eprintln!("packages: opening in the running Packages: {error}");
    }
}
