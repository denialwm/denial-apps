//! The Packages window, to Denial's mobile materials (Islands,
//! denial/docs/MOBILE_APP_MATERIALS.md). Home shows the updates and the
//! installed apps, its search field finds what the repositories hold, a
//! package's screen installs, updates or removes it, and the sheet at the
//! bottom shows what a change would do before it signs in and runs it.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use denial_look::mobile::{
    AVATAR, GESTURE_INSET, GROUP_HEIGHT, TOUCH, content_bottom, content_top,
};
use denial_look::words::{fill, tr};
use denial_look::{INSET, Look, PRESSED_FILL, SettingsWatch, lerp_rgb, motion, on, palette};
use denial_look_gpui::input::TextInput;
use denial_look_gpui::{
    Icon, backing, chip, color, control_fill, control_radius, glass_group, icon, island,
    island_run, solid,
};
use denial_packages::{CHANGED, Change, Details, Found, Kind, Packages1Proxy, Plan};
use futures_lite::StreamExt;
use gpui::{
    AnyElement, App, AsyncApp, Context, Div, Entity, FocusHandle, Focusable, Font, FontWeight,
    ObjectFit, SharedString, Stateful, Task, WeakEntity, Window, actions, div, img, prelude::*, px,
    relative,
};

use crate::catalog::{App as CatalogApp, Catalog};
use crate::service::{self, Event};

actions!(packages, [Back]);

/// Rows a list shows before "Show more".
const PAGE: usize = 60;
/// Catalog apps a search looks up in the repositories.
const CATALOG_HITS: usize = 40;
/// Typing settles this long before a search.
const SETTLE: Duration = Duration::from_millis(180);
/// Updates listed on Home before "Show all".
const UPDATES_SHOWN: usize = 5;
const ICON: f32 = 22.0;
const NOT_RUNNING: &str = "The package service is not installed";

enum Link {
    Connecting,
    Ready(Packages1Proxy<'static>),
    Unavailable(String),
}

#[derive(Clone, PartialEq)]
enum Screen {
    Home,
    Package(String),
}

enum Updates {
    Checking,
    Ready(Plan),
    Failed(String),
}

/// The change at the bottom of the window, from its plan to its end.
struct Sheet {
    kind: Kind,
    names: Vec<String>,
    title: String,
    state: SheetState,
    /// What pacman printed meanwhile.
    lines: Vec<String>,
}

enum SheetState {
    Planning,
    /// The plan, with a note when it was made again.
    Ready(Plan, Option<&'static str>),
    /// Polkit asks for the password.
    SigningIn(Plan),
    Running {
        stage: String,
        package: String,
        percent: u32,
        current: u32,
        total: u32,
    },
    Done {
        ok: bool,
        text: String,
        changed: usize,
    },
    /// No plan: what the service said.
    Failed(String),
}

impl SheetState {
    fn ours(&self) -> bool {
        matches!(self, SheetState::SigningIn(_) | SheetState::Running { .. })
    }
}

pub struct Packages {
    look: Look,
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
    shown: usize,
    screen: Screen,
    /// The package screen's row, at once, and its details once read.
    opened: Option<Found>,
    details: Option<Details>,
    all_updates: bool,
    other_packages: bool,
    sheet: Option<Sheet>,
    /// The catalog's icons as GPUI draws them, once looked at; None when
    /// one cannot be read.
    icons: HashMap<PathBuf, Option<PathBuf>>,
    /// Icons this frame wanted that are not looked at yet.
    wanted: RefCell<Vec<PathBuf>>,
    decoding: bool,
    _service: Task<()>,
    _settings: Task<()>,
    _catalog: Task<()>,
    _search: Task<()>,
    _details: Task<()>,
    _sheet: Task<()>,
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
        let search = cx.new(|cx| TextInput::new(tr("Search packages"), &look, 1, cx));
        let subscriptions = vec![cx.observe(&search, |this, _, cx| this.find(cx))];
        Self {
            look,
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
            shown: PAGE,
            screen: Screen::Home,
            opened: None,
            details: None,
            all_updates: false,
            other_packages: false,
            sheet: None,
            icons: HashMap::new(),
            wanted: RefCell::new(Vec::new()),
            decoding: false,
            _service: cx.spawn(async move |this, cx| Self::follow(this, cx).await),
            _settings: cx.spawn(async move |this, cx| Self::follow_settings(this, cx).await),
            _catalog: cx.spawn(async move |this, cx| {
                let catalog = cx.background_spawn(async { Catalog::load() }).await;
                let _ = this.update(cx, |view, cx| {
                    view.catalog = Arc::new(catalog);
                    view.find(cx);
                    cx.notify();
                });
            }),
            _search: Task::ready(()),
            _details: Task::ready(()),
            _sheet: Task::ready(()),
            _subscriptions: subscriptions,
        }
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
                view.look = look;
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
        let proxy = match service::connect().await {
            Ok(proxy) => proxy,
            Err(error) => {
                let _ = this.update(cx, |view, cx| {
                    view.link = Link::Unavailable(service::said(&error));
                    cx.notify();
                });
                return;
            }
        };
        let events = match service::events(&proxy).await {
            Ok(events) => events,
            Err(error) => {
                let _ = this.update(cx, |view, cx| {
                    view.link = Link::Unavailable(service::said(&error));
                    cx.notify();
                });
                return;
            }
        };
        let busy = proxy.busy().await.unwrap_or(false);
        let linked = this.update(cx, |view, cx| {
            view.link = Link::Ready(proxy.clone());
            view.busy = busy;
            view.reload(true, cx);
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
            Ok(installed) => self.installed = installed,
            Err(error) if service::missing(&error) => {
                self.link = Link::Unavailable(tr(NOT_RUNNING).into())
            }
            Err(error) => eprintln!("packages: installed: {}", service::said(&error)),
        }
        match plan {
            Ok(plan) => self.updates = Updates::Ready(plan),
            Err(error) if last => self.updates = Updates::Failed(service::said(&error)),
            Err(_) => {}
        }
        cx.notify();
    }

