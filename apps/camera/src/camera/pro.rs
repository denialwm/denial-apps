//! Pro mode manual controls drawer: EV, Shutter speed, ISO, White Balance,
//! Manual Focus, and independent AE / AF / AWB lock chips.

use braun::proto::{FocusMode, Telemetry, WbMode};
use denial_look::words::{fill, tr};
use denial_look::floating;
use denial_look_gpui::{Icon, color, icon, island, solid};
use gpui::{
    Context, DispatchPhase, FontWeight, HitboxBehavior, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, TouchDragEvent, TouchPhase, canvas, div, prelude::*, px,
    relative,
};

use super::Camera;
use crate::engine::Command;

/// Fixed height of the Pro drawer so switching tabs never shifts the preview.
pub(super) const PRO_DRAWER_HEIGHT: f32 = 108.0;

const EV_MIN: f32 = -3.0;
const EV_MAX: f32 = 3.0;
const EV_STEP: f32 = 0.1;

const WB_MIN_K: u32 = 2500;
const WB_MAX_K: u32 = 8000;
const WB_STEP_K: u32 = 100;

const DEFAULT_MIN_EXPOSURE_US: u32 = 100;
const DEFAULT_MAX_EXPOSURE_US: u32 = 500_000;
const DEFAULT_MAX_GAIN: f32 = 16.0;

const SLIDER_HANDLE: f32 = 16.0;
const SLIDER_TRACK: f32 = 3.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ProTab {
    #[default]
    Ev,
    Shutter,
    Iso,
    Wb,
    Focus,
}

impl ProTab {
    const ALL: [Self; 5] = [Self::Ev, Self::Shutter, Self::Iso, Self::Wb, Self::Focus];
}

#[derive(Clone, Debug)]
pub(super) struct ProState {
    pub(super) tab: ProTab,
    pub(super) ev: f32,
    pub(super) shutter_us: Option<u32>,
    pub(super) gain: Option<f32>,
    pub(super) wb: WbMode,
    pub(super) focus: FocusMode,
    pub(super) ae_lock: bool,
    pub(super) af_lock: bool,
    pub(super) awb_lock: bool,
    /// Whether the user is currently dragging the horizontal Pro slider.
    pub(super) dragging: bool,
    /// Last quantized haptic detent emitted while dragging.
    pub(super) last_detent: Option<i32>,
}

impl Default for ProState {
    fn default() -> Self {
        Self {
            tab: ProTab::Ev,
            ev: 0.0,
            shutter_us: None,
            gain: None,
            wb: WbMode::Auto,
            focus: FocusMode::Auto,
            ae_lock: false,
            af_lock: false,
            awb_lock: false,
            dragging: false,
            last_detent: None,
        }
    }
}

impl ProState {
    pub(super) fn reset(&mut self) {
        let tab = self.tab;
        *self = Self {
            tab,
            ..Self::default()
        };
    }
}

fn exposure_bounds(telemetry: Option<Telemetry>) -> (u32, u32) {
    let min_us = telemetry
        .map(|t| t.min_exposure_us)
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_MIN_EXPOSURE_US);
    let max_us = telemetry
        .map(|t| t.max_exposure_us)
        .filter(|&v| v > min_us)
        .unwrap_or_else(|| DEFAULT_MAX_EXPOSURE_US.max(min_us.saturating_mul(2)));
    (min_us, max_us)
}

fn max_gain(telemetry: Option<Telemetry>) -> f32 {
    telemetry
        .map(|t| t.max_gain)
        .filter(|&v| v.is_finite() && v > 1.0)
        .unwrap_or(DEFAULT_MAX_GAIN)
}

fn ev_to_level(ev: f32) -> f32 {
    ((ev - EV_MIN) / (EV_MAX - EV_MIN)).clamp(0.0, 1.0)
}

fn level_to_ev(level: f32) -> f32 {
    let raw = EV_MIN + level.clamp(0.0, 1.0) * (EV_MAX - EV_MIN);
    let snapped = (raw / EV_STEP).round() * EV_STEP;
    if snapped.abs() < 0.05 {
        0.0
    } else {
        snapped.clamp(EV_MIN, EV_MAX)
    }
}

