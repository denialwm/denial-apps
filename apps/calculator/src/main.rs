//! Calculator for Denial phones: a standard keypad with live results and a
//! tappable history, drawn with the shell's own glass, islands and motion.

mod eval;

use std::path::PathBuf;
use std::time::Instant;

use denial_look::mobile::{GESTURE_INSET, GROUP_HEIGHT, ISLAND_GAP};
use denial_look::{INSET, Look, SettingsWatch, Spring, Tween, decelerate, motion, springs};
use denial_look_gpui::motion::Shake;
use denial_look_gpui::{
    Icon, backing, chip, color, control_fill, control_radius, glass_group, icon, island,
    modal_layer, modal_sheet, say, solid,
};
use gpui::{
    AnyElement, App, AsyncApp, Bounds, Context, Div, ElementId, FocusHandle, Focusable, Font,
    FontWeight, Hsla, KeyBinding, KeyDownEvent, MouseButton, Render, ScrollHandle, SharedString,
    Stateful, Subscription, Task, WeakEntity, Window, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, actions, div, prelude::*, px, relative, size,
};
use gpui_platform::application;
use serde::{Deserialize, Serialize};

use crate::eval::{CalcError, evaluate, format_number, pretty};

actions!(calculator, [Back]);

const MAX_HISTORY: usize = 60;

#[derive(Clone, Copy)]
enum KeyAction {
    Digit(char),
    Dot,
    Operator(char),
    Percent,
    Parenthesis,
    Sign,
    Clear,
    Equals,
}

#[derive(Clone, Copy)]
struct Key {
    id: &'static str,
    label: &'static str,
    action: KeyAction,
}

/// The keypad in reading order, four wide and five tall in both orientations.
const KEYS: [[Key; 4]; 5] = [
    [
        Key {
            id: "calc-ac",
            label: "AC",
            action: KeyAction::Clear,
        },
        Key {
            id: "calc-parens",
            label: "()",
            action: KeyAction::Parenthesis,
        },
        Key {
            id: "calc-percent",
            label: "%",
            action: KeyAction::Percent,
        },
        Key {
            id: "calc-divide",
            label: "÷",
            action: KeyAction::Operator('÷'),
        },
    ],
    [
        Key {
            id: "calc-7",
            label: "7",
            action: KeyAction::Digit('7'),
        },
        Key {
            id: "calc-8",
            label: "8",
            action: KeyAction::Digit('8'),
        },
        Key {
            id: "calc-9",
            label: "9",
            action: KeyAction::Digit('9'),
        },
        Key {
            id: "calc-multiply",
            label: "×",
            action: KeyAction::Operator('×'),
        },
    ],
    [
        Key {
            id: "calc-4",
            label: "4",
            action: KeyAction::Digit('4'),
        },
        Key {
            id: "calc-5",
            label: "5",
            action: KeyAction::Digit('5'),
        },
        Key {
            id: "calc-6",
            label: "6",
            action: KeyAction::Digit('6'),
        },
        Key {
            id: "calc-minus",
            label: "−",
            action: KeyAction::Operator('−'),
        },
    ],
    [
        Key {
            id: "calc-1",
            label: "1",
            action: KeyAction::Digit('1'),
        },
        Key {
            id: "calc-2",
            label: "2",
            action: KeyAction::Digit('2'),
        },
        Key {
            id: "calc-3",
            label: "3",
            action: KeyAction::Digit('3'),
        },
        Key {
            id: "calc-plus",
            label: "+",
            action: KeyAction::Operator('+'),
        },
    ],
    [
        Key {
            id: "calc-sign",
            label: "±",
            action: KeyAction::Sign,
        },
        Key {
            id: "calc-0",
            label: "0",
            action: KeyAction::Digit('0'),
        },
        Key {
            id: "calc-dot",
            label: ".",
            action: KeyAction::Dot,
        },
        Key {
            id: "calc-equals",
            label: "=",
            action: KeyAction::Equals,
        },
    ],
];

#[derive(Clone)]
struct FlashKey {
    id: &'static str,
    tween: Tween,
}

#[derive(Clone, Serialize, Deserialize)]
struct HistoryEntry {
    expr: String,
    result: String,
}

