//! The keypad, anchored on the tab bar: T9 contact and recent suggestions at
//! the top, a clean airy number display stage, sculpted circular glass keys
//! with immediate touch-down visual and haptic feedback, and a 3-column action
//! row aligned with the keys (Add/Message, Call, Backspace).

use std::collections::HashMap;
use std::ops::Range;
use std::time::{Duration, Instant};

use denial_contacts::{dialable, same_number};
use denial_look::mobile::CONTENT_EDGE;
use denial_look::words::tr;
use denial_look::{Appearance, INSET, ease_out_back, ease_out_cubic, lerp_rgb, palette};
use denial_look_gpui::{Icon, chip, color, icon, island, island_fill, shadow, solid};
use gpui::{
    BorderStyle, Bounds, Context, Div, FontWeight, HitboxBehavior, LongPressEvent, MouseButton,
    SharedString, Stateful, StyledText, TouchDragEvent, TouchPhase, Window, canvas, div,
    prelude::*, px, quad, relative, size,
};

use super::parts::{Face, Fill, Pieces, ROW_AVATAR, Segment};
use super::{Calls, Layer, Screen};
use crate::data;
use crate::haptics::Haptic;

/// The twelve keypad buttons, each with the letters under its digit.
const KEYS: [(char, &str); 12] = [
    ('1', ""),
    ('2', "ABC"),
    ('3', "DEF"),
    ('4', "GHI"),
    ('5', "JKL"),
    ('6', "MNO"),
    ('7', "PQRS"),
    ('8', "TUV"),
    ('9', "WXYZ"),
    ('*', ""),
    ('0', "+"),
    ('#', ""),
];
/// Characters the keypad holds at most.
const LONGEST: usize = 32;
/// The round Call button on the call screen (Answer / Decline / End).
pub(super) const CALL: f32 = 72.0;
/// Secondary circular action buttons beside Call (Backspace, Add/Message).
const SIDE_BUTTON: f32 = 56.0;
/// Fixed height of the number display stage so the keys never shift vertically.
const NUMBER_STAGE: f32 = 94.0;
/// The row over Call that names its SIM, while there are two.
const SIM_ROW: f32 = 36.0;
/// Suggestions shown at most.
const SUGGESTIONS: usize = 3;
/// Digits typed before names are spelled with them, and before numbers
/// that only hold them are suggested.
const SPELLED: usize = 2;
const WITHIN: usize = 3;

/// Tactile press dip duration in milliseconds.
const HOLD_DIP_MS: f32 = 65.0;
/// Smooth luminous glow fade and spring-back duration after release.
const RELEASE_MS: f32 = 250.0;
/// Safety auto-release duration if a touch-down turns into a drag-cancel.
const AUTO_RELEASE: Duration = Duration::from_millis(750);

/// Identifies a tactile circular button on the dialer or in-call keypad.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum KeyId {
    Dial(char),
    Tone(char),
    Call,
    Backspace,
    Side,
}

#[derive(Clone, Copy)]
struct PressState {
    down_at: Instant,
    released_at: Option<Instant>,
    from_touch: bool,
}

/// Visual state sampled for one circular key on a given frame.
#[derive(Clone, Copy)]
struct KeyVisual {
    /// Luminous highlight intensity (`0.0` at rest, `1.0` when pressed).
    glow: f32,
    /// Circle radius multiplier (`~0.93` depressed, springing back to `1.0`).
    scale: f32,
    /// Expanding halo progress after release (`0.0` while held, `0.0..=1.0` fading).
    ripple: f32,
}

impl KeyVisual {
    const REST: Self = Self {
        glow: 0.0,
        scale: 1.0,
        ripple: 0.0,
    };
}

/// Tracks immediate touch-down, pointer-down, and release animations for every
/// keypad key so touches have zero-latency visual feedback even though GPUI
/// synthesizes MouseDown + MouseUp in one frame at finger lift.
#[derive(Default)]
pub(super) struct KeyFeedback {
    keys: HashMap<KeyId, PressState>,
}

impl KeyFeedback {
    /// Records an immediate touch-down on `id`.
    pub(super) fn touch_down(&mut self, id: KeyId, now: Instant) {
        self.keys.insert(
            id,
            PressState {
                down_at: now,
                released_at: None,
                from_touch: true,
            },
        );
    }

    /// Records a mouse-down on `id`. Returns `false` when this event is the
    /// synthesized MouseDown from a touch tap whose touch-down was already
    /// handled, avoiding duplicate haptic pulses.
    pub(super) fn pointer_down(&mut self, id: KeyId, now: Instant) -> bool {
        if let Some(state) = self.keys.get(&id)
            && state.from_touch
            && state.released_at.is_none()
            && now.saturating_duration_since(state.down_at) < Duration::from_millis(1200)
        {
            return false;
        }
        self.keys.insert(
            id,
            PressState {
                down_at: now,
                released_at: None,
                from_touch: false,
            },
        );
        true
    }

    /// Transitions `id` into its smooth release decay if it is currently held.
    /// Returns `true` if `id` was held and updated.
    pub(super) fn release(&mut self, id: KeyId, now: Instant) -> bool {
        if let Some(state) = self.keys.get_mut(&id)
            && state.released_at.is_none()
        {
            state.released_at = Some(now);
            return true;
        }
        false
    }

