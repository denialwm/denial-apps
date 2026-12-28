//! The three-dot menu of a wide window, under the button. On a phone it is a
//! sheet (`tray`).

use std::rc::Rc;
use std::time::Instant;

use denial_look::mobile::TOUCH;
use denial_look::{HOVER_FILL, Look, PRESSED_FILL, Tween, ease_out_cubic};
use denial_look_gpui::{Icon, color, control_radius, icon, modal_island, motion, say, solid};
use gpui::{
    ClickEvent, Context, Font, FontWeight, MouseButton, SharedString, Stateful, WeakEntity, Window,
    div, prelude::*, px,
};

use crate::alive::Progress;
use crate::browser::Browser;
use crate::engine::{Entry, List};
use crate::lists::detail;
use crate::tabs::Screen;

/// How long it takes to appear, and how far it drops meanwhile.
pub const APPEAR: u64 = 140;
const DROP: f32 = 8.0;
/// How long it takes to go.
const GOES: u64 = 100;
/// A row for a pointer.
const ROW: f32 = 34.0;
/// How wide the rows of a list are.
const BRIEF: f32 = 340.0;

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
    /// What there is to know and to decide about the page's website.
    Site,
    Settings,
    /// From the first ones to all of them.
    All(List),
    /// The tab of this number gets a window of its own, or one more like it
    /// beside it, or is closed.
    TabToWindow(i64),
    DuplicateTab(i64),
    CloseTab(i64),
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
            Choice::Site => ("Website", Icon::Info),
            Choice::Settings => ("Settings", Icon::Settings),
            Choice::All(_) => ("Show all", Icon::List),
            Choice::TabToWindow(_) => ("Move to new window", Icon::Outgoing),
            Choice::DuplicateTab(_) => ("Duplicate tab", Icon::Copy),
            Choice::CloseTab(_) => ("Close tab", Icon::Close),
        }
    }

    /// Its keys, as a menu shows them (`wide::bind_keys`).
    fn keys(self) -> Option<&'static str> {
        Some(match self {
            Choice::NewTab => "Ctrl+T",
            Choice::PrivateTab => "Ctrl+Shift+P",
            Choice::Reopen => "Ctrl+Shift+T",
            Choice::List(list) | Choice::All(list) => match list {
                List::Bookmarks => "Ctrl+Shift+O",
                List::History => "Ctrl+H",
                List::Downloads => "Ctrl+J",
                List::Extensions => "Ctrl+Shift+A",
                List::Passwords => return None,
            },
            Choice::Find => "Ctrl+F",
            Choice::Settings => "Ctrl+,",
            Choice::CloseTab(_) => "Ctrl+W",
            _ => return None,
        })
    }
}