fn exposure_to_level(us: u32, min_us: u32, max_us: u32) -> f32 {
    let lo = (min_us.max(1)) as f32;
    let hi = (max_us.max(min_us.saturating_add(1))) as f32;
    let cur = (us as f32).clamp(lo, hi);
    ((cur / lo).ln() / (hi / lo).ln()).clamp(0.0, 1.0)
}

fn level_to_exposure(level: f32, min_us: u32, max_us: u32) -> u32 {
    let lo = (min_us.max(1)) as f32;
    let hi = (max_us.max(min_us.saturating_add(1))) as f32;
    let t = level.clamp(0.0, 1.0);
    let us = (lo * (hi / lo).powf(t)).round() as u32;
    us.clamp(min_us.max(1), max_us.max(min_us.max(1)))
}

fn gain_to_level(gain: f32, max_g: f32) -> f32 {
    let hi = max_g.max(1.01);
    let cur = gain.clamp(1.0, hi);
    (cur.ln() / hi.ln()).clamp(0.0, 1.0)
}

fn level_to_gain(level: f32, max_g: f32) -> f32 {
    let hi = max_g.max(1.01);
    let t = level.clamp(0.0, 1.0);
    let raw_gain = hi.powf(t);
    let iso = quantize_iso((raw_gain * 100.0).round() as u32);
    (iso as f32 / 100.0).clamp(1.0, hi)
}

fn quantize_iso(iso: u32) -> u32 {
    let iso = iso.max(100);
    let step = if iso < 400 {
        10
    } else if iso < 1600 {
        50
    } else {
        100
    };
    ((iso + step / 2) / step) * step
}

fn kelvin_to_level(k: u32) -> f32 {
    ((k.clamp(WB_MIN_K, WB_MAX_K) - WB_MIN_K) as f32 / (WB_MAX_K - WB_MIN_K) as f32).clamp(0.0, 1.0)
}

fn level_to_kelvin(level: f32) -> u32 {
    let span = (WB_MAX_K - WB_MIN_K) as f32;
    let raw = WB_MIN_K as f32 + level.clamp(0.0, 1.0) * span;
    let snapped = ((raw / WB_STEP_K as f32).round() as u32) * WB_STEP_K;
    snapped.clamp(WB_MIN_K, WB_MAX_K)
}

pub(super) fn format_shutter(us: u32) -> String {
    if us == 0 {
        return "--".into();
    }
    if us >= 500_000 {
        format!("{:.1}s", us as f32 / 1_000_000.0)
    } else {
        let denom = (1_000_000.0 / us as f32).round().max(2.0) as u32;
        format!("1/{denom}s")
    }
}

fn format_ev(ev: f32) -> String {
    if ev.abs() < 0.05 {
        "0.0".into()
    } else if ev > 0.0 {
        format!("+{ev:.1}")
    } else {
        format!("{ev:.1}")
    }
}

impl Camera {
    pub(super) fn set_ev(&mut self, ev: f32, cx: &mut Context<Self>) {
        let clamped = ((ev / EV_STEP).round() * EV_STEP).clamp(EV_MIN, EV_MAX);
        let clean = if clamped.abs() < 0.05 { 0.0 } else { clamped };
        if (clean - self.pro.ev).abs() < 0.001 {
            return;
        }
        self.pro.ev = clean;
        let _ = self.commands.try_send(Command::SetEv(clean));
        cx.notify();
    }

    pub(super) fn send_locks(&mut self) {
        let _ = self.commands.try_send(Command::SetLocks {
            ae: self.pro.ae_lock,
            af: self.pro.af_lock && self.lens,
            awb: self.pro.awb_lock,
        });
    }

    pub(super) fn reset_pro_controls(&mut self) {
        self.pro.reset();
        let _ = self.commands.try_send(Command::SetEv(0.0));
        let _ = self.commands.try_send(Command::Meter(None));
        let _ = self.commands.try_send(Command::SetLocks {
            ae: false,
            af: false,
            awb: false,
        });
        let _ = self.commands.try_send(Command::SetManualExposure {
            exposure_us: None,
            gain: None,
        });
        let _ = self
            .commands
            .try_send(Command::SetWhiteBalance(WbMode::Auto));
        let _ = self
            .commands
            .try_send(Command::SetFocusMode(FocusMode::Auto));
    }

