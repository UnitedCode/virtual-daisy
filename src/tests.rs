use super::*;

#[test]
fn reference_fetch_uses_idle_flash_time_and_respects_previous_service() {
    let mut fabric = bus::Fabric::default();
    fabric.advance(100).unwrap();
    let first = fabric
        .submit_flash_with_issue(2, 0x0800_0000, 25, 5, Some(80))
        .unwrap()
        .unwrap();
    fabric.advance(104).unwrap();
    assert!(!fabric.take_ready(first));
    fabric.advance(105).unwrap();
    assert!(fabric.take_ready(first));

    fabric.advance(110).unwrap();
    let next = fabric
        .submit_flash_with_issue(2, 0x0800_0020, 25, 5, Some(90))
        .unwrap()
        .unwrap();
    fabric.advance(129).unwrap();
    assert!(!fabric.take_ready(next));
    fabric.advance(130).unwrap();
    assert!(fabric.take_ready(next));
}

#[test]
fn reference_flash_keeps_service_time_when_delivery_is_already_due() {
    let mut fabric = bus::Fabric::default();
    fabric.advance(200).unwrap();
    for (address, issue) in [(0x0800_0000, 150), (0x0800_0020, 175)] {
        let ticket = fabric
            .submit_flash_with_issue(2, address, 25, 5, Some(issue))
            .unwrap()
            .unwrap();
        fabric.advance(200).unwrap();
        assert!(fabric.take_ready(ticket));
    }
}

#[cfg(feature = "rust-host")]
#[test]
fn psr_adapter_service_matches_the_independent_arm_records_and_rejects_bad_requests() {
    let data = include_bytes!("../cpu/fixtures/isa_oracle_psr.bin");
    for record in data.as_chunks::<32>().0 {
        let [opcode, input, control, _, apsr, xpsr, epsr, _]: [u32; 8] =
            core::array::from_fn(|i| {
                u32::from_le_bytes(record[4 * i..4 * i + 4].try_into().unwrap())
            });
        let current = control | (1 << 24);
        let result = daisy_psr_bits(current, input, opcode & 255, (opcode >> 10) & 3, 1);
        assert_eq!(result >> 32, 0);
        for (sysm, expected) in [(0, apsr), (3, xpsr), (6, epsr)] {
            assert_eq!(
                daisy_psr_bits(result as u32, 0, sysm, 0, 0),
                u64::from(expected)
            );
        }
    }
    for (sysm, mask, write) in [(4, 0, 0), (8, 0, 0), (0, 4, 0), (0, 0, 2), (6, 2, 1)] {
        assert_eq!(daisy_psr_bits(0, 0, sysm, mask, write), 1u64 << 32);
    }
}

#[cfg(feature = "rust-host")]
#[test]
fn half_conversion_abi_preserves_outputs_on_invalid_inputs() {
    unsafe {
        let (mut value, mut flags) = (0u64, 0u32);
        assert_eq!(daisy_fp_half(0x3c00, 32, 0, 0, &mut value, &mut flags), 0);
        assert_eq!((value, flags), (0x3f800000, 0));
        assert_eq!(
            daisy_fp_half(0x3ff0020000000001, 64, 1, 0, &mut value, &mut flags),
            0
        );
        assert_eq!((value, flags), (0x3c01, 16));
        for (bits, precision, to_half) in [
            (0x10000, 32, 0),
            (1u64 << 32, 32, 1),
            (0, 16, 0),
            (0, 32, 2),
        ] {
            assert_eq!(
                daisy_fp_half(bits, precision, to_half, 0, &mut value, &mut flags),
                1
            );
            assert_eq!((value, flags), (0x3c01, 16));
        }
    }
}

