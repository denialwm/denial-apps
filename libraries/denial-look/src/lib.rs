//! Denial's application look for native Rust clients.
//!
//! Tokens follow Denial's docs/MOBILE_APP_MATERIALS.md, on phones and in
//! wide windows alike: the window frost, islands, glass groups and chips.
//! The user's appearance, accent, opacity,
//! roundness and motion come from the settings the running Denial session
//! publishes in $XDG_RUNTIME_DIR/denial/settings.json, the accent taken from
//! the wallpaper from Denial's ~/.local/state/denial/accent-color-v1, and
//! `SettingsWatch` follows both.
//! The language the apps' words are in comes from there too (`words`), and
//! the clock their times are written on (`clock`).

pub mod clock;
pub mod spring;
mod watch;
pub mod words;

use std::path::PathBuf;
use std::time::Instant;

use serde_json::Value;

pub use spring::{Spring, SpringParams, springs};
pub use watch::SettingsWatch;

/// The two application appearances, from `appearance.colorSchemePreference`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    Dark,
    Light,
}

pub mod palette {
    /// Every color and alpha that changes with the appearance. Apps select
    /// these roles; they never copy the values.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Palette {
        pub canvas: u32,
        pub raised: u32,
        pub control: u32,
        /// Tint of the window backing, glass groups and chips.
        pub glass: u32,
        pub foreground: u32,
        pub secondary: u32,
        pub separator: u32,
        pub separator_alpha: f32,
        /// Error text, as in a chip that says a message was not sent.
        pub error: u32,
        /// Success, as in an island that says the data is protected.
        pub success: u32,
        /// Glass groups never go below this tint alpha.
        pub group_floor: f32,
        /// Chips never go below this tint alpha.
        pub chip_floor: f32,
        /// The window backing and an island's glass together never tint the
        /// frost less than this, so secondary text on an island keeps 4.5:1
        /// even over white frost (black frost in the light appearance).
        pub island_floor: f32,
        /// Islands lit as panes: the foreground at this alpha over a ground
        /// at least `ground_floor` deep, so islands read lighter than the
        /// gutters, as they do in the light appearance, where the glass is
        /// white. Zero keeps islands as deeper glass than the ground.
        pub pane_lift: f32,
        /// The window backing never tints the frost less than this while
        /// islands are lit panes: deep enough that a lit island still keeps
        /// secondary text at 4.5:1 over white frost.
        pub ground_floor: f32,
        /// Black at this alpha under floating groups and islands.
        pub shadow_alpha: f32,
        /// Foreground at this alpha on the edge of groups and chips.
        pub edge_alpha: f32,
        /// Foreground at this alpha on the edge of islands; zero for none.
        pub island_edge_alpha: f32,
    }

    pub const DARK: Palette = Palette {
        canvas: 0x22211F,
        raised: 0x2C2B29,
        control: 0x383734,
        glass: 0x000000,
        foreground: 0xF2F1EF,
        secondary: 0xBBB9B5,
        separator: 0xB5B2AB,
        separator_alpha: 0x24 as f32 / 255.0,
        error: 0xFF8A80,
        success: 0x81C995,
        group_floor: 0.30,
        chip_floor: 0.50,
        island_floor: 0.72,
        pane_lift: 0.06,
        ground_floor: 0.77,
        shadow_alpha: 0.18,
        edge_alpha: 0.12,
        island_edge_alpha: 0.0,
    };

    pub const LIGHT: Palette = Palette {
        canvas: 0xF7F6F3,
        raised: 0xFFFFFF,
        control: 0xEEECE7,
        glass: 0xFFFFFF,
        foreground: 0x292825,
        secondary: 0x625F59,
        separator: 0x625F59,
        separator_alpha: 0.16,
        error: 0xB3261E,
        success: 0x188038,
        group_floor: 0.50,
        chip_floor: 0.70,
        island_floor: 0.86,
        pane_lift: 0.0,
        ground_floor: 0.0,
        shadow_alpha: 0.08,
        edge_alpha: 0.10,
        island_edge_alpha: 0.10,
    };

    /// Fill of a confirm button for something that cannot be undone, and of
    /// the end-call button. Nothing else is red.
    pub const DESTRUCTIVE: u32 = 0xD2453B;

    /// Fill of the button that places or answers a call. Nothing else is
    /// green.
    pub const CALL: u32 = 0x3E9B5B;

    /// Avatar fills for people without a photo, mid-tones under light
    /// initials in either appearance.
    const AVATARS: [u32; 8] = [
        0x6E5A8A, 0x4F7A8C, 0x7C6A4E, 0x5B7F62, 0x8A5560, 0x4E6585, 0x6A7B4F, 0x7A5E78,
    ];

    /// The same avatar fill for `key`, a number or a name, every time.
    pub fn avatar(key: &str) -> u32 {
        let hash = key
            .bytes()
            .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b.into()));
        AVATARS[hash as usize % AVATARS.len()]
    }
}

/// Geometry shared by every floating group, island and chip; the alphas that
/// go with it are in the palette.
pub mod floating {
    pub const EDGE_WIDTH: f32 = 0.5;
    pub const SHADOW_BLUR: f32 = 17.0;
    pub const SHADOW_OFFSET_Y: f32 = 4.0;
    /// The deeper shadow of an island lifted by a long press: black at this
    /// alpha, in either appearance.
    pub const LIFT_SHADOW_ALPHA: f32 = 0.35;
    pub const LIFT_SHADOW_BLUR: f32 = 21.0;
    pub const LIFT_SHADOW_OFFSET_Y: f32 = 7.0;
    /// Radius of the blur under glass groups and text fields: two standard
    /// deviations, so what scrolls under them reads as shapes, not words.
    pub const BACKDROP_BLUR: f32 = 28.0;
}

