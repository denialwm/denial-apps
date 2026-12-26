mod calls;
mod conversations;
mod data;
mod detect;
mod haptics;
mod local;
mod messages;
mod people;
mod pieces;
mod sample_messages;
mod samples;
mod segments;
mod session;
mod sims;
mod stage;
mod voice;

use futures_lite::future;
use gpui::{
    App, Bounds, Focusable, KeyBinding, TitlebarOptions, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, prelude::*, px, size,
};
use gpui_platform::application;
use zbus::fdo::RequestNameFlags;

use crate::calls::{Back, Calls};
use ::phone::instance::{self, Asked, InstanceProxy, Open, Opener};
use ::phone::words;

fn main() {
    denial_look::words::register_chinese(words::CHINESE);
    let asked = Asked::from_args(std::env::args());
    let (opener, opens) = async_channel::unbounded();
    // The bus name is held for as long as this connection lives.
    let bus = match future::block_on(claim(opener)) {
        Ok(bus) => Some(bus),
        Err(zbus::Error::NameTaken) => return forward(asked),
        Err(error) => {
            eprintln!("phone: session bus: {error}");
            None
        }
    };
    // Known before the first frame: over the lock screen only a call shows.
    let locked = future::block_on(session::locked()).unwrap_or(false);
    application()
        .with_assets(denial_look_gpui::Assets)
        .run(move |cx: &mut App| {
            denial_look_gpui::zoom_app(denial_look::Surface::Window);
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
                        title: Some(denial_look::words::tr("Phone").into()),
                        ..Default::default()
                    }),
                    app_id: Some(instance::NAME.into()),
                    ..Default::default()
                },
                move |window, cx| cx.new(|cx| Calls::new(asked, locked, window, cx)),
            );
            cx.spawn(async move |cx| {
                let _bus = bus;
                let window = open_window.await.unwrap();
                window
                    .update(cx, |view, window, cx| {
                        window.focus(&view.focus_handle(cx), cx);
                    })
                    .unwrap();
                while let Ok((asked, token)) = opens.recv().await {
                    let shown = window.update(cx, |view, window, cx| {
                        view.show_asked(asked, window, cx);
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
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.activate(true);
        });
}

/// Serves `Opener` and takes Phone's bus name, or fails with NameTaken while
/// another Phone runs.
async fn claim(opener: async_channel::Sender<Open>) -> zbus::Result<zbus::Connection> {
    let bus = zbus::connection::Builder::session()?
        .serve_at(instance::PATH, Opener(opener))?
        .build()
        .await?;
    // Not queued behind the running Phone: refused at once.
    bus.request_name_with_flags(instance::NAME, RequestNameFlags::DoNotQueue.into())
        .await?;
    Ok(bus)
}

/// Hands what was `asked` and this start's activation token to the running
/// Phone.
fn forward(asked: Asked) {
    let token = std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default();
    let opened = future::block_on(async {
        let bus = zbus::Connection::session().await?;
        let phone = InstanceProxy::new(&bus).await?;
        match &asked {
            Asked::Nothing => phone.open("", &token).await,
            Asked::Keypad(number) => phone.open(number, &token).await,
            Asked::Messages => phone.open_messages("", &token).await,
            Asked::Conversation(peer) => phone.open_messages(peer, &token).await,
            Asked::Cards(file) => phone.open_cards(file, &token).await,
        }
    });
    if let Err(error) = opened {
        eprintln!("phone: opening in the running Phone: {error}");
    }
}
