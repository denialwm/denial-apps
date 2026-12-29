//! MP4 video recording engine backed by `ffmpeg`.
//!
//! All `ffmpeg` process management, frame fitting, stdin writes, segment
//! concatenation, and poster thumbnail encoding run on a dedicated recorder
//! thread fed through a bounded frame queue so the viewfinder and UI never
//! stall. Pause and resume split the recording into clean MP4 segments that
//! are concatenated with `-c copy -movflags +faststart` on stop, keeping audio
//! and video synchronized across pauses.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use image::RgbImage;

/// Side of a cached square video poster thumbnail in pixels, matching `library.rs`.
const THUMBNAIL_SIZE: u32 = 420;
/// JPEG quality of cached thumbnails, matching `library.rs`.
const THUMBNAIL_QUALITY: u8 = 85;
/// Maximum number of preview frames queued ahead of the encoder thread before
/// dropping new frames to protect live viewfinder responsiveness.
const FRAME_QUEUE_CAPACITY: usize = 4;
/// Extra channel slots reserved so control messages (`Pause`/`Resume`/`Stop`/
/// `Cancel`) never block behind a full frame queue.
const CONTROL_QUEUE_HEADROOM: usize = 4;
/// Grace period waiting for `ffmpeg` to flush and write `moov` after EOF.
const SEGMENT_EOF_TIMEOUT: Duration = Duration::from_secs(5);
/// Extra grace period after sending `SIGINT` before force-killing `ffmpeg`.
const SEGMENT_SIGINT_TIMEOUT: Duration = Duration::from_secs(3);
/// Maximum time allowed for a quick encoder or audio capability probe.
const PROBE_TIMEOUT: Duration = Duration::from_millis(2500);

static FFMPEG_AVAILABLE: OnceLock<bool> = OnceLock::new();
static DETECTED_ENCODER: OnceLock<VideoEncoder> = OnceLock::new();
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VideoQuality {
    #[default]
    High,
    Medium,
}

#[derive(Clone, Debug)]
pub struct VideoConfig {
    pub width: u32,
    pub height: u32,
    /// Target frame rate (typically 30 or 60).
    pub fps: u32,
    pub quality: VideoQuality,
    /// Capture microphone audio via PipeWire/PulseAudio when available.
    pub record_audio: bool,
    /// Clockwise rotation in degrees (`0`, `90`, `180`, `270`) applied to live
    /// preview frames before encoding.
    pub rotation_cw: u16,
    pub output_dir: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoStatus {
    pub active: bool,
    pub paused: bool,
    pub elapsed: Duration,
    pub frames: u64,
    pub has_audio: bool,
}

#[derive(Clone, Debug)]
pub struct VideoSaved {
    pub path: PathBuf,
    #[cfg(test)]
    pub duration: Duration,
    pub started_at: Instant,
}

#[derive(Debug)]
pub enum VideoError {
    FfmpegUnavailable,
    InvalidDimensions { width: u32, height: u32 },
    Io(io::Error),
    SpawnFailed(String),
    EncoderFailed(String),
    FinalizeFailed(String),
    AlreadyPaused,
    NotPaused,
    NoFrames,
    WorkerStopped,
}

impl fmt::Display for VideoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VideoError::FfmpegUnavailable => write!(f, "ffmpeg is not installed or not on PATH"),
            VideoError::InvalidDimensions { width, height } => {
                write!(f, "invalid video dimensions {width}x{height} (must be at least 2x2)")
            }
            VideoError::Io(err) => write!(f, "video I/O error: {err}"),
            VideoError::SpawnFailed(msg) => write!(f, "failed to start ffmpeg: {msg}"),
            VideoError::EncoderFailed(msg) => write!(f, "video encoder failed: {msg}"),
            VideoError::FinalizeFailed(msg) => write!(f, "failed to finalize video: {msg}"),
            VideoError::AlreadyPaused => write!(f, "recording is already paused"),
            VideoError::NotPaused => write!(f, "recording is not paused"),
            VideoError::NoFrames => write!(f, "no video frames were recorded"),
            VideoError::WorkerStopped => write!(f, "video recorder thread stopped unexpectedly"),
        }
    }
}

impl std::error::Error for VideoError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            VideoError::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for VideoError {
    fn from(err: io::Error) -> Self {
        VideoError::Io(err)
    }
}

impl From<VideoError> for String {
    fn from(err: VideoError) -> Self {
        err.to_string()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VideoEncoder {
    V4l2M2mNv12,
    V4l2M2mYuv420p,
    Libx264,
}

impl VideoEncoder {
    fn is_hardware(self) -> bool {
        matches!(self, VideoEncoder::V4l2M2mNv12 | VideoEncoder::V4l2M2mYuv420p)
    }

    fn pix_fmt(self) -> &'static str {
        match self {
            VideoEncoder::V4l2M2mNv12 => "nv12",
            VideoEncoder::V4l2M2mYuv420p | VideoEncoder::Libx264 => "yuv420p",
        }
    }
}

struct Timing {
    started_at: Instant,
    accumulated: Duration,
    run_started: Option<Instant>,
}

impl Timing {
    fn new(now: Instant) -> Self {
        Self {
            started_at: now,
            accumulated: Duration::ZERO,
            run_started: Some(now),
        }
    }

    fn elapsed(&self) -> Duration {
        let current = self.run_started.map_or(Duration::ZERO, |start| start.elapsed());
        self.accumulated + current
    }

    fn pause(&mut self) -> Duration {
        if let Some(start) = self.run_started.take() {
            self.accumulated += start.elapsed();
        }
        self.accumulated
    }

    fn resume(&mut self) {
        if self.run_started.is_none() {
            self.run_started = Some(Instant::now());
        }
    }
}

struct SharedState {
    active: AtomicBool,
    paused: AtomicBool,
    has_audio: AtomicBool,
    frames: AtomicU64,
    queued: AtomicUsize,
    timing: Mutex<Timing>,
}

struct RawFrame {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

enum WorkerMsg {
    Frame(RawFrame),
    Pause(mpsc::Sender<Result<(), VideoError>>),
    Resume(mpsc::Sender<Result<(), VideoError>>),
    Stop {
        #[cfg(test)]
        elapsed: Duration,
        started_at: Instant,
        reply: mpsc::Sender<Result<VideoSaved, VideoError>>,
    },
    Cancel,
}

struct ActiveSegment {
    child: Child,
    stdin: Option<ChildStdin>,
    path: PathBuf,
    log_path: PathBuf,
    frames: u64,
}

struct PosterFrame {
    width: u32,
    height: u32,
    bgra: Vec<u8>,
}

struct RecorderWorker {
    enc_w: u32,
    enc_h: u32,
    rotation_cw: u16,
    fps: u32,
    quality: VideoQuality,
    encoder: VideoEncoder,
    has_audio: bool,
    final_path: PathBuf,
    partial_path: PathBuf,
    work_dir: PathBuf,
    shared: Arc<SharedState>,
    recycle_tx: mpsc::SyncSender<Vec<u8>>,
    active_segment: Option<ActiveSegment>,
    completed_segments: Vec<PathBuf>,
    next_segment_index: usize,
    poster: Option<PosterFrame>,
    rot_scratch: Vec<u8>,
    scratch: Vec<u8>,
    fatal_error: Option<VideoError>,
}

/// Active MP4 video recorder backed by a dedicated worker thread and `ffmpeg`.
pub struct Recorder {
    shared: Arc<SharedState>,
    tx: Option<mpsc::SyncSender<WorkerMsg>>,
    recycle_rx: Mutex<mpsc::Receiver<Vec<u8>>>,
    worker: Option<JoinHandle<()>>,
    finished: bool,
}

impl Recorder {
    /// Starts recording a new MP4 video (writes to `.mp4.partial` segments until finalized).
    pub fn start(config: VideoConfig) -> Result<Self, String> {
        Self::start_inner(config).map_err(Into::into)
    }

