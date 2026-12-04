//! Compare serial PCM captures without hiding different startup frame counts.
use std::{error::Error, fs, path::Path};
fn read(path: &Path) -> Result<(hound::WavSpec, Vec<f32>), Box<dyn Error>> {
    let wav = hound::WavReader::open(path)?;
    let spec = wav.spec();
    if spec.channels != 2
        || spec.sample_format != hound::SampleFormat::Float
        || spec.bits_per_sample != 32
    {
        return Err("comparison expects stereo float32 WAV captures".into());
    }
    let samples = wav.into_samples::<f32>().collect::<Result<Vec<_>, _>>()?;
    if !samples.len().is_multiple_of(2) || samples.iter().any(|s| !s.is_finite()) {
        return Err("capture has an incomplete frame or non-finite sample".into());
    }
    Ok((spec, samples))
}

fn frame_span(report: &str) -> Result<[u64; 2], Box<dyn Error>> {
    let timestamp = |key: &str| -> Result<u64, Box<dyn Error>> {
        let mut values = report.lines().filter_map(|line| line.strip_prefix(key));
        let value = values.next().ok_or_else(|| format!("Missing {key}"))?;
        if values.next().is_some() {
            return Err(format!("Repeated {key}").into());
        }
        value
            .parse()
            .map_err(|_| format!("Invalid nanosecond timestamp for {key}").into())
    };
    let first = timestamp("first_frame_service_ns=")?;
    let last = timestamp("last_frame_service_ns=")?;
    if first > last {
        return Err("First frame service follows last frame service".into());
    }
    Ok([first, last])
}

