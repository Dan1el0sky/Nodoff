// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only
// The test build notes the chime instead of playing it.
#![cfg_attr(feature = "harness", allow(unused_imports, dead_code))]

//! A chime for when the warning has a few seconds left: three falling notes like a marimba's, made
//! on the spot, so there is no file to ship and nothing is loaded unless it is wanted.

use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

const RATE: u32 = 22_050;
/// 2.02 s: the last note starts at 0.32 s and lasts 1.7 s.
const SAMPLES: u32 = 44_541;
/// G, E and C: when each starts, its pitch, how long it lasts and how fast it dies away.
const NOTES: [(f32, f32, f32, f32); 3] = [(0.0, 783.99, 0.9, 0.22), (0.16, 659.25, 0.9, 0.22), (0.32, 523.25, 1.7, 0.42)];
/// What gives a note its wooden sound: multiples of the pitch, how loud, and how long of the decay.
const PARTIALS: [(f32, f32, f32); 3] = [(1.0, 1.0, 1.0), (3.9, 0.22, 0.18), (9.2, 0.05, 0.08)];
/// Easy to hear, with room to spare: the loudest peak is a little over half of full.
const LOUDNESS: f32 = 0.2956;

/// The chime at `t` seconds, between -1 and 1.
fn sample(t: f32) -> f32 {
    let mut sum = 0.0;
    for (start, pitch, length, decay) in NOTES {
        let t = t - start;
        if !(0.0..length).contains(&t) {
            continue;
        }
        // Eased in so that it does not click, and faded over its last 40% so that it is not cut off.
        let edges = ((t / 0.006).min(1.0) * std::f32::consts::FRAC_PI_2).sin().powi(2)
            * (((length - t) / (0.4 * length)).min(1.0) * std::f32::consts::FRAC_PI_2).sin().powi(2);
        for (multiple, level, lasting) in PARTIALS {
            sum += (t * pitch * multiple * std::f32::consts::TAU).sin() * level * (-t / (decay * lasting)).exp() * edges;
        }
    }
    sum * LOUDNESS
}

/// The chime as a WAV file in memory.
fn wave() -> Vec<u8> {
    let data = SAMPLES * 2;
    let mut wave = Vec::with_capacity(44 + data as usize);
    wave.extend(b"RIFF");
    wave.extend((36 + data).to_le_bytes());
    wave.extend(b"WAVEfmt ");
    wave.extend(16u32.to_le_bytes());
    // Plain samples, one channel, 16 bits each.
    wave.extend([1u16, 1].into_iter().flat_map(u16::to_le_bytes));
    wave.extend([RATE, RATE * 2].into_iter().flat_map(u32::to_le_bytes));
    wave.extend([2u16, 16].into_iter().flat_map(u16::to_le_bytes));
    wave.extend(b"data");
    wave.extend(data.to_le_bytes());
    for i in 0..SAMPLES {
        let value = sample(i as f32 / RATE as f32) * f32::from(i16::MAX);
        wave.extend((value as i16).to_le_bytes());
    }
    wave
}

pub fn chime() {
    #[cfg(feature = "harness")]
    crate::shared::fake::signal("chime");
    #[cfg(not(feature = "harness"))]
    {
        // It plays on after the call returns, so it has to stay where it is.
        static WAVE: OnceLock<Vec<u8>> = OnceLock::new();
        let wave = WAVE.get_or_init(wave);
        unsafe {
            let _ = PlaySoundW(PCWSTR(wave.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chime_is_a_whole_wave_file_that_is_heard_but_not_loud() {
        let wave = wave();
        assert_eq!((&wave[..4], wave.len()), (b"RIFF".as_slice(), 44 + 2 * SAMPLES as usize));
        let samples: Vec<u16> = wave[44..].chunks(2).map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs()).collect();
        let loudest = samples.iter().copied().max();
        assert!(loudest.is_some_and(|l| l > 10_000 && l < 20_000), "{loudest:?}");
        // It starts and ends in silence.
        assert!(samples[0] < 100 && samples[samples.len() - 1] < 100);
    }
}
