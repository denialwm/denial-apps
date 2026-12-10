//! The desktop's color grade, as Denial's `color.grade.*` methods carry it,
//! and where each output does it (`color.outputs.get`). Denial runs a grade
//! in one order: vibrance, then one 3×3 matrix (white balance, exposure,
//! saturation), then one curve per channel (contrast, lift, gamma, gain). A
//! display engine with those stages runs them for free; otherwise the GPU
//! copies the whole screen through the grade on every frame.

use std::f32::consts::PI;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// A grade: all zero is none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Grade {
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub vibrance: f32,
    pub temperature: f32,
    pub tint: f32,
    pub lift: [f32; 3],
    pub gamma: [f32; 3],
    pub gain: [f32; 3],
}

/// One of the grade's scalar controls, with the range Denial takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Exposure,
    Temperature,
    Tint,
    Saturation,
    Contrast,
    Vibrance,
    /// The level of a tone wheel: all three channels together.
    Tone(Tone),
}

/// The three color wheels: shadows, midtones, highlights.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Lift,
    Gamma,
    Gain,
}

impl Tone {
    /// The channel push at a wheel's rim, as the shell's wheels have it.
    fn chroma(self) -> f32 {
        match self {
            Tone::Lift => 0.12,
            Tone::Gamma | Tone::Gain => 0.5,
        }
    }

    /// The level at either end of a wheel's ring.
    fn level(self) -> f32 {
        match self {
            Tone::Lift => 0.12,
            Tone::Gamma | Tone::Gain => 0.75,
        }
    }

    /// The wheel's channels for a puck at `(x, y)` in the unit disc (red
    /// at the top, clockwise) and a ring `level` in -1..1.
    fn channels(self, (x, y): (f32, f32), level: f32) -> [f32; 3] {
        let amount = x.hypot(y);
        let hue = x.atan2(-y);
        std::array::from_fn(|channel| {
            let at = channel as f32 * 2. * PI / 3.;
            self.chroma() * amount * (hue - at).cos() + self.level() * level
        })
    }
}

impl Control {
    /// The control spans -range..range; zero is none.
    pub fn range(self) -> f32 {
        match self {
            Control::Exposure => 3.,
            Control::Contrast => 1.5,
            _ => 1.,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Control::Exposure => "Exposure",
            Control::Temperature => "Temperature",
            Control::Tint => "Tint",
            Control::Saturation => "Saturation",
            Control::Contrast => "Contrast",
            Control::Vibrance => "Vibrance",
            Control::Tone(Tone::Lift) => "Shadows",
            Control::Tone(Tone::Gamma) => "Midtones",
            Control::Tone(Tone::Gain) => "Highlights",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Control::Exposure => "color-exposure",
            Control::Temperature => "color-temperature",
            Control::Tint => "color-tint",
            Control::Saturation => "color-saturation",
            Control::Contrast => "color-contrast",
            Control::Vibrance => "color-vibrance",
            Control::Tone(Tone::Lift) => "color-shadows",
            Control::Tone(Tone::Gamma) => "color-midtones",
            Control::Tone(Tone::Gain) => "color-highlights",
        }
    }

    /// What the value means, beside the control's name.
    pub fn shown(self, value: f32) -> String {
        let value = if value.abs() < 0.005 { 0. } else { value };
        match self {
            Control::Exposure => format!("{value:+.2} EV"),
            Control::Temperature if value > 0. => format!("Warmer {:.0}%", value * 100.),
            Control::Temperature if value < 0. => format!("Cooler {:.0}%", -value * 100.),
            Control::Tint if value > 0. => format!("Magenta {:.0}%", value * 100.),
            Control::Tint if value < 0. => format!("Green {:.0}%", -value * 100.),
            _ => format!("{:+.0}%", value / self.range() * 100.),
        }
    }
}

impl Grade {
    pub fn is_neutral(&self) -> bool {
        *self == Grade::default()
    }

    fn tone(&self, tone: Tone) -> &[f32; 3] {
        match tone {
            Tone::Lift => &self.lift,
            Tone::Gamma => &self.gamma,
            Tone::Gain => &self.gain,
        }
    }

    fn tone_mut(&mut self, tone: Tone) -> &mut [f32; 3] {
        match tone {
            Tone::Lift => &mut self.lift,
            Tone::Gamma => &mut self.gamma,
            Tone::Gain => &mut self.gain,
        }
    }

    /// The control's value, in -range..range.
    pub fn get(&self, control: Control) -> f32 {
        match control {
            Control::Exposure => self.exposure,
            Control::Temperature => self.temperature,
            Control::Tint => self.tint,
            Control::Saturation => self.saturation,
            Control::Contrast => self.contrast,
            Control::Vibrance => self.vibrance,
            // A wheel's level is its channels' mean, over the ring's end.
            Control::Tone(tone) => self.tone(tone).iter().sum::<f32>() / 3. / tone.level(),
        }
    }

