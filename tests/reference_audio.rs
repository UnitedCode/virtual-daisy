#![cfg(feature = "rust-host")]
//! Replay the archived Renode audio experiments with the Rust runner.

use std::io::Cursor;
use virtual_daisy::{
    board::Board,
    machine::{Machine, TimingProfile},
};

#[path = "support/reference.rs"]
mod reference;

fn stereo_wav(file: &str) -> (u32, Vec<[f32; 2]>) {
    let mut wav = hound::WavReader::new(Cursor::new(reference::read(file))).unwrap();
    let spec = wav.spec();
    assert_eq!(spec.channels, 2, "{file}");
    let samples: Vec<f32> = wav.samples().map(Result::unwrap).collect();
    let (frames, remainder) = samples.as_chunks::<2>();
    assert!(remainder.is_empty(), "{file} has a partial stereo frame");
    (spec.sample_rate, frames.to_vec())
}

fn check_capture(name: &str, resets: u64) {
    let firmware = reference::read(format!("{name}/firmware.elf"));
    let (input_rate, input) = stereo_wav("loopback/input.wav");
    let (expected_rate, expected) = stereo_wav(&format!("{name}/capture.wav"));
    let timing = reference::read(format!("{name}/capture.wav.timing.txt"));
    let timing = std::str::from_utf8(&timing).unwrap();
    let timestamp = |key| {
        timing
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .unwrap()
            .parse()
            .unwrap()
    };
    let expected_span = (
        timestamp("first_frame_service_ns="),
        timestamp("last_frame_service_ns="),
    );

    let mut machine = Machine::from_elf(Board::Rev5, &firmware).unwrap();
    machine.set_timing_profile(TimingProfile::Renode).unwrap();
    machine.input_at_rate(&input, input_rate).unwrap();
    machine.run_until(20_000_000, 3_000_000).unwrap();

    let stats = machine.audio_capture_stats();
    assert_eq!((stats.underruns, stats.overruns), (0, 0));
    assert_eq!(stats.first_rate.unwrap().hz(), f64::from(expected_rate));
    assert_eq!(machine.resets(), resets);
    assert_eq!(machine.read32(0xe000_ed28).unwrap(), 0);
    assert_eq!(machine.audio_frame_span_ns(), Some(expected_span));
    let actual = machine.take_audio();
    assert_eq!(actual.len(), expected.len(), "{name} frame count");
    for (i, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
        assert_eq!(
            actual.map(f32::to_bits),
            expected.map(f32::to_bits),
            "{name} frame {i}"
        );
    }
}

#[test]
fn masked_stereo_loopback_matches_renode_pcm_and_frame_span() {
    check_capture("loopback", 0);
}

#[test]
fn stereo_loopback_after_reset_matches_renode_pcm_and_frame_span() {
    check_capture("reset-loopback", 1);
}