/// Durations in milliseconds, on Denial's duration scale through
/// `Look::tween`, and the distances that go with them. MOBILE_APP_MATERIALS.md
/// has the table they come from.
pub mod motion {
    /// Launch: islands rise and fade in one after another, with ease-out
    /// cubic.
    pub const LAUNCH_DELAY: u64 = 120;
    pub const LAUNCH_STEP: u64 = 45;
    pub const LAUNCH: u64 = 380;
    pub const LAUNCH_RISE: f32 = 18.0;
    /// Glass groups fade in at launch.
    pub const GROUP_FADE: u64 = 160;
    /// Between screens: what leaves fades out, then what arrives rises in,
    /// nearest first, on the decelerate curve.
    pub const OUT: u64 = 160;
    pub const IN: u64 = 240;
    pub const IN_STEP: u64 = 18;
    pub const IN_RISE: f32 = 17.0;
    /// A bottom group drops away by this much, and composer islands rise by
    /// it; they arrive `BOTTOM_DELAY` into the switch.
    pub const BOTTOM_TRAVEL: f32 = 28.0;
    pub const BOTTOM_DELAY: u64 = 120;
    /// Between tabs the screens slide side by side, the way the tabs are
    /// ordered, on the decelerate curve; nothing fades.
    pub const SLIDE: u64 = 300;
    /// Glass group contents cross-fade: out over `GROUP_OUT`, in over
    /// `GROUP_IN` from `GROUP_IN_DELAY`.
    pub const GROUP_OUT: u64 = 100;
    pub const GROUP_IN_DELAY: u64 = 140;
    pub const GROUP_IN: u64 = 140;
    /// A new message rises and fades in, ease-out cubic.
    pub const NEW_MESSAGE: u64 = 300;
    pub const NEW_MESSAGE_RISE: f32 = 16.0;
    /// Long press: the island lifts over `LIFT`, its shadow deepening to
    /// `floating::LIFT_SHADOW_*`; the rest dims to `DIM_ALPHA` over `DIM`,
    /// and its actions fade in meanwhile.
    pub const LIFT: u64 = 120;
    pub const DIM: u64 = 160;
    pub const DIM_ALPHA: f32 = 0.28;
    /// Chips only fade, in this long.
    pub const CHIP_FADE: u64 = 160;
    /// An unread count fades out after its conversation opens.
    pub const READ: u64 = 420;
    /// A short notice stays this long. Not scaled: it is read, not watched.
    pub const NOTICE: u64 = 1800;

    /// Something small that appears, such as a password dot: it grows from
    /// `APPEAR_FROM` of its size on `ease_out_back`.
    pub const APPEAR: u64 = 240;
    pub const APPEAR_FROM: f32 = 0.35;
    /// It shrinks away on `ease_in`. Several leaving at once go last first,
    /// `VANISH_STEP` apart, all gone within `VANISH_STAGGER` more.
    pub const VANISH: u64 = 150;
    pub const VANISH_STEP: u64 = 14;
    pub const VANISH_STAGGER: u64 = 120;
    /// A refusal, such as a wrong password: the card shakes sideways by up
    /// to `SHAKE_DISTANCE`.
    pub const SHAKE: u64 = 480;
    pub const SHAKE_DISTANCE: f32 = 10.0;
    /// A text cursor blinks this often. Not scaled: it is not motion.
    pub const BLINK: u64 = 530;
    /// Waiting, such as a password being checked: a wave runs along a row
    /// of items, `PULSE_FLOOR` to full size, `PULSE_RATE` half-turns a
    /// second, `PULSE_LAG` radians behind from item to item.
    pub const PULSE_FLOOR: f32 = 0.62;
    pub const PULSE_RATE: f32 = 1.7;
    pub const PULSE_LAG: f32 = 0.55;

    /// Where a shake is at progress `t`, from -1 to 1: three swings that
    /// die away.
    pub fn shake(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        (t * std::f32::consts::PI * 6.0).sin() * (1.0 - t)
    }

    /// The size of item `index` of a waiting wave `seconds` after it began,
    /// from `PULSE_FLOOR` to 1.
    pub fn pulse(seconds: f32, index: usize) -> f32 {
        let wave = 0.5
            + 0.5 * (seconds * std::f32::consts::PI * PULSE_RATE - index as f32 * PULSE_LAG).sin();
        PULSE_FLOOR + (1.0 - PULSE_FLOOR) * wave
    }
}

/// How many of the screen's logical pixels one of an app's own is: Denial's
/// apps are laid out a tenth smaller than the screen's scale, and the App
/// size setting multiplies that again. They still draw at the screen's full
/// resolution. Never applied alone: [`app_zoom`] gives the whole zoom, and
/// `denial_look_gpui::zoom_app` sets it.
pub const APP_ZOOM: f32 = 0.9;

/// What an app's windows are to Denial, which decides who applies the apps
/// scale (Settings' App size).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// An ordinary window. Denial draws it at the apps scale itself.
    Window,
    /// A layer-shell surface, such as a phone's system dialog. Denial keeps
    /// it at the shell's scale, so the app applies the apps scale itself.
    Layer,
}

/// The zoom an app's windows take, so every app comes out the same size
/// at any App size: [`APP_ZOOM`], times the apps scale where Denial does
/// not apply it. `denial_look_gpui::zoom_app` sets it.
pub fn app_zoom(surface: Surface) -> f32 {
    zoom_for(surface, apps_scale())
}

