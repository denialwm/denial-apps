//! Our windows: those of the browser, and one for each web app that is open. One
//! Firefox draws the pages of all of them, so that a website knows its user in
//! each.

use std::ffi::c_void;
use std::io;
use std::rc::Rc;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use futures_lite::future;
use gpui::{
    App, AsyncApp, Bounds, Context, Entity, EntityId, Global, Pixels, Size, Task, TitlebarOptions,
    WeakEntity, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowOptions,
    prelude::*, px, size,
};

use crate::browser::{self, Browser, Content};
use crate::engine::{Firefox, Sockets};
use crate::instance::{self, Request};
use crate::page::{Page, Screen};
use crate::preview;
use crate::tabs::{self, Tab};
use crate::web_app::{self, WebApp};

const SIZE: Size<Pixels> = size(px(1280.), px(860.));

/// How long Firefox may take to leave.
const LEAVE_WITHIN: Duration = Duration::from_secs(5);

/// The Firefox that runs, and the display it is on.
#[derive(Clone)]
pub struct Shared {
    pub screen: Rc<Screen>,
    pub firefox: Rc<Firefox>,
}

/// How long the tabs may change before they are written down.
const SAVE_AFTER: Duration = Duration::from_millis(500);

struct Open {
    browser: WeakEntity<Browser>,
    /// The ID of the web app it is of.
    app: Option<String>,
    window: WindowHandle<Browser>,
}

/// A tab the pointer drags out of a row, for as long as the system's drag is on.
#[derive(Clone)]
pub struct Carry {
    /// The window that started it, and is told of its end.
    pub started: WindowHandle<Browser>,
    /// The one that has the tab.
    pub carrier: WindowHandle<Browser>,
    /// The tab was the only one where it started.
    pub emptied: bool,
}

pub struct Windows {
    requests: Sender<Request>,
    received: Receiver<Request>,
    shared: Option<Shared>,
    /// The one that was used last is the last.
    open: Vec<Open>,
    /// How many are on their way.
    opening: usize,
    /// The write of the tabs that is to come.
    saving: Task<()>,
    carry: Option<Carry>,
}

impl Global for Windows {}

impl Windows {
    /// `requests` are those of other starts, which `received` gets.
    pub fn new(requests: Sender<Request>, received: Receiver<Request>) -> Self {
        Self {
            requests,
            received,
            shared: None,
            open: Vec::new(),
            opening: 0,
            saving: Task::ready(()),
            carry: None,
        }
    }

    /// Opens what is asked for, one after the other.
    pub async fn serve(first: Request, cx: &mut AsyncApp) {
        let received = cx.update(|cx| cx.global::<Self>().received.clone());
        Self::show(first, cx).await;
        while let Ok(request) = received.recv().await {
            Self::show(request, cx).await;
        }
    }

    /// Asks for a window from one of ours.
    pub fn ask(request: Request, cx: &App) {
        let _ = cx.global::<Self>().requests.try_send(request);
    }

    /// The Firefox for one more window. The first starts it, and so does the
    /// next after it stopped.
    ///
    /// # Safety
    ///
    /// `display` is GPUI's live wl_display.
    pub unsafe fn shared(display: *mut c_void, phone: bool, cx: &mut App) -> io::Result<Shared> {
        let windows = cx.global_mut::<Self>();
        if let Some(shared) = &windows.shared
            && !shared.firefox.stopped()
        {
            return Ok(shared.clone());
        }
        let sockets = Sockets::new()?;
        let shared = Shared {
            screen: Rc::new(unsafe { Screen::new(display, &sockets.display(), !phone) }?),
            firefox: Rc::new(Firefox::new(sockets, phone)),
        };
        windows.shared = Some(shared.clone());
        Ok(shared)
    }

