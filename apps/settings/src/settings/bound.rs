//! The settings on the made-up and Denial-backed pages, where their values
//! live (`catalog::Source`): reading each for its row and changing it, the
//! media volume, and the settings Settings works out itself: the screen
//! lock, the lock's delay and the accent.

use denial_look::words::{Language, fill, language};
use denial_look_gpui::{Icon, color as tint, icon, island, say, solid};
use std::rc::Rc;
use std::time::Duration;

use gpui::{AppContext, Context, Div, Focusable, SharedString, Window, prelude::*, px};
use serde_json::{Value, json};

use super::app_slots::Slot;
use super::{Dialog, Layer, Screen, Settings};
use crate::catalog::{self, ACCENTS, Item, Kind, LOCK_DELAYS, SliderUnit, Source};
use crate::country;
use crate::denial::{self, Refusal};
use crate::fingerprint::{self, Opened};
use crate::lock::{self, Outcome};
use crate::{tones, vibration, wallpaper};

/// The manual's steps to encrypt a phone's data, in each language it has.
const ENCRYPT_MANUAL: &str =
    "https://manual.denialwm.org/docs/install-on-a-phone/#encrypt-an-existing-install";
const ENCRYPT_MANUAL_CHINESE: &str =
    "https://manual.denialwm.org/zh-cn/docs/install-on-a-phone/#encrypt-an-existing-install";

/// The media slider's key while the finger holds it.
const MEDIA: &str = "sound.media";

impl Settings {
    /// Whether windows stay opaque until the user accepts what translucent
    /// ones cost on a machine with little memory.
    fn opaque_until_accepted(&self) -> bool {
        crate::about::opaque_windows()
            && self.kept("appearance.windowTransparencyAccepted") != Some(&json!(true))
    }

    /// Whether `item` is a window opacity that does not apply yet.
    pub(super) fn held_opaque(&self, item: &Item) -> bool {
        matches!(item.key, "style.focusOpacity" | "style.unfocusedOpacity")
            && self.opaque_until_accepted()
    }

    fn ask_transparent_windows(&mut self, cx: &mut Context<Self>) {
        self.show(
            Dialog::Confirm {
                title: "Attention: this device has little memory".into(),
                consequence: "Transparent windows need a lot of it. They can make this device slow, and apps or Denial itself may crash. Are you sure?".into(),
                action: "I understand",
                confirm: Rc::new(|this, _, cx| {
                    this.change(
                        "Allow transparent windows",
                        |document| denial::put(document, "appearance.windowTransparencyAccepted", json!(true)),
                        cx,
                    )
                }),
            },
            cx,
        );
    }

    /// The value at `path` in Denial's document, when it is there.
    pub(super) fn kept(&self, path: &str) -> Option<&Value> {
        let document = self.denial.document.as_ref()?;
        Some(denial::at(document, path)).filter(|value| !value.is_null())
    }

    /// Whether a toggle is on.
    pub(super) fn on(&self, item: &Item) -> bool {
        let Kind::Toggle(start) = item.kind else {
            return false;
        };
        match item.source {
            Source::Denial(path) => self.kept(path).and_then(Value::as_bool).unwrap_or(start),
            Source::Own => self
                .idle_power_on(item.key)
                .unwrap_or_else(|| self.own_on(item)),
            Source::Made => self.values.on(item),
            _ => start,
        }
    }

    /// A slider's level, 0 to 1.
    pub(super) fn level(&self, item: &Item) -> f32 {
        let Kind::Slider(start) = item.kind else {
            return 0.0;
        };
        if self.held_opaque(item) {
            return 1.0;
        }
        match item.source {
            Source::Range(path, low, high) => {
                let start = if item.key == "display.alwaysOnBrightness" {
                    self.denial
                        .document
                        .as_ref()
                        .map_or(start, |document| always_on_brightness_default(document, start))
                } else {
                    start
                };
                self.kept(path).and_then(Value::as_f64).map_or(start, |value| {
                    ((value as f32 - low) / (high - low)).clamp(0.0, 1.0)
                })
            }
            Source::Speed(path, fastest, slowest) => self
                .kept(path)
                .and_then(Value::as_f64)
                .and_then(|scale| speed_level(scale as f32, fastest, slowest))
                .unwrap_or(start),
            Source::Volume => self.denial.volume.unwrap_or(0.0),
            Source::CallVolume => self.call_volume.level().unwrap_or(0.0),
            Source::Made => self.values.level(item),
            _ => start,
        }
    }

    pub(super) fn level_label(&self, item: &Item, level: f32) -> SharedString {
        if let Source::Speed(_, fastest, slowest) = item.source {
            return format!("{:.0}%", 100.0 / speed_scale(level, fastest, slowest)).into();
        }
        let (Some(unit), Source::Range(_, min, max)) = (item.slider_unit, item.source) else {
            return format!("{:.0}%", level * 100.0).into();
        };
        let value = min + level * (max - min);
        match unit {
            SliderUnit::Percent => format!("{:.0}%", value * 100.0),
            SliderUnit::Pixels => format!("{value:.1} px"),
            SliderUnit::WholePixels => format!("{value:.0} px"),
            SliderUnit::Degrees => format!("{value:.0}°"),
            SliderUnit::Decimal => format!("{value:.2}"),
            SliderUnit::Multiplier => format!("{value:.2}×"),
            SliderUnit::Count => format!("{value:.0}"),
        }
        .into()
    }

    /// The option a choice or segmented setting is on; None when its value
    /// is none of them.
    pub(super) fn picked(&self, item: &Item) -> Option<usize> {
        let (Kind::Segmented(_, start) | Kind::Choice(_, start)) = item.kind else {
            return None;
        };
        match item.source {
            Source::Words(path, words) => match self.kept(path).and_then(Value::as_str) {
                Some(word) => words.iter().position(|&each| each == word),
                None => Some(start),
            },
            Source::Numbers(path, numbers) => match self.kept(path).and_then(Value::as_f64) {
                Some(number) => numbers.iter().position(|&each| f64::from(each) == number),
                None => Some(start),
            },
            Source::Own => self.own_picked(item),
            Source::Made => Some(self.values.picked(item)),
            _ => Some(start),
        }
    }

