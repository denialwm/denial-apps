//! The three-dot menu on a phone: a sheet that slides up over the page, and
//! down again under the finger. What it lies over shows through it, blurred
//! (`Browser::frosted`). A wide window has a menu under the button instead
//! (`menu`).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use denial_look::mobile::{TOUCH, bottom_inset};
use denial_look::{Look, PRESSED_FILL, Spring, Tween, decelerate, motion, springs, stagger};
use denial_look_gpui::{
    Icon, color, control_fill, control_radius, icon, modal_layer, modal_sheet, say, solid,
};
use gpui::{
    AnyElement, Bounds, Context, Div, FontWeight, Pixels, SharedString, Stateful, TouchDragEvent,
    TouchPhase, Window, canvas, div, prelude::*, px,
};

use crate::browser::Browser;
use crate::menu::Choice;
use crate::tabs_view;

const PAD: f32 = 16.0;
const GAP: f32 = 12.0;
/// A choice's square, and what is under it.
const TILE: f32 = 54.0;
const LABEL: f32 = 12.0;
const LINE: f32 = 15.0;
/// A window this wide has all of them side by side.
const ROOMY: f32 = 640.0;
/// How long the sheet moves before what is on it comes up, one by one.
const FIRST: u64 = 40;
/// Let go lower than this it goes, or when it is thrown down faster, in
/// heights a second.
const STAYS: f32 = 0.7;
/// How far a finger goes before it drags.
const SLOP: f32 = 8.0;
const THROWN: f32 = 1.2;

/// A finger that moves the sheet.
struct Held {
    at: Instant,
    /// Where it is on the screen.
    y: f32,
    /// It went far enough not to be a tap.
    drags: bool,
    /// In heights a second.
    speed: f32,
}

pub struct Tray {
    /// 0 is under the window's edge, 1 up.
    at: Spring,
    opened: Tween,
    leaving: bool,
    held: Option<Held>,
    /// How high it is, once it was laid out.
    height: Rc<Cell<f32>>,
    /// The page it is for: its tab, title and address.
    page: Option<(i64, SharedString, SharedString)>,
    /// Beside the title, and in a row under it, with whether each does
    /// anything now.
    beside: Vec<Choice>,
    buttons: Vec<(Choice, bool)>,
    tiles: Vec<Choice>,
    /// The page is a computer's, or none where that is no choice.
    desktop: Option<bool>,
    /// The page is of a website, and that can be an app.
    site: bool,
    add: bool,
    /// What the last closed tab was.
    closed: Option<SharedString>,
}

/// What `Tray::new` puts on it.
pub struct Offer {
    pub page: Option<(i64, SharedString, SharedString)>,
    pub beside: Vec<Choice>,
    pub buttons: Vec<(Choice, bool)>,
    pub tiles: Vec<Choice>,
    pub desktop: Option<bool>,
    pub site: bool,
    pub add: bool,
    pub closed: Option<SharedString>,
}

impl Tray {
    pub fn new(offer: Offer, look: &Look) -> Self {
        let mut at = look.spring(springs::SETTLE, 0.0);
        at.set_target(1.0, Instant::now());
        let steps = (offer.tiles.len() + 3) as u64;
        Self {
            at,
            opened: look.tween(FIRST + steps * motion::IN_STEP + motion::IN),
            leaving: false,
            held: None,
            height: Rc::new(Cell::new(600.0)),
            page: offer.page,
            beside: offer.beside,
            buttons: offer.buttons,
            tiles: offer.tiles,
            desktop: offer.desktop,
            site: offer.site,
            add: offer.add,
            closed: offer.closed,
        }
    }

    pub fn leave(&mut self) {
        self.leaving = true;
        self.held = None;
        self.at.set_target(0.0, Instant::now());
    }

    pub fn leaving(&self) -> bool {
        self.leaving
    }

    pub fn advance(&mut self, now: Instant) {
        self.at.advance(now);
    }

    pub fn moving(&self) -> bool {
        !self.at.at_rest() || self.opened.running(Instant::now())
    }

    /// The last of it is under the edge: what is left of a spring's way takes
    /// longer than anyone sees.
    pub fn gone(&self) -> bool {
        self.leaving && (self.at.at_rest() || self.at.value() < 0.004)
    }

    fn up(&self) -> f32 {
        self.at.value().clamp(0.0, 1.0)
    }