    /// Raises the window a request is for, or opens it.
    async fn show(request: Request, cx: &mut AsyncApp) {
        let app = request.app.as_ref().and_then(|id| match web_app::load(id) {
            Ok(app) => Some(Rc::new(app)),
            Err(error) => {
                eprintln!("vector5: the web app {id}: {error}");
                None
            }
        });
        let id = app.as_ref().map(|app| app.id.clone());
        let there = cx.update(|cx| {
            let mut open = cx.global::<Self>().open.iter().rev();
            open.find(|open| open.app == id).map(|open| open.window)
        });
        let mut last = Vec::new();
        if let Some(window) = there {
            let raised = window.update(cx, |browser, window, cx| {
                // Its Firefox is gone: a new one takes its place.
                if browser.stopped() {
                    last = tabs::restored(&browser.tabs);
                    return false;
                }
                if !request.address.is_empty() {
                    browser.open_from_outside(&request.address, request.private, window, cx);
                }
                if request.token.is_empty() {
                    window.activate_window();
                } else {
                    window.activate_window_with_token(request.token.clone());
                }
                true
            });
            if raised.unwrap_or(false) {
                return;
            }
        }
        // Until the last is there, not all tabs are in a window.
        cx.update(|cx| cx.global_mut::<Self>().opening += 1);
        if id.is_none() && there.is_none() {
            // Those of the last time, the one used last over the others.
            let mut windows = tabs::load();
            last = windows.pop().unwrap_or_default();
            for tabs in windows {
                let content = Content {
                    tabs,
                    ..Content::default()
                };
                Self::open(None, content, SIZE, String::new(), cx).await;
            }
        }
        let content = Content {
            tabs: last,
            address: request.address,
            private: request.private,
            ..Content::default()
        };
        Self::open(app, content, SIZE, request.token, cx).await;
        cx.update(Self::opened);
        if let Some(stopped) = there {
            let _ = stopped.update(cx, |browser, window, cx| {
                browser.close(cx);
                window.remove_window();
            });
        }
    }

    async fn open(
        app: Option<Rc<WebApp>>,
        content: Content,
        size: Size<Pixels>,
        token: String,
        cx: &mut AsyncApp,
    ) {
        let id = app.as_ref().map(|app| app.id.clone());
        let opened = cx.update(|cx| open(app, content, size, cx));
        let window = match opened.await {
            Ok(window) => window,
            Err(error) => return eprintln!("vector5: a window: {error}"),
        };
        let _ = window.update(cx, |browser, window, cx| {
            let opened = Open {
                browser: cx.entity().downgrade(),
                app: id,
                window: window
                    .window_handle()
                    .downcast()
                    .expect("it is a browser's"),
            };
            cx.global_mut::<Self>().open.push(opened);
            browser.focus(window, cx);
            if !token.is_empty() {
                window.activate_window_with_token(token);
            }
        });
    }

    /// Opens a window of `size` for a tab of the one Firefox knows as `from`.
    pub fn open_for(tab: Tab, from: String, size: Size<Pixels>, cx: &mut App) {
        let content = Content {
            moved: Some((tab, from)),
            ..Content::default()
        };
        cx.global_mut::<Self>().opening += 1;
        cx.spawn(async move |cx| {
            Self::open(None, content, size, String::new(), cx).await;
            cx.update(Self::opened);
        })
        .detach();
    }

    /// What was to open is there.
    fn opened(cx: &mut App) {
        cx.global_mut::<Self>().opening -= 1;
        Self::save_soon(cx);
        Self::prune_previews(cx);
    }

    /// The person is in the window of `browser` now.
    pub fn used(browser: EntityId, cx: &mut App) {
        let open = &mut cx.global_mut::<Self>().open;
        let at = open
            .iter()
            .position(|open| open.browser.entity_id() == browser);
        if let Some(at) = at {
            let used = open.remove(at);
            open.push(used);
        }
    }

    /// The browser's own windows.
    fn browsers(cx: &App) -> Vec<Entity<Browser>> {
        let open = cx.global::<Self>().open.iter();
        open.filter(|open| open.app.is_none())
            .filter_map(|open| open.browser.upgrade())
            .collect()
    }

    /// Whether there is one window of the browser's.
    pub fn only_one(cx: &App) -> bool {
        let open = cx.global::<Self>().open.iter();
        open.filter(|open| open.app.is_none()).count() == 1
    }