    /// Whether a row shows now: some only go with one option of another,
    /// or with a toggle off (0) or on (1).
    pub(super) fn applies(&self, item: &Item) -> bool {
        if matches!(item.source, Source::CallVolume) {
            return self.call_volume.level().is_some();
        }
        if matches!(
            item.key,
            "sound.ring" | "sound.ringtone" | "sound.messageTone" | "sound.vibrateForCalls"
        ) {
            return catalog::mobile() || self.call_volume.level().is_some();
        }
        if item.key == "time.country" {
            return country::available();
        }
        if item.key == "style.allowTransparency" {
            return self.opaque_until_accepted();
        }
        if item.key == "style.wallpaperAccent" && self.wallpaper_accents.is_empty() {
            return false;
        }
        // The always-on display needs a panel that keeps a picture while
        // off; the sensor's ring, an under-display sensor too.
        if matches!(
            item.key,
            "display.alwaysOn" | "display.aod" | "display.alwaysOnContent" | "security.alwaysOn"
        ) && !crate::lock::always_on_display()
        {
            return false;
        }
        if item.key == "display.alwaysOnBrightness"
            && !(crate::lock::always_on_display()
                && self
                    .denial
                    .document
                    .as_ref()
                    .is_some_and(always_on_brightness_supported))
        {
            return false;
        }
        if item.key == "display.fingerprintDark"
            && !(crate::lock::always_on_display() && crate::lock::fingerprint_under_display())
        {
            return false;
        }
        if item.key == "display.doubleTapToWake" && !crate::lock::double_tap_wakes() {
            return false;
        }
        if item.key == "display.autoBrightness" && !crate::light_sensor::present() {
            return false;
        }
        if matches!(
            item.key,
            "display.homeLabels"
                | "display.homeIcons"
                | "display.homeColumns"
                | "display.homeColumnsLandscape"
                | "display.hidePills"
                | "display.doubleTapToSleep"
                | "style.homeZoom"
                | "security.shortcutLeft"
                | "security.shortcutRight"
                | "apps.camera"
                | "sound.notificationVibration"
                | "sound.silent"
        ) && std::env::var("DENIAL_SHELL_PROFILE").as_deref() != Ok("mobile")
        {
            return false;
        }
        // The editor is hosted by the mobile shell. Window size alone
        // also matches large desktop windows, whose shell ignores the action.
        if item.key == "style.lockLayout" {
            let (width, height) = self.window_pixels;
            return std::env::var("DENIAL_SHELL_PROFILE").as_deref() == Ok("mobile")
                && width.min(height) as f32 / self.scale >= 600.0;
        }
        if self.idle_power_applies(item.key) == Some(false) {
            return false;
        }
        item.only.is_none_or(|(key, options)| {
            catalog::find(key)
                .and_then(|each| match each.kind {
                    Kind::Toggle(_) => Some(usize::from(self.on(each))),
                    _ => self.picked(each),
                })
                .is_some_and(|picked| options.contains(&picked))
        })
    }

    fn own_picked(&self, item: &Item) -> Option<usize> {
        match item.key {
            "security.lock" => self
                .lock
                .pin_length
                .map(|length| if length > 0 { 0 } else { 1 }),
            // Locking on, by default, then the delay; off is Never.
            "security.after" => {
                if self.kept("power.idleLockEnabled") == Some(&json!(false)) {
                    return Some(LOCK_DELAYS.len());
                }
                let seconds = self
                    .kept("power.screenOffLockDelaySeconds")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                LOCK_DELAYS
                    .iter()
                    .position(|&(_, delay)| u64::from(delay) == seconds)
            }
            // On or off, and how much while on.
            "style.liquid" => Some(
                if self.kept("appearance.liquidAnimations") == Some(&json!(false)) {
                    0
                } else if self.kept("appearance.liquidStyle") == Some(&json!("subtle")) {
                    1
                } else {
                    2
                },
            ),
            "language.system" => Some(self.language_picked()),
            "notifications.pushBackend" => Some(crate::push::backend_index(self.push.as_ref())),
            "style.accent" => {
                if self.kept("appearance.accentSource") != Some(&json!("custom")) {
                    return Some(0);
                }
                let argb = self.kept("appearance.customAccentColor")?.as_u64()?;
                ACCENTS
                    .iter()
                    .position(|&(_, accent)| u64::from(accent) == argb)
                    .map(|ix| ix + 1)
            }
            _ => None,
        }
    }

    /// Which of the wallpaper's colours is the accent, ARGB: the one picked
    /// while the wallpaper offers it, else the one Denial uses now.
    pub(super) fn wallpaper_accent(&self) -> u32 {
        self.kept("appearance.wallpaperAccentColor")
            .and_then(Value::as_u64)
            .and_then(|argb| u32::try_from(argb).ok())
            .filter(|argb| self.wallpaper_accents.contains(argb))
            .unwrap_or(0xFF00_0000 | self.look.accent)
    }

    pub(super) fn pick_wallpaper_accent(&mut self, argb: u32, cx: &mut Context<Self>) {
        self.change(
            "Accent colour",
            move |document| denial::put(document, "appearance.wallpaperAccentColor", json!(argb)),
            cx,
        );
    }

