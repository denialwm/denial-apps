//! Plays one video. One thread reads and decodes; another shows each picture
//! when its time comes and keeps the clock, which follows the sound.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rustix::event::{EventfdFlags, eventfd};

use super::audio::{Audio, RATE};
use super::media::{Info, Media, Next};
use super::surface::{Edges, Picture, Screen, Slot, Stage};

/// Pictures decoded ahead.
const AHEAD: usize = 3;
/// Sound decoded ahead, in microseconds.
const SOUND_AHEAD: i64 = 500_000;
/// Pictures read ahead while looking for sound that is late in the file.
const READ_AHEAD: usize = 48 << 20;
/// The longest side of a picture the CPU decoded.
const LONGEST_DRAWN: i32 = 2560;
/// A picture may show this much early, in microseconds: the compositor takes
/// it for its next frame.
const EARLY: i64 = 2_000;
/// Behind by this much, decoding leaves pictures out.
const LATE: i64 = 150_000;
/// Sound that has not started by then is not waited for.
const SOUND_START: Duration = Duration::from_millis(1_500);
/// The clock jumps to the sound when they are this far apart, and otherwise
/// leans to it.
const APART: i64 = 80_000;

pub enum Event {
    /// What the file is, once it is open.
    Opened(Info),
    /// The first picture is there: it shows with the window's next frame that
    /// has a place for it.
    Ready,
    Ended,
    Failed(String),
}

#[derive(Default)]
struct Clock {
    /// The time in the video, at `since` while it runs.
    time: i64,
    since: Option<Instant>,
    /// Until the sound is heard, the clock waits for it.
    waits_for_sound: Option<Instant>,
}

impl Clock {
    fn now(&self) -> i64 {
        self.time
            + self
                .since
                .map_or(0, |since| since.elapsed().as_micros() as i64)
    }

    fn set(&mut self, time: i64) {
        self.time = time;
        if self.since.is_some() {
            self.since = Some(Instant::now());
        }
    }

    fn stop(&mut self) {
        self.time = self.now();
        self.since = None;
        self.waits_for_sound = None;
    }

    fn start(&mut self) {
        self.waits_for_sound = None;
        self.since.get_or_insert_with(Instant::now);
    }
}

struct Timed {
    picture: Picture,
    pts: i64,
    duration: i64,
}

struct State {
    quit: bool,
    playing: bool,
    seek: Option<i64>,
    /// The first picture since the start or a seek has not shown yet.
    fresh: bool,
    pictures: VecDeque<Timed>,
    /// Memory for pictures off the CPU, back from the compositor.
    slots: Vec<Slot>,
    decoded_all: bool,
    /// Where the last picture shown ends.
    shown_until: i64,
    ended: bool,
    behind: bool,
    clock: Clock,
}

struct Shared {
    state: Mutex<State>,
    /// For the decoder.
    changed: Condvar,
    /// For the screen.
    wake: OwnedFd,
    stop: Arc<AtomicBool>,
    audio: OnceLock<Audio>,
    stage: OnceLock<Arc<Mutex<Stage>>>,
    muted: AtomicBool,
    events: async_channel::Sender<Event>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn wake(&self) {
        self.changed.notify_all();
        let _ = rustix::io::write(&self.wake, &1u64.to_ne_bytes());
    }

    fn fail(&self, error: impl ToString) {
        if !self.stop.load(Ordering::Relaxed) {
            let _ = self.events.try_send(Event::Failed(error.to_string()));
        }
    }
}

