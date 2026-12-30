//! The Files window: coordinates state, responsive desktop/mobile layout,
//! virtual lists inside a `.cached(...)` `Screens` view, live inotify folder
//! watching, debounced recursive search, thumbnails, previews, keyboard
//! shortcuts, and file transfer operations.

mod carried;
mod chrome;
mod content;
mod parts;
mod preview;
mod sheet;
mod sidebar;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use denial_look::mobile::{ISLAND_GAP, TAB_BAR, content_bottom};
use denial_look::words::{fill, tr};
use denial_look::{Look, SettingsWatch, Tween, decelerate, ease_out_cubic, motion};
use denial_look_gpui::input::{Submitted, TextInput};
use denial_look_gpui::motion::{ContentEnter, Indicator, Launch, Notice, Overlay, Reveal};
use denial_look_gpui::{Icon, backing, color, glass_group, grid_rows, icon, keep_count_of, list_state, solid};
use gpui::{
    AnyElement, AnyView, App, AsyncApp, Bounds, ClickEvent, ClipboardEntry, Context, Entity,
    ExternalPaths, FocusHandle, Focusable, Font, FontWeight, KeyboardInset, ListState, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, NavigationDirection, Pixels, Point, RenderImage,
    ScrollHandle, SharedString, StyleRefinement, Subscription, Task, WeakEntity, Window,
    WindowVisibility, actions, canvas, div, point, prelude::*, px,
};

use crate::instance::OpenKind;
use crate::model::{
    Entry, Location, Mount, Place, Preferences, SortField, ViewMode, VolumeInfo, breadcrumbs,
    expand_path, format_size, home_dir, mounts, shown_path, sort_indices, user_places, volume_info,
};
use crate::ops::{self, TransferKind};
use crate::thumbs::{self, Loaded as ThumbLoaded, Request as ThumbRequest};
use crate::watch::FolderWatch;
use preview::PreviewState;
pub use sheet::{ContextMenu, ContextTarget, Sheet};
use sheet::{Transfer, TransferDone};
use sidebar::SIDEBAR_WIDTH;

actions!(
    files,
    [
        Back,
        GoBack,
        GoForward,
        GoUp,
        ToggleHidden,
        FocusSearch,
        EditPath,
        NewFolder,
        CopyItems,
        CutItems,
        PasteItems,
        SelectAllItems,
        RenameItem,
        TrashItems,
        DeletePermanent,
        Refresh,
        PreviewItem,
        OpenSelected,
        MoveUp,
        MoveDown,
        MoveLeft,
        MoveRight,
    ]
);

/// Viewport width breakpoint between mobile single-pane and desktop two-pane.
const WIDE_MIN_WIDTH: f32 = 780.0;
/// Debounce delay before launching a recursive search while typing.
const SEARCH_SETTLE: Duration = Duration::from_millis(160);
/// Maximum decoded thumbnails kept in RAM at once.
const MAX_RAM_THUMBS: usize = 300;
const NOTICE_DURATION: Duration = Duration::from_millis(motion::NOTICE);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MobileTab {
    Browse,
    Files,
    Recent,
}

impl MobileTab {
    pub fn index(self) -> usize {
        match self {
            MobileTab::Browse => 0,
            MobileTab::Files => 1,
            MobileTab::Recent => 2,
        }
    }
}

#[derive(Clone)]
pub enum FileClipboard {
    Copy(Vec<PathBuf>),
    Cut(Vec<PathBuf>),
}

impl FileClipboard {
    pub fn paths(&self) -> &[PathBuf] {
        match self {
            FileClipboard::Copy(paths) | FileClipboard::Cut(paths) => paths,
        }
    }
}

/// On-screen keyboard inset animated with the shell's timing.
struct Keyboard {
    from: f32,
    to: f32,
    motion: Tween,
}

impl Keyboard {
    fn height(&self, now: Instant) -> f32 {
        denial_look::lerp(
            self.from,
            self.to,
            ease_out_cubic(self.motion.progress(now)),
        )
    }

    fn running(&self, now: Instant) -> bool {
        self.motion.running(now)
    }
}

/// Snapshot of the outgoing file listing when sliding between `Files` and
/// `Recent` on mobile so the leaving tab stays visible until off-screen.
pub struct LeavingFiles {
    pub entries: Vec<Entry>,
    pub shown: Vec<usize>,
    pub view_mode: ViewMode,
    pub location: Location,
    pub breadcrumbs: Vec<(SharedString, PathBuf)>,
    pub list_state: ListState,
    pub grid_state: ListState,
}

/// Horizontal slide animation between mobile tabs.
pub struct TabMove {
    pub from: usize,
    pub to: usize,
    pub leaving: MobileTab,
    pub leaving_title: SharedString,
    pub leaving_files: Option<LeavingFiles>,
    pub clock: Tween,
}

impl TabMove {
    pub fn done(&self, now: Instant) -> f32 {
        decelerate(self.clock.progress(now))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NavDir {
    Deeper,
    Shallower,
    Switch,
}

/// Active desktop rubber-band drag selection.
struct Marquee {
    origin: Point<Pixels>,
    current: Point<Pixels>,
    active: bool,
    base: HashSet<PathBuf>,
    additive: bool,
}

impl Marquee {
    fn rect(&self, clip: Bounds<Pixels>) -> Bounds<Pixels> {
        let min_x = self.origin.x.min(self.current.x).max(clip.left());
        let min_y = self.origin.y.min(self.current.y).max(clip.top());
        let max_x = self.origin.x.max(self.current.x).min(clip.right());
        let max_y = self.origin.y.max(self.current.y).min(clip.bottom());
        Bounds::from_corners(
            point(min_x, min_y),
            point(max_x.max(min_x), max_y.max(min_y)),
        )
    }
}

/// A drop destination for desktop drag-and-drop moving.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropTarget {
    Folder(PathBuf),
    Trash,
}

impl DropTarget {
    fn label(&self, home: &Path) -> SharedString {
        match self {
            DropTarget::Trash => tr("Trash").into(),
            DropTarget::Folder(path) => Location::Folder(path.clone()).title(home),
        }
    }
}

/// Active desktop drag of one or more files/folders to move into a drop target,
/// or into another app (`carried`).
struct FileDrag {
    origin: Point<Pixels>,
    current: Point<Pixels>,
    active: bool,
    paths: Vec<PathBuf>,
    label: SharedString,
    glyph: Icon,
    hover: Option<DropTarget>,
    /// The pointer is off the window with them.
    outside: bool,
}

/// Active desktop pointer drag: either rubber-band selection on empty space or
/// dragging items to move them into a folder, breadcrumb, sidebar place or Trash.
enum PointerDrag {
    Marquee(Marquee),
    Move(FileDrag),
}

type DropTargets = Rc<RefCell<Vec<(DropTarget, Bounds<Pixels>)>>>;

fn bounds_contains(bounds: Bounds<Pixels>, pt: Point<Pixels>) -> bool {
    pt.x >= bounds.left()
        && pt.x <= bounds.right()
        && pt.y >= bounds.top()
        && pt.y <= bounds.bottom()
}

fn bounds_intersect(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    a.left() < b.right() && a.right() > b.left() && a.top() < b.bottom() && a.bottom() > b.top()
}

pub struct Files {
    look: Rc<Look>,
    font: Font,
    focus_handle: FocusHandle,
    wide: bool,
    viewport_width: f32,
    viewport_height: f32,
    content_width: f32,
    status_top: f32,
    /// What the wide layout leaves to Denial's gestures at the bottom.
    gesture_zone: f32,
    keyboard: Keyboard,

    home: PathBuf,
    location: Location,
    history_back: Vec<Location>,
    history_forward: Vec<Location>,
    places: Vec<Place>,
    mounts: Vec<Mount>,
    trash_count: usize,
    volume: Option<VolumeInfo>,
    breadcrumbs: Vec<(SharedString, PathBuf)>,
    mobile_tab: MobileTab,
    tab_indicator: Indicator,
    tab_bar_reveal: Reveal,
    selection_reveal: Reveal,
    banner_enter: ContentEnter,
    top_fade: Option<Tween>,
    places_indicator: Indicator,
    places_highlight: Reveal,
    launch: Launch,
    content_enter: ContentEnter,
    pending_nav: Option<NavDir>,
    moving: Option<TabMove>,

    entries: Vec<Entry>,
    shown: Vec<usize>,
    loading: bool,
    /// Becomes true only when a folder read takes longer than 150 ms.
    loading_indicator: bool,
    loading_since: Option<Instant>,
    error: Option<SharedString>,
    grid_columns: usize,
    status_primary: SharedString,
    status_secondary: SharedString,

    selected: HashSet<PathBuf>,
    focused_index: Option<usize>,
    selection_mode: bool,
    pending_select: Vec<PathBuf>,
    pending_inspect: bool,
    last_click_path: Option<PathBuf>,
    item_bounds: Rc<RefCell<HashMap<PathBuf, Bounds<Pixels>>>>,
    drop_targets: DropTargets,
    viewport_bounds: Rc<Cell<Bounds<Pixels>>>,
    drag: Option<PointerDrag>,
    suppress_click: bool,

    searching: bool,
    search_input: Entity<TextInput>,
    search_query: String,
    search_hits: Vec<Entry>,
    search_shown: Vec<usize>,
    search_busy: bool,
    search_cancel: Arc<AtomicBool>,

    editing_path: bool,
    path_input: Entity<TextInput>,

    prefs: Preferences,
    clipboard: Option<FileClipboard>,

    inspector_reveal: Reveal,
    preview_enter: ContentEnter,
    preview: PreviewState,
    folder_stats_cancel: Arc<AtomicBool>,

    thumb_tx: async_channel::Sender<ThumbRequest>,
    thumbnails: HashMap<PathBuf, Arc<RenderImage>>,
    thumb_fade: HashMap<PathBuf, Tween>,
    thumb_order: VecDeque<PathBuf>,
    thumb_pending: HashSet<PathBuf>,
    thumb_failed: HashSet<PathBuf>,
    thumb_wanted: RefCell<Vec<PathBuf>>,

    list_state: ListState,
    grid_state: ListState,
    sidebar_scroll: ScrollHandle,
    mounts_scroll: ScrollHandle,
    bookmarks_scroll: ScrollHandle,
    browse_scroll: ScrollHandle,
    breadcrumb_scroll: ScrollHandle,
    screens: Entity<Screens>,

    context_menu: Overlay<ContextMenu>,
    sheet: Overlay<Sheet>,
    sheet_input: Entity<TextInput>,
    sheet_error: Option<SharedString>,
    transfer: Option<Entity<Transfer>>,
    notice: Notice<(SharedString, bool)>,
    notice_seq: u64,

