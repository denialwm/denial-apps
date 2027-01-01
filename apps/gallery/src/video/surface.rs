//! Where a video shows: a surface of its own under Gallery's window, which is
//! transparent over it. A decoded picture goes to the compositor in the
//! DMA-BUF the decoder wrote, or through shared memory from the CPU's
//! decoder; GPUI draws nothing for it.
//!
//! `Stage` is the surface's place in the window, which the window's thread
//! moves. `Screen` is the rest, on the player's thread, over the connection
//! GPUI already has.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{BindError, GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer::{self, WlBuffer},
    wl_compositor::WlCompositor,
    wl_output::Transform,
    wl_region::WlRegion,
    wl_registry::{self, WlRegistry},
    wl_shm::{self, WlShm},
    wl_shm_pool::WlShmPool,
    wl_subcompositor::WlSubcompositor,
    wl_subsurface::WlSubsurface,
    wl_surface::WlSurface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::wp::{
    color_management::v1::client::{
        wp_color_management_surface_v1::WpColorManagementSurfaceV1,
        wp_color_manager_v1::{self, Primaries, RenderIntent, TransferFunction, WpColorManagerV1},
        wp_image_description_creator_params_v1::WpImageDescriptionCreatorParamsV1,
        wp_image_description_v1::{self, WpImageDescriptionV1},
    },
    color_representation::v1::client::{
        wp_color_representation_manager_v1::{self, WpColorRepresentationManagerV1},
        wp_color_representation_surface_v1::{Coefficients, Range, WpColorRepresentationSurfaceV1},
    },
    idle_inhibit::zv1::client::{
        zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1,
        zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1,
    },
    linux_dmabuf::zv1::client::{
        zwp_linux_buffer_params_v1::{self, ZwpLinuxBufferParamsV1},
        zwp_linux_dmabuf_feedback_v1::{self, ZwpLinuxDmabufFeedbackV1},
        zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
    },
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};

use super::media::{Colors, Frame};

/// More buffers than any decoder goes around.
const KEPT_BUFFERS: usize = 48;

/// Edges in the window, in the surface's units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edges {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Edges {
    /// The whole units nearest to a rectangle `(x, y, width, height)`.
    pub fn around((x, y, width, height): (f32, f32, f32, f32)) -> Self {
        let (left, top) = (x.round() as i32, y.round() as i32);
        Self {
            left,
            top,
            right: ((x + width).round() as i32).max(left + 1),
            bottom: ((y + height).round() as i32).max(top + 1),
        }
    }

    pub fn within(self, (width, height): (i32, i32)) -> Option<Self> {
        let inside = Self {
            left: self.left.max(0),
            top: self.top.max(0),
            right: self.right.min(width),
            bottom: self.bottom.min(height),
        };
        (inside.left < inside.right && inside.top < inside.bottom).then_some(inside)
    }
}

/// The surface's place in the window.
pub struct Stage {
    connection: Connection,
    surface: WlSurface,
    subsurface: WlSubsurface,
    viewport: WpViewport,
    /// The size of what is attached, turned upright.
    picture: (i32, i32),
    /// Where the whole picture would be, and the part within the window.
    placed: Option<(Edges, Edges)>,
    /// Whether changes wait for the window's next frame.
    with_window: bool,
}

impl Stage {
    /// Puts the picture at `whole`, cut at the window's edges, together with
    /// the window's next frame: call it while that is drawn. While it moves,
    /// new pictures also wait for the window. True until one more call finds
    /// it at rest.
    pub fn place(&mut self, whole: Edges, window: (i32, i32)) -> bool {
        let Some(shown) = whole.within(window) else {
            return false;
        };
        if self.placed == Some((whole, shown)) {
            if self.with_window {
                self.with_window = false;
                self.subsurface.set_desync();
            }
            return false;
        }
        if !self.with_window {
            self.with_window = true;
            self.subsurface.set_sync();
        }
        self.placed = Some((whole, shown));
        self.subsurface.set_position(shown.left, shown.top);
        self.crop();
        self.surface.commit();
        true
    }

