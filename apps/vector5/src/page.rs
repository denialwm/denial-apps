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

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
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
    Place(Rect),
    Show(bool),
    /// Keys and text are for our window, not for Firefox.
    KeepKeys(bool),
    Quit,
}

/// The holder's place among our window's surfaces, once it has one.
struct Stacking {
    host: Host,
    holder: client::ObjectId,
    subsurface: client::ObjectId,
    window: client::ObjectId,
}

/// The page's place in our window. Dropping it takes the page out of it,
/// which has to happen before the window closes.
pub struct Page {
    commands: Sender<Command>,
    wake: UnixStream,
    thread: Option<JoinHandle<()>>,
    placed: Rect,
    shown: bool,
    stacking: Arc<OnceLock<Stacking>>,
    covered: bool,
    shifted: i32,
    keys_kept: bool,
    pressed: Arc<Mutex<Pointed>>,
}

/// Where the pointer or a finger was last, on the page, or none where that
/// was not on the page.
type Pointed = Option<(f64, f64)>;

impl Page {
    /// Listens at `path` for Firefox, whose window will be a part of
    /// `surface`.
    ///
    /// # Safety
    ///
    /// `display` and `surface` are GPUI's live wl_display and wl_surface, and
    /// outlive the Page.
    pub unsafe fn new(
        display: *mut c_void,
        surface: *mut c_void,
        path: &std::path::Path,
        rect: Rect,
        allow_floating: bool,
    ) -> io::Result<Self> {
        let listener = UnixListener::bind(path)?;
        listener.set_nonblocking(true)?;
        let (wake, woken) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        woken.set_nonblocking(true)?;
        let (commands, received) = channel();
        let host = unsafe { Host::from_foreign_display(display.cast()) };
        let stacking = Arc::new(OnceLock::new());
        let window = unsafe { client::ObjectId::from_ptr(WlSurface::interface(), surface.cast()) }
            .map_err(io::Error::other)?;
        let pressed = Arc::new(Mutex::new(None));
        let thread = std::thread::Builder::new()
            .name("wayland-proxy".into())
            .spawn({
                let (stacking, pressed) = (stacking.clone(), pressed.clone());
                move || {
                    let place = Place {
                        rect,
                        allow_floating,
                        pressed,
                        stacking: &stacking,
                    };
                    let ran = run(host, window, listener, woken, received, place);
                    if let Err(error) = ran {
                        eprintln!("vector5: the page's display: {error}");
                    }
                }
            })?;
        Ok(Self {
            commands,
            wake,
            thread: Some(thread),
            placed: rect,
            shown: false,
            stacking,
            covered: false,
            shifted: 0,
            keys_kept: false,
            pressed,
        })
    }

    pub fn place(&mut self, rect: Rect) {
        if self.placed != rect {
            self.placed = rect;
            self.send(Command::Place(rect));
        }
    }

    pub fn show(&mut self, shown: bool) {
        if self.shown != shown {
            self.shown = shown;
            self.send(Command::Show(shown));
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
            self.send(Command::KeepKeys(ours));
        }
    }