    fn take(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Busy(busy) => self.busy = busy,
            Event::Message(text) => {
                if let Some(sheet) = self.sheet.as_mut().filter(|sheet| sheet.state.ours()) {
                    sheet.lines.push(text);
                }
            }
            Event::Progress {
                stage,
                package,
                percent,
                current,
                total,
            } => {
                if let Some(sheet) = self.sheet.as_mut().filter(|sheet| sheet.state.ours()) {
                    sheet.state = SheetState::Running {
                        stage,
                        package,
                        percent,
                        current,
                        total,
                    };
                }
            }
            Event::Finished { ok, text, changed } => {
                let ours = self.sheet.as_ref().is_some_and(|sheet| sheet.state.ours());
                if ours && !ok && text == CHANGED {
                    self.plan_again(cx);
                } else if ours && let Some(sheet) = self.sheet.as_mut() {
                    sheet.state = SheetState::Done {
                        ok,
                        text,
                        changed: changed.len(),
                    };
                }
                self.reload(false, cx);
                self.reread_details(cx);
                self.find(cx);
            }
        }
        cx.notify();
    }

    /// Searches the repositories and the catalog for the field's text once
    /// typing settles.
    fn find(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).text().trim().to_owned();
        if query != self.query {
            self.shown = PAGE;
        }
        self.query = query.clone();
        if query.is_empty() {
            self.hits = None;
            self._search = Task::ready(());
            return cx.notify();
        }
        let Some(proxy) = self.proxy() else {
            return;
        };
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
                view.hits = Some(merge(
                    &apps,
                    looked.unwrap_or_default(),
                    found.unwrap_or_default(),
                ));
                cx.notify();
            });
        });
        cx.notify();
    }

    fn open(&mut self, found: Found, cx: &mut Context<Self>) {
        self.screen = Screen::Package(found.name.clone());
        self.opened = Some(found);
        self.details = None;
        self.reread_details(cx);
        cx.notify();
    }

    fn reread_details(&mut self, cx: &mut Context<Self>) {
        let (Screen::Package(name), Some(proxy)) = (self.screen.clone(), self.proxy()) else {
            return;
        };
        self._details = cx.spawn(async move |this, cx| {
            let details = proxy.details(&name).await;
            let _ = this.update(cx, |view, cx| {
                if view.screen != Screen::Package(name) {
                    return;
                }
                match details {
                    Ok(details) => {
                        view.opened = Some(details.found.clone());
                        view.details = Some(details);
                    }
                    Err(error) => eprintln!("packages: details: {}", service::said(&error)),
                }
                cx.notify();
            });
        });
    }

    /// Denial's Back gesture and Escape: the sheet closes, then the package
    /// screen, then the search, then the window.
    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(sheet) = &self.sheet {
            if !sheet.state.ours() {
                self.sheet = None;
            }
        } else if self.screen != Screen::Home {
            self.screen = Screen::Home;
            self.details = None;
        } else if !self.query.is_empty() {
            self.search.update(cx, |input, cx| input.clear(cx));
        } else {
            window.remove_window();
        }
        cx.notify();
    }

    /// Opens the sheet with what `kind` of `names` would do.
    fn ask(&mut self, kind: Kind, names: Vec<String>, title: String, cx: &mut Context<Self>) {
        self.sheet = Some(Sheet {
            kind,
            names,
            title,
            state: SheetState::Planning,
            lines: Vec::new(),
        });
        self.plan(None, cx);
    }

    fn plan_again(&mut self, cx: &mut Context<Self>) {
        if let Some(sheet) = self.sheet.as_mut() {
            sheet.state = SheetState::Planning;
            sheet.lines.clear();
        }
        self.plan(
            Some("The repositories changed. This is what the change does now."),
            cx,
        );
    }

    fn plan(&mut self, note: Option<&'static str>, cx: &mut Context<Self>) {
        let (Some(sheet), Some(proxy)) = (self.sheet.as_ref(), self.proxy()) else {
            return;
        };
        let kind = sheet.kind;
        let names = sheet.names.clone();
        self._sheet = cx.spawn(async move |this, cx| {
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            // A plan made again follows the repositories as they are now.
            if note.is_some() {
                let _ = proxy.refresh().await;
            }
            let plan = proxy.plan(kind.as_str(), &names).await;
            let _ = this.update(cx, |view, cx| {
                if let Some(sheet) = view.sheet.as_mut() {
                    sheet.state = match plan {
                        Ok(plan) => SheetState::Ready(plan, note),
                        Err(error) => SheetState::Failed(service::said(&error)),
                    };
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Runs the planned change: Polkit asks for the password first.
    fn apply(&mut self, cx: &mut Context<Self>) {
        let Some(proxy) = self.proxy() else {
            return;
        };
        let Some(sheet) = self.sheet.as_mut() else {
            return;
        };
        let SheetState::Ready(plan, _) = &sheet.state else {
            return;
        };
        let plan = plan.clone();
        let kind = sheet.kind;
        let names = sheet.names.clone();
        sheet.state = SheetState::SigningIn(plan.clone());
        self._sheet = cx.spawn(async move |this, cx| {
            let applied = service::apply(&proxy, kind.as_str(), &names, &plan).await;
            let _ = this.update(cx, |view, cx| {
                let Some(sheet) = view.sheet.as_mut() else {
                    return;
                };
                match applied {
                    Ok(()) => {
                        if matches!(sheet.state, SheetState::SigningIn(_)) {
                            sheet.state = SheetState::Running {
                                stage: "refresh".into(),
                                package: String::new(),
                                percent: 0,
                                current: 0,
                                total: 0,
                            };
                        }
                    }
                    Err(error) if service::refused(&error) => {
                        sheet.state =
                            SheetState::Ready(plan, Some("Not signed in. Nothing changed."));
                    }
                    Err(error) => {
                        sheet.state = SheetState::Done {
                            ok: false,
                            text: service::said(&error),
                            changed: 0,
                        };
                    }
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Decodes the icons the last frame wanted, a batch at a time, off the
    /// main thread.
    fn decode_wanted(&mut self, cx: &mut Context<Self>) {
        if self.decoding {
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

    /// What `package` is in the catalog, when it is an app.
    fn app(&self, package: &str) -> Option<&CatalogApp> {
        self.catalog.app(package)
    }

    /// The name people know `found` by.
    fn name_of(&self, found: &Found) -> String {
        self.app(&found.name)
            .map(|app| app.name.clone())
            .unwrap_or_else(|| found.name.clone())
    }

    fn upgrade_of(&self, package: &str) -> Option<&Change> {
        match &self.updates {
            Updates::Ready(plan) => plan.changes.iter().find(|change| {
                change.name == package && !change.old.is_empty() && !change.new.is_empty()
            }),
            _ => None,
        }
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

/// Bytes as people read them.
fn size(bytes: u64) -> String {
    const MB: f64 = 1_000_000.0;
    let bytes = bytes as f64;
    if bytes >= 1_000.0 * MB {
        format!("{:.1} GB", bytes / (1_000.0 * MB))
    } else if bytes >= 10.0 * MB {
        format!("{:.0} MB", bytes / MB)
    } else if bytes >= 0.1 * MB {
        format!("{:.1} MB", bytes / MB)
    } else {
        format!(
            "{:.0} kB",
            (bytes / 1_000.0).max(if bytes > 0.0 { 1.0 } else { 0.0 })
        )
    }
}

fn size_change(bytes: i64) -> String {
    if bytes < 0 {
        format!("-{}", size(bytes.unsigned_abs()))
    } else {
        format!("+{}", size(bytes as u64))
    }
}

/// What the stage of a running change is called.
fn stage_line(stage: &str, package: &str) -> String {
    match stage {
        "refresh" => tr("Checking the repositories").to_owned(),
        "download" if package.is_empty() => tr("Downloading").to_owned(),
        "download" => fill("Downloading {package}", &[("package", package)]),
        "install" => fill("Installing {package}", &[("package", package)]),
        "remove" => fill("Removing {package}", &[("package", package)]),
        "hooks" => tr("Finishing").to_owned(),
        "done" => tr("Done").to_owned(),
        _ => tr("Working").to_owned(),
    }
}

// Drawing.

#[derive(Clone, Copy)]
enum Fill {
    Clear,
    Control,
    Accent,
    Destructive,
}

#[derive(Clone, Copy)]
enum Face {
    Icon(Icon),
    Label(&'static str),
    Both(Icon, &'static str),
}

impl Packages {
    fn fill_rgb(&self, fill: Fill) -> Option<u32> {
        match fill {
            Fill::Clear | Fill::Control => None,
            Fill::Accent => Some(self.look.accent),
            Fill::Destructive => Some(palette::DESTRUCTIVE),
        }
    }

    fn button(
        &self,
        id: impl Into<gpui::ElementId>,
        face: Face,
        fill: Fill,
        live: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let foreground = self.look.palette.foreground;
        let ink = match self.fill_rgb(fill) {
            Some(rgb) if rgb == self.look.accent => self.look.on_accent,
            Some(rgb) => on(rgb),
            None => foreground,
        };
        let (glyph, label) = match face {
            Face::Icon(glyph) => (Some(glyph), None),
            Face::Label(label) => (None, Some(label)),
            Face::Both(glyph, label) => (Some(glyph), Some(label)),
        };
        let mut button = div()
            .id(id)
            .flex_none()
            .h(px(TOUCH))
            .min_w(px(TOUCH))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .rounded(control_radius(&self.look))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(solid(ink))
            .children(glyph.map(|glyph| icon(glyph, px(ICON), solid(ink))))
            .children(label);
        if label.is_some() {
            button = button.px(px(18.));
        }
        match (self.fill_rgb(fill), fill) {
            (Some(rgb), _) => button = button.bg(solid(rgb)),
            (None, Fill::Control) => button = button.bg(control_fill(&self.look)),
            _ => {}
        }
        if !live {
            return button.opacity(0.45);
        }
        let pressed = match self.fill_rgb(fill) {
            Some(rgb) => solid(lerp_rgb(rgb, foreground, PRESSED_FILL)),
            None => color(foreground, PRESSED_FILL),
        };
        button
            .cursor_pointer()
            .active(move |s| s.bg(pressed))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                action(this, window, cx)
            }))
    }

    /// The app's icon from the catalog, else its initial on its own color.
    fn tile(&self, package: &str, side: f32) -> Div {
        let radius = px(side * 0.24);
        let frame = div().flex_none().size(px(side));
        let icon = self.app(package).and_then(|app| app.icon.clone());
        let drawn = icon.and_then(|icon| match self.icons.get(&icon) {
            Some(drawn) => drawn.clone(),
            None => {
                self.wanted.borrow_mut().push(icon);
                None
            }
        });
        if let Some(path) = drawn {
            return frame.child(
                img(path)
                    .size_full()
                    .rounded(radius)
                    .object_fit(ObjectFit::Contain),
            );
        }
        let rgb = palette::avatar(package);
        let initial: String = self
            .app(package)
            .map(|app| app.name.as_str())
            .unwrap_or(package)
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_uppercase().collect())
            .unwrap_or_default();
        frame
            .rounded(radius)
            .flex()
            .items_center()
            .justify_center()
            .bg(solid(rgb))
            .text_size(px(side * 0.42))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(solid(on(rgb)))
            .child(initial)
    }

    fn secondary(&self) -> gpui::Hsla {
        solid(self.look.palette.secondary)
    }

    /// One package in a list: its tile, name, summary and what it is to
    /// this system.
    fn row(&self, ix: usize, found: &Found, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app(&found.name);
        let name = self.name_of(found);
        let summary = app
            .map(|app| app.summary.clone())
            .filter(|summary| !summary.is_empty())
            .unwrap_or_else(|| found.description.clone());
        let trailing = if self.upgrade_of(&found.name).is_some() {
            Some(tr("Update").to_owned())
        } else if !found.installed.is_empty() {
            Some(tr("Installed").to_owned())
        } else {
            None
        };
        let opened = found.clone();
        let foreground = self.look.palette.foreground;
        island_run(&self.look)
            .id(("row", ix))
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(12.))
            .py(px(10.))
            .cursor_pointer()
            .active(move |s| s.bg(color(foreground, PRESSED_FILL)))
            .on_click(cx.listener(move |this, _, _, cx| this.open(opened.clone(), cx)))
            .child(self.tile(&found.name, AVATAR))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(14.))
                            .text_color(self.secondary())
                            .child(summary),
                    ),
            )
            .children(trailing.map(|label| {
                div()
                    .flex_none()
                    .text_size(px(13.))
                    .text_color(self.secondary())
                    .child(label)
            }))
            .into_any_element()
    }

    fn section(&self, label: impl Into<SharedString>) -> Div {
        div()
            .pt(px(10.))
            .pl(px(INSET))
            .flex()
            .child(chip(&self.look).child(label.into()))
    }

    /// A state that has the screen to itself: its icon, title and line.
    fn state_island(
        &self,
        glyph: Icon,
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
    ) -> Div {
        island(&self.look)
            .flex()
            .flex_col()
            .items_start()
            .gap(px(9.))
            .px(px(21.))
            .pt(px(24.))
            .pb(px(20.))
            .child(
                div()
                    .size(px(46.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(control_radius(&self.look))
                    .bg(control_fill(&self.look))
                    .child(icon(glyph, px(ICON), solid(self.look.palette.foreground))),
            )
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.into()),
            )
            .child(div().text_color(self.secondary()).child(body.into()))
    }

    /// Home's updates island: how many, how large, and Update all.
    fn updates_island(&self, cx: &mut Context<Self>) -> Div {
        let (title, line, plan) = match &self.updates {
            Updates::Checking => (
                tr("Updates").to_owned(),
                tr("Checking for updates").to_owned(),
                None,
            ),
            Updates::Failed(text) => (tr("Updates").to_owned(), text.clone(), None),
            Updates::Ready(plan) if plan.changes.is_empty() => (
                tr("Up to date").to_owned(),
                if self.refreshing {
                    tr("Checking for updates").to_owned()
                } else {
                    tr("Every package is at its newest version").to_owned()
                },
                None,
            ),
            Updates::Ready(plan) => (
                fill(
                    "{count} updates",
                    &[("count", &plan.changes.len().to_string())],
                ),
                fill("{size} to download", &[("size", &size(plan.download))]),
                Some(plan),
            ),
        };
        let live = !self.busy && plan.is_some();
        let mut body = island(&self.look)
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(px(16.))
            .pt(px(14.))
            .pb(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(div().text_color(self.secondary()).child(line)),
                    )
                    .child(match plan {
                        Some(_) => self.button(
                            "update-all",
                            Face::Label(tr("Update all")),
                            Fill::Accent,
                            live,
                            cx,
                            |this, _, cx| {
                                let count = match &this.updates {
                                    Updates::Ready(plan) => plan.changes.len(),
                                    _ => 0,
                                };
                                let title = fill(
                                    "Update {count} packages",
                                    &[("count", &count.to_string())],
                                );
                                this.ask(Kind::Upgrade, Vec::new(), title, cx)
                            },
                        ),
                        None => self.button(
                            "check",
                            Face::Icon(Icon::Retry),
                            Fill::Control,
                            !self.refreshing && self.proxy().is_some(),
                            cx,
                            |this, _, cx| this.reload(true, cx),
                        ),
                    }),
            );
        if let Some(plan) = plan {
            let shown = if self.all_updates {
                plan.changes.len()
            } else {
                UPDATES_SHOWN
            };
            body = body.child(
                div().pt(px(6.)).flex().flex_col().gap(px(2.)).children(
                    plan.changes
                        .iter()
                        .take(shown)
                        .map(|change| self.change_line(change)),
                ),
            );
            if plan.changes.len() > UPDATES_SHOWN {
                let label = if self.all_updates {
                    tr("Show fewer")
                } else {
                    tr("Show all")
                };
                body = body.child(div().pt(px(4.)).flex().child(self.button(
                    "all-updates",
                    Face::Label(label),
                    Fill::Control,
                    true,
                    cx,
                    |this, _, cx| {
                        this.all_updates = !this.all_updates;
                        cx.notify()
                    },
                )));
            }
        }
        body
    }

    /// One change of a plan: the package and how it moves.
    fn change_line(&self, change: &Change) -> Div {
        let movement = match (change.old.is_empty(), change.new.is_empty()) {
            (true, _) => fill("new {version}", &[("version", &change.new)]),
            (_, true) => fill("removed {version}", &[("version", &change.old)]),
            _ => format!("{} → {}", change.old, change.new),
        };
        let removed = change.new.is_empty();
        div()
            .flex()
            .items_baseline()
            .gap(px(10.))
            .py(px(2.))
            .child(
                div()
                    .flex_none()
                    .max_w(relative(0.5))
                    .truncate()
                    .text_color(if removed {
                        solid(self.look.palette.error)
                    } else {
                        solid(self.look.palette.foreground)
                    })
                    .child(change.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .text_color(self.secondary())
                    .child(movement),
            )
    }

    fn rows(&self, items: &[Found], cx: &mut Context<Self>) -> Vec<AnyElement> {
        items
            .iter()
            .take(self.shown)
            .enumerate()
            .map(|(ix, found)| self.row(ix, found, cx))
            .collect()
    }

    fn more(&self, count: usize, cx: &mut Context<Self>) -> Option<Div> {
        (count > self.shown).then(|| {
            div().flex().justify_center().child(self.button(
                "more",
                Face::Label(tr("Show more")),
                Fill::Control,
                true,
                cx,
                |this, _, cx| {
                    this.shown += PAGE;
                    cx.notify()
                },
            ))
        })
    }

    fn home(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if let Link::Unavailable(text) = &self.link {
            return vec![
                self.state_island(Icon::Alert, tr("Packages cannot start"), text.clone())
                    .into_any_element(),
            ];
        }
        if !self.query.is_empty() {
            return match &self.hits {
                None => vec![
                    self.state_island(Icon::Search, tr("Searching"), self.query.clone())
                        .into_any_element(),
                ],
                Some(hits) if hits.is_empty() => vec![
                    self.state_island(
                        Icon::Search,
                        tr("Nothing found"),
                        fill("No package is called {query}", &[("query", &self.query)]),
                    )
                    .into_any_element(),
                ],
                Some(hits) => {
                    let mut items = self.rows(hits, cx);
                    items.extend(self.more(hits.len(), cx).map(IntoElement::into_any_element));
                    items
                }
            };
        }
        let mut items = vec![self.updates_island(cx).into_any_element()];
        let (apps, others): (Vec<Found>, Vec<Found>) = self
            .installed
            .iter()
            .cloned()
            .partition(|found| self.app(&found.name).is_some());
        let mut apps = apps;
        apps.sort_by_key(|found| self.name_of(found).to_lowercase());
        if !apps.is_empty() {
            items.push(self.section(tr("Installed apps")).into_any_element());
            items.extend(
                apps.iter()
                    .enumerate()
                    .map(|(ix, found)| self.row(ix, found, cx)),
            );
        }
        if !others.is_empty() {
            let label = if apps.is_empty() {
                tr("Installed packages")
            } else {
                tr("Other packages")
            };
            items.push(self.section(label).into_any_element());
            // Without the catalog every package shows; beside apps they
            // wait for a tap.
            if apps.is_empty() || self.other_packages {
                items.extend(
                    others
                        .iter()
                        .take(self.shown)
                        .enumerate()
                        .map(|(ix, found)| self.row(apps.len() + ix, found, cx)),
                );
                items.extend(
                    self.more(others.len(), cx)
                        .map(IntoElement::into_any_element),
                );
            } else {
                items.push(
                    div()
                        .flex()
                        .child(self.button(
                            "others",
                            Face::Label(tr("Show them")),
                            Fill::Control,
                            true,
                            cx,
                            |this, _, cx| {
                                this.other_packages = true;
                                cx.notify()
                            },
                        ))
                        .child(
                            div()
                                .pl(px(12.))
                                .self_center()
                                .text_color(self.secondary())
                                .child(others.len().to_string()),
                        )
                        .into_any_element(),
                );
            }
        }
        items
    }

    /// A package's screen: what it is, what can be done with it, and its
    /// facts.
    fn package(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(found) = self.opened.clone() else {
            return Vec::new();
        };
        let app = self.app(&found.name).cloned();
        let name = self.name_of(&found);
        let summary = app
            .as_ref()
            .map(|app| app.summary.clone())
            .filter(|summary| !summary.is_empty())
            .unwrap_or_else(|| found.description.clone());
        let installed = !found.installed.is_empty();
        let in_repos = !found.version.is_empty();
        let live = !self.busy && self.proxy().is_some();
        let mut actions = div().pt(px(8.)).flex().flex_wrap().gap(px(INSET));
        if self.upgrade_of(&found.name).is_some() {
            actions = actions.child(self.button(
                "update",
                Face::Both(Icon::Update, tr("Update")),
                Fill::Accent,
                live,
                cx,
                |this, _, cx| this.ask(Kind::Upgrade, Vec::new(), tr("Update").to_owned(), cx),
            ));
        } else if !installed && in_repos {
            let package = found.name.clone();
            let title = fill("Install {name}", &[("name", &name)]);
            actions = actions.child(self.button(
                "install",
                Face::Both(Icon::Plus, tr("Install")),
                Fill::Accent,
                live,
                cx,
                move |this, _, cx| {
                    this.ask(Kind::Install, vec![package.clone()], title.clone(), cx)
                },
            ));
        }
        if installed {
            let package = found.name.clone();
            let title = fill("Remove {name}", &[("name", &name)]);
            actions = actions.child(self.button(
                "remove",
                Face::Both(Icon::Delete, tr("Remove")),
                Fill::Control,
                live,
                cx,
                move |this, _, cx| this.ask(Kind::Remove, vec![package.clone()], title.clone(), cx),
            ));
        }
        let header = island(&self.look)
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(16.))
            .pt(px(16.))
            .pb(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(self.tile(&found.name, 64.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(22.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .line_height(relative(1.2))
                                    .child(name.clone()),
                            )
                            .child(div().text_color(self.secondary()).child(summary.clone())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(INSET))
                    .children(
                        (!found.repo.is_empty())
                            .then(|| chip(&self.look).child(found.repo.clone())),
                    )
                    .child(chip(&self.look).child(if installed {
                        tr("Installed")
                    } else {
                        tr("Not installed")
                    })),
            )
            .child(actions);
        let mut items = vec![header.into_any_element()];
        let paragraphs = app
            .as_ref()
            .map(|app| app.description.clone())
            .filter(|description| !description.is_empty());
        if let Some(paragraphs) = paragraphs {
            items.push(
                island(&self.look)
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .px(px(16.))
                    .py(px(14.))
                    .children(
                        paragraphs
                            .into_iter()
                            .map(|paragraph| div().child(paragraph)),
                    )
                    .into_any_element(),
            );
        }
        let mut facts: Vec<(&'static str, String)> = Vec::new();
        if in_repos {
            facts.push(("Version", found.version.clone()));
        }
        if installed && found.installed != found.version {
            facts.push(("Installed version", found.installed.clone()));
        }
        facts.push(("Package", found.name.clone()));
        if let Some(details) = &self.details {
            if details.download > 0 && !installed {
                facts.push(("Download", size(details.download)));
            }
            if details.installed_size > 0 {
                facts.push(("Installed size", size(details.installed_size)));
            }
            if !details.licenses.is_empty() {
                facts.push(("License", details.licenses.join(", ")));
            }
            let homepage = app
                .as_ref()
                .map(|app| app.homepage.clone())
                .filter(|url| !url.is_empty())
                .unwrap_or_else(|| details.url.clone());
            if !homepage.is_empty() {
                facts.push(("Website", homepage));
            }
            if !details.depends.is_empty() {
                facts.push(("Needs", details.depends.join(", ")));
            }
            if !details.packager.is_empty() {
                facts.push(("Packager", details.packager.clone()));
            }
        }
        items.push(
            island(&self.look)
                .flex()
                .flex_col()
                .gap(px(10.))
                .px(px(16.))
                .py(px(14.))
                .children(facts.into_iter().map(|(label, value)| {
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(self.secondary())
                                .child(tr(label)),
                        )
                        .child(div().child(value))
                }))
                .into_any_element(),
        );
        items
    }

    fn top_group(&self, cx: &mut Context<Self>) -> Div {
        let row = div()
            .size_full()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(4.));
        let contents = match &self.screen {
            Screen::Home => row
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(TOUCH))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(11.))
                        .rounded(control_radius(&self.look))
                        .bg(control_fill(&self.look))
                        .child(icon(Icon::Search, px(ICON), self.secondary()))
                        .child(div().flex_1().min_w_0().child(self.search.clone())),
                )
                .children((!self.query.is_empty()).then(|| {
                    self.button(
                        "clear",
                        Face::Icon(Icon::Close),
                        Fill::Clear,
                        true,
                        cx,
                        |this, _, cx| {
                            this.search.update(cx, |input, cx| input.clear(cx));
                        },
                    )
                })),
            Screen::Package(_) => {
                let title = self
                    .opened
                    .as_ref()
                    .map(|found| self.name_of(found))
                    .unwrap_or_default();
                row.child(self.button(
                    "back",
                    Face::Icon(Icon::Back),
                    Fill::Clear,
                    true,
                    cx,
                    |this, window, cx| this.back(&Back, window, cx),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
            }
        };
        div()
            .absolute()
            .top(px(INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .child(glass_group(&self.look).size_full().child(contents))
    }

    /// The sheet: the change's plan, sign-in, progress and end.
    fn sheet(&self, height: f32, cx: &mut Context<Self>) -> Option<Div> {
        let sheet = self.sheet.as_ref()?;
        let closable = !sheet.state.ours();
        let mut body = island(&self.look)
            .id("sheet")
            .on_click(|_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(18.))
            .pt(px(18.))
            .pb(px(14.))
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(sheet.title.clone()),
            );
        let list_height = (height * 0.45).max(120.);
        let mut buttons: Vec<Stateful<Div>> = Vec::new();
        match &sheet.state {
            SheetState::Planning => {
                body = body.child(
                    div()
                        .text_color(self.secondary())
                        .child(tr("Working out what changes")),
                );
            }
            SheetState::Failed(text) => {
                body = body.child(
                    div()
                        .text_color(solid(self.look.palette.error))
                        .child(text.clone()),
                );
            }
            SheetState::Ready(plan, _) | SheetState::SigningIn(plan) => {
                let note = match &sheet.state {
                    SheetState::Ready(_, note) => *note,
                    _ => None,
                };
                body = body.children(note.map(|note| {
                    div()
                        .text_color(solid(self.look.palette.error))
                        .child(tr(note))
                }));
                if plan.changes.is_empty() {
                    body = body.child(
                        div()
                            .text_color(self.secondary())
                            .child(tr("Nothing to change")),
                    );
                } else {
                    body = body
                        .child(div().text_color(self.secondary()).child(fill(
                            "{count} packages · {download} to download · {size} on disk",
                            &[
                                ("count", &plan.changes.len().to_string()),
                                ("download", &size(plan.download)),
                                ("size", &size_change(plan.size_change)),
                            ],
                        )))
                        .child(
                            div()
                                .id("changes")
                                .max_h(px(list_height))
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .children(
                                    plan.changes.iter().map(|change| self.change_line(change)),
                                ),
                        );
                }
                if matches!(sheet.state, SheetState::SigningIn(_)) {
                    body = body.child(
                        div()
                            .text_color(self.secondary())
                            .child(tr("Waiting for your password")),
                    );
                } else if !plan.changes.is_empty() {
                    let (label, fill_kind) = match sheet.kind {
                        Kind::Remove => (tr("Remove"), Fill::Destructive),
                        Kind::Install => (tr("Install"), Fill::Accent),
                        Kind::Upgrade => (tr("Update"), Fill::Accent),
                    };
                    buttons.push(self.button(
                        "apply",
                        Face::Label(label),
                        fill_kind,
                        !self.busy,
                        cx,
                        |this, _, cx| this.apply(cx),
                    ));
                }
            }
            SheetState::Running {
                stage,
                package,
                percent,
                current,
                total,
            } => {
                let count = (*total > 0).then(|| {
                    fill(
                        "{current} of {total}",
                        &[
                            ("current", &current.to_string()),
                            ("total", &total.to_string()),
                        ],
                    )
                });
                body = body
                    .child(div().truncate().child(stage_line(stage, package)))
                    .child(
                        div()
                            .h(px(6.))
                            .w_full()
                            .rounded_full()
                            .bg(control_fill(&self.look))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative((*percent).min(100) as f32 / 100.0))
                                    .rounded_full()
                                    .bg(solid(self.look.accent)),
                            ),
                    )
                    .children(count.map(|count| {
                        div()
                            .text_size(px(13.))
                            .text_color(self.secondary())
                            .child(count)
                    }))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(self.secondary())
                            .child(tr("The change finishes even if you close Packages")),
                    );
            }
            SheetState::Done { ok, text, changed } => {
                let line = if *ok {
                    fill(
                        "{count} packages changed",
                        &[("count", &changed.to_string())],
                    )
                } else {
                    text.clone()
                };
                body = body
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon(
                                if *ok { Icon::Delivered } else { Icon::Alert },
                                px(ICON),
                                solid(if *ok {
                                    self.look.palette.foreground
                                } else {
                                    self.look.palette.error
                                }),
                            ))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(if *ok {
                                tr("Done")
                            } else {
                                tr("The change failed")
                            })),
                    )
                    .child(div().text_color(self.secondary()).child(line));
            }
        }
        if !sheet.lines.is_empty() {
            body = body.child(
                div()
                    .id("lines")
                    .max_h(px(96.))
                    .overflow_y_scroll()
                    .text_size(px(12.))
                    .text_color(self.secondary())
                    .children(sheet.lines.iter().map(|line| div().child(line.clone()))),
            );
        }
        if closable {
            let label = if matches!(sheet.state, SheetState::Done { .. }) {
                tr("Close")
            } else {
                tr("Cancel")
            };
            buttons.insert(
                0,
                self.button(
                    "close",
                    Face::Label(label),
                    Fill::Control,
                    true,
                    cx,
                    |this, _, cx| {
                        this.sheet = None;
                        cx.notify()
                    },
                ),
            );
        }
        if !buttons.is_empty() {
            body = body.child(
                div()
                    .pt(px(6.))
                    .flex()
                    .justify_end()
                    .gap(px(INSET))
                    .children(buttons),
            );
        }
        let dim = color(0x000000, motion::DIM_ALPHA);
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .justify_end()
                .px(px(INSET))
                .pb(px(GESTURE_INSET + INSET))
                .bg(dim)
                .child(div().id("dim").absolute().inset_0().when(closable, |dim| {
                    dim.on_click(cx.listener(|this, _, _, cx| {
                        this.sheet = None;
                        cx.notify()
                    }))
                }))
                .child(body),
        )
    }
}

impl Render for Packages {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let items = match self.screen {
            Screen::Home => self.home(cx),
            Screen::Package(_) => self.package(cx),
        };
        let screen_id: SharedString = match &self.screen {
            Screen::Home => "home".into(),
            Screen::Package(name) => format!("package-{name}").into(),
        };
        let content = div()
            .id(screen_id)
            .size_full()
            .overflow_y_scroll()
            .px(px(INSET))
            .pt(px(content_top()))
            .pb(px(content_bottom(0.0, 0.0, 0.0)))
            .flex()
            .flex_col()
            .gap(px(INSET))
            .children(items);
        let height = f32::from(window.viewport_size().height);
        self.decode_wanted(cx);
        div()
            .size_full()
            .relative()
            .key_context("Packages")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::back))
            .bg(backing(&self.look))
            .font(self.font.clone())
            .text_color(solid(self.look.palette.foreground))
            .child(
                div()
                    .absolute()
                    .top(px(INSET))
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .child(content),
            )
            .child(self.top_group(cx))
            .children(self.sheet(height, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