    fn crop(&self) {
        let Some((whole, shown)) = self.placed else {
            return;
        };
        if whole == shown {
            self.viewport.set_source(-1.0, -1.0, -1.0, -1.0);
        } else {
            let (width, height) = (f64::from(self.picture.0), f64::from(self.picture.1));
            let across = width / f64::from(whole.right - whole.left);
            let down = height / f64::from(whole.bottom - whole.top);
            let x = f64::from(shown.left - whole.left) * across;
            let y = f64::from(shown.top - whole.top) * down;
            // Rounded to the protocol's 1/256 it must not reach past the picture.
            let fixed = |value: f64| (value * 256.0).floor() / 256.0;
            let (x, y) = (fixed(x), fixed(y));
            let wide = fixed(f64::from(shown.right - shown.left) * across).max(1.0 / 256.0);
            let high = fixed(f64::from(shown.bottom - shown.top) * down).max(1.0 / 256.0);
            self.viewport
                .set_source(x, y, wide.min(width - x), high.min(height - y));
        }
        self.viewport
            .set_destination(shown.right - shown.left, shown.bottom - shown.top);
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        self.viewport.destroy();
        self.subsurface.destroy();
        self.surface.destroy();
        let _ = self.connection.flush();
    }
}

/// Memory shared with the compositor, for one picture off the CPU.
pub struct Slot {
    id: u64,
    memory: OwnedFd,
    map: NonNull<c_void>,
    length: usize,
    size: (i32, i32),
}

// SAFETY: the mapping belongs to the slot, not to a thread.
unsafe impl Send for Slot {}

impl Slot {
    pub fn new(size: (i32, i32)) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let length = size.0 as usize * size.1 as usize * 4;
        let memory = rustix::fs::memfd_create("gallery-video", rustix::fs::MemfdFlags::CLOEXEC)?;
        rustix::fs::ftruncate(&memory, length as u64)?;
        // SAFETY: a new mapping of a file as long as the mapping.
        let map = unsafe {
            mmap(
                std::ptr::null_mut(),
                length,
                ProtFlags::READ | ProtFlags::WRITE,
                MapFlags::SHARED,
                &memory,
                0,
            )
        }?;
        Ok(Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            memory,
            map: NonNull::new(map).expect("a mapping"),
            length,
            size,
        })
    }

    pub fn size(&self) -> (i32, i32) {
        self.size
    }

    pub fn pixels(&mut self) -> &mut [u8] {
        // SAFETY: the mapping is this long and lives as long as the slot.
        unsafe { std::slice::from_raw_parts_mut(self.map.as_ptr().cast(), self.length) }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        // SAFETY: mapped in `new`, with nothing borrowed from it now.
        let _ = unsafe { munmap(self.map.as_ptr(), self.length) };
    }
}

pub enum Picture {
    Decoded(Frame),
    Drawn(Slot, Colors),
}

impl Picture {
    fn size(&self) -> (i32, i32) {
        match self {
            Picture::Decoded(frame) => frame.size(),
            Picture::Drawn(slot, _) => slot.size,
        }
    }

    fn colors(&self) -> Colors {
        match self {
            Picture::Decoded(frame) => frame.colors(),
            Picture::Drawn(_, colors) => *colors,
        }
    }
}

/// What the compositor said.
#[derive(Default)]
struct Said {
    released: Vec<u64>,
    table: Vec<(u32, u64)>,
    formats: HashSet<(u32, u64)>,
    main_device: Option<u64>,
    transfers: HashSet<u32>,
    primaries: HashSet<u32>,
    matrices: HashSet<(u32, u32)>,
    description_ready: Option<bool>,
}

#[derive(PartialEq, Eq, Hash)]
struct BufferKey {
    /// A DMA-BUF's inode names it for as long as it exists.
    inode: u64,
    offset: u32,
    size: (i32, i32),
    format: (u32, u64),
}

