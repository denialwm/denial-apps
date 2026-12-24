//! A tab that is dragged out of a wide window's row: the pointer carries a
//! picture of it, as in Chromium. Back over the row it is a tab there again,
//! and anywhere else a window of its own opens for it.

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

/// What the pointer has of a tab it dragged to the edge of the row.
pub struct Carried {
    id: i64,
    /// Where on the tab the pointer took it.
    grip: f32,
    /// It is out of the row.
    out: Option<Tab>,
    /// The system's drag is on, until `Browser::end_carry`.
    on: bool,
    picture: Option<Arc<RenderImage>>,
}

impl Carried {
    pub(crate) fn tab_out(&mut self) -> Option<&mut Tab> {
        self.out.as_mut()
    }

    fn show(&self, window: &Window) {
        let picture = self.picture.as_ref().filter(|_| self.out.is_some());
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

impl Browser {
    /// Whether the system's drag is on.
    pub(crate) fn carries(&self) -> bool {
        self.carried.as_ref().is_some_and(|carried| carried.on)
    }

    /// Whether a tab is out of the row, and in no window for now.
    pub(crate) fn tab_is_out(&self) -> bool {
        let out = self.carried.as_ref();
        out.is_some_and(|carried| carried.out.is_some())
    }

    /// The pointer has the tab of the row it took `off` the row by so much.
    /// True once it left with it.
    pub(crate) fn carry(&mut self, off: f32, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((id, grip)) = self.strip.held() else {
            return false;
        };
        if !self.carries() && self.carried.as_ref().is_none_or(|carried| carried.id != id) {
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
                out: None,
                on: false,
                picture: None,
            });
        }
        if off < LEAVES_FROM {
            return false;
        }
        let on = self.carries();
        if self.tabs.len() == 1 {
            if !on {
                // It is the window that goes along.
                self.strip.drop();
                self.carried = None;
                window.start_window_move();
            }
            return true;
        }
        if !on && !window.start_item_drag(KIND) {
            return false;
        }
        self.strip.drop();
        let out = self.lift_tab(id, window, cx);
        if let Some(carried) = &mut self.carried {
            carried.on = true;
            carried.out = out;
            carried.show(window);
        }
        true
    }

    /// The pointer is over the row again with the tab, at `x` on it.
    pub(crate) fn put_back(&mut self, x: f32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(carried) = &mut self.carried else {
            return;
        };
        let Some(tab) = carried.out.take() else {
            return;
        };
        carried.show(window);
        self.strip.resume(tab.id, carried.grip, x);
        let (id, at) = (tab.id, self.strip.place_at(x));
        self.insert_tab(at, tab, cx);
        self.select(id, window, cx);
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
        if let Some(carried) = &mut self.carried
            && carried.out.take_if(|tab| tab.id == id).is_some()
        {
            carried.picture = None;
            carried.show(window);
        }
    }

    /// The pointer let go of the tab.
    pub(crate) fn end_carry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.strip.drop();
        if let Some(tab) = self.carried.take().and_then(|carried| carried.out) {
            self.move_out(tab, window, cx);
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
