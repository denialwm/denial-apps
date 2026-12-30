//! The Gallery window: state, bounded image caches, responsive layout
//! coordination (two-pane desktop vs tabbed mobile Islands), and screen layers.
//!
//! Performance follows `denial-apps/AGENTS.md`:
//! - All media grids and album lists are virtual (`gpui::list`).
//! - Filtered items and grouped grid rows are computed only on data/layout changes.
//! - The browse UI renders as its own `.cached(...)` entity so animating viewer,
//!   editor, or modal sheets never re-lays out the grid underneath.
//! - Decoding, scanning, EXIF reads and image saves run off the main thread.

mod chrome;
mod editor_ui;
mod grid;
mod parts;
mod playback;
mod sheets;
mod viewer;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use denial_look::mobile::ScrollAway;
use denial_look::words::{fill, tr, translate};
use denial_look::{Look, SettingsWatch, Tween, decelerate, motion};
use denial_look_gpui::input::TextInput;
use denial_look_gpui::motion::{ContentEnter, Indicator, Notice, Overlay, Reveal};
use denial_look_gpui::{backing, keep_count, list_state, solid};
use denial_wallpaper::{Places, Want, Wanted};
use gpui::{
    AnyView, App, AsyncApp, AsyncWindowContext, Bounds, Context, Entity, FocusHandle, Focusable,
    Font, KeyboardInset, ListState, Pixels, RenderImage, SharedString, StyleRefinement,
    Subscription, Task, WeakEntity, Window, WindowVisibility, actions, div, prelude::*, px,
};
use crate::editor::EditSpec;
use crate::exif::{MediaDetails, day_label};
use crate::external::ExternalApp;
use crate::library::{
    self, Album, DecodeRequest, DecodeResult, LibrarySnapshot, LibraryWatch, MediaItem, MediaKind,
};
use editor_ui::EditorState;
use playback::Playback;
use viewer::ViewerState;

actions!(
    gallery,
    [
        Back,
        PrevMedia,
        NextMedia,
        ToggleFavorite,
        ToggleInfo,
        EditCurrent,
        DeleteCurrent,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        FocusSearch,
        TogglePlayback,
        MutePlayback,
        SeekBack,
        SeekForward,
    ]
);

/// Desktop two-pane threshold, matching Settings (`SIDEBAR_WIDTH + MAIN_MIN`).
pub(super) const WIDE_BREAKPOINT: f32 = 800.0;
pub(super) const SIDEBAR_WIDTH: f32 = 264.0;
/// Bounded GPU thumbnail cache size.
const MAX_THUMBNAILS: usize = 220;
/// Short follow-up scan delay after a newly created subfolder gets watched.
const NEW_DIR_FOLLOWUP: Duration = Duration::from_millis(300);
/// Notice chip display duration.
const NOTICE_DURATION: Duration = Duration::from_millis(motion::NOTICE);

/// Mobile bottom tabs (and desktop library sections).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    Photos,
    Albums,
    Favorites,
}

impl Tab {
    pub(super) fn index(self) -> usize {
        match self {
            Tab::Photos => 0,
            Tab::Albums => 1,
            Tab::Favorites => 2,
        }
    }
}

/// What the main browse pane is showing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Section {
    Photos,
    Favorites,
    Videos,
    Albums,
    Album(PathBuf),
}

/// Grid tile density on desktop (and tablet/wide views).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Density {
    Compact,
    Balanced,
    Large,
}

impl Density {
    pub(super) fn target_tile(self) -> f32 {
        match self {
            Density::Compact => 124.0,
            Density::Balanced => 168.0,
            Density::Large => 224.0,
        }
    }

    pub(super) fn larger(self) -> Self {
        match self {
            Density::Compact => Density::Balanced,
            Density::Balanced | Density::Large => Density::Large,
        }
    }

    pub(super) fn smaller(self) -> Self {
        match self {
            Density::Large => Density::Balanced,
            Density::Balanced | Density::Compact => Density::Compact,
        }
    }
}

/// One precomputed virtual row of the timeline grid.
#[derive(Clone)]
pub(super) enum GridRow {
    Day {
        label: SharedString,
        count: usize,
    },
    Tiles(std::ops::Range<usize>),
}

/// Active modal sheet or confirmation over the current screen.
#[derive(Clone)]
pub(super) enum Sheet {
    Delete(PathBuf),
    More(PathBuf),
    /// Where the photo or video goes as a wallpaper.
    Wallpaper(Want),
    Info(PathBuf),
    ExternalEditors {
        path: PathBuf,
        apps: Vec<ExternalApp>,
    },
    SaveChoice,
    ConfirmReplace,
    ConfirmDiscard,
}

/// Parallax distance (in pane widths) for the screen behind an album push/pop.
pub(super) const ALBUM_PARALLAX: f32 = 0.3;

/// Kind of mobile browse screen transition.
#[derive(Clone, Copy)]
pub(super) enum BrowseKind {
    Tabs { from: usize, to: usize },
    OpenAlbum,
    BackFromAlbum,
}

/// Snapshot of the leaving screen while a mobile tab slide or album push/pop
/// animates so both screens move smoothly side by side.
pub(super) enum LeavingBrowse {
    Albums,
    Grid {
        visible: Vec<usize>,
        grid_rows: Vec<GridRow>,
        list: ListState,
    },
}

/// Active mobile browse screen transition.
pub(super) struct BrowseMove {
    pub(super) clock: Tween,
    pub(super) kind: BrowseKind,
    pub(super) leaving_section: Section,
    pub(super) leaving: LeavingBrowse,
}

impl BrowseMove {
    pub(super) fn done(&self, now: Instant) -> f32 {
        decelerate(self.clock.progress(now))
    }

    /// Returns `((leaving_x, leaving_opacity), (shown_x, shown_opacity), shown_over)`.
    pub(super) fn places(&self, now: Instant) -> ((f32, f32), (f32, f32), bool) {
        let t = self.done(now);
        match self.kind {
            BrowseKind::Tabs { from, to } => {
                let side = if to > from { 1.0 } else { -1.0 };
                ((-side * t, 1.0), (side * (1.0 - t), 1.0), true)
            }
            BrowseKind::OpenAlbum => ((-ALBUM_PARALLAX * t, 1.0 - t), (1.0 - t, 1.0), true),
            BrowseKind::BackFromAlbum => ((t, 1.0), (-ALBUM_PARALLAX * (1.0 - t), t), false),
        }
    }
}

/// Smooth keyboard inset animation state (mobile on-screen keyboard).
#[derive(Default)]
struct Keyboard {
    from: f32,
    to: f32,
    motion: Option<Tween>,
}

