//! The Packages window, a store to Denial's mobile materials (Islands,
//! denial/docs/MOBILE_APP_MATERIALS.md). Three tabs: Discover, with the
//! search field, the pick of the week, the updates and shelves of apps;
//! Updates; and Installed. An app's page installs, updates or removes it,
//! and the sheet at the bottom shows what a change would do before it signs
//! in and runs it.
//!
//! Every screen is a virtual list (`denial_look_gpui::island_list`), and
//! what the lists show is worked out when the data changes, in the
//! `restock` functions, never while drawing.

mod chrome;
mod device;
mod discover;
mod flash;
mod page;
mod parts;
mod sheet;
mod tabs;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use denial_look::mobile::{TAB_BAR, content_bottom};
use denial_look::words::{fill, tr};
use denial_look::{INSET, Look, SettingsWatch, Tween, decelerate, motion};
use denial_look_gpui::input::TextInput;
use denial_look_gpui::motion::{Indicator, Launch};
use denial_look_gpui::{Icon, Item, backing, island_list, keep_count, list_state, solid};
use denial_packages::{Boot, Details, Found, Kind, Packages1Proxy, Plan};
use futures_lite::StreamExt;
use gpui::{
    AnyView, App, AsyncApp, Context, Entity, FocusHandle, Focusable, Font, ListState, ScrollHandle,
    StyleRefinement, Task, WeakEntity, Window, actions, div, prelude::*, px,
};

use crate::catalog::Catalog;
use crate::service::{self, Event};
use crate::store::{self, Shelf, UpdateGroups};
use device::Write;
use flash::{Flash, Order};
use parts::{notice, size};
use sheet::{Closed, Sheet};

actions!(packages, [Back]);

/// Catalog apps a search looks up in the repositories.
const CATALOG_HITS: usize = 40;
/// Typing settles this long before a search.
const SETTLE: Duration = Duration::from_millis(180);
const NOT_RUNNING: &str = "The package service is not installed";

enum Link {
    Connecting,
    Ready(Packages1Proxy<'static>),
    Unavailable(String),
}

enum Updates {
    Checking,
    Ready(Plan),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Discover,
    Updates,
    Installed,
}

/// A screen over the tabs; Back goes to the one under it.
#[derive(Clone, PartialEq, Eq)]
enum Page {
    /// Every app of a shelf, by its index.
    Shelf(usize),
    /// The updates of packages that are not apps.
    System,
    /// A package's page, by its name.
    Package(String),
    /// The phone: its kernel and startup, and their updates.
    Device,
}

impl Tab {
    /// Its place in the tab bar, from the left.
    fn index(self) -> usize {
        match self {
            Tab::Discover => 0,
            Tab::Updates => 1,
            Tab::Installed => 2,
        }
    }
}

/// What the window shows under the top group.
#[derive(Clone, PartialEq, Eq)]
enum Shown {
    Tab(Tab),
    Page(Page),
}

/// A screen arriving (MOBILE_APP_MATERIALS.md, Motion): opened, it slides
/// in from the right over the one it leaves, which moves a little left and
/// fades; Back is the same backwards; tabs slide side by side in their
/// order, nothing fading.
struct Move {
    clock: Tween,
    leaving: Shown,
    how: How,
}

#[derive(Clone, Copy)]
enum How {
    Open,
    Back,
    Tabs { from: usize, to: usize },
}

/// How far left the screen under one opening moves, in widths.
const PARALLAX: f32 = 0.3;

impl Move {
    /// How far it has come, on the decelerate curve.
    fn done(&self, now: Instant) -> f32 {
        decelerate(self.clock.progress(now))
    }

    /// Where the leaving and the arriving screen are, in widths from their
    /// place, and how much of them shows; and whether the arriving one is
    /// over the other.
    fn places(&self, now: Instant) -> ((f32, f32), (f32, f32), bool) {
        let t = self.done(now);
        match self.how {
            How::Open => ((-PARALLAX * t, 1.0 - t), (1.0 - t, 1.0), true),
            How::Back => ((t, 1.0), (-PARALLAX * (1.0 - t), t), false),
            How::Tabs { from, to } => {
                let side = if to > from { 1.0 } else { -1.0 };
                ((-side * t, 1.0), (side * (1.0 - t), 1.0), true)
            }
        }
    }
}

/// What Discover lists, without a search.
#[derive(Clone, Copy)]
enum DiscoverItem {
    /// Packages cannot reach the service.
    Unavailable,
    Pick,
    Updates,
    Featured,
    Essentials,
    /// The shelves as a grid of cards.
    Shelves,
}

/// What the Updates tab lists.
#[derive(Clone, Copy)]
enum UpdateItem {
    Summary,
    /// The phone's row, which opens its page.
    Device,
    Denial(usize),
    App(usize),
    System,
}

/// What a package's page lists.
#[derive(Clone, Copy)]
enum PageItem {
    Head,
    Facts,
    About,
    Rows,
}

/// What the phone's page lists.
#[derive(Clone, Copy)]
enum DeviceItem {
    Head,
    /// An update on trial, or one the phone put back.
    Notice,
    /// A partition, by its index in the status.
    Part(usize),
    /// How to write a kernel from the bootloader.
    Bootloader,
}

/// A package's details, as its page reads them.
enum PageDetails {
    Waiting,
    Read(Box<Details>),
    /// No repository has it, or the service failed.
    Missing,
}

/// An app as See all lists it, worked out when the data changes.
struct AppRow {
    package: String,
    name: String,
    summary: String,
    badges: Vec<Badge>,
}

/// A short fact about an app on its row.
struct Badge {
    text: &'static str,
    /// The accent, for what asks for a tap: an update.
    accent: bool,
}

/// The week's pick, once the repositories said it is there.
struct Pick {
    details: Details,
    /// The shelf it is on and its size.
    meta: String,
}

/// The lists of every screen; each keeps its scroll while another shows.
struct Lists {
    search: ListState,
    updates: ListState,
    installed: ListState,
    shelf: ListState,
    system: ListState,
    page: ListState,
    device: ListState,
}

pub struct Packages {
    look: Rc<Look>,
    font: Font,
    focus_handle: FocusHandle,
    catalog: Arc<Catalog>,
    link: Link,
    /// A change runs, ours or another client's.
    busy: bool,
    installed: Vec<Found>,
    updates: Updates,
    refreshing: bool,
    refresh_since: Option<Instant>,
    search: Entity<TextInput>,
    query: String,
    /// What the query found; None while it is asked.
    hits: Option<Vec<Found>>,
    tab: Tab,
    pages: Vec<Page>,
    /// The package page's package, at once, and its details once read.
    opened: Option<Found>,
    reading: PageDetails,
    about_open: bool,
    sheet: Option<Entity<Sheet>>,
    /// The sheet that writes a kernel or a startup.
    flash: Option<Entity<Flash>>,
    /// The phone's kernel and startup, as phonewave-boot reports them
    /// through the service; an empty `device` hides its section.
    boot: Boot,
    /// The signed list is being downloaded.
    boot_checking: bool,
    /// Why the last download of the list failed.
    boot_error: Option<String>,
    /// The catalog's icons as GPUI draws them, once looked at; None when
    /// one cannot be read.
    icons: HashMap<PathBuf, Option<PathBuf>>,
    /// Icons drawing wanted that are not looked at yet.
    wanted: RefCell<Vec<PathBuf>>,
    decoding: bool,

