use std::{fs, process::Command};

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_virtual-daisy"))
        .env_remove("VIRTUAL_DAISY_ELF")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn firmware_must_be_supplied_instead_of_building_a_parent_project() {
    let result = run(&["emulate", "--out", "/missing/output", "--board", "rev5"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("emulate requires --elf"));
}

#[test]
fn retired_reference_commands_point_to_the_archived_tool() {
    let result = run(&[
        "capture",
        "/missing/runtime",
        "/missing/output",
        "--board",
        "rev5",
    ]);
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("v0.3.1"));
    assert!(stderr.contains("emulate"));
}

#[test]
fn invalid_firmware_elf_is_rejected() {
    let path =
        std::env::temp_dir().join(format!("virtual-daisy-invalid-{}.elf", std::process::id()));
    fs::write(&path, b"not firmware").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_virtual-daisy"))
        .env("VIRTUAL_DAISY_ELF", "/missing/firmware.elf")
        .args([
            "emulate",
            "--out",
            "/missing/output",
            "--board",
            "rev5",
            "--elf",
        ])
        .arg(&path)
        .output()
        .unwrap();
    fs::remove_file(path).unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("ELF"));
}

#[test]
fn audio_measurements_detect_tone_and_signal_levels() {
    let samples = virtual_daisy::audio::tone(220.0, 0.5, &[(1, 0.2)]);
    let metrics = virtual_daisy::audio::metrics(&samples);
    assert!((metrics.rms - 0.2 / 2_f64.sqrt()).abs() < 0.001);
    assert_eq!(metrics.non_finite, 0);
    assert!((virtual_daisy::audio::estimate_pitch(&samples).unwrap() - 220.0).abs() < 0.1);
    assert!(virtual_daisy::audio::estimate_pitch(&vec![0.0; 48014]).is_none());
}