    /// What a choice, or a row that opens a screen, shows under its title.
    pub(super) fn shown(&self, item: &Item) -> SharedString {
        if item.key == "style.customAccent" {
            let argb = self
                .kept("appearance.customAccentColor")
                .and_then(Value::as_u64)
                .unwrap_or(0xFF6B3F73);
            return format!("#{:06X}", argb & 0xFFFFFF).into();
        }
        if let Some(value) = self.idle_power_value(item.key) {
            return value;
        }
        if item.key == "security.fingerprint" {
            return match self.fingers.enrolled.as_ref().map(Vec::len) {
                _ if self.lock.pin_length == Some(0) => "Needs a PIN".into(),
                _ if !self.on(&catalog::FINGERPRINT_UNLOCK) => "Off".into(),
                None => "No reader".into(),
                Some(0) => "No fingers".into(),
                Some(1) => "1 finger".into(),
                Some(fingers) => fill("{count} fingers", &[("count", &fingers.to_string())]).into(),
            };
        }
        if item.key == "style.font" {
            return self
                .kept("appearance.fontFamily")
                .and_then(Value::as_str)
                .filter(|family| !family.is_empty())
                .unwrap_or("System default")
                .into();
        }
        if item.key == "style.wallpaper" {
            let now = &self.wallpapers.now;
            let home = wallpaper::name(&now.home.resource);
            return match &now.lock {
                Some(lock) => fill(
                    "{home} · Lock screen: {lock}",
                    &[("home", &home), ("lock", &wallpaper::name(&lock.resource))],
                )
                .into(),
                None => home.into(),
            };
        }
        if item.key == "monitor.wallpaper" {
            let shown = self.wallpapers.monitor.as_ref();
            return wallpaper::name(
                shown.map_or(wallpaper::DENIAL, |picture| &picture.resource),
            )
            .into();
        }
        if let Some(kind) = tones::Kind::of(item.key) {
            return self.tone_shown(kind);
        }
        if let Some(slot) = Slot::of(item.key) {
            return self.slot_shown(slot);
        }
        if matches!(item.key, "display.alwaysOn" | "security.alwaysOn") {
            return self.always_on_shown();
        }
        if let Some(shown) = self.own_shown(item) {
            return shown;
        }
        let Kind::Choice(options, _) = item.kind else {
            return SharedString::default();
        };
        match (self.picked(item), item.key) {
            (Some(ix), _) => options[ix].into(),
            (None, "security.lock") => "Reading…".into(),
            (None, "style.accent") => "Custom".into(),
            (None, _) => "Not set".into(),
        }
    }

    /// The line under a row's title.
    pub(super) fn detail(&self, item: &Item) -> Option<SharedString> {
        if self.held_opaque(item) {
            return Some("Stays at 100% until you allow transparent windows".into());
        }
        // Accepted, the warning stays in sight.
        if item.key == "style.focusOpacity" && crate::about::opaque_windows() {
            return Some("You allowed transparent windows on a device with little memory. They can make it slow or crash it.".into());
        }
        item.detail.map(SharedString::from)
    }

    pub(super) fn flip(&mut self, item: &'static Item, cx: &mut Context<Self>) {
        let on = !self.on(item);
        match item.source {
            Source::Denial(path) => self.change(
                item.title,
                move |document| denial::put(document, path, json!(on)),
                cx,
            ),
            Source::Own => {
                if !self.idle_power_flip(item, cx) {
                    self.own_flip(item, cx);
                }
            }
            Source::Made => {
                self.values.set(item, on);
                cx.notify();
            }
            _ => {}
        }
    }

    /// Moves a slider to `level` while it is held; `done` keeps it. Denial's
    /// settings change when the finger lets go; the volume follows it.
    pub(super) fn slide(
        &mut self,
        item: &'static Item,
        level: f32,
        done: bool,
        cx: &mut Context<Self>,
    ) {
        let fraction = level.clamp(0.0, 1.0);
        let level = (fraction * 100.0).round() / 100.0;
        let number = match item.source {
            Source::Range(path, low, high) => Some((path, low + level * (high - low))),
            Source::Speed(path, fastest, slowest) => {
                Some((path, speed_scale(level, fastest, slowest)))
            }
            _ => None,
        };
        if let Some((path, value)) = number {
            let strength = f64::from(value);
            let value = if matches!(
                item.slider_unit,
                Some(SliderUnit::Count | SliderUnit::WholePixels)
            ) {
                json!(value.round() as u32)
            } else {
                json!((value * 1000.0).round() / 1000.0)
            };
            let edit = move |document: &mut Value| denial::put(document, path, value.clone());
            if done {
                self.change(item.title, edit, cx);
                if item.key == "sound.notificationVibration" {
                    // A phone without a motor has nothing to play it.
                    cx.background_spawn(vibration::notification(strength))
                        .detach();
                }
            } else if let Some(document) = self.denial.document.as_mut() {
                edit(document);
                cx.notify();
            }
            return;
        }
        match item.source {
            Source::Volume => self.set_volume(level, cx),
            Source::CallVolume => self.set_call_volume(fraction, cx),
            Source::Made => {
                self.values.set_unsaved(item, level);
                if done {
                    self.values.save();
                }
                cx.notify();
            }
            _ => {}
        }
    }

