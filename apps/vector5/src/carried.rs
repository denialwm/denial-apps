//! A tab that is dragged out of a wide window's row: the pointer carries a
//! picture of it, as in Chromium. Over the row of this window or another one it
//! is a tab there, page and all, and anywhere else a window of its own opens for
//! it.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{Context, DragImage, RenderImage, Window, point, px, size};

use crate::browser::Browser;
use crate::preview;
use crate::tabs::Tab;
use crate::windows::Windows;

/// The picture: the tab over the top of its page, as high as this at most.
pub const ACROSS: f32 = 240.0;
pub const HEAD: f32 = 37.0;
pub const HIGH: f32 = 187.0;
pub const RADIUS: f32 = 11.0;

/// What other programs are told it is, which none of them takes.
const KIND: &str = "application/x-vector5-tab";
/// It leaves the row once the pointer is this far from it.
const LEAVES_FROM: f32 = 18.0;

/// What the pointer has of a tab it dragged to the edge of the row. The window
/// that has the tab's page has this too, and so hears of the page.
pub struct Carried {
    id: i64,
    /// Where on the tab the pointer took it.
    grip: f32,
    /// It is off the row.
    away: bool,
    /// The tab then, unless it is the window's only one, which stays.
    out: Option<Tab>,
    picture: Option<Arc<RenderImage>>,
}

impl Carried {
    pub(crate) fn tab_out(&mut self) -> Option<&mut Tab> {
        self.out.as_mut()
    }

    fn show(&self, window: &Window) {
        let picture = self.picture.as_ref().filter(|_| self.away);
        window.set_item_drag_image(picture.map(|picture| {
            let sides = picture.size(0);
            let high = ACROSS * sides.height.0 as f32 / sides.width.0 as f32;
            DragImage {
                image: picture.clone(),
                size: size(px(ACROSS), px(high)),
                grip: point(px(self.grip.min(ACROSS)), px(HEAD / 2.0)),
            }
        }));
    }
}

/// A tab on its way from one window to another.
struct Given {
    tab: Tab,
    /// The window it leaves, as Firefox knows it.
    from: String,
    carried: Carried,
}

impl Browser {
    /// Whether the pointer has a tab of this window off the row.
    pub(crate) fn tab_is_away(&self) -> bool {
        self.carried.as_ref().is_some_and(|carried| carried.away)
    }

    /// The pointer has the tab of the row it took `off` the row by so much.
    /// True once it left with it.
    pub(crate) fn carry(&mut self, off: f32, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((id, grip)) = self.strip.held() else {
            return false;
        };
        let carrying = Windows::carrying(cx);
        if !carrying && self.carried.as_ref().is_none_or(|carried| carried.id != id) {
            if off <= 0.0 && self.strip.dragged().is_none() {
                return false;
            }
            // Its picture is there by the time it leaves.
            if let (Some(engine), Some(tab)) = (&self.engine, self.tab(id)) {
                engine.draw_carried(tab, &self.look, &self.font.family, window.scale_factor());
            }
            self.carried = Some(Carried {
                id,
                grip,
                away: false,
                out: None,
                picture: None,
            });
        }
        if off < LEAVES_FROM {
            return false;
        }
        let only = self.tabs.len() == 1;
        if !carrying {
            if only && Windows::only_one(cx) {
                // There is no row to put it in: the window goes along.
                self.strip.drop();
                self.carried = None;
                window.start_window_move();
                return true;
            }
            if !window.start_item_drag(KIND) {
                return false;
            }
            Windows::start_carry(window, cx);
        }
        self.strip.drop();
        let out = if only {
            None
        } else {
            self.lift_tab(id, window, cx)
        };
        if let Some(carried) = &mut self.carried {
            carried.away = true;
            carried.out = out;
            carried.show(window);
        }
        true
    }

    /// The pointer left the window, and may have been over the row until then.
    pub(crate) fn carry_off(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if Windows::carrying(cx) && self.carry(f32::MAX, window, cx) {
            cx.notify();
        }
    }

    /// The pointer is over the row again with the tab, at `x` on it.
    pub(crate) fn put_back(&mut self, x: f32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(carried) = &mut self.carried else {
            return;
        };
        carried.away = false;
        carried.show(window);
        self.strip.resume(carried.id, carried.grip, x);
        if let Some(tab) = carried.out.take() {
            let (id, at) = (tab.id, self.strip.place_at(x));
            self.insert_tab(at, tab, cx);
            self.select(id, window, cx);
        }
    }

