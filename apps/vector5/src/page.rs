//! Firefox's window, shown as a part of ours.
//!
//! Firefox is an ordinary Wayland client, and this is the display it connects
//! to. What it asks for goes on to Denial over the connection GPUI already
//! has, object for object: its buffers, frame callbacks, touches, keys and
//! text input pass through untouched and nothing is copied or drawn here.
//! Only xdg_shell is answered here for Firefox's main window, which becomes a
//! subsurface of ours at the size and place the browser gives it. Secondary
//! toplevels on computers (Picture-in-Picture players) are passed straight
//! through to Denial as floating xdg_toplevel windows of their own.
//!
//! The page hangs from a surface of our own, the holder. Taking the holder's
//! one transparent pixel away hides the page and everything under it at once.
//! It lies over our window, or under it while something of ours has to come up
//! over the page.
//!
//! One Firefox draws the pages of all our windows (`Screen`), each in a window
//! of its own with the name of the `Page` it belongs to for a title.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use wayland_backend::client::{self, Backend as Host};
use wayland_backend::protocol::{AllowNull, Argument, ArgumentType, Interface, Message};
use wayland_backend::server::{self, Backend as Server, ClientId, GlobalId, Handle};
use wayland_backend::smallvec::SmallVec;
use wayland_client::Proxy as _;
use wayland_client::protocol::{
    wl_callback::WlCallback, wl_compositor::WlCompositor,
    wl_data_device_manager::WlDataDeviceManager, wl_output::WlOutput, wl_registry::WlRegistry,
    wl_seat::WlSeat, wl_shm::WlShm, wl_subcompositor::WlSubcompositor, wl_surface::WlSurface,
};
use wayland_protocols::wp::{
    cursor_shape::v1::client::wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
    fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    idle_inhibit::zv1::client::zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1,
    linux_dmabuf::zv1::client::zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
    linux_drm_syncobj::v1::client::wp_linux_drm_syncobj_manager_v1::WpLinuxDrmSyncobjManagerV1,
    pointer_gestures::zv1::client::zwp_pointer_gestures_v1::ZwpPointerGesturesV1,
    presentation_time::client::wp_presentation::WpPresentation,
    primary_selection::zv1::client::zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1,
    single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1,
    text_input::zv3::client::zwp_text_input_manager_v3::ZwpTextInputManagerV3,
    viewporter::client::wp_viewporter::WpViewporter,
};
use wayland_protocols::xdg::{
    shell::client::xdg_wm_base::XdgWmBase,
    xdg_output::zv1::client::zxdg_output_manager_v1::ZxdgOutputManagerV1,
};

/// What of Denial's display Firefox sees. The rest it does without.
fn passed_on(name: &str) -> Option<&'static Interface> {
    [
        WlCompositor::interface(),
        WlSubcompositor::interface(),
        WlShm::interface(),
        WlSeat::interface(),
        WlOutput::interface(),
        WlDataDeviceManager::interface(),
        // Denial offers to copy what is selected.
        ZwpPrimarySelectionDeviceManagerV1::interface(),
        ZwpLinuxDmabufV1::interface(),
        WpLinuxDrmSyncobjManagerV1::interface(),
        WpSinglePixelBufferManagerV1::interface(),
        WpViewporter::interface(),
        WpFractionalScaleManagerV1::interface(),
        WpPresentation::interface(),
        WpCursorShapeManagerV1::interface(),
        ZwpPointerGesturesV1::interface(),
        ZwpTextInputManagerV3::interface(),
        ZwpIdleInhibitManagerV1::interface(),
        ZxdgOutputManagerV1::interface(),
    ]
    .into_iter()
    .find(|interface| interface.name == name)
}

/// How often a hidden page may draw: Denial sends frame callbacks only for
/// what it shows, and Firefox draws no first frame without one.
const HIDDEN_FRAME: Duration = Duration::from_millis(16);

/// What the names of all pages start with.
pub const NAME: &str = "vector5-";

const MAXIMIZED: u32 = 1;
const FULLSCREEN: u32 = 2;
const ACTIVATED: u32 = 4;

/// Dedicated Wayland app_id for Picture-in-Picture windows so their geometry
/// and compositor policy stay separate from the main browser window.
const PIP_APP_ID: &str = "org.denialwm.Vector5.pip";

/// A rectangle in our window, in surface units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

enum Command {
    /// A page in another window of ours.
    Add(NewPlace),
    /// These are for the page with that number.
    Place(u64, Rect),
    Show(u64, bool),
    /// Keys and text are for our window, not for Firefox.
    KeepKeys(u64, bool),
    Remove(u64),
    Quit,
}

struct NewPlace {
    id: u64,
    name: String,
    window: client::ObjectId,
    rect: Rect,
    stacking: Arc<OnceLock<Stacking>>,
}

/// The way to the display's thread.
struct Link {
    commands: Sender<Command>,
    wake: UnixStream,
}

impl Link {
    fn send(&self, command: Command) {
        // Both fail only once the thread is gone, and has said why.
        let _ = self.commands.send(command);
        let _ = (&self.wake).write(&[0]);
    }
}

/// The holder's place among our window's surfaces, once it has one.
struct Stacking {
    host: Host,
    holder: client::ObjectId,
    subsurface: client::ObjectId,
    window: client::ObjectId,
}

/// The display Firefox connects to. It has to stay until Firefox is gone.
pub struct Screen {
    link: Rc<Link>,
    thread: Option<JoinHandle<()>>,
    pressed: Arc<Mutex<Pointed>>,
    pages: Cell<u64>,
}

/// The page's place in one of our windows. Dropping it takes the page out of
/// it.
pub struct Page {
    id: u64,
    link: Rc<Link>,
    placed: Rect,
    shown: bool,
    stacking: Arc<OnceLock<Stacking>>,
    covered: bool,
    shifted: i32,
    keys_kept: bool,
    pressed: Arc<Mutex<Pointed>>,
}

/// Where the pointer or a finger was last, on a page, or none where that was
/// not on one.
type Pointed = Option<(f64, f64)>;

impl Screen {
    /// Listens at `path` for Firefox.
    ///
    /// # Safety
    ///
    /// `display` is GPUI's live wl_display, and outlives the Screen.
    pub unsafe fn new(
        display: *mut c_void,
        path: &std::path::Path,
        allow_floating: bool,
    ) -> io::Result<Self> {
        let listener = UnixListener::bind(path)?;
        listener.set_nonblocking(true)?;
        let (wake, woken) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        woken.set_nonblocking(true)?;
        let (commands, received) = channel();
        let host = unsafe { Host::from_foreign_display(display.cast()) };
        let pressed = Arc::new(Mutex::new(None));
        let thread = std::thread::Builder::new()
            .name("wayland-proxy".into())
            .spawn({
                let pressed = pressed.clone();
                move || {
                    if let Err(error) =
                        run(host, listener, woken, received, pressed, allow_floating)
                    {
                        eprintln!("vector5: the page's display: {error}");
                    }
                }
            })?;
        Ok(Self {
            link: Rc::new(Link { commands, wake }),
            thread: Some(thread),
            pressed,
            pages: Cell::new(0),
        })
    }