pub struct Calculator {
    look: Look,
    font: Font,
    focus_handle: FocusHandle,
    status_top: f32,
    viewport: (f32, f32),

    /// What is being typed, with the keypad's pretty operators.
    input: String,
    /// The input is the result of `=`; digits start over and operators continue.
    just_evaluated: bool,
    /// The expression the current result came from, for the small line above it.
    last_expression: Option<String>,
    last_result: Option<f64>,
    error: Option<CalcError>,
    history: Vec<HistoryEntry>,
    history_scroll: ScrollHandle,
    history_open: bool,
    overlay_motion: Option<Tween>,
    closing: Option<Tween>,

    pressed: Option<&'static str>,
    flash: Option<FlashKey>,
    eval_spring: Spring,
    shake: Shake,

    _settings: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for Calculator {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Calculator {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let look = Look::load();
        let font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
        let (status_top, insets) =
            denial_look_gpui::under_status_bar(window, cx, |this: &mut Self| &mut this.status_top);
        let eval_spring = look.spring(springs::BOUNCY, 1.0);
        let view = Self {
            look,
            font,
            focus_handle: cx.focus_handle(),
            status_top,
            viewport: (0.0, 0.0),
            input: String::new(),
            just_evaluated: false,
            last_expression: None,
            last_result: None,
            error: None,
            history: load_history(),
            history_scroll: ScrollHandle::new(),
            history_open: false,
            overlay_motion: None,
            closing: None,
            pressed: None,
            flash: None,
            eval_spring,
            shake: Shake::default(),
            _settings: cx.spawn(async move |this, cx| Self::follow_settings(this, cx).await),
            _subscriptions: insets.into_iter().collect(),
        };
        window.focus(&view.focus_handle, cx);
        view
    }

    /// Takes Denial's look afresh whenever its settings or wallpaper accent
    /// change.
    async fn follow_settings(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        let mut watch = match SettingsWatch::new() {
            Ok(watch) => watch,
            Err(error) => return eprintln!("calculator: following Denial's settings: {error}"),
        };
        loop {
            if let Err(error) = watch.changed().await {
                return eprintln!("calculator: following Denial's settings: {error}");
            }
            let look = cx.background_spawn(async { Look::load() }).await;
            if this
                .update(cx, |view, cx| view.take_look(look, cx))
                .is_err()
            {
                return;
            }
        }
    }

    fn take_look(&mut self, look: Look, cx: &mut Context<Self>) {
        self.font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
        self.look = look;
        cx.notify();
    }

    fn ink(&self) -> Hsla {
        solid(self.look.palette.foreground)
    }

    fn secondary(&self) -> Hsla {
        solid(self.look.palette.secondary)
    }

    fn accent(&self) -> Hsla {
        solid(self.look.accent)
    }

    fn error_color(&self) -> Hsla {
        solid(self.look.palette.error)
    }

    // ------------------------------------------------------------ arithmetic

    fn clear(&mut self) {
        self.input.clear();
        self.just_evaluated = false;
        self.last_expression = None;
        self.last_result = None;
        self.error = None;
    }

    fn backspace(&mut self) {
        self.error = None;
        if self.just_evaluated {
            self.clear();
        } else {
            self.input.pop();
            if self.input.is_empty() {
                self.last_expression = None;
            }
        }
    }

    fn type_digit(&mut self, digit: char) {
        self.error = None;
        if self.just_evaluated {
            self.input.clear();
            self.just_evaluated = false;
            self.last_expression = None;
        }
        if self.input == "0" {
            self.input.clear();
        }
        self.input.push(digit);
    }

    fn type_dot(&mut self) {
        self.error = None;
        if self.just_evaluated {
            self.input.clear();
            self.just_evaluated = false;
            self.last_expression = None;
        }
        let last = self.input.chars().last();
        if last.is_none_or(|ch| is_operator(ch) || ch == '(') {
            self.input.push_str("0.");
            return;
        }
        if !last.is_some_and(|ch| ch.is_ascii_digit() || ch == '.') {
            return;
        }
        let trailing_number = self
            .input
            .chars()
            .rev()
            .take_while(|ch| ch.is_ascii_digit() || *ch == '.')
            .collect::<String>();
        if !trailing_number.contains('.') {
            self.input.push('.');
        }
    }

    fn type_operator(&mut self, op: char) {
        self.error = None;
        if self.input.is_empty() {
            if op == '−' {
                self.input.push('−');
            }
            return;
        }
        if self.just_evaluated {
            let base = self
                .last_result
                .map(format_number)
                .unwrap_or_else(|| self.input.clone());
            self.input = pretty(&base);
            self.just_evaluated = false;
            self.last_expression = None;
            self.input.push(op);
            return;
        }
        let chars: Vec<char> = self.input.chars().collect();
        let last = *chars.last().unwrap();
        if is_operator(last) {
            let previous = chars
                .len()
                .checked_sub(2)
                .and_then(|i| chars.get(i))
                .copied();
            let unary_minus = last == '−'
                && (chars.len() == 1 || previous.is_some_and(|c| is_operator(c) || c == '('));
            if unary_minus {
                if op == '−' {
                    return;
                }
                // Replace the unary sign and, if it followed an operator, that
                // operator too: `5 × −` then `+` becomes `5 +`.
                self.input.pop();
                let tail = self.input.chars().last();
                if tail.is_some_and(is_operator) {
                    self.input.pop();
                }
                if self.input.is_empty() {
                    return;
                }
                self.input.push(op);
            } else {
                self.input.pop();
                self.input.push(op);
            }
            return;
        }
        self.input.push(op);
    }

    fn type_percent(&mut self) {
        if self.just_evaluated {
            return;
        }
        self.error = None;
        let last = self.input.chars().last();
        if last.is_some_and(|ch| ch.is_ascii_digit() || ch == ')' || ch == '%') {
            self.input.push('%');
        }
    }

    fn smart_paren(&mut self) {
        self.error = None;
        if self.just_evaluated {
            self.input.clear();
            self.just_evaluated = false;
            self.last_expression = None;
        }
        let last = self.input.chars().last();
        let open = self.input.chars().filter(|c| *c == '(').count();
        let close = self.input.chars().filter(|c| *c == ')').count();
        if last.is_none_or(|c| is_operator(c) || c == '(') {
            self.input.push('(');
        } else if open > close {
            self.input.push(')');
        } else {
            self.input.push_str("×(");
        }
    }

    fn toggle_sign(&mut self) {
        self.error = None;
        if self.just_evaluated {
            let base = self
                .last_result
                .map(format_number)
                .unwrap_or_else(|| self.input.clone());
            self.input = pretty(&base);
            self.just_evaluated = false;
            self.last_expression = None;
        }
        if self.input.is_empty() {
            self.input.push('−');
            return;
        }
        let mut chars: Vec<char> = self.input.chars().collect();
        let last = *chars.last().unwrap();
        if is_operator(last) || last == '(' {
            let previous = chars
                .len()
                .checked_sub(2)
                .and_then(|i| chars.get(i))
                .copied();
            let unary_minus = last == '−'
                && (chars.len() == 1 || previous.is_some_and(|c| is_operator(c) || c == '('));
            if unary_minus {
                chars.pop();
            } else {
                chars.push('−');
            }
            self.input = chars.into_iter().collect();
            self.last_expression = None;
            return;
        }
        let end = chars.len();
        let mut start = end;
        while start > 0 && (chars[start - 1].is_ascii_digit() || chars[start - 1] == '.') {
            start -= 1;
        }
        if start == end {
            return;
        }
        let before = start.checked_sub(1).and_then(|i| chars.get(i)).copied();
        let before_before = start.checked_sub(2).and_then(|i| chars.get(i)).copied();
        if before == Some('−')
            && (start == 1 || before_before.is_some_and(|c| is_operator(c) || c == '('))
        {
            chars.remove(start - 1);
        } else {
            chars.insert(start, '−');
        }
        self.input = chars.into_iter().collect();
        self.last_expression = None;
    }

    fn equals(&mut self) {
        if self.input.trim().is_empty() {
            return;
        }
        let expression = self.input.clone();
        match evaluate(&expression) {
            Ok(value) => {
                let result = format_number(value);
                let pretty_result = pretty(&result);
                self.last_result = Some(value);
                self.last_expression = Some(pretty(&expression));
                self.history.insert(
                    0,
                    HistoryEntry {
                        expr: pretty(&expression),
                        result: pretty_result.clone(),
                    },
                );
                self.history.truncate(MAX_HISTORY);
                save_history(&self.history);
                self.input = pretty_result;
                self.just_evaluated = true;
                self.error = None;
                let now = Instant::now();
                if !self.look.reduced_motion() {
                    self.eval_spring.jump(0.84);
                    self.eval_spring.set_target(1.0, now);
                }
            }
            Err(error) => {
                self.error = Some(error);
                self.shake.start(&self.look);
            }
        }
    }

    fn apply(&mut self, action: KeyAction) {
        match action {
            KeyAction::Digit(digit) => self.type_digit(digit),
            KeyAction::Dot => self.type_dot(),
            KeyAction::Operator(op) => self.type_operator(op),
            KeyAction::Percent => self.type_percent(),
            KeyAction::Parenthesis => self.smart_paren(),
            KeyAction::Sign => self.toggle_sign(),
            KeyAction::Clear => self.clear(),
            KeyAction::Equals => self.equals(),
        }
    }

    fn tap_key(&mut self, id: &'static str, action: KeyAction, cx: &mut Context<Self>) {
        self.pressed = None;
        self.flash = Some(FlashKey {
            id,
            tween: self.look.tween(180),
        });
        self.apply(action);
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.history_open {
            return;
        }
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "backspace" | "delete" => {
                self.backspace();
                cx.notify();
                return;
            }
            "enter" | "return" | "kp_enter" => {
                self.equals();
                cx.notify();
                return;
            }
            "escape" => return,
            _ => {}
        }
        if keystroke.modifiers.control || keystroke.modifiers.platform || keystroke.modifiers.alt {
            return;
        }
        let named = match keystroke.key.as_str() {
            "plus" => Some('+'),
            "minus" => Some('-'),
            "multiply" | "asterisk" => Some('*'),
            "divide" | "slash" => Some('/'),
            "period" | "decimal" => Some('.'),
            "equal" => Some('='),
            "percent" => Some('%'),
            "parenleft" => Some('('),
            "parenright" => Some(')'),
            _ => None,
        };
        let typed = keystroke
            .key_char
            .clone()
            .or_else(|| named.map(|ch| ch.to_string()));
        let Some(typed) = typed else {
            return;
        };
        let mut handled = false;
        for ch in typed.chars() {
            match ch {
                '0'..='9' => {
                    self.type_digit(ch);
                    handled = true;
                }
                '.' | ',' => {
                    self.type_dot();
                    handled = true;
                }
                '+' => {
                    self.type_operator('+');
                    handled = true;
                }
                '-' | '−' => {
                    self.type_operator('−');
                    handled = true;
                }
                '*' | '×' | 'x' | 'X' => {
                    self.type_operator('×');
                    handled = true;
                }
                '/' | '÷' => {
                    self.type_operator('÷');
                    handled = true;
                }
                '%' => {
                    self.type_percent();
                    handled = true;
                }
                '(' | ')' => {
                    self.smart_paren();
                    handled = true;
                }
                '=' => {
                    self.equals();
                    handled = true;
                }
                'c' | 'C' => {
                    self.clear();
                    handled = true;
                }
                _ => {}
            }
        }
        if handled {
            cx.notify();
        }
    }

