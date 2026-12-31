//! Persistent user preferences for Denial Camera, stored as JSON at
//! `$XDG_CONFIG_HOME/denial-camera/settings.json` (falling back to
//! `$HOME/.config/denial-camera/settings.json`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const TIMERS: &[u32] = &[0, 2, 3, 5, 10];
pub const REPEAT_COUNTS: &[u32] = &[1, 2, 3, 5, 10];
pub const REPEAT_INTERVALS: &[u32] = &[0, 1, 2, 5, 10];
pub const BRACKET_STOPS: &[f32] = &[0.5, 1.0, 1.5, 2.0];
pub const JPEG_QUALITIES: &[u8] = &[75, 85, 92, 98];
pub const VIDEO_FPS_CHOICES: &[u32] = &[30, 60];

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GridStyle {
    #[default]
    Off,
    Thirds,
    FourByTwo,
    Golden,
    Crosshair,
}

impl GridStyle {
    pub fn all() -> &'static [Self] {
        &[
            Self::Off,
            Self::Thirds,
            Self::FourByTwo,
            Self::Golden,
            Self::Crosshair,
        ]
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AspectRatio {
    #[default]
    Sensor,
    SixteenNine,
    OneOne,
}

impl AspectRatio {
    pub fn all() -> &'static [Self] {
        &[Self::Sensor, Self::SixteenNine, Self::OneOne]
    }

