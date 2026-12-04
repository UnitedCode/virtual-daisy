//! Generate a one-second stereo timing fixture at the reference input rate.
use std::{error::Error, f64::consts::TAU};

fn main() -> Result<(), Box<dyn Error>> {
    const RATE: u32 = 48_014;
    let output = std::env::args_os().nth(1).ok_or("missing output path")?;
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(output, spec)?;
    for index in 0..RATE {
        let time = f64::from(index) / f64::from(RATE);
        let left_gain = if index / 240 % 7 == 0 { 0.09 } else { 0.24 };
        let right_gain = if index / 330 % 5 == 0 { 0.07 } else { 0.28 };
        let left = left_gain * (TAU * 197.0 * time).sin() + 0.035 * (TAU * 1019.0 * time).sin();
        let right = right_gain * (TAU * (311.0 + 32.0 * time) * time).sin()
            + 0.03 * (TAU * 907.0 * time).cos();
        writer.write_sample(left as f32)?;
        writer.write_sample(right as f32)?;
    }
    writer.finalize()?;
    Ok(())
}