    pub(super) fn pick_option(
        &mut self,
        item: &'static Item,
        option: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match item.source {
            Source::Words(path, words) => {
                let word = words[option];
                self.change(
                    item.title,
                    move |document| denial::put(document, path, json!(word)),
                    cx,
                );
            }
            Source::Numbers(path, numbers) => {
                let number = numbers[option];
                self.change(
                    item.title,
                    move |document| denial::put(document, path, json!(number)),
                    cx,
                );
            }
            Source::Made => {
                self.values.set(item, option);
                cx.notify();
            }
            Source::Own => match item.key {
                "security.lock" if option == 0 && self.lock.pin_length.unwrap_or(0) > 0 => {
                    self.ask_change_pin(None, window, cx)
                }
                "security.lock" if option == 0 => self.ask_lock_pin(None, false, window, cx),
                "security.lock" if self.lock.pin_length.unwrap_or(0) > 0 => {
                    self.ask_clear_pin(None, window, cx)
                }
                "security.after" => {
                    let seconds = LOCK_DELAYS.get(option).map(|&(_, seconds)| seconds);
                    self.change(
                        item.title,
                        move |document| {
                            denial::put(
                                document,
                                "power.idleLockEnabled",
                                json!(seconds.is_some()),
                            );
                            if let Some(seconds) = seconds {
                                denial::put(
                                    document,
                                    "power.screenOffLockDelaySeconds",
                                    json!(seconds),
                                );
                            }
                        },
                        cx,
                    );
                }
                "style.liquid" => self.change(
                    item.title,
                    move |document| {
                        denial::put(document, "appearance.liquidAnimations", json!(option > 0));
                        if option > 0 {
                            let style = if option == 1 { "subtle" } else { "liquid" };
                            denial::put(document, "appearance.liquidStyle", json!(style));
                        }
                    },
                    cx,
                ),
                "language.system" => self.set_language(option, cx),
                "notifications.pushBackend" => self.set_push_backend(option, cx),
                "style.accent" => {
                    let accent = option.checked_sub(1).map(|ix| ACCENTS[ix].1);
                    self.change(
                        item.title,
                        move |document| match accent {
                            Some(argb) => {
                                denial::put(document, "appearance.accentSource", json!("custom"));
                                denial::put(document, "appearance.customAccentColor", json!(argb));
                            }
                            None => {
                                denial::put(document, "appearance.accentSource", json!("wallpaper"))
                            }
                        },
                        cx,
                    );
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// Shows the options of a choice in a dialog.
    pub(super) fn choose(&mut self, item: &'static Item, cx: &mut Context<Self>) {
        let Kind::Choice(options, _) = item.kind else {
            return;
        };
        self.show(
            Dialog::Pick {
                title: item.title.into(),
                options: options.iter().map(|&option| option.into()).collect(),
                picked: self.picked(item).unwrap_or(options.len()),
                pick: Rc::new(move |this, option, window, cx| {
                    this.pick_option(item, option, window, cx)
                }),
            },
            cx,
        );
    }

    pub(super) fn act(&mut self, item: &'static Item, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(kind) = tones::Kind::of(item.key) {
            return self.open(Screen::Tones(kind), window, cx);
        }
        if let Some(slot) = Slot::of(item.key) {
            return self.open_slot(slot, window, cx);
        }
        match item.kind {
            Kind::Action(_) if item.key == "style.resetGlass" => {
                self.change(item.title, |document| {
                    for (page, _, item) in catalog::items() {
                        if page.id != "style" || item.slider_unit.is_none() || item.key == "style.appPanelOpacity" {
                            continue;
                        }
                        if let (Kind::Slider(start), Source::Range(path, min, max)) = (&item.kind, item.source)
                            && path.starts_with("appearance.glass.")
                        {
                            let value = ((min + *start * (max - min)) * 1000.0).round() / 1000.0;
                            denial::put(document, path, json!(value));
                        }
                    }
                }, cx);
            }
            Kind::Action(_) if item.key == "layout.reset" => {
                self.change(item.title, denial::reset_desktop_layout, cx);
            }
            Kind::Action(_) if item.key == "overlays.reset" => {
                self.change(item.title, denial::reset_overlays, cx);
            }
            Kind::Action(_) if item.key == "style.resetMotion" => {
                self.change(item.title, |document| {
                    denial::put(document, "animations.durationScale", json!(1.0));
                    denial::put(document, "animations.panelTravel", json!(32.0));
                    denial::put(document, "animations.windowCloseEffect", json!("implode"));
                    denial::put(document, "animations.animateLockScreen", json!(true));
                    denial::put(document, "animations.shadeStyle", json!("sheet"));
                    denial::put(document, "appearance.liquidAnimations", json!(true));
                    denial::put(document, "appearance.liquidStyle", json!("liquid"));
                    denial::put(document, "animations.homeWallpaperZoom", json!(true));
                }, cx);
            }
            Kind::Action(_) if item.key == "power.reset" => {
                self.reset_idle_power(cx);
            }
            Kind::Action(_) if item.key == "apps.clearDefaults" => self.clear_default_apps(cx),
            Kind::Action(_) if item.key == "style.allowTransparency" => self.ask_transparent_windows(cx),
            Kind::Action(_) if item.key == "language.reset" => self.use_system_language(true, cx),
            Kind::Action(_) if item.key == "style.resetAccent" => self.change(item.title, |document| {
                denial::put(document, "appearance.customAccentColor", json!(0xFF6B3F73_u32));
            }, cx),
            Kind::Action(_) if item.key == "style.reapplyTheme" => self.change(item.title, |_| {}, cx),
            Kind::Action(_) if item.key == "style.resetAppearance" => self.change(item.title, |document| {
                // Where a video shows is the wallpaper screens' to change.
                reset(document, "appearance", &["liveWallpaperOn"], json!({
                    "colorSchemePreference": "preferDark",
                    "accentSource": "custom", "customAccentColor": 0xFF6B3F73_u32,
                    "fontFamily": "",
                    "windowCornerRadiusScale": 0.5, "interfaceCornerRadiusScale": 1.2,
                    "panelOpacity": 0.5, "cardOpacity": 0.4421052631578947,
                    "transparencyMode": "glass", "backdropBlurLevel": "good",
                    "backdropBlurOpacityThreshold": 0.19, "glass": {},
                    "applicationThemingEnabled": true, "liquidAnimations": true, "liquidStyle": "liquid",
                    "focusedWindowBorderEnabled": true, "focusedWindowBorderWidth": 1,
                    "focusedWindowOpacity": 1, "unfocusedWindowOpacity": 1,
                    "cursorThemeId": crate::cursor_theme::DEFAULT, "allowClientCursorSurfaces": true,
                }));
            }, cx),
            Kind::Action(_) if item.key == "style.resetLock" => {
                if !self.lock_same_as_home() {
                    self.set_wallpaper(denial_wallpaper::Wanted::LockFollowsHome, cx);
                }
                self.change(item.title, |document| {
                    // The wallpaper goes back with its video; what the dark
                    // screen shows goes with the app that runs for it.
                    let kept = ["wallpaper", "wallpaperPlacement", "alwaysOnContent", "alwaysOnApp"];
                    reset(document, "lockScreen", &kept, json!({
                        "useSystemWallpaper": true, "dimAmount": 0.24,
                        "blurRadius": 8, "clockStyle": "classic", "clockScale": 1,
                        "showSystemStatus": true, "showClockBattery": true,
                        "fingerprintUnlock": true, "callsApp": "org.denialwm.Calls",
                        "tabletPadSide": "right", "tabletClockX": 0.5,
                        "tabletClockY": 0.27, "tabletClockScale": 1.25
                    }));
                }, cx);
            }
            Kind::Opens if item.key == "style.customAccent" => {
                let initial = self.shown(item).to_string();
                self.output_field.update(cx, |field, cx| field.set_text(initial, cx));
                self.show(Dialog::TextEdit {
                    title: "Custom accent colour".into(),
                    detail: "Enter a six-digit hex colour such as #6B3F73.",
                    valid: Rc::new(|text| parse_rgb(text).is_some()),
                    save: Rc::new(|this, text, cx| {
                        if let Some(rgb) = parse_rgb(&text) {
                            this.change("Custom accent colour", move |document| {
                                denial::put(document, "appearance.accentSource", json!("custom"));
                                denial::put(document, "appearance.customAccentColor", json!(0xFF000000 | rgb));
                            }, cx);
                        }
                    }),
                }, cx);
                window.focus(&self.output_field.focus_handle(cx), cx);
            }
            Kind::Action(_) if item.key == "style.cursorImport" => self.import_cursor(cx),
            Kind::Action(said) => self.note(said, cx),
            Kind::Opens if item.key.starts_with("power.") => self.choose_idle_power(item, cx),
            Kind::Opens if item.key == "style.font" => self.choose_font(cx),
            Kind::Opens if item.key == "style.wallpaper" => {
                self.open(Screen::Wallpapers, window, cx)
            }
            Kind::Opens if item.key == "monitor.wallpaper" => {
                self.open(Screen::MonitorWallpapers, window, cx)
            }
            Kind::Opens if matches!(item.key, "display.alwaysOn" | "security.alwaysOn") => {
                let from_lock = item.key == "security.alwaysOn";
                self.open(Screen::AlwaysOn { from_lock }, window, cx)
            }
            Kind::Opens if item.key == "security.fingerprint" => self.open_fingers(window, cx),
            Kind::Opens if item.key == "security.pin" => self.ask_change_pin(None, window, cx),
            Kind::Opens => self.own_open(item, window, cx),
            _ => {}
        }
    }

    fn choose_font(&mut self, cx: &mut Context<Self>) {
        let mut fonts = cx.text_system().all_font_names();
        fonts.retain(|family| {
            !family.is_empty()
                && family.chars().count() <= 128
                && !family.chars().any(char::is_control)
        });
        fonts.sort_unstable();
        fonts.dedup();
        let current = self
            .kept("appearance.fontFamily")
            .and_then(Value::as_str)
            .unwrap_or("");
        let picked = if current.is_empty() {
            0
        } else {
            fonts
                .iter()
                .position(|family| family == current)
                .map_or(fonts.len() + 1, |index| index + 1)
        };
        let options = std::iter::once("System default".into())
            .chain(fonts.iter().map(|value| SharedString::from(value.clone())))
            .collect();
        self.show(
            Dialog::Pick {
                title: "Font family".into(),
                options,
                picked,
                pick: Rc::new(move |this, index, _, cx| {
                    let font = index
                        .checked_sub(1)
                        .and_then(|index| fonts.get(index))
                        .cloned()
                        .unwrap_or_default();
                    this.change(
                        "Font family",
                        move |document| {
                            denial::put(document, "appearance.fontFamily", json!(font));
                        },
                        cx,
                    );
                }),
            },
            cx,
        );
    }

    /// Changes Denial's settings document with `edit`: here at once, then in
    /// Denial, which streams the document back.
    pub(super) fn change(
        &mut self,
        what: &'static str,
        edit: impl Fn(&mut Value) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(document) = self.denial.document.as_mut() else {
            return self.note("Denial does not answer", cx);
        };
        edit(document);
        cx.notify();
        let link = self.denial.link.clone();
        cx.spawn(async move |this, cx| {
            if let Err(Refusal(said)) = link.edit(&edit).await {
                let _ = this.update(cx, |view, cx| {
                    view.note(
                        fill(
                            "Could not change {what}: {why}",
                            &[
                                ("what", &say(what).to_lowercase()),
                                ("why", &say(said.as_str())),
                            ],
                        ),
                        cx,
                    )
                });
            }
        })
        .detach();
    }

    /// Moves the media volume to `level`; Denial follows, one request at a
    /// time, ending on the last level asked.
    fn set_volume(&mut self, level: f32, cx: &mut Context<Self>) {
        self.denial.volume = Some(level);
        self.denial.volume_wanted = Some((level * 100.0).round() as u8);
        cx.notify();
        if self.denial.volume_sending {
            return;
        }
        self.denial.volume_sending = true;
        let link = self.denial.link.clone();
        cx.spawn(async move |this, cx| {
            let mut sent = None;
            loop {
                let asked = this
                    .update(cx, |view, _| {
                        let wanted = view.denial.volume_wanted;
                        if wanted.is_none() || wanted == sent {
                            view.denial.volume_sending = false;
                            return None;
                        }
                        view.denial.volume_serial =
                            view.denial.volume_serial.wrapping_add(1).max(1);
                        wanted.map(|percent| (percent, view.denial.volume_serial))
                    })
                    .ok()
                    .flatten();
                let Some((percent, serial)) = asked else {
                    return;
                };
                if let Err(Refusal(said)) = link.set_volume(percent, serial).await {
                    eprintln!("settings: setting the volume: {said}");
                }
                sent = Some(percent);
            }
        })
        .detach();
    }

    /// The shade and the volume keys change the volume too, so the Sound
    /// page reads it again every second.
    pub(super) fn application_audio(&self, layer: Layer, cx: &mut Context<Self>) -> Div {
        let live = layer.live();
        let streams = self.denial.audio_streams.as_deref().unwrap_or_default();
        let mut group = denial_look_gpui::island(&self.look);
        if streams.is_empty() {
            let label = if self.denial.audio_streams.is_some() {
                "No apps playing audio"
            } else {
                "Application audio unavailable"
            };
            group = group.child(self.row("audio-status", None, label, None, (true, false)));
        }
        for stream in streams {
            let id = stream.id;
            let shown = format!("{:.0}%", stream.level * 100.0);
            group = group.child(self.slider_row(
                ("audio-stream", id),
                None,
                SharedString::from(stream.name.clone()),
                stream.muted.then(|| "Muted".into()),
                shown.into(),
                stream.level.clamp(0.0, 1.0),
                live,
                (false, false),
                cx,
                Rc::new(move |this, level, done, cx| this.adjust_audio_stream(id, level, done, cx)),
            ));
        }
        group
    }

    /// Reads the apps' volumes again, from the heading over them.
    pub(super) fn audio_actions(
        &self,
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        vec![self.action(
            "refresh-audio",
            denial_look_gpui::Icon::Flip,
            "Refresh audio",
            false,
            layer.live(),
            cx,
            |this, _, cx| {
                this.reading_volume = None;
                this.follow_volume(cx);
            },
        )]
    }

    fn adjust_audio_stream(&mut self, id: u32, level: f32, done: bool, cx: &mut Context<Self>) {
        let level = level.clamp(0.0, 1.0);
        let Some(stream) = self
            .denial
            .audio_streams
            .as_mut()
            .and_then(|streams| streams.iter_mut().find(|stream| stream.id == id))
        else {
            return;
        };
        stream.level = level;
        cx.notify();
        if !done {
            return;
        }
        self.denial.audio_stream_revision += 1;
        self.denial.audio_stream_writes += 1;
        let link = self.denial.link.clone();
        cx.spawn(async move |this, cx| {
            let result = link
                .set_audio_stream(id, (level * 100.0).round() as u8)
                .await;
            let _ = this.update(cx, |view, cx| {
                view.denial.audio_stream_writes -= 1;
                if let Err(Refusal(why)) = result {
                    view.note(
                        fill(
                            "Could not change {what}: {why}",
                            &[
                                ("what", &say("Application audio").to_lowercase()),
                                ("why", &why),
                            ],
                        ),
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn follow_volume(&mut self, cx: &mut Context<Self>) {
        if !self.screen.is_page("sound") {
            self.reading_volume = None;
            return;
        }
        if self.reading_volume.is_some() {
            return;
        }
        self.reading_volume = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok((link, revision)) = this.update(cx, |view, cx| {
                    view.read_call_volume(cx);
                    (view.denial.link.clone(), view.denial.audio_stream_revision)
                }) else {
                    return;
                };
                let (volume, streams) =
                    futures_lite::future::zip(link.volume(), link.audio_streams()).await;
                let taken = this.update(cx, |view, cx| {
                    if view.denial.audio_stream_revision == revision
                        && view.denial.audio_stream_writes == 0
                        && view.sliding.is_none()
                    {
                        view.denial.audio_streams = streams.ok();
                        cx.notify();
                    }
                    // The finger's level stands until it lets go.
                    if view.sliding != Some(MEDIA.into()) && !view.denial.volume_sending {
                        view.denial.volume = volume.ok();
                        cx.notify();
                    }
                });
                if taken.is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        }));
    }

    /// Reads the lock PIN's length and the enrolled fingers.
    pub(super) fn read_lock(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let (length, encryption) = cx
                .background_spawn(async { (lock::pin_length(), lock::encryption()) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if (view.lock.pin_length, view.lock.encryption) != (length, encryption) {
                    view.lock.pin_length = length;
                    view.lock.encryption = encryption;
                    cx.notify();
                }
            });
        })
        .detach();
        self.read_fingers(cx);
    }

    /// Islands over Lock screen and security on a phone that encrypts the
    /// person's data. While it is not encrypted, red ones: the first opens
    /// the manual's steps to encrypt it, and a second says when the phone has
    /// no TrustZone to keep the key securely. A green one says when it is
    /// encrypted under a key that TrustZone KeyMint seals.
    pub(super) fn encryption_islands(&self, layer: Layer, cx: &mut Context<Self>) -> Vec<Div> {
        let Some(encryption) = self.lock.encryption else {
            return Vec::new();
        };
        if encryption.home {
            if !encryption.hardware_key {
                return Vec::new();
            }
            return vec![
                self.tinted_island(self.look.palette.success)
                    .child(self.row(
                        "encryption",
                        None,
                        "Your data is encrypted",
                        Some(say("Protected by a hardware-backed key")),
                        (true, true),
                    )),
            ];
        }
        let error = self.look.palette.error;
        let row = self
            .row(
                "encryption",
                None,
                "Your data is not encrypted",
                Some(say("The manual shows how to encrypt it")),
                (true, true),
            )
            .child(icon(Icon::Outgoing, px(20.), solid(error)));
        let row = self.live(row, layer.live(), cx, |_, _, cx| {
            cx.open_url(match language() {
                Language::Chinese => ENCRYPT_MANUAL_CHINESE,
                _ => ENCRYPT_MANUAL,
            })
        });
        let mut parts = vec![self.tinted_island(error).child(row)];
        if encryption.trustzone == Some(false) {
            parts.push(self.tinted_island(error).child(self.row(
                "no-trustzone",
                None,
                "This device cannot encrypt securely",
                Some(say(
                    "It lacks the hardware, or the driver for it, to keep the encryption key safe",
                )),
                (true, true),
            )));
        }
        parts
    }

    /// An island in `color`, the error's red or the success's green.
    fn tinted_island(&self, color: u32) -> Div {
        island(&self.look)
            .bg(tint(color, 0.16))
            .border_1()
            .border_color(tint(color, 0.45))
    }

    /// The fingerprints, behind the PIN: asked for, or set first when there
    /// is none, since fingerprints never unlock without one. The PIN opens
    /// Denial's fingerprint session; the password only sets a first PIN.
    pub(super) fn open_fingers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.lock.pin_length {
            Some(0) => self.ask_lock_pin(None, true, window, cx),
            Some(_) => self.ask_pin_dialog(Dialog::CheckPin { error: None }, window, cx),
            None => self.note("The screen lock does not answer", cx),
        }
    }

    /// Asks for the account password and a new PIN, twice; `fingers` when
    /// the fingerprints open after it. Says `error` when asked again.
    pub(super) fn ask_lock_pin(
        &mut self,
        error: Option<&'static str>,
        fingers: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_secrets(cx);
        self.show(Dialog::LockPin { error, fingers }, cx);
        window.focus(&self.password.focus_handle(cx), cx);
    }

    pub(super) fn ask_change_pin(
        &mut self,
        error: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_pin_dialog(Dialog::ChangePin { error }, window, cx);
    }

    /// Shows `dialog`, which starts with the current PIN.
    fn ask_pin_dialog(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_secrets(cx);
        self.show(dialog, cx);
        window.focus(&self.current_pin.focus_handle(cx), cx);
    }

    fn ask_clear_pin(
        &mut self,
        error: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_secrets(cx);
        self.show(Dialog::ClearPin { error }, cx);
        window.focus(&self.password.focus_handle(cx), cx);
    }

    /// Hands `request` to Denial's PIN helper, then does what follows it, or
    /// asks again after a wrong password or PIN.
    pub(super) fn send_pin(
        &mut self,
        request: PinRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lock.busy {
            return;
        }
        self.lock.busy = true;
        cx.notify();
        let after = request.after();
        cx.spawn_in(window, async move |this, cx| {
            let (outcome, opened) = cx.background_spawn(async move { request.send() }).await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.lock.busy = false;
                view.pin_sent(after, outcome, window, cx);
                if let Some(opened) = opened {
                    view.session_opened(opened, window, cx);
                }
            });
        })
        .detach();
    }

    /// Opens Denial's fingerprint session with `pin`, then the fingerprints.
    pub(super) fn open_session(
        &mut self,
        pin: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lock.busy {
            return;
        }
        self.lock.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let opened = cx
                .background_spawn(async move { fingerprint::Session::open(&pin) })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.lock.busy = false;
                view.session_opened(opened, window, cx);
            });
        })
        .detach();
    }

    fn session_opened(&mut self, opened: Opened, window: &mut Window, cx: &mut Context<Self>) {
        let again = |view: &mut Self, error, window: &mut Window, cx: &mut Context<Self>| {
            view.ask_pin_dialog(Dialog::CheckPin { error: Some(error) }, window, cx)
        };
        match opened {
            Opened::Open(session, enrolled) => {
                self.dismiss(window, cx);
                self.follow_session(session, enrolled, cx);
                if self.screen != Screen::Fingers {
                    self.open(Screen::Fingers, window, cx);
                }
            }
            Opened::WrongPin => again(self, "Wrong PIN", window, cx),
            Opened::Wait(seconds) => {
                self.dismiss(window, cx);
                self.note(
                    fill(
                        "Too many tries. Wait {count} s",
                        &[("count", &seconds.to_string())],
                    ),
                    cx,
                );
            }
            Opened::NoPin => {
                self.lock.pin_length = Some(0);
                self.ask_lock_pin(None, true, window, cx);
            }
            Opened::Failed => {
                self.dismiss(window, cx);
                self.note("Fingerprints cannot change now", cx);
            }
        }
    }

    fn pin_sent(
        &mut self,
        after: After,
        outcome: Outcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let wrong = match outcome {
            Outcome::WrongPassword => "Wrong password",
            Outcome::WrongPin => "Wrong PIN",
            Outcome::InvalidPin => "Use 6 digits",
            Outcome::Failed => {
                self.dismiss(window, cx);
                self.note("Could not change the screen lock", cx);
                return;
            }
            Outcome::Saved | Outcome::Cleared => {
                self.dismiss(window, cx);
                match after {
                    After::Set { length, fingers } => {
                        self.lock.pin_length = Some(length);
                        // With `fingers` the session opens next, with this PIN.
                        if !fingers {
                            self.note("The lock screen asks for the PIN", cx);
                        }
                    }
                    After::Change { length } => {
                        self.lock.pin_length = Some(length);
                        self.note("The PIN is changed", cx);
                    }
                    After::Clear => {
                        self.lock.pin_length = Some(0);
                        self.note(
                            if self
                                .fingers
                                .enrolled
                                .as_ref()
                                .is_some_and(|fingers| !fingers.is_empty())
                            {
                                "Fingerprints stop unlocking until a PIN is set"
                            } else {
                                "The lock screen asks for the password"
                            },
                            cx,
                        );
                    }
                }
                return;
            }
        };
        match after {
            After::Set { fingers, .. } => self.ask_lock_pin(Some(wrong), fingers, window, cx),
            After::Change { .. } => self.ask_change_pin(Some(wrong), window, cx),
            After::Clear => self.ask_clear_pin(Some(wrong), window, cx),
        }
    }
}