    fn start_inner(config: VideoConfig) -> Result<Self, VideoError> {
        if !is_available() {
            return Err(VideoError::FfmpegUnavailable);
        }

        let rotation_cw = normalize_rotation_cw(config.rotation_cw);
        let (raw_w, raw_h) = if rotation_cw % 180 == 90 {
            (config.height, config.width)
        } else {
            (config.width, config.height)
        };
        let enc_w = raw_w & !1;
        let enc_h = raw_h & !1;
        if enc_w < 2 || enc_h < 2 {
            return Err(VideoError::InvalidDimensions {
                width: config.width,
                height: config.height,
            });
        }
        let fps = if config.fps == 0 {
            30
        } else {
            config.fps.clamp(1, 120)
        };

        fs::create_dir_all(&config.output_dir)?;
        let (final_path, partial_path, work_dir) = reserve_video_paths(&config.output_dir)?;

        let now = Instant::now();
        let shared = Arc::new(SharedState {
            active: AtomicBool::new(true),
            paused: AtomicBool::new(false),
            has_audio: AtomicBool::new(false),
            frames: AtomicU64::new(0),
            queued: AtomicUsize::new(0),
            timing: Mutex::new(Timing::new(now)),
        });

        let (tx, rx) = mpsc::sync_channel::<WorkerMsg>(FRAME_QUEUE_CAPACITY + CONTROL_QUEUE_HEADROOM);
        let (recycle_tx, recycle_rx) = mpsc::sync_channel::<Vec<u8>>(FRAME_QUEUE_CAPACITY + 1);
        let (ready_tx, ready_rx) = mpsc::channel::<Result<bool, VideoError>>();

        let worker_shared = Arc::clone(&shared);
        let worker_work_dir = work_dir.clone();
        let quality = config.quality;
        let record_audio = config.record_audio;

        let handle = thread::Builder::new()
            .name("video-recorder".into())
            .spawn(move || {
                let encoder = detect_encoder();
                let has_audio = if record_audio { probe_pulse_audio() } else { false };

                let mut worker = RecorderWorker {
                    enc_w,
                    enc_h,
                    rotation_cw,
                    fps,
                    quality,
                    encoder,
                    has_audio,
                    final_path,
                    partial_path,
                    work_dir: worker_work_dir,
                    shared: worker_shared,
                    recycle_tx,
                    active_segment: None,
                    completed_segments: Vec::new(),
                    next_segment_index: 0,
                    poster: None,
                    rot_scratch: Vec::new(),
                    scratch: Vec::new(),
                    fatal_error: None,
                };

                match worker.open_initial_segment() {
                    Ok(()) => {
                        worker.shared.has_audio.store(worker.has_audio, Ordering::Release);
                        let _ = ready_tx.send(Ok(worker.has_audio));
                        worker.run(rx);
                    }
                    Err(err) => {
                        worker.cleanup_files();
                        let _ = ready_tx.send(Err(err));
                    }
                }
            })
            .map_err(|err| {
                let _ = fs::remove_dir_all(&work_dir);
                VideoError::Io(err)
            })?;

        match ready_rx.recv() {
            Ok(Ok(has_audio)) => {
                shared.has_audio.store(has_audio, Ordering::Release);
                Ok(Self {
                    shared,
                    tx: Some(tx),
                    recycle_rx: Mutex::new(recycle_rx),
                    worker: Some(handle),
                    finished: false,
                })
            }
            Ok(Err(err)) => {
                drop(tx);
                let _ = handle.join();
                let _ = fs::remove_dir_all(&work_dir);
                Err(err)
            }
            Err(_) => {
                drop(tx);
                let _ = handle.join();
                let _ = fs::remove_dir_all(&work_dir);
                Err(VideoError::WorkerStopped)
            }
        }
    }

    /// Non-blocking: submits a live BGRA preview frame (`width x height x 4` bytes).
    /// Silently ignores frames while paused or if the encoder queue is full.
    pub fn push_frame(&self, width: u32, height: u32, bgra: &[u8]) {
        if !self.shared.active.load(Ordering::Acquire) || self.shared.paused.load(Ordering::Acquire) {
            return;
        }
        if width == 0 || height == 0 {
            return;
        }
        let Some(needed) = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
        else {
            return;
        };
        if bgra.len() < needed {
            return;
        }
        let Some(tx) = &self.tx else {
            return;
        };

        // Reserve a bounded queue slot before copying frame pixels so dropped
        // frames cost zero copies and zero allocations.
        let reserved = self
            .shared
            .queued
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < FRAME_QUEUE_CAPACITY).then_some(n + 1)
            });
        if reserved.is_err() {
            return;
        }

        let mut buf = self
            .recycle_rx
            .lock()
            .ok()
            .and_then(|rx| rx.try_recv().ok())
            .unwrap_or_else(|| Vec::with_capacity(needed));
        buf.clear();
        buf.extend_from_slice(&bgra[..needed]);

        let frame = RawFrame {
            width,
            height,
            data: buf,
        };
        if tx.try_send(WorkerMsg::Frame(frame)).is_err() {
            self.shared.queued.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// Pauses recording cleanly (closes current segment so audio and video stay synchronized).
    pub fn pause(&mut self) -> Result<(), String> {
        self.pause_inner().map_err(Into::into)
    }

    fn pause_inner(&mut self) -> Result<(), VideoError> {
        if self.shared.paused.load(Ordering::Acquire) {
            return Err(VideoError::AlreadyPaused);
        }
        let Some(tx) = &self.tx else {
            return Err(VideoError::WorkerStopped);
        };

        self.shared.paused.store(true, Ordering::Release);
        {
            let mut timing = self.shared.timing.lock().unwrap_or_else(|e| e.into_inner());
            timing.pause();
        }

        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(WorkerMsg::Pause(reply_tx))
            .map_err(|_| VideoError::WorkerStopped)?;
        match reply_rx.recv() {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err(err),
            Err(_) => Err(VideoError::WorkerStopped),
        }
    }

    /// Resumes recording by opening the next segment.
    pub fn resume(&mut self) -> Result<(), String> {
        self.resume_inner().map_err(Into::into)
    }

    fn resume_inner(&mut self) -> Result<(), VideoError> {
        if !self.shared.paused.load(Ordering::Acquire) {
            return Err(VideoError::NotPaused);
        }
        let Some(tx) = &self.tx else {
            return Err(VideoError::WorkerStopped);
        };

        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(WorkerMsg::Resume(reply_tx))
            .map_err(|_| VideoError::WorkerStopped)?;
        match reply_rx.recv() {
            Ok(Ok(())) => {
                {
                    let mut timing = self.shared.timing.lock().unwrap_or_else(|e| e.into_inner());
                    timing.resume();
                }
                self.shared.paused.store(false, Ordering::Release);
                Ok(())
            }
            Ok(Err(err)) => Err(err),
            Err(_) => Err(VideoError::WorkerStopped),
        }
    }

    /// Current live recording status (duration excluding paused intervals).
    pub fn status(&self) -> VideoStatus {
        let elapsed = {
            let timing = self.shared.timing.lock().unwrap_or_else(|e| e.into_inner());
            timing.elapsed()
        };
        VideoStatus {
            active: self.shared.active.load(Ordering::Acquire),
            paused: self.shared.paused.load(Ordering::Acquire),
            elapsed,
            frames: self.shared.frames.load(Ordering::Acquire),
            has_audio: self.shared.has_audio.load(Ordering::Acquire),
        }
    }

    /// Stops recording, finalizes/concatenates segments with `-movflags +faststart`,
    /// writes poster thumbnail to cache, and atomically renames to `VID_YYYYMMDD_HHMMSS.mp4`.
    pub fn stop(mut self) -> Result<VideoSaved, String> {
        self.stop_inner().map_err(Into::into)
    }

    fn stop_inner(&mut self) -> Result<VideoSaved, VideoError> {
        self.finished = true;
        self.shared.active.store(false, Ordering::Release);
        let (elapsed, started_at) = {
            let mut timing = self.shared.timing.lock().unwrap_or_else(|e| e.into_inner());
            let elapsed = timing.pause();
            (elapsed, timing.started_at)
        };
        #[cfg(not(test))]
        let _ = elapsed;

        let (reply_tx, reply_rx) = mpsc::channel();
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(WorkerMsg::Stop {
                #[cfg(test)]
                elapsed,
                started_at,
                reply: reply_tx,
            });
        }
        let result = reply_rx.recv().unwrap_or(Err(VideoError::WorkerStopped));
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        result
    }