    /// Steps manual focus by `delta` (`-0.05` far, `+0.05` near), used by
    /// volume keys when `VolumeAction::Focus` is configured.
    pub(super) fn step_manual_focus(&mut self, delta: f32, cx: &mut Context<Self>) {
        if !self.lens {
            return;
        }
        let base = match self.pro.focus {
            FocusMode::Manual(pos) => pos,
            _ => self.telemetry.map_or(0.5, |t| t.focus_pos.clamp(0.0, 1.0)),
        };
        let next = ((base + delta) * 100.0).round() / 100.0;
        let next = next.clamp(0.0, 1.0);
        self.pro.focus = FocusMode::Manual(next);
        let _ = self
            .commands
            .try_send(Command::SetFocusMode(self.pro.focus));
        self.haptics.tick();
        self.note(fill(
            "Focus {percent}%",
            &[("percent", &format!("{}", (next * 100.0).round() as u32))],
        ));
        cx.notify();
    }

    fn pro_slider_level(&self) -> (f32, bool) {
        match self.pro.tab {
            ProTab::Ev => (ev_to_level(self.pro.ev), self.pro.ev.abs() >= 0.05),
            ProTab::Shutter => {
                let (min_us, max_us) = exposure_bounds(self.telemetry);
                let us = self
                    .pro
                    .shutter_us
                    .or_else(|| self.telemetry.map(|t| t.exposure_us).filter(|&v| v > 0))
                    .unwrap_or(10_000);
                (
                    exposure_to_level(us, min_us, max_us),
                    self.pro.shutter_us.is_some(),
                )
            }
            ProTab::Iso => {
                let max_g = max_gain(self.telemetry);
                let g = self
                    .pro
                    .gain
                    .or_else(|| self.telemetry.map(|t| t.gain).filter(|&v| v >= 1.0))
                    .unwrap_or(1.0);
                (gain_to_level(g, max_g), self.pro.gain.is_some())
            }
            ProTab::Wb => {
                let k = self
                    .pro
                    .wb
                    .kelvin()
                    .map(|k| k.round() as u32)
                    .or_else(|| self.telemetry.map(|t| t.wb_kelvin).filter(|&v| v > 0))
                    .unwrap_or(5500);
                (kelvin_to_level(k), self.pro.wb != WbMode::Auto)
            }
            ProTab::Focus => {
                let pos = match self.pro.focus {
                    FocusMode::Manual(p) => p,
                    FocusMode::Infinity => 0.0,
                    FocusMode::Macro => 0.9,
                    _ => self.telemetry.map_or(0.5, |t| t.focus_pos.clamp(0.0, 1.0)),
                };
                (pos.clamp(0.0, 1.0), self.pro.focus != FocusMode::Auto)
            }
        }
    }

    fn apply_pro_slider(&mut self, level: f32, done: bool, cx: &mut Context<Self>) {
        let level = level.clamp(0.0, 1.0);
        if done {
            self.pro.dragging = false;
            self.pro.last_detent = None;
            return;
        }
        let detent: i32;
        match self.pro.tab {
            ProTab::Ev => {
                let ev = level_to_ev(level);
                detent = (ev * 2.0).round() as i32;
                if (ev - self.pro.ev).abs() >= 0.001 {
                    self.pro.ev = ev;
                    let _ = self.commands.try_send(Command::SetEv(ev));
                }
            }
            ProTab::Shutter => {
                let (min_us, max_us) = exposure_bounds(self.telemetry);
                let us = level_to_exposure(level, min_us, max_us);
                detent = (level * 20.0).round() as i32;
                if self.pro.shutter_us != Some(us) {
                    self.pro.shutter_us = Some(us);
                    let _ = self.commands.try_send(Command::SetManualExposure {
                        exposure_us: self.pro.shutter_us,
                        gain: self.pro.gain,
                    });
                }
            }
            ProTab::Iso => {
                let max_g = max_gain(self.telemetry);
                let gain = level_to_gain(level, max_g);
                detent = (level * 20.0).round() as i32;
                if self.pro.gain.is_none_or(|prev| (prev - gain).abs() >= 0.01) {
                    self.pro.gain = Some(gain);
                    let _ = self.commands.try_send(Command::SetManualExposure {
                        exposure_us: self.pro.shutter_us,
                        gain: self.pro.gain,
                    });
                }
            }
            ProTab::Wb => {
                let k = level_to_kelvin(level);
                detent = (k / 500) as i32;
                let mode = WbMode::Kelvin(k);
                if self.pro.wb != mode {
                    self.pro.wb = mode;
                    let _ = self.commands.try_send(Command::SetWhiteBalance(mode));
                }
            }
            ProTab::Focus => {
                if !self.lens {
                    return;
                }
                let pos = (level * 100.0).round() / 100.0;
                detent = (pos * 20.0).round() as i32;
                let mode = FocusMode::Manual(pos);
                if self.pro.focus != mode {
                    self.pro.focus = mode;
                    let _ = self.commands.try_send(Command::SetFocusMode(mode));
                }
            }
        }
        if self.pro.last_detent != Some(detent) {
            self.pro.last_detent = Some(detent);
            self.haptics.tick();
        }
        cx.notify();
    }

