//! The browser's window, drawn to Denial's mobile materials (Islands,
//! denial/docs/MOBILE_APP_MATERIALS.md). The home has a search bar and the
//! suggestions; a page has its address in the same bar and Firefox's page
//! under it. The home is ours and shows at once, while Firefox starts behind
//! it.

use std::sync::Arc;

use denial_look::mobile::{CONTENT_EDGE, GROUP_HEIGHT, ISLAND_GAP, TOUCH};
use denial_look::{INSET, Look, PRESSED_FILL, SettingsWatch};
use denial_look_gpui::input::{Submitted, TextInput};
use denial_look_gpui::{
    Icon, backing, color, control_fill, control_radius, glass_group, icon, island, say, solid,
};
use gpui::{
    AnyElement, App, AsyncApp, Context, Div, FocusHandle, Focusable, Font, FontWeight, Image,
    ImageFormat, SharedString, Stateful, Subscription, Task, WeakEntity, Window, actions, div, img,
    prelude::*, px,
};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};

use crate::engine::{Engine, Event, Sockets};
use crate::page::{Page, Rect};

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

struct Site {
    name: &'static str,
    url: &'static str,
    icon: Arc<Image>,
    /// The icon is a shape of its own, not a whole tile.
    inset: bool,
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

pub struct Browser {
    look: Look,
    font: Font,
    focus_handle: FocusHandle,
    search: gpui::Entity<TextInput>,
    sites: Vec<Site>,
    /// The page is on screen, rather than the home.
    on_page: bool,
    /// The page's address, and what of it the bar shows.
    url: String,
    host: SharedString,
    secure: bool,
    can_go_back: bool,
    loading: bool,
    /// Why there are no pages, once there are none.
    failure: Option<SharedString>,
    page: Option<Page>,
    engine: Option<Engine>,
    status_top: f32,
    _settings: Task<()>,
    _events: Task<()>,
    _subscriptions: Vec<Subscription>,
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
        let mut browser = Self {
            look,
            font,
            focus_handle: cx.focus_handle(),
            search,
            sites: sites(),
            on_page: false,
            url: String::new(),
            host: SharedString::default(),
            secure: false,
            can_go_back: false,
            loading: false,
            failure: None,
            page: None,
            engine: None,
            status_top,
            _settings: cx.spawn(async move |this, cx| Self::follow_settings(this, cx).await),
            _events: cx.spawn(async move |this, cx| {
                while let Ok(event) = received.recv().await {
                    if this.update(cx, |view, cx| view.take(event, cx)).is_err() {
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

    fn take(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Location { url, back } => {
                self.name(url);
                self.can_go_back = back;
                // The first page there is something to show of.
                self.show_page();
            }
            Event::Loading(on) => {
                if self.loading == on {
                    return;
                }
                self.loading = on;
            }
            Event::Closed => {
                self.on_page = false;
                self.loading = false;
                self.engine = None;
                self.failure = Some(say("Firefox has stopped. Open the browser again."));
                self.show_page();
            }
        }
        cx.notify();
    }

    fn name(&mut self, url: String) {
        let (secure, host) = shown_address(&url);
        self.secure = secure;
        self.host = host.into();
        self.url = url;
    }

    /// Opens an address or looks words up, from the home.
    fn open(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(engine) = &self.engine else {
            return;
        };
        engine.active(true);
        engine.load(text);
        self.name(text.to_owned());
        self.can_go_back = false;
        self.loading = true;
        self.on_page = true;
        // The page of before, if any, is not shown again under a new name.
        if let Some(page) = &mut self.page {
            page.show(false);
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn show_page(&mut self) {
        if let Some(page) = &mut self.page {
            page.show(self.on_page);
        }
    }

    fn go_home(&mut self, cx: &mut Context<Self>) {
        self.on_page = false;
        self.show_page();
        if let Some(engine) = &self.engine {
            engine.stop();
            engine.active(false);
        }
        self.search.update(cx, |search, cx| search.clear(cx));
        cx.notify();
    }

    /// The page's address, to change it.
    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.url.clone();
        self.go_home(cx);
        self.search
            .update(cx, |search, cx| search.set_text(url, cx));
        window.focus(&self.search.focus_handle(cx), cx);
    }

    /// Denial's Back gesture and Escape: the page before, then the home, then
    /// the window closes.
    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if self.on_page && self.can_go_back {
            if let Some(engine) = &self.engine {
                engine.back();
            }
        } else if self.on_page {
            self.go_home(cx);
        } else {
            self.close();
            window.remove_window();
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

    fn button(
        &self,
        id: &'static str,
        glyph: Icon,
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
            .on_click(cx.listener(move |this, _, window, cx| action(this, window, cx)))
            .child(icon(glyph, px(ICON), solid(foreground)))
    }

    /// The bar: the search field on the home, the address on a page.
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
        let row = if self.on_page {
            row.child(self.button("home", Icon::Home, cx, |this, _, cx| this.go_home(cx)))
                .child(
                    field
                        .id("address")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx)))
                        .child(icon(
                            if self.secure {
                                Icon::Lock
                            } else {
                                Icon::Language
                            },
                            px(18.),
                            secondary,
                        ))
                        .child(div().flex_1().min_w_0().truncate().child(self.host.clone())),
                )
                .child(if self.loading {
                    self.button("stop", Icon::Close, cx, |this, _, _| {
                        if let Some(engine) = &this.engine {
                            engine.stop();
                        }
                    })
                } else {
                    self.button("reload", Icon::Retry, cx, |this, _, _| {
                        if let Some(engine) = &this.engine {
                            engine.reload();
                        }
                    })
                })
        } else {
            let search = self.search.focus_handle(cx);
            row.child(
                field
                    .id("search")
                    .on_click(move |_, window, cx| window.focus(&search, cx))
                    .child(icon(Icon::Search, px(ICON), secondary))
                    .child(div().flex_1().min_w_0().child(self.search.clone())),
            )
        };
        div()
            .absolute()
            .top(px(self.status_top + INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .child(glass_group(&self.look).size_full().child(row))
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
            .pt(px(self.status_top + INSET + GROUP_HEIGHT + ISLAND_GAP))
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
            .when(!self.on_page, |root| root.child(self.home(cx)))
            .child(self.bar(cx))
    }
}

/// Whether an address is encrypted, and its host as the bar shows it.
fn shown_address(url: &str) -> (bool, String) {
    let secure = url.starts_with("https://");
    let Some((_, rest)) = url.split_once("://") else {
        return (false, url.to_owned());
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    // What stands before an @ is no part of where the page is from.
    let host = authority.rsplit('@').next().unwrap_or_default();
    if host.is_empty() {
        return (false, url.to_owned());
    }
    let host = host.strip_prefix("www.").unwrap_or(host);
    (secure, host.to_owned())
}

#[cfg(test)]
mod tests {
    use super::shown_address;

    #[test]
    fn the_bar_shows_the_host() {
        let shown = |url| {
            let (secure, host) = shown_address(url);
            (secure, host)
        };
        assert_eq!(
            shown("https://www.google.com/search?q=a"),
            (true, "google.com".into())
        );
        assert_eq!(
            shown("http://localhost:8080"),
            (false, "localhost:8080".into())
        );
        assert_eq!(
            shown("https://google.com@evil.example/"),
            (true, "evil.example".into())
        );
        assert_eq!(shown("about:config"), (false, "about:config".into()));
        assert_eq!(shown("two words"), (false, "two words".into()));
    }
}
