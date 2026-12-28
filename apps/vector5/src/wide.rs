//! What a large window has and a phone's has no room for: the tabs side by
//! side over the address, the buttons beside it, what a page asks at the
//! pointer, and the keys of a computer.

use std::time::{Duration, Instant};

use denial_look::mobile::{GROUP_HEIGHT, TOUCH};
use denial_look::{Appearance, INSET, Tween, ease_out_cubic, floating, lerp, lerp_rgb};
use denial_look_gpui::input::press_anywhere;
use denial_look_gpui::{Icon, color, icon, motion, say, solid};
use gpui::{
    Action, AnyElement, App, Bounds, BoxShadow, Context, Div, FileDropEvent, FontWeight, Hsla,
    IntoElement, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Path,
    PathBuilder, Pixels, ScrollEvent, SharedString, Stateful, Task, Window, canvas, div, point,
    prelude::*, px,
};

use crate::browser::{Browser, View};
use crate::engine::{List, Sharing};
use crate::hover::{Glow, spinner};
use crate::menu::Choice;
use crate::sites;
use crate::smooth::smooth;
use crate::strip::Place;
use crate::tabs::{Face, Tab};
use crate::windows::Windows;

/// The smallest window with these. A phone on its side is too low for them.
const WIDE: f32 = 760.0;
const HIGH: f32 = 600.0;
/// The row of tabs, and a tab, which stands on the row's lower end.
pub(crate) const STRIP: f32 = 44.0;
const TAB: f32 = 37.0;
/// The tabs' distance from the window's edge.
const EDGE: f32 = 12.0;
/// The button for one more tab, and the room around it.
const NEW: f32 = 30.0;
const NEW_GAP: f32 = 7.0;
/// A tab's cross, with the room at its end.
const CROSS: f32 = 24.0;
const CROSS_ZONE: f32 = CROSS + 8.0;
/// A tab's icon.
const FACE: f32 = 18.0;
/// The roundest corners a tab has.
const ROUNDEST: f32 = 11.0;
/// The row of the address and its buttons, for a pointer and for a finger, and
/// how large a pointer's buttons are.
const TOOLBAR: f32 = 50.0;
const CONTROL: f32 = 36.0;
/// Between two of them.
const GAP: f32 = 4.0;
/// The address is no wider, and so much wider while it is typed in.
const FIELD: f32 = 720.0;
const TYPED: f32 = 72.0;
/// How dark a page is while its address is changed over it.
const DIM: f32 = 0.32;
/// A list of rows is no wider, so that a row's ends stay near each other.
const COLUMN: f32 = 760.0;

/// How long the line of a page that loads takes to its last stand, how far
/// that is, and how long it takes to go once the page is there.
const LOADS: u64 = 9000;
const NEARLY: f32 = 0.9;
const LOADED: u64 = 420;

/// The line under the address while a page loads. Firefox does not say how far
/// it is: the line gets slower and waits before its end.
pub struct Load {
    tab: i64,
    began: Tween,
    /// Where it was as the page was there, and the way from there.
    ends: Option<(f32, Tween)>,
    /// Brings the next frame while it hardly moves.
    creeps: Task<()>,
}

impl Load {
    /// How far it is, and how clear.
    fn at(&self, now: Instant) -> (f32, f32) {
        let on = NEARLY * (1.0 - (1.0 - self.began.progress(now)).powi(7));
        match &self.ends {
            None => (on, 1.0),
            Some((from, ends)) => {
                let t = ends.progress(now);
                let to = ease_out_cubic((t * 2.0).min(1.0));
                (lerp(*from, 1.0, to), 1.0 - (t * 2.0 - 1.0).max(0.0))
            }
        }
    }
}