/// What goes to Denial's PIN helper.
pub(super) enum PinRequest {
    /// A first PIN, or one forgotten, behind the account password.
    Set {
        password: String,
        pin: String,
        fingers: bool,
    },
    Change {
        current: String,
        pin: String,
    },
    Clear {
        password: String,
    },
}

/// What follows a request once the helper says yes; no secrets.
#[derive(Clone, Copy)]
enum After {
    Set { length: u32, fingers: bool },
    Change { length: u32 },
    Clear,
}

impl PinRequest {
    fn after(&self) -> After {
        match self {
            PinRequest::Set { pin, fingers, .. } => After::Set {
                length: pin.len() as u32,
                fingers: *fingers,
            },
            PinRequest::Change { pin, .. } => After::Change {
                length: pin.len() as u32,
            },
            PinRequest::Clear { .. } => After::Clear,
        }
    }

    /// The helper's answer and, for a first PIN the fingerprints asked
    /// for, their session, opened with it.
    fn send(self) -> (Outcome, Option<Opened>) {
        match self {
            PinRequest::Set {
                password,
                pin,
                fingers,
            } => {
                let outcome = lock::set_pin(&password, &pin);
                let opened = (fingers && outcome == Outcome::Saved)
                    .then(|| fingerprint::Session::open(&pin));
                (outcome, opened)
            }
            PinRequest::Change { current, pin } => (lock::change_pin(&current, &pin), None),
            PinRequest::Clear { password } => (lock::clear_pin(&password), None),
        }
    }
}