    _settings: Task<()>,
    _thumbs: Task<()>,
    _load: Task<()>,
    _load_timer: Task<()>,
    watched_dirs: Vec<PathBuf>,
    _watch: Task<()>,
    _search: Task<()>,
    _places: Task<()>,
    _folder_stats: Task<()>,
    _notice_timer: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for Files {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Files {
    pub fn new(initial: OpenKind, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let look = Look::load();
        let font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
        let prefs = Preferences::load();
        let home = home_dir();

        let search_input = cx.new(|cx| {
            let mut input = TextInput::new(tr("Search files"), &look, 1, cx);
            input.set_text_size(15.0, cx);
            input
        });
        let path_input = cx.new(|cx| {
            let mut input = TextInput::new(tr("Enter path"), &look, 1, cx);
            input.set_text_size(14.0, cx);
            input
        });
        let sheet_input = cx.new(|cx| {
            let mut input = TextInput::new(tr("Name"), &look, 1, cx);
            input.set_text_size(15.0, cx);
            input
        });

        let mut subscriptions = vec![
            cx.observe(&search_input, |this, _, cx| this.on_search_changed(cx)),
            cx.observe(&sheet_input, |this, _, cx| {
                if this.sheet_error.is_some() {
                    this.sheet_error = None;
                }
                cx.notify();
            }),
            cx.subscribe_in(&path_input, window, |this, _, _: &Submitted, window, cx| {
                this.submit_path_edit(window, cx);
            }),
            cx.subscribe_in(&sheet_input, window, |this, _, _: &Submitted, window, cx| {
                this.submit_sheet_input(window, cx);
            }),
        ];

        if window.handle_keyboard_inset() {
            subscriptions.push(cx.observe_keyboard_inset(window, |this, window, cx| {
                this.keyboard_moved(window.keyboard_inset(), window, cx);
            }));
        }
        let (status_top, insets) =
            denial_look_gpui::under_status_bar(window, cx, |this: &mut Self| &mut this.status_top);
        subscriptions.extend(insets);
        subscriptions.push(cx.observe_window_visibility(window, |this, visibility, _, cx| {
            if visibility == WindowVisibility::Visible {
                this.load_location(true, cx);
                this.refresh_places(cx);
            }
        }));

        let (start_folder, pending_select, pending_inspect) =
            resolve_open_target(initial, &home).unwrap_or_else(|| (home.clone(), Vec::new(), false));

        let (thumb_tx, thumb_rx) = thumbs::spawn();
        let viewport = window.viewport_size();
        let vw = f32::from(viewport.width);
        let vh = f32::from(viewport.height);
        let wide = vw >= WIDE_MIN_WIDTH;
        let start_crumbs = breadcrumbs(&start_folder, &home);
        let keyboard = Keyboard {
            from: 0.0,
            to: 0.0,
            motion: look.tween(0),
        };

        let tab_indicator = Indicator::new(MobileTab::Files.index(), &look);
        let places_indicator = Indicator::new(0, &look);
        let launch = Launch::start(&look, 4);

        let mut view = Self {
            look: Rc::new(look),
            font,
            focus_handle: cx.focus_handle(),
            wide,
            viewport_width: vw,
            viewport_height: vh,
            content_width: if wide { (vw - SIDEBAR_WIDTH).max(260.0) } else { vw },
            status_top,
            gesture_zone: 0.0,
            keyboard,

            home: home.clone(),
            location: Location::Folder(start_folder.clone()),
            history_back: Vec::new(),
            history_forward: Vec::new(),
            places: Vec::new(),
            mounts: Vec::new(),
            trash_count: 0,
            volume: None,
            breadcrumbs: start_crumbs,
            mobile_tab: MobileTab::Files,
            tab_indicator,
            tab_bar_reveal: Reveal::shown(),
            selection_reveal: Reveal::hidden(),
            banner_enter: ContentEnter::default(),
            top_fade: None,
            places_indicator,
            places_highlight: Reveal::hidden(),
            launch,
            content_enter: ContentEnter::default(),
            pending_nav: None,
            moving: None,

            entries: Vec::new(),
            shown: Vec::new(),
            loading: true,
            loading_indicator: false,
            loading_since: None,
            error: None,
            grid_columns: Self::grid_columns_for(if wide { vw - SIDEBAR_WIDTH } else { vw }),
            status_primary: SharedString::default(),
            status_secondary: SharedString::default(),

            selected: HashSet::new(),
            focused_index: None,
            selection_mode: false,
            pending_select,
            pending_inspect,
            last_click_path: None,
            item_bounds: Rc::new(RefCell::new(HashMap::new())),
            drop_targets: Rc::new(RefCell::new(Vec::new())),
            viewport_bounds: Rc::new(Cell::new(Bounds::default())),
            drag: None,
            suppress_click: false,

            searching: false,
            search_input,
            search_query: String::new(),
            search_hits: Vec::new(),
            search_shown: Vec::new(),
            search_busy: false,
            search_cancel: Arc::new(AtomicBool::new(false)),

            editing_path: false,
            path_input,

            prefs,
            clipboard: None,

            inspector_reveal: Reveal::hidden(),
            preview_enter: ContentEnter::default(),
            preview: PreviewState::default(),
            folder_stats_cancel: Arc::new(AtomicBool::new(false)),

            thumb_tx,
            thumbnails: HashMap::new(),
            thumb_fade: HashMap::new(),
            thumb_order: VecDeque::new(),
            thumb_pending: HashSet::new(),
            thumb_failed: HashSet::new(),
            thumb_wanted: RefCell::new(Vec::new()),

            list_state: list_state(0),
            grid_state: list_state(0),
            sidebar_scroll: ScrollHandle::new(),
            mounts_scroll: ScrollHandle::new(),
            bookmarks_scroll: ScrollHandle::new(),
            browse_scroll: ScrollHandle::new(),
            breadcrumb_scroll: ScrollHandle::new(),
            screens: {
                let entity = cx.entity();
                cx.new(|cx| {
                    cx.observe(&entity, |_, _, cx| cx.notify()).detach();
                    Screens {
                        files: entity.downgrade(),
                    }
                })
            },

            context_menu: Overlay::default(),
            sheet: Overlay::default(),
            sheet_input,
            sheet_error: None,
            transfer: None,
            notice: Notice::default(),
            notice_seq: 0,

            _settings: cx.spawn(async move |this, cx| Self::follow_settings(this, cx).await),
            _thumbs: cx.spawn(async move |this, cx| Self::follow_thumbs(this, thumb_rx, cx).await),
            _load: Task::ready(()),
            _load_timer: Task::ready(()),
            watched_dirs: Vec::new(),
            _watch: Task::ready(()),
            _search: Task::ready(()),
            _places: Task::ready(()),
            _folder_stats: Task::ready(()),
            _notice_timer: Task::ready(()),
            _subscriptions: subscriptions,
        };

        view.refresh_places(cx);
        view.load_location(false, cx);
        view
    }

    async fn follow_settings(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        let mut watch = match SettingsWatch::new() {
            Ok(watch) => watch,
            Err(error) => return eprintln!("files: following Denial's settings: {error}"),
        };
        loop {
            if let Err(error) = watch.changed().await {
                return eprintln!("files: following Denial's settings: {error}");
            }
            let look = cx.background_spawn(async { Look::load() }).await;
            let ok = this.update(cx, |view, cx| {
                let now = Instant::now();
                view.font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
                view.search_input.update(cx, |i, cx| i.restyle(&look, cx));
                view.path_input.update(cx, |i, cx| i.restyle(&look, cx));
                view.sheet_input.update(cx, |i, cx| i.restyle(&look, cx));
                view.tab_indicator.restyle(&look, now);
                view.places_indicator.restyle(&look, now);
                view.look = Rc::new(look);
                if let Some(transfer) = &view.transfer {
                    let look = view.look.clone();
                    transfer.update(cx, |t, cx| {
                        t.restyle(look, now);
                        cx.notify();
                    });
                }
                cx.notify();
            });
            if ok.is_err() {
                return;
            }
        }
    }

    async fn follow_thumbs(
        this: WeakEntity<Self>,
        rx: async_channel::Receiver<ThumbLoaded>,
        cx: &mut AsyncApp,
    ) {
        while let Ok(event) = rx.recv().await {
            let ok = this.update(cx, |view, cx| match event {
                ThumbLoaded::Thumbnail(path, image) => {
                    view.thumb_pending.remove(&path);
                    let fade = view.look.tween(140);
                    view.thumb_fade.insert(path.clone(), fade);
                    view.insert_thumbnail(path, image);
                    cx.notify();
                }
                ThumbLoaded::ThumbnailFailed(path) => {
                    view.thumb_pending.remove(&path);
                    view.thumb_failed.insert(path);
                }
                ThumbLoaded::Preview {
                    path,
                    image,
                    width,
                    height,
                } => {
                    if view.preview.path() == Some(&path) {
                        view.preview.image = Some((image, width, height));
                        view.preview.image_loading = false;
                        view.preview.media_fade = Some(view.look.tween(160));
                        cx.notify();
                    }
                }
                ThumbLoaded::PreviewFailed(path) => {
                    if view.preview.path() == Some(&path) {
                        view.preview.image_loading = false;
                        cx.notify();
                    }
                }
                ThumbLoaded::Text {
                    path,
                    text,
                    truncated,
                } => {
                    if view.preview.path() == Some(&path) {
                        view.preview.text = Some((text.into(), truncated));
                        view.preview.text_loading = false;
                        view.preview.media_fade = Some(view.look.tween(160));
                        cx.notify();
                    }
                }
                ThumbLoaded::TextFailed(path) => {
                    if view.preview.path() == Some(&path) {
                        view.preview.text_loading = false;
                        cx.notify();
                    }
                }
            });
            if ok.is_err() {
                return;
            }
        }
    }

    fn insert_thumbnail(&mut self, path: PathBuf, image: Arc<RenderImage>) {
        if self.thumbnails.insert(path.clone(), image).is_none() {
            self.thumb_order.push_back(path);
            while self.thumb_order.len() > MAX_RAM_THUMBS {
                if let Some(oldest) = self.thumb_order.pop_front() {
                    self.thumbnails.remove(&oldest);
                }
            }
        }
    }

    pub(super) fn flush_thumbs(&mut self) {
        let wanted: Vec<PathBuf> = self.thumb_wanted.borrow_mut().drain(..).collect();
        for path in wanted {
            if !self.thumbnails.contains_key(&path)
                && !self.thumb_failed.contains(&path)
                && self.thumb_pending.insert(path.clone())
            {
                let _ = self.thumb_tx.try_send(ThumbRequest::Thumbnail(path));
            }
        }
    }

    fn keyboard_moved(
        &mut self,
        inset: KeyboardInset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        let current = self.keyboard.height(now);
        let to = f32::from(inset.height);
        if to == 0.0 && current > 0.0 && self.is_typing(window, cx) {
            window.focus(&self.focus_handle, cx);
        }
        self.keyboard = Keyboard {
            from: current,
            to,
            motion: self.look.tween(inset.duration.as_millis() as u64),
        };
        cx.notify();
    }

    fn is_typing(&self, window: &Window, cx: &App) -> bool {
        self.search_input.read(cx).focus_handle(cx).is_focused(window)
            || self.path_input.read(cx).focus_handle(cx).is_focused(window)
            || self.sheet_input.read(cx).focus_handle(cx).is_focused(window)
    }

    pub fn open_external(
        &mut self,
        kind: OpenKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.context_menu.close_with(100, &self.look);
        if self.sheet.is_open() {
            self.sheet.close(&self.look);
            self.sheet_error = None;
        }
        self.editing_path = false;
        self.last_click_path = None;
        window.focus(&self.focus_handle, cx);

        let Some((folder, targets, inspect)) = resolve_open_target(kind, &self.home) else {
            cx.notify();
            return;
        };

        if !self.wide {
            self.mobile_tab = MobileTab::Files;
            self.tab_indicator.set(MobileTab::Files.index(), Instant::now());
        }

        let target_location = Location::Folder(folder);
        if self.location == target_location && !self.searching {
            if targets.is_empty() {
                cx.notify();
                return;
            }
            let all_loaded = targets
                .iter()
                .all(|target| self.entries.iter().any(|entry| entry.path == *target));
            if all_loaded && self.apply_selection_and_reveal(&targets, inspect, cx) {
                cx.notify();
            } else {
                // Reload first so a newly downloaded or created file is picked up
                // and then selected, focused, and scrolled into view.
                self.pending_select = targets;
                self.pending_inspect = inspect;
                self.load_location(true, cx);
            }
            return;
        }

        self.pending_select = targets;
        self.pending_inspect = inspect;
        self.navigate(target_location, cx);
    }

    fn reveal_shown_index(&self, shown_ix: usize) {
        let has_mobile_crumbs =
            !self.wide && !self.searching && matches!(self.location, Location::Folder(_));
        let extra = usize::from(has_mobile_crumbs);
        match self.prefs.view_mode {
            ViewMode::List => self.list_state.scroll_to_reveal_item(shown_ix + extra),
            ViewMode::Grid => {
                let row = shown_ix / self.grid_columns.max(2);
                self.grid_state.scroll_to_reveal_item(row + extra);
            }
        }
    }

    fn apply_selection_and_reveal(
        &mut self,
        targets: &[PathBuf],
        inspect: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut matched: Vec<Entry> = Vec::new();
        for target in targets {
            if let Some(entry) = self.entries.iter().find(|entry| entry.path == *target) {
                matched.push(entry.clone());
            }
        }
        if matched.is_empty() {
            return false;
        }
        // If another app explicitly asks to reveal a hidden file, show hidden
        // entries so the target is visible and can be focused.
        if !self.prefs.show_hidden && matched.iter().any(|entry| entry.hidden) {
            self.prefs.show_hidden = true;
            self.restock(false);
        }
        self.selected.clear();
        for entry in &matched {
            self.selected.insert(entry.path.clone());
        }
        let first = matched[0].clone();
        self.focused_index = self
            .shown
            .iter()
            .position(|&ix| self.entries[ix].path == first.path);
        if let Some(idx) = self.focused_index {
            self.reveal_shown_index(idx);
        }
        self.restock_status();
        if inspect {
            self.inspect_entry(first, cx);
        } else if self.inspector_reveal.is_shown() {
            self.load_preview(first, cx);
        }
        true
    }

    pub(super) fn active_place_index(&self) -> Option<usize> {
        if let Some(ix) = self
            .places
            .iter()
            .position(|p| self.location == Location::Folder(p.path.clone()))
        {
            return Some(ix);
        }
        match self.location {
            Location::Recent => Some(self.places.len()),
            Location::Trash => Some(self.places.len() + 1),
            Location::Folder(_) => None,
        }
    }

    fn sync_places_indicator(&mut self, jump: bool) {
        let now = Instant::now();
        if let Some(idx) = self.active_place_index() {
            if jump || !self.places_highlight.visible(now) {
                self.places_indicator.jump(idx);
            } else {
                self.places_indicator.set(idx, now);
            }
            if jump {
                self.places_highlight.jump(true);
            } else {
                self.places_highlight.set(true, &self.look);
            }
        } else if jump {
            self.places_highlight.jump(false);
        } else {
            self.places_highlight.set(false, &self.look);
        }
    }

    fn refresh_places(&mut self, cx: &mut Context<Self>) {
        let home = self.home.clone();
        self._places = cx.spawn(async move |this, cx| {
            let (places, mounts, trash) = cx
                .background_spawn(async move {
                    (user_places(&home), mounts(&home), ops::trash_count())
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let first_load = view.places.is_empty();
                view.places = places;
                view.mounts = mounts;
                view.trash_count = trash;
                view.sync_places_indicator(first_load);
                cx.notify();
            });
        });
    }

    pub(super) fn navigate(&mut self, target: Location, cx: &mut Context<Self>) {
        if self.location == target && !self.searching {
            return;
        }
        let dir = match (&self.location, &target) {
            (Location::Folder(cur), Location::Folder(next))
                if next.starts_with(cur) && next != cur =>
            {
                NavDir::Deeper
            }
            (Location::Folder(cur), Location::Folder(next))
                if cur.starts_with(next) && next != cur =>
            {
                NavDir::Shallower
            }
            _ => NavDir::Switch,
        };
        self.pending_nav = Some(dir);
        let previous = std::mem::replace(&mut self.location, target);
        if previous != self.location {
            self.history_back.push(previous);
            if self.history_back.len() > 64 {
                self.history_back.remove(0);
            }
            self.history_forward.clear();
        }
        self.after_location_change(cx);
    }

    pub(super) fn open_from_sidebar(&mut self, target: Location, cx: &mut Context<Self>) {
        if !self.wide {
            let next_tab = match target {
                Location::Recent => MobileTab::Recent,
                Location::Folder(_) | Location::Trash => MobileTab::Files,
            };
            if self.mobile_tab != next_tab {
                let from = self.mobile_tab.index();
                let to = next_tab.index();
                let leaving = self.mobile_tab;
                let leaving_title = self.mobile_tab_title(leaving);
                self.mobile_tab = next_tab;
                self.tab_indicator.set(to, Instant::now());
                self.moving = Some(TabMove {
                    from,
                    to,
                    leaving,
                    leaving_title,
                    leaving_files: None,
                    clock: self.look.tween(motion::SLIDE),
                });
            }
        }
        self.navigate(target, cx);
    }

    fn sync_selection_chrome(&mut self) {
        self.tab_bar_reveal.set(!self.selection_mode, &self.look);
        self.selection_reveal.set(self.selection_mode, &self.look);
    }

    fn trigger_top_fade(&mut self) {
        if !self.look.reduced_motion() {
            self.top_fade = Some(self.look.tween(motion::GROUP_FADE));
        }
    }

    fn after_location_change(&mut self, cx: &mut Context<Self>) {
        let was_special_top = self.searching || self.editing_path || self.selection_mode;
        self.cancel_search_internal(cx);
        self.editing_path = false;
        self.selected.clear();
        self.focused_index = None;
        self.last_click_path = None;
        self.selection_mode = false;
        self.sync_selection_chrome();
        if was_special_top {
            self.trigger_top_fade();
        }
        self.error = None;
        self.breadcrumbs = match &self.location {
            Location::Folder(path) => breadcrumbs(path, &self.home),
            Location::Recent | Location::Trash => Vec::new(),
        };
        self.sync_places_indicator(false);
        let _ = self.thumb_tx.try_send(ThumbRequest::ClearThumbnails);
        self.thumb_pending.clear();
        self.load_location(false, cx);
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        self.refresh_places(cx);
        self.load_location(true, cx);
    }

    fn load_location(&mut self, keep_existing: bool, cx: &mut Context<Self>) {
        let location = self.location.clone();
        let home = self.home.clone();
        self.loading = true;
        self.loading_indicator = false;
        self.error = None;

        // Only surface the subtle top-bar spinner if reading takes past 150 ms
        // so fast folder switches feel instant with zero flicker.
        let delayed_loc = location.clone();
        self._load_timer = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.loading && view.location == delayed_loc {
                    view.loading_indicator = true;
                    view.loading_since = Some(Instant::now());
                    cx.notify();
                }
            });
        });