    /// Makes room in `surface` for Firefox's window with the title `name`.
    ///
    /// # Safety
    ///
    /// `surface` is a live wl_surface of GPUI's.
    pub unsafe fn page(&self, surface: *mut c_void, name: &str, rect: Rect) -> io::Result<Page> {
        let window = unsafe { client::ObjectId::from_ptr(WlSurface::interface(), surface.cast()) }
            .map_err(io::Error::other)?;
        let id = self.pages.get() + 1;
        self.pages.set(id);
        let stacking = Arc::new(OnceLock::new());
        self.link.send(Command::Add(NewPlace {
            id,
            name: name.to_owned(),
            window,
            rect,
            stacking: stacking.clone(),
        }));
        Ok(Page {
            id,
            link: self.link.clone(),
            placed: rect,
            shown: false,
            stacking,
            covered: false,
            shifted: 0,
            keys_kept: false,
            pressed: self.pressed.clone(),
        })
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.link.send(Command::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Page {
    pub fn place(&mut self, rect: Rect) {
        if self.placed != rect {
            self.placed = rect;
            self.link.send(Command::Place(self.id, rect));
        }
    }

    pub fn show(&mut self, shown: bool) {
        if self.shown != shown {
            self.shown = shown;
            self.link.send(Command::Show(self.id, shown));
        }
    }

    /// Where the pointer or a finger was last, in the window's surface, if it
    /// was on the page.
    pub fn pointed(&self) -> Option<(f32, f32)> {
        let (x, y) = (*self.pressed.lock().unwrap())?;
        let Rect {
            x: left, y: top, ..
        } = self.placed;
        let top = top + self.shifted;
        Some((left as f32 + x as f32, top as f32 + y as f32))
    }

    /// The point of the page at a point of the window's surface, where the
    /// pointer is now.
    pub fn point_at(&self, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = (
            x - self.placed.x as f32,
            y - (self.placed.y + self.shifted) as f32,
        );
        *self.pressed.lock().unwrap() = Some((x.into(), y.into()));
        (x, y)
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    /// Puts the page under our window, whose transparent parts show it then,
    /// or back over it. The change is the window's next frame's: call it while
    /// that is drawn. Whether Firefox has the keyboard then is `type_here`'s.
    pub fn cover(&mut self, covered: bool) {
        if self.covered == covered {
            return;
        }
        let Some(stacking) = self.stacking.get() else {
            return;
        };
        self.covered = covered;
        let opcode = if covered { 3 } else { 2 }; // place_below, place_above
        let window = Argument::Object(stacking.window.clone());
        let request = message(stacking.subsurface.clone(), opcode, [window]);
        if let Err(error) = stacking.host.send_request(request, None, None) {
            eprintln!("vector5: moving the page: {error}");
        }
    }

    /// Moves the page by `y` from where `place` puts it. As with `cover`, the
    /// change is the window's next frame's, so what is drawn there moves with
    /// it.
    pub fn shift(&mut self, y: i32) {
        if self.shifted == y {
            return;
        }
        let Some(stacking) = self.stacking.get() else {
            return;
        };
        self.shifted = y;
        let place = [Argument::Int(0), Argument::Int(y)];
        // Denial's Smithay has a subsurface's place change with its own commit,
        // not with its parent's.
        let requests = [
            message(stacking.subsurface.clone(), 1, place), // set_position
            message(stacking.holder.clone(), 6, []),        // commit
        ];
        for request in requests {
            if let Err(error) = stacking.host.send_request(request, None, None) {
                eprintln!("vector5: moving the page: {error}");
            }
        }
    }

    /// Whether what is typed is ours, not Firefox's.
    pub fn type_here(&mut self, ours: bool) {
        if self.keys_kept != ours {
            self.keys_kept = ours;
            self.link.send(Command::KeepKeys(self.id, ours));
        }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.link.send(Command::Remove(self.id));
    }
}

type HostMessage = Message<client::ObjectId, OwnedFd>;
type ServerMessage = Message<server::ObjectId, OwnedFd>;

/// Denial's events, in the order they came.
#[derive(Default)]
struct Inbox(Mutex<VecDeque<HostMessage>>);

impl Inbox {
    fn next(&self) -> Option<HostMessage> {
        self.0.lock().unwrap().pop_front()
    }
}

impl client::ObjectData for Inbox {
    fn event(
        self: Arc<Self>,
        _: &Host,
        message: HostMessage,
    ) -> Option<Arc<dyn client::ObjectData>> {
        let creates = message
            .args
            .iter()
            .any(|arg| matches!(arg, Argument::NewId(id) if !id.is_null()));
        self.0.lock().unwrap().push_back(message);
        creates.then_some(self as _)
    }

    fn destroyed(&self, _: client::ObjectId) {}
}

/// What one of Firefox's objects is.
enum Role {
    /// One of Denial's, passed on.
    Passed,
    /// Answered here.
    WmBase,
    XdgSurface(server::ObjectId),
    /// Embedded browser toplevel or promoted floating PiP toplevel.
    Toplevel,
    Popup,
    Positioner,
    /// A frame callback of a hidden page.
    HiddenFrame,
}

/// Shared object data for passed-through Wayland objects, avoiding an `Arc`
/// allocation on every frame callback, buffer and sync point.
fn passed_role() -> Arc<dyn server::ObjectData<Display>> {
    static PASSED: OnceLock<Arc<dyn server::ObjectData<Display>>> = OnceLock::new();
    Arc::clone(PASSED.get_or_init(|| Arc::new(Role::Passed) as _))
}

impl server::ObjectData<Display> for Role {
    fn request(
        self: Arc<Self>,
        handle: &Handle,
        display: &mut Display,
        _: ClientId,
        message: ServerMessage,
    ) -> Option<Arc<dyn server::ObjectData<Display>>> {
        let role = match *self {
            Role::Passed => display.pass_on(handle, message),
            Role::WmBase => display.wm_base_request(message),
            Role::XdgSurface(ref surface) => display.xdg_surface(handle, surface, message),
            Role::Toplevel => {
                if display.floating_roles.contains_key(&message.sender_id) {
                    display.floating_toplevel(handle, message)
                } else {
                    match (message.opcode, &message.args[..]) {
                        // set_title
                        (2, [Argument::Str(Some(title))]) => {
                            display.titled(handle, &message.sender_id, &title.to_string_lossy());
                        }
                        // set_max_size
                        (7, [Argument::Int(w), Argument::Int(h)]) => {
                            if let Some(window) = display
                                .toplevels
                                .iter_mut()
                                .find(|window| window.id == message.sender_id)
                            {
                                window.max_size = Some((*w, *h));
                            }
                        }
                        // set_min_size
                        (8, [Argument::Int(w), Argument::Int(h)]) => {
                            if let Some(window) = display
                                .toplevels
                                .iter_mut()
                                .find(|window| window.id == message.sender_id)
                            {
                                window.min_size = Some((*w, *h));
                            }
                        }
                        // set_fullscreen, unset_fullscreen
                        (11 | 12, _) => {
                            display.fill_screen(handle, &message.sender_id, message.opcode == 11);
                        }
                        _ => {}
                    }
                    None
                }
            }
            _ => None,
        };
        role.map(|role| match role {
            Role::Passed => passed_role(),
            other => Arc::new(other) as _,
        })
    }

    fn destroyed(
        self: Arc<Self>,
        _: &Handle,
        display: &mut Display,
        _: ClientId,
        id: server::ObjectId,
    ) {
        display.gone(&id);
    }
}

/// A global of Denial's, or None for our own xdg_wm_base.
struct Global(Option<u32>);

impl server::GlobalHandler<Display> for Global {
    fn bind(
        self: Arc<Self>,
        handle: &Handle,
        display: &mut Display,
        _: ClientId,
        _: GlobalId,
        id: server::ObjectId,
    ) -> Arc<dyn server::ObjectData<Display>> {
        let Some(name) = self.0 else {
            return Arc::new(Role::WmBase);
        };
        let version = handle
            .object_info(id.clone())
            .map_or(1, |info| info.version);
        let bound = display.bind(name, id.interface(), version);
        let speaks = !id.interface().events.is_empty();
        display.pair(id, bound);
        if speaks {
            display.answered(handle);
        }
        passed_role()
    }
}

struct Firefox;

impl server::ClientData for Firefox {}

/// A keyboard or text input of Firefox's while our window has the keyboard.
struct Focus {
    id: server::ObjectId,
    /// Whose window that is.
    place: u64,
    /// Its enter event, for when the page shows.
    enter: Message<server::ObjectId, RawFd>,
}

/// A page's place in one of our windows.
struct Place {
    id: u64,
    /// The title of Firefox's window that goes there.
    name: String,
    window: client::ObjectId,
    holder: client::ObjectId,
    /// The holder's, in our window.
    subsurface: client::ObjectId,
    rect: Rect,
    shown: bool,
    keys_kept: bool,
}

impl Place {
    /// Whether keys and text input are Firefox's while our window has them.
    fn typed_in(&self) -> bool {
        self.shown && !self.keys_kept
    }
}

/// A window of Firefox's.
struct Toplevel {
    id: server::ObjectId,
    xdg_surface: server::ObjectId,
    surface: server::ObjectId,
    /// The number of the place it is in, and what it is there. In none it waits
    /// for its first configure event.
    placed: Option<(u64, client::ObjectId)>,
    /// A page has the whole screen: the browser makes room for it.
    fullscreen: bool,
    /// Pending size constraints and geometry buffered until `set_title` decides
    /// whether this window is embedded or promoted to a floating PiP toplevel.
    min_size: Option<(i32, i32)>,
    max_size: Option<(i32, i32)>,
    geometry: Option<(i32, i32, i32, i32)>,
}

struct Display {
    host: Host,
    inbox: Arc<Inbox>,
    registry: client::ObjectId,
    /// Denial's globals Firefox sees, by their name there.
    globals: HashMap<u32, GlobalId>,
    to_host: HashMap<server::ObjectId, client::ObjectId>,
    to_firefox: HashMap<client::ObjectId, server::ObjectId>,
    compositor: client::ObjectId,
    subcompositor: client::ObjectId,
    wm_base: client::ObjectId,
    allow_floating: bool,
    pixel: client::ObjectId,
    places: Vec<Place>,
    toplevels: Vec<Toplevel>,
    /// Floating (PiP) root surfaces and popups passed straight to Denial.
    floating_surfaces: HashSet<server::ObjectId>,
    /// Floating xdg_toplevel / xdg_popup ids mapped to their wl_surface.
    floating_roles: HashMap<server::ObjectId, server::ObjectId>,
    /// What each of Firefox's subsurfaces is on (child -> parent wl_surface).
    parents: HashMap<server::ObjectId, server::ObjectId>,
    /// wl_subsurface id -> child wl_surface id for cleanup on destruction.
    subsurface_child: HashMap<server::ObjectId, server::ObjectId>,
    /// Keyboard / text-input objects currently focused on a floating surface.
    floating_focus: HashMap<server::ObjectId, server::ObjectId>,
    focus: Vec<Focus>,
    touches: HashSet<(server::ObjectId, i32)>,
    pointer: bool,
    pointer_floating: bool,
    pressed: Arc<Mutex<Pointed>>,
    /// The frame callbacks Denial has yet to answer, and what each is of.
    frames: HashMap<server::ObjectId, server::ObjectId>,
    /// Those of hidden pages, which are answered here.
    hidden_frames: Vec<server::ObjectId>,
    serial: u32,
}

/// A request or event with nothing to pass a file in.
fn message<Id>(
    sender_id: Id,
    opcode: u16,
    args: impl IntoIterator<Item = Argument<Id, RawFd>>,
) -> Message<Id, RawFd> {
    Message {
        sender_id,
        opcode,
        args: args.into_iter().collect(),
    }
}

fn new_id(message: &ServerMessage) -> Option<server::ObjectId> {
    message.args.iter().find_map(|arg| match arg {
        Argument::NewId(id) => Some(id.clone()),
        _ => None,
    })
}

fn is_default_firefox_title(title: &str) -> bool {
    title.is_empty()
        || title.eq_ignore_ascii_case("firefox")
        || title.eq_ignore_ascii_case("firefox-bin")
        || title.eq_ignore_ascii_case("firefox-esr")
        || title.eq_ignore_ascii_case("mozilla firefox")
        || title.eq_ignore_ascii_case("nightly")
}

fn has_floating_ancestor<T: Eq + std::hash::Hash>(
    surface: &T,
    floating: &HashSet<T>,
    parents: &HashMap<T, T>,
) -> bool {
    let mut current = surface;
    for _ in 0..16 {
        if floating.contains(current) {
            return true;
        }
        let Some(parent) = parents.get(current) else {
            return false;
        };
        current = parent;
    }
    false
}

/// `message`'s arguments with its objects as `object` maps them, or None
/// where it has no object for one.
fn map_args<From, To>(
    args: &SmallVec<[Argument<From, OwnedFd>; 4]>,
    mut object: impl FnMut(&From, bool) -> Option<To>,
) -> Option<SmallVec<[Argument<To, RawFd>; 4]>> {
    args.iter()
        .map(|arg| {
            Some(match arg {
                Argument::Int(value) => Argument::Int(*value),
                Argument::Uint(value) => Argument::Uint(*value),
                Argument::Fixed(value) => Argument::Fixed(*value),
                Argument::Str(value) => Argument::Str(value.clone()),
                Argument::Array(value) => Argument::Array(value.clone()),
                Argument::Fd(value) => Argument::Fd(value.as_raw_fd()),
                Argument::Object(id) => Argument::Object(object(id, false)?),
                Argument::NewId(id) => Argument::NewId(object(id, true)?),
            })
        })
        .collect()
}

impl Display {
    fn request(
        &self,
        sender: &client::ObjectId,
        opcode: u16,
        args: impl IntoIterator<Item = Argument<client::ObjectId, RawFd>>,
    ) -> client::ObjectId {
        let creates = sender.interface().requests[opcode as usize]
            .child_interface
            .is_some();
        self.host
            .send_request(
                message(sender.clone(), opcode, args),
                creates.then(|| self.inbox.clone() as _),
                None,
            )
            .unwrap_or_else(|_| client::ObjectId::null())
    }

    fn bind(&self, name: u32, interface: &'static Interface, version: u32) -> client::ObjectId {
        self.host
            .send_request(
                message(
                    self.registry.clone(),
                    0,
                    [
                        Argument::Uint(name),
                        Argument::Str(Some(Box::new(
                            std::ffi::CString::new(interface.name).unwrap(),
                        ))),
                        Argument::Uint(version),
                        Argument::NewId(client::ObjectId::null()),
                    ],
                ),
                Some(self.inbox.clone() as _),
                Some((interface, version)),
            )
            .unwrap_or_else(|_| client::ObjectId::null())
    }

    fn pair(&mut self, firefox: server::ObjectId, host: client::ObjectId) {
        self.to_host.insert(firefox.clone(), host.clone());
        self.to_firefox.insert(host, firefox);
    }

    fn is_floating_surface(&self, surface: &server::ObjectId) -> bool {
        has_floating_ancestor(surface, &self.floating_surfaces, &self.parents)
    }

    fn set_pip_app_id(&self, host_toplevel: &client::ObjectId) {
        let app_id = std::ffi::CString::new(PIP_APP_ID).unwrap();
        self.request(host_toplevel, 3, [Argument::Str(Some(Box::new(app_id)))]);
    }

    fn wm_base_request(&mut self, message: ServerMessage) -> Option<Role> {
        match message.opcode {
            // create_positioner
            1 => {
                if self.allow_floating
                    && !self.wm_base.is_null()
                    && let Some(created) = new_id(&message)
                {
                    let host = self.request(
                        &self.wm_base,
                        1,
                        [Argument::NewId(client::ObjectId::null())],
                    );
                    self.pair(created, host);
                    return Some(Role::Passed);
                }
                Some(Role::Positioner)
            }
            // get_xdg_surface
            2 => match &message.args[1] {
                Argument::Object(surface) => Some(Role::XdgSurface(surface.clone())),
                _ => None,
            },
            _ => None,
        }
    }

    fn floating_toplevel(&mut self, handle: &Handle, request: ServerMessage) -> Option<Role> {
        match request.opcode {
            // set_parent: keep PiP independent and never reference the embedded main toplevel.
            1 => None,
            // set_app_id: keep PiP under its own app_id.
            3 => {
                if let Some(host) = self.to_host.get(&request.sender_id).cloned() {
                    self.set_pip_app_id(&host);
                }
                None
            }
            _ => self.pass_on(handle, request),
        }
    }

    /// A request of Firefox's to Denial.
    fn pass_on(&mut self, handle: &Handle, request: ServerMessage) -> Option<Role> {
        let interface = request.sender_id.interface();
        let created = new_id(&request);
        match (interface.name, request.opcode, &request.args[..]) {
            // frame
            ("wl_surface", 3, _) if !self.is_shown(&request.sender_id) => {
                self.hidden_frames.extend(created);
                return Some(Role::HiddenFrame);
            }
            ("wl_surface", 3, _) => {
                let surface = request.sender_id.clone();
                self.frames
                    .extend(created.clone().map(|frame| (frame, surface)));
            }
            _ => {}
        }
        let subsurface_link = if interface.name == "wl_subcompositor"
            && request.opcode == 1
            && let (Some(Argument::Object(child)), Some(Argument::Object(parent))) =
                (request.args.get(1), request.args.get(2))
        {
            Some((child.clone(), parent.clone()))
        } else {
            None
        };
        let host = self.to_host.get(&request.sender_id)?.clone();
        let args = map_args(&request.args, |id, new| {
            Some(if new || id.is_null() {
                client::ObjectId::null()
            } else {
                self.to_host
                    .get(id)
                    .cloned()
                    .unwrap_or_else(client::ObjectId::null)
            })
        })?;
        if interface.requests[request.opcode as usize].is_destructor {
            self.to_host.remove(&request.sender_id);
            self.to_firefox.remove(&host);
            if let Some(child) = self.subsurface_child.remove(&request.sender_id) {
                self.parents.remove(&child);
            }
        }
        let made = self.request(&host, request.opcode, args);
        let created = created?;
        if let Some((child, parent)) = subsurface_link {
            self.parents.insert(child.clone(), parent);
            self.subsurface_child.insert(created.clone(), child);
        }
        let answered = matches!(
            created.interface().name,
            "zwp_linux_dmabuf_feedback_v1" | "zxdg_output_v1"
        );
        self.pair(created, made);
        if answered {
            self.answered(handle);
        }
        Some(Role::Passed)
    }

    /// Hands on Denial's answer to what was just asked, before the sync that
    /// waits for it: that one is answered by our own end of the connection,
    /// at once. Without this Mesa hears of no GPU and Firefox draws on the
    /// CPU.
    fn answered(&mut self, handle: &Handle) {
        if let Err(error) = round_trip(&self.host) {
            eprintln!("vector5: waiting for Denial: {error}");
        }
        self.drain(handle);
    }

    fn xdg_surface(
        &mut self,
        handle: &Handle,
        surface: &server::ObjectId,
        request: ServerMessage,
    ) -> Option<Role> {
        let created = new_id(&request);
        match request.opcode {
            // get_toplevel
            1 => {
                // Its title says whether it embeds in one of our places or
                // promotes to a floating Picture-in-Picture window on Denial.
                self.toplevels.push(Toplevel {
                    id: created?,
                    xdg_surface: request.sender_id,
                    surface: surface.clone(),
                    placed: None,
                    fullscreen: false,
                    min_size: None,
                    max_size: None,
                    geometry: None,
                });
                Some(Role::Toplevel)
            }
            // get_popup: pass through when parented to a floating PiP window,
            // dismiss otherwise since page menus are drawn by GPUI.
            2 => {
                let created = created?;
                if self.allow_floating
                    && !self.wm_base.is_null()
                    && let Some(Argument::Object(parent)) = request.args.get(1)
                    && !parent.is_null()
                    && let Some(host_parent) = self.to_host.get(parent).cloned()
                    && let Some(Argument::Object(positioner)) = request.args.get(2)
                    && let Some(host_positioner) = self.to_host.get(positioner).cloned()
                    && let Some(host_surface) = self.to_host.get(surface).cloned()
                {
                    let host_xdg = self.request(
                        &self.wm_base,
                        2,
                        [
                            Argument::NewId(client::ObjectId::null()),
                            Argument::Object(host_surface),
                        ],
                    );
                    self.pair(request.sender_id, host_xdg.clone());
                    let host_popup = self.request(
                        &host_xdg,
                        2,
                        [
                            Argument::NewId(client::ObjectId::null()),
                            Argument::Object(host_parent),
                            Argument::Object(host_positioner),
                        ],
                    );
                    self.pair(created.clone(), host_popup);
                    self.floating_surfaces.insert(surface.clone());
                    self.floating_roles.insert(created, surface.clone());
                    return Some(Role::Passed);
                }
                let _ = handle.send_event(message(created, 1, []));
                Some(Role::Popup)
            }
            _ if self.to_host.contains_key(&request.sender_id) => self.pass_on(handle, request),
            // set_window_geometry before set_title promotes a floating PiP window.
            3 => {
                if let [
                    Argument::Int(x),
                    Argument::Int(y),
                    Argument::Int(w),
                    Argument::Int(h),
                ] = request.args[..]
                    && let Some(window) = self
                        .toplevels
                        .iter_mut()
                        .find(|window| window.xdg_surface == request.sender_id)
                {
                    window.geometry = Some((x, y, w, h));
                }
                None
            }
            _ => None,
        }
    }

    /// Firefox's window has a title: `vector5-*` goes to its matching place.
    /// On computers, another non-default title (Picture-in-Picture) is promoted
    /// to a real floating `xdg_toplevel` on Denial; otherwise it goes over the
    /// first place. One of ours without a place closes shortly: its window
    /// closed before it.
    fn titled(&mut self, handle: &Handle, id: &server::ObjectId, title: &str) {
        if title.starts_with(NAME) {
            if let Some(place) = self
                .places
                .iter()
                .find(|place| place.name == title)
                .map(|place| place.id)
            {
                self.put(handle, id, place);
            }
            return;
        }
        if is_default_firefox_title(title) {
            return;
        }
        if self.allow_floating && !self.wm_base.is_null() {
            self.float_toplevel(id, title);
            return;
        }
        if let Some(place) = self.places.first().map(|place| place.id) {
            self.put(handle, id, place);
        }
    }

    /// Promotes an unplaced secondary toplevel (Picture-in-Picture) to a real
    /// floating `xdg_toplevel` on Denial's `xdg_wm_base`.
    fn float_toplevel(&mut self, id: &server::ObjectId, title: &str) {
        let Some(at) = self.toplevels.iter().position(|window| window.id == *id) else {
            return;
        };
        if self.toplevels[at].placed.is_some() {
            return;
        }
        let toplevel = self.toplevels.remove(at);
        let Some(host_surface) = self.to_host.get(&toplevel.surface).cloned() else {
            return;
        };
        let host_xdg = self.request(
            &self.wm_base,
            2, // get_xdg_surface
            [
                Argument::NewId(client::ObjectId::null()),
                Argument::Object(host_surface.clone()),
            ],
        );
        self.pair(toplevel.xdg_surface, host_xdg.clone());
        let host_toplevel = self.request(&host_xdg, 1, [Argument::NewId(client::ObjectId::null())]);
        self.pair(toplevel.id.clone(), host_toplevel.clone());
        self.floating_surfaces.insert(toplevel.surface.clone());
        self.floating_roles.insert(toplevel.id, toplevel.surface);
        if let Some((x, y, w, h)) = toplevel.geometry {
            self.request(&host_xdg, 3, [x, y, w, h].map(Argument::Int));
        }
        if let Some((w, h)) = toplevel.max_size {
            self.request(&host_toplevel, 7, [Argument::Int(w), Argument::Int(h)]);
        }
        if let Some((w, h)) = toplevel.min_size {
            self.request(&host_toplevel, 8, [Argument::Int(w), Argument::Int(h)]);
        }
        if let Ok(title) = std::ffi::CString::new(title) {
            self.request(&host_toplevel, 2, [Argument::Str(Some(Box::new(title)))]);
        }
        self.set_pip_app_id(&host_toplevel);
        // Trigger Denial's initial configure even if Firefox committed before set_title.
        self.request(&host_surface, 6, []);
    }

    /// Puts a window of Firefox's in a place of ours.
    fn put(&mut self, handle: &Handle, id: &server::ObjectId, place: u64) {
        let Some(holder) = self.place(place).map(|place| place.holder.clone()) else {
            return;
        };
        let Some(at) = self.toplevels.iter().position(|window| window.id == *id) else {
            return;
        };
        let window = &self.toplevels[at];
        let was = match &window.placed {
            Some((was, _)) if *was == place => return,
            was => was.clone(),
        };
        let Some(surface) = self.to_host.get(&window.surface).cloned() else {
            return;
        };
        if let Some((_, subsurface)) = was {
            self.request(&subsurface, 0, []); // destroy
        }
        let subsurface = self.request(
            &self.subcompositor,
            1,
            [
                Argument::NewId(client::ObjectId::null()),
                Argument::Object(surface),
                Argument::Object(holder),
            ],
        );
        self.request(&subsurface, 5, []); // set_desync
        self.toplevels[at].placed = Some((place, subsurface));
        self.lay_out(handle, place);
        if self.place(place).is_some_and(Place::typed_in) {
            self.give_focus(handle, place);
        }
    }

    fn fill_screen(&mut self, handle: &Handle, id: &server::ObjectId, fullscreen: bool) {
        let window = self.toplevels.iter_mut().find(|window| window.id == *id);
        if let Some(window) = window {
            window.fullscreen = fullscreen;
            if let Some((place, _)) = window.placed {
                self.lay_out(handle, place);
            }
        }
    }

    fn place(&self, id: u64) -> Option<&Place> {
        self.places.iter().find(|place| place.id == id)
    }

    /// Whether what Firefox draws on a surface can be seen.
    fn is_shown(&self, surface: &server::ObjectId) -> bool {
        if self.is_floating_surface(surface) {
            return true;
        }
        let mut root = surface;
        for _ in 0..16 {
            let Some(parent) = self.parents.get(root) else {
                break;
            };
            root = parent;
        }
        self.toplevels
            .iter()
            .find(|window| window.surface == *root)
            .and_then(|window| self.place(window.placed.as_ref()?.0))
            .is_some_and(|place| place.shown)
    }

    /// Gives Firefox's windows there the page's place and size.
    fn lay_out(&mut self, handle: &Handle, id: u64) {
        let Some(place) = self.place(id) else {
            return;
        };
        let (rect, holder) = (place.rect, place.holder.clone());
        for toplevel in &self.toplevels {
            let subsurface = match &toplevel.placed {
                Some((place, subsurface)) if *place == id => subsurface,
                _ => continue,
            };
            let size = if toplevel.fullscreen {
                FULLSCREEN
            } else {
                MAXIMIZED
            };
            let states: Vec<u8> = [size, ACTIVATED]
                .into_iter()
                .flat_map(u32::to_ne_bytes)
                .collect();
            self.request(
                subsurface,
                1,
                [Argument::Int(rect.x), Argument::Int(rect.y)],
            );
            self.serial += 1;
            let _ = handle.send_event(message(
                toplevel.id.clone(),
                0,
                [
                    Argument::Int(rect.width),
                    Argument::Int(rect.height),
                    Argument::Array(Box::new(states)),
                ],
            ));
            let _ = handle.send_event(message(
                toplevel.xdg_surface.clone(),
                0,
                [Argument::Uint(self.serial)],
            ));
        }
        self.request(&holder, 6, []);
    }

    /// Changes a place, and gives or takes the keys as that has it.
    fn change(&mut self, id: u64, handle: &Handle, change: impl FnOnce(&mut Place)) {
        let Some(place) = self.places.iter_mut().find(|place| place.id == id) else {
            return;
        };
        let had = place.typed_in();
        change(place);
        match (had, place.typed_in()) {
            (false, true) => self.give_focus(handle, id),
            (true, false) => self.take_focus(handle, id),
            _ => {}
        }
    }

    fn show(&mut self, id: u64, shown: bool, handle: &Handle) {
        let Some(place) = self.place(id).filter(|place| place.shown != shown) else {
            return;
        };
        let holder = place.holder.clone();
        let buffer = if shown {
            self.pixel.clone()
        } else {
            client::ObjectId::null()
        };
        self.request(
            &holder,
            1,
            [Argument::Object(buffer), Argument::Int(0), Argument::Int(0)],
        );
        self.request(
            &holder,
            2,
            [0, 0, 1, 1].map(Argument::Int), // damage
        );
        self.request(&holder, 6, []);
        self.change(id, handle, |place| place.shown = shown);
        if !shown {
            self.answer_frames();
        }
    }

    /// Takes over the frame callbacks of what was just hidden: Denial answers
    /// none of them, and Firefox would wait for that before it draws again.
    fn answer_frames(&mut self) {
        let left: Vec<_> = self
            .frames
            .iter()
            .filter(|(_, surface)| !self.is_shown(surface))
            .map(|(frame, _)| frame.clone())
            .collect();
        for frame in left {
            self.frames.remove(&frame);
            if let Some(host) = self.to_host.remove(&frame) {
                self.to_firefox.remove(&host);
                let _ = self.host.destroy_object(&host);
            }
            self.hidden_frames.push(frame);
        }
    }

    /// A window of ours closes. Firefox's in it goes shortly after.
    fn remove(&mut self, id: u64, handle: &Handle) {
        self.show(id, false, handle);
        let Some(at) = self.places.iter().position(|place| place.id == id) else {
            return;
        };
        let place = self.places.remove(at);
        self.focus.retain(|focus| focus.place != id);
        let there = |window: &&mut Toplevel| window.placed.as_ref().is_some_and(|at| at.0 == id);
        let left: Vec<_> = self
            .toplevels
            .iter_mut()
            .filter(there)
            .filter_map(|window| window.placed.take())
            .collect();
        for (_, subsurface) in left {
            self.request(&subsurface, 0, []);
        }
        self.request(&place.subsurface, 0, []);
        self.request(&place.holder, 0, []);
    }

    /// Firefox's surface there that keys and text input are for.
    fn focused(&self, id: u64) -> Option<server::ObjectId> {
        let there = |window: &&Toplevel| window.placed.as_ref().is_some_and(|at| at.0 == id);
        Some(self.toplevels.iter().rfind(there)?.surface.clone())
    }

    /// The place in our window `surface`. A single one has all there is.
    fn place_in(&self, surface: &client::ObjectId) -> Option<u64> {
        match &self.places[..] {
            [place] => Some(place.id),
            places => Some(places.iter().find(|place| place.window == *surface)?.id),
        }
    }

    /// Whether the keyboard or text input `id` is Firefox's now.
    fn has_keys(&self, id: &server::ObjectId) -> bool {
        self.focus
            .iter()
            .find(|focus| focus.id == *id)
            .and_then(|focus| self.place(focus.place))
            .is_some_and(Place::typed_in)
    }

    fn give_focus(&self, handle: &Handle, id: u64) {
        for focus in self.focus.iter().filter(|focus| focus.place == id) {
            self.enter(handle, focus);
        }
    }

    /// Tells a keyboard or text input of Firefox's that it is on the page.
    fn enter(&self, handle: &Handle, focus: &Focus) {
        let Some(surface) = self.focused(focus.place) else {
            return;
        };
        let mut enter = focus.enter.clone();
        for arg in &mut enter.args {
            if let Argument::Object(id) = arg {
                *id = surface.clone();
            }
        }
        let _ = handle.send_event(enter);
    }

    fn take_focus(&mut self, handle: &Handle, id: u64) {
        let Some(surface) = self.focused(id) else {
            return;
        };
        for focus in self.focus.iter().filter(|focus| focus.place == id) {
            self.serial += 1;
            leave(handle, &focus.id, self.serial, &surface);
        }
    }

    /// An event of Denial's.
    fn event(&mut self, handle: &Handle, event: HostMessage) {
        if event.sender_id == self.registry {
            return self.global(handle, event);
        }
        if event.sender_id == self.wm_base {
            // xdg_wm_base.ping(serial) -> pong(serial)
            if event.opcode == 0
                && let Some(Argument::Uint(serial)) = event.args.first()
            {
                self.request(&self.wm_base, 3, [Argument::Uint(*serial)]);
            }
            return;
        }
        let interface = event.sender_id.interface();
        let desc = &interface.events[event.opcode as usize];
        let target = if desc.is_destructor {
            let target = self.to_firefox.remove(&event.sender_id);
            if let Some(target) = &target {
                self.to_host.remove(target);
            }
            target
        } else {
            self.to_firefox.get(&event.sender_id).cloned()
        };
        let Some(target) = target else {
            return;
        };
        // Our window's own input comes here too, since both share one
        // connection. A surface Firefox does not have is our window's.
        let ours = event.args.iter().any(|arg| {
            matches!(arg, Argument::Object(id)
                if !id.is_null() && !self.to_firefox.contains_key(id))
        });
        // One of a surface that is no more has none in it, which Firefox cannot
        // be told. It got rid of the surface itself.
        let dead = event.args.iter().zip(desc.signature).any(|(arg, kind)| {
            matches!(arg, Argument::Object(id) if id.is_null())
                && *kind == ArgumentType::Object(AllowNull::No)
        });
        let floating_surface_at = |index: usize| match event.args.get(index) {
            Some(Argument::Object(id)) if !id.is_null() => self
                .to_firefox
                .get(id)
                .filter(|surface| self.is_floating_surface(surface))
                .cloned(),
            _ => None,
        };
        match (interface.name, desc.name) {
            ("wl_pointer", "leave") if dead => {
                self.pointer = false;
                self.pointer_floating = false;
                return;
            }
            (name, _) if dead && !matches!(name, "wl_keyboard" | "zwp_text_input_v3") => return,
            ("wl_keyboard" | "zwp_text_input_v3", "enter") => {
                let index = if interface.name == "wl_keyboard" {
                    1
                } else {
                    0
                };
                if let Some(surface) = floating_surface_at(index) {
                    self.focus.retain(|focus| focus.id != target);
                    self.floating_focus.insert(target.clone(), surface);
                } else {
                    self.floating_focus.remove(&target);
                    self.focus.retain(|focus| focus.id != target);
                    let window = event.args.iter().find_map(|arg| match arg {
                        Argument::Object(id) => Some(id),
                        _ => None,
                    });
                    // A notice is a window of ours without a page.
                    let Some(place) = window.and_then(|window| self.place_in(window)) else {
                        return;
                    };
                    let Some(args) = map_args(&event.args, |_, _| Some(server::ObjectId::null()))
                    else {
                        return;
                    };
                    let focus = Focus {
                        id: target.clone(),
                        place,
                        enter: Message {
                            sender_id: target,
                            opcode: event.opcode,
                            args,
                        },
                    };
                    if self.place(place).is_some_and(Place::typed_in) {
                        self.enter(handle, &focus);
                    }
                    self.focus.push(focus);
                    return;
                }
            }
            ("wl_keyboard" | "zwp_text_input_v3", "leave") => {
                if self.floating_focus.remove(&target).is_some() {
                    if dead || ours {
                        return;
                    }
                } else {
                    let had = self.has_keys(&target);
                    let at = self.focus.iter().position(|focus| focus.id == target);
                    let place = at.map(|at| self.focus.remove(at).place);
                    if had && let Some(surface) = place.and_then(|place| self.focused(place)) {
                        self.serial += 1;
                        leave(handle, &target, self.serial, &surface);
                    }
                    return;
                }
            }
            ("wl_keyboard", "key")
                if !self.has_keys(&target) && !self.floating_focus.contains_key(&target) =>
            {
                return;
            }
            ("wl_touch", "down") => {
                let floating = floating_surface_at(2).is_some();
                if !floating {
                    self.point(&event, ours, 4);
                }
                if ours {
                    return;
                }
                if let Some(Argument::Int(id)) = event.args.get(3) {
                    self.touches.insert((target.clone(), *id));
                }
            }
            ("wl_touch", "up" | "motion" | "shape" | "orientation") => {
                let index = match desc.name {
                    "up" => 2,
                    "motion" => 1,
                    _ => 0,
                };
                let Some(Argument::Int(id)) = event.args.get(index) else {
                    return;
                };
                let touch = (target.clone(), *id);
                if !self.touches.contains(&touch) {
                    return;
                }
                if desc.name == "up" {
                    self.touches.remove(&touch);
                }
            }
            ("wl_touch", "cancel") => self.touches.retain(|(of, _)| *of != target),
            ("wl_pointer", "enter") => {
                let floating = floating_surface_at(1).is_some();
                self.pointer = !ours;
                self.pointer_floating = !ours && floating;
                if !floating {
                    self.point(&event, ours, 2);
                }
                if ours {
                    return;
                }
            }
            ("wl_pointer", "leave") => {
                if ours {
                    return;
                }
                self.pointer = false;
                self.pointer_floating = false;
            }
            ("wl_pointer", "frame") => {}
            ("wl_pointer", _) if !self.pointer => return,
            ("wl_pointer", "motion") if !self.pointer_floating => self.point(&event, false, 1),
            ("wl_pointer", "motion") => {}
            _ if ours => return,
            _ => {}
        }
        let mut made = Vec::new();
        let args = map_args(&event.args, |id, new| {
            if id.is_null() {
                return Some(server::ObjectId::null());
            }
            if !new {
                return self.to_firefox.get(id).cloned();
            }
            let client = handle.get_client(target.clone()).ok()?;
            let version = handle.object_info(target.clone()).ok()?.version;
            let new = handle
                .create_object::<Display>(client, id.interface(), version, passed_role())
                .ok()?;
            made.push((new.clone(), id.clone()));
            Some(new)
        });
        for (firefox, host) in made {
            self.pair(firefox, host);
        }
        if let Some(args) = args {
            let _ = handle.send_event(Message {
                sender_id: target,
                opcode: event.opcode,
                args,
            });
        }
    }

    /// Keeps where an event is, which its arguments say from `at` on.
    fn point(&self, event: &HostMessage, ours: bool, at: usize) {
        *self.pressed.lock().unwrap() = match event.args.get(at..at + 2) {
            Some([Argument::Fixed(x), Argument::Fixed(y)]) if !ours => {
                Some((f64::from(*x) / 256.0, f64::from(*y) / 256.0))
            }
            _ => None,
        };
    }

    fn global(&mut self, handle: &Handle, event: HostMessage) {
        match (event.opcode, &event.args[..]) {
            (
                0,
                [
                    Argument::Uint(name),
                    Argument::Str(Some(kind)),
                    Argument::Uint(version),
                ],
            ) => {
                if let Some(interface) = kind.to_str().ok().and_then(passed_on) {
                    let global = handle.create_global::<Display>(
                        interface,
                        (*version).min(interface.version),
                        Arc::new(Global(Some(*name))),
                    );
                    self.globals.insert(*name, global);
                }
            }
            (1, [Argument::Uint(name)]) => {
                if let Some(global) = self.globals.remove(name) {
                    handle.disable_global::<Display>(global);
                }
            }
            _ => {}
        }
    }

    /// One of Firefox's objects is destroyed: by it, by an event that ends
    /// it, or as Firefox leaves.
    fn gone(&mut self, id: &server::ObjectId) {
        self.focus.retain(|focus| focus.id != *id);
        self.floating_focus
            .retain(|focus, surface| focus != id && surface != id);
        self.frames.remove(id);
        self.hidden_frames.retain(|frame| frame != id);
        if let Some(child) = self.subsurface_child.remove(id) {
            self.parents.remove(&child);
        }
        self.parents.remove(id);
        self.parents.retain(|_, parent| parent != id);
        if let Some(surface) = self.floating_roles.remove(id)
            && !self.floating_roles.values().any(|other| other == &surface)
        {
            self.floating_surfaces.remove(&surface);
        }
        self.floating_surfaces.remove(id);
        if let Some(index) = self
            .toplevels
            .iter()
            .position(|toplevel| toplevel.id == *id)
            && let Some((_, subsurface)) = self.toplevels.remove(index).placed
        {
            self.request(&subsurface, 0, []);
        }
        let Some(host) = self.to_host.remove(id) else {
            return;
        };
        self.to_firefox.remove(&host);
        let version = self.host.info(host.clone()).map_or(1, |info| info.version);
        let destructor = host.interface().requests.iter().position(|request| {
            request.is_destructor && request.signature.is_empty() && request.since <= version
        });
        match destructor {
            Some(opcode) => {
                self.request(&host, opcode as u16, []);
            }
            None => {
                let _ = self.host.destroy_object(&host);
            }
        }
    }

    fn draw_hidden(&mut self, handle: &Handle, since: Instant) {
        let now = since.elapsed().as_millis() as u32;
        for frame in std::mem::take(&mut self.hidden_frames) {
            let _ = handle.send_event(message(frame, 0, [Argument::Uint(now)]));
        }
    }

    /// Hands on everything Denial has sent.
    fn drain(&mut self, handle: &Handle) {
        while let Some(event) = self.inbox.next() {
            self.event(handle, event);
        }
    }
}

/// Tells a keyboard or text input of Firefox's that `surface` lost it.
fn leave(handle: &Handle, id: &server::ObjectId, serial: u32, surface: &server::ObjectId) {
    let surface = Argument::Object(surface.clone());
    let _ = if id.interface().name == "wl_keyboard" {
        handle.send_event(message(id.clone(), 2, [Argument::Uint(serial), surface]))
    } else {
        handle.send_event(message(id.clone(), 1, [surface]))
    };
}

/// Waits until Denial has answered everything asked so far.
fn round_trip(host: &Host) -> io::Result<()> {
    let done = Arc::new(Inbox::default());
    host.send_request(
        message(
            host.display_id(),
            0,
            [Argument::NewId(client::ObjectId::null())],
        ),
        Some(done.clone() as _),
        Some((WlCallback::interface(), 1)),
    )
    .map_err(io::Error::other)?;
    while done.next().is_none() {
        host.flush().map_err(io::Error::other)?;
        match host.prepare_read() {
            Some(guard) => {
                let fd = guard.connection_fd();
                poll(&mut [PollFd::new(&fd, PollFlags::IN)], None)?;
                read(guard)?;
            }
            None => {
                host.dispatch_inner_queue().map_err(io::Error::other)?;
            }
        }
    }
    Ok(())
}

fn read(guard: client::ReadEventsGuard) -> io::Result<()> {
    match guard.read() {
        Ok(_) => Ok(()),
        Err(client::WaylandError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => Ok(()),
        Err(error) => Err(io::Error::other(error)),
    }
}

/// Binds what the places are made with, and makes the pixel they have.
fn prepare(display: &mut Display, name: &HashMap<String, (u32, u32)>) -> io::Result<()> {
    let bind = |interface: &'static Interface| {
        let (name, version) = name
            .get(interface.name)
            .ok_or_else(|| io::Error::other(format!("no {}", interface.name)))?;
        Ok::<_, io::Error>(display.bind(*name, interface, (*version).min(interface.version)))
    };
    let compositor = bind(WlCompositor::interface())?;
    let subcompositor = bind(WlSubcompositor::interface())?;
    let shm = bind(WlShm::interface())?;
    let null = || Argument::NewId(client::ObjectId::null());

    let memory = rustix::fs::memfd_create("browser-pixel", rustix::fs::MemfdFlags::CLOEXEC)?;
    rustix::fs::ftruncate(&memory, 4)?;
    let pool = display.request(
        &shm,
        0,
        [null(), Argument::Fd(memory.as_raw_fd()), Argument::Int(4)],
    );
    let pixel = display.request(
        &pool,
        0,
        [
            null(),
            Argument::Int(0),
            Argument::Int(1),
            Argument::Int(1),
            Argument::Int(4),
            Argument::Uint(0), // argb8888
        ],
    );
    display.compositor = compositor;
    display.subcompositor = subcompositor;
    display.pixel = pixel;
    Ok(())
}

impl Display {
    /// Makes a place with its holder, on our window.
    fn add(&mut self, new: NewPlace) {
        let null = || Argument::NewId(client::ObjectId::null());
        let holder = self.request(&self.compositor, 0, [null()]);
        let subsurface = self.request(
            &self.subcompositor,
            1,
            [
                null(),
                Argument::Object(holder.clone()),
                Argument::Object(new.window.clone()),
            ],
        );
        self.request(&subsurface, 5, []); // set_desync
        // The holder itself is never touched.
        let region = self.request(&self.compositor, 1, [null()]);
        self.request(&holder, 5, [Argument::Object(region.clone())]);
        self.request(&region, 0, []);
        let _ = new.stacking.set(Stacking {
            host: self.host.clone(),
            holder: holder.clone(),
            subsurface: subsurface.clone(),
            window: new.window.clone(),
        });
        self.places.push(Place {
            id: new.id,
            name: new.name,
            window: new.window,
            holder,
            subsurface,
            rect: new.rect,
            shown: false,
            keys_kept: false,
        });
    }
}

fn run(
    host: Host,
    listener: UnixListener,
    mut woken: UnixStream,
    commands: Receiver<Command>,
    pressed: Arc<Mutex<Pointed>>,
    allow_floating: bool,
) -> io::Result<()> {
    let inbox = Arc::new(Inbox::default());
    let registry = host
        .send_request(
            message(
                host.display_id(),
                1,
                [Argument::NewId(client::ObjectId::null())],
            ),
            Some(inbox.clone() as _),
            Some((WlRegistry::interface(), 1)),
        )
        .map_err(io::Error::other)?;
    // Denial's globals, found before Firefox may ask for them.
    round_trip(&host)?;
    let globals: Vec<_> = std::iter::from_fn(|| inbox.next()).collect();
    let names: HashMap<String, (u32, u32)> = globals
        .iter()
        .filter_map(|event| match &event.args[..] {
            [
                Argument::Uint(name),
                Argument::Str(Some(kind)),
                Argument::Uint(version),
            ] => Some((kind.to_str().ok()?.to_owned(), (*name, *version))),
            _ => None,
        })
        .collect();

    let mut server = Server::<Display>::new().map_err(io::Error::other)?;
    let mut handle = server.handle();
    let null = client::ObjectId::null;
    let mut display = Display {
        host: host.clone(),
        inbox,
        registry,
        globals: HashMap::new(),
        to_host: HashMap::new(),
        to_firefox: HashMap::new(),
        compositor: null(),
        subcompositor: null(),
        wm_base: null(),
        allow_floating,
        pixel: null(),
        places: Vec::new(),
        toplevels: Vec::new(),
        floating_surfaces: HashSet::new(),
        floating_roles: HashMap::new(),
        parents: HashMap::new(),
        subsurface_child: HashMap::new(),
        floating_focus: HashMap::new(),
        focus: Vec::new(),
        touches: HashSet::new(),
        pointer: false,
        pointer_floating: false,
        pressed,
        frames: HashMap::new(),
        hidden_frames: Vec::new(),
        serial: 0,
    };
    prepare(&mut display, &names)?;
    let wm_base_version = if let Some(&(name, version)) = names.get(XdgWmBase::interface().name) {
        let version = version.min(XdgWmBase::interface().version);
        display.wm_base = display.bind(name, XdgWmBase::interface(), version);
        version
    } else {
        1
    };
    for event in globals {
        display.global(&handle, event);
    }
    handle.create_global::<Display>(
        XdgWmBase::interface(),
        wm_base_version,
        Arc::new(Global(None)),
    );

    let since = Instant::now();
    let mut hidden_due = None;
    loop {
        // Until nothing is queued: then the connection may be read.
        let guard = loop {
            display.drain(&handle);
            if let Some(guard) = host.prepare_read() {
                break guard;
            }
            host.dispatch_inner_queue().map_err(io::Error::other)?;
        };
        server.flush(None)?;
        if let Err(error) = host.flush()
            && !matches!(&error, client::WaylandError::Io(error)
                if error.kind() == io::ErrorKind::WouldBlock)
        {
            return Err(io::Error::other(error));
        }
        if display.hidden_frames.is_empty() {
            hidden_due = None;
        } else if hidden_due.is_none() {
            hidden_due = Some(Instant::now() + HIDDEN_FRAME);
        }
        let timeout = hidden_due.map(|due| {
            let left = due.saturating_duration_since(Instant::now());
            Timespec {
                tv_sec: 0,
                tv_nsec: left.as_nanos() as _,
            }
        });

        let (from_host, from_firefox, knock, told) = {
            let host_fd = guard.connection_fd();
            let server_fd = server.poll_fd();
            let mut fds = [
                PollFd::new(&host_fd, PollFlags::IN),
                PollFd::new(&server_fd, PollFlags::IN),
                PollFd::new(&listener, PollFlags::IN),
                PollFd::new(&woken, PollFlags::IN),
            ];
            match poll(&mut fds, timeout.as_ref()) {
                Ok(_) => {}
                Err(rustix::io::Errno::INTR) => continue,
                Err(error) => return Err(error.into()),
            }
            let ready = |index: usize| !fds[index].revents().is_empty();
            (ready(0), ready(1), ready(2), ready(3))
        };
        if from_host {
            read(guard)?;
            display.drain(&handle);
        } else {
            drop(guard);
        }
        if knock && let Ok((stream, _)) = listener.accept() {
            stream.set_nonblocking(true)?;
            handle.insert_client(stream, Arc::new(Firefox))?;
        }
        if from_firefox {
            server.dispatch_all_clients(&mut display)?;
        }
        if told {
            while matches!(woken.read(&mut [0; 64]), Ok(read) if read > 0) {}
            for command in commands.try_iter() {
                match command {
                    Command::Add(new) => display.add(new),
                    Command::Place(id, rect) => {
                        display.change(id, &handle, |place| place.rect = rect);
                        display.lay_out(&handle, id);
                    }
                    Command::Show(id, shown) => display.show(id, shown, &handle),
                    Command::KeepKeys(id, kept) => {
                        display.change(id, &handle, |place| place.keys_kept = kept);
                    }
                    Command::Remove(id) => display.remove(id, &handle),
                    Command::Quit => {
                        let _ = host.flush();
                        return Ok(());
                    }
                }
            }
        }
        if hidden_due.is_some_and(|due| Instant::now() >= due) {
            hidden_due = None;
            display.draw_hidden(&handle, since);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floating_surface_lookup_follows_subsurface_ancestors_and_cycles() {
        let floating = HashSet::from([10u32]);
        let parents = HashMap::from([(11, 10), (12, 11), (20, 21), (21, 20)]);
        assert!(has_floating_ancestor(&10, &floating, &parents));
        assert!(has_floating_ancestor(&11, &floating, &parents));
        assert!(has_floating_ancestor(&12, &floating, &parents));
        assert!(!has_floating_ancestor(&1, &floating, &parents));
        assert!(!has_floating_ancestor(&20, &floating, &parents));
    }

    #[test]
    fn default_firefox_titles_do_not_trigger_floating_promotion() {
        assert!(is_default_firefox_title(""));
        assert!(is_default_firefox_title("firefox"));
        assert!(is_default_firefox_title("Mozilla Firefox"));
        assert!(!is_default_firefox_title("Picture-in-Picture"));
        assert!(!is_default_firefox_title("Bild-im-Bild"));
    }
}
