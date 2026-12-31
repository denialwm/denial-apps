//! What a page or Firefox asks, on a sheet over the page: the list of a
//! dropdown, a page's dialog, a sign-in, a permission. The page goes under
//! our window while it is up (`Page::cover`), whose transparent parts show it.

use std::time::Instant;

use denial_look::mobile::{TOUCH, bottom_inset};
use denial_look::{HOVER_FILL, INSET, Look, PRESSED_FILL, Tween, decelerate, motion};
use denial_look_gpui::input::{Submitted, TextInput, press_anywhere};
use denial_look_gpui::{
    Icon, color, control_fill, control_radius, icon, list_state, modal_island, modal_layer,
    modal_sheet, say, solid,
};
use gpui::{
    AnyElement, Bounds, Context, Div, Entity, Focusable, FontWeight, KeyDownEvent, ListState,
    MouseButton, MouseDownEvent, Pixels, Point, Stateful, Subscription, Window, anchored, div,
    list, prelude::*, px,
};

use crate::browser::{Browser, UNFROSTED, View};
use crate::engine::{Answer, Ask};
use crate::hover::HOVER;
use crate::menu;
use crate::picker::Picker;

/// How much of the window a sheet may take, and a list on it.
const HEIGHT: f32 = 0.8;
const PAD: f32 = 16.0;
const ROW: f32 = TOUCH;
/// A menu's.
const MENU_ROW: f32 = 34.0;
const SEPARATOR_ROW: f32 = 9.0;
const MENU: f32 = 224.0;
/// One in the middle.
const DIALOG: f32 = 440.0;

/// Where a sheet is.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// At the window's bottom, as wide as it.
    Bottom,
    /// In the middle of a wide window.
    Middle,
    /// A menu, where the pointer is.
    At(Point<Pixels>),
}

pub struct Sheet {
    pub ask: Ask,
    motion: Tween,
    leaving: bool,
    fields: Vec<Entity<TextInput>>,
    pub picker: Option<Picker>,
    checked: bool,
    chosen: Option<i64>,
    /// The option the arrow keys are on.
    at: Option<usize>,
    options: ListState,
    place: Place,
    _submits: Vec<Subscription>,
}

impl Sheet {
    pub fn new(ask: Ask, look: &Look, window: &mut Window, cx: &mut Context<Browser>) -> Self {
        let fields: Vec<_> = ask
            .fields
            .iter()
            .map(|field| {
                cx.new(|cx| {
                    let mut input = TextInput::new(say(field.label.clone()), look, 1, cx);
                    input.set_secret(field.secret, cx);
                    input.set_text(field.value.clone(), cx);
                    input.select_text(cx);
                    input
                })
            })
            .collect();
        let submits = (0..fields.len())
            .map(|at| {
                cx.subscribe_in(
                    &fields[at],
                    window,
                    move |this: &mut Browser, _, _: &Submitted, window, cx| {
                        this.field_done(at, window, cx)
                    },
                )
            })
            .collect();
        // Two that Firefox filled are there to look over, not to type in.
        let filled = ask.id > 0
            && ask.fields.len() > 1
            && ask.fields.iter().all(|one| !one.value.is_empty());
        if let Some(first) = fields.first()
            && !filled
        {
            window.focus(&first.focus_handle(cx), cx);
        }
        let options = list_state(ask.options.len());
        let chosen = ask
            .options
            .iter()
            .position(|option| Some(option.value) == ask.chosen);
        if let Some(at) = chosen {
            // The choice, with a little of what is over it.
            options.scroll_to(gpui::ListOffset {
                item_ix: at.saturating_sub(2),
                offset_in_item: px(0.),
            });
        }
        Self {
            motion: look.tween(motion::SLIDE),
            leaving: false,
            fields,
            picker: ask.pick.clone().map(Picker::new),
            checked: ask.check.as_ref().is_some_and(|(_, on)| *on),
            chosen: ask.chosen,
            at: None,
            options,
            place: Place::Bottom,
            _submits: submits,
            ask,
        }
    }

    /// It is in a wide window, for something at `pointed`.
    pub fn wide(&mut self, look: &Look, pointed: Point<Pixels>) {
        let ask = &self.ask;
        let menu = ask.buttons.is_empty() && ask.fields.is_empty() && ask.pick.is_none();
        self.place = if menu {
            self.motion = look.tween(menu::APPEAR);
            Place::At(gpui::point(
                px(f32::from(pointed.x).round()),
                px(f32::from(pointed.y).round()),
            ))
        } else {
            Place::Middle
        };
    }

    pub fn is_menu(&self) -> bool {
        matches!(self.place, Place::At(_))
    }

