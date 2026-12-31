//! The camera thread. braun (Phonewave's camera service) finds the cameras,
//! streams them and develops the photos; this thread opens the camera the
//! window picks, passes on what the window asks, turns braun's previews into
//! images, feeds live video recording and frame analysis, and names the saved
//! photos. The window talks to it through `Command`s and hears back through
//! `Event`s.

use std::collections::HashMap;
use std::io::BufWriter;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use braun::client::{self, Info, Session};
use braun::proto::{CaptureConfig, FocusMode, OrientationMode, Reply, Request, Telemetry, WbMode};
use gpui::RenderImage;
use image::{Frame, RgbImage, RgbaImage};

use crate::analysis::AnalysisTx;
use crate::video::{Recorder, VideoConfig, VideoQuality, VideoStatus};

/// Interval between periodic `Event::VideoStatus` updates while recording.
const VIDEO_STATUS_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Facing {
    Back,
    Front,
}

impl Facing {
    pub fn other(self) -> Self {
        match self {
            Facing::Back => Facing::Front,
            Facing::Front => Facing::Back,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Facing::Back => "back",
            Facing::Front => "front",
        }
    }

    pub fn of(camera: &Info) -> Self {
        if camera.facing == Facing::Front.name() {
            Facing::Front
        } else {
            Facing::Back
        }
    }

    /// The cameras facing this way that are cameras to show: not auxiliary
    /// ones.
    pub fn cameras(self, cameras: &[Info]) -> impl Iterator<Item = &Info> {
        cameras
            .iter()
            .filter(move |camera| Facing::of(camera) == self && camera.role != "auxiliary")
    }

    /// The camera to open facing this way: its main one, a macro last.
    pub fn camera(self, cameras: &[Info]) -> Option<&Info> {
        self.cameras(cameras)
            .find(|camera| camera.role == "main")
            .or_else(|| self.cameras(cameras).find(|camera| camera.role != "macro"))
            .or_else(|| self.cameras(cameras).next())
    }
}

/// Parameters for a single still capture.
#[derive(Clone, Debug)]
pub struct ShootRequest {
    pub size: Option<(u32, u32)>,
    pub save_dng: bool,
    pub save_raw_burst: bool,
    pub capture: CaptureConfig,
}

pub enum Command {
    /// Open camera `id`.
    Open(String),
    /// The window is hidden (true) or shown again: the camera closes while
    /// no one can see it.
    Hide(bool),
    /// Focus on this point of the preview, 0 to 1 across and down.
    Focus(f32, f32),
    /// Crop the middle `1 / zoom` of the frame, in the preview and the
    /// photos.
    Zoom(f32),
    /// Capture a still photo.
    Shoot(ShootRequest),
    /// Exposure compensation in EV stops (-3.0..=3.0).
    SetEv(f32),
    /// Spot metering point in preview 0..1 space, or `None` for matrix metering.
    Meter(Option<(f32, f32)>),
    /// Lock auto exposure, auto focus, and/or auto white balance.
    SetLocks {
        ae: bool,
        af: bool,
        awb: bool,
    },
    /// Override exposure time and/or analogue gain (`None` leaves that axis on auto).
    SetManualExposure {
        exposure_us: Option<u32>,
        gain: Option<f32>,
    },
    /// White balance mode.
    SetWhiteBalance(WbMode),
    /// Focus control mode.
    SetFocusMode(FocusMode),
    /// Update capture configuration (e.g. flash/torch mode immediately).
    SetCapture(CaptureConfig),
    /// Physical clockwise turn of the phone (`0`, `90`, `180`, `270`). Live
    /// preview stays at the camera's natural mount orientation while captured
    /// still photos and snapshots are saved upright for this turn.
    SetDeviceTurn(u16),
    /// Start MP4 video recording from live preview frames.
    StartVideo {
        fps: u32,
        quality: VideoQuality,
        record_audio: bool,
        rotation_cw: u16,
    },
    PauseVideo,
    ResumeVideo,
    StopVideo,
    CancelVideo,
    /// Save the latest live BGRA preview frame as a JPEG while recording video.
    SnapshotVideo,
}