        // Keep inotify watches aligned with the active folder, Trash, Recent, or Browse view.
        self.sync_watcher(cx);

        self._load = cx.spawn(async move |this, cx| {
            let loc = location.clone();
            let result = cx
                .background_spawn(async move {
                    let volume = loc.folder().and_then(volume_info);
                    let entries = match &loc {
                        Location::Folder(path) => ops::read_directory(path),
                        Location::Recent => Ok(ops::read_recent(&home)),
                        Location::Trash => Ok(ops::read_trash(&home)),
                    };
                    (entries, volume)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.location != location {
                    return;
                }
                view.loading = false;
                view.loading_indicator = false;
                view._load_timer = Task::ready(());
                view.volume = result.1;
                match result.0 {
                    Ok(entries) => {
                        let had_trash_banner =
                            view.location == Location::Trash && !view.entries.is_empty();
                        // Clear cached/failed thumbnails for files whose size or mtime changed
                        // (e.g. a file first noticed mid-write via IN_CREATE, finished on IN_CLOSE_WRITE).
                        let prev_meta: HashMap<&PathBuf, (u64, i64)> = view
                            .entries
                            .iter()
                            .map(|e| (&e.path, (e.size, e.modified_secs)))
                            .collect();
                        let mut changed_paths = Vec::new();
                        for entry in &entries {
                            let changed = match prev_meta.get(&entry.path) {
                                Some(&(sz, mt)) => sz != entry.size || mt != entry.modified_secs,
                                None => true,
                            };
                            if changed {
                                changed_paths.push(entry.path.clone());
                            }
                        }
                        for path in changed_paths {
                            view.thumbnails.remove(&path);
                            view.thumb_failed.remove(&path);
                            view.thumb_pending.remove(&path);
                        }
                        view.entries = entries;
                        view.error = None;
                        view.restock(!keep_existing);
                        if !keep_existing {
                            if view.moving.is_none() {
                                match view.pending_nav.take() {
                                    Some(NavDir::Deeper) => {
                                        view.content_enter.slide(1.0, 22.0, 180, &view.look)
                                    }
                                    Some(NavDir::Shallower) => {
                                        view.content_enter.slide(-1.0, 22.0, 180, &view.look)
                                    }
                                    Some(NavDir::Switch) => view.content_enter.rise(&view.look),
                                    None => {}
                                }
                            } else {
                                view.pending_nav = None;
                            }
                        }
                        if view.location == Location::Trash
                            && !view.entries.is_empty()
                            && !had_trash_banner
                        {
                            view.banner_enter.rise(&view.look);
                        }
                        let pending = std::mem::take(&mut view.pending_select);
                        let inspect = std::mem::take(&mut view.pending_inspect);
                        if !pending.is_empty()
                            && view.apply_selection_and_reveal(&pending, inspect, cx)
                        {
                            // Selection, focus, scroll reveal and status updated.
                        } else {
                            let existing: HashSet<&PathBuf> =
                                view.entries.iter().map(|e| &e.path).collect();
                            view.selected.retain(|p| existing.contains(p));
                            let focus_valid = view
                                .focused_index
                                .and_then(|idx| view.shown.get(idx))
                                .and_then(|&entry_ix| view.entries.get(entry_ix))
                                .is_some_and(|entry| view.selected.contains(&entry.path));
                            if !focus_valid {
                                view.focused_index = view
                                    .shown
                                    .iter()
                                    .position(|&ix| view.selected.contains(&view.entries[ix].path));
                            }
                            view.restock_status();
                        }
                    }
                    Err(error) => {
                        view.entries.clear();
                        view.shown.clear();
                        view.error = Some(error.into());
                        view.sync_list_counts(true);
                        view.restock_status();
                    }
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn desired_watch_dirs(&self) -> Vec<PathBuf> {
        if !self.wide && self.mobile_tab == MobileTab::Browse {
            return ops::browse_watch_dirs(&self.home);
        }
        let mut dirs = match &self.location {
            Location::Folder(path) => vec![path.clone()],
            Location::Trash => {
                let mut out = Vec::new();
                if let Some(root) = ops::trash_root() {
                    let files = root.join("files");
                    if files.is_dir() {
                        out.push(files);
                    } else if root.is_dir() {
                        out.push(root);
                    }
                }
                out
            }
            Location::Recent => ops::recent_watch_dirs(&self.home),
        };
        dirs.retain(|dir| dir.is_dir());
        dirs.sort();
        dirs.dedup();
        dirs
    }

    fn sync_watcher(&mut self, cx: &mut Context<Self>) {
        let dirs = self.desired_watch_dirs();
        if dirs == self.watched_dirs {
            return;
        }
        self.watched_dirs = dirs.clone();
        if dirs.is_empty() {
            self._watch = Task::ready(());
            return;
        }
        self._watch = cx.spawn(async move |this, cx| {
            let mut watch = match FolderWatch::new(&dirs) {
                Ok(w) => w,
                Err(_) => return,
            };
            while watch.changed().await.is_ok() {
                let updated = this.update(cx, |view, cx| {
                    view.load_location(true, cx);
                    view.refresh_places(cx);
                });
                if updated.is_err() {
                    return;
                }
            }
        });
    }

    /// Recomputes `shown` (filtered + sorted), virtual list counts, and status
    /// summary. Called ONLY when data, sort, hidden toggle, or view changes.
    fn restock(&mut self, reset_scroll: bool) {
        let preserve_order = matches!(self.location, Location::Recent | Location::Trash);
        let mut shown: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| preserve_order || self.prefs.show_hidden || !e.hidden)
            .map(|(ix, _)| ix)
            .collect();
        if !preserve_order {
            sort_indices(&self.entries, &mut shown, self.prefs.sort);
        }
        self.shown = shown;
        self.sync_list_counts(reset_scroll);
        self.restock_status();
    }

    fn restock_search(&mut self) {
        let mut shown: Vec<usize> = (0..self.search_hits.len()).collect();
        sort_indices(&self.search_hits, &mut shown, self.prefs.sort);
        self.search_shown = shown;
        self.sync_list_counts(true);
        self.restock_status();
    }

    fn sync_list_counts(&self, reset_scroll: bool) {
        let count = self.active_shown().len();
        let has_mobile_crumbs =
            !self.wide && !self.searching && matches!(self.location, Location::Folder(_));
        let extra = usize::from(has_mobile_crumbs);
        let list_count = count + extra;
        let grid_count = grid_rows(count, self.grid_columns.max(2)) + extra;
        let list_height = self.list_row_height();
        let grid_height = self.grid_row_height();
        if reset_scroll {
            self.list_state
                .reset_with_uniform_height(list_count, px(list_height));
            self.grid_state
                .reset_with_uniform_height(grid_count, px(grid_height));
        } else {
            keep_count_of(&self.list_state, list_count, list_height);
            keep_count_of(&self.grid_state, grid_count, grid_height);
        }
    }

    fn restock_status(&mut self) {
        let entries = self.active_entries();
        let shown = self.active_shown();
        if !self.selected.is_empty() {
            let mut bytes = 0u64;
            let mut count = 0usize;
            for &ix in shown {
                let e = &entries[ix];
                if self.selected.contains(&e.path) {
                    count += 1;
                    bytes = bytes.saturating_add(e.size);
                }
            }
            self.status_primary =
                fill("{count} selected", &[("count", &count.to_string())]).into();
            self.status_secondary = if bytes > 0 {
                format_size(bytes).into()
            } else {
                SharedString::default()
            };
        } else {
            let total_bytes: u64 = shown.iter().map(|&ix| entries[ix].size).sum();
            self.status_primary =
                fill("{count} items", &[("count", &shown.len().to_string())]).into();
            self.status_secondary = if total_bytes > 0 {
                format_size(total_bytes).into()
            } else {
                SharedString::default()
            };
        }
    }

    pub(super) fn active_entries(&self) -> &[Entry] {
        if self.searching {
            &self.search_hits
        } else {
            &self.entries
        }
    }

    pub(super) fn active_shown(&self) -> &[usize] {
        if self.searching {
            &self.search_shown
        } else {
            &self.shown
        }
    }

    pub(super) fn is_cut(&self, path: &Path) -> bool {
        matches!(&self.clipboard, Some(FileClipboard::Cut(paths)) if paths.iter().any(|p| p == path))
    }

    pub(super) fn is_dragging(&self, path: &Path) -> bool {
        matches!(
            &self.drag,
            Some(PointerDrag::Move(drag)) if drag.active && drag.paths.iter().any(|p| p == path)
        )
    }

    pub(super) fn is_drop_hover(&self, target: &DropTarget) -> bool {
        matches!(
            &self.drag,
            Some(PointerDrag::Move(drag)) if drag.active && drag.hover.as_ref() == Some(target)
        )
    }

    pub(super) fn selected_paths(&self) -> Vec<PathBuf> {
        let entries = self.active_entries();
        self.active_shown()
            .iter()
            .filter_map(|&ix| {
                let path = &entries[ix].path;
                self.selected.contains(path).then(|| path.clone())
            })
            .collect()
    }

    // --- Navigation & Tabs ---

    pub(super) fn go_history_back(&mut self, cx: &mut Context<Self>) {
        let Some(prev) = self.history_back.pop() else {
            return;
        };
        self.pending_nav = Some(NavDir::Shallower);
        let current = std::mem::replace(&mut self.location, prev);
        self.history_forward.push(current);
        self.after_location_change(cx);
    }

    pub(super) fn go_history_forward(&mut self, cx: &mut Context<Self>) {
        let Some(next) = self.history_forward.pop() else {
            return;
        };
        self.pending_nav = Some(NavDir::Deeper);
        let current = std::mem::replace(&mut self.location, next);
        self.history_back.push(current);
        self.after_location_change(cx);
    }

    pub(super) fn go_up(&mut self, cx: &mut Context<Self>) {
        let Some(parent) = self.location.folder().and_then(Path::parent) else {
            return;
        };
        self.navigate(Location::Folder(parent.to_path_buf()), cx);
    }

    pub(super) fn go_back_or_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.history_back.is_empty() {
            self.go_history_back(cx);
        } else if self.location.folder().and_then(Path::parent).is_some() {
            self.go_up(cx);
        } else {
            window.remove_window();
        }
    }

    pub(super) fn mobile_tab_title(&self, tab: MobileTab) -> SharedString {
        match tab {
            MobileTab::Browse => tr("Files").into(),
            MobileTab::Recent => tr("Recent").into(),
            MobileTab::Files => self.location.title(&self.home),
        }
    }

    pub(super) fn switch_mobile_tab(&mut self, tab: MobileTab, cx: &mut Context<Self>) {
        if self.mobile_tab == tab {
            return;
        }
        let from = self.mobile_tab.index();
        let to = tab.index();
        let leaving = self.mobile_tab;
        let leaving_title = self.mobile_tab_title(leaving);
        let leaving_files = matches!(
            (leaving, tab),
            (MobileTab::Files, MobileTab::Recent) | (MobileTab::Recent, MobileTab::Files)
        )
        .then(|| {
            let old_list = std::mem::replace(&mut self.list_state, list_state(0));
            let old_grid = std::mem::replace(&mut self.grid_state, list_state(0));
            LeavingFiles {
                entries: self.entries.clone(),
                shown: self.shown.clone(),
                view_mode: self.prefs.view_mode,
                location: self.location.clone(),
                breadcrumbs: self.breadcrumbs.clone(),
                list_state: old_list,
                grid_state: old_grid,
            }
        });
        self.mobile_tab = tab;
        self.tab_indicator.set(to, Instant::now());
        self.moving = Some(TabMove {
            from,
            to,
            leaving,
            leaving_title,
            leaving_files,
            clock: self.look.tween(motion::SLIDE),
        });
        if tab == MobileTab::Recent && self.location != Location::Recent {
            self.navigate(Location::Recent, cx);
        } else if tab == MobileTab::Files && self.location == Location::Recent {
            let folder = self
                .history_back
                .iter()
                .rev()
                .find_map(|loc| loc.folder().map(PathBuf::from))
                .unwrap_or_else(|| self.home.clone());
            self.navigate(Location::Folder(folder), cx);
        } else if tab == MobileTab::Browse {
            self.refresh_places(cx);
            self.sync_watcher(cx);
        } else {
            self.sync_watcher(cx);
        }
        cx.notify();
    }

    // --- Selection & Entry Interaction ---

    pub(super) fn click_entry(
        &mut self,
        shown_ix: usize,
        entry: Entry,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.finish_active_drag(cx) {
            return;
        }
        if std::mem::take(&mut self.suppress_click) {
            return;
        }
        self.drag = None;
        self.context_menu.close_with(100, &self.look);
        window.focus(&self.focus_handle, cx);
        let touch = matches!(event, ClickEvent::Touch(_));
        if !touch && !self.selection_mode {
            let mods = event.modifiers();
            let same_entry = self.last_click_path.as_deref() == Some(entry.path.as_path());
            if mods.control {
                if !self.selected.remove(&entry.path) {
                    self.selected.insert(entry.path.clone());
                }
                self.focused_index = Some(shown_ix);
            } else if mods.shift
                && let Some(anchor) = self.focused_index
            {
                let (lo, hi) = if anchor <= shown_ix {
                    (anchor, shown_ix)
                } else {
                    (shown_ix, anchor)
                };
                let entries = self.active_entries();
                let range_paths: Vec<PathBuf> = self.active_shown()[lo..=hi]
                    .iter()
                    .map(|&entry_ix| entries[entry_ix].path.clone())
                    .collect();
                self.selected.clear();
                self.selected.extend(range_paths);
            } else {
                self.selected.clear();
                self.selected.insert(entry.path.clone());
                self.focused_index = Some(shown_ix);
            }
            self.restock_status();
            if self.inspector_reveal.is_shown() {
                self.load_preview(entry.clone(), cx);
            }
            if event.click_count() >= 2 && same_entry && !mods.control && !mods.shift {
                self.last_click_path = None;
                self.open_entry(entry, window, cx);
            } else {
                self.last_click_path = Some(entry.path.clone());
                cx.notify();
            }
        } else if self.selection_mode {
            if !self.selected.remove(&entry.path) {
                self.selected.insert(entry.path.clone());
            }
            self.restock_status();
            cx.notify();
        } else {
            self.open_entry(entry, window, cx);
        }
    }

    pub(super) fn open_entry(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        if self.location == Location::Trash {
            self.open_sheet(Sheet::Actions(entry), cx);
            return;
        }
        if entry.is_dir {
            self.navigate(Location::Folder(entry.path), cx);
            return;
        }
        let fallback_entry = entry.clone();
        let path = entry.path;
        let token_rx = window.request_activation_token();
        cx.spawn(async move |this, cx| {
            let token = match token_rx {
                Some(rx) => futures_lite::future::or(
                    async move { rx.await.ok() },
                    async {
                        cx.background_executor()
                            .timer(Duration::from_millis(150))
                            .await;
                        None
                    },
                )
                .await,
                None => None,
            };
            let result = cx
                .background_spawn(async move { ops::open_path(&path, token.as_deref()) })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |view, cx| {
                    let previewable = fallback_entry.can_thumbnail()
                        || crate::model::is_text_previewable(
                            fallback_entry.kind,
                            &fallback_entry.ext,
                            &fallback_entry.name,
                        );
                    if previewable {
                        view.inspect_entry(fallback_entry, cx);
                    } else {
                        view.show_notice(error, true, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn open_item_menu(
        &mut self,
        entry: Entry,
        position: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        self.drag = None;
        self.last_click_path = None;
        if !self.selected.contains(&entry.path) {
            self.selected.clear();
            self.selected.insert(entry.path.clone());
            self.focused_index = self
                .active_shown()
                .iter()
                .position(|&ix| self.active_entries()[ix].path == entry.path);
            self.restock_status();
        }
        if (self.wide || self.status_top == 0.0)
            && let Some(pos) = position
        {
            self.sheet.close(&self.look);
            self.context_menu.open_with(
                ContextMenu {
                    position: pos,
                    target: ContextTarget::Item(Box::new(entry)),
                },
                140,
                &self.look,
            );
            cx.notify();
        } else {
            self.context_menu.close_with(100, &self.look);
            self.open_sheet(Sheet::Actions(entry), cx);
        }
    }

    pub(super) fn open_empty_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if (!self.wide && self.status_top > 0.0) || self.sheet.is_open() || self.transfer.is_some()
        {
            return;
        }
        window.focus(&self.focus_handle, cx);
        self.drag = None;
        self.last_click_path = None;
        self.context_menu.open_with(
            ContextMenu {
                position,
                target: ContextTarget::EmptySpace,
            },
            140,
            &self.look,
        );
        cx.notify();
    }

    pub(super) fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.context_menu.is_open() {
            self.context_menu.close_with(100, &self.look);
            cx.notify();
        }
    }

    pub(super) fn enter_selection_mode(&mut self, initial: Option<PathBuf>, cx: &mut Context<Self>) {
        let was_sel = self.selection_mode;
        self.selection_mode = true;
        if let Some(path) = initial {
            self.selected.insert(path);
        }
        self.sync_selection_chrome();
        if !was_sel {
            self.trigger_top_fade();
        }
        self.restock_status();
        cx.notify();
    }

    pub(super) fn clear_selection(&mut self, cx: &mut Context<Self>) {
        let was_sel = self.selection_mode;
        self.selected.clear();
        self.last_click_path = None;
        self.selection_mode = false;
        self.sync_selection_chrome();
        if was_sel {
            self.trigger_top_fade();
        }
        self.restock_status();
        cx.notify();
    }

    pub(super) fn select_all(&mut self, cx: &mut Context<Self>) {
        let entries = self.active_entries();
        let all: HashSet<PathBuf> = self
            .active_shown()
            .iter()
            .map(|&ix| entries[ix].path.clone())
            .collect();
        self.selected = all;
        self.restock_status();
        cx.notify();
    }

    // --- Search & Path Edit ---

    pub(super) fn start_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.searching {
            self.trigger_top_fade();
        }
        self.searching = true;
        self.editing_path = false;
        self.search_hits.clear();
        self.search_shown.clear();
        self.sync_list_counts(true);
        let focus = self.search_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn stop_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.searching {
            self.trigger_top_fade();
            self.content_enter.rise(&self.look);
        }
        self.cancel_search_internal(cx);
        window.focus(&self.focus_handle, cx);
        self.sync_list_counts(true);
        self.restock_status();
        cx.notify();
    }

    fn cancel_search_internal(&mut self, cx: &mut Context<Self>) {
        self.search_cancel.store(true, Ordering::Relaxed);
        self._search = Task::ready(());
        self.searching = false;
        self.search_busy = false;
        self.search_query.clear();
        self.search_hits.clear();
        self.search_shown.clear();
        self.search_input.update(cx, |i, cx| i.clear(cx));
    }

    fn on_search_changed(&mut self, cx: &mut Context<Self>) {
        if !self.searching {
            return;
        }
        let query = self.search_input.read(cx).text().trim().to_owned();
        if query == self.search_query {
            return;
        }
        self.search_query = query.clone();
        self.search_cancel.store(true, Ordering::Relaxed);
        if query.is_empty() {
            self.search_hits.clear();
            self.search_shown.clear();
            self.search_busy = false;
            self._search = Task::ready(());
            self.sync_list_counts(true);
            self.restock_status();
            cx.notify();
            return;
        }
        let Some(root) = self.location.folder().map(PathBuf::from) else {
            return;
        };
        let show_hidden = self.prefs.show_hidden;
        let cancel = Arc::new(AtomicBool::new(false));
        self.search_cancel = cancel.clone();
        self.search_busy = true;
        self.loading_since = Some(Instant::now());
        self._search = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_SETTLE).await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let q = query.clone();
            let hits = cx
                .background_spawn(async move { ops::search_recursive(&root, &q, show_hidden, &cancel) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if !view.searching || view.search_query != query {
                    return;
                }
                view.search_busy = false;
                view.search_hits = hits;
                view.restock_search();
                view.content_enter.rise(&view.look);
                cx.notify();
            });
        });
        cx.notify();
    }

    pub(super) fn start_edit_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.location.folder().unwrap_or(&self.home);
        if !self.wide {
            return self.open_go_to_path(window, cx);
        }
        let text = shown_path(folder, &self.home);
        if !self.editing_path {
            self.trigger_top_fade();
        }
        self.editing_path = true;
        self.searching = false;
        self.path_input.update(cx, |input, cx| input.set_text(text, cx));
        let focus = self.path_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn cancel_edit_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_path {
            self.trigger_top_fade();
        }
        self.editing_path = false;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn submit_path_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.path_input.read(cx).text().to_owned();
        let current = self.location.folder().unwrap_or(&self.home);
        let resolved = expand_path(&raw, &self.home, current);
        if resolved.is_dir() {
            self.editing_path = false;
            window.focus(&self.focus_handle, cx);
            self.navigate(Location::Folder(resolved), cx);
        } else {
            self.show_notice(tr("Folder does not exist"), true, cx);
        }
    }

    // --- View, Sort, Hidden, Bookmarks ---

    pub(super) fn toggle_view_mode(&mut self, cx: &mut Context<Self>) {
        self.prefs.view_mode = match self.prefs.view_mode {
            ViewMode::List => ViewMode::Grid,
            ViewMode::Grid => ViewMode::List,
        };
        self.prefs.save();
        self.sync_list_counts(false);
        self.content_enter.rise(&self.look);
        cx.notify();
    }

    pub(super) fn toggle_hidden(&mut self, cx: &mut Context<Self>) {
        self.prefs.show_hidden = !self.prefs.show_hidden;
        self.prefs.save();
        self.restock(false);
        self.content_enter.rise(&self.look);
        cx.notify();
    }

    pub(super) fn pick_sort(&mut self, field: SortField, cx: &mut Context<Self>) {
        if self.prefs.sort.field == field {
            self.prefs.sort.ascending = !self.prefs.sort.ascending;
        } else {
            self.prefs.sort.field = field;
            self.prefs.sort.ascending = !matches!(field, SortField::Modified | SortField::Size);
        }
        self.prefs.save();
        if self.searching {
            self.restock_search();
        } else {
            self.restock(false);
        }
        self.content_enter.rise(&self.look);
        cx.notify();
    }

    pub(super) fn toggle_sort_order(&mut self, cx: &mut Context<Self>) {
        self.prefs.sort.ascending = !self.prefs.sort.ascending;
        self.prefs.save();
        if self.searching {
            self.restock_search();
        } else {
            self.restock(false);
        }
        self.content_enter.rise(&self.look);
        cx.notify();
    }

    pub(super) fn toggle_folders_first(&mut self, cx: &mut Context<Self>) {
        self.prefs.sort.folders_first = !self.prefs.sort.folders_first;
        self.prefs.save();
        if self.searching {
            self.restock_search();
        } else {
            self.restock(false);
        }
        self.content_enter.rise(&self.look);
        cx.notify();
    }

    pub(super) fn add_bookmark(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.prefs.bookmarks.contains(&path) {
            self.prefs.bookmarks.push(path);
            self.prefs.save();
            self.show_notice(tr("Added to bookmarks"), false, cx);
        }
    }

    pub(super) fn remove_bookmark(&mut self, path: &Path, cx: &mut Context<Self>) {
        let before = self.prefs.bookmarks.len();
        self.prefs.bookmarks.retain(|p| p != path);
        if self.prefs.bookmarks.len() != before {
            self.prefs.save();
            self.show_notice(tr("Removed from bookmarks"), false, cx);
        }
    }

    // --- Inspector / Preview ---

    pub(super) fn toggle_inspector(&mut self, cx: &mut Context<Self>) {
        let next = !self.inspector_reveal.is_shown();
        if next {
            self.inspector_reveal.set(true, &self.look);
            if let Some(entry) = self.first_selected_entry() {
                self.load_preview(entry, cx);
            }
            cx.notify();
        } else {
            self.close_inspector(cx);
        }
    }

    pub(super) fn inspect_entry(&mut self, entry: Entry, cx: &mut Context<Self>) {
        self.inspector_reveal.set(true, &self.look);
        self.load_preview(entry, cx);
    }

    pub(super) fn close_inspector(&mut self, cx: &mut Context<Self>) {
        self.inspector_reveal.set(false, &self.look);
        self.folder_stats_cancel.store(true, Ordering::Relaxed);
        if self.look.reduced_motion() {
            self.preview.clear();
        }
        cx.notify();
    }

    pub(super) fn first_selected_entry(&self) -> Option<Entry> {
        let entries = self.active_entries();
        if let Some(idx) = self.focused_index
            && let Some(&entry_ix) = self.active_shown().get(idx)
            && self.selected.contains(&entries[entry_ix].path)
        {
            return Some(entries[entry_ix].clone());
        }
        self.active_shown()
            .iter()
            .find_map(|&ix| self.selected.contains(&entries[ix].path).then(|| entries[ix].clone()))
    }

    // --- Clipboard & Transfers ---

    pub(super) fn set_clipboard(&mut self, clip: FileClipboard, cx: &mut Context<Self>) {
        let count = clip.paths().len();
        if count == 0 {
            return;
        }
        let msg = match &clip {
            FileClipboard::Copy(_) => fill("Copied {count} items", &[("count", &count.to_string())]),
            FileClipboard::Cut(_) => fill("Ready to move {count} items", &[("count", &count.to_string())]),
        };
        // Other apps paste the files themselves. There is no text beside
        // them, which some would paste instead: "Copy path" is for that.
        let files = ExternalPaths(clip.paths().iter().cloned().collect());
        cx.write_to_clipboard(ClipboardEntry::ExternalPaths(files).into());
        let had_clip = self.clipboard.is_some();
        let was_sel = self.selection_mode;
        self.clipboard = Some(clip);
        self.selection_mode = false;
        self.sync_selection_chrome();
        if was_sel {
            self.trigger_top_fade();
        }
        if !had_clip {
            self.banner_enter.rise(&self.look);
        }
        self.show_notice(msg, false, cx);
    }

    pub(super) fn clear_clipboard(&mut self, cx: &mut Context<Self>) {
        self.clipboard = None;
        cx.notify();
    }

    pub(super) fn copy_selected(&mut self, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if !paths.is_empty() {
            self.set_clipboard(FileClipboard::Copy(paths), cx);
        }
    }

    pub(super) fn cut_selected(&mut self, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if !paths.is_empty() {
            self.set_clipboard(FileClipboard::Cut(paths), cx);
        }
    }

    pub(super) fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(dest) = self.location.folder().map(PathBuf::from) else {
            return;
        };
        let (kind, sources) = match self.clipboard.clone() {
            Some(FileClipboard::Copy(paths)) => (TransferKind::Copy, paths),
            Some(FileClipboard::Cut(paths)) => (TransferKind::Move, paths),
            None => return,
        };
        if self.start_transfer(kind, sources, Some(dest), cx) {
            self.clipboard = None;
        }
    }

    pub(super) fn trash_selected(&mut self, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        if self.location == Location::Trash {
            self.open_sheet(Sheet::ConfirmDelete(paths), cx);
        } else {
            let was_sel = self.selection_mode;
            self.selection_mode = false;
            self.sync_selection_chrome();
            if was_sel {
                self.trigger_top_fade();
            }
            self.start_transfer(TransferKind::Trash, paths, None, cx);
        }
    }

    pub(super) fn restore_selected(&mut self, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if !paths.is_empty() {
            let was_sel = self.selection_mode;
            self.selection_mode = false;
            self.sync_selection_chrome();
            if was_sel {
                self.trigger_top_fade();
            }
            self.start_transfer(TransferKind::Restore, paths, None, cx);
        }
    }

    pub(super) fn confirm_delete_selected(&mut self, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if !paths.is_empty() {
            self.open_sheet(Sheet::ConfirmDelete(paths), cx);
        }
    }

    /// Starts a transfer, and says whether it did: only one runs at a time.
    pub(super) fn start_transfer(
        &mut self,
        kind: TransferKind,
        sources: Vec<PathBuf>,
        destination: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.transfer.is_some() {
            self.show_notice(tr("Another operation is already running"), true, cx);
            return false;
        }
        let look = self.look.clone();
        let wide = self.wide;
        let entity = cx.new(|cx| Transfer::start(look, wide, kind, sources, destination, cx));
        cx.subscribe(&entity, |this, _, done: &TransferDone, cx| {
            this.transfer = None;
            if let Some(first) = done.outcome.created.first() {
                this.pending_select = vec![first.clone()];
                this.pending_inspect = false;
            }
            if done.kind == TransferKind::Delete || done.kind == TransferKind::Trash {
                this.selected.clear();
            }
            this.show_notice(
                done.outcome.summary.clone(),
                !done.outcome.ok && !done.outcome.cancelled,
                cx,
            );
            this.reload(cx);
        })
        .detach();
        self.transfer = Some(entity);
        cx.notify();
        true
    }

    // --- Modal Sheets ---

    pub(super) fn open_sheet(&mut self, sheet: Sheet, cx: &mut Context<Self>) {
        self.sheet.open(sheet, &self.look);
        self.sheet_error = None;
        cx.notify();
    }

    pub(super) fn close_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sheet.close(&self.look);
        self.sheet_error = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn open_new_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.location.folder().is_none() {
            return;
        }
        self.sheet_input.update(cx, |input, cx| {
            input.set_placeholder(tr("Folder name"), cx);
            input.clear(cx);
        });
        self.open_sheet(Sheet::NewFolder, cx);
        let focus = self.sheet_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }

    pub(super) fn open_new_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.location.folder().is_none() {
            return;
        }
        self.sheet_input.update(cx, |input, cx| {
            input.set_placeholder(tr("File name"), cx);
            input.clear(cx);
        });
        self.open_sheet(Sheet::NewFile, cx);
        let focus = self.sheet_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }

    pub(super) fn open_rename(
        &mut self,
        entry: Entry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = entry.name.to_string();
        self.sheet_input.update(cx, |input, cx| {
            input.set_placeholder(tr("New name"), cx);
            input.set_text(current, cx);
        });
        self.open_sheet(Sheet::Rename(entry), cx);
        let focus = self.sheet_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }

    pub(super) fn open_go_to_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .location
            .folder()
            .map(|p| shown_path(p, &self.home))
            .unwrap_or_else(|| "~".to_owned());
        self.sheet_input.update(cx, |input, cx| {
            input.set_placeholder(tr("Path"), cx);
            input.set_text(current, cx);
        });
        self.open_sheet(Sheet::GoToPath, cx);
        let focus = self.sheet_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }

    pub(super) fn submit_sheet_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = self.sheet.active().cloned() else {
            return;
        };
        let text = self.sheet_input.read(cx).text().to_owned();
        match sheet {
            Sheet::NewFolder => {
                let Some(folder) = self.location.folder().map(PathBuf::from) else {
                    return;
                };
                match ops::create_folder(&folder, &text) {
                    Ok(created) => {
                        self.pending_select = vec![created];
                        self.pending_inspect = false;
                        self.close_sheet(window, cx);
                        self.reload(cx);
                    }
                    Err(error) => {
                        self.sheet_error = Some(error.into());
                        cx.notify();
                    }
                }
            }
            Sheet::NewFile => {
                let Some(folder) = self.location.folder().map(PathBuf::from) else {
                    return;
                };
                match ops::create_file(&folder, &text) {
                    Ok(created) => {
                        self.pending_select = vec![created];
                        self.pending_inspect = false;
                        self.close_sheet(window, cx);
                        self.reload(cx);
                    }
                    Err(error) => {
                        self.sheet_error = Some(error.into());
                        cx.notify();
                    }
                }
            }
            Sheet::Rename(entry) => match ops::rename_entry(&entry.path, &text) {
                Ok(renamed) => {
                    self.pending_select = vec![renamed];
                    self.pending_inspect = false;
                    self.close_sheet(window, cx);
                    self.reload(cx);
                }
                Err(error) => {
                    self.sheet_error = Some(error.into());
                    cx.notify();
                }
            },
            Sheet::GoToPath => {
                let current = self.location.folder().unwrap_or(&self.home);
                let target = expand_path(&text, &self.home, current);
                if target.is_dir() {
                    self.close_sheet(window, cx);
                    self.navigate(Location::Folder(target), cx);
                } else {
                    self.sheet_error = Some(tr("Folder does not exist").into());
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    pub(super) fn open_in_terminal(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { ops::open_terminal(&folder) })
                .await;
            if let Err(error) = res {
                let _ = this.update(cx, |view, cx| view.show_notice(error, true, cx));
            }
        })
        .detach();
    }

    pub(super) fn show_notice(
        &mut self,
        text: impl Into<SharedString>,
        is_error: bool,
        cx: &mut Context<Self>,
    ) {
        self.notice_seq = self.notice_seq.wrapping_add(1);
        let seq = self.notice_seq;
        self.notice.show((text.into(), is_error), &self.look);
        self._notice_timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_DURATION).await;
            let _ = this.update(cx, |view, cx| {
                if view.notice_seq == seq {
                    view.notice.dismiss(&view.look);
                    cx.notify();
                }
            });
        });
        cx.notify();
    }

    // --- Keyboard Actions ---

    fn action_back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(transfer) = &self.transfer {
            transfer.update(cx, |t, cx| t.request_cancel(cx));
            return;
        }
        if self.context_menu.is_open() {
            return self.close_context_menu(cx);
        }
        if self.sheet.is_open() {
            return self.close_sheet(window, cx);
        }
        if !self.wide && self.inspector_reveal.is_shown() {
            return self.close_inspector(cx);
        }
        if self.editing_path {
            return self.cancel_edit_path(window, cx);
        }
        if self.searching {
            return self.stop_search(window, cx);
        }
        if self.selection_mode {
            return self.clear_selection(cx);
        }
        if !self.selected.is_empty() {
            return self.clear_selection(cx);
        }
        if !self.wide {
            if self.mobile_tab == MobileTab::Files && !self.history_back.is_empty() {
                return self.go_history_back(cx);
            }
            if self.mobile_tab == MobileTab::Files
                && self.location.folder().and_then(Path::parent).is_some()
            {
                return self.go_up(cx);
            }
            if self.mobile_tab != MobileTab::Browse {
                return self.switch_mobile_tab(MobileTab::Browse, cx);
            }
            window.remove_window();
        } else if self.inspector_reveal.is_shown() {
            self.close_inspector(cx);
        }
    }

    fn move_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.active_shown().len();
        if len == 0 {
            return;
        }
        let next = match self.focused_index {
            Some(cur) => (cur as isize + delta).clamp(0, len as isize - 1) as usize,
            None => {
                if delta >= 0 {
                    0
                } else {
                    len - 1
                }
            }
        };
        let entry = self.active_entries()[self.active_shown()[next]].clone();
        self.focused_index = Some(next);
        self.selected.clear();
        self.selected.insert(entry.path.clone());
        self.restock_status();
        // Keep focused row/tile scrolled into view.
        self.reveal_shown_index(next);
        if self.inspector_reveal.is_shown() {
            self.load_preview(entry, cx);
        } else {
            cx.notify();
        }
    }

    fn action_open_selected(
        &mut self,
        _: &OpenSelected,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(entry) = self.first_selected_entry() {
            self.open_entry(entry, window, cx);
        }
    }

    fn action_rename(&mut self, _: &RenameItem, window: &mut Window, cx: &mut Context<Self>) {
        if self.location == Location::Trash {
            return;
        }
        if let Some(entry) = self.first_selected_entry() {
            self.open_rename(entry, window, cx);
        }
    }

    fn action_preview(&mut self, _: &PreviewItem, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.first_selected_entry() {
            if self.inspector_reveal.is_shown() && self.preview.path() == Some(&entry.path) {
                self.close_inspector(cx);
            } else {
                self.inspect_entry(entry, cx);
            }
        } else {
            self.toggle_inspector(cx);
        }
    }
}

