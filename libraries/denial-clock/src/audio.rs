//! What an alarm sounds like: the tones built in, synthesized here, and the
//! files of a person's choice, each an endless loop of 16 bit stereo.
//!
//! The denial-sounds package (Phonewave, `services/audio/sounds`) has the
//! built-in tones as files, note for note: change them there and here
//! together.

use std::f32::consts::TAU;
use std::path::Path;
use std::time::{Duration, Instant};

use tone_decoder::Tone;

use crate::model::{AlarmTone, BuiltInTone};

const SAMPLE_RATE: u32 = 48_000;

/// How long a preview plays.
pub const PREVIEW: Duration = Duration::from_secs(6);

/// An alarm whose file cannot start this long after it is opened rings with
/// the default tone.
const FILE_WAIT: Duration = Duration::from_secs(1);

/// A tone going around.
pub struct Loop {
    source: Source,
    /// The sample that comes next.
    at: usize,
}

enum Source {
    BuiltIn(Vec<i16>),
    File(Tone, u32),
}

impl Loop {
    /// The sound of `tone`, none for silence. A file that cannot play becomes
    /// the default tone: an alarm always rings. Waits up to a second for a
    /// slow one.
    pub fn open(tone: &AlarmTone) -> Option<Self> {
        let source = match tone {
            AlarmTone::Silent => return None,
            AlarmTone::BuiltIn(tone) => Source::BuiltIn(synthesize(*tone)),
            AlarmTone::File(path) => {
                let file = Tone::open(Path::new(path));
                match file.ready(Instant::now() + FILE_WAIT) {
                    Ok(rate) => Source::File(file, rate),
                    Err(error) => {
                        eprintln!("clock: tone {path}: {error}");
                        Source::BuiltIn(synthesize(BuiltInTone::default()))
                    }
                }
            }
        };
        Some(Self { source, at: 0 })
    }

    pub fn sample_rate(&self) -> u32 {
        match self.source {
            Source::BuiltIn(_) => SAMPLE_RATE,
            Source::File(_, rate) => rate,
        }
    }

    /// How many seconds a gradual alarm takes to be at full volume.
    pub fn ramp_secs(&self) -> f32 {
        match &self.source {
            // Five phrases, about.
            Source::BuiltIn(pcm) => {
                (pcm.len() as f32 / 2.0 / SAMPLE_RATE as f32 * 5.0).clamp(16.0, 22.0)
            }
            Source::File(..) => 20.0,
        }
    }

    /// Fills `out` with the next interleaved stereo samples.
    pub fn read(&mut self, out: &mut [i16]) {
        match &self.source {
            Source::BuiltIn(pcm) => {
                for sample in out {
                    *sample = pcm[self.at];
                    self.at = (self.at + 1) % pcm.len();
                }
            }
            Source::File(tone, _) => tone.read(&mut self.at, out),
        }
    }
}

/// How loud a ringing alarm is `seconds` after it began, 0 to 1. A gradual
/// one eases in from 15% over its first `ramp` seconds.
pub fn ringing_gain(seconds: f32, ramp: Option<f32>) -> f32 {
    let Some(ramp) = ramp else {
        return 1.0;
    };
    let progress = (seconds / ramp).clamp(0.0, 1.0);
    0.15 + 0.85 * progress * progress
}

/// How loud a preview is `seconds` after it began: it fades out at the end of
/// [`PREVIEW`].
pub fn preview_gain(seconds: f32) -> f32 {
    0.85 * ((PREVIEW.as_secs_f32() - seconds) / 0.4).clamp(0.0, 1.0)
}

/// Whether `path` is a sound an alarm can ring with, or why not. Takes a
/// while: it reads the file.
pub fn check(path: &Path) -> Result<(), String> {
    Tone::open(path)
        .ready(Instant::now() + Duration::from_secs(10))
        .map(|_| ())
}