/// A video on its way. It goes away with the player: cover its place first.
pub struct Player {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    /// Opens `path` and plays it under the window.
    ///
    /// # Safety
    ///
    /// `display` and `window` are GPUI's live wl_display and wl_surface, and
    /// outlive the player.
    pub unsafe fn new(
        path: PathBuf,
        display: *mut c_void,
        window: *mut c_void,
        muted: bool,
    ) -> io::Result<(Self, async_channel::Receiver<Event>)> {
        let (events, received) = async_channel::unbounded();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                quit: false,
                playing: true,
                seek: None,
                fresh: true,
                pictures: VecDeque::new(),
                slots: Vec::new(),
                decoded_all: false,
                shown_until: 0,
                ended: false,
                behind: false,
                clock: Clock::default(),
            }),
            changed: Condvar::new(),
            wake: eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?,
            stop: Arc::default(),
            audio: OnceLock::new(),
            stage: OnceLock::new(),
            muted: AtomicBool::new(muted),
            events,
        });
        struct Handles(*mut c_void, *mut c_void);
        // SAFETY: libwayland's objects may be used from any thread.
        unsafe impl Send for Handles {}
        let handles = Handles(display, window);
        let thread = std::thread::Builder::new()
            .name("gallery-video".into())
            .spawn({
                let shared = shared.clone();
                move || {
                    let handles = handles;
                    // SAFETY: as this function's caller promises; `drop` waits for
                    // this thread.
                    let ran = unsafe { Screen::new(handles.0, handles.1) }
                        .and_then(|screen| run(&shared, &path, screen));
                    if let Err(error) = ran {
                        shared.fail(error);
                    }
                }
            })?;
        let player = Self {
            shared,
            thread: Some(thread),
        };
        Ok((player, received))
    }

    pub fn playing(&self) -> bool {
        self.shared.state().playing
    }

    /// Plays on, or again from the start once it ended.
    pub fn play(&self, play: bool) {
        let mut state = self.shared.state();
        if state.playing == play {
            return;
        }
        state.playing = play;
        if play && state.ended {
            seek(&mut state, 0);
        }
        drop(state);
        self.shared.wake();
    }

    pub fn mute(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
        if let Some(audio) = self.shared.audio.get() {
            audio.mute(muted);
        }
    }

    /// Goes to `time`, in microseconds.
    pub fn seek(&self, time: i64) {
        seek(&mut self.shared.state(), time.max(0));
        self.shared.wake();
    }

    /// The time in the video, in microseconds.
    pub fn time(&self) -> i64 {
        let state = self.shared.state();
        state.seek.unwrap_or_else(|| state.clock.now())
    }

    /// See `Stage::place`.
    pub fn place(&self, whole: Edges, window: (i32, i32)) -> bool {
        self.shared
            .stage
            .get()
            .is_some_and(|stage| stage.lock().unwrap().place(whole, window))
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.state().quit = true;
        self.shared.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn seek(state: &mut State, time: i64) {
    state.seek = Some(time);
    state.ended = false;
}

fn run(shared: &Arc<Shared>, path: &Path, mut screen: Screen) -> io::Result<()> {
    let _ = shared.stage.set(screen.stage());
    let node = screen.render_node();
    let formats = screen.formats();
    let mut media = Media::open(path, node.as_deref(), &shared.stop)?;
    let info = media.info();
    if info.has_audio()
        && let Some(audio) = Audio::open()
    {
        audio.mute(shared.muted.load(Ordering::Relaxed));
        let _ = shared.audio.set(audio);
    }
    let _ = shared.events.try_send(Event::Opened(info));
    let decoder = std::thread::Builder::new()
        .name("gallery-decoder".into())
        .spawn({
            let shared = shared.clone();
            move || {
                let mut decoder = Decoder {
                    shared: &shared,
                    info,
                    from: 0,
                    sound_at: None,
                    sound_ended: shared.audio.get().is_none(),
                    seeking: false,
                    leftover: Vec::new(),
                    takes: Box::new(move |format| formats.contains(&format)),
                    decoded: false,
                };
                if let Err(error) = decoder.run(&mut media) {
                    shared.fail(error);
                }
            }
        })?;
    let shown = show(shared, &mut screen, info.rotation);
    shared.stop.store(true, Ordering::Relaxed);
    shared.state().quit = true;
    shared.changed.notify_all();
    let _ = decoder.join();
    shown
}

struct Decoder<'a> {
    shared: &'a Shared,
    info: Info,
    /// What ends before is left out: where a seek went.
    from: i64,
    /// Where the next sound goes, once there was some.
    sound_at: Option<i64>,
    sound_ended: bool,
    /// No picture came of the last seek yet.
    seeking: bool,
    /// Sound the ring had no room for.
    leftover: Vec<f32>,
    takes: Box<dyn Fn((u32, u64)) -> bool>,
    /// This decoder made a picture, so it works.
    decoded: bool,
}