    pub fn next(self) -> Self {
        let all = Self::all();
        let idx = all.iter().position(|&item| item == self).unwrap_or(0);
        all[(idx + 1) % all.len()]
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Sensor => "4:3",
            Self::SixteenNine => "16:9",
            Self::OneOne => "1:1",
        }
    }

    /// Preview aspect ratio (`height / width`) for this framing, given the
    /// open camera's native upright `sensor_aspect` (`height / width`).
    pub fn preview_aspect(self, sensor_aspect: f32) -> f32 {
        match self {
            Self::Sensor => sensor_aspect,
            Self::SixteenNine => {
                if sensor_aspect >= 1.0 {
                    16.0 / 9.0
                } else {
                    9.0 / 16.0
                }
            }
            Self::OneOne => 1.0,
        }
    }

    /// Computes cropped and scaled output dimensions `(width, height)` for a
    /// sensor frame of `sensor_w x sensor_h` under `scale`, preserving the
    /// sensor's orientation (portrait stays portrait, landscape stays
    /// landscape) and never upscaling.
    ///
    /// Returns `None` when the full native sensor dimensions should be used
    /// directly (always `None` for `AspectRatio::Sensor` + `ResolutionPreset::Full`).
    pub fn target_size(
        self,
        sensor_w: u32,
        sensor_h: u32,
        scale: ResolutionPreset,
    ) -> Option<(u32, u32)> {
        if sensor_w == 0 || sensor_h == 0 {
            return None;
        }
        if self == Self::Sensor && scale == ResolutionPreset::Full {
            return None;
        }

        let (crop_w, crop_h) = match self {
            Self::Sensor => (sensor_w, sensor_h),
            Self::OneOne => {
                let side = sensor_w.min(sensor_h);
                (side, side)
            }
            Self::SixteenNine => {
                let landscape = sensor_w >= sensor_h;
                let long = sensor_w.max(sensor_h) as f64;
                let short = sensor_w.min(sensor_h) as f64;
                let target_ratio = 16.0 / 9.0;
                let (new_long, new_short) = if long / short > target_ratio {
                    ((short * target_ratio).floor() as u32, short as u32)
                } else {
                    (long as u32, (long / target_ratio).floor() as u32)
                };
                if landscape {
                    (new_long, new_short)
                } else {
                    (new_short, new_long)
                }
            }
        };

        let (mut out_w, mut out_h) = (crop_w, crop_h);
        if let Some(max_long) = scale.max_long_side() {
            let cur_long = out_w.max(out_h);
            if cur_long > max_long {
                let factor = max_long as f64 / cur_long as f64;
                out_w = (out_w as f64 * factor).round() as u32;
                out_h = (out_h as f64 * factor).round() as u32;
            }
        }

        // Snap to even dimensions for clean 4:2:0 JPEG / video encoding without
        // ever exceeding the sensor bounds.
        out_w = (out_w & !1).max(2).min(sensor_w);
        out_h = (out_h & !1).max(2).min(sensor_h);

        if out_w == sensor_w && out_h == sensor_h {
            None
        } else {
            Some((out_w, out_h))
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResolutionPreset {
    #[default]
    Full,
    High,
    Medium,
}

impl ResolutionPreset {
    pub fn all() -> &'static [Self] {
        &[Self::Full, Self::High, Self::Medium]
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Full => "Full",
            Self::High => "High",
            Self::Medium => "Medium",
        }
    }

    pub fn max_long_side(self) -> Option<u32> {
        match self {
            Self::Full => None,
            Self::High => Some(3072),
            Self::Medium => Some(1920),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaptureModeChoice {
    #[default]
    AutoHdr,
    Fast,
    Night,
    Dro,
    ExpoBracket,
}

impl CaptureModeChoice {
    pub fn all() -> &'static [Self] {
        &[
            Self::AutoHdr,
            Self::Fast,
            Self::Night,
            Self::Dro,
            Self::ExpoBracket,
        ]
    }

    pub fn next(self) -> Self {
        let all = Self::all();
        let idx = all.iter().position(|&item| item == self).unwrap_or(0);
        all[(idx + 1) % all.len()]
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::AutoHdr => "Auto HDR",
            Self::Fast => "Fast",
            Self::Night => "Night",
            Self::Dro => "DRO",
            Self::ExpoBracket => "Expo bracket",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LowLightBrighten {
    Off,
    #[default]
    Night,
    Auto,
}

impl LowLightBrighten {
    pub fn all() -> &'static [Self] {
        &[Self::Off, Self::Night, Self::Auto]
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Night => "Night",
            Self::Auto => "Auto",
        }
    }

    /// Whether `braun` should enable active low-light brightening for `mode`.
    pub fn active_for(self, mode: CaptureModeChoice) -> bool {
        match self {
            Self::Off => false,
            Self::Night => mode == CaptureModeChoice::Night,
            Self::Auto => matches!(
                mode,
                CaptureModeChoice::AutoHdr | CaptureModeChoice::Night | CaptureModeChoice::Dro
            ),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NpuDenoiseChoice {
    #[default]
    Off,
    LowLight,
    On,
}

impl NpuDenoiseChoice {
    pub fn all() -> &'static [Self] {
        &[Self::Off, Self::LowLight, Self::On]
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::LowLight => "Low light",
            Self::On => "On",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FlashChoice {
    #[default]
    Off,
    Auto,
    On,
    Torch,
}

impl FlashChoice {
    pub fn all() -> &'static [Self] {
        &[Self::Off, Self::Auto, Self::On, Self::Torch]
    }

    pub fn next(self) -> Self {
        let all = Self::all();
        let idx = all.iter().position(|&item| item == self).unwrap_or(0);
        all[(idx + 1) % all.len()]
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Auto => "Auto",
            Self::On => "On",
            Self::Torch => "Torch",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VolumeAction {
    #[default]
    Shutter,
    Zoom,
    Focus,
    SystemVolume,
}

impl VolumeAction {
    pub fn all() -> &'static [Self] {
        &[Self::Shutter, Self::Zoom, Self::Focus, Self::SystemVolume]
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VideoQuality {
    #[default]
    High,
    Medium,
}

impl VideoQuality {
    pub fn all() -> &'static [Self] {
        &[Self::High, Self::Medium]
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::High => "High",
            Self::Medium => "Medium",
        }
    }
}

fn default_repeat_count() -> u32 {
    1
}
fn default_bracket_stops() -> f32 {
    1.0
}
fn default_jpeg_quality() -> u8 {
    92
}
fn default_true() -> bool {
    true
}
fn default_video_fps() -> u32 {
    30
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Prefs {
    #[serde(default)]
    pub grid: GridStyle,
    #[serde(default)]
    pub timer: u32,
    #[serde(default = "default_repeat_count")]
    pub repeat_count: u32,
    #[serde(default)]
    pub repeat_interval_secs: u32,
    #[serde(default)]
    pub aspect: AspectRatio,
    #[serde(default)]
    pub resolution: ResolutionPreset,
    #[serde(default)]
    pub capture_mode: CaptureModeChoice,
    #[serde(default)]
    pub low_light_brighten: LowLightBrighten,
    #[serde(default)]
    pub npu_denoise: NpuDenoiseChoice,
    #[serde(default = "default_bracket_stops")]
    pub bracket_stops: f32,
    #[serde(default = "default_jpeg_quality")]
    pub jpeg_quality: u8,
    #[serde(default)]
    pub save_raw_dng: bool,
    #[serde(default)]
    pub save_raw_burst: bool,
    #[serde(default)]
    pub mirror_selfie: bool,
    #[serde(default)]
    pub flash: FlashChoice,
    #[serde(default)]
    pub show_level: bool,
    #[serde(default)]
    pub show_histogram: bool,
    #[serde(default)]
    pub show_zebra: bool,
    #[serde(default)]
    pub show_focus_peaking: bool,
    #[serde(default)]
    pub show_hud: bool,
    #[serde(default)]
    pub volume_action: VolumeAction,
    #[serde(default = "default_true")]
    pub shutter_haptics: bool,
    #[serde(default)]
    pub geotag: bool,
    #[serde(default = "default_true")]
    pub keep_screen_on: bool,
    #[serde(default = "default_true")]
    pub video_audio: bool,
    #[serde(default = "default_video_fps")]
    pub video_fps: u32,
    #[serde(default)]
    pub video_quality: VideoQuality,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            grid: GridStyle::Off,
            timer: 0,
            repeat_count: default_repeat_count(),
            repeat_interval_secs: 0,
            aspect: AspectRatio::Sensor,
            resolution: ResolutionPreset::Full,
            capture_mode: CaptureModeChoice::AutoHdr,
            low_light_brighten: LowLightBrighten::Night,
            npu_denoise: NpuDenoiseChoice::Off,
            bracket_stops: default_bracket_stops(),
            jpeg_quality: default_jpeg_quality(),
            save_raw_dng: false,
            save_raw_burst: false,
            mirror_selfie: false,
            flash: FlashChoice::Off,
            show_level: false,
            show_histogram: false,
            show_zebra: false,
            show_focus_peaking: false,
            show_hud: false,
            volume_action: VolumeAction::Shutter,
            shutter_haptics: true,
            geotag: false,
            keep_screen_on: true,
            video_audio: true,
            video_fps: default_video_fps(),
            video_quality: VideoQuality::High,
        }
    }
}

impl Prefs {
    /// `$XDG_CONFIG_HOME/denial-camera/settings.json`, falling back to
    /// `$HOME/.config/denial-camera/settings.json`.
    pub fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
        Some(base.join("denial-camera").join("settings.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        let mut prefs: Self = serde_json::from_slice(&bytes).unwrap_or_default();
        prefs.sanitize();
        prefs
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::path() else {
            return Ok(());
        };
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = tmp_path(path);
        std::fs::write(&tmp, &json)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    fn sanitize(&mut self) {
        if self.repeat_count == 0 {
            self.repeat_count = 1;
        }
        if !self.bracket_stops.is_finite() || self.bracket_stops <= 0.0 {
            self.bracket_stops = default_bracket_stops();
        } else {
            self.bracket_stops = self.bracket_stops.clamp(0.25, 3.0);
        }
        if self.jpeg_quality == 0 {
            self.jpeg_quality = default_jpeg_quality();
        } else {
            self.jpeg_quality = self.jpeg_quality.clamp(50, 100);
        }
        if self.video_fps != 30 && self.video_fps != 60 {
            self.video_fps = default_video_fps();
        }
    }
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".tmp");
    PathBuf::from(os)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_file(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir()
            .join(format!(
                "denial-camera-prefs-{tag}-{}-{nanos}",
                std::process::id()
            ))
            .join("settings.json")
    }

    #[test]
    fn round_trip_save_and_load() {
        let path = unique_temp_file("roundtrip");
        let original = Prefs {
            grid: GridStyle::Golden,
            timer: 5,
            repeat_count: 3,
            repeat_interval_secs: 2,
            aspect: AspectRatio::SixteenNine,
            resolution: ResolutionPreset::High,
            capture_mode: CaptureModeChoice::Night,
            low_light_brighten: LowLightBrighten::Auto,
            npu_denoise: NpuDenoiseChoice::LowLight,
            bracket_stops: 1.5,
            jpeg_quality: 98,
            save_raw_dng: true,
            save_raw_burst: true,
            mirror_selfie: true,
            flash: FlashChoice::Auto,
            show_level: true,
            show_histogram: true,
            show_zebra: true,
            show_focus_peaking: true,
            show_hud: true,
            volume_action: VolumeAction::Zoom,
            shutter_haptics: false,
            geotag: true,
            keep_screen_on: false,
            video_audio: false,
            video_fps: 60,
            video_quality: VideoQuality::Medium,
        };

        original.save_to(&path).expect("save prefs");
        assert!(path.exists());
        assert!(!tmp_path(&path).exists());

        let loaded = Prefs::load_from(&path);
        assert_eq!(loaded, original);

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn defaults_on_missing_partial_and_corrupt_files() {
        let missing = unique_temp_file("missing");
        assert_eq!(Prefs::load_from(&missing), Prefs::default());

        let partial = unique_temp_file("partial");
        std::fs::create_dir_all(partial.parent().unwrap()).unwrap();
        std::fs::write(
            &partial,
            r#"{"timer": 10, "grid": "Thirds", "unknown_future_field": 42}"#,
        )
        .unwrap();
        let loaded = Prefs::load_from(&partial);
        assert_eq!(loaded.timer, 10);
        assert_eq!(loaded.grid, GridStyle::Thirds);
        // Non-zero defaults must survive partial JSON.
        assert_eq!(loaded.repeat_count, 1);
        assert_eq!(loaded.bracket_stops, 1.0);
        assert_eq!(loaded.jpeg_quality, 92);
        assert!(loaded.shutter_haptics);
        assert!(loaded.keep_screen_on);
        assert!(loaded.video_audio);
        assert_eq!(loaded.video_fps, 30);
        assert_eq!(loaded.low_light_brighten, LowLightBrighten::Night);
        assert_eq!(loaded.npu_denoise, NpuDenoiseChoice::Off);
        let _ = std::fs::remove_dir_all(partial.parent().unwrap());

        let corrupt = unique_temp_file("corrupt");
        std::fs::create_dir_all(corrupt.parent().unwrap()).unwrap();
        std::fs::write(&corrupt, b"{ not valid json !!!").unwrap();
        assert_eq!(Prefs::load_from(&corrupt), Prefs::default());
        let _ = std::fs::remove_dir_all(corrupt.parent().unwrap());
    }

    #[test]
    fn target_size_math_portrait_and_landscape() {
        // Native Sensor + Full always returns None.
        assert_eq!(
            AspectRatio::Sensor.target_size(3000, 4000, ResolutionPreset::Full),
            None
        );
        assert_eq!(
            AspectRatio::Sensor.target_size(4000, 3000, ResolutionPreset::Full),
            None
        );

        // Sensor scaled down preserves 3:4 or 4:3 aspect.
        assert_eq!(
            AspectRatio::Sensor.target_size(3000, 4000, ResolutionPreset::High),
            Some((2304, 3072))
        );
        assert_eq!(
            AspectRatio::Sensor.target_size(3000, 4000, ResolutionPreset::Medium),
            Some((1440, 1920))
        );

        // Portrait 16:9 crops width from 3000x4000 to 2250x4000, then scales.
        assert_eq!(
            AspectRatio::SixteenNine.target_size(3000, 4000, ResolutionPreset::Full),
            Some((2250, 4000))
        );
        assert_eq!(
            AspectRatio::SixteenNine.target_size(3000, 4000, ResolutionPreset::Medium),
            Some((1080, 1920))
        );

        // Landscape 16:9 crops height from 4000x3000 to 4000x2250, then scales.
        assert_eq!(
            AspectRatio::SixteenNine.target_size(4000, 3000, ResolutionPreset::Full),
            Some((4000, 2250))
        );
        assert_eq!(
            AspectRatio::SixteenNine.target_size(4000, 3000, ResolutionPreset::Medium),
            Some((1920, 1080))
        );

        // 1:1 square crop.
        assert_eq!(
            AspectRatio::OneOne.target_size(3000, 4000, ResolutionPreset::Full),
            Some((3000, 3000))
        );
        assert_eq!(
            AspectRatio::OneOne.target_size(3000, 4000, ResolutionPreset::Medium),
            Some((1920, 1920))
        );

        // Never upscales a small sensor.
        assert_eq!(
            AspectRatio::Sensor.target_size(1200, 1600, ResolutionPreset::Medium),
            None
        );
        assert_eq!(
            AspectRatio::Sensor.target_size(0, 4000, ResolutionPreset::High),
            None
        );
    }

    #[test]
    fn enum_cycles_cover_all_variants() {
        assert_eq!(GridStyle::all().len(), 5);
        assert_eq!(VolumeAction::all().len(), 4);
        for &res in ResolutionPreset::all() {
            assert!(!res.label_key().is_empty());
        }
        for &q in VideoQuality::all() {
            assert!(!q.label_key().is_empty());
        }

        let mut aspect = AspectRatio::Sensor;
        for _ in 0..AspectRatio::all().len() {
            assert!(!aspect.label_key().is_empty());
            aspect = aspect.next();
        }
        assert_eq!(aspect, AspectRatio::Sensor);

        let mut mode = CaptureModeChoice::AutoHdr;
        for _ in 0..CaptureModeChoice::all().len() {
            assert!(!mode.label_key().is_empty());
            mode = mode.next();
        }
        assert_eq!(mode, CaptureModeChoice::AutoHdr);

        let mut flash = FlashChoice::Off;
        for _ in 0..FlashChoice::all().len() {
            assert!(!flash.label_key().is_empty());
            flash = flash.next();
        }
        assert_eq!(flash, FlashChoice::Off);

        for &choice in LowLightBrighten::all() {
            assert!(!choice.label_key().is_empty());
        }
        assert!(!LowLightBrighten::Off.active_for(CaptureModeChoice::Night));
        assert!(!LowLightBrighten::Night.active_for(CaptureModeChoice::AutoHdr));
        assert!(LowLightBrighten::Night.active_for(CaptureModeChoice::Night));
        assert!(LowLightBrighten::Auto.active_for(CaptureModeChoice::AutoHdr));
        assert!(LowLightBrighten::Auto.active_for(CaptureModeChoice::Night));
        assert!(!LowLightBrighten::Auto.active_for(CaptureModeChoice::Fast));

        for &choice in NpuDenoiseChoice::all() {
            assert!(!choice.label_key().is_empty());
        }
    }
}
