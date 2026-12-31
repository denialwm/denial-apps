//! The Camera window. A camera is judged on its picture, so it keeps to
//! Denial's mobile materials (denial/docs/MOBILE_APP_MATERIALS.md) as an
//! opaque window: always the dark palette on black, raised islands for the
//! controls, glass only over its own picture. The preview is centred, the
//! top pill holds flash, timer, aspect, capture mode and settings, the live
//! HUD and lenses sit on the preview, and the mode strip, optional Pro
//! drawer, last photo, shutter and camera switch sit under it.
//! The gallery (`gallery`) shows the photos and videos one by one and as a grid.

mod gallery;
mod overlays;
mod pro;
mod settings;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use braun::client::Info;
use braun::proto::{CaptureConfig, CaptureMode, FlashMode, GpsTag, NpuDenoise, Telemetry};
use denial_look::mobile::GESTURE_INSET;
use denial_look::words::{fill, tr};
use denial_look::{
    Appearance, INSET, Look, SettingsWatch, Tween, decelerate, floating, motion, palette,
};
use denial_look_gpui::{Icon, chip, color, icon, island, solid};
use futures_lite::StreamExt;
use gpui::{
    AnyElement, App, AsyncApp, AsyncWindowContext, ClickEvent, Context, DispatchPhase, Entity,
    FocusHandle, Focusable, Font, FontWeight, HitboxBehavior, Hsla, ListState, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, PinchEvent, Pixels, RenderImage,
    SharedString, Stateful, Subscription, Task, TextAlign, TextRun, TouchDragEvent, TouchPhase,
    Transformation, WeakEntity, Window, WindowOrientationLock, actions, canvas, div, img, point,
    prelude::*, px, radians, relative,
};

use crate::analysis::{AnalysisConfig, AnalysisTx, FrameAnalysis};
use crate::engine::{Command, Commands, Event, Facing, ShootRequest};
use crate::haptics::Haptics;
use crate::inhibit::WakeLock;
use crate::level::{self, LevelReading};
use crate::library::{self, Loaded, Request};
use crate::location::{GpsStatus, LocationController};
use crate::orientation::{self, DeviceOrientation};
use crate::prefs::{
    self, CaptureModeChoice, FlashChoice, Prefs, VideoQuality as PrefsVideoQuality, VolumeAction,
};
use crate::roll::Roll;
use crate::session;
use crate::video::{self, VideoStatus};

use gallery::{GridRow, Viewer};
use overlays::{FocusOverlayState, LiveHud};
use pro::{PRO_DRAWER_HEIGHT, ProState};
use settings::SettingChange;

actions!(
    camera,
    [
        Back, Shutter, VolumeUp, VolumeDown, ZoomIn, ZoomOut, PrevPhoto, NextPhoto,
    ]
);

/// The top pill, which holds flash, timer, aspect, capture mode and settings.
const BAR: f32 = 44.0;
/// Mode selector strip (`Photo | Pro | Video`) directly above the shutter.
const MODE_STRIP_HEIGHT: f32 = 34.0;
/// The shutter: a ring, a gap and the release disc.
const SHUTTER: f32 = 80.0;
const RING: f32 = 4.0;
const RELEASE: f32 = 64.0;
const RELEASE_PRESSED: f32 = 56.0;
const RELEASE_BUSY: f32 = 44.0;
/// The stop square the shutter shows during countdown or video recording.
const STOP: f32 = 26.0;
/// The last photo and the camera switch.
const SIDE: f32 = 52.0;
const SIDE_RADIUS: f32 = 12.0;
const ICON: f32 = 24.0;
/// Room under the preview for a chip above the mode strip and shutter.
const CHIP_ROOM: f32 = 28.0;
/// The lens buttons on the preview, and their glass.
const ZOOM: f32 = 36.0;
const ZOOM_TINT: f32 = 0.42;
/// The crops each way's own camera offers.
const ZOOMS: [f32; 2] = [1.0, 2.0];
/// Maximum combined zoom allowed via pinch or slider.
const MAX_TOTAL_ZOOM: f32 = 8.0;
/// The last photo grows from this part of its size when a photo is saved.
const ARRIVAL_FROM: f32 = 0.5;
/// The focus mark: it lands this much larger and settles.
const MARK_LAND: f32 = 1.3;
/// How long the tap-to-focus / EV overlay stays visible after last touch.
const MARK_VISIBLE: Duration = Duration::from_millis(3500);
/// Fade-out window at the end of `MARK_VISIBLE`.
const MARK_FADE: Duration = Duration::from_millis(350);
/// Tint over the blurred last frame while the camera opens.
const OPENING_TINT: f32 = 0.35;
/// The preview blinks dark this deep when the burst starts.
const BLINK: f32 = 0.75;
/// One turn of the developing arc.
const SPIN: Duration = Duration::from_millis(900);
const NOTICE: Duration = Duration::from_millis(motion::NOTICE);
/// Before asking logind again after it did not answer.
const LOCK_RETRY: Duration = Duration::from_secs(5);
/// How long the front screen flash illuminates the subject before shooting.
const SCREEN_FLASH_PRE_MS: u64 = 180;
/// Safety timeout to ensure screen flash never stays stuck on.
const SCREEN_FLASH_MAX_MS: u64 = 2500;
/// AE settle pause between exposure bracket steps.
const BRACKET_SETTLE_MS: u64 = 180;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CameraMode {
    Photo,
    Pro,
    Video,
}

enum State {
    Opening,
    Live,
    Failed(SharedString),
}

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Camera,
    Viewer,
    Grid,
}

/// Where the gallery was when the phone locked, for the unlock.
struct Place {
    screen: Screen,
    photo: Option<PathBuf>,
    from_grid: bool,
}

struct Mark {
    x: f32,
    y: f32,
    touched: Instant,
    settle: Tween,
}

struct RepeatState {
    done: u32,
    total: u32,
    interval_secs: u32,
    next_at: Option<Instant>,
}

struct BracketState {
    remaining_evs: Vec<f32>,
    restore_ev: f32,
    index: usize,
    total: usize,
}

pub struct Camera {
    look: Look,
    font: Font,
    focus_handle: FocusHandle,
    commands: Commands,
    recycle: async_channel::Sender<Vec<u8>>,
    library: async_channel::Sender<Request>,
    screen: Screen,
    mode: CameraMode,
    prefs: Prefs,
    settings_open: bool,
    /// The screen fading in.
    entered: Option<Tween>,
    /// The window can be seen; Denial suspends it otherwise.
    shown: bool,
    /// What the camera was last told: closed (true) or open.
    closed: bool,

    /// The cameras braun offers.
    cameras: Vec<Info>,
    /// The camera open or opening.
    camera: Option<String>,
    facing: Facing,
    /// Upright native sensor dimensions reported by `Event::Opened`.
    sensor_width: u32,
    sensor_height: u32,
    /// How many times as tall as it is wide the open camera's frame is,
    /// upright.
    aspect: f32,
    /// The open camera can focus.
    lens: bool,
    state: State,
    preview: Option<Arc<RenderImage>>,
    telemetry: Option<Telemetry>,
    /// Digital crop on the open camera (`>= 1.0`).
    zoom: f32,
    /// Active pinch zoom tracking.
    pinch_zoom: Option<f32>,
    pinch_last_bucket: Option<i32>,
    pinch_ended_at: Option<Instant>,
    /// Expandable continuous zoom slider above the lens pill.
    zoom_slider_open: bool,
    zoom_slider_dragging: bool,
    zoom_slider_detent: Option<i32>,
    /// Pro mode manual parameters & AE/AF/AWB locks.
    pro: ProState,
    /// Live high-frequency HUD entity (level, histogram, peaking/zebra, telemetry, REC timer).
    hud: Entity<LiveHud>,
    haptics: Haptics,
    location: LocationController,
    gps_status: GpsStatus,
    level_active: Arc<AtomicBool>,
    orientation_active: Arc<AtomicBool>,
    device_orientation: DeviceOrientation,
    /// Animated UI counter-rotation in degrees for icons and compact labels.
    ui_turn_from: f32,
    ui_turn_to: f32,
    ui_turn_tween: Option<Tween>,
    analysis_tx: AnalysisTx,
    wake_lock: Option<WakeLock>,
    _wake_lock: Option<Task<()>>,
    video_available: bool,
    recording: Option<VideoStatus>,

    /// When the timer takes the photo.
    countdown: Option<Instant>,
    countdown_last_sec: Option<u32>,
    _countdown: Option<Task<()>>,
    /// Active repeat intervalometer burst, if any.
    repeat: Option<RepeatState>,
    /// Active 3-shot exposure bracket sequence, if any.
    bracket: Option<BracketState>,
    _sequence: Option<Task<()>>,
    /// Front-camera full-white screen flash currently lit.
    screen_flash: bool,
    _screen_flash: Option<Task<()>>,
    /// The burst is being taken.
    capturing: bool,
    /// Photos being developed.
    developing: usize,
    flash: Option<Tween>,
    mark: Option<Mark>,
    _mark_clear: Option<Task<()>>,
    /// The switch's half turn when the cameras change.
    turn: Option<Tween>,
    /// The last photo growing into its place when it is saved.
    arrival: Option<Tween>,
    notice: Option<(SharedString, Instant)>,
    notice_scheduled: Option<Instant>,
    _notice_clear: Option<Task<()>>,

    /// While the phone is locked, only the photos taken since.
    photos: Roll,
    /// The gallery as the lock left it.
    place: Option<Place>,
    /// A newer Camera runs: this one quits when its photos are developed.
    replaced: bool,
    thumbnails: HashMap<PathBuf, Arc<RenderImage>>,
    /// The photos the viewer shows and its neighbours, screen-sized.
    screens: HashMap<PathBuf, Arc<RenderImage>>,
    asked_thumbnails: HashSet<PathBuf>,
    asked_screens: HashSet<PathBuf>,
    /// The zoomed photo at its full size, and the one asked for.
    full: Option<(PathBuf, Arc<RenderImage>)>,
    asked_full: Option<PathBuf>,
    viewer: Viewer,
    /// The grid's rows, a day's caption or a row of its photos, worked out
    /// when the photos change.
    grid_rows: Vec<GridRow>,
    grid_list: ListState,
    /// The status bar's height over the window, where Camera lays itself
    /// out under it.
    status_top: f32,

    _insets: Option<Subscription>,
    _preview_events: Task<()>,
    _control_events: Task<()>,
    _loaded: Task<()>,
    _settings: Task<()>,
    _lock: Task<()>,
    _replaced: Task<()>,
    _haptics_driver: Task<()>,
    _location_driver: Task<()>,
    _location_status: Task<()>,
    _level_driver: Task<()>,
    _level_ui: Task<()>,
    _orientation_driver: Task<()>,
    _orientation_ui: Task<()>,
    _analysis_ui: Task<()>,
    _video_probe: Task<()>,
    _visibility: Subscription,
}

impl Focusable for Camera {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Denial's look as the camera wears it: dark and opaque whatever the
/// appearance, so nothing but the picture colours what is seen.
fn camera_look() -> Look {
    let mut look = Look::load();
    look.appearance = Appearance::Dark;
    look.palette = palette::DARK;
    look.window_alpha = 1.0;
    look.panel_alpha = 1.0;
    look
}

fn copy_look(look: &Look) -> Look {
    Look {
        appearance: look.appearance,
        palette: look.palette,
        accent: look.accent,
        on_accent: look.on_accent,
        accent_text: look.accent_text,
        window_alpha: look.window_alpha,
        panel_alpha: look.panel_alpha,
        window_radius: look.window_radius,
        interface_radius: look.interface_radius,
        duration_scale: look.duration_scale,
        vibration_strength: look.vibration_strength,
        font: look.font.clone(),
    }
}

fn to_video_quality(q: PrefsVideoQuality) -> video::VideoQuality {
    match q {
        PrefsVideoQuality::High => video::VideoQuality::High,
        PrefsVideoQuality::Medium => video::VideoQuality::Medium,
    }
}

fn to_braun_capture_mode(choice: CaptureModeChoice) -> CaptureMode {
    match choice {
        CaptureModeChoice::AutoHdr => CaptureMode::Hdr,
        CaptureModeChoice::Fast | CaptureModeChoice::ExpoBracket => CaptureMode::Fast,
        CaptureModeChoice::Night => CaptureMode::Night,
        CaptureModeChoice::Dro => CaptureMode::Dro,
    }
}

fn to_braun_npu_denoise(choice: crate::prefs::NpuDenoiseChoice) -> NpuDenoise {
    match choice {
        crate::prefs::NpuDenoiseChoice::Off => NpuDenoise::Off,
        crate::prefs::NpuDenoiseChoice::LowLight => NpuDenoise::LowLight,
        crate::prefs::NpuDenoiseChoice::On => NpuDenoise::On,
    }
}

fn to_braun_flash(choice: FlashChoice, facing: Facing) -> FlashMode {
    if facing == Facing::Front {
        return FlashMode::Off;
    }
    match choice {
        FlashChoice::Off => FlashMode::Off,
        FlashChoice::Auto => FlashMode::Auto,
        FlashChoice::On => FlashMode::On,
        FlashChoice::Torch => FlashMode::Torch,
    }
}

impl Camera {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        commands: Commands,
        preview_events: async_channel::Receiver<Event>,
        control_events: async_channel::Receiver<Event>,
        recycle: async_channel::Sender<Vec<u8>>,
        analysis_tx: AnalysisTx,
        analysis_rx: async_channel::Receiver<FrameAnalysis>,
        library: async_channel::Sender<Request>,
        loaded: async_channel::Receiver<Loaded>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // On a phone the camera reaches the top of the screen: photos show
        // under the status bar, and the bars sit below it.
        let (status_top, insets) =
            denial_look_gpui::under_status_bar(window, cx, |this: &mut Self| &mut this.status_top);
        let look = camera_look();
        let prefs = Prefs::load();

