//! The browser's window, drawn to Denial's mobile materials (Islands,
//! denial/docs/MOBILE_APP_MATERIALS.md). The home has a search bar and the
//! suggestions; a page has its address in the same bar and Firefox's page
//! under it. The home is ours and shows at once, while Firefox starts behind
//! it. Each tab has a home of its own: an empty one shows nothing else.
//! The tabs and the settings are screens of ours too (`tabs_view`,
//! `settings_view`): Firefox's page lies over the window, and it is hidden
//! while they show, and while they slide in and out (`slide`) a picture of it
//! moves in its place. While a sheet is up (`sheet`), or the menu (`tray`, and
//! `menu` in a wide window), the page lies under the window.
//!
//! On a phone the bar goes up out of sight as a page is scrolled on, and comes
//! back as it is scrolled back (`Browser::advance_bar`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use denial_look::floating;
use denial_look::mobile::{CONTENT_EDGE, GROUP_HEIGHT, ISLAND_GAP, TOUCH};
use denial_look::motion as look_motion;
use denial_look::{
    Appearance, HOVER_FILL, INSET, Look, PRESSED_FILL, SettingsWatch, Spring, Tween, decelerate,
    lerp, lerp_rgb, springs,
};
use denial_look_gpui::input::{self, Submitted, TextInput, press_anywhere};
use denial_look_gpui::{
    Icon, backing, color, control_fill, control_radius, glass_group, icon, island, modal_island,
    say, solid,
};
use denial_look_gpui::{grid_rows, list_state, motion};
use gpui::{
    AnyElement, AnyView, App, AsyncApp, Bounds, ClickEvent, ClipboardItem, Context, Div,
    DragMoveEvent, Entity, FocusHandle, Focusable, Font, FontWeight, HitboxBehavior, ListState,
    LongPressEvent, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, RenderImage,
    ScrollHandle, SharedString, Stateful, StyleRefinement, Subscription, Task, TouchDragEvent,
    TouchPhase, WeakEntity, Window, WindowBackgroundAppearance, WindowHandle, actions, canvas, div,
    prelude::*, px,
};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};

use crate::alive::{self, Count, Swap};
use crate::carried::Carried;
use crate::closed::{self, Closed};
use crate::default;
use crate::engine::{Ask, Engine, Entry, Event, How, List, Pane, Settings, Visited};
use crate::find::Find;
use crate::hero::{self, CardPlace, Hero};
use crate::home::{self, COLUMN, DeskTile, Dragged, Grid};
use crate::hover;
use crate::lists::Listed;
use crate::menu::{self, Choice, Menu};
use crate::notice::{self, Act, Notice, NoticeState};
use crate::page::{Page, Rect};
use crate::preview;
use crate::searches::{self, Searches};
use crate::sheet::Sheet;
use crate::shortcuts::{Own, Saving};
use crate::shuffle::{self, Shuffle, Slot};
use crate::sites::{self, Site, SiteIcon};
use crate::slide::Slide;
use crate::strip::Strip;
use crate::tabs::{self, Screen, Tab};
use crate::tray::{Offer, Tray};
use crate::web_app::WebApp;
use crate::wide::{self, Load};
use crate::windows::{Shared, Windows};

actions!(browser, [Back, Escape]);

/// An icon in the bar.
const ICON: f32 = 22.0;

/// How many of the past searches show while something is typed, under the
/// visited websites (content/suggest.js says how many of those).
const RECENT: usize = 2;
/// Their icons.
const SUGGESTED_ICON: f32 = 20.0;

/// How long the zoom to the tabs waits for a fresh picture of the page.
const PICTURE_WAIT: Duration = Duration::from_millis(160);
/// A picture this new needs no other.
const FRESH: Duration = Duration::from_millis(1000);
/// How long the address says that a page has its usual size again.
const ZOOM_SAID: Duration = Duration::from_millis(1500);
/// How long the zoom's picture stays under the page that takes its place.
const HANDOVER: Duration = Duration::from_millis(120);

/// How far the bar goes for a page that is scrolled on, which takes its place.
const BAR: f32 = INSET + GROUP_HEIGHT + INSET;
/// The bar goes once the page has grown by that much, or after this long.
const GROWS_WITHIN: Duration = Duration::from_millis(120);
/// How opaque a sheet over the page is while there is nothing blurred to show
/// through it, and how long that takes to come.
pub(crate) const UNFROSTED: f32 = 0.97;
const FROST: u64 = 140;
/// How much of the foreground's light is in a dark menu's glass, so that it
/// stands off a black page.
const GLASS_LIGHT: f32 = 0.12;

/// How many rows of a list its button shows.
const DOWNLOADS: usize = 6;
const EXTENSIONS: usize = 12;
/// Wait briefly at launch before decoding saved tab previews in the background
/// so startup and first page paint stay uncontested.
const PREVIEW_START_DELAY: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    Home,
    Page,
    Tabs,
    Settings,
    List,
}

/// What Firefox says once the page can be seen; until then it is hidden, so
/// no tab is shown under another's name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wait {
    Nothing,
    /// A load: that it is somewhere.
    Location,
    /// Another tab: that it is drawn.
    Shown,
}

/// The page behind a sheet as frosted glass shows it (`preview::frost`).
struct Frost {
    picture: Arc<RenderImage>,
    came: Tween,
}

pub struct Browser {
    /// The web app whose window this is; none in the browser's own.
    pub(crate) app: Option<Rc<WebApp>>,
    /// The one that was added last.
    pub(crate) added: Option<String>,
    pub(crate) look: Rc<Look>,
    pub(crate) font: Font,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) search: gpui::Entity<TextInput>,
    /// The search has the keyboard, or had it as the home was left.
    pub(crate) searching: bool,
    pub(crate) searches: Searches,
    /// What is typed, as long as something is suggested for it.
    looked_up: String,
    /// Those of the searches that go with it.
    recent: Vec<SharedString>,
    /// The visited websites that do.
    visited: Vec<Visited>,
    /// The address was typed in as a question came up.
    pub(crate) typing: bool,
    /// Which of all these the arrow keys are on.
    picked: Option<usize>,
    /// The shortcuts on the home.
    pub(crate) sites: Rc<[Site]>,
    pub(crate) saving_sites: Saving,
    /// The one that was removed last, and where it was.
    pub(crate) removed: Option<(usize, Site)>,
    /// The one the pointer drags.
    dragged: u64,
    /// What we ask ourselves, where that comes up, and how often we did.
    pub(crate) own: Option<Own>,
    pub(crate) own_at: Option<gpui::Point<gpui::Pixels>>,
    pub(crate) own_asks: i64,
    pub(crate) view: View,
    pub(crate) tabs: Vec<Tab>,
    /// The tab on screen; there is always one.
    pub(crate) current: i64,
    wait: Wait,
    /// The home is over the current tab's page, to change its address.
    editing: bool,
    /// The address it put in the search.
    given: String,
    /// The newest whole picture of a page, and whose it is. One is kept: they
    /// are several megabytes.
    pub(crate) whole: Option<(i64, Arc<RenderImage>)>,
    /// When the newest picture of the current page was asked for, and when
    /// it came.
    asked: Option<Instant>,
    came: Option<Instant>,
    /// The tabs open as soon as the picture is there.
    opening_tabs: bool,
    pub(crate) hero: Option<Hero>,
    pub(crate) card_place: CardPlace,
    /// The page is over the zoom's picture: it goes shortly.
    drop_hero: bool,
    pub(crate) columns: usize,
    pub(crate) picture_height: f32,
    /// How wide the window is.
    pub(crate) across: f32,
    /// Last seen viewport size, to detect actual window resizes.
    viewport: gpui::Size<gpui::Pixels>,
    /// The current tab's card comes into sight with the next frame.
    reveal: bool,
    menu: Option<Entity<Menu>>,
    /// The page's size was just changed: the address says it, also the usual
    /// one.
    pub(crate) zoom_said: Option<gpui::Task<()>>,
    /// Where Firefox blurs its page for what of ours is over it.
    panes: HashMap<&'static str, Pane>,
    me: WeakEntity<Self>,
    /// A frame with the page showing through the window has been on screen.
    /// Denial's Smithay moves the page under the window at once, and not with
    /// the window's next frame.
    pierced: bool,
    /// Where the page is while it lies under the window.
    under: Option<Bounds<gpui::Pixels>>,
    /// The same on a phone.
    pub(crate) tray: Option<Tray>,
    frost: Option<Frost>,
    /// The settings or a list, on their way in or out, or there.
    slide: Option<Slide>,
    /// The page is over the slide's picture: it goes shortly.
    drop_slide: bool,
    /// The home came to the screen.
    arrived: Tween,
    /// It makes room for a page, on a phone.
    leaves: Option<Tween>,
    /// What stands for a page that is not there yet comes.
    pub(crate) waits: Option<Tween>,
    /// What goes with what is typed was there, in place of the shortcuts.
    suggested: bool,
    /// The bar's row came, from the right (1) or the left (-1).
    turned: (Tween, f32),
    /// The cards make room, or take it.
    pub(crate) shuffle: Option<Shuffle>,
    /// How far the bar went for the page: 0 it is there, 1 it is gone.
    away: Spring,
    /// The page has the bar's room too, which is over the window's edge until
    /// the bar went.
    grown: bool,
    /// What is said at the bottom, and what takes it away.
    notice: Option<OpenNotice>,
    notice_goes: Task<()>,
    pub(crate) closed: Closed,
    pub(crate) listed: Option<Listed>,
    /// The lists of the other tabs.
    pub(crate) lists: Vec<Listed>,
    /// The list whose first rows show in the menu, or are about to.
    brief: Option<List>,
    pub(crate) find: Option<Find>,
    next_tab: i64,
    pub(crate) tab_list: ListState,
    pub(crate) settings: Option<Settings>,
    pub(crate) setting_scroll: ScrollHandle,
    tabs_screen: Entity<TabsScreen>,
    content_screen: Entity<ContentScreen>,
    pending_previews: Vec<(i64, u64)>,
    preview_loader: Task<()>,
    pub(crate) clearing: Clearing,
    /// Its dialog: 0 is gone, 1 there.
    dialog: Spring,
    /// Links from other apps open here.
    pub(crate) is_default: bool,
    /// What the tabs ask, each shown when its tab is.
    pub(crate) asks: Vec<Ask>,
    pub(crate) sheet: Option<Sheet>,
    /// Why there are no pages, once there are none.
    pub(crate) failure: Option<SharedString>,
    page: Option<Page>,
    pub(crate) engine: Option<Engine>,
    /// What the page and the engine are of.
    shared: Option<Shared>,
    pub(crate) status_top: f32,
    keyboard: Keyboard,
    /// The page has the whole screen, without the bar.
    fullscreen: bool,
    /// An extension's popup is floating over the page or home.
    extension_popup: bool,
    /// Where the page currently sits in logical pixels while shown (whether
    /// over or under GPUI), for positioning Firefox blur panes under popups.
    page_place: Option<Bounds<gpui::Pixels>>,
    /// The window has room for what `wide` puts in it.
    pub(crate) wide: bool,
    /// Its pages are a phone's.
    pub(crate) phone: bool,
    /// The tabs of a wide window's bar.
    pub(crate) strip: Strip,
    /// The one of them that is dragged out of the window.
    pub(crate) carried: Option<Carried>,
    /// Its line while a page loads.
    pub(crate) load: Option<Load>,
    /// How much its address is typed in: 0 not, 1 it is.
    pub(crate) typed: Spring,
    _settings: Task<()>,
    _events: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// An active notice, drawn inline over GPUI screens or in a popup over Firefox.
struct OpenNotice {
    state: Entity<NoticeState>,
    popup: Option<WindowHandle<Notice>>,
    layout: notice::Layout,
    opening: bool,
}

/// The on-screen keyboard, which Denial tells the height of: what is at the
/// window's bottom rides on it, and the page ends over it.
struct Keyboard {
    from: f32,
    to: f32,
    motion: Tween,
}

impl Keyboard {
    fn height(&self) -> f32 {
        let at = decelerate(self.motion.progress(Instant::now()));
        lerp(self.from, self.to, at)
    }

    fn moving(&self) -> bool {
        self.motion.running(Instant::now())
    }

    /// What it takes of the page: all it will once it is up, and nothing
    /// before, so that the page is laid out once each way.
    fn over_page(&self) -> f32 {
        if self.moving() { 0.0 } else { self.to }
    }
}

/// Where deleting the browsing data is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Clearing {
    No,
    /// The dialog is up.
    Asked,
    Running,
    Done,
}

impl Focusable for Browser {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Whether this is a phone or a tablet: the mobile shell says so, and on
/// other sessions the device tree does (a PC has neither).
fn is_phone() -> bool {
    let chassis = std::fs::read("/proc/device-tree/chassis-type").ok();
    let profile = std::env::var("DENIAL_SHELL_PROFILE").ok();
    is_phone_from(chassis.as_deref(), profile.as_deref())
}

fn is_phone_from(chassis: Option<&[u8]>, shell_profile: Option<&str>) -> bool {
    if shell_profile.is_some_and(|profile| profile.trim().eq_ignore_ascii_case("mobile")) {
        return true;
    }
    chassis.is_some_and(|kind| {
        matches!(
            kind.trim_ascii_end(),
            b"handset\0" | b"handset" | b"tablet\0" | b"tablet"
        )
    })
}

/// Loads Denial's look, forcing an opaque window backing when the session asks
/// for opaque windows (`DENIAL_OPAQUE_WINDOWS=1`).
pub(crate) fn load_look() -> Look {
    let mut look = Look::load();
    if std::env::var("DENIAL_OPAQUE_WINDOWS").as_deref() == Ok("1") {
        look.window_alpha = 1.0;
    }
    look
}

/// What a new window opens with.
#[derive(Default)]
pub struct Content {
    /// Those of the last time.
    pub tabs: Vec<Tab>,
    /// A tab of the window Firefox knows by this name.
    pub moved: Option<(Tab, String)>,
    /// Opened in an empty tab, if there is one.
    pub address: String,
    pub private: bool,
}

impl Browser {
    /// The window of `app`, or one of the browser's, with `content` in it.
    pub fn new(
        app: Option<Rc<WebApp>>,
        content: Content,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let look = Rc::new(load_look());
        let font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
        let search = cx.new(|cx| TextInput::new(say("Search or enter address"), &look, 1, cx));
        let search_focus = search.focus_handle(cx);
        let mut subscriptions = vec![
            cx.subscribe_in(
                &search,
                window,
                |this, search, _: &Submitted, window, cx| {
                    let text = match this.picked.and_then(|at| this.suggested_at(at)) {
                        Some(picked) => picked.to_string(),
                        None => search.read(cx).text().trim().to_owned(),
                    };
                    if !text.is_empty() {
                        this.open(&text, window, cx);
                    }
                },
            ),
            cx.observe(&search, |this, _, cx| this.suggest(cx)),
            cx.on_focus(&search_focus, window, |this, _, cx| {
                if this.view == View::Home && !this.searching {
                    this.searching = true;
                    cx.notify();
                }
            }),
            cx.on_blur(&search_focus, window, |this, _, cx| {
                if this.view != View::Tabs && this.searching {
                    this.searching = false;
                    cx.notify();
                }
            }),
            cx.observe_window_bounds(window, |this, window, cx| {
                let size = window.viewport_size();
                if this.viewport != size {
                    this.viewport = size;
                    if this.sheet.as_ref().is_some_and(Sheet::is_menu) {
                        this.answer(None, None, window, cx);
                        this.sheet = None;
                    }
                }
                cx.notify();
            }),
            cx.observe_window_activation(window, |_, window, cx| {
                if window.is_window_active() {
                    Windows::used(cx.entity_id(), cx);
                }
            }),
        ];
        if window.handle_keyboard_inset() {
            subscriptions.push(cx.observe_keyboard_inset(window, |this, window, cx| {
                let inset = window.keyboard_inset();
                this.keyboard = Keyboard {
                    from: this.keyboard.height(),
                    to: f32::from(inset.height),
                    motion: this.look.tween(inset.duration.as_millis() as u64),
                };
                cx.notify();
            }));
        }
        let (status_top, insets) =
            denial_look_gpui::under_status_bar(window, cx, |this: &mut Self| &mut this.status_top);
        subscriptions.extend(insets);
        let (events, received) = async_channel::unbounded();
        let Content {
            mut tabs,
            moved,
            address,
            private,
        } = content;
        let current = tabs.len() as i64 + 1;
        // Without another window's tab, an empty one to start in.
        let from = moved.map(|(mut tab, from)| {
            let old = std::mem::replace(&mut tab.id, current);
            tab.opener = None;
            tabs.push(tab);
            (from, old)
        });
        if from.is_none() {
            tabs.push(Tab::new(current, ""));
        }
        let keys: Vec<_> = tabs.iter().map(|tab| (tab.id, tab.key)).collect();
        let columns = Self::columns(window);
        let keyboard = Keyboard {
            from: 0.0,
            to: 0.0,
            motion: look.tween(0),
        };
        let browser_entity = cx.entity();
        let tabs_screen = cx.new(|cx| {
            cx.observe(&browser_entity, |_, _, cx| cx.notify()).detach();
            TabsScreen {
                browser: browser_entity.downgrade(),
            }
        });
        let content_screen = cx.new(|cx| {
            cx.observe(&browser_entity, |_, _, cx| cx.notify()).detach();
            ContentScreen {
                browser: browser_entity.downgrade(),
            }
        });
        let mut browser = Self {
            app,
            added: None,
            tray: None,
            frost: None,
            slide: None,
            drop_slide: false,
            arrived: look.tween(home::ARRIVES),
            leaves: None,
            waits: None,
            suggested: false,
            turned: (look.tween(0), 1.0),
            shuffle: None,
            away: look.spring(springs::SETTLE, 0.0),
            dialog: look.spring(springs::SETTLE, 0.0),
            grown: false,
            strip: Strip::new(&look),
            carried: None,
            load: None,
            typed: look.spring(springs::SNAPPY, 0.0),
            look,
            keyboard,
            fullscreen: false,
            extension_popup: false,
            page_place: None,
            wide: Self::is_wide(window),
            phone: is_phone(),
            font,
            focus_handle: cx.focus_handle(),
            search,
            searching: false,
            searches: Searches::load(),
            looked_up: String::new(),
            recent: Vec::new(),
            visited: Vec::new(),
            typing: false,
            picked: None,
            sites: sites::load(),
            saving_sites: None,
            removed: None,
            dragged: 0,
            own: None,
            own_at: None,
            own_asks: 0,
            view: View::Home,
            current,
            wait: Wait::Nothing,
            editing: false,
            given: String::new(),
            whole: None,
            asked: None,
            came: None,
            opening_tabs: false,
            hero: None,
            card_place: CardPlace::default(),
            drop_hero: false,
            columns,
            picture_height: 0.0,
            across: 0.0,
            viewport: window.viewport_size(),
            reveal: false,
            menu: None,
            zoom_said: None,
            panes: HashMap::new(),
            me: cx.weak_entity(),
            pierced: false,
            under: None,
            notice: None,
            notice_goes: Task::ready(()),
            closed: Closed::load(),
            listed: None,
            lists: Vec::new(),
            brief: None,
            find: None,
            next_tab: current + 1,
            tab_list: list_state(grid_rows(tabs.len(), columns)),
            tabs,
            settings: None,
            setting_scroll: ScrollHandle::new(),
            tabs_screen,
            content_screen,
            pending_previews: keys,
            preview_loader: Task::ready(()),
            clearing: Clearing::No,
            is_default: false,
            asks: Vec::new(),
            sheet: None,
            failure: None,
            page: None,
            engine: None,
            shared: None,
            status_top,
            _settings: cx.spawn(async move |this, cx| Self::follow_settings(this, cx).await),
            _events: cx.spawn_in(window, async move |this, cx| {
                while let Ok(event) = received.recv().await {
                    let taken = this.update_in(cx, |view, window, cx| view.take(event, window, cx));
                    if taken.is_err() {
                        return;
                    }
                }
            }),
            _subscriptions: subscriptions,
        };
        let first = match &browser.app {
            Some(app) => app.url.clone(),
            None => {
                browser.schedule_previews(cx);
                address
            }
        };
        if let Err(error) = browser.start(events, window, cx) {
            eprintln!("vector5: {error}");
            browser.failure = Some(error.to_string().into());
        } else if let Some((from, old)) = from {
            if let (Some(engine), Some(tab)) = (&browser.engine, browser.tabs.last())
                && tab.live
            {
                engine.adopt(tab, &from, old);
            }
            browser.select(current, window, cx);
        } else if !first.is_empty() {
            if let Some(tab) = browser.tabs.last_mut() {
                tab.private = private;
            }
            browser.open(&first, window, cx);
        }
        browser
    }