fn read_frame_span(path: &Path) -> Result<[u64; 2], Box<dyn Error>> {
    let read_error = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    let report = fs::read_to_string(path).map_err(|error| read_error(&error))?;
    frame_span(&report).map_err(|error| read_error(&error).into())
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    let timing_paths = match args.as_slice() {
        [_, _, flag, left, right] if flag == "--require-frame-span" => {
            let paths = [left.clone(), right.clone()];
            args.truncate(2);
            Some(paths)
        }
        _ => None,
    };
    let identical_flag = args.last().is_some_and(|arg| arg == "--require-identical");
    let identical_capture = identical_flag || timing_paths.is_some();
    let exact = identical_capture
        || args
            .last()
            .is_some_and(|arg| arg == "--require-exact-overlap");
    if exact && timing_paths.is_none() {
        args.pop();
    }
    if !(2..=3).contains(&args.len()) || (exact && args.len() != 2) {
        return Err("Usage: cargo run --release --example compare_audio -- LEFT.wav RIGHT.wav [SKIP_FRAMES | --require-exact-overlap | --require-identical | --require-frame-span LEFT.timing.txt RIGHT.timing.txt]".into());
    }
    let skip: usize = args
        .get(2)
        .map(|s| s.to_str().ok_or("skip must be an integer"))
        .transpose()?
        .map(str::parse)
        .transpose()?
        .unwrap_or(0);
    let (a, left) = read(Path::new(&args[0]))?;
    let (b, right) = read(Path::new(&args[1]))?;
    let first_signal = |samples: &[f32]| {
        samples
            .as_chunks::<2>()
            .0
            .iter()
            .position(|frame| frame.iter().any(|s| s.abs() > 1e-7))
    };
    if a.sample_rate != b.sample_rate {
        return Err("capture sample rates differ".into());
    }
    let start = skip.checked_mul(2).ok_or("skip overflow")?;
    let end = left.len().min(right.len());
    if start >= end {
        return Err("no overlapping samples after the skipped frames".into());
    }
    let mut identical = 0;
    let mut first_difference = None;
    let mut peak = 0.0_f64;
    let mut squared = 0.0;
    for (index, (&x, &y)) in left[start..end].iter().zip(&right[start..end]).enumerate() {
        if x.to_bits() == y.to_bits() {
            identical += 1;
        } else if first_difference.is_none() {
            first_difference = Some(start + index);
        }
        let error = f64::from(x) - f64::from(y);
        peak = peak.max(error.abs());
        squared += error * error;
    }
    println!("left_frames={}\nright_frames={}\nsample_rate={}\nskipped_frames={skip}\ncompared_frames={}\nidentical_samples={identical}\ncompared_samples={}\npeak_absolute_error={peak:.9}\nrms_error={:.9}\nalignment=serial_frame_index\ntiming_equivalence=UNVERIFIED", left.len()/2, right.len()/2, a.sample_rate, (end-start)/2, end-start, (squared/(end-start) as f64).sqrt());
    println!(
        "left_first_signal_frame={:?}\nright_first_signal_frame={:?}",
        first_signal(&left),
        first_signal(&right)
    );
    println!(
        "first_different_frame={:?}\nfirst_different_channel={:?}",
        first_difference.map(|sample| sample / 2),
        first_difference.map(|sample| sample % 2),
    );
    // A diagnostic search, reported separately from the unshifted comparison.
    // A better match after shifting is evidence of a latency difference.
    let frames = (end - start) / 2;
    let radius = (frames / 4).min(2048);
    let window = (frames - 2 * radius).min(4096);
    if window >= 1024 {
        let mut best = (f64::INFINITY, 0isize);
        for offset in -(radius as isize)..=radius as isize {
            let l = start / 2 + radius + (-offset).max(0) as usize;
            let r = start / 2 + radius + offset.max(0) as usize;
            let error = (0..window)
                .map(|i| {
                    let difference = f64::from(left[2 * (l + i)]) - f64::from(right[2 * (r + i)]);
                    difference * difference
                })
                .sum::<f64>()
                / window as f64;
            if error < best.0 || error == best.0 && offset.abs() < best.1.abs() {
                best = (error, offset);
            }
        }
        println!("diagnostic_window_frames={window}\nbest_right_offset_frames={}\noffset_channel0_rms_error={:.9}\noffset_scope=constant_delay_diagnostic_only", best.1, best.0.sqrt());
    }
    let timing_differs = if let Some(paths) = timing_paths {
        let [left_first, left_last] = read_frame_span(Path::new(&paths[0]))?;
        let [right_first, right_last] = read_frame_span(Path::new(&paths[1]))?;
        let first_delta = i128::from(left_first) - i128::from(right_first);
        let last_delta = i128::from(left_last) - i128::from(right_last);
        println!(
            "left_first_frame_service_ns={left_first}\nright_first_frame_service_ns={right_first}\nleft_last_frame_service_ns={left_last}\nright_last_frame_service_ns={right_last}\nfirst_frame_service_delta_ns={first_delta}\nlast_frame_service_delta_ns={last_delta}",
        );
        [first_delta, last_delta] != [0, 0]
    } else {
        false
    };
    if identical_capture && left.len() != right.len() {
        return Err(format!(
            "Frame counts differ: left has {}, right has {}",
            left.len() / 2,
            right.len() / 2,
        )
        .into());
    }
    if exact && identical != end - start {
        return Err(format!(
            "PCM differs in {} of {} overlapping channel samples",
            end - start - identical,
            end - start
        )
        .into());
    }
    if timing_differs {
        return Err("First or last frame service timestamps differ".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::frame_span;

    #[test]
    fn parses_frame_service_span() {
        assert_eq!(
            frame_span("first_frame_service_ns=2706000\r\nlast_frame_service_ns=79988000\r\n")
                .unwrap(),
            [2_706_000, 79_988_000],
        );
    }

    #[test]
    fn rejects_missing_or_invalid_timestamps() {
        for report in [
            "last_frame_service_ns=1",
            "first_frame_service_ns=none\nlast_frame_service_ns=none",
            "first_frame_service_ns=2\nlast_frame_service_ns=1",
            "first_frame_service_ns=1\nfirst_frame_service_ns=1\nlast_frame_service_ns=2",
        ] {
            assert!(frame_span(report).is_err(), "{report}");
        }
    }
}