        let hud = cx.new(|_| LiveHud::new(copy_look(&look)));
        hud.update(cx, |hud, cx| {
            hud.set_prefs(
                prefs.show_level,
                prefs.show_histogram,
                prefs.show_hud,
                prefs.save_raw_dng || prefs.save_raw_burst,
                cx,
            );
        });

        let (haptics, haptics_fut) = Haptics::start(look.vibration_strength, prefs.shutter_haptics);
        let _haptics_driver = cx.background_spawn(haptics_fut);

        // Lock-screen security: NEVER enable GPS until logind confirms unlocked.
        let (location, gps_status_rx, location_fut) = LocationController::start(false);
        let _location_driver = cx.background_spawn(location_fut);
        let _location_status = cx.spawn(async move |this, cx| {
            while let Ok(status) = gps_status_rx.recv().await {
                let alive = this.update(cx, |view, cx| {
                    if view.gps_status != status {
                        view.gps_status = status;
                        if view.settings_open {
                            cx.notify();
                        }
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        });

        let level_active = Arc::new(AtomicBool::new(prefs.show_level));
        let (level_tx, level_rx) = async_channel::bounded::<LevelReading>(2);
        let level_flag = level_active.clone();
        let _level_driver = cx.background_spawn(async move {
            level::follow(level_flag, level_tx).await;
        });
        let level_hud = hud.downgrade();
        let level_haptics = haptics.clone();
        let _level_ui = cx.spawn(async move |_, cx| {
            let mut was_level = false;
            while let Ok(reading) = level_rx.recv().await {
                if reading.available && reading.is_level && !was_level {
                    level_haptics.level_snap();
                }
                was_level = reading.available && reading.is_level;
                if level_hud
                    .update(cx, |hud, cx| hud.set_level(reading, cx))
                    .is_err()
                {
                    return;
                }
            }
        });

        let orientation_active = Arc::new(AtomicBool::new(true));
        let (orientation_tx, orientation_rx) = async_channel::bounded::<DeviceOrientation>(4);
        let orientation_flag = orientation_active.clone();
        let _orientation_driver = cx.background_spawn(async move {
            orientation::follow(orientation_flag, orientation_tx).await;
        });
        let _orientation_ui = cx.spawn(async move |this, cx| {
            while let Ok(orient) = orientation_rx.recv().await {
                if this
                    .update(cx, |view, cx| view.set_device_orientation(orient, cx))
                    .is_err()
                {
                    return;
                }
            }
        });

        analysis_tx.set_config(AnalysisConfig {
            histogram: prefs.show_histogram,
            zebra: prefs.show_zebra,
            focus_peaking: prefs.show_focus_peaking,
        });
        let analysis_hud = hud.downgrade();
        let _analysis_ui = cx.spawn_in(window, async move |_, cx| {
            while let Ok(frame) = analysis_rx.recv().await {
                if analysis_hud
                    .update_in(cx, |hud, window, cx| {
                        hud.set_analysis(Some(frame), window, cx);
                    })
                    .is_err()
                {
                    return;
                }
            }
        });

        let _video_probe = cx.spawn(async move |this, cx| {
            let avail = cx.background_spawn(async { video::is_available() }).await;
            let _ = this.update(cx, |view, cx| {
                if view.video_available != avail {
                    view.video_available = avail;
                    cx.notify();
                }
            });
        });

        let mut camera = Self {
            font: gpui::font(look.font_family(&cx.text_system().all_font_names())),
            look,
            focus_handle: cx.focus_handle(),
            commands,
            recycle,
            library,
            screen: Screen::Camera,
            mode: CameraMode::Photo,
            prefs,
            settings_open: false,
            entered: None,
            shown: true,
            closed: false,
            cameras: Vec::new(),
            camera: None,
            facing: Facing::Back,
            sensor_width: 0,
            sensor_height: 0,
            aspect: 4.0 / 3.0,
            lens: false,
            state: State::Opening,
            preview: None,
            telemetry: None,
            zoom: 1.0,
            pinch_zoom: None,
            pinch_last_bucket: None,
            pinch_ended_at: None,
            zoom_slider_open: false,
            zoom_slider_dragging: false,
            zoom_slider_detent: None,
            pro: ProState::default(),
            hud,
            haptics,
            location,
            gps_status: GpsStatus::Off,
            level_active,
            orientation_active,
            device_orientation: DeviceOrientation::Normal,
            ui_turn_from: 0.0,
            ui_turn_to: 0.0,
            ui_turn_tween: None,
            analysis_tx,
            wake_lock: None,
            _wake_lock: None,
            video_available: true,
            recording: None,
            countdown: None,
            countdown_last_sec: None,
            _countdown: None,
            repeat: None,
            bracket: None,
            _sequence: None,
            screen_flash: false,
            _screen_flash: None,
            capturing: false,
            developing: 0,
            flash: None,
            mark: None,
            _mark_clear: None,
            turn: None,
            arrival: None,
            notice: None,
            notice_scheduled: None,
            _notice_clear: None,
            // None before logind says that the phone is not locked: over
            // the lock screen not even the first frame has an older photo.
            photos: Roll::new(Instant::now()),
            place: None,
            replaced: false,
            thumbnails: HashMap::new(),
            screens: HashMap::new(),
            asked_thumbnails: HashSet::new(),
            asked_screens: HashSet::new(),
            full: None,
            asked_full: None,
            viewer: Viewer::default(),
            grid_rows: Vec::new(),
            grid_list: denial_look_gpui::list_state(0),
            status_top,
            _insets: insets,
            _preview_events: cx.spawn_in(window, async move |this, cx| {
                Self::follow(this, preview_events, cx).await
            }),
            _control_events: cx.spawn_in(window, async move |this, cx| {
                Self::follow(this, control_events, cx).await
            }),
            _loaded: cx.spawn_in(window, async move |this, cx| {
                Self::follow_library(this, loaded, cx).await
            }),
            _settings: cx.spawn(async move |this, cx| Self::follow_settings(this, cx).await),
            _lock: cx.spawn_in(window, async move |this, cx| {
                Self::follow_lock(this, cx).await
            }),
            _replaced: cx.spawn_in(window, async move |this, cx| {
                Self::follow_replaced(this, cx).await
            }),
            _haptics_driver,
            _location_driver,
            _location_status,
            _level_driver,
            _level_ui,
            _orientation_driver,
            _orientation_ui,
            _analysis_ui,
            _video_probe,
            // Denial suspends a window no one can see; the camera closes
            // with it.
            _visibility: cx.observe_window_visibility(window, |this, visibility, _, cx| {
                this.shown = visibility.is_visible();
                this.sync_camera();
                this.sync_wake_lock(cx);
            }),
        };
        camera.sync_orientation_lock(window);
        camera.send_capture();
        camera.sync_wake_lock(cx);
        camera
    }

    /// Keeps the Wayland surface locked to natural portrait on the viewfinder
    /// so rotating the phone rotates labels in place without collapsing the
    /// preview, while letting the in-app Viewer and Grid rotate freely.
    fn sync_orientation_lock(&self, window: &mut Window) {
        let lock = match self.screen {
            Screen::Camera => WindowOrientationLock::Natural,
            Screen::Viewer | Screen::Grid => WindowOrientationLock::Any,
        };
        window.set_orientation_lock(lock);
    }

    fn set_device_orientation(&mut self, next: DeviceOrientation, cx: &mut Context<Self>) {
        if self.device_orientation == next {
            return;
        }
        let now = Instant::now();
        let current = self.ui_angle_deg(now);
        let target = current + orientation::short_way(next.ui_angle_deg() - current);
        self.device_orientation = next;
        self.ui_turn_from = current;
        self.ui_turn_to = target;
        self.ui_turn_tween = Some(self.look.tween(motion::SLIDE));
        let _ = self
            .commands
            .try_send(Command::SetDeviceTurn(next.device_turn()));
        self.hud
            .update(cx, |hud, cx| hud.set_orientation_angle(current, cx));
        cx.notify();
    }

    fn ui_angle_deg(&self, now: Instant) -> f32 {
        match self.ui_turn_tween {
            Some(tween) if tween.running(now) => {
                let t = decelerate(tween.progress(now));
                self.ui_turn_from + (self.ui_turn_to - self.ui_turn_from) * t
            }
            _ => self.ui_turn_to,
        }
    }

    /// Follows whether the phone is locked; what cannot be read is locked.
    async fn follow_lock(this: WeakEntity<Self>, cx: &mut AsyncWindowContext) {
        loop {
            if let Err(error) = Self::read_lock(&this, cx).await {
                eprintln!("camera: reading whether the phone is locked: {error}");
            }
            if this
                .update_in(cx, |view, window, cx| view.lock(window, cx))
                .is_err()
            {
                return;
            }
            cx.background_executor().timer(LOCK_RETRY).await;
        }
    }

    async fn read_lock(this: &WeakEntity<Self>, cx: &mut AsyncWindowContext) -> zbus::Result<()> {
        let bus = zbus::Connection::system().await?;
        let session = session::graphical(&bus).await?;
        let mut changes = session.receive_locked_hint_changed().await;
        loop {
            let taken = if session.locked_hint().await? {
                this.update_in(cx, |view, window, cx| view.lock(window, cx))
            } else {
                let all = cx.background_spawn(async { library::photos() }).await;
                // It may have locked while they were listed.
                if session.locked_hint().await? {
                    continue;
                }
                this.update_in(cx, |view, window, cx| view.unlock(all, window, cx))
            };
            if taken.is_err() || changes.next().await.is_none() {
                return Ok(());
            }
        }
    }

    /// The phone locked: everything of the photos so far goes, off the
    /// screen and out of memory, and the camera screen is all there is.
    fn lock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Always enforce GPS off while locked.
        self.location.set_enabled(false);
        self.gps_status = GpsStatus::Off;

        if !self.photos.locked() && self.screen != Screen::Camera {
            self.place = Some(Place {
                screen: self.screen,
                photo: self.photos.get(self.viewer.index).cloned(),
                from_grid: self.viewer.from_grid,
            });
        }
        if !self.photos.lock(Instant::now()) {
            return;
        }
        self.cancel_capture_sequence();
        if self.recording.take().is_some() {
            let _ = self.commands.try_send(Command::CancelVideo);
            self.hud.update(cx, |hud, cx| hud.set_recording(None, cx));
        }
        self.settings_open = false;
        self.zoom_slider_open = false;
        self.zoom_slider_dragging = false;
        self.mode = CameraMode::Photo;
        self.mark = None;
        self._mark_clear = None;
        self.reset_pro_controls();
        self.send_capture();
        self.hud
            .update(cx, |hud, cx| hud.set_analysis(None, window, cx));
        self.screen = Screen::Camera;
        self.entered = None;
        self.arrival = None;
        self.notice = None;
        self.notice_scheduled = None;
        self._notice_clear = None;
        self.viewer = Viewer::default();
        let shown = self
            .thumbnails
            .drain()
            .chain(self.screens.drain())
            .chain(self.full.take());
        for (_, image) in shown {
            let _ = window.drop_image(image);
        }
        if let Some(preview) = self.preview.take() {
            let _ = window.drop_image(preview);
            self.state = State::Opening;
        }
        self.asked_thumbnails.clear();
        self.asked_screens.clear();
        self.asked_full = None;
        self.regroup();
        self.sync_orientation_lock(window);
        self.sync_camera();
        self.sync_wake_lock(cx);
        cx.notify();
    }

    /// The phone is unlocked: `all` the photos are back, under whatever is on
    /// screen. A gallery the lock closed opens where it was.
    fn unlock(&mut self, all: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.photos.locked() {
            return;
        }
        let shown = self.photos.get(self.viewer.index).cloned();
        self.photos.unlock(all);
        self.regroup();
        if let Some(newest) = self.photos.first().cloned() {
            self.ask_thumbnail(newest);
        }
        let index =
            |photo: Option<PathBuf>| self.photos.iter().position(|at| Some(at) == photo.as_ref());
        match (self.screen, self.place.take()) {
            (Screen::Camera, Some(place)) => {
                let at = index(place.photo);
                if place.screen == Screen::Grid {
                    self.screen = Screen::Grid;
                } else if let Some(index) = at {
                    self.screen = Screen::Viewer;
                    self.viewer = Viewer::at(index, place.from_grid);
                }
                self.sync_orientation_lock(window);
                self.sync_camera();
                self.sync_wake_lock(cx);
            }
            (Screen::Viewer, _) => self.viewer.index = index(shown).unwrap_or(0),
            _ => {
                self.sync_orientation_lock(window);
                self.sync_camera();
                self.sync_wake_lock(cx);
            }
        }
        self.keep_screens(window);
        cx.notify();
    }

    /// Quits once a newer Camera has taken over and no photo or video is in flight.
    async fn follow_replaced(this: WeakEntity<Self>, cx: &mut AsyncWindowContext) {
        if let Err(error) = session::replaced(crate::APP_ID).await {
            return eprintln!("camera: following newer Cameras: {error}");
        }
        let _ = this.update_in(cx, |view, _, cx| {
            view.replaced = true;
            view.quit_if_replaced(cx);
        });
    }

    fn quit_if_replaced(&self, cx: &mut Context<Self>) {
        if self.replaced && self.developing == 0 && self.recording.is_none() {
            cx.quit();
        }
    }

    async fn follow(
        this: WeakEntity<Self>,
        events: async_channel::Receiver<Event>,
        cx: &mut AsyncWindowContext,
    ) {
        while let Ok(event) = events.recv().await {
            if this
                .update_in(cx, |view, window, cx| view.event(event, window, cx))
                .is_err()
            {
                return;
            }
        }
    }

    async fn follow_library(
        this: WeakEntity<Self>,
        loaded: async_channel::Receiver<Loaded>,
        cx: &mut AsyncWindowContext,
    ) {
        while let Ok(image) = loaded.recv().await {
            if this
                .update_in(cx, |view, window, cx| view.loaded(image, window, cx))
                .is_err()
            {
                return;
            }
        }
    }

    /// Takes Denial's look afresh whenever its settings change.
    async fn follow_settings(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        let mut watch = match SettingsWatch::new() {
            Ok(watch) => watch,
            Err(error) => return eprintln!("camera: following Denial's settings: {error}"),
        };
        loop {
            if let Err(error) = watch.changed().await {
                return eprintln!("camera: following Denial's settings: {error}");
            }
            let look = cx.background_spawn(async { camera_look() }).await;
            let taken = this.update(cx, |view, cx| {
                view.font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
                view.haptics.set_strength(look.vibration_strength);
                view.hud
                    .update(cx, |hud, cx| hud.set_look(copy_look(&look), cx));
                view.look = look;
                cx.notify();
            });
            if taken.is_err() {
                return;
            }
        }
    }

    fn event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            // Opening lasts until the first frame: the last frame shown
            // stays blurred until then.
            Event::Cameras(cameras) => {
                // The camera thread opens the main back camera until told
                // otherwise.
                if self.camera.is_none() {
                    self.camera = Facing::Back
                        .camera(&cameras)
                        .map(|camera| camera.id.clone());
                }
                self.cameras = cameras;
                cx.notify();
            }
            Event::Opened {
                id,
                width,
                height,
                aspect,
                lens,
            } => {
                let prev_facing = self.facing;
                if let Some(camera) = self.cameras.iter().find(|camera| camera.id == id) {
                    self.facing = Facing::of(camera);
                }
                self.camera = Some(id);
                self.sensor_width = width;
                self.sensor_height = height;
                self.aspect = aspect;
                self.lens = lens;
                if !lens && self.pro.af_lock {
                    self.pro.af_lock = false;
                }
                if self.facing != prev_facing {
                    if self.facing == Facing::Front && self.prefs.flash == FlashChoice::Torch {
                        self.prefs.flash = FlashChoice::Off;
                    }
                    self.send_capture();
                }
                cx.notify();
            }
            Event::Preview(image) => {
                if let Some(old) = self.preview.replace(image) {
                    let _ = window.drop_image(old.clone());
                    if let Ok(old) = Arc::try_unwrap(old)
                        && let Some(frame) = old.into_frames().into_iter().next()
                    {
                        let _ = self.recycle.try_send(frame.image.into_bytes());
                    }
                }
                self.state = State::Live;
                cx.notify();
            }
            Event::Telemetry(t) => {
                let prev = self.telemetry.replace(t);
                // Always push live telemetry to `LiveHud` without notifying the
                // root `Camera` view unless Pro chrome or capability flags changed.
                self.hud
                    .update(cx, |hud, cx| hud.set_telemetry(Some(t), cx));
                let chrome_changed = self.mode == CameraMode::Pro
                    || prev.is_none_or(|p| {
                        p.has_flash != t.has_flash
                            || p.min_exposure_us != t.min_exposure_us
                            || p.max_exposure_us != t.max_exposure_us
                            || (p.max_gain - t.max_gain).abs() > 0.01
                    });
                if chrome_changed {
                    cx.notify();
                }
            }
            Event::Captured => {
                self.capturing = false;
                if self.screen_flash {
                    self.screen_flash = false;
                    self._screen_flash = None;
                }
                self.on_shot_captured(cx);
                cx.notify();
            }
            Event::Saved(path, shot) => {
                self.developing = self.developing.saturating_sub(1);
                if self.photos.saved(path.clone(), shot) {
                    self.regroup();
                    // The viewer keeps showing the photo it showed.
                    if self.screen != Screen::Camera {
                        self.viewer.index += 1;
                    }
                }
                if self.photos.contains(&path) {
                    self.ask_thumbnail(path);
                    self.arrival = Some(self.look.tween(motion::NEW_MESSAGE));
                }
                self.note(tr("Saved to Pictures"));
                self.quit_if_replaced(cx);
                cx.notify();
            }
            Event::PhotoFailed(error) => {
                self.capturing = false;
                self.screen_flash = false;
                self._screen_flash = None;
                self.developing = self.developing.saturating_sub(1);
                self.cancel_capture_sequence();
                self.note(error);
                self.quit_if_replaced(cx);
                cx.notify();
            }
            Event::VideoStatus(status) => {
                let prev_chrome = self.recording.map(|s| (s.active, s.paused, s.has_audio));
                let next_chrome = status.map(|s| (s.active, s.paused, s.has_audio));
                self.recording = status;
                // Update timer directly inside `LiveHud` at 5 Hz without
                // re-rendering the root `Camera` view unless recording state changed.
                self.hud.update(cx, |hud, cx| hud.set_recording(status, cx));
                if prev_chrome != next_chrome {
                    cx.notify();
                }
            }
            Event::VideoSaved(path, started_at) => {
                self.recording = None;
                self.hud.update(cx, |hud, cx| hud.set_recording(None, cx));
                if self.photos.saved(path.clone(), started_at) {
                    self.regroup();
                    if self.screen != Screen::Camera {
                        self.viewer.index += 1;
                    }
                }
                if self.photos.contains(&path) {
                    self.ask_thumbnail(path);
                    self.arrival = Some(self.look.tween(motion::NEW_MESSAGE));
                }
                self.note(tr("Video saved"));
                self.quit_if_replaced(cx);
                cx.notify();
            }
            Event::VideoFailed(error) => {
                self.recording = None;
                self.hud.update(cx, |hud, cx| hud.set_recording(None, cx));
                self.note(fill("Video failed: {error}", &[("error", &error)]));
                self.quit_if_replaced(cx);
                cx.notify();
            }
            Event::Failed(error) => {
                self.capturing = false;
                self.screen_flash = false;
                self._screen_flash = None;
                self.cancel_capture_sequence();
                self.state = State::Failed(error.into());
                cx.notify();
            }
        }
    }