/// One phrase of a built-in tone, whose end leads into its start.
fn synthesize(tone: BuiltInTone) -> Vec<i16> {
    let phrase_secs: f32 = match tone {
        BuiltInTone::Dawn => 4.0,
        BuiltInTone::Chime => 3.6,
        BuiltInTone::Bells => 4.0,
        BuiltInTone::Pulse => 2.4,
        BuiltInTone::Classic => 2.0,
    };
    let frames = (phrase_secs * SAMPLE_RATE as f32) as usize;
    let mut left = vec![0.0f32; frames];
    let mut right = vec![0.0f32; frames];
    let render = match tone {
        BuiltInTone::Dawn => render_dawn,
        BuiltInTone::Chime => render_chime,
        BuiltInTone::Bells => render_bells,
        BuiltInTone::Pulse => render_pulse,
        BuiltInTone::Classic => render_classic,
    };
    render(&mut left, &mut right, 0.0);
    left.iter()
        .zip(&right)
        .flat_map(|(&l, &r)| [l, r])
        .map(|x| (x.clamp(-0.95, 0.95) * 32767.0).round() as i16)
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn add_note(
    left: &mut [f32],
    right: &mut [f32],
    start_sec: f32,
    duration_sec: f32,
    freq: f32,
    amp: f32,
    pan: f32,
    harmonics: &[(f32, f32)],
    attack_sec: f32,
    decay_rate: f32,
) {
    let start_frame = (start_sec * SAMPLE_RATE as f32) as usize;
    let len_frames = (duration_sec * SAMPLE_RATE as f32) as usize;
    if start_frame >= left.len() {
        return;
    }
    let end_frame = (start_frame + len_frames).min(left.len());
    let pan_l = (0.5 * (1.0 - pan)).clamp(0.0, 1.0).sqrt();
    let pan_r = (0.5 * (1.0 + pan)).clamp(0.0, 1.0).sqrt();

    for (offset, frame) in (start_frame..end_frame).enumerate() {
        let t = offset as f32 / SAMPLE_RATE as f32;
        let attack = if attack_sec > 0.0 {
            (t / attack_sec).min(1.0)
        } else {
            1.0
        };
        let tail = ((duration_sec - t) / 0.03).clamp(0.0, 1.0);
        let env = attack * (-decay_rate * t).exp() * tail;
        let mut sample = 0.0f32;
        for &(mult, weight) in harmonics {
            sample += (TAU * freq * mult * t).sin() * weight;
        }
        let val = sample * amp * env;
        left[frame] += val * pan_l;
        right[frame] += val * pan_r;
    }
}

/// Warm ascending Fmaj9 marimba/electric-bell arpeggio.
fn render_dawn(left: &mut [f32], right: &mut [f32], base: f32) {
    let harmonics = [(1.0, 0.65), (2.0, 0.22), (3.0, 0.09), (4.0, 0.04)];
    // F4, A4, C5, E5, G5, C5
    let notes = [
        (0.00, 1.4, 349.23, 0.42, -0.25),
        (0.28, 1.4, 440.00, 0.40, -0.10),
        (0.56, 1.5, 523.25, 0.44, 0.10),
        (0.84, 1.6, 659.25, 0.42, 0.25),
        (1.16, 2.0, 783.99, 0.38, 0.05),
        (2.10, 1.5, 523.25, 0.36, -0.15),
        (2.38, 1.5, 659.25, 0.38, 0.15),
    ];
    for (start, dur, freq, amp, pan) in notes {
        add_note(
            left,
            right,
            base + start,
            dur,
            freq,
            amp,
            pan,
            &harmonics,
            0.015,
            2.1,
        );
    }
}

/// Crystalline pentatonic glass chimes.
fn render_chime(left: &mut [f32], right: &mut [f32], base: f32) {
    let harmonics = [(1.0, 0.60), (2.76, 0.22), (5.40, 0.10)];
    // C5, D5, G5, A5, C6
    let notes = [
        (0.00, 1.8, 523.25, 0.42, -0.3),
        (0.32, 1.8, 587.33, 0.38, 0.3),
        (0.64, 2.0, 783.99, 0.42, -0.2),
        (1.00, 2.1, 880.00, 0.38, 0.2),
        (1.42, 2.0, 1046.50, 0.34, 0.0),
    ];
    for (start, dur, freq, amp, pan) in notes {
        add_note(
            left,
            right,
            base + start,
            dur,
            freq,
            amp,
            pan,
            &harmonics,
            0.008,
            1.7,
        );
    }
}

/// Rich resonant bell chords.
fn render_bells(left: &mut [f32], right: &mut [f32], base: f32) {
    let harmonics = [(1.0, 0.55), (2.0, 0.25), (3.0, 0.12), (4.2, 0.08)];
    let strikes = [
        (0.00, 1.8, 440.00, 0.36, -0.2),
        (0.02, 1.8, 554.37, 0.32, 0.2),
        (0.04, 1.8, 659.25, 0.30, 0.0),
        (1.30, 1.8, 493.88, 0.36, -0.2),
        (1.32, 1.8, 659.25, 0.32, 0.2),
        (1.34, 1.8, 739.99, 0.28, 0.0),
    ];
    for (start, dur, freq, amp, pan) in strikes {
        add_note(
            left,
            right,
            base + start,
            dur,
            freq,
            amp,
            pan,
            &harmonics,
            0.006,
            1.6,
        );
    }
}

/// Crisp rhythmic modern synth pulse for heavy sleepers.
fn render_pulse(left: &mut [f32], right: &mut [f32], base: f32) {
    let harmonics = [(1.0, 0.65), (2.0, 0.25), (3.0, 0.10)];
    let steps = [
        (0.00, 0.18, 659.25),
        (0.22, 0.18, 659.25),
        (0.44, 0.28, 880.00),
        (0.95, 0.18, 659.25),
        (1.17, 0.18, 659.25),
        (1.39, 0.36, 987.77),
    ];
    for (start, dur, freq) in steps {
        add_note(
            left,
            right,
            base + start,
            dur,
            freq,
            0.58,
            0.0,
            &harmonics,
            0.005,
            3.5,
        );
    }
}

/// Classic four-beep digital alarm clock cadence.
fn render_classic(left: &mut [f32], right: &mut [f32], base: f32) {
    let harmonics = [(1.0, 0.72), (3.0, 0.20), (5.0, 0.08)];
    for i in 0..4 {
        add_note(
            left,
            right,
            base + i as f32 * 0.16,
            0.10,
            1760.0,
            0.52,
            0.0,
            &harmonics,
            0.004,
            1.2,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(tone: &AlarmTone, samples: usize) -> (u32, Vec<i16>) {
        let mut sound = Loop::open(tone).unwrap();
        let mut out = vec![0; samples];
        sound.read(&mut out);
        (sound.sample_rate(), out)
    }

    #[test]
    fn built_in_tones_loop_without_a_seam() {
        for tone in BuiltInTone::ALL {
            let pcm = synthesize(tone);
            let peak = pcm.iter().map(|x| x.unsigned_abs()).max().unwrap();
            assert!((5_000..32_000).contains(&peak), "{tone:?}: {peak}");
            // Silence at both ends, so the start may follow the end.
            let ends = pcm[..4].iter().chain(&pcm[pcm.len() - 4..]);
            assert!(ends.clone().all(|x| x.unsigned_abs() < 200), "{tone:?}");
            let (rate, twice) = read(&AlarmTone::BuiltIn(tone), pcm.len() * 2);
            assert_eq!(rate, 48_000);
            assert!(twice[..pcm.len()] == pcm && twice[pcm.len()..] == pcm);
        }
    }

    #[test]
    fn a_file_that_cannot_play_rings_as_dawn() {
        let dawn = synthesize(BuiltInTone::Dawn);
        for path in ["/nonexistent/gone.ogg", "/dev/zero", "/"] {
            let (rate, pcm) = read(&AlarmTone::from_id(path), dawn.len());
            assert_eq!(rate, 48_000);
            assert!(pcm == dawn, "{path}");
        }
        assert!(Loop::open(&AlarmTone::Silent).is_none());
    }

    #[test]
    fn a_file_rings_as_it_is() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../phonewave/services/audio/tone-decoder/tests/tones/sine.flac"
        );
        let (rate, pcm) = read(&AlarmTone::from_id(path), 4_000);
        assert_eq!(rate, 44_100);
        assert!(pcm.iter().any(|x| x.unsigned_abs() > 3_000));
        assert!(check(Path::new(path)).is_ok());
        assert!(check(Path::new("/dev/zero")).is_err());
    }

    #[test]
    fn a_gradual_alarm_reaches_full_volume_and_stays() {
        assert_eq!(ringing_gain(0.0, None), 1.0);
        assert_eq!(ringing_gain(0.0, Some(20.0)), 0.15);
        assert!(ringing_gain(10.0, Some(20.0)) < 0.5);
        assert_eq!(ringing_gain(20.0, Some(20.0)), 1.0);
        assert_eq!(ringing_gain(900.0, Some(20.0)), 1.0);
        let pulse = Loop::open(&AlarmTone::BuiltIn(BuiltInTone::Pulse)).unwrap();
        assert_eq!(pulse.ramp_secs(), 16.0);
        assert_eq!(preview_gain(PREVIEW.as_secs_f32()), 0.0);
    }
}