fn zoom_for(surface: Surface, apps_scale: f32) -> f32 {
    match surface {
        Surface::Window => APP_ZOOM,
        Surface::Layer => APP_ZOOM * apps_scale,
    }
}

/// Layout of a phone screen, in the app's own units ([`APP_ZOOM`]). What
/// the shell draws over the window keeps the shell's size on the screen.
pub mod mobile {
    /// Denial's status strip, above the window: the app is configured below
    /// it, and the strip is painted with the window's pixel at (5, 5).
    pub const STATUS_STRIP: f32 = 34.0 / super::APP_ZOOM;
    /// The shell's gesture zone at the bottom of the window: its pill and
    /// home gesture. No controls there.
    pub const GESTURE_INSET: f32 = 37.0 / super::APP_ZOOM;
    /// The shell lifts the whole scene by this much at most while the
    /// on-screen keyboard is up.
    pub const KEYBOARD_LIFT: f32 = 262.0 / super::APP_ZOOM;
    /// Space between the on-screen keyboard and what rides on it: the
    /// gutter, as between any two islands.
    pub const KEYBOARD_GAP: f32 = super::INSET;
    /// From a screen's content to the window's left and right edges: more
    /// than the gutter between islands, so colored cards and islands don't
    /// crowd the edge. The top group and the tab bar keep their own places.
    pub const CONTENT_EDGE: f32 = 12.0;
    /// Between two islands or cards on a phone screen, and under the top
    /// group. A caption chip keeps the gutter to the island it names.
    pub const ISLAND_GAP: f32 = 10.0;
    /// Smallest tappable control.
    pub const TOUCH: f32 = 48.0;
    /// Height of the top and of the bottom glass group.
    pub const GROUP_HEIGHT: f32 = 56.0;
    /// Height of a tab bar's tabs. The bar is anchored: opaque, the
    /// window's full width, from the bottom edge up, the gesture zone under
    /// its tabs.
    pub const TAB_BAR: f32 = 52.0;
    /// Height of the composer field and its Send island.
    pub const COMPOSER_HEIGHT: f32 = 48.0;
    /// Avatar of a person or thing shown on its own, as a search hit.
    pub const AVATAR: f32 = 46.0;
    /// Avatar in a list row: a conversation, a call, a suggestion.
    pub const ROW_AVATAR: f32 = 42.0;
    /// Avatar in the top group.
    pub const AVATAR_SMALL: f32 = 36.0;
    /// Text on a chip.
    pub const CHIP_TEXT: f32 = 12.0;

    /// Where what rides on the on-screen keyboard sits, lp above the
    /// window's bottom edge while the keyboard is `keyboard` lp tall, 0 when
    /// it is down: on the gesture zone, or a gap above the keys. Only text
    /// fields ride on the keys; everything else stays where it is, under the
    /// keyboard's glass.
    pub fn bottom_inset(keyboard: f32) -> f32 {
        (keyboard + KEYBOARD_GAP).max(GESTURE_INSET)
    }

    /// Padding above the first island of a scroll viewport, which starts at
    /// the top group's upper edge: the group and the gap under it.
    pub fn content_top() -> f32 {
        GROUP_HEIGHT + ISLAND_GAP
    }

    /// Padding under the last island of a scroll viewport, which runs to the
    /// window's bottom edge, under the gesture zone and the keyboard: the
    /// gutter clear of everything at the bottom. `fixed` lp stay on the
    /// gesture zone (a tab bar, a call bar) and are under the keyboard while
    /// it is up; `riding` lp ride on the keys (a composer).
    pub fn content_bottom(keyboard: f32, fixed: f32, riding: f32) -> f32 {
        let keys = if riding > 0.0 {
            bottom_inset(keyboard) + riding
        } else {
            keyboard
        };
        (GESTURE_INSET + fixed).max(keys) + super::INSET
    }

    /// The top of a scrolling screen that leaves as its content scrolls on
    /// and comes back as soon as it scrolls back, wherever it is: how far it
    /// is up and away, lp, out of `range`.
    #[derive(Clone, Copy, Debug, Default)]
    pub struct ScrollAway {
        /// The content's scroll offset when last followed.
        last: f32,
        away: f32,
    }

    impl ScrollAway {
        /// Starts over shown, the content at `offset`.
        pub fn shown(offset: f32) -> Self {
            Self {
                last: offset,
                away: 0.0,
            }
        }

        /// Follows the content to `offset`, lp scrolled from its start, and
        /// says how far up the top is now. It moves with the content, up to
        /// `range` away, and never further than the content has scrolled, so
        /// at the start it is all there.
        pub fn follow(&mut self, offset: f32, range: f32) -> f32 {
            let offset = offset.max(0.0);
            self.away = (self.away + offset - self.last).clamp(0.0, range.min(offset));
            self.last = offset;
            self.away
        }

        pub fn away(&self) -> f32 {
            self.away
        }
    }

    /// How far the shell lifts a view `height` tall for the keyboard.
    pub fn keyboard_lift(height: f32) -> f32 {
        (0.3 * height).min(KEYBOARD_LIFT)
    }
}