    fn loaded(&mut self, image: Loaded, window: &mut Window, cx: &mut Context<Self>) {
        match image {
            Loaded::Thumbnail(path, image) => {
                if self.photos.contains(&path) {
                    if let Some(old) = self.thumbnails.insert(path, image) {
                        let _ = window.drop_image(old);
                    }
                } else {
                    let _ = window.drop_image(image);
                }
            }
            Loaded::Screen(path, image) => {
                if self.wanted_screens().contains(&path) {
                    if let Some(old) = self.screens.insert(path, image) {
                        let _ = window.drop_image(old);
                    }
                } else {
                    self.asked_screens.remove(&path);
                    let _ = window.drop_image(image);
                }
            }
            Loaded::Full(path, image) => {
                if self.wanted_full().as_ref() == Some(&path) {
                    if let Some((_, old)) = self.full.replace((path, image)) {
                        let _ = window.drop_image(old);
                    }
                } else {
                    let _ = window.drop_image(image);
                }
            }
            Loaded::Failed(path) => eprintln!("camera: cannot show {}", path.display()),
        }
        cx.notify();
    }

    fn ask_thumbnail(&mut self, path: PathBuf) {
        if self.asked_thumbnails.insert(path.clone()) {
            let _ = self.library.try_send(Request::Thumbnail(path));
        }
    }

    fn note(&mut self, text: impl Into<SharedString>) {
        self.notice = Some((text.into(), Instant::now()));
    }

    /// Opens the camera on the camera screen while the window is seen, and
    /// closes it otherwise. Also keeps level sensor, GPS, analysis, and wake
    /// lock tightly synced to active camera visibility and lock-screen state.
    fn sync_camera(&mut self) {
        let on_camera = self.shown && self.screen == Screen::Camera;
        let closed = !on_camera;
        if closed != self.closed && self.commands.try_send(Command::Hide(closed)).is_ok() {
            self.closed = closed;
            if !closed {
                self.state = State::Opening;
            }
        }
        self.level_active
            .store(on_camera && self.prefs.show_level, Ordering::Relaxed);
        self.orientation_active.store(on_camera, Ordering::Relaxed);
        // Lock-screen security: GPS is STRICTLY forbidden while locked.
        let allow_gps = on_camera && self.prefs.geotag && !self.photos.locked();
        self.location.set_enabled(allow_gps);
        if !allow_gps {
            self.gps_status = GpsStatus::Off;
        }
        self.analysis_tx.set_config(if on_camera {
            AnalysisConfig {
                histogram: self.prefs.show_histogram,
                zebra: self.prefs.show_zebra,
                focus_peaking: self.prefs.show_focus_peaking,
            }
        } else {
            AnalysisConfig::default()
        });
    }

    fn sync_wake_lock(&mut self, cx: &mut Context<Self>) {
        let want = self.shown && self.screen == Screen::Camera && self.prefs.keep_screen_on;
        if !want {
            self._wake_lock = None;
            if let Some(lock) = self.wake_lock.take() {
                cx.background_spawn(lock.release()).detach();
            }
            return;
        }
        if self.wake_lock.is_some() || self._wake_lock.is_some() {
            return;
        }
        self._wake_lock = Some(cx.spawn(async move |this, cx| {
            let lock = cx.background_spawn(WakeLock::acquire()).await;
            let mut stale = None;
            let updated = this.update(cx, |view, _| {
                view._wake_lock = None;
                let still_want =
                    view.shown && view.screen == Screen::Camera && view.prefs.keep_screen_on;
                if still_want {
                    view.wake_lock = lock;
                } else {
                    stale = lock;
                }
            });
            if updated.is_ok()
                && let Some(lock) = stale
            {
                cx.background_spawn(lock.release()).detach();
            }
        }));
    }

    fn sync_hud_prefs(&self, cx: &mut Context<Self>) {
        self.hud.update(cx, |hud, cx| {
            hud.set_prefs(
                self.prefs.show_level,
                self.prefs.show_histogram,
                self.prefs.show_hud,
                self.prefs.save_raw_dng || self.prefs.save_raw_burst,
                cx,
            );
        });
    }

    fn sync_analysis(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on_camera = self.shown && self.screen == Screen::Camera;
        let cfg = if on_camera {
            AnalysisConfig {
                histogram: self.prefs.show_histogram,
                zebra: self.prefs.show_zebra,
                focus_peaking: self.prefs.show_focus_peaking,
            }
        } else {
            AnalysisConfig::default()
        };
        self.analysis_tx.set_config(cfg);
        if !cfg.zebra && !cfg.focus_peaking {
            self.hud.update(cx, |hud, cx| hud.clear_overlay(window, cx));
        }
        if !cfg.any() {
            self.hud
                .update(cx, |hud, cx| hud.set_analysis(None, window, cx));
        }
    }

    fn save_prefs(&self, cx: &mut Context<Self>) {
        let snapshot = self.prefs.clone();
        cx.background_spawn(async move {
            if let Err(error) = snapshot.save() {
                eprintln!("camera: saving preferences: {error}");
            }
        })
        .detach();
    }

    fn capture_config(&self, include_gps: bool) -> CaptureConfig {
        // Lock-screen security: NEVER pass GPS tags to braun while locked.
        let gps = if include_gps && self.prefs.geotag && !self.photos.locked() {
            self.location.latest().map(|fix| GpsTag {
                latitude: fix.latitude,
                longitude: fix.longitude,
                altitude: fix.altitude,
                timestamp: fix.timestamp,
            })
        } else {
            None
        };
        CaptureConfig {
            mode: to_braun_capture_mode(self.prefs.capture_mode),
            jpeg_quality: self.prefs.jpeg_quality,
            mirror_photo: self.facing == Facing::Front && self.prefs.mirror_selfie,
            flash: to_braun_flash(self.prefs.flash, self.facing),
            gps,
            brighten_low_light: self
                .prefs
                .low_light_brighten
                .active_for(self.prefs.capture_mode),
            npu_denoise: to_braun_npu_denoise(self.prefs.npu_denoise),
        }
    }

    fn send_capture(&self) {
        let _ = self
            .commands
            .try_send(Command::SetCapture(self.capture_config(false)));
    }

    fn go(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        if screen != Screen::Camera {
            self.cancel_capture_sequence();
            self.settings_open = false;
            self.zoom_slider_open = false;
            self.zoom_slider_dragging = false;
        }
        self.screen = screen;
        self.entered = Some(self.look.tween(motion::IN));
        self.sync_orientation_lock(window);
        self.sync_camera();
        self.sync_wake_lock(cx);
        cx.notify();
    }

