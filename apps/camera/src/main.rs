mod analysis;
mod camera;
mod engine;
mod exif_read;
mod haptics;
mod inhibit;
mod level;
mod library;
mod location;
mod orientation;
mod prefs;
mod roll;
mod session;
mod video;
mod words;

use gpui::{
    App, Bounds, Focusable, KeyBinding, TitlebarOptions, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, prelude::*, px, size,
};
use gpui_platform::application;

use crate::camera::{
    Back, Camera, NextPhoto, PrevPhoto, Shutter, VolumeDown, VolumeUp, ZoomIn, ZoomOut,
};

const APP_ID: &str = "org.denialwm.Camera";

fn main() {
    denial_look::words::register_chinese(words::CHINESE);
    let (commands, inbox) = engine::commands();
    // One preview frame waits at most so the camera drops frames the window
    // has no time for; control/status/telemetry events use their own unbounded
    // channel so Saved, Captured, Opened, and Telemetry are never dropped.
    let (preview_tx, preview_rx) = async_channel::bounded(1);
    let (control_tx, control_rx) = async_channel::unbounded();
    let (recycle_tx, recycle_rx) = async_channel::bounded(2);
    let (analysis_tx, analysis_rx) = analysis::Analyzer::spawn();
    let engine_analysis = analysis_tx.clone();
    std::thread::Builder::new()
        .name("camera".into())
        .spawn(move || engine::run(inbox, preview_tx, control_tx, recycle_rx, engine_analysis))
        .expect("camera thread");
    let (library, library_requests) = async_channel::unbounded();
    let (library_loaded, loaded) = async_channel::bounded(4);
    std::thread::Builder::new()
        .name("library".into())
        .spawn(move || library::run(library_requests, library_loaded))
        .expect("library thread");
    application()
        .with_assets(denial_look_gpui::Assets)
        .run(move |cx: &mut App| {
            denial_look_gpui::zoom_app(denial_look::Surface::Window);
            // Denial's Back gesture arrives as KEY_BACK, which GPUI names `back`.
            cx.bind_keys([
                KeyBinding::new("back", Back, None),
                KeyBinding::new("escape", Back, None),
                KeyBinding::new("space", Shutter, Some("Camera")),
                KeyBinding::new("enter", Shutter, Some("Camera")),
                KeyBinding::new("xf86audioraisevolume", VolumeUp, Some("Camera")),
                KeyBinding::new("xf86audiolowervolume", VolumeDown, Some("Camera")),
                KeyBinding::new("+", ZoomIn, Some("Camera")),
                KeyBinding::new("=", ZoomIn, Some("Camera")),
                KeyBinding::new("-", ZoomOut, Some("Camera")),
                KeyBinding::new("left", PrevPhoto, Some("Camera")),
                KeyBinding::new("right", NextPhoto, Some("Camera")),
            ]);
            let bounds = Bounds::centered(None, size(px(540.), px(1100.)), cx);
            let open_window = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_background: WindowBackgroundAppearance::Opaque,
                    titlebar: Some(TitlebarOptions {
                        title: Some("Camera".into()),
                        ..Default::default()
                    }),
                    app_id: Some(APP_ID.into()),
                    ..Default::default()
                },
                |window, cx| {
                    cx.new(|cx| {
                        Camera::new(
                            commands,
                            preview_rx,
                            control_rx,
                            recycle_tx,
                            analysis_tx,
                            analysis_rx,
                            library,
                            loaded,
                            window,
                            cx,
                        )
                    })
                },
            );
            cx.spawn(async move |cx| {
                let window = open_window.await.unwrap();
                window
                    .update(cx, |view, window, cx| {
                        window.focus(&view.focus_handle(cx), cx);
                    })
                    .unwrap();
            })
            .detach();
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.activate(true);
        });
}