/// Distance of floating groups and islands from the window edge and from
/// each other: the gutter.
pub const INSET: f32 = 6.0;
/// Foreground at this alpha fills a control inside an island or group;
/// controls never get their own glass.
pub const CONTROL_FILL: f32 = 0.08;
/// Foreground at this alpha fills a control while it is pressed.
pub const PRESSED_FILL: f32 = 0.16;
/// Foreground at this alpha fills a row under the pointer.
pub const HOVER_FILL: f32 = 0.05;
pub const MIN_RADIUS: f32 = 3.0;
/// An island or group keeps at least this share of the interface radius, and
/// what is nested in a container this share of the container's: at low
/// roundness the gutter would otherwise take the whole radius and leave
/// squares.
const GROUP_SHARE: f32 = 0.7;
const NESTED_SHARE: f32 = 0.55;
/// The radius at roundness 1, for windows and for the interface alike.
const BASE_RADIUS: f32 = 20.0;
/// The roundness of windows and of the interface until they are set, as the
/// shell keeps them.
const WINDOW_ROUNDNESS: f32 = 0.5;
const INTERFACE_ROUNDNESS: f32 = 1.2;
/// Below this the compositor would leave soft shadows as isolated frost.
const MIN_WINDOW_ALPHA: f32 = 3.0 / 255.0;
/// The shell's glass opacity when the settings hold none.
const GLASS_OPACITY: f32 = 0.4;
const DEFAULT_ACCENT: u32 = 0xD0BCFF;
/// Accent text is shifted toward the foreground until it reaches this
/// contrast against canvas.
const ACCENT_TEXT_CONTRAST: f32 = 4.5;

/// `R_child = max(R_min, R_container - d, 0.55 R_container)`: the corner
/// follows its container's, and stays round where the gutter would take
/// the whole radius.
pub fn nested_radius(container: f32, inset: f32) -> f32 {
    (container - inset)
        .max(container * NESTED_SHARE)
        .max(MIN_RADIUS)
}

pub struct Look {
    pub appearance: Appearance,
    pub palette: palette::Palette,
    pub accent: u32,
    /// Text and icons on an accent fill.
    pub on_accent: u32,
    /// The accent for text on opaque surfaces: readable against canvas.
    pub accent_text: u32,
    /// Alpha of the glass tint behind the whole window. At 1.0 the window is
    /// opaque canvas; below it Denial frosts the desktop behind the window.
    pub window_alpha: f32,
    /// The user's app-panel opacity, before the group and chip floors.
    pub panel_alpha: f32,
    /// The corners of windows: the window roundness.
    pub window_radius: f32,
    /// What everything inside a window is rounded from: the interface
    /// roundness.
    pub interface_radius: f32,
    /// Denial's animation duration scale; zero means reduced motion.
    pub duration_scale: f32,
    /// Denial's vibration strength in percent (0..=200); zero when vibration
    /// is turned off (`sound.vibration` / `sound.vibrationStrength`).
    pub vibration_strength: u8,
    /// The user's font family, if they chose one.
    pub font: Option<String>,
}

/// `$XDG_CONFIG_HOME/denial/settings.json`, else `~/.config/denial/settings.json`.
fn settings_path() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .map(|dir| dir.join("denial/settings.json"))
}

/// Where the running session publishes its settings in one piece, every
/// default included: `$XDG_RUNTIME_DIR/denial/settings.json`.
fn runtime_settings_path() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("denial/settings.json"))
}

/// Denial's settings as the running session has them. Without a session,
/// the user's own file, which holds only what they changed; Null when there
/// is none to read. Reads a file: never from a render.
pub fn settings() -> Value {
    [runtime_settings_path(), settings_path()]
        .into_iter()
        .flatten()
        .find_map(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null)
}

/// Denial's apps scale (`apps.scale`, 1 to 3): how much larger than the
/// shell apps are drawn. Read only through [`app_zoom`].
fn apps_scale() -> f32 {
    settings()["apps"]["scale"]
        .as_f64()
        .map(|scale| scale as f32)
        .filter(|scale| (1.0..=3.0).contains(scale))
        .unwrap_or(1.0)
}

/// Where Denial keeps the accent it took from the wallpaper:
/// `$XDG_STATE_HOME/denial/accent-color-v1`, else under `~/.local/state`.
fn wallpaper_accent_path() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .map(|dir| dir.join("denial/accent-color-v1"))
}

/// The wallpaper's accent as Denial keeps it: the magic `DENACNT\0`, the
/// format 1, then red, green and blue.
fn wallpaper_accent(bytes: &[u8]) -> Option<u32> {
    match bytes {
        [b'D', b'E', b'N', b'A', b'C', b'N', b'T', 0, 1, r, g, b] => {
            Some(u32::from_be_bytes([0, *r, *g, *b]))
        }
        _ => None,
    }
}