pub struct Screen {
    connection: Connection,
    queue: EventQueue<Said>,
    handle: QueueHandle<Said>,
    said: Said,
    window: WlSurface,
    surface: WlSurface,
    stage: Arc<Mutex<Stage>>,
    shm: WlShm,
    dmabuf: Option<ZwpLinuxDmabufV1>,
    representations: Option<WpColorRepresentationManagerV1>,
    representation: Option<WpColorRepresentationSurfaceV1>,
    color_manager: Option<WpColorManagerV1>,
    color_surface: Option<WpColorManagementSurfaceV1>,
    colors: Option<Colors>,
    idle: Option<ZwpIdleInhibitManagerV1>,
    awake: Option<ZwpIdleInhibitorV1>,
    decoded: HashMap<BufferKey, (u64, WlBuffer)>,
    drawn: HashMap<u64, (u64, WlBuffer)>,
    next_buffer: u64,
    /// What the compositor may still read.
    held: Vec<(u64, Picture)>,
}

impl Screen {
    /// A surface under the window's. It shows once it has a picture, a place,
    /// and the window drew a frame.
    ///
    /// # Safety
    ///
    /// `display` and `window` are GPUI's live wl_display and wl_surface, and
    /// outlive the screen and its stage.
    pub unsafe fn new(display: *mut c_void, window: *mut c_void) -> io::Result<Self> {
        let connection =
            Connection::from_backend(unsafe { Backend::from_foreign_display(display.cast()) });
        let window = unsafe { ObjectId::from_ptr(WlSurface::interface(), window.cast()) }
            .map_err(io::Error::other)?;
        let window = WlSurface::from_id(&connection, window).map_err(io::Error::other)?;
        let (globals, mut queue) =
            registry_queue_init::<Said>(&connection).map_err(io::Error::other)?;
        let handle = queue.handle();
        let compositor: WlCompositor = need(&globals, &handle, 4)?;
        let subcompositor: WlSubcompositor = need(&globals, &handle, 1)?;
        let viewporter: WpViewporter = need(&globals, &handle, 1)?;
        let shm: WlShm = need(&globals, &handle, 1)?;
        // The feedback is version 4's.
        let dmabuf: Option<ZwpLinuxDmabufV1> = globals.bind(&handle, 4..=4, ()).ok();
        let representations = globals.bind(&handle, 1..=1, ()).ok();
        let color_manager = globals.bind(&handle, 1..=1, ()).ok();
        let idle = globals.bind(&handle, 1..=1, ()).ok();

        let mut said = Said::default();
        let feedback = dmabuf
            .as_ref()
            .map(|dmabuf| dmabuf.get_default_feedback(&handle, ()));
        queue.roundtrip(&mut said).map_err(io::Error::other)?;
        if let Some(feedback) = feedback {
            feedback.destroy();
        }

        let surface = compositor.create_surface(&handle, ());
        let region = compositor.create_region(&handle, ());
        surface.set_input_region(Some(&region));
        region.destroy();
        let subsurface = subcompositor.get_subsurface(&surface, &window, &handle, ());
        subsurface.place_below(&window);
        let viewport = viewporter.get_viewport(&surface, &handle, ());
        let stage = Arc::new(Mutex::new(Stage {
            connection: connection.clone(),
            surface: surface.clone(),
            subsurface,
            viewport,
            picture: (1, 1),
            placed: None,
            with_window: true,
        }));
        Ok(Self {
            connection,
            queue,
            handle,
            said,
            window,
            surface,
            stage,
            shm,
            dmabuf,
            representations,
            representation: None,
            color_manager,
            color_surface: None,
            colors: None,
            idle,
            awake: None,
            decoded: HashMap::new(),
            drawn: HashMap::new(),
            next_buffer: 0,
            held: Vec::new(),
        })
    }

    pub fn stage(&self) -> Arc<Mutex<Stage>> {
        self.stage.clone()
    }

    /// The render node of the graphics card the compositor draws with.
    pub fn render_node(&self) -> Option<PathBuf> {
        let device = self.said.main_device?;
        let (major, minor) = (libc::major(device), libc::minor(device));
        std::fs::read_dir(format!("/sys/dev/char/{major}:{minor}/device/drm"))
            .ok()?
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .find(|name| name.starts_with("renderD"))
            .map(|name| PathBuf::from("/dev/dri").join(name))
    }

    /// The pixel formats and modifiers the compositor takes in a DMA-BUF.
    pub fn formats(&self) -> HashSet<(u32, u64)> {
        self.said.formats.clone()
    }

