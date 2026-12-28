//! The window of a web app (`web_app`): its website fills it, without the bar.
//! Only a page that is another website's, or one that a page opened, has a
//! slim bar, which says whose it is and leads back.

use std::time::Instant;

use denial_look::PRESSED_FILL;
use denial_look::mobile::CONTENT_EDGE;
use denial_look_gpui::{Icon, color, control_fill, control_radius, say, solid};
use gpui::{Context, Div, FontWeight, Window, div, prelude::*, px};

use crate::browser::{Browser, View};
use crate::hover::spinner;
use crate::instance::Request;
use crate::menu::Choice;
use crate::notice::Act;
use crate::smooth::Smooth;
use crate::tabs::Tab;
use crate::web_app;
use crate::windows::Windows;

/// The app's icon while its page loads.
const ICON: f32 = 96.0;

impl Browser {
    /// Whether the page has no bar over it.
    pub(crate) fn bare(&self) -> bool {
        self.app.is_some()
            && self.find.is_none()
            && self
                .current_tab()
                .is_none_or(|tab| !tab.outside && !self.has_opener(tab))
    }

    /// Whether there is a bar in the window.
    pub(crate) fn barred(&self) -> bool {
        !self.bare() || self.view == View::List || self.sliding()
    }

    pub(crate) fn has_opener(&self, tab: &Tab) -> bool {
        tab.opener.is_some_and(|opener| self.tab(opener).is_some())
    }

    /// The slim bar.
    pub(crate) fn app_bar(&self, tab: &Tab, row: Div, cx: &mut Context<Self>) -> Div {
        let back = if tab.can_go_back {
            Icon::Back
        } else {
            Icon::Close
        };
        row.child(self.button("app-back", back, cx, |this, window, cx| {
            this.choose(Choice::Back, window, cx)
        }))
        .child(
            div()
                .id("app-address")
                .flex_1()
                .min_w_0()
                .h(px(self.control()))
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(11.))
                .rounded(control_radius(&self.look))
                .bg(control_fill(&self.look))
                .child(self.page_icon(tab))
                .child(div().flex_1().min_w_0().truncate().child(tab.host.clone())),
        )
        .child(
            self.button("app-out", Icon::ExternalLink, cx, |this, _, cx| {
                if let Some(tab) = this.current_tab() {
                    this.open_in_browser(tab.url.clone(), false, cx);
                }
            }),
        )
    }

    /// Opens an address in the browser's own window.
    pub(crate) fn open_in_browser(&self, address: String, private: bool, cx: &mut Context<Self>) {
        let request = Request {
            address,
            private,
            ..Request::default()
        };
        Windows::ask(request, cx);
    }

    /// What shows until the page is there, and why it is not.
    pub(crate) fn splash(&self, cx: &mut Context<Self>) -> Div {
        let Some(app) = &self.app else {
            return div();
        };
        let stopped = self.failure.is_none() && self.view == View::Home;
        let pressed = color(self.look.palette.foreground, PRESSED_FILL);
        let what = stopped.then(|| say("The page has stopped"));
        let note = self.failure.clone().or(what).map(|failure| {
            div()
                .text_center()
                .text_color(solid(self.look.palette.secondary))
                .child(failure)
        });
        let again = stopped.then(|| {
            div()
                .id("again")
                .px(px(16.))
                .h(px(self.control()))
                .flex()
                .items_center()
                .rounded(control_radius(&self.look))
                .bg(control_fill(&self.look))
                .cursor_pointer()
                .active(move |style| style.bg(pressed))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.select(this.current, window, cx);
                }))
                .child(say("Reload"))
        });
        // It has its room from the start, and shows if the page takes a while.
        let loads = (!self.desk() && self.failure.is_none() && !stopped).then(|| {
            let come = self
                .waits
                .map_or(0.0, |waits| waits.progress(Instant::now()));
            div()
                .size(px(26.))
                .opacity(come)
                .child(spinner(px(26.), solid(self.look.accent_text)))
        });
        div()
            .size_full()
            .px(px(CONTENT_EDGE))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(16.))
            .children(app.icon.clone().map(|image| Smooth {
                image,
                side: px(ICON),
                largest: px(ICON),
                radius: px(0.),
            }))
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_size(px(19.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(app.name.clone()),
            )
            .children(note)
            .children(again)
            .children(loads)
    }

    /// Asks what the current page is called as an app: `Event::WebApp`.
    pub(crate) fn add_to_home(&self) {
        if let (Some(engine), Some(tab)) = (&self.engine, self.current_tab()) {
            engine.web_app(tab.id, &tab.name());
        }
    }

    /// Whether the current page can be an app.
    pub(crate) fn can_be_app(&self) -> bool {
        self.app.is_none()
            && self.view == View::Page
            && self.current_tab().is_some_and(|tab| {
                let website = tab.url.starts_with("https://") || tab.url.starts_with("http://");
                website && !tab.private && !tab.popup
            })
    }

    /// Adds a website to the system's apps.
    pub(crate) fn take_web_app(
        &mut self,
        name: String,
        url: String,
        png: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let added = cx
                .background_spawn(async move { web_app::add(&name, &url, &png) })
                .await;
            let _ = this.update_in(cx, |view, window, cx| match added {
                Ok(id) => {
                    view.added = Some(id);
                    let text = if view.desk() {
                        "Added to your apps"
                    } else {
                        "Added to home"
                    };
                    let open = ("Open".into(), Act::WebApp);
                    view.say_notice(say(text), Some(open), window, cx);
                }
                Err(error) => {
                    eprintln!("vector5: adding a web app: {error}");
                    let text = say("The website could not be added");
                    view.say_notice(text, None, window, cx);
                }
            });
        })
        .detach();
    }

    /// Opens the app that was added last.
    pub(crate) fn open_added(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.added.take() {
            let request = Request {
                app: Some(id),
                ..Request::default()
            };
            Windows::ask(request, cx);
        }
    }
}