    fn send(&mut self, command: Command) {
        // Both fail only once the thread is gone, and has said why.
        let _ = self.commands.send(command);
        let _ = self.wake.write(&[0]);
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.send(Command::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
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
    /// Its xdg_surface.
    Toplevel,
    /// A secondary xdg_toplevel passed straight through to Denial (PiP).
    FloatingToplevel,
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
                // set_fullscreen, unset_fullscreen
                if let 11 | 12 = message.opcode {
                    display.fill_screen(handle, &message.sender_id, message.opcode == 11);
                }
                None
            }
            Role::FloatingToplevel => display.floating_toplevel(handle, message),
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
    /// Its enter event, for when the page shows.
    enter: Message<server::ObjectId, RawFd>,
}

/// Firefox's window.
struct Toplevel {
    id: server::ObjectId,
    xdg_surface: server::ObjectId,
    surface: server::ObjectId,
    subsurface: client::ObjectId,
    /// A page has the whole screen: the browser makes room for it.
    fullscreen: bool,
}

struct Display {
    host: Host,
    inbox: Arc<Inbox>,
    registry: client::ObjectId,
    /// Denial's globals Firefox sees, by their name there.
    globals: HashMap<u32, GlobalId>,
    to_host: HashMap<server::ObjectId, client::ObjectId>,
    to_firefox: HashMap<client::ObjectId, server::ObjectId>,
    subcompositor: client::ObjectId,
    wm_base: client::ObjectId,
    allow_floating: bool,
    holder: client::ObjectId,
    pixel: client::ObjectId,
    toplevels: Vec<Toplevel>,
    /// Floating (PiP) root surfaces and popups passed straight to Denial.
    floating_surfaces: HashSet<server::ObjectId>,
    /// Floating xdg_toplevel / xdg_popup ids mapped to their wl_surface.
    floating_roles: HashMap<server::ObjectId, server::ObjectId>,
    /// Child wl_surface -> parent wl_surface for Firefox's own subsurfaces.
    surface_parent: HashMap<server::ObjectId, server::ObjectId>,
    /// wl_subsurface id -> child wl_surface id for cleanup on destruction.
    subsurface_child: HashMap<server::ObjectId, server::ObjectId>,
    /// Keyboard / text-input objects currently focused on a floating surface.
    floating_focus: HashMap<server::ObjectId, server::ObjectId>,
    rect: Rect,
    shown: bool,
    keys_kept: bool,
    focus: Vec<Focus>,
    touches: HashSet<(server::ObjectId, i32)>,
    pointer: bool,
    pointer_floating: bool,
    pressed: Arc<Mutex<Pointed>>,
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
        has_floating_ancestor(surface, &self.floating_surfaces, &self.surface_parent)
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
        if !self.shown
            && interface.name == "wl_surface"
            && request.opcode == 3
            && !self.is_floating_surface(&request.sender_id)
        {
            self.hidden_frames.extend(created);
            return Some(Role::HiddenFrame);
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
                self.surface_parent.remove(&child);
            }
        }
        let made = self.request(&host, request.opcode, args);
        let created = created?;
        if let Some((child, parent)) = subsurface_link {
            self.surface_parent.insert(child.clone(), parent);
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
                let host = self.to_host.get(surface)?.clone();
                if self.allow_floating && !self.wm_base.is_null() && !self.toplevels.is_empty() {
                    let created = created?;
                    let host_xdg = self.request(
                        &self.wm_base,
                        2,
                        [
                            Argument::NewId(client::ObjectId::null()),
                            Argument::Object(host),
                        ],
                    );
                    self.pair(request.sender_id, host_xdg.clone());
                    let host_toplevel =
                        self.request(&host_xdg, 1, [Argument::NewId(client::ObjectId::null())]);
                    self.pair(created.clone(), host_toplevel.clone());
                    self.set_pip_app_id(&host_toplevel);
                    self.floating_surfaces.insert(surface.clone());
                    self.floating_roles.insert(created, surface.clone());
                    return Some(Role::FloatingToplevel);
                }
                let subsurface = self.request(
                    &self.subcompositor,
                    1,
                    [
                        Argument::NewId(client::ObjectId::null()),
                        Argument::Object(host),
                        Argument::Object(self.holder.clone()),
                    ],
                );
                self.request(&subsurface, 5, []); // set_desync
                self.toplevels.push(Toplevel {
                    id: created?,
                    xdg_surface: request.sender_id,
                    surface: surface.clone(),
                    subsurface,
                    fullscreen: false,
                });
                self.lay_out(handle);
                if self.typed_in() {
                    self.give_focus(handle);
                }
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
            _ => None,
        }
    }

    fn fill_screen(&mut self, handle: &Handle, id: &server::ObjectId, fullscreen: bool) {
        let window = self.toplevels.iter_mut().find(|window| window.id == *id);
        if let Some(window) = window {
            window.fullscreen = fullscreen;
            self.lay_out(handle);
        }
    }

    /// Gives Firefox's windows the page's place and size.
    fn lay_out(&mut self, handle: &Handle) {
        for toplevel in &self.toplevels {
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
                &toplevel.subsurface,
                1,
                [Argument::Int(self.rect.x), Argument::Int(self.rect.y)],
            );
            self.serial += 1;
            let _ = handle.send_event(message(
                toplevel.id.clone(),
                0,
                [
                    Argument::Int(self.rect.width),
                    Argument::Int(self.rect.height),
                    Argument::Array(Box::new(states)),
                ],
            ));
            let _ = handle.send_event(message(
                toplevel.xdg_surface.clone(),
                0,
                [Argument::Uint(self.serial)],
            ));
        }
        self.request(&self.holder, 6, []);
    }

    fn show(&mut self, shown: bool, handle: &Handle) {
        if self.shown == shown {
            return;
        }
        let typed_in = self.typed_in();
        self.shown = shown;
        let buffer = if shown {
            self.pixel.clone()
        } else {
            client::ObjectId::null()
        };
        self.request(
            &self.holder,
            1,
            [Argument::Object(buffer), Argument::Int(0), Argument::Int(0)],
        );
        self.request(
            &self.holder,
            2,
            [0, 0, 1, 1].map(Argument::Int), // damage
        );
        self.request(&self.holder, 6, []);
        self.move_focus(typed_in, handle);
    }

    fn keep_keys(&mut self, kept: bool, handle: &Handle) {
        let typed_in = self.typed_in();
        self.keys_kept = kept;
        self.move_focus(typed_in, handle);
    }

    /// Whether keys and text input are Firefox's while our window has them.
    fn typed_in(&self) -> bool {
        self.shown && !self.keys_kept
    }

    fn move_focus(&mut self, had: bool, handle: &Handle) {
        match (had, self.typed_in()) {
            (false, true) => self.give_focus(handle),
            (true, false) => self.take_focus(handle),
            _ => {}
        }
    }

    /// The page Firefox's keys and text input are for.
    fn focused(&self) -> Option<server::ObjectId> {
        Some(self.toplevels.last()?.surface.clone())
    }

    fn give_focus(&self, handle: &Handle) {
        let Some(surface) = self.focused() else {
            return;
        };
        for focus in &self.focus {
            let mut enter = focus.enter.clone();
            for arg in &mut enter.args {
                if let Argument::Object(id) = arg {
                    *id = surface.clone();
                }
            }
            let _ = handle.send_event(enter);
        }
    }

    fn take_focus(&mut self, handle: &Handle) {
        let Some(surface) = self.focused() else {
            return;
        };
        for focus in &self.focus {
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
                    let Some(args) = map_args(&event.args, |_, _| Some(server::ObjectId::null()))
                    else {
                        return;
                    };
                    self.focus.push(Focus {
                        id: target.clone(),
                        enter: Message {
                            sender_id: target,
                            opcode: event.opcode,
                            args,
                        },
                    });
                    if self.typed_in() {
                        let mut others = std::mem::take(&mut self.focus);
                        self.focus.extend(others.pop());
                        self.give_focus(handle);
                        others.append(&mut self.focus);
                        self.focus = others;
                    }
                    return;
                }
            }
            ("wl_keyboard" | "zwp_text_input_v3", "leave") => {
                if self.floating_focus.remove(&target).is_some() {
                    if dead || ours {
                        return;
                    }
                } else {
                    self.focus.retain(|focus| focus.id != target);
                    if self.typed_in()
                        && let Some(surface) = self.focused()
                    {
                        self.serial += 1;
                        leave(handle, &target, self.serial, &surface);
                    }
                    return;
                }
            }
            ("wl_keyboard", "key")
                if !self.typed_in() && !self.floating_focus.contains_key(&target) =>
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
        self.hidden_frames.retain(|frame| frame != id);
        if let Some(child) = self.subsurface_child.remove(id) {
            self.surface_parent.remove(&child);
        }
        self.surface_parent.remove(id);
        self.surface_parent.retain(|_, parent| parent != id);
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
        {
            let toplevel = self.toplevels.remove(index);
            self.request(&toplevel.subsurface, 0, []);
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

/// The holder and its one transparent pixel, on our window.
fn make_holder(
    display: &mut Display,
    window: &client::ObjectId,
    name: &HashMap<String, (u32, u32)>,
) -> io::Result<client::ObjectId> {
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
    let holder = display.request(&compositor, 0, [null()]);
    let subsurface = display.request(
        &subcompositor,
        1,
        [
            null(),
            Argument::Object(holder.clone()),
            Argument::Object(window.clone()),
        ],
    );
    display.request(&subsurface, 5, []); // set_desync
    // The holder itself is never touched.
    let region = display.request(&compositor, 1, [null()]);
    display.request(&holder, 5, [Argument::Object(region.clone())]);
    display.request(&region, 0, []);
    display.subcompositor = subcompositor;
    display.holder = holder;
    display.pixel = pixel;
    Ok(subsurface)
}

/// Where the page is, and what is told of it.
struct Place<'a> {
    rect: Rect,
    allow_floating: bool,
    pressed: Arc<Mutex<Pointed>>,
    stacking: &'a OnceLock<Stacking>,
}