    /// How far item `index` of what is on it has come.
    fn come(&self, index: usize) -> f32 {
        let delay = stagger(FIRST, motion::IN_STEP, index);
        let own = self.opened.segment(delay, motion::IN);
        decelerate(own.progress(Instant::now()))
    }

    /// The finger is at `y` now.
    fn drag(&mut self, phase: TouchPhase, y: f32) {
        let now = Instant::now();
        match phase {
            TouchPhase::Started => {
                self.held = Some(Held {
                    at: now,
                    y,
                    drags: false,
                    speed: 0.0,
                });
            }
            TouchPhase::Moved => {
                let Some(held) = &mut self.held else {
                    return;
                };
                if !held.drags && (y - held.y).abs() < SLOP {
                    return;
                }
                // It starts from there, with no jump.
                let by = if held.drags { y - held.y } else { 0.0 };
                held.drags = true;
                held.y = y;
                let by = by / self.height.get().max(1.0);
                let took = (now - held.at).as_secs_f32().max(0.001);
                held.speed = held.speed * 0.3 + by / took * 0.7;
                held.at = now;
                self.at.jump((self.at.value() - by).clamp(0.0, 1.0));
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let Some(held) = self.held.take().filter(|held| held.drags) else {
                    return;
                };
                let falls = phase == TouchPhase::Ended
                    && (held.speed > THROWN || (self.at.value() < STAYS && held.speed > -THROWN));
                if falls {
                    self.leave();
                } else {
                    self.at.set_target(1.0, now);
                }
            }
        }
    }
}