/// Cached view holding the main file browser screens underneath floating chrome,
/// sheets, and transfer overlays (Rule 4 of `denial-apps/AGENTS.md`).
struct Screens {
    files: WeakEntity<Files>,
}

impl gpui::Render for Screens {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.files
            .update(cx, |files, cx| files.render_screens(window, cx))
            .unwrap_or_else(|_| div())
    }
}

impl Files {
    pub(super) fn on_item_mouse_down(
        &mut self,
        entry: Entry,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.wide
            || self.sheet.is_open()
            || self.transfer.is_some()
            || self.location == Location::Trash
        {
            return;
        }
        self.context_menu.close_with(100, &self.look);
        window.focus(&self.focus_handle, cx);
        self.suppress_click = false;
        self.item_bounds.borrow_mut().clear();
        self.drop_targets.borrow_mut().clear();
        self.screens.update(cx, |_, cx| cx.notify());

        let paths = if self.selected.contains(&entry.path) && !self.selected.is_empty() {
            self.selected_paths()
        } else {
            vec![entry.path.clone()]
        };
        let label: SharedString = if paths.len() == 1 {
            entry.name.clone()
        } else {
            fill("{count} items", &[("count", &paths.len().to_string())]).into()
        };
        self.drag = Some(PointerDrag::Move(FileDrag {
            origin: event.position,
            current: event.position,
            active: false,
            paths,
            label,
            glyph: entry.kind.icon(),
            hover: None,
            outside: false,
        }));
    }

