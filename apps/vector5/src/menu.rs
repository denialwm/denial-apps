//! The three-dot menu of a wide window, under the button. On a phone it is a
//! sheet (`tray`).

use std::rc::Rc;
use std::time::Instant;

use denial_look::mobile::TOUCH;
use denial_look::{INSET, Look, PRESSED_FILL, Tween, ease_out_cubic};
use denial_look_gpui::{Icon, color, control_radius, icon, modal_island, motion, say, solid};
use gpui::{
    Context, Font, MouseButton, SharedString, Stateful, WeakEntity, Window, div, prelude::*, px,
};

use crate::browser::Browser;
use crate::engine::List;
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
    /// The page's website becomes an app: on a phone's home, or among a
    /// computer's apps.
    AddToHome,
    AddToApps,
    Settings,
    /// The tab of this number gets a window of its own.
    TabToWindow(i64),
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
            Choice::AddToHome => ("Add to home", Icon::Home),
            Choice::AddToApps => ("Add to apps", Icon::Apps),
            Choice::Settings => ("Settings", Icon::Settings),
            Choice::TabToWindow(_) => ("Move to new window", Icon::Outgoing),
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
    /// Side by side at the top: each choice and whether it does anything now.
    pub buttons: Vec<(Choice, bool)>,
    /// Under them, in groups with a line between.
    pub choices: Vec<Vec<Choice>>,
    /// Where it starts, under the button.
    pub top: f32,
    /// Its left end. It is at the window's right without.
    pub left: Option<f32>,
    /// It is for a pointer and a keyboard, not for a finger.
    pub desk: bool,
    pub appeared: Tween,
    /// It is on its way out.
    pub goes: Option<Tween>,
}

impl Menu {
    /// Has it fade.
    pub fn leave(&mut self) {
        if self.goes.is_none() {
            self.goes = Some(self.look.tween(GOES));
        }
    }

    pub fn leaving(&self) -> bool {
        self.goes.is_some()
    }

    pub fn gone(&self) -> bool {
        self.goes.is_some_and(|goes| !goes.running(Instant::now()))
    }

    fn button(&self, choice: Choice, on: bool) -> Stateful<gpui::Div> {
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
            self.chooses(button, choice)
        } else {
            button
        };
        button.child(icon(glyph, px(20.), foreground))
    }

    fn row(&self, choice: Choice) -> Stateful<gpui::Div> {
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
        self.chooses(row, choice)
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

    fn chooses(&self, element: Stateful<gpui::Div>, choice: Choice) -> Stateful<gpui::Div> {
        let foreground = self.look.palette.foreground;
        let browser = self.browser.clone();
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
            .on_click(move |_, window, cx| {
                let _ = browser.update(cx, |browser, cx| {
                    // One that fades takes no other choice.
                    if browser.menu_up(cx) {
                        browser.close_menu(cx);
                        browser.choose(choice, window, cx);
                    }
                });
            })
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
                rows.push(self.row(choice).into_any_element());
            }
        }
        let buttons: Vec<_> = self
            .buttons
            .clone()
            .into_iter()
            .map(|(choice, on)| self.button(choice, on))
            .collect();
        let top = self.top - DROP * (1.0 - shown);
        let browser = self.browser.clone();
        let other = browser.clone();
        let face = modal_island(&self.look);
        let face = match browser.upgrade() {
            Some(browser) => browser.read(cx).glass(face, "menu", shown * (1.0 - left)),
            None => face,
        };
        div()
            .size_full()
            .font(self.font.clone())
            .text_size(px(15.))
            .occlude()
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                let _ = browser.update(cx, |browser, cx| browser.close_menu(cx));
            })
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                let _ = other.update(cx, |browser, cx| {
                    browser.click_under(event.position, window, cx);
                });
            })
            .child(
                face.absolute()
                    .top(px(top))
                    .map(|menu| match self.left {
                        Some(left) => menu.left(px(left)).min_w(px(196.)),
                        None => {
                            menu.right(px(INSET))
                                .min_w(px(if self.desk { 272. } else { 196. }))
                        }
                    })
                    .p(px(6.))
                    .flex()
                    .flex_col()
                    .opacity(shown * (1.0 - left))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .when(!buttons.is_empty(), |menu| {
                        menu.child(div().flex().justify_between().gap(px(4.)).children(buttons))
                    })
                    .children(rows),
            )
    }
}
