//! What a large window has and a phone's has no room for: the tabs side by
//! side over the address, the buttons beside it, what a page asks at the
//! pointer, and the keys of a computer.

use denial_look::mobile::TOUCH;
use denial_look::{HOVER_FILL, INSET, PRESSED_FILL};
use denial_look_gpui::{Icon, color, control_fill, icon, solid};
use gpui::{
    Action, App, Context, Div, IntoElement, KeyBinding, MouseButton, Stateful, Window, div,
    prelude::*, px,
};

use crate::browser::{Browser, View};
use crate::engine::List;
use crate::menu::Choice;
use crate::tabs::Tab;

/// The smallest window with these. A phone on its side is too low for them.
const WIDE: f32 = 760.0;
const HIGH: f32 = 600.0;
/// The row of tabs.
pub(crate) const STRIP: f32 = 42.0;
const TAB: f32 = 34.0;
/// A tab is no wider, and no narrower: those that do not fit are in the
/// overview.
const WIDEST: f32 = 220.0;
const NARROWEST: f32 = 44.0;
/// One this wide has its name and its cross.
const NAMED: f32 = 96.0;
/// A list of rows is no wider, so that a row's ends stay near each other.
const COLUMN: f32 = 760.0;

/// What a key does.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Does {
    Choice(Choice),
    CloseTab,
    /// To the tab after, or before.
    Turn(isize),
    /// To the tab at this place, or the last.
    Nth(usize),
    Address,
    Zoom(i32),
    Fullscreen,
}

#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = browser, no_json)]
pub struct Key(Does);

/// Firefox's own keys for these.
pub fn bind_keys(cx: &mut App) {
    let choices = [
        ("ctrl-t", Choice::NewTab),
        ("ctrl-shift-p", Choice::PrivateTab),
        ("ctrl-shift-n", Choice::PrivateTab),
        ("ctrl-shift-t", Choice::Reopen),
        ("ctrl-r", Choice::Reload),
        ("f5", Choice::Reload),
        ("alt-left", Choice::Back),
        ("alt-right", Choice::Forward),
        ("ctrl-[", Choice::Back),
        ("ctrl-]", Choice::Forward),
        ("ctrl-f", Choice::Find),
        ("ctrl-d", Choice::Star),
        ("ctrl-h", Choice::List(List::History)),
        ("ctrl-shift-o", Choice::List(List::Bookmarks)),
        ("ctrl-j", Choice::List(List::Downloads)),
        ("ctrl-shift-y", Choice::List(List::Downloads)),
        ("ctrl-shift-a", Choice::List(List::Extensions)),
        ("ctrl-,", Choice::Settings),
    ]
    .map(|(keys, choice)| (keys, Does::Choice(choice)));
    let others = [
        ("ctrl-w", Does::CloseTab),
        ("ctrl-f4", Does::CloseTab),
        ("ctrl-tab", Does::Turn(1)),
        ("ctrl-pagedown", Does::Turn(1)),
        ("ctrl-shift-tab", Does::Turn(-1)),
        ("ctrl-pageup", Does::Turn(-1)),
        ("ctrl-l", Does::Address),
        ("alt-d", Does::Address),
        ("f6", Does::Address),
        ("ctrl-=", Does::Zoom(1)),
        ("ctrl-+", Does::Zoom(1)),
        ("ctrl--", Does::Zoom(-1)),
        ("ctrl-0", Does::Zoom(0)),
        ("f11", Does::Fullscreen),
        ("ctrl-9", Does::Nth(usize::MAX)),
    ];
    let places = [
        "ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4", "ctrl-5", "ctrl-6", "ctrl-7", "ctrl-8",
    ];
    let places = places.into_iter().zip((0..).map(Does::Nth));
    cx.bind_keys(
        choices
            .into_iter()
            .chain(others)
            .chain(places)
            .map(|(keys, does)| KeyBinding::new(keys, Key(does), None)),
    );
}

impl Browser {
    pub(crate) fn is_wide(window: &Window) -> bool {
        let size = window.viewport_size();
        size.width >= px(WIDE) && size.height >= px(HIGH)
    }

    /// How much higher the bar is for the tabs in it.
    pub(crate) fn strip(&self) -> f32 {
        if self.wide { STRIP } else { 0.0 }
    }

    /// Puts a list of rows in the middle of a wide window.
    pub(crate) fn column(&self, list: impl IntoElement) -> Div {
        let column = div().size_full().child(list);
        if !self.wide {
            return column;
        }
        div()
            .size_full()
            .flex()
            .justify_center()
            .child(column.max_w(px(COLUMN)))
    }

    pub(crate) fn key(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        let on_page = self.view == View::Page;
        match key.0 {
            Does::Choice(Choice::Reload | Choice::Star | Choice::Find | Choice::Back)
                if !on_page => {}
            Does::Choice(choice) => {
                self.close_menu(cx);
                self.choose(choice, window, cx);
            }
            Does::CloseTab => {
                let empty = self.tabs.len() == 1 && self.tabs[0].url.is_empty();
                if empty {
                    self.close(cx);
                    return window.remove_window();
                }
                self.close_tab(self.current, window, cx);
            }
            Does::Turn(by) => {
                let Some(at) = self.tabs.iter().position(|tab| tab.id == self.current) else {
                    return;
                };
                let to = (at as isize + by).rem_euclid(self.tabs.len() as isize);
                self.switch(self.tabs[to as usize].id, window, cx);
            }
            Does::Nth(at) => {
                let tab = self.tabs.get(at);
                let last = || self.tabs.last().filter(|_| at == usize::MAX);
                if let Some(id) = tab.or_else(last).map(|tab| tab.id) {
                    self.switch(id, window, cx);
                }
            }
            Does::Address => self.edit(window, cx),
            Does::Zoom(by) => {
                if let Some(engine) = self.engine.as_ref().filter(|_| on_page) {
                    engine.zoom(self.current, by);
                }
            }
            Does::Fullscreen => window.toggle_fullscreen(),
        }
    }