    /// Opens what another app sent, in a tab of its own.
    pub fn open_from_outside(
        &mut self,
        address: &str,
        private: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_picture();
        self.close_menu(cx);
        let empty = self
            .current_tab()
            .is_some_and(|tab| tab.is_empty() && !tab.private && !private);
        if !empty {
            self.add_tab();
            if let Some(tab) = self.tabs.last_mut() {
                tab.private = private;
            }
            self.tabs_changed(cx);
        }
        self.open(address, window, cx);
    }

    /// Prunes stale preview files immediately and decodes saved tab previews
    /// after a short startup grace period (or immediately when Tabs opens).
    fn schedule_previews(&mut self, cx: &mut Context<Self>) {
        Windows::prune_previews(cx);
        if self.pending_previews.is_empty() {
            return;
        }
        self.preview_loader = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PREVIEW_START_DELAY).await;
            let _ = this.update(cx, |view, cx| view.load_pending_previews(cx));
        });
    }

    /// Brings back the pictures the last tabs were left with.
    fn load_pending_previews(&mut self, cx: &mut Context<Self>) {
        let tabs = std::mem::take(&mut self.pending_previews);
        if tabs.is_empty() {
            return;
        }
        self.preview_loader = cx.spawn(async move |this, cx| {
            for (id, key) in tabs {
                let kept = cx.background_spawn(async move { preview::kept(key) }).await;
                let Some(kept) = kept else {
                    continue;
                };
                let taken = this.update(cx, |view, cx| {
                    if let Some(tab) = view.tab_mut(id)
                        && tab.preview.is_none()
                    {
                        tab.preview = Some(kept);
                        if view.view == View::Tabs || view.hero.is_some() {
                            cx.notify();
                        }
                    }
                });
                if taken.is_err() {
                    return;
                }
            }
        });
    }

    /// Releases `image`'s GPU texture once nothing in the browser holds it.
    pub(crate) fn release_image(
        &self,
        image: Option<Arc<RenderImage>>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(image) = image else {
            return;
        };
        let still_used = self
            .whole
            .as_ref()
            .is_some_and(|(_, whole)| Arc::ptr_eq(whole, &image))
            || self
                .hero
                .as_ref()
                .and_then(|hero| hero.picture.as_ref())
                .is_some_and(|picture| Arc::ptr_eq(picture, &image))
            || self
                .slide
                .as_ref()
                .and_then(|slide| slide.picture.as_ref())
                .is_some_and(|picture| Arc::ptr_eq(picture, &image))
            || self
                .shuffle
                .as_ref()
                .and_then(|shuffle| shuffle.gone.as_ref())
                .and_then(|(_, tab)| tab.preview.as_ref())
                .is_some_and(|preview| Arc::ptr_eq(preview, &image))
            || self
                .tabs
                .iter()
                .filter_map(|tab| tab.preview.as_ref())
                .any(|preview| Arc::ptr_eq(preview, &image));
        if !still_used {
            cx.drop_image(image, window);
        }
    }

    /// Writes the current search history snapshot on a background thread.
    pub(crate) fn save_searches(&self, cx: &mut Context<Self>) {
        let searches = self.searches.clone();
        Windows::share(cx, move |other, cx| {
            other.searches = searches.clone();
            cx.notify();
        });
        let saved = self.searches.snapshot();
        cx.background_spawn(async move { searches::write_snapshot(saved) })
            .detach();
    }

    /// Makes the page's place in the window and starts Firefox on it.
    fn start(
        &mut self,
        events: async_channel::Sender<Event>,
        window: &mut Window,
        cx: &mut App,
    ) -> std::io::Result<()> {
        let other = || std::io::Error::other("the browser needs Wayland");
        let display = match HasDisplayHandle::display_handle(window)
            .map_err(std::io::Error::other)?
            .as_raw()
        {
            RawDisplayHandle::Wayland(handle) => handle.display.as_ptr(),
            _ => return Err(other()),
        };
        let surface = match HasWindowHandle::window_handle(window)
            .map_err(std::io::Error::other)?
            .as_raw()
        {
            RawWindowHandle::Wayland(handle) => handle.surface.as_ptr(),
            _ => return Err(other()),
        };
        let shared = unsafe { Windows::shared(display, self.phone, cx) }?;
        let name = shared.firefox.name();
        // The page leaves the window before the window closes: see `close`.
        let page = unsafe { shared.screen.page(surface, &name, self.page_rect(window)) }?;
        self.page = Some(page);
        let app = self.app.as_ref().map(|app| app.url.as_str());
        self.engine = Some(shared.firefox.open(&name, app, events)?);
        self.shared = Some(shared);
        Ok(())
    }

    pub fn id(&self) -> gpui::EntityId {
        self.me.entity_id()
    }

    /// Whether Firefox is gone, and no page of this window comes back.
    pub fn stopped(&self) -> bool {
        self.engine.is_none()
    }

    /// Takes the page out of the window, which closes.
    pub fn close(&mut self, cx: &mut App) {
        Windows::drop_carry(self.id(), cx);
        if self.app.is_none() {
            // One without a Firefox has another in its place already.
            if !self.stopped() {
                self.pass_closed(cx);
            }
            Windows::save_closing(self, cx);
            self.save_shortcuts_now();
        }
        if let Some(open) = self.notice.take()
            && let Some(popup) = open.popup
        {
            let _ = popup.update(cx, |_, window, _| window.remove_window());
        }
        self.engine = None;
        let mut page = self.page.take();
        if let Some(page) = &mut page {
            page.show(false);
        }
        self.shared = None;
        Windows::closed(self.id(), page, cx);
    }

    /// Takes Denial's look afresh whenever its settings change.
    async fn follow_settings(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        let mut watch = match SettingsWatch::new() {
            Ok(watch) => watch,
            Err(error) => return eprintln!("vector5: following Denial's settings: {error}"),
        };
        loop {
            if let Err(error) = watch.changed().await {
                return eprintln!("vector5: following Denial's settings: {error}");
            }
            let look = cx.background_spawn(async { load_look() }).await;
            let taken = this.update(cx, |view, cx| {
                view.font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
                view.search.update(cx, |input, cx| input.restyle(&look, cx));
                view.look = Rc::new(look);
                if let Some(open) = &view.notice {
                    let look = view.look.clone();
                    let font = view.font.clone();
                    open.state
                        .update(cx, |state, cx| state.restyle(look, font, cx));
                    if let Some(popup) = open.popup {
                        let _ = popup.update(cx, |_, _, cx| cx.notify());
                    }
                }
                view.reset_bar();
                cx.notify();
            });
            if taken.is_err() {
                return;
            }
        }
    }

    fn take(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Location {
                tab,
                url,
                site,
                outside,
                back,
                forward,
            } => {
                let was_wait = self.wait;
                let Some(at) = self.told_of(tab) else {
                    return;
                };
                let was_host = at.host.clone();
                let was_secure = at.secure;
                at.go(url);
                if let Some(site) = site {
                    at.host = site.into();
                    at.secure = true;
                }
                let same_side = at.outside == outside;
                at.outside = outside;
                at.can_go_back = back;
                at.can_go_forward = forward;
                let bar_same = at.host == was_host && at.secure == was_secure && same_side;
                self.save_soon(cx);
                // There is something of it to show.
                self.seen(tab);
                if !self.wide
                    && matches!(self.view, View::Page | View::Home)
                    && self.hero.is_none()
                    && (tab != self.current
                        || (self.view == View::Page && was_wait == self.wait && bar_same))
                {
                    return;
                }
            }
            Event::Preview {
                tab,
                path,
                width,
                height,
            } => return self.take_preview(tab, path, width, height, cx),
            Event::Carried {
                tab,
                path,
                width,
                height,
            } => return self.take_carried(tab, path, (width, height), window, cx),
            Event::Title { tab, title } => {
                let Some(at) = self.told_of(tab) else {
                    return;
                };
                if title.is_empty() || at.title == title {
                    return;
                }
                at.title = title.into();
                self.save_soon(cx);
                // Phone Page/Home bars show the host, never the page title.
                if !self.wide && matches!(self.view, View::Page | View::Home) && self.hero.is_none()
                {
                    return;
                }
            }
            Event::Loading { tab, on } => {
                let Some(at) = self.told_of(tab) else {
                    return;
                };
                if at.loading == on {
                    return;
                }
                at.loading = on;
                if on && tab == self.current {
                    // Another page starts with its address in sight.
                    self.move_bar(false, cx);
                }
                if tab != self.current
                    && !self.wide
                    && matches!(self.view, View::Page | View::Home)
                    && self.hero.is_none()
                {
                    return;
                }
            }
            Event::Scrolled { tab, away } => {
                if tab == self.current {
                    self.move_bar(away, cx);
                }
                return;
            }
            Event::Grown(tab) => {
                if tab == self.current && self.grown {
                    self.bar_goes(cx);
                }
                return;
            }
            Event::Icon { tab, png } => {
                let Some(at) = self.told_of(tab) else {
                    return;
                };
                at.icon = Some(tabs::site_icon(png.clone()));
                let host = at.host.clone();
                if self.app.is_some() {
                    return;
                }
                let icon = SiteIcon::new(png, true);
                self.take_site_icon(|site| site.is_at(&host), icon, cx);
                self.save_soon(cx);
            }
            Event::Shown(tab) => {
                if self.wait == Wait::Shown {
                    self.seen(tab);
                }
            }
            Event::Opened {
                tab,
                from,
                popup,
                behind,
            } => {
                let mut opened = Tab::new(tab, "");
                opened.popup = popup;
                opened.private = from
                    .and_then(|from| self.told_of(from))
                    .is_some_and(|tab| tab.private);
                opened.live = true;
                opened.at_home = false;
                opened.opener = from;
                let after = from
                    .and_then(|from| self.tabs.iter().position(|tab| tab.id == from))
                    .map_or(self.tabs.len(), |at| at + 1);
                self.tabs.insert(after, opened);
                self.tabs_changed(cx);
                // An app has no other way to a tab.
                let shows = self.app.is_some()
                    || (!behind && self.view == View::Page && Some(self.current) == from);
                if shows {
                    self.ask_picture();
                    self.select(tab, window, cx);
                }
            }
            Event::Front(tab) => {
                let on_screen = self.view == View::Page && self.current == tab;
                if self.tab(tab).is_some() && !on_screen {
                    self.ask_picture();
                    self.select(tab, window, cx);
                }
                window.activate_window();
            }
            Event::Closed(tab) => {
                self.lose_carried(tab, window);
                if let Some(at) = self.told_of(tab) {
                    // Should it come back, its page loads again.
                    at.live = false;
                }
                self.drop_tab(tab, window, cx);
            }
            Event::Gone(tab) => {
                let Some(at) = self.told_of(tab) else {
                    return;
                };
                at.live = false;
                at.loading = false;
                at.pip = false;
                at.pip_available = false;
                if self.current == tab && self.view == View::Page {
                    let app = self.app.is_some();
                    self.go(if app { View::Home } else { View::Tabs }, cx);
                }
            }
            Event::Settings(settings) => {
                self.settings = Some(settings);
                if self.view != View::Settings {
                    return;
                }
            }
            Event::Searched(search) => {
                if self.searches.add(search) {
                    self.save_searches(cx);
                    self.find_searches(cx);
                }
                return;
            }
            Event::SiteIcon { url, png, inset } => {
                let icon = SiteIcon::new(png, inset);
                return self.take_site_icon(|site| site.url == url, icon, cx);
            }
            Event::Suggested(text, sites) => {
                if self.looked_up != text {
                    return;
                }
                self.visited = sites;
            }
            Event::Cleared => self.clearing = Clearing::Done,
            Event::Ask(ask) => match self.asks.iter_mut().find(|other| other.id == ask.id) {
                Some(other) => {
                    if let Some(sheet) = &mut self.sheet
                        && sheet.ask.id == ask.id
                    {
                        sheet.change((*ask).clone());
                    }
                    *other = *ask;
                }
                None => {
                    self.close_notice(cx);
                    // Its sheet is frosted with it.
                    if ask.tab == Some(self.current) {
                        self.ask_picture();
                    }
                    self.asks.push(*ask);
                }
            },
            Event::Fullscreen(on) => {
                self.fullscreen = on;
                self.reset_bar();
                if window.is_fullscreen() != on {
                    window.toggle_fullscreen();
                }
            }
            Event::Unask(id) => self.asks.retain(|ask| ask.id != id),
            Event::List(list, rows) => self.take_list(list, rows),
            Event::Brief(list, rows) => return self.take_brief(list, rows, cx),
            Event::ShowList(list) => self.open_screen(Screen::List(list), window, cx),
            Event::Open { url, how } if self.app.is_some() => {
                self.open_in_browser(url, how == How::Private, cx);
            }
            Event::WebApp { name, url, png } => {
                return self.take_web_app(name, url, png, window, cx);
            }
            Event::Open { url, how } => {
                self.close_menu(cx);
                match how {
                    How::Here => {
                        let tab = self.current_tab();
                        if tab.is_some_and(|tab| tab.private) {
                            self.add_tab();
                        }
                        self.open(&url, window, cx);
                    }
                    How::NewTab | How::Private => self.open_beside(&url, how == How::Private, cx),
                }
            }
            Event::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.say_notice(say("Copied"), None, window, cx);
            }
            Event::Launch(what) => {
                self.close_menu(cx);
                if what.starts_with('/') {
                    cx.open_with_system(&PathBuf::from(what));
                } else {
                    cx.open_url(&what);
                }
            }
            Event::Reveal(path) => {
                self.close_menu(cx);
                self.reveal_file(PathBuf::from(path), window, cx);
            }
            Event::Starred { tab, on } => {
                if let Some(tab) = self.told_of(tab) {
                    tab.starred = on;
                }
                return;
            }
            Event::Pip {
                tab,
                available,
                active,
            } => {
                let Some(at) = self.tab_mut(tab) else {
                    return;
                };
                if at.pip_available == available && at.pip == active {
                    return;
                }
                at.pip_available = available;
                at.pip = active;
                if !self.wide {
                    return;
                }
            }
            Event::Popup(open) => {
                self.extension_popup = open;
                if open {
                    self.leave_brief();
                    self.menu = None;
                    self.close_tray(cx);
                    if let Some(find) = self.find.take()
                        && let Some(engine) = &self.engine
                    {
                        engine.find(find.tab, "", false);
                    }
                    self.editing = false;
                    let leave_view = match self.view {
                        View::Tabs => true,
                        View::List | View::Settings => !self.has_screen_tabs(),
                        View::Home | View::Page => false,
                    };
                    if leave_view {
                        let old = self.hero.take().and_then(|hero| hero.picture);
                        self.release_image(old, Some(window), cx);
                        if self.current_tab().is_some_and(|tab| tab.at_home) {
                            self.go(View::Home, cx);
                        } else {
                            self.select(self.current, window, cx);
                        }
                    } else {
                        self.show_page();
                    }
                    window.focus(&self.focus_handle, cx);
                } else {
                    self.show_page();
                }
            }
            Event::Zoomed {
                tab,
                percent,
                usual,
                asked,
            } => {
                let current = tab == self.current;
                let Some(tab) = self.told_of(tab) else {
                    return;
                };
                if tab.zoom == percent && tab.zoomed != usual && !asked {
                    return;
                }
                tab.zoom = percent;
                tab.zoomed = !usual;
                if asked && current {
                    self.zoom_said = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(ZOOM_SAID).await;
                        let _ = this.update(cx, |view, cx| {
                            view.zoom_said = None;
                            cx.notify();
                        });
                    }));
                }
            }
            Event::Sharing { tab, what } => {
                if let Some(tab) = self.told_of(tab) {
                    tab.sharing = what;
                }
            }
            Event::Found { tab, at, of } => self.found(tab, at, of),
            Event::Notice { id, text, button } => {
                if !window.is_window_active()
                    && let Some(engine) = &self.engine
                {
                    engine.alert(id);
                }
                let button = button.map(|label| (label, Act::Firefox(id)));
                self.say_notice(text, button, window, cx);
            }
            Event::Stopped => {
                if let Some(open) = self.notice.take()
                    && let Some(popup) = open.popup
                {
                    cx.defer(move |cx| {
                        let _ = popup.update(cx, |_, window, _| window.remove_window());
                    });
                }
                self.engine = None;
                self.extension_popup = false;
                self.asks.clear();
                self.failure = Some(say(match self.app {
                    Some(_) => "Firefox has stopped. Open the app again.",
                    None => "Firefox has stopped. Open the browser again.",
                }));
                self.go(View::Home, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn tab(&self, id: i64) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    fn tab_mut(&mut self, id: i64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    /// The tab Firefox says something of. Also one that may come back: out of
    /// the row with the pointer, or closed. Its page goes on meanwhile.
    fn told_of(&mut self, id: i64) -> Option<&mut Tab> {
        let out = self.carried.as_mut().and_then(Carried::tab_out);
        let closed = self.closed.iter_mut();
        let mut all = self.tabs.iter_mut().chain(out).chain(closed);
        all.find(|tab| tab.id == id)
    }

    pub(crate) fn current_tab(&self) -> Option<&Tab> {
        self.tab(self.current)
    }

    /// Tabs came or went.
    fn tabs_changed(&mut self, cx: &mut Context<Self>) {
        let tabs = &self.tabs;
        self.lists.retain(|listed| listed.is_of(tabs));
        self.fit_tab_list();
        self.save_soon(cx);
    }

    fn fit_tab_list(&mut self) {
        // What stays keeps its place in the scroll.
        let had = self.tab_list.item_count();
        let leaving = self.shuffle.as_ref().map_or(0, |shuffle| shuffle.rows);
        let rows = grid_rows(self.tabs.len(), self.columns).max(leaving);
        if rows < had {
            self.tab_list.splice(rows..had, 0);
        } else if rows > had {
            self.tab_list.splice(had..had, rows - had);
        }
    }

    /// Where the cards are on screen, if they are to go from there to new
    /// places.
    fn places(&self) -> Option<HashMap<i64, Slot>> {
        let still = self.view == View::Tabs && self.hero.is_none();
        still.then(|| {
            let cards = self.tabs.iter().enumerate();
            cards
                .map(|(index, tab)| {
                    let (x, y) = shuffle::slot(index, self.columns);
                    let offset = self.shuffle.as_ref().and_then(|on| on.offset(tab.id));
                    let (right, down) = offset.unwrap_or_default();
                    (tab.id, (x + right, y + down))
                })
                .collect()
        })
    }

    /// Has the cards go to their new places from `places`. The list keeps the
    /// `rows` it had until they are there.
    fn shuffle(
        &mut self,
        places: &HashMap<i64, Slot>,
        rows: usize,
        gone: Option<(usize, Tab)>,
        cx: &mut Context<Self>,
    ) {
        let next = Shuffle::new(places, &self.tabs, self.columns, rows, gone, &self.look);
        let before = self.shuffle.replace(next);
        self.release_shuffle(before, None, cx);
        self.fit_tab_list();
        cx.notify();
    }

    fn release_shuffle(
        &mut self,
        shuffle: Option<Shuffle>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let gone = shuffle.and_then(|shuffle| shuffle.gone);
        self.release_image(gone.and_then(|(_, tab)| tab.preview), window, cx);
    }

    pub(crate) fn save_soon(&mut self, cx: &mut Context<Self>) {
        if self.app.is_none() {
            Windows::save_soon(cx);
        }
    }

    /// `tab` can be seen now.
    fn seen(&mut self, tab: i64) {
        if self.current == tab {
            self.wait = Wait::Nothing;
            self.show_page();
        }
    }

    /// Opens an address or looks words up, in the tab whose home it is.
    pub(crate) fn open(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_extension_popup();
        let Some(engine) = &self.engine else {
            return;
        };
        let id = self.current;
        let Some(tab) = self.tab(id) else {
            return;
        };
        engine.select(Some(id));
        engine.load(tab, text);
        if let Some(tab) = self.tab_mut(id) {
            tab.go(text.to_owned());
            tab.title = SharedString::default();
            tab.at_home = false;
            tab.live = true;
            tab.loading = true;
            tab.pip_available = false;
        }
        let old = self.whole.take().map(|(_, whole)| whole);
        self.release_image(old, Some(window), cx);
        // The page that is still in sight stays until the next one is there.
        if !self.over_page() {
            self.wait = Wait::Location;
        }
        self.go(View::Page, cx);
        window.focus(&self.focus_handle, cx);
    }

    /// The address is changed over its page, which stays in sight: a wide
    /// window has room for both.
    fn over_page(&self) -> bool {
        self.wide && self.editing && self.view == View::Home
    }

    /// Leaves the address as it is.
    fn stop_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.over_page() || self.wait != Wait::Nothing {
            return self.select(self.current, window, cx);
        }
        window.focus(&self.focus_handle, cx);
        self.go(View::Page, cx);
    }

    /// An empty tab in a wide window waits for an address. On a phone that
    /// would bring the keyboard up over the sites.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let empty = self.current_tab().is_some_and(Tab::shows_home);
        let focus = if self.wide && empty {
            self.search.focus_handle(cx)
        } else {
            self.focus_handle.clone()
        };
        window.focus(&focus, cx);
    }

    /// Shows a tab: its page, or its home.
    pub(crate) fn select(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let of = |tab: &Tab| (tab.at_home, tab.shown_screen());
        let Some((home, screen)) = self.tab(id).map(of) else {
            return;
        };
        let comes = self.current != id || self.view != View::Home;
        // Or an empty tab's home would pass for an address over the old page.
        self.editing = false;
        if self.current != id {
            self.close_extension_popup();
            self.reset_bar();
        }
        self.current = id;
        self.focus(window, cx);
        if let Some(screen) = screen
            && self.engine.is_some()
        {
            return self.show_screen(screen, window, cx);
        }
        if home {
            if self.desk() && comes {
                self.arrived = self.look.tween(home::ARRIVES);
            }
            return self.go(View::Home, cx);
        }
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            return;
        };
        let Some(engine) = &self.engine else {
            return self.go(View::Home, cx);
        };
        engine.select(Some(id));
        if tab.live {
            self.wait = Wait::Shown;
        } else {
            engine.load(tab, &tab.url);
            tab.live = true;
            tab.loading = true;
            tab.can_go_back = false;
            tab.can_go_forward = false;
            self.wait = Wait::Location;
        }
        self.go(View::Page, cx);
    }

    /// Opens a tab from its card, which grows into it.
    pub(crate) fn zoom_in(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        let (picture, home) = (self.picture(tab), tab.shows_home());
        let (mut hero, replaced) = match self.hero.take() {
            // Back to the page it is still leaving.
            Some(hero) if hero.tab == id => (hero, None),
            other => (
                Hero::new(id, picture, &self.look, true),
                other.and_then(|hero| hero.picture),
            ),
        };
        hero.starting = false;
        hero.finishing = false;
        hero.under_home = false;
        hero.home = home;
        hero.head_for(false);
        self.hero = Some(hero);
        self.release_image(replaced, Some(window), cx);
        self.select(id, window, cx);
    }

    /// Opens the tabs, the page shrinking into its card. It takes a picture
    /// of the page first, which `ask_picture` had made as the finger came
    /// down, and does not wait long for it.
    fn open_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load_pending_previews(cx);
        window.focus(&self.focus_handle, cx);
        if self.view != View::Page || self.wait != Wait::Nothing {
            return self.zoom_out(cx);
        }
        self.ask_picture();
        if self.asked.is_none() {
            return self.zoom_out(cx);
        }
        self.opening_tabs = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PICTURE_WAIT).await;
            let _ = this.update(cx, |view, cx| {
                if view.opening_tabs {
                    view.zoom_out(cx);
                }
            });
        })
        .detach();
    }

    fn zoom_out(&mut self, cx: &mut Context<Self>) {
        self.load_pending_previews(cx);
        self.opening_tabs = false;
        let over_page = self.over_page();
        let from_page = over_page || self.view == View::Page;
        let tab = self.current_tab();
        let picture = tab.and_then(|tab| self.picture(tab));
        let home = tab.is_some_and(Tab::shows_home);
        let (mut hero, replaced) = match self.hero.take() {
            Some(hero) if hero.tab == self.current => (hero, None),
            other => (
                Hero::new(self.current, picture, &self.look, false),
                other.and_then(|hero| hero.picture),
            ),
        };
        hero.finishing = false;
        hero.home = home;
        // Its home was over the page, to change the address.
        hero.under_home = !home && !over_page && self.view == View::Home;
        if from_page && self.wait == Wait::Nothing && !hero.moving() {
            // The page goes once a frame with its picture is on screen; see
            // `render`.
            hero.starting = true;
        } else {
            hero.head_for(true);
        }
        self.hero = Some(hero);
        self.release_image(replaced, None, cx);
        self.editing = false;
        self.go(View::Tabs, cx);
        self.reveal = true;
    }

    /// Has Firefox draw the page for its card, unless it just did.
    pub(crate) fn ask_picture(&mut self) {
        let fresh = self.came.is_some_and(|came| came.elapsed() < FRESH);
        if self.view != View::Page || self.wait != Wait::Nothing || self.asked.is_some() || fresh {
            return;
        }
        if let Some(engine) = &self.engine {
            engine.preview(self.current, preview::SCALE);
            self.asked = Some(Instant::now());
        }
    }

    fn take_preview(
        &mut self,
        id: i64,
        path: PathBuf,
        width: u32,
        height: u32,
        cx: &mut Context<Self>,
    ) {
        self.asked = None;
        let app = self.app.is_some();
        let Some(key) = self
            .tab(id)
            .map(|tab| (!tab.private && !app).then_some(tab.key))
        else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let taken = cx
                .background_spawn(async move { preview::take(&path, width, height) })
                .await;
            let whole = match taken {
                Ok(whole) => whole,
                Err(error) => return eprintln!("vector5: a preview: {error}"),
            };
            let picture = whole.clone();
            let _ = this.update(cx, |view, cx| {
                let old = view.whole.replace((id, picture)).map(|(_, whole)| whole);
                view.release_image(old, None, cx);
                view.came = Some(Instant::now());
                if let Some(slide) = &mut view.slide
                    && slide.tab == id
                    && slide.picture.is_none()
                {
                    slide.picture = view.whole.as_ref().map(|(_, whole)| whole.clone());
                }
                if view.over_the_page() {
                    view.make_frost(cx);
                }
                if view.opening_tabs {
                    view.zoom_out(cx);
                }
                cx.notify();
            });
            let card = cx
                .background_spawn(async move { preview::card(&whole) })
                .await;
            let save = card.clone().zip(key);
            let _ = this.update(cx, |view, cx| {
                if let Some(tab) = view.tab_mut(id) {
                    let old = std::mem::replace(&mut tab.preview, card);
                    view.release_image(old, None, cx);
                    if view.view == View::Tabs || view.hero.is_some() {
                        cx.notify();
                    }
                } else {
                    view.release_image(card, None, cx);
                }
            });
            if let Some((image, key)) = save {
                cx.background_spawn(async move {
                    if let Err(error) = preview::keep(&image, key) {
                        eprintln!("vector5: keeping a preview: {error}");
                    }
                })
                .detach();
            }
        })
        .detach();
    }

    /// Closes a tab, which may come back: Firefox keeps it for as long as the
    /// notice that offers that is up.
    pub(crate) fn close_tab(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if id == self.current {
            self.close_extension_popup();
        }
        let Some(at) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        self.let_go();
        if self.tabs.len() == 1 && self.closes_empty(cx) {
            // Another window can bring it back.
            let tab = &self.tabs[at];
            if self.comes_back(tab) {
                self.closed.push(at, tab.clone());
            }
        }
        let places = self.places();
        let card = self.tabs[at].clone();
        let rows = self.tab_list.item_count();
        if let Some(places) = &places {
            // Keeps the rows, and the card's picture, as the tab goes.
            self.shuffle(places, rows, Some((at, card.clone())), cx);
        }
        let Some(mut tab) = self.drop_tab(id, window, cx) else {
            return;
        };
        if self.tabs.is_empty() {
            // The window went with it.
            return;
        }
        if let Some(places) = places {
            self.shuffle(&places, rows, Some((at, card)), cx);
        }
        if tab.url.is_empty() {
            return;
        }
        if !self.comes_back(&tab) {
            // Nothing of it stays, and it does not come back.
            if let Some(engine) = &self.engine {
                engine.close(id);
            }
            return;
        }
        if tab.live
            && let Some(engine) = &self.engine
        {
            engine.hold(id, true);
        }
        if let Some(open) = &self.notice
            && open.state.read(cx).act() == Act::Undo
        {
            open.state.update(cx, |state, _| {
                state.take_act();
            });
        }
        tab.preview = None;
        self.closed.push(at, tab);
        let undo = (SharedString::from("Undo"), Act::Undo);
        self.say_notice(say("Tab closed"), Some(undo), window, cx);
    }

    /// Whether a tab is kept once it is closed.
    fn comes_back(&self, tab: &Tab) -> bool {
        self.closed.on() && !tab.url.is_empty() && !tab.private && !tab.popup && self.app.is_none()
    }

    /// Keeps the tabs that are closed from here on, or forgets them all, in
    /// every window.
    pub(crate) fn keep_closed(&mut self, on: bool, cx: &mut Context<Self>) {
        self.turn_closed(on, cx);
        Windows::share(cx, move |other, cx| other.turn_closed(on, cx));
        cx.background_spawn(async move { closed::write_choice(on) })
            .detach();
    }

    fn turn_closed(&mut self, on: bool, cx: &mut Context<Self>) {
        self.let_go();
        self.closed.turn(on);
        cx.notify();
    }

    /// The window closes: another can bring its tabs back.
    fn pass_closed(&mut self, cx: &mut App) {
        let mut tabs = self.closed.take();
        let open = self.tabs.iter().filter(|tab| self.comes_back(tab));
        tabs.extend(open.map(|tab| (usize::MAX, tab.clone())));
        if !tabs.is_empty() {
            Windows::pass_closed(self.id(), tabs, cx);
        }
    }

    /// Takes the closed tabs of a window that is gone.
    pub(crate) fn inherit_closed(&mut self, tabs: Vec<(usize, Tab)>, cx: &mut Context<Self>) {
        self.let_go();
        for (_, mut tab) in tabs {
            tab.id = self.next_id();
            tab.live = false;
            tab.loading = false;
            tab.opener = None;
            tab.preview = None;
            self.closed.push(usize::MAX, tab);
        }
        cx.notify();
    }

    /// Has Firefox close the tab it still holds.
    fn let_go(&mut self) {
        if let Some(tab) = self.closed.last_mut()
            && std::mem::take(&mut tab.live)
            && let Some(engine) = &self.engine
        {
            engine.close(tab.id);
        }
    }

    /// Brings back the tab that was closed last.
    fn reopen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((at, tab)) = self.closed.pop() else {
            return;
        };
        if tab.live
            && let Some(engine) = &self.engine
        {
            engine.hold(tab.id, false);
        }
        // The offer to do this.
        if let Some(open) = &self.notice
            && open.state.read(cx).act() == Act::Undo
        {
            open.state.update(cx, |state, _| {
                state.take_act();
            });
            self.close_notice(cx);
        }
        let id = tab.id;
        let places = self.places();
        // The empty one that took its place.
        self.tabs
            .retain(|tab| !tab.is_empty() || tab.private || tab.id != self.current);
        self.tabs.insert(at.min(self.tabs.len()), tab);
        self.tabs_changed(cx);
        if self.tab(self.current).is_none() {
            self.current = id;
        }
        if self.view != View::Tabs {
            self.select(id, window, cx);
        } else if let Some(places) = places {
            self.shuffle(&places, 0, None, cx);
        }
        cx.notify();
    }

    /// Opens an address in a new tab, which stays behind this one.
    fn open_beside(&mut self, url: &str, private: bool, cx: &mut Context<Self>) {
        let at = self
            .tabs
            .iter()
            .position(|tab| tab.id == self.current)
            .map_or(self.tabs.len(), |at| at + 1);
        let mut tab = Tab::new(self.next_id(), url);
        tab.private = private;
        tab.live = true;
        tab.loading = true;
        tab.opener = Some(self.current);
        if let Some(engine) = &self.engine {
            engine.load(&tab, url);
        }
        self.tabs.insert(at, tab);
        self.tabs_changed(cx);
        cx.notify();
    }

    /// Opens a tab like one beside it, with the pages to go back to.
    fn duplicate(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let like = &self.tabs[at];
        let mut tab = Tab::new(0, &like.url);
        tab.title = like.title.clone();
        tab.icon = like.icon.clone();
        tab.private = like.private;
        tab.desktop = like.desktop;
        tab.starred = like.starred;
        tab.live = true;
        tab.loading = true;
        tab.id = self.next_id();
        if let Some(engine) = &self.engine {
            engine.duplicate(&tab, id);
        }
        let new = tab.id;
        self.tabs.insert(at + 1, tab);
        self.tabs_changed(cx);
        self.switch(new, window, cx);
    }

    /// Says something at the bottom for a few seconds.
    pub(crate) fn say_notice(
        &mut self,
        text: SharedString,
        button: Option<(SharedString, Act)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let desk = self.desk();
        let layout = notice::Layout::for_viewport(window.viewport_size(), self.keyboard.to, desk);
        if let Some((state, popup)) = self
            .notice
            .as_ref()
            .map(|open| (open.state.clone(), open.popup))
        {
            if state.read(cx).act() == Act::Undo {
                self.let_go();
            }
            let look = self.look.clone();
            let font = self.font.clone();
            let replaced = state.update(cx, |state, cx| {
                state.replace(look, font, text.clone(), button.clone(), desk, cx)
            });
            if replaced {
                if let Some(popup) = popup {
                    let _ = popup.update(cx, |_, _, cx| cx.notify());
                }
                self.notice_goes = Self::notice_timer(cx);
                cx.notify();
                return;
            }
            if let Some(popup) = popup {
                cx.defer(move |cx| {
                    let _ = popup.update(cx, |_, window, _| window.remove_window());
                });
            }
            self.notice = None;
        }
        let state =
            cx.new(|_| NoticeState::new(self.look.clone(), self.font.clone(), text, button, desk));
        self.notice = Some(OpenNotice {
            state,
            popup: None,
            layout,
            opening: false,
        });
        self.notice_goes = Self::notice_timer(cx);
        cx.notify();
    }

    fn notice_timer(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(notice::STAYS).await;
            let _ = this.update(cx, |view, cx| view.close_notice(cx));
        })
    }

    fn close_notice(&mut self, cx: &mut Context<Self>) {
        self.notice_goes = Task::ready(());
        let Some((state, popup)) = self
            .notice
            .as_ref()
            .map(|open| (open.state.clone(), open.popup))
        else {
            return;
        };
        let undo = state.update(cx, |state, _| state.take_act()) == Act::Undo;
        if undo {
            self.let_go();
        }
        let gone = state.update(cx, |state, cx| {
            state.leave(cx);
            state.gone()
        });
        if gone {
            self.notice = None;
            self.set_pane("notice", None);
            if let Some(popup) = popup {
                cx.defer(move |cx| {
                    let _ = popup.update(cx, |_, window, _| window.remove_window());
                });
            }
        } else if let Some(popup) = popup {
            cx.defer(move |cx| {
                let _ = popup.update(cx, |_, _, cx| cx.notify());
            });
        }
        cx.notify();
    }

    /// Drops the active notice once its popup window finishes leaving.
    pub(crate) fn finish_notice(&mut self, id: gpui::EntityId, cx: &mut Context<Self>) {
        if self
            .notice
            .as_ref()
            .is_some_and(|open| open.state.entity_id() == id)
        {
            self.notice = None;
            self.notice_goes = Task::ready(());
            self.set_pane("notice", None);
            cx.notify();
        }
    }

    fn page_over_gpui(&self) -> bool {
        self.page.as_ref().is_some_and(Page::shown) && !self.over_the_page()
    }

    /// Keeps the active notice inline over GPUI screens (with GPUI backdrop
    /// blur) or in an anchored popup over Firefox's subsurface (with `glass.js`
    /// blurring the page beneath it).
    fn sync_notice(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let gone = self
            .notice
            .as_ref()
            .is_some_and(|open| open.state.read(cx).gone());
        if gone {
            if let Some(open) = self.notice.take()
                && let Some(popup) = open.popup
            {
                cx.defer(move |cx| {
                    let _ = popup.update(cx, |_, window, _| window.remove_window());
                });
            }
            self.notice_goes = Task::ready(());
            self.set_pane("notice", None);
            return None;
        }
        let layout =
            notice::Layout::for_viewport(window.viewport_size(), self.keyboard.to, self.desk());
        let page_over_gpui = self.page_over_gpui();
        let open = self.notice.as_mut()?;
        if !page_over_gpui {
            if let Some(popup) = open.popup.take() {
                cx.defer(move |cx| {
                    let _ = popup.update(cx, |_, window, _| window.remove_window());
                });
            }
            open.opening = false;
            open.layout = layout;
            let state = open.state.clone();
            let inline = notice::inline(&state, self, layout, self.across, window, cx);
            if inline.is_none() {
                self.notice = None;
                self.notice_goes = Task::ready(());
                self.set_pane("notice", None);
            }
            return inline;
        }
        if open.layout != layout {
            if let Some(popup) = open.popup.take() {
                cx.defer(move |cx| {
                    let _ = popup.update(cx, |_, window, _| window.remove_window());
                });
            }
            open.opening = false;
            open.layout = layout;
        }
        if open.popup.is_none() && !open.opening {
            open.opening = true;
            let state = open.state.clone();
            let state_id = state.entity_id();
            let browser = cx.entity().downgrade();
            let parent = Window::window_handle(window);
            let options = notice::window_options(window, layout);
            let opened = cx.open_window(options, move |_, cx| {
                cx.new(|cx| Notice::new(state, browser, parent, layout, cx))
            });
            cx.spawn(async move |this, cx| {
                let opened = match opened.await {
                    Ok(opened) => opened,
                    Err(error) => {
                        eprintln!("vector5: a notice: {error}");
                        let _ = this.update(cx, |view, _| {
                            if let Some(open) = &mut view.notice
                                && open.state.entity_id() == state_id
                            {
                                open.opening = false;
                            }
                        });
                        return;
                    }
                };
                let keep = this
                    .update(cx, |view, cx| {
                        let needed = view.page_over_gpui();
                        let Some(open) = &mut view.notice else {
                            return false;
                        };
                        if open.state.entity_id() != state_id
                            || open.layout != layout
                            || open.state.read(cx).gone()
                            || !needed
                        {
                            open.opening = false;
                            return false;
                        }
                        open.popup = Some(opened);
                        open.opening = false;
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    let _ = opened.update(cx, |_, window, _| window.remove_window());
                }
            })
            .detach();
        }
        None
    }

    /// The button of a notice, which goes.
    pub(crate) fn act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            Act::Firefox(id) => {
                if let Some(engine) = &self.engine {
                    engine.noticed(id);
                }
            }
            Act::Undo => self.reopen(window, cx),
            Act::Shortcut => self.restore_shortcut(cx),
            Act::WebApp => self.open_added(cx),
            Act::Nothing => {}
        }
        self.close_notice(cx);
    }

    /// What the keyboard takes of a screen that scrolls.
    pub(crate) fn keyboard_over_page(&self) -> f32 {
        self.keyboard.over_page()
    }

    /// Takes out a tab that goes to another window. Another shows in its
    /// place, as in `drop_tab`.
    pub(crate) fn lift_tab(
        &mut self,
        id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Tab> {
        let at = self.tabs.iter().position(|tab| tab.id == id)?;
        let tab = self.tabs.remove(at);
        // This window has it no longer.
        self.release_image(tab.preview.clone(), Some(window), cx);
        self.show_beside(at, &tab, window, cx);
        Some(tab)
    }

    pub(crate) fn insert_tab(&mut self, at: usize, tab: Tab, cx: &mut Context<Self>) {
        self.tabs.insert(at.min(self.tabs.len()), tab);
        self.tabs_changed(cx);
        cx.notify();
    }

    /// Takes out a tab Firefox no longer has. Its opener shows in its place,
    /// or the tab beside it.
    fn drop_tab(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) -> Option<Tab> {
        let at = self.tabs.iter().position(|tab| tab.id == id)?;
        let mut tab = self.tabs.remove(at);
        let dropped_preview = tab.preview.take();
        self.asks.retain(|ask| ask.tab != Some(id));
        if self.app.is_none() {
            Windows::prune_previews(cx);
        }
        let dropped_hero = if self.hero.as_ref().is_some_and(|hero| hero.tab == id) {
            self.hero.take().and_then(|hero| hero.picture)
        } else {
            None
        };
        self.release_image(dropped_preview, Some(window), cx);
        self.release_image(dropped_hero, Some(window), cx);
        if self.tabs.is_empty() && self.closes_empty(cx) {
            // An app goes with its last page, and a computer's window with its
            // last tab.
            if let Some(engine) = &self.engine {
                engine.close(id);
            }
            self.close(cx);
            window.remove_window();
            return Some(tab);
        }
        if self.tabs.is_empty() {
            self.add_tab();
            self.go(View::Home, cx);
        }
        self.show_beside(at, &tab, window, cx);
        Some(tab)
    }

    /// Whether the window goes with its last tab.
    fn closes_empty(&self, cx: &App) -> bool {
        self.app.is_some() || (!self.phone && !Windows::carrying(cx))
    }

    /// `tab` left its place `at`: its opener shows in its place, or the tab
    /// beside it.
    fn show_beside(&mut self, at: usize, tab: &Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs_changed(cx);
        if self.current == tab.id {
            let beside = at.min(self.tabs.len() - 1);
            self.current = tab
                .opener
                .filter(|opener| self.tab(*opener).is_some())
                .unwrap_or(self.tabs[beside].id);
            let shows_tab = match self.view {
                View::Page | View::Home => true,
                View::Settings | View::List => self.has_screen_tabs(),
                View::Tabs => false,
            };
            if shows_tab {
                self.select(self.current, window, cx);
            }
        }
        cx.notify();
    }

    /// The number of one more tab.
    pub(crate) fn next_id(&mut self) -> i64 {
        self.next_tab += 1;
        self.next_tab - 1
    }

    /// An empty tab, which is the current one then.
    pub(crate) fn add_tab(&mut self) {
        self.current = self.next_id();
        self.tabs.push(Tab::new(self.current, ""));
    }

    pub(crate) fn new_tab(&mut self, private: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.close_extension_popup();
        self.ask_picture();
        let from_tabs = self.view == View::Tabs;
        self.add_tab();
        if let Some(tab) = self.tabs.last_mut() {
            tab.private = private;
        }
        self.tabs_changed(cx);
        if from_tabs {
            self.reveal = true;
            self.zoom_in(self.current, window, cx);
        } else {
            self.select(self.current, window, cx);
        }
    }

    /// Deletes the browsing data, and closes the tabs it is of.
    pub(crate) fn clear_data(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = &self.engine else {
            return;
        };
        engine.clear();
        if self.searches.clear() {
            self.save_searches(cx);
        }
        self.forget_tabs(cx);
        Windows::share(cx, |other, cx| {
            other.forget_tabs(cx);
            let screen = other.current_tab().and_then(Tab::shown_screen);
            if other.view != View::Settings && screen.is_none() {
                other.go(View::Home, cx);
            }
        });
        self.clearing = Clearing::Running;
    }

    /// Closes the tabs for good, but for those with a screen of ours.
    fn forget_tabs(&mut self, cx: &mut Context<Self>) {
        let mut dropped = Vec::new();
        let mut stay = Vec::new();
        for mut tab in self.tabs.drain(..) {
            if let Some(engine) = &self.engine {
                engine.close(tab.id);
            }
            if let Some(preview) = tab.preview.take() {
                dropped.push(preview);
            }
            let screen = tab.shown_screen();
            stay.extend(screen.map(|screen| Tab::of_screen(tab.id, screen)));
        }
        self.tabs = stay;
        self.closed.take();
        self.recent.clear();
        self.visited.clear();
        Windows::prune_previews(cx);
        if let Some((_, whole)) = self.whole.take() {
            dropped.push(whole);
        }
        if let Some(picture) = self.hero.take().and_then(|hero| hero.picture) {
            dropped.push(picture);
        }
        for image in dropped {
            self.release_image(Some(image), None, cx);
        }
        if self.current_tab().is_none() {
            self.add_tab();
        }
        self.tabs_changed(cx);
        cx.notify();
    }

    /// Closes the open extension popup, if any.
    pub(crate) fn close_extension_popup(&mut self) {
        if !std::mem::take(&mut self.extension_popup) {
            return;
        }
        if let Some(engine) = &self.engine {
            engine.close_popup();
        }
        self.show_page();
    }

    /// Firefox's page is over the window: it is the screen, it can be seen,
    /// and no zoom is on its way to it. One that leaves it starts under it.
    fn show_page(&mut self) {
        let zoomed = self.hero.as_ref().is_none_or(Hero::at_page)
            && self.slide.as_ref().is_none_or(Slide::at_base);
        let leaving = self.hero.as_ref().is_some_and(|hero| hero.starting)
            || self.slide.as_ref().is_some_and(|slide| slide.starting);
        let popup_over_gpui = self.extension_popup
            && (self.view == View::Home
                || (self.has_screen_tabs() && matches!(self.view, View::Settings | View::List)));
        let there = self.view == View::Page || self.over_page() || popup_over_gpui;
        let ready = self.wait == Wait::Nothing || popup_over_gpui;
        let shown = leaving || (there && ready && zoomed);
        if let Some(page) = &mut self.page {
            page.show(shown);
        }
        if shown && !leaving {
            self.drop_hero |= self.hero.is_some();
            self.drop_slide |= self.slide.is_some();
        }
    }

    /// Has the settings or a list come in from the side, or go out, as the
    /// view goes from `was` to what it is. Those of a tab are just there.
    fn turn(&mut self, was: View, cx: &mut Context<Self>) {
        let aside = |view| matches!(view, View::Settings | View::List);
        let view = self.view;
        let before = self.slide.take();
        let old = before.as_ref().and_then(|slide| slide.picture.clone());
        self.drop_slide = false;
        let picture = |browser: &Self| {
            let (tab, whole) = browser.whole.as_ref()?;
            (*tab == browser.current).then(|| whole.clone())
        };
        let zooms = self.hero.is_some() || was == View::Tabs || view == View::Tabs;
        self.slide = match (aside(was), aside(view)) {
            _ if zooms || self.has_screen_tabs() => None,
            (false, true) => {
                let on_its_way = before.filter(|slide| slide.screen == view);
                let page = self.page.as_ref().is_some_and(Page::shown);
                let starts = on_its_way.is_none() && page;
                let mut slide = on_its_way
                    .unwrap_or_else(|| Slide::new(view, was, self.current, &self.look, false));
                slide.base = was;
                slide.picture = slide.picture.take().or_else(|| picture(self));
                if starts {
                    // The page goes once a frame with its picture is on
                    // screen; see `advance_slide`.
                    slide.starting = true;
                } else {
                    slide.head_for(true);
                }
                Some(slide)
            }
            (true, false) => {
                let mut slide = before
                    .filter(|slide| slide.tab == self.current)
                    .unwrap_or_else(|| Slide::new(was, view, self.current, &self.look, true));
                slide.base = view;
                slide.starting = false;
                slide.head_for(false);
                Some(slide)
            }
            _ => None,
        };
        self.release_image(old, None, cx);
        if was == View::Page && view == View::Home && !zooms && !self.desk() {
            self.arrived = self.look.tween(look_motion::IN);
        }
        let opens = was == View::Home && view == View::Page && !zooms;
        self.leaves = (opens && self.moves_home() && !self.suggesting())
            .then(|| self.look.tween(look_motion::OUT));
        cx.notify();
    }

    /// Whether the home is a phone's, which moves as a whole.
    fn moves_home(&self) -> bool {
        self.app.is_none() && !self.desk()
    }

    /// Another row comes into the bar.
    pub(crate) fn bar_turns(&mut self, from: f32) {
        if !self.desk() {
            self.turned = (self.look.tween(look_motion::IN), from);
        }
    }

    /// Whether there is nothing yet where the page will be.
    fn waiting(&self) -> bool {
        self.view == View::Page
            && self.slide.is_none()
            && self.failure.is_none()
            && self.hero.as_ref().is_none_or(Hero::is_bare)
            && self.page.as_ref().is_some_and(|page| !page.shown())
    }

    /// Moves on what stands for a page, and what is on the home.
    fn advance_home(&mut self, window: &mut Window) {
        let now = Instant::now();
        if !self.desk() && self.waiting() {
            self.waits.get_or_insert_with(|| alive::waits(&self.look));
        } else {
            self.waits = None;
        }
        self.leaves = self.leaves.filter(|leaves| leaves.running(now));
        let runs = [self.waits, self.leaves, Some(self.turned.0)];
        motion::drive(window, runs.iter().flatten().any(|one| one.running(now)));
        let suggested = self.view == View::Home && self.suggesting();
        if suggested != self.suggested {
            self.suggested = suggested;
            if self.view == View::Home && self.moves_home() && !self.over_page() {
                self.arrived = self.look.tween(look_motion::IN);
            }
        }
    }

    /// What says whether the page loads, or whose it is.
    pub(crate) fn page_icon(&self, tab: &Tab) -> Swap {
        let secondary = solid(self.look.palette.secondary);
        let (kind, glyph) = if tab.loading {
            let turns = hover::spinner(px(18.), solid(self.look.accent_text));
            return Swap::new(self.look.clone(), 0, turns);
        } else if let Some(sharing) = tab.sharing {
            let glyph = icon(sharing.face().1, px(18.), solid(self.look.accent_text));
            return Swap::new(self.look.clone(), 4 + sharing as usize, glyph);
        } else if tab.private {
            (1, Icon::Private)
        } else if tab.secure {
            (2, Icon::Lock)
        } else {
            (3, Icon::Language)
        };
        Swap::new(self.look.clone(), kind, icon(glyph, px(18.), secondary))
    }

    /// Moves the slide on, and lets the page and its picture change places at
    /// its ends, as `advance_hero` does.
    fn advance_slide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(slide) = &mut self.slide else {
            return;
        };
        if slide.starting {
            cx.on_next_frame(window, |view, _, cx| {
                if let Some(slide) = &mut view.slide
                    && slide.starting
                {
                    slide.starting = false;
                    slide.head_for(true);
                    view.show_page();
                    cx.notify();
                }
            });
            return;
        }
        slide.advance(Instant::now());
        motion::drive(window, slide.moving());
        if !slide.at_base() {
            return;
        }
        if slide.base != View::Page {
            let old = self.slide.take().and_then(|slide| slide.picture);
            self.release_image(old, Some(window), cx);
            self.put_list_by();
            self.show_page();
            return;
        }
        self.show_page();
        if std::mem::take(&mut self.drop_slide) {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(HANDOVER).await;
                let _ = this.update(cx, |view, cx| {
                    if view.view == View::Page && view.slide.as_ref().is_some_and(Slide::at_base) {
                        let old = view.slide.take().and_then(|slide| slide.picture);
                        let whole = view.whole.take().map(|(_, whole)| whole);
                        view.put_list_by();
                        view.release_image(old, None, cx);
                        view.release_image(whole, None, cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Has the bar go away for the page, or come back.
    pub(crate) fn move_bar(&mut self, away: bool, cx: &mut Context<Self>) {
        if !away {
            if self.away.target() != 0.0 {
                self.away.set_target(0.0, Instant::now());
            } else if self.away.at_rest() {
                // It was only about to go.
                self.grown = false;
            }
            return cx.notify();
        }
        let still = self.hero.is_none() && self.slide.is_none();
        let free = self.find.is_none()
            && self.sheet.is_none()
            && self.tray.is_none()
            && !self.extension_popup;
        let page = self.view == View::Page && self.wait == Wait::Nothing;
        let whole = self.wide || self.fullscreen || self.app.is_some() || self.keyboard.to > 0.0;
        if !(still && free && page) || whole || self.away.target() == 1.0 {
            return;
        }
        if self.grown {
            // It is on its way back, and the page still has its room.
            return self.bar_goes(cx);
        }
        self.grown = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(GROWS_WITHIN).await;
            let _ = this.update(cx, |view, cx| {
                if view.grown && view.away.at_rest() {
                    view.bar_goes(cx);
                }
            });
        })
        .detach();
    }

    fn bar_goes(&mut self, cx: &mut Context<Self>) {
        if self.view == View::Page && self.away.target() != 1.0 {
            self.away.set_target(1.0, Instant::now());
            cx.notify();
        }
    }

    /// Puts the bar where it belongs, at once.
    fn reset_bar(&mut self) {
        self.away = self.look.spring(springs::SETTLE, 0.0);
        self.grown = false;
    }

    /// Moves the bar on, and the page under it with it. The page is laid out
    /// anew only once each way: it is as high as it will be before the bar
    /// goes, and until the bar is back.
    fn advance_bar(&mut self, window: &mut Window) {
        if self.wide && self.grown {
            self.reset_bar();
        }
        if self.away.at_rest() && self.away.value() == 0.0 {
            if let Some(page) = &mut self.page {
                page.shift(0);
            }
            return;
        }
        self.away.advance(Instant::now());
        motion::drive(window, !self.away.at_rest());
        if self.away.at_rest() && self.away.target() == 0.0 {
            self.grown = false;
        }
        let shift = self.bar_shift();
        if let Some(page) = &mut self.page {
            page.shift(shift);
        }
    }

    /// How far up the page is for the bar that went, in the screen's units:
    /// whole ones, which is all a surface can be moved by.
    fn bar_shift(&self) -> i32 {
        let away = self.away.value().clamp(0.0, 1.0);
        -((BAR * away * gpui::app_zoom()).round() as i32)
    }

    /// Whether the settings or a list are on their way.
    pub(crate) fn sliding(&self) -> bool {
        self.slide.is_some()
    }

    /// Whether something of ours is over the page, or may be.
    fn over_the_page(&self) -> bool {
        self.tray.is_some() || self.menu.is_some() || self.sheet.is_some() || self.over_page()
    }

    /// Blurs the newest picture of the current page, for what is over it.
    fn make_frost(&mut self, cx: &mut Context<Self>) {
        let fresh = self.came.is_some_and(|came| came.elapsed() < FRESH);
        let Some((_, whole)) = self.whole.as_ref().filter(|(tab, _)| *tab == self.current) else {
            return;
        };
        // An opaque window has no glass, and a wide one has Firefox's.
        if self.wide || !fresh || self.frost.is_some() || self.look.window_alpha >= 1.0 {
            return;
        }
        let (whole, across) = (whole.clone(), self.across);
        cx.spawn(async move |this, cx| {
            let made = cx
                .background_spawn(async move { preview::frost(&whole, across) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if let Some(picture) = made
                    && view.frost.is_none()
                    && view.over_the_page()
                {
                    let came = view.look.tween(FROST);
                    view.frost = Some(Frost { picture, came });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Makes `face`, a sheet at a phone's bottom with nothing in it yet, of
    /// frosted glass over the page at `place`, which is another surface that no
    /// blur of ours reaches: a blurred picture of it is in the sheet, right
    /// over what it is of.
    pub(crate) fn frosted(&self, mut face: Div, place: Bounds<gpui::Pixels>) -> Div {
        let round = px(self.look.group_radius());
        let corners = gpui::Corners {
            top_left: round,
            top_right: round,
            ..Default::default()
        };
        face.style().backdrop_blur = None;
        let shown = self
            .frost
            .as_ref()
            .map_or(0.0, |frost| frost.came.progress(Instant::now()));
        let palette = &self.look.palette;
        let tint = color(palette.glass, lerp(UNFROSTED, palette.island_floor, shown));
        let frost = self.frost.as_ref().map(|frost| {
            let picture = frost.picture.clone();
            let size = picture.size(0);
            let shape = size.height.0 as f32 / size.width.0.max(1) as f32;
            let whole = Bounds::new(
                place.origin,
                gpui::size(place.size.width, place.size.width * shape),
            );
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let painted = window.paint_image(bounds, whole, corners, picture, 0, false);
                    if let Err(error) = painted {
                        eprintln!("vector5: a sheet's glass: {error}");
                    }
                },
            )
            .size_full()
        });
        face.bg(gpui::transparent_black())
            .children(frost.map(|frost| div().absolute().inset_0().opacity(shown).child(frost)))
            .child(div().absolute().inset_0().rounded_t(round).bg(tint))
    }

    /// What the suggestions of a wide window are on: frosted glass over the
    /// page or the home.
    fn suggested_face(&self) -> Div {
        let face = modal_island(&self.look);
        if self.look.window_alpha >= 1.0 || self.under.is_some() {
            return self.glass(face, "suggested", self.typed.value().clamp(0.0, 1.0));
        }
        // The window's backing is under it already.
        face
    }

    /// Makes `face`, a wide window's menu or dialog, of frosted glass over
    /// whatever it is over. Firefox blurs its page under it (`Pane`), which has
    /// the face's `name` for that, and `shown`, how much of it is there.
    pub(crate) fn glass(&self, mut face: Div, name: &'static str, shown: f32) -> Div {
        let palette = &self.look.palette;
        if self.look.window_alpha >= 1.0 {
            face.style().backdrop_blur = None;
            return face.shadow(Vec::new()).bg(self.sheet_fill());
        }
        let dark = self.look.appearance == Appearance::Dark;
        let over_menu = name == "sheet" && self.menu.is_some();
        // As deep over our own screens as over a page: the bar and the names in
        // it are too bright for a pane that is only lit.
        face = face.bg(if over_menu && dark {
            color(palette.raised, 0.86)
        } else {
            glass_fill(&self.look)
        });
        if let Some(page) = self.under {
            // The face's own blur stays: it may reach over the bar, which is
            // this window's. Over the page there is nothing for it to blur.
            // Firefox's glass element paints the outer shadow cleanly outside
            // the rounded box so GPUI's shadow does not darken the glass rim.
            face = face.shadow(Vec::new());
            let browser = self.me.clone();
            let radius = self.look.group_radius();
            let shadow = palette.shadow_alpha;
            let pane = canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    let zoom = window.scale_factor();
                    let at = bounds.origin - page.origin;
                    let pane = Pane {
                        x: f32::from(at.x) * zoom,
                        y: f32::from(at.y) * zoom,
                        width: f32::from(bounds.size.width) * zoom,
                        height: f32::from(bounds.size.height) * zoom,
                        radius: radius * zoom,
                        // Match GPUI's soft multi-level backdrop blur over crisp pages.
                        blur: floating::BACKDROP_BLUR * 0.9 * zoom,
                        dark,
                        shadow,
                        shadow_y: floating::SHADOW_OFFSET_Y * zoom,
                        shadow_blur: floating::SHADOW_BLUR * zoom,
                        shown,
                    };
                    let _ = browser.update(cx, |view, _| view.set_pane(name, Some(pane)));
                },
            );
            face = face.child(pane.absolute().inset_0());
        }
        face
    }

    pub(crate) fn page_place(&self) -> Option<Bounds<gpui::Pixels>> {
        self.page_place
    }

    pub(crate) fn set_pane(&mut self, name: &'static str, pane: Option<Pane>) {
        let old = match pane {
            Some(pane) => self.panes.insert(name, pane),
            None => self.panes.remove(name),
        };
        if old != pane
            && let Some(engine) = &self.engine
        {
            engine.glass(name, pane.as_ref());
        }
    }

    /// Has the page no longer blurred for what is gone.
    fn clear_panes(&mut self) {
        let over = self.under.is_some();
        for (name, there) in [
            ("menu", self.menu.is_some()),
            ("sheet", self.sheet.is_some()),
            ("suggested", self.over_page() && self.suggesting()),
        ] {
            if !(over && there) {
                self.set_pane(name, None);
            }
        }
        let notice_over_page =
            self.page_place.is_some() && self.look.window_alpha < 1.0 && self.notice.is_some();
        if !notice_over_page {
            self.set_pane("notice", None);
        }
    }

    /// A right click beside a menu: that goes at once, and what is there gets
    /// the click, as if there had been no menu.
    pub(crate) fn click_under(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sub_over_menu = self.sheet.is_some() && self.menu_up(cx);
        if sub_over_menu {
            self.answer(None, None, window, cx);
            self.sheet = None;
        } else {
            self.leave_brief();
            self.menu = None;
            self.answer(None, None, window, cx);
            self.sheet = None;
        }
        cx.notify();
        let zoom = gpui::app_zoom();
        let place = at.map(|along| along * zoom);
        if !sub_over_menu && self.under.is_some_and(|page| at.y >= page.origin.y) {
            if let (Some(page), Some(engine)) = (&self.page, &self.engine) {
                let (x, y) = page.point_at(place.x.into(), place.y.into());
                let scale = window.scale_factor() / zoom;
                engine.press(x * scale, y * scale);
            }
            return;
        }
        // Once what was under the menu is what is there.
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, cx| {
                let button = MouseButton::Right;
                let down = MouseDownEvent {
                    button,
                    position: place,
                    click_count: 1,
                    ..Default::default()
                };
                let up = MouseUpEvent {
                    button,
                    position: place,
                    click_count: 1,
                    ..Default::default()
                };
                window.dispatch_event(PlatformInput::MouseDown(down), cx);
                window.dispatch_event(PlatformInput::MouseUp(up), cx);
            });
        });
    }

    /// Goes to a screen. The page rests under the home and the settings.
    pub(crate) fn go(&mut self, view: View, cx: &mut Context<Self>) {
        if matches!(view, View::Tabs | View::Settings | View::List) {
            self.close_extension_popup();
        }
        let was = std::mem::replace(&mut self.view, view);
        if was != view {
            self.turn(was, cx);
        }
        if view != View::Page {
            self.reset_bar();
        }
        let left = |find: &mut Find| view != View::Page || find.tab != self.current;
        if let Some(find) = self.find.take_if(left)
            && let Some(engine) = &self.engine
        {
            engine.find(find.tab, "", false);
        }
        self.opening_tabs = false;
        if view != View::Home {
            self.editing = false;
        }
        self.show_page();
        if let Some(engine) = &self.engine {
            if matches!(view, View::Home | View::Settings | View::List) && !self.over_page() {
                engine.select(None);
            }
            if view != View::List && was == View::List {
                engine.list(None, "");
            }
        }
        // It shows until it is out of sight.
        if view != View::List && self.slide.is_none() {
            self.put_list_by();
        }
        if view == View::Home {
            self.search.update(cx, |search, cx| search.clear(cx));
        }
        cx.notify();
    }

    /// Whether the settings and the lists are tabs, as on a computer. On a
    /// phone and in a web app they come over what is there, with a way back.
    pub(crate) fn has_screen_tabs(&self) -> bool {
        !self.phone && self.app.is_none()
    }

    /// Goes to the settings or a list. The tab that has it comes up, or an
    /// empty one gets it, or a new one.
    fn open_screen(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_screen_tabs() {
            self.ask_picture();
            return self.show_screen(screen, window, cx);
        }
        let mut tabs = self.tabs.iter();
        if let Some(tab) = tabs.find(|tab| tab.shown_screen() == Some(screen)) {
            return self.switch(tab.id, window, cx);
        }
        let mut tab = Tab::of_screen(self.current, screen);
        let current = self.tabs.iter().position(|tab| tab.id == self.current);
        if let Some(at) = current.filter(|at| self.tabs[*at].is_empty()) {
            self.tabs[at] = tab;
            self.tabs_changed(cx);
            return self.switch(self.current, window, cx);
        }
        tab.opener = Some(self.current);
        let id = self.next_id();
        tab.id = id;
        self.tabs.push(tab);
        self.tabs_changed(cx);
        self.switch(id, window, cx);
    }

    fn show_screen(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        match screen {
            Screen::Settings => self.show_settings(window, cx),
            Screen::List(list) => self.show_list(list, window, cx),
        }
    }

    fn show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clearing = Clearing::No;
        window.focus(&self.focus_handle, cx);
        self.go(View::Settings, cx);
        if let Some(engine) = &self.engine {
            engine.ask_settings();
        }
        self.ask_default(false, cx);
    }

    /// Finds out whether this is the default browser, after making it that if
    /// `make`.
    pub(crate) fn ask_default(&self, make: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let is = cx
                .background_spawn(async move {
                    if make {
                        default::make_default();
                    }
                    default::is_default()
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.is_default != is {
                    view.is_default = is;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The page's address, to change it.
    pub(crate) fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_extension_popup();
        let screen = self.current_tab().and_then(Tab::shown_screen);
        if screen.is_some() && !self.phone {
            return self.new_tab(false, window, cx);
        }
        if self.current_tab().is_none_or(|tab| tab.at_home) {
            self.select(self.current, window, cx);
            return window.focus(&self.search.focus_handle(cx), cx);
        }
        self.ask_picture();
        self.given = self
            .current_tab()
            .map(|tab| tab.url.clone())
            .unwrap_or_default();
        self.editing = true;
        self.go(View::Home, cx);
        let given = self.given.clone();
        self.search.update(cx, |search, cx| {
            search.set_text(given, cx);
            search.select_text(cx);
        });
        window.focus(&self.search.focus_handle(cx), cx);
    }

    /// Finds what goes with what is typed: nothing until something is, or
    /// while the address is as it was put there.
    fn suggest(&mut self, cx: &mut Context<Self>) {
        let typed = self.search.read(cx).text().trim();
        let untouched = !self.searching || (self.editing && self.given.trim() == typed);
        let typed = if untouched { "" } else { typed };
        if self.looked_up == typed {
            return;
        }
        self.looked_up = typed.to_owned();
        self.picked = None;
        if self.looked_up.is_empty() {
            self.visited.clear();
        } else if let Some(engine) = &self.engine {
            engine.suggest(&self.looked_up);
        }
        self.find_searches(cx);
        cx.notify();
    }

    /// Finds the past searches among them.
    pub(crate) fn find_searches(&mut self, cx: &mut Context<Self>) {
        let next = if self.looked_up.is_empty() {
            Vec::new()
        } else {
            self.searches.with(&self.looked_up, RECENT)
        };
        if self.recent != next {
            self.recent = next;
            cx.notify();
        }
    }

    /// What the suggestion at `index` opens.
    fn suggested_at(&self, index: usize) -> Option<SharedString> {
        match self.visited.get(index) {
            Some(site) => Some(site.url.clone()),
            None => self.recent.get(index - self.visited.len()).cloned(),
        }
    }

    /// The arrow keys go through the suggestions, and between the last and the
    /// first through what is typed.
    fn step_suggested(&mut self, down: bool, cx: &mut Context<Self>) {
        if !self.suggesting() || self.sheet.is_some() {
            return;
        }
        let count = self.visited.len() + self.recent.len();
        self.picked = match self.picked {
            None if down => Some(0),
            None => Some(count - 1),
            Some(at) if down => Some(at + 1).filter(|at| *at < count),
            Some(at) => at.checked_sub(1),
        };
        // The text's own use of the key.
        cx.stop_propagation();
        cx.notify();
    }

    /// Denial's Back gesture and Escape: out of the menu, the dialog, the
    /// settings or the tabs; the page before; the tab that opened this one;
    /// the tab's home; then the window closes.
    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if self.sheet.as_ref().is_some_and(|sheet| !sheet.leaving()) {
            return self.answer(None, None, window, cx);
        }
        if self.menu_up(cx) {
            return self.close_menu(cx);
        }
        if self.tray.as_ref().is_some_and(|tray| !tray.leaving()) {
            return self.close_tray(cx);
        }
        if self.find.is_some() {
            return self.close_find(window, cx);
        }
        if self.extension_popup {
            self.close_extension_popup();
            cx.notify();
            return;
        }
        match self.view {
            View::Page if self.fullscreen => {
                if let Some(engine) = &self.engine {
                    engine.leave_fullscreen();
                }
            }
            View::Page => self.page_back(window, cx),
            View::Settings if self.clearing == Clearing::Asked => {
                self.clearing = Clearing::No;
                cx.notify();
            }
            View::Settings | View::List => {
                if self.has_screen_tabs() {
                    return self.close_tab(self.current, window, cx);
                }
                self.select(self.current, window, cx)
            }
            View::Tabs => self.zoom_in(self.current, window, cx),
            View::Home if self.editing => self.stop_editing(window, cx),
            View::Home => {
                self.close(cx);
                window.remove_window();
            }
        }
    }

    /// Escape: out of whatever is up, but it is no way back: a page has uses
    /// of its own for it.
    fn escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        let up = self.menu_up(cx)
            || self.tray.is_some()
            || self.sheet.is_some()
            || self.find.is_some()
            || self.extension_popup;
        let stays = match self.view {
            View::Page => true,
            View::Home => !self.editing,
            View::Settings if self.clearing == Clearing::Asked => false,
            View::Settings | View::List => self.has_screen_tabs(),
            View::Tabs => false,
        };
        if up || !stays {
            self.back(&Back, window, cx);
        }
    }

    fn page_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        let (id, opener) = (tab.id, tab.opener);
        // It goes back to the list its page is from.
        let of_screen = tab.screen.is_some();
        if tab.can_go_back {
            if let Some(engine) = &self.engine {
                engine.back(id);
            }
        } else if !of_screen && opener.is_some_and(|opener| self.tab(opener).is_some()) {
            self.close_tab(id, window, cx);
        } else if self.app.is_some() {
            self.close(cx);
            window.remove_window();
        } else {
            // Forward brings its page back.
            if let Some(tab) = self.tab_mut(id) {
                tab.at_home = true;
            }
            match self.current_tab().and_then(Tab::shown_screen) {
                Some(screen) => self.show_screen(screen, window, cx),
                None => self.go(View::Home, cx),
            }
        }
    }

    fn page_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.current;
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        if tab.at_home {
            tab.at_home = false;
            self.select(id, window, cx);
        } else if let Some(engine) = &self.engine {
            engine.forward(id);
        }
    }

    fn open_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_extension_popup();
        if !self.wide {
            return self.open_tray(window, cx);
        }
        let Some(tab) = self.current_tab() else {
            return;
        };
        let page = self.view == View::Page;
        let reload = if tab.loading && page {
            Choice::Stop
        } else {
            Choice::Reload
        };
        let star = if tab.starred && page {
            Choice::Unstar
        } else {
            Choice::Star
        };
        // On a computer these are in the bar, or in the address.
        let buttons = if self.desk() {
            Vec::new()
        } else {
            let forward = if tab.at_home {
                !tab.url.is_empty()
            } else {
                page && tab.can_go_forward
            };
            vec![
                (Choice::Back, page || self.editing),
                (Choice::Forward, forward),
                (reload, page),
                (star, page),
                (Choice::Share, page),
            ]
        };
        let mut tabs = vec![Choice::NewTab, Choice::PrivateTab];
        if self.closed.last().is_some() {
            tabs.push(Choice::Reopen);
        }
        let lists = [
            List::Bookmarks,
            List::History,
            List::Downloads,
            List::Passwords,
            List::Extensions,
        ];
        let mut choices = vec![tabs, lists.map(Choice::List).to_vec()];
        if page {
            let mut on_page = vec![Choice::Find];
            if self.desk() {
                on_page.extend([star, Choice::Share]);
            }
            if self.phone {
                on_page.push(if tab.desktop {
                    Choice::PhoneSite
                } else {
                    Choice::DesktopSite
                });
            }
            if self.can_be_app() {
                on_page.push(if self.phone {
                    Choice::AddToHome
                } else {
                    Choice::AddToApps
                });
            }
            choices.push(on_page);
        }
        choices.push(vec![Choice::Settings]);
        let menu = Menu {
            look: self.look.clone(),
            font: self.font.clone(),
            browser: cx.entity().downgrade(),
            buttons,
            choices,
            brief: None,
            top: self.page_top() + 2.0,
            left: None,
            right: INSET,
            desk: self.desk(),
            goes: None,
            appeared: self.look.tween(menu::APPEAR),
        };
        self.menu = Some(cx.new(|_| menu));
        self.close_notice(cx);
        cx.notify();
    }

    /// What can be done with a tab of the row, at the pointer.
    pub(crate) fn open_tab_menu(&mut self, id: i64, x: f32, cx: &mut Context<Self>) {
        self.close_extension_popup();
        let mut more = Vec::new();
        if self
            .tab(id)
            .is_some_and(|tab| !tab.url.is_empty() && !tab.popup)
        {
            more.push(Choice::DuplicateTab(id));
        }
        // The only one has a window of its own.
        if self.tabs.len() > 1 {
            more.push(Choice::TabToWindow(id));
        }
        let choices = [more, vec![Choice::CloseTab(id)]];
        let menu = Menu {
            look: self.look.clone(),
            font: self.font.clone(),
            browser: cx.entity().downgrade(),
            buttons: Vec::new(),
            choices: choices
                .into_iter()
                .filter(|group| !group.is_empty())
                .collect(),
            brief: None,
            top: self.status_top + wide::STRIP,
            left: Some(x.min(self.across - 240.0)),
            right: 0.0,
            desk: self.desk(),
            goes: None,
            appeared: self.look.tween(menu::APPEAR),
        };
        self.menu = Some(cx.new(|_| menu));
        self.close_notice(cx);
        cx.notify();
    }

    /// Shows the newest downloads or the extensions under their button, once
    /// Firefox has said which those are.
    pub(crate) fn open_brief(&mut self, list: List) {
        self.close_extension_popup();
        if let Some(engine) = &self.engine {
            let most = match list {
                List::Extensions => EXTENSIONS,
                _ => DOWNLOADS,
            };
            engine.brief(Some(list), most);
            self.brief = Some(list);
        }
    }

    fn take_brief(&mut self, list: List, rows: Vec<Entry>, cx: &mut Context<Self>) {
        if self.brief != Some(list) {
            return;
        }
        if let Some(menu) = self.menu.as_ref().filter(|_| self.menu_up(cx)) {
            return menu.update(cx, |menu, cx| {
                if menu.brief.as_ref().is_some_and(|(shown, _)| *shown == list) {
                    menu.brief = Some((list, rows));
                    cx.notify();
                }
            });
        }
        let menu = Menu {
            look: self.look.clone(),
            font: self.font.clone(),
            browser: cx.entity().downgrade(),
            buttons: Vec::new(),
            choices: vec![vec![Choice::All(list)]],
            brief: Some((list, rows)),
            top: self.page_top() + 2.0,
            left: None,
            right: self.beside_menu(list),
            desk: self.desk(),
            goes: None,
            appeared: self.look.tween(menu::APPEAR),
        };
        self.menu = Some(cx.new(|_| menu));
        self.close_notice(cx);
        cx.notify();
    }

    fn leave_brief(&mut self) {
        if self.brief.take().is_some()
            && let Some(engine) = &self.engine
        {
            engine.brief(None, 0);
        }
    }

    fn open_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_extension_popup();
        let Some(tab) = self.current_tab() else {
            return;
        };
        let page = self.view == View::Page;
        let forward = if tab.at_home {
            !tab.url.is_empty()
        } else {
            page && tab.can_go_forward
        };
        let star = if tab.starred {
            Choice::Unstar
        } else {
            Choice::Star
        };
        let reload = if tab.loading {
            Choice::Stop
        } else {
            Choice::Reload
        };
        let offer = Offer {
            page: page.then(|| (tab.id, tab.name(), tab.host.clone())),
            beside: vec![star, Choice::Share],
            buttons: vec![
                (Choice::Back, page || self.editing),
                (Choice::Forward, forward),
                (reload, page),
                (Choice::Find, page),
            ],
            tiles: vec![
                Choice::NewTab,
                Choice::PrivateTab,
                Choice::List(List::Bookmarks),
                Choice::List(List::History),
                Choice::List(List::Downloads),
                Choice::List(List::Passwords),
                Choice::List(List::Extensions),
                Choice::Settings,
            ],
            desktop: (page && self.phone).then_some(tab.desktop),
            site: page,
            add: self.can_be_app(),
            closed: self.closed.last().map(Tab::name),
        };
        self.tray = Some(Tray::new(offer, &self.look));
        self.close_notice(cx);
        self.ask_picture();
        self.make_frost(cx);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Moves the menu on, and takes it away once it is out of sight.
    fn advance_tray(&mut self, window: &mut Window) {
        let Some(tray) = &mut self.tray else {
            return;
        };
        tray.advance(Instant::now());
        motion::drive(window, tray.moving() || tray.leaving());
        if tray.gone() {
            self.tray = None;
        }
    }

    pub(crate) fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.leave_brief();
        self.close_tray(cx);
        if let Some(menu) = &self.menu {
            menu.update(cx, |menu, _| menu.leave());
            cx.notify();
        }
    }

    /// Whether the menu of a wide window is up, and not on its way out.
    pub(crate) fn menu_up(&self, cx: &App) -> bool {
        self.menu
            .as_ref()
            .is_some_and(|menu| !menu.read(cx).leaving())
    }

    pub(crate) fn choose(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.current;
        match choice {
            Choice::Back => self.back(&Back, window, cx),
            Choice::Forward => self.page_forward(window, cx),
            Choice::Reload | Choice::Stop => {
                if let Some(engine) = &self.engine {
                    if choice == Choice::Stop {
                        engine.stop(id);
                    } else {
                        engine.reload(id);
                    }
                }
            }
            Choice::TabToWindow(id) => self.tab_to_window(id, window, cx),
            Choice::DuplicateTab(id) => self.duplicate(id, window, cx),
            Choice::CloseTab(id) => self.close_tab(id, window, cx),
            Choice::Star | Choice::Unstar => {
                if let Some(engine) = &self.engine {
                    engine.star(id);
                }
            }
            Choice::Share => {
                if let Some(engine) = &self.engine {
                    engine.share(id);
                }
            }
            Choice::Site => {
                if let Some(engine) = &self.engine {
                    engine.site(id);
                }
            }
            Choice::NewTab => self.new_tab(false, window, cx),
            Choice::PrivateTab => self.new_tab(true, window, cx),
            Choice::Reopen => self.reopen(window, cx),
            Choice::List(list) | Choice::All(list) => {
                self.open_screen(Screen::List(list), window, cx)
            }
            Choice::Find => self.open_find(window, cx),
            Choice::DesktopSite | Choice::PhoneSite => {
                let desktop = choice == Choice::DesktopSite;
                if let Some(tab) = self.tab_mut(id) {
                    tab.desktop = desktop;
                }
                if let Some(engine) = &self.engine {
                    engine.desktop(id, desktop);
                }
            }
            Choice::AddToHome | Choice::AddToApps => self.add_to_home(),
            Choice::Settings => self.open_screen(Screen::Settings, window, cx),
        }
    }

    /// How far down a page starts under the address.
    pub(crate) fn page_top(&self) -> f32 {
        if self.bare() {
            return self.status_top;
        }
        let gap = if self.wide { 0.0 } else { INSET };
        let top = self.status_top + self.bar_height() + gap;
        if self.wide {
            surface_aligned_top(top, gpui::app_zoom())
        } else {
            top
        }
    }

    /// Where the page goes, under the bar and down to the window's edge, in
    /// the screen's units.
    fn page_rect(&self, window: &Window) -> Rect {
        let zoom = gpui::app_zoom();
        let size = window.viewport_size();
        let top = if self.fullscreen {
            0.0
        } else {
            self.page_top()
        };
        let top = (top * zoom).round() as i32;
        let room = if self.grown { BAR } else { 0.0 };
        // The keyboard that comes up for a sheet or tray leaves the page height
        // as it is, while real window resizes still apply immediately.
        let keyboard = if self.sheet.is_none() && self.tray.is_none() {
            self.keyboard.over_page()
        } else {
            0.0
        };
        let bottom = f32::from(size.height) + room - keyboard;
        Rect {
            x: 0,
            y: top,
            width: ((f32::from(size.width) * zoom).round() as i32).max(1),
            height: ((bottom * zoom).round() as i32 - top).max(1),
        }
    }

    pub(crate) fn button(
        &self,
        id: impl Into<gpui::ElementId>,
        glyph: Icon,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let foreground = solid(self.look.palette.foreground);
        self.press(id, cx, action)
            .child(icon(glyph, px(ICON), foreground))
    }

    /// A button in the bar or a card, for what `button` or a caller puts in it.
    pub(crate) fn press(
        &self,
        id: impl Into<gpui::ElementId>,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let foreground = self.look.palette.foreground;
        div()
            .id(id)
            .flex_none()
            .size(px(self.control()))
            .flex()
            .items_center()
            .justify_center()
            .rounded(control_radius(&self.look))
            .cursor_pointer()
            .map(|button| self.hovers(button))
            .active(move |style| style.bg(color(foreground, PRESSED_FILL)))
            .on_click(cx.listener(move |this, _, window, cx| {
                // A row's button is not the row.
                cx.stop_propagation();
                action(this, window, cx)
            }))
    }

    /// Shows the pointer over it, where there is one, under what it gets from
    /// here on. A finger would leave it so.
    pub(crate) fn hovers(&self, element: Stateful<Div>) -> Stateful<Div> {
        if self.desk() {
            return hover::glows(element, &self.look);
        }
        let under = color(self.look.palette.foreground, HOVER_FILL);
        element.when(self.wide, |element| {
            element.hover(move |style| style.bg(under))
        })
    }

    pub(crate) fn control_radius(&self) -> gpui::Pixels {
        control_radius(&self.look)
    }

    /// The button to the tabs, with how many there are.
    pub(crate) fn tabs_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        self.press("tabs", cx, |this, window, cx| this.open_tabs(window, cx))
            .child(Count::new(self.look.clone(), self.tabs.len()))
            .child(self.pictures(cx))
    }

    /// Has the page's picture asked for as the finger comes down on what this
    /// is in, so that it is there when the finger lifts.
    fn pictures(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        canvas(|bounds, _, _| bounds, {
            let browser = cx.entity().downgrade();
            move |_, bounds: Bounds<gpui::Pixels>, window, _| {
                window.on_mouse_event(move |event: &TouchDragEvent, phase, _, cx| {
                    if phase.bubble()
                        && event.phase == TouchPhase::Started
                        && bounds.contains(&event.start_position)
                    {
                        let _ = browser.update(cx, |view, _| view.ask_picture());
                    }
                });
            }
        })
        .absolute()
        .inset_0()
    }

    pub(crate) fn menu_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let foreground = solid(self.look.palette.foreground);
        self.press("menu", cx, |this, window, cx| this.open_menu(window, cx))
            .child(icon(Icon::MoreVertical, px(ICON), foreground))
            .child(self.pictures(cx))
    }

    /// Moves the zoom on, and lets the page and its picture change places at
    /// its ends.
    fn advance_hero(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hero) = &mut self.hero else {
            return;
        };
        if hero.starting {
            // This frame puts the picture under the page. At the next one it
            // is on screen: the page goes and the zoom starts.
            cx.on_next_frame(window, |view, _, cx| {
                if let Some(hero) = &mut view.hero
                    && hero.starting
                {
                    hero.starting = false;
                    hero.head_for(true);
                    view.show_page();
                    cx.notify();
                }
            });
            return;
        }
        hero.advance(Instant::now());
        motion::drive(window, hero.moving());
        if hero.moving() {
            return;
        }
        if !hero.at_page() || self.view != View::Page {
            // Keep Hero painting at its final landed bounds for this frame and
            // drop it before the next draw so the cached TabsScreen redraws its
            // landed card on the exact same frame with no blank flicker.
            if !hero.finishing {
                hero.finishing = true;
                cx.on_next_frame(window, |view, window, cx| {
                    if view.hero.as_ref().is_some_and(|hero| hero.finishing) {
                        let old = view.hero.take().and_then(|hero| hero.picture);
                        view.release_image(old, Some(window), cx);
                        view.show_page();
                        cx.notify();
                    }
                });
            }
            return;
        }
        self.show_page();
        if std::mem::take(&mut self.drop_hero) {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(HANDOVER).await;
                let _ = this.update(cx, |view, cx| {
                    if view.view == View::Page && view.hero.as_ref().is_some_and(Hero::at_page) {
                        let old_hero = view.hero.take().and_then(|hero| hero.picture);
                        let old_whole = view.whole.take().map(|(_, whole)| whole);
                        view.release_image(old_hero, None, cx);
                        view.release_image(old_whole, None, cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Brings up what the current tab asks and lets the sheet go once it is
    /// answered. The page is under the window from the first frame of the one
    /// to the last of the other.
    fn advance_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let arrived = self.hero.is_none();
        let at_page = arrived && self.view == View::Page;
        let wanted = self.asks.iter().find(|ask| match ask.tab {
            Some(tab) => at_page && tab == self.current,
            None => arrived,
        });
        if let Some(sheet) = &mut self.sheet {
            if wanted.is_none_or(|ask| ask.id != sheet.ask.id) {
                sheet.leave(&self.look);
            }
            if sheet.gone() || (sheet.ask.tab.is_some() && self.view != View::Page) {
                self.sheet = None;
            }
        }
        if self.sheet.is_none()
            && let Some(ask) = wanted.cloned()
        {
            let look = self.look.clone();
            // The question has the keyboard, and then the address again.
            self.typing = self.search.focus_handle(cx).is_focused(window);
            if self.typing {
                window.focus(&self.focus_handle, cx);
            }
            let mut sheet = Sheet::new(ask, &look, window, cx);
            if self.wide {
                let own = self.own_at.take();
                sheet.wide(&look, own.unwrap_or_else(|| self.pointed(window)));
            }
            self.sheet = Some(sheet);
            self.make_frost(cx);
        }
        if let Some(sheet) = &self.sheet {
            // One frame more than it moves takes it away.
            motion::drive(window, sheet.moving() || sheet.leaving());
        }
        let (covered, over_page) = (self.over_the_page(), self.over_page());
        if let Some(page) = &mut self.page {
            // Until the window shows the page through it, as it does from the
            // frame before on, it would be over it with its backing.
            page.cover(covered && (self.pierced || !page.shown()));
            // A field that loses the keyboard gives up its question.
            let asks = |sheet: &Sheet| !sheet.ask.in_field;
            page.type_here(
                over_page
                    || self.find.is_some()
                    || self.tray.is_some()
                    || self.menu.is_some()
                    || self.sheet.as_ref().is_some_and(asks),
            );
        }
        if !self.over_the_page()
            && let Some(frost) = self.frost.take()
        {
            self.release_image(Some(frost.picture), Some(window), cx);
        }
    }

    /// Where the pointer or the finger is, or was last.
    fn pointed(&self, window: &Window) -> gpui::Point<gpui::Pixels> {
        let zoom = gpui::app_zoom();
        match self.page.as_ref().and_then(Page::pointed) {
            Some((x, y)) => gpui::point(px(x / zoom), px(y / zoom)),
            None => window.mouse_position(),
        }
    }

    /// The bar: the search field on the home, the address on a page, the
    /// title of any other screen.
    fn bar(&self, tabs: f32, cx: &mut Context<Self>) -> Div {
        let secondary = solid(self.look.palette.secondary);
        let field = div()
            .flex_1()
            .min_w_0()
            .h(px(self.control()))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(11.))
            .rounded(control_radius(&self.look))
            .bg(control_fill(&self.look));
        let row = div()
            .size_full()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(if self.wide { 8. } else { 4. }));
        let title = |title| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .px(px(4.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(say(title))
        };
        // The bar changes halfway through the zoom, out and in again.
        let (view, faded) = match &self.hero {
            Some(hero) if hero.at() > 0.5 => (View::Tabs, 2.0 * hero.at() - 1.0),
            Some(hero) if self.view == View::Tabs => (
                if hero.home || hero.under_home {
                    View::Home
                } else {
                    View::Page
                },
                1.0 - 2.0 * hero.at(),
            ),
            Some(hero) => (self.view, 1.0 - 2.0 * hero.at()),
            None => match &self.slide {
                Some(slide) if slide.at() > 0.5 => (slide.screen, 2.0 * slide.at() - 1.0),
                Some(slide) => (slide.base, 1.0 - 2.0 * slide.at()),
                None => (self.view, 1.0),
            },
        };
        let row = match (view, self.current_tab()) {
            (View::Page, Some(_)) if self.find.is_some() => match &self.find {
                Some(find) => self.find_bar(find, row, cx),
                None => row,
            },
            (View::Home | View::Page, Some(tab)) if self.app.is_some() => {
                self.app_bar(tab, row, cx)
            }
            (View::Home | View::Page, Some(tab)) if self.wide => self.address_row(view, tab, cx),
            (View::Page, Some(tab)) => row
                .child(
                    field
                        .id("address")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx)))
                        .relative()
                        .children(self.load_fill())
                        .child(self.page_icon(tab))
                        .child(div().flex_1().min_w_0().truncate().child(tab.host.clone())),
                )
                .child(self.tabs_button(cx))
                .child(self.menu_button(cx)),
            (View::Tabs, _) => {
                row.child(self.back_button(cx))
                    .child(title("Tabs"))
                    .child(self.button("new-tab", Icon::Plus, cx, |this, window, cx| {
                        this.new_tab(false, window, cx)
                    }))
            }
            (View::Settings | View::List, _) if self.has_screen_tabs() => {
                self.screen_row(view, row, field, cx)
            }
            (View::Settings, _) => row.child(self.back_button(cx)).child(title("Settings")),
            (View::List, _) => {
                let search = self.listed.as_ref().map(|listed| listed.search.clone());
                let desk = self.desk();
                row.child(self.back_button(cx))
                    .when(desk, |row| row.child(div().flex_1()))
                    .children(search.map(|search| {
                        press_anywhere(field, &search)
                            .id("list-search")
                            .when(desk, |field| {
                                self.hovers(field.flex_basis(px(self.under_address())))
                            })
                            .child(icon(Icon::Search, px(18.), secondary))
                            .child(div().flex_1().min_w_0().child(search))
                    }))
                    // As wide as the button, for the field to be in the middle.
                    .when(desk, |row| {
                        row.child(div().flex_1().min_w(px(self.control())))
                    })
            }
            (View::Home | View::Page, _) => row
                .child(
                    press_anywhere(field, &self.search)
                        .id("search")
                        .child(icon(Icon::Search, px(ICON), secondary))
                        .child(div().flex_1().min_w_0().child(self.search.clone())),
                )
                .child(self.tabs_button(cx))
                .child(self.menu_button(cx)),
        };
        let (turned, from) = self.turned;
        let left = 1.0 - decelerate(turned.progress(Instant::now()));
        let row = row
            .relative()
            .left(px(left * from * look_motion::IN_RISE))
            .opacity((faded * (1.0 - left)).clamp(0.0, 1.0));
        // Only blur behind the bar when scrolling content or the tab grid can
        // appear behind it in our window's framebuffer.
        let blur_bar = tabs > 0.0 || matches!(view, View::Tabs | View::Settings | View::List);
        if self.wide && self.app.is_none() {
            return self.header(row, blur_bar, cx);
        }
        let mut group = glass_group(&self.look);
        if !blur_bar {
            group.style().backdrop_blur = None;
        }
        // It goes up with the page, and is gone before it is over the status
        // bar.
        let up = self.bar_shift() as f32 / gpui::app_zoom();
        let there = 1.0 - 1.6 * self.away.value().clamp(0.0, 1.0);
        div()
            .absolute()
            .top(px(self.status_top + INSET + up))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .opacity(there.max(0.0))
            .child(group.size_full().child(row))
    }

    fn back_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        self.button("back", Icon::Back, cx, |this, window, cx| {
            this.back(&Back, window, cx)
        })
    }

    /// Where the first island of a screen that scrolls under the bar starts.
    pub(crate) fn screen_top(&self) -> f32 {
        self.status_top + self.bar_height() + ISLAND_GAP
    }

    /// Whether something that goes with what is typed is there to show.
    fn suggesting(&self) -> bool {
        self.searching && !(self.visited.is_empty() && self.recent.is_empty())
    }

    /// The visited websites, the bookmarks and the past searches that go with
    /// what is typed, on `face`. All but the bookmarks have a button that
    /// forgets them.
    fn suggested(&self, face: Div, cx: &mut Context<Self>) -> Div {
        let secondary = solid(self.look.palette.secondary);
        let mut rows = Vec::with_capacity(self.visited.len() + self.recent.len());
        for site in &self.visited {
            let host = site.face.host.clone();
            // A bookmark is known by its title, a website by its name.
            let (first, second) = if site.bookmark {
                (&site.title, &host)
            } else {
                (&host, &site.title)
            };
            let text = div()
                .flex()
                .gap(px(10.))
                .child(
                    div()
                        .flex_none()
                        .max_w_full()
                        .truncate()
                        .child(first.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(secondary)
                        .child(second.clone()),
                );
            let end = if site.bookmark {
                let star = icon(Icon::Starred, px(16.), solid(self.look.accent_text));
                self.suggestion_end().child(star).into_any_element()
            } else {
                self.forgets(
                    rows.len(),
                    move |this, _| {
                        if let Some(engine) = &this.engine {
                            engine.forget(&host);
                        }
                    },
                    cx,
                )
            };
            rows.push(self.suggestion(
                rows.len(),
                self.face(&site.face, SUGGESTED_ICON),
                text,
                site.url.clone(),
                end,
                cx,
            ));
        }
        for search in &self.recent {
            let gone = search.clone();
            let end = self.forgets(
                rows.len(),
                move |this, cx| {
                    if this.searches.remove(&gone) {
                        this.save_searches(cx);
                    }
                    this.find_searches(cx);
                },
                cx,
            );
            rows.push(self.suggestion(
                rows.len(),
                icon(Icon::Recent, px(SUGGESTED_ICON), secondary),
                div().truncate().child(search.clone()),
                search.clone(),
                end,
                cx,
            ));
        }
        face.w_full()
            // The search keeps the keyboard while one is forgotten.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .p(px(8.))
            .flex()
            .flex_col()
            .children(rows)
    }

    /// How high a row of `suggested` is: a pointer needs less room than a finger.
    fn suggestion_height(&self) -> f32 {
        if self.desk() { self.control() } else { TOUCH }
    }

    /// What is at the end of one.
    fn suggestion_end(&self) -> Div {
        div()
            .size(px(self.suggestion_height()))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
    }

    /// The button there that forgets it.
    fn forgets(
        &self,
        index: usize,
        forget: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pressed = color(self.look.palette.foreground, PRESSED_FILL);
        let secondary = solid(self.look.palette.secondary);
        self.suggestion_end()
            .id(("forget", index))
            .rounded(control_radius(&self.look))
            .cursor_pointer()
            .map(|cross| self.hovers(cross))
            .active(move |style| style.bg(pressed))
            .on_click(cx.listener(move |this, _, _, cx| forget(this, cx)))
            .child(icon(Icon::Close, px(16.), secondary))
            .into_any_element()
    }

    /// A row of `suggested`, which opens `open`, with `end` at its end.
    fn suggestion(
        &self,
        index: usize,
        icon_of: impl IntoElement,
        text: Div,
        open: SharedString,
        end: AnyElement,
        cx: &mut Context<Self>,
    ) -> Div {
        let radius = control_radius(&self.look);
        let foreground = self.look.palette.foreground;
        let pressed = color(foreground, PRESSED_FILL);
        let picked = self.picked == Some(index);
        div()
            .flex()
            .items_center()
            .child(
                div()
                    .id(("suggested", index))
                    .flex_1()
                    .min_w_0()
                    .h(px(self.suggestion_height()))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(8.))
                    .rounded(radius)
                    .cursor_pointer()
                    .when(picked, |row| row.bg(color(foreground, hover::HOVER)))
                    .map(|row| self.hovers(row))
                    .active(move |style| style.bg(pressed))
                    .on_click(cx.listener(move |this, _, window, cx| this.open(&open, window, cx)))
                    .child(icon_of)
                    .child(text.flex_1().min_w_0()),
            )
            .child(end)
    }

    /// What is over the page while its address is changed.
    fn over(&self, cx: &mut Context<Self>) -> Div {
        div()
            .size_full()
            .relative()
            .child(
                // The bar keeps its color.
                div()
                    .absolute()
                    .inset_0()
                    .top(px(self.page_top()))
                    .bg(self.page_dim()),
            )
            .child(self.under_typed(cx))
    }

    /// Brings a shortcut's menu up for a finger that rests on what this is in.
    fn held(&self, key: u64, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let browser = cx.entity().downgrade();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                    if phase.bubble()
                        && event.phase == TouchPhase::Started
                        && hitbox.is_hovered(window)
                    {
                        // Claims the touch, which ends in no tap.
                        window.prevent_default();
                        cx.stop_propagation();
                        let at = event.start_position;
                        let _ = browser.update(cx, |view, cx| view.ask_shortcut(key, at, cx));
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    /// What is suggested under the address of a wide window, over whatever is
    /// there.
    fn under_typed(&self, cx: &mut Context<Self>) -> Div {
        let suggested = self
            .suggesting()
            .then(|| self.suggested(self.suggested_face(), cx));
        let typed = self.typed.value().clamp(0.0, 1.0);
        div()
            .size_full()
            .pt(px(self.page_top() + 2.0 - 8.0 * (1.0 - typed)))
            .px(px(CONTENT_EDGE))
            .flex()
            .justify_center()
            // It is as high as what is in it.
            .items_start()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.stop_editing(window, cx)),
            )
            .children(suggested.map(|suggested| {
                suggested
                    .opacity(typed)
                    .max_w(px(self.under_address()))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            }))
    }

    fn home(&self, cx: &mut Context<Self>) -> Div {
        if self.app.is_some() {
            return self.splash(cx);
        }
        if self.over_page() {
            return self.over(cx);
        }
        if self.desk() {
            return self.desk_home(cx);
        }
        let radius = control_radius(&self.look);
        let pressed = color(self.look.palette.foreground, PRESSED_FILL);
        let shortcuts = home::shortcuts(&self.look, &self.sites, 1.0, 1.0, |tile, index| {
            let site = self.sites.get(index).cloned();
            let key = site.as_ref().map_or(0, |site| site.key);
            tile.id(("site", key))
                .relative()
                .min_w_0()
                .rounded(radius)
                .cursor_pointer()
                .active(move |style| style.bg(pressed))
                .on_click(cx.listener(move |this, _, window, cx| match &site {
                    Some(site) => this.open(&site.url, window, cx),
                    None => this.edit_shortcut(None, cx),
                }))
                .when(key > 0, |tile| {
                    tile.on_aux_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        if event.is_right_click() {
                            this.ask_shortcut(key, event.position(), cx);
                        }
                    }))
                    .child(self.held(key, cx))
                })
                .into_any_element()
        });
        let zoomed = self.hero.as_ref().is_some_and(|hero| hero.home);
        let come = decelerate(self.arrived.progress(Instant::now()));
        div()
            .size_full()
            .opacity(come)
            .pt(px(self.screen_top() + (1.0 - come) * look_motion::IN_RISE))
            .px(px(CONTENT_EDGE))
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(COLUMN))
                    .flex()
                    .flex_col()
                    .gap(px(ISLAND_GAP))
                    .children(
                        self.failure
                            .clone()
                            .map(|failure| island(&self.look).w_full().p(px(16.)).child(failure)),
                    )
                    .children(self.current_tab().filter(|tab| tab.private).map(|_| {
                        island(&self.look)
                            .w_full()
                            .p(px(16.))
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .child(icon(Icon::Private, px(26.), solid(self.look.accent_text)))
                            .child(div().flex_1().min_w_0().child(say(
                                "Private tab. Its history, searches and sign-ins are not kept",
                            )))
                    }))
                    // Under the address, or the keyboard would be over them.
                    .child(if self.suggesting() {
                        self.suggested(island(&self.look), cx)
                    } else {
                        shortcuts.when(zoomed, |island| island.invisible())
                    }),
            )
    }
}