    /// Fires a brief visual pulse for a hardware keyboard press.
    pub(super) fn tap(&mut self, id: KeyId, now: Instant) {
        self.keys.insert(
            id,
            PressState {
                down_at: now,
                released_at: Some(now),
                from_touch: false,
            },
        );
    }

    /// Drops animations that have already settled so idle frames cost nothing.
    pub(super) fn prune(&mut self, now: Instant, duration_scale: f32) {
        self.keys
            .retain(|_, state| state.is_running(now, duration_scale));
    }

    pub(super) fn running(&self, now: Instant, duration_scale: f32) -> bool {
        self.keys
            .values()
            .any(|state| state.is_running(now, duration_scale))
    }

    fn sample(&self, id: KeyId, now: Instant, duration_scale: f32) -> KeyVisual {
        self.keys
            .get(&id)
            .map_or(KeyVisual::REST, |state| state.sample(now, duration_scale))
    }
}

impl PressState {
    fn effective_release(&self, now: Instant) -> Option<Instant> {
        if let Some(released) = self.released_at {
            return Some(released);
        }
        let auto = self.down_at + AUTO_RELEASE;
        (now >= auto).then_some(auto)
    }

    fn is_running(&self, now: Instant, duration_scale: f32) -> bool {
        let Some(released) = self.effective_release(now) else {
            return true;
        };
        if duration_scale <= 0.0 {
            return false;
        }
        let release_ms = RELEASE_MS * duration_scale;
        now.saturating_duration_since(released).as_secs_f32() * 1000.0 < release_ms
    }

    fn sample(&self, now: Instant, duration_scale: f32) -> KeyVisual {
        if duration_scale <= 0.0 {
            return if self.effective_release(now).is_none() {
                KeyVisual {
                    glow: 1.0,
                    scale: 1.0,
                    ripple: 0.0,
                }
            } else {
                KeyVisual::REST
            };
        }
        if let Some(released) = self.effective_release(now) {
            let elapsed_ms = now.saturating_duration_since(released).as_secs_f32() * 1000.0;
            let t = (elapsed_ms / (RELEASE_MS * duration_scale)).clamp(0.0, 1.0);
            if t >= 1.0 {
                return KeyVisual::REST;
            }
            let glow = 1.0 - ease_out_cubic(t);
            let spring = ease_out_back((t * 1.25).min(1.0));
            KeyVisual {
                glow,
                scale: 0.93 + 0.07 * spring,
                ripple: ease_out_cubic(t),
            }
        } else {
            let held_ms = now.saturating_duration_since(self.down_at).as_secs_f32() * 1000.0;
            let dip = ease_out_cubic((held_ms / (HOLD_DIP_MS * duration_scale)).clamp(0.0, 1.0));
            KeyVisual {
                glow: 1.0,
                scale: 1.0 - 0.07 * dip,
                ripple: 0.0,
            }
        }
    }
}

/// Long-press callback on a circular keypad key (`0` -> `+`, Backspace -> clear).
type HoldAction = Box<dyn Fn(&mut Calls, &mut Context<Calls>) + 'static>;

/// Visual style of a sculpted circular keypad button.
#[derive(Clone, Copy)]
enum CircleStyle {
    /// Standard translucent glass/smoke digit key.
    Digit,
    /// Subtle companion action key (Backspace, Add contact, Message).
    Secondary,
    /// Solid green primary Call button.
    Call,
}

/// Adaptive layout metrics for the 3-column circular keypad.
#[derive(Clone, Copy)]
struct PadMetrics {
    key: f32,
    col_gap: f32,
    row_gap: f32,
    call: f32,
}

impl PadMetrics {
    fn dialer(width: f32, avail_height: f32) -> Self {
        let usable_w = (width - CONTENT_EDGE * 2.0).max(220.0);
        let key = (usable_w * 0.235)
            .min(avail_height * 0.128)
            .clamp(60.0, 78.0);
        Self {
            key,
            col_gap: (key * 0.30).clamp(16.0, 26.0),
            row_gap: (key * 0.17).clamp(10.0, 14.0),
            call: (key * 0.96).clamp(60.0, 74.0),
        }
    }

    fn in_call(width: f32) -> Self {
        let usable_w = (width - CONTENT_EDGE * 2.0).max(220.0);
        let key = (usable_w * 0.20).clamp(54.0, 66.0);
        Self {
            key,
            col_gap: (key * 0.30).clamp(14.0, 22.0),
            row_gap: (key * 0.16).clamp(8.0, 12.0),
            call: CALL,
        }
    }
}

/// The key `text` names, if it is one of the keypad's or the plus.
pub(super) fn key(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let key = chars.next()?;
    (chars.next().is_none() && (key.is_ascii_digit() || matches!(key, '*' | '#' | '+')))
        .then_some(key)
}

/// `number` as the keypad shows it: only what its keys type.
pub(super) fn keyable(number: &str) -> String {
    number
        .chars()
        .filter(|&c| key(c.encode_utf8(&mut [0; 4])).is_some())
        .take(LONGEST)
        .collect()
}

