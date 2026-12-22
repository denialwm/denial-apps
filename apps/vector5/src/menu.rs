//! The three-dot menu of a wide window: a popup window over the whole browser,
//! with the menu under the button. On a phone it is a sheet (`tray`). Firefox's page lies over our window, and only a popup
//! lies over the page.

use std::rc::Rc;
use std::time::Instant;

use denial_look::mobile::{GROUP_HEIGHT, TOUCH};
use denial_look::{HOVER_FILL, INSET, Look, PRESSED_FILL, Tween, ease_out_cubic};
use denial_look_gpui::{Icon, color, control_radius, icon, motion, say, shadow, solid};
use gpui::{
    AnyWindowHandle, App, Bounds, Context, Font, MouseButton, SharedString, Stateful, WeakEntity,
    Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point,
    popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions},
    prelude::*,
    px, size,
};

use crate::browser::Browser;
use crate::engine::List;

/// How long it takes to appear, and how far it drops meanwhile.
pub const APPEAR: u64 = 140;
const DROP: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Back,
    Forward,
    Reload,
    Stop,
    Star,
    Unstar,
    Share,
    NewTab,
    PrivateTab,
    Reopen,
    List(List),
    Find,
    DesktopSite,
    PhoneSite,
    Settings,
}

impl Choice {
    pub fn face(self) -> (&'static str, Icon) {
        match self {
            Choice::Back => ("Back", Icon::Back),
            Choice::Forward => ("Forward", Icon::Chevron),
            Choice::Reload => ("Reload", Icon::Retry),
            Choice::Stop => ("Stop", Icon::Close),
            Choice::Star => ("Add bookmark", Icon::Star),
            Choice::Unstar => ("Delete bookmark", Icon::Starred),
            Choice::Share => ("Share", Icon::Share),
            Choice::NewTab => ("New tab", Icon::Plus),
            Choice::PrivateTab => ("New private tab", Icon::Private),
            Choice::Reopen => ("Reopen closed tab", Icon::Retry),
            Choice::List(List::Bookmarks) => ("Bookmarks", Icon::Star),
            Choice::List(List::History) => ("History", Icon::Recent),
            Choice::List(List::Downloads) => ("Downloads", Icon::Update),
            Choice::List(List::Passwords) => ("Passwords", Icon::Key),
            Choice::List(List::Extensions) => ("Extensions", Icon::Extension),
            Choice::Find => ("Find in page", Icon::Search),
            Choice::DesktopSite => ("Desktop site", Icon::Computer),
            Choice::PhoneSite => ("Phone site", Icon::Phone),
            Choice::Settings => ("Settings", Icon::Settings),
        }
    }
}

pub struct Menu {
    pub look: Rc<Look>,
    pub font: Font,
    pub browser: WeakEntity<Browser>,
    pub parent: AnyWindowHandle,
    /// Side by side at the top: each choice and whether it does anything now.
    pub buttons: Vec<(Choice, bool)>,
    /// Under them.
    pub choices: Vec<Choice>,
    /// What the button's row is under.
    pub top: f32,
    /// There is a pointer to show.
    pub wide: bool,
    pub appeared: Tween,
}

/// The window the menu is in: as large as the browser's, and over it.
pub fn window_options(parent: &Window) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            parent.viewport_size(),
        ))),
        window_background: WindowBackgroundAppearance::Transparent,
        titlebar: None,
        focus: false,
        kind: WindowKind::AnchoredPopup(PopupOptions {
            parent: parent.window_handle(),
            anchor_rect: Bounds::new(point(px(0.), px(0.)), size(px(1.), px(1.))),
            anchor: PopupAnchor::TopLeft,
            gravity: PopupGravity::BottomRight,
            constraint_adjustment: PopupConstraintAdjustment::empty(),
            offset: point(px(0.), px(0.)),
            grab: false,
        }),
        ..Default::default()
    }
}

impl Menu {
    /// Closes the menu, and does what was chosen if anything was.
    fn close(&self, choice: Option<Choice>, cx: &mut App) {
        let browser = self.browser.clone();
        let _ = self.parent.update(cx, |_, window, cx| {
            let _ = browser.update(cx, |browser, cx| {
                browser.close_menu(cx);
                if let Some(choice) = choice {
                    browser.choose(choice, window, cx);
                }
            });
        });
    }

    fn button(&self, choice: Choice, on: bool, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let (label, glyph) = choice.face();
        let foreground = color(self.look.palette.foreground, if on { 1.0 } else { 0.35 });
        let button = div()
            .id(SharedString::from(label))
            .size(px(TOUCH))
            .flex()
            .items_center()
            .justify_center()
            .rounded(control_radius(&self.look))
            .child(icon(glyph, px(20.), foreground));
        if on {
            self.chooses(button, choice, cx)
        } else {
            button
        }
    }

    fn row(&self, choice: Choice, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let (label, glyph) = choice.face();
        let foreground = solid(self.look.palette.foreground);
        let row = div()
            .id(SharedString::from(label))
            .h(px(TOUCH))
            .flex()
            .items_center()
            .gap(px(14.))
            .pl(px(14.))
            .pr(px(20.))
            .rounded(control_radius(&self.look))
            .text_color(foreground)
            .child(icon(glyph, px(20.), foreground))
            .child(div().flex_1().child(say(label)));
        self.chooses(row, choice, cx)
    }

    fn chooses(
        &self,
        element: Stateful<gpui::Div>,
        choice: Choice,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let foreground = self.look.palette.foreground;
        element
            .cursor_pointer()
            .when(self.wide, |element| {
                element.hover(move |style| style.bg(color(foreground, HOVER_FILL)))
            })
            .active(move |style| style.bg(color(foreground, PRESSED_FILL)))
            .on_click(cx.listener(move |_, _, window, cx| {
                cx.defer_in(window, move |this: &mut Self, _, cx| {
                    this.close(Some(choice), cx)
                });
            }))
    }
}

impl Render for Menu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let shown = ease_out_cubic(self.appeared.progress(now));
        motion::drive(window, self.appeared.running(now));
        let rows: Vec<_> = self
            .choices
            .clone()
            .into_iter()
            .map(|choice| self.row(choice, cx))
            .collect();
        let buttons: Vec<_> = self
            .buttons
            .clone()
            .into_iter()
            .map(|(choice, on)| self.button(choice, on, cx))
            .collect();
        let edge = (GROUP_HEIGHT - TOUCH) / 2.0;
        div()
            .size_full()
            .font(self.font.clone())
            .text_size(px(15.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, window, cx| {
                    cx.defer_in(window, |this: &mut Self, _, cx| this.close(None, cx));
                }),
            )
            .child(
                div()
                    .absolute()
                    // Its corner is the button's.
                    .top(px(self.top + INSET + edge - DROP * (1.0 - shown)))
                    .right(px(INSET + edge))
                    .min_w(px(196.))
                    .p(px(6.))
                    .flex()
                    .flex_col()
                    .occlude()
                    .opacity(shown)
                    .rounded(px(self.look.group_radius()))
                    // The page under it is another surface, which no blur of
                    // ours reaches: nearly opaque keeps the text readable.
                    .bg(color(self.look.palette.glass, 0.97))
                    .border(px(denial_look::floating::EDGE_WIDTH))
                    .border_color(color(
                        self.look.palette.foreground,
                        self.look.palette.edge_alpha,
                    ))
                    .shadow(shadow(&self.look))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(div().flex().justify_between().gap(px(4.)).children(buttons))
                    .children(rows),
            )
    }
}
