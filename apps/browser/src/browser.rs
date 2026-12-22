//! The browser's window, drawn to Denial's mobile materials (Islands,
//! denial/docs/MOBILE_APP_MATERIALS.md). The home has a search bar and the
//! suggestions; a page has its address in the same bar and Firefox's page
//! under it. The home is ours and shows at once, while Firefox starts behind
//! it. The tabs and the settings are screens of ours too (`tabs_view`,
//! `settings_view`): Firefox's page lies over the window, so nothing of ours
//! can come up over it, and it is hidden while they show.

use std::sync::Arc;
use std::time::Duration;

use denial_look::mobile::{CONTENT_EDGE, GROUP_HEIGHT, ISLAND_GAP, TOUCH};
use denial_look::{INSET, Look, PRESSED_FILL, SettingsWatch};
use denial_look_gpui::input::{Submitted, TextInput};
use denial_look_gpui::list_state;
use denial_look_gpui::{
    Icon, backing, color, control_fill, control_radius, glass_group, icon, island, say, solid,
};
use gpui::{
    AnyElement, App, AsyncApp, Context, Div, FocusHandle, Focusable, Font, FontWeight, Image,
    ImageFormat, ListState, SharedString, Stateful, Subscription, Task, WeakEntity, Window,
    actions, div, img, prelude::*, px,
};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};

use crate::engine::{Engine, Event, Settings, Sockets};
use crate::page::{Page, Rect};
use crate::tabs::{self, Tab};

actions!(browser, [Back]);

/// An icon in the bar.
const ICON: f32 = 22.0;
/// A suggestion's tile.
const TILE: f32 = 56.0;
const COLUMNS: u16 = 4;
/// The home's widest, for a window turned to landscape.
const COLUMN: f32 = 560.0;
/// Denial draws a phone at 225 logical pixels an inch, and a page made for
/// phones expects 160 CSS pixels an inch.
const PAGE_DENSITY: f32 = 225.0 / 160.0;

pub(crate) struct Site {
    name: &'static str,
    url: &'static str,
    pub icon: Arc<Image>,
    /// The icon is a shape of its own, not a whole tile.
    pub inset: bool,
}

fn sites() -> Vec<Site> {
    macro_rules! site {
        ($name:literal, $url:literal, $file:literal, $inset:literal) => {
            Site {
                name: $name,
                url: $url,
                icon: Arc::new(Image::from_bytes(
                    ImageFormat::Png,
                    include_bytes!(concat!("../sites/", $file, ".png")).to_vec(),
                )),
                inset: $inset,
            }
        };
    }
    vec![
        site!("Google", "https://www.google.com/", "google", false),
        site!("YouTube", "https://m.youtube.com/", "youtube", false),
        site!(
            "Wikipedia",
            "https://www.wikipedia.org/",
            "wikipedia",
            false
        ),
        site!("Reddit", "https://www.reddit.com/", "reddit", true),
        site!("DuckDuckGo", "https://duckduckgo.com/", "duckduckgo", true),
        site!("Amazon", "https://www.amazon.com/", "amazon", false),
        site!("Facebook", "https://m.facebook.com/", "facebook", true),
        site!("eBay", "https://www.ebay.com/", "ebay", false),
    ]
}

impl Site {
    /// Whether a tab at `host` is at this site.
    pub fn is_at(&self, host: &str) -> bool {
        let own = |host: &str| {
            let host = host.strip_prefix("m.").unwrap_or(host);
            host.strip_prefix("www.").unwrap_or(host).to_owned()
        };
        let site = self
            .url
            .trim_start_matches("https://")
            .trim_end_matches('/');
        own(host) == own(site)
    }
}

/// How long the tabs may change before they are written down.
const SAVE_AFTER: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    Home,
    Page,
    Tabs,
    Settings,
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