impl Keyboard {
    fn height(&self, now: Instant) -> f32 {
        match self.motion {
            Some(tween) => denial_look::lerp(self.from, self.to, denial_look::decelerate(tween.progress(now))),
            None => self.to,
        }
    }

    fn running(&self, now: Instant) -> bool {
        self.motion.is_some_and(|t| t.running(now))
    }
}

/// Cached browse-layer entity so animating viewer, editor or sheets never
/// re-lays out or repaints the grid beneath them.
struct BrowseLayer {
    gallery: WeakEntity<Gallery>,
}

impl Render for BrowseLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.gallery
            .update(cx, |gallery, cx| gallery.render_browse(window, cx))
            .unwrap_or_else(|_| div())
    }
}

pub(super) type TileBoundsMap = Rc<RefCell<HashMap<PathBuf, (u64, Bounds<Pixels>)>>>;

pub struct Gallery {
    pub(super) look: Rc<Look>,
    pub(super) font: Font,
    focus_handle: FocusHandle,
    pub(super) wide: bool,
    pub(super) status_top: f32,
    /// What the wide layout leaves to Denial's gestures at the bottom.
    pub(super) gesture_zone: f32,
    keyboard: Keyboard,

    // Library state
    pub(super) scanning: bool,
    window_hidden: bool,
    pub(super) items: Vec<MediaItem>,
    pub(super) albums: Vec<Album>,
    pub(super) favorites: HashSet<PathBuf>,
    pub(super) extra_roots: Vec<PathBuf>,
    watched_dirs: Vec<PathBuf>,
    pending_open: Option<PathBuf>,

    // Browse state
    pub(super) tab: Tab,
    pub(super) section: Section,
    pub(super) newest_first: bool,
    pub(super) density: Density,
    pub(super) search: Entity<TextInput>,
    pub(super) query: String,
    pub(super) visible: Vec<usize>,
    pub(super) grid_columns: usize,
    pub(super) grid_rows: Vec<GridRow>,
    pub(super) grid_list: ListState,
    pub(super) albums_columns: usize,
    pub(super) albums_list: ListState,
    pub(super) sidebar_albums_list: ListState,
    pub(super) scroll_away: ScrollAway,
    pub(super) tab_indicator: Indicator,
    pub(super) sidebar_indicator: Indicator,
    pub(super) sidebar_lib_reveal: Reveal,
    pub(super) browse_move: Option<BrowseMove>,
    pub(super) section_enter: ContentEnter,
    pub(super) thumb_fade: HashMap<PathBuf, Tween>,
    /// Last painted window bounds of visible grid tiles, keyed by path and
    /// stamped with `tile_bounds_gen`, for hero open and close transitions.
    pub(super) tile_bounds: TileBoundsMap,
    pub(super) tile_bounds_gen: u64,

    // Cached browse entity
    browse_layer: Entity<BrowseLayer>,

    // Viewer & Editor overlays
    viewer: Option<ViewerState>,
    editor: Overlay<EditorState>,
    playback: Option<Playback>,
    /// Players whose place the window still has to cover.
    retired: Vec<crate::video::Player>,
    video_muted: bool,
    pub(super) sheet: Overlay<Sheet>,
    /// A video can be the wallpaper: its player is installed.
    plays_wallpapers: bool,
    pub(super) details_cache: HashMap<PathBuf, MediaDetails>,
    pub(super) notice: Notice<SharedString>,
    notice_seq: u64,
    _notice_task: Option<Task<()>>,

    // Bounded GPU image caches & decoder channel
    decoder: async_channel::Sender<DecodeRequest>,
    pub(super) thumbnails: HashMap<PathBuf, Arc<RenderImage>>,
    thumb_lru: VecDeque<PathBuf>,
    pub(super) asked_thumbnails: RefCell<HashSet<PathBuf>>,
    pub(super) no_thumbnail: HashSet<PathBuf>,
    pub(super) screens: HashMap<PathBuf, Arc<RenderImage>>,
    asked_screens: HashSet<PathBuf>,
    pub(super) full: Option<(PathBuf, Arc<RenderImage>)>,
    asked_full: Option<PathBuf>,