    // ------------------------------------------------------------- history

    fn reuse_history(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.history.get(index).cloned() else {
            return;
        };
        self.input = entry.result.clone();
        self.last_expression = Some(entry.expr);
        self.last_result = entry.result.replace('−', "-").parse::<f64>().ok();
        self.just_evaluated = true;
        self.error = None;
        self.close_history(cx);
        cx.notify();
    }

    fn clear_history(&mut self, cx: &mut Context<Self>) {
        self.history.clear();
        save_history(&self.history);
        cx.notify();
    }

    fn open_history(&mut self, cx: &mut Context<Self>) {
        if self.history_open {
            return;
        }
        self.history_open = true;
        self.overlay_motion = Some(self.look.tween(motion::IN));
        self.closing = None;
        self.history_scroll = ScrollHandle::new();
        cx.notify();
    }

    fn close_history(&mut self, cx: &mut Context<Self>) {
        if self.history_open && self.closing.is_none() {
            self.closing = Some(self.look.tween(motion::OUT));
            cx.notify();
        }
    }

    fn overlay_appear(&self, now: Instant) -> f32 {
        if let Some(closing) = self.closing {
            return 1.0 - decelerate(closing.progress(now));
        }
        self.overlay_motion
            .map_or(1.0, |motion| decelerate(motion.progress(now)))
    }