impl Browser {
    /// The home of a computer's window: the sites in one row, in the middle.
    fn desk_home(&self, cx: &mut Context<Self>) -> Div {
        let now = Instant::now();
        let private = self.current_tab().is_some_and(|tab| tab.private);
        let come = |index: usize| {
            let (delay, millis) = home::arrival(index);
            decelerate(self.arrived.segment(delay, millis).progress(now))
        };
        let count = home::places(&self.sites);
        let grid = Grid::new(count, self.across - 2.0 * CONTENT_EDGE);
        let browser = cx.entity().downgrade();
        let tiles = (0..count).map(|index| {
            let site = self.sites.get(index).cloned();
            let key = site.as_ref().map(|site| site.key);
            let url = site.as_ref().map(|site| site.url.clone());
            let (opens, asks) = (browser.clone(), browser.clone());
            DeskTile {
                look: self.look.clone(),
                site,
                index,
                grid,
                come: come(index + 1),
                held: key == Some(self.dragged) && cx.has_active_drag(),
                opens: Rc::new(move |_, window, cx| {
                    let _ = opens.update(cx, |this, cx| match &url {
                        Some(url) => this.open(url, window, cx),
                        None => this.edit_shortcut(None, cx),
                    });
                }),
                asks: Rc::new(move |at, _, cx| {
                    let _ = asks.update(cx, |this, cx| this.ask_shortcut(key.unwrap_or(0), at, cx));
                }),
            }
        });
        // They are at the places the grid says, so that they can slide.
        let tiles = div()
            .mt(px(34.))
            .flex_none()
            .relative()
            .w(px(grid.width()))
            .h(px(grid.height()))
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Dragged>, _, cx| {
                    let key = event.drag(cx).0;
                    let at = event.event.position - event.bounds.origin;
                    if this.dragged != key {
                        this.dragged = key;
                        cx.notify();
                    }
                    this.move_shortcut(key, grid.at(at.x.into(), at.y.into()), cx);
                }),
            )
            .children(tiles);
        let note = self
            .failure
            .clone()
            .or_else(|| private.then(|| say("Its history, searches and sign-ins are not kept")));
        let first = come(0);
        let zoomed = self.hero.as_ref().is_some_and(|hero| hero.home);
        let page = div()
            .size_full()
            .pt(px(self.page_top()))
            .px(px(CONTENT_EDGE))
            .flex()
            .flex_col()
            .items_center()
            // A little over the middle, where the eye is.
            .child(div().flex_grow(2.0))
            .child(
                home::mark(&self.look, private)
                    .relative()
                    .top(px((1.0 - first) * look_motion::IN_RISE))
                    .opacity(first),
            )
            .children(note.map(|note| {
                div()
                    .mt(px(14.))
                    .max_w(px(COLUMN))
                    .text_color(solid(self.look.palette.secondary))
                    .opacity(first)
                    .child(note)
            }))
            .child(tiles)
            .child(div().flex_grow(3.0))
            .when(zoomed, |page| page.invisible());
        div()
            .size_full()
            .relative()
            .child(page)
            .child(div().absolute().inset_0().child(self.under_typed(cx)))
    }

    /// What a menu or a list over the page is filled with. It is another
    /// surface than the page, whose blur does not reach it: nearly opaque keeps
    /// the text readable.
    pub(crate) fn sheet_fill(&self) -> gpui::Hsla {
        home::sheet_fill(&self.look)
    }

    /// Opens the default file manager with `path` focused via
    /// `org.freedesktop.FileManager1.ShowItems`, falling back to the OpenURI
    /// portal (`OpenDirectory`) and finally opening the parent directory.
    fn reveal_file(&self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let token_rx = window.request_activation_token();
        cx.spawn(async move |_, cx| {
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
            let fallback = cx
                .background_spawn(async move {
                    if reveal_in_file_manager(&path, token.as_deref()).is_ok() {
                        None
                    } else {
                        path.parent().map(PathBuf::from).or(Some(path))
                    }
                })
                .await;
            if let Some(dir) = fallback {
                let _ = cx.update(|cx| cx.open_with_system(&dir));
            }
        })
        .detach();
    }
}

