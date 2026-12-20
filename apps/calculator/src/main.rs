//! Calculator for Denial phones: a standard keypad with live results and a
//! tappable history, drawn with the shell's own glass, islands and motion.

mod eval;
mod reals;

use std::ops::Range;
use std::path::PathBuf;
use std::time::Instant;

use denial_look::mobile::{GESTURE_INSET, GROUP_HEIGHT, ISLAND_GAP};
use denial_look::{
    INSET, Look, SettingsWatch, Spring, Tween, decelerate, floating, motion, springs,
};
use denial_look_gpui::motion::Shake;
use denial_look_gpui::{
    Icon, backing, chip, color, control_fill, control_radius, glass_group, icon, island,
    modal_layer, modal_sheet, say, solid,
};
use gpui::{
    AnyElement, App, AsyncApp, Bounds, ClipboardItem, Context, Div, ElementId, FocusHandle,
    Focusable, Font, FontWeight, Hsla, KeyBinding, KeyDownEvent, MouseButton, Render, ScrollDelta,
    ScrollEvent, Stateful, Subscription, Task, UniformListScrollHandle, WeakEntity, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, actions, div, prelude::*, px,
    relative, size, uniform_list,
};
use gpui_platform::application;
use serde::{Deserialize, Serialize};

use crate::eval::{AngleMode, CalcError, evaluate, format_number, format_window, pretty};
use crate::reals::Complex;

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
    Insert(&'static str),
    ToggleAngle,
    ToggleInv,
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

/// Everything the display's text depends on. The display is worked out
/// again only when one of these changes, never on a frame where only
/// motion moved (denial-apps AGENTS.md, "Render builds, it never
/// computes"): the live preview evaluates the whole expression.
#[derive(Clone, PartialEq)]
struct DisplayKey {
    input: String,
    error: Option<CalcError>,
    just_evaluated: bool,
    last_expression: Option<String>,
    result_rev: u64,
    result_scroll: usize,
    angle_mode: AngleMode,
    max_main: usize,
}

#[derive(Clone, Copy, Default)]
enum Tone {
    #[default]
    Secondary,
    Accent,
    Error,
}

/// The display's text as last worked out, and what it was worked out from.
#[derive(Default)]
struct Display {
    key: Option<DisplayKey>,
    main: String,
    sub: String,
    sub_tone: Tone,
    can_left: bool,
    can_right: bool,
    exact_chip: Option<String>,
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
    /// Exact Boehm `Complex` result for chaining and scrollable precision.
    last_result: Option<Complex>,
    /// Counts changes of `last_result`, for the display cache.
    result_rev: u64,
    /// The display's text, kept until what it shows changes.
    display: Display,
    /// Horizontal digit scroll offset into the current `last_result` (Boehm CACM 2017).
    result_scroll: usize,
    /// Scientific keypad visibility.
    scientific: bool,
    /// Inverse trig mode (`sin⁻¹`, `cos⁻¹`, `tan⁻¹`) in Scientific keypad.
    sci_inv: bool,
    /// Radian / Degree angle mode.
    angle_mode: AngleMode,
    /// Inline LaTeX command buffer opened by typing `\`.
    latex_buf: Option<String>,
    error: Option<CalcError>,
    history: Vec<HistoryEntry>,
    history_cursor: Option<usize>,
    history_scroll: UniformListScrollHandle,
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
            result_rev: 0,
            display: Display::default(),
            result_scroll: 0,
            scientific: false,
            sci_inv: false,
            angle_mode: AngleMode::Rad,
            latex_buf: None,
            error: None,
            history: load_history(),
            history_cursor: None,
            history_scroll: UniformListScrollHandle::new(),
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

    fn set_result(&mut self, result: Option<Complex>) {
        self.last_result = result;
        self.result_rev = self.result_rev.wrapping_add(1);
    }

    fn clear(&mut self) {
        self.input.clear();
        self.just_evaluated = false;
        self.last_expression = None;
        self.set_result(None);
        self.result_scroll = 0;
        self.history_cursor = None;
        self.latex_buf = None;
        self.error = None;
    }

    fn backspace(&mut self) {
        self.error = None;
        self.result_scroll = 0;
        self.history_cursor = None;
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
        self.result_scroll = 0;
        self.history_cursor = None;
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
        self.result_scroll = 0;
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
        self.result_scroll = 0;
        if self.input.is_empty() {
            if op == '−' {
                self.input.push('−');
            }
            return;
        }
        if self.just_evaluated {
            // Reuse exact `Ans` when the previous result is non-terminating so
            // chaining `(1÷3)×3` or `(√17)^2` never loses precision!
            let base = if let Some(res) = &self.last_result {
                if res.digits_required().is_some() {
                    pretty(&format_number(res))
                } else {
                    "Ans".to_owned()
                }
            } else {
                self.input.clone()
            };
            self.input = base;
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
        self.history_cursor = None;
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

    fn type_open_paren(&mut self) {
        self.error = None;
        self.result_scroll = 0;
        self.history_cursor = None;
        if self.just_evaluated {
            self.input.clear();
            self.just_evaluated = false;
            self.last_expression = None;
        }
        let last = self.input.chars().last();
        if last.is_some_and(|c| c.is_ascii_digit() || c == ')' || c == 'π' || c == 'e' || c == 's')
        {
            self.input.push_str("×(");
        } else {
            self.input.push('(');
        }
    }

    fn type_close_paren(&mut self) {
        self.error = None;
        self.result_scroll = 0;
        self.history_cursor = None;
        let open = self.input.chars().filter(|c| *c == '(').count();
        let close = self.input.chars().filter(|c| *c == ')').count();
        if open > close
            && !self
                .input
                .chars()
                .last()
                .is_some_and(|c| is_operator(c) || c == '(')
        {
            self.input.push(')');
        }
    }

    fn step_history(&mut self, delta: isize) {
        if self.history.is_empty() {
            return;
        }
        let next = match self.history_cursor {
            None if delta > 0 => Some(0),
            None => return,
            Some(idx) => {
                let target = idx as isize + delta;
                if target < 0 {
                    self.history_cursor = None;
                    self.clear();
                    return;
                }
                Some((target as usize).min(self.history.len() - 1))
            }
        };
        if let Some(idx) = next {
            self.history_cursor = Some(idx);
            if let Some(entry) = self.history.get(idx).cloned() {
                self.input = entry.expr;
                self.last_expression = Some(format!("= {}", entry.result));
                self.just_evaluated = false;
                self.result_scroll = 0;
                self.error = None;
            }
        }
    }

    fn copy_current(&self, include_expr: bool, cx: &mut Context<Self>) {
        let value = if self.just_evaluated {
            self.last_result
                .as_ref()
                .map(|r| {
                    if self.result_scroll > 0 {
                        format_window(r, 32, self.result_scroll).text
                    } else {
                        format_number(r)
                    }
                })
                .unwrap_or_else(|| self.input.replace('−', "-"))
        } else if self.input.is_empty() {
            "0".to_owned()
        } else {
            self.input.replace('−', "-")
        };
        let text = if include_expr {
            if let Some(expr) = &self.last_expression {
                format!("{} = {}", expr.replace('−', "-"), value)
            } else {
                value
            }
        } else {
            value
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        self.error = None;
        self.result_scroll = 0;
        self.history_cursor = None;
        let mut i = 0;
        while i < trimmed.len() {
            let rest = &trimmed[i..];
            let matched_fn = [
                ("sin⁻¹(", "sin⁻¹("),
                ("cos⁻¹(", "cos⁻¹("),
                ("tan⁻¹(", "tan⁻¹("),
                ("asin(", "sin⁻¹("),
                ("acos(", "cos⁻¹("),
                ("atan(", "tan⁻¹("),
                ("sqrt(", "√("),
                ("sin(", "sin("),
                ("cos(", "cos("),
                ("tan(", "tan("),
                ("log(", "log("),
                ("ln(", "ln("),
                ("Ans", "Ans"),
                ("ans", "Ans"),
                ("pi", "π"),
                ("PI", "π"),
            ]
            .iter()
            .find(|(pat, _)| rest.starts_with(pat))
            .copied();
            if let Some((pat, insert)) = matched_fn {
                self.type_insert(insert);
                i += pat.len();
                continue;
            }
            let Some(ch) = rest.chars().next() else {
                break;
            };
            i += ch.len_utf8();
            match ch {
                '0'..='9' => self.type_digit(ch),
                '.' => self.type_dot(),
                '+' => self.type_operator('+'),
                '-' | '−' => self.type_operator('−'),
                '*' | '×' => self.type_operator('×'),
                '/' | '÷' => self.type_operator('÷'),
                '^' => self.type_insert("^"),
                '%' => self.type_percent(),
                '(' => self.type_open_paren(),
                ')' => self.type_close_paren(),
                'π' => self.type_insert("π"),
                'e' => self.type_insert("e"),
                'i' => self.type_insert("i"),
                '√' => self.type_insert("√("),
                _ => {}
            }
        }
    }

    fn toggle_sign(&mut self) {
        self.error = None;
        self.result_scroll = 0;
        if self.just_evaluated {
            let base = self
                .last_result
                .as_ref()
                .map(|r| {
                    if r.digits_required().is_some() {
                        format_number(r)
                    } else {
                        "Ans".to_owned()
                    }
                })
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

    fn type_insert(&mut self, snippet: &'static str) {
        self.error = None;
        self.result_scroll = 0;
        let postfix = matches!(snippet, "^" | "^2");
        if self.just_evaluated {
            if postfix {
                let base = self
                    .last_result
                    .as_ref()
                    .map(|r| {
                        if r.digits_required().is_some() {
                            pretty(&format_number(r))
                        } else {
                            "Ans".to_owned()
                        }
                    })
                    .unwrap_or_else(|| self.input.clone());
                self.input = base;
            } else {
                self.input.clear();
            }
            self.just_evaluated = false;
            self.last_expression = None;
        }
        if snippet == "Ans" && self.last_result.is_none() {
            return;
        }
        self.input.push_str(snippet);
    }

    fn scroll_result(&mut self, delta: isize) {
        if !self.just_evaluated {
            return;
        }
        let Some(res) = &self.last_result else {
            return;
        };
        let next = if delta >= 0 {
            self.result_scroll.saturating_add(delta as usize)
        } else {
            self.result_scroll.saturating_sub(delta.unsigned_abs())
        };
        let w = format_window(res, 16, next);
        self.result_scroll = match w.max_scroll {
            Some(max) => next.min(max),
            None => next.min(2000),
        };
    }

    fn equals(&mut self) {
        if self.input.trim().is_empty() {
            return;
        }
        let expression = self.input.clone();
        match evaluate(&expression, self.angle_mode, self.last_result.as_ref()) {
            Ok(value) => {
                let result = format_number(&value);
                let pretty_result = pretty(&result);
                self.set_result(Some(value));
                self.result_scroll = 0;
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
                self.history_cursor = None;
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
            KeyAction::Insert(s) => self.type_insert(s),
            KeyAction::ToggleAngle => self.angle_mode = self.angle_mode.toggle(),
            KeyAction::ToggleInv => self.sci_inv = !self.sci_inv,
        }
    }

    fn tap_key(&mut self, id: &'static str, action: KeyAction, cx: &mut Context<Self>) {
        self.latex_buf = None;
        self.pressed = None;
        self.flash = Some(FlashKey {
            id,
            tween: self.look.tween(180),
        });
        self.apply(action);
        cx.notify();
    }

    fn commit_latex(&mut self) -> Option<&'static str> {
        let buf = self.latex_buf.take()?;
        let (_, insert) = resolve_latex(&buf)?;
        match insert {
            "×" => self.type_operator('×'),
            "÷" => self.type_operator('÷'),
            _ => self.type_insert(insert),
        }
        Some(insert)
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let primary = keystroke.modifiers.control || keystroke.modifiers.platform;
        let shift = keystroke.modifiers.shift;
        let key = keystroke.key.as_str();

        // Inline LaTeX command mode (`\pi`, `\sqrt`, `\sin`, ...)
        if self.latex_buf.is_some() && !primary && !keystroke.modifiers.alt {
            match key {
                "escape" => {
                    self.latex_buf = None;
                    cx.notify();
                    return;
                }
                "backspace" => {
                    if let Some(buf) = &mut self.latex_buf {
                        if buf.pop().is_none() {
                            self.latex_buf = None;
                        }
                    }
                    cx.notify();
                    return;
                }
                "enter" | "return" | "kp_enter" | "tab" | "space" => {
                    self.commit_latex();
                    cx.notify();
                    return;
                }
                _ => {}
            }
            if let Some(ch) = keystroke.key_char.as_deref().and_then(|s| s.chars().next()) {
                if ch.is_ascii_alphabetic() {
                    if let Some(buf) = &mut self.latex_buf {
                        buf.push(ch.to_ascii_lowercase());
                    }
                    cx.notify();
                    return;
                }
                if ch == ' ' {
                    self.commit_latex();
                    cx.notify();
                    return;
                }
                if ch == '(' {
                    let inserted = self.commit_latex();
                    if !inserted.is_some_and(|s| s.ends_with('(')) {
                        self.type_open_paren();
                    }
                    cx.notify();
                    return;
                }
                if ch == '\\' {
                    self.latex_buf = Some(String::new());
                    cx.notify();
                    return;
                }
            }
            // Any other math key (digit, operator, `)`, `=`) auto-commits the command
            // and falls through so `\pi+1` or `\sqrt2` works seamlessly.
            self.commit_latex();
        }

        // History drawer toggle works whether the drawer is open or closed.
        if primary && !keystroke.modifiers.alt && key == "h" {
            if self.history_open {
                self.close_history(cx);
            } else {
                self.open_history(cx);
            }
            return;
        }

        if self.history_open {
            if !primary && !keystroke.modifiers.alt {
                if let Some(ch) = keystroke.key_char.as_deref().and_then(|s| s.chars().next()) {
                    if let Some(d) = ch.to_digit(10) {
                        if d >= 1 {
                            self.reuse_history((d - 1) as usize, cx);
                            return;
                        }
                    }
                }
            }
            return;
        }

        // Ctrl / Cmd shortcuts
        if primary && !keystroke.modifiers.alt {
            match key {
                "c" => {
                    self.copy_current(shift, cx);
                    return;
                }
                "x" => {
                    self.copy_current(false, cx);
                    self.clear();
                    cx.notify();
                    return;
                }
                "v" => {
                    self.paste_clipboard(cx);
                    cx.notify();
                    return;
                }
                "l" => {
                    self.tap_key("calc-ac", KeyAction::Clear, cx);
                    return;
                }
                "backspace" | "delete" => {
                    if shift {
                        self.clear_history(cx);
                    } else {
                        self.tap_key("calc-ac", KeyAction::Clear, cx);
                    }
                    return;
                }
                "m" => {
                    self.scientific = !self.scientific;
                    cx.notify();
                    return;
                }
                "1" => {
                    self.scientific = false;
                    cx.notify();
                    return;
                }
                "2" => {
                    self.scientific = true;
                    cx.notify();
                    return;
                }
                "d" => {
                    self.angle_mode = self.angle_mode.toggle();
                    cx.notify();
                    return;
                }
                "i" => {
                    self.sci_inv = !self.sci_inv;
                    cx.notify();
                    return;
                }
                "a" => {
                    self.type_insert("Ans");
                    cx.notify();
                    return;
                }
                _ => return,
            }
        }
        if keystroke.modifiers.alt {
            return;
        }

        // Special / navigation / function keys
        match key {
            "backspace" => {
                self.backspace();
                cx.notify();
                return;
            }
            "delete" => {
                self.tap_key("calc-ac", KeyAction::Clear, cx);
                return;
            }
            "enter" | "return" | "kp_enter" => {
                self.tap_key("calc-equals", KeyAction::Equals, cx);
                return;
            }
            "right" => {
                if self.just_evaluated {
                    self.scroll_result(if shift { 12 } else { 3 });
                    cx.notify();
                }
                return;
            }
            "left" => {
                if self.just_evaluated {
                    self.scroll_result(if shift { -12 } else { -3 });
                    cx.notify();
                }
                return;
            }
            "pagedown" => {
                if self.just_evaluated {
                    self.scroll_result(10);
                    cx.notify();
                }
                return;
            }
            "pageup" => {
                if self.just_evaluated {
                    self.scroll_result(-10);
                    cx.notify();
                }
                return;
            }
            "home" => {
                if self.just_evaluated && self.result_scroll != 0 {
                    self.result_scroll = 0;
                    cx.notify();
                }
                return;
            }
            "up" => {
                self.step_history(1);
                cx.notify();
                return;
            }
            "down" => {
                self.step_history(-1);
                cx.notify();
                return;
            }
            "f2" => {
                self.scientific = !self.scientific;
                cx.notify();
                return;
            }
            "f3" => {
                self.angle_mode = self.angle_mode.toggle();
                cx.notify();
                return;
            }
            "f4" => {
                self.sci_inv = !self.sci_inv;
                cx.notify();
                return;
            }
            "f9" => {
                self.tap_key("calc-sign", KeyAction::Sign, cx);
                return;
            }
            "backslash" => {
                self.latex_buf = Some(String::new());
                cx.notify();
                return;
            }
            "escape" => return,
            _ => {}
        }

        let named = match key {
            "plus" | "kp_add" => Some('+'),
            "minus" | "kp_subtract" => Some('-'),
            "multiply" | "asterisk" | "kp_multiply" => Some('*'),
            "divide" | "slash" | "kp_divide" => Some('/'),
            "period" | "decimal" | "kp_decimal" => Some('.'),
            "equal" | "kp_equal" => Some('='),
            "percent" => Some('%'),
            "parenleft" => Some('('),
            "parenright" => Some(')'),
            "kp_0" => Some('0'),
            "kp_1" => Some('1'),
            "kp_2" => Some('2'),
            "kp_3" => Some('3'),
            "kp_4" => Some('4'),
            "kp_5" => Some('5'),
            "kp_6" => Some('6'),
            "kp_7" => Some('7'),
            "kp_8" => Some('8'),
            "kp_9" => Some('9'),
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
                    let id = match ch {
                        '0' => "calc-0",
                        '1' => "calc-1",
                        '2' => "calc-2",
                        '3' => "calc-3",
                        '4' => "calc-4",
                        '5' => "calc-5",
                        '6' => "calc-6",
                        '7' => "calc-7",
                        '8' => "calc-8",
                        _ => "calc-9",
                    };
                    self.tap_key(id, KeyAction::Digit(ch), cx);
                    handled = true;
                }
                '.' | ',' => {
                    self.tap_key("calc-dot", KeyAction::Dot, cx);
                    handled = true;
                }
                '+' => {
                    self.tap_key("calc-plus", KeyAction::Operator('+'), cx);
                    handled = true;
                }
                '-' | '−' => {
                    self.tap_key("calc-minus", KeyAction::Operator('−'), cx);
                    handled = true;
                }
                '*' | '×' | 'x' | 'X' => {
                    self.tap_key("calc-multiply", KeyAction::Operator('×'), cx);
                    handled = true;
                }
                '/' | '÷' => {
                    self.tap_key("calc-divide", KeyAction::Operator('÷'), cx);
                    handled = true;
                }
                '%' => {
                    self.tap_key("calc-percent", KeyAction::Percent, cx);
                    handled = true;
                }
                '(' => {
                    self.type_open_paren();
                    handled = true;
                }
                ')' => {
                    self.type_close_paren();
                    handled = true;
                }
                '=' => {
                    self.tap_key("calc-equals", KeyAction::Equals, cx);
                    handled = true;
                }
                'c' | 'C' => {
                    self.tap_key("calc-ac", KeyAction::Clear, cx);
                    handled = true;
                }
                '~' | '_' => {
                    self.tap_key("calc-sign", KeyAction::Sign, cx);
                    handled = true;
                }
                '^' => {
                    self.type_insert("^");
                    handled = true;
                }
                '@' | '²' => {
                    self.type_insert("^2");
                    handled = true;
                }
                'p' | 'P' | 'π' => {
                    self.type_insert("π");
                    handled = true;
                }
                'e' => {
                    self.type_insert("e");
                    handled = true;
                }
                'E' => {
                    self.type_insert("e^(");
                    handled = true;
                }
                's' => {
                    self.type_insert(if self.sci_inv { "sin⁻¹(" } else { "sin(" });
                    handled = true;
                }
                'S' => {
                    self.type_insert("sin⁻¹(");
                    handled = true;
                }
                'o' => {
                    self.type_insert(if self.sci_inv { "cos⁻¹(" } else { "cos(" });
                    handled = true;
                }
                'O' => {
                    self.type_insert("cos⁻¹(");
                    handled = true;
                }
                't' => {
                    self.type_insert(if self.sci_inv { "tan⁻¹(" } else { "tan(" });
                    handled = true;
                }
                'T' => {
                    self.type_insert("tan⁻¹(");
                    handled = true;
                }
                'r' | 'q' | '√' => {
                    self.type_insert("√(");
                    handled = true;
                }
                'l' => {
                    self.type_insert("ln(");
                    handled = true;
                }
                'L' => {
                    self.type_insert("log(");
                    handled = true;
                }
                'a' | 'A' => {
                    self.type_insert("Ans");
                    handled = true;
                }
                'd' | 'D' => {
                    self.angle_mode = self.angle_mode.toggle();
                    handled = true;
                }
                'i' | 'I' => {
                    self.type_insert("i");
                    handled = true;
                }
                '\\' => {
                    self.latex_buf = Some(String::new());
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
        // Re-evaluate the saved expression so we recover full exact `UnifiedReal` precision!
        let exact = evaluate(&entry.expr, self.angle_mode, None)
            .ok()
            .or_else(|| Complex::from_decimal_str(&entry.result.replace('−', "-")).ok());
        self.input = entry.result.clone();
        self.last_expression = Some(entry.expr);
        self.set_result(exact);
        self.result_scroll = 0;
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
        self.history_scroll = UniformListScrollHandle::new();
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
        if self.latex_buf.is_some() {
            self.latex_buf = None;
            cx.notify();
        } else if self.history_open {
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

    fn mode_switcher(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let std_label = if compact { "Std" } else { "Standard" };
        let sci_label = if compact { "Sci" } else { "Scientific" };
        let seg = |id: &'static str, label: &'static str, active: bool, target_sci: bool| {
            let (bg, fg, weight) = if active {
                (
                    self.accent(),
                    solid(self.look.on_accent),
                    FontWeight::SEMIBOLD,
                )
            } else {
                (
                    color(self.look.palette.foreground, 0.0),
                    self.secondary(),
                    FontWeight::MEDIUM,
                )
            };
            div()
                .id(id)
                .h(px(30.))
                .px(px(if compact { 10. } else { 12. }))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(bg)
                .text_size(px(12.))
                .font_weight(weight)
                .text_color(fg)
                .whitespace_nowrap()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.scientific != target_sci {
                        this.scientific = target_sci;
                        cx.notify();
                    }
                }))
                .child(say(label))
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .p(px(3.))
            .gap(px(2.))
            .rounded_full()
            .bg(color(self.look.palette.control, 0.78))
            .border(px(floating::EDGE_WIDTH))
            .border_color(color(
                self.look.palette.foreground,
                self.look.palette.edge_alpha,
            ))
            .child(seg("calc-mode-std", std_label, !self.scientific, false))
            .child(seg("calc-mode-sci", sci_label, self.scientific, true))
    }

    fn top_bar(&self, landscape: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let compact_mode = self.viewport.0 < 460.0;
        let mut title_col = div()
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
            );
        if !self.history.is_empty() {
            title_col = title_col.child(
                div()
                    .text_size(px(11.))
                    .text_color(self.secondary())
                    .truncate()
                    .child(say(format!("{} saved", self.history.len()))),
            );
        }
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
            .child(title_col)
            .child(self.mode_switcher(compact_mode, cx));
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
        }
        bar
    }

    /// Works out the display's text again when something it shows changed.
    /// Called once per frame; costs a comparison unless the input, the
    /// result or its scroll moved.
    fn refresh_display(&mut self, max_main: usize) {
        let key = DisplayKey {
            input: self.input.clone(),
            error: self.error,
            just_evaluated: self.just_evaluated,
            last_expression: self.last_expression.clone(),
            result_rev: self.result_rev,
            result_scroll: self.result_scroll,
            angle_mode: self.angle_mode,
            max_main,
        };
        if self.display.key.as_ref() == Some(&key) {
            return;
        }
        let sub_width = if max_main < 17 { 20 } else { 28 };
        let typed = || {
            if self.input.is_empty() {
                "0".to_owned()
            } else {
                fit_left(&self.input, max_main)
            }
        };
        let mut display = Display::default();
        if let Some(error) = self.error {
            display.main = if self.just_evaluated && !self.input.is_empty() {
                self.input.clone()
            } else {
                typed()
            };
            display.sub = fit_left(error.message(), sub_width);
            display.sub_tone = Tone::Error;
        } else if self.just_evaluated {
            if let Some(expr) = self
                .last_expression
                .as_deref()
                .filter(|expr| !expr.is_empty())
            {
                display.sub = fit_left(&format!("{expr} ="), sub_width);
            }
            if let Some(res) = &self.last_result {
                let w = format_window(res, max_main, self.result_scroll);
                display.main = pretty(&w.text);
                display.can_left = w.can_scroll_left;
                display.can_right = w.can_scroll_right;
                display.exact_chip = res.exact_symbolic_label();
            } else {
                display.main = self.input.clone();
            }
        } else {
            display.main = typed();
            if let Some(value) =
                eval::preview(&self.input, self.angle_mode, self.last_result.as_ref())
            {
                display.sub = fit_left(&format!("= {}", pretty(&value)), sub_width);
                display.sub_tone = Tone::Accent;
            }
        }
        display.key = Some(key);
        self.display = display;
    }

    fn tone(&self, tone: Tone) -> Hsla {
        match tone {
            Tone::Secondary => self.secondary(),
            Tone::Accent => self.accent(),
            Tone::Error => self.error_color(),
        }
    }

    fn display_island(
        &self,
        landscape: bool,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let shown = &self.display;
        let (main, sub, sub_color) = (
            shown.main.clone(),
            shown.sub.clone(),
            self.tone(shown.sub_tone),
        );
        let (can_left, can_right) = (shown.can_left, shown.can_right);
        let main_color = if self.input.is_empty() && self.error.is_none() {
            self.secondary()
        } else {
            self.ink()
        };
        let base = if landscape { 34.0 } else { 48.0 };
        let len = main.chars().count().max(1);
        let raised = self.eval_spring.value().clamp(0.8, 1.05);
        let mut main_size = if len > 10 {
            (base * 10.0 / len as f32).max(20.0)
        } else {
            base
        };
        main_size *= 0.94 + 0.06 * raised;
        let pad = if landscape { 12.0 } else { 16.0 };
        let shake = self.shake.offset(now);
        let backspace_enabled = !self.input.is_empty() || self.error.is_some();
        let exact_chip = self.display.exact_chip.clone();
        let mut header_left = div().flex().items_center().gap(px(6.));
        if let Some(buf) = &self.latex_buf {
            let (label, accent_tint) = if buf.is_empty() {
                ("\\ …".to_owned(), true)
            } else if let Some((_, sym)) = resolve_latex(buf) {
                (format!("\\{buf} → {sym}"), true)
            } else {
                (format!("\\{buf} ?"), false)
            };
            let mut latex_chip = chip(&self.look).child(label);
            if accent_tint {
                latex_chip = latex_chip
                    .bg(color(self.look.accent, 0.28))
                    .border_color(color(self.look.accent, 0.45))
                    .text_color(solid(self.look.accent_text));
            } else {
                latex_chip = latex_chip.text_color(self.error_color());
            }
            header_left = header_left.child(latex_chip);
        }
        if !self.scientific && self.angle_mode == AngleMode::Deg {
            header_left = header_left.child(chip(&self.look).child(say("DEG")));
        }
        if let Some(sym) = exact_chip {
            header_left = header_left.child(chip(&self.look).child(say(format!("= {sym}"))));
        }
        let mut header_right = div().flex().items_center().gap(px(6.));
        if can_left || can_right {
            header_right = header_right
                .child(
                    div()
                        .id("calc-scroll-left")
                        .h(px(28.))
                        .px(px(8.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(control_fill(&self.look))
                        .text_size(px(12.))
                        .text_color(if can_left {
                            self.ink()
                        } else {
                            self.secondary()
                        })
                        .opacity(if can_left { 1.0 } else { 0.35 })
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.scroll_result(-4);
                            cx.notify();
                        }))
                        .child("◀"),
                )
                .child(
                    div()
                        .id("calc-scroll-right")
                        .h(px(28.))
                        .px(px(8.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(control_fill(&self.look))
                        .text_size(px(12.))
                        .text_color(if can_right {
                            self.ink()
                        } else {
                            self.secondary()
                        })
                        .opacity(if can_right { 1.0 } else { 0.35 })
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.scroll_result(4);
                            cx.notify();
                        }))
                        .child("▶"),
                );
        }
        header_right = header_right.child(self.round_button(
            "calc-backspace",
            Icon::Backspace,
            backspace_enabled,
            cx,
            |this, _| this.backspace(),
        ));
        island(&self.look)
            .id("calc-display")
            .backdrop_blur(px(floating::BACKDROP_BLUR))
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(4.))
            .p(px(pad))
            .overflow_hidden()
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                if !this.just_evaluated {
                    return;
                }
                let (dx, dy) = match event.delta {
                    ScrollDelta::Lines(p) => (p.x, p.y),
                    ScrollDelta::Pixels(p) => (f32::from(p.x) / 16.0, f32::from(p.y) / 16.0),
                };
                let delta = if dx.abs() >= dy.abs() { -dx } else { -dy };
                let step = delta.round() as isize;
                if step != 0 {
                    this.scroll_result(step * 2);
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .child(header_left)
                    .child(header_right),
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

    fn scientific_rows(&self) -> Vec<Vec<Key>> {
        let (sin_l, sin_i) = if self.sci_inv {
            ("sin⁻¹", "sin⁻¹(")
        } else {
            ("sin", "sin(")
        };
        let (cos_l, cos_i) = if self.sci_inv {
            ("cos⁻¹", "cos⁻¹(")
        } else {
            ("cos", "cos(")
        };
        let (tan_l, tan_i) = if self.sci_inv {
            ("tan⁻¹", "tan⁻¹(")
        } else {
            ("tan", "tan(")
        };
        vec![
            vec![
                Key {
                    id: "sci-angle",
                    label: self.angle_mode.label(),
                    action: KeyAction::ToggleAngle,
                },
                Key {
                    id: "sci-inv",
                    label: "INV",
                    action: KeyAction::ToggleInv,
                },
                Key {
                    id: "sci-sin",
                    label: sin_l,
                    action: KeyAction::Insert(sin_i),
                },
                Key {
                    id: "sci-cos",
                    label: cos_l,
                    action: KeyAction::Insert(cos_i),
                },
                Key {
                    id: "sci-tan",
                    label: tan_l,
                    action: KeyAction::Insert(tan_i),
                },
            ],
            vec![
                Key {
                    id: "sci-sqrt",
                    label: "√",
                    action: KeyAction::Insert("√("),
                },
                Key {
                    id: "sci-pow",
                    label: "xʸ",
                    action: KeyAction::Insert("^"),
                },
                Key {
                    id: "sci-ln",
                    label: "ln",
                    action: KeyAction::Insert("ln("),
                },
                Key {
                    id: "sci-log",
                    label: "log",
                    action: KeyAction::Insert("log("),
                },
                Key {
                    id: "sci-pi",
                    label: "π",
                    action: KeyAction::Insert("π"),
                },
            ],
            vec![
                Key {
                    id: "sci-e",
                    label: "e",
                    action: KeyAction::Insert("e"),
                },
                Key {
                    id: "sci-i",
                    label: "i",
                    action: KeyAction::Insert("i"),
                },
                Key {
                    id: "sci-sq",
                    label: "x²",
                    action: KeyAction::Insert("^2"),
                },
                Key {
                    id: "sci-ans",
                    label: "Ans",
                    action: KeyAction::Insert("Ans"),
                },
                Key {
                    id: "sci-exp",
                    label: "eˣ",
                    action: KeyAction::Insert("e^("),
                },
            ],
        ]
    }

    fn keypad(&self, landscape: bool, now: Instant, cx: &mut Context<Self>) -> Stateful<Div> {
        let pad = if landscape { 8.0 } else { 10.0 };
        let gap = if landscape { 6.0 } else { 8.0 };
        let digit_size = if landscape {
            if self.scientific { 19.0 } else { 22.0 }
        } else if self.scientific {
            23.0
        } else {
            27.0
        };
        let util_size = if landscape { 15.0 } else { 18.0 };
        let sci_size = if landscape { 13.0 } else { 15.0 };
        let radius = control_radius(&self.look);
        let key_edge = color(self.look.palette.foreground, self.look.palette.edge_alpha);
        let accent_edge = color(self.look.accent, 0.36);
        let mut grid = island(&self.look)
            .id("calc-keypad")
            .backdrop_blur(px(floating::BACKDROP_BLUR))
            .flex()
            .flex_col()
            .gap(px(gap))
            .p(px(pad));
        if self.scientific {
            for row in self.scientific_rows() {
                let mut row_div = div().flex_1().min_h(px(0.)).flex().gap(px(gap));
                for key in row {
                    let is_active = (key.id == "sci-inv" && self.sci_inv)
                        || (key.id == "sci-angle" && self.angle_mode == AngleMode::Deg);
                    let (fill, border, ink) = if is_active {
                        (
                            color(self.look.accent, 0.30),
                            accent_edge,
                            solid(self.look.accent_text),
                        )
                    } else {
                        (
                            color(self.look.palette.raised, 0.78),
                            key_edge,
                            color(self.look.palette.foreground, 0.90),
                        )
                    };
                    row_div = row_div.child(
                        div()
                            .id(key.id)
                            .flex_1()
                            .h_full()
                            .min_w(px(0.))
                            .rounded(radius)
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(fill)
                            .border(px(floating::EDGE_WIDTH))
                            .border_color(border)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tap_key(key.id, key.action, cx);
                            }))
                            .child(
                                div()
                                    .text_size(px(sci_size))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(ink)
                                    .child(key.label),
                            ),
                    );
                }
                grid = grid.child(row_div);
            }
        }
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
                let (fill, border, ink) = if is_equals {
                    (self.accent(), accent_edge, solid(self.look.on_accent))
                } else if is_operator {
                    (
                        color(self.look.accent, 0.30),
                        accent_edge,
                        solid(self.look.accent_text),
                    )
                } else if is_digit {
                    (color(self.look.palette.control, 0.88), key_edge, self.ink())
                } else {
                    (
                        color(self.look.palette.raised, 0.78),
                        key_edge,
                        color(self.look.palette.foreground, 0.90),
                    )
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
                    .border(px(floating::EDGE_WIDTH))
                    .border_color(border)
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
                            .font_weight(if is_equals || is_digit {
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

    /// The history as a virtual list: only the rows on screen are laid out
    /// (denial-apps AGENTS.md, "Lists are virtual").
    fn history_list(&self, sheet: bool, cx: &mut Context<Self>) -> AnyElement {
        if self.history.is_empty() {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.))
                .text_color(self.secondary())
                .child(say("No calculations yet"))
                .into_any_element();
        }
        let id = if sheet {
            "calc-history-sheet-list"
        } else {
            "calc-history-list"
        };
        uniform_list(
            id,
            self.history.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|index| {
                        let entry = this.history.get(index)?;
                        Some(div().pb(px(6.)).child(this.history_row(index, entry, cx)))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.history_scroll)
        .flex_1()
        .min_h(px(0.))
        .when(!sheet, |list| list.pr(px(2.)))
        .into_any_element()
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

        self.refresh_display(if landscape { 14 } else { 17 });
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

const LATEX_COMMANDS: &[(&str, &str)] = &[
    ("pi", "π"),
    ("sqrt", "√("),
    ("sin", "sin("),
    ("cos", "cos("),
    ("tan", "tan("),
    ("arcsin", "sin⁻¹("),
    ("arccos", "cos⁻¹("),
    ("arctan", "tan⁻¹("),
    ("asin", "sin⁻¹("),
    ("acos", "cos⁻¹("),
    ("atan", "tan⁻¹("),
    ("ln", "ln("),
    ("log", "log("),
    ("exp", "e^("),
    ("times", "×"),
    ("cdot", "×"),
    ("div", "÷"),
    ("ans", "Ans"),
    ("e", "e"),
    ("i", "i"),
];

fn resolve_latex(buf: &str) -> Option<(&'static str, &'static str)> {
    if buf.is_empty() {
        return None;
    }
    LATEX_COMMANDS
        .iter()
        .find(|(cmd, _)| *cmd == buf)
        .or_else(|| LATEX_COMMANDS.iter().find(|(cmd, _)| cmd.starts_with(buf)))
        .copied()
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
        app_id: Some("org.denialwm.Calculator".into()),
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
