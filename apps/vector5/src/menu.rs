//! The three-dot menu of a wide window: a popup window over the whole browser,
//! with the menu under the button. On a phone it is a sheet (`tray`).
//! Firefox's page lies over our window, and only a popup lies over the page.

use std::rc::Rc;
use std::time::{Duration, Instant};

use denial_look::mobile::TOUCH;
use denial_look::{INSET, Look, PRESSED_FILL, Tween, ease_out_cubic};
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
use crate::home::sheet_fill;
use crate::hover::glows;

/// How long it takes to appear, and how far it drops meanwhile.
pub const APPEAR: u64 = 140;
const DROP: f32 = 8.0;
/// How long it takes to go.
const GOES: u64 = 100;
/// A row for a pointer.
const ROW: f32 = 36.0;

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

    /// Its keys, as a menu shows them (`wide::bind_keys`).
    fn keys(self) -> Option<&'static str> {
        Some(match self {
            Choice::NewTab => "Ctrl+T",
            Choice::PrivateTab => "Ctrl+Shift+P",
            Choice::Reopen => "Ctrl+Shift+T",
            Choice::List(List::Bookmarks) => "Ctrl+Shift+O",
            Choice::List(List::History) => "Ctrl+H",
            Choice::List(List::Downloads) => "Ctrl+J",
            Choice::List(List::Extensions) => "Ctrl+Shift+A",
            Choice::Find => "Ctrl+F",
            Choice::Settings => "Ctrl+,",
            _ => return None,
        })
    }
}

pub struct Menu {
    pub look: Rc<Look>,
    pub font: Font,
    pub browser: WeakEntity<Browser>,
    pub parent: AnyWindowHandle,
    /// Side by side at the top: each choice and whether it does anything now.
    pub buttons: Vec<(Choice, bool)>,
    /// Under them, in groups with a line between.
    pub choices: Vec<Vec<Choice>>,
    /// Where it starts, under the button.
    pub top: f32,
    /// It is for a pointer and a keyboard, not for a finger.
    pub desk: bool,
    pub appeared: Tween,
    /// It is on its way out.
    pub goes: Option<Tween>,
}

/// Has the menu in `window` fade, and then takes the window away.
pub fn leave(window: AnyWindowHandle, cx: &mut App) {
    let wait = window.downcast::<Menu>().and_then(|menu| {
        menu.update(cx, |menu, _, cx| {
            menu.goes = Some(menu.look.tween(GOES));
            cx.notify();
            menu.look.duration_scale
        })
        .ok()
    });
    let wait = Duration::from_millis((GOES as f32 * wait.unwrap_or(0.0)) as u64);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        let _ = window.update(cx, |_, window, _| window.remove_window());
    })
    .detach();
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
            .rounded(control_radius(&self.look));
        let button = if on {
            self.chooses(button, choice, cx)
        } else {
            button
        };
        button.child(icon(glyph, px(20.), foreground))
    }

    fn row(&self, choice: Choice, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let (label, glyph) = choice.face();
        let foreground = solid(self.look.palette.foreground);
        let secondary = solid(self.look.palette.secondary);
        let (height, side) = if self.desk { (ROW, 18.) } else { (TOUCH, 20.) };
        let row = div()
            .id(SharedString::from(label))
            .h(px(height))
            .flex()
            .items_center()
            .gap(px(14.))
            .pl(px(12.))
            .pr(px(if self.desk { 12. } else { 20. }))
            .rounded(control_radius(&self.look))
            .text_color(foreground)
            .when(self.desk, |row| row.text_size(px(14.)));
        let keys = choice.keys().filter(|_| self.desk);
        self.chooses(row, choice, cx)
            .child(icon(glyph, px(side), foreground))
            .child(div().flex_1().child(say(label)))
            .children(keys.map(|keys| {
                div()
                    .pl(px(24.))
                    .text_size(px(12.))
                    .text_color(secondary)
                    .child(keys)
            }))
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
            .map(|element| {
                if self.desk {
                    glows(element, &self.look)
                } else {
                    element
                }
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
        let left = self.goes.map_or(0.0, |goes| goes.progress(now));
        let going = self.goes.is_some_and(|goes| goes.running(now));
        motion::drive(window, self.appeared.running(now) || going);
        let mut rows = Vec::new();
        for (index, group) in self.choices.clone().into_iter().enumerate() {
            if index > 0 {
                let line = color(self.look.palette.foreground, 0.1);
                rows.push(
                    div()
                        .h(px(1.))
                        .my(px(5.))
                        .mx(px(8.))
                        .bg(line)
                        .into_any_element(),
                );
            }
            for choice in group {
                rows.push(self.row(choice, cx).into_any_element());
            }
        }
        let buttons: Vec<_> = self
            .buttons
            .clone()
            .into_iter()
            .map(|(choice, on)| self.button(choice, on, cx))
            .collect();
        let top = self.top - DROP * (1.0 - shown);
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
                    .top(px(top))
                    .right(px(INSET))
                    .min_w(px(if self.desk { 272. } else { 196. }))
                    .p(px(6.))
                    .flex()
                    .flex_col()
                    .occlude()
                    .opacity(shown * (1.0 - left))
                    .rounded(px(self.look.group_radius()))
                    .bg(sheet_fill(&self.look))
                    .border(px(denial_look::floating::EDGE_WIDTH))
                    .border_color(color(
                        self.look.palette.foreground,
                        self.look.palette.edge_alpha,
                    ))
                    .shadow(shadow(&self.look))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(!buttons.is_empty(), |menu| {
                        menu.child(div().flex().justify_between().gap(px(4.)).children(buttons))
                    })
                    .children(rows),
            )
    }
}