pub enum Event {
    /// The cameras braun offers.
    Cameras(Vec<Info>),
    /// Camera `id` is open: its upright dimensions are `width` x `height`,
    /// its frame upright is `aspect` times as tall as it is wide, and it can
    /// focus if it has a `lens`.
    Opened {
        id: String,
        width: u32,
        height: u32,
        aspect: f32,
        lens: bool,
    },
    Preview(Arc<RenderImage>),
    Telemetry(Telemetry),
    /// The burst is in; the photo is being developed.
    Captured,
    /// A photo is whole, and when its shutter was released.
    Saved(PathBuf, Instant),
    /// A photo failed; the camera goes on.
    PhotoFailed(String),
    /// Periodic video recording status, or `None` when not recording.
    VideoStatus(Option<VideoStatus>),
    /// A recorded video was finalized and saved.
    VideoSaved(PathBuf, Instant),
    /// Starting, pausing, resuming, or finalizing video failed.
    VideoFailed(String),
    /// The camera failed, or braun did.
    Failed(String),
}

/// Commands to the camera thread, which wake it.
#[derive(Clone)]
pub struct Commands {
    sender: async_channel::Sender<Command>,
    wake: Arc<OwnedFd>,
}

impl Commands {
    pub fn try_send(&self, command: Command) -> Result<(), async_channel::TrySendError<Command>> {
        self.sender.try_send(command)?;
        let one = 1u64.to_ne_bytes();
        // SAFETY: writes 8 bytes to the eventfd.
        unsafe { libc::write(self.wake.as_raw_fd(), one.as_ptr().cast(), one.len()) };
        Ok(())
    }
}

/// The camera thread's side of `Commands`.
pub struct Inbox {
    receiver: async_channel::Receiver<Command>,
    wake: Arc<OwnedFd>,
}

pub fn commands() -> (Commands, Inbox) {
    let (sender, receiver) = async_channel::bounded(32);
    // SAFETY: a new eventfd this process owns.
    let wake = Arc::new(unsafe {
        OwnedFd::from_raw_fd(libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK))
    });
    (
        Commands {
            sender,
            wake: wake.clone(),
        },
        Inbox { receiver, wake },
    )
}

/// A photo braun is taking.
struct Shot {
    path: PathBuf,
    /// Where braun writes it, until it is whole.
    partial: PathBuf,
    /// Optional companion DNG `(partial, final_path)` when requested.
    dng: Option<(PathBuf, PathBuf)>,
    /// When the shutter was released.
    at: Instant,
    /// Its burst is in: it no longer needs the camera.
    captured: bool,
}

struct Engine {
    preview_events: async_channel::Sender<Event>,
    control_events: async_channel::Sender<Event>,
    recycle: async_channel::Receiver<Vec<u8>>,
    analysis: AnalysisTx,
    session: Option<Session>,
    cameras: Vec<Info>,
    /// The camera the window picked; until it does, the main back one.
    wanted: Option<String>,
    /// Active camera control state, replayed automatically on reconnect.
    zoom: f32,
    ev: f32,
    meter: Option<(f32, f32)>,
    locks: (bool, bool, bool),
    manual_exposure: (Option<u32>, Option<f32>),
    wb: WbMode,
    focus_mode: FocusMode,
    capture: CaptureConfig,
    /// Physical clockwise turn of the phone (`0`, `90`, `180`, `270`).
    device_turn: u16,
    shown: bool,
    /// The camera asked for and not failed since.
    open: Option<String>,
    /// Upright sensor size reported by `Reply::Opened`.
    opened_size: Option<(u32, u32)>,
    /// Actual BGRA preview stream dimensions from `Reply::Frame`.
    preview_size: Option<(u32, u32)>,
    /// Latest BGRA preview frame kept only while recording video (for `SnapshotVideo`).
    last_frame: Option<(u32, u32, Vec<u8>)>,
    /// Active MP4 recorder, when recording video.
    recorder: Option<Recorder>,
    last_video_status: Instant,
    /// Something failed: nothing is tried again until the window asks for
    /// something, so that two apps never take the camera back and forth.
    stalled: bool,
    shots: HashMap<u32, Shot>,
    next_shot: u32,
}