/// The tint of menus, popups and notices over what is blurred under them,
/// Firefox's page (`glass.js`) or our own screens. In the dark appearance it is
/// the backing of a window with the light of a pane on it, as a menu of Files
/// is: deep enough that a white page does not turn it gray, and of no color of
/// its own.
pub(crate) fn glass_fill(look: &Look) -> gpui::Hsla {
    let palette = &look.palette;
    if palette.pane_lift > 0.0 {
        let (glass, depth) = look.backing();
        color(lerp_rgb(glass, palette.foreground, GLASS_LIGHT), depth)
    } else {
        color(palette.glass, palette.island_floor)
    }
}

fn file_uri(path: &std::path::Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        let safe = byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~');
        if safe {
            uri.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut uri, "%{byte:02X}");
        }
    }
    uri
}

fn reveal_in_file_manager(path: &std::path::Path, token: Option<&str>) -> Result<(), String> {
    use std::os::fd::AsFd;
    let token = token.unwrap_or_default();
    let bus = zbus::blocking::Connection::session().map_err(|e| e.to_string())?;
    let uri = file_uri(path);
    if bus
        .call_method(
            Some("org.freedesktop.FileManager1"),
            "/org/freedesktop/FileManager1",
            Some("org.freedesktop.FileManager1"),
            "ShowItems",
            &(vec![uri.as_str()], token),
        )
        .is_ok()
    {
        return Ok(());
    }
    if let Ok(file) = std::fs::File::open(path) {
        let fd = zbus::zvariant::Fd::from(file.as_fd());
        let mut options: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
        if !token.is_empty() {
            options.insert("activation_token", zbus::zvariant::Value::from(token));
        }
        if bus
            .call_method(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                Some("org.freedesktop.portal.OpenURI"),
                "OpenDirectory",
                &("", fd, options),
            )
            .is_ok()
        {
            return Ok(());
        }
    }
    Err("no file manager service available".to_owned())
}

impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.wide = Self::is_wide(window);
        self.across = window.viewport_size().width.into();
        self.advance_tray(window);
        if self.menu.as_ref().is_some_and(|menu| menu.read(cx).gone()) {
            self.menu = None;
        }
        motion::drive(window, self.menu.is_some() && !self.menu_up(cx));
        self.advance_sheet(window, cx);
        self.advance_bar(window);
        self.advance_slide(window, cx);
        let asks = self.view == View::Settings && self.clearing == Clearing::Asked;
        let now = Instant::now();
        let up = if asks { 1.0 } else { 0.0 };
        if self.dialog.target() != up {
            self.dialog.set_target(up, now);
        }
        self.dialog.advance(now);
        motion::drive(window, !self.dialog.at_rest());
        // The page follows with the frame after the last it moves in.
        if self.keyboard.moving() {
            motion::drive(window, true);
        }
        let rect = self.page_rect(window);
        if let Some(page) = &mut self.page {
            page.place(rect);
        }
        // Where the page is under the window, it shows through it.
        let through = self.over_the_page() && self.page.as_ref().is_some_and(Page::shown);
        let columns = Self::columns(window);
        if self.columns != columns {
            self.columns = columns;
            self.tab_list.reset(grid_rows(self.tabs.len(), columns));
        }
        let picture_height = self.picture_height(columns, window);
        if self.picture_height != picture_height {
            self.picture_height = picture_height;
            self.tab_list.remeasure();
        }
        if std::mem::take(&mut self.reveal) {
            self.reveal_card(window);
        }
        self.advance_hero(window, cx);
        if self.view != View::Tabs {
            self.searching =
                self.view == View::Home && self.search.focus_handle(cx).is_focused(window);
        }
        self.advance_header(window, cx);
        self.advance_home(window);
        let zoom = gpui::app_zoom();
        let place = |side: i32| px(side as f32 / zoom);
        let place = Bounds::new(
            gpui::point(place(rect.x), place(rect.y + self.bar_shift())),
            gpui::size(place(rect.width), place(rect.height)),
        );
        let prev_page_place = self.page_place;
        self.page_place = self.page.as_ref().is_some_and(Page::shown).then_some(place);
        self.under = through.then_some(place);
        if !through {
            self.pierced = false;
        } else if !self.pierced {
            cx.on_next_frame(window, |view, _, cx| {
                view.pierced = view.under.is_some();
                cx.notify();
            });
        }
        let inline_notice = self.sync_notice(window, cx);
        if prev_page_place != self.page_place
            && let Some(popup) = self.notice.as_ref().and_then(|open| open.popup)
        {
            cx.defer(move |cx| {
                let _ = popup.update(cx, |_, _, cx| cx.notify());
            });
        }
        self.clear_panes();
        // How much of the tabs shows: all, none, or as the zoom has it.
        let tabs = match &self.hero {
            Some(hero) => hero.at().clamp(0.0, 1.0),
            None if self.view == View::Tabs => 1.0,
            None => 0.0,
        };
        let opaque_backing = self.look.window_alpha >= 1.0;
        window.set_background_appearance(if opaque_backing && !through {
            WindowBackgroundAppearance::Opaque
        } else {
            WindowBackgroundAppearance::Transparent
        });
        let home_fade = (1.0 - 3.0 * tabs).max(0.0);
        let (screen, slid) = match &self.slide {
            Some(slide) => (slide.screen, slide.at()),
            None => (self.view, 1.0),
        };
        let cached_content = slid > 0.0
            && (matches!(screen, View::Settings | View::List)
                || (screen == View::Home && self.hero.is_none()));
        let across = px(self.across);
        div()
            .key_context("Browser")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::back))
            .on_action(cx.listener(Self::escape))
            .on_action(cx.listener(Self::key))
            .on_key_down(cx.listener(Self::sheet_key))
            .capture_action(cx.listener(|this, _: &input::Down, _, cx| {
                this.step_suggested(true, cx);
            }))
            .capture_action(cx.listener(|this, _: &input::Up, _, cx| {
                this.step_suggested(false, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.extension_popup {
                        this.close_extension_popup();
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    if this.extension_popup {
                        this.close_extension_popup();
                        cx.notify();
                    }
                }),
            )
            .relative()
            .size_full()
            .map(|root| {
                let backing = backing(&self.look);
                if !through {
                    return root.bg(backing);
                }
                let bar = div().absolute().top_0().left_0().right_0();
                root.child(bar.h(place.origin.y).bg(backing))
            })
            .font(self.font.clone())
            .text_size(px(15.))
            .text_color(solid(self.look.palette.foreground))
            .when(tabs > 0.0, |root| {
                // On opaque backing, keep the cached tab grid at constant full
                // opacity and fade a single backing scrim over it so both
                // GPUI's view cache and WgpuRenderer's frame prefix-copy cache
                // hit on every Hero animation frame.
                let cached_tabs = AnyView::from(self.tabs_screen.clone())
                    .cached(StyleRefinement::default().size_full());
                if opaque_backing {
                    let scrim = color(self.look.backing().0, 1.0 - tabs);
                    root.child(div().absolute().inset_0().child(cached_tabs))
                        .when(tabs < 1.0, |root| {
                            root.child(div().absolute().inset_0().bg(scrim))
                        })
                } else {
                    root.child(div().absolute().inset_0().opacity(tabs).child(cached_tabs))
                }
            })
            .children(self.hero.as_ref().map(|hero| {
                hero.element(
                    place,
                    self.card_place.clone(),
                    self.picture_radius(),
                    self.pane(),
                    self.look.clone(),
                    self.sites.clone(),
                    self.screen_top() - self.page_top(),
                )
            }))
            // Its page is not there yet, or covers it.
            .when(
                self.app.is_some() && self.view == View::Page && !through && self.slide.is_none(),
                |root| root.child(div().absolute().inset_0().child(self.splash(cx))),
            )
            .children(self.leaves.map(|leaves| {
                let left = 1.0 - leaves.progress(Instant::now());
                div()
                    .absolute()
                    .inset_0()
                    .child(self.home(cx).opacity(left))
            }))
            .children(self.waits.filter(|_| self.app.is_none()).and_then(|waits| {
                let face = self.face(&self.current_tab()?.face(), alive::RING_FACE);
                Some(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(place.origin.y)
                        .h(place.size.height)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(alive::ring(&self.look, face, waits)),
                )
            }))
            // What the settings or a list push out.
            .children(self.slide.as_ref().filter(|_| slid < 1.0).map(|slide| {
                let base = div().absolute().inset_0().left(-across * slid).w(across);
                match (slide.base, &slide.picture) {
                    (View::Home, _) => base.child(self.home(cx)),
                    (View::Page, Some(picture)) => base.child(hero::page(picture.clone(), place)),
                    _ => base,
                }
            }))
            .when(cached_content, |root| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .left(across * (1.0 - slid))
                        .w(across)
                        .child(
                            AnyView::from(self.content_screen.clone())
                                .cached(StyleRefinement::default().size_full()),
                        ),
                )
            })
            .when(
                self.view == View::Tabs
                    && home_fade > 0.0
                    && self
                        .hero
                        .as_ref()
                        .is_some_and(|hero| hero.under_home || (hero.home && self.searching)),
                |root| root.child(self.home(cx).opacity(home_fade)),
            )
            .children(
                (!self.fullscreen && self.bar_shift() > -BAR as i32 && self.barred())
                    .then(|| self.bar(tabs, cx)),
            )
            .children(
                (asks || self.dialog.value() > 0.01)
                    .then(|| self.clear_dialog(self.dialog.value().clamp(0.0, 1.0), cx)),
            )
            .children(self.tray.as_ref().map(|tray| {
                let over = through && self.look.window_alpha < 1.0;
                self.tray_element(tray, over.then_some(place), window, cx)
            }))
            .children((self.menu.clone()).map(|menu| div().absolute().inset_0().child(menu)))
            .children(self.sheet.as_ref().map(|sheet| {
                self.sheet_element(sheet, self.keyboard.height(), self.under, window, cx)
            }))
            .children(inline_notice)
    }
}