    /// Cancels recording and cleans up all temporary/partial files.
    pub fn cancel(mut self) {
        self.cancel_inner();
    }

    fn cancel_inner(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        self.shared.active.store(false, Ordering::Release);
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(WorkerMsg::Cancel);
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.cancel_inner();
    }
}

impl RecorderWorker {
    fn open_initial_segment(&mut self) -> Result<(), VideoError> {
        match self.spawn_segment() {
            Ok(seg) => {
                self.active_segment = Some(seg);
                Ok(())
            }
            Err(first_err) => {
                // If hardware encoding failed to open, fall back to libx264 once.
                if self.encoder.is_hardware() {
                    self.encoder = VideoEncoder::Libx264;
                    if let Ok(seg) = self.spawn_segment() {
                        self.active_segment = Some(seg);
                        return Ok(());
                    }
                }
                // If audio caused spawn failure, fall back to video-only once.
                if self.has_audio {
                    self.has_audio = false;
                    if let Ok(seg) = self.spawn_segment() {
                        self.active_segment = Some(seg);
                        return Ok(());
                    }
                }
                Err(first_err)
            }
        }
    }

    fn spawn_segment(&mut self) -> Result<ActiveSegment, VideoError> {
        let index = self.next_segment_index;
        self.next_segment_index += 1;
        let path = self.work_dir.join(format!("seg_{index:03}.mp4"));
        let log_path = self.work_dir.join(format!("seg_{index:03}.log"));
        let log_file = File::create(&log_path)?;

        let mut cmd = Command::new("ffmpeg");
        cmd.args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "bgra",
            "-video_size",
        ])
        .arg(format!("{}x{}", self.enc_w, self.enc_h))
        .args(["-use_wallclock_as_timestamps", "1", "-i", "pipe:0"]);

        if self.has_audio {
            cmd.args([
                "-f",
                "pulse",
                "-name",
                "Denial Camera",
                "-stream_name",
                "Video",
                "-use_wallclock_as_timestamps",
                "1",
                "-i",
                "default",
            ]);
        }

        if self.has_audio {
            cmd.args(["-map", "0:v:0", "-map", "1:a:0"]);
        } else {
            cmd.args(["-map", "0:v:0"]);
        }

        cmd.arg("-vf")
            .arg(format!("format={}", self.encoder.pix_fmt()));

        match self.encoder {
            VideoEncoder::V4l2M2mNv12 | VideoEncoder::V4l2M2mYuv420p => {
                let bitrate = match self.quality {
                    VideoQuality::High => "12M",
                    VideoQuality::Medium => "6M",
                };
                cmd.args(["-c:v", "h264_v4l2m2m", "-b:v", bitrate]);
            }
            VideoEncoder::Libx264 => {
                let crf = match self.quality {
                    VideoQuality::High => "20",
                    VideoQuality::Medium => "25",
                };
                cmd.args([
                    "-c:v",
                    "libx264",
                    "-preset",
                    "ultrafast",
                    "-tune",
                    "zerolatency",
                    "-crf",
                    crf,
                ]);
            }
        }

        cmd.args(["-fps_mode", "cfr", "-r"])
            .arg(self.fps.to_string());

        if self.has_audio {
            cmd.args([
                "-c:a",
                "aac",
                "-b:a",
                "128k",
                "-af",
                "aresample=async=1",
                "-shortest",
            ]);
        }

        cmd.args(["-movflags", "+faststart", "-f", "mp4"])
            .arg(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::from(log_file));

        let mut child = cmd
            .spawn()
            .map_err(|err| VideoError::SpawnFailed(err.to_string()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| VideoError::SpawnFailed("failed to open ffmpeg stdin".into()))?;

        Ok(ActiveSegment {
            child,
            stdin: Some(stdin),
            path,
            log_path,
            frames: 0,
        })
    }

    fn run(&mut self, rx: mpsc::Receiver<WorkerMsg>) {
        while let Ok(msg) = rx.recv() {
            match msg {
                WorkerMsg::Frame(frame) => {
                    self.shared.queued.fetch_sub(1, Ordering::AcqRel);
                    self.handle_frame(frame);
                }
                WorkerMsg::Pause(reply) => {
                    let res = self.close_active_segment();
                    let _ = reply.send(res);
                }
                WorkerMsg::Resume(reply) => {
                    let res = if let Some(err) = self.fatal_error.take() {
                        Err(err)
                    } else if self.active_segment.is_some() {
                        Ok(())
                    } else {
                        match self.spawn_segment() {
                            Ok(seg) => {
                                self.active_segment = Some(seg);
                                Ok(())
                            }
                            Err(err) => Err(err),
                        }
                    };
                    let _ = reply.send(res);
                }
                WorkerMsg::Stop {
                    #[cfg(test)]
                    elapsed,
                    started_at,
                    reply,
                } => {
                    let res = self.finalize(
                        #[cfg(test)]
                        elapsed,
                        started_at,
                    );
                    let _ = reply.send(res);
                    return;
                }
                WorkerMsg::Cancel => {
                    self.abort_active_segment();
                    self.cleanup_files();
                    return;
                }
            }
        }
        // Channel disconnected without Stop: clean up cleanly.
        self.abort_active_segment();
        self.cleanup_files();
    }

    fn handle_frame(&mut self, frame: RawFrame) {
        if self.fatal_error.is_some() || self.active_segment.is_none() {
            let _ = self.recycle_tx.try_send(frame.data);
            return;
        }

        let (src_w, src_h, rotated) = if self.rotation_cw != 0 {
            let (rw, rh) = rotate_bgra(
                frame.width,
                frame.height,
                &frame.data,
                self.rotation_cw,
                &mut self.rot_scratch,
            );
            (rw, rh, true)
        } else {
            (frame.width, frame.height, false)
        };
        let exact_match = src_w == self.enc_w && src_h == self.enc_h;
        let enc_bytes = (self.enc_w as usize) * (self.enc_h as usize) * 4;
        if !exact_match {
            let src_slice: &[u8] = if rotated {
                &self.rot_scratch
            } else {
                &frame.data
            };
            fit_bgra_frame(
                src_w,
                src_h,
                src_slice,
                self.enc_w,
                self.enc_h,
                &mut self.scratch,
            );
        }
        let mut write_err = None;
        let mut first_frame_hw_retry = false;
        {
            let payload: &[u8] = if exact_match {
                if rotated {
                    &self.rot_scratch[..enc_bytes]
                } else {
                    &frame.data[..enc_bytes]
                }
            } else {
                &self.scratch[..enc_bytes]
            };

            if self.poster.is_none() {
                self.poster = Some(PosterFrame {
                    width: self.enc_w,
                    height: self.enc_h,
                    bgra: payload.to_vec(),
                });
            }

            if let Some(seg) = self.active_segment.as_mut()
                && let Some(stdin) = seg.stdin.as_mut()
            {
                match stdin.write_all(payload) {
                    Ok(()) => {
                        seg.frames += 1;
                        self.shared.frames.fetch_add(1, Ordering::Release);
                    }
                    Err(err) => {
                        if seg.frames == 0 && self.completed_segments.is_empty() && self.encoder.is_hardware() {
                            first_frame_hw_retry = true;
                        } else {
                            write_err = Some(err);
                        }
                    }
                }
            }
        }

        if first_frame_hw_retry {
            // Hardware V4L2 M2M encoder rejected this runtime resolution or
            // was busy; cleanly respawn segment 0 on libx264 and write frame 0.
            self.abort_active_segment();
            self.encoder = VideoEncoder::Libx264;
            match self.spawn_segment() {
                Ok(mut seg) => {
                    let payload: &[u8] = if exact_match {
                        &frame.data[..enc_bytes]
                    } else {
                        &self.scratch[..enc_bytes]
                    };
                    let retry_res = seg
                        .stdin
                        .as_mut()
                        .expect("fresh segment stdin")
                        .write_all(payload);
                    match retry_res {
                        Ok(()) => {
                            seg.frames += 1;
                            self.shared.frames.fetch_add(1, Ordering::Release);
                            self.active_segment = Some(seg);
                        }
                        Err(err) => {
                            self.active_segment = Some(seg);
                            let diag = self.close_or_abort_for_error();
                            self.fatal_error = Some(VideoError::EncoderFailed(format!(
                                "failed to write video frame: {err}{diag}"
                            )));
                        }
                    }
                }
                Err(err) => {
                    self.fatal_error = Some(err);
                }
            }
        } else if let Some(err) = write_err {
            let diag = self.close_or_abort_for_error();
            self.fatal_error = Some(VideoError::EncoderFailed(format!(
                "failed to write video frame: {err}{diag}"
            )));
        }

        let _ = self.recycle_tx.try_send(frame.data);
    }

    fn close_or_abort_for_error(&mut self) -> String {
        let Some(mut seg) = self.active_segment.take() else {
            return String::new();
        };
        drop(seg.stdin.take());
        let _ = wait_for_exit(&mut seg.child, Duration::from_secs(1));
        if seg.child.try_wait().ok().flatten().is_none() {
            let _ = seg.child.kill();
            let _ = seg.child.wait();
        }
        let log = read_log_tail(&seg.log_path);
        let _ = fs::remove_file(&seg.path);
        if log.is_empty() {
            String::new()
        } else {
            format!(" ({log})")
        }
    }

    fn close_active_segment(&mut self) -> Result<(), VideoError> {
        let Some(mut seg) = self.active_segment.take() else {
            return Ok(());
        };
        // Close stdin first so ffmpeg receives EOF on pipe:0.
        drop(seg.stdin.take());

        if seg.frames == 0 {
            // An audio-enabled ffmpeg with zero video frames will wait forever
            // on the live PulseAudio stream; terminate and discard empty segments.
            let _ = seg.child.kill();
            let _ = seg.child.wait();
            let _ = fs::remove_file(&seg.path);
            return Ok(());
        }

        let status = finish_ffmpeg_child(&mut seg.child)?;
        let log = read_log_tail(&seg.log_path);

        if !status.success() {
            let _ = fs::remove_file(&seg.path);
            let detail = if log.is_empty() {
                format!("ffmpeg exited with {status}")
            } else {
                format!("ffmpeg exited with {status}: {log}")
            };
            return Err(VideoError::EncoderFailed(detail));
        }

        let size = fs::metadata(&seg.path).map(|m| m.len()).unwrap_or(0);
        if size == 0 {
            let _ = fs::remove_file(&seg.path);
            return Err(VideoError::EncoderFailed(
                "ffmpeg produced an empty segment".into(),
            ));
        }

        self.completed_segments.push(seg.path);
        Ok(())
    }

    fn abort_active_segment(&mut self) {
        if let Some(mut seg) = self.active_segment.take() {
            drop(seg.stdin.take());
            let _ = seg.child.kill();
            let _ = seg.child.wait();
            let _ = fs::remove_file(&seg.path);
        }
    }

    fn finalize(
        &mut self,
        #[cfg(test)] elapsed: Duration,
        started_at: Instant,
    ) -> Result<VideoSaved, VideoError> {
        let close_res = self.close_active_segment();
        if let Some(err) = self.fatal_error.take() {
            self.cleanup_files();
            return Err(err);
        }
        if let Err(err) = close_res {
            self.cleanup_files();
            return Err(err);
        }

        if self.completed_segments.is_empty() {
            self.cleanup_files();
            return Err(VideoError::NoFrames);
        }

        let finalize_res = if self.completed_segments.len() == 1 {
            // Each segment is already muxed with `-movflags +faststart` in a
            // directory on the same filesystem as `final_path`.
            let only = &self.completed_segments[0];
            fs::rename(only, &self.final_path).map_err(VideoError::Io)
        } else {
            self.concat_segments()
                .and_then(|()| fs::rename(&self.partial_path, &self.final_path).map_err(VideoError::Io))
        };

        if let Err(err) = finalize_res {
            self.cleanup_files();
            return Err(err);
        }

        // Write the square poster thumbnail after `final_path` is in place so
        // its mtime is >= the video's mtime for `library.rs`'s cache freshness check.
        if let Some(poster) = self.poster.take()
            && let Some(thumb_path) = thumbnail_cache_path(&self.final_path)
            && let Err(err) = save_poster_thumbnail(&poster, &thumb_path)
        {
            eprintln!(
                "camera: caching poster thumbnail for {}: {err}",
                self.final_path.display()
            );
        }

        self.cleanup_files();

        Ok(VideoSaved {
            path: self.final_path.clone(),
            #[cfg(test)]
            duration: elapsed,
            started_at,
        })
    }

    fn concat_segments(&self) -> Result<(), VideoError> {
        let list_path = self.work_dir.join("concat.txt");
        let mut list = String::new();
        for seg in &self.completed_segments {
            let name = seg
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| VideoError::FinalizeFailed("invalid segment filename".into()))?;
            list.push_str("file '");
            list.push_str(name);
            list.push_str("'\n");
        }
        fs::write(&list_path, list)?;

        let output = Command::new("ffmpeg")
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "concat",
                "-safe",
                "0",
                "-i",
            ])
            .arg(&list_path)
            .args(["-c", "copy", "-movflags", "+faststart", "-f", "mp4"])
            .arg(&self.partial_path)
            .stdin(Stdio::null())
            .output()
            .map_err(|err| VideoError::FinalizeFailed(err.to_string()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(VideoError::FinalizeFailed(if stderr.is_empty() {
                format!("ffmpeg concat exited with {}", output.status)
            } else {
                stderr
            }));
        }

        let size = fs::metadata(&self.partial_path).map(|m| m.len()).unwrap_or(0);
        if size == 0 {
            return Err(VideoError::FinalizeFailed(
                "concatenated video is empty".into(),
            ));
        }

        Ok(())
    }

    fn cleanup_files(&self) {
        let _ = fs::remove_file(&self.partial_path);
        let _ = fs::remove_dir_all(&self.work_dir);
    }
}