/// Puts `values` at `path` in the place of what is there, but for the keys
/// `kept`.
fn reset(document: &mut Value, path: &str, kept: &[&str], mut values: Value) {
    let old = denial::at(document, path);
    for key in kept {
        if let Some(value) = old.get(key) {
            values[*key] = value.clone();
        }
    }
    denial::put(document, path, values);
}

fn parse_rgb(text: &str) -> Option<u32> {
    let text = text.trim().trim_start_matches('#');
    (text.len() == 6 && text.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(text, 16).ok())
        .flatten()
}

/// Where a duration scale lies on a speed slider from `slowest` (0) to
/// `fastest` (1), evenly in ratio; None for a scale that is no duration.
fn speed_level(scale: f32, fastest: f32, slowest: f32) -> Option<f32> {
    (scale > 0.0 && scale.is_finite())
        .then(|| ((slowest / scale).ln() / (slowest / fastest).ln()).clamp(0.0, 1.0))
}

/// The duration scale at `level` on a speed slider from `slowest` (0) to
/// `fastest` (1).
fn speed_scale(level: f32, fastest: f32, slowest: f32) -> f32 {
    slowest * (fastest / slowest).powf(level.clamp(0.0, 1.0))
}

/// Whether the active display declared an adjustable always-on brightness range
/// in Denial's settings document metadata.
fn always_on_brightness_supported(document: &Value) -> bool {
    denial::at(document, "alwaysOnBrightnessSupported") == &json!(true)
}