pub struct Browser {
    pub(crate) look: Look,
    font: Font,
    focus_handle: FocusHandle,
    search: gpui::Entity<TextInput>,
    pub(crate) sites: Vec<Site>,
    pub(crate) view: View,
    pub(crate) tabs: Vec<Tab>,
    /// The tab on screen, or the one the home opens pages in; a new one
    /// without it.
    pub(crate) current: Option<i64>,
    wait: Wait,
    /// Back returns to the page: the home or the tabs were opened over it.
    over_page: bool,
    next_tab: i64,
    pub(crate) tab_list: ListState,
    pub(crate) settings: Option<Settings>,
    pub(crate) setting_list: ListState,
    pub(crate) clearing: Clearing,
    /// Why there are no pages, once there are none.
    failure: Option<SharedString>,
    page: Option<Page>,
    pub(crate) engine: Option<Engine>,
    pub(crate) status_top: f32,
    saving: Task<()>,
    _settings: Task<()>,
    _events: Task<()>,
    _subscriptions: Vec<Subscription>,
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

impl Browser {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let look = Look::load();
        let font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
        let search = cx.new(|cx| TextInput::new(say("Search or enter address"), &look, 1, cx));
        let mut subscriptions = vec![
            cx.subscribe_in(
                &search,
                window,
                |this, search, _: &Submitted, window, cx| {
                    let text = search.read(cx).text().trim().to_owned();
                    if !text.is_empty() {
                        this.open(&text, window, cx);
                    }
                },
            ),
            cx.observe_window_bounds(window, |_, _, cx| cx.notify()),
        ];
        let (status_top, insets) =
            denial_look_gpui::under_status_bar(window, cx, |this: &mut Self| &mut this.status_top);
        subscriptions.extend(insets);
        let (events, received) = async_channel::unbounded();
        let tabs = tabs::load();
        let mut browser = Self {
            look,
            font,
            focus_handle: cx.focus_handle(),
            search,
            sites: sites(),
            view: View::Home,
            current: None,
            wait: Wait::Nothing,
            over_page: false,
            next_tab: tabs.len() as i64 + 1,
            tab_list: list_state(tabs.len()),
            tabs,
            settings: None,
            setting_list: list_state(0),
            clearing: Clearing::No,
            failure: None,
            page: None,
            engine: None,
            status_top,
            saving: Task::ready(()),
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
        if let Err(error) = browser.start(events, window) {
            eprintln!("browser: {error}");
            browser.failure = Some(error.to_string().into());
        }
        browser
    }

    /// Makes the page's place in the window and starts Firefox on it.
    fn start(
        &mut self,
        events: async_channel::Sender<Event>,
        window: &mut Window,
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
        let sockets = Sockets::new()?;
        // The page leaves the window before the window closes: see `close`.
        self.page = Some(unsafe {
            Page::new(display, surface, &sockets.display(), self.page_rect(window))
        }?);
        // Only a phone lays the window out under its status bar.
        let density = (self.status_top > 0.0).then(|| window.scale_factor() * self.density());
        self.engine = Some(Engine::start(&sockets, density, events)?);
        Ok(())
    }

    /// Device pixels per CSS pixel, for each of the screen's own units.
    fn density(&self) -> f32 {
        PAGE_DENSITY / gpui::app_zoom()
    }

    /// Takes the page out of the window, and with it Firefox.
    pub fn close(&mut self) {
        self.saving = Task::ready(());
        tabs::save(&tabs::saved(&self.tabs));
        self.engine = None;
        self.page = None;
    }

