//! Pure-Rust WAV synthesizer for built-in alarm and timer tones.
//!
//! Produces clean 48 kHz 16-bit stereo PCM WAV buffers with gentle harmonic
//! envelopes and zero external asset or codec dependencies.

use std::f32::consts::TAU;

use crate::model::AlarmTone;

const SAMPLE_RATE: u32 = 48_000;

/// Synthesizes a 48 kHz 16-bit stereo WAV buffer for `tone`.
///
/// When `preview` is true, renders a short ~2.6 s sample at full volume.
/// When `preview` is false and `gradual_volume` is true, renders an ~18 s
/// sequence that smoothly ramps from 15% to 100% amplitude so the first play
/// eases in before looping at full level.
pub fn synthesize_wav(tone: AlarmTone, gradual_volume: bool, preview: bool) -> Vec<u8> {
    let phrase_secs: f32 = match tone {
        AlarmTone::Dawn => 4.0,
        AlarmTone::Chime => 3.6,
        AlarmTone::Bells => 4.0,
        AlarmTone::Pulse => 2.4,
        AlarmTone::Classic => 2.0,
    };

    let total_secs = if preview {
        phrase_secs.min(2.8)
    } else if gradual_volume {
        (phrase_secs * 5.0).clamp(16.0, 22.0)
    } else {
        phrase_secs
    };

    let frames = (total_secs * SAMPLE_RATE as f32) as usize;
    let mut left = vec![0.0f32; frames];
    let mut right = vec![0.0f32; frames];

    let reps = (total_secs / phrase_secs).ceil() as usize;
    for rep in 0..reps {
        let base_t = rep as f32 * phrase_secs;
        match tone {
            AlarmTone::Dawn => render_dawn(&mut left, &mut right, base_t),
            AlarmTone::Chime => render_chime(&mut left, &mut right, base_t),
            AlarmTone::Bells => render_bells(&mut left, &mut right, base_t),
            AlarmTone::Pulse => render_pulse(&mut left, &mut right, base_t),
            AlarmTone::Classic => render_classic(&mut left, &mut right, base_t),
        }
    }

    // Apply gradual volume ramp or soft fade-out for preview.
    for i in 0..frames {
        let t = i as f32 / SAMPLE_RATE as f32;
        let gain = if preview {
            let fade_out = ((total_secs - t) / 0.25).clamp(0.0, 1.0);
            0.85 * fade_out
        } else if gradual_volume {
            let progress = (t / total_secs).clamp(0.0, 1.0);
            0.15 + 0.85 * progress * progress
        } else {
            1.0
        };
        left[i] = (left[i] * gain).clamp(-0.95, 0.95);
        right[i] = (right[i] * gain).clamp(-0.95, 0.95);
    }

    encode_wav_stereo_i16(&left, &right)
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

fn encode_wav_stereo_i16(left: &[f32], right: &[f32]) -> Vec<u8> {
    let frames = left.len().min(right.len());
    let data_bytes = (frames * 4) as u32;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);

    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    out.extend_from_slice(b"WAVE");

    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // Linear PCM
    out.extend_from_slice(&2u16.to_le_bytes()); // Stereo
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 4).to_le_bytes()); // Byte rate
    out.extend_from_slice(&4u16.to_le_bytes()); // Block align
    out.extend_from_slice(&16u16.to_le_bytes()); // Bits per sample

    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for i in 0..frames {
        let l = (left[i] * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
        let r = (right[i] * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
        out.extend_from_slice(&l.to_le_bytes());
        out.extend_from_slice(&r.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthesizes_valid_wav_headers_for_all_tones() {
        for tone in AlarmTone::ALL {
            let wav = synthesize_wav(tone, false, true);
            assert!(wav.len() > 44);
            assert_eq!(&wav[0..4], b"RIFF");
            assert_eq!(&wav[8..12], b"WAVE");
            assert_eq!(&wav[36..40], b"data");
        }
    }
}