fn run(
    host: Host,
    window: client::ObjectId,
    listener: UnixListener,
    mut woken: UnixStream,
    commands: Receiver<Command>,
    place: Place,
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
        subcompositor: null(),
        wm_base: null(),
        allow_floating: place.allow_floating,
        holder: null(),
        pixel: null(),
        toplevels: Vec::new(),
        floating_surfaces: HashSet::new(),
        floating_roles: HashMap::new(),
        surface_parent: HashMap::new(),
        subsurface_child: HashMap::new(),
        floating_focus: HashMap::new(),
        rect: place.rect,
        shown: false,
        keys_kept: false,
        focus: Vec::new(),
        touches: HashSet::new(),
        pointer: false,
        pointer_floating: false,
        pressed: place.pressed,
        hidden_frames: Vec::new(),
        serial: 0,
    };
    let subsurface = make_holder(&mut display, &window, &names)?;
    let wm_base_version = if let Some(&(name, version)) = names.get(XdgWmBase::interface().name) {
        let version = version.min(XdgWmBase::interface().version);
        display.wm_base = display.bind(name, XdgWmBase::interface(), version);
        version
    } else {
        1
    };
    let _ = place.stacking.set(Stacking {
        host: host.clone(),
        holder: display.holder.clone(),
        subsurface,
        window,
    });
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
                    Command::Place(rect) => {
                        display.rect = rect;
                        display.lay_out(&handle);
                    }
                    Command::Show(shown) => display.show(shown, &handle),
                    Command::KeepKeys(kept) => display.keep_keys(kept, &handle),
                    Command::Quit => {
                        display.show(false, &handle);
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
}