    // What the screens show, worked out when the data changes.
    shelves: Vec<Shelf>,
    /// The featured list as installed, and those of it Discover shows.
    featured_listed: Vec<String>,
    featured: Vec<String>,
    /// Discover's Essentials, by package.
    essentials: Vec<String>,
    pick: Option<Pick>,
    discover: Vec<DiscoverItem>,
    groups: UpdateGroups,
    update_items: Vec<UpdateItem>,
    /// The packages an upgrade moves.
    upgradable: HashSet<String>,
    /// Packages of Denial's own repositories.
    ours: HashSet<String>,
    /// Discover's line about the updates, and the apps it shows.
    headline: String,
    headline_apps: Vec<String>,
    installed_apps: Vec<Found>,
    installed_others: Vec<Found>,
    page_items: Vec<PageItem>,
    /// The apps of the shelf See all shows.
    shelf_rows: Vec<AppRow>,
    device_items: Vec<DeviceItem>,
    /// The phone row's line, and how many of its partitions have an update.
    device_line: String,
    boot_waiting: usize,
    lists: Lists,
    screens: Entity<Screens>,
    /// The screen arriving, while it moves.
    moving: Option<Move>,
    /// Velocity-preserving spring position of the bottom tab pill.
    tab_indicator: Indicator,
    /// Staggered Islands launch entrance for Discover and floating chrome.
    launch: Launch,
    /// Discover's scroll, kept while another tab shows.
    discover_scroll: ScrollHandle,
    /// The status bar's height over the window, where Packages lays itself
    /// out under it.
    status_top: f32,

    _service: Task<()>,
    _settings: Task<()>,
    _catalog: Task<()>,
    _search: Task<()>,
    _details: Task<()>,
    _pick: Task<()>,
    _featured: Task<()>,
    _boot: Task<()>,
    _subscriptions: Vec<gpui::Subscription>,
}

impl Focusable for Packages {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Packages {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let look = Look::load();
        let font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
        let search = cx.new(|cx| TextInput::new(tr("Search apps and packages"), &look, 1, cx));
        let mut subscriptions = vec![cx.observe(&search, |this, _, cx| this.find(cx))];
        // On a phone Packages reaches the top of the screen: what scrolls
        // goes under the status bar, and the top group sits below it.
        let (status_top, insets) =
            denial_look_gpui::under_status_bar(window, cx, |this: &mut Self| &mut this.status_top);
        subscriptions.extend(insets);
        let tab_indicator = Indicator::new(Tab::Discover.index(), &look);
        let launch = Launch::start(&look, 5);
        let mut packages = Self {
            look: Rc::new(look),
            font,
            focus_handle: cx.focus_handle(),
            catalog: Arc::new(Catalog::default()),
            link: Link::Connecting,
            busy: false,
            installed: Vec::new(),
            updates: Updates::Checking,
            refreshing: false,
            refresh_since: None,
            search,
            query: String::new(),
            hits: None,
            tab: Tab::Discover,
            pages: Vec::new(),
            opened: None,
            reading: PageDetails::Waiting,
            about_open: false,
            sheet: None,
            flash: None,
            boot: Boot::default(),
            boot_checking: false,
            boot_error: None,
            icons: HashMap::new(),
            wanted: RefCell::new(Vec::new()),
            decoding: false,
            shelves: Vec::new(),
            featured_listed: Vec::new(),
            featured: Vec::new(),
            essentials: Vec::new(),
            pick: None,
            discover: Vec::new(),
            groups: UpdateGroups::default(),
            update_items: Vec::new(),
            upgradable: HashSet::new(),
            ours: HashSet::new(),
            headline: String::new(),
            headline_apps: Vec::new(),
            installed_apps: Vec::new(),
            installed_others: Vec::new(),
            page_items: Vec::new(),
            shelf_rows: Vec::new(),
            device_items: Vec::new(),
            device_line: String::new(),
            boot_waiting: 0,
            discover_scroll: ScrollHandle::new(),
            status_top,
            moving: None,
            tab_indicator,
            launch,
            screens: {
                let packages = cx.entity();
                cx.new(|cx| {
                    // Whatever changes Packages may change what they show.
                    cx.observe(&packages, |_, _, cx| cx.notify()).detach();
                    Screens {
                        packages: packages.downgrade(),
                    }
                })
            },
            lists: Lists {
                search: list_state(0),
                updates: list_state(0),
                installed: list_state(0),
                shelf: list_state(0),
                system: list_state(0),
                page: list_state(0),
                device: list_state(0),
            },
            _service: cx.spawn(async move |this, cx| Self::follow(this, cx).await),
            _settings: cx.spawn(async move |this, cx| Self::follow_settings(this, cx).await),
            _catalog: cx.spawn(async move |this, cx| {
                let (catalog, featured) = cx
                    .background_spawn(async { (Catalog::load(), store::read_featured()) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.catalog = Arc::new(catalog);
                    view.featured_listed = featured;
                    view.shelves = store::shelves(&view.catalog);
                    view.restock_updates();
                    view.restock_installed();
                    view.restock_discover();
                    view.choose_pick(cx);
                    view.find_featured(cx);
                    view.find(cx);
                    cx.notify();
                });
            }),
            _search: Task::ready(()),
            _details: Task::ready(()),
            _pick: Task::ready(()),
            _featured: Task::ready(()),
            _boot: Task::ready(()),
            _subscriptions: subscriptions,
        };
        packages.restock_discover();
        packages.restock_updates();
        packages.restock_installed();
        packages
    }