    /// Sets the control, clamped to its range. A wheel's level moves its
    /// three channels together and keeps its hue.
    pub fn set(&mut self, control: Control, value: f32) {
        let value = value.clamp(-control.range(), control.range());
        match control {
            Control::Exposure => self.exposure = value,
            Control::Temperature => self.temperature = value,
            Control::Tint => self.tint = value,
            Control::Saturation => self.saturation = value,
            Control::Contrast => self.contrast = value,
            Control::Vibrance => self.vibrance = value,
            Control::Tone(tone) => {
                let shift = (value - self.get(control)) * tone.level();
                for channel in self.tone_mut(tone) {
                    *channel += shift;
                }
            }
        }
    }

    /// A wheel's puck in the unit disc (red at the top, clockwise) and its
    /// ring level in -1..1, from its channels.
    pub fn wheel(&self, tone: Tone) -> ((f32, f32), f32) {
        let channels = self.tone(tone);
        let mean = channels.iter().sum::<f32>() / 3.;
        let (mut x, mut y) = (0., 0.);
        for (channel, value) in channels.iter().enumerate() {
            let at = channel as f32 * 2. * PI / 3.;
            x += (value - mean) * at.sin();
            y -= (value - mean) * at.cos();
        }
        let scale = 2. / 3. / tone.chroma();
        (
            clamp_disc((x * scale, y * scale)),
            (mean / tone.level()).clamp(-1., 1.),
        )
    }

    /// Moves a wheel's puck to `puck`, kept in the unit disc; its level
    /// stays.
    pub fn set_wheel(&mut self, tone: Tone, puck: (f32, f32)) {
        let (_, level) = self.wheel(tone);
        *self.tone_mut(tone) = tone.channels(clamp_disc(puck), level);
    }

    /// The control as a slider's level, 0..1 with none in the middle.
    pub fn level(&self, control: Control) -> f32 {
        (self.get(control) / control.range() * 0.5 + 0.5).clamp(0., 1.)
    }

    /// Sets the control from a slider's level. Near the middle it snaps to
    /// none, so a finger can find it.
    pub fn slide(&mut self, control: Control, level: f32) {
        let value = (level * 2. - 1.) * control.range();
        let value = if (level - 0.5).abs() < 0.015 {
            0.
        } else {
            value
        };
        self.set(control, value);
    }
}

fn clamp_disc((x, y): (f32, f32)) -> (f32, f32) {
    let distance = x.hypot(y);
    if distance > 1. {
        (x / distance, y / distance)
    } else {
        (x, y)
    }
}

/// The hue a wheel shows at `puck`, 0..1 from red, and how strongly.
pub fn wheel_hue((x, y): (f32, f32)) -> (f32, f32) {
    let hue = x.atan2(-y) / (2. * PI);
    (hue.rem_euclid(1.), x.hypot(y).min(1.))
}

/// The looks that ship with Denial, as the shell's color panel has them.
pub const PRESETS: &[&str] = &["Warm", "Cool", "Logix", "Matte", "Film", "Night", "Mono"];

/// The grade of preset `index` in `PRESETS`.
pub fn preset(index: usize) -> Grade {
    let mut grade = Grade::default();
    let mut wheel = |tone: Tone, puck: (f32, f32), level: f32| {
        *grade.tone_mut(tone) = tone.channels(puck, level);
    };
    match PRESETS.get(index).copied() {
        Some("Warm") => wheel(Tone::Gain, (0.07, -0.12), 0.04),
        Some("Cool") => wheel(Tone::Gamma, (-0.03, 0.12), 0.),
        Some("Logix") => {
            wheel(Tone::Lift, (-0.102, -0.085), -0.24);
            wheel(Tone::Gamma, (0.103, 0.09), -0.02);
            wheel(Tone::Gain, (0.096, -0.111), 0.03);
        }
        Some("Matte") => {
            wheel(Tone::Lift, (0., 0.), 0.5);
            wheel(Tone::Gain, (0., 0.), -0.08);
        }
        Some("Film") => {
            wheel(Tone::Lift, (-0.1, 0.4), 0.05);
            wheel(Tone::Gain, (0.12, -0.2), 0.);
        }
        Some("Night") => wheel(Tone::Lift, (-0.26, 0.15), 0.),
        _ => {}
    }
    let sliders: &[(Control, f32)] = match PRESETS.get(index).copied() {
        Some("Warm") => &[
            (Control::Temperature, 0.35),
            (Control::Tint, 0.04),
            (Control::Vibrance, 0.1),
        ],
        Some("Cool") => &[
            (Control::Temperature, -0.35),
            (Control::Tint, -0.03),
            (Control::Contrast, 0.1),
        ],
        Some("Logix") => &[
            (Control::Exposure, -0.22),
            (Control::Contrast, 0.21),
            (Control::Saturation, 0.19),
            (Control::Vibrance, 0.16),
            (Control::Temperature, -0.34),
        ],
        Some("Matte") => &[(Control::Contrast, -0.3), (Control::Saturation, -0.15)],
        Some("Film") => &[
            (Control::Contrast, 0.2),
            (Control::Saturation, -0.1),
            (Control::Vibrance, 0.15),
        ],
        Some("Night") => &[
            (Control::Exposure, -0.6),
            (Control::Contrast, 0.15),
            (Control::Saturation, -0.35),
            (Control::Temperature, -0.4),
        ],
        Some("Mono") => &[(Control::Contrast, 0.25), (Control::Saturation, -1.)],
        _ => &[],
    };
    for &(control, value) in sliders {
        grade.set(control, value);
    }
    grade
}