impl Screen {
    /// What opens it.
    pub fn choice(self) -> Choice {
        match self {
            Screen::Settings => Choice::Settings,
            Screen::List(list) => Choice::List(list),
        }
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
    /// The first rows of a list, over the choices.
    pub brief: Option<(List, Vec<Entry>)>,
    /// Where it starts, under the button.
    pub top: f32,
    /// Its left end.
    pub left: Option<f32>,
    /// How far it is from the window's right end, without that.
    pub right: f32,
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
        let (height, side) = if self.desk { (ROW, 16.) } else { (TOUCH, 20.) };
        let radius = if self.desk {
            px((self.look.group_radius() - 6.0).max(6.0))
        } else {
            control_radius(&self.look)
        };
        let row = div()
            .id(SharedString::from(label))
            .h(px(height))
            .flex()
            .items_center()
            .gap(px(if self.desk { 10. } else { 14. }))
            .pl(px(if self.desk { 10. } else { 12. }))
            .pr(px(if self.desk { 10. } else { 20. }))
            .rounded(radius)
            .text_color(foreground)
            .when(self.desk, |row| {
                row.text_size(px(13.5)).font_weight(FontWeight::MEDIUM)
            });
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

    /// The first rows of `list`, each to open or to be asked what to do with.
    fn brief(&self, list: List, rows: &[Entry]) -> gpui::AnyElement {
        let column = div().w(px(BRIEF)).flex().flex_col();
        if rows.is_empty() {
            let nothing = say(list.nothing());
            return column
                .p(px(12.))
                .text_size(px(14.))
                .text_color(solid(self.look.palette.secondary))
                .child(nothing)
                .into_any_element();
        }
        column
            .children(rows.iter().map(|one| self.entry(one)))
            .into_any_element()
    }

    fn entry(&self, one: &Entry) -> Stateful<gpui::Div> {
        let secondary = solid(self.look.palette.secondary);
        let runs = one.progress.is_some();
        let id = one.id;
        let has_more = one.end == Some(Icon::More);
        let button = one.end.map(|glyph| {
            let button = div()
                .id(("end", one.id as usize))
                .flex_none()
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(control_radius(&self.look));
            self.taps(button, one.id, true)
                .child(icon(glyph, px(18.), secondary))
        });
        let row = div()
            .id(("entry", one.id as usize))
            .h(px(if runs { 58. } else { 50. }))
            .flex()
            .items_center()
            .gap(px(12.))
            .pl(px(10.))
            .pr(px(6.))
            .rounded(px((self.look.group_radius() - 6.0).max(6.0)));
        let browser = self.browser.clone();
        self.taps(row, id, false)
            .when(has_more, |row| {
                row.on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_aux_click(move |event: &ClickEvent, _, cx| {
                        if let ClickEvent::Mouse(mouse) = event
                            && mouse.up.button == MouseButton::Right
                        {
                            cx.stop_propagation();
                            let pos = mouse.up.position;
                            let _ = browser.update(cx, |browser, cx| {
                                if browser.menu_up(cx) {
                                    browser.own_at = Some(pos);
                                    if let Some(engine) = &browser.engine {
                                        engine.brief_row(id, true);
                                    }
                                }
                            });
                        }
                    })
            })
            .children(one.face(20., secondary))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .text_size(px(13.5))
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(one.title.clone()),
                    )
                    .children((!one.detail.is_empty()).then(|| detail(&self.look, &one.detail)))
                    .children(one.progress.map(|at| Progress::new(self.look.clone(), at))),
            )
            .children(button)
    }

    /// Has Firefox do what a tap on a row does, or on its button (`end`).
    /// Keeps the popup open so the 3-dots menu or progress updates stay in
    /// place; launching or opening a page closes the popup when Firefox acts.
    fn taps(
        &self,
        element: Stateful<gpui::Div>,
        id: i64,
        end: bool,
    ) -> Stateful<gpui::Div> {
        self.presses(element, move |browser, event, _, _| {
            browser.own_at = Some(event.position());
            if let Some(engine) = &browser.engine {
                engine.brief_row(id, end);
            }
        })
    }

    fn chooses(&self, element: Stateful<gpui::Div>, choice: Choice) -> Stateful<gpui::Div> {
        self.presses(element, move |browser, _, window, cx| {
            browser.close_menu(cx);
            browser.choose(choice, window, cx);
        })
    }

    fn presses(
        &self,
        element: Stateful<gpui::Div>,
        does: impl Fn(&mut Browser, &ClickEvent, &mut Window, &mut Context<Browser>) + 'static,
    ) -> Stateful<gpui::Div> {
        let foreground = self.look.palette.foreground;
        let hover_bg = color(foreground, HOVER_FILL);
        let browser = self.browser.clone();
        element
            .cursor_pointer()
            .map(|element| {
                if self.desk {
                    element.hover(move |style| style.bg(hover_bg))
                } else {
                    element
                }
            })
            .active(move |style| style.bg(color(foreground, PRESSED_FILL)))
            .on_click(move |event, window, cx| {
                // A row's button is not the row.
                cx.stop_propagation();
                let _ = browser.update(cx, |browser, cx| {
                    // One that fades takes no other choice.
                    if browser.menu_up(cx) {
                        does(browser, event, window, cx);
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
        if let Some((list, first)) = &self.brief {
            rows.push(self.brief(*list, first));
        }
        for (index, group) in self.choices.clone().into_iter().enumerate() {
            if index > 0 || self.brief.is_some() {
                let line = color(
                    self.look.palette.separator,
                    self.look.palette.separator_alpha,
                );
                rows.push(
                    div()
                        .h(px(1.))
                        .my(px(4.))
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
                        Some(left) => menu.left(px(left.round())).min_w(px(196.)),
                        None => menu.right(px(self.right)).min_w(px(if self.desk {
                            272.
                        } else {
                            196.
                        })),
                    })
                    .p(px(5.))
                    .flex()
                    .flex_col()
                    .opacity(shown * (1.0 - left))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .when(!buttons.is_empty(), |menu| {
                        menu.child(div().flex().justify_between().gap(px(4.)).children(buttons))
                    })
                    .children(rows),
            )
    }
}