/// Runs the camera until the window goes away.
pub fn run(
    inbox: Inbox,
    preview_events: async_channel::Sender<Event>,
    control_events: async_channel::Sender<Event>,
    recycle: async_channel::Receiver<Vec<u8>>,
    analysis: AnalysisTx,
) {
    let mut engine = Engine {
        preview_events,
        control_events,
        recycle,
        analysis,
        session: None,
        cameras: Vec::new(),
        wanted: None,
        zoom: 1.0,
        ev: 0.0,
        meter: None,
        locks: (false, false, false),
        manual_exposure: (None, None),
        wb: WbMode::Auto,
        focus_mode: FocusMode::Auto,
        capture: CaptureConfig::default(),
        device_turn: 0,
        shown: true,
        open: None,
        opened_size: None,
        preview_size: None,
        last_frame: None,
        recorder: None,
        last_video_status: Instant::now(),
        stalled: false,
        shots: HashMap::new(),
        next_shot: 1,
    };
    loop {
        engine.catch_up();
        let mut fds = vec![libc::pollfd {
            fd: inbox.wake.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        if let Some(session) = &engine.session {
            fds.push(libc::pollfd {
                fd: session.fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let timeout_ms = if engine.recorder.is_some() { 200 } else { -1 };
        // SAFETY: `fds` holds valid pollfds for the call.
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout_ms) };
        let mut count = [0u8; 8];
        // SAFETY: reads the eventfd's count into 8 bytes.
        unsafe {
            libc::read(
                inbox.wake.as_raw_fd(),
                count.as_mut_ptr().cast(),
                count.len(),
            )
        };
        loop {
            match inbox.receiver.try_recv() {
                Ok(command) => engine.command(command),
                Err(async_channel::TryRecvError::Empty) => break,
                Err(async_channel::TryRecvError::Closed) => {
                    engine.stop_video();
                    return;
                }
            }
        }
        engine.replies();
        engine.maybe_emit_video_status();
        if engine.control_events.is_closed() || engine.preview_events.is_closed() {
            engine.stop_video();
            return;
        }
    }
}

impl Engine {
    fn send_control(&self, event: Event) {
        let _ = self.control_events.try_send(event);
    }

    /// Connects to braun and opens the camera when they should be and are
    /// not, unless stalled.
    fn catch_up(&mut self) {
        if self.stalled {
            return;
        }
        if self.session.is_none() {
            match Session::connect().and_then(|session| Ok((session, client::cameras()?))) {
                Ok((session, cameras)) => {
                    self.send_control(Event::Cameras(cameras.clone()));
                    self.cameras = cameras;
                    self.session = Some(session);
                    self.replay_controls();
                }
                Err(error) => return self.failed(format!("camera service: {error}")),
            }
        }
        if self.shown && self.open.is_none() {
            self.open_wanted();
        }
    }

    /// Replays all active camera controls to braun after a fresh connect or
    /// reconnect.
    fn replay_controls(&mut self) {
        let zoom = self.zoom;
        let ev = self.ev;
        let meter = self.meter;
        let (ae, af, awb) = self.locks;
        let (exposure_us, gain) = self.manual_exposure;
        let wb = self.wb;
        let focus_mode = self.focus_mode;
        let capture = self.capture;
        let device_turn = self.device_turn;

        if !self.send(
            &Request::SetOrientation(OrientationMode::FixedPreview { device_turn }),
            &[],
        ) {
            return;
        }
        if !self.send(&Request::Zoom(zoom), &[]) {
            return;
        }
        if ev != 0.0 && !self.send(&Request::SetEv(ev), &[]) {
            return;
        }
        if meter.is_some() && !self.send(&Request::Meter(meter), &[]) {
            return;
        }
        if (ae || af || awb) && !self.send(&Request::SetLocks { ae, af, awb }, &[]) {
            return;
        }
        if (exposure_us.is_some() || gain.is_some())
            && !self.send(&Request::SetManualExposure { exposure_us, gain }, &[])
        {
            return;
        }
        if wb != WbMode::Auto && !self.send(&Request::SetWhiteBalance(wb), &[]) {
            return;
        }
        if focus_mode != FocusMode::Auto && !self.send(&Request::SetFocusMode(focus_mode), &[]) {
            return;
        }
        let _ = self.send(&Request::SetCapture(capture), &[]);
    }

    fn open_wanted(&mut self) {
        let wanted = self.wanted.clone().or_else(|| {
            Facing::Back
                .camera(&self.cameras)
                .map(|camera| camera.id.clone())
        });
        let Some(id) = wanted else {
            return self.failed("no camera".into());
        };
        if self.send(&Request::Open(id.clone()), &[]) {
            self.open = Some(id);
            self.preview_size = None;
        }
    }

    /// Sends `request`; false if braun is gone.
    fn send(&mut self, request: &Request, fds: &[std::os::fd::BorrowedFd<'_>]) -> bool {
        let Some(session) = &self.session else {
            return false;
        };
        if session.send(request, fds).is_ok() {
            return true;
        }
        self.lost("the camera service stopped".into());
        false
    }

    fn command(&mut self, command: Command) {
        self.stalled = false;
        match command {
            Command::Open(id) => {
                if self.open.as_deref() != Some(id.as_str()) {
                    self.stop_video();
                }
                self.wanted = Some(id);
                if self.shown && self.session.is_some() {
                    self.open_wanted();
                }
            }
            Command::Hide(hidden) => {
                self.shown = !hidden;
                if hidden {
                    self.stop_video();
                    if self.open.take().is_some() {
                        self.send(&Request::Close, &[]);
                    }
                }
            }
            Command::Zoom(zoom) => {
                self.zoom = zoom;
                self.send(&Request::Zoom(zoom), &[]);
            }
            Command::Focus(x, y) => {
                self.send(&Request::Focus(x, y), &[]);
            }
            Command::Shoot(req) => {
                if let Err(error) = self.shoot(req) {
                    self.send_control(Event::PhotoFailed(format!("saving the photo: {error}")));
                }
            }
            Command::SetEv(ev) => {
                self.ev = ev;
                self.send(&Request::SetEv(ev), &[]);
            }
            Command::Meter(point) => {
                self.meter = point;
                self.send(&Request::Meter(point), &[]);
            }
            Command::SetLocks { ae, af, awb } => {
                self.locks = (ae, af, awb);
                self.send(&Request::SetLocks { ae, af, awb }, &[]);
            }
            Command::SetManualExposure { exposure_us, gain } => {
                self.manual_exposure = (exposure_us, gain);
                self.send(&Request::SetManualExposure { exposure_us, gain }, &[]);
            }
            Command::SetWhiteBalance(mode) => {
                self.wb = mode;
                self.send(&Request::SetWhiteBalance(mode), &[]);
            }
            Command::SetFocusMode(mode) => {
                self.focus_mode = mode;
                self.send(&Request::SetFocusMode(mode), &[]);
            }
            Command::SetCapture(config) => {
                self.capture = config;
                self.send(&Request::SetCapture(config), &[]);
            }
            Command::SetDeviceTurn(turn) => {
                let turn = OrientationMode::normalize_turn(turn);
                self.device_turn = turn;
                self.send(
                    &Request::SetOrientation(OrientationMode::FixedPreview { device_turn: turn }),
                    &[],
                );
            }
            Command::StartVideo {
                fps,
                quality,
                record_audio,
                rotation_cw,
            } => {
                self.start_video(fps, quality, record_audio, rotation_cw);
            }
            Command::PauseVideo => {
                if let Some(recorder) = &mut self.recorder {
                    match recorder.pause() {
                        Ok(()) => {
                            let status = recorder.status();
                            self.last_video_status = Instant::now();
                            self.send_control(Event::VideoStatus(Some(status)));
                        }
                        Err(error) => self.send_control(Event::VideoFailed(error)),
                    }
                }
            }
            Command::ResumeVideo => {
                if let Some(recorder) = &mut self.recorder {
                    match recorder.resume() {
                        Ok(()) => {
                            let status = recorder.status();
                            self.last_video_status = Instant::now();
                            self.send_control(Event::VideoStatus(Some(status)));
                        }
                        Err(error) => self.send_control(Event::VideoFailed(error)),
                    }
                }
            }
            Command::StopVideo => {
                self.stop_video();
            }
            Command::CancelVideo => {
                self.cancel_video();
            }
            Command::SnapshotVideo => {
                self.snapshot_video();
            }
        }
    }

    fn start_video(
        &mut self,
        fps: u32,
        quality: VideoQuality,
        record_audio: bool,
        rotation_cw: u16,
    ) {
        if self.recorder.is_some() {
            return;
        }
        let Some((width, height)) = self.preview_size.or_else(|| {
            self.opened_size.map(|(w, h)| {
                let max = w.max(h);
                if max > 1920 {
                    let scale = 1920.0 / max as f32;
                    (
                        (w as f32 * scale).round() as u32,
                        (h as f32 * scale).round() as u32,
                    )
                } else {
                    (w, h)
                }
            })
        }) else {
            self.send_control(Event::VideoStatus(None));
            self.send_control(Event::VideoFailed("camera is not ready".into()));
            return;
        };
        let Some(output_dir) = crate::library::folder() else {
            self.send_control(Event::VideoStatus(None));
            self.send_control(Event::VideoFailed("no home folder".into()));
            return;
        };
        let config = VideoConfig {
            width,
            height,
            fps,
            quality,
            record_audio,
            rotation_cw,
            output_dir,
        };
        match Recorder::start(config) {
            Ok(recorder) => {
                let status = recorder.status();
                self.last_video_status = Instant::now();
                self.recorder = Some(recorder);
                self.send_control(Event::VideoStatus(Some(status)));
            }
            Err(error) => {
                self.send_control(Event::VideoStatus(None));
                self.send_control(Event::VideoFailed(error));
            }
        }
    }

    fn stop_video(&mut self) {
        let Some(recorder) = self.recorder.take() else {
            return;
        };
        self.last_frame = None;
        self.send_control(Event::VideoStatus(None));
        match recorder.stop() {
            Ok(saved) => self.send_control(Event::VideoSaved(saved.path, saved.started_at)),
            Err(error) => self.send_control(Event::VideoFailed(error)),
        }
    }

    fn cancel_video(&mut self) {
        let Some(recorder) = self.recorder.take() else {
            return;
        };
        self.last_frame = None;
        recorder.cancel();
        self.send_control(Event::VideoStatus(None));
    }

    fn maybe_emit_video_status(&mut self) {
        let Some(recorder) = &self.recorder else {
            return;
        };
        let now = Instant::now();
        if now.duration_since(self.last_video_status) >= VIDEO_STATUS_INTERVAL {
            self.last_video_status = now;
            self.send_control(Event::VideoStatus(Some(recorder.status())));
        }
    }

    /// Encodes the most recent BGRA preview frame as a JPEG off the camera
    /// loop so active video recording never drops a frame.
    fn snapshot_video(&self) {
        let Some((width, height, bgra)) = &self.last_frame else {
            self.send_control(Event::PhotoFailed("no preview frame ready".into()));
            return;
        };
        let width = *width;
        let height = *height;
        let bgra = bgra.clone();
        let rotation_cw = self.device_turn;
        let quality = self.capture.jpeg_quality.clamp(50, 100);
        let at = Instant::now();
        let events = self.control_events.clone();
        let _ = std::thread::Builder::new()
            .name("video-snapshot".into())
            .spawn(
                move || match save_bgra_snapshot(width, height, &bgra, rotation_cw, quality) {
                    Ok(path) => {
                        let _ = events.try_send(Event::Saved(path, at));
                    }
                    Err(error) => {
                        let _ = events
                            .try_send(Event::PhotoFailed(format!("saving the photo: {error}")));
                    }
                },
            );
    }

    /// Opens the photo's files and asks braun for it. When `req.save_raw_burst`
    /// is enabled, also saves the full captured raw burst and tuning notes to
    /// `~/Pictures/Camera/raw/<name>.raw` and `<name>.txt`.
    fn shoot(&mut self, req: ShootRequest) -> std::io::Result<()> {
        if req.capture != self.capture {
            self.capture = req.capture;
            if !self.send(&Request::SetCapture(req.capture), &[]) {
                return Err(std::io::Error::other("the camera service stopped"));
            }
        }
        let at = Instant::now();
        let path = photo_path().ok_or_else(|| std::io::Error::other("no home folder"))?;
        let folder = path.parent().expect("a photo's folder").to_path_buf();
        std::fs::create_dir_all(&folder)?;
        let partial = path.with_extension("jpg.partial");
        let jpeg = std::fs::File::create(&partial)?;
        let mut files = vec![jpeg];
        let mut dng = None;
        if req.save_dng {
            let dng_path = path.with_extension("dng");
            let dng_partial = path.with_extension("dng.partial");
            match std::fs::File::create(&dng_partial) {
                Ok(file) => {
                    files.push(file);
                    dng = Some((dng_partial, dng_path));
                }
                Err(error) => {
                    let _ = std::fs::remove_file(&partial);
                    return Err(error);
                }
            }
        }
        let mut raw_paths = None;
        if req.save_raw_burst {
            let raw = folder.join("raw");
            if let Err(error) = std::fs::create_dir_all(&raw) {
                let _ = std::fs::remove_file(&partial);
                if let Some((dng_partial, _)) = &dng {
                    let _ = std::fs::remove_file(dng_partial);
                }
                return Err(error);
            }
            let stem = path.file_stem().unwrap_or_default();
            let raw_path = raw.join(stem).with_extension("raw");
            let txt_path = raw.join(stem).with_extension("txt");
            let raw_res = std::fs::File::create(&raw_path)
                .and_then(|r| Ok((r, std::fs::File::create(&txt_path)?)));
            match raw_res {
                Ok((raw_file, txt_file)) => {
                    files.push(raw_file);
                    files.push(txt_file);
                    raw_paths = Some((raw_path, txt_path));
                }
                Err(error) => {
                    let _ = std::fs::remove_file(&partial);
                    if let Some((dng_partial, _)) = &dng {
                        let _ = std::fs::remove_file(dng_partial);
                    }
                    let _ = std::fs::remove_file(&raw_path);
                    let _ = std::fs::remove_file(&txt_path);
                    return Err(error);
                }
            }
        }
        let shot = self.next_shot;
        self.next_shot += 1;
        let fds: Vec<_> = files.iter().map(|file| file.as_fd()).collect();
        if !self.send(&Request::Shoot(shot, req.size), &fds) {
            let _ = std::fs::remove_file(&partial);
            if let Some((dng_partial, _)) = &dng {
                let _ = std::fs::remove_file(dng_partial);
            }
            if let Some((raw_path, txt_path)) = &raw_paths {
                let _ = std::fs::remove_file(raw_path);
                let _ = std::fs::remove_file(txt_path);
            }
            return Err(std::io::Error::other("the camera service stopped"));
        }
        self.shots.insert(
            shot,
            Shot {
                path,
                partial,
                dng,
                at,
                captured: false,
            },
        );
        Ok(())
    }

    fn replies(&mut self) {
        loop {
            let Some(session) = &mut self.session else {
                return;
            };
            let reply = match session.next(false) {
                Ok(Some(reply)) => reply,
                Ok(None) => return,
                Err(_) => return self.lost("the camera service stopped".into()),
            };
            match reply {
                Reply::Opened {
                    width,
                    height,
                    lens,
                    ..
                } => {
                    self.opened_size = Some((width, height));
                    self.preview_size = None;
                    self.send_control(Event::Opened {
                        id: self.open.clone().unwrap_or_default(),
                        width,
                        height,
                        aspect: height as f32 / width.max(1) as f32,
                        lens,
                    });
                }
                Reply::Frame {
                    slot,
                    width,
                    height,
                    ..
                } => {
                    self.preview_size = Some((width, height));
                    let recording = self.recorder.is_some();
                    let analyze = self.analysis.config().any();
                    let need_preview = !self.preview_events.is_full();

                    // Skip mapping/copying if nothing needs this frame.
                    if !recording && !analyze && !need_preview {
                        self.send(&Request::Release(slot), &[]);
                        continue;
                    }

                    let pixels = session.frame(slot, width, height).map(|src| {
                        if let Some(recorder) = &self.recorder {
                            recorder.push_frame(width, height, src);
                            let cache = self
                                .last_frame
                                .get_or_insert_with(|| (width, height, Vec::new()));
                            cache.0 = width;
                            cache.1 = height;
                            cache.2.clear();
                            cache.2.extend_from_slice(src);
                        }
                        if analyze {
                            self.analysis.submit(width, height, src);
                        }
                        if need_preview {
                            let mut buf = self.recycle.try_recv().unwrap_or_default();
                            buf.clear();
                            buf.extend_from_slice(src);
                            Some(buf)
                        } else {
                            None
                        }
                    });
                    self.send(&Request::Release(slot), &[]);
                    self.maybe_emit_video_status();
                    if let Some(Some(pixels)) = pixels
                        && let Some(image) = RgbaImage::from_raw(width, height, pixels)
                    {
                        let _ = self.preview_events.try_send(Event::Preview(Arc::new(
                            RenderImage::new([Frame::new(image)]),
                        )));
                    }
                }
                Reply::Telemetry(telemetry) => {
                    self.send_control(Event::Telemetry(telemetry));
                }
                Reply::Captured(shot) => {
                    if let Some(shot) = self.shots.get_mut(&shot) {
                        shot.captured = true;
                    }
                    self.send_control(Event::Captured);
                }
                Reply::Saved(shot) => {
                    let Some(shot) = self.shots.remove(&shot) else {
                        continue;
                    };
                    if let Some((dng_partial, dng_path)) = shot.dng {
                        let non_empty =
                            std::fs::metadata(&dng_partial).is_ok_and(|meta| meta.len() > 0);
                        if non_empty {
                            if std::fs::rename(&dng_partial, &dng_path).is_err() {
                                let _ = std::fs::remove_file(&dng_partial);
                            }
                        } else {
                            let _ = std::fs::remove_file(&dng_partial);
                        }
                    }
                    let event = match std::fs::rename(&shot.partial, &shot.path) {
                        Ok(()) => Event::Saved(shot.path, shot.at),
                        Err(error) => {
                            let _ = std::fs::remove_file(&shot.partial);
                            Event::PhotoFailed(format!("saving the photo: {error}"))
                        }
                    };
                    self.send_control(event);
                }
                Reply::Failed(0, error) => {
                    self.stop_video();
                    // The bursts not yet in went with the camera.
                    self.fail_shots(|shot| !shot.captured, &error);
                    self.open = None;
                    self.failed(error);
                }
                Reply::Failed(shot, error) => {
                    if let Some(shot) = self.shots.remove(&shot) {
                        let _ = std::fs::remove_file(&shot.partial);
                        if let Some((dng_partial, _)) = shot.dng {
                            let _ = std::fs::remove_file(&dng_partial);
                        }
                        self.send_control(Event::PhotoFailed(error));
                    }
                }
            }
        }
    }

    fn fail_shots(&mut self, which: impl Fn(&Shot) -> bool, error: &str) {
        let failed: Vec<u32> = self
            .shots
            .iter()
            .filter(|(_, shot)| which(shot))
            .map(|(&id, _)| id)
            .collect();
        for id in failed {
            if let Some(shot) = self.shots.remove(&id) {
                let _ = std::fs::remove_file(&shot.partial);
                if let Some((dng_partial, _)) = shot.dng {
                    let _ = std::fs::remove_file(&dng_partial);
                }
                self.send_control(Event::PhotoFailed(format!("saving the photo: {error}")));
            }
        }
    }

    /// braun went away: every photo with it.
    fn lost(&mut self, error: String) {
        self.stop_video();
        self.session = None;
        self.open = None;
        self.fail_shots(|_| true, &error);
        self.failed(error);
    }

    fn failed(&mut self, error: String) {
        self.send_control(Event::Failed(error));
        self.stalled = true;
    }
}

/// Encodes a live BGRA frame as a JPEG photo into `~/Pictures/Camera/`.
fn save_bgra_snapshot(
    width: u32,
    height: u32,
    bgra: &[u8],
    rotation_cw: u16,
    jpeg_quality: u8,
) -> std::io::Result<PathBuf> {
    let needed = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| std::io::Error::other("invalid frame size"))?;
    if bgra.len() < needed || width == 0 || height == 0 {
        return Err(std::io::Error::other("incomplete preview frame"));
    }
    let mut rotated_buf = Vec::new();
    let (out_w, out_h, pixels): (u32, u32, &[u8]) = if rotation_cw % 360 != 0 {
        let (rw, rh) =
            crate::video::rotate_bgra(width, height, &bgra[..needed], rotation_cw, &mut rotated_buf);
        (rw, rh, &rotated_buf)
    } else {
        (width, height, &bgra[..needed])
    };
    let mut rgb = Vec::with_capacity((out_w as usize) * (out_h as usize) * 3);
    for px in pixels.chunks_exact(4) {
        rgb.extend_from_slice(&[px[2], px[1], px[0]]);
    }
    let img = RgbImage::from_raw(out_w, out_h, rgb)
        .ok_or_else(|| std::io::Error::other("rgb image mismatch"))?;
    let path = photo_path().ok_or_else(|| std::io::Error::other("no home folder"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let partial = path.with_extension("jpg.partial");
    let write_res = std::fs::File::create(&partial).and_then(|file| {
        image::codecs::jpeg::JpegEncoder::new_with_quality(BufWriter::new(file), jpeg_quality)
            .encode_image(&img)
            .map_err(std::io::Error::other)
    });
    if let Err(error) = write_res {
        let _ = std::fs::remove_file(&partial);
        return Err(error);
    }
    if let Err(error) = std::fs::rename(&partial, &path) {
        let _ = std::fs::remove_file(&partial);
        return Err(error);
    }
    Ok(path)
}

/// `~/Pictures/Camera/IMG_<date>_<time>.jpg`, in local time.
fn photo_path() -> Option<PathBuf> {
    let folder = crate::library::folder()?;
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    // SAFETY: localtime_r fills `tm` from `now`.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&now, &mut tm) };
    let name = format!(
        "IMG_{:04}{:02}{:02}_{:02}{:02}{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    );
    let mut path = folder.join(format!("{name}.jpg"));
    let mut index = 1;
    while path.exists() || path.with_extension("jpg.partial").exists() {
        path = folder.join(format!("{name}_{index}.jpg"));
        index += 1;
    }
    Some(path)
}