    async fn follow_settings(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        let mut watch = match SettingsWatch::new() {
            Ok(watch) => watch,
            Err(error) => return eprintln!("packages: following Denial's settings: {error}"),
        };
        loop {
            if let Err(error) = watch.changed().await {
                return eprintln!("packages: following Denial's settings: {error}");
            }
            let look = cx.background_spawn(async { Look::load() }).await;
            let taken = this.update(cx, |view, cx| {
                let now = Instant::now();
                view.font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
                view.search.update(cx, |input, cx| input.restyle(&look, cx));
                view.tab_indicator.restyle(&look, now);
                view.look = Rc::new(look);
                if let Some(sheet) = &view.sheet {
                    let look = view.look.clone();
                    sheet.update(cx, |sheet, cx| {
                        sheet.look = look;
                        cx.notify();
                    });
                }
                if let Some(flash) = &view.flash {
                    let look = view.look.clone();
                    flash.update(cx, |flash, cx| {
                        flash.look = look;
                        cx.notify();
                    });
                }
                cx.notify();
            });
            if taken.is_err() {
                return;
            }
        }
    }

    /// Reaches the service, reads what is installed and what would update
    /// from its copy at once, then refreshes the copy and plans again.
    async fn follow(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        let unavailable = |error: zbus::Error| {
            move |view: &mut Self, cx: &mut Context<Self>| {
                view.link = Link::Unavailable(service::said(&error));
                view.restock_discover();
                view.restock_updates();
                view.restock_installed();
                cx.notify();
            }
        };
        let proxy = match service::connect().await {
            Ok(proxy) => proxy,
            Err(error) => {
                let _ = this.update(cx, unavailable(error));
                return;
            }
        };
        let events = match service::events(&proxy).await {
            Ok(events) => events,
            Err(error) => {
                let _ = this.update(cx, unavailable(error));
                return;
            }
        };
        let busy = proxy.busy().await.unwrap_or(false);
        let linked = this.update(cx, |view, cx| {
            view.link = Link::Ready(proxy.clone());
            view.busy = busy;
            view.reload(true, cx);
            // A page opened before the service answered, from `packages NAME`.
            view.reread_details(cx);
            view.choose_pick(cx);
            view.find_featured(cx);
            view.find(cx);
        });
        if linked.is_err() {
            return;
        }
        let mut events = std::pin::pin!(events);
        while let Some(event) = events.next().await {
            if this.update(cx, |view, cx| view.take(event, cx)).is_err() {
                return;
            }
        }
    }

    fn proxy(&self) -> Option<Packages1Proxy<'static>> {
        match &self.link {
            Link::Ready(proxy) => Some(proxy.clone()),
            _ => None,
        }
    }