    /// How high an option is: a pointer needs less of it than a finger.
    fn row(&self) -> f32 {
        if matches!(self.place, Place::At(_)) {
            MENU_ROW
        } else {
            ROW
        }
    }

    /// How high one option is.
    fn option_height(&self, option: &crate::engine::Choice) -> f32 {
        if option.separator {
            SEPARATOR_ROW
        } else {
            self.row()
        }
    }

    /// To the option after the one the arrow keys are on, or before it.
    fn step(&mut self, down: bool) {
        let options = &self.ask.options;
        let can = |at: &usize| !options[*at].heading && !options[*at].separator && !options[*at].disabled;
        let chosen = |at: &usize| Some(options[*at].value) == self.chosen;
        let from = self
            .at
            .or_else(|| (0..options.len()).filter(can).find(chosen));
        let to = match from {
            Some(from) if down => (from + 1..options.len()).find(can),
            Some(from) => (0..from).rev().find(can),
            None => (0..options.len()).find(can),
        };
        if let Some(to) = to {
            self.at = Some(to);
            self.options.scroll_to_reveal_item(to);
        }
    }

    /// The question changed while it is up.
    pub fn change(&mut self, ask: Ask) {
        if ask.options.len() != self.ask.options.len() {
            self.options.reset(ask.options.len());
            self.at = None;
        }
        self.chosen = ask.chosen;
        self.ask = ask;
    }

    pub fn leave(&mut self, look: &Look) {
        if !self.leaving {
            self.leaving = true;
            self.motion = look.tween(motion::VANISH);
        }
    }

    pub fn moving(&self) -> bool {
        self.motion.running(Instant::now())
    }

    pub fn gone(&self) -> bool {
        self.leaving && !self.moving()
    }

    /// How much of it is up, 0 to 1.
    fn up(&self) -> f32 {
        let at = decelerate(self.motion.progress(Instant::now()));
        if self.leaving { 1.0 - at } else { at }
    }

    pub fn leaving(&self) -> bool {
        self.leaving
    }
}