    /// The pointer came over the row, at `x` on it, with a tab of another
    /// window. It is one of this window's from here on.
    pub(crate) fn take_over(&mut self, x: f32, window: &mut Window, cx: &mut Context<Self>) {
        if self.app.is_some() || self.engine.is_none() {
            return;
        }
        let given = Windows::carrier(cx).and_then(|carrier| {
            let given = carrier.update(cx, |browser, window, cx| browser.give(window, cx));
            given.ok().flatten()
        });
        let Some(Given {
            mut tab,
            from,
            mut carried,
        }) = given
        else {
            return;
        };
        if Windows::refilled(window, cx) {
            // It is back, and the empty one that took its place goes.
            self.tabs.clear();
        }
        let id = self.next_id();
        let old = std::mem::replace(&mut tab.id, id);
        tab.opener = None;
        if let Some(engine) = &self.engine
            && tab.live
        {
            engine.adopt(&tab, &from, old);
        }
        carried.id = id;
        carried.away = false;
        carried.show(window);
        self.strip.resume(id, carried.grip, x);
        self.carried = Some(carried);
        Windows::carried_by(window, cx);
        self.insert_tab(self.strip.place_at(x), tab, cx);
        self.select(id, window, cx);
    }

    /// Gives the tab the pointer has off the row to another window.
    fn give(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Given> {
        let from = self.engine.as_ref()?.name().to_owned();
        let mut carried = self.carried.take()?;
        let id = carried.id;
        let tab = match carried.out.take() {
            Some(tab) => tab,
            None => {
                self.tab(id)?;
                if self.tabs.len() == 1 {
                    // Until the drag is over, for which this window is needed.
                    self.add_tab();
                    self.select(self.current, window, cx);
                    Windows::emptied(cx);
                }
                self.lift_tab(id, window, cx)?
            }
        };
        self.strip.drop();
        // What it asked is turned away as it goes.
        self.asks.retain(|ask| ask.tab != Some(id));
        cx.notify();
        Some(Given { tab, from, carried })
    }

    /// Takes the picture Firefox made.
    pub(crate) fn take_carried(
        &mut self,
        id: i64,
        path: PathBuf,
        (width, height): (u32, u32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let read = async move { preview::take(&path, width, height) };
            let taken = cx.background_executor().spawn(read).await;
            let picture = match taken {
                Ok(picture) => picture,
                Err(error) => return eprintln!("vector5: a tab's picture: {error}"),
            };
            let _ = this.update_in(cx, |view, window, _| {
                let carried = view.carried.as_mut();
                if let Some(carried) = carried.filter(|carried| carried.id == id) {
                    carried.picture = Some(picture);
                    carried.show(window);
                }
            });
        })
        .detach();
    }

    /// The page of `id` closed itself: there is no tab to let go of then.
    pub(crate) fn lose_carried(&mut self, id: i64, window: &mut Window) {
        if self.carried.take_if(|carried| carried.id == id).is_some() {
            self.strip.drop();
            window.set_item_drag_image(None);
        }
    }

    /// The system's drag, which this window started, is over: the pointer let
    /// go of the tab.
    pub(crate) fn end_carry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if Windows::waits_empty(cx) {
            // No other row has it, and its window is still there.
            self.take_over(0.0, window, cx);
            window.activate_window();
        }
        self.strip.drop();
        cx.notify();
        let Some(over) = Windows::end_carry(cx) else {
            return;
        };
        if over.carrier == over.started {
            self.let_go_carried(window, cx);
        } else {
            let _ = over.carrier.update(cx, |browser, window, cx| {
                if browser.let_go_carried(window, cx) {
                    window.activate_window();
                }
            });
        }
        if over.emptied && self.tabs.len() == 1 && self.tabs[0].url.is_empty() {
            // Its only tab went.
            self.close(cx);
            window.remove_window();
        }
    }

    /// Whether the tab stays here.
    fn let_go_carried(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.strip.drop();
        cx.notify();
        let Some(tab) = self.carried.take().and_then(|carried| carried.out) else {
            return true;
        };
        self.move_out(tab, window, cx);
        false
    }

    /// The window that started the drag closes in the middle of it.
    pub(crate) fn keep_carried(&mut self, cx: &mut Context<Self>) {
        self.strip.drop();
        if let Some(tab) = self.carried.take().and_then(|carried| carried.out) {
            self.insert_tab(self.tabs.len(), tab, cx);
        }
        cx.notify();
    }

    /// Opens a window for a tab of this one.
    pub(crate) fn tab_to_window(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() > 1
            && let Some(tab) = self.lift_tab(id, window, cx)
        {
            self.move_out(tab, window, cx);
        }
    }

    fn move_out(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        // What it asked is turned away as it goes.
        self.asks.retain(|ask| ask.tab != Some(tab.id));
        let from = self.engine.as_ref().map(|engine| engine.name().to_owned());
        let size = window.window_bounds().get_bounds().size;
        Windows::open_for(tab, from.unwrap_or_default(), size, cx);
    }
}