#[test]
fn fmc_capture_reports_unused_hardware_and_preserves_invalid_configuration_errors() {
    let directory = std::env::temp_dir().join(format!("daisy-fmc-snapshot-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let file = directory.join("fmc.txt");
    let path = std::ffi::CString::new(file.to_str().unwrap()).unwrap();
    let mut fmc = Peripheral::new(1);
    let mut clock = Peripheral::new(13);
    let save = |fmc: &mut Peripheral, clock: &mut Peripheral| unsafe {
        daisy_fmc_save(fmc, clock, path.as_ptr())
    };
    assert_eq!(save(&mut fmc, &mut clock), 0);
    assert!(std::fs::read_to_string(&file)
        .unwrap()
        .contains("fmc_state=CLOCK_DISABLED"));
    clock.clock.write(0xd4, 1 << 12);
    assert_eq!(save(&mut fmc, &mut clock), 0);
    assert!(std::fs::read_to_string(&file)
        .unwrap()
        .contains("fmc_state=UNCONFIGURED"));
    clock.clock.write(0x4c, 1); // PLL1Q has not been started.
    assert_eq!(save(&mut fmc, &mut clock), 0);
    let stopped = std::fs::read_to_string(&file).unwrap();
    assert!(stopped.contains("fmc_state=CLOCK_STOPPED"));
    clock.clock.write(0x4c, 0);
    fmc.registers.insert(0x140, 1);
    assert_eq!(
        save(&mut fmc, &mut clock),
        1,
        "active unsupported timing still fails"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), stopped);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn captured_audio_rate_is_retained_when_serial_output_is_disabled() {
    let mut sai = Peripheral::new(7);
    assert_eq!(unsafe { daisy_sai_capture_rate(&mut sai) }, 0.0);
    assert_eq!(unsafe { daisy_sai_rate(&mut sai, 48_187.487_053_149) }, 0);
    sai.sai.write(4, 0).unwrap();
    assert_eq!(
        unsafe { daisy_sai_capture_rate(&mut sai) },
        48_187.487_053_149
    );
}

#[test]
fn reference_sai_reset_preserves_audio_rate_and_input_position() {
    let mut sai = Peripheral::new(7);
    let input: [[f32; 2]; 2] = [[0.25, -0.25], [0.5, -0.5]];
    unsafe {
        daisy_sai_input(&mut sai, input.as_ptr().cast::<f32>(), input.len());
        assert_eq!(daisy_sai_rate(&mut sai, 48014.0), 0);
    }
    let frame = (6 << 5) | (1 << 16);
    sai.write(0x0c, 63).unwrap();
    sai.write(0x04, frame | 1).unwrap();
    sai.write(0x24, frame | 2).unwrap();
    sai.write(0x40, 0x10_0000).unwrap();
    sai.sai.tick(true);
    assert_eq!((sai.sai.frames, sai.sai.underruns), (1, 1));
    assert_eq!(sai.read(0x20).unwrap(), 0x20_0000);

    unsafe { daisy_reset(&mut sai) };
    assert_eq!(sai.read(0x04).unwrap(), 0x40);
    assert_eq!(sai.read(0x38).unwrap() & 1, 0);
    assert_eq!(sai.sai.output, [[0.125, 0.0]]);
    assert_eq!((sai.sai.frames, sai.sai.underruns), (1, 1));
    assert_eq!(unsafe { daisy_sai_capture_rate(&mut sai) }, 48014.0);
    assert_ne!(unsafe { daisy_sai_rate(&mut sai, 62500.0) }, 0);

    sai.write(0x0c, 63).unwrap();
    sai.write(0x04, frame | 1).unwrap();
    sai.sai.tick(true);
    assert_eq!(sai.read(0x20).unwrap(), 0x40_0000);
    assert_eq!(sai.sai.output.len(), 2);
    assert_eq!((sai.sai.frames, sai.sai.underruns), (2, 1));
}

fn stream(dma: &mut dma::Dma, index: u64, extra: u32) {
    let base = 0x10 + index * 0x18;
    dma.write(base + 4, 4).unwrap();
    dma.write(base + 8, 0x4001_5820).unwrap();
    dma.write(base + 12, 0x3000_0000).unwrap();
    dma.write(base + 16, 0x3000_1000).unwrap();
    dma.write(base, 1 | 8 | 16 | (1 << 10) | (2 << 11) | (2 << 13) | extra)
        .unwrap();
}

#[test]
fn dma_is_request_paced_and_half_full_interrupts_clear_independently() {
    let mut dma = dma::Dma::default();
    stream(&mut dma, 1, 1 << 8);
    assert_eq!(dma.read(0x2c), Ok(4));
    assert_eq!(dma.irqs(), 0);
    assert_eq!(dma.request(1).unwrap(), Some((0x4001_5820, 0x3000_0000)));
    assert_eq!(dma.irqs(), 0);
    assert_eq!(dma.request(1).unwrap(), Some((0x4001_5820, 0x3000_0004)));
    assert_eq!(dma.read(0), Ok(1 << 10));
    assert_eq!(dma.irqs(), 2);
    dma.write(8, 1 << 11).unwrap();
    assert_eq!(dma.irqs(), 2); // TC clear must not clear HT.
    dma.write(8, 1 << 10).unwrap();
    assert_eq!(dma.irqs(), 0);
    dma.request(1).unwrap();
    dma.request(1).unwrap();
    assert_eq!(dma.read(0), Ok(1 << 11));
    assert_eq!(dma.read(0x2c), Ok(4));
    assert_eq!(dma.request(1).unwrap(), Some((0x4001_5820, 0x3000_0000)));
}

#[test]
fn dma_transmit_double_buffer_high_flags_and_normal_stop() {
    let mut dma = dma::Dma::default();
    stream(&mut dma, 5, (1 << 6) | (1 << 18));
    assert_eq!(dma.request(5).unwrap(), Some((0x3000_0000, 0x4001_5820)));
    for _ in 0..3 {
        dma.request(5).unwrap();
    }
    assert_eq!(dma.read(4), Ok(3 << 10));
    assert_eq!(dma.request(5).unwrap(), Some((0x3000_1000, 0x4001_5820)));
    dma.write(12, u32::MAX).unwrap();
    assert_eq!(dma.irqs(), 0);
    stream(&mut dma, 0, 0);
    for _ in 0..4 {
        dma.request(0).unwrap();
    }
    assert_eq!(dma.request(0).unwrap(), None);
    assert!(dma.write(0x10, 1).is_err()); // 8-bit/empty audio stream unsupported.
}

#[test]
fn gpio_pullups_external_straps_and_bsrr_survive_correctly() {
    let mut port = Peripheral::new(103);
    port.gpio.drive(3, false);
    port.gpio.drive(4, true);
    port.reset();
    assert_eq!(port.read(0x10).unwrap() & 0x18, 0); // Analog disconnects digital input.
    port.write(0, 0).unwrap();
    assert_eq!(port.read(0x10).unwrap() & 0x18, 0x10);
    port.write(0, 0).unwrap(); // Inputs, including keypad rows.
    port.write(0xc, 0x55).unwrap(); // Pull up pins 0..3.
    assert_eq!(port.read(0x10).unwrap() & 0x1f, 0x17);
    port.write(0, 1 << 10).unwrap(); // Pin5 output, unaffected by external drive.
    port.write(0x18, 1 << 5).unwrap();
    assert_ne!(port.read(0x10).unwrap() & (1 << 5), 0);
    port.write(0x18, 1 << 21).unwrap();
    assert_eq!(port.read(0x14).unwrap() & (1 << 5), 0);
    assert!(port.write(0x10, 1).is_err());
}

#[test]
fn gpio_alternate_signal_requires_matching_af_and_mode() {
    let mut gpio = gpio::Gpio::default();
    gpio.reset(2);
    gpio.alternate(7, 2, Some(true));
    gpio.write(0, 2 << 14).unwrap();
    gpio.write(0x20, 1 << 28).unwrap();
    assert_eq!(gpio.input() & 128, 0);
    gpio.write(0x20, 2 << 28).unwrap();
    assert_eq!(gpio.input() & 128, 128);
    gpio.write(0, 0).unwrap();
    assert_eq!(gpio.input() & 128, 0);
}

#[test]
fn gpio_alternate_input_samples_the_pad_when_the_peripheral_releases_it() {
    let mut gpio = gpio::Gpio::default();
    gpio.write(0, 2).unwrap(); // PA0 alternate function mode.
    gpio.write(0x20, 1).unwrap(); // AF1.
    gpio.write(0xc, 1).unwrap(); // Pull up the released pad.
    assert_eq!(gpio.input() & 1, 1);
    gpio.drive(0, false);
    assert_eq!(gpio.input() & 1, 0);
    gpio.drive(0, true);
    gpio.alternate(0, 1, Some(false));
    assert_eq!(gpio.input() & 1, 0);
    gpio.alternate(0, 1, None);
    assert_eq!(gpio.input() & 1, 1);
    gpio.write(0, 3).unwrap(); // Analog mode disconnects the input.
    assert_eq!(gpio.input() & 1, 0);
}

#[test]
fn sai_stereo_sign_extension_fifo_prefill_and_codec_gate() {
    let mut sai = sai::Sai::default();
    sai.write(0xc, 63).unwrap();
    sai.input = vec![[-0.5, 0.25]; 2];
    assert!(sai.write(0x24, 1 << 17).is_err());
    sai.write(0x24, (1 << 17) | (6 << 5) | 2).unwrap();
    assert_eq!(sai.requests(), 2); // DMA can prefill before TX enable.
    sai.write(0x40, 0x00c0_0000).unwrap();
    sai.write(0x40, 0x0020_0000).unwrap();
    sai.tick(true);
    assert_eq!(sai.frames, 0); // RX disabled.
    sai.write(0x24, (3 << 16) | (6 << 5) | 2).unwrap();
    sai.write(4, (1 << 16) | (1 << 17) | (6 << 5) | 1).unwrap();
    sai.tick(true);
    assert_eq!(sai.output[0], [-0.5, 0.25]);
    assert_eq!(sai.read(0x20).unwrap() as i32, -4_194_304);
    assert_eq!(sai.read(0x20).unwrap(), 2_097_152);
    assert!(sai.read(0x20).is_err());
    sai.write(0x40, 123).unwrap();
    sai.write(0x40, 456).unwrap();
    sai.tick(false);
    assert_eq!(sai.output[1], [0.0; 2]);
    assert_eq!(sai.read(0x20).unwrap(), 0);
}

#[test]
fn sai_lost_rx_requests_overrun_and_empty_tx_underruns() {
    let mut sai = sai::Sai::default();
    sai.write(0xc, 63).unwrap();
    sai.write(4, (1 << 16) | (1 << 17) | (6 << 5) | 1).unwrap();
    sai.write(0x24, (1 << 16) | (6 << 5) | 2).unwrap();
    sai.drop_rx = true;
    for _ in 0..5 {
        sai.tick(true);
        assert_eq!(sai.requests() & 1, 0);
    }
    assert_eq!(sai.overruns, 1);
    assert_eq!(sai.underruns, 5);
    sai.write(4, (6 << 5) | 1).unwrap();
    sai.write(8, 8).unwrap();
    assert!(sai.read(0x20).is_err());
    for _ in 0..8 {
        sai.write(0x40, 0).unwrap();
    }
    assert_eq!(sai.read(0x38).unwrap() >> 16, 5);
    assert!(sai.write(0x40, 0).is_err());
}

#[test]
fn qspi_jedec_qpi_lanes_write_enable_and_status_fifo() {
    let mut qspi = qspi::Qspi::default();
    assert!(qspi.write(0x14, 0x19f, 4).is_err()); // Controller disabled.
    qspi.write(0, 1, 4).unwrap();
    qspi.write(0x10, 2, 4).unwrap();
    qspi.write(0x14, 0x0500019f, 4).unwrap();
    assert_eq!(qspi.read(0x20, 1), Ok(0x9d));
    assert_eq!(qspi.read(0x20, 2), Ok(0x1760));
    assert!(qspi.read(0x20, 1).is_err());
    qspi.write(0x14, 0x135, 4).unwrap(); // QPI entry does not require WREN.
    assert!(qspi.write(0x14, 0x105, 4).is_err()); // QPI needs four lanes.
    qspi.write(0x10, 0, 4).unwrap();
    qspi.write(0x14, 0x306, 4).unwrap();
    qspi.write(0x14, 0x03000301, 4).unwrap();
    assert_eq!(qspi.read(8, 4).unwrap() & 32, 0); // Starts on data, not CCR.
    qspi.write(0x20, 2, 1).unwrap();
    assert_eq!(qspi.read(8, 4).unwrap() & 34, 2);
    qspi.write(0xc, 2, 4).unwrap();
    assert_eq!(qspi.read(8, 4).unwrap() & 2, 0);
    qspi.advance_time(2_000_000).unwrap();
    qspi.write(0x14, 0x07000305, 4).unwrap();
    assert_eq!(qspi.read(0x20, 1), Ok(0));
    assert!(qspi.write(0x14, 0x302, 4).is_err()); // Program is missing address/data phases.
}

#[test]
fn codec_protocol_active_reset_and_unsupported_registers() {
    let mut codec = Peripheral::new(4);
    codec.i2c_write(&[18, 1]).unwrap();
    assert_eq!(codec.read(9), Ok(1));
    assert!(codec.read(0x100).is_err());
    codec.i2c_write(&[14, 9]).unwrap();
    codec.i2c_write(&[12, 0x42]).unwrap();
    codec.i2c_write(&[0, 0x17]).unwrap();
    codec.i2c_write(&[2, 0x17]).unwrap();
    codec.i2c_write(&[8, 0x12]).unwrap();
    codec.i2c_write(&[10, 0]).unwrap();
    assert_eq!(codec.read(0x100), Ok(3));
    codec.i2c_write(&[10, 8]).unwrap();
    assert_eq!(codec.read(0x100), Ok(1));
    assert!(codec.i2c_write(&[18]).is_err());
    assert!(codec.i2c_write(&[20, 1]).is_err());
    codec.i2c_write(&[30, 0]).unwrap();
    assert_eq!(codec.read(9), Ok(0));
}

#[test]
fn adc_calibration_requires_regulator_and_exits_when_ready() {
    let mut adc = Peripheral::new(3);
    assert!(adc.write(0x108, 1 << 31).is_err());
    adc.write(0x108, 1 << 28).unwrap();
    assert_ne!(adc.read(0x100).unwrap() & (1 << 12), 0);
    adc.write(0x108, (1 << 28) | (1 << 31)).unwrap();
    assert_eq!(adc.read(0x108).unwrap() & (1 << 31), 0);
    assert!(adc.read(0x154).is_err());
}

#[test]
fn reference_translation_policy_uses_single_instructions_for_uncached_service() {
    let mut state = Peripheral::new(12);
    let before = state.memory.lock().unwrap().stats();
    for address in [0x08000000, 0x24000000, 0x90000000] {
        assert_eq!(
            unsafe { daisy_runtime_fetch(&mut state, address, 0) },
            5,
            "uncached {address:#x}"
        );
    }
    assert_eq!(
        state.memory.lock().unwrap().stats(),
        before,
        "translation policy must not issue bus traffic"
    );
    assert_eq!(unsafe { daisy_runtime_fetch(&mut state, 0x6000, 0) }, 0);
    state.write(0xd14, 0x20200).unwrap();
    for address in [0x08000000, 0x24000000] {
        assert_eq!(unsafe { daisy_runtime_fetch(&mut state, address, 0) }, 0);
    }
    assert_eq!(unsafe { daisy_runtime_fetch(&mut state, 0x90000000, 0) }, 5);
    state.write(0xd98, 0).unwrap();
    state.write(0xd9c, 0x08000000).unwrap();
    state.write(0xda0, 0x03080009).unwrap();
    state.write(0xd94, 5).unwrap();
    assert_eq!(unsafe { daisy_runtime_fetch(&mut state, 0x08000000, 0) }, 5);
    assert_eq!(unsafe { daisy_runtime_fetch(&mut state, 0x08000020, 0) }, 0);
}