impl Browser {
    pub(crate) fn tray_element(
        &self,
        tray: &Tray,
        through: Option<Bounds<Pixels>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let up = tray.up();
        let foreground = self.look.palette.foreground;
        // Each part comes up after the one over it.
        let part = |index: usize, element: Div| {
            let come = tray.come(index);
            element
                .relative()
                .top(px((1.0 - come) * motion::IN_RISE))
                .opacity(come)
        };
        let handle = div()
            .h(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(36.))
                    .h(px(4.))
                    .rounded_full()
                    .bg(color(foreground, 0.28)),
            );
        let page = tray.page.as_ref().map(|(tab, title, host)| {
            let row = div()
                .flex()
                .items_center()
                .gap(px(GAP))
                .children(
                    self.tab(*tab)
                        .map(|tab| self.face(&tab.face(), tabs_view::TILE)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(solid(self.look.palette.secondary))
                                .child(host.clone()),
                        ),
                )
                .children(tray.beside.iter().map(|&choice| {
                    let (_, glyph) = choice.face();
                    let tint = if choice == Choice::Unstar {
                        self.look.accent_text
                    } else {
                        foreground
                    };
                    self.tray_choice(choice, true, cx)
                        .size(px(TOUCH))
                        .bg(control_fill(&self.look))
                        .child(icon(glyph, px(20.), solid(tint)))
                }));
            part(0, row)
        });
        let buttons = tray.buttons.iter().any(|(_, on)| *on).then(|| {
            let row = div()
                .flex()
                .rounded(control_radius(&self.look))
                .bg(control_fill(&self.look))
                .children(tray.buttons.iter().map(|&(choice, on)| {
                    let (_, glyph) = choice.face();
                    let tint = color(foreground, if on { 1.0 } else { 0.35 });
                    self.tray_choice(choice, on, cx)
                        .flex_1()
                        .h(px(TOUCH))
                        .child(icon(glyph, px(20.), tint))
                }));
            part(1, row)
        });
        let columns = if f32::from(window.viewport_size().width) >= ROOMY {
            tray.tiles.len()
        } else {
            4
        };
        let tiles = tray.tiles.iter().enumerate().map(|(index, &choice)| {
            let (label, glyph) = choice.face();
            // The first is what the menu is opened for most.
            let (fill, tint) = if index == 0 {
                (solid(self.look.accent), solid(self.look.on_accent))
            } else {
                (control_fill(&self.look), solid(foreground))
            };
            let tile = div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.))
                .child(
                    self.tray_choice(choice, true, cx)
                        .size(px(TILE))
                        .bg(fill)
                        .child(icon(glyph, px(22.), tint)),
                )
                .child(
                    div()
                        .w_full()
                        .text_center()
                        .truncate()
                        .text_size(px(LABEL))
                        .line_height(px(LINE))
                        .child(say(label)),
                );
            part(2 + index, tile)
        });
        let grid = div()
            .grid()
            .grid_cols(columns as u16)
            .gap_y(px(GAP))
            .children(tiles);
        let last = 2 + tray.tiles.len();
        let mut line =
            |choice: Choice, glyph, label: &'static str, detail: Option<SharedString>| {
                self.tray_choice(choice, true, cx)
                    .w_full()
                    .h(px(TOUCH + 4.0))
                    .justify_start()
                    .gap(px(GAP))
                    .px(px(14.))
                    .bg(control_fill(&self.look))
                    .child(icon(glyph, px(20.), solid(foreground)))
                    .child(div().flex_none().child(say(label)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_right()
                            .text_size(px(12.))
                            .text_color(solid(self.look.palette.secondary))
                            .children(detail),
                    )
            };
        let desktop = tray.desktop.map(|on| {
            let choice = if on {
                Choice::PhoneSite
            } else {
                Choice::DesktopSite
            };
            // The switch says which it is: its name stays.
            let row = line(choice, Icon::Computer, "Desktop site", None).child(self.toggle(on));
            part(last, div().child(row))
        });
        let site = tray.site.then(|| {
            let (label, glyph) = Choice::Site.face();
            let row = line(
                Choice::Site,
                glyph,
                label,
                Some(say("Security, permissions")),
            );
            part(last, div().child(row))
        });
        let add = tray.add.then(|| {
            let (label, glyph) = Choice::AddToHome.face();
            let row = line(Choice::AddToHome, glyph, label, None);
            part(last, div().child(row))
        });
        let closed = tray.closed.clone().map(|name| {
            let row = line(Choice::Reopen, Icon::Retry, "Reopen closed tab", Some(name));
            part(last, div().child(row))
        });
        let mut face = modal_sheet(&self.look);
        if let Some(place) = through {
            face = self.frosted(face, place);
        }
        let height = tray.height.clone();
        let measured = canvas(
            move |bounds, _, _| height.set(bounds.size.height.into()),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        let face = face
            .id("tray")
            .relative()
            .top(px((1.0 - up) * tray.height.get()))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(measured)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .gap(px(GAP))
                    .px(px(PAD))
                    .pb(px(bottom_inset(0.0)))
                    .child(handle)
                    .children(page)
                    .children(buttons)
                    .child(grid)
                    .children(desktop)
                    .children(site)
                    .children(add)
                    .children(closed),
            );
        modal_layer(motion::DIM_ALPHA * up)
            .id("menu-layer")
            .flex()
            .flex_col()
            .justify_end()
            .on_click(cx.listener(|this, _, _, cx| this.close_tray(cx)))
            // A drag, not a scroll: that would go on after a throw, and take
            // the next tap for a finger that stops it.
            .child(
                canvas(|_, _, _| {}, {
                    let browser = cx.entity().downgrade();
                    move |_, _, window, _| {
                        window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                            let ours = phase.bubble()
                                && browser
                                    .update(cx, |view, cx| view.drag_tray(event, cx))
                                    .unwrap_or(false);
                            if ours && event.phase == TouchPhase::Started {
                                window.prevent_default();
                            }
                        });
                    }
                })
                .absolute()
                .inset_0(),
            )
            .child(face)
            .into_any_element()
    }

    /// What of the menu a tap takes, which goes then.
    fn tray_choice(&self, choice: Choice, on: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let pressed = color(self.look.palette.foreground, PRESSED_FILL);
        let (label, _) = choice.face();
        div()
            .id(label)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(control_radius(&self.look))
            .when(on, |element| {
                element
                    .cursor_pointer()
                    .active(move |style| style.bg(pressed))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        let Some(tray) = this.tray.as_mut().filter(|tray| !tray.leaving) else {
                            return;
                        };
                        if let Some(desktop) = &mut tray.desktop
                            && matches!(choice, Choice::DesktopSite | Choice::PhoneSite)
                        {
                            *desktop = choice == Choice::DesktopSite;
                        }
                        tray.leave();
                        this.choose(choice, window, cx);
                        cx.notify();
                    }))
            })
    }

    /// Whether the finger is the menu's.
    fn drag_tray(&mut self, event: &TouchDragEvent, cx: &mut Context<Self>) -> bool {
        let Some(tray) = self.tray.as_mut().filter(|tray| !tray.leaving) else {
            return false;
        };
        tray.drag(event.phase, event.position.y.into());
        cx.notify();
        true
    }

    pub(crate) fn close_tray(&mut self, cx: &mut Context<Self>) {
        if let Some(tray) = &mut self.tray {
            tray.leave();
            cx.notify();
        }
    }
}