    fn apply_setting(
        &mut self,
        change: SettingChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match change {
            SettingChange::Close => {
                self.settings_open = false;
                cx.notify();
                return;
            }
            SettingChange::Grid(grid) => {
                self.prefs.grid = grid;
            }
            SettingChange::Timer(timer) => {
                self.prefs.timer = timer;
            }
            SettingChange::RepeatCount(count) => {
                self.prefs.repeat_count = count.max(1);
            }
            SettingChange::RepeatInterval(secs) => {
                self.prefs.repeat_interval_secs = secs;
            }
            SettingChange::Aspect(aspect) => {
                self.prefs.aspect = aspect;
            }
            SettingChange::Resolution(res) => {
                self.prefs.resolution = res;
            }
            SettingChange::CaptureMode(mode) => {
                self.prefs.capture_mode = mode;
                self.send_capture();
            }
            SettingChange::LowLightBrighten(choice) => {
                self.prefs.low_light_brighten = choice;
                self.send_capture();
            }
            SettingChange::NpuDenoise(choice) => {
                self.prefs.npu_denoise = choice;
                self.send_capture();
            }
            SettingChange::BracketStops(stops) => {
                self.prefs.bracket_stops = stops.clamp(0.25, 3.0);
            }
            SettingChange::JpegQuality(quality) => {
                self.prefs.jpeg_quality = quality.clamp(50, 100);
                self.send_capture();
            }
            SettingChange::SaveRawDng(on) => {
                self.prefs.save_raw_dng = on;
                self.sync_hud_prefs(cx);
            }
            SettingChange::SaveRawBurst(on) => {
                self.prefs.save_raw_burst = on;
                self.sync_hud_prefs(cx);
            }
            SettingChange::MirrorSelfie(on) => {
                self.prefs.mirror_selfie = on;
                self.send_capture();
            }
            SettingChange::Flash(flash) => {
                self.prefs.flash = if self.facing == Facing::Front && flash == FlashChoice::Torch {
                    FlashChoice::On
                } else {
                    flash
                };
                self.send_capture();
            }
            SettingChange::ShowLevel(on) => {
                self.prefs.show_level = on;
                self.sync_camera();
                self.sync_hud_prefs(cx);
            }
            SettingChange::ShowHistogram(on) => {
                self.prefs.show_histogram = on;
                self.sync_analysis(window, cx);
                self.sync_hud_prefs(cx);
            }
            SettingChange::ShowZebra(on) => {
                self.prefs.show_zebra = on;
                self.sync_analysis(window, cx);
            }
            SettingChange::ShowFocusPeaking(on) => {
                self.prefs.show_focus_peaking = on;
                self.sync_analysis(window, cx);
            }
            SettingChange::ShowHud(on) => {
                self.prefs.show_hud = on;
                self.sync_hud_prefs(cx);
            }
            SettingChange::VideoAudio(on) => {
                self.prefs.video_audio = on;
            }
            SettingChange::VideoFps(fps) => {
                self.prefs.video_fps = if fps == 60 { 60 } else { 30 };
            }
            SettingChange::VideoQuality(q) => {
                self.prefs.video_quality = q;
            }
            SettingChange::VolumeAction(action) => {
                self.prefs.volume_action = action;
            }
            SettingChange::ShutterHaptics(on) => {
                self.prefs.shutter_haptics = on;
                self.haptics.set_enabled(on);
            }
            SettingChange::KeepScreenOn(on) => {
                self.prefs.keep_screen_on = on;
                self.sync_wake_lock(cx);
            }
            SettingChange::Geotag(on) => {
                // Lock-screen security: forbid toggling geotagging while locked.
                if self.photos.locked() {
                    return;
                }
                self.prefs.geotag = on;
                self.sync_camera();
                self.send_capture();
            }
        }
        self.haptics.tick();
        self.save_prefs(cx);
        cx.notify();
    }

    fn sequence_active(&self) -> bool {
        self.countdown.is_some()
            || self.repeat.is_some()
            || self.bracket.is_some()
            || self.screen_flash
    }

    fn cancel_capture_sequence(&mut self) {
        self.cancel_countdown();
        self.repeat = None;
        if let Some(bracket) = self.bracket.take() {
            let _ = self.commands.try_send(Command::SetEv(bracket.restore_ev));
            self.pro.ev = bracket.restore_ev;
        }
        self._sequence = None;
        self.screen_flash = false;
        self._screen_flash = None;
    }

    /// The shutter: takes a photo / starts a sequence, stops a countdown or
    /// repeat burst, or starts / stops video recording in Video mode.
    fn release(&mut self, cx: &mut Context<Self>) {
        if self.mode == CameraMode::Video {
            self.toggle_video_recording(cx);
            return;
        }
        if self.sequence_active() {
            self.cancel_capture_sequence();
            self.haptics.tick();
            self.note(tr("Cancelled"));
            cx.notify();
        } else if self.prefs.timer > 0 {
            if matches!(self.state, State::Live) && !self.capturing {
                self.start_countdown(cx);
            }
        } else {
            self.begin_capture_sequence(cx);
        }
    }

    fn toggle_video_recording(&mut self, cx: &mut Context<Self>) {
        if self.recording.is_some() {
            if self.commands.try_send(Command::StopVideo).is_ok() {
                self.haptics.record_stop();
            }
            return;
        }
        if !self.video_available {
            self.note(tr("Video recording unavailable"));
            cx.notify();
            return;
        }
        if !matches!(self.state, State::Live) || self.capturing {
            return;
        }
        self.settings_open = false;
        let cmd = Command::StartVideo {
            fps: self.prefs.video_fps,
            quality: to_video_quality(self.prefs.video_quality),
            record_audio: self.prefs.video_audio,
            rotation_cw: self.device_orientation.device_turn(),
        };
        if self.commands.try_send(cmd).is_ok() {
            self.haptics.record_start();
            cx.notify();
        }
    }

    fn toggle_video_pause(&mut self, cx: &mut Context<Self>) {
        let Some(status) = self.recording else {
            return;
        };
        let cmd = if status.paused {
            Command::ResumeVideo
        } else {
            Command::PauseVideo
        };
        if self.commands.try_send(cmd).is_ok() {
            self.haptics.tick();
            self.note(if status.paused {
                tr("Recording resumed")
            } else {
                tr("Recording paused")
            });
            cx.notify();
        }
    }

    fn snapshot_video(&mut self, cx: &mut Context<Self>) {
        if self.recording.is_none() {
            return;
        }
        if self.commands.try_send(Command::SnapshotVideo).is_ok() {
            self.developing += 1;
            self.haptics.shutter();
            self.flash = Some(self.look.tween(motion::OUT));
            cx.notify();
        }
    }