    fn pro_fine_step(&mut self, dir: i32, cx: &mut Context<Self>) {
        let sign = dir.signum() as f32;
        if sign == 0.0 {
            return;
        }
        match self.pro.tab {
            ProTab::Ev => {
                let next = ((self.pro.ev + sign * EV_STEP) / EV_STEP).round() * EV_STEP;
                let next = if next.abs() < 0.05 {
                    0.0
                } else {
                    next.clamp(EV_MIN, EV_MAX)
                };
                self.pro.ev = next;
                let _ = self.commands.try_send(Command::SetEv(next));
            }
            ProTab::Shutter => {
                let (min_us, max_us) = exposure_bounds(self.telemetry);
                let cur = self
                    .pro
                    .shutter_us
                    .or_else(|| self.telemetry.map(|t| t.exposure_us).filter(|&v| v > 0))
                    .unwrap_or(10_000) as f32;
                let factor = 2.0f32.powf(sign / 3.0);
                let next = (cur * factor).round() as u32;
                let next = next.clamp(min_us, max_us);
                self.pro.shutter_us = Some(next);
                let _ = self.commands.try_send(Command::SetManualExposure {
                    exposure_us: self.pro.shutter_us,
                    gain: self.pro.gain,
                });
            }
            ProTab::Iso => {
                let max_g = max_gain(self.telemetry);
                let cur = self
                    .pro
                    .gain
                    .or_else(|| self.telemetry.map(|t| t.gain).filter(|&v| v >= 1.0))
                    .unwrap_or(1.0);
                let factor = 2.0f32.powf(sign / 3.0);
                let raw = (cur * factor).clamp(1.0, max_g);
                let iso = quantize_iso((raw * 100.0).round() as u32);
                let next = (iso as f32 / 100.0).clamp(1.0, max_g);
                self.pro.gain = Some(next);
                let _ = self.commands.try_send(Command::SetManualExposure {
                    exposure_us: self.pro.shutter_us,
                    gain: self.pro.gain,
                });
            }
            ProTab::Wb => {
                let cur = self
                    .pro
                    .wb
                    .kelvin()
                    .map(|k| k.round() as i32)
                    .or_else(|| {
                        self.telemetry
                            .map(|t| t.wb_kelvin as i32)
                            .filter(|&v| v > 0)
                    })
                    .unwrap_or(5500);
                let next = (cur + dir.signum() * WB_STEP_K as i32)
                    .clamp(WB_MIN_K as i32, WB_MAX_K as i32) as u32;
                let next = ((next + WB_STEP_K / 2) / WB_STEP_K) * WB_STEP_K;
                self.pro.wb = WbMode::Kelvin(next);
                let _ = self
                    .commands
                    .try_send(Command::SetWhiteBalance(self.pro.wb));
            }
            ProTab::Focus => {
                if !self.lens {
                    return;
                }
                let cur = match self.pro.focus {
                    FocusMode::Manual(p) => p,
                    FocusMode::Infinity => 0.0,
                    FocusMode::Macro => 0.9,
                    _ => self.telemetry.map_or(0.5, |t| t.focus_pos.clamp(0.0, 1.0)),
                };
                let next = (((cur + sign * 0.05) * 100.0).round() / 100.0).clamp(0.0, 1.0);
                self.pro.focus = FocusMode::Manual(next);
                let _ = self
                    .commands
                    .try_send(Command::SetFocusMode(self.pro.focus));
            }
        }
        self.haptics.tick();
        cx.notify();
    }