/// The tabs grid as its own cached view so Hero zoom, sheet slides and bar
/// updates reuse its layout, paint records and GPU prefix snapshot.
struct TabsScreen {
    browser: WeakEntity<Browser>,
}

impl Render for TabsScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.browser
            .update(cx, |browser, cx| {
                browser.card_place.set(None);
                if browser.shuffle.as_ref().is_some_and(|on| !on.running()) {
                    let done = browser.shuffle.take();
                    browser.release_shuffle(done, Some(&mut *window), cx);
                    browser.fit_tab_list();
                }
                motion::drive(window, browser.shuffle.is_some());
                browser.tabs_screen(cx)
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}

/// Home, Settings and List screens as a cached view under the bar, dialogs
/// and sliding sheets.
struct ContentScreen {
    browser: WeakEntity<Browser>,
}

impl Render for ContentScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let screen = |browser: &Browser| match &browser.slide {
            Some(slide) => slide.screen,
            None => browser.view,
        };
        self.browser
            .update(cx, |browser, cx| match screen(browser) {
                View::Home if browser.hero.is_none() => {
                    motion::drive(window, browser.arrived.running(Instant::now()));
                    browser.home(cx).into_any_element()
                }
                View::Settings => browser.settings_screen(cx),
                View::List => browser.list_screen(cx),
                View::Home | View::Page | View::Tabs => div().into_any_element(),
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}

/// Rounds a wide header's height to a whole Wayland surface unit so GPUI's
/// bottom divider lands on the same physical pixel boundary as Firefox's
/// subsurface (`page_rect`), avoiding a 1 px seam under fractional scales.
fn surface_aligned_top(top: f32, zoom: f32) -> f32 {
    if zoom > 0.0 {
        (top * zoom).round() / zoom
    } else {
        top
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{file_uri, is_phone_from, surface_aligned_top};

    #[test]
    fn phone_mode_follows_shell_profile_and_chassis_type() {
        assert!(is_phone_from(Some(b"handset\0"), None));
        assert!(is_phone_from(Some(b"tablet\0"), Some("desktop")));
        assert!(is_phone_from(None, Some("mobile")));
        assert!(is_phone_from(Some(b"embedded\0"), Some("mobile")));
        assert!(!is_phone_from(None, None));
        assert!(!is_phone_from(None, Some("desktop")));
        assert!(!is_phone_from(Some(b"laptop\0"), Some("desktop")));
    }

    #[test]
    fn file_uri_encodes_spaces_and_special_characters() {
        assert_eq!(
            file_uri(Path::new("/home/logix/Downloads/my file #1 (2).png")),
            "file:///home/logix/Downloads/my%20file%20%231%20%282%29.png"
        );
    }

    #[test]
    fn wide_header_top_aligns_with_page_subsurface_across_scales() {
        let zoom = 0.9_f32;
        let aligned = surface_aligned_top(94.0, zoom);
        let surface_y = (aligned * zoom).round();
        assert_eq!(surface_y, 85.0);
        for phys_scale in [1.0_f32, 1.1, 1.15, 1.2, 1.25, 1.5, 2.0, 2.2, 3.0] {
            let gpui_scale = phys_scale * zoom;
            let header_bottom_px = (aligned * gpui_scale).round();
            let subsurface_top_px = (surface_y * phys_scale).round();
            assert_eq!(
                header_bottom_px, subsurface_top_px,
                "scale {phys_scale}: header {header_bottom_px} != subsurface {subsurface_top_px}"
            );
        }
    }
}