/// The key a letter or digit is on: a, b and c on 2, and so on, accents
/// ignored.
fn letter_key(c: char) -> Option<char> {
    let c = match c.to_lowercase().next()? {
        'à'..='å' => 'a',
        'ç' => 'c',
        'è'..='ë' => 'e',
        'ì'..='ï' => 'i',
        'ñ' => 'n',
        'ò'..='ö' | 'ø' => 'o',
        'ù'..='ü' => 'u',
        'ý' | 'ÿ' => 'y',
        c => c,
    };
    Some(match c {
        'a'..='c' => '2',
        'd'..='f' => '3',
        'g'..='i' => '4',
        'j'..='l' => '5',
        'm'..='o' => '6',
        'p'..='s' => '7',
        't'..='v' => '8',
        'w'..='z' => '9',
        '0'..='9' => c,
        _ => return None,
    })
}

/// Where `digits`, typed on the keys, spell `name` from the start of one of
/// its words on, spaces skipped: the part of `name` they cover, and whether
/// it starts at the first word.
fn spelled(name: &str, digits: &str) -> Option<(Range<usize>, bool)> {
    let starts = name.char_indices().filter(|&(at, c)| {
        c.is_alphanumeric()
            && name[..at]
                .chars()
                .next_back()
                .is_none_or(|before| !before.is_alphanumeric())
    });
    for (word, (start, _)) in starts.enumerate() {
        let mut wanted = digits.chars().peekable();
        for (at, c) in name[start..].char_indices() {
            let Some(key) = letter_key(c) else {
                continue;
            };
            if wanted.next() != Some(key) {
                break;
            }
            if wanted.peek().is_none() {
                return Some((start..start + at + c.len_utf8(), word == 0));
            }
        }
    }
    None
}

/// Where `digits` are in `number`, spaces and signs skipped: the part of
/// `number` they cover.
fn within(number: &str, digits: &str) -> Option<Range<usize>> {
    if digits.is_empty() {
        return None;
    }
    let found: Vec<(usize, char)> = number
        .char_indices()
        .filter(|(_, c)| c.is_ascii_digit())
        .collect();
    let plain: String = found.iter().map(|&(_, c)| c).collect();
    // The digits are ASCII: a byte of `plain` is a digit of `found`.
    let at = plain.find(digits)?;
    let (last, c) = found[at + digits.len() - 1];
    Some(found[at].0..last + c.len_utf8())
}

/// A contact, or a recent number no one has, that the typed digits could be.
struct Suggestion {
    contact: Option<usize>,
    number: String,
    /// Where the digits are in the name, spelled, or in the number.
    name: Option<Range<usize>>,
    digits: Option<Range<usize>>,
    /// Lower first: the very number, a name spelled from its first word or
    /// from a later one, a number holding the digits.
    rank: u8,
}

impl Calls {
    /// Immediate touch-down feedback on a circular key.
    fn touch_key(&mut self, id: KeyId, haptic: Haptic, cx: &mut Context<Self>) {
        if self.overlay.is_some() {
            return;
        }
        self.key_feedback.touch_down(id, Instant::now());
        self.haptics.play(haptic);
        cx.notify();
    }

    /// Immediate pointer-down feedback (mouse) on a circular key.
    fn pointer_down_key(&mut self, id: KeyId, haptic: Haptic, cx: &mut Context<Self>) {
        if self.overlay.is_some() {
            return;
        }
        if self.key_feedback.pointer_down(id, Instant::now()) {
            self.haptics.play(haptic);
        }
        cx.notify();
    }

    /// Releases a held key into its smooth fade/spring-back animation.
    fn release_key(&mut self, id: KeyId, cx: &mut Context<Self>) {
        if self.key_feedback.release(id, Instant::now()) {
            cx.notify();
        }
    }

    /// Completes a tap on `id`: releases an active press, or starts a brief
    /// pulse if clicked without a prior down event.
    fn finish_tap_key(&mut self, id: KeyId, cx: &mut Context<Self>) {
        let now = Instant::now();
        if !self.key_feedback.release(id, now) {
            self.key_feedback.tap(id, now);
        }
        cx.notify();
    }

    pub(super) fn press_key(&mut self, key: char, cx: &mut Context<Self>) {
        if self.typed.len() < LONGEST {
            self.typed.push(key);
        }
        cx.notify();
    }

    /// Hardware keyboard press on the keypad: inserts `key` and flashes its
    /// button on screen.
    pub(super) fn keyboard_key(&mut self, key: char, cx: &mut Context<Self>) {
        let visual_key = if key == '+' { '0' } else { key };
        self.key_feedback
            .tap(KeyId::Dial(visual_key), Instant::now());
        self.press_key(key, cx);
    }

    /// Takes the last character off the number, or all of it.
    pub(super) fn erase(&mut self, all: bool, cx: &mut Context<Self>) {
        if all {
            self.typed.clear();
        } else {
            self.typed.pop();
        }
        cx.notify();
    }