    fn pro_reset_active_tab(&mut self, cx: &mut Context<Self>) {
        match self.pro.tab {
            ProTab::Ev => {
                self.pro.ev = 0.0;
                let _ = self.commands.try_send(Command::SetEv(0.0));
            }
            ProTab::Shutter => {
                self.pro.shutter_us = None;
                let _ = self.commands.try_send(Command::SetManualExposure {
                    exposure_us: None,
                    gain: self.pro.gain,
                });
            }
            ProTab::Iso => {
                self.pro.gain = None;
                let _ = self.commands.try_send(Command::SetManualExposure {
                    exposure_us: self.pro.shutter_us,
                    gain: None,
                });
            }
            ProTab::Wb => {
                self.pro.wb = WbMode::Auto;
                let _ = self
                    .commands
                    .try_send(Command::SetWhiteBalance(WbMode::Auto));
            }
            ProTab::Focus => {
                self.pro.focus = FocusMode::Auto;
                let _ = self
                    .commands
                    .try_send(Command::SetFocusMode(FocusMode::Auto));
            }
        }
        self.haptics.tick();
        cx.notify();
    }

    fn pro_tab_readout(&self, tab: ProTab) -> (&'static str, String, bool) {
        match tab {
            ProTab::Ev => ("EV", format_ev(self.pro.ev), self.pro.ev.abs() >= 0.05),
            ProTab::Shutter => {
                let text = if let Some(us) = self.pro.shutter_us {
                    format_shutter(us)
                } else if let Some(t) = self.telemetry.filter(|t| t.exposure_us > 0) {
                    format_shutter(t.exposure_us)
                } else {
                    tr("Auto").to_string()
                };
                (tr("Shutter"), text, self.pro.shutter_us.is_some())
            }
            ProTab::Iso => {
                let text = if let Some(g) = self.pro.gain {
                    format!("{}", (g * 100.0).round() as u32)
                } else if let Some(t) = self.telemetry.filter(|t| t.gain > 0.0) {
                    format!("{}", (t.gain * 100.0).round() as u32)
                } else {
                    tr("Auto").to_string()
                };
                ("ISO", text, self.pro.gain.is_some())
            }
            ProTab::Wb => {
                let text = match self.pro.wb {
                    WbMode::Auto => self
                        .telemetry
                        .filter(|t| t.wb_kelvin > 0)
                        .map_or_else(|| tr("Auto").to_string(), |t| format!("{}K", t.wb_kelvin)),
                    WbMode::Daylight => tr("Daylight").to_string(),
                    WbMode::Cloudy => tr("Cloudy").to_string(),
                    WbMode::Shade => tr("Shade").to_string(),
                    WbMode::Tungsten => tr("Tungsten").to_string(),
                    WbMode::Fluorescent => tr("Fluorescent").to_string(),
                    WbMode::Kelvin(k) => format!("{k}K"),
                };
                ("WB", text, self.pro.wb != WbMode::Auto)
            }
            ProTab::Focus => {
                let text = if !self.lens {
                    "--".to_string()
                } else {
                    match self.pro.focus {
                        FocusMode::Auto => tr("Auto").to_string(),
                        FocusMode::Continuous => "CAF".to_string(),
                        FocusMode::Macro => tr("Macro").to_string(),
                        FocusMode::Infinity => "∞".to_string(),
                        FocusMode::Manual(p) => {
                            format!("{}%", (p.clamp(0.0, 1.0) * 100.0).round() as u32)
                        }
                    }
                };
                (tr("Focus"), text, self.pro.focus != FocusMode::Auto)
            }
        }
    }