    fn start_countdown(&mut self, cx: &mut Context<Self>) {
        let secs = self.prefs.timer;
        self.countdown = Some(Instant::now() + Duration::from_secs(secs.into()));
        self.countdown_last_sec = Some(secs);
        self.haptics.tick();
        self._countdown = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let waiting = this.update(cx, |view, cx| {
                    let Some(end) = view.countdown else {
                        return false;
                    };
                    let now = Instant::now();
                    if now < end {
                        let rem = end.saturating_duration_since(now).as_secs_f32().ceil() as u32;
                        if view.countdown_last_sec != Some(rem) {
                            view.countdown_last_sec = Some(rem);
                            view.haptics.tick();
                            cx.notify();
                        }
                        return true;
                    }
                    view.countdown = None;
                    view.countdown_last_sec = None;
                    view.begin_capture_sequence(cx);
                    false
                });
                if !matches!(waiting, Ok(true)) {
                    return;
                }
            }
        }));
        cx.notify();
    }

    fn cancel_countdown(&mut self) {
        self.countdown = None;
        self.countdown_last_sec = None;
        self._countdown = None;
    }

    fn begin_capture_sequence(&mut self, cx: &mut Context<Self>) {
        if self.capturing || !matches!(self.state, State::Live) {
            return;
        }
        if self.prefs.capture_mode == CaptureModeChoice::ExpoBracket {
            let base = self.pro.ev;
            let step = self.prefs.bracket_stops;
            let ev_lo = (base - step).clamp(-3.0, 3.0);
            let ev_mid = base.clamp(-3.0, 3.0);
            let ev_hi = (base + step).clamp(-3.0, 3.0);
            self.bracket = Some(BracketState {
                remaining_evs: vec![ev_mid, ev_hi],
                restore_ev: base,
                index: 1,
                total: 3,
            });
            let _ = self.commands.try_send(Command::SetEv(ev_lo));
            self._sequence = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(BRACKET_SETTLE_MS))
                    .await;
                let _ = this.update(cx, |view, cx| {
                    if view.bracket.is_some() {
                        view.shoot_now(cx);
                    }
                });
            }));
            cx.notify();
            return;
        }
        if self.prefs.repeat_count > 1 {
            self.repeat = Some(RepeatState {
                done: 0,
                total: self.prefs.repeat_count,
                interval_secs: self.prefs.repeat_interval_secs,
                next_at: None,
            });
        }
        self.shoot_now(cx);
    }

    fn on_shot_captured(&mut self, cx: &mut Context<Self>) {
        if let Some(bracket) = &mut self.bracket {
            if !bracket.remaining_evs.is_empty() {
                let next_ev = bracket.remaining_evs.remove(0);
                bracket.index += 1;
                let _ = self.commands.try_send(Command::SetEv(next_ev));
                self._sequence = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(BRACKET_SETTLE_MS))
                        .await;
                    let _ = this.update(cx, |view, cx| {
                        if view.bracket.is_some() {
                            view.shoot_now(cx);
                        }
                    });
                }));
                return;
            }
            let restore = bracket.restore_ev;
            self.bracket = None;
            let _ = self.commands.try_send(Command::SetEv(restore));
            return;
        }

        if let Some(repeat) = &mut self.repeat {
            repeat.done += 1;
            if repeat.done >= repeat.total {
                self.repeat = None;
                return;
            }
            let wait = if repeat.interval_secs == 0 {
                Duration::from_millis(80)
            } else {
                Duration::from_secs(repeat.interval_secs.into())
            };
            repeat.next_at = Some(Instant::now() + wait);
            self._sequence = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |view, cx| {
                    if let Some(rep) = &mut view.repeat {
                        rep.next_at = None;
                        view.shoot_now(cx);
                    }
                });
            }));
        }
    }

    fn wants_screen_flash(&self) -> bool {
        if self.facing != Facing::Front || self.mode == CameraMode::Video {
            return false;
        }
        match self.prefs.flash {
            FlashChoice::On => true,
            FlashChoice::Auto => self.telemetry.is_some_and(|t| t.low_light),
            FlashChoice::Off | FlashChoice::Torch => false,
        }
    }

    fn shoot_now(&mut self, cx: &mut Context<Self>) {
        if self.capturing || !matches!(self.state, State::Live) {
            return;
        }
        self.haptics.shutter();
        if self.wants_screen_flash() {
            self.screen_flash = true;
            self._screen_flash = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(SCREEN_FLASH_PRE_MS))
                    .await;
                let fired = this.update(cx, |view, cx| {
                    if view.screen_flash {
                        view.dispatch_shoot(cx);
                    }
                });
                if fired.is_err() {
                    return;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(SCREEN_FLASH_MAX_MS))
                    .await;
                let _ = this.update(cx, |view, cx| {
                    if view.screen_flash {
                        view.screen_flash = false;
                        cx.notify();
                    }
                });
            }));
            cx.notify();
            return;
        }
        self.dispatch_shoot(cx);
    }

    fn dispatch_shoot(&mut self, cx: &mut Context<Self>) {
        if self.capturing || !matches!(self.state, State::Live) {
            return;
        }
        let (shot_w, shot_h) = if self.device_orientation.is_landscape() {
            (self.sensor_height, self.sensor_width)
        } else {
            (self.sensor_width, self.sensor_height)
        };
        let size = self
            .prefs
            .aspect
            .target_size(shot_w, shot_h, self.prefs.resolution);
        let req = ShootRequest {
            size,
            save_dng: self.prefs.save_raw_dng,
            save_raw_burst: self.prefs.save_raw_burst,
            capture: self.capture_config(true),
        };
        if self.commands.try_send(Command::Shoot(req)).is_ok() {
            self.capturing = true;
            self.developing += 1;
            self.flash = Some(self.look.tween(motion::OUT));
            cx.notify();
        }
    }

    /// Turns to the other way's own camera.
    fn switch(&mut self, cx: &mut Context<Self>) {
        if self.recording.is_some() || self.capturing {
            return;
        }
        let next = self.facing.other();
        let Some(id) = next.camera(&self.cameras).map(|camera| camera.id.clone()) else {
            return;
        };
        if self.open(id) {
            self.facing = next;
            self.zoom = 1.0;
            let _ = self.commands.try_send(Command::Zoom(1.0));
            if self.facing == Facing::Front && self.prefs.flash == FlashChoice::Torch {
                self.prefs.flash = FlashChoice::Off;
            }
            self.send_capture();
            self.turn = Some(self.look.tween(motion::SLIDE));
            self.haptics.tick();
            cx.notify();
        }
    }

    /// Opens camera `id`, unless a burst or video recording is active; true if asked.
    fn open(&mut self, id: String) -> bool {
        if self.capturing
            || self.recording.is_some()
            || self.commands.try_send(Command::Open(id.clone())).is_err()
        {
            return false;
        }
        self.camera = Some(id);
        self.state = State::Opening;
        self.mark = None;
        self._mark_clear = None;
        true
    }

    /// A lens button: camera `id` at `crop`.
    fn pick(&mut self, id: &str, crop: f32, cx: &mut Context<Self>) {
        if self.camera.as_deref() != Some(id) && !self.open(id.to_string()) {
            return;
        }
        self.set_zoom(crop, cx);
        self.haptics.tick();
        cx.notify();
    }

    /// Optical cameras facing this way, widest first, each as `(id, optical_zoom)`.
    fn optical_lenses(&self) -> Vec<(String, f32)> {
        let Some(own) = self.facing.camera(&self.cameras) else {
            return Vec::new();
        };
        let mut out = vec![(own.id.clone(), own.zoom.unwrap_or(1.0))];
        out.extend(
            self.facing
                .cameras(&self.cameras)
                .filter(|camera| camera.id != own.id && camera.role != "macro")
                .filter_map(|camera| Some((camera.id.clone(), camera.zoom?))),
        );
        out.sort_by(|a, b| a.1.total_cmp(&b.1));
        out
    }

    /// The lens buttons facing this way, widest first: this way's own
    /// camera at each of `ZOOMS`, and each other camera the device places
    /// against the main one. Each is `(camera_id, digital_crop, effective_zoom)`.
    /// A dedicated macro has no effective zoom.
    fn lenses(&self) -> Vec<(String, f32, Option<f32>)> {
        let Some(own) = self.facing.camera(&self.cameras) else {
            return Vec::new();
        };
        let base = own.zoom.unwrap_or(1.0);
        let extras: Vec<(String, f32, f32)> = self
            .facing
            .cameras(&self.cameras)
            .filter(|camera| camera.id != own.id && camera.role != "macro")
            .filter_map(|camera| Some((camera.id.clone(), 1.0, camera.zoom?)))
            .collect();
        let mut lenses: Vec<_> = ZOOMS
            .iter()
            .filter(|_| own.role != "macro")
            .filter_map(|&crop| {
                let effective = base * crop;
                // Avoid duplicating a stop when a dedicated optical lens sits there.
                let covered_by_optical = crop > 1.0
                    && extras
                        .iter()
                        .any(|(_, _, oz)| (*oz - effective).abs() < 0.15);
                (!covered_by_optical).then(|| (own.id.clone(), crop, Some(effective)))
            })
            .collect();
        lenses.extend(extras.into_iter().map(|(id, crop, zoom)| (id, crop, Some(zoom))));
        lenses.sort_by(|a, b| a.2.unwrap_or_default().total_cmp(&b.2.unwrap_or_default()));
        lenses.extend(
            self.facing
                .cameras(&self.cameras)
                .filter(|camera| camera.role == "macro")
                .map(|camera| (camera.id.clone(), 1.0, None)),
        );
        lenses
    }

    fn current_optical_zoom(&self) -> f32 {
        self.camera
            .as_deref()
            .and_then(|id| self.cameras.iter().find(|c| c.id == id))
            .and_then(|c| c.zoom)
            .unwrap_or(1.0)
    }

    fn total_zoom(&self) -> f32 {
        self.current_optical_zoom() * self.zoom
    }

    fn zoom_range(&self) -> (f32, f32) {
        let min_z = self
            .optical_lenses()
            .first()
            .map_or(1.0, |(_, z)| *z)
            .min(1.0);
        (min_z, MAX_TOTAL_ZOOM)
    }

    fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        let zoom = zoom.clamp(1.0, MAX_TOTAL_ZOOM);
        if (zoom - self.zoom).abs() > 0.005 && self.commands.try_send(Command::Zoom(zoom)).is_ok() {
            self.zoom = zoom;
            self.mark = None;
            self._mark_clear = None;
            cx.notify();
        }
    }

    /// Sets combined effective zoom across available optical lenses + digital crop.
    fn set_total_zoom(&mut self, target: f32, allow_lens_switch: bool, cx: &mut Context<Self>) {
        let (min_z, max_z) = self.zoom_range();
        let target = target.clamp(min_z, max_z);

        if allow_lens_switch && !self.capturing && self.recording.is_none() {
            let optical = self.optical_lenses();
            if let Some((best_id, best_opt)) = optical
                .iter()
                .rev()
                .find(|(_, z)| *z <= target + 0.03)
                .or_else(|| optical.first())
                .cloned()
            {
                let crop = (target / best_opt.max(0.1)).clamp(1.0, max_z);
                if self.camera.as_deref() != Some(best_id.as_str()) {
                    if self.open(best_id) {
                        self.haptics.tick();
                    } else {
                        return;
                    }
                }
                self.set_zoom(crop, cx);
                return;
            }
        }

        let base = self.current_optical_zoom().max(0.1);
        let crop = (target / base).clamp(1.0, max_z);
        self.set_zoom(crop, cx);
    }

    fn on_preview_pinch(&mut self, event: &PinchEvent, cx: &mut Context<Self>) {
        if self.settings_open || !matches!(self.state, State::Live) {
            return;
        }
        let (min_z, max_z) = self.zoom_range();
        match event.phase {
            TouchPhase::Started => {
                self.pinch_zoom = Some(self.total_zoom());
                self.pinch_last_bucket = Some(self.total_zoom().floor() as i32);
                self.pinch_ended_at = None;
            }
            TouchPhase::Moved => {
                let cur = self.pinch_zoom.unwrap_or_else(|| self.total_zoom());
                let factor = (1.0 + event.delta).clamp(0.5, 2.0);
                let next = (cur * factor).clamp(min_z, max_z);
                self.pinch_zoom = Some(next);
                let bucket = next.floor() as i32;
                if self.pinch_last_bucket != Some(bucket) {
                    self.pinch_last_bucket = Some(bucket);
                    self.haptics.tick();
                }
                self.set_total_zoom(next, true, cx);
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.pinch_zoom = None;
                self.pinch_last_bucket = None;
                self.pinch_ended_at = Some(Instant::now());
            }
        }
    }

    fn apply_zoom_slider(&mut self, level: f32, done: bool, cx: &mut Context<Self>) {
        if done {
            self.zoom_slider_dragging = false;
            self.zoom_slider_detent = None;
            return;
        }
        let (min_z, max_z) = self.zoom_range();
        let t = level.clamp(0.0, 1.0);
        let target = min_z * (max_z / min_z).powf(t);
        let detent = (t * 16.0).round() as i32;
        if self.zoom_slider_detent != Some(detent) {
            self.zoom_slider_detent = Some(detent);
            self.haptics.tick();
        }
        self.set_total_zoom(target, true, cx);
    }

    fn focus_at(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        if self.pinch_zoom.is_some()
            || self
                .pinch_ended_at
                .is_some_and(|t| t.elapsed() < Duration::from_millis(250))
        {
            return;
        }
        if !matches!(self.state, State::Live) {
            return;
        }
        // Tapping a new spot releases any previous AE/AF lock so focus & meter take effect.
        if self.pro.ae_lock || self.pro.af_lock {
            self.pro.ae_lock = false;
            self.pro.af_lock = false;
            self.send_locks();
        }
        if self.lens {
            let _ = self.commands.try_send(Command::Focus(x, y));
        }
        let _ = self.commands.try_send(Command::Meter(Some((x, y))));
        let now = Instant::now();
        self.mark = Some(Mark {
            x,
            y,
            touched: now,
            settle: self.look.tween(motion::LIFT),
        });
        self.haptics.tick();
        self.schedule_mark_expiry(now, cx);
        cx.notify();
    }

    fn schedule_mark_expiry(&mut self, touched: Instant, cx: &mut Context<Self>) {
        let fade_start = MARK_VISIBLE.saturating_sub(MARK_FADE);
        self._mark_clear = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(fade_start).await;
            let keep_waiting = this.update(cx, |view, cx| {
                let locked = view.pro.ae_lock || (view.lens && view.pro.af_lock);
                if !locked && view.mark.as_ref().is_some_and(|m| m.touched == touched) {
                    cx.notify();
                    true
                } else {
                    false
                }
            });
            if !matches!(keep_waiting, Ok(true)) {
                return;
            }
            cx.background_executor().timer(MARK_FADE).await;
            let _ = this.update(cx, |view, cx| {
                let locked = view.pro.ae_lock || (view.lens && view.pro.af_lock);
                if !locked && view.mark.as_ref().is_some_and(|m| m.touched == touched) {
                    view.mark = None;
                    cx.notify();
                }
            });
        }));
    }

    fn toggle_focus_lock(&mut self, cx: &mut Context<Self>) {
        let currently_locked = self.pro.ae_lock && (!self.lens || self.pro.af_lock);
        let next = !currently_locked;
        self.pro.ae_lock = next;
        self.pro.af_lock = next && self.lens;
        self.send_locks();
        self.haptics.focus_lock();
        if let Some(mark) = &mut self.mark {
            let now = Instant::now();
            mark.touched = now;
            if !next {
                self.schedule_mark_expiry(now, cx);
            }
        }
        self.note(if next {
            tr("AE/AF locked")
        } else {
            tr("AE/AF unlocked")
        });
        cx.notify();
    }

    fn cycle_flash(&mut self, cx: &mut Context<Self>) {
        let next = if self.facing == Facing::Front {
            match self.prefs.flash {
                FlashChoice::Off => FlashChoice::Auto,
                FlashChoice::Auto => FlashChoice::On,
                FlashChoice::On | FlashChoice::Torch => FlashChoice::Off,
            }
        } else {
            self.prefs.flash.next()
        };
        self.prefs.flash = next;
        self.send_capture();
        self.save_prefs(cx);
        self.haptics.tick();
        let msg = if self.facing == Facing::Front {
            match next {
                FlashChoice::Off => tr("Flash off"),
                FlashChoice::Auto => tr("Screen flash auto"),
                FlashChoice::On | FlashChoice::Torch => tr("Screen flash on"),
            }
        } else {
            match next {
                FlashChoice::Off => tr("Flash off"),
                FlashChoice::Auto => tr("Flash auto"),
                FlashChoice::On => tr("Flash on"),
                FlashChoice::Torch => tr("Torch on"),
            }
        };
        self.note(msg);
        cx.notify();
    }

    fn cycle_timer(&mut self, cx: &mut Context<Self>) {
        if self.recording.is_some() {
            return;
        }
        let at = prefs::TIMERS
            .iter()
            .position(|&t| t == self.prefs.timer)
            .unwrap_or(0);
        self.prefs.timer = prefs::TIMERS[(at + 1) % prefs::TIMERS.len()];
        self.save_prefs(cx);
        self.haptics.tick();
        self.note(match self.prefs.timer {
            0 => tr("Timer off").to_string(),
            seconds => fill("Timer {seconds} s", &[("seconds", &seconds.to_string())]),
        });
        cx.notify();
    }

    fn cycle_aspect(&mut self, cx: &mut Context<Self>) {
        if self.recording.is_some() {
            return;
        }
        self.prefs.aspect = self.prefs.aspect.next();
        self.save_prefs(cx);
        self.haptics.tick();
        self.note(fill(
            "Aspect {ratio}",
            &[("ratio", self.prefs.aspect.label_key())],
        ));
        cx.notify();
    }

    fn cycle_capture_or_fps(&mut self, cx: &mut Context<Self>) {
        if self.recording.is_some() {
            return;
        }
        if self.mode == CameraMode::Video {
            self.prefs.video_fps = if self.prefs.video_fps == 30 { 60 } else { 30 };
            self.save_prefs(cx);
            self.haptics.tick();
            self.note(fill(
                "{fps} fps",
                &[("fps", &self.prefs.video_fps.to_string())],
            ));
            cx.notify();
            return;
        }
        self.prefs.capture_mode = self.prefs.capture_mode.next();
        self.send_capture();
        self.save_prefs(cx);
        self.haptics.tick();
        self.note(tr(self.prefs.capture_mode.label_key()));
        cx.notify();
    }

    fn switch_mode(&mut self, next: CameraMode, cx: &mut Context<Self>) {
        if self.mode == next || self.recording.is_some() {
            return;
        }
        self.cancel_capture_sequence();
        self.zoom_slider_open = false;
        self.mode = next;
        self.haptics.tick();
        cx.notify();
    }

    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        match self.screen {
            Screen::Camera => {
                if self.settings_open {
                    self.settings_open = false;
                    cx.notify();
                } else if self.sequence_active() {
                    self.cancel_capture_sequence();
                    self.note(tr("Cancelled"));
                    cx.notify();
                } else if self.zoom_slider_open {
                    self.zoom_slider_open = false;
                    cx.notify();
                } else if self.mode == CameraMode::Pro {
                    self.mode = CameraMode::Photo;
                    cx.notify();
                }
            }
            Screen::Viewer => self.viewer_back(window, cx),
            Screen::Grid => self.go(Screen::Camera, window, cx),
        }
    }

    fn on_shutter_action(&mut self, _: &Shutter, _: &mut Window, cx: &mut Context<Self>) {
        if self.screen == Screen::Camera && !self.settings_open {
            self.release(cx);
        }
    }

    fn on_volume_up(&mut self, _: &VolumeUp, _: &mut Window, cx: &mut Context<Self>) {
        self.handle_volume_key(1, cx);
    }

    fn on_volume_down(&mut self, _: &VolumeDown, _: &mut Window, cx: &mut Context<Self>) {
        self.handle_volume_key(-1, cx);
    }

    fn handle_volume_key(&mut self, dir: i32, cx: &mut Context<Self>) {
        if self.screen != Screen::Camera || self.settings_open {
            return;
        }
        match self.prefs.volume_action {
            VolumeAction::Shutter => self.release(cx),
            VolumeAction::Zoom => {
                let factor = if dir > 0 { 1.25 } else { 1.0 / 1.25 };
                let next = self.total_zoom() * factor;
                self.set_total_zoom(next, true, cx);
                self.haptics.tick();
            }
            VolumeAction::Focus => {
                // VolumeUp steps toward far (-0.05), VolumeDown toward near (+0.05).
                self.step_manual_focus(if dir > 0 { -0.05 } else { 0.05 }, cx);
            }
            VolumeAction::SystemVolume => {}
        }
    }

    fn on_zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        if self.screen == Screen::Camera && !self.settings_open {
            self.set_total_zoom(self.total_zoom() * 1.25, true, cx);
            self.haptics.tick();
        }
    }

    fn on_zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        if self.screen == Screen::Camera && !self.settings_open {
            self.set_total_zoom(self.total_zoom() / 1.25, true, cx);
            self.haptics.tick();
        }
    }

    fn on_prev_photo(&mut self, _: &PrevPhoto, window: &mut Window, cx: &mut Context<Self>) {
        if self.screen == Screen::Viewer {
            self.viewer_step(-1, window, cx);
        }
    }

    fn on_next_photo(&mut self, _: &NextPhoto, window: &mut Window, cx: &mut Context<Self>) {
        if self.screen == Screen::Viewer {
            self.viewer_step(1, window, cx);
        }
    }

    fn camera_layout(&self, width: f32, height: f32) -> CameraLayout {
        let preview_aspect = self.prefs.aspect.preview_aspect(self.aspect);
        compute_layout(
            width,
            height,
            self.status_top,
            preview_aspect,
            self.mode == CameraMode::Pro,
        )
    }

    fn animating(&self, now: Instant) -> bool {
        let running = |tween: &Option<Tween>| tween.is_some_and(|tween| tween.running(now));
        running(&self.entered)
            || match self.screen {
                Screen::Camera => {
                    let mark_fading = self.mark.as_ref().is_some_and(|mark| {
                        let locked = self.pro.ae_lock || (self.lens && self.pro.af_lock);
                        mark.settle.running(now)
                            || (!locked
                                && now.saturating_duration_since(mark.touched)
                                    >= MARK_VISIBLE.saturating_sub(MARK_FADE)
                                && now.saturating_duration_since(mark.touched) < MARK_VISIBLE)
                    });
                    running(&self.flash)
                        || running(&self.turn)
                        || running(&self.arrival)
                        || running(&self.ui_turn_tween)
                        || self.developing > 0
                        || mark_fading
                }
                Screen::Viewer => self.viewer.animating(now),
                Screen::Grid => false,
            }
    }

    /// A raised round control: its pressed fill is the control colour.
    fn round(&self, id: &'static str, diameter: f32) -> Stateful<gpui::Div> {
        let pressed = solid(self.look.palette.control);
        island(&self.look)
            .id(id)
            .flex_none()
            .size(px(diameter))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .active(move |control| control.bg(pressed))
    }

    fn top_bar(
        &self,
        pos: f32,
        landscape: bool,
        angle_rad: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let look = &self.look;
        let tint = |on: bool| {
            solid(if on {
                look.accent
            } else {
                look.palette.foreground
            })
        };
        let pressed = solid(look.palette.control);
        let button = |id: &'static str| {
            let b = div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .gap(px(2.))
                .rounded_full()
                .cursor_pointer()
                .active(move |button| button.bg(pressed));
            if landscape {
                b.w_full().min_h(px(BAR - 2.0)).py(px(4.))
            } else {
                b.h_full().min_w(px(BAR - 2.0)).px(px(6.))
            }
        };

        let flash_icon = match self.prefs.flash {
            FlashChoice::Off => Icon::FlashOff,
            FlashChoice::Auto => Icon::FlashAuto,
            FlashChoice::On => Icon::Flash,
            FlashChoice::Torch => {
                if self.facing == Facing::Front {
                    Icon::Flash
                } else {
                    Icon::Torch
                }
            }
        };
        let flash_on = self.prefs.flash != FlashChoice::Off;
        let flash = button("flash")
            .child(rotated_icon(flash_icon, px(19.), tint(flash_on), angle_rad))
            .on_click(cx.listener(|this, _, _, cx| this.cycle_flash(cx)));

        let timer_on = self.prefs.timer > 0;
        let timer = button("timer")
            .when(self.recording.is_some(), |b| b.opacity(0.4))
            .child(rotated_icon(
                Icon::Timer,
                px(if timer_on { 17. } else { 19. }),
                tint(timer_on),
                angle_rad,
            ))
            .when(timer_on, |button| {
                button.child(rotated_label(
                    fill("{seconds} s", &[("seconds", &self.prefs.timer.to_string())]),
                    self.font.clone(),
                    12.0,
                    FontWeight::SEMIBOLD,
                    tint(true),
                    angle_rad,
                    30.0,
                    30.0,
                ))
            })
            .on_click(cx.listener(|this, _, _, cx| this.cycle_timer(cx)));

        let aspect_non_default = self.prefs.aspect != prefs::AspectRatio::Sensor;
        let aspect = button("aspect")
            .when(self.recording.is_some(), |b| b.opacity(0.4))
            .child(rotated_label(
                self.prefs.aspect.label_key(),
                self.font.clone(),
                12.5,
                FontWeight::SEMIBOLD,
                tint(aspect_non_default),
                angle_rad,
                36.0,
                36.0,
            ))
            .on_click(cx.listener(|this, _, _, cx| this.cycle_aspect(cx)));

        let mode_btn = if self.mode == CameraMode::Video {
            let high_fps = self.prefs.video_fps == 60;
            button("video-fps")
                .when(self.recording.is_some(), |b| b.opacity(0.4))
                .child(rotated_label(
                    fill("{fps} fps", &[("fps", &self.prefs.video_fps.to_string())]),
                    self.font.clone(),
                    11.0,
                    FontWeight::SEMIBOLD,
                    tint(high_fps),
                    angle_rad,
                    38.0,
                    38.0,
                ))
                .on_click(cx.listener(|this, _, _, cx| this.cycle_capture_or_fps(cx)))
        } else {
            let (glyph, text, lit) = match self.prefs.capture_mode {
                CaptureModeChoice::AutoHdr => (Some(Icon::Hdr), None, true),
                CaptureModeChoice::Fast => (None, Some(tr("Fast")), false),
                CaptureModeChoice::Night => (Some(Icon::Night), None, true),
                CaptureModeChoice::Dro => (None, Some(tr("DRO")), true),
                CaptureModeChoice::ExpoBracket => (None, Some(tr("AEB")), true),
            };
            button("capture-mode")
                .children(glyph.map(|g| rotated_icon(g, px(19.), tint(lit), angle_rad)))
                .children(text.map(|label| {
                    rotated_label(
                        label,
                        self.font.clone(),
                        12.0,
                        FontWeight::SEMIBOLD,
                        tint(lit),
                        angle_rad,
                        36.0,
                        36.0,
                    )
                }))
                .on_click(cx.listener(|this, _, _, cx| this.cycle_capture_or_fps(cx)))
        };

        let settings_btn = button("settings")
            .when(self.recording.is_some(), |b| b.opacity(0.4))
            .child(rotated_icon(
                Icon::Settings,
                px(19.),
                tint(self.settings_open),
                angle_rad,
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                if this.recording.is_some() {
                    return;
                }
                this.settings_open = !this.settings_open;
                this.zoom_slider_open = false;
                this.haptics.tick();
                cx.notify();
            }));

        if landscape {
            div()
                .absolute()
                .left(px(pos))
                .top(px(self.status_top + INSET))
                .bottom(px(INSET))
                .w(px(BAR))
                .flex()
                .flex_col()
                .justify_center()
                .child(
                    island(look)
                        .w_full()
                        .rounded_full()
                        .p(px(2.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(2.))
                        .child(flash)
                        .child(timer)
                        .child(aspect)
                        .child(mode_btn)
                        .child(settings_btn),
                )
        } else {
            div()
                .absolute()
                .top(px(pos))
                .left_0()
                .right_0()
                .h(px(BAR))
                .flex()
                .justify_center()
                .child(
                    island(look)
                        .h_full()
                        .rounded_full()
                        .p(px(2.))
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(flash)
                        .child(timer)
                        .child(aspect)
                        .child(mode_btn)
                        .child(settings_btn),
                )
        }
    }

    fn preview(
        &self,
        bounds: (f32, f32, f32, f32),
        angle_rad: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (left, top, width, height) = bounds;
        let look = &self.look;
        // GPUI clips to rectangles: everything inside takes the radius too.
        let radius = px(look.group_radius());
        let layer = || div().absolute().inset_0().rounded(radius);
        let mut area = div()
            .id("preview")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .h(px(height))
            .rounded(radius)
            .overflow_hidden()
            .bg(solid(look.palette.canvas))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                let at = event.position();
                let x = (f32::from(at.x) - left) / width.max(1.0);
                let y = (f32::from(at.y) - top) / height.max(1.0);
                this.focus_at(x.clamp(0.0, 1.0), y.clamp(0.0, 1.0), cx);
            }));

        // 1. Live camera frame (with blur while switching/opening).
        if let Some(image) = &self.preview
            && !matches!(self.state, State::Failed(_))
        {
            area = area.child(
                img(image.clone())
                    .size_full()
                    .rounded(radius)
                    .object_fit(ObjectFit::Cover),
            );
            if matches!(self.state, State::Opening) {
                area = area.child(
                    layer()
                        .backdrop_blur(px(floating::BACKDROP_BLUR))
                        .bg(color(look.palette.glass, OPENING_TINT)),
                );
            }
        }

        // 2. High-frequency LiveHud entity (zebra/peaking, level, histogram, telemetry, REC timer).
        area = area.child(self.hud.clone());

        // 3. Composition gridlines.
        if let Some(grid) = overlays::grid_overlay(self.prefs.grid, width, height) {
            area = area.child(grid);
        }

        // 4. Pinch-to-zoom gesture listener over the viewfinder.
        let pinch_view = cx.weak_entity();
        let pinch_surface = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |event: &PinchEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble
                        || (event.phase == TouchPhase::Started && !hitbox.is_hovered(window))
                    {
                        return;
                    }
                    let _ = pinch_view.update(cx, |view, cx| view.on_preview_pinch(event, cx));
                });
            },
        )
        .absolute()
        .inset_0();
        area = area.child(pinch_surface);

        // 5. Shutter blink feedback.
        if let Some(flash) = self.flash.filter(|flash| flash.running(now)) {
            let t = flash.progress(now);
            area = area.child(layer().bg(color(0x000000, BLINK * (1.0 - t))));
        }

        // 6. Tap-to-focus ring + EV slider + AE/AF lock chip.
        let focus_locked = self.pro.ae_lock && (!self.lens || self.pro.af_lock);
        if let Some(mark) = self.mark.as_ref().filter(|mark| {
            focus_locked || now.saturating_duration_since(mark.touched) < MARK_VISIBLE
        }) {
            let elapsed = now.saturating_duration_since(mark.touched);
            let alpha = if focus_locked {
                1.0
            } else {
                let fade_start = MARK_VISIBLE.saturating_sub(MARK_FADE);
                if elapsed < fade_start {
                    1.0
                } else {
                    let frac = (elapsed - fade_start).as_secs_f32() / MARK_FADE.as_secs_f32();
                    (1.0 - frac).clamp(0.0, 1.0)
                }
            };
            let scale = MARK_LAND + (1.0 - MARK_LAND) * decelerate(mark.settle.progress(now));
            let state = FocusOverlayState {
                x: mark.x,
                y: mark.y,
                alpha,
                scale,
                ev: self.pro.ev,
                locked: focus_locked,
                show_ev_bar: true,
            };
            let ev_view = cx.weak_entity();
            let lock_view = cx.weak_entity();
            area = area.child(overlays::focus_overlay(
                look,
                width,
                height,
                &state,
                move |new_ev, _, cx| {
                    let _ = ev_view.update(cx, |view, cx| {
                        view.set_ev(new_ev, cx);
                        let touched = Instant::now();
                        if let Some(m) = &mut view.mark {
                            m.touched = touched;
                        }
                        if !(view.pro.ae_lock && (!view.lens || view.pro.af_lock)) {
                            view.schedule_mark_expiry(touched, cx);
                        }
                    });
                },
                move |_, cx| {
                    let _ = lock_view.update(cx, |view, cx| view.toggle_focus_lock(cx));
                },
            ));
        }

        // 7. Self-timer countdown numeral.
        if let Some(end) = self.countdown {
            let left_sec = end
                .saturating_duration_since(now)
                .as_secs_f32()
                .ceil()
                .max(1.0) as u32;
            area = area.child(
                layer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(rotated_label(
                        format!("{left_sec}"),
                        self.font.clone(),
                        120.0,
                        FontWeight::LIGHT,
                        solid(0xffffff),
                        angle_rad,
                        160.0,
                        160.0,
                    )),
            );
        }

        // 8. Error overlay.
        if let State::Failed(message) = &self.state {
            area = area.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(24.))
                    .child(
                        island(look)
                            .p(px(16.))
                            .text_size(px(15.))
                            .text_color(solid(look.palette.foreground))
                            .child(message.clone()),
                    ),
            );
        }

        // 9. Expandable zoom slider + lens chips pill.
        if self.zoom_slider_open {
            area = area.child(self.zoom_slider(cx));
        }
        area.child(self.lens_buttons(angle_rad, cx))
    }

    fn zoom_slider(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let look = &self.look;
        let (min_z, max_z) = self.zoom_range();
        let cur = self.total_zoom().clamp(min_z, max_z);
        let level = ((cur / min_z).ln() / (max_z / min_z).ln()).clamp(0.0, 1.0);
        let handle = 16.0f32;
        let view = cx.weak_entity();

        let touch = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                let level_at = move |x: Pixels| {
                    let usable = (bounds.size.width - px(handle)).max(px(1.));
                    ((x - bounds.left() - px(handle / 2.)) / usable).clamp(0.0, 1.0)
                };
                let (t_view, t_hb) = (view.clone(), hitbox.clone());
                window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                    let started = event.phase == TouchPhase::Started;
                    if phase != DispatchPhase::Bubble || (started && !t_hb.is_hovered(window)) {
                        return;
                    }
                    let done = matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled);
                    let claimed = t_view
                        .update(cx, |this, cx| {
                            if started {
                                this.zoom_slider_dragging = true;
                                this.zoom_slider_detent = None;
                            } else if !this.zoom_slider_dragging {
                                return false;
                            }
                            this.apply_zoom_slider(level_at(event.position.x), done, cx);
                            true
                        })
                        .unwrap_or(false);
                    if started && claimed {
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                });
                let down_view = view.clone();
                let down_hb = hitbox.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase.bubble()
                        && event.button == MouseButton::Left
                        && down_hb.is_hovered(window)
                    {
                        let _ = down_view.update(cx, |this, cx| {
                            this.zoom_slider_dragging = true;
                            this.zoom_slider_detent = None;
                            this.apply_zoom_slider(level_at(event.position.x), false, cx);
                        });
                    }
                });
                let move_view = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase.bubble() && event.pressed_button == Some(MouseButton::Left) {
                        let _ = move_view.update(cx, |this, cx| {
                            if this.zoom_slider_dragging {
                                this.apply_zoom_slider(level_at(event.position.x), false, cx);
                            }
                        });
                    }
                });
                let up_view = view.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase.bubble() && event.button == MouseButton::Left {
                        let _ = up_view.update(cx, |this, cx| {
                            if this.zoom_slider_dragging {
                                this.apply_zoom_slider(level_at(event.position.x), true, cx);
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .inset_0();

        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(12. + ZOOM + 14.))
            .flex()
            .justify_center()
            .child(
                div()
                    .id("zoom-slider-pill")
                    .occlude()
                    .w(px(236.))
                    .h(px(34.))
                    .px(px(12.))
                    .rounded_full()
                    .backdrop_blur(px(floating::BACKDROP_BLUR))
                    .bg(color(look.palette.glass, ZOOM_TINT + 0.14))
                    .border(px(floating::EDGE_WIDTH))
                    .border_color(color(look.palette.foreground, look.palette.edge_alpha))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .h_full()
                            .cursor_pointer()
                            .child(
                                div()
                                    .absolute()
                                    .left(px(handle / 2.))
                                    .right(px(handle / 2.))
                                    .top_0()
                                    .bottom_0()
                                    .child(
                                        div()
                                            .absolute()
                                            .left_0()
                                            .right_0()
                                            .top(px((34. - 3.) / 2.))
                                            .h(px(3.))
                                            .rounded_full()
                                            .bg(color(0xffffff, 0.25)),
                                    )
                                    .child(
                                        div()
                                            .absolute()
                                            .left_0()
                                            .w(relative(level))
                                            .top(px((34. - 3.) / 2.))
                                            .h(px(3.))
                                            .rounded_full()
                                            .bg(solid(look.accent)),
                                    )
                                    .child(
                                        div()
                                            .absolute()
                                            .left(relative(level))
                                            .ml(-px(handle / 2.))
                                            .top(px((34. - handle) / 2.))
                                            .size(px(handle))
                                            .rounded_full()
                                            .bg(solid(look.accent))
                                            .border(px(2.))
                                            .border_color(solid(0x000000)),
                                    ),
                            )
                            .child(touch),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(36.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(solid(look.accent))
                            .child(zoom_label(cur, true)),
                    ),
            )
    }

    /// The lenses on the preview, on glass over the picture: .6, 1 and 2
    /// with an ultrawide, plus a live readout chip when pinched or slid
    /// between stops. Tapping the active stop toggles the continuous zoom slider.
    fn lens_buttons(&self, angle_rad: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let look = &self.look;
        let lenses = self.lenses();
        let total = self.total_zoom();
        let matches_stop = lenses.iter().any(|(id, crop, _)| {
            self.camera.as_deref() == Some(id.as_str()) && (*crop - self.zoom).abs() < 0.05
        });

        let buttons = lenses
            .into_iter()
            .enumerate()
            .map(|(index, (id, crop, zoom))| {
                let chosen =
                    self.camera.as_deref() == Some(id.as_str()) && (crop - self.zoom).abs() < 0.05;
                let ink = solid(if chosen {
                    look.accent
                } else {
                    look.palette.foreground
                });
                div()
                    .id(("lens", index))
                    .size(px(ZOOM))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(chosen, |button| {
                        button.bg(color(look.palette.glass, ZOOM_TINT + 0.12))
                    })
                    .child(rotated_label(
                        zoom.map_or_else(|| tr("Macro").to_string(), |z| zoom_label(z, chosen)),
                        self.font.clone(),
                        if chosen { 13.0 } else { 12.0 },
                        FontWeight::SEMIBOLD,
                        ink,
                        angle_rad,
                        ZOOM,
                        ZOOM,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let already = this.camera.as_deref() == Some(id.as_str())
                            && (crop - this.zoom).abs() < 0.05;
                        if already {
                            this.zoom_slider_open = !this.zoom_slider_open;
                            this.haptics.tick();
                            cx.notify();
                        } else {
                            this.pick(&id, crop, cx);
                        }
                    }))
            });

        let custom_chip = (!matches_stop).then(|| {
            div()
                .id("lens-live-zoom")
                .h(px(ZOOM))
                .min_w(px(ZOOM + 4.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(color(look.palette.glass, ZOOM_TINT + 0.16))
                .child(rotated_label(
                    zoom_label(total, true),
                    self.font.clone(),
                    12.0,
                    FontWeight::SEMIBOLD,
                    solid(look.accent),
                    angle_rad,
                    ZOOM + 4.0,
                    ZOOM,
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.zoom_slider_open = !this.zoom_slider_open;
                    this.haptics.tick();
                    cx.notify();
                }))
        });

        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(12.))
            .flex()
            .justify_center()
            .child(
                div()
                    .occlude()
                    .p(px(3.))
                    .gap(px(4.))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .backdrop_blur(px(floating::BACKDROP_BLUR))
                    .bg(color(look.palette.glass, ZOOM_TINT))
                    .children(buttons)
                    .children(custom_chip),
            )
    }

    fn mode_strip(
        &self,
        left: f32,
        right: f32,
        top: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let look = &self.look;
        let modes = [
            (CameraMode::Photo, tr("Photo")),
            (CameraMode::Pro, tr("Pro")),
            (CameraMode::Video, tr("Video")),
        ];
        let recording = self.recording.is_some();
        div()
            .absolute()
            .top(px(top))
            .left(px(left))
            .right(px(right))
            .h(px(MODE_STRIP_HEIGHT))
            .flex()
            .items_center()
            .justify_center()
            .when(recording, |d| d.opacity(0.35))
            .child(
                island(look)
                    .h_full()
                    .rounded_full()
                    .p(px(3.))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .children(modes.into_iter().enumerate().map(|(i, (mode, label))| {
                        let active = self.mode == mode;
                        div()
                            .id(("mode", i))
                            .h_full()
                            .px(px(14.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(active, |d| d.bg(solid(look.palette.control)))
                            .text_size(px(13.))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(solid(if active {
                                if mode == CameraMode::Video {
                                    palette::DESTRUCTIVE
                                } else {
                                    look.accent
                                }
                            } else {
                                look.palette.secondary
                            }))
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.switch_mode(mode, cx);
                            }))
                    })),
            )
    }

    /// The last photo / pause button, the shutter / record button, and the
    /// camera switch / video snapshot button, centred under the mode strip
    /// (or stacked vertically on the right edge in a cramped landscape window).
    fn controls(
        &self,
        room: (f32, f32),
        landscape: bool,
        angle_rad: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let look = &self.look;
        let foreground = look.palette.foreground;
        let ready = matches!(self.state, State::Live) && !self.capturing;
        let is_video_mode = self.mode == CameraMode::Video;
        let rec = self.recording;

        let left_control = if let Some(status) = rec {
            let pause_icon = if status.paused {
                Icon::Play
            } else {
                Icon::Hold
            };
            Some(
                self.round("video-pause", SIDE)
                    .child(rotated_icon(
                        pause_icon,
                        px(ICON),
                        solid(foreground),
                        angle_rad,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_video_pause(cx))),
            )
        } else {
            let first_path = self.photos.first();
            let is_vid = first_path.is_some_and(|p| library::is_video(p));
            let newest = first_path
                .and_then(|path| self.thumbnails.get(path))
                .cloned();
            newest.map(|thumbnail| {
                let grow = self
                    .arrival
                    .map_or(1.0, |arrival| decelerate(arrival.progress(now)));
                let size = SIDE * (ARRIVAL_FROM + (1.0 - ARRIVAL_FROM) * grow);
                let radius = px(SIDE_RADIUS * size / SIDE);
                div()
                    .id("last")
                    .flex_none()
                    .size(px(SIDE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .active(|last| last.opacity(0.7))
                    .child(
                        div()
                            .relative()
                            .size(px(size))
                            .child(
                                img(thumbnail)
                                    .size_full()
                                    .rounded(radius)
                                    .object_fit(ObjectFit::Cover),
                            )
                            .when(is_vid && self.developing == 0, |frame| {
                                frame.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .rounded(radius)
                                        .bg(color(0x000000, 0.32))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(rotated_icon(
                                            Icon::Play,
                                            px(18.),
                                            solid(0xffffff),
                                            angle_rad,
                                        )),
                                )
                            })
                            .when(self.developing > 0, |frame| {
                                frame.child(self.developing_arc(radius))
                            }),
                    )
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_viewer(0, false, window, cx)),
                    )
            })
        };

        let disc = if is_video_mode {
            let red = palette::DESTRUCTIVE;
            if rec.is_some() {
                div().size(px(STOP)).rounded(px(7.)).bg(solid(red))
            } else {
                div().size(px(RELEASE)).rounded_full().bg(color(
                    red,
                    if ready && self.video_available {
                        1.0
                    } else {
                        0.4
                    },
                ))
            }
        } else if self.sequence_active() {
            div().size(px(STOP)).rounded(px(6.)).bg(solid(foreground))
        } else {
            let release = if self.capturing {
                RELEASE_BUSY
            } else {
                RELEASE
            };
            div()
                .size(px(release))
                .rounded_full()
                .bg(color(foreground, if ready { 1.0 } else { 0.4 }))
        };

        let raw_badge = (!is_video_mode && (self.prefs.save_raw_dng || self.prefs.save_raw_burst))
            .then(|| {
                div()
                    .absolute()
                    .top(-px(8.))
                    .right(-px(8.))
                    .size(px(26.))
                    .rounded_full()
                    .bg(solid(look.accent))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(rotated_label(
                        tr("RAW"),
                        self.font.clone(),
                        9.0,
                        FontWeight::BOLD,
                        solid(0x000000),
                        angle_rad,
                        26.0,
                        26.0,
                    ))
            });

        let shutter = div()
            .id("shutter")
            .group("shutter")
            .relative()
            .flex_none()
            .size(px(SHUTTER))
            .rounded_full()
            .border(px(RING))
            .border_color(solid(foreground))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(
                div()
                    .id("release")
                    .child(disc)
                    .when(ready && !self.sequence_active() && rec.is_none(), |disc| {
                        disc.group_active("shutter", |disc| disc.size(px(RELEASE_PRESSED)))
                    }),
            )
            .children(raw_badge)
            .on_click(cx.listener(|this, _, _, cx| this.release(cx)));

        let right_control = if let Some(status) = rec {
            let mic_icon = if status.has_audio {
                Icon::Microphone
            } else {
                Icon::Mute
            };
            let mic_tint = if status.has_audio {
                look.accent
            } else {
                look.palette.secondary
            };
            self.round("video-snapshot", SIDE)
                .relative()
                .child(rotated_icon(
                    Icon::Camera,
                    px(ICON),
                    solid(foreground),
                    angle_rad,
                ))
                .child(
                    div()
                        .absolute()
                        .bottom(-px(2.))
                        .right(-px(2.))
                        .size(px(20.))
                        .rounded_full()
                        .bg(solid(look.palette.raised))
                        .border(px(1.))
                        .border_color(solid(0x000000))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(rotated_icon(mic_icon, px(11.), solid(mic_tint), angle_rad)),
                )
                .on_click(cx.listener(|this, _, _, cx| this.snapshot_video(cx)))
        } else {
            let turn = self.turn.map_or(0.0, |turn| decelerate(turn.progress(now)));
            self.round("flip", SIDE)
                .child(
                    icon(Icon::Flip, px(ICON), solid(foreground)).with_transformation(
                        Transformation::rotate(radians(std::f32::consts::PI * turn + angle_rad)),
                    ),
                )
                .on_click(cx.listener(|this, _, _, cx| this.switch(cx)))
        };

        if landscape {
            let (left, right) = room;
            let side = |child: Option<Stateful<gpui::Div>>| {
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(child)
            };
            div()
                .absolute()
                .left(px(left))
                .w(px((right - left).max(SHUTTER)))
                .top(px(self.status_top + INSET))
                .bottom(px(INSET))
                .flex()
                .flex_col()
                .items_center()
                .child(side(Some(right_control)))
                .child(shutter)
                .child(side(left_control))
        } else {
            let (top, bottom) = room;
            let side = |child: Option<Stateful<gpui::Div>>| {
                div().flex_1().flex().justify_center().children(child)
            };
            div()
                .absolute()
                .left(px(INSET))
                .right(px(INSET))
                .top(px(top))
                .h(px((bottom - top).max(SHUTTER)))
                .flex()
                .items_center()
                .child(side(left_control))
                .child(shutter)
                .child(side(Some(right_control)))
        }
    }

    /// A turning arc over the last photo while photos are developed.
    fn developing_arc(&self, radius: gpui::Pixels) -> impl IntoElement {
        let turn = epoch().elapsed().as_secs_f32() / SPIN.as_secs_f32();
        div()
            .absolute()
            .inset_0()
            .rounded(radius)
            .bg(color(0x000000, 0.45))
            .flex()
            .items_center()
            .justify_center()
            .child(
                icon(Icon::Progress, px(ICON), solid(0xffffff)).with_transformation(
                    Transformation::rotate(radians(std::f32::consts::TAU * turn.fract())),
                ),
            )
    }

    /// A chip a gutter under the preview: active bracket/repeat progress,
    /// what was just done, or that photos are developing.
    fn notice(&self, left: f32, right: f32, top: f32, now: Instant) -> Option<impl IntoElement> {
        let long_capture = self.capturing
            && (self.prefs.capture_mode == CaptureModeChoice::Night
                || (self
                    .prefs
                    .low_light_brighten
                    .active_for(self.prefs.capture_mode)
                    && self.telemetry.is_some_and(|t| t.low_light)));
        let text: SharedString = if let Some(bracket) = &self.bracket {
            fill(
                "Bracket {index} of {total}",
                &[
                    ("index", &bracket.index.to_string()),
                    ("total", &bracket.total.to_string()),
                ],
            )
            .into()
        } else if long_capture {
            tr("Hold still...").into()
        } else if let Some(repeat) = &self.repeat {
            let current = (repeat.done + 1).min(repeat.total);
            fill(
                "Shot {done} of {total}",
                &[
                    ("done", &current.to_string()),
                    ("total", &repeat.total.to_string()),
                ],
            )
            .into()
        } else {
            match &self.notice {
                Some((text, at)) if now - *at < NOTICE => text.clone(),
                _ if self.developing > 1 => fill(
                    "Developing {count} photos",
                    &[("count", &self.developing.to_string())],
                )
                .into(),
                _ if self.developing > 0 => tr("Developing").into(),
                _ => return None,
            }
        };
        Some(
            div()
                .absolute()
                .top(px(top))
                .left(px(left))
                .right(px(right))
                .flex()
                .justify_center()
                .child(
                    chip(&self.look)
                        .bg(solid(self.look.palette.raised))
                        .child(text),
                ),
        )
    }

    fn camera_screen(
        &self,
        window: &Window,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let size = window.viewport_size();
        let layout = self.camera_layout(f32::from(size.width), f32::from(size.height));
        // When the window itself is already landscape (e.g. desktop, split
        // screen, or older compositor), keep labels upright relative to the
        // window rather than double-rotating them.
        let angle_rad = if layout.landscape {
            0.0
        } else {
            self.ui_angle_deg(now).to_radians()
        };

        let top_bar = self
            .top_bar(layout.top_bar_pos, layout.landscape, angle_rad, cx)
            .into_any_element();
        let preview = self
            .preview(layout.preview, angle_rad, now, cx)
            .into_any_element();
        let notice = self
            .notice(
                layout.notice_pos.0,
                layout.notice_pos.1,
                layout.notice_pos.2,
                now,
            )
            .map(IntoElement::into_any_element);
        let pro_drawer = (self.mode == CameraMode::Pro).then(|| {
            self.pro_drawer(layout.pro_pos.0, layout.pro_pos.1, layout.pro_pos.2, cx)
                .into_any_element()
        });
        let mode_strip = self
            .mode_strip(layout.mode_pos.0, layout.mode_pos.1, layout.mode_pos.2, cx)
            .into_any_element();
        let controls = self
            .controls(layout.controls_range, layout.landscape, angle_rad, now, cx)
            .into_any_element();

        let settings_overlay = self.settings_open.then(|| {
            let view = cx.weak_entity();
            settings::settings_sheet(
                &self.look,
                &self.prefs,
                self.photos.locked(),
                self.gps_status,
                self.video_available,
                move |change, window, cx| {
                    let _ = view.update(cx, |this, cx| this.apply_setting(change, window, cx));
                },
            )
        });

        div()
            .size_full()
            .relative()
            .child(top_bar)
            .child(preview)
            .children(pro_drawer)
            .children(notice)
            .child(mode_strip)
            .child(controls)
            .children(
                self.screen_flash
                    .then(|| overlays::screen_flash_overlay(1.0)),
            )
            .children(settings_overlay)
    }
}