/// A line slower than this much of the window in `CREEPS` is drawn that often,
/// and not with every frame.
const HARDLY: f32 = 0.002;
const CREEPS: Duration = Duration::from_millis(33);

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
    Pip,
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
        ("ctrl-shift-]", Does::Pip),
        ("ctrl-shift-}", Does::Pip),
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

    /// A computer's window with room for these: what is in it is for a pointer.
    pub(crate) fn desk(&self) -> bool {
        self.wide && !self.phone
    }

    /// How large a button in the bar is.
    pub(crate) fn control(&self) -> f32 {
        if self.desk() { CONTROL } else { TOUCH }
    }

    fn toolbar(&self) -> f32 {
        if self.desk() { TOOLBAR } else { GROUP_HEIGHT }
    }

    /// How high the bar is, with the gap over a phone's.
    pub(crate) fn bar_height(&self) -> f32 {
        if self.wide && self.app.is_none() {
            STRIP + self.toolbar()
        } else {
            INSET + GROUP_HEIGHT
        }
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
        // An app has one page, of one size.
        let apps = matches!(
            key.0,
            Does::Choice(Choice::Reload | Choice::Find | Choice::Back | Choice::Forward)
                | Does::CloseTab
                | Does::Fullscreen
        );
        if self.app.is_some() && !apps {
            return;
        }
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
            Does::Pip => {
                if !self.phone
                    && let Some(engine) = self.engine.as_ref().filter(|_| on_page)
                {
                    engine.pip(self.current);
                }
            }
        }
    }

    /// Goes to a tab without the zoom from its card.
    pub(crate) fn switch(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.close_extension_popup();
        let screen = self.has_screen_tabs() && matches!(self.view, View::Settings | View::List);
        if self.current == id && (self.view == View::Page || screen) {
            return;
        }
        self.ask_picture();
        let old = self.hero.take().and_then(|hero| hero.picture);
        self.release_image(old, Some(window), cx);
        self.select(id, window, cx);
    }

    /// Moves what moves in the bar on to this frame.
    pub(crate) fn advance_header(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.app.is_some() {
            self.load = None;
            return;
        }
        if !self.wide {
            return self.advance_load(window, cx);
        }
        let now = Instant::now();
        let room = self.across - 2.0 * EDGE - NEW - NEW_GAP;
        let look = &self.look;
        let mut moving = self
            .strip
            .advance(&self.tabs, self.current, room, look, now);

        let typed = if self.view == View::Home && self.searching {
            1.0
        } else {
            0.0
        };
        if self.typed.target() != typed {
            self.typed.set_target(typed, now);
        }
        self.typed.advance(now);
        moving |= !self.typed.at_rest();
        motion::drive(window, moving);
        self.advance_load(window, cx);
    }

    /// Moves on what says that the page loads.
    fn advance_load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let loading = self
            .current_tab()
            .is_some_and(|tab| tab.loading && !tab.at_home);
        let same = self
            .load
            .as_ref()
            .is_some_and(|load| load.tab == self.current);
        match &mut self.load {
            Some(load) if same => {
                if loading && load.ends.is_some() {
                    self.load = None;
                } else if !loading && load.ends.is_none() {
                    load.ends = Some((load.at(now).0, self.look.tween(LOADED)));
                }
            }
            _ => self.load = None,
        }
        if loading && self.load.is_none() {
            self.load = Some(Load {
                tab: self.current,
                began: self.look.tween(LOADS),
                ends: None,
                creeps: Task::ready(()),
            });
        }
        if let Some(load) = &mut self.load {
            match &load.ends {
                None if !load.began.running(now) => {}
                None if load.at(now + CREEPS).0 - load.at(now).0 < HARDLY => {
                    load.creeps = cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(CREEPS).await;
                        let _ = this.update(cx, |_, cx| cx.notify());
                    });
                }
                Some((_, ends)) if !ends.running(now) => self.load = None,
                _ => motion::drive(window, true),
            }
        }
    }

    /// What the row of tabs is on: in dark the window's own backing, as deep as
    /// the theme has it, and glass where something scrolls behind it.
    fn ground(&self, over_content: bool) -> Hsla {
        let palette = &self.look.palette;
        match self.look.appearance {
            Appearance::Dark if over_content => color(palette.glass, palette.group_floor),
            Appearance::Dark => gpui::transparent_black(),
            // The light backing lets much of the desktop through: names on it
            // are read over a dark wallpaper too.
            Appearance::Light => color(lerp_rgb(palette.glass, palette.foreground, 0.14), 0.72),
        }
    }

    /// The row of the address and the tab on screen, which is part of it: a
    /// little light on the backing, of no color of its own.
    fn lit(&self) -> Hsla {
        let palette = &self.look.palette;
        match self.look.appearance {
            Appearance::Dark => color(palette.foreground, 0.13),
            Appearance::Light => color(palette.raised, 0.86),
        }
    }

    /// What the address is in.
    fn well(&self) -> Hsla {
        let palette = &self.look.palette;
        match self.look.appearance {
            Appearance::Dark => color(palette.glass, 0.42 + 0.2 * self.typed.value()),
            Appearance::Light => color(palette.foreground, 0.08 - 0.05 * self.typed.value()),
        }
    }

    fn tab_radius(&self) -> f32 {
        f32::from(self.control_radius()).min(ROUNDEST)
    }

    /// The bar of a wide window, from edge to edge: the tabs, and `row` under
    /// them.
    pub(crate) fn header(&self, row: Div, over_content: bool, cx: &mut Context<Self>) -> Div {
        let top = self.status_top;
        let (lit, round) = (self.lit(), self.tab_radius());
        // As much of it as is not scrolled out of the row.
        let light = self.strip.light().and_then(|(left, across)| {
            let left = left - self.strip.scrolled();
            let (from, to) = (left.max(0.0), (left + across).min(self.strip.room()));
            (to - from > 2.0 * round).then_some((from + EDGE, to + EDGE))
        });
        let shape = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let scale = window.scale_factor();
                let line = f32::from(bounds.top()) + top + STRIP;
                let line = (line * scale).round() / scale;
                match lit_shape(bounds, light, line, round) {
                    Ok(path) => window.paint_path(path, lit),
                    Err(error) => eprintln!("vector5: the bar: {error}"),
                }
            },
        );
        let ground = div()
            .absolute()
            .inset_0()
            .bg(self.ground(over_content))
            .when(over_content, |ground| {
                ground.backdrop_blur(px(floating::BACKDROP_BLUR))
            });
        div()
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(top + self.bar_height()))
            .child(ground)
            .child(shape.absolute().inset_0())
            .child(self.tab_strip(cx))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(self.toolbar()))
                    .child(row),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(1.))
                    .bg(color(self.look.palette.foreground, 0.09)),
            )
            .children(self.load_line())
    }

    /// The address on a phone fills up while its page loads.
    pub(crate) fn load_fill(&self) -> Option<Div> {
        let (at, clear) = self.load.as_ref()?.at(Instant::now());
        let accent = self.look.accent_text;
        Some(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(gpui::relative(at))
                .rounded(self.control_radius())
                .opacity(clear)
                .bg(gpui::linear_gradient(
                    90.,
                    gpui::linear_color_stop(color(accent, 0.08), 0.),
                    gpui::linear_color_stop(color(accent, 0.30), 1.),
                )),
        )
    }

    fn load_line(&self) -> Option<Div> {
        let shown = self.view == View::Page || self.view == View::Home;
        let (at, clear) = self.load.as_ref().filter(|_| shown)?.at(Instant::now());
        let accent = self.look.accent_text;
        Some(
            div()
                .absolute()
                .left_0()
                .bottom_0()
                .h(px(3.))
                .w(gpui::relative(at))
                .rounded_r(px(2.))
                .opacity(clear)
                .bg(gpui::linear_gradient(
                    90.,
                    gpui::linear_color_stop(color(accent, 0.5), 0.),
                    gpui::linear_color_stop(solid(accent), 1.),
                )),
        )
    }

    /// The tabs side by side, and a button for one more.
    fn tab_strip(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let strip = &self.strip;
        let dragged = strip.dragged();
        let is_dragged = |place: &&Place| dragged == Some(place.id);
        // The one that is dragged is over the others.
        let there = strip.places.iter().filter(|place| !is_dragged(place));
        let there = there.chain(strip.places.iter().filter(is_dragged));
        let mut tabs: Vec<_> = strip
            .leaving
            .iter()
            .map(|place| self.strip_tab(place, false, cx))
            .collect();
        tabs.extend(there.map(|place| self.strip_tab(place, true, cx)));
        div()
            .id("tabs")
            .absolute()
            .top(px(self.status_top))
            .left_0()
            .right_0()
            .h(px(STRIP))
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                if !on && this.strip.let_go() {
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let delta = event.delta.pixel_delta(px(40.));
                let by = if delta.x.abs() > delta.y.abs() {
                    delta.x
                } else {
                    delta.y
                };
                this.strip.scroll_by(-f32::from(by));
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if event.click_count == 2 {
                        this.open_new_tab(window, cx);
                    }
                }),
            )
            .child(
                div()
                    .absolute()
                    .left(px(EDGE))
                    .bottom_0()
                    .w(px(strip.room()))
                    .h(px(TAB))
                    .overflow_hidden()
                    .children(tabs),
            )
            .child(
                self.press("strip-new", cx, |this, window, cx| {
                    this.open_new_tab(window, cx)
                })
                .size(px(NEW))
                .absolute()
                .left(px(EDGE + strip.end() + NEW_GAP))
                .bottom(px((TAB - NEW) / 2.0))
                .child(icon(
                    Icon::Plus,
                    px(18.),
                    solid(self.look.palette.foreground),
                )),
            )
            .children((strip.dragging() || Windows::carrying(cx)).then(|| Self::watch_drag(cx)))
    }

    fn open_new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.strip.let_go();
        self.hero = None;
        self.new_tab(false, window, cx);
    }

    /// Follows the pointer that holds a tab wherever it goes.
    fn watch_drag(cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let browser = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let (dropping, ending) = (browser.clone(), browser.clone());
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase.capture() {
                        let _ = browser.update(cx, |this, cx| this.drag_tab(event, window, cx));
                    }
                });
                // The system's drag, which `carry` starts.
                window.on_mouse_event(move |event: &FileDropEvent, phase, window, cx| {
                    if !phase.capture() {
                        return;
                    }
                    let _ = ending.update(cx, |this, cx| match event {
                        FileDropEvent::Exited => this.carry_off(window, cx),
                        FileDropEvent::Ended => this.end_carry(window, cx),
                        _ => {}
                    });
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() {
                        let _ = dropping.update(cx, |this, cx| {
                            this.strip.drop();
                            cx.notify();
                        });
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    fn drag_tab(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        let y = y - self.status_top;
        // How far from the row the pointer is.
        let off = (-y).max(y - STRIP).max(-x).max(x - self.across);
        if event.pressed_button != Some(MouseButton::Left) {
            self.strip.drop();
        } else if Windows::carries_other(window, cx) {
            if off <= 0.0 {
                self.take_over(x - EDGE, window, cx);
            }
        } else if self.tab_is_away() {
            if off <= 0.0 {
                self.put_back(x - EDGE, window, cx);
            }
        } else if self.carry(off, window, cx) {
            // It is out of the row.
        } else if let Some((id, to)) = self.strip.drag(x - EDGE)
            && let Some(from) = self.tabs.iter().position(|tab| tab.id == id)
            && from != to
        {
            let tab = self.tabs.remove(from);
            self.tabs.insert(to, tab);
            self.save_soon(cx);
        }
        cx.notify();
    }

    fn strip_tab(&self, place: &Place, there: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = place.id;
        let (left, across) = (place.left(), place.width());
        let (lit_left, lit_across) = self.strip.light().unwrap_or((f32::MIN, 0.0));
        // How much of it the light is under.
        let over = (left + across).min(lit_left + lit_across) - left.max(lit_left);
        let near = (over / across.max(1.0)).clamp(0.0, 1.0);
        // The line between it and the next is not where the light is.
        let end = left + across;
        // What a dragged tab is over does not show through it.
        let covered = match self.strip.dragged() {
            Some(dragged) if dragged != id => (1.0 - 2.5 * near).max(0.0),
            _ => 1.0,
        };
        let off = (lit_left - end).max(end - lit_left - lit_across);
        let line = 0.2 * ((off - 2.0) / 14.0).clamp(0.0, 1.0);
        let palette = &self.look.palette;
        let text = lerp_rgb(palette.secondary, palette.foreground, near);
        let desk = self.desk();
        let current = self.current == id;
        let mut corners = gpui::CornersRefinement::default();
        let round = gpui::AbsoluteLength::from(px((self.tab_radius() - 2.0).max(3.0)));
        for corner in [
            &mut corners.top_left,
            &mut corners.top_right,
            &mut corners.bottom_left,
            &mut corners.bottom_right,
        ] {
            *corner = Some(round);
        }
        let glow = Glow::new(self.look.clone(), corners);
        let cross = self
            .press(("strip-close", id as u64), cx, move |this, window, cx| {
                this.strip.hold();
                this.close_tab(id, window, cx)
            })
            .size(px(CROSS))
            .rounded_full()
            .child(icon(Icon::Close, px(14.), solid(text)));
        // On a finger's screen all have it: nothing hovers there.
        let cross = if near > 0.5 || !desk {
            cross
        } else {
            cross
                .invisible()
                .group_hover("strip-tab", |style| style.visible())
        };
        div()
            .id(("strip", id as u64))
            .group("strip-tab")
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(left - self.strip.scrolled()))
            .w(px(across))
            .overflow_hidden()
            .opacity((across / 90.0).min(1.0) * covered)
            .when(desk && !current, |tab| {
                tab.child(
                    div()
                        .absolute()
                        .top(px(3.))
                        .bottom(px(5.))
                        .left(px(3.))
                        .right(px(3.))
                        .child(glow),
                )
            })
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .pl(px(12.))
                    .pr(px(CROSS_ZONE - CROSS))
                    .child(if let Some(sharing) = place.face.sharing {
                        icon(sharing.face().1, px(FACE), solid(self.look.accent_text))
                            .into_any_element()
                    } else if place.face.loading {
                        div()
                            .flex_none()
                            .size(px(FACE))
                            .child(spinner(px(FACE), solid(self.look.accent_text)))
                            .into_any_element()
                    } else {
                        self.face(&place.face, FACE).into_any_element()
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(14.))
                            .text_color(solid(text))
                            .child(place.face.name.clone()),
                    )
                    .children(place.face.pip.then(|| {
                        icon(
                            Icon::PictureInPicture,
                            px(14.),
                            solid(self.look.accent_text),
                        )
                    }))
                    .child(cross),
            )
            .child(
                div()
                    .absolute()
                    .right_0()
                    .top(px(10.))
                    .bottom(px(11.))
                    .w(px(1.))
                    .bg(color(palette.foreground, line)),
            )
            .when(there, |tab| {
                tab.on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _, window, cx| {
                        this.strip.hold();
                        this.close_tab(id, window, cx)
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.open_tab_menu(id, f32::from(event.position.x), cx);
                    }),
                )
                .map(|tab| {
                    if !desk {
                        // A finger that goes on scrolls.
                        return tab.on_click(
                            cx.listener(move |this, _, window, cx| this.switch(id, window, cx)),
                        );
                    }
                    tab.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let x = f32::from(event.position.x) - EDGE;
                            if x + this.strip.scrolled() > end - CROSS_ZONE {
                                return;
                            }
                            this.switch(id, window, cx);
                            this.strip.take(id, x);
                            this.carried = None;
                            cx.notify();
                        }),
                    )
                })
            })
    }

    /// A tab's icon: its site's, or the first letter of one without.
    pub(crate) fn face(&self, face: &Face, side: f32) -> Div {
        let radius = self.control_radius().min(px(side / 3.0));
        let tile = div()
            .flex_none()
            .size(px(side))
            .flex()
            .items_center()
            .justify_center()
            .rounded(radius);
        if face.at_home || face.private {
            let glyph = match face.screen {
                Some(screen) => screen.choice().face().1,
                None if face.private => Icon::Private,
                None => Icon::Home,
            };
            return tile.child(icon(
                glyph,
                px((side - 4.0).max(16.0)),
                solid(self.look.palette.secondary),
            ));
        }
        if let Some(own) = &face.icon {
            return tile.child(smooth(own, side, radius));
        }
        if let Some(site) = sites::icon_at(&self.sites, &face.host) {
            let inner = if site.inset { side * 0.73 } else { side };
            return tile
                .bg(gpui::white())
                .child(smooth(&site.image, inner, radius));
        }
        let letter: String = face.host.chars().take(1).collect();
        tile.bg(color(self.look.palette.foreground, 0.16))
            .text_size(px(side * 0.55))
            .font_weight(FontWeight::SEMIBOLD)
            .child(SharedString::from(letter.to_uppercase()))
    }

    /// The buttons, and the address in the middle between them.
    pub(crate) fn address_row(&self, view: View, tab: &Tab, cx: &mut Context<Self>) -> Div {
        let middle = self.address(view, tab, cx).into_any_element();
        self.toolbar_row(self.page_buttons(view, cx), middle, cx)
    }

    fn toolbar_row(
        &self,
        buttons: Vec<Stateful<Div>>,
        middle: AnyElement,
        cx: &mut Context<Self>,
    ) -> Div {
        let desk = self.desk();
        let side = 3.0 * self.control() + 2.0 * GAP;
        let end = div()
            .flex_none()
            .flex()
            .justify_end()
            .gap(px(GAP))
            .when(desk, |end| {
                end.w(px(side))
                    .child(
                        self.button("extensions", Icon::Extension, cx, |this, _, _| {
                            this.open_brief(List::Extensions)
                        }),
                    )
                    .child(self.button("downloads", Icon::Update, cx, |this, _, _| {
                        this.open_brief(List::Downloads)
                    }))
            })
            .when(!desk, |end| end.child(self.tabs_button(cx)))
            .child(self.menu_button(cx));
        div()
            .size_full()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(8.))
            .child(
                div()
                    .flex_none()
                    .w(px(side))
                    .flex()
                    .gap(px(GAP))
                    .children(buttons),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .justify_center()
                    .child(middle),
            )
            .child(end)
    }

    /// The same for a tab with the settings or a list: no page's buttons, and
    /// the search in the list.
    pub(crate) fn screen_row(
        &self,
        view: View,
        row: Div,
        field: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        let search = self.listed.as_ref().filter(|_| view == View::List);
        let middle = match search.map(|listed| listed.search.clone()) {
            Some(search) => {
                let secondary = solid(self.look.palette.secondary);
                let field = press_anywhere(field, &search).id("list-search");
                field
                    .when(self.desk(), |field| {
                        self.hovers(field.flex_none().w_full().max_w(px(FIELD)))
                    })
                    .child(icon(Icon::Search, px(18.), secondary))
                    .child(div().flex_1().min_w_0().child(search))
                    .into_any_element()
            }
            None => div()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(say("Settings"))
                .into_any_element(),
        };
        if self.wide {
            return self.toolbar_row(Vec::new(), middle, cx);
        }
        row.child(div().flex_1().min_w_0().flex().px(px(4.)).child(middle))
            .child(self.tabs_button(cx))
            .child(self.menu_button(cx))
    }

    /// How far the button of a list is from the window's right end.
    pub(crate) fn beside_menu(&self, list: List) -> f32 {
        let after = if list == List::Extensions { 2.0 } else { 1.0 };
        8.0 + after * (self.control() + GAP)
    }

    fn address(&self, view: View, tab: &Tab, cx: &mut Context<Self>) -> Stateful<Div> {
        let typed = self.typed.value().clamp(0.0, 1.0);
        let palette = &self.look.palette;
        let secondary = solid(palette.secondary);
        let edge = lerp_rgb(palette.foreground, self.look.accent_text, typed);
        let page = view == View::Page;
        let field = div()
            .id("address")
            .w_full()
            .when(self.desk(), |field| field.max_w(px(FIELD + TYPED * typed)))
            .h(px(self.control()))
            .flex()
            .items_center()
            .gap(px(9.))
            .pl(px(12.))
            .pr(px(4.))
            .rounded(self.control_radius())
            .bg(self.well())
            .border_1()
            .border_color(color(edge, lerp(0.13, 0.95, typed)))
            .when(typed > 0.0, |field| {
                field.shadow(vec![BoxShadow {
                    color: color(self.look.accent_text, 0.24 * typed),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(3.0 * typed),
                    inset: false,
                }])
            })
            .cursor_text()
            .map(|field| self.hovers(field));
        if !page {
            return press_anywhere(field, &self.search)
                .child(icon(Icon::Search, px(17.), secondary))
                .child(div().flex_1().min_w_0().child(self.search.clone()));
        }
        let kind = if tab.private {
            Icon::Private
        } else if tab.secure {
            Icon::Lock
        } else {
            Icon::Language
        };
        field
            .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx)))
            .pl(px(6.))
            .gap(px(3.))
            .child(
                self.press("site", cx, Self::show_site)
                    .size(px(28.))
                    .child(icon(kind, px(16.), secondary)),
            )
            .children(tab.sharing.map(|sharing| self.shares(sharing, cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .text_size(px(14.))
                    .child(
                        div()
                            .flex_none()
                            .max_w_full()
                            .truncate()
                            .child(tab.host.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(secondary)
                            .child(tab.path.clone()),
                    ),
            )
            .children((tab.zoomed || self.zoom_said.is_some()).then(|| self.zoomed(tab, cx)))
            .children(
                (!self.phone && (tab.pip || tab.pip_available)).then(|| self.pip_button(tab, cx)),
            )
            .child(self.star(tab, cx))
    }

    /// Shows what there is to know of the page's website, under the address.
    fn show_site(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = window.mouse_position().x;
        self.own_at = Some(point(at, px(self.page_top() + 2.0)));
        self.choose(Choice::Site, window, cx);
    }

    /// What the page gets of the device, in the address. A click shows how to
    /// take it back.
    fn shares(&self, sharing: Sharing, cx: &mut Context<Self>) -> Stateful<Div> {
        let (label, glyph) = sharing.face();
        let accent = self.look.accent_text;
        self.press("shares", cx, Self::show_site)
            .w_auto()
            .h(px(24.))
            .px(px(9.))
            .mr(px(5.))
            .gap(px(6.))
            .rounded(px(12.))
            .bg(color(accent, 0.16))
            .text_size(px(12.5))
            .text_color(solid(accent))
            .child(icon(glyph, px(14.), solid(accent)))
            .child(say(label))
    }

    /// How large the page is, in the address. A click makes it as it was.
    fn zoomed(&self, tab: &Tab, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = tab.id;
        let foreground = self.look.palette.foreground;
        div()
            .id("zoomed")
            .flex_none()
            .h(px(24.))
            .px(px(9.))
            .flex()
            .items_center()
            .rounded(px(12.))
            .bg(color(foreground, 0.12))
            .text_size(px(12.5))
            .text_color(solid(foreground))
            .cursor_pointer()
            .map(|pill| self.hovers(pill))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if let Some(engine) = &this.engine {
                    engine.zoom(id, 0);
                }
            }))
            .child(format!("{}%", tab.zoom))
    }

    /// How wide what comes up under the address is: as wide as that.
    pub(crate) fn under_address(&self) -> f32 {
        FIELD + TYPED
    }

    /// What lies on the page while its address is changed.
    pub(crate) fn page_dim(&self) -> Hsla {
        color(0x000000, DIM * self.typed.value().clamp(0.0, 1.0))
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
                    .size(px(self.control()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(
                        glyph,
                        px(20.),
                        color(self.look.palette.foreground, 0.3),
                    ))
            }
        })
        .collect()
    }

    /// The Picture-in-Picture toggle in the address, while a video is there or playing out.
    fn pip_button(&self, tab: &Tab, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = tab.id;
        let tint = if tab.pip {
            solid(self.look.accent_text)
        } else {
            solid(self.look.palette.secondary)
        };
        self.press("pip", cx, move |this, _, _| {
            if let Some(engine) = &this.engine {
                engine.pip(id);
            }
        })
        .size(px(28.))
        .child(icon(Icon::PictureInPicture, px(17.), tint))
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
        .size(px(28.))
        .child(icon(glyph, px(17.), tint))
    }
}