/// Returns the cached JPEG thumbnail path for a video (`~/.cache/denial-camera/thumbnails/<filename>.jpg`),
/// respecting `XDG_CACHE_HOME` just like `library.rs`.
pub fn thumbnail_cache_path(video: &Path) -> Option<PathBuf> {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?;
    let mut name = video.file_name()?.to_os_string();
    name.push(".jpg");
    Some(cache.join("denial-camera/thumbnails").join(name))
}

/// Generates a square JPEG thumbnail for an `.mp4` video using `ffmpeg` and saves
/// it atomically to `dest`.
pub fn extract_thumbnail(video: &Path, dest: &Path, size: u32) -> io::Result<()> {
    if size == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "thumbnail size must be positive",
        ));
    }
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let tmp = sibling_temp_path(dest, "thumb");
    let vf = format!("scale={size}:{size}:force_original_aspect_ratio=increase,crop={size}:{size}");
    let output = Command::new("ffmpeg")
        .args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(video)
        .args(["-frames:v", "1", "-vf"])
        .arg(&vf)
        .args(["-q:v", "3", "-f", "image2", "-c:v", "mjpeg"])
        .arg(&tmp)
        .stdin(Stdio::null())
        .output();

    let output = match output {
        Ok(out) => out,
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
    };

    if !output.status.success() {
        let _ = fs::remove_file(&tmp);
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(io::Error::other(if stderr.is_empty() {
            format!("ffmpeg thumbnail extraction failed ({})", output.status)
        } else {
            stderr
        }));
    }

    let len = fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
    if len == 0 {
        let _ = fs::remove_file(&tmp);
        return Err(io::Error::other("ffmpeg wrote an empty thumbnail"));
    }

    if let Err(err) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

