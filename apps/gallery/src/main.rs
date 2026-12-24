//! Gallery: Denial's photo and video gallery for desktop and phones, written
//! with GPUI and Denial's Islands materials (`denial-look`, `denial-look-gpui`).
//!
//! `gallery [PATH]` opens a specific photo, video or folder directly, or hands
//! it to the running Gallery window over the session bus (`org.denialwm.Gallery`).

mod editor;
mod exif;
mod external;
mod gallery;
mod icons;
mod instance;
mod library;
mod video;
mod words;

use std::path::PathBuf;

use futures_lite::future;
use gpui::{
    App, Bounds, Focusable, KeyBinding, TitlebarOptions, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, prelude::*, px, size,
};
use gpui_platform::application;
use zbus::fdo::RequestNameFlags;

use crate::gallery::{
    Back, DeleteCurrent, EditCurrent, FocusSearch, Gallery, MutePlayback, NextMedia, PrevMedia,
    SeekBack, SeekForward, ToggleFavorite, ToggleInfo, TogglePlayback, ZoomIn, ZoomOut, ZoomReset,
};
use crate::instance::{InstanceProxy, Open, Opener};

fn main() {
    // Cap glibc malloc arenas before worker threads start so phone RAM stays lean.
    // SAFETY: mallopt only configures a process-wide allocator limit.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
    denial_look::words::register_chinese(words::CHINESE);

    let target_arg = std::env::args()
        .nth(1)
        .filter(|arg| !arg.starts_with('-'))
        .map(resolve_cli_path);

    let (opener, opens) = async_channel::unbounded::<Open>();
    let bus = match future::block_on(claim(opener)) {
        Ok(bus) => Some(bus),
        Err(zbus::Error::NameTaken) => return forward(target_arg.as_deref()),
        Err(error) => {
            eprintln!("gallery: session bus: {error}");
            None
        }
    };

    let (decode_tx, decode_rx) = async_channel::unbounded();
    let (decoded_tx, decoded_rx) = async_channel::bounded(24);
    std::thread::Builder::new()
        .name("gallery-decode".into())
        .spawn(move || library::run_decoder(decode_rx, decoded_tx))
        .expect("gallery decoder thread");

    application()
        .with_assets(icons::Assets)
        .run(move |cx: &mut App| {
            denial_look_gpui::zoom_app(denial_look::Surface::Window);
            denial_look_gpui::input::bind_keys(cx);
            cx.bind_keys([
                KeyBinding::new("back", Back, None),
                KeyBinding::new("escape", Back, None),
                KeyBinding::new("left", PrevMedia, Some("GalleryViewer")),
                KeyBinding::new("right", NextMedia, Some("GalleryViewer")),
                KeyBinding::new("space", TogglePlayback, Some("GalleryViewer")),
                KeyBinding::new("m", MutePlayback, Some("GalleryViewer")),
                KeyBinding::new("shift-left", SeekBack, Some("GalleryViewer")),
                KeyBinding::new("shift-right", SeekForward, Some("GalleryViewer")),
                KeyBinding::new("f", ToggleFavorite, Some("GalleryViewer")),
                KeyBinding::new("i", ToggleInfo, Some("GalleryViewer")),
                KeyBinding::new("e", EditCurrent, Some("GalleryViewer")),
                KeyBinding::new("delete", DeleteCurrent, Some("GalleryViewer")),
                KeyBinding::new("=", ZoomIn, Some("GalleryViewer")),
                KeyBinding::new("+", ZoomIn, Some("GalleryViewer")),
                KeyBinding::new("-", ZoomOut, Some("GalleryViewer")),
                KeyBinding::new("0", ZoomReset, Some("GalleryViewer")),
                KeyBinding::new("ctrl-=", ZoomIn, Some("Gallery")),
                KeyBinding::new("ctrl-+", ZoomIn, Some("Gallery")),
                KeyBinding::new("ctrl--", ZoomOut, Some("Gallery")),
                KeyBinding::new("ctrl-0", ZoomReset, Some("Gallery")),
                KeyBinding::new("ctrl-f", FocusSearch, Some("Gallery")),
            ]);

            // Desktop opens wide enough for two panes; phones maximize automatically.
            let bounds = Bounds::centered(None, size(px(1080.), px(740.)), cx);
            let open_window = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_background: WindowBackgroundAppearance::Transparent,
                    titlebar: Some(TitlebarOptions {
                        title: Some(denial_look_gpui::say("Gallery")),
                        ..Default::default()
                    }),
                    app_id: Some(instance::NAME.into()),
                    ..Default::default()
                },
                move |window, cx| {
                    let gallery =
                        cx.new(|cx| Gallery::new(target_arg, decode_tx, decoded_rx, window, cx));
                    let closing = gallery.downgrade();
                    window.on_window_should_close(cx, move |_, cx| {
                        let _ = closing.update(cx, |gallery, _| gallery.close_playback());
                        true
                    });
                    gallery
                },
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
                        if let Some(path) = open.path {
                            view.open_external_path(PathBuf::from(path), window, cx);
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
            // A wallpaper being set is set whole: the program ends after it.
            cx.on_window_closed(|cx, _| {
                cx.spawn(async |cx| {
                    while denial_wallpaper::working() {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(100))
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

fn resolve_cli_path(arg: String) -> PathBuf {
    let stripped = arg.strip_prefix("file://").map(percent_decode);
    let raw = stripped.map(PathBuf::from).unwrap_or_else(|| PathBuf::from(arg));
    if raw.is_absolute() {
        raw
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&raw))
            .unwrap_or(raw)
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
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

fn forward(path: Option<&std::path::Path>) {
    let token = std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default();
    let path_str = path.map(|p| p.to_string_lossy().into_owned());
    let opened = future::block_on(async {
        let bus = zbus::Connection::session().await?;
        let instance = InstanceProxy::new(&bus).await?;
        match path_str.as_deref() {
            Some(path) => instance.open_path(path, &token).await,
            None => instance.open(&token).await,
        }
    });
    if let Err(error) = opened {
        eprintln!("gallery: opening in running Gallery: {error}");
    }
}