    fn settle_overlay(&mut self, now: Instant) {
        if self.closing.is_some_and(|closing| !closing.running(now)) {
            self.closing = None;
            self.overlay_motion = None;
            self.history_open = false;
        }
    }

    fn animating(&self, now: Instant) -> bool {
        !self.eval_spring.at_rest()
            || self.shake.running(now)
            || self
                .flash
                .as_ref()
                .is_some_and(|flash| flash.tween.running(now))
            || self.overlay_motion.is_some_and(|tween| tween.running(now))
            || self.closing.is_some_and(|tween| tween.running(now))
    }

    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if self.history_open {
            if self.closing.is_none() {
                self.close_history(cx);
            } else {
                window.remove_window();
            }
        } else {
            window.remove_window();
        }
    }

    // ------------------------------------------------------------ drawing

    fn glyph(&self, glyph: Icon, size: gpui::Pixels, color: Hsla) -> AnyElement {
        icon(glyph, size, color).into_any_element()
    }

    fn round_button(
        &self,
        id: impl Into<ElementId>,
        glyph: Icon,
        enabled: bool,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let mut button = div()
            .id(id)
            .size(px(34.))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(control_fill(&self.look))
            .child(self.glyph(
                glyph,
                px(18.),
                if enabled {
                    self.ink()
                } else {
                    self.secondary()
                },
            ));
        if enabled {
            button = button
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    on(this, cx);
                    cx.notify();
                }));
        } else {
            button = button.opacity(0.35);
        }
        button
    }

    fn icon_button(
        &self,
        id: &'static str,
        glyph: Icon,
        active: bool,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let (fill, ink) = if active {
            (self.accent(), solid(self.look.on_accent))
        } else {
            (control_fill(&self.look), self.ink())
        };
        div()
            .id(id)
            .size(px(40.))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(fill)
            .on_click(cx.listener(move |this, _, _, cx| {
                on(this, cx);
                cx.notify();
            }))
            .child(self.glyph(glyph, px(20.), ink))
    }

    fn top_bar(&self, landscape: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let subtitle: SharedString = if self.history.is_empty() {
            say("Standard").into()
        } else {
            format!("{} · {} saved", say("Standard"), self.history.len()).into()
        };
        let mut bar = glass_group(&self.look)
            .id("calc-top")
            .absolute()
            .top(px(self.status_top + INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .id("calc-back")
                    .size(px(40.))
                    .flex_none()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(control_fill(&self.look))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.back(&Back, window, cx)))
                    .child(self.glyph(Icon::Back, px(20.), self.ink())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(self.ink())
                            .truncate()
                            .child(say("Calculator")),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(self.secondary())
                            .truncate()
                            .child(subtitle),
                    ),
            );
        if !landscape {
            bar = bar.child(self.icon_button(
                "calc-history-toggle",
                Icon::Recent,
                self.history_open,
                cx,
                |this, cx| {
                    if this.history_open {
                        this.close_history(cx);
                    } else {
                        this.open_history(cx);
                    }
                },
            ));
        } else if !self.history.is_empty() {
            bar = bar.child(chip(&self.look).child(say(format!("{} saved", self.history.len()))));
        }
        bar
    }

    fn display_texts(&self) -> (String, String, Hsla) {
        if let Some(error) = self.error {
            let main = if self.input.is_empty() {
                "0".to_owned()
            } else {
                self.input.clone()
            };
            return (main, error.message().to_owned(), self.error_color());
        }
        if self.just_evaluated {
            let expr = self.last_expression.clone().unwrap_or_default();
            let sub = if expr.is_empty() {
                String::new()
            } else {
                format!("{expr} =")
            };
            return (self.input.clone(), sub, self.secondary());
        }
        let main = if self.input.is_empty() {
            "0".to_owned()
        } else {
            self.input.clone()
        };
        if let Some(value) = eval::preview(&self.input) {
            (main, format!("= {}", pretty(&value)), self.accent())
        } else {
            (main, String::new(), self.secondary())
        }
    }

    fn display_island(
        &self,
        landscape: bool,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (main, sub, sub_color) = self.display_texts();
        let main_color = if self.input.is_empty() && self.error.is_none() {
            self.secondary()
        } else {
            self.ink()
        };
        let max_main = if landscape { 13 } else { 17 };
        let main = fit_left(&main, max_main);
        let sub = fit_left(&sub, if landscape { 20 } else { 28 });
        let base = if landscape { 34.0 } else { 48.0 };
        let len = main.chars().count().max(1);
        let raised = self.eval_spring.value().clamp(0.8, 1.05);
        let mut main_size = if len > 10 {
            (base * 10.0 / len as f32).max(22.0)
        } else {
            base
        };
        main_size *= 0.94 + 0.06 * raised;
        let pad = if landscape { 12.0 } else { 16.0 };
        let shake = self.shake.offset(now);
        let backspace_enabled = !self.input.is_empty() || self.error.is_some();
        island(&self.look)
            .id("calc-display")
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(4.))
            .p(px(pad))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .child(chip(&self.look).child(say("Standard")))
                    .child(self.round_button(
                        "calc-backspace",
                        Icon::Backspace,
                        backspace_enabled,
                        cx,
                        |this, _| this.backspace(),
                    )),
            )
            .child(
                div()
                    .relative()
                    .left(px(shake))
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(2.))
                    .child(
                        div().w_full().flex().justify_end().h(px(18.)).child(
                            div()
                                .text_size(px(if landscape { 12. } else { 13. }))
                                .text_color(sub_color)
                                .whitespace_nowrap()
                                .truncate()
                                .child(sub),
                        ),
                    )
                    .child(
                        div().w_full().flex().justify_end().overflow_hidden().child(
                            div()
                                .text_size(px(main_size))
                                .line_height(relative(1.05))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(main_color)
                                .whitespace_nowrap()
                                .child(main),
                        ),
                    ),
            )
    }

    fn keypad(&self, landscape: bool, now: Instant, cx: &mut Context<Self>) -> Stateful<Div> {
        let pad = if landscape { 8.0 } else { 10.0 };
        let gap = if landscape { 6.0 } else { 8.0 };
        let digit_size = if landscape { 22.0 } else { 27.0 };
        let util_size = if landscape { 16.0 } else { 19.0 };
        let radius = control_radius(&self.look);
        let mut grid = glass_group(&self.look)
            .id("calc-keypad")
            .flex()
            .flex_col()
            .gap(px(gap))
            .p(px(pad));
        for row in KEYS.iter() {
            let mut row_div = div().flex_1().min_h(px(0.)).flex().gap(px(gap));
            for key in row.iter() {
                let key = *key;
                let is_digit = matches!(key.action, KeyAction::Digit(_) | KeyAction::Dot);
                let is_operator = matches!(key.action, KeyAction::Operator(_));
                let is_equals = matches!(key.action, KeyAction::Equals);
                let size = if is_digit || is_operator || is_equals {
                    digit_size
                } else {
                    util_size
                };
                let (fill, ink) = if is_equals {
                    (self.accent(), solid(self.look.on_accent))
                } else if is_operator {
                    (color(self.look.accent, 0.24), solid(self.look.accent_text))
                } else if is_digit {
                    (control_fill(&self.look), self.ink())
                } else {
                    (control_fill(&self.look), self.secondary())
                };
                let flash = self
                    .flash
                    .as_ref()
                    .filter(|flash| flash.id == key.id)
                    .map(|flash| 1.0 - flash.tween.progress(now))
                    .unwrap_or(0.0);
                let glow = if self.pressed == Some(key.id) {
                    0.38
                } else {
                    0.28 * flash
                };
                let flash_color = if is_equals {
                    color(0xFFFFFF, glow * 0.55)
                } else {
                    color(self.look.accent, glow)
                };
                let mut button = div()
                    .id(key.id)
                    .relative()
                    .flex_1()
                    .h_full()
                    .min_w(px(0.))
                    .rounded(radius)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .bg(fill)
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.pressed = Some(key.id);
                            cx.notify();
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            if this.pressed == Some(key.id) {
                                this.pressed = None;
                                cx.notify();
                            }
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            if this.pressed == Some(key.id) {
                                this.pressed = None;
                                cx.notify();
                            }
                        }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tap_key(key.id, key.action, cx);
                    }));
                if glow > 0.004 {
                    button =
                        button.child(div().absolute().inset_0().rounded(radius).bg(flash_color));
                }
                row_div = row_div.child(
                    button.child(
                        div()
                            .relative()
                            .text_size(px(size))
                            .font_weight(if is_equals {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(ink)
                            .child(key.label),
                    ),
                );
            }
            grid = grid.child(row_div);
        }
        grid
    }

    fn history_row(
        &self,
        index: usize,
        entry: &HistoryEntry,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let expr = fit_left(&entry.expr, 30);
        let result = fit_left(&entry.result, 26);
        div()
            .id(("calc-history-row", index))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(9.))
            .rounded(control_radius(&self.look))
            .bg(control_fill(&self.look))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.reuse_history(index, cx)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(self.secondary())
                            .whitespace_nowrap()
                            .truncate()
                            .child(expr),
                    )
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(self.ink())
                            .whitespace_nowrap()
                            .truncate()
                            .child(result),
                    ),
            )
            .child(self.glyph(Icon::Chevron, px(16.), self.secondary()))
    }

    fn history_list(&self, sheet: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut list = div()
            .id("calc-history-list")
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .overflow_y_scroll()
            .track_scroll(&self.history_scroll);
        if self.history.is_empty() {
            list = list.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.))
                    .text_color(self.secondary())
                    .child(say("No calculations yet")),
            );
        } else {
            for (index, entry) in self.history.iter().enumerate() {
                list = list.child(self.history_row(index, entry, cx));
            }
        }
        if sheet {
            list.pb(px(4.))
        } else {
            list.pr(px(2.))
        }
    }

    fn history_header(&self, cx: &mut Context<Self>) -> Div {
        let mut header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .pb(px(6.))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(self.ink())
                    .child(say("History")),
            );
        if !self.history.is_empty() {
            header = header.child(
                div()
                    .id("calc-history-clear")
                    .h(px(30.))
                    .px(px(12.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(control_fill(&self.look))
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(self.secondary())
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.clear_history(cx)))
                    .child(say("Clear")),
            );
        }
        header
    }

    fn history_panel(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        island(&self.look)
            .id("calc-history")
            .flex()
            .flex_col()
            .p(px(12.))
            .overflow_hidden()
            .child(self.history_header(cx))
            .child(self.history_list(false, cx))
    }

    fn history_layer(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !self.history_open {
            return None;
        }
        let now = Instant::now();
        let appear = self.overlay_appear(now);
        let sheet_h = (self.viewport.1 * 0.6).clamp(260.0, 620.0);
        let sheet = modal_sheet(&self.look)
            .id("calc-history-sheet")
            .h(px(sheet_h))
            .px(px(INSET))
            .pt(px(18.))
            .pb(px(GESTURE_INSET + INSET))
            .flex()
            .flex_col()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div().w_full().flex().justify_center().mb(px(10.)).child(
                    div()
                        .w(px(36.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(color(self.look.palette.foreground, 0.22)),
                ),
            )
            .child(self.history_header(cx))
            .child(self.history_list(true, cx));
        let mut layer = modal_layer(motion::DIM_ALPHA * appear)
            .id("calc-history-layer")
            .flex()
            .flex_col()
            .justify_end()
            .on_click(cx.listener(|this, _, _, cx| this.close_history(cx)));
        layer = layer.child(
            div()
                .relative()
                .top(px(motion::BOTTOM_TRAVEL * (1.0 - appear)))
                .opacity(appear)
                .child(sheet),
        );
        Some(
            div()
                .id("calc-history-modal")
                .absolute()
                .inset_0()
                .child(layer),
        )
    }
}