/// The row under `line`, and the tab on it from one end of `light` to the
/// other, in one shape: the tab's lower corners bend out into the row.
fn lit_shape(
    bounds: Bounds<Pixels>,
    light: Option<(f32, f32)>,
    line: f32,
    round: f32,
) -> gpui::Result<Path> {
    let at = |x: f32, y: f32| point(px(x), px(y));
    let (left, right) = (bounds.left().into(), bounds.right().into());
    let bottom = bounds.bottom().into();
    let mut path = PathBuilder::fill();
    path.move_to(at(left, bottom));
    path.line_to(at(left, line));
    if let Some((from, to)) = light {
        let (from, to, roof) = (left + from, left + to, line - TAB);
        path.line_to(at(from - round, line));
        path.curve_to(at(from, line - round), at(from, line));
        path.line_to(at(from, roof + round));
        path.curve_to(at(from + round, roof), at(from, roof));
        path.line_to(at(to - round, roof));
        path.curve_to(at(to, roof + round), at(to, roof));
        path.line_to(at(to, line - round));
        path.curve_to(at(to + round, line), at(to, line));
    }
    path.line_to(at(right, line));
    path.line_to(at(right, bottom));
    path.close();
    path.build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use denial_look::Look;
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn the_line_waits_for_the_page_and_then_goes() {
        let look = Look::from_settings(&json!({}));
        let now = Instant::now();
        let mut load = Load {
            tab: 1,
            began: look.tween(LOADS),
            ends: None,
            creeps: Task::ready(()),
        };
        let (soon, _) = load.at(now + Duration::from_millis(500));
        let (later, _) = load.at(now + Duration::from_secs(60));
        assert!(0.0 < soon && soon < later && later <= NEARLY);
        load.ends = Some((soon, look.tween(LOADED)));
        assert_eq!(load.at(now + Duration::from_secs(1)), (1.0, 0.0));
    }
}
