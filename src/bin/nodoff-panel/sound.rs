// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only
// The test build notes the tick instead of playing it.
#![cfg_attr(feature = "harness", allow(unused_imports, dead_code))]

//! A soft tick for the last seconds of the warning: a few milliseconds of sound made on the spot,
//! so there is no file to ship and nothing is loaded unless it is wanted.

use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

const RATE: u32 = 22_050;
/// 40 ms.
const SAMPLES: u32 = 882;

/// The tick as a WAV file in memory: a short note that dies away quickly.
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
        let t = i as f32 / RATE as f32;
        // Eased in over 2 ms, so that it does not click.
        let loud = (t / 0.002).min(1.0) * (-t / 0.008).exp();
        let sample = (t * 880.0 * std::f32::consts::TAU).sin() * loud * 0.2 * f32::from(i16::MAX);
        wave.extend((sample as i16).to_le_bytes());
    }
    wave
}

pub fn tick() {
    #[cfg(feature = "harness")]
    crate::shared::fake::signal("tick");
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
    fn the_tick_is_a_whole_and_quiet_wave_file() {
        let wave = wave();
        assert_eq!((&wave[..4], wave.len()), (b"RIFF".as_slice(), 44 + 2 * SAMPLES as usize));
        let loudest = wave[44..].chunks(2).map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs()).max();
        assert!(loudest.is_some_and(|l| l > 1000 && l < 8000), "{loudest:?}");
    }
}