impl Render for Calculator {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        self.viewport = (f32::from(viewport.width), f32::from(viewport.height));
        let now = Instant::now();
        self.settle_overlay(now);
        self.eval_spring.advance(now);
        denial_look_gpui::motion::drive(window, self.animating(now));

        let (vw, vh) = self.viewport;
        let landscape = vw >= 640.0 && vw > vh * 1.15;
        let content_top = self.status_top + INSET + GROUP_HEIGHT + ISLAND_GAP;
        let content_h = (vh - content_top - (GESTURE_INSET + INSET)).max(120.0);
        let content_w = (vw - 2.0 * INSET).max(120.0);

        let display = self.display_island(landscape, now, cx);
        let keypad = self.keypad(landscape, now, cx);

        let content = if landscape {
            let side_w = ((content_w - ISLAND_GAP) * 0.35).clamp(190.0, 310.0);
            let display_h = (content_h * 0.48).clamp(124.0, 230.0);
            let side = div()
                .w(px(side_w))
                .h(px(content_h))
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(ISLAND_GAP))
                .child(display.h(px(display_h)))
                .child(self.history_panel(cx).flex_1().min_h(px(0.)));
            div()
                .absolute()
                .left(px(INSET))
                .right(px(INSET))
                .top(px(content_top))
                .h(px(content_h))
                .flex()
                .flex_row()
                .gap(px(ISLAND_GAP))
                .child(side)
                .child(keypad.flex_1().h_full().min_w(px(0.)))
        } else {
            let display_h = (content_h * 0.28).clamp(160.0, 240.0);
            div()
                .absolute()
                .left(px(INSET))
                .right(px(INSET))
                .top(px(content_top))
                .h(px(content_h))
                .flex()
                .flex_col()
                .gap(px(ISLAND_GAP))
                .child(display.h(px(display_h)))
                .child(keypad.flex_1().min_h(px(0.)))
        };

        let top = self.top_bar(landscape, cx);
        let sheet = self.history_layer(cx);

        let mut root = div()
            .id("calculator-root")
            .size_full()
            .relative()
            .key_context("Calculator")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::back))
            .on_key_down(cx.listener(Self::key_down))
            .bg(backing(&self.look))
            .font(self.font.clone())
            .text_color(self.ink())
            .child(content)
            .child(top);
        if let Some(sheet) = sheet {
            root = root.child(sheet);
        }
        root
    }
}

