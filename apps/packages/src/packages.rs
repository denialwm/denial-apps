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
mod discover;
mod page;
mod parts;
mod sheet;
mod tabs;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use denial_look::mobile::{TAB_BAR, content_bottom};
use denial_look::words::{fill, tr};
use denial_look::{Look, SettingsWatch};
use denial_look_gpui::input::TextInput;
use denial_look_gpui::{
    Icon, Item, backing, grid_rows, island_list, keep_count, list_state, solid,
};
use denial_packages::{Details, Found, Kind, Packages1Proxy, Plan};
use futures_lite::StreamExt;
use gpui::{
    App, AsyncApp, Context, Entity, FocusHandle, Focusable, Font, ListState, ScrollHandle, Task,
    WeakEntity, Window, actions, div, prelude::*, px,
};

use crate::catalog::Catalog;
use crate::service::{self, Event};
use crate::store::{self, Shelf, UpdateGroups};
use parts::{notice, size};
use sheet::{Closed, Sheet};

actions!(packages, [Back]);

/// Catalog apps a search looks up in the repositories.
const CATALOG_HITS: usize = 40;
/// Typing settles this long before a search.
const SETTLE: Duration = Duration::from_millis(180);
/// Columns of a shelf's grid.
const COLUMNS: usize = 4;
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
}

/// What Discover lists, without a search.
#[derive(Clone, Copy)]
enum DiscoverItem {
    /// Packages cannot reach the service.
    Unavailable,
    Pick,
    Updates,
    Shelf(usize),
}

/// What the Updates tab lists.
#[derive(Clone, Copy)]
enum UpdateItem {
    Summary,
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

/// A package's details, as its page reads them.
enum PageDetails {
    Waiting,
    Read(Box<Details>),
    /// No repository has it, or the service failed.
    Missing,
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
    /// The catalog's icons as GPUI draws them, once looked at; None when
    /// one cannot be read.
    icons: HashMap<PathBuf, Option<PathBuf>>,
    /// Icons drawing wanted that are not looked at yet.
    wanted: RefCell<Vec<PathBuf>>,
    decoding: bool,

    // What the screens show, worked out when the data changes.
    shelves: Vec<Shelf>,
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
    lists: Lists,
    /// Discover's scroll, kept while another tab shows.
    discover_scroll: ScrollHandle,

    _service: Task<()>,
    _settings: Task<()>,
    _catalog: Task<()>,
    _search: Task<()>,
    _details: Task<()>,
    _pick: Task<()>,
    _subscriptions: Vec<gpui::Subscription>,
}

impl Focusable for Packages {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Packages {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let look = Look::load();
        let font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
        let search = cx.new(|cx| TextInput::new(tr("Search apps and packages"), &look, 1, cx));
        let subscriptions = vec![cx.observe(&search, |this, _, cx| this.find(cx))];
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
            search,
            query: String::new(),
            hits: None,
            tab: Tab::Discover,
            pages: Vec::new(),
            opened: None,
            reading: PageDetails::Waiting,
            about_open: false,
            sheet: None,
            icons: HashMap::new(),
            wanted: RefCell::new(Vec::new()),
            decoding: false,
            shelves: Vec::new(),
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
            discover_scroll: ScrollHandle::new(),
            lists: Lists {
                search: list_state(0),
                updates: list_state(0),
                installed: list_state(0),
                shelf: list_state(0),
                system: list_state(0),
                page: list_state(0),
            },
            _service: cx.spawn(async move |this, cx| Self::follow(this, cx).await),
            _settings: cx.spawn(async move |this, cx| Self::follow_settings(this, cx).await),
            _catalog: cx.spawn(async move |this, cx| {
                let catalog = cx.background_spawn(async { Catalog::load() }).await;
                let _ = this.update(cx, |view, cx| {
                    view.catalog = Arc::new(catalog);
                    view.shelves = store::shelves(&view.catalog);
                    view.restock_updates();
                    view.restock_installed();
                    view.restock_discover();
                    view.choose_pick(cx);
                    view.find(cx);
                    cx.notify();
                });
            }),
            _search: Task::ready(()),
            _details: Task::ready(()),
            _pick: Task::ready(()),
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
                view.font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
                view.search.update(cx, |input, cx| input.restyle(&look, cx));
                view.look = Rc::new(look);
                if let Some(sheet) = &view.sheet {
                    let look = view.look.clone();
                    sheet.update(cx, |sheet, cx| {
                        sheet.look = look;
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
            view.choose_pick(cx);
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
        self.refreshing = refresh;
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
                if let Err(error) = refreshed {
                    eprintln!("packages: refresh: {}", service::said(&error));
                }
                view.take_state(second, true, cx);
            });
        })
        .detach();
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
        cx.notify();
    }