    /// Reads the installed packages and plans the upgrade; with `refresh`,
    /// downloads the repositories' databases first, after a first answer
    /// from what the service already has.
    fn reload(&mut self, refresh: bool, cx: &mut Context<Self>) {
        let Some(proxy) = self.proxy() else {
            return;
        };
        self.reload_boot(refresh, cx);
        self.refreshing = refresh;
        self.refresh_since = refresh.then(Instant::now);
        if matches!(self.updates, Updates::Failed(_)) {
            self.updates = Updates::Checking;
        }
        self.restock_updates();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let read = async |proxy: &Packages1Proxy<'static>| {
                let installed = proxy.installed().await;
                let plan = proxy.plan(Kind::Upgrade.as_str(), &[]).await;
                (installed, plan)
            };
            let first = read(&proxy).await;
            let taken = this.update(cx, |view, cx| view.take_state(first, !refresh, cx));
            if taken.is_err() || !refresh {
                return;
            }
            let refreshed = proxy.refresh().await;
            let second = read(&proxy).await;
            let _ = this.update(cx, |view, cx| {
                view.refreshing = false;
                view.refresh_since = None;
                if let Err(error) = refreshed {
                    eprintln!("packages: refresh: {}", service::said(&error));
                }
                view.take_state(second, true, cx);
                view.find_featured(cx);
            });
        })
        .detach();
    }

    /// Reads the phone's kernel and startup; with `check`, downloads the
    /// signed list after a first answer from the one the phone holds.
    fn reload_boot(&mut self, check: bool, cx: &mut Context<Self>) {
        let Some(proxy) = self.proxy() else {
            return;
        };
        if self.boot_checking != check {
            self.boot_checking = check;
            cx.notify();
        }
        self._boot = cx.spawn(async move |this, cx| {
            let status = proxy.boot_status().await;
            let taken = this.update(cx, |view, cx| view.take_boot(status, false, cx));
            if taken.is_err() || !check {
                return;
            }
            let checked = proxy.boot_check().await;
            let _ = this.update(cx, |view, cx| {
                view.boot_checking = false;
                view.take_boot(checked, true, cx);
                cx.notify();
            });
        });
    }

    fn take_boot(&mut self, read: zbus::Result<Boot>, checked: bool, cx: &mut Context<Self>) {
        match read {
            Ok(boot) => {
                if checked {
                    self.boot_error = None;
                }
                if boot != self.boot {
                    self.boot = boot;
                    self.restock_device();
                    self.restock_updates();
                }
                cx.notify();
            }
            // The list could not be downloaded or checked: the page says
            // why, and keeps what the phone holds.
            Err(error) if checked => {
                self.boot_error = Some(service::said(&error));
                cx.notify();
            }
            // A service without boot images, as an older one: no section.
            Err(error) => eprintln!("packages: boot images: {}", service::said(&error)),
        }
    }

    /// Opens the sheet that writes `write` to `part`.
    fn ask_flash(&mut self, part: &str, write: Write, cx: &mut Context<Self>) {
        if self.flash.is_some() || self.sheet.is_some() {
            return;
        }
        let Some(proxy) = self.proxy() else {
            return;
        };
        let Some(found) = self.boot.part(part) else {
            return;
        };
        let title = match &write {
            Write::Release(id) => match found.release(id) {
                Some(release) if part == device::BOOT => fill(
                    "Install {release}",
                    &[("release", &device::release_title(part, release))],
                ),
                Some(release) => fill("Install the startup of {date}", &[("date", &release.date)]),
                None => return,
            },
            Write::Back => String::new(),
        };
        let order = Order {
            part: part.to_owned(),
            write,
            title,
            bootloader: self.boot.bootloader,
        };
        let look = self.look.clone();
        let busy = self.busy;
        let flash = cx.new(|_| Flash::new(look, proxy, order, busy));
        self._subscriptions
            .push(cx.subscribe(&flash, |this, _, _: &Closed, cx| {
                this.flash = None;
                cx.notify();
            }));
        self.flash = Some(flash);
        cx.notify();
    }

    fn take_state(
        &mut self,
        (installed, plan): (zbus::Result<Vec<Found>>, zbus::Result<Plan>),
        last: bool,
        cx: &mut Context<Self>,
    ) {
        match installed {
            Ok(installed) => {
                if installed != self.installed {
                    self.installed = installed;
                    self.restock_installed();
                }
            }
            Err(error) if service::missing(&error) => {
                self.link = Link::Unavailable(tr(NOT_RUNNING).into());
                self.restock_installed();
            }
            Err(error) => eprintln!("packages: installed: {}", service::said(&error)),
        }
        match plan {
            Ok(plan) => self.updates = Updates::Ready(plan),
            Err(error) if last => self.updates = Updates::Failed(service::said(&error)),
            Err(_) => {}
        }
        self.restock_updates();
        self.restock_discover();
        self.restock_page();
        if let Some(shelf) = self.shown_shelf() {
            self.restock_shelf(shelf);
        }
        cx.notify();
    }

    fn take(&mut self, event: Event, cx: &mut Context<Self>) {
        if let Some(sheet) = &self.sheet {
            sheet.update(cx, |sheet, cx| sheet.take(&event, cx));
        }
        if let Some(flash) = &self.flash {
            flash.update(cx, |flash, cx| flash.take(&event, cx));
        }
        match event {
            Event::Busy(busy) => {
                if self.busy != busy {
                    self.busy = busy;
                    cx.notify();
                }
            }
            Event::Finished { .. } => {
                self.reload(false, cx);
                self.reread_details(cx);
                self.choose_pick(cx);
                self.find(cx);
            }
            // Progress and pacman's lines are the sheet's alone.
            Event::Progress { .. } | Event::Message(_) => {}
        }
    }

    /// Searches the repositories and the catalog for the field's text once
    /// typing settles.
    fn find(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).text().trim().to_owned();
        let changed = query != self.query;
        self.query = query.clone();
        if query.is_empty() {
            self.hits = None;
            self._search = Task::ready(());
            if changed {
                cx.notify();
            }
            return;
        }
        let Some(proxy) = self.proxy() else {
            return;
        };
        if changed {
            self.hits = None;
            self.lists.search.reset(1);
        }
        let catalog = self.catalog.clone();
        self._search = cx.spawn(async move |this, cx| {
            async_io::Timer::after(SETTLE).await;
            let apps: Vec<String> = catalog
                .search(&query)
                .into_iter()
                .take(CATALOG_HITS)
                .collect();
            let names: Vec<&str> = apps.iter().map(String::as_str).collect();
            let looked = if names.is_empty() {
                Ok(Vec::new())
            } else {
                proxy.lookup(&names).await
            };
            let found = proxy.search(&query).await;
            let _ = this.update(cx, |view, cx| {
                if view.query != query {
                    return;
                }
                let hits = merge(&apps, looked.unwrap_or_default(), found.unwrap_or_default());
                if view.hits.as_ref() == Some(&hits) {
                    return;
                }
                view.lists.search.reset(hits.len().max(1));
                view.hits = Some(hits);
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Opens `name`'s page, as `packages NAME` asks.
    pub fn open_package(&mut self, name: String, cx: &mut Context<Self>) {
        if self.pages.last() == Some(&Page::Package(name.clone())) {
            return;
        }
        self.open(name, None, cx);
    }

    /// Opens a package's page; `found` shows at once what is known of it.
    fn open(&mut self, package: String, found: Option<Found>, cx: &mut Context<Self>) {
        self.opened = Some(found.unwrap_or_else(|| Found {
            name: package.clone(),
            ..Found::default()
        }));
        self.reading = PageDetails::Waiting;
        self.about_open = false;
        let leaving = self.shown();
        self.pages.retain(|page| !matches!(page, Page::Package(_)));
        self.pages.push(Page::Package(package));
        self.start(How::Open, leaving);
        self.lists.page.reset(0);
        self.restock_page();
        self.reread_details(cx);
        cx.notify();
    }

    fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        match page {
            Page::Shelf(shelf) => {
                self.restock_shelf(shelf);
                self.lists.shelf.reset(self.shelf_rows.len());
            }
            Page::System => self.lists.system.reset(self.groups.system.len()),
            Page::Device => {
                self.lists.device.reset(self.device_items.len());
                // A trial may have ended since: phonewave-boot-accept keeps
                // the update a minute after Denial starts.
                if !self.boot_checking {
                    self.reload_boot(false, cx);
                }
            }
            Page::Package(_) => {}
        }
        let leaving = self.shown();
        self.pages.push(page);
        self.start(How::Open, leaving);
        cx.notify();
    }

    fn switch(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab != tab {
            let leaving = self.shown();
            let from = self.tab.index();
            self.tab = tab;
            self.tab_indicator.set(tab.index(), Instant::now());
            self.start(
                How::Tabs {
                    from,
                    to: tab.index(),
                },
                leaving,
            );
            cx.notify();
        }
    }

    /// What the window shows now.
    fn shown(&self) -> Shown {
        match self.pages.last() {
            Some(page) => Shown::Page(page.clone()),
            None => Shown::Tab(self.tab),
        }
    }

    /// Moves from `leaving` to what shows now.
    fn start(&mut self, how: How, leaving: Shown) {
        if leaving != self.shown() {
            self.moving = Some(Move {
                clock: self.look.tween(motion::SLIDE),
                leaving,
                how,
            });
        }
    }

    fn reread_details(&mut self, cx: &mut Context<Self>) {
        let (Some(Page::Package(name)), Some(proxy)) = (self.pages.last().cloned(), self.proxy())
        else {
            return;
        };
        self._details = cx.spawn(async move |this, cx| {
            let details = proxy.details(&name).await;
            let _ = this.update(cx, |view, cx| {
                if view.pages.last() != Some(&Page::Package(name)) {
                    return;
                }
                view.reading = match details {
                    Ok(details) => {
                        view.opened = Some(details.found.clone());
                        PageDetails::Read(Box::new(details))
                    }
                    Err(error) => {
                        eprintln!("packages: details: {}", service::said(&error));
                        PageDetails::Missing
                    }
                };
                view.restock_page();
                cx.notify();
            });
        });
    }

    /// The week's pick: the first of this week's picks the repositories
    /// have.
    fn choose_pick(&mut self, cx: &mut Context<Self>) {
        let Some(proxy) = self.proxy() else {
            return;
        };
        let picks = store::picks(&self.catalog, store::this_week());
        if picks.is_empty() {
            return;
        }
        let catalog = self.catalog.clone();
        self._pick = cx.spawn(async move |this, cx| {
            for package in picks {
                let Ok(details) = proxy.details(package).await else {
                    continue;
                };
                let shelf = catalog.app(package).and_then(|app| {
                    store::SHELVES
                        .iter()
                        .find(|shelf| app.categories.iter().any(|category| shelf.has(category)))
                });
                let bytes = if details.download > 0 {
                    details.download
                } else {
                    details.installed_size
                };
                let meta = match shelf {
                    Some(shelf) => format!("{} · {}", tr(shelf.title), size(bytes)),
                    None => size(bytes),
                };
                let _ = this.update(cx, |view, cx| {
                    view.pick = Some(Pick { details, meta });
                    view.restock_discover();
                    if let Some(shelf) = view.shown_shelf() {
                        view.restock_shelf(shelf);
                    }
                    cx.notify();
                });
                return;
            }
        });
    }

    /// The featured apps the repositories have, or that are installed.
    fn find_featured(&mut self, cx: &mut Context<Self>) {
        let Some(proxy) = self.proxy() else {
            return;
        };
        if self.featured_listed.is_empty() {
            return;
        }
        let listed = self.featured_listed.clone();
        self._featured = cx.spawn(async move |this, cx| {
            let names: Vec<&str> = listed.iter().map(String::as_str).collect();
            let found = match proxy.lookup(&names).await {
                Ok(found) => found,
                Err(error) => {
                    return eprintln!("packages: featured: {}", service::said(&error));
                }
            };
            let _ = this.update(cx, |view, cx| {
                let featured = store::featured(&view.catalog, &listed, &found);
                if featured != view.featured {
                    view.featured = featured;
                    view.restock_discover();
                    cx.notify();
                }
            });
        });
    }

    /// Denial's Back gesture and Escape: the sheet closes, then the page,
    /// then the search, then Discover shows, then the window closes.
    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(sheet) = self.sheet.clone() {
            if sheet.read(cx).closable() {
                sheet.update(cx, |sheet, cx| sheet.close(cx));
            }
        } else if let Some(flash) = self.flash.clone() {
            if flash.read(cx).closable() {
                flash.update(cx, |flash, cx| flash.close(cx));
            }
        } else if !self.pages.is_empty() {
            // The page that leaves keeps what it shows while it slides away.
            let leaving = self.shown();
            self.pages.pop();
            self.start(How::Back, leaving);
        } else if !self.query.is_empty() {
            self.search.update(cx, |input, cx| input.clear(cx));
        } else if self.tab != Tab::Discover {
            self.switch(Tab::Discover, cx);
        } else {
            window.remove_window();
        }
        cx.notify();
    }

    /// Opens the sheet with what `kind` of `names` would do.
    fn ask(
        &mut self,
        kind: Kind,
        names: Vec<String>,
        title: String,
        plan: Option<Plan>,
        cx: &mut Context<Self>,
    ) {
        let Some(proxy) = self.proxy() else {
            return;
        };
        let look = self.look.clone();
        let busy = self.busy;
        let sheet = cx.new(|cx| Sheet::new(look, proxy, kind, names, title, plan, busy, cx));
        self._subscriptions
            .push(cx.subscribe(&sheet, |this, _, _: &Closed, cx| {
                this.sheet = None;
                cx.notify();
            }));
        self.sheet = Some(sheet);
        cx.notify();
    }

    /// The sheet for every update.
    fn update_all(&mut self, cx: &mut Context<Self>) {
        // The plan the window holds: the service checks it again before
        // anything runs, and shows a new one when the repositories moved.
        let plan = match &self.updates {
            Updates::Ready(plan) => Some(plan.clone()),
            _ => None,
        };
        let count = plan.as_ref().map_or(0, |plan| plan.changes.len());
        let title = fill("Update {count} packages", &[("count", &count.to_string())]);
        self.ask(Kind::Upgrade, Vec::new(), title, plan, cx);
    }

    /// Decodes the icons drawing wanted, a batch at a time, off the main
    /// thread. Lists draw their rows after `render`, so they call it too.
    fn decode_wanted(&mut self, cx: &mut Context<Self>) {
        if self.decoding || self.wanted.borrow().is_empty() {
            return;
        }
        let mut wanted = std::mem::take(&mut *self.wanted.borrow_mut());
        wanted.sort();
        wanted.dedup();
        wanted.retain(|icon| !self.icons.contains_key(icon));
        if wanted.is_empty() {
            return;
        }
        self.decoding = true;
        cx.spawn(async move |this, cx| {
            let drawn = cx
                .background_spawn(async move {
                    wanted
                        .into_iter()
                        .map(|icon| {
                            let drawn = crate::icons::drawable(&icon);
                            (icon, drawn)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.icons.extend(drawn);
                view.decoding = false;
                cx.notify();
            });
        })
        .detach();
    }

    // Working out what the screens show.

    fn restock_discover(&mut self) {
        let mut items = Vec::new();
        if matches!(self.link, Link::Unavailable(_)) {
            items.push(DiscoverItem::Unavailable);
        } else {
            if self.pick.is_some() {
                items.push(DiscoverItem::Pick);
            }
            if matches!(&self.updates, Updates::Ready(plan) if !plan.changes.is_empty()) {
                items.push(DiscoverItem::Updates);
            }
            if !self.featured.is_empty() {
                items.push(DiscoverItem::Featured);
            }
            let installed: HashSet<&str> = self
                .installed
                .iter()
                .map(|found| found.name.as_str())
                .collect();
            self.essentials =
                store::essentials(&self.catalog, &|package| installed.contains(package));
            if !self.essentials.is_empty() {
                items.push(DiscoverItem::Essentials);
            }
            if !self.shelves.is_empty() {
                items.push(DiscoverItem::Shelves);
            }
        }
        self.discover = items;
    }

    fn restock_updates(&mut self) {
        let catalog = &self.catalog;
        let plan = match &self.updates {
            Updates::Ready(plan) => Some(plan),
            _ => None,
        };
        self.groups = plan.map_or_else(UpdateGroups::default, |plan| {
            UpdateGroups::of(catalog, plan)
        });
        self.upgradable = plan.map_or_else(HashSet::new, |plan| {
            plan.changes
                .iter()
                .filter(|change| !change.old.is_empty() && !change.new.is_empty())
                .map(|change| change.name.clone())
                .collect()
        });
        self.ours = plan
            .into_iter()
            .flat_map(|plan| &plan.changes)
            .filter(|change| parts::ours(&change.repo))
            .map(|change| change.name.clone())
            .chain(
                self.installed
                    .iter()
                    .filter(|found| parts::ours(&found.repo))
                    .map(|found| found.name.clone()),
            )
            .collect();
        let mut items = vec![UpdateItem::Summary];
        if self.has_device() {
            items.push(UpdateItem::Device);
        }
        items.extend((0..self.groups.denial.len()).map(UpdateItem::Denial));
        items.extend((0..self.groups.apps.len()).map(UpdateItem::App));
        if !self.groups.system.is_empty() {
            items.push(UpdateItem::System);
        }
        keep_count(&self.lists.updates, items.len());
        keep_count(&self.lists.system, self.groups.system.len());
        self.update_items = items;
        // Discover's line: the first of Denial's updates and the first app,
        // then how many more.
        self.headline.clear();
        self.headline_apps.clear();
        if let Some(plan) = plan.filter(|plan| !plan.changes.is_empty()) {
            let mut names: Vec<String> = Vec::new();
            if let Some(&ix) = self.groups.denial.first() {
                let change = &plan.changes[ix];
                names.push(format!(
                    "{} {}",
                    store::ours_name(catalog, &change.name),
                    store::short_version(&change.new)
                ));
            }
            if let Some(&ix) = self.groups.apps.first() {
                names.push(store::name_of(catalog, &plan.changes[ix].name));
            }
            if names.is_empty() {
                names.push(plan.changes[0].name.clone());
            }
            let more = plan.changes.len() - names.len();
            let named = names.join(", ");
            let line = if more == 0 {
                named
            } else {
                fill(
                    "{names} and {count} more",
                    &[("names", &named), ("count", &more.to_string())],
                )
            };
            self.headline = format!("{line} · {}", size(plan.download));
            self.headline_apps = self
                .groups
                .apps
                .iter()
                .map(|&ix| &plan.changes[ix].name)
                .filter(|package| catalog.app(package).is_some_and(|app| app.icon.is_some()))
                .take(2)
                .cloned()
                .collect();
        }
    }

    fn restock_installed(&mut self) {
        let (apps, others) = store::installed(&self.catalog, &self.installed);
        self.installed_apps = apps;
        self.installed_others = others;
        keep_count(&self.lists.installed, self.installed_count());
    }

    /// The Installed tab's items: the apps, then the other packages, or
    /// one notice.
    fn installed_count(&self) -> usize {
        (self.installed_apps.len() + self.installed_others.len()).max(1)
    }

    /// The shelf a See all over the tabs shows.
    fn shown_shelf(&self) -> Option<usize> {
        self.pages.iter().find_map(|page| match page {
            Page::Shelf(shelf) => Some(*shelf),
            _ => None,
        })
    }

    /// The rows of a shelf's See all: each app's name, summary, and what
    /// is worth knowing before opening it.
    fn restock_shelf(&mut self, shelf: usize) {
        let Some(kind) = self.shelves.get(shelf) else {
            self.shelf_rows.clear();
            return;
        };
        let installed: HashSet<&str> = self
            .installed
            .iter()
            .map(|found| found.name.as_str())
            .collect();
        let pick = self
            .pick
            .as_ref()
            .map(|pick| pick.details.found.name.as_str());
        self.shelf_rows = kind
            .apps
            .iter()
            .filter_map(|package| {
                let app = self.catalog.app(package)?;
                let mut badges = Vec::new();
                if self.upgradable.contains(package) {
                    badges.push(Badge {
                        text: tr("Update"),
                        accent: true,
                    });
                } else if installed.contains(package.as_str()) {
                    badges.push(Badge {
                        text: tr("Installed"),
                        accent: false,
                    });
                }
                if pick == Some(package.as_str()) {
                    badges.push(Badge {
                        text: tr("Pick of the week"),
                        accent: false,
                    });
                }
                if let Some(kind) = store::kind_of(app) {
                    badges.push(Badge {
                        text: tr(kind),
                        accent: false,
                    });
                }
                Some(AppRow {
                    package: package.clone(),
                    name: app.name.clone(),
                    summary: app.summary.clone(),
                    badges,
                })
            })
            .collect();
        keep_count(&self.lists.shelf, self.shelf_rows.len());
    }

    fn restock_page(&mut self) {
        let Some(found) = &self.opened else {
            self.page_items.clear();
            return;
        };
        let mut items = vec![PageItem::Head];
        if matches!(self.reading, PageDetails::Read(_)) {
            items.push(PageItem::Facts);
        }
        let described = self
            .catalog
            .app(&found.name)
            .is_some_and(|app| !app.description.is_empty())
            || !found.description.is_empty();
        if described {
            items.push(PageItem::About);
        }
        items.push(PageItem::Rows);
        keep_count(&self.lists.page, items.len());
        self.page_items = items;
    }
}

/// The catalog's apps first, in its order, then the repositories' other
/// hits.
fn merge(apps: &[String], looked: Vec<Found>, found: Vec<Found>) -> Vec<Found> {
    let mut hits: Vec<Found> = apps
        .iter()
        .filter_map(|app| looked.iter().find(|found| &found.name == app).cloned())
        .collect();
    let mut seen: HashSet<String> = hits.iter().map(|hit| hit.name.clone()).collect();
    hits.extend(
        found
            .into_iter()
            .filter(|hit| seen.insert(hit.name.clone())),
    );
    hits
}

impl Render for Packages {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look.clone();
        let now = Instant::now();
        let screens_anim_before = self.moving.is_some() || self.launch.running(now);
        self.tab_indicator.advance(now);
        if self
            .moving
            .as_ref()
            .is_some_and(|moving| !moving.clock.running(now))
        {
            self.moving = None;
        }
        let screens_anim_after = self.moving.is_some() || self.launch.running(now);
        if screens_anim_before || screens_anim_after {
            self.screens.update(cx, |_, cx| cx.notify());
        }
        let spinning =
            self.refreshing && self.shown() == Shown::Tab(Tab::Updates) && !look.reduced_motion();
        let width = f32::from(window.viewport_size().width);
        self.decode_wanted(cx);
        let tab_bar = self.tab_bar(width, now, cx);
        denial_look_gpui::motion::drive(
            window,
            screens_anim_after || self.tab_indicator.running() || spinning,
        );
        div()
            .size_full()
            .relative()
            .key_context("Packages")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::back))
            .bg(backing(&look))
            .font(self.font.clone())
            .text_color(solid(look.palette.foreground))
            .child(
                AnyView::from(self.screens.clone()).cached(StyleRefinement::default().size_full()),
            )
            .child(self.top_group(now, cx))
            .children(tab_bar)
            .children(self.sheet.clone())
            .children(self.flash.clone())
    }
}

