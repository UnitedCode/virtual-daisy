//! Evidence checks for the reference emulator.
use super::Result;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn artifact(prefix: &Path, suffix: &str) -> PathBuf {
    let mut path = prefix.as_os_str().to_os_string();
    path.push(suffix);
    path.into()
}

pub fn counter(path: &Path, key: &str) -> Result<u64> {
    let text = fs::read_to_string(path)?;
    let marker = format!("{key}=");
    let mut matches = text.lines().filter_map(|line| line.strip_prefix(&marker));
    let value = matches
        .next()
        .ok_or_else(|| format!("Missing {key} counter"))?
        .parse()?;
    if matches.next().is_some() {
        return Err(format!("Duplicate {key} counter").into());
    }
    Ok(value)
}

pub fn execution_evidence(prefix: &Path) -> Result<()> {
    let host = fs::read_to_string(artifact(prefix, ".host.log"))?;
    if !host.contains("Python execution guard verified")
        || !host.contains("Native instruction-fetch tag verified")
        || !host.contains("IRQ-aware wait pacing adapter verified")
        || !host.contains("NVIC active-count adapter verified")
        || !host.contains("NVIC pending-event bank adapter verified")
    {
        return Err("Missing execution/guard evidence".into());
    }
    Ok(())
}

pub fn runtime_evidence(prefix: &Path) -> Result<()> {
    execution_evidence(prefix)?;
    if !fs::read_to_string(artifact(prefix, ".host.log"))?.contains("PC:") {
        return Err("Missing CPU progress evidence".into());
    }
    let log = fs::read_to_string(artifact(prefix, ".log"))?;
    let unknown: Vec<_> = log
        .lines()
        .filter(|line| {
            (line.contains("[WARNING]") || line.contains("[ERROR]")) && !known_warning(line)
        })
        .collect();
    if !unknown.is_empty() {
        return Err(format!("Unexpected emulator warning/error:\n{}", unknown.join("\n")).into());
    }
    let path = artifact(prefix, ".wav.stats");
    match fs::read_to_string(&path) {
        Ok(stats)
            if stats
                .lines()
                .any(|line| line == "capture_state=MIXED_SAMPLE_RATES") =>
        {
            return Err(format!(
                "WAV cannot represent multiple SAI sample rates. Capture diagnostics: {}",
                path.display()
            )
            .into());
        }
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    Ok(())
}

// Exact observed messages, without timestamp. These are intentional limitations
// of the functional clock/cache/bus model, documented in docs/reference-runner.md.
fn known_warning(line: &str) -> bool {
    const ALLOWED: &str = include_str!("../known-warnings.txt");
    let Some((_, message)) = line.split_once("[WARNING] ") else {
        return false;
    };
    ALLOWED
        .lines()
        .any(|known| !known.is_empty() && message == known)
}
