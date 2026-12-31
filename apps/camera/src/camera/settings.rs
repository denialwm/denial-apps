//! Camera settings bottom sheet following Denial's dark mobile materials
//! (`denial/docs/MOBILE_APP_MATERIALS.md`): `modal_sheet` on a `modal_layer`,
//! grouped dark cards, segmented choice pills, and touch-sized toggle rows.
//!
//! Privacy guarantee: when `locked == true` (phone is on the lock screen), the
//! geotagging toggle is strictly disabled and non-interactive so location
//! settings cannot be altered without unlocking the device.

use denial_look::mobile::{CONTENT_EDGE, TOUCH, bottom_inset};
use denial_look::words::{fill, tr};
use denial_look::{HOVER_FILL, Look, PRESSED_FILL, nested_radius};
use denial_look_gpui::{
    Icon, color, control_fill, control_radius, icon, modal_layer, modal_sheet, solid,
};
use gpui::{AnyElement, App, Div, FontWeight, SharedString, Window, div, prelude::*, px, relative};

use crate::location::GpsStatus;
use crate::prefs::{
    AspectRatio, BRACKET_STOPS, CaptureModeChoice, FlashChoice, GridStyle, JPEG_QUALITIES,
    LowLightBrighten, NpuDenoiseChoice, Prefs, REPEAT_COUNTS, REPEAT_INTERVALS, ResolutionPreset,
    TIMERS, VIDEO_FPS_CHOICES, VideoQuality, VolumeAction,
};

const SHEET_DIM: f32 = 0.55;
const SEGMENT_HEIGHT: f32 = 44.0;
const SEGMENT_GAP: f32 = 3.0;
const TOGGLE_W: f32 = 45.0;
const TOGGLE_KNOB: f32 = 20.0;
const TOGGLE_PAD: f32 = 3.0;

#[derive(Clone, Debug)]
pub(super) enum SettingChange {
    Close,
    Grid(crate::prefs::GridStyle),
    Timer(u32),
    RepeatCount(u32),
    RepeatInterval(u32),
    Aspect(crate::prefs::AspectRatio),
    Resolution(crate::prefs::ResolutionPreset),
    CaptureMode(crate::prefs::CaptureModeChoice),
    LowLightBrighten(crate::prefs::LowLightBrighten),
    NpuDenoise(crate::prefs::NpuDenoiseChoice),
    BracketStops(f32),
    JpegQuality(u8),
    SaveRawDng(bool),
    SaveRawBurst(bool),
    MirrorSelfie(bool),
    Flash(crate::prefs::FlashChoice),
    ShowLevel(bool),
    ShowHistogram(bool),
    ShowZebra(bool),
    ShowFocusPeaking(bool),
    ShowHud(bool),
    VideoAudio(bool),
    VideoFps(u32),
    VideoQuality(crate::prefs::VideoQuality),
    VolumeAction(crate::prefs::VolumeAction),
    ShutterHaptics(bool),
    KeepScreenOn(bool),
    Geotag(bool),
}