    /// Goes to a tab without the zoom from its card.
    fn switch(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.current == id && self.view == View::Page {
            return;
        }
        self.ask_picture();
        let old = self.hero.take().and_then(|hero| hero.picture);
        self.release_image(old, Some(window), cx);
        self.select(id, window, cx);
    }

    /// The tabs side by side, and a button for one more.
    pub(crate) fn tab_strip(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let across = f32::from(window.viewport_size().width) - 2.0 * INSET - 2.0 * TAB;
        let fit = (across / NARROWEST).max(1.0) as usize;
        let count = self.tabs.len();
        let current = self.tabs.iter().position(|tab| tab.id == self.current);
        // Those around the current one, if not all fit.
        let first = current
            .unwrap_or(0)
            .saturating_sub(fit / 2)
            .min(count.saturating_sub(fit));
        let shown = &self.tabs[first..count.min(first + fit)];
        let named = across / shown.len().max(1) as f32 >= NAMED;
        let tabs: Vec<_> = shown
            .iter()
            .map(|tab| self.strip_tab(tab, named, cx))
            .collect();
        div()
            .h(px(STRIP))
            .flex()
            .items_end()
            .gap(px(2.))
            .px(px(4.))
            .children(tabs)
            .child(
                self.button("strip-new", Icon::Plus, cx, |this, window, cx| {
                    this.hero = None;
                    this.new_tab(false, window, cx)
                })
                .size(px(TAB)),
            )
    }

    fn strip_tab(&self, tab: &Tab, named: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = tab.id;
        let current = self.current == id;
        let foreground = self.look.palette.foreground;
        let secondary = solid(self.look.palette.secondary);
        div()
            .id(("strip", id as u64))
            .flex_1()
            .min_w_0()
            .max_w(px(WIDEST))
            .h(px(TAB))
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(8.))
            .overflow_hidden()
            .rounded(self.control_radius())
            .cursor_pointer()
            .map(|face| {
                if current {
                    face.bg(control_fill(&self.look))
                } else {
                    face.text_color(secondary)
                        .hover(move |style| style.bg(color(foreground, HOVER_FILL)))
                }
            })
            .active(move |style| style.bg(color(foreground, PRESSED_FILL)))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| this.close_tab(id, window, cx)),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.switch(id, window, cx)))
            .child(if tab.loading {
                div()
                    .size(px(22.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(Icon::Progress, px(16.), secondary))
            } else {
                self.tab_tile(tab)
            })
            .when(named, |face| {
                face.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.))
                        .child(tab.name()),
                )
                .child(
                    self.press(("strip-close", id as u64), cx, move |this, window, cx| {
                        this.close_tab(id, window, cx)
                    })
                    .size(px(26.))
                    .mr(px(4.))
                    .child(icon(Icon::Close, px(14.), secondary)),
                )
            })
    }

    /// Back, forward and reload, beside the address.
    pub(crate) fn page_buttons(&self, view: View, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let Some(tab) = self.current_tab() else {
            return Vec::new();
        };
        let page = view == View::Page;
        let opener = tab.opener.is_some_and(|opener| self.tab(opener).is_some());
        let forward = if tab.at_home {
            !tab.url.is_empty()
        } else {
            page && tab.can_go_forward
        };
        let reload = if tab.loading && page {
            (Icon::Close, Choice::Stop)
        } else {
            (Icon::Retry, Choice::Reload)
        };
        [
            (
                Icon::Back,
                Choice::Back,
                page && (tab.can_go_back || opener),
            ),
            (Icon::Chevron, Choice::Forward, forward),
            (reload.0, reload.1, page),
        ]
        .into_iter()
        .zip(["go-back", "go-forward", "go-again"])
        .map(|((glyph, choice, on), id)| {
            let foreground = solid(self.look.palette.foreground);
            if on {
                self.press(id, cx, move |this, window, cx| {
                    this.choose(choice, window, cx)
                })
                .child(icon(glyph, px(20.), foreground))
            } else {
                div()
                    .id(id)
                    .flex_none()
                    .size(px(TOUCH))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(
                        glyph,
                        px(20.),
                        color(self.look.palette.foreground, 0.35),
                    ))
            }
        })
        .collect()
    }

    /// The star in the address, for a bookmark.
    pub(crate) fn star(&self, tab: &Tab, cx: &mut Context<Self>) -> Stateful<Div> {
        let (glyph, tint) = if tab.starred {
            (Icon::Starred, solid(self.look.accent_text))
        } else {
            (Icon::Star, solid(self.look.palette.secondary))
        };
        self.press("star", cx, |this, window, cx| {
            this.choose(Choice::Star, window, cx)
        })
        .size(px(30.))
        .child(icon(glyph, px(18.), tint))
    }
}