    /// Calls the number on the keypad; on an empty keypad, brings back the
    /// number called last.
    pub(super) fn dial_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.typed.is_empty() {
            if let Some(last) = &self.last_dialled {
                self.typed = keyable(last);
                cx.notify();
            }
            return;
        }
        let number = std::mem::take(&mut self.typed);
        let slot = self.sims.choice().then(|| self.keypad_sim());
        self.keypad_slot = None;
        self.dial_on(number, slot, window, cx);
    }

    /// The slot of the SIM Call on the keypad calls on: the one picked for
    /// this call, else dmail's.
    fn keypad_sim(&self) -> u8 {
        self.keypad_slot.unwrap_or(self.sims.call)
    }

    /// Names the SIM Call calls on, while there are two; a tap takes the
    /// other one for this call.
    fn sim_row(&self, live: bool, cx: &mut Context<Self>) -> Option<Div> {
        let name = self.sims.name(self.keypad_sim())?;
        let secondary = solid(self.look.palette.secondary);
        let mut pill = chip(&self.look)
            .id("call-sim")
            .px(px(14.))
            .py(px(6.))
            .gap(px(7.))
            .child(icon(Icon::Sim, px(14.), secondary))
            .child(name);
        if live {
            pill = self
                .press(pill, Fill::Clear)
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.haptics.tick();
                    this.keypad_slot = Some(this.sims.other(this.keypad_sim()));
                    cx.notify();
                }));
        }
        let row = div().h(px(SIM_ROW)).flex().items_end().justify_center();
        Some(row.child(pill))
    }

    /// Whom the typed digits could be, best first: contacts by number or by
    /// their name spelled on the keys, then recent numbers no one has.
    fn suggestions(&self) -> Vec<Suggestion> {
        let digits = data::digits(&self.typed);
        if digits.is_empty() {
            return Vec::new();
        }
        // A star, hash or plus past the start spells no name.
        let spells = digits.len() >= SPELLED
            && !self.typed.trim_start_matches('+').contains(['*', '#', '+']);
        let parts = digits.len() >= WITHIN;
        let mut found = Vec::new();
        for (index, contact) in self.people.all().iter().enumerate() {
            let Some(first) = contact.phones.first() else {
                continue;
            };
            let exact = contact
                .phones
                .iter()
                .find(|phone| same_number(&phone.number, &self.typed));
            let name = spells.then(|| spelled(&contact.name, &digits)).flatten();
            let part = parts
                .then(|| {
                    contact.phones.iter().find_map(|phone| {
                        within(&phone.number, &digits).map(|range| (phone, range))
                    })
                })
                .flatten();
            let (rank, phone, name, part) = match (exact, name, part) {
                (Some(phone), name, _) => (0, phone, name.map(|(range, _)| range), None),
                (None, Some((range, at_first)), _) => {
                    (if at_first { 1 } else { 2 }, first, Some(range), None)
                }
                (None, None, Some((phone, range))) => (3, phone, None, Some(range)),
                (None, None, None) => continue,
            };
            let digits = if rank == 0 {
                within(&phone.number, &digits)
            } else {
                part
            };
            found.push(Suggestion {
                contact: Some(index),
                number: phone.number.clone(),
                name,
                digits,
                rank,
            });
        }
        let mut seen: Vec<&str> = Vec::new();
        for call in self.log.iter() {
            let known = self.people.find(&call.number).is_some()
                || seen.iter().any(|number| same_number(number, &call.number));
            if known {
                continue;
            }
            seen.push(&call.number);
            let rank = if same_number(&call.number, &self.typed) {
                0
            } else if parts && within(&call.number, &digits).is_some() {
                3
            } else {
                continue;
            };
            found.push(Suggestion {
                contact: None,
                number: call.number.clone(),
                name: None,
                digits: within(&call.number, &digits),
                rank,
            });
        }
        // Stable: contacts keep their order by name, ahead of numbers.
        found.sort_by_key(|suggestion| suggestion.rank);
        found.truncate(SUGGESTIONS);
        found
    }

    /// The keypad's bottom zone, anchored above the tab bar.
    pub(super) fn keypad(
        &self,
        layer: Layer,
        viewport: (f32, f32),
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let live = layer.live();
        let (width, height) = viewport;
        let sim_row = self.sim_row(live, cx);
        let above = self.screen_top() + sim_row.as_ref().map_or(0.0, |_| SIM_ROW);
        let avail_h = (height - above - self.zone_inset(&Screen::Keypad, now)).max(360.);
        let metrics = PadMetrics::dialer(width, avail_h);
        let found = self.suggestions();
        let exact = found
            .first()
            .filter(|suggestion| suggestion.rank == 0)
            .and_then(|suggestion| suggestion.contact.map(|index| (index, &suggestion.number)));

        // Left action slot (under `*`): Message for an exact contact match,
        // or Add to contacts for an unknown dialable number.
        let left_action = if let Some((_, number)) = exact {
            let number = number.clone();
            Some(self.circle_action(
                "keypad-side-message",
                KeyId::Side,
                SIDE_BUTTON,
                CircleStyle::Secondary,
                Icon::Message,
                22.0,
                Haptic::Tick,
                live,
                now,
                cx,
                move |this, window, cx| this.message(&number, window, cx),
                None,
            ))
        } else if dialable(&self.typed).is_some() {
            let number = self.typed.clone();
            Some(self.circle_action(
                "keypad-side-add",
                KeyId::Side,
                SIDE_BUTTON,
                CircleStyle::Secondary,
                Icon::Plus,
                22.0,
                Haptic::Tick,
                live,
                now,
                cx,
                move |this, window, cx| this.new_contact(Some(number.clone()), window, cx),
                None,
            ))
        } else {
            None
        };

        // Center action slot (under `0`): sculpted green Call button.
        let call_btn = self.circle_action(
            "dial",
            KeyId::Call,
            metrics.call,
            CircleStyle::Call,
            Icon::Phone,
            28.0,
            Haptic::Click,
            live,
            now,
            cx,
            |this, window, cx| this.dial_typed(window, cx),
            None,
        );

        // Right action slot (under `#`): Backspace while digits are typed.
        let backspace_btn = (!self.typed.is_empty()).then(|| {
            self.circle_action(
                "backspace",
                KeyId::Backspace,
                SIDE_BUTTON,
                CircleStyle::Secondary,
                Icon::Backspace,
                22.0,
                Haptic::Tick,
                live,
                now,
                cx,
                |this, _, cx| this.erase(false, cx),
                Some(Box::new(|this: &mut Self, cx: &mut Context<Self>| {
                    this.haptics.heavy();
                    this.erase(true, cx);
                })),
            )
        });

        let slot = |child: Option<Stateful<Div>>| {
            div()
                .w(px(metrics.key))
                .h(px(metrics.call))
                .flex()
                .items_center()
                .justify_center()
                .children(child)
        };
        let actions_row = div()
            .pt(px(metrics.row_gap * 0.45))
            .pb(px(10.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(metrics.col_gap))
            .child(slot(left_action))
            .child(slot(Some(call_btn)))
            .child(slot(backspace_btn));

        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .children(
                self.suggested(&found, live, cx)
                    .map(|list| div().px(px((CONTENT_EDGE - INSET).max(0.0))).child(list)),
            )
            .child(self.number_stage(exact, live, cx))
            .child(self.circular_keys("key", metrics, false, live, now, cx))
            .children(sim_row)
            .child(actions_row)
    }

    /// Fixed-height number display stage above the keys so the circular grid
    /// never shifts vertically while typing.
    fn number_stage(
        &self,
        exact: Option<(usize, &String)>,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let stage = div()
            .h(px(NUMBER_STAGE))
            .px(px((CONTENT_EDGE - INSET).max(0.0)))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(7.));

        if self.typed.is_empty() {
            let redial = self.last_dialled.as_ref().map(|last| {
                let label = self.people.name(last).to_owned();
                let mut pill = chip(&self.look)
                    .id("redial-chip")
                    .px(px(14.))
                    .py(px(6.))
                    .gap(px(7.))
                    .child(icon(
                        Icon::Recent,
                        px(14.),
                        solid(self.look.palette.secondary),
                    ))
                    .child(div().max_w(px(260.)).truncate().child(label));
                if live {
                    let number = keyable(last);
                    pill = self.press(pill, Fill::Clear).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.haptics.tick();
                            this.typed.clone_from(&number);
                            cx.notify();
                        },
                    ));
                }
                pill
            });
            return stage.children(redial);
        }

        let size = match self.typed.chars().count() {
            0..=11 => 36.,
            12..=15 => 30.,
            16..=19 => 24.,
            _ => 20.,
        };
        let mut number_pill = island(&self.look)
            .id("typed-number")
            .max_w_full()
            .rounded(px(24.))
            .px(px(22.))
            .py(px(7.))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_size(px(size))
                    .font_weight(FontWeight::NORMAL)
                    .line_height(relative(1.12))
                    .child(self.typed.clone()),
            );
        if live {
            let copy = self.typed.clone();
            number_pill = self.long_press(number_pill, cx, move |this, cx| {
                this.haptics.tick();
                this.copy(copy.clone(), tr("Number copied"), cx);
            });
        }

        let accent_bg = color(self.look.accent, 0.16);
        let accent_ink = solid(self.look.accent_text);
        let sub_pill = match exact {
            Some((index, number)) => {
                let contact = &self.people.all()[index];
                let kind = self
                    .people
                    .kind(number)
                    .map_or(String::new(), |kind| format!(" · {}", tr(kind.label())));
                let mut pill = div()
                    .id("owner")
                    .max_w_full()
                    .px(px(12.))
                    .py(px(3.))
                    .rounded_full()
                    .bg(accent_bg)
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(accent_ink)
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .child(format!("{}{kind}", contact.name)),
                    );
                if live {
                    let who = super::Who::Contact(self.people.key(index).to_owned());
                    pill = self.press(pill, Fill::Clear).on_click(cx.listener(
                        move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open(Screen::Person(who.clone()), window, cx);
                        },
                    ));
                }
                Some(pill)
            }
            None if dialable(&self.typed).is_some() => {
                let mut pill = div()
                    .id("keypad-add-contact")
                    .max_w_full()
                    .px(px(12.))
                    .py(px(3.))
                    .rounded_full()
                    .bg(accent_bg)
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(accent_ink)
                    .child(icon(Icon::Plus, px(13.), accent_ink))
                    .child(tr("Add to contacts"));
                if live {
                    let number = self.typed.clone();
                    pill = self.press(pill, Fill::Clear).on_click(cx.listener(
                        move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.new_contact(Some(number.clone()), window, cx);
                        },
                    ));
                }
                Some(pill)
            }
            None => None,
        };

        stage.child(number_pill).children(sub_pill)
    }

    /// Whom the digits could be, on an island above the number: a tap puts
    /// their number on the keypad, their button calls it.
    fn suggested(&self, found: &[Suggestion], live: bool, cx: &mut Context<Self>) -> Option<Div> {
        if found.is_empty() {
            return None;
        }
        let marks = self.mark_style();
        let mut island = div();
        for (ix, suggestion) in found.iter().enumerate() {
            let segment = Segment::of(ix, found.len(), |_| ());
            let label = segment.first.then(|| tr("Suggestions").to_owned());
            let number = suggestion.number.clone();
            let marked = |text: String, range: Option<Range<usize>>| {
                StyledText::new(SharedString::from(text))
                    .with_highlights(range.map(|range| (range, marks)))
            };
            let (title, detail) = match suggestion.contact {
                Some(index) => {
                    let prefix = self
                        .people
                        .kind(&number)
                        .map_or(String::new(), |kind| format!("{} · ", tr(kind.label())));
                    let digits = suggestion
                        .digits
                        .clone()
                        .map(|range| prefix.len() + range.start..prefix.len() + range.end);
                    (
                        marked(
                            self.people.all()[index].name.clone(),
                            suggestion.name.clone(),
                        ),
                        marked(format!("{prefix}{number}"), digits),
                    )
                }
                None => (
                    marked(number.clone(), suggestion.digits.clone()),
                    marked(tr("Not in your contacts").into(), None),
                ),
            };
            let dial = number.clone();
            let mut row = self
                .segment_row(("suggestion", ix), segment)
                .py(px(8.))
                .child(self.avatar(suggestion.contact, &number, ROW_AVATAR))
                .child(self.row_text(title, None, div().truncate().child(detail)))
                .child(self.button(
                    ("suggestion-dial", ix),
                    Face::Icon(Icon::Phone),
                    Fill::Clear,
                    live,
                    cx,
                    move |this, window, cx| this.dial(dial.clone(), window, cx),
                ));
            if live {
                let typed = keyable(&number);
                row = row.on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.haptics.tick();
                    this.typed.clone_from(&typed);
                    cx.notify();
                }));
            }
            island = island.child(self.segment(segment, label, None, None, row));
        }
        Some(island)
    }

    /// The in-call DTMF keypad, using the same sculpted circular keys.
    pub(super) fn tone_keys(
        &self,
        live: bool,
        width: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let metrics = PadMetrics::in_call(width);
        self.circular_keys("tone", metrics, true, live, now, cx)
    }

    /// The 3x4 grid of sculpted circular keys, shared by the dialer and the
    /// in-call DTMF keypad.
    fn circular_keys(
        &self,
        id: &'static str,
        metrics: PadMetrics,
        in_call: bool,
        live: bool,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut grid = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(metrics.row_gap));
        for row in KEYS.chunks(3) {
            let mut line = div().flex().items_center().gap(px(metrics.col_gap));
            for &(digit, letters) in row {
                let key_id = if in_call {
                    KeyId::Tone(digit)
                } else {
                    KeyId::Dial(digit)
                };
                line = line.child(self.digit_key(
                    (id, digit as usize),
                    key_id,
                    digit,
                    letters,
                    metrics.key,
                    in_call,
                    live,
                    now,
                    cx,
                ));
            }
            grid = grid.child(line);
        }
        grid
    }

    /// One sculpted circular digit key (`0`-`9`, `*`, `#`) with instant
    /// touch-down highlight, spring depression, and haptic tick.
    #[allow(clippy::too_many_arguments)]
    fn digit_key(
        &self,
        id: impl Into<gpui::ElementId>,
        key_id: KeyId,
        digit: char,
        letters: &'static str,
        diameter: f32,
        in_call: bool,
        live: bool,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let foreground = self.look.palette.foreground;
        let sub_ink = color(foreground, 0.56);
        let is_symbol = matches!(digit, '*' | '#');
        let digit_size = match digit {
            '*' => diameter * 0.45,
            '#' => diameter * 0.36,
            _ => diameter * 0.41,
        };
        let label_content = if is_symbol {
            div()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(digit_size))
                .font_weight(FontWeight::LIGHT)
                .line_height(relative(1.0))
                .text_color(solid(foreground))
                .child(digit.to_string())
        } else {
            let sub_height = (diameter * 0.17).max(11.0);
            let sub_size = if digit == '0' { 14.0 } else { 10.0 };
            let sub_weight = if digit == '0' {
                FontWeight::MEDIUM
            } else {
                FontWeight::SEMIBOLD
            };
            div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(1.))
                .child(
                    div()
                        .text_size(px(digit_size))
                        .font_weight(FontWeight::LIGHT)
                        .line_height(relative(1.0))
                        .text_color(solid(foreground))
                        .child(digit.to_string()),
                )
                .child(
                    div()
                        .h(px(sub_height))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(sub_size))
                        .font_weight(sub_weight)
                        .text_color(sub_ink)
                        .child(letters),
                )
        };

        let long_press: Option<HoldAction> = if digit == '0' && !in_call {
            Some(Box::new(|this: &mut Self, cx: &mut Context<Self>| {
                this.haptics.heavy();
                this.press_key('+', cx);
            }))
        } else {
            None
        };

        self.sculpted_circle(
            id,
            key_id,
            diameter,
            CircleStyle::Digit,
            Haptic::Tick,
            live,
            now,
            cx,
            label_content,
            move |this, _, cx| {
                if in_call {
                    this.tone(digit, cx);
                } else {
                    this.press_key(digit, cx);
                }
            },
            long_press,
        )
    }

    /// A circular icon button (Call, Backspace, Add contact, Message) sharing
    /// the same sculpted surface and tactile feedback.
    #[allow(clippy::too_many_arguments)]
    fn circle_action(
        &self,
        id: impl Into<gpui::ElementId>,
        key_id: KeyId,
        diameter: f32,
        style: CircleStyle,
        glyph: Icon,
        glyph_size: f32,
        haptic: Haptic,
        live: bool,
        now: Instant,
        cx: &mut Context<Self>,
        on_tap: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        on_long_press: Option<HoldAction>,
    ) -> Stateful<Div> {
        let ink = match style {
            CircleStyle::Call => solid(denial_look::on(palette::CALL)),
            CircleStyle::Digit | CircleStyle::Secondary => solid(self.look.palette.foreground),
        };
        let face =
            div()
                .flex()
                .items_center()
                .justify_center()
                .child(icon(glyph, px(glyph_size), ink));
        self.sculpted_circle(
            id,
            key_id,
            diameter,
            style,
            haptic,
            live,
            now,
            cx,
            face,
            on_tap,
            on_long_press,
        )
    }

    /// Core sculpted circular key: paints the glass/smoke/call disc with
    /// spring scale depression, luminous press glow, and expanding release
    /// halo, while capturing immediate touch-down, pointer-down, tap, and
    /// optional long-press events.
    #[allow(clippy::too_many_arguments)]
    fn sculpted_circle(
        &self,
        id: impl Into<gpui::ElementId>,
        key_id: KeyId,
        diameter: f32,
        style: CircleStyle,
        haptic: Haptic,
        live: bool,
        now: Instant,
        cx: &mut Context<Self>,
        content: Div,
        on_tap: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        on_long_press: Option<HoldAction>,
    ) -> Stateful<Div> {
        let visual = self
            .key_feedback
            .sample(key_id, now, self.look.duration_scale);
        let dark = self.look.appearance == Appearance::Dark;
        let foreground = self.look.palette.foreground;
        let accent = self.look.accent;
        let edge_alpha = self.look.palette.edge_alpha;
        let light_fill = island_fill(&self.look);
        let view = cx.weak_entity();
        let long_press = on_long_press.map(std::rc::Rc::new);
        let right_press = long_press.clone();

        let disc = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                if live {
                    let touch_view = view.clone();
                    let touch_hitbox = hitbox.clone();
                    window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                        if phase.bubble()
                            && event.phase == TouchPhase::Started
                            && touch_hitbox.is_hovered(window)
                        {
                            let _ = touch_view
                                .update(cx, |this, cx| this.touch_key(key_id, haptic, cx));
                        }
                    });
                    if let Some(long_press) = long_press.clone() {
                        let hold_view = view.clone();
                        let hold_hitbox = hitbox.clone();
                        window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                            if phase.bubble()
                                && event.phase == TouchPhase::Started
                                && hold_hitbox.is_hovered(window)
                            {
                                window.prevent_default();
                                cx.stop_propagation();
                                let action = long_press.clone();
                                let _ = hold_view.update(cx, |this, cx| {
                                    this.release_key(key_id, cx);
                                    action(this, cx);
                                });
                            }
                        });
                    }
                }

                let center = bounds.center();
                let d = (diameter * visual.scale).max(1.0);
                let disc_bounds = Bounds::centered_at(center, size(px(d), px(d)));
                let radius = px(d / 2.0);
                let glow = visual.glow;

                match style {
                    CircleStyle::Call => {
                        let fill_rgb = lerp_rgb(palette::CALL, 0xFFFFFF, 0.22 * glow);
                        let rim = color(0xFFFFFF, 0.16 + 0.30 * glow);
                        window.paint_quad(quad(
                            disc_bounds,
                            radius,
                            solid(fill_rgb),
                            px(0.75),
                            rim,
                            BorderStyle::Solid,
                        ));
                    }
                    CircleStyle::Digit | CircleStyle::Secondary => {
                        let rest_alpha = match style {
                            CircleStyle::Digit => 0.095,
                            CircleStyle::Secondary => 0.065,
                            CircleStyle::Call => unreachable!(),
                        };
                        if dark {
                            let bg = color(foreground, rest_alpha + 0.23 * glow);
                            let rim = color(foreground, edge_alpha + 0.30 * glow);
                            window.paint_quad(quad(
                                disc_bounds,
                                radius,
                                bg,
                                px(0.75),
                                rim,
                                BorderStyle::Solid,
                            ));
                            if glow > 0.01 {
                                window.paint_quad(quad(
                                    disc_bounds,
                                    radius,
                                    color(accent, 0.14 * glow),
                                    px(0.),
                                    color(accent, 0.0),
                                    BorderStyle::Solid,
                                ));
                            }
                        } else {
                            let rim = color(foreground, edge_alpha + 0.20 * glow);
                            window.paint_quad(quad(
                                disc_bounds,
                                radius,
                                light_fill,
                                px(0.75),
                                rim,
                                BorderStyle::Solid,
                            ));
                            if glow > 0.01 {
                                window.paint_quad(quad(
                                    disc_bounds,
                                    radius,
                                    color(foreground, 0.15 * glow),
                                    px(0.),
                                    color(foreground, 0.0),
                                    BorderStyle::Solid,
                                ));
                                window.paint_quad(quad(
                                    disc_bounds,
                                    radius,
                                    color(accent, 0.10 * glow),
                                    px(0.),
                                    color(accent, 0.0),
                                    BorderStyle::Solid,
                                ));
                            }
                        }
                    }
                }

                // Soft expanding halo ring on release.
                if visual.ripple > 0.0 && glow > 0.01 {
                    let halo_d = diameter * (1.0 + 0.14 * visual.ripple);
                    let fade = (1.0 - visual.ripple) * (1.0 - visual.ripple);
                    let halo_color = match style {
                        CircleStyle::Call => color(palette::CALL, 0.45 * fade),
                        CircleStyle::Digit | CircleStyle::Secondary => {
                            color(foreground, 0.28 * fade)
                        }
                    };
                    window.paint_quad(quad(
                        Bounds::centered_at(center, size(px(halo_d), px(halo_d))),
                        px(halo_d / 2.0),
                        color(0x000000, 0.0),
                        px(1.5),
                        halo_color,
                        BorderStyle::Solid,
                    ));
                }
            },
        )
        .absolute()
        .inset_0();

        let mut key = div()
            .id(id)
            .relative()
            .flex_none()
            .size(px(diameter))
            .rounded_full()
            .when(matches!(style, CircleStyle::Call), |k| {
                k.shadow(shadow(&self.look))
            })
            .flex()
            .items_center()
            .justify_center()
            .child(disc)
            .child(content);

        if live {
            key = key
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.pointer_down_key(key_id, haptic, cx);
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.release_key(key_id, cx);
                    }),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.finish_tap_key(key_id, cx);
                    on_tap(this, window, cx);
                }));
            if let Some(right_press) = right_press {
                key = key.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.key_feedback.tap(key_id, Instant::now());
                        right_press(this, cx);
                    }),
                );
            }
        }
        key
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_spell_names_from_a_word_on() {
        // 4-4-8 is "giu", 7-4-6 "rin" in Rinaldi, 6-2-6 "mam".
        assert_eq!(spelled("Giulia Rinaldi", "448"), Some((0..3, true)));
        assert_eq!(spelled("Giulia Rinaldi", "746"), Some((7..10, false)));
        assert_eq!(spelled("Mamma", "626"), Some((0..3, true)));
        // Across the space, and with an accent.
        assert_eq!(spelled("Ana Lu", "26258"), Some((0..6, true)));
        assert_eq!(spelled("Élodie", "356"), Some((0..4, true)));
        assert_eq!(spelled("Marco", "99"), None);
    }

    #[test]
    fn digits_are_found_in_a_spaced_number() {
        assert_eq!(within("+44 7700 900123", "7700"), Some(4..8));
        assert_eq!(within("+44 7700 900123", "0090"), Some(6..11));
        assert_eq!(within("+44 7700 900123", "555"), None);
    }

    #[test]
    fn key_feedback_presses_immediately_and_settles_cleanly() {
        let mut feedback = KeyFeedback::default();
        let t0 = Instant::now();
        feedback.touch_down(KeyId::Dial('5'), t0);
        // Synthesized MouseDown from touch lift does not re-trigger haptics.
        assert!(!feedback.pointer_down(KeyId::Dial('5'), t0 + Duration::from_millis(40)));
        assert!(feedback.running(t0, 1.0));
        let held = feedback.sample(KeyId::Dial('5'), t0 + Duration::from_millis(65), 1.0);
        assert_eq!(held.glow, 1.0);
        assert!(held.scale < 0.95);

        let t_rel = t0 + Duration::from_millis(80);
        // Releasing an unpressed sibling key (from on_mouse_up_out) must not highlight it.
        assert!(!feedback.release(KeyId::Dial('1'), t_rel));
        assert_eq!(feedback.sample(KeyId::Dial('1'), t_rel, 1.0).glow, 0.0);

        assert!(feedback.release(KeyId::Dial('5'), t_rel));
        let mid = feedback.sample(KeyId::Dial('5'), t_rel + Duration::from_millis(120), 1.0);
        assert!(mid.glow > 0.0 && mid.glow < 1.0);
        assert!(mid.ripple > 0.0);

        let t_done = t_rel + Duration::from_millis(300);
        assert!(!feedback.running(t_done, 1.0));
        feedback.prune(t_done, 1.0);
        assert_eq!(feedback.sample(KeyId::Dial('5'), t_done, 1.0).glow, 0.0);
    }
}