/// Minimum vertical room required for the portrait layout before switching to
/// the horizontal side-rail fallback (split screen, desktop resize, or a
/// compositor without per-surface orientation lock).
const MIN_PORTRAIT_PREVIEW_ROOM: f32 = 180.0;

#[derive(Clone, Copy, Debug, PartialEq)]
struct CameraLayout {
    landscape: bool,
    preview: (f32, f32, f32, f32),
    /// Top inset in portrait, left inset in landscape.
    top_bar_pos: f32,
    /// `(top, bottom)` in portrait, `(left, right)` in landscape.
    controls_range: (f32, f32),
    /// `(left, right, top)` inset rectangle for the mode strip.
    mode_pos: (f32, f32, f32),
    /// `(left, right, top)` inset rectangle for the Pro drawer.
    pro_pos: (f32, f32, f32),
    /// `(left, right, top)` inset rectangle for status/progress chips.
    notice_pos: (f32, f32, f32),
}

fn portrait_controls_reserve(is_pro: bool) -> f32 {
    let pro_room = if is_pro {
        PRO_DRAWER_HEIGHT + INSET
    } else {
        0.0
    };
    GESTURE_INSET + SHUTTER + 16.0 + MODE_STRIP_HEIGHT + CHIP_ROOM + pro_room
}