    fn on_viewport_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.wide || self.sheet.is_open() || self.transfer.is_some() {
            return;
        }
        self.context_menu.close_with(100, &self.look);
        window.focus(&self.focus_handle, cx);
        self.suppress_click = false;
        self.item_bounds.borrow_mut().clear();
        self.drop_targets.borrow_mut().clear();
        self.screens.update(cx, |_, cx| cx.notify());
        self.drag = Some(PointerDrag::Marquee(Marquee {
            origin: event.position,
            current: event.position,
            active: false,
            base: self.selected.clone(),
            additive: event.modifiers.control,
        }));
    }

    fn valid_drop_target(&self, target: &DropTarget, paths: &[PathBuf]) -> bool {
        if paths.is_empty() {
            return false;
        }
        match target {
            DropTarget::Trash => self.location != Location::Trash,
            DropTarget::Folder(dest) => {
                // Reject dropping all items into the exact folder they already sit in,
                // or dropping any folder into itself or one of its own descendants.
                if paths.iter().all(|p| p.parent() == Some(dest.as_path())) {
                    return false;
                }
                for p in paths {
                    if dest == p || dest.starts_with(p) {
                        return false;
                    }
                }
                true
            }
        }
    }

    fn on_window_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.finish_active_drag(cx);
            self.drag = None;
            return;
        }
        self.carry_in(window);
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        match drag {
            PointerDrag::Marquee(marquee) => {
                marquee.current = event.position;
                if !marquee.active {
                    let dx = f32::from(event.position.x - marquee.origin.x);
                    let dy = f32::from(event.position.y - marquee.origin.y);
                    if dx * dx + dy * dy < 36.0 {
                        return;
                    }
                    marquee.active = true;
                }
                let rect = marquee.rect(self.viewport_bounds.get());
                let additive = marquee.additive;
                let base = marquee.base.clone();

                let mut next = if additive { base } else { HashSet::new() };
                for (path, bounds) in self.item_bounds.borrow().iter() {
                    if bounds_intersect(rect, *bounds) {
                        if additive {
                            if !next.remove(path) {
                                next.insert(path.clone());
                            }
                        } else {
                            next.insert(path.clone());
                        }
                    }
                }
                if next != self.selected {
                    self.selected = next;
                    self.restock_status();
                }
                cx.notify();
            }
            PointerDrag::Move(file_drag) => {
                file_drag.current = event.position;
                if !file_drag.active {
                    let dx = f32::from(event.position.x - file_drag.origin.x);
                    let dy = f32::from(event.position.y - file_drag.origin.y);
                    if dx * dx + dy * dy < 36.0 {
                        return;
                    }
                    file_drag.active = true;
                    self.carry(window);
                }
                let Some(PointerDrag::Move(file_drag)) = &self.drag else {
                    return;
                };
                let paths = file_drag.paths.clone();
                let hit = self
                    .drop_targets
                    .borrow()
                    .iter()
                    .rev()
                    .find(|(_, bounds)| bounds_contains(*bounds, event.position))
                    .map(|(target, _)| target.clone());
                let valid = hit.filter(|t| self.valid_drop_target(t, &paths));
                if let Some(PointerDrag::Move(file_drag)) = self.drag.as_mut() {
                    file_drag.hover = valid;
                }
                cx.notify();
            }
        }
    }

    /// Completes an active drag (committing any drop transfer) and returns
    /// whether an active drag was ended.
    fn finish_active_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.drag.take() else {
            return false;
        };
        match drag {
            PointerDrag::Marquee(marquee) => {
                if marquee.active {
                    self.suppress_click = true;
                    cx.notify();
                    true
                } else {
                    false
                }
            }
            PointerDrag::Move(file_drag) => {
                if !file_drag.active {
                    return false;
                }
                self.suppress_click = true;
                if let Some(target) = file_drag.hover {
                    match target {
                        DropTarget::Folder(dest) => {
                            self.start_transfer(
                                TransferKind::Move,
                                file_drag.paths,
                                Some(dest),
                                cx,
                            );
                        }
                        DropTarget::Trash => {
                            self.start_transfer(TransferKind::Trash, file_drag.paths, None, cx);
                        }
                    }
                }
                cx.notify();
                true
            }
        }
    }

    fn on_window_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_active_drag(cx);
    }

    fn drag_overlay(&self) -> Option<gpui::Div> {
        let drag = self.drag.as_ref()?;
        let look = &self.look;
        match drag {
            PointerDrag::Marquee(marquee) if marquee.active => {
                let rect = marquee.rect(self.viewport_bounds.get());
                if rect.size.width <= px(1.) && rect.size.height <= px(1.) {
                    return None;
                }
                Some(
                    div()
                        .absolute()
                        .left(rect.left())
                        .top(rect.top())
                        .w(rect.size.width)
                        .h(rect.size.height)
                        .rounded(px(4.))
                        .bg(color(look.accent, 0.16))
                        .border_1()
                        .border_color(color(look.accent, 0.78)),
                )
            }
            PointerDrag::Move(file_drag) if file_drag.active && !file_drag.outside => {
                let x = (f32::from(file_drag.current.x) + carried::AWAY)
                    .min((self.viewport_width - 220.0).max(8.0));
                let y = (f32::from(file_drag.current.y) + carried::AWAY)
                    .min((self.viewport_height - 54.0).max(8.0));
                let dest = file_drag.hover.as_ref().map(|target| {
                    let name = target.label(&self.home);
                    fill("Move to {name}", &[("name", name.as_ref())])
                });
                Some(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .child(
                            glass_group(look)
                                .px(px(12.))
                                .py(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(icon(
                                    file_drag.glyph,
                                    px(16.),
                                    solid(look.accent_text),
                                ))
                                .child(
                                    div()
                                        .max_w(px(180.))
                                        .truncate()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(file_drag.label.clone()),
                                )
                                .children(dest.map(|text| {
                                    div()
                                        .px(px(8.))
                                        .py(px(2.))
                                        .rounded_full()
                                        .bg(solid(look.accent))
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(solid(look.on_accent))
                                        .child(text)
                                })),
                        ),
                )
            }
            _ => None,
        }
    }

    fn render_screens(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let width = f32::from(window.viewport_size().width);
        let now = Instant::now();
        self.item_bounds.borrow_mut().clear();
        self.drop_targets.borrow_mut().clear();

        if self.wide {
            let vp_bounds = self.viewport_bounds.clone();
            let content_pane = div()
                .id("desktop-content")
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("file-viewport")
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .relative()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(Self::on_viewport_mouse_down),
                        )
                        .on_aux_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                            if let ClickEvent::Mouse(mouse) = event
                                && mouse.up.button == MouseButton::Right
                            {
                                cx.stop_propagation();
                                this.open_empty_menu(mouse.up.position, window, cx);
                            }
                        }))
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.finish_active_drag(cx) {
                                return;
                            }
                            if std::mem::take(&mut this.suppress_click) {
                                return;
                            }
                            this.drag = None;
                            this.context_menu.close_with(100, &this.look);
                            window.focus(&this.focus_handle, cx);
                            if !this.selected.is_empty() {
                                this.clear_selection(cx);
                            }
                        }))
                        .child(
                            canvas(
                                move |bounds, _, _| vp_bounds.set(bounds),
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0()
                            .size_full(),
                        )
                        .child({
                            let (dx, dy) = self.content_enter.offset(now);
                            let (launch_op, launch_y) = self.launch.item(1, now);
                            let op = self.content_enter.opacity(now) * launch_op;
                            div()
                                .size_full()
                                .relative()
                                .left(px(dx))
                                .top(px(dy + launch_y))
                                .opacity(op)
                                .child(self.file_view(
                                    self.desktop_content_top(),
                                    if self.clipboard.is_some()
                                        || (self.location == Location::Trash
                                            && !self.entries.is_empty())
                                    {
                                        80.0
                                    } else {
                                        12.0
                                    },
                                    now,
                                    cx,
                                ))
                        })
                        .children(self.file_scroll_bar(0.0, 0.0)),
                )
                .child(self.desktop_status_bar(cx));

            return div()
                .size_full()
                .pt(px(self.status_top))
                .pb(px(self.gesture_zone))
                .flex()
                .flex_col()
                .child(self.desktop_top_bar(now, cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .pt(px(ISLAND_GAP))
                        .flex()
                        .child(self.desktop_sidebar(now, cx))
                        .child(content_pane)
                        .children(self.desktop_inspector(now, cx)),
                );
        }

        // Mobile single-pane layout with sliding tabs.
        let render_tab = |this: &Self,
                          tab: MobileTab,
                          leaving_snapshot: Option<&LeavingFiles>,
                          x: f32,
                          id: &'static str,
                          cx: &mut Context<Self>| {
            let content: AnyElement = match (tab, leaving_snapshot) {
                (MobileTab::Browse, _) => {
                    this.mobile_browse_screen(content_bottom(0.0, TAB_BAR, 0.0), now, cx)
                }
                (_, Some(snapshot)) => this.leaving_file_view(
                    snapshot,
                    this.mobile_screen_top(),
                    this.mobile_list_bottom(),
                    now,
                    cx,
                ),
                (MobileTab::Files | MobileTab::Recent, None) => {
                    let (dx, dy) = this.content_enter.offset(now);
                    let (launch_op, launch_y) = this.launch.item(0, now);
                    let op = this.content_enter.opacity(now) * launch_op;
                    div()
                        .size_full()
                        .relative()
                        .left(px(dx))
                        .top(px(dy + launch_y))
                        .opacity(op)
                        .child(this.file_view(
                            this.mobile_screen_top(),
                            this.mobile_list_bottom(),
                            now,
                            cx,
                        ))
                        .into_any_element()
                }
            };
            div()
                .id(id)
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(x * width))
                .w(px(width))
                .child(content)
        };

        let mut layers = Vec::new();
        if let Some(moving) = &self.moving {
            let t = moving.done(now);
            let side = if moving.to > moving.from { 1.0 } else { -1.0 };
            layers.push(render_tab(
                self,
                moving.leaving,
                moving.leaving_files.as_ref(),
                -side * t,
                "tab-leaving",
                cx,
            ));
            layers.push(render_tab(
                self,
                self.mobile_tab,
                None,
                side * (1.0 - t),
                "tab-shown",
                cx,
            ));
        } else {
            layers.push(render_tab(
                self,
                self.mobile_tab,
                None,
                0.0,
                "tab-shown",
                cx,
            ));
            // A narrow window on a desktop: a phone's window reaches under
            // its status bar.
            if self.status_top == 0.0 && self.mobile_tab != MobileTab::Browse {
                let bar = self.file_scroll_bar(self.mobile_screen_top(), self.mobile_list_bottom());
                return div().size_full().relative().children(layers).children(bar);
            }
        }
        div().size_full().relative().children(layers)
    }
}

