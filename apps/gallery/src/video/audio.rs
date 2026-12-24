//! A video's sound, through audio.c: a PipeWire stream that says what is
//! heard right now.

use std::ffi::c_void;
use std::ptr::{NonNull, null};

pub const RATE: i64 = 48_000;

unsafe extern "C" {
    fn gallery_audio_open() -> *mut c_void;
    fn gallery_audio_close(audio: *mut c_void);
    fn gallery_audio_play(audio: *mut c_void, play: bool);
    fn gallery_audio_mute(audio: *mut c_void, muted: bool);
    fn gallery_audio_flush(audio: *mut c_void, time: i64);
    fn gallery_audio_write(audio: *mut c_void, samples: *const f32, count: u32) -> u32;
    fn gallery_audio_waiting(audio: *mut c_void) -> i32;
    fn gallery_audio_heard(audio: *mut c_void, time: *mut i64) -> bool;
}

pub struct Audio(NonNull<c_void>);

// SAFETY: every call takes the lock of PipeWire's thread loop.
unsafe impl Send for Audio {}
unsafe impl Sync for Audio {}

impl Audio {
    pub fn open() -> Option<Self> {
        // SAFETY: a stream or NULL; the calls below pass the live stream.
        NonNull::new(unsafe { gallery_audio_open() }).map(Self)
    }

    pub fn play(&self, play: bool) {
        unsafe { gallery_audio_play(self.0.as_ptr(), play) };
    }

    pub fn mute(&self, muted: bool) {
        unsafe { gallery_audio_mute(self.0.as_ptr(), muted) };
    }

    /// Forgets what was not heard yet; the next samples begin at `time`.
    pub fn flush(&self, time: i64) {
        unsafe { gallery_audio_flush(self.0.as_ptr(), time) };
    }

    /// Adds stereo samples and returns those that did not fit.
    pub fn write<'a>(&self, samples: &'a [f32]) -> &'a [f32] {
        let count = (samples.len() / 2) as u32;
        // SAFETY: `count` stereo samples are there.
        let wrote = unsafe { gallery_audio_write(self.0.as_ptr(), samples.as_ptr(), count) };
        &samples[wrote as usize * 2..]
    }

    pub fn write_silence(&self, count: u32) {
        unsafe { gallery_audio_write(self.0.as_ptr(), null(), count) };
    }

    /// Microseconds of sound written and not taken yet; None once the stream
    /// broke.
    pub fn waiting(&self) -> Option<i64> {
        let waiting = unsafe { gallery_audio_waiting(self.0.as_ptr()) };
        (waiting >= 0).then(|| i64::from(waiting) * 1_000_000 / RATE)
    }

    /// The time in the video of what is heard now.
    pub fn heard(&self) -> Option<i64> {
        let mut time = 0;
        unsafe { gallery_audio_heard(self.0.as_ptr(), &mut time) }.then_some(time)
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        // SAFETY: opened once, closed once.
        unsafe { gallery_audio_close(self.0.as_ptr()) };
    }
}