impl Browser {
    /// The keys of a question: the arrows go through its options, and Enter
    /// takes one, or says yes.
    pub(crate) fn sheet_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sheet) = self.sheet.as_mut().filter(|sheet| !sheet.leaving) else {
            return;
        };
        match event.keystroke.key.as_str() {
            key @ ("up" | "down") => {
                sheet.step(key == "down");
                cx.notify();
            }
            "enter" => {
                let at = sheet.at.and_then(|at| sheet.ask.options.get(at));
                let value = at.map(|option| option.value);
                let button = (!sheet.ask.buttons.is_empty()).then_some(0);
                if button.is_some() || value.is_some() {
                    self.answer(button, value, window, cx);
                }
            }
            _ => {}
        }
    }

    /// Enter in one of the sheet's fields: on to the next, or yes.
    fn field_done(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = &self.sheet else {
            return;
        };
        match sheet.fields.get(at + 1) {
            Some(next) => window.focus(&next.focus_handle(cx), cx),
            None => self.answer(Some(0), None, window, cx),
        }
    }

    /// Answers the question on the sheet, which goes.
    pub(crate) fn answer(
        &mut self,
        button: Option<usize>,
        option: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sheet) = self.sheet.as_ref().filter(|sheet| !sheet.leaving) else {
            return;
        };
        let answer = Answer {
            button,
            option: option.or(sheet.chosen.filter(|_| button.is_some())),
            fields: sheet
                .fields
                .iter()
                .map(|field| field.read(cx).text().to_owned())
                .chain(sheet.picker.as_ref().map(Picker::value))
                .collect(),
            check: sheet.checked,
        };
        let id = sheet.ask.id;
        self.asks.retain(|ask| ask.id != id);
        if std::mem::take(&mut self.typing) {
            window.focus(&self.search.focus_handle(cx), cx);
        } else if self.view == View::Home {
            self.focus(window, cx);
        } else {
            window.focus(&self.focus_handle, cx);
        }
        if id < 0 {
            self.own_answered(answer, window, cx);
        } else if let Some(engine) = &self.engine {
            engine.answer(id, answer);
        }
        cx.notify();
    }

    pub(crate) fn sheet_element(
        &self,
        sheet: &Sheet,
        keyboard: f32,
        through: Option<Bounds<Pixels>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let up = sheet.up();
        let ask = &sheet.ask;
        let height = f32::from(window.viewport_size().height) - keyboard;
        let is_menu = matches!(sheet.place, Place::At(_));
        let body = div()
            .flex()
            .flex_col()
            .gap(px(if is_menu { 6. } else { 12. }))
            .when(!is_menu, |body| body.px(px(PAD)).pt(px(PAD)))
            .when(is_menu, |body| body.px(px(10.)).pt(px(8.)).pb(px(6.)))
            .when(!ask.title.is_empty(), |body| {
                body.child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(say(ask.title.clone())),
                )
            })
            .when(!ask.text.is_empty(), |body| {
                body.child(
                    div()
                        .cull_offscreen()
                        .replay_scroll(|_, _, _| false)
                        .id("text")
                        .max_h(px(height * HEIGHT * 0.5))
                        .overflow_y_scroll()
                        .restrict_scroll_to_axis()
                        .child(say(ask.text.clone())),
                )
            })
            .children(sheet.fields.iter().enumerate().map(|(at, field)| {
                press_anywhere(div(), field)
                    .id(("field", at))
                    .h(px(TOUCH))
                    .flex()
                    .items_center()
                    .px(px(12.))
                    .rounded(control_radius(&self.look))
                    .bg(control_fill(&self.look))
                    .child(div().flex_1().min_w_0().child(field.clone()))
            }));
        let list = (!ask.options.is_empty()).then(|| {
            let tall: f32 = ask
                .options
                .iter()
                .map(|option| sheet.option_height(option))
                .sum();
            let max_h = height * HEIGHT - 2.0 * TOUCH;
            if is_menu && tall <= max_h {
                div()
                    .flex()
                    .flex_col()
                    .children((0..ask.options.len()).map(|at| self.option(at, cx)))
            } else {
                div()
                    .h(px(tall.min(max_h)))
                    .when(!is_menu, |el| el.px(px(PAD - 8.0)))
                    .child(
                        list(
                            sheet.options.clone(),
                            cx.processor(|this, at, _, cx| this.option(at, cx)),
                        )
                        .size_full(),
                    )
            }
        });
        let check = ask.check.as_ref().map(|(label, _)| {
            let mark = div()
                .size(px(22.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .map(|mark| {
                    if !sheet.checked {
                        return mark
                            .border(px(1.8))
                            .border_color(solid(self.look.palette.secondary));
                    }
                    mark.bg(solid(self.look.accent)).child(icon(
                        Icon::Read,
                        px(16.),
                        solid(self.look.on_accent),
                    ))
                });
            div()
                .id("check")
                .min_h(px(TOUCH))
                .mx(px(PAD))
                .flex()
                .items_center()
                .gap(px(12.))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(sheet) = &mut this.sheet {
                        sheet.checked = !sheet.checked;
                        cx.notify();
                    }
                }))
                .child(mark)
                .child(div().flex_1().min_w_0().child(say(label.clone())))
        });
        let buttons = (!ask.buttons.is_empty()).then(|| {
            // Side by side as they are said: no, then yes. Three are a column.
            let column = ask.buttons.len() > 2;
            let mut buttons: Vec<_> = (0..ask.buttons.len())
                .map(|at| self.sheet_button(ask, at, cx))
                .collect();
            if !column {
                buttons.reverse();
            }
            div()
                .flex()
                .when(column, |buttons| buttons.flex_col())
                .gap(px(8.))
                .px(px(PAD))
                .pt(px(4.))
                .children(buttons)
        });
        let place = sheet.place;
        let mut face = if place == Place::Bottom {
            modal_sheet(&self.look)
        } else {
            modal_island(&self.look)
        };
        // Firefox's page sits in another Wayland surface, so our window holds
        // nothing behind this sheet to blur.
        face = match through {
            Some(page) if place == Place::Bottom && self.look.window_alpha < 1.0 => {
                self.frosted(face, page)
            }
            _ if place != Place::Bottom => self.glass(face, "sheet", up),
            _ => {
                if through.is_some() {
                    face.style().backdrop_blur = None;
                }
                // Nearly opaque keeps the text readable.
                face.bg(color(self.look.palette.glass, UNFROSTED))
            }
        };
        let face = face
            .id("sheet")
            .opacity(up)
            .flex()
            .flex_col()
            .when(!is_menu, |face| {
                face.gap(px(8.)).when(ask.is_plain(), |face| face.pt(px(8.)))
            })
            .when(is_menu, |face| face.p(px(5.)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .when(!ask.is_plain(), |face| face.child(body))
            .children(
                sheet
                    .picker
                    .as_ref()
                    .map(|picker| self.picker_element(picker, cx)),
            )
            .children(list)
            .children(check)
            .children(buttons);
        let dim = match place {
            Place::At(_) => 0.0,
            _ => motion::DIM_ALPHA * up,
        };
        let layer = modal_layer(dim)
            .id("asked")
            .flex()
            .flex_col()
            .on_click(cx.listener(|this, _, window, cx| this.answer(None, None, window, cx)))
            .when(matches!(place, Place::At(_)), |layer| {
                layer.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        this.click_under(event.position, window, cx);
                    }),
                )
            });
        match place {
            Place::Bottom => layer.justify_end().child(
                face.relative()
                    .top(px((1.0 - up) * height * 0.25))
                    .pb(px(bottom_inset(keyboard))),
            ),
            Place::Middle => layer.items_center().justify_center().child(
                face.w(px(DIALOG))
                    .relative()
                    .top(px((1.0 - up) * 24.0))
                    .pb(px(PAD)),
            ),
            // In the window whole, wherever the pointer is.
            Place::At(at) => layer.child(
                anchored()
                    .position(at)
                    .snap_to_window_with_margin(px(INSET))
                    .child(face.w(px(MENU)).relative().top(px(-6.0 * (1.0 - up)))),
            ),
        }
        .into_any_element()
    }

    fn sheet_button(&self, ask: &Ask, at: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let label = ask.buttons[at].clone().unwrap_or_else(|| {
            if at == 0 {
                "OK".into()
            } else {
                "Cancel".into()
            }
        });
        let (fill, text) = if at == 0 {
            (solid(self.look.accent), solid(self.look.on_accent))
        } else {
            (
                control_fill(&self.look),
                solid(self.look.palette.foreground),
            )
        };
        div()
            .id(("answer", at))
            .flex_1()
            .min_w_0()
            .min_h(px(TOUCH))
            .flex()
            .items_center()
            .justify_center()
            .rounded(control_radius(&self.look))
            .bg(fill)
            .text_color(text)
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .map(|button| self.hovers(button))
            .active(|style| style.opacity(0.8))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.answer(Some(at), None, window, cx)
            }))
            .child(say(label))
    }

    fn option(&self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(sheet) = &self.sheet else {
            return div().into_any_element();
        };
        let Some(option) = sheet.ask.options.get(at) else {
            return div().into_any_element();
        };
        if option.separator {
            let sep = color(
                self.look.palette.separator,
                self.look.palette.separator_alpha,
            );
            return div()
                .w_full()
                .h(px(SEPARATOR_ROW))
                .px(px(8.))
                .flex()
                .items_center()
                .child(div().w_full().h(px(1.)).bg(sep))
                .into_any_element();
        }
        let is_menu = matches!(sheet.place, Place::At(_));
        let row = div()
            .w_full()
            .h(px(sheet.row()))
            .flex()
            .items_center()
            .gap(px(if is_menu { 10. } else { 12. }))
            .px(px(if is_menu { 10. } else { 12. }));
        if option.heading {
            return row
                .items_end()
                .pb(px(8.))
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(solid(self.look.accent_text))
                .child(div().truncate().child(option.label.clone()))
                .into_any_element();
        }
        let ink = if option.danger {
            self.look.palette.error
        } else {
            self.look.palette.foreground
        };
        let hover_bg = if option.danger {
            color(self.look.palette.error, 0.12)
        } else {
            color(self.look.palette.foreground, HOVER_FILL)
        };
        let icon_size = if is_menu { 16. } else { 20. };
        let radius = if is_menu {
            px((self.look.group_radius() - 6.0).max(6.0))
        } else {
            control_radius(&self.look)
        };
        let chosen = sheet.chosen == Some(option.value);
        let direct = sheet.ask.buttons.is_empty();
        let value = option.value;
        row.id(("option", at))
            .rounded(radius)
            .text_color(solid(ink))
            .when(is_menu, |row| {
                row.text_size(px(13.5)).font_weight(FontWeight::MEDIUM)
            })
            .children(
                option
                    .icon
                    .map(|glyph| icon(glyph, px(icon_size), solid(ink))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(say(option.label.clone())),
            )
            .children((!option.detail.is_empty()).then(|| {
                div()
                    .flex_none()
                    .max_w(px(150.))
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(solid(self.look.palette.secondary))
                    .child(say(option.detail.clone()))
            }))
            .children(chosen.then(|| icon(Icon::Read, px(icon_size), solid(self.look.accent_text))))
            .map(|row| {
                if option.disabled {
                    return row.opacity(0.4);
                }
                let row = if is_menu {
                    row.cursor_pointer().hover(move |style| style.bg(hover_bg))
                } else {
                    self.hovers(row.cursor_pointer())
                };
                row.when(sheet.at == Some(at), |row| {
                    row.bg(color(ink, if option.danger { 0.12 } else { HOVER }))
                })
                .active(move |style| style.bg(color(ink, PRESSED_FILL)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if direct {
                        return this.answer(None, Some(value), window, cx);
                    }
                    if let Some(sheet) = &mut this.sheet {
                        sheet.chosen = Some(value);
                        cx.notify();
                    }
                }))
            })
            .into_any_element()
    }
}