/// The screens under the top group and the tab bar, as a view of their
/// own. Drawn `.cached`, GPUI keeps their last frame while only what floats
/// over them changes, such as the sheet sliding or its list scrolling
/// (denial-apps AGENTS.md, rule 4): drawing Discover again under every
/// frame of the sheet cost the Edge 70 7 ms a frame. They draw again when
/// Packages changes, and on each frame of a move.
struct Screens {
    packages: WeakEntity<Packages>,
}

impl Render for Screens {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.packages
            .update(cx, |packages, cx| packages.screens(window, cx))
            .unwrap_or_else(|_| div())
    }
}

impl Packages {
    /// What shows under the top group: the shown screen, or the two of a
    /// move where they are.
    fn screens(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let now = Instant::now();
        let width = f32::from(window.viewport_size().width);
        let shown = self.shown();
        let screen = |view: &mut Self,
                      shown: &Shown,
                      x: f32,
                      opacity: f32,
                      id: &'static str,
                      cx: &mut Context<Self>| {
            div()
                .id(id)
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(x * width))
                .w(px(width))
                .opacity(opacity)
                .child(view.screen(shown, now, cx))
        };
        let mut screens = Vec::new();
        match self
            .moving
            .as_ref()
            .map(|moving| (moving.places(now), moving.leaving.clone()))
        {
            Some(((left, arrive, over), leaving)) => {
                let gone = screen(self, &leaving, left.0, left.1, "leaving", cx);
                let come = screen(self, &shown, arrive.0, arrive.1, "shown", cx);
                if over {
                    screens.extend([gone, come]);
                } else {
                    screens.extend([come, gone]);
                }
            }
            None => screens.push(screen(self, &shown, 0.0, 1.0, "shown", cx)),
        }
        self.decode_wanted(cx);
        div().size_full().children(screens)
    }
}