    /// `window` has the system drag a tab: `Browser::carry`.
    pub fn start_carry(window: &Window, cx: &mut Context<Browser>) {
        let Some(window) = window.window_handle().downcast() else {
            return;
        };
        cx.global_mut::<Self>().carry = Some(Carry {
            started: window,
            carrier: window,
            emptied: false,
        });
        // They watch for it to come.
        Self::share(cx, |_, cx| cx.notify());
    }

    /// Whether the pointer has a tab, of any window.
    pub fn carrying(cx: &App) -> bool {
        cx.global::<Self>().carry.is_some()
    }

    /// Whether it has one of another window than this.
    pub fn carries_other(window: &Window, cx: &App) -> bool {
        Self::carrier(cx).is_some_and(|carrier| *carrier != window.window_handle())
    }

    /// The window that has the tab the pointer has.
    pub fn carrier(cx: &App) -> Option<WindowHandle<Browser>> {
        let carry = cx.global::<Self>().carry.as_ref()?;
        Some(carry.carrier)
    }

    /// `window` has the tab now.
    pub fn carried_by(window: &Window, cx: &mut App) {
        if let Some(carry) = &mut cx.global_mut::<Self>().carry
            && let Some(window) = window.window_handle().downcast()
        {
            carry.carrier = window;
        }
    }

    /// The window that has the tab gives its only one.
    pub fn emptied(cx: &mut App) {
        if let Some(carry) = &mut cx.global_mut::<Self>().carry {
            carry.emptied |= carry.carrier == carry.started;
        }
    }

    /// Whether the tab was the only one where it started, and is off all rows.
    pub fn waits_empty(cx: &App) -> bool {
        let carry = cx.global::<Self>().carry.as_ref();
        carry.is_some_and(|carry| {
            let carrier = carry.carrier.read(cx);
            carry.emptied && carrier.is_ok_and(Browser::tab_is_away)
        })
    }

    /// The tab comes to `window`. Whether it was the only one there.
    pub fn refilled(window: &Window, cx: &mut App) -> bool {
        let carry = &mut cx.global_mut::<Self>().carry;
        carry.as_mut().is_some_and(|carry| {
            *carry.started == window.window_handle() && std::mem::take(&mut carry.emptied)
        })
    }

    pub fn end_carry(cx: &mut Context<Browser>) -> Option<Carry> {
        let carry = cx.global_mut::<Self>().carry.take()?;
        Self::share(cx, |_, cx| cx.notify());
        Some(carry)
    }

    /// `closing` closes: a drag it started has no end that anyone hears of,
    /// and a tab it has goes with it.
    pub fn drop_carry(closing: EntityId, cx: &mut App) {
        let open = &cx.global::<Self>().open;
        let of = |open: &&Open| open.browser.entity_id() == closing;
        let Some(window) = open.iter().find(of).map(|open| open.window) else {
            return;
        };
        let carry = &mut cx.global_mut::<Self>().carry;
        let involved = |carry: &mut Carry| carry.started == window || carry.carrier == window;
        if let Some(carry) = carry.take_if(involved)
            && carry.carrier != window
        {
            let _ = carry
                .carrier
                .update(cx, |browser, _, cx| browser.keep_carried(cx));
        }
    }

    /// Has the browser's other windows take what changed in this one, which
    /// all of them have. Not before this one is done.
    pub fn share(
        cx: &mut Context<Browser>,
        take: impl Fn(&mut Browser, &mut Context<Browser>) + 'static,
    ) {
        let from = cx.entity_id();
        cx.defer(move |cx| {
            for browser in Self::browsers(cx) {
                if browser.entity_id() != from {
                    browser.update(cx, &take);
                }
            }
        });
    }

    /// Gives the tabs that were closed in the window of `from`, or with it, to
    /// the one that was used last of the others.
    pub fn pass_closed(from: EntityId, closed: Vec<(usize, Tab)>, cx: &mut App) {
        cx.defer(move |cx| {
            let mut others = Self::browsers(cx);
            others.retain(|browser| browser.entity_id() != from);
            if let Some(browser) = others.pop() {
                browser.update(cx, |browser, cx| browser.inherit_closed(closed, cx));
            }
        });
    }