impl gpui::Render for Files {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let viewport = window.viewport_size();
        let width = f32::from(viewport.width);
        let height = f32::from(viewport.height);
        self.viewport_width = width;
        self.viewport_height = height;
        self.gesture_zone = denial_look_gpui::gesture_zone(window);

        let new_wide = width >= WIDE_MIN_WIDTH;
        let content_width = if new_wide {
            let inspector = if self.inspector_reveal.is_shown() {
                preview::INSPECTOR_WIDTH
            } else {
                0.0
            };
            (width - SIDEBAR_WIDTH - inspector).max(260.0)
        } else {
            width
        };
        let new_cols = Self::grid_columns_for(content_width);
        let width_tier = |w: f32| -> u8 {
            if w >= 560.0 {
                2
            } else if w >= 420.0 {
                1
            } else {
                0
            }
        };
        let tier_changed = width_tier(content_width) != width_tier(self.content_width);
        self.content_width = content_width;
        let layout_changed = new_wide != self.wide || new_cols != self.grid_columns || tier_changed;
        if layout_changed {
            self.wide = new_wide;
            self.grid_columns = new_cols;
            if let Some(transfer) = &self.transfer {
                let wide = self.wide;
                transfer.update(cx, |t, cx| {
                    if t.wide != wide {
                        t.wide = wide;
                        cx.notify();
                    }
                });
            }
            self.sync_list_counts(false);
        }