impl Decoder<'_> {
    fn run(&mut self, media: &mut Media) -> io::Result<()> {
        loop {
            let mut state = self.shared.state();
            if state.quit {
                return Ok(());
            }
            // Under a moving finger seeks come faster than pictures: each one
            // shows its picture before the newest is next.
            if !self.seeking
                && let Some(time) = state.seek.take()
            {
                state.pictures.clear();
                state.decoded_all = false;
                state.fresh = true;
                state.behind = false;
                state.clock.stop();
                state.clock.set(time);
                drop(state);
                self.seek(media, time)?;
                self.shared.wake();
                continue;
            }
            let wants_picture = !state.decoded_all && state.pictures.len() < AHEAD;
            let behind = state.behind;
            let waiting = self.shared.audio.get().and_then(Audio::waiting);
            let wants_sound = !self.sound_ended
                && waiting.is_some_and(|waiting| waiting < SOUND_AHEAD)
                && (media.video_waiting() < READ_AHEAD || !self.leftover.is_empty());
            if !wants_picture && !wants_sound {
                // The ring empties without a word.
                let nap = if self.sound_ended || !state.playing {
                    Duration::from_secs(3600)
                } else {
                    Duration::from_millis(100)
                };
                let _ = self.shared.changed.wait_timeout(state, nap).unwrap();
                continue;
            }
            drop(state);
            media.hurry(behind);
            if wants_sound {
                self.sound(media)?;
            }
            if wants_picture {
                self.picture(media)?;
            }
        }
    }

    fn seek(&mut self, media: &mut Media, time: i64) -> io::Result<()> {
        media.seek(time)?;
        self.seeking = true;
        self.from = time;
        self.sound_at = None;
        self.leftover.clear();
        if let Some(audio) = self.shared.audio.get() {
            audio.play(false);
            audio.flush(time);
            self.sound_ended = false;
        }
        Ok(())
    }

    fn sound(&mut self, media: &mut Media) -> io::Result<()> {
        let audio = self.shared.audio.get().expect("there is sound");
        if !self.leftover.is_empty() {
            let rest = audio.write(&self.leftover).len();
            self.leftover.drain(..self.leftover.len() - rest);
            return Ok(());
        }
        let (samples, pts) = match media.audio() {
            Ok(Next::Got(got)) => got,
            Ok(Next::Hungry) => return media.read().map(|_| ()),
            Ok(Next::End) => {
                self.sound_ended = true;
                return Ok(());
            }
            Err(error) => {
                eprintln!("gallery: this video's sound: {error}");
                self.sound_ended = true;
                return Ok(());
            }
        };
        let starts = self.sound_at.unwrap_or(self.from);
        let mut samples = samples;
        if let Some(pts) = pts {
            // Gaps become silence, and what is before its time is left out.
            // Small differences are only rounding.
            let off = (pts - starts) * RATE / 1_000_000;
            let slack = if self.sound_at.is_some() {
                RATE / 50
            } else {
                0
            };
            if off > slack {
                // The ring holds no more than a second or two of it.
                audio.write_silence(off.min(RATE) as u32);
                self.sound_at = Some(starts + off.min(RATE) * 1_000_000 / RATE);
                if off > RATE {
                    self.leftover = vec![0.0; ((off - RATE) as usize).min(60 * RATE as usize) * 2];
                    self.sound_at = Some(pts);
                }
            } else if off < -slack {
                let skip = (-off as usize * 2).min(samples.len());
                samples = &samples[skip..];
            }
        }
        if samples.is_empty() {
            return Ok(());
        }
        let at = self.sound_at.unwrap_or(starts);
        self.sound_at = Some(at + samples.len() as i64 / 2 * 1_000_000 / RATE);
        if self.leftover.is_empty() {
            self.leftover.extend_from_slice(audio.write(samples));
        } else {
            self.leftover.extend_from_slice(samples);
        }
        Ok(())
    }

    fn picture(&mut self, media: &mut Media) -> io::Result<()> {
        let frame = match media.video() {
            Ok(Next::Got(frame)) => frame,
            Ok(Next::Hungry) => return media.read().map(|_| ()),
            Ok(Next::End) if self.decoded || self.info.on_cpu() => {
                self.seeking = false;
                self.shared.state().decoded_all = true;
                self.shared.wake();
                return Ok(());
            }
            Ok(Next::End) => return self.next_decoder(media, "no picture"),
            Err(error) if self.decoded || self.info.on_cpu() => return Err(error),
            Err(error) => return self.next_decoder(media, &error.to_string()),
        };
        let duration = frame.duration();
        let pts = frame.pts().unwrap_or(self.from);
        if pts + duration <= self.from && self.from > 0 {
            return Ok(());
        }
        let picture = if frame.planes().len() == 0 {
            let (width, height) = frame.size();
            let scale = (LONGEST_DRAWN as f32 / width.max(height) as f32).min(1.0);
            let size = (
                ((width as f32 * scale) as i32).max(1),
                ((height as f32 * scale) as i32).max(1),
            );
            let slot = self.shared.state().slots.pop();
            let mut slot = match slot.filter(|slot| slot.size() == size) {
                Some(slot) => slot,
                None => Slot::new(size)?,
            };
            if let Err(error) = media.convert(&frame, slot.pixels(), size, false) {
                if self.info.on_cpu() {
                    return Err(error);
                }
                return self.next_decoder(media, &error.to_string());
            }
            Picture::Drawn(slot, frame.colors())
        } else if (self.takes)(frame.format()) {
            Picture::Decoded(frame)
        } else {
            let (fourcc, modifier) = frame.format();
            return self.next_decoder(
                media,
                &format!("the compositor takes no {fourcc:#x} with modifier {modifier:#x}"),
            );
        };
        self.decoded = true;
        self.seeking = false;
        self.shared.state().pictures.push_back(Timed {
            picture,
            pts,
            duration,
        });
        self.shared.wake();
        Ok(())
    }

    fn next_decoder(&mut self, media: &mut Media, why: &str) -> io::Result<()> {
        eprintln!("gallery: decoding on {}: {why}", self.info.decoder());
        media.next_decoder()?;
        self.info = media.info();
        self.decoded = false;
        let from = self.from;
        self.seek(media, from)
    }
}

