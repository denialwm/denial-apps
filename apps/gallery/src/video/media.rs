//! A video file: its packets, pictures and sound, through media.c.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io;
use std::os::fd::{BorrowedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{NonNull, null, null_mut};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Info {
    /// Microseconds, 0 when the file does not say.
    pub duration: i64,
    /// As shown: turned upright, with square pixels.
    pub width: i32,
    pub height: i32,
    /// Degrees clockwise that turn the frames upright.
    pub rotation: i32,
    has_audio: i32,
    decoder: i32,
}

impl Info {
    pub fn has_audio(&self) -> bool {
        self.has_audio != 0
    }

    pub fn decoder(&self) -> &'static str {
        match self.decoder {
            0 => "V4L2",
            1 => "VA-API",
            _ => "the CPU",
        }
    }

    pub fn on_cpu(&self) -> bool {
        self.decoder == 2
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RawFrame {
    pts: i64,
    duration: i64,
    modifier: u64,
    fourcc: u32,
    width: i32,
    height: i32,
    planes: i32,
    fd: [i32; 4],
    offset: [u32; 4],
    stride: [u32; 4],
    matrix: i32,
    full_range: i32,
    transfer: i32,
    primaries: i32,
    frame: *mut c_void,
}

unsafe extern "C" {
    fn gallery_media_open(
        path: *const c_char,
        render_node: *const c_char,
        hardware: bool,
        sound: bool,
        stop: *const AtomicBool,
        opened: *mut *mut c_void,
    ) -> c_int;
    fn gallery_media_close(media: *mut c_void);
    fn gallery_media_info(media: *const c_void, info: *mut Info);
    fn gallery_media_read(media: *mut c_void) -> c_int;
    fn gallery_media_video_bytes(media: *const c_void) -> usize;
    fn gallery_media_hurry(media: *mut c_void, hurry: bool);
    fn gallery_media_video(media: *mut c_void, frame: *mut RawFrame) -> c_int;
    fn gallery_media_convert(
        media: *mut c_void,
        frame: *const RawFrame,
        pixels: *mut u8,
        stride: c_int,
        width: c_int,
        height: c_int,
        sdr: bool,
    ) -> c_int;
    fn gallery_media_audio(
        media: *mut c_void,
        samples: *mut *const f32,
        count: *mut c_int,
        pts: *mut i64,
    ) -> c_int;
    fn gallery_media_seek(media: *mut c_void, time: i64) -> c_int;
    fn gallery_media_next_decoder(media: *mut c_void) -> c_int;
    fn gallery_media_error(error: c_int, text: *mut c_char, size: usize);
    fn gallery_frame_free(frame: *mut c_void);
}

fn check(result: c_int) -> io::Result<c_int> {
    if result >= 0 {
        return Ok(result);
    }
    let mut text = [0u8; 128];
    // SAFETY: the buffer is as long as it says and stays NUL-terminated.
    unsafe { gallery_media_error(result, text.as_mut_ptr().cast(), text.len()) };
    let text = CStr::from_bytes_until_nul(&text).unwrap_or_default();
    Err(io::Error::other(text.to_string_lossy().into_owned()))
}

/// What a frame's numbers mean, as the codes FFmpeg shares with H.273.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colors {
    pub matrix: i32,
    pub full_range: bool,
    pub transfer: i32,
    pub primaries: i32,
}

pub struct Plane<'a> {
    pub fd: BorrowedFd<'a>,
    pub offset: u32,
    pub stride: u32,
}

/// A decoded picture. The decoder gets its memory back when this drops.
pub struct Frame(RawFrame);

// SAFETY: an AVFrame's buffers are counted atomically and may be released on
// any thread; nothing else here changes it.
unsafe impl Send for Frame {}

impl Frame {
    pub fn pts(&self) -> Option<i64> {
        (self.0.pts != i64::MIN).then_some(self.0.pts)
    }

    pub fn duration(&self) -> i64 {
        self.0.duration
    }

    pub fn size(&self) -> (i32, i32) {
        (self.0.width, self.0.height)
    }

    pub fn format(&self) -> (u32, u64) {
        (self.0.fourcc, self.0.modifier)
    }

    /// The DMA-BUFs it is in: none for a picture in the CPU's memory.
    pub fn planes(&self) -> impl ExactSizeIterator<Item = Plane<'_>> {
        (0..self.0.planes as usize).map(|plane| Plane {
            // SAFETY: the frame keeps its descriptors open while it lives.
            fd: unsafe { BorrowedFd::borrow_raw(self.0.fd[plane] as RawFd) },
            offset: self.0.offset[plane],
            stride: self.0.stride[plane],
        })
    }

    pub fn colors(&self) -> Colors {
        Colors {
            matrix: self.0.matrix,
            full_range: self.0.full_range != 0,
            transfer: self.0.transfer,
            primaries: self.0.primaries,
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: the frame is ours alone.
        unsafe { gallery_frame_free(self.0.frame) };
    }
}

pub enum Next<T> {
    Got(T),
    /// `read` has to get more of the file first.
    Hungry,
    End,
}

pub struct Media {
    raw: NonNull<c_void>,
    // The file's reads look at it until they are closed.
    _stop: Arc<AtomicBool>,
}