    fn take(&mut self, event: Event, cx: &mut Context<Self>) {
        if let Some(sheet) = &self.sheet {
            sheet.update(cx, |sheet, cx| sheet.take(&event, cx));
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

    /// Opens a package's page; `found` shows at once what is known of it.
    fn open(&mut self, package: String, found: Option<Found>, cx: &mut Context<Self>) {
        self.opened = Some(found.unwrap_or_else(|| Found {
            name: package.clone(),
            ..Found::default()
        }));
        self.reading = PageDetails::Waiting;
        self.about_open = false;
        self.pages.retain(|page| !matches!(page, Page::Package(_)));
        self.pages.push(Page::Package(package));
        self.lists.page.reset(0);
        self.restock_page();
        self.reread_details(cx);
        cx.notify();
    }

    fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        match page {
            Page::Shelf(shelf) => {
                let count = self.shelves.get(shelf).map_or(0, |shelf| shelf.apps.len());
                self.lists.shelf.reset(grid_rows(count, COLUMNS));
            }
            Page::System => self.lists.system.reset(self.groups.system.len()),
            Page::Package(_) => {}
        }
        self.pages.push(page);
        cx.notify();
    }

    fn switch(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            cx.notify();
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
                    cx.notify();
                });
                return;
            }
        });
    }

    /// Denial's Back gesture and Escape: the sheet closes, then the page,
    /// then the search, then Discover shows, then the window closes.
    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(sheet) = &self.sheet {
            if sheet.read(cx).closable() {
                self.sheet = None;
            }
        } else if let Some(page) = self.pages.pop() {
            if matches!(page, Page::Package(_)) {
                self.opened = None;
            }
        } else if !self.query.is_empty() {
            self.search.update(cx, |input, cx| input.clear(cx));
        } else if self.tab != Tab::Discover {
            self.tab = Tab::Discover;
        } else {
            window.remove_window();
        }
        cx.notify();
    }

    /// Opens the sheet with what `kind` of `names` would do.
    fn ask(&mut self, kind: Kind, names: Vec<String>, title: String, cx: &mut Context<Self>) {
        let Some(proxy) = self.proxy() else {
            return;
        };
        let look = self.look.clone();
        let busy = self.busy;
        let sheet = cx.new(|cx| Sheet::new(look, proxy, kind, names, title, busy, cx));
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
        let count = match &self.updates {
            Updates::Ready(plan) => plan.changes.len(),
            _ => 0,
        };
        let title = fill("Update {count} packages", &[("count", &count.to_string())]);
        self.ask(Kind::Upgrade, Vec::new(), title, cx);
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
            items.extend((0..self.shelves.len()).map(DiscoverItem::Shelf));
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look.clone();
        let on_tabs = self.pages.is_empty();
        let bottom = if on_tabs {
            content_bottom(0.0, TAB_BAR, 0.0)
        } else {
            content_bottom(0.0, 0.0, 0.0)
        };
        let content = match self.pages.last() {
            None => match self.tab {
                Tab::Discover if !self.query.is_empty() => self.search_list(bottom, cx),
                Tab::Discover => self.discover_list(bottom, cx),
                Tab::Updates => self.updates_list(bottom, cx),
                Tab::Installed => self.installed_list(bottom, cx),
            },
            Some(Page::Shelf(shelf)) => self.shelf_list(*shelf, bottom, cx),
            Some(Page::System) => self.system_list(bottom, cx),
            Some(Page::Package(_)) => self.page_list(bottom, cx),
        };
        self.decode_wanted(cx);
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
                div()
                    .absolute()
                    .top(px(denial_look::INSET))
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .child(content),
            )
            .child(self.top_group(cx))
            .children(on_tabs.then(|| self.tab_bar(cx)))
            .children(self.sheet.clone())
    }
}

impl Packages {
    /// A state with the screen to itself, as a list's one item.
    fn notice_item(&self, glyph: Icon, title: &'static str, body: String) -> Item {
        Item::apart(notice(&self.look, glyph, tr(title), body))
    }

    /// A screen's list, its items built by `item` as they come near the
    /// screen.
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
