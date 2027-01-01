//! Clock: Denial's desktop and mobile clock app (Alarms, World Clock, Timers,
//! and Stopwatch), backed by `denial-clockd` and `denial-clock-wake` so alarms
//! and timers wake mobile devices from `s2idle`.

mod assets;
mod clock;
mod draw;
mod haptics;
mod instance;
mod session;
mod words;

use futures_lite::future;
use gpui::{
    App, Bounds, Focusable, KeyBinding, TitlebarOptions, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, prelude::*, px, size,
};
use gpui_platform::application;
use zbus::fdo::RequestNameFlags;

use crate::assets::ClockAssets;
use crate::clock::{Back, Clock, EnterAction, NewItem, SpaceAction, Tab1, Tab2, Tab3, Tab4};
use crate::instance::{InstanceProxy, Open, Opener};

fn main() {
    // Keep glibc malloc arenas compact on phones, matching Settings.
    // SAFETY: mallopt only adjusts an allocator tuning parameter.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
    denial_look::words::register_chinese(words::CHINESE);
    let ringing_arg = std::env::args().skip(1).any(|arg| arg == "--ringing");
    let (opener, opens) = async_channel::unbounded::<Open>();
    let bus = match future::block_on(claim(opener)) {
        Ok(bus) => Some(bus),
        Err(zbus::Error::NameTaken) => return forward(ringing_arg),
        Err(error) => {
            eprintln!("clock: session bus: {error}");
            None
        }
    };

    application()
        .with_assets(ClockAssets)
        .run(move |cx: &mut App| {
            denial_look_gpui::zoom_app(denial_look::Surface::Window);
            denial_look_gpui::input::bind_keys(cx);
            cx.bind_keys([
                KeyBinding::new("back", Back, None),
                KeyBinding::new("escape", Back, None),
                KeyBinding::new("ctrl-n", NewItem, Some("Clock")),
                KeyBinding::new("1", Tab1, Some("Clock")),
                KeyBinding::new("2", Tab2, Some("Clock")),
                KeyBinding::new("3", Tab3, Some("Clock")),
                KeyBinding::new("4", Tab4, Some("Clock")),
                KeyBinding::new("space", SpaceAction, Some("Clock")),
                KeyBinding::new("enter", EnterAction, Some("Clock")),
            ]);

            // Wide desktop window size; phones automatically size to the display.
            let bounds = Bounds::centered(None, size(px(940.), px(660.)), cx);
            let open_window = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_background: WindowBackgroundAppearance::Transparent,
                    titlebar: Some(TitlebarOptions {
                        title: Some(denial_look_gpui::say("Clock")),
                        ..Default::default()
                    }),
                    app_id: Some(instance::NAME.into()),
                    ..Default::default()
                },
                move |window, cx| cx.new(|cx| Clock::new(ringing_arg, window, cx)),
            );

            cx.spawn(async move |cx| {
                let _bus = bus;
                let window = open_window.await.unwrap();
                window
                    .update(cx, |view, window, cx| {
                        window.focus(&view.focus_handle(cx), cx);
                    })
                    .unwrap();
                while let Ok(open) = opens.recv().await {
                    let shown = window.update(cx, |view, window, cx| {
                        view.focus_ringing(open.ringing, cx);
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

async fn claim(opener: async_channel::Sender<Open>) -> zbus::Result<zbus::Connection> {
    let bus = zbus::connection::Builder::session()?
        .serve_at(instance::PATH, Opener(opener))?
        .build()
        .await?;
    bus.request_name_with_flags(instance::NAME, RequestNameFlags::DoNotQueue.into())
        .await?;
    Ok(bus)
}

fn forward(ringing: bool) {
    let token = std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default();
    let opened = future::block_on(async {
        let bus = zbus::Connection::session().await?;
        InstanceProxy::new(&bus).await?.open(ringing, &token).await
    });
    if let Err(error) = opened {
        eprintln!("clock: activating running Clock: {error}");
    }
}