fn is_operator(ch: char) -> bool {
    matches!(ch, '+' | '−' | '-' | '×' | '*' | '÷' | '/')
}

/// Keeps the end of a long string, which is the part a calculator display is
/// read for, with a leading ellipsis when it was cut.
fn fit_left(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    let keep = max_chars.saturating_sub(1).max(1);
    let tail: String = text.chars().skip(count - keep).collect();
    format!("…{tail}")
}

// ------------------------------------------------------------- persistence

fn history_path() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
        })?;
    Some(state.join("denial-calculator/history.json"))
}

fn load_history() -> Vec<HistoryEntry> {
    let Some(path) = history_path() else {
        return Vec::new();
    };
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    let mut history: Vec<HistoryEntry> = serde_json::from_slice(&bytes).unwrap_or_default();
    history.truncate(MAX_HISTORY);
    history
}

fn save_history(history: &[HistoryEntry]) {
    let Some(path) = history_path() else {
        return;
    };
    let Some(parent) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    if let Ok(json) = serde_json::to_vec(history) {
        let _ = std::fs::write(path, json);
    }
}

fn window_options(cx: &App, fullscreen: bool) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(540.), px(1100.)), cx);
    WindowOptions {
        window_bounds: Some(if fullscreen {
            WindowBounds::Fullscreen(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        }),
        window_background: WindowBackgroundAppearance::Transparent,
        titlebar: Some(gpui::TitlebarOptions {
            title: Some("Calculator".into()),
            ..Default::default()
        }),
        app_id: Some("io.github.coffeecode3d.Calculator".into()),
        ..Default::default()
    }
}

fn main() {
    let fullscreen = std::env::args().skip(1).any(|arg| arg == "--fullscreen");
    application()
        .with_assets(denial_look_gpui::Assets)
        .run(move |cx: &mut App| {
            denial_look_gpui::zoom_app(denial_look::Surface::Window);
            cx.bind_keys([
                KeyBinding::new("back", Back, None),
                KeyBinding::new("escape", Back, None),
            ]);
            denial_look_gpui::input::bind_keys(cx);
            let opened = cx.open_window(window_options(cx, fullscreen), |window, cx| {
                cx.new(|cx| Calculator::new(window, cx))
            });
            opened.detach();
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.activate(true);
        });
}