/// Probes video duration in seconds via `ffprobe`.
pub fn probe_duration_secs(video: &Path) -> Option<f32> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(video)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&output.stdout).ok()?.trim();
    let secs = text.parse::<f32>().ok()?;
    (secs.is_finite() && secs >= 0.0).then_some(secs)
}

/// Checks whether `ffmpeg` is available on `PATH` (cached after first check).
pub fn is_available() -> bool {
    *FFMPEG_AVAILABLE.get_or_init(|| {
        Command::new("ffmpeg")
            .arg("-version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    })
}

/// Reserves unique `VID_<YYYYMMDD>_<HHMMSS>.mp4` output, partial, and working
/// segment directory paths inside `output_dir`.
fn reserve_video_paths(output_dir: &Path) -> io::Result<(PathBuf, PathBuf, PathBuf)> {
    let base = local_video_stem();
    let mut index = 0usize;
    loop {
        let stem = if index == 0 {
            base.clone()
        } else {
            format!("{base}_{index}")
        };
        let final_path = output_dir.join(format!("{stem}.mp4"));
        let partial_path = output_dir.join(format!("{stem}.mp4.partial"));
        let work_dir = output_dir.join(format!(".{stem}.mp4.partial.d"));

        if final_path.exists() || partial_path.exists() {
            index += 1;
            continue;
        }
        match fs::create_dir(&work_dir) {
            Ok(()) => return Ok((final_path, partial_path, work_dir)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                index += 1;
            }
            Err(err) => return Err(err),
        }
    }
}

/// Formats `VID_<YYYYMMDD>_<HHMMSS>` in local time, matching `engine.rs`'s
/// `IMG_<YYYYMMDD>_<HHMMSS>` naming convention.
fn local_video_stem() -> String {
    // SAFETY: `libc::time` with a null pointer returns the current epoch seconds.
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    // SAFETY: `libc::tm` is a plain C struct valid when zeroed and filled by `localtime_r`.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `now` and `tm` are valid pointers for `localtime_r`.
    unsafe { libc::localtime_r(&now, &mut tm) };
    format!(
        "VID_{:04}{:02}{:02}_{:02}{:02}{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

fn detect_encoder() -> VideoEncoder {
    *DETECTED_ENCODER.get_or_init(|| {
        if probe_v4l2_m2m("nv12") {
            VideoEncoder::V4l2M2mNv12
        } else if probe_v4l2_m2m("yuv420p") {
            VideoEncoder::V4l2M2mYuv420p
        } else {
            VideoEncoder::Libx264
        }
    })
}

fn probe_v4l2_m2m(pix_fmt: &str) -> bool {
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=c=black:s=320x240:d=0.1",
        "-frames:v",
        "1",
        "-pix_fmt",
        pix_fmt,
        "-c:v",
        "h264_v4l2m2m",
        "-b:v",
        "6M",
        "-f",
        "null",
        "-",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());

    run_probe_with_timeout(cmd, PROBE_TIMEOUT)
}

fn pulse_socket_configured() -> bool {
    if std::env::var_os("PULSE_SERVER").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty())
        && PathBuf::from(runtime_dir).join("pulse/native").exists()
    {
        return true;
    }
    // SAFETY: `geteuid` has no preconditions and always succeeds.
    let uid = unsafe { libc::geteuid() };
    PathBuf::from(format!("/run/user/{uid}/pulse/native")).exists()
}

fn probe_pulse_audio() -> bool {
    if !pulse_socket_configured() {
        return false;
    }
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "pulse",
        "-fragment_size",
        "1024",
        "-i",
        "default",
        "-frames:a",
        "1",
        "-f",
        "null",
        "-",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());

    run_probe_with_timeout(cmd, PROBE_TIMEOUT)
}

fn run_probe_with_timeout(mut cmd: Command, timeout: Duration) -> bool {
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    match wait_for_exit(&mut child, timeout) {
        Some(status) => status.success(),
        None => {
            let _ = child.kill();
            let _ = child.wait();
            false
        }
    }
}

fn wait_for_exit(child: &mut Child, timeout: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {}
            Err(_) => return None,
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn finish_ffmpeg_child(child: &mut Child) -> Result<std::process::ExitStatus, VideoError> {
    if let Some(status) = wait_for_exit(child, SEGMENT_EOF_TIMEOUT) {
        return Ok(status);
    }
    // Politely interrupt ffmpeg so it flushes the muxer and writes the moov atom.
    let pid = child.id() as libc::pid_t;
    if pid > 0 {
        // SAFETY: sends SIGINT to the child process we spawned and have not yet reaped.
        unsafe { libc::kill(pid, libc::SIGINT) };
    }
    if let Some(status) = wait_for_exit(child, SEGMENT_SIGINT_TIMEOUT) {
        return Ok(status);
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(VideoError::EncoderFailed(
        "ffmpeg timed out while finalizing segment".into(),
    ))
}

fn read_log_tail(path: &Path) -> String {
    let Ok(text) = fs::read_to_string(path) else {
        return String::new();
    };
    let trimmed = text.trim();
    if trimmed.len() <= 512 {
        trimmed.to_string()
    } else {
        let start = trimmed.floor_char_boundary(trimmed.len() - 512);
        trimmed[start..].to_string()
    }
}

fn sibling_temp_path(dest: &Path, tag: &str) -> PathBuf {
    let pid = std::process::id();
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut name = dest
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| "video".into());
    name.push(format!(".{tag}.{pid}.{seq}.partial"));
    match dest.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(name),
        _ => PathBuf::from(name),
    }
}

/// Normalizes a clockwise turn to `0`, `90`, `180`, or `270`.
pub(crate) fn normalize_rotation_cw(rotation_cw: u16) -> u16 {
    match (rotation_cw % 360) / 90 {
        1 => 90,
        2 => 180,
        3 => 270,
        _ => 0,
    }
}

/// Rotates a packed BGRA image (`src_w x src_h x 4` bytes) clockwise by
/// `rotation_cw` (`0`, `90`, `180`, or `270` degrees) into `dst`, returning the
/// rotated `(width, height)`.
pub(crate) fn rotate_bgra(
    src_w: u32,
    src_h: u32,
    src: &[u8],
    rotation_cw: u16,
    dst: &mut Vec<u8>,
) -> (u32, u32) {
    let rot = normalize_rotation_cw(rotation_cw);
    let len = (src_w as usize) * (src_h as usize) * 4;
    dst.resize(len, 0);
    if rot == 0 || src_w == 0 || src_h == 0 {
        dst.copy_from_slice(&src[..len]);
        return (src_w, src_h);
    }
    let sw = src_w as usize;
    let sh = src_h as usize;
    match rot {
        90 => {
            let dw = sh;
            for y in 0..sh {
                let s_row = y * sw * 4;
                let dx = sh - 1 - y;
                for x in 0..sw {
                    let s = s_row + x * 4;
                    let d = (x * dw + dx) * 4;
                    dst[d..d + 4].copy_from_slice(&src[s..s + 4]);
                }
            }
            (src_h, src_w)
        }
        180 => {
            for y in 0..sh {
                let s_row = y * sw * 4;
                let d_row = (sh - 1 - y) * sw * 4;
                for x in 0..sw {
                    let s = s_row + x * 4;
                    let d = d_row + (sw - 1 - x) * 4;
                    dst[d..d + 4].copy_from_slice(&src[s..s + 4]);
                }
            }
            (src_w, src_h)
        }
        270 => {
            let dw = sh;
            for y in 0..sh {
                let s_row = y * sw * 4;
                for x in 0..sw {
                    let s = s_row + x * 4;
                    let d = ((sw - 1 - x) * dw + y) * 4;
                    dst[d..d + 4].copy_from_slice(&src[s..s + 4]);
                }
            }
            (src_h, src_w)
        }
        _ => unreachable!(),
    }
}

/// Crops or letterbox-fits an arbitrary BGRA frame into exact `dst_w x dst_h`
/// dimensions so `ffmpeg` never crashes on odd dimensions or mid-recording
/// orientation changes.
fn fit_bgra_frame(src_w: u32, src_h: u32, src: &[u8], dst_w: u32, dst_h: u32, dst: &mut Vec<u8>) {
    let dst_len = (dst_w as usize) * (dst_h as usize) * 4;
    dst.resize(dst_len, 0);

    if src_w == dst_w && src_h == dst_h {
        dst.copy_from_slice(&src[..dst_len]);
        return;
    }

    // Fast path for odd-dimension 1-2px crop when source matches encoder size closely.
    if src_w >= dst_w && src_h >= dst_h && src_w - dst_w <= 2 && src_h - dst_h <= 2 {
        let src_stride = (src_w as usize) * 4;
        let dst_stride = (dst_w as usize) * 4;
        for y in 0..dst_h as usize {
            let s_off = y * src_stride;
            let d_off = y * dst_stride;
            dst[d_off..d_off + dst_stride].copy_from_slice(&src[s_off..s_off + dst_stride]);
        }
        return;
    }

    // Fill canvas with opaque black [B=0, G=0, R=0, A=255].
    for px in dst.chunks_exact_mut(4) {
        px.copy_from_slice(&[0, 0, 0, 255]);
    }

    // Preserve aspect ratio by letterboxing/pillarboxing centered inside dst_w x dst_h.
    let scale_x = dst_w as f64 / src_w.max(1) as f64;
    let scale_y = dst_h as f64 / src_h.max(1) as f64;
    let scale = scale_x.min(scale_y);
    let fit_w = ((src_w as f64 * scale).round() as u32).clamp(1, dst_w);
    let fit_h = ((src_h as f64 * scale).round() as u32).clamp(1, dst_h);
    let off_x = ((dst_w - fit_w) / 2) as usize;
    let off_y = ((dst_h - fit_h) / 2) as usize;

    let src_stride = (src_w as usize) * 4;
    let dst_stride = (dst_w as usize) * 4;
    for dy in 0..fit_h as usize {
        let sy = ((dy as u64 * src_h as u64) / fit_h as u64).min((src_h - 1) as u64) as usize;
        let s_row = sy * src_stride;
        let d_row = (off_y + dy) * dst_stride;
        for dx in 0..fit_w as usize {
            let sx = ((dx as u64 * src_w as u64) / fit_w as u64).min((src_w - 1) as u64) as usize;
            let s_idx = s_row + sx * 4;
            let d_idx = d_row + (off_x + dx) * 4;
            dst[d_idx..d_idx + 4].copy_from_slice(&src[s_idx..s_idx + 4]);
        }
    }
}

/// Center-crops the captured first BGRA frame into a square, scales to 420x420,
/// and atomically saves it as a quality-85 JPEG matching `library.rs`.
fn save_poster_thumbnail(poster: &PosterFrame, dest: &Path) -> io::Result<()> {
    if poster.width == 0 || poster.height == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "empty poster frame",
        ));
    }
    let side = poster.width.min(poster.height);
    let start_x = (poster.width - side) / 2;
    let start_y = (poster.height - side) / 2;
    let stride = (poster.width as usize) * 4;

    let mut rgb_bytes = Vec::with_capacity((side as usize) * (side as usize) * 3);
    for y in 0..side as usize {
        let row = (start_y as usize + y) * stride;
        for x in 0..side as usize {
            let idx = row + (start_x as usize + x) * 4;
            let b = poster.bgra[idx];
            let g = poster.bgra[idx + 1];
            let r = poster.bgra[idx + 2];
            rgb_bytes.extend_from_slice(&[r, g, b]);
        }
    }

    let square = RgbImage::from_raw(side, side, rgb_bytes)
        .ok_or_else(|| io::Error::other("poster RGB buffer size mismatch"))?;
    let small = image::imageops::thumbnail(&square, THUMBNAIL_SIZE, THUMBNAIL_SIZE);

    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp = sibling_temp_path(dest, "poster");
    let write_res = File::create(&tmp).and_then(|file| {
        image::codecs::jpeg::JpegEncoder::new_with_quality(BufWriter::new(file), THUMBNAIL_QUALITY)
            .encode_image(&small)
            .map_err(io::Error::other)
    });
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "denial-camera-video-test-{label}-{}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create test temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn solid_bgra_frame(width: u32, height: u32, b: u8, g: u8, r: u8) -> Vec<u8> {
        let mut out = Vec::with_capacity((width as usize) * (height as usize) * 4);
        for _ in 0..(width as usize * height as usize) {
            out.extend_from_slice(&[b, g, r, 255]);
        }
        out
    }

    #[test]
    fn fit_bgra_crops_odd_dimensions_and_letterboxes_orientation_change() {
        // Odd 5x3 -> even 4x2 crop keeps top-left pixels intact.
        let mut src = Vec::new();
        for y in 0..3u8 {
            for x in 0..5u8 {
                src.extend_from_slice(&[x, y, 200, 255]);
            }
        }
        let mut dst = Vec::new();
        fit_bgra_frame(5, 3, &src, 4, 2, &mut dst);
        assert_eq!(dst.len(), 4 * 2 * 4);
        assert_eq!(&dst[0..4], &[0, 0, 200, 255]);
        assert_eq!(&dst[3 * 4..4 * 4], &[3, 0, 200, 255]);
        assert_eq!(&dst[4 * 4..5 * 4], &[0, 1, 200, 255]);

        // Orientation change: portrait 4x8 into landscape 8x4 pillarboxes with black bars.
        let portrait = solid_bgra_frame(4, 8, 10, 20, 240);
        fit_bgra_frame(4, 8, &portrait, 8, 4, &mut dst);
        assert_eq!(dst.len(), 8 * 4 * 4);
        // Leftmost pixel (0, 0) should be black bar [0, 0, 0, 255].
        assert_eq!(&dst[0..4], &[0, 0, 0, 255]);
        // Center pixel (4, 2) should be the portrait frame's color [10, 20, 240, 255].
        let center = (2 * 8 + 4) * 4;
        assert_eq!(&dst[center..center + 4], &[10, 20, 240, 255]);
    }

    #[test]
    fn invalid_dimensions_rejected() {
        let dir = TempDir::new("invalid-dim");
        let cfg = VideoConfig {
            width: 1,
            height: 240,
            fps: 30,
            quality: VideoQuality::High,
            record_audio: false,
            rotation_cw: 0,
            output_dir: dir.path().to_path_buf(),
        };
        let err = Recorder::start(cfg).err().expect("1x240 should fail");
        assert!(err.contains("invalid video dimensions"), "unexpected error: {err}");
    }

    #[test]
    fn record_pause_resume_stop_end_to_end() {
        assert!(is_available(), "ffmpeg must be available on PATH for e2e test");
        let dir = TempDir::new("e2e-pause-resume");

        // Use odd dimensions (161x121) to also verify automatic even-dimension rounding (160x120).
        let cfg = VideoConfig {
            width: 161,
            height: 121,
            fps: 30,
            quality: VideoQuality::High,
            record_audio: false,
            rotation_cw: 0,
            output_dir: dir.path().to_path_buf(),
        };
        let mut rec = Recorder::start(cfg).expect("start recorder");
        let st0 = rec.status();
        assert!(st0.active);
        assert!(!st0.paused);
        assert!(!st0.has_audio);

        // Segment 1: >= 12 encoded red BGRA frames (odd 161x121), tolerant of CPU load.
        let red = solid_bgra_frame(161, 121, 0, 0, 255);
        let seg1_deadline = Instant::now() + Duration::from_secs(5);
        while rec.status().frames < 12 && Instant::now() < seg1_deadline {
            rec.push_frame(161, 121, &red);
            thread::sleep(Duration::from_millis(35));
        }
        let seg1_frames = rec.status().frames;
        assert!(seg1_frames >= 12, "expected >= 12 seg1 frames, got {seg1_frames}");

        rec.pause().expect("pause recording");
        assert!(rec.pause().is_err(), "double pause should error");
        let paused_status = rec.status();
        assert!(paused_status.paused);
        let elapsed_at_pause = paused_status.elapsed;

        // Frames pushed during pause must be ignored and elapsed must stay frozen.
        let ignored = solid_bgra_frame(160, 120, 255, 255, 255);
        for _ in 0..5 {
            rec.push_frame(160, 120, &ignored);
            thread::sleep(Duration::from_millis(40));
        }
        assert_eq!(rec.status().elapsed, elapsed_at_pause);

        rec.resume().expect("resume recording");
        assert!(rec.resume().is_err(), "double resume should error");
        assert!(!rec.status().paused);

        // Segment 2: >= 12 more encoded blue BGRA frames, including orientation-changed frames.
        let blue = solid_bgra_frame(160, 120, 255, 0, 0);
        let rotated = solid_bgra_frame(120, 160, 0, 255, 0);
        let seg2_target = seg1_frames + 12;
        let seg2_deadline = Instant::now() + Duration::from_secs(5);
        let mut step = 0usize;
        while rec.status().frames < seg2_target && Instant::now() < seg2_deadline {
            if step % 6 == 3 {
                rec.push_frame(120, 160, &rotated);
            } else {
                rec.push_frame(160, 120, &blue);
            }
            step += 1;
            thread::sleep(Duration::from_millis(35));
        }
        assert!(
            rec.status().frames >= seg2_target,
            "expected >= {seg2_target} total frames, got {}",
            rec.status().frames
        );

        let saved = rec.stop().expect("stop and finalize recording");
        let fname = saved
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .expect("filename");
        assert!(fname.starts_with("VID_"), "expected VID_ prefix: {fname}");
        assert!(fname.ends_with(".mp4"), "expected .mp4 extension: {fname}");
        assert!(saved.path.exists(), "output MP4 must exist");
        assert!(
            fs::metadata(&saved.path).expect("metadata").len() > 1000,
            "output MP4 should be non-empty"
        );
        assert!(
            saved.duration >= Duration::from_millis(600),
            "expected >= 0.6s recorded duration, got {:?}",
            saved.duration
        );

        // Verify no leftover temp/partial files remain in output_dir.
        let entries: Vec<PathBuf> = fs::read_dir(dir.path())
            .expect("read_dir")
            .flatten()
            .map(|e| e.path())
            .collect();
        assert_eq!(entries, vec![saved.path.clone()]);

        // Verify H.264 stream, even dimensions (160x120), faststart, and duration via ffprobe.
        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=codec_name,width,height",
                "-of",
                "default=noprint_wrappers=1",
            ])
            .arg(&saved.path)
            .output()
            .expect("run ffprobe");
        assert!(probe.status.success());
        let probe_text = String::from_utf8_lossy(&probe.stdout);
        assert!(probe_text.contains("codec_name=h264"), "probe: {probe_text}");
        assert!(probe_text.contains("width=160"), "probe: {probe_text}");
        assert!(probe_text.contains("height=120"), "probe: {probe_text}");

        let probed_dur = probe_duration_secs(&saved.path).expect("probe duration");
        assert!(
            (0.5..=3.0).contains(&probed_dur),
            "unexpected probed duration: {probed_dur}"
        );

        // Verify moov atom precedes mdat (faststart).
        let bytes = fs::read(&saved.path).expect("read mp4");
        let moov = bytes.windows(4).position(|w| w == b"moov").expect("moov atom");
        let mdat = bytes.windows(4).position(|w| w == b"mdat").expect("mdat atom");
        assert!(moov < mdat, "expected faststart moov ({moov}) before mdat ({mdat})");

        // Verify poster thumbnail was written to cache and clean it up after verifying.
        if let Some(cached_thumb) = thumbnail_cache_path(&saved.path) {
            assert!(cached_thumb.exists(), "poster thumbnail should be cached");
            let img = image::open(&cached_thumb).expect("open cached poster thumbnail");
            assert_eq!(img.width(), THUMBNAIL_SIZE);
            assert_eq!(img.height(), THUMBNAIL_SIZE);
            let _ = fs::remove_file(&cached_thumb);
        }

        // Verify extract_thumbnail helper produces an exact square JPEG.
        let extracted = dir.path().join("extracted.jpg");
        extract_thumbnail(&saved.path, &extracted, 200).expect("extract thumbnail");
        let thumb = image::open(&extracted).expect("open extracted thumbnail");
        assert_eq!(thumb.width(), 200);
        assert_eq!(thumb.height(), 200);
    }

    #[test]
    fn record_with_audio_or_fallback_and_cancel_cleans_up() {
        assert!(is_available());
        let dir = TempDir::new("audio-and-cancel");

        // First test cancel() cleans up all temporary files cleanly.
        let cfg = VideoConfig {
            width: 160,
            height: 120,
            fps: 30,
            quality: VideoQuality::Medium,
            record_audio: true,
            rotation_cw: 0,
            output_dir: dir.path().to_path_buf(),
        };
        let rec = Recorder::start(cfg.clone()).expect("start for cancel");
        let frame = solid_bgra_frame(160, 120, 40, 180, 60);
        for _ in 0..5 {
            rec.push_frame(160, 120, &frame);
            thread::sleep(Duration::from_millis(30));
        }
        rec.cancel();
        let remaining: Vec<_> = fs::read_dir(dir.path()).expect("read_dir").flatten().collect();
        assert!(
            remaining.is_empty(),
            "cancel should leave no files behind: {remaining:?}"
        );

        // Next record with record_audio: true across a pause + resume boundary
        // (records AAC audio if PipeWire/Pulse is active, or falls back cleanly
        // to video-only on headless systems).
        let mut rec = Recorder::start(cfg).expect("start with audio flag");
        let expect_audio = rec.status().has_audio;
        for _ in 0..10 {
            rec.push_frame(160, 120, &frame);
            thread::sleep(Duration::from_millis(35));
        }
        rec.pause().expect("pause audio recording");
        thread::sleep(Duration::from_millis(120));
        rec.resume().expect("resume audio recording");
        let frame2 = solid_bgra_frame(160, 120, 200, 100, 40);
        for _ in 0..10 {
            rec.push_frame(160, 120, &frame2);
            thread::sleep(Duration::from_millis(35));
        }
        let saved = rec.stop().expect("stop audio recording");
        assert!(saved.path.exists());
        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_type,codec_name",
                "-of",
                "default=noprint_wrappers=1",
            ])
            .arg(&saved.path)
            .output()
            .expect("ffprobe");
        assert!(probe.status.success());
        let out = String::from_utf8_lossy(&probe.stdout);
        assert!(out.contains("codec_name=h264"), "probe: {out}");
        if expect_audio {
            assert!(out.contains("codec_name=aac"), "expected aac stream: {out}");
        }
        // Full decode pass verifies concatenated bitstream has zero errors.
        let decode = Command::new("ffmpeg")
            .args(["-hide_banner", "-v", "error", "-i"])
            .arg(&saved.path)
            .args(["-f", "null", "-"])
            .output()
            .expect("full decode verify");
        assert!(
            decode.status.success() && decode.stderr.is_empty(),
            "decode failed: {}",
            String::from_utf8_lossy(&decode.stderr)
        );
        if let Some(cached_thumb) = thumbnail_cache_path(&saved.path) {
            let _ = fs::remove_file(&cached_thumb);
        }
    }

    #[test]
    fn stop_with_zero_frames_returns_error_and_cleans_up() {
        assert!(is_available());
        let dir = TempDir::new("zero-frames");
        let cfg = VideoConfig {
            width: 160,
            height: 120,
            fps: 30,
            quality: VideoQuality::Medium,
            record_audio: true,
            rotation_cw: 0,
            output_dir: dir.path().to_path_buf(),
        };
        let rec = Recorder::start(cfg).expect("start");
        let res = rec.stop();
        assert!(res.is_err(), "stopping with 0 frames should return Err");
        let remaining: Vec<_> = fs::read_dir(dir.path()).expect("read_dir").flatten().collect();
        assert!(
            remaining.is_empty(),
            "failed 0-frame stop should leave no temp files: {remaining:?}"
        );
    }

    #[test]
    fn stop_while_paused_and_empty_resumed_segment_preserve_recorded_video() {
        assert!(is_available());
        let dir = TempDir::new("paused-stop");
        let frame = solid_bgra_frame(160, 120, 20, 140, 220);

        // Case 1: record -> pause -> stop directly while paused.
        let cfg = VideoConfig {
            width: 160,
            height: 120,
            fps: 30,
            quality: VideoQuality::Medium,
            record_audio: false,
            rotation_cw: 0,
            output_dir: dir.path().to_path_buf(),
        };
        let mut rec = Recorder::start(cfg.clone()).expect("start case 1");
        for _ in 0..8 {
            rec.push_frame(160, 120, &frame);
            thread::sleep(Duration::from_millis(30));
        }
        rec.pause().expect("pause case 1");
        let saved1 = rec.stop().expect("stop while paused");
        assert!(saved1.path.exists());
        assert!(probe_duration_secs(&saved1.path).is_some_and(|d| d > 0.1));
        if let Some(t) = thumbnail_cache_path(&saved1.path) {
            let _ = fs::remove_file(t);
        }

        // Case 2: record -> pause -> resume -> stop immediately with 0 frames in segment 2.
        let mut rec2 = Recorder::start(VideoConfig {
            record_audio: true,
            ..cfg
        })
        .expect("start case 2");
        for _ in 0..10 {
            rec2.push_frame(160, 120, &frame);
            thread::sleep(Duration::from_millis(35));
        }
        rec2.pause().expect("pause case 2");
        rec2.resume().expect("resume case 2");
        // Stop right away before pushing any frames to segment 2.
        let saved2 = rec2.stop().expect("stop after empty resumed segment");
        assert!(saved2.path.exists());
        assert_ne!(saved1.path, saved2.path, "unique filenames within same second");
        assert!(probe_duration_secs(&saved2.path).is_some_and(|d| d > 0.1));
        if let Some(t) = thumbnail_cache_path(&saved2.path) {
            let _ = fs::remove_file(t);
        }
    }

    #[test]
    fn helpers_handle_missing_files_and_errors() {
        let dir = TempDir::new("helpers-err");
        let missing = dir.path().join("does_not_exist.mp4");
        assert!(probe_duration_secs(&missing).is_none());
        let dest = dir.path().join("out.jpg");
        assert!(extract_thumbnail(&missing, &dest, 0).is_err());
        assert!(extract_thumbnail(&missing, &dest, 200).is_err());
        assert!(!dest.exists());
    }

    #[test]
    fn rotate_bgra_maps_pixels_for_all_cardinals() {
        // 2x3 image where pixel (x, y) stores [x, y, 100, 255].
        let mut src = Vec::new();
        for y in 0..3u8 {
            for x in 0..2u8 {
                src.extend_from_slice(&[x, y, 100, 255]);
            }
        }
        let mut dst = Vec::new();

        // 0 deg: unchanged.
        assert_eq!(rotate_bgra(2, 3, &src, 0, &mut dst), (2, 3));
        assert_eq!(dst, src);

        // 90 deg CW: 3x2. (0,0) -> (2,0), (1,0) -> (2,1), (0,2) -> (0,0).
        assert_eq!(rotate_bgra(2, 3, &src, 90, &mut dst), (3, 2));
        assert_eq!(&dst[0..4], &[0, 2, 100, 255]);
        assert_eq!(&dst[2 * 4..3 * 4], &[0, 0, 100, 255]);
        assert_eq!(&dst[(3 + 2) * 4..(3 + 3) * 4], &[1, 0, 100, 255]);

        // 180 deg: 2x3. (0,0) -> (1,2), (1,2) -> (0,0).
        assert_eq!(rotate_bgra(2, 3, &src, 180, &mut dst), (2, 3));
        assert_eq!(&dst[0..4], &[1, 2, 100, 255]);
        assert_eq!(&dst[5 * 4..6 * 4], &[0, 0, 100, 255]);

        // 270 deg CW: 3x2. (1,0) -> (0,0), (0,0) -> (0,1), (0,2) -> (2,1).
        assert_eq!(rotate_bgra(2, 3, &src, 270, &mut dst), (3, 2));
        assert_eq!(&dst[0..4], &[1, 0, 100, 255]);
        assert_eq!(&dst[3 * 4..4 * 4], &[0, 0, 100, 255]);
        assert_eq!(&dst[(3 + 2) * 4..(3 + 3) * 4], &[0, 2, 100, 255]);
    }

    #[test]
    fn record_rotated_90_cw_produces_landscape_mp4() {
        assert!(is_available());
        let dir = TempDir::new("rotated-90");
        let cfg = VideoConfig {
            width: 120,
            height: 160,
            fps: 30,
            quality: VideoQuality::Medium,
            record_audio: false,
            rotation_cw: 90,
            output_dir: dir.path().to_path_buf(),
        };
        let rec = Recorder::start(cfg).expect("start rotated recorder");
        let frame = solid_bgra_frame(120, 160, 50, 120, 210);
        let deadline = Instant::now() + Duration::from_secs(5);
        while rec.status().frames < 8 && Instant::now() < deadline {
            rec.push_frame(120, 160, &frame);
            thread::sleep(Duration::from_millis(35));
        }
        let saved = rec.stop().expect("stop rotated recorder");
        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=width,height",
                "-of",
                "default=noprint_wrappers=1",
            ])
            .arg(&saved.path)
            .output()
            .expect("ffprobe");
        assert!(probe.status.success());
        let out = String::from_utf8_lossy(&probe.stdout);
        assert!(out.contains("width=160"), "expected 160x120: {out}");
        assert!(out.contains("height=120"), "expected 160x120: {out}");
        if let Some(t) = thumbnail_cache_path(&saved.path) {
            let _ = fs::remove_file(t);
        }
    }
}