        let spinning = (self.loading_indicator || self.search_busy) && !self.look.reduced_motion();
        let screens_anim_before = self.moving.is_some()
            || self.content_enter.running(now)
            || self.launch.running(now)
            || !self.thumb_fade.is_empty()
            || (self.wide
                && (self.places_indicator.running()
                    || self.places_highlight.running(now)
                    || self.inspector_reveal.running(now)
                    || self.preview_enter.running(now)
                    || self.preview.media_fade.is_some_and(|t| t.running(now))
                    || self.top_fade.is_some_and(|t| t.running(now))
                    || spinning));

        self.tab_indicator.advance(now);
        self.places_indicator.advance(now);
        self.places_highlight.tick(now);
        self.tab_bar_reveal.tick(now);
        self.selection_reveal.tick(now);
        self.banner_enter.tick(now);
        self.content_enter.tick(now);
        self.inspector_reveal.tick(now);
        self.preview_enter.tick(now);
        if self.preview.media_fade.is_some_and(|t| !t.running(now)) {
            self.preview.media_fade = None;
        }
        if !self.inspector_reveal.visible(now) && self.preview.entry.is_some() {
            self.preview.clear();
        }
        if self.top_fade.is_some_and(|t| !t.running(now)) {
            self.top_fade = None;
        }
        if self
            .moving
            .as_ref()
            .is_some_and(|m| !m.clock.running(now))
        {
            self.moving = None;
        }
        self.thumb_fade.retain(|_, tween| tween.running(now));
        self.sheet.tick(now);
        self.context_menu.tick(now);
        self.notice.tick(now);

        let screens_anim_after = self.moving.is_some()
            || self.content_enter.running(now)
            || self.launch.running(now)
            || !self.thumb_fade.is_empty()
            || (self.wide
                && (self.places_indicator.running()
                    || self.places_highlight.running(now)
                    || self.inspector_reveal.running(now)
                    || self.preview_enter.running(now)
                    || self.preview.media_fade.is_some_and(|t| t.running(now))
                    || self.top_fade.is_some_and(|t| t.running(now))
                    || spinning));

        if layout_changed || screens_anim_before || screens_anim_after {
            self.screens.update(cx, |_, cx| cx.notify());
        }

        let animating = screens_anim_after
            || self.tab_indicator.running()
            || self.tab_bar_reveal.running(now)
            || self.selection_reveal.running(now)
            || self.banner_enter.running(now)
            || self.top_fade.is_some()
            || self.inspector_reveal.running(now)
            || self.preview_enter.running(now)
            || self.preview.media_fade.is_some()
            || self.sheet.running(now)
            || self.context_menu.running(now)
            || self.notice.running(now)
            || self.keyboard.running(now)
            || spinning;
        denial_look_gpui::motion::drive(window, animating);

        let typing = self.is_typing(window, cx);
        let look = self.look.clone();

        div()
            .size_full()
            .relative()
            .when(!typing, |root| root.key_context("Files"))
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::action_back))
            .on_action(cx.listener(|this, _: &GoBack, _, cx| this.go_history_back(cx)))
            .on_action(cx.listener(|this, _: &GoForward, _, cx| this.go_history_forward(cx)))
            .on_action(cx.listener(|this, _: &GoUp, _, cx| this.go_up(cx)))
            .on_action(cx.listener(|this, _: &ToggleHidden, _, cx| this.toggle_hidden(cx)))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| this.start_search(window, cx)))
            .on_action(cx.listener(|this, _: &EditPath, window, cx| this.start_edit_path(window, cx)))
            .on_action(cx.listener(|this, _: &NewFolder, window, cx| this.open_new_folder(window, cx)))
            .on_action(cx.listener(|this, _: &CopyItems, _, cx| this.copy_selected(cx)))
            .on_action(cx.listener(|this, _: &CutItems, _, cx| this.cut_selected(cx)))
            .on_action(cx.listener(|this, _: &PasteItems, _, cx| this.paste_clipboard(cx)))
            .on_action(cx.listener(|this, _: &SelectAllItems, _, cx| this.select_all(cx)))
            .on_action(cx.listener(Self::action_rename))
            .on_action(cx.listener(|this, _: &TrashItems, _, cx| this.trash_selected(cx)))
            .on_action(cx.listener(|this, _: &DeletePermanent, _, cx| this.confirm_delete_selected(cx)))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.reload(cx)))
            .on_action(cx.listener(Self::action_preview))
            .on_action(cx.listener(Self::action_open_selected))
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| {
                let step = match this.prefs.view_mode {
                    ViewMode::List => -1,
                    ViewMode::Grid => -(this.grid_columns.max(2) as isize),
                };
                this.move_cursor(step, cx);
            }))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| {
                let step = match this.prefs.view_mode {
                    ViewMode::List => 1,
                    ViewMode::Grid => this.grid_columns.max(2) as isize,
                };
                this.move_cursor(step, cx);
            }))
            .on_action(cx.listener(|this, _: &MoveLeft, _, cx| this.move_cursor(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveRight, _, cx| this.move_cursor(1, cx)))
            .bg(backing(&look))
            .font(self.font.clone())
            .text_color(solid(look.palette.foreground))
            .on_mouse_move(cx.listener(Self::on_window_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_window_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_window_mouse_up))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, _, cx| this.go_history_back(cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, _, cx| this.go_history_forward(cx)),
            )
            .child(
                AnyView::from(self.screens.clone()).cached(StyleRefinement::default().size_full()),
            )
            .children(self.drag_overlay())
            .child(Self::watch_carried(cx))
            .when(!self.wide, |root| root.child(self.mobile_top_group(now, cx)))
            .children(self.action_banner(now, cx))
            .children(self.mobile_tab_bar(width, now, cx))
            .children(self.toast(now))
            .children(self.mobile_preview_sheet(now, cx))
            .children(self.context_menu_overlay(now, cx))
            .children(self.modal_sheet_overlay(now, cx))
            .children(self.transfer.clone())
    }
}

/// Makes an external path absolute, drops any trailing slash, and canonicalizes
/// its parent folder without dereferencing the final component (so a symlinked
/// file still matches the entry `read_directory` lists in its parent).
fn normalize_external_path(path: PathBuf) -> PathBuf {
    let abs = if path.is_absolute() {
        path
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        path
    };
    let Some(name) = abs.file_name().map(std::ffi::OsStr::to_os_string) else {
        return std::fs::canonicalize(&abs).unwrap_or(abs);
    };
    let Some(parent) = abs.parent() else {
        return abs;
    };
    let canon_parent = std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
    canon_parent.join(name)
}

/// Resolves an external open request into `(folder_to_open, items_to_focus, open_inspector)`.
/// Returns `None` for `OpenKind::Activate` or empty/invalid requests.
fn resolve_open_target(kind: OpenKind, _home: &Path) -> Option<(PathBuf, Vec<PathBuf>, bool)> {
    match kind {
        OpenKind::Activate => None,
        OpenKind::OpenPath(path) => {
            let path = normalize_external_path(path);
            if path.is_dir() {
                Some((path, Vec::new(), false))
            } else if let Some(parent) = path.parent().filter(|p| p.is_dir()) {
                Some((parent.to_path_buf(), vec![path], false))
            } else {
                None
            }
        }
        OpenKind::ShowFolders(paths) => {
            for raw in paths {
                let path = normalize_external_path(raw);
                if path.is_dir() {
                    return Some((path, Vec::new(), false));
                }
                if let Some(parent) = path.parent().filter(|p| p.is_dir()) {
                    return Some((parent.to_path_buf(), vec![path], false));
                }
            }
            None
        }
        OpenKind::ShowItems(paths) => resolve_show_items(paths, false),
        OpenKind::ShowItemProperties(paths) => resolve_show_items(paths, true),
    }
}

fn resolve_show_items(paths: Vec<PathBuf>, inspect: bool) -> Option<(PathBuf, Vec<PathBuf>, bool)> {
    let normalized: Vec<PathBuf> = paths.into_iter().map(normalize_external_path).collect();
    let first = normalized.first()?;
    if let Some(parent) = first.parent().filter(|p| p.is_dir()) {
        let parent = parent.to_path_buf();
        let targets: Vec<PathBuf> = normalized
            .into_iter()
            .filter(|p| p.parent() == Some(parent.as_path()))
            .collect();
        Some((parent, targets, inspect))
    } else if first.is_dir() {
        Some((first.clone(), Vec::new(), false))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn show_items_focuses_files_and_directories_inside_their_parent() {
        let dir = std::env::temp_dir().join(format!("denial-files-test-{}", std::process::id()));
        let sub = dir.join("nested");
        let file = dir.join("note.txt");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(&file, b"hi").unwrap();

        let canon_dir = std::fs::canonicalize(&dir).unwrap();
        let (folder, targets, inspect) =
            resolve_open_target(OpenKind::ShowItems(vec![sub.clone()]), Path::new("/")).unwrap();
        assert_eq!(folder, canon_dir);
        assert_eq!(targets, vec![canon_dir.join("nested")]);
        assert!(!inspect);

        let (folder, targets, inspect) =
            resolve_open_target(OpenKind::ShowItemProperties(vec![file.clone()]), Path::new("/"))
                .unwrap();
        assert_eq!(folder, canon_dir);
        assert_eq!(targets, vec![canon_dir.join("note.txt")]);
        assert!(inspect);

        let (folder, targets, inspect) =
            resolve_open_target(OpenKind::OpenPath(sub.clone()), Path::new("/")).unwrap();
        assert_eq!(folder, canon_dir.join("nested"));
        assert!(targets.is_empty());
        assert!(!inspect);

        let (folder, targets, _) =
            resolve_open_target(OpenKind::OpenPath(file), Path::new("/")).unwrap();
        assert_eq!(folder, canon_dir);
        assert_eq!(targets, vec![canon_dir.join("note.txt")]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