    /// Takes Denial's look afresh whenever its settings change.
    async fn follow_settings(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        let mut watch = match SettingsWatch::new() {
            Ok(watch) => watch,
            Err(error) => return eprintln!("browser: following Denial's settings: {error}"),
        };
        loop {
            if let Err(error) = watch.changed().await {
                return eprintln!("browser: following Denial's settings: {error}");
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

    fn take(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Location { tab, url, back } => {
                let Some(at) = self.tab_mut(tab) else {
                    return;
                };
                at.go(url);
                at.can_go_back = back;
                self.save_soon(cx);
                // There is something of it to show.
                self.seen(tab);
            }
            Event::Title { tab, title } => {
                let Some(at) = self.tab_mut(tab) else {
                    return;
                };
                if title.is_empty() || at.title == title {
                    return;
                }
                at.title = title.into();
                self.save_soon(cx);
            }
            Event::Loading { tab, on } => {
                let Some(at) = self.tab_mut(tab) else {
                    return;
                };
                if at.loading == on {
                    return;
                }
                at.loading = on;
            }
            Event::Shown(tab) => {
                if self.wait == Wait::Shown {
                    self.seen(tab);
                }
            }
            Event::Opened { tab, from } => {
                let mut opened = Tab::new(tab, "");
                opened.live = true;
                opened.opener = from;
                let after = from
                    .and_then(|from| self.tabs.iter().position(|tab| tab.id == from))
                    .map_or(self.tabs.len(), |at| at + 1);
                self.tabs.insert(after, opened);
                self.tabs_changed(cx);
                if self.view == View::Page && self.current == from {
                    self.select(tab, window, cx);
                }
            }
            Event::Closed(tab) => self.drop_tab(tab, window, cx),
            Event::Gone(tab) => {
                let Some(at) = self.tab_mut(tab) else {
                    return;
                };
                at.live = false;
                at.loading = false;
                if self.current == Some(tab) && self.view == View::Page {
                    self.over_page = false;
                    self.go(View::Tabs, cx);
                }
            }
            Event::Settings(settings) => {
                self.setting_list.reset(Self::setting_rows(&settings).len());
                self.settings = Some(settings);
            }
            Event::Cleared => self.clearing = Clearing::Done,
            Event::Stopped => {
                self.engine = None;
                self.failure = Some(say("Firefox has stopped. Open the browser again."));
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

    fn current_tab(&self) -> Option<&Tab> {
        self.tab(self.current?)
    }

    /// Tabs came or went.
    fn tabs_changed(&mut self, cx: &mut Context<Self>) {
        self.tab_list.reset(self.tabs.len());
        self.save_soon(cx);
    }

    fn save_soon(&mut self, cx: &mut Context<Self>) {
        self.saving = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let Ok(text) = this.update(cx, |view, _| tabs::saved(&view.tabs)) else {
                return;
            };
            cx.background_spawn(async move { tabs::save(&text) }).await;
        });
    }

    /// `tab` can be seen now.
    fn seen(&mut self, tab: i64) {
        if self.current == Some(tab) {
            self.wait = Wait::Nothing;
            self.show_page();
        }
    }

    /// Opens an address or looks words up, from the home.
    pub(crate) fn open(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(engine) = &self.engine else {
            return;
        };
        let id = self.current.unwrap_or(self.next_tab);
        engine.select(Some(id));
        engine.load(id, text);
        if self.current.is_none() {
            self.next_tab += 1;
            self.tabs.push(Tab::new(id, text));
            self.current = Some(id);
            self.tabs_changed(cx);
        }
        if let Some(tab) = self.tab_mut(id) {
            tab.go(text.to_owned());
            tab.title = SharedString::default();
            tab.live = true;
            tab.loading = true;
        }
        self.wait = Wait::Location;
        self.go(View::Page, cx);
        window.focus(&self.focus_handle, cx);
    }

    /// Shows a tab.
    pub(crate) fn select(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(engine) = &self.engine else {
            return;
        };
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            return;
        };
        engine.select(Some(id));
        if tab.live {
            self.wait = Wait::Shown;
        } else {
            engine.load(id, &tab.url);
            tab.live = true;
            tab.loading = true;
            tab.can_go_back = false;
            self.wait = Wait::Location;
        }
        self.current = Some(id);
        self.go(View::Page, cx);
        window.focus(&self.focus_handle, cx);
    }

    pub(crate) fn close_tab(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(engine) = &self.engine {
            engine.close(id);
        }
        self.drop_tab(id, window, cx);
    }

    /// Takes out a tab Firefox no longer has. Its opener shows in its place.
    fn drop_tab(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let opener = self.tabs.remove(at).opener;
        self.tabs_changed(cx);
        if self.current == Some(id) {
            self.over_page = false;
            self.current = opener.filter(|opener| self.tab(*opener).is_some());
            match self.current {
                Some(opener) if self.view == View::Page => self.select(opener, window, cx),
                _ if self.view == View::Page => self.go(View::Home, cx),
                _ => {}
            }
        }
        if self.tabs.is_empty() && self.view == View::Tabs {
            self.go(View::Home, cx);
        }
        cx.notify();
    }

    /// The home, for a page in a tab of its own.
    pub(crate) fn new_tab(&mut self, cx: &mut Context<Self>) {
        self.current = None;
        self.over_page = false;
        self.go(View::Home, cx);
    }

    /// Deletes the browsing data, and closes the tabs it is of.
    pub(crate) fn clear_data(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = &self.engine else {
            return;
        };
        for tab in self.tabs.drain(..) {
            engine.close(tab.id);
        }
        engine.clear();
        self.current = None;
        self.over_page = false;
        self.clearing = Clearing::Running;
        self.tabs_changed(cx);
        cx.notify();
    }

    fn show_page(&mut self) {
        let shown = self.view == View::Page && self.wait == Wait::Nothing;
        if let Some(page) = &mut self.page {
            page.show(shown);
        }
    }

    /// Goes to a screen. The page rests under the home and the settings.
    fn go(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        self.show_page();
        if matches!(view, View::Home | View::Settings)
            && let Some(engine) = &self.engine
        {
            engine.select(None);
        }
        if view == View::Home {
            self.search.update(cx, |search, cx| search.clear(cx));
        }
        cx.notify();
    }

    /// The home, over the page Back returns to.
    fn go_home(&mut self, cx: &mut Context<Self>) {
        self.over_page = true;
        self.go(View::Home, cx);
    }

    fn open_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.over_page |= self.view == View::Page;
        window.focus(&self.focus_handle, cx);
        self.go(View::Tabs, cx);
        if let Some(at) = self
            .tabs
            .iter()
            .position(|tab| Some(tab.id) == self.current)
        {
            self.tab_list.scroll_to_reveal_item(at);
        }
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clearing = Clearing::No;
        window.focus(&self.focus_handle, cx);
        self.go(View::Settings, cx);
        if let Some(engine) = &self.engine {
            engine.ask_settings();
        }
    }

    /// The page's address, to change it.
    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.current_tab().map(|tab| tab.url.clone());
        self.go_home(cx);
        self.search.update(cx, |search, cx| {
            search.set_text(url.unwrap_or_default(), cx)
        });
        window.focus(&self.search.focus_handle(cx), cx);
    }

