mod about;
mod apps;
mod battery;
mod battery_stats;
mod bluetooth;
mod catalog;
mod clock;
mod color;
mod countries;
mod country;
mod cursor_theme;
mod denial;
mod developer;
mod diagnostics;
mod droidloom;
mod fingerprint;
mod glibc;
mod instance;
mod language;
mod light_sensor;
mod lights;
mod location;
mod lock;
mod mobile;
mod name;
mod plugins;
mod presence;
mod props;
mod push;
mod settings;
mod tones;
mod values;
mod vibration;
mod wallhaven;
mod wallpaper;
mod weather;
mod welcome;
mod wifi;
mod words;

use futures_lite::future;
use gpui::{
    App, Bounds, Focusable, KeyBinding, TitlebarOptions, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, prelude::*, px, size,
};
use gpui_platform::application;
use zbus::fdo::RequestNameFlags;

use crate::instance::{InstanceProxy, Open, Opener};
use crate::settings::{Back, Settings};

fn main() {
    // Two malloc arenas, before any thread starts. glibc gives each of
    // Settings' two dozen threads an arena of its own, and where the kernel
    // backs memory with huge pages each arena holds 2 MiB: on the phones
    // that was half of Settings' memory.
    // SAFETY: mallopt only sets an allocator parameter.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
    diagnostics::init();
    log::info!("starting Settings");
    denial_look::words::register_chinese(words::CHINESE);
    let Start {
        page,
        welcome,
        autostart,
    } = Start::read(std::env::args().skip(1));
    // Denial starts Welcome with every desktop session; its tour shows once.
    if welcome && autostart && welcome::completed() {
        return;
    }
    // Welcome is an app of its own beside Settings: its own name, window
    // and launcher entry.
    let name = if welcome {
        welcome::NAME
    } else {
        instance::NAME
    };
    let (opener, opens) = async_channel::unbounded();
    // The bus name is held for as long as this connection lives.
    let bus = match future::block_on(claim(name, opener)) {
        Ok(bus) => Some(bus),
        Err(zbus::Error::NameTaken) => return forward(name, page.unwrap_or_default()),
        Err(error) => {
            eprintln!("settings: session bus: {error}");
            None
        }
    };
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

            // A phone gives the window its screen whatever it asks for;
            // this is its size on a desk.
            let bounds = Bounds::centered(None, size(px(1000.), px(720.)), cx);
            let open_window = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_background: WindowBackgroundAppearance::Transparent,
                    titlebar: Some(TitlebarOptions {
                        title: Some(if welcome {
                            denial_look_gpui::say("Welcome to Denial")
                        } else {
                            "Settings".into()
                        }),
                        ..Default::default()
                    }),
                    app_id: Some(name.into()),
                    ..Default::default()
                },
                move |window, cx| cx.new(|cx| Settings::new(page, welcome, bus, window, cx)),
            );
            cx.spawn(async move |cx| {
                let window = open_window.await.unwrap();
                log::info!("Settings window opened");
                window
                    .update(cx, |view, window, cx| {
                        window.focus(&view.focus_handle(cx), cx);
                    })
                    .unwrap();
                while let Ok((page, token)) = opens.recv().await {
                    let shown = window.update(cx, |view, window, cx| {
                        if !page.is_empty() {
                            view.show_page(&page, window, cx);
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
            // A plugin request or a wallpaper Settings started on goes on
            // after its window closes: the program ends once it has.
            let working = || plugins::working() || denial_wallpaper::working();
            cx.on_window_closed(move |cx, _| {
                if !working() {
                    cx.quit();
                    return;
                }
                cx.spawn(async move |cx| {
                    while working() {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(500))
                            .await;
                    }
                    cx.update(|cx| cx.quit());
                })
                .detach();
            })
            .detach();
            cx.activate(true);
        });
}

/// How this start was asked for.
#[derive(Debug, Default, Eq, PartialEq)]
struct Start {
    /// `settings <page>` or `--page=<page>` opens on that page.
    page: Option<String>,
    /// `--welcome`: the first-start tour, not Settings.
    welcome: bool,
    /// `--autostart`: Denial started it, nobody asked for it.
    autostart: bool,
}

impl Start {
    fn read(arguments: impl Iterator<Item = String>) -> Self {
        let mut start = Self::default();
        for argument in arguments {
            match argument.as_str() {
                "--welcome" => start.welcome = true,
                "--autostart" => start.autostart = true,
                _ => match argument.strip_prefix("--page=") {
                    Some(page) => start.page = Some(page.to_owned()),
                    None if !argument.starts_with('-') => start.page = Some(argument),
                    None => eprintln!("settings: unknown option {argument}"),
                },
            }
        }
        start
    }
}

/// Serves `Opener` and takes the bus name `name`, or fails with NameTaken
/// while another one runs.
async fn claim(
    name: &'static str,
    opener: async_channel::Sender<Open>,
) -> zbus::Result<zbus::Connection> {
    let bus = zbus::connection::Builder::session()?
        .serve_at(instance::PATH, Opener(opener))?
        .build()
        .await?;
    // Not queued behind the running Settings: refused at once.
    bus.request_name_with_flags(name, RequestNameFlags::DoNotQueue.into())
        .await?;
    Ok(bus)
}

/// Hands `page` and this start's activation token to the one that runs
/// under `name`.
fn forward(name: &'static str, page: String) {
    let token = std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default();
    let opened = future::block_on(async {
        let bus = zbus::Connection::session().await?;
        InstanceProxy::builder(&bus)
            .destination(name)?
            .build()
            .await?
            .open(&page, &token)
            .await
    });
    if let Err(error) = opened {
        eprintln!("settings: opening in the running Settings: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::Start;

    fn read(arguments: &[&str]) -> Start {
        Start::read(arguments.iter().map(|argument| argument.to_string()))
    }

    #[test]
    fn a_page_is_named_bare_or_as_an_option() {
        assert_eq!(read(&["wifi"]).page.as_deref(), Some("wifi"));
        assert_eq!(read(&["--page=power"]).page.as_deref(), Some("power"));
        assert_eq!(read(&[]), Start::default());
    }

    #[test]
    fn welcome_and_autostart_are_options() {
        let start = read(&["--welcome", "--autostart"]);
        assert!(start.welcome && start.autostart && start.page.is_none());
        assert!(!read(&["--welcome"]).autostart);
    }
}
