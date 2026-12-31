//! Files: Denial's file manager for desktop and mobile, built with GPUI in
//! the Islands material system (`denial/docs/MOBILE_APP_MATERIALS.md`).
//!
//! `files [PATH]` opens that folder, or the parent folder of that file with
//! it selected, reusing the running window over `org.denialwm.Files` unless
//! `--new-window` is passed.

mod awake;
mod extract;
mod files;
mod instance;
mod model;
mod ops;
mod thumbs;
mod watch;
mod words;

use std::path::PathBuf;
use std::time::Duration;

use futures_lite::future;
use gpui::{
    App, Bounds, Focusable, KeyBinding, TitlebarOptions, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, prelude::*, px, size,
};
use gpui_platform::application;
use zbus::fdo::RequestNameFlags;

use crate::files::{
    Back, CopyItems, CutItems, DeletePermanent, EditPath, Files, FocusSearch, GoBack, GoForward,
    GoUp, MoveDown, MoveLeft, MoveRight, MoveUp, NewFolder, OpenSelected, PasteItems, PreviewItem,
    Refresh, RenameItem, SelectAllItems, ToggleHidden, TrashItems,
};
use crate::instance::{FileManager1, InstanceProxy, Open, OpenKind, Opener};

fn main() {
    // Two malloc arenas before threads start, keeping phone memory tight.
    // SAFETY: mallopt sets a glibc allocator parameter only.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
    denial_look::words::register_chinese(words::CHINESE);
    let Start {
        path,
        new_window,
        service,
    } = Start::read(std::env::args().skip(1));

    let (opener, opens) = async_channel::unbounded::<Open>();
    let bus = if new_window {
        None
    } else {
        match future::block_on(claim(opener)) {
            Ok(bus) => Some(bus),
            Err(zbus::Error::NameTaken) => return forward(path.as_deref()),
            Err(error) => {
                eprintln!("files: session bus: {error}");
                None
            }
        }
    };

    // When D-Bus activates Files (`--service`), wait briefly for the pending
    // `FileManager1` call so the window opens straight at the requested folder
    // with the item focused instead of flashing Home first.
    let (initial, initial_token) = if let Some(path) = path {
        (OpenKind::OpenPath(path), String::new())
    } else if service && bus.is_some() {
        match future::block_on(async {
            future::or(
                async { opens.recv().await.ok() },
                async {
                    async_io::Timer::after(Duration::from_millis(400)).await;
                    None
                },
            )
            .await
        }) {
            Some(open) => (open.kind, open.token),
            None => (OpenKind::Activate, String::new()),
        }
    } else {
        (OpenKind::Activate, String::new())
    };

    application()
        .with_assets(denial_look_gpui::Assets)
        .run(move |cx: &mut App| {
            denial_look_gpui::zoom_app(denial_look::Surface::Window);
            denial_look_gpui::input::bind_keys(cx);
            bind_keys(cx);

            // A phone assigns the full screen regardless; on a desk this opens
            // comfortably in the two-pane wide layout.
            let bounds = Bounds::centered(None, size(px(1060.), px(720.)), cx);
            let open_window = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_background: WindowBackgroundAppearance::Transparent,
                    titlebar: Some(TitlebarOptions {
                        title: Some(denial_look_gpui::say("Files")),
                        ..Default::default()
                    }),
                    app_id: Some(instance::NAME.into()),
                    ..Default::default()
                },
                move |window, cx| cx.new(|cx| Files::new(initial, window, cx)),
            );
            cx.spawn(async move |cx| {
                let _bus = bus;
                let window = open_window.await.unwrap();
                window
                    .update(cx, |view, window, cx| {
                        window.focus(&view.focus_handle(cx), cx);
                        if !initial_token.is_empty() {
                            window.activate_window_with_token(initial_token);
                        }
                    })
                    .unwrap();
                while let Ok(open) = opens.recv().await {
                    let shown = window.update(cx, |view, window, cx| {
                        view.open_external(open.kind, window, cx);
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

fn bind_keys(cx: &mut App) {
    let ctx = Some("Files");
    cx.bind_keys([
        // Denial's Back gesture arrives as KEY_BACK, which GPUI names `back`.
        KeyBinding::new("back", Back, None),
        KeyBinding::new("escape", Back, None),
        KeyBinding::new("alt-left", GoBack, ctx),
        KeyBinding::new("alt-right", GoForward, ctx),
        KeyBinding::new("alt-up", GoUp, ctx),
        KeyBinding::new("backspace", GoUp, ctx),
        KeyBinding::new("ctrl-h", ToggleHidden, ctx),
        KeyBinding::new("ctrl-f", FocusSearch, ctx),
        KeyBinding::new("ctrl-l", EditPath, ctx),
        KeyBinding::new("ctrl-shift-n", NewFolder, ctx),
        KeyBinding::new("ctrl-c", CopyItems, ctx),
        KeyBinding::new("ctrl-x", CutItems, ctx),
        KeyBinding::new("ctrl-v", PasteItems, ctx),
        KeyBinding::new("ctrl-a", SelectAllItems, ctx),
        KeyBinding::new("f2", RenameItem, ctx),
        KeyBinding::new("delete", TrashItems, ctx),
        KeyBinding::new("shift-delete", DeletePermanent, ctx),
        KeyBinding::new("f5", Refresh, ctx),
        KeyBinding::new("ctrl-r", Refresh, ctx),
        KeyBinding::new("space", PreviewItem, ctx),
        KeyBinding::new("enter", OpenSelected, ctx),
        KeyBinding::new("up", MoveUp, ctx),
        KeyBinding::new("down", MoveDown, ctx),
        KeyBinding::new("left", MoveLeft, ctx),
        KeyBinding::new("right", MoveRight, ctx),
    ]);
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Start {
    path: Option<PathBuf>,
    new_window: bool,
    service: bool,
}

impl Start {
    fn read(arguments: impl Iterator<Item = String>) -> Self {
        let mut start = Self::default();
        for arg in arguments {
            match arg.as_str() {
                "-n" | "--new-window" => start.new_window = true,
                "--service" => start.service = true,
                _ if !arg.starts_with('-') => {
                    start.path = Some(model::decode_file_uri(&arg));
                }
                _ => eprintln!("files: unknown option {arg}"),
            }
        }
        start
    }
}

async fn claim(opener: async_channel::Sender<Open>) -> zbus::Result<zbus::Connection> {
    let bus = zbus::connection::Builder::session()?
        .serve_at(instance::PATH, Opener(opener.clone()))?
        .serve_at(instance::FILE_MANAGER_PATH, FileManager1(opener))?
        .build()
        .await?;
    bus.request_name_with_flags(instance::NAME, RequestNameFlags::DoNotQueue.into())
        .await?;
    let fm_flags = RequestNameFlags::AllowReplacement | RequestNameFlags::ReplaceExisting;
    if let Err(error) = bus
        .request_name_with_flags(instance::FILE_MANAGER_NAME, fm_flags)
        .await
    {
        eprintln!("files: claiming {}: {error}", instance::FILE_MANAGER_NAME);
    }
    Ok(bus)
}

fn forward(path: Option<&std::path::Path>) {
    let token = std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default();
    let opened = future::block_on(async {
        let bus = zbus::Connection::session().await?;
        let instance = InstanceProxy::new(&bus).await?;
        match path.and_then(|p| p.to_str()) {
            Some(path) => instance.open_path(path, &token).await,
            None => instance.open(&token).await,
        }
    });
    if let Err(error) = opened {
        eprintln!("files: opening in the running Files: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_arguments_parse_path_and_new_window() {
        let parsed = Start::read(
            ["--new-window", "file:///tmp/my%20dir"]
                .into_iter()
                .map(str::to_owned),
        );
        assert!(parsed.new_window);
        assert!(!parsed.service);
        assert_eq!(parsed.path, Some(PathBuf::from("/tmp/my dir")));

        let svc = Start::read(["--service"].into_iter().map(str::to_owned));
        assert!(svc.service);
        assert!(svc.path.is_none());
    }
}