// SAFETY: FFmpeg's contexts may move between threads; only one has it at a time.
unsafe impl Send for Media {}

impl Media {
    /// Opens `path` to play it, on hardware where there is some; the card at
    /// `render_node` is the one that shows the frames.
    pub fn open(
        path: &Path,
        render_node: Option<&Path>,
        stop: &Arc<AtomicBool>,
    ) -> io::Result<Self> {
        Self::open_with(path, render_node, true, true, stop)
    }

    /// Opens `path` for a still, on the CPU and without sound.
    pub fn open_for_still(path: &Path) -> io::Result<Self> {
        Self::open_with(path, None, false, false, &Arc::default())
    }

    fn open_with(
        path: &Path,
        render_node: Option<&Path>,
        hardware: bool,
        sound: bool,
        stop: &Arc<AtomicBool>,
    ) -> io::Result<Self> {
        // The prefix keeps a colon in the name from reading as a protocol.
        let mut name = b"file:".to_vec();
        name.extend_from_slice(path.as_os_str().as_bytes());
        let name = CString::new(name)?;
        let node = render_node
            .map(|node| CString::new(node.as_os_str().as_bytes()))
            .transpose()?;
        let mut raw = null_mut();
        // SAFETY: the strings outlive the call, and `stop` the media.
        check(unsafe {
            gallery_media_open(
                name.as_ptr(),
                node.as_ref().map_or(null(), |node| node.as_ptr()),
                hardware,
                sound,
                Arc::as_ptr(stop),
                &mut raw,
            )
        })?;
        Ok(Self {
            raw: NonNull::new(raw).expect("an opened file"),
            _stop: stop.clone(),
        })
    }

    pub fn info(&self) -> Info {
        let mut info = Info::default();
        // SAFETY: both pointers are valid for the call, here and below.
        unsafe { gallery_media_info(self.raw.as_ptr(), &mut info) };
        info
    }

    /// Reads a little more of the file; false at its end.
    pub fn read(&mut self) -> io::Result<bool> {
        Ok(check(unsafe { gallery_media_read(self.raw.as_ptr()) })? == 1)
    }

    /// The size of the pictures read and not decoded yet.
    pub fn video_waiting(&self) -> usize {
        unsafe { gallery_media_video_bytes(self.raw.as_ptr()) }
    }

    /// Leaves out pictures while decoding is behind.
    pub fn hurry(&mut self, hurry: bool) {
        unsafe { gallery_media_hurry(self.raw.as_ptr(), hurry) };
    }

    pub fn video(&mut self) -> io::Result<Next<Frame>> {
        // SAFETY: all zeros is a RawFrame, with no frame in it.
        let mut frame = unsafe { std::mem::zeroed::<RawFrame>() };
        let next = check(unsafe { gallery_media_video(self.raw.as_ptr(), &mut frame) })?;
        Ok(match next {
            1 => Next::Got(Frame(frame)),
            0 => Next::Hungry,
            _ => Next::End,
        })
    }

    /// Stereo samples at 48 kHz and the time of the first.
    pub fn audio(&mut self) -> io::Result<Next<(&[f32], Option<i64>)>> {
        let (mut samples, mut count, mut pts) = (null(), 0, 0);
        let next = check(unsafe {
            gallery_media_audio(self.raw.as_ptr(), &mut samples, &mut count, &mut pts)
        })?;
        Ok(match next {
            1 if count > 0 => {
                // SAFETY: `count` stereo samples, valid until the next call,
                // which the borrow of self holds back.
                let samples = unsafe { std::slice::from_raw_parts(samples, count as usize * 2) };
                Next::Got((samples, (pts != i64::MIN).then_some(pts)))
            }
            1 => Next::Got((&[], None)),
            0 => Next::Hungry,
            _ => Next::End,
        })
    }

    /// Draws `frame` at `size` as 32-bit BGR rows of `size.0 * 4` bytes. HDR
    /// becomes sRGB with `sdr`, and stays as it is without.
    pub fn convert(
        &mut self,
        frame: &Frame,
        pixels: &mut [u8],
        size: (i32, i32),
        sdr: bool,
    ) -> io::Result<()> {
        assert!(size.0 > 0 && size.1 > 0);
        assert!(pixels.len() >= size.0 as usize * size.1 as usize * 4);
        // SAFETY: the rows fit `pixels`, as just checked.
        check(unsafe {
            gallery_media_convert(
                self.raw.as_ptr(),
                &frame.0,
                pixels.as_mut_ptr(),
                size.0 * 4,
                size.0,
                size.1,
                sdr,
            )
        })?;
        Ok(())
    }

    pub fn seek(&mut self, time: i64) -> io::Result<()> {
        check(unsafe { gallery_media_seek(self.raw.as_ptr(), time) })?;
        Ok(())
    }

    /// Starts over with the next kind of decoder.
    pub fn next_decoder(&mut self) -> io::Result<()> {
        check(unsafe { gallery_media_next_decoder(self.raw.as_ptr()) })?;
        Ok(())
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        // SAFETY: opened once, closed once.
        unsafe { gallery_media_close(self.raw.as_ptr()) };
    }
}