    /// Writes the tabs of all windows down in a moment.
    pub fn save_soon(cx: &mut App) {
        let saving = cx.spawn(async move |cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let text = cx.update(|cx| {
                // `opened` writes them down then.
                if cx.global::<Self>().opening > 0 {
                    return None;
                }
                let browsers = Self::browsers(cx);
                // With web apps alone, what the last window left stays.
                (!browsers.is_empty())
                    .then(|| tabs::saved(browsers.iter().map(|browser| &browser.read(cx).tabs[..])))
            });
            if let Some(text) = text {
                cx.background_spawn(async move { tabs::save(&text) }).await;
            }
        });
        cx.global_mut::<Self>().saving = saving;
    }

    /// Writes the tabs down as the window of `closing` closes. The last one's
    /// come back the next time, and before that those of the others.
    pub fn save_closing(closing: &Browser, cx: &mut App) {
        cx.global_mut::<Self>().saving = Task::ready(());
        let mut others = Self::browsers(cx);
        others.retain(|browser| browser.entity_id() != closing.id());
        let text = if others.is_empty() {
            tabs::saved([&closing.tabs[..]])
        } else {
            tabs::saved(others.iter().map(|browser| &browser.read(cx).tabs[..]))
        };
        tabs::save(&text);
    }

    /// Deletes the pictures of tabs that no window has. Not before the window
    /// that asks is done.
    pub fn prune_previews(cx: &mut App) {
        cx.defer(|cx| {
            // One that opens has tabs of its own: `opened` comes back to this.
            if cx.global::<Self>().opening > 0 {
                return;
            }
            let browsers = Self::browsers(cx);
            if browsers.is_empty() {
                return;
            }
            let tabs = browsers.iter().flat_map(|browser| &browser.read(cx).tabs);
            let keys: Vec<_> = tabs.map(|tab| tab.key).collect();
            cx.background_spawn(async move { preview::keep_only(&keys) })
                .detach();
        });
    }

    /// A window closes, and `page` leaves it. With the last one the browser
    /// quits, once Firefox has left: without its display it would crash.
    pub fn closed(browser: EntityId, page: Option<Page>, cx: &mut App) {
        let windows = cx.global_mut::<Self>();
        let there = windows.open.len();
        windows
            .open
            .retain(|open| open.browser.entity_id() != browser);
        if !windows.open.is_empty() || windows.opening > 0 || windows.open.len() == there {
            return;
        }
        // The next start waits for the bus name, and opens its own.
        windows.requests.close();
        let shared = windows.shared.take();
        cx.spawn(async move |cx| {
            if let Some(shared) = &shared {
                let late = cx.background_executor().timer(LEAVE_WITHIN);
                let late = async {
                    late.await;
                };
                future::or(shared.firefox.gone(), late).await;
            }
            drop(page);
            drop(shared);
            cx.update(|cx| cx.quit());
        })
        .detach();
    }
}

fn open(
    app: Option<Rc<WebApp>>,
    content: Content,
    size: Size<Pixels>,
    cx: &mut App,
) -> gpui::Task<gpui::Result<WindowHandle<Browser>>> {
    let bounds = Bounds::centered(None, size, cx);
    let window_background = if browser::load_look().window_alpha >= 1.0 {
        WindowBackgroundAppearance::Opaque
    } else {
        WindowBackgroundAppearance::Transparent
    };
    let (title, app_id) = match &app {
        Some(app) => (app.name.clone(), web_app::app_id(&app.id)),
        None => ("Vector5 Beta".into(), instance::NAME.into()),
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_background,
        titlebar: Some(TitlebarOptions {
            title: Some(title),
            ..Default::default()
        }),
        app_id: Some(app_id),
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        let browser: Entity<Browser> = cx.new(|cx| Browser::new(app, content, window, cx));
        let closing = browser.downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = closing.update(cx, |browser, cx| browser.close(cx));
            true
        });
        browser
    })
}
