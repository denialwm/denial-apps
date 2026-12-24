//! Our windows: the browser's, and one for each web app that is open. One
//! Firefox draws the pages of all of them, so that a website knows its user in
//! each.

use std::ffi::c_void;
use std::io;
use std::rc::Rc;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use futures_lite::future;
use gpui::{
    App, AsyncApp, Bounds, Entity, EntityId, Global, TitlebarOptions, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowOptions, prelude::*, px, size,
};

use crate::browser::{self, Browser};
use crate::engine::{Firefox, Sockets};
use crate::instance::{self, Request};
use crate::page::{Page, Screen};
use crate::web_app::{self, WebApp};

/// How long Firefox may take to leave.
const LEAVE_WITHIN: Duration = Duration::from_secs(5);

/// The Firefox that runs, and the display it is on.
#[derive(Clone)]
pub struct Shared {
    pub screen: Rc<Screen>,
    pub firefox: Rc<Firefox>,
}

struct Open {
    browser: EntityId,
    /// The ID of the web app it is of.
    app: Option<String>,
    window: WindowHandle<Browser>,
}

pub struct Windows {
    requests: Sender<Request>,
    received: Receiver<Request>,
    shared: Option<Shared>,
    open: Vec<Open>,
    /// One is on its way.
    opening: bool,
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
            opening: false,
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
            screen: Rc::new(unsafe { Screen::new(display, &sockets.display()) }?),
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
            let mut open = cx.global::<Self>().open.iter();
            open.find(|open| open.app == id).map(|open| open.window)
        });
        if let Some(window) = there {
            let raised = window.update(cx, |browser, window, cx| {
                // Its Firefox is gone: a new one takes its place.
                if browser.stopped() {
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
        let token = request.token.clone();
        let opened = cx.update(|cx| {
            cx.global_mut::<Self>().opening = true;
            open(app, request, cx)
        });
        let opened = opened.await;
        cx.update(|cx| cx.global_mut::<Self>().opening = false);
        let window = match opened {
            Ok(window) => window,
            Err(error) => return eprintln!("vector5: a window: {error}"),
        };
        let _ = window.update(cx, |browser, window, cx| {
            let opened = Open {
                browser: cx.entity_id(),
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
        if let Some(stopped) = there {
            let _ = stopped.update(cx, |browser, window, cx| {
                browser.close(cx);
                window.remove_window();
            });
        }
    }

    /// A window closes, and `page` leaves it. With the last one the browser
    /// quits, once Firefox has left: without its display it would crash.
    pub fn closed(browser: EntityId, page: Option<Page>, cx: &mut App) {
        let windows = cx.global_mut::<Self>();
        let there = windows.open.len();
        windows.open.retain(|open| open.browser != browser);
        if !windows.open.is_empty() || windows.opening || windows.open.len() == there {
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
    request: Request,
    cx: &mut App,
) -> gpui::Task<gpui::Result<WindowHandle<Browser>>> {
    let bounds = Bounds::centered(None, size(px(1280.), px(860.)), cx);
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
        let browser: Entity<Browser> = cx.new(|cx| Browser::new(app, &request, window, cx));
        let closing = browser.downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = closing.update(cx, |browser, cx| browser.close(cx));
            true
        });
        browser
    })
}