impl Look {
    pub fn load() -> Self {
        let settings = settings();
        words::follow(&settings);
        clock::follow(&settings);
        let wallpaper = wallpaper_accent_path()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| wallpaper_accent(&bytes));
        Self::from_settings_and_wallpaper(&settings, wallpaper)
    }

    pub fn from_settings(settings: &Value) -> Self {
        Self::from_settings_and_wallpaper(settings, None)
    }

    /// The look `settings` give, with the accent Denial took from the
    /// wallpaper when they ask for that one.
    pub fn from_settings_and_wallpaper(settings: &Value, wallpaper: Option<u32>) -> Self {
        let appearance = &settings["appearance"];
        let number = |value: &Value, default: f32| {
            value
                .as_f64()
                .map(|n| n as f32)
                .filter(|n| n.is_finite())
                .unwrap_or(default)
        };
        // noPreference keeps Denial's dark fallback, as the shell does.
        let (scheme, palette) = match appearance["colorSchemePreference"].as_str() {
            Some("preferLight") => (Appearance::Light, palette::LIGHT),
            _ => (Appearance::Dark, palette::DARK),
        };
        let accent = match (
            appearance["accentSource"].as_str(),
            appearance["customAccentColor"].as_u64(),
        ) {
            (Some("custom"), Some(argb)) => (argb & 0xFF_FFFF) as u32,
            _ => wallpaper.unwrap_or(DEFAULT_ACCENT),
        };
        let glass = &appearance["glass"];
        // As the shell reads the glass: a missing control takes the older
        // shared opacity.
        let glass_number =
            |key: &str, default: f32| number(&glass[key], number(&glass["opacity"], default));
        let (window_alpha, panel_alpha) = match appearance["transparencyMode"].as_str() {
            // Match ShellAppearanceSettings, which defaults to glass when omitted.
            Some("glass") | None => (
                glass_number("windowOpacity", GLASS_OPACITY),
                glass_number("appPanelOpacity", GLASS_OPACITY),
            ),
            // Blur keeps the glass's window opacity, the one key for the
            // backing behind apps.
            Some("blur") => (
                glass_number("windowOpacity", MIN_WINDOW_ALPHA),
                number(&appearance["panelOpacity"], 0.5).clamp(0.05, 1.0),
            ),
            _ => (1.0, 1.0),
        };
        let window_roundness = number(&appearance["windowCornerRadiusScale"], WINDOW_ROUNDNESS);
        let interface_roundness = number(
            &appearance["interfaceCornerRadiusScale"],
            INTERFACE_ROUNDNESS,
        );
        let font = appearance["fontFamily"]
            .as_str()
            .filter(|family| !family.is_empty())
            .map(str::to_owned);
        let sound = &settings["sound"];
        let vibration_strength = if sound["vibration"].as_bool() == Some(false) {
            0
        } else {
            (number(&sound["vibrationStrength"], 1.0).clamp(0.0, 2.0) * 100.0).round() as u8
        };
        Self {
            appearance: scheme,
            palette,
            accent,
            on_accent: on(accent),
            accent_text: readable_toward(accent, palette.foreground, palette.canvas),
            window_alpha: window_alpha.clamp(MIN_WINDOW_ALPHA, 1.0),
            panel_alpha: panel_alpha.clamp(0.0, 1.0),
            window_radius: BASE_RADIUS * window_roundness.max(0.0),
            interface_radius: BASE_RADIUS * interface_roundness.max(0.0),
            duration_scale: number(&settings["animations"]["durationScale"], 1.0).clamp(0.0, 4.0),
            vibration_strength,
            font,
        }
    }

    /// Radius of a floating group or island placed `INSET` from the window
    /// edge.
    pub fn group_radius(&self) -> f32 {
        nested_radius(self.interface_radius, INSET).max(self.interface_radius * GROUP_SHARE)
    }

    /// Radius of message bubbles and of the conversation islands shaped like
    /// them. The last bubble of a run turns its corner toward the sender down
    /// to `MIN_RADIUS`.
    pub fn bubble_radius(&self) -> f32 {
        self.interface_radius.max(MIN_RADIUS)
    }

    /// The window backing: the glass tint at window opacity, never below
    /// the ground floor, or opaque canvas at 1.0. Color and alpha.
    pub fn backing(&self) -> (u32, f32) {
        if self.window_alpha >= 1.0 {
            (self.palette.canvas, 1.0)
        } else {
            (
                self.palette.glass,
                self.window_alpha.max(self.palette.ground_floor),
            )
        }
    }

    /// Tint alpha of a glass group: app-panel opacity, never below the
    /// group floor.
    pub fn group_alpha(&self) -> f32 {
        self.panel_alpha.max(self.palette.group_floor)
    }

    /// An island's fill, color and alpha: a lit pane where the palette lifts
    /// islands (the dark appearance), otherwise the glass tint at app-panel
    /// opacity, deep enough that window and island together reach the island
    /// floor; opaque raised in an opaque window.
    pub fn island_fill(&self) -> (u32, f32) {
        if self.window_alpha >= 1.0 {
            return (self.palette.raised, 1.0);
        }
        if self.palette.pane_lift > 0.0 {
            return (self.palette.foreground, self.palette.pane_lift);
        }
        let floor = 1.0 - (1.0 - self.palette.island_floor) / (1.0 - self.window_alpha);
        (
            self.palette.glass,
            self.panel_alpha.max(floor).clamp(0.0, 1.0),
        )
    }

    /// Tint alpha of a chip: app-panel opacity, never below the chip floor.
    pub fn chip_alpha(&self) -> f32 {
        self.panel_alpha.max(self.palette.chip_floor)
    }

    pub fn tween(&self, millis: u64) -> Tween {
        self.tween_at(Instant::now(), 0, millis)
    }

    /// A tween that starts `delay` milliseconds after `start`, as item i of
    /// a stagger does.
    fn tween_at(&self, start: Instant, delay: u64, millis: u64) -> Tween {
        Tween {
            start,
            scale: self.duration_scale,
            delay: delay as f32,
            millis: millis as f32,
        }
    }

    /// A spring at rest at `value`, on Denial's duration scale.
    pub fn spring(&self, params: SpringParams, value: f32) -> Spring {
        Spring::new(params, value, self.duration_scale)
    }

    pub fn reduced_motion(&self) -> bool {
        self.duration_scale == 0.0
    }

    /// The user's font if installed, otherwise the first installed fallback.
    pub fn font_family(&self, installed: &[String]) -> String {
        self.font
            .iter()
            .map(String::as_str)
            .chain(FALLBACK_FONTS)
            .find(|family| installed.iter().any(|name| name == family))
            .unwrap_or("DejaVu Sans")
            .to_owned()
    }
}