fn compute_layout(
    width: f32,
    height: f32,
    status_top: f32,
    preview_aspect: f32,
    is_pro: bool,
) -> CameraLayout {
    let aspect = preview_aspect.max(0.1);
    let above = status_top + 2.0 * INSET + BAR;
    let below = portrait_controls_reserve(is_pro);
    let portrait_room = height - above - below;

    if width > height && portrait_room < MIN_PORTRAIT_PREVIEW_ROOM {
        let left_rail = INSET + BAR + INSET;
        let right_rail = INSET + SHUTTER + INSET;
        let center_w = (width - left_rail - right_rail).max(1.0);
        let top_pad = status_top + INSET;
        let bottom_pad = INSET;
        let mode_top = (height - bottom_pad - MODE_STRIP_HEIGHT).max(top_pad);
        let pro_top = (mode_top - PRO_DRAWER_HEIGHT - 6.0).max(top_pad);
        let center_bottom = if is_pro {
            pro_top - 6.0
        } else {
            mode_top - 6.0
        };
        let avail_h = (center_bottom - top_pad).max(1.0);

        let mut preview_h = avail_h;
        let mut preview_w = (preview_h / aspect).max(1.0);
        if preview_w > center_w {
            preview_w = center_w;
            preview_h = (preview_w * aspect).max(1.0);
        }
        let preview_x = left_rail + (center_w - preview_w) / 2.0;
        let preview_y = top_pad + (avail_h - preview_h) / 2.0;

        CameraLayout {
            landscape: true,
            preview: (preview_x, preview_y, preview_w, preview_h),
            top_bar_pos: INSET,
            controls_range: (width - right_rail + INSET, width - INSET),
            mode_pos: (left_rail, right_rail, mode_top),
            pro_pos: (left_rail, right_rail, pro_top),
            notice_pos: (left_rail, right_rail, top_pad + 6.0),
        }
    } else {
        let room = portrait_room.max(0.0);
        let mut preview_width = (width - 2.0 * INSET).max(1.0);
        let mut preview_height = preview_width * aspect;
        if preview_height > room {
            preview_height = room;
            preview_width = (preview_height / aspect).max(1.0);
        }
        let max_top = (height - below - preview_height).max(above);
        let top = ((height - preview_height) / 2.0).clamp(above, max_top);
        let preview = (
            (width - preview_width) / 2.0,
            top,
            preview_width,
            preview_height,
        );
        let below_y = preview.1 + preview.3;
        let bar_top = ((preview.1 - status_top - BAR) / 2.0 + status_top).max(status_top + INSET);
        let bottom_edge = height - GESTURE_INSET;
        let shutter_top = (bottom_edge - SHUTTER - 12.0).max(below_y);
        let mode_top = (shutter_top - MODE_STRIP_HEIGHT - 6.0).max(below_y);
        let pro_top = (mode_top - PRO_DRAWER_HEIGHT - INSET).max(below_y + 4.0);

        CameraLayout {
            landscape: false,
            preview,
            top_bar_pos: bar_top,
            controls_range: (shutter_top, bottom_edge),
            mode_pos: (0.0, 0.0, mode_top),
            pro_pos: (INSET, INSET, pro_top),
            notice_pos: (0.0, 0.0, below_y + 3.0),
        }
    }
}