    /// Denial's Back gesture and Escape: the page before, the tab that opened
    /// this one, the home, then the window closes.
    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        match self.view {
            View::Page => {
                let Some(tab) = self.current_tab() else {
                    return self.go(View::Home, cx);
                };
                let (id, back, opener) = (tab.id, tab.can_go_back, tab.opener);
                if back {
                    if let Some(engine) = &self.engine {
                        engine.back(id);
                    }
                } else if opener.is_some_and(|opener| self.tab(opener).is_some()) {
                    self.close_tab(id, window, cx);
                } else {
                    self.over_page = false;
                    self.go(View::Home, cx);
                }
            }
            View::Settings if self.clearing == Clearing::Asked => {
                self.clearing = Clearing::No;
                cx.notify();
            }
            View::Settings => self.go(View::Home, cx),
            View::Home | View::Tabs => match self.current.filter(|_| self.over_page) {
                Some(tab) => {
                    self.over_page = false;
                    self.select(tab, window, cx);
                }
                None if self.view == View::Tabs => self.go(View::Home, cx),
                None => {
                    self.close();
                    window.remove_window();
                }
            },
        }
    }

    /// Where the page goes, under the bar and down to the window's edge, in
    /// the screen's units.
    fn page_rect(&self, window: &Window) -> Rect {
        let zoom = gpui::app_zoom();
        let size = window.viewport_size();
        let top = ((self.status_top + INSET + GROUP_HEIGHT + INSET) * zoom).round() as i32;
        Rect {
            x: 0,
            y: top,
            width: ((f32::from(size.width) * zoom).round() as i32).max(1),
            height: ((f32::from(size.height) * zoom).round() as i32 - top).max(1),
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

    /// A button in the bar or a row, for what `button` or a caller puts in it.
    fn press(
        &self,
        id: impl Into<gpui::ElementId>,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let foreground = self.look.palette.foreground;
        div()
            .id(id)
            .flex_none()
            .size(px(TOUCH))
            .flex()
            .items_center()
            .justify_center()
            .rounded(control_radius(&self.look))
            .cursor_pointer()
            .active(move |style| style.bg(color(foreground, PRESSED_FILL)))
            .on_click(cx.listener(move |this, _, window, cx| {
                // A row's button is not the row.
                cx.stop_propagation();
                action(this, window, cx)
            }))
    }

    /// The button to the tabs, with how many there are.
    fn tabs_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let foreground = solid(self.look.palette.foreground);
        let count: SharedString = match self.tabs.len() {
            count @ 0..100 => count.to_string().into(),
            _ => "99".into(),
        };
        self.press("tabs", cx, |this, window, cx| this.open_tabs(window, cx))
            .child(
                div()
                    .size(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .border(px(1.8))
                    .border_color(foreground)
                    .text_size(px(10.5))
                    .font_weight(FontWeight::BOLD)
                    .child(count),
            )
    }

    /// The bar: the search field on the home, the address on a page, the
    /// title of any other screen.
    fn bar(&self, cx: &mut Context<Self>) -> Div {
        let secondary = solid(self.look.palette.secondary);
        let field = div()
            .flex_1()
            .min_w_0()
            .h(px(TOUCH))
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
            .px(px(4.));
        let title = |title| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .px(px(4.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(say(title))
        };
        let row = match (self.view, self.current_tab()) {
            (View::Page, Some(tab)) => {
                let id = tab.id;
                let (name, glyph) = if tab.loading {
                    ("stop", Icon::Close)
                } else {
                    ("reload", Icon::Retry)
                };
                let loading = tab.loading;
                row.child(self.button("home", Icon::Home, cx, |this, _, cx| this.go_home(cx)))
                    .child(
                        field
                            .id("address")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx)))
                            .child(icon(
                                if tab.secure {
                                    Icon::Lock
                                } else {
                                    Icon::Language
                                },
                                px(18.),
                                secondary,
                            ))
                            .child(div().flex_1().min_w_0().truncate().child(tab.host.clone())),
                    )
                    .child(self.button(name, glyph, cx, move |this, _, _| {
                        if let Some(engine) = &this.engine {
                            if loading {
                                engine.stop(id);
                            } else {
                                engine.reload(id);
                            }
                        }
                    }))
                    .child(self.tabs_button(cx))
            }
            (View::Tabs, _) => row
                .child(self.back_button(cx))
                .child(title("Tabs"))
                .child(self.button("new-tab", Icon::Plus, cx, |this, _, cx| this.new_tab(cx))),
            (View::Settings, _) => row.child(self.back_button(cx)).child(title("Settings")),
            (View::Home | View::Page, _) => {
                let search = self.search.focus_handle(cx);
                row.child(
                    field
                        .id("search")
                        .on_click(move |_, window, cx| window.focus(&search, cx))
                        .child(icon(Icon::Search, px(ICON), secondary))
                        .child(div().flex_1().min_w_0().child(self.search.clone())),
                )
                .child(self.tabs_button(cx))
                .child(self.button(
                    "settings",
                    Icon::Settings,
                    cx,
                    |this, window, cx| this.open_settings(window, cx),
                ))
            }
        };
        div()
            .absolute()
            .top(px(self.status_top + INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .child(glass_group(&self.look).size_full().child(row))
    }

    fn back_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        self.button("back", Icon::Back, cx, |this, window, cx| {
            this.back(&Back, window, cx)
        })
    }

    /// Where the first island of a screen that scrolls under the bar starts.
    pub(crate) fn screen_top(&self) -> f32 {
        self.status_top + INSET + GROUP_HEIGHT + ISLAND_GAP
    }

    fn suggestion(&self, index: usize, site: &Site, cx: &mut Context<Self>) -> AnyElement {
        let url = site.url;
        let radius = control_radius(&self.look);
        let pressed = color(self.look.palette.foreground, PRESSED_FILL);
        let side = if site.inset { TILE - 18.0 } else { TILE };
        div()
            .id(("site", index))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .py(px(8.))
            .rounded(radius)
            .cursor_pointer()
            .active(move |style| style.bg(pressed))
            .on_click(cx.listener(move |this, _, window, cx| this.open(url, window, cx)))
            .child(
                div()
                    .size(px(TILE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(radius)
                    .bg(gpui::white())
                    .child(img(site.icon.clone()).size(px(side)).rounded(radius)),
            )
            .child(
                div()
                    .w_full()
                    .text_center()
                    .truncate()
                    .text_size(px(12.))
                    .child(site.name),
            )
            .into_any_element()
    }

    fn home(&self, cx: &mut Context<Self>) -> Div {
        let tiles: Vec<_> = self
            .sites
            .iter()
            .enumerate()
            .map(|(index, site)| self.suggestion(index, site, cx))
            .collect();
        let suggestions = island(&self.look)
            .w_full()
            .p(px(16.))
            .pb(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(solid(self.look.accent_text))
                    .child(say("Suggestions").to_uppercase()),
            )
            .child(div().grid().grid_cols(COLUMNS).gap(px(4.)).children(tiles));
        div()
            .size_full()
            .pt(px(self.screen_top()))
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
                    .child(suggestions),
            )
    }
}

impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rect = self.page_rect(window);
        if let Some(page) = &mut self.page {
            page.place(rect);
        }
        div()
            .key_context("Browser")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::back))
            .relative()
            .size_full()
            .bg(backing(&self.look))
            .font(self.font.clone())
            .text_size(px(15.))
            .text_color(solid(self.look.palette.foreground))
            .children(match self.view {
                View::Home => Some(self.home(cx).into_any_element()),
                View::Page => None,
                View::Tabs => Some(self.tabs_screen(cx)),
                View::Settings => Some(self.settings_screen(cx)),
            })
            .child(self.bar(cx))
            .children(
                (self.view == View::Settings && self.clearing == Clearing::Asked)
                    .then(|| self.clear_dialog(cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::sites;

    #[test]
    fn a_tab_has_its_sites_icon() {
        let at = |host| {
            let sites = sites();
            sites
                .iter()
                .find(|site| site.is_at(host))
                .map(|site| site.name)
        };
        assert_eq!(at("google.com"), Some("Google"));
        assert_eq!(at("m.youtube.com"), Some("YouTube"));
        assert_eq!(at("youtube.com"), Some("YouTube"));
        assert_eq!(at("notgoogle.com"), None);
        assert_eq!(at(""), None);
    }
}