const FALLBACK_FONTS: [&str; 5] = [
    "Noto Sans",
    "Adwaita Sans",
    "Inter",
    "Cantarell",
    "DejaVu Sans",
];

/// A one-shot animation on Denial's duration scale. With reduced motion it
/// is finished on creation, delay included.
#[derive(Clone, Copy)]
pub struct Tween {
    start: Instant,
    scale: f32,
    /// Unscaled milliseconds after `start`.
    delay: f32,
    millis: f32,
}

impl Tween {
    pub fn progress(&self, now: Instant) -> f32 {
        let span = self.millis * self.scale;
        let elapsed = now.saturating_duration_since(self.start).as_secs_f32() * 1000.0;
        if span <= 0.0 {
            // No length: done once its delay is over, at once without motion.
            return if elapsed >= self.delay * self.scale {
                1.0
            } else {
                0.0
            };
        }
        ((elapsed - self.delay * self.scale) / span).clamp(0.0, 1.0)
    }

    pub fn running(&self, now: Instant) -> bool {
        self.progress(now) < 1.0
    }

    /// A tween on this one's clock that starts `delay` milliseconds after
    /// this one does and lasts `millis`.
    pub fn segment(&self, delay: u64, millis: u64) -> Tween {
        Tween {
            delay: self.delay + delay as f32,
            millis: millis as f32,
            ..*self
        }
    }
}

/// The delay of item `index` in a stagger that starts after `first`
/// milliseconds and adds `step` per item.
pub fn stagger(first: u64, step: u64, index: usize) -> u64 {
    first + step * index as u64
}

pub fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

pub fn ease_in_cubic(t: f32) -> f32 {
    t * t * t
}

/// cubic-bezier(0.2, 0.8, 0.2, 1): quick to leave, long to settle. Islands
/// arriving on another screen move on it.
pub fn decelerate(t: f32) -> f32 {
    cubic_bezier(0.2, 0.8, 0.2, 1.0, t)
}

/// cubic-bezier(0.42, 0, 1, 1): starts slowly, leaves at full speed. Things
/// that go away go on it.
pub fn ease_in(t: f32) -> f32 {
    cubic_bezier(0.42, 0.0, 1.0, 1.0, t)
}

/// Overshoots its end by about a tenth, then settles back: things that
/// appear pop in on it.
pub fn ease_out_back(t: f32) -> f32 {
    const C1: f32 = 1.70158;
    const C3: f32 = C1 + 1.0;
    let t = t.clamp(0.0, 1.0) - 1.0;
    1.0 + C3 * t * t * t + C1 * t * t
}