/// Where the always-on brightness slider starts before the user moves it:
/// Denial maps the panel profile's default `brightness` into `0..=1`.
fn always_on_brightness_default(document: &Value, fallback: f32) -> f32 {
    denial::at(document, "alwaysOnBrightnessDefault")
        .as_f64()
        .filter(|value| value.is_finite())
        .map_or(fallback, |value| (value as f32).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::{
        always_on_brightness_default, always_on_brightness_supported, json, reset, speed_level,
        speed_scale,
    };

    #[test]
    fn a_reset_keeps_what_is_not_its_own() {
        let mut document = json!({"lockScreen": {"wallpaper": "file:/a", "blurRadius": 3}});
        reset(
            &mut document,
            "lockScreen",
            &["wallpaper", "alwaysOnApp"],
            json!({"blurRadius": 8}),
        );
        assert_eq!(
            document,
            json!({"lockScreen": {"wallpaper": "file:/a", "blurRadius": 8}})
        );
    }

    #[test]
    fn the_tuned_speed_is_in_the_middle_and_the_ends_are_the_bounds() {
        assert_eq!(speed_level(1.0, 0.5, 2.0), Some(0.5));
        assert_eq!(speed_level(2.0, 0.5, 2.0), Some(0.0));
        assert_eq!(speed_level(0.5, 0.5, 2.0), Some(1.0));
        assert_eq!(speed_level(0.0, 0.5, 2.0), None);
        assert!((speed_scale(0.5, 0.5, 2.0) - 1.0).abs() < 1e-6);
        assert!((speed_scale(1.0, 0.5, 2.0) - 0.5).abs() < 1e-6);
        assert!((speed_scale(0.0, 0.5, 2.0) - 2.0).abs() < 1e-6);
        for step in 0..=100 {
            let level = step as f32 / 100.0;
            let back = speed_level(speed_scale(level, 0.5, 2.0), 0.5, 2.0).unwrap();
            assert!((back - level).abs() < 1e-4, "{level}");
        }
    }

    #[test]
    fn always_on_brightness_follows_compositor_capability_and_default() {
        assert!(!always_on_brightness_supported(&json!({})));
        assert!(!always_on_brightness_supported(
            &json!({"alwaysOnBrightnessSupported": false})
        ));
        assert!(!always_on_brightness_supported(
            &json!({"alwaysOnBrightnessSupported": "yes"})
        ));
        assert!(always_on_brightness_supported(
            &json!({"alwaysOnBrightnessSupported": true})
        ));

        assert_eq!(always_on_brightness_default(&json!({}), 0.5), 0.5);
        assert_eq!(
            always_on_brightness_default(&json!({"alwaysOnBrightnessDefault": 0.1618}), 0.5),
            0.1618
        );
        assert_eq!(
            always_on_brightness_default(&json!({"alwaysOnBrightnessDefault": -0.2}), 0.5),
            0.0
        );
        assert_eq!(
            always_on_brightness_default(&json!({"alwaysOnBrightnessDefault": 1.8}), 0.5),
            1.0
        );
        assert_eq!(
            always_on_brightness_default(&json!({"alwaysOnBrightnessDefault": "bad"}), 0.5),
            0.5
        );
    }
}