    /// Shows `picture`, `rotation` degrees clockwise from how it is stored.
    pub fn show(&mut self, picture: Picture, rotation: i32) -> io::Result<()> {
        let (id, buffer) = match &picture {
            Picture::Decoded(frame) => self.decoded_buffer(frame)?,
            Picture::Drawn(slot, _) => self.drawn_buffer(slot),
        };
        self.describe(&picture);
        let (width, height) = picture.size();
        let turned = rotation % 180 != 0;
        let upright = if turned {
            (height, width)
        } else {
            (width, height)
        };
        {
            let mut stage = self.stage.lock().unwrap();
            self.surface.set_buffer_transform(match rotation {
                90 => Transform::_90,
                180 => Transform::_180,
                270 => Transform::_270,
                _ => Transform::Normal,
            });
            self.surface.attach(Some(&buffer), 0, 0);
            self.surface.damage_buffer(0, 0, width, height);
            if stage.picture != upright {
                stage.picture = upright;
                stage.crop();
            }
            self.surface.commit();
        }
        self.held.push((id, picture));
        self.connection.flush().map_err(io::Error::other)
    }

    /// Keeps the display on.
    pub fn keep_awake(&mut self, awake: bool) {
        if awake == self.awake.is_some() {
            return;
        }
        match self.awake.take() {
            Some(inhibitor) => inhibitor.destroy(),
            None => {
                self.awake = self
                    .idle
                    .as_ref()
                    .map(|idle| idle.create_inhibitor(&self.window, &self.handle, ()));
            }
        }
        let _ = self.connection.flush();
    }