fn rotated_icon(glyph: Icon, size: Pixels, tint: Hsla, angle_rad: f32) -> impl IntoElement {
    let el = icon(glyph, size, tint);
    if angle_rad.abs() < 1e-4 {
        el
    } else {
        el.with_transformation(Transformation::rotate(radians(angle_rad)))
    }
}

#[allow(clippy::too_many_arguments)]
fn rotated_label(
    text: impl Into<SharedString>,
    mut font: Font,
    font_size: f32,
    weight: FontWeight,
    tint: Hsla,
    angle_rad: f32,
    box_w: f32,
    box_h: f32,
) -> AnyElement {
    let text: SharedString = text.into();
    font.weight = weight;
    let line_height = px(font_size * 1.25);
    let paint_text = text.clone();
    let paint_font = font;
    div()
        .flex_none()
        .w(px(box_w))
        .h(px(box_h))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    let run = TextRun {
                        len: paint_text.len(),
                        font: paint_font.clone(),
                        color: tint,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped = window.text_system().shape_line(
                        paint_text.clone(),
                        px(font_size),
                        &[run],
                        None,
                    );
                    let center = bounds.center();
                    let origin = point(center.x - shaped.width / 2.0, center.y - line_height / 2.0);
                    let transform = if angle_rad.abs() < 1e-4 {
                        Transformation::default()
                    } else {
                        Transformation::rotate(radians(angle_rad))
                    };
                    let _ = shaped.paint_transformed(
                        origin,
                        line_height,
                        TextAlign::Left,
                        None,
                        center,
                        transform,
                        window,
                        cx,
                    );
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// A zoom as a lens button shows it: ".6" and "2", and chosen "0.6×" and
/// "2×".
fn zoom_label(zoom: f32, chosen: bool) -> String {
    let rounded = (zoom * 10.0).round() / 10.0;
    let number = if (rounded - rounded.round()).abs() < 0.01 {
        format!("{:.0}", rounded)
    } else {
        format!("{rounded:.1}")
    };
    if chosen {
        format!("{number}×")
    } else {
        number.trim_start_matches('0').to_string()
    }
}

/// A fixed instant for motion that only turns, such as the developing arc.
fn epoch() -> Instant {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

impl Render for Camera {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        if let Some((_, at)) = self.notice {
            if now.saturating_duration_since(at) >= NOTICE {
                self.notice = None;
                self.notice_scheduled = None;
                self._notice_clear = None;
            } else if self.notice_scheduled != Some(at) {
                self.notice_scheduled = Some(at);
                let wait = NOTICE.saturating_sub(now.saturating_duration_since(at));
                self._notice_clear = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |view, cx| {
                        if view.notice.as_ref().is_some_and(|(_, t)| *t == at) {
                            view.notice = None;
                            view.notice_scheduled = None;
                            cx.notify();
                        }
                    });
                }));
            }
        }
        if let Some(tween) = self.ui_turn_tween {
            let angle = self.ui_angle_deg(now);
            if !tween.running(now) {
                self.ui_turn_to = self.device_orientation.ui_angle_deg();
                self.ui_turn_from = self.ui_turn_to;
                self.ui_turn_tween = None;
            }
            self.hud
                .update(cx, |hud, cx| hud.set_orientation_angle(angle, cx));
        }
        if self.animating(now) {
            window.request_animation_frame();
        }
        let entered = self.entered.map_or(1.0, |entered| entered.progress(now));
        let screen = match self.screen {
            Screen::Camera => self.camera_screen(window, now, cx).into_any_element(),
            Screen::Viewer => self.viewer_screen(window, now, cx).into_any_element(),
            Screen::Grid => self.grid_screen(cx).into_any_element(),
        };
        div()
            .size_full()
            .relative()
            .key_context("Camera")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::back))
            .on_action(cx.listener(Self::on_shutter_action))
            .on_action(cx.listener(Self::on_volume_up))
            .on_action(cx.listener(Self::on_volume_down))
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_prev_photo))
            .on_action(cx.listener(Self::on_next_photo))
            .bg(solid(0x000000))
            .font(self.font.clone())
            .text_color(solid(self.look.palette.foreground))
            .line_height(relative(1.3))
            .child(div().size_full().opacity(entered).child(screen))
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn portrait_phone_uses_vertical_layout_with_full_preview() {
        let layout = compute_layout(412.0, 915.0, 32.0, 4.0 / 3.0, false);
        assert!(!layout.landscape);
        assert!(layout.preview.2 > 380.0);
        assert!(layout.preview.3 > 500.0);
        assert!(layout.preview.1 >= 32.0 + 2.0 * INSET + BAR);
        assert!(layout.preview.1 + layout.preview.3 <= layout.mode_pos.2);
    }

    #[test]
    fn cramped_landscape_viewport_switches_to_side_rails_and_preserves_preview() {
        for is_pro in [false, true] {
            let layout = compute_layout(915.0, 412.0, 32.0, 4.0 / 3.0, is_pro);
            assert!(
                layout.landscape,
                "expected landscape fallback (pro={is_pro})"
            );
            let (px, py, pw, ph) = layout.preview;
            assert!(pw >= 140.0, "preview width collapsed: {pw} (pro={is_pro})");
            assert!(ph >= 180.0, "preview height collapsed: {ph} (pro={is_pro})");
            let left_rail = INSET + BAR + INSET;
            let right_rail = INSET + SHUTTER + INSET;
            assert!(px >= left_rail - 0.01);
            assert!(px + pw <= 915.0 - right_rail + 0.01);
            let bottom_limit = if is_pro {
                layout.pro_pos.2
            } else {
                layout.mode_pos.2
            };
            assert!(py + ph <= bottom_limit + 0.01);
        }
    }

    #[test]
    fn tall_desktop_window_keeps_portrait_layout() {
        let layout = compute_layout(1280.0, 720.0, 0.0, 4.0 / 3.0, false);
        assert!(!layout.landscape);
        assert!(layout.preview.2 > 300.0);
        assert!(layout.preview.3 > 400.0);
    }
}