impl Packages {
    /// A screen's content, its end clear of the tab bar on the tabs.
    fn screen(&mut self, shown: &Shown, now: Instant, cx: &mut Context<Self>) -> gpui::AnyElement {
        match shown {
            Shown::Tab(tab) => {
                let bottom = content_bottom(0.0, TAB_BAR, 0.0);
                match tab {
                    Tab::Discover if !self.query.is_empty() => self.search_list(bottom, cx),
                    Tab::Discover => self.discover_list(bottom, now, cx),
                    Tab::Updates => self.updates_list(bottom, cx),
                    Tab::Installed => self.installed_list(bottom, cx),
                }
            }
            Shown::Page(page) => {
                let bottom = content_bottom(0.0, 0.0, 0.0);
                match page {
                    Page::Shelf(shelf) => self.shelf_list(*shelf, bottom, cx),
                    Page::System => self.system_list(bottom, cx),
                    Page::Package(_) => self.page_list(bottom, cx),
                    Page::Device => self.device_list(bottom, cx),
                }
            }
        }
    }

    /// A state with the screen to itself, as a list's one item.
    fn notice_item(&self, glyph: Icon, title: &'static str, body: String) -> Item {
        Item::apart(notice(&self.look, glyph, tr(title), body))
    }

    /// A screen's list, its items built by `item` as they come near the
    /// screen.
    /// Over a screen's first island: the status bar, the top group and the
    /// gutters around it. Screens reach the window's top, so what scrolls
    /// passes under the top group and the status bar.
    pub(super) fn screen_top(&self) -> f32 {
        self.status_top + INSET + denial_look::mobile::content_top()
    }