    pub(super) fn pro_drawer(
        &self,
        left: f32,
        right: f32,
        top: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let look = &self.look;
        let fg = look.palette.foreground;
        let sec = look.palette.secondary;
        let ctrl = look.palette.control;
        let accent = look.accent;

        // Row 1: 5 selectable parameter tabs.
        let tabs = ProTab::ALL.into_iter().enumerate().map(|(idx, tab)| {
            let selected = self.pro.tab == tab;
            let (label, value, manual) = self.pro_tab_readout(tab);
            let disabled = tab == ProTab::Focus && !self.lens;
            div()
                .id(("pro-tab", idx))
                .flex_1()
                .min_w_0()
                .h(px(34.))
                .rounded(px(10.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(selected, |d| d.bg(solid(ctrl)))
                .when(disabled, |d| d.opacity(0.45))
                .child(
                    div()
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(solid(if selected { fg } else { sec }))
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(if manual || selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(solid(if manual {
                            accent
                        } else if selected {
                            fg
                        } else {
                            sec
                        }))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(value),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pro.tab = tab;
                    this.pro.dragging = false;
                    this.pro.last_detent = None;
                    this.haptics.tick();
                    cx.notify();
                }))
        });

        // Row 2 left: preset chips for WB / Focus, or clear readout for EV / Shutter / ISO.
        let row2_left = match self.pro.tab {
            ProTab::Wb => {
                let presets = [
                    (WbMode::Daylight, tr("Daylight")),
                    (WbMode::Cloudy, tr("Cloudy")),
                    (WbMode::Shade, tr("Shade")),
                    (WbMode::Tungsten, tr("Tungsten")),
                    (WbMode::Fluorescent, tr("Fluorescent")),
                ];
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .overflow_hidden()
                    .children(presets.into_iter().enumerate().map(|(i, (mode, label))| {
                        let active = self.pro.wb == mode;
                        div()
                            .id(("wb-preset", i))
                            .h(px(22.))
                            .px(px(5.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .bg(color(
                                if active { accent } else { ctrl },
                                if active { 0.24 } else { 0.85 },
                            ))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(solid(if active { accent } else { fg }))
                            .whitespace_nowrap()
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pro.wb = mode;
                                let _ = this.commands.try_send(Command::SetWhiteBalance(mode));
                                this.haptics.tick();
                                cx.notify();
                            }))
                    }))
                    .into_any_element()
            }
            ProTab::Focus if self.lens => {
                let presets = [
                    (FocusMode::Auto, tr("Auto")),
                    (FocusMode::Continuous, "CAF"),
                    (FocusMode::Macro, tr("Macro")),
                    (FocusMode::Infinity, "∞"),
                ];
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .children(presets.into_iter().enumerate().map(|(i, (mode, label))| {
                        let active = self.pro.focus == mode;
                        div()
                            .id(("focus-preset", i))
                            .h(px(22.))
                            .px(px(8.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .bg(color(
                                if active { accent } else { ctrl },
                                if active { 0.24 } else { 0.85 },
                            ))
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(solid(if active { accent } else { fg }))
                            .whitespace_nowrap()
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pro.focus = mode;
                                let _ = this.commands.try_send(Command::SetFocusMode(mode));
                                this.haptics.tick();
                                cx.notify();
                            }))
                    }))
                    .into_any_element()
            }
            _ => {
                let caption = match self.pro.tab {
                    ProTab::Ev => format!("{}  {} EV", tr("Exposure"), format_ev(self.pro.ev)),
                    ProTab::Shutter => {
                        let (_, val, manual) = self.pro_tab_readout(ProTab::Shutter);
                        if manual {
                            format!("{}  {val}", tr("Shutter speed"))
                        } else {
                            format!("{}  {} ({val})", tr("Shutter speed"), tr("Auto"))
                        }
                    }
                    ProTab::Iso => {
                        let (_, val, manual) = self.pro_tab_readout(ProTab::Iso);
                        if manual {
                            format!("ISO {val}")
                        } else {
                            format!("ISO {} ({val})", tr("Auto"))
                        }
                    }
                    ProTab::Focus => tr("Manual focus").to_string(),
                    ProTab::Wb => tr("White balance").to_string(),
                };
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(solid(sec))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(caption)
                    .into_any_element()
            }
        };

        // Row 2 right: independent AE / AF / AWB lock chips.
        let lock_chip = |id: &'static str, label: &'static str, active: bool, disabled: bool| {
            div()
                .id(id)
                .flex_none()
                .h(px(22.))
                .px(px(6.))
                .rounded_full()
                .flex()
                .items_center()
                .gap(px(3.))
                .cursor_pointer()
                .when(disabled, |d| d.opacity(0.35))
                .bg(color(
                    if active { accent } else { ctrl },
                    if active { 0.28 } else { 0.85 },
                ))
                .border(px(floating::EDGE_WIDTH))
                .border_color(color(
                    if active { accent } else { fg },
                    if active { 0.7 } else { 0.12 },
                ))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(solid(if active { accent } else { fg }))
                .when(active, |d| {
                    d.child(icon(Icon::Lock, px(10.), solid(accent)))
                })
                .child(label)
        };