pub(super) fn settings_sheet(
    look: &Look,
    prefs: &Prefs,
    locked: bool,
    gps_status: GpsStatus,
    video_available: bool,
    on_change: impl Fn(SettingChange, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let close_backdrop = on_change.clone();
    let close_button = on_change.clone();

    let header = div()
        .flex_none()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .pt(px(8.))
                .pb(px(2.))
                .flex()
                .justify_center()
                .child(
                    div()
                        .w(px(36.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(color(look.palette.foreground, 0.22)),
                ),
        )
        .child(
            div()
                .h(px(54.))
                .px(px(CONTENT_EDGE + 4.))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(18.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(solid(look.palette.foreground))
                        .child(tr("Camera settings")),
                )
                .child(
                    div()
                        .id("settings-close")
                        .size(px(44.))
                        .rounded_full()
                        .bg(control_fill(look))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .active({
                            let pressed = color(look.palette.foreground, PRESSED_FILL);
                            move |btn| btn.bg(pressed)
                        })
                        .child(icon(Icon::Close, px(20.), solid(look.palette.foreground)))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            close_button(SettingChange::Close, window, cx);
                        }),
                ),
        )
        .child(hairline(look));

    let body = div()
        .cull_offscreen()
        .replay_scroll(|_, _, _| false)
        .id("camera-settings-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .restrict_scroll_to_axis()
        .px(px(CONTENT_EDGE))
        .pt(px(14.))
        .pb(px(bottom_inset(0.0) + 18.))
        .flex()
        .flex_col()
        .gap(px(18.))
        .child(capture_section(look, prefs, on_change.clone()))
        .child(timer_section(look, prefs, on_change.clone()))
        .child(viewfinder_section(look, prefs, on_change.clone()))
        .child(video_section(
            look,
            prefs,
            video_available,
            on_change.clone(),
        ))
        .child(controls_section(look, prefs, locked, gps_status, on_change));

    modal_layer(SHEET_DIM)
        .id("camera-settings-backdrop")
        .flex()
        .flex_col()
        .justify_end()
        .on_click(move |_, window, cx| {
            close_backdrop(SettingChange::Close, window, cx);
        })
        .child(
            modal_sheet(look)
                .id("camera-settings-sheet")
                .w_full()
                .max_h(relative(0.78))
                .overflow_hidden()
                .flex()
                .flex_col()
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(header)
                .child(body),
        )
        .into_any_element()
}

fn capture_section(
    look: &Look,
    prefs: &Prefs,
    on_change: impl Fn(SettingChange, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    let mut rows: Vec<AnyElement> = Vec::new();

    let modes: Vec<(SharedString, CaptureModeChoice)> = CaptureModeChoice::all()
        .iter()
        .copied()
        .map(|mode| (SharedString::from(capture_mode_label(mode)), mode))
        .collect();
    rows.push(segmented_row(
        look,
        "capture-mode",
        tr("Capture mode"),
        modes,
        prefs.capture_mode,
        true,
        {
            let cb = on_change.clone();
            move |mode, window, cx| cb(SettingChange::CaptureMode(mode), window, cx)
        },
    ));

    if prefs.capture_mode == CaptureModeChoice::ExpoBracket {
        let stops: Vec<(SharedString, f32)> = BRACKET_STOPS
            .iter()
            .copied()
            .map(|stop| {
                (
                    SharedString::from(fill("±{stops} EV", &[("stops", &format!("{stop:.1}"))])),
                    stop,
                )
            })
            .collect();
        let selected_stop = BRACKET_STOPS
            .iter()
            .copied()
            .min_by(|a, b| {
                (a - prefs.bracket_stops)
                    .abs()
                    .total_cmp(&(b - prefs.bracket_stops).abs())
            })
            .unwrap_or(1.0);
        rows.push(segmented_row(
            look,
            "bracket-stops",
            tr("Bracket step"),
            stops,
            selected_stop,
            true,
            {
                let cb = on_change.clone();
                move |stop, window, cx| cb(SettingChange::BracketStops(stop), window, cx)
            },
        ));
    }

    let brighten_choices: Vec<(SharedString, LowLightBrighten)> = LowLightBrighten::all()
        .iter()
        .copied()
        .map(|choice| (SharedString::from(tr(choice.label_key())), choice))
        .collect();
    rows.push(segmented_row(
        look,
        "low-light-brighten",
        tr("Low-light brighten"),
        brighten_choices,
        prefs.low_light_brighten,
        true,
        {
            let cb = on_change.clone();
            move |choice, window, cx| cb(SettingChange::LowLightBrighten(choice), window, cx)
        },
    ));

    let npu_choices: Vec<(SharedString, NpuDenoiseChoice)> = NpuDenoiseChoice::all()
        .iter()
        .copied()
        .map(|choice| (SharedString::from(tr(choice.label_key())), choice))
        .collect();
    rows.push(segmented_row(
        look,
        "npu-denoise",
        tr("NPU denoise"),
        npu_choices,
        prefs.npu_denoise,
        true,
        {
            let cb = on_change.clone();
            move |choice, window, cx| cb(SettingChange::NpuDenoise(choice), window, cx)
        },
    ));

    let flashes: Vec<(SharedString, FlashChoice)> = FlashChoice::all()
        .iter()
        .copied()
        .map(|choice| (SharedString::from(tr(choice.label_key())), choice))
        .collect();
    rows.push(segmented_row(
        look,
        "flash-choice",
        tr("Flash"),
        flashes,
        prefs.flash,
        true,
        {
            let cb = on_change.clone();
            move |choice, window, cx| cb(SettingChange::Flash(choice), window, cx)
        },
    ));

    let aspects: Vec<(SharedString, AspectRatio)> = AspectRatio::all()
        .iter()
        .copied()
        .map(|aspect| (SharedString::from(aspect.label_key()), aspect))
        .collect();
    rows.push(segmented_row(
        look,
        "aspect-ratio",
        tr("Aspect ratio"),
        aspects,
        prefs.aspect,
        true,
        {
            let cb = on_change.clone();
            move |aspect, window, cx| cb(SettingChange::Aspect(aspect), window, cx)
        },
    ));

    let resolutions: Vec<(SharedString, ResolutionPreset)> = ResolutionPreset::all()
        .iter()
        .copied()
        .map(|res| (SharedString::from(tr(res.label_key())), res))
        .collect();
    rows.push(segmented_row(
        look,
        "resolution-preset",
        tr("Resolution"),
        resolutions,
        prefs.resolution,
        true,
        {
            let cb = on_change.clone();
            move |res, window, cx| cb(SettingChange::Resolution(res), window, cx)
        },
    ));

    let qualities: Vec<(SharedString, u8)> = JPEG_QUALITIES
        .iter()
        .copied()
        .map(|q| (SharedString::from(format!("{q}%")), q))
        .collect();
    rows.push(segmented_row(
        look,
        "jpeg-quality",
        tr("JPEG quality"),
        qualities,
        prefs.jpeg_quality,
        true,
        {
            let cb = on_change.clone();
            move |q, window, cx| cb(SettingChange::JpegQuality(q), window, cx)
        },
    ));

    rows.push(toggle_row(
        look,
        "save-raw-dng",
        Some(Icon::Raw),
        tr("Save RAW (DNG)"),
        Some(SharedString::from(tr("Also save an uncompressed raw copy"))),
        None,
        prefs.save_raw_dng,
        true,
        {
            let cb = on_change.clone();
            let next = !prefs.save_raw_dng;
            move |window, cx| cb(SettingChange::SaveRawDng(next), window, cx)
        },
    ));

    rows.push(toggle_row(
        look,
        "save-raw-burst",
        Some(Icon::Raw),
        tr("Save raw burst (tuning)"),
        Some(SharedString::from(tr(
            "Keep full sensor burst and notes in Camera/raw",
        ))),
        None,
        prefs.save_raw_burst,
        true,
        {
            let cb = on_change.clone();
            let next = !prefs.save_raw_burst;
            move |window, cx| cb(SettingChange::SaveRawBurst(next), window, cx)
        },
    ));

    rows.push(toggle_row(
        look,
        "mirror-selfie",
        Some(Icon::Flip),
        tr("Mirror front photos"),
        None,
        None,
        prefs.mirror_selfie,
        true,
        {
            let next = !prefs.mirror_selfie;
            move |window, cx| on_change(SettingChange::MirrorSelfie(next), window, cx)
        },
    ));

    section(look, tr("Capture"), rows)
}

fn timer_section(
    look: &Look,
    prefs: &Prefs,
    on_change: impl Fn(SettingChange, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    let mut rows: Vec<AnyElement> = Vec::new();

    let timers: Vec<(SharedString, u32)> = TIMERS
        .iter()
        .copied()
        .map(|secs| {
            let label = if secs == 0 {
                SharedString::from(tr("Off"))
            } else {
                SharedString::from(fill("{seconds} s", &[("seconds", &secs.to_string())]))
            };
            (label, secs)
        })
        .collect();
    rows.push(segmented_row(
        look,
        "self-timer",
        tr("Self-timer"),
        timers,
        prefs.timer,
        true,
        {
            let cb = on_change.clone();
            move |secs, window, cx| cb(SettingChange::Timer(secs), window, cx)
        },
    ));

    let repeats: Vec<(SharedString, u32)> = REPEAT_COUNTS
        .iter()
        .copied()
        .map(|count| (SharedString::from(format!("{count}×")), count))
        .collect();
    rows.push(segmented_row(
        look,
        "repeat-count",
        tr("Repeat shots"),
        repeats,
        prefs.repeat_count,
        true,
        {
            let cb = on_change.clone();
            move |count, window, cx| cb(SettingChange::RepeatCount(count), window, cx)
        },
    ));

    if prefs.repeat_count > 1 {
        let intervals: Vec<(SharedString, u32)> = REPEAT_INTERVALS
            .iter()
            .copied()
            .map(|secs| {
                (
                    SharedString::from(fill("{seconds} s", &[("seconds", &secs.to_string())])),
                    secs,
                )
            })
            .collect();
        rows.push(segmented_row(
            look,
            "repeat-interval",
            tr("Repeat interval"),
            intervals,
            prefs.repeat_interval_secs,
            true,
            move |secs, window, cx| on_change(SettingChange::RepeatInterval(secs), window, cx),
        ));
    }

    section(look, tr("Timer & burst"), rows)
}

fn viewfinder_section(
    look: &Look,
    prefs: &Prefs,
    on_change: impl Fn(SettingChange, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    let mut rows: Vec<AnyElement> = Vec::new();

    let grids: Vec<(SharedString, GridStyle)> = GridStyle::all()
        .iter()
        .copied()
        .map(|grid| (SharedString::from(grid_label(grid)), grid))
        .collect();
    rows.push(segmented_row(
        look,
        "grid-style",
        tr("Grid"),
        grids,
        prefs.grid,
        true,
        {
            let cb = on_change.clone();
            move |grid, window, cx| cb(SettingChange::Grid(grid), window, cx)
        },
    ));

    rows.push(toggle_row(
        look,
        "show-level",
        Some(Icon::Level),
        tr("Horizon level"),
        None,
        None,
        prefs.show_level,
        true,
        {
            let cb = on_change.clone();
            let next = !prefs.show_level;
            move |window, cx| cb(SettingChange::ShowLevel(next), window, cx)
        },
    ));

    rows.push(toggle_row(
        look,
        "show-histogram",
        Some(Icon::Histogram),
        tr("Live histogram"),
        None,
        None,
        prefs.show_histogram,
        true,
        {
            let cb = on_change.clone();
            let next = !prefs.show_histogram;
            move |window, cx| cb(SettingChange::ShowHistogram(next), window, cx)
        },
    ));

    rows.push(toggle_row(
        look,
        "show-zebra",
        Some(Icon::Sun),
        tr("Zebra highlights"),
        None,
        None,
        prefs.show_zebra,
        true,
        {
            let cb = on_change.clone();
            let next = !prefs.show_zebra;
            move |window, cx| cb(SettingChange::ShowZebra(next), window, cx)
        },
    ));

    rows.push(toggle_row(
        look,
        "show-focus-peaking",
        Some(Icon::Aperture),
        tr("Focus peaking"),
        None,
        None,
        prefs.show_focus_peaking,
        true,
        {
            let cb = on_change.clone();
            let next = !prefs.show_focus_peaking;
            move |window, cx| cb(SettingChange::ShowFocusPeaking(next), window, cx)
        },
    ));

    rows.push(toggle_row(
        look,
        "show-hud",
        Some(Icon::Info),
        tr("Telemetry HUD"),
        None,
        None,
        prefs.show_hud,
        true,
        {
            let next = !prefs.show_hud;
            move |window, cx| on_change(SettingChange::ShowHud(next), window, cx)
        },
    ));

    section(look, tr("Viewfinder"), rows)
}

fn video_section(
    look: &Look,
    prefs: &Prefs,
    video_available: bool,
    on_change: impl Fn(SettingChange, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    let mut rows: Vec<AnyElement> = Vec::new();

    if !video_available {
        rows.push(
            div()
                .px(px(14.))
                .py(px(10.))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(icon(Icon::Alert, px(18.), solid(look.palette.secondary)))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(13.))
                        .text_color(solid(look.palette.secondary))
                        .child(tr("Video recording requires ffmpeg")),
                )
                .into_any_element(),
        );
    }

    rows.push(toggle_row(
        look,
        "video-audio",
        Some(Icon::Microphone),
        tr("Record audio"),
        None,
        None,
        prefs.video_audio,
        video_available,
        {
            let cb = on_change.clone();
            let next = !prefs.video_audio;
            move |window, cx| cb(SettingChange::VideoAudio(next), window, cx)
        },
    ));

    let fps_choices: Vec<(SharedString, u32)> = VIDEO_FPS_CHOICES
        .iter()
        .copied()
        .map(|fps| {
            (
                SharedString::from(fill("{fps} fps", &[("fps", &fps.to_string())])),
                fps,
            )
        })
        .collect();
    rows.push(segmented_row(
        look,
        "video-fps",
        tr("Frame rate"),
        fps_choices,
        prefs.video_fps,
        video_available,
        {
            let cb = on_change.clone();
            move |fps, window, cx| cb(SettingChange::VideoFps(fps), window, cx)
        },
    ));

    let qualities: Vec<(SharedString, VideoQuality)> = VideoQuality::all()
        .iter()
        .copied()
        .map(|q| (SharedString::from(tr(q.label_key())), q))
        .collect();
    rows.push(segmented_row(
        look,
        "video-quality",
        tr("Video quality"),
        qualities,
        prefs.video_quality,
        video_available,
        move |q, window, cx| on_change(SettingChange::VideoQuality(q), window, cx),
    ));

    section(look, tr("Video"), rows)
}

fn controls_section(
    look: &Look,
    prefs: &Prefs,
    locked: bool,
    gps_status: GpsStatus,
    on_change: impl Fn(SettingChange, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    let mut rows: Vec<AnyElement> = Vec::new();

    let volume_actions: Vec<(SharedString, VolumeAction)> = VolumeAction::all()
        .iter()
        .copied()
        .map(|action| (SharedString::from(volume_action_label(action)), action))
        .collect();
    rows.push(segmented_row(
        look,
        "volume-action",
        tr("Volume keys"),
        volume_actions,
        prefs.volume_action,
        true,
        {
            let cb = on_change.clone();
            move |action, window, cx| cb(SettingChange::VolumeAction(action), window, cx)
        },
    ));

    rows.push(toggle_row(
        look,
        "shutter-haptics",
        Some(Icon::Vibrate),
        tr("Shutter haptics"),
        None,
        None,
        prefs.shutter_haptics,
        true,
        {
            let cb = on_change.clone();
            let next = !prefs.shutter_haptics;
            move |window, cx| cb(SettingChange::ShutterHaptics(next), window, cx)
        },
    ));

    rows.push(toggle_row(
        look,
        "keep-screen-on",
        Some(Icon::Display),
        tr("Keep screen awake"),
        None,
        None,
        prefs.keep_screen_on,
        true,
        {
            let cb = on_change.clone();
            let next = !prefs.keep_screen_on;
            move |window, cx| cb(SettingChange::KeepScreenOn(next), window, cx)
        },
    ));

    let (geotag_subtitle, gps_badge, geotag_enabled, geotag_shown) = if locked {
        (
            Some(SharedString::from(tr("Unlock phone to change location"))),
            None,
            false,
            false,
        )
    } else {
        let badge = prefs
            .geotag
            .then(|| gps_status_pill(look, gps_status))
            .flatten();
        (None, badge, true, prefs.geotag)
    };

    rows.push(toggle_row(
        look,
        "geotag-photos",
        Some(if locked { Icon::Lock } else { Icon::Location }),
        tr("Geotag photos"),
        geotag_subtitle,
        gps_badge,
        geotag_shown,
        geotag_enabled,
        {
            let next = !prefs.geotag;
            move |window, cx| {
                if !locked {
                    on_change(SettingChange::Geotag(next), window, cx);
                }
            }
        },
    ));

    section(look, tr("Controls & privacy"), rows)
}

fn section(look: &Look, title: &'static str, rows: Vec<AnyElement>) -> Div {
    let mut card = div()
        .rounded(control_radius(look))
        .bg(color(look.palette.foreground, 0.05))
        .overflow_hidden()
        .flex()
        .flex_col();

    for (ix, row) in rows.into_iter().enumerate() {
        if ix > 0 {
            card = card.child(hairline(look));
        }
        card = card.child(row);
    }

    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .px(px(6.))
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(solid(look.palette.secondary))
                .child(title.to_uppercase()),
        )
        .child(card)
}

fn hairline(look: &Look) -> Div {
    div()
        .h(px(1.))
        .w_full()
        .bg(color(look.palette.separator, look.palette.separator_alpha))
}

fn segmented_row<T: Copy + PartialEq + 'static>(
    look: &Look,
    id_prefix: &'static str,
    label: &'static str,
    options: Vec<(SharedString, T)>,
    selected: T,
    enabled: bool,
    on_pick: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let outer_radius = control_radius(look);
    let inner_radius = px(nested_radius(outer_radius.as_f32(), SEGMENT_GAP));
    let hover_bg = color(look.palette.foreground, HOVER_FILL);
    let active_bg = color(look.palette.foreground, PRESSED_FILL);

    let segments = options.into_iter().enumerate().map(|(ix, (text, value))| {
        let picked = value == selected;
        let pick = on_pick.clone();
        let mut btn = div()
            .id((id_prefix, ix))
            .flex_1()
            .min_w_0()
            .h(px(SEGMENT_HEIGHT))
            .px(px(4.))
            .rounded(inner_radius)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .overflow_hidden()
            .child(text);

        if picked {
            btn = btn.bg(solid(look.accent)).text_color(solid(look.on_accent));
        } else {
            btn = btn.text_color(solid(look.palette.secondary));
            if enabled {
                btn = btn
                    .hover(move |el| el.bg(hover_bg))
                    .active(move |el| el.bg(active_bg));
            }
        }

        if enabled {
            btn = btn.cursor_pointer().on_click(move |_, window, cx| {
                cx.stop_propagation();
                pick(value, window, cx);
            });
        }
        btn
    });

    div()
        .px(px(14.))
        .py(px(10.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .when(!enabled, |row| row.opacity(0.45))
        .child(
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(solid(look.palette.foreground))
                .child(label),
        )
        .child(
            div()
                .p(px(SEGMENT_GAP))
                .rounded(outer_radius)
                .bg(control_fill(look))
                .flex()
                .items_center()
                .gap(px(SEGMENT_GAP))
                .children(segments),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn toggle_row(
    look: &Look,
    id: &'static str,
    glyph: Option<Icon>,
    label: &'static str,
    subtitle: Option<SharedString>,
    badge: Option<AnyElement>,
    on: bool,
    enabled: bool,
    on_toggle: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let active_bg = color(look.palette.foreground, 0.08);
    let mut text_col = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(15.))
                        .text_color(solid(look.palette.foreground))
                        .child(label),
                )
                .children(badge),
        );
    if let Some(sub) = subtitle {
        text_col = text_col.child(
            div()
                .text_size(px(12.))
                .text_color(solid(look.palette.secondary))
                .child(sub),
        );
    }

    let mut row = div()
        .id(id)
        .min_h(px(TOUCH))
        .px(px(14.))
        .py(px(10.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .when(!enabled, |row| row.opacity(0.5))
        .children(glyph.map(|g| icon(g, px(20.), solid(look.palette.secondary))))
        .child(text_col)
        .child(toggle_switch(look, on));

    if enabled {
        row = row
            .cursor_pointer()
            .active(move |el| el.bg(active_bg))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                on_toggle(window, cx);
            });
    }

    row.into_any_element()
}

fn toggle_switch(look: &Look, on: bool) -> Div {
    let track = if on {
        solid(look.accent)
    } else {
        control_fill(look)
    };
    let knob = if on {
        solid(look.on_accent)
    } else {
        solid(look.palette.secondary)
    };
    let knob_left = if on {
        TOGGLE_W - TOGGLE_KNOB - TOGGLE_PAD
    } else {
        TOGGLE_PAD
    };

    div()
        .flex_none()
        .relative()
        .w(px(TOGGLE_W))
        .h(px(TOGGLE_KNOB + 2.0 * TOGGLE_PAD))
        .rounded_full()
        .bg(track)
        .child(
            div()
                .absolute()
                .top(px(TOGGLE_PAD))
                .left(px(knob_left))
                .size(px(TOGGLE_KNOB))
                .rounded_full()
                .bg(knob),
        )
}

fn gps_status_pill(look: &Look, status: GpsStatus) -> Option<AnyElement> {
    let (label, fg, bg) = match status {
        GpsStatus::Off => return None,
        GpsStatus::Searching => (
            tr("Searching"),
            solid(look.accent_text),
            color(look.accent, 0.16),
        ),
        GpsStatus::Fixed => (
            tr("GPS fixed"),
            solid(look.palette.success),
            color(look.palette.success, 0.16),
        ),
        GpsStatus::Unavailable => (
            tr("Unavailable"),
            solid(look.palette.error),
            color(look.palette.error, 0.16),
        ),
    };
    Some(
        div()
            .flex_none()
            .px(px(7.))
            .py(px(2.))
            .rounded_full()
            .bg(bg)
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(fg)
            .whitespace_nowrap()
            .child(label)
            .into_any_element(),
    )
}

fn capture_mode_label(mode: CaptureModeChoice) -> &'static str {
    match mode {
        CaptureModeChoice::AutoHdr => tr("HDR"),
        CaptureModeChoice::Fast => tr("Fast"),
        CaptureModeChoice::Night => tr("Night"),
        CaptureModeChoice::Dro => tr("DRO"),
        CaptureModeChoice::ExpoBracket => tr("AEB"),
    }
}

fn grid_label(grid: GridStyle) -> &'static str {
    match grid {
        GridStyle::Off => tr("Off"),
        GridStyle::Thirds => "3×3",
        GridStyle::FourByTwo => "4×2",
        GridStyle::Golden => tr("Golden"),
        GridStyle::Crosshair => tr("Cross"),
    }
}

fn volume_action_label(action: VolumeAction) -> &'static str {
    match action {
        VolumeAction::Shutter => tr("Shutter"),
        VolumeAction::Zoom => tr("Zoom"),
        VolumeAction::Focus => tr("Focus"),
        VolumeAction::SystemVolume => tr("System"),
    }
}