    fn screen_list(
        &self,
        state: &ListState,
        bottom: f32,
        cx: &mut Context<Self>,
        item: impl Fn(&mut Self, usize, &mut Window, &mut Context<Self>) -> Item + 'static,
    ) -> gpui::AnyElement {
        island_list(
            state,
            &self.look,
            self.screen_top(),
            bottom,
            cx,
            move |view, ix, window, cx| {
                let item = item(view, ix, window, cx);
                view.decode_wanted(cx);
                item
            },
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parts::size_change;

    fn found(name: &str) -> Found {
        Found {
            name: name.into(),
            ..Found::default()
        }
    }

    #[test]
    fn apps_come_first() {
        let hits = merge(
            &["firefox".into(), "missing".into()],
            vec![found("firefox")],
            vec![found("firefox-i18n-de"), found("firefox")],
        );
        let names: Vec<&str> = hits.iter().map(|hit| hit.name.as_str()).collect();
        assert_eq!(names, ["firefox", "firefox-i18n-de"]);
    }

    #[test]
    fn sizes_read_as_people_say_them() {
        assert_eq!(size(0), "0 kB");
        assert_eq!(size(512), "1 kB");
        assert_eq!(size(260_000), "0.3 MB");
        assert_eq!(size(12_400_000), "12 MB");
        assert_eq!(size(1_500_000_000), "1.5 GB");
        assert_eq!(size_change(-2_000_000), "-2.0 MB");
    }
}