        let ae_chip = lock_chip("lock-ae", "AE", self.pro.ae_lock, false).on_click(cx.listener(
            |this, _, _, cx| {
                this.pro.ae_lock = !this.pro.ae_lock;
                this.send_locks();
                this.haptics.focus_lock();
                this.note(if this.pro.ae_lock {
                    tr("AE locked")
                } else {
                    tr("AE unlocked")
                });
                cx.notify();
            },
        ));
        let af_chip = lock_chip("lock-af", "AF", self.pro.af_lock && self.lens, !self.lens)
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.lens {
                    return;
                }
                this.pro.af_lock = !this.pro.af_lock;
                this.send_locks();
                this.haptics.focus_lock();
                this.note(if this.pro.af_lock {
                    tr("AF locked")
                } else {
                    tr("AF unlocked")
                });
                cx.notify();
            }));
        let awb_chip = lock_chip("lock-awb", "AWB", self.pro.awb_lock, false).on_click(
            cx.listener(|this, _, _, cx| {
                this.pro.awb_lock = !this.pro.awb_lock;
                this.send_locks();
                this.haptics.focus_lock();
                this.note(if this.pro.awb_lock {
                    tr("AWB locked")
                } else {
                    tr("AWB unlocked")
                });
                cx.notify();
            }),
        );

        // Row 3: Auto reset chip + [-] + interactive slider + [+].
        let row3 = if self.pro.tab == ProTab::Focus && !self.lens {
            div()
                .h(px(32.))
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(solid(sec))
                .child(tr("Fixed focus lens"))
                .into_any_element()
        } else {
            let (level, manual) = self.pro_slider_level();
            let auto_label = if self.pro.tab == ProTab::Ev {
                "0.0"
            } else {
                tr("Auto")
            };
            let reset_chip = div()
                .id("pro-auto")
                .flex_none()
                .h(px(28.))
                .px(px(9.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(solid(if !manual { accent } else { ctrl }))
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(solid(if !manual { 0x000000 } else { fg }))
                .child(auto_label)
                .on_click(cx.listener(|this, _, _, cx| this.pro_reset_active_tab(cx)));

            let step_btn = |id: &'static str, glyph: Icon, dir: i32| {
                div()
                    .id(id)
                    .flex_none()
                    .size(px(28.))
                    .rounded_full()
                    .bg(solid(ctrl))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .active(move |d| d.opacity(0.65))
                    .child(icon(glyph, px(14.), solid(fg)))
                    .on_click(cx.listener(move |this, _, _, cx| this.pro_fine_step(dir, cx)))
            };

            let view = cx.weak_entity();
            let slider_touch = canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |bounds, hitbox, window, _| {
                    let level_at = move |x: Pixels| {
                        let usable = (bounds.size.width - px(SLIDER_HANDLE)).max(px(1.));
                        ((x - bounds.left() - px(SLIDER_HANDLE / 2.)) / usable).clamp(0.0, 1.0)
                    };
                    let (t_view, t_hb) = (view.clone(), hitbox.clone());
                    window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                        let started = event.phase == TouchPhase::Started;
                        if phase != DispatchPhase::Bubble || (started && !t_hb.is_hovered(window)) {
                            return;
                        }
                        let done = matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled);
                        let claimed = t_view
                            .update(cx, |this, cx| {
                                if started {
                                    this.pro.dragging = true;
                                    this.pro.last_detent = None;
                                } else if !this.pro.dragging {
                                    return false;
                                }
                                this.apply_pro_slider(level_at(event.position.x), done, cx);
                                true
                            })
                            .unwrap_or(false);
                        if started && claimed {
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    });
                    let down_view = view.clone();
                    let down_hb = hitbox.clone();
                    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                        if phase.bubble()
                            && event.button == MouseButton::Left
                            && down_hb.is_hovered(window)
                        {
                            let _ = down_view.update(cx, |this, cx| {
                                this.pro.dragging = true;
                                this.pro.last_detent = None;
                                this.apply_pro_slider(level_at(event.position.x), false, cx);
                            });
                        }
                    });
                    let move_view = view.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase.bubble() && event.pressed_button == Some(MouseButton::Left) {
                            let _ = move_view.update(cx, |this, cx| {
                                if this.pro.dragging {
                                    this.apply_pro_slider(level_at(event.position.x), false, cx);
                                }
                            });
                        }
                    });
                    let up_view = view.clone();
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase.bubble() && event.button == MouseButton::Left {
                            let _ = up_view.update(cx, |this, cx| {
                                if this.pro.dragging {
                                    this.apply_pro_slider(level_at(event.position.x), true, cx);
                                }
                            });
                        }
                    });
                },
            )
            .absolute()
            .inset_0();

            let center_tick = (self.pro.tab == ProTab::Ev).then(|| {
                div()
                    .absolute()
                    .left(relative(0.5))
                    .ml(-px(1.))
                    .top(px((32. - 10.) / 2.))
                    .w(px(2.))
                    .h(px(10.))
                    .rounded_full()
                    .bg(color(fg, 0.45))
            });

            let track = div()
                .relative()
                .flex_1()
                .h(px(32.))
                .cursor_pointer()
                .child(
                    div()
                        .absolute()
                        .left(px(SLIDER_HANDLE / 2.))
                        .right(px(SLIDER_HANDLE / 2.))
                        .top_0()
                        .bottom_0()
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .top(px((32. - SLIDER_TRACK) / 2.))
                                .h(px(SLIDER_TRACK))
                                .rounded_full()
                                .bg(color(fg, 0.22)),
                        )
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .w(relative(level))
                                .top(px((32. - SLIDER_TRACK) / 2.))
                                .h(px(SLIDER_TRACK))
                                .rounded_full()
                                .bg(solid(if manual { accent } else { fg })),
                        )
                        .children(center_tick)
                        .child(
                            div()
                                .absolute()
                                .left(relative(level))
                                .ml(-px(SLIDER_HANDLE / 2.))
                                .top(px((32. - SLIDER_HANDLE) / 2.))
                                .size(px(SLIDER_HANDLE))
                                .rounded_full()
                                .bg(solid(if manual { accent } else { fg }))
                                .border(px(2.))
                                .border_color(solid(0x000000)),
                        ),
                )
                .child(slider_touch);

            div()
                .h(px(32.))
                .w_full()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(reset_chip)
                .child(step_btn("pro-minus", Icon::Minus, -1))
                .child(track)
                .child(step_btn("pro-plus", Icon::Plus, 1))
                .into_any_element()
        };

        div()
            .absolute()
            .left(px(left))
            .right(px(right))
            .top(px(top))
            .h(px(PRO_DRAWER_HEIGHT))
            .child(
                island(look)
                    .occlude()
                    .size_full()
                    .px(px(10.))
                    .py(px(5.))
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .children(tabs),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(row2_left)
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(3.))
                                    .child(ae_chip)
                                    .child(af_chip)
                                    .child(awb_chip),
                            ),
                    )
                    .child(row3),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ev_slider_round_trip_and_zero_snap() {
        assert_eq!(level_to_ev(0.5), 0.0);
        assert_eq!(level_to_ev(0.0), -3.0);
        assert_eq!(level_to_ev(1.0), 3.0);
        assert!((ev_to_level(0.0) - 0.5).abs() < 1e-6);
        assert!((ev_to_level(1.5) - 0.75).abs() < 1e-6);
    }

    #[test]
    fn exposure_log_scale_bounds_and_formatting() {
        let lo = 250;
        let hi = 500_000;
        assert_eq!(level_to_exposure(0.0, lo, hi), lo);
        assert_eq!(level_to_exposure(1.0, lo, hi), hi);
        let mid = level_to_exposure(0.5, lo, hi);
        let back = exposure_to_level(mid, lo, hi);
        assert!((back - 0.5).abs() < 0.01, "back={back}");
        assert_eq!(format_shutter(1_000), "1/1000s");
        assert_eq!(format_shutter(500_000), "0.5s");
        assert_eq!(format_shutter(1_000_000), "1.0s");
    }

    #[test]
    fn iso_and_kelvin_mapping() {
        let g_lo = level_to_gain(0.0, 16.0);
        assert!((g_lo - 1.0).abs() < 1e-4);
        let g_hi = level_to_gain(1.0, 16.0);
        assert!((g_hi - 16.0).abs() < 1e-4);
        assert_eq!(quantize_iso(104), 100);
        assert_eq!(quantize_iso(812), 800);
        assert_eq!(level_to_kelvin(0.0), WB_MIN_K);
        assert_eq!(level_to_kelvin(1.0), WB_MAX_K);
        assert!((kelvin_to_level(5250) - 0.5).abs() < 1e-3);
    }
}