    // Background tasks & subscriptions
    _settings: Task<()>,
    _decoded: Task<()>,
    _scan: Task<()>,
    _follow_up_scan: Task<()>,
    _watch: Task<()>,
    _details: Task<()>,
    _save: Task<()>,
    _retire: Task<()>,
    _hide_bars: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for Gallery {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Gallery {
    pub fn new(
        initial_path: Option<PathBuf>,
        decoder: async_channel::Sender<DecodeRequest>,
        decoded_rx: async_channel::Receiver<DecodeResult>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let look = Look::load();
        let font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
        let search = cx.new(|cx| TextInput::new(tr("Search photos and albums"), &look, 1, cx));

        let mut subscriptions = vec![cx.observe(&search, |this, _, cx| this.on_search_changed(cx))];
        let (status_top, insets) =
            denial_look_gpui::under_status_bar(window, cx, |this: &mut Self| &mut this.status_top);
        subscriptions.extend(insets);

        if window.handle_keyboard_inset() {
            subscriptions.push(cx.observe_keyboard_inset(window, |this, window, cx| {
                this.keyboard_moved(window.keyboard_inset(), window, cx)
            }));
        }

        subscriptions.push(cx.observe_window_visibility(window, |this, visibility, window, cx| {
            match visibility {
                WindowVisibility::Hidden => {
                    this.window_hidden = true;
                    this.pause_playback(cx);
                }
                WindowVisibility::Visible => {
                    if this.window_hidden {
                        this.window_hidden = false;
                        this.start_scan(window, cx);
                    }
                }
            }
        }));

        let favorites = library::load_favorites();
        let mut extra_roots = Vec::new();
        let mut pending_open = None;
        if let Some(path) = initial_path {
            if path.is_dir() {
                extra_roots.push(path.clone());
                pending_open = Some(path);
            } else if path.is_file() {
                if let Some(parent) = path.parent() {
                    extra_roots.push(parent.to_path_buf());
                }
                pending_open = Some(path);
            }
        }

        let gallery_entity = cx.entity();
        let browse_layer = cx.new(|_| BrowseLayer {
            gallery: gallery_entity.downgrade(),
        });

        let viewport = window.viewport_size();
        let wide = f32::from(viewport.width) >= WIDE_BREAKPOINT;

        let tab_indicator = Indicator::new(Tab::Photos.index(), &look);
        let sidebar_indicator = Indicator::new(0, &look);
        let mut gallery = Self {
            look: Rc::new(look),
            font,
            focus_handle: cx.focus_handle(),
            wide,
            status_top,
            gesture_zone: 0.0,
            keyboard: Keyboard::default(),

            scanning: true,
            window_hidden: false,
            items: Vec::new(),
            albums: Vec::new(),
            favorites,
            extra_roots,
            watched_dirs: Vec::new(),
            pending_open,

            tab: Tab::Photos,
            section: Section::Photos,
            newest_first: true,
            density: Density::Balanced,
            search,
            query: String::new(),
            visible: Vec::new(),
            grid_columns: if wide { 5 } else { 4 },
            grid_rows: Vec::new(),
            grid_list: list_state(0),
            albums_columns: 2,
            albums_list: list_state(0),
            sidebar_albums_list: list_state(0),
            scroll_away: ScrollAway::default(),
            tab_indicator,
            sidebar_indicator,
            sidebar_lib_reveal: Reveal::shown(),
            browse_move: None,
            section_enter: ContentEnter::default(),
            thumb_fade: HashMap::new(),
            tile_bounds: Rc::new(RefCell::new(HashMap::new())),
            tile_bounds_gen: 0,

            browse_layer,

            viewer: None,
            editor: Overlay::default(),
            playback: None,
            retired: Vec::new(),
            video_muted: false,
            sheet: Overlay::default(),
            plays_wallpapers: denial_wallpaper::video::installed(),
            details_cache: HashMap::new(),
            notice: Notice::default(),
            notice_seq: 0,
            _notice_task: None,

            decoder,
            thumbnails: HashMap::new(),
            thumb_lru: VecDeque::new(),
            asked_thumbnails: RefCell::new(HashSet::new()),
            no_thumbnail: HashSet::new(),
            screens: HashMap::new(),
            asked_screens: HashSet::new(),
            full: None,
            asked_full: None,

            _settings: cx.spawn(async move |this, cx| Self::follow_settings(this, cx).await),
            _decoded: cx.spawn_in(window, async move |this, cx| {
                Self::follow_decoded(this, decoded_rx, cx).await
            }),
            _scan: Task::ready(()),
            _follow_up_scan: Task::ready(()),
            _watch: Task::ready(()),
            _details: Task::ready(()),
            _save: Task::ready(()),
            _retire: Task::ready(()),
            _hide_bars: Task::ready(()),
            _subscriptions: subscriptions,
        };
        gallery.start_scan(window, cx);
        gallery
    }

    pub(super) fn notify_browse(&self, cx: &mut Context<Self>) {
        self.browse_layer.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    fn keyboard_moved(
        &mut self,
        inset: KeyboardInset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if inset.height == px(0.) && self.keyboard.to > 0.0 {
            window.focus(&self.focus_handle, cx);
        }
        self.keyboard = Keyboard {
            from: self.keyboard.height(Instant::now()),
            to: f32::from(inset.height),
            motion: Some(self.look.tween(inset.duration.as_millis() as u64)),
        };
        self.notify_browse(cx);
    }

    pub(super) fn keyboard_height(&self, now: Instant) -> f32 {
        self.keyboard.height(now)
    }

    async fn follow_settings(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        let mut watch = match SettingsWatch::new() {
            Ok(watch) => watch,
            Err(error) => return eprintln!("gallery: following Denial's settings: {error}"),
        };
        loop {
            if let Err(error) = watch.changed().await {
                return eprintln!("gallery: following Denial's settings: {error}");
            }
            let look = cx.background_spawn(async { Look::load() }).await;
            let alive = this.update(cx, |view, cx| {
                view.font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
                view.search.update(cx, |input, cx| input.restyle(&look, cx));
                let now = Instant::now();
                view.tab_indicator.restyle(&look, now);
                view.sidebar_indicator.restyle(&look, now);
                view.look = Rc::new(look);
                view.notify_browse(cx);
            });
            if alive.is_err() {
                return;
            }
        }
    }

    async fn follow_decoded(
        this: WeakEntity<Self>,
        rx: async_channel::Receiver<DecodeResult>,
        cx: &mut AsyncWindowContext,
    ) {
        while let Ok(result) = rx.recv().await {
            let alive = this.update_in(cx, |view, window, cx| {
                view.handle_decoded(result, window, cx);
            });
            if alive.is_err() {
                return;
            }
        }
    }

    fn handle_decoded(
        &mut self,
        result: DecodeResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            DecodeResult::Thumbnail(path, image) => {
                self.no_thumbnail.remove(&path);
                let fresh = !self.thumbnails.contains_key(&path);
                if let Some(old) = self.thumbnails.insert(path.clone(), image) {
                    let _ = window.drop_image(old);
                }
                if fresh && !self.look.reduced_motion() {
                    self.thumb_fade
                        .insert(path.clone(), self.look.tween(motion::GROUP_IN));
                }
                self.thumb_lru.retain(|p| p != &path);
                self.thumb_lru.push_back(path);
                while self.thumb_lru.len() > MAX_THUMBNAILS {
                    if let Some(evicted) = self.thumb_lru.pop_front() {
                        if let Some(img) = self.thumbnails.remove(&evicted) {
                            let _ = window.drop_image(img);
                        }
                        self.thumb_fade.remove(&evicted);
                        self.asked_thumbnails.borrow_mut().remove(&evicted);
                    }
                }
                self.notify_browse(cx);
            }
            DecodeResult::NoThumbnail(path) => {
                self.no_thumbnail.insert(path);
                self.notify_browse(cx);
            }
            DecodeResult::Screen(path, image) => {
                if self.wanted_screens().contains(&path) {
                    if let Some(item) = self.items.iter_mut().find(|item| item.path == path)
                        && item.kind == MediaKind::Video
                    {
                        // The scan leaves a video's size out.
                        let size = image.size(0);
                        item.width = size.width.0.max(0) as u32;
                        item.height = size.height.0.max(0) as u32;
                    }
                    if let Some(old) = self.screens.insert(path, image) {
                        let _ = window.drop_image(old);
                    }
                    cx.notify();
                } else {
                    let _ = window.drop_image(image);
                }
            }
            DecodeResult::Full(path, image) => {
                if self.wanted_full().as_ref() == Some(&path) {
                    if let Some((_, old)) = self.full.replace((path, image)) {
                        let _ = window.drop_image(old);
                    }
                    cx.notify();
                } else {
                    let _ = window.drop_image(image);
                }
            }
            DecodeResult::EditPreview(path, dyn_img, render) => {
                if let Some(editor) = self.editor.shown_mut()
                    && editor.source == path
                {
                    editor.set_base_image(dyn_img, render, window);
                    cx.notify();
                } else {
                    let _ = window.drop_image(render);
                }
            }
            DecodeResult::Failed(path) => {
                self.asked_screens.remove(&path);
                if self.asked_full.as_ref() == Some(&path) {
                    self.asked_full = None;
                }
            }
        }
    }

    pub(super) fn start_scan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scanning = true;
        let extra = self.extra_roots.clone();
        let favorites = self.favorites.clone();
        self._scan = cx.spawn_in(window, async move |this, cx| {
            let snapshot = cx
                .background_spawn(async move { library::scan(&extra, &favorites) })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.apply_snapshot(snapshot, window, cx);
            });
        });
    }

    fn apply_snapshot(
        &mut self,
        snapshot: LibrarySnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.scanning = false;
        let viewer_path = self.viewer_current_path();
        let prev_meta: HashMap<PathBuf, (u64, i64, u32, u32)> = self
            .items
            .iter()
            .map(|item| (item.path.clone(), (item.bytes, item.timestamp, item.width, item.height)))
            .collect();
        let mut stale_paths: Vec<PathBuf> = Vec::new();
        let mut next_paths: HashSet<PathBuf> = HashSet::with_capacity(snapshot.items.len());
        for item in &snapshot.items {
            next_paths.insert(item.path.clone());
            let sig = (item.bytes, item.timestamp, item.width, item.height);
            match prev_meta.get(&item.path) {
                Some(&old) if old == sig => {}
                _ => stale_paths.push(item.path.clone()),
            }
        }
        for old_path in prev_meta.keys() {
            if !next_paths.contains(old_path) {
                stale_paths.push(old_path.clone());
            }
        }
        for path in stale_paths {
            self.invalidate_path_cache(&path, window);
        }

        self.items = snapshot.items;
        self.albums = snapshot.albums;
        let had_watched_dirs = !self.watched_dirs.is_empty();
        let new_dir_added = had_watched_dirs
            && snapshot
                .watched_dirs
                .iter()
                .any(|dir| !self.watched_dirs.contains(dir));
        let dirs_changed = self.watched_dirs != snapshot.watched_dirs;
        self.watched_dirs = snapshot.watched_dirs;
        if dirs_changed {
            self.restart_watcher(window, cx);
        }
        if new_dir_added {
            self._follow_up_scan = cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(NEW_DIR_FOLLOWUP).await;
                let _ = this.update_in(cx, |view, window, cx| {
                    view.start_scan(window, cx);
                });
            });
        }

        // If the currently viewed album no longer exists, fall back to Photos.
        if let Section::Album(ref path) = self.section
            && !self.albums.iter().any(|a| &a.path == path)
        {
            self.section = Section::Photos;
        }

        self.rebuild_visible();

        // Preserve viewer photo position across background refreshes.
        if let Some(path) = viewer_path {
            if let Some(pos) = self.visible.iter().position(|&idx| self.items[idx].path == path) {
                if let Some(viewer) = &mut self.viewer {
                    viewer.index = pos;
                }
                self.sync_viewer_images(window);
            } else if self.viewer.is_some() {
                if self.visible.is_empty() {
                    self.close_viewer(window, cx);
                } else if let Some(viewer) = &mut self.viewer {
                    viewer.index = viewer.index.min(self.visible.len() - 1);
                    self.sync_viewer_images(window);
                }
            }
        }

        if let Some(target) = self.pending_open.take() {
            self.jump_to_path(&target, window, cx);
        }

        self.notify_browse(cx);
    }

    fn restart_watcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dirs = self.watched_dirs.clone();
        self._watch = cx.spawn_in(window, async move |this, cx| {
            let Ok(watch) = LibraryWatch::new(&dirs) else {
                return;
            };
            loop {
                if watch.changed().await.is_err() {
                    return;
                }
                let alive = this.update_in(cx, |view, window, cx| {
                    view.start_scan(window, cx);
                });
                if alive.is_err() {
                    return;
                }
            }
        });
    }

    pub fn open_external_path(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if path.is_dir() {
            if !self.extra_roots.contains(&path) {
                self.extra_roots.push(path.clone());
            }
            self.pending_open = Some(path);
            self.start_scan(window, cx);
        } else if path.is_file() {
            if let Some(parent) = path.parent() {
                let parent = parent.to_path_buf();
                if !self.extra_roots.contains(&parent) {
                    self.extra_roots.push(parent);
                }
            }
            if !self.jump_to_path(&path, window, cx) {
                self.pending_open = Some(path);
                self.start_scan(window, cx);
            }
        }
    }

    fn jump_to_path(
        &mut self,
        target: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let canonical = std::fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
        if target.is_dir() {
            if let Some(album) = self.albums.iter().find(|a| {
                a.path == target
                    || std::fs::canonicalize(&a.path).ok().as_deref() == Some(canonical.as_path())
            }) {
                self.section = Section::Album(album.path.clone());
                self.tab = Tab::Albums;
                self.rebuild_visible();
                self.notify_browse(cx);
                return true;
            }
            return false;
        }
        if let Some(item_idx) = self.items.iter().position(|item| {
            item.path == target
                || std::fs::canonicalize(&item.path).ok().as_deref() == Some(canonical.as_path())
        }) {
            let album_path = self.items[item_idx].album_path.clone();
            // Open inside the file's parent folder so prev/next browses siblings cleanly.
            self.section = Section::Album(album_path);
            self.query.clear();
            self.search.update(cx, |input, cx| input.clear(cx));
            self.rebuild_visible();
            if let Some(vis_idx) = self.visible.iter().position(|&idx| idx == item_idx) {
                self.open_viewer(vis_idx, window, cx);
                if let Some(viewer) = &mut self.viewer {
                    viewer.play_when_open = true;
                }
                return true;
            }
        }
        false
    }

    /// Recomputes `visible` indices from `items`, `section`, `query` and `newest_first`.
    /// Never called inside `render()`.
    pub(super) fn rebuild_visible(&mut self) {
        let needle = self.query.trim().to_lowercase();
        let mut indices: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                let in_section = if !needle.is_empty() {
                    true
                } else {
                    match &self.section {
                        Section::Photos | Section::Albums => true,
                        Section::Favorites => item.favorite,
                        Section::Videos => item.kind == MediaKind::Video,
                        Section::Album(album) => &item.album_path == album,
                    }
                };
                if !in_section {
                    return false;
                }
                if needle.is_empty() {
                    return true;
                }
                item.name_lower.contains(&needle)
                    || item.album_lower.contains(&needle)
                    || day_label(item.taken).to_lowercase().contains(&needle)
                    || (needle == "video" && item.kind == MediaKind::Video)
                    || (needle == "favorite" && item.favorite)
            })
            .map(|(i, _)| i)
            .collect();
        if !self.newest_first {
            indices.reverse();
        }
        self.visible = indices;
        self.tile_bounds.borrow_mut().clear();
        self.rebuild_grid_rows();
        self.rebuild_album_lists();
    }

    pub(super) fn rebuild_grid_rows(&mut self) {
        let cols = self.grid_columns.max(1);
        let mut rows = Vec::new();
        let mut i = 0;
        while i < self.visible.len() {
            let day_key = [
                self.items[self.visible[i]].taken[0],
                self.items[self.visible[i]].taken[1],
                self.items[self.visible[i]].taken[2],
            ];
            let mut end = i + 1;
            while end < self.visible.len() {
                let t = self.items[self.visible[end]].taken;
                if [t[0], t[1], t[2]] != day_key {
                    break;
                }
                end += 1;
            }
            let label: SharedString = day_label(self.items[self.visible[i]].taken).into();
            rows.push(GridRow::Day {
                label,
                count: end - i,
            });
            for start in (i..end).step_by(cols) {
                rows.push(GridRow::Tiles(start..(start + cols).min(end)));
            }
            i = end;
        }
        self.grid_rows = rows;
        keep_count(&self.grid_list, self.grid_rows.len());
    }

    pub(super) fn rebuild_album_lists(&mut self) {
        let album_rows = self.albums.len().div_ceil(self.albums_columns.max(1));
        keep_count(&self.albums_list, album_rows);
        keep_count(&self.sidebar_albums_list, self.albums.len());
    }

    fn on_search_changed(&mut self, cx: &mut Context<Self>) {
        let next = self.search.read(cx).text().to_owned();
        if next == self.query {
            return;
        }
        self.query = next;
        let _ = self.decoder.try_send(DecodeRequest::ClearThumbnails);
        self.asked_thumbnails.borrow_mut().clear();
        self.rebuild_visible();
        self.grid_list.reset(self.grid_rows.len());
        self.notify_browse(cx);
    }

    fn capture_leaving_browse(&mut self) -> LeavingBrowse {
        if self.section == Section::Albums && self.query.is_empty() && !self.wide {
            LeavingBrowse::Albums
        } else {
            let list = std::mem::replace(&mut self.grid_list, list_state(0));
            LeavingBrowse::Grid {
                visible: self.visible.clone(),
                grid_rows: self.grid_rows.clone(),
                list,
            }
        }
    }

    pub(super) fn switch_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab && !matches!(self.section, Section::Album(_)) {
            return;
        }
        let from = self.tab.index();
        let leaving_section = self.section.clone();
        let leaving = (!self.wide && from != tab.index()).then(|| self.capture_leaving_browse());
        self.tab = tab;
        self.section = match tab {
            Tab::Photos => Section::Photos,
            Tab::Albums => Section::Albums,
            Tab::Favorites => Section::Favorites,
        };
        let now = Instant::now();
        self.tab_indicator.set(tab.index(), now);
        if let Some(leaving) = leaving {
            self.browse_move = Some(BrowseMove {
                clock: self.look.tween(motion::SLIDE),
                kind: BrowseKind::Tabs {
                    from,
                    to: tab.index(),
                },
                leaving_section,
                leaving,
            });
        }
        self.scroll_away = ScrollAway::default();
        self.rebuild_visible();
        self.grid_list.reset(self.grid_rows.len());
        self.notify_browse(cx);
    }

    pub(super) fn select_section(&mut self, section: Section, cx: &mut Context<Self>) {
        if self.section == section && self.query.is_empty() {
            return;
        }
        let prev_section = self.section.clone();
        let mobile_kind = if !self.wide {
            if !matches!(prev_section, Section::Album(_)) && matches!(section, Section::Album(_)) {
                Some(BrowseKind::OpenAlbum)
            } else if matches!(prev_section, Section::Album(_)) && section == Section::Albums {
                Some(BrowseKind::BackFromAlbum)
            } else {
                None
            }
        } else {
            None
        };
        let leaving = mobile_kind.map(|_| self.capture_leaving_browse());

        if !self.query.is_empty() {
            self.query.clear();
            self.search.update(cx, |input, cx| input.clear(cx));
        }
        self.section = section.clone();
        self.tab = match section {
            Section::Photos | Section::Videos => Tab::Photos,
            Section::Albums | Section::Album(_) => Tab::Albums,
            Section::Favorites => Tab::Favorites,
        };
        let now = Instant::now();
        self.tab_indicator.set(self.tab.index(), now);
        match &self.section {
            Section::Photos => {
                self.sidebar_indicator.set(0, now);
                self.sidebar_lib_reveal.set(true, &self.look);
            }
            Section::Favorites => {
                self.sidebar_indicator.set(1, now);
                self.sidebar_lib_reveal.set(true, &self.look);
            }
            Section::Videos => {
                self.sidebar_indicator.set(2, now);
                self.sidebar_lib_reveal.set(true, &self.look);
            }
            Section::Albums | Section::Album(_) => {
                self.sidebar_lib_reveal.set(false, &self.look);
            }
        }
        if let (Some(kind), Some(leaving)) = (mobile_kind, leaving) {
            self.browse_move = Some(BrowseMove {
                clock: self.look.tween(motion::SLIDE),
                kind,
                leaving_section: prev_section,
                leaving,
            });
        } else if self.wide {
            self.section_enter.rise(&self.look);
        }
        self.scroll_away = ScrollAway::default();
        let _ = self.decoder.try_send(DecodeRequest::ClearThumbnails);
        self.asked_thumbnails.borrow_mut().clear();
        self.rebuild_visible();
        self.grid_list.reset(self.grid_rows.len());
        self.notify_browse(cx);
    }

    pub(super) fn toggle_sort(&mut self, cx: &mut Context<Self>) {
        self.newest_first = !self.newest_first;
        self.section_enter
            .start(0.0, 10.0, 0.35, motion::IN, &self.look);
        self.rebuild_visible();
        self.grid_list.reset(self.grid_rows.len());
        self.notify_browse(cx);
    }

    pub(super) fn set_density(&mut self, density: Density, cx: &mut Context<Self>) {
        if self.density == density {
            return;
        }
        self.density = density;
        self.section_enter
            .start(0.0, 8.0, 0.45, motion::OUT, &self.look);
        self.notify_browse(cx);
    }

    pub(super) fn open_sheet(&mut self, sheet: Sheet, cx: &mut Context<Self>) {
        self.sheet.open(sheet, &self.look);
        cx.notify();
    }

    pub(super) fn close_sheet(&mut self, cx: &mut Context<Self>) {
        if self.sheet.is_open() {
            self.sheet.close(&self.look);
            cx.notify();
        }
    }

    pub(super) fn request_thumbnail(&self, path: &Path, kind: MediaKind) {
        if self.thumbnails.contains_key(path) || self.no_thumbnail.contains(path) {
            return;
        }
        let mut asked = self.asked_thumbnails.borrow_mut();
        if asked.insert(path.to_path_buf()) {
            let _ = self
                .decoder
                .try_send(DecodeRequest::Thumbnail(path.to_path_buf(), kind));
        }
    }

    pub(super) fn request_edit_preview(&self, path: PathBuf) {
        let _ = self.decoder.try_send(DecodeRequest::EditPreview(path));
    }

    pub(super) fn invalidate_path_cache(&mut self, path: &Path, window: &mut Window) {
        if let Some(img) = self.thumbnails.remove(path) {
            let _ = window.drop_image(img);
        }
        self.thumb_lru.retain(|p| p != path);
        self.asked_thumbnails.borrow_mut().remove(path);
        self.no_thumbnail.remove(path);
        if let Some(img) = self.screens.remove(path) {
            let _ = window.drop_image(img);
        }
        self.asked_screens.remove(path);
        if self.full.as_ref().is_some_and(|(p, _)| p == path)
            && let Some((_, img)) = self.full.take()
        {
            let _ = window.drop_image(img);
        }
        if self.asked_full.as_deref() == Some(path) {
            self.asked_full = None;
        }
        self.details_cache.remove(path);
    }

    pub(super) fn toggle_favorite_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        let added = if self.favorites.contains(path) {
            self.favorites.remove(path);
            false
        } else {
            self.favorites.insert(path.to_path_buf());
            true
        };
        for item in &mut self.items {
            if item.path == path {
                item.favorite = added;
            }
        }
        let favs = self.favorites.clone();
        cx.background_spawn(async move {
            library::save_favorites(&favs);
        })
        .detach();
        if self.section == Section::Favorites && !added {
            let current = self.viewer_current_path();
            self.rebuild_visible();
            if let Some(viewer) = &mut self.viewer {
                if self.visible.is_empty() {
                    self.viewer = None;
                } else if let Some(cur) = current
                    && let Some(pos) = self.visible.iter().position(|&i| self.items[i].path == cur)
                {
                    viewer.index = pos;
                } else {
                    viewer.index = viewer.index.min(self.visible.len() - 1);
                }
            }
        }
        self.show_notice(
            tr(if added {
                "Added to favorites"
            } else {
                "Removed from favorites"
            }),
            cx,
        );
        self.notify_browse(cx);
    }

    pub(super) fn show_notice(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.notice_seq = self.notice_seq.wrapping_add(1);
        let seq = self.notice_seq;
        self.notice.show(text.into(), &self.look);
        self._notice_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_DURATION).await;
            let _ = this.update(cx, |view, cx| {
                if view.notice_seq == seq {
                    view.notice.dismiss(&view.look);
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn load_details(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.details_cache.contains_key(&path) {
            return;
        }
        self._details = cx.spawn(async move |this, cx| {
            let p = path.clone();
            let details = cx.background_spawn(async move { MediaDetails::read(&p) }).await;
            let _ = this.update(cx, |view, cx| {
                view.details_cache.insert(path, details);
                cx.notify();
            });
        });
    }

    /// Whether the photo or video at `path` can be the wallpaper: a video
    /// where its player is installed.
    pub(super) fn may_be_wallpaper(&self, path: &Path) -> bool {
        match library::media_kind(path) {
            Some(MediaKind::Photo) => true,
            Some(MediaKind::Video) => self.plays_wallpapers,
            None => false,
        }
    }

    /// Asks where the photo or video at `path` goes as a wallpaper; first,
    /// for a video, takes its still, which says whether this device can play
    /// it and can take seconds. A desktop's lock screen shows no video: there
    /// one goes to the desktop unasked.
    pub(super) fn ask_wallpaper(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let video = library::media_kind(&path) == Some(MediaKind::Video);
        if video {
            self.show_notice(tr("Checking the video…"), cx);
        }
        cx.spawn(async move |this, cx| {
            let checked = cx
                .background_spawn(async move {
                    let path = std::fs::canonicalize(&path).unwrap_or(path);
                    if video {
                        denial_wallpaper::video::still(&path)?;
                        Ok::<_, String>(Want::Video(path))
                    } else {
                        Ok(Want::Picture(denial_wallpaper::resource(&path)))
                    }
                })
                .await;
            let _ = this.update(cx, |view, cx| match checked {
                Ok(want) if video && !denial_wallpaper::mobile() => {
                    view.set_wallpaper(want, Places::Desktop, cx)
                }
                Ok(want) => view.open_sheet(Sheet::Wallpaper(want), cx),
                Err(why) => {
                    let said = translate(&why).map_or(why.clone(), str::to_owned);
                    view.show_notice(said, cx)
                }
            });
        })
        .detach();
    }

    pub(super) fn set_wallpaper(&mut self, want: Want, places: Places, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let set = cx
                .background_spawn(async move {
                    denial_wallpaper::set(Wanted::Show(want, places))
                })
                .await;
            let _ = this.update(cx, |view, cx| match set {
                Ok(_) => view.show_notice(tr("Wallpaper updated"), cx),
                Err(why) => {
                    let why = translate(&why).unwrap_or(&why);
                    view.show_notice(
                        fill("Could not set wallpaper: {error}", &[("error", why)]),
                        cx,
                    )
                }
            });
        })
        .detach();
    }

    pub(super) fn open_external_editors_sheet(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let apps = cx
                .background_spawn(async move { crate::external::image_editors(&p) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.open_sheet(Sheet::ExternalEditors { path, apps }, cx);
            });
        })
        .detach();
    }

    pub(super) fn open_external_app(
        &mut self,
        app: ExternalApp,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let token_rx = window.request_activation_token();
        cx.spawn(async move |this, cx| {
            let token = resolve_activation_token(token_rx, cx).await;
            let result = cx
                .background_spawn(async move {
                    crate::external::launch(&app, &path, token.as_deref())
                })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |view, cx| {
                    view.show_notice(
                        fill(
                            "Could not open app: {error}",
                            &[("error", &error.to_string())],
                        ),
                        cx,
                    );
                });
            }
        })
        .detach();
    }

    pub(super) fn open_in_system_app(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let token_rx = window.request_activation_token();
        cx.spawn(async move |this, cx| {
            let token = resolve_activation_token(token_rx, cx).await;
            let result = cx
                .background_spawn(async move {
                    crate::external::open_system_default(&path, token.as_deref())
                })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |view, cx| {
                    view.show_notice(
                        fill(
                            "Could not open app: {error}",
                            &[("error", &error.to_string())],
                        ),
                        cx,
                    );
                });
            }
        })
        .detach();
    }

    pub(super) fn delete_path(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sheet.close(&self.look);
        if let Err(error) = library::delete_media(&path) {
            self.show_notice(
                fill("Not deleted: {error}", &[("error", &error.to_string())]),
                cx,
            );
            return;
        }
        self.invalidate_path_cache(&path, window);
        self.favorites.remove(&path);
        let favs = self.favorites.clone();
        cx.background_spawn(async move { library::save_favorites(&favs) }).detach();

        self.items.retain(|item| item.path != path);
        self.albums = library::build_albums(&self.items);
        self.rebuild_visible();

        if let Some(viewer) = &mut self.viewer {
            if self.visible.is_empty() {
                self.close_viewer(window, cx);
            } else {
                viewer.index = viewer.index.min(self.visible.len() - 1);
                viewer.reset_zoom();
                self.sync_viewer_images(window);
            }
        }
        self.show_notice(tr("Deleted"), cx);
        self.notify_browse(cx);
    }

    pub(super) fn run_save_edit(
        &mut self,
        source: PathBuf,
        spec: EditSpec,
        replace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.editor.active_mut() {
            editor.saving = true;
        }
        self.sheet.close(&self.look);
        cx.notify();
        self._save = cx.spawn_in(window, async move |this, cx| {
            let src = source.clone();
            let result = cx
                .background_spawn(async move { crate::editor::save_edited(&src, &spec, replace) })
                .await;
            let _ = this.update_in(cx, |view, window, cx| match result {
                Ok(saved_path) => {
                    view.invalidate_path_cache(&source, window);
                    view.invalidate_path_cache(&saved_path, window);
                    view.close_editor(window, cx);
                    view.pending_open = Some(saved_path);
                    view.show_notice(
                        tr(if replace {
                            "Saved changes"
                        } else {
                            "Saved copy"
                        }),
                        cx,
                    );
                    view.start_scan(window, cx);
                }
                Err(error) => {
                    if let Some(editor) = view.editor.active_mut() {
                        editor.saving = false;
                    }
                    view.show_notice(
                        fill("Save failed: {error}", &[("error", &error.to_string())]),
                        cx,
                    );
                }
            });
        });
    }

    // ---- Keyboard actions ----

    pub(super) fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if self.sheet.is_open() {
            self.close_sheet(cx);
            return;
        }
        if let Some(editor) = self.editor.active() {
            if editor.saving {
                return;
            }
            if !editor.spec.is_identity() {
                self.open_sheet(Sheet::ConfirmDiscard, cx);
                return;
            }
            self.close_editor(window, cx);
            return;
        }
        if let Some(viewer) = &self.viewer {
            if viewer.info_open {
                self.close_viewer_info(cx);
                return;
            }
            self.close_viewer(window, cx);
            return;
        }
        if !self.query.is_empty() {
            self.search.update(cx, |input, cx| input.clear(cx));
            window.focus(&self.focus_handle, cx);
            return;
        }
        if matches!(self.section, Section::Album(_)) {
            self.select_section(
                if self.wide {
                    Section::Photos
                } else {
                    Section::Albums
                },
                cx,
            );
            return;
        }
        if !self.wide && self.tab != Tab::Photos {
            self.switch_tab(Tab::Photos, cx);
            return;
        }
        self.close_playback();
        window.remove_window();
    }

    fn prev_media(&mut self, _: &PrevMedia, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editor.is_open() && !self.sheet.is_open() {
            self.viewer_step(-1, window, cx);
        }
    }

    fn next_media(&mut self, _: &NextMedia, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editor.is_open() && !self.sheet.is_open() {
            self.viewer_step(1, window, cx);
        }
    }

    fn toggle_favorite_action(
        &mut self,
        _: &ToggleFavorite,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor.is_open() || self.sheet.is_open() {
            return;
        }
        if let Some(path) = self.viewer_current_path() {
            self.toggle_favorite_path(&path, cx);
        }
    }

    fn toggle_info_action(&mut self, _: &ToggleInfo, _: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_open() {
            return;
        }
        self.toggle_viewer_info(cx);
    }

    fn edit_current_action(
        &mut self,
        _: &EditCurrent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor.is_open() || self.sheet.is_open() {
            return;
        }
        if let Some(item) = self.viewer_current_item()
            && item.kind == MediaKind::Photo
        {
            let path = item.path.clone();
            self.open_editor(path, window, cx);
        }
    }

    fn delete_current_action(&mut self, _: &DeleteCurrent, _: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_open() || self.sheet.is_open() {
            return;
        }
        if let Some(path) = self.viewer_current_path() {
            self.open_sheet(Sheet::Delete(path), cx);
        }
    }

    fn zoom_in_action(&mut self, _: &ZoomIn, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.is_some() && !self.editor.is_open() {
            self.viewer_zoom_step(1.35, window, cx);
        } else if self.viewer.is_none() && self.wide {
            self.set_density(self.density.larger(), cx);
        }
    }

    fn zoom_out_action(&mut self, _: &ZoomOut, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.is_some() && !self.editor.is_open() {
            self.viewer_zoom_step(1.0 / 1.35, window, cx);
        } else if self.viewer.is_none() && self.wide {
            self.set_density(self.density.smaller(), cx);
        }
    }

    fn zoom_reset_action(&mut self, _: &ZoomReset, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.is_some() && !self.editor.is_open() {
            self.viewer_zoom_reset(window, cx);
        } else if self.viewer.is_none() && self.wide {
            self.set_density(Density::Balanced, cx);
        }
    }

    fn focus_search_action(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.is_none() && !self.editor.is_open() {
            let handle = self.search.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
    }

    /// Updates responsive column counts when viewport width or density changes.
    fn sync_layout_metrics(&mut self, viewport_width: f32) {
        let wide = viewport_width >= WIDE_BREAKPOINT;
        let width_changed = self.wide != wide;
        self.wide = wide;

        let pane_width = if wide {
            (viewport_width - SIDEBAR_WIDTH - 24.0).max(240.0)
        } else {
            (viewport_width - 24.0).max(200.0)
        };
        let cols = if wide {
            let target = self.density.target_tile();
            let gap = 6.0;
            (((pane_width + gap) / (target + gap)).floor() as usize).clamp(3, 10)
        } else if viewport_width >= 600.0 {
            5
        } else {
            4
        };

        let album_cols = if wide {
            ((pane_width + 12.0) / 210.0).floor() as usize
        } else if viewport_width >= 540.0 {
            3
        } else {
            2
        }
        .clamp(2, 6);

        if cols != self.grid_columns || width_changed {
            self.grid_columns = cols;
            self.rebuild_grid_rows();
        }
        if album_cols != self.albums_columns || width_changed {
            self.albums_columns = album_cols;
            self.rebuild_album_lists();
        }
    }

    pub(super) fn follow_scroll(&mut self) {
        let list = if self.section == Section::Albums && self.query.is_empty() && !self.wide {
            &self.albums_list
        } else {
            &self.grid_list
        };
        let offset = -f32::from(list.scroll_px_offset_for_scrollbar().y);
        if !self.wide && self.query.is_empty() && !matches!(self.section, Section::Album(_)) {
            self.scroll_away.follow(
                offset,
                self.status_top + denial_look::INSET + denial_look::mobile::GROUP_HEIGHT,
            );
        } else {
            self.scroll_away = ScrollAway::shown(offset);
        }
    }

    fn browse_animating(&self, now: Instant) -> bool {
        self.keyboard.running(now)
            || self.browse_move.is_some()
            || self.tab_indicator.running()
            || self.sidebar_indicator.running()
            || self.sidebar_lib_reveal.running(now)
            || self.section_enter.running(now)
            || !self.thumb_fade.is_empty()
    }

    fn animating(&self, now: Instant) -> bool {
        self.browse_animating(now)
            || self.viewer.as_ref().is_some_and(|v| v.animating(now))
            || self.editor.running(now)
            || self.sheet.running(now)
            || self.notice.running(now)
    }

    fn render_browse(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let now = Instant::now();
        let viewport = window.viewport_size();
        let width = f32::from(viewport.width);
        self.sync_layout_metrics(width);

        let showing_albums =
            self.section == Section::Albums && self.query.is_empty() && !self.wide;
        if !showing_albums {
            self.tile_bounds_gen = self.tile_bounds_gen.wrapping_add(1);
            self.tile_bounds.borrow_mut().clear();
        }

        if self.wide {
            self.render_wide_browse(width, now, cx)
        } else {
            self.render_mobile_browse(width, now, cx)
        }
    }
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let width = f32::from(window.viewport_size().width);
        let prev_wide = self.wide;
        let prev_cols = self.grid_columns;
        self.sync_layout_metrics(width);
        self.gesture_zone = denial_look_gpui::gesture_zone(window);

        let was_browse_anim = self.browse_animating(now);
        self.tab_indicator.advance(now);
        self.sidebar_indicator.advance(now);
        self.sidebar_lib_reveal.tick(now);
        self.section_enter.tick(now);
        if self
            .browse_move
            .as_ref()
            .is_some_and(|m| !m.clock.running(now))
        {
            self.browse_move = None;
        }
        self.thumb_fade.retain(|_, tween| tween.running(now));
        let now_browse_anim = self.browse_animating(now);

        if self.wide != prev_wide
            || self.grid_columns != prev_cols
            || was_browse_anim
            || now_browse_anim
        {
            self.browse_layer.update(cx, |_, cx| cx.notify());
        }

        if let Some(mut closed) = self.editor.tick(now) {
            closed.drop_resources(window);
        }
        self.sheet.tick(now);
        self.notice.tick(now);

        if self.advance_viewer_hero(now, window, cx) {
            self.browse_layer.update(cx, |_, cx| cx.notify());
        }

        self.leave_playback(cx);
        self.play_opened(now, window, cx);
        let hole = self.video_hole(now, window);

        let look = self.look.clone();
        denial_look_gpui::motion::drive(window, self.animating(now));

        let notice = self.notice.value().map(|text| {
            let p = self.notice.progress(now);
            let dy = self.notice.offset(now);
            let bottom = if self.editor.is_visible() {
                denial_look::mobile::GESTURE_INSET + 128.0
            } else if self.viewer.is_some() {
                denial_look::mobile::GESTURE_INSET
                    + 72.0
                    + self.playback.as_ref().map_or(0.0, |_| playback::TRANSPORT_HEIGHT + 8.0)
            } else if !self.wide && !matches!(self.section, Section::Album(_)) {
                denial_look::mobile::GESTURE_INSET + denial_look::mobile::TAB_BAR + 14.0
            } else {
                denial_look::mobile::GESTURE_INSET + 16.0
            };
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(bottom - dy))
                .opacity(p)
                .flex()
                .justify_center()
                .child(denial_look_gpui::chip(&look).child(text.clone()))
        });

        let key_ctx =
            if self.viewer.is_some() && !self.editor.is_open() && !self.sheet.is_open() {
                "Gallery GalleryViewer"
            } else {
                "Gallery"
            };

        div()
            .size_full()
            .relative()
            .key_context(key_ctx)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::back))
            .on_action(cx.listener(Self::prev_media))
            .on_action(cx.listener(Self::next_media))
            .on_action(cx.listener(Self::toggle_favorite_action))
            .on_action(cx.listener(Self::toggle_info_action))
            .on_action(cx.listener(Self::edit_current_action))
            .on_action(cx.listener(Self::delete_current_action))
            .on_action(cx.listener(Self::zoom_in_action))
            .on_action(cx.listener(Self::zoom_out_action))
            .on_action(cx.listener(Self::zoom_reset_action))
            .on_action(cx.listener(Self::focus_search_action))
            .on_action(cx.listener(Self::toggle_playback_action))
            .on_action(cx.listener(Self::mute_action))
            .on_action(cx.listener(Self::seek_back_action))
            .on_action(cx.listener(Self::seek_forward_action))
            .when(hole.is_none(), |root| root.bg(backing(&look)))
            .font(self.font.clone())
            .text_color(solid(look.palette.foreground))
            // The video is under the window, so nothing may lie over it.
            .children(hole.is_none().then(|| {
                AnyView::from(self.browse_layer.clone())
                    .cached(StyleRefinement::default().size_full())
            }))
            .children(
                self.viewer
                    .is_some()
                    .then(|| self.render_viewer(hole, window, now, cx)),
            )
            .children(
                self.editor
                    .is_visible()
                    .then(|| self.render_editor(window, now, cx)),
            )
            .children(notice)
            .children(self.sheet.is_visible().then(|| self.render_sheet(now, cx)))
    }
}

async fn resolve_activation_token<F, E>(rx: Option<F>, cx: &AsyncApp) -> Option<String>
where
    F: std::future::Future<Output = Result<String, E>>,
{
    let rx = rx?;
    futures_lite::future::or(
        async move { rx.await.ok() },
        async {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            None
        },
    )
    .await
}