    /// Waits for the compositor, for `wake`, or for `timeout`, and returns
    /// the pictures the compositor is done with.
    pub fn wait(
        &mut self,
        wake: BorrowedFd,
        timeout: Option<Duration>,
    ) -> io::Result<Vec<Picture>> {
        self.queue
            .dispatch_pending(&mut self.said)
            .map_err(io::Error::other)?;
        self.connection.flush().map_err(io::Error::other)?;
        if self.said.released.is_empty()
            && let Some(guard) = self.queue.prepare_read()
        {
            let timeout = timeout.map(|time| Timespec {
                tv_sec: time.as_secs() as _,
                tv_nsec: time.subsec_nanos() as _,
            });
            let socket = guard.connection_fd();
            let mut fds = [
                PollFd::new(&socket, PollFlags::IN),
                PollFd::new(&wake, PollFlags::IN),
            ];
            match poll(&mut fds, timeout.as_ref()) {
                Ok(_) | Err(rustix::io::Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
            if fds[1].revents().contains(PollFlags::IN) {
                let _ = rustix::io::read(wake, &mut [0u8; 8]);
            }
            if fds[0].revents().is_empty() {
                drop(guard);
            } else if let Err(error) = guard.read() {
                // GPUI's thread may have read it first.
                if !matches!(&error, wayland_client::backend::WaylandError::Io(error)
                    if error.kind() == io::ErrorKind::WouldBlock)
                {
                    return Err(io::Error::other(error));
                }
            }
            self.queue
                .dispatch_pending(&mut self.said)
                .map_err(io::Error::other)?;
        }
        let mut done = Vec::new();
        for id in self.said.released.drain(..) {
            if let Some(at) = self.held.iter().position(|(held, _)| *held == id) {
                done.push(self.held.remove(at).1);
            }
        }
        Ok(done)
    }

    fn decoded_buffer(&mut self, frame: &Frame) -> io::Result<(u64, WlBuffer)> {
        let Some(dmabuf) = &self.dmabuf else {
            return Err(io::Error::other("the compositor takes no DMA-BUFs"));
        };
        let first = frame.planes().next().expect("a frame in a DMA-BUF");
        let key = BufferKey {
            inode: rustix::fs::fstat(first.fd)?.st_ino,
            offset: first.offset,
            size: frame.size(),
            format: frame.format(),
        };
        if let Some((id, buffer)) = self.decoded.get(&key) {
            return Ok((*id, buffer.clone()));
        }
        if self.decoded.len() >= KEPT_BUFFERS {
            let held = &self.held;
            self.decoded.retain(|_, (id, buffer)| {
                let keep = held.iter().any(|(held, _)| held == id);
                if !keep {
                    buffer.destroy();
                }
                keep
            });
        }
        let id = self.next_buffer;
        self.next_buffer += 1;
        let params = dmabuf.create_params(&self.handle, ());
        let (fourcc, modifier) = frame.format();
        for (index, plane) in frame.planes().enumerate() {
            params.add(
                plane.fd,
                index as u32,
                plane.offset,
                plane.stride,
                (modifier >> 32) as u32,
                modifier as u32,
            );
        }
        let (width, height) = frame.size();
        let buffer = params.create_immed(
            width,
            height,
            fourcc,
            zwp_linux_buffer_params_v1::Flags::empty(),
            &self.handle,
            id,
        );
        params.destroy();
        self.decoded.insert(key, (id, buffer.clone()));
        Ok((id, buffer))
    }

    fn drawn_buffer(&mut self, slot: &Slot) -> (u64, WlBuffer) {
        let (id, buffer) = self.drawn.entry(slot.id).or_insert_with(|| {
            let id = self.next_buffer;
            self.next_buffer += 1;
            let pool =
                self.shm
                    .create_pool(slot.memory.as_fd(), slot.length as i32, &self.handle, ());
            let (width, height) = slot.size;
            let buffer = pool.create_buffer(
                0,
                width,
                height,
                width * 4,
                wl_shm::Format::Xrgb8888,
                &self.handle,
                id,
            );
            pool.destroy();
            (id, buffer)
        });
        (*id, buffer.clone())
    }

    /// Says what the numbers in `picture` mean, where the compositor can be
    /// told: the matrix and range of a decoder's, and HDR of either kind.
    fn describe(&mut self, picture: &Picture) {
        let colors = picture.colors();
        if self.colors == Some(colors) {
            return;
        }
        self.colors = Some(colors);
        if matches!(picture, Picture::Decoded(_)) {
            let coefficients = match colors.matrix {
                1 => Some(Coefficients::Bt709),
                5 | 6 => Some(Coefficients::Bt601),
                9 | 10 => Some(Coefficients::Bt2020),
                // The compositor knows the size's usual one.
                _ => None,
            };
            let range = if colors.full_range {
                Range::Full
            } else {
                Range::Limited
            };
            if let (Some(coefficients), Some(manager)) = (coefficients, &self.representations)
                && self
                    .said
                    .matrices
                    .contains(&(coefficients.into(), range.into()))
            {
                self.representation
                    .get_or_insert_with(|| manager.get_surface(&self.surface, &self.handle, ()))
                    .set_coefficients_and_range(coefficients, range);
            }
        }
        let transfer = match colors.transfer {
            16 => TransferFunction::St2084Pq,
            18 => TransferFunction::Hlg,
            _ => return self.undescribe(),
        };
        let primaries = Primaries::Bt2020;
        let Some(manager) = self.color_manager.clone().filter(|_| {
            self.said.transfers.contains(&transfer.into())
                && self.said.primaries.contains(&primaries.into())
        }) else {
            return;
        };
        let params = manager.create_parametric_creator(&self.handle, ());
        params.set_tf_named(transfer);
        params.set_primaries_named(primaries);
        self.said.description_ready = None;
        let description = params.create(&self.handle, ());
        while self.said.description_ready.is_none() {
            if self.queue.blocking_dispatch(&mut self.said).is_err() {
                return;
            }
        }
        if self.said.description_ready == Some(true) {
            self.color_surface
                .get_or_insert_with(|| manager.get_surface(&self.surface, &self.handle, ()))
                .set_image_description(&description, RenderIntent::Perceptual);
        }
        description.destroy();
    }

    fn undescribe(&mut self) {
        if let Some(surface) = self.color_surface.take() {
            surface.destroy();
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.keep_awake(false);
        self.undescribe();
        if let Some(representation) = self.representation.take() {
            representation.destroy();
        }
        for (_, buffer) in self.decoded.values().chain(self.drawn.values()) {
            buffer.destroy();
        }
        let _ = self.connection.flush();
    }
}

fn need<I>(globals: &GlobalList, handle: &QueueHandle<Said>, version: u32) -> io::Result<I>
where
    I: Proxy + 'static,
    Said: Dispatch<I, ()>,
{
    globals
        .bind(handle, version..=version, ())
        .map_err(|error: BindError| io::Error::other(format!("{}: {error}", I::interface().name)))
}

impl Dispatch<WlRegistry, GlobalListContents> for Said {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlBuffer, u64> for Said {
    fn event(
        said: &mut Self,
        _: &WlBuffer,
        event: wl_buffer::Event,
        id: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            said.released.push(*id);
        }
    }
}

impl Dispatch<ZwpLinuxDmabufFeedbackV1, ()> for Said {
    fn event(
        said: &mut Self,
        _: &ZwpLinuxDmabufFeedbackV1,
        event: zwp_linux_dmabuf_feedback_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_linux_dmabuf_feedback_v1::Event;
        match event {
            Event::FormatTable { fd, size } => match read_table(fd, size as usize) {
                Ok(table) => said.table = table,
                Err(error) => eprintln!("gallery: the compositor's formats: {error}"),
            },
            Event::MainDevice { device } => {
                said.main_device = device.first_chunk().map(|bytes| u64::from_ne_bytes(*bytes));
            }
            Event::TrancheFormats { indices } => {
                let indices = indices.chunks_exact(2);
                said.formats.extend(indices.filter_map(|index| {
                    let index = u16::from_ne_bytes([index[0], index[1]]);
                    said.table.get(usize::from(index)).copied()
                }));
            }
            _ => {}
        }
    }
}

/// Sixteen bytes an entry: the format, four of padding, the modifier.
fn read_table(fd: OwnedFd, size: usize) -> io::Result<Vec<(u32, u64)>> {
    let mut bytes = vec![0u8; size];
    std::os::unix::fs::FileExt::read_exact_at(&std::fs::File::from(fd), &mut bytes, 0)?;
    Ok(bytes
        .chunks_exact(16)
        .map(|entry| {
            (
                u32::from_ne_bytes(entry[..4].try_into().unwrap()),
                u64::from_ne_bytes(entry[8..].try_into().unwrap()),
            )
        })
        .collect())
}

impl Dispatch<WpColorManagerV1, ()> for Said {
    fn event(
        said: &mut Self,
        _: &WpColorManagerV1,
        event: wp_color_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wp_color_manager_v1::Event;
        match event {
            Event::SupportedTfNamed { tf } => drop(said.transfers.insert(tf.into())),
            Event::SupportedPrimariesNamed { primaries } => {
                said.primaries.insert(primaries.into());
            }
            _ => {}
        }
    }
}

impl Dispatch<WpImageDescriptionV1, ()> for Said {
    fn event(
        said: &mut Self,
        _: &WpImageDescriptionV1,
        event: wp_image_description_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        said.description_ready = Some(!matches!(
            event,
            wp_image_description_v1::Event::Failed { .. }
        ));
    }
}

impl Dispatch<WpColorRepresentationManagerV1, ()> for Said {
    fn event(
        said: &mut Self,
        _: &WpColorRepresentationManagerV1,
        event: wp_color_representation_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wp_color_representation_manager_v1::Event;
        if let Event::SupportedCoefficientsAndRanges {
            coefficients,
            range,
        } = event
        {
            said.matrices.insert((coefficients.into(), range.into()));
        }
    }
}

delegate_noop!(Said: ignore WlSurface);
delegate_noop!(Said: ignore WlShm);
delegate_noop!(Said: ignore ZwpLinuxDmabufV1);
delegate_noop!(Said: ignore ZwpLinuxBufferParamsV1);
delegate_noop!(Said: ignore WpColorManagementSurfaceV1);
delegate_noop!(Said: ignore WpColorRepresentationSurfaceV1);
delegate_noop!(Said: WlCompositor);
delegate_noop!(Said: WlRegion);
delegate_noop!(Said: WlShmPool);
delegate_noop!(Said: WlSubcompositor);
delegate_noop!(Said: WlSubsurface);
delegate_noop!(Said: WpViewporter);
delegate_noop!(Said: WpViewport);
delegate_noop!(Said: WpImageDescriptionCreatorParamsV1);
delegate_noop!(Said: ZwpIdleInhibitManagerV1);
delegate_noop!(Said: ZwpIdleInhibitorV1);