/// The CSS curve cubic-bezier(x1, y1, x2, y2) at `t`.
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let bezier = |a: f32, b: f32, s: f32| {
        let r = 1.0 - s;
        3.0 * r * r * s * a + 3.0 * r * s * s * b + s * s * s
    };
    let t = t.clamp(0.0, 1.0);
    // x(s) rises monotonically, so halving finds the s with x(s) = t.
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..24 {
        let mid = (low + high) / 2.0;
        if bezier(x1, x2, mid) < t {
            low = mid;
        } else {
            high = mid;
        }
    }
    bezier(y1, y2, (low + high) / 2.0)
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub fn lerp_rgb(a: u32, b: u32, t: f32) -> u32 {
    let channel = |shift: u32| {
        let from = ((a >> shift) & 0xFF) as f32;
        let to = ((b >> shift) & 0xFF) as f32;
        (lerp(from, to, t).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// The text color, dark or light foreground, that reads best on `fill`.
pub fn on(fill: u32) -> u32 {
    let (light, dark) = (palette::DARK.foreground, palette::LIGHT.foreground);
    if contrast(fill, light) >= contrast(fill, dark) {
        light
    } else {
        dark
    }
}

/// `color` moved toward `toward` until it reaches `ACCENT_TEXT_CONTRAST`
/// against `ground`.
fn readable_toward(color: u32, toward: u32, ground: u32) -> u32 {
    let mut shifted = color;
    for _ in 0..8 {
        if contrast(shifted, ground) >= ACCENT_TEXT_CONTRAST {
            break;
        }
        shifted = lerp_rgb(shifted, toward, 0.18);
    }
    shifted
}

pub fn contrast(a: u32, b: u32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

fn luminance(rgb: u32) -> f32 {
    let linear = |shift: u32| {
        let c = ((rgb >> shift) & 0xFF) as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A layer surface comes out as large as a window of the same app at
    /// any App size: Denial scales the window, the app scales the layer.
    #[test]
    fn a_layer_surface_matches_a_window() {
        for scale in [1.0, 1.5, 2.25, 3.0] {
            let window = zoom_for(Surface::Window, scale) * scale;
            let layer = zoom_for(Surface::Layer, scale);
            assert!((window - layer).abs() < 1e-6, "apps scale {scale}");
            assert_eq!(zoom_for(Surface::Window, scale), APP_ZOOM);
        }
    }

    /// `fill` at `alpha` over `under`.
    fn over(fill: u32, alpha: f32, under: u32) -> u32 {
        lerp_rgb(under, fill, alpha)
    }

    #[test]
    fn foregrounds_read_on_surfaces_and_floors() {
        for palette in [palette::DARK, palette::LIGHT] {
            for surface in [palette.canvas, palette.raised, palette.control] {
                assert!(contrast(palette.foreground, surface) >= 7.0);
                assert!(contrast(palette.secondary, surface) >= 4.5);
            }
            assert!(contrast(palette.error, palette.raised) >= 4.5);
            assert!(contrast(palette.success, palette.raised) >= 4.5);
            // Chips and groups at their floors over black and white frost.
            // The worst case is dark glass over white frost: chips 3.5:1,
            // groups 1.9:1. The floors were chosen on real wallpapers, whose
            // frost is never white.
            for frost in [0x000000, 0xFFFFFF] {
                let chip = over(palette.glass, palette.chip_floor, frost);
                assert!(
                    contrast(palette.foreground, chip) >= 3.4,
                    "chip on {frost:06x}"
                );
                let group = over(palette.glass, palette.group_floor, frost);
                assert!(
                    contrast(palette.foreground, group) >= 1.8,
                    "group on {frost:06x}"
                );
            }
        }
        assert!(contrast(on(palette::DESTRUCTIVE), palette::DESTRUCTIVE) >= 3.0);
        assert!(contrast(on(palette::CALL), palette::CALL) >= 3.0);
    }

    #[test]
    fn islands_keep_secondary_text_over_the_worst_frost() {
        for (scheme, frost) in [("preferDark", 0xFFFFFF), ("preferLight", 0x000000)] {
            for window in [0.0, 0.25, 0.5, 0.9] {
                let look = Look::from_settings(&serde_json::json!({
                    "appearance": {
                        "colorSchemePreference": scheme,
                        "transparencyMode": "glass",
                        "glass": { "appPanelOpacity": 0.0, "windowOpacity": window },
                    }
                }));
                let (backing, backing_alpha) = look.backing();
                let (fill, alpha) = look.island_fill();
                let island = over(fill, alpha, over(backing, backing_alpha, frost));
                let palette = look.palette;
                assert!(
                    contrast(palette.secondary, island) >= 4.5,
                    "{scheme} at window {window}"
                );
            }
        }
    }

    #[test]
    fn glass_controls_fall_back_to_the_shared_opacity() {
        let look = |glass: serde_json::Value| {
            Look::from_settings(&serde_json::json!({
                "appearance": { "transparencyMode": "glass", "glass": glass }
            }))
        };
        let shared = look(serde_json::json!({ "opacity": 0.19 }));
        assert_eq!(
            shared.backing(),
            (palette::DARK.glass, palette::DARK.ground_floor)
        );
        assert_eq!(shared.panel_alpha, 0.19);
        let own = look(serde_json::json!({ "opacity": 0.19, "windowOpacity": 0.6 }));
        assert_eq!(
            own.backing(),
            (palette::DARK.glass, palette::DARK.ground_floor)
        );
        let deep = look(serde_json::json!({ "windowOpacity": 0.9 }));
        assert_eq!(deep.backing(), (palette::DARK.glass, 0.9));

        // Omitting transparencyMode defaults to glass, matching the shell.
        let omitted = Look::from_settings(&serde_json::json!({
            "appearance": { "glass": { "windowOpacity": 0.5, "appPanelOpacity": 0.4 } }
        }));
        assert_eq!(omitted.window_alpha, 0.5);
        assert_eq!(omitted.panel_alpha, 0.4);

        let off = Look::from_settings(&serde_json::json!({
            "appearance": { "transparencyMode": "off", "glass": { "windowOpacity": 0.5 } }
        }));
        assert_eq!(off.backing().1, 1.0);
        assert_eq!(off.panel_alpha, 1.0);
    }

    #[test]
    fn accent_comes_from_the_wallpaper_unless_custom() {
        let kept = *b"DENACNT\0\x01\x3b\x4a\xa6";
        assert_eq!(wallpaper_accent(&kept), Some(0x3B4AA6));
        assert_eq!(wallpaper_accent(&kept[..11]), None);
        let wallpaper = serde_json::json!({"appearance": {"accentSource": "wallpaper"}});
        let custom = serde_json::json!({
            "appearance": {"accentSource": "custom", "customAccentColor": 0xFF11_2233u32}
        });
        assert_eq!(
            Look::from_settings_and_wallpaper(&wallpaper, Some(0x3B4AA6)).accent,
            0x3B4AA6
        );
        assert_eq!(
            Look::from_settings_and_wallpaper(&custom, Some(0x3B4AA6)).accent,
            0x112233
        );
        assert_eq!(Look::from_settings(&wallpaper).accent, DEFAULT_ACCENT);
    }

    #[test]
    fn appearance_follows_the_color_scheme() {
        let look = |scheme: &str| {
            Look::from_settings(&serde_json::json!({
                "appearance": {
                    "colorSchemePreference": scheme,
                    "transparencyMode": "glass",
                    "glass": { "appPanelOpacity": 0.0, "windowOpacity": 0.4 },
                }
            }))
        };
        let (light, dark) = (look("preferLight"), look("noPreference"));
        assert_eq!(light.appearance, Appearance::Light);
        assert_eq!(dark.appearance, Appearance::Dark);
        assert_eq!(light.group_alpha(), 0.50);
        assert_eq!(dark.chip_alpha(), 0.50);
        assert_eq!(dark.backing(), (0x000000, palette::DARK.ground_floor));
        assert_eq!(light.backing(), (0xFFFFFF, 0.4));
        for look in [light, dark] {
            assert!(contrast(look.accent_text, look.palette.canvas) >= ACCENT_TEXT_CONTRAST);
        }
    }

    #[test]
    fn content_clears_what_is_at_the_bottom() {
        use mobile::{GESTURE_INSET, content_bottom};
        // Nothing at the bottom: a gutter over the gesture zone, or over the
        // keys while they are up.
        assert_eq!(content_bottom(0.0, 0.0, 0.0), GESTURE_INSET + INSET);
        assert_eq!(content_bottom(600.0, 0.0, 0.0), 600.0 + INSET);
        // A tab bar stays under the keyboard; a composer rides on it.
        assert_eq!(content_bottom(0.0, 80.0, 0.0), GESTURE_INSET + 80.0 + INSET);
        assert_eq!(content_bottom(600.0, 80.0, 0.0), 600.0 + INSET);
        assert_eq!(content_bottom(600.0, 0.0, 70.0), 600.0 + 2.0 * INSET + 70.0);
    }

    #[test]
    fn the_top_scrolls_away_and_back_from_anywhere() {
        let mut top = mobile::ScrollAway::shown(0.0);
        assert_eq!(top.follow(30.0, 100.0), 30.0);
        assert_eq!(top.follow(900.0, 100.0), 100.0);
        // Back a little, far from the start: it comes back as much.
        assert_eq!(top.follow(860.0, 100.0), 60.0);
        assert_eq!(top.follow(700.0, 100.0), 0.0);
        // Down again, then back to the start, where it is all there.
        assert_eq!(top.follow(780.0, 100.0), 80.0);
        assert_eq!(top.follow(20.0, 100.0), 0.0);
    }

    #[test]
    fn decelerate_leaves_fast_and_lands_exactly() {
        assert!(decelerate(0.0).abs() < 1e-4);
        assert!((decelerate(1.0) - 1.0).abs() < 1e-4);
        assert!(decelerate(0.25) > 0.6);
        assert!(decelerate(0.5) < decelerate(0.75));
    }

    #[test]
    fn reduced_motion_finishes_every_tween_at_once() {
        let look = Look::from_settings(&serde_json::json!({
            "animations": { "durationScale": 0.0 }
        }));
        let start = Instant::now();
        let tween = look.tween_at(start, stagger(120, 45, 9), 380);
        assert_eq!(tween.progress(start), 1.0);
        assert_eq!(tween.segment(160, 240).progress(start), 1.0);
        let moving = Look::from_settings(&Value::Null).tween_at(start, 100, 200);
        assert_eq!(moving.progress(start), 0.0);
        assert_eq!(moving.progress(start + Duration::from_millis(200)), 0.5);
    }

    #[test]
    fn low_roundness_still_reads_as_round() {
        let radii = |scale: f64| {
            let look = Look::from_settings(&serde_json::json!({
                "appearance": { "interfaceCornerRadiusScale": scale }
            }));
            let group = look.group_radius();
            (look.interface_radius, group, nested_radius(group, INSET))
        };
        let close = |(window, group, control): (f32, f32, f32), wanted: (f32, f32, f32)| {
            (window - wanted.0).abs() < 1e-3
                && (group - wanted.1).abs() < 1e-3
                && (control - wanted.2).abs() < 1e-3
        };
        // From 1.0 up the corners are concentric, as before.
        assert!(close(radii(1.0), (20.0, 14.0, 8.0)));
        assert!(close(radii(2.0), (40.0, 34.0, 28.0)));
        // Below, an island keeps 0.7 of the interface radius and a control
        // 0.55 of its island's.
        assert!(close(radii(0.5), (10.0, 7.0, 3.85)));
        assert!(close(radii(0.0), (0.0, MIN_RADIUS, MIN_RADIUS)));
    }

    #[test]
    fn windows_and_the_interface_have_roundness_of_their_own() {
        let radii = |settings: Value| {
            let look = Look::from_settings(&settings);
            (
                look.window_radius,
                look.interface_radius,
                look.group_radius(),
            )
        };
        let set = serde_json::json!({
            "appearance": { "windowCornerRadiusScale": 1.5, "interfaceCornerRadiusScale": 0.25 }
        });
        // Islands follow the interface, not the window.
        assert_eq!(radii(set), (30.0, 5.0, 3.5));
        // Unset, and the roundness kept before is not read: 25% and 60%.
        let old = serde_json::json!({ "appearance": {
            "cornerRadiusScale": 2.0,
            "desktopCornerRadiusScale": 2.0,
            "mobileCornerRadiusScale": 2.0,
        } });
        let (window, interface, _) = radii(old);
        assert_eq!((window, interface), (10.0, 24.0));
    }
}

#[cfg(test)]
mod curve_tests {
    use super::*;

    #[test]
    fn curves_start_and_end_in_place() {
        for curve in [decelerate, ease_in, ease_out_back, ease_out_cubic] {
            assert!(curve(0.0).abs() < 1e-3);
            assert!((curve(1.0) - 1.0).abs() < 1e-3);
        }
    }

    #[test]
    fn ease_out_back_overshoots_and_ease_in_lags() {
        assert!((0.5..1.0).any_above(ease_out_back, 1.05));
        assert!(ease_in(0.3) < 0.15);
    }

    #[test]
    fn a_shake_dies_away() {
        assert_eq!(motion::shake(0.0), 0.0);
        assert!(motion::shake(1.0).abs() < 1e-6);
        assert!(motion::shake(1.0 / 12.0) > 0.8);
    }

    #[test]
    fn a_pulse_stays_between_its_floor_and_full_size() {
        for step in 0..100 {
            let size = motion::pulse(step as f32 * 0.05, step % 7);
            assert!((motion::PULSE_FLOOR - 1e-6..=1.0 + 1e-6).contains(&size));
        }
    }

    trait AnyAbove {
        fn any_above(self, curve: fn(f32) -> f32, above: f32) -> bool;
    }

    impl AnyAbove for std::ops::Range<f32> {
        fn any_above(self, curve: fn(f32) -> f32, above: f32) -> bool {
            (0..=50).any(|step| {
                curve(self.start + (self.end - self.start) * step as f32 / 50.0) > above
            })
        }
    }
}