/// Where an output does one part of the grade.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// The display engine, at no rendering cost.
    Display,
    /// The GPU, copying the whole screen on every frame.
    Gpu,
    /// The output cannot show it.
    Unavailable,
    /// There is no grade to do.
    #[default]
    #[serde(other)]
    None,
}

/// One output, as `color.outputs.get` says.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Output {
    pub output: String,
    /// White balance, exposure, saturation.
    pub matrix: Place,
    /// Contrast and the tone wheels.
    pub curves: Place,
    /// A base look and vibrance.
    pub table: Place,
    /// Where the grade shown now is done.
    pub now: Place,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Deserialize)]
pub struct Outputs {
    pub outputs: Vec<Output>,
}

/// The grade and the base look under it, as `color.grade.get` says.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Target {
    #[serde(default)]
    pub grade: Grade,
    #[serde(default)]
    pub base: Option<String>,
}

/// The `.cube` files offered as a base look, by their names.
pub fn bases() -> Vec<(String, PathBuf)> {
    let directory = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .map(|data| data.join("denial/luts"));
    let Some(Ok(entries)) = directory.map(std::fs::read_dir) else {
        return Vec::new();
    };
    let mut bases: Vec<(String, PathBuf)> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("cube"))
        })
        .filter_map(|path| Some((path.file_stem()?.to_string_lossy().into_owned(), path)))
        .collect();
    bases.sort_by_key(|(name, _)| name.to_lowercase());
    bases
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wheel_level_keeps_its_hue() {
        let mut grade = preset(PRESETS.iter().position(|name| *name == "Film").unwrap());
        let before = grade.lift;
        grade.set(Control::Tone(Tone::Lift), 0.5);
        let shift = grade.lift[0] - before[0];
        assert!(
            grade
                .lift
                .iter()
                .zip(before)
                .all(|(after, before)| (after - before - shift).abs() < 1e-6)
        );
        assert!((grade.get(Control::Tone(Tone::Lift)) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn a_wheel_reads_back_where_it_was_put() {
        let mut grade = Grade::default();
        grade.set(Control::Tone(Tone::Gain), 0.3);
        grade.set_wheel(Tone::Gain, (0.2, -0.5));
        let ((x, y), level) = grade.wheel(Tone::Gain);
        assert!((x - 0.2).abs() < 1e-4 && (y + 0.5).abs() < 1e-4, "{x} {y}");
        assert!((level - 0.3).abs() < 1e-4);
        // Red sits at the top: a puck pushed up warms the red channel most.
        grade.set_wheel(Tone::Gain, (0., -1.));
        assert!(grade.gain[0] > grade.gain[1] && grade.gain[0] > grade.gain[2]);
    }

    #[test]
    fn a_slider_middle_is_none() {
        let mut grade = Grade::default();
        grade.slide(Control::Exposure, 0.505);
        assert!(grade.is_neutral());
        grade.slide(Control::Exposure, 1.);
        assert_eq!(grade.exposure, 3.);
        assert_eq!(grade.level(Control::Exposure), 1.);
    }

    #[test]
    fn mono_needs_no_table() {
        let mono = preset(PRESETS.iter().position(|name| *name == "Mono").unwrap());
        assert_eq!(
            (mono.saturation, mono.contrast, mono.vibrance),
            (-1., 0.25, 0.)
        );
    }

    #[test]
    fn places_read_as_denial_writes_them() {
        let outputs: Outputs = serde_json::from_str(
            r#"{"outputs":[{"output":"DSI-1","display":null,"matrix":"display","curves":"gpu","table":"gpu","reason":"no_color_pipeline","now":"none"}]}"#,
        )
        .unwrap();
        let output = &outputs.outputs[0];
        assert_eq!(
            (output.matrix, output.curves, output.now),
            (Place::Display, Place::Gpu, Place::None)
        );
    }
}