/// Shows the pictures, each at its time, until the player goes.
fn show(shared: &Shared, screen: &mut Screen, rotation: i32) -> io::Result<()> {
    let mut ready = false;
    loop {
        let mut old = Vec::new();
        let mut state = shared.state();
        if state.quit {
            return Ok(());
        }
        let playing = state.playing;
        let audio = shared.audio.get().filter(|audio| audio.waiting().is_some());

        // The clock goes while it plays, from the first picture on.
        if !playing {
            if state.clock.since.is_some() || state.clock.waits_for_sound.is_some() {
                state.clock.stop();
                if let Some(audio) = audio {
                    audio.play(false);
                }
            }
        } else if !state.fresh && state.seek.is_none() && state.clock.since.is_none() {
            let heard = audio.and_then(Audio::heard);
            match (audio, state.clock.waits_for_sound) {
                (None, _) => state.clock.start(),
                (Some(audio), None) => {
                    audio.play(true);
                    state.clock.waits_for_sound = Some(Instant::now());
                }
                (Some(_), Some(since)) => {
                    if heard.is_some_and(|heard| heard >= state.clock.time)
                        || since.elapsed() > SOUND_START
                    {
                        state.clock.start();
                    }
                }
            }
        } else if state.clock.since.is_some()
            && let Some(heard) = audio.and_then(Audio::heard)
        {
            let now = state.clock.now();
            let apart = heard - now;
            let lean = if apart.abs() > APART {
                apart
            } else {
                apart / 16
            };
            state.clock.set(now + lean);
        }

        let now = state.clock.now();
        let due = now + EARLY;
        let mut next = None;
        if state.seek.is_none() || state.fresh {
            while !state.fresh && state.pictures.get(1).is_some_and(|after| after.pts <= due) {
                old.extend(state.pictures.pop_front());
            }
            let show_it = state.fresh || (state.clock.since.is_some());
            if show_it
                && state
                    .pictures
                    .front()
                    .is_some_and(|front| state.fresh || front.pts <= due)
            {
                next = state.pictures.pop_front();
            }
        }
        if let Some(timed) = &next {
            state.fresh = false;
            state.behind = state.clock.since.is_some() && now - timed.pts > LATE;
            state.shown_until = timed.pts + timed.duration;
        }
        let finished = state.decoded_all
            && state.seek.is_none()
            && state.pictures.is_empty()
            && next.is_none()
            && playing
            // Nothing at all came of a seek to the very end.
            && (state.fresh || (state.clock.since.is_some() && now >= state.shown_until));
        if finished {
            state.playing = false;
            state.ended = true;
            state.fresh = false;
            state.clock.stop();
            if let Some(audio) = audio {
                audio.play(false);
            }
        }
        let timeout = if !state.playing || state.fresh {
            None
        } else if state.clock.since.is_none() {
            Some(Duration::from_millis(4))
        } else {
            let until = match state.pictures.front() {
                Some(front) => front.pts - EARLY,
                None if state.decoded_all => state.shown_until,
                // The decoder says when there is one.
                None => now + 100_000,
            };
            Some(Duration::from_micros((until - now).clamp(0, 500_000) as u64))
        };
        let awake = state.playing;
        drop(state);

        let more_room = next.is_some() || !old.is_empty();
        if let Some(timed) = next {
            screen.show(timed.picture, rotation)?;
            if !ready {
                ready = true;
                let _ = shared.events.try_send(Event::Ready);
            }
        }
        recycle(shared, old.into_iter().map(|timed| timed.picture));
        if more_room {
            shared.changed.notify_all();
        }
        screen.keep_awake(awake);
        if finished {
            let _ = shared.events.try_send(Event::Ended);
        }
        let done = screen.wait(shared.wake.as_fd(), timeout)?;
        recycle(shared, done.into_iter());
    }
}

fn recycle(shared: &Shared, pictures: impl Iterator<Item = Picture>) {
    for picture in pictures {
        if let Picture::Drawn(slot, _) = picture {
            shared.state().slots.push(slot);
        }
    }
}
