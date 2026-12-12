#![cfg(feature = "rust-host")]
use virtual_daisy::{
    board::Board,
    machine::{DmaService, InstructionPacing, Machine, TimingProfile},
};

fn firmware() -> Vec<u8> {
    let mut code = vec![0; 0x98];
    code[..4].copy_from_slice(&0x20010000u32.to_le_bytes());
    code[4..8].copy_from_slice(&0x08000081u32.to_le_bytes());
    code[0x80..0x88].copy_from_slice(&[3, 0x48, 4, 0x49, 1, 0x60, 0xfe, 0xe7]);
    code[0x90..0x94].copy_from_slice(&0x20000000u32.to_le_bytes());
    code[0x94..0x98].copy_from_slice(&0x12345678u32.to_le_bytes());
    code
}
#[test]
fn actual_arm_loads_and_stores_complete_through_the_shared_memory_path() {
    let mut m = Machine::from_binary(Board::Rev5, &firmware()).unwrap();
    m.run_until(10_000, 2000).unwrap();
    assert_eq!(m.read32(0x20000000).unwrap(), 0x12345678);
}

#[test]
fn stm32h750_identity_and_rng_are_available_to_board_startup() {
    const IDCODE: u32 = 0x5c00_1000;
    const AHB2ENR: u32 = 0x5802_44dc;
    const AHB2RSTR: u32 = 0x5802_4484;
    const RNG: u32 = 0x4802_1800;
    const RNG_GATE: u32 = 1 << 6;
    const RNG_ENABLE: u32 = 1 << 2;
    let mut machine = Machine::from_binary(Board::Rev5, &firmware()).unwrap();
    assert_eq!(machine.read32(IDCODE).unwrap(), 0x2003_0450);
    assert!(machine.write32(IDCODE, 0).is_err());
    machine.write32(RNG, RNG_ENABLE).unwrap();
    assert_eq!(machine.read32(RNG + 4).unwrap(), 0);
    machine.write32(AHB2ENR, RNG_GATE).unwrap();
    assert_eq!(machine.read32(RNG).unwrap(), 0);
    assert_eq!(machine.read32(RNG + 4).unwrap(), 0);
    machine.write32(RNG, RNG_ENABLE).unwrap();
    assert_eq!(machine.read32(RNG + 4).unwrap(), 1);
    let first = machine.read32(RNG + 8).unwrap();
    assert_ne!(first, machine.read32(RNG + 8).unwrap());
    machine.write32(AHB2RSTR, RNG_GATE).unwrap();
    machine.write32(AHB2RSTR, 0).unwrap();
    assert_eq!(machine.read32(RNG).unwrap(), 0);
    machine.write32(RNG, RNG_ENABLE).unwrap();
    assert_eq!(machine.read32(RNG + 8).unwrap(), first);
}

#[test]
fn renode_systick_reloads_when_it_reaches_the_programmed_limit() {
    const CSR: u32 = 0xe000_e010;
    const RVR: u32 = CSR + 4;
    const CVR: u32 = CSR + 8;
    const COUNT_FLAG: u32 = 1 << 16;
    let mut code = firmware();
    code[0x80..0x84].copy_from_slice(&[0x30, 0xbf, 0xfe, 0xe7]); // WFI; b .
    for (profile, current, count_flag) in [
        (TimingProfile::Native, 0, 0),
        (TimingProfile::Renode, 64, COUNT_FLAG),
    ] {
        let mut machine = Machine::from_binary(Board::Rev5, &code).unwrap();
        machine.set_timing_profile(profile).unwrap();
        machine.write32(RVR, 64).unwrap();
        machine.write32(CVR, 0).unwrap();
        assert_eq!(machine.read32(CVR).unwrap(), current);
        machine.write32(CSR, 5).unwrap(); // Start SysTick on the 64 MHz core clock.
        machine.run_until(984, 500).unwrap();
        assert_eq!(machine.read32(CSR).unwrap() & COUNT_FLAG, 0);
        machine.run_until(1_000, 500).unwrap();
        assert_eq!(machine.read32(CSR).unwrap() & COUNT_FLAG, count_flag);
        assert_eq!(machine.read32(CSR).unwrap() & COUNT_FLAG, 0);
    }
}

#[test]
fn renode_system_reset_waits_for_the_next_scheduler_boundary() {
    let mut code = firmware();
    code[0x80..0x84].copy_from_slice(&[0x30, 0xbf, 0xfe, 0xe7]); // WFI; b .
    let mut machine = Machine::from_binary(Board::Rev5, &code).unwrap();
    machine.set_timing_profile(TimingProfile::Renode).unwrap();
    machine.run_until(500, 500).unwrap();
    machine.write32(0xe000_ed0c, 0x05fa_0004).unwrap();
    machine.run_until(984, 500).unwrap();
    assert_eq!(machine.resets(), 0);
    machine.run_until(1_000, 500).unwrap();
    machine.step().unwrap();
    assert_eq!(machine.resets(), 1);
    assert_eq!(machine.time_ns(), 1_000);
}

#[test]
fn renode_dma_service_finishes_each_bus_leg_on_its_poll() {
    const DMA1: u32 = 0x4002_0000;
    const SOURCE: u32 = 0x3000_0000;
    const DESTINATION: u32 = 0x3000_0004;
    let mut code = firmware();
    code[0x80..0x84].copy_from_slice(&[0x30, 0xbf, 0xfe, 0xe7]); // WFI; b .

    for timing in [DmaService::Bus, DmaService::Renode] {
        let mut machine = Machine::from_binary(Board::Rev5, &code).unwrap();
        machine.set_dma_service(timing).unwrap();
        machine.write32(0x5802_44d8, 1).unwrap();
        machine.write32(SOURCE, 0x1234_5678).unwrap();
        machine.write32(DMA1 + 0x14, 1).unwrap(); // One DMA word.
        machine.write32(DMA1 + 0x18, SOURCE).unwrap();
        machine.write32(DMA1 + 0x1c, DESTINATION).unwrap();
        machine
            .write32(DMA1 + 0x10, (2 << 13) | (2 << 11) | 1)
            .unwrap();
        machine.request_dma(0).unwrap();
        machine.run_until(2_900, 500).unwrap();
        let early = if timing == DmaService::Bus {
            0x1234_5678
        } else {
            0
        };
        assert_eq!(machine.read32(DESTINATION).unwrap(), early);
        assert_eq!(
            machine.read32(DMA1).unwrap() & (1 << 5) != 0,
            timing == DmaService::Bus
        );
        machine.run_until(3_100, 500).unwrap();
        assert_eq!(machine.read32(DESTINATION).unwrap(), 0x1234_5678);
        assert_ne!(machine.read32(DMA1).unwrap() & (1 << 5), 0);
    }
}

#[test]
fn one_cycle_pacing_changes_elapsed_time_and_preserves_register_results() {
    let image = firmware();
    let mut modeled = Machine::from_binary(Board::Rev5, &image).unwrap();
    let mut one_cycle = Machine::from_binary(Board::Rev5, &image).unwrap();
    one_cycle
        .set_instruction_pacing(InstructionPacing::OneCycle)
        .unwrap();
    for _ in 0..500 {
        modeled.step().unwrap();
        one_cycle.step().unwrap();
    }
    assert_eq!(modeled.registers(), one_cycle.registers());
    assert_eq!(one_cycle.read32(0x20000000).unwrap(), 0x12345678);
    assert!(one_cycle.time_ns() < modeled.time_ns());

    let modeled_start = modeled.time_ns();
    let one_cycle_start = one_cycle.time_ns();
    for machine in [&mut modeled, &mut one_cycle] {
        machine.write32(0xe000ed0c, 0x05fa0004).unwrap();
        for _ in 0..500 {
            machine.step().unwrap();
        }
        assert_eq!(machine.resets(), 1);
    }
    assert_eq!(modeled.registers(), one_cycle.registers());
    assert!(one_cycle.time_ns() - one_cycle_start < modeled.time_ns() - modeled_start);
}

#[test]
fn floating_transfers_wrap_into_itcm_without_faults_or_data_changes() {
    let mut code = vec![0; 0xa8];
    code[..4].copy_from_slice(&0x20010000u32.to_le_bytes());
    code[4..8].copy_from_slice(&0x08000081u32.to_le_bytes());
    // R1=0xfffffffc. VLDR/VSTR D7 and S18 wrap their positive offsets into
    // ITCM at 0x40, 0x48 and 0x50; the final store marks completion.
    for (i, instruction) in [
        0x4907u16, 0xed91, 0x7b11, 0xed81, 0x7b15, 0xed91, 0x9a11, 0xed81, 0x9a13, 0x225a, 0x4803,
        0x6002, 0xe7fe,
    ]
    .iter()
    .enumerate()
    {
        code[0x80 + i * 2..0x82 + i * 2].copy_from_slice(&instruction.to_le_bytes());
    }
    code[0xa0..0xa4].copy_from_slice(&0xfffffffcu32.to_le_bytes());
    code[0xa4..0xa8].copy_from_slice(&0x20000100u32.to_le_bytes());
    let mut machine = Machine::from_binary(Board::Rev5, &code).unwrap();
    machine.write32(0xe000ed88, 0x00f00000).unwrap();
    machine.write32(0x40, 0x11223344).unwrap();
    machine.write32(0x44, 0x55667788).unwrap();
    machine.run_until(10_000, 2000).unwrap();
    assert_eq!(machine.read32(0x20000100).unwrap(), 0x5a);
    assert_eq!(machine.read32(0x48).unwrap(), 0x11223344);
    assert_eq!(machine.read32(0x50).unwrap(), 0x11223344);
    assert_eq!(machine.read32(0x54).unwrap(), 0x55667788);
    assert_eq!(machine.read32(0xe000ed28).unwrap(), 0);
}
#[test]
fn board_profiles_present_the_physical_revision_straps() {
    for board in Board::ALL {
        let mut m = Machine::from_binary(board, &firmware()).unwrap();
        m.write32(0x580244e0, 1 << 3).unwrap();
        m.write32(0x58020c00, !((3 << 6) | (3 << 8) | (3 << 10)))
            .unwrap();
        m.write32(0x58020c0c, (1 << 6) | (1 << 8) | (1 << 10))
            .unwrap();
        assert_eq!(
            m.read32(0x58020c10).unwrap() & 0x38,
            0x38 & !(board.grounded_straps() << 3)
        );
    }
}
#[test]
fn malformed_and_foreign_elfs_are_rejected_before_execution() {
    for bytes in [vec![], b"not an ELF".to_vec(), vec![0; 64]] {
        assert!(Machine::from_elf(Board::Rev5, &bytes).is_err());
    }
}

#[test]
fn clocks_resets_and_timer_update_are_visible_through_real_mmio() {
    let mut m = Machine::from_binary(Board::Rev5, &firmware()).unwrap();
    m.write32(0x4000002c, 9).unwrap(); // Gate off: ignored.
    assert_eq!(m.read32(0x4000002c).unwrap(), 0);
    m.write32(0x580244e8, 1).unwrap();
    assert_eq!(m.read32(0x4000002c).unwrap(), u32::MAX);
    for (offset, value) in [
        (0x28, 63),
        (0x2c, 9),
        (0x14, 1),
        (0x10, 0),
        (0xc, 1),
        (0, 1),
    ] {
        m.write32(0x40000000 + offset, value).unwrap();
    }
    m.run_until(9000, 3000).unwrap();
    assert_eq!(m.read32(0x40000010).unwrap() & 1, 0);
    m.run_until(10_100, 3000).unwrap();
    assert_eq!(m.read32(0x40000010).unwrap() & 1, 1);
    assert_ne!(m.read32(0xe000e200).unwrap() & (1 << 28), 0);
    m.write32(0x58024490, 1).unwrap();
    m.write32(0x58024490, 0).unwrap();
    assert_eq!(m.read32(0x4000002c).unwrap(), u32::MAX);
    assert_eq!(m.read32(0x40000000).unwrap(), 0);
}

#[test]
fn rcc_enable_aliases_share_clock_gates_and_reset_values() {
    const RCC: u32 = 0x58024400;
    const APB1LENR: u32 = RCC + 0xe8;
    const APB4ENR: u32 = RCC + 0xf4;
    const C1_ALIAS: u32 = 0x60;
    const RTCAPBEN: u32 = 1 << 16;
    const TIM2_ARR: u32 = 0x4000002c;
    let mut m = Machine::from_binary(Board::Rev5, &firmware()).unwrap();
    assert_eq!(m.read32(APB4ENR).unwrap(), RTCAPBEN);
    assert_eq!(m.read32(APB4ENR + C1_ALIAS).unwrap(), RTCAPBEN);
    assert_eq!(m.read32(TIM2_ARR).unwrap(), 0);

    m.write32(APB1LENR + C1_ALIAS, 1).unwrap();
    assert_eq!(m.read32(APB1LENR).unwrap(), 1);
    assert_eq!(m.read32(TIM2_ARR).unwrap(), u32::MAX);
    m.write32(APB1LENR, 0).unwrap();
    assert_eq!(m.read32(APB1LENR + C1_ALIAS).unwrap(), 0);
    assert_eq!(m.read32(TIM2_ARR).unwrap(), 0);

    m.write32(APB4ENR + C1_ALIAS, 0).unwrap();
    assert_eq!(m.read32(APB4ENR).unwrap(), 0);
    m.write32(0xe000ed0c, 0x05fa0004).unwrap(); // SYSRESETREQ
    m.step().unwrap();
    assert_eq!(m.resets(), 1);
    assert_eq!(m.read32(APB4ENR).unwrap(), RTCAPBEN);
    assert_eq!(m.read32(APB4ENR + C1_ALIAS).unwrap(), RTCAPBEN);
}

#[test]
fn tim2_compare_interrupt_wakes_firmware_before_the_counter_wraps() {
    const TIM2: u32 = 0x40000000;
    let mut code = firmware();
    code.resize(0xd8, 0);
    code[0x80..0x84].copy_from_slice(&[0x30, 0xbf, 0xfe, 0xe7]); // WFI; b .
    code[0xb0..0xb4].copy_from_slice(&0x080000c1u32.to_le_bytes()); // IRQ28 vector.
    code[0xc0..0xc8].copy_from_slice(&[3, 0x48, 4, 0x49, 1, 0x60, 0xfe, 0xe7]);
    code[0xd0..0xd4].copy_from_slice(&0x20000000u32.to_le_bytes());
    code[0xd4..0xd8].copy_from_slice(&0x12345678u32.to_le_bytes());
    let mut m = Machine::from_binary(Board::Rev5, &code).unwrap();
    m.write32(0xe000e100, 1 << 28).unwrap(); // Enable TIM2 in NVIC.
    m.write32(0x580244e8, 1).unwrap();
    m.write32(TIM2 + 0x2c, 6399).unwrap(); // 100 us at 64 MHz.
    m.write32(TIM2 + 0x34, 640).unwrap(); // 10 us.
    m.write32(TIM2 + 0xc, 1 << 1).unwrap(); // CC1IE only.
    m.write32(TIM2, 1).unwrap();
    m.run_until(9000, 1000).unwrap();
    assert_eq!(m.read32(0x20000000).unwrap(), 0);
    m.run_until(12_000, 1000).unwrap();
    assert_eq!(m.read32(0x20000000).unwrap(), 0x12345678);
    assert_eq!(m.read32(TIM2 + 0x10).unwrap() & 3, 1 << 1);
}

#[test]
fn tim2_pwm_routes_steady_edges_through_gpio_af1() {
    const TIM2: u32 = 0x40000000;
    const GPIOA: u32 = 0x58020000;
    let mut code = firmware();
    code[0x80..0x84].copy_from_slice(&[0x30, 0xbf, 0xfe, 0xe7]); // WFI; b .
    let mut m = Machine::from_binary(Board::Rev5, &code).unwrap();
    m.write32(0x580244e0, 1).unwrap(); // GPIOA gate.
    let moder = m.read32(GPIOA).unwrap();
    m.write32(GPIOA, (moder & !15) | 10).unwrap();
    m.write32(GPIOA + 0x20, 0x11).unwrap(); // PA0/PA1 to AF1.
    m.drive_pin(0, 0, true).unwrap();
    m.write32(0x580244e8, 1).unwrap(); // TIM2 gate.
    for (offset, value) in [
        (0x28, 63),
        (0x2c, 9),
        (0x34, 3),
        (0x38, 6),
        (0x18, (6 << 4) | (7 << 12)),
        (0x20, 0x11),
        (0x14, 1),
        (0, 1),
    ] {
        m.write32(TIM2 + offset, value).unwrap();
    }
    m.write32(0x58000004, 1).unwrap(); // Falling edge on default route PA0.
    m.write32(0x58000080, 1).unwrap();

    // Start sampling in the second period so each channel has gone through
    // both its update and compare boundaries.
    for (time, state) in [(11_000, 1), (14_000, 0), (17_000, 2), (21_000, 1)] {
        m.run_until(time, 500).unwrap();
        assert_eq!(m.read32(GPIOA + 0x10).unwrap() & 3, state);
    }
    assert_eq!(m.read32(0x58000088).unwrap() & 1, 1);
    m.write32(GPIOA + 0x20, 0x10).unwrap(); // Disconnect PA0 from the timer.
    assert_eq!(m.read32(GPIOA + 0x10).unwrap() & 3, 1);
    m.write32(GPIOA + 0x20, 0x11).unwrap();
    m.write32(0x58024490, 1).unwrap(); // TIM2 reset releases its output.
    assert_eq!(m.read32(GPIOA + 0x10).unwrap() & 3, 1);
}

#[test]
fn tim2_compare_latches_both_pin_levels_and_freezes_them() {
    const TIM2: u32 = 0x40000000;
    const GPIOA: u32 = 0x58020000;
    let mut code = firmware();
    code[0x80..0x84].copy_from_slice(&[0x30, 0xbf, 0xfe, 0xe7]); // WFI; b .
    let mut m = Machine::from_binary(Board::Rev5, &code).unwrap();
    m.write32(0x580244e0, 1).unwrap();
    m.write32(0x580244e8, 1).unwrap();
    let moder = m.read32(GPIOA).unwrap();
    m.write32(GPIOA, (moder & !15) | 10).unwrap();
    m.write32(GPIOA + 0x20, 0x11).unwrap();
    for (offset, value) in [
        (0x28, 63),
        (0x2c, 9),
        (0x34, 3),
        (0x38, 6),
        (0x18, (4 << 4) | (5 << 12)),
        (0x20, 0x11),
        (0x14, 1),
        (0x18, (1 << 4) | (2 << 12)),
        (0, 1),
    ] {
        m.write32(TIM2 + offset, value).unwrap();
    }
    for (time, state) in [(2_000, 2), (3_000, 3), (6_000, 1), (11_000, 1)] {
        m.run_until(time, 500).unwrap();
        assert_eq!(m.read32(GPIOA + 0x10).unwrap() & 3, state);
    }

    m.write32(TIM2 + 0x18, 0).unwrap();
    m.run_until(19_000, 500).unwrap();
    assert_eq!(m.read32(GPIOA + 0x10).unwrap() & 3, 1);
    m.write32(TIM2 + 0x18, (2 << 4) | (1 << 12)).unwrap();
    for (time, state) in [(22_000, 1), (23_000, 0), (26_000, 2)] {
        m.run_until(time, 500).unwrap();
        assert_eq!(m.read32(GPIOA + 0x10).unwrap() & 3, state);
    }
    m.write32(TIM2 + 0x20, 0x33).unwrap();
    assert_eq!(m.read32(GPIOA + 0x10).unwrap() & 3, 1);
}

#[test]
fn tim2_captures_alternate_pin_edges_with_prescale_and_overcapture() {
    const TIM2: u32 = 0x40000000;
    const GPIOA: u32 = 0x58020000;
    let mut code = firmware();
    code[0x80..0x84].copy_from_slice(&[0x30, 0xbf, 0xfe, 0xe7]); // WFI; b .
    let mut m = Machine::from_binary(Board::Rev5, &code).unwrap();
    m.write32(0x580244e0, 1).unwrap(); // GPIOA clock.
    m.write32(0x580244e8, 1).unwrap(); // TIM2 clock.
    let moder = m.read32(GPIOA).unwrap();
    m.write32(GPIOA, (moder & !3) | 2).unwrap();
    for (offset, value) in [
        (0x28, 63),           // 1 MHz counter.
        (0x14, 1),            // Apply PSC.
        (0x10, 0),            // Clear initialization flags.
        (0x18, 5 | (2 << 8)), // CH1 captures every other TI1 edge. CH2 also uses TI1.
        (0x20, 1 | (3 << 4)), // CH1 rising and CH2 falling.
        (0, 1),
    ] {
        m.write32(TIM2 + offset, value).unwrap();
    }
    m.drive_pin(0, 0, true).unwrap(); // AF0 is disconnected from TIM2.
    m.drive_pin(0, 0, false).unwrap();
    assert_eq!(m.read32(TIM2 + 0x10).unwrap() & 6, 0);
    m.write32(GPIOA + 0x20, 1).unwrap(); // PA0 uses TIM2 AF1.

    for (time, level) in [
        (8_000, true),
        (10_000, false),
        (17_000, true),
        (24_000, false),
    ] {
        m.run_until(time, 500).unwrap();
        m.drive_pin(0, 0, level).unwrap();
    }
    let compare_flags = (1 << 1) | (1 << 2);
    let overcapture = 1 << 10;
    assert_eq!(
        m.read32(TIM2 + 0x10).unwrap() & (compare_flags | overcapture),
        compare_flags | overcapture
    );
    assert_eq!(m.read32(TIM2 + 0x34).unwrap(), 17);
    assert_eq!(m.read32(TIM2 + 0x38).unwrap(), 24);
    assert_eq!(
        m.read32(TIM2 + 0x10).unwrap() & (compare_flags | overcapture),
        overcapture
    );
    m.write32(TIM2 + 0x10, !overcapture).unwrap();
    assert_eq!(m.read32(TIM2 + 0x10).unwrap() & overcapture, 0);

    m.write32(GPIOA + 0xc, 1).unwrap(); // The pull-up takes over when PA0 opens.
    m.release_pin(0, 0).unwrap();
    assert_eq!(m.read32(GPIOA + 0x10).unwrap() & 1, 1);
    assert_eq!(m.read32(TIM2 + 0x10).unwrap() & (1 << 1), 0);
    m.drive_pin(0, 0, false).unwrap();
    m.run_until(30_000, 500).unwrap();
    m.release_pin(0, 0).unwrap();
    assert_eq!(m.read32(TIM2 + 0x34).unwrap(), 30);
}

#[test]
fn i2c_reload_keeps_a_single_carrier_write_and_busy_until_stop() {
    use std::{cell::RefCell, rc::Rc};
    use virtual_daisy::machine::{Carrier, Error};

    type Write = (u8, u8, Vec<u8>);
    struct Display(Rc<RefCell<Vec<Write>>>);
    impl Carrier for Display {
        fn i2c_write(&mut self, bus: u8, address: u8, bytes: &[u8]) -> Result<(), Error> {
            self.0.borrow_mut().push((bus, address, bytes.to_vec()));
            Ok(())
        }
    }

    const BASE: u32 = 0x40005400;
    const CR2: u32 = BASE + 4;
    const ISR: u32 = BASE + 0x18;
    const ICR: u32 = BASE + 0x1c;
    const TXDR: u32 = BASE + 0x28;
    const TXIS: u32 = 1 << 1;
    const STOPF: u32 = 1 << 5;
    const TC: u32 = 1 << 6;
    const TCR: u32 = 1 << 7;
    const BUSY: u32 = 1 << 15;
    const START: u32 = 1 << 13;
    const STOP: u32 = 1 << 14;
    const RELOAD: u32 = 1 << 24;
    const AUTOEND: u32 = 1 << 25;
    const FLAGS: u32 = TXIS | STOPF | TC | TCR | BUSY;

    let mut m = Machine::from_binary(Board::Rev5, &firmware()).unwrap();
    let writes = Rc::new(RefCell::new(Vec::new()));
    m.attach(Box::new(Display(writes.clone())));
    m.write32(0x580244e8, 1 << 21).unwrap();
    assert_eq!(m.read32(ISR).unwrap(), 1);
    m.write32(BASE, 1).unwrap();

    let payload: Vec<u8> = (0..=255).cycle().take(300).collect();
    m.write32(CR2, (0x3c << 1) | START | (255 << 16) | RELOAD | AUTOEND)
        .unwrap();
    for &byte in &payload[..255] {
        assert_eq!(m.read32(ISR).unwrap() & FLAGS, BUSY | TXIS);
        m.write32(TXDR, u32::from(byte)).unwrap();
    }
    assert!(writes.borrow().is_empty());
    assert_eq!(m.read32(ISR).unwrap() & FLAGS, BUSY | TCR);
    m.write32(CR2, 0).unwrap();
    assert_eq!(m.read32(ISR).unwrap() & FLAGS, BUSY | TCR);
    m.write32(CR2, 45 << 16).unwrap();
    for &byte in &payload[255..] {
        assert_eq!(m.read32(ISR).unwrap() & FLAGS, BUSY | TXIS);
        m.write32(TXDR, u32::from(byte)).unwrap();
    }
    assert_eq!(*writes.borrow(), vec![(1, 0x3c, payload)]);
    assert_eq!(m.read32(ISR).unwrap() & FLAGS, BUSY | TC);
    m.write32(ICR, TC | BUSY).unwrap();
    assert_eq!(m.read32(ISR).unwrap() & FLAGS, BUSY | TC);
    m.write32(CR2, STOP).unwrap();
    assert_eq!(m.read32(ISR).unwrap() & FLAGS, STOPF);
    assert_eq!(writes.borrow().len(), 1);

    m.write32(TXDR, 0xaa).unwrap(); // HAL can preload the first byte before START.
    assert_eq!(m.read32(ISR).unwrap() & 1, 0);
    m.write32(ICR, STOPF).unwrap();
    m.write32(CR2, (0x3d << 1) | START | (1 << 16) | AUTOEND)
        .unwrap();
    assert_eq!(m.read32(ISR).unwrap() & (FLAGS | 1), STOPF | 1);
    assert_eq!(writes.borrow()[1], (1, 0x3d, vec![0xaa]));
}

#[test]
fn i2c_carrier_reads_after_repeated_start_and_preserves_the_reload_boundary() {
    use std::{cell::RefCell, rc::Rc};
    use virtual_daisy::machine::{Carrier, Error};

    struct Sensor {
        cursor: u8,
        reads: Rc<RefCell<Vec<usize>>>,
    }
    impl Carrier for Sensor {
        fn i2c_write(&mut self, bus: u8, address: u8, bytes: &[u8]) -> Result<(), Error> {
            assert_eq!((bus, address), (1, 0x48));
            assert_eq!(bytes, &[0x10]);
            self.cursor = bytes[0];
            Ok(())
        }

        fn i2c_read(&mut self, bus: u8, address: u8, bytes: &mut [u8]) -> Result<(), Error> {
            assert_eq!((bus, address), (1, 0x48));
            self.reads.borrow_mut().push(bytes.len());
            for byte in bytes {
                *byte = self.cursor;
                self.cursor = self.cursor.wrapping_add(1);
            }
            Ok(())
        }
    }

    const BASE: u32 = 0x40005400;
    const CR2: u32 = BASE + 4;
    const ISR: u32 = BASE + 0x18;
    const RXDR: u32 = BASE + 0x24;
    const RXNE: u32 = 1 << 2;
    const STOPF: u32 = 1 << 5;
    const TC: u32 = 1 << 6;
    const TCR: u32 = 1 << 7;
    const BUSY: u32 = 1 << 15;
    const FLAGS: u32 = RXNE | STOPF | TC | TCR | BUSY;
    const START: u32 = 1 << 13;
    const RELOAD: u32 = 1 << 24;
    const AUTOEND: u32 = 1 << 25;
    const ADDRESS: u32 = 0x48 << 1;

    let mut m = Machine::from_binary(Board::Rev5, &firmware()).unwrap();
    let reads = Rc::new(RefCell::new(Vec::new()));
    m.attach(Box::new(Sensor {
        cursor: 0,
        reads: reads.clone(),
    }));
    m.write32(0x580244e8, 1 << 21).unwrap();
    m.write32(BASE, 1).unwrap();
    m.write32(CR2, ADDRESS | START | (1 << 16)).unwrap();
    m.write32(BASE + 0x28, 0x10).unwrap();
    assert_eq!(m.read32(ISR).unwrap() & FLAGS, BUSY | TC);
    m.write32(CR2, ADDRESS | START | (1 << 10) | (255 << 16) | RELOAD)
        .unwrap();
    for index in 0..254 {
        assert_eq!(m.read32(ISR).unwrap() & FLAGS, BUSY | RXNE);
        assert_eq!(m.read32(RXDR).unwrap(), (0x10 + index) & 255);
    }

    // The final byte from the first segment is still in RXDR at TCR.
    assert_eq!(m.read32(ISR).unwrap() & FLAGS, BUSY | RXNE | TCR);
    m.write32(CR2, (2 << 16) | AUTOEND).unwrap();
    assert_eq!(m.read32(RXDR).unwrap(), 0x0e);
    assert_eq!(m.read32(ISR).unwrap() & FLAGS, BUSY | RXNE);
    assert_eq!(m.read32(RXDR).unwrap(), 0x0f);
    assert_eq!(m.read32(ISR).unwrap() & FLAGS, STOPF | RXNE);
    assert_eq!(m.read32(RXDR).unwrap(), 0x10);
    assert_eq!(m.read32(ISR).unwrap() & FLAGS, STOPF);
    assert_eq!(*reads.borrow(), vec![255, 2]);
}

#[test]
fn i2c_address_nack_stops_the_bus_and_signals_the_event_irq() {
    use virtual_daisy::machine::{Carrier, Error};

    struct Device;
    impl Carrier for Device {
        fn i2c_ack(&mut self, bus: u8, address: u8, read: bool) -> bool {
            bus == 1 && address == 0x3c && !read
        }
        fn i2c_write(&mut self, bus: u8, address: u8, bytes: &[u8]) -> Result<(), Error> {
            assert_eq!((bus, address, bytes), (1, 0x3c, [0xae].as_slice()));
            Ok(())
        }
    }

    const I2C1: u32 = 0x40005400;
    const I2C2: u32 = 0x40005800;
    const START: u32 = 1 << 13;
    const ISR: u32 = 0x18;
    const ICR: u32 = 0x1c;
    const NACK: u32 = 1 << 4;
    const STOP: u32 = 1 << 5;
    const BUSY: u32 = 1 << 15;
    const TXIS: u32 = 1 << 1;
    const TC: u32 = 1 << 6;
    const I2C1_IRQ: u32 = 1 << 31;
    const I2C2_IRQ: u32 = 1 << (33 - 32);
    let mut m = Machine::from_binary(Board::Rev5, &firmware()).unwrap();
    m.attach(Box::new(Device));
    m.write32(0x580244e8, (1 << 21) | (1 << 22)).unwrap();
    m.write32(I2C1, 1 | NACK).unwrap(); // Enable peripheral and NACK IRQ only.
    m.write32(I2C2, 1 | STOP).unwrap(); // Enable peripheral and STOP IRQ only.
    m.write32(I2C1 + 4, START | (1 << 16) | (0x3c << 1))
        .unwrap();
    assert_eq!(m.read32(I2C1 + ISR).unwrap() & (BUSY | TXIS), BUSY | TXIS);
    m.write32(I2C1 + 0x28, 0xae).unwrap();
    assert_eq!(m.read32(I2C1 + ISR).unwrap() & (BUSY | TC), BUSY | TC);

    // The device rejects a repeated START in read direction.
    m.write32(I2C1 + 4, START | (1 << 16) | (1 << 10) | (0x3c << 1))
        .unwrap();
    let status = m.read32(I2C1 + ISR).unwrap();
    assert_eq!(
        status & (NACK | STOP | BUSY | TC | TXIS | (1 << 2)),
        NACK | STOP
    );
    m.write32(I2C2 + 4, START | (0x3c << 1)).unwrap(); // Unpopulated bus.
    assert_eq!(
        m.read32(I2C2 + ISR).unwrap() & (NACK | STOP | BUSY),
        NACK | STOP
    );
    m.step().unwrap();
    assert_eq!(m.read32(0xe000e200).unwrap(), I2C1_IRQ);
    assert_eq!(m.read32(0xe000e204).unwrap(), I2C2_IRQ);

    // Acknowledging the enabled source drops each IRQ while the other flag stays set.
    m.write32(I2C1 + ICR, NACK).unwrap();
    m.write32(I2C2 + ICR, STOP).unwrap();
    m.write32(0xe000e280, I2C1_IRQ).unwrap();
    m.write32(0xe000e284, I2C2_IRQ).unwrap();
    m.step().unwrap();
    assert_eq!(m.read32(0xe000e200).unwrap(), 0);
    assert_eq!(m.read32(0xe000e204).unwrap(), 0);
    assert_eq!(m.read32(I2C1 + ISR).unwrap() & (NACK | STOP), STOP);
    assert_eq!(m.read32(I2C2 + ISR).unwrap() & (NACK | STOP), NACK);
    m.write32(I2C1 + ICR, STOP).unwrap();
    m.write32(I2C1 + 4, START | (1 << 25) | (0x3c << 1))
        .unwrap();
    assert_eq!(m.read32(I2C1 + ISR).unwrap() & (NACK | STOP | BUSY), STOP);
}

#[test]
fn gpio_exti_uses_the_selected_port_and_preserves_grouped_pending_lines() {
    const EXTI: u32 = 0x58000000;
    const IMR: u32 = EXTI + 0x80;
    const PR: u32 = EXTI + 0x88;
    const SYSCFG: u32 = 0x58000400;
    const NVIC_PENDING: u32 = 0xe000e200;
    const LINE0: u32 = 1;
    const GROUP: u32 = (1 << 6) | (1 << 9);
    let mut m = Machine::from_binary(Board::Rev5, &firmware()).unwrap();
    m.write32(0x580244f4, 1 << 1).unwrap(); // SYSCFGEN
    m.write32(0x580244e0, 3).unwrap(); // GPIOA and GPIOB clocks.
    for moder in [0x58020000, 0x58020400] {
        let config = m.read32(moder).unwrap();
        m.write32(moder, config & !3).unwrap(); // Digital input.
    }
    m.write32(SYSCFG + 8, 1).unwrap(); // PB0
    m.write32(EXTI, LINE0).unwrap();
    m.drive_pin(1, 0, true).unwrap();
    assert_eq!(m.read32(PR).unwrap(), 0); // Masked edges do not set CPUPR.
    m.write32(IMR, LINE0 | GROUP | (1 << 10)).unwrap();
    m.drive_pin(0, 0, true).unwrap();
    m.drive_pin(1, 0, false).unwrap();
    assert_eq!(m.read32(PR).unwrap(), 0);
    m.drive_pin(1, 0, true).unwrap();
    m.step().unwrap();
    assert_eq!(m.read32(PR).unwrap(), LINE0);
    assert_eq!(m.read32(NVIC_PENDING).unwrap() & (1 << 6), 1 << 6);
    m.write32(EXTI, 0).unwrap(); // Changing sensitivity clears the line.
    assert_eq!(m.read32(PR).unwrap(), 0);
    m.write32(0xe000e280, 1 << 6).unwrap();

    m.write32(EXTI + 8, GROUP | (1 << 10)).unwrap();
    assert_eq!(m.read32(EXTI + 8).unwrap(), 0);
    m.step().unwrap();
    assert_eq!(m.read32(PR).unwrap(), GROUP | (1 << 10));
    assert_eq!(m.read32(NVIC_PENDING).unwrap(), 1 << 23);
    assert_eq!(m.read32(NVIC_PENDING + 4).unwrap(), 1 << (40 - 32));
    m.write32(PR, (1 << 6) | (1 << 10)).unwrap();
    m.write32(0xe000e280, 1 << 23).unwrap();
    m.write32(0xe000e284, 1 << (40 - 32)).unwrap();
    m.step().unwrap();
    assert_eq!(m.read32(PR).unwrap(), 1 << 9);
    assert_eq!(m.read32(NVIC_PENDING).unwrap(), 1 << 23);
    assert_eq!(m.read32(NVIC_PENDING + 4).unwrap(), 0);
    m.write32(PR, 1 << 9).unwrap();
    m.write32(0xe000e280, 1 << 23).unwrap();
    m.step().unwrap();
    assert_eq!(m.read32(NVIC_PENDING).unwrap(), 0);
    m.write32(EXTI + 4, LINE0).unwrap();
    m.drive_pin(1, 0, false).unwrap();
    assert_eq!(m.read32(PR).unwrap(), LINE0);
    m.write32(0x5802449c, 1 << 1).unwrap();
    m.write32(0x5802449c, 0).unwrap();
    assert_eq!(m.read32(SYSCFG + 8).unwrap(), 0);
}

#[test]
fn a_scheduled_carrier_edge_wakes_wfe_without_pending_an_interrupt() {
    use virtual_daisy::machine::Carrier;

    struct Contact(bool);
    impl Carrier for Contact {
        fn pins(&mut self, _outputs: &[u16; 11], now: u64) -> [(u16, u16); 11] {
            self.0 = now >= 1000;
            let mut pins = [(0, 0); 11];
            pins[0] = (1, u16::from(self.0));
            pins
        }
        fn next_event(&self) -> Option<u64> {
            (!self.0).then_some(1000)
        }
    }

    let mut code = firmware();
    // WFE; ldr r0, [pc, #12]; ldr r1, [pc, #12]; str r1, [r0]; b .
    code[0x80..0x8a].copy_from_slice(&[0x20, 0xbf, 3, 0x48, 3, 0x49, 1, 0x60, 0xfe, 0xe7]);
    let mut m = Machine::from_binary(Board::Rev5, &code).unwrap();
    m.attach(Box::new(Contact(false)));
    m.write32(0x580244e0, 1).unwrap();
    let moder = m.read32(0x58020000).unwrap();
    m.write32(0x58020000, moder & !3).unwrap();
    m.write32(0x58000000, 1).unwrap(); // PA0 rising.
    m.write32(0x58000084, 1).unwrap(); // Event only.
    m.run_until(900, 1000).unwrap();
    assert_eq!(m.read32(0x20000000).unwrap(), 0);
    m.run_until(2000, 1000).unwrap();
    assert_eq!(m.read32(0x20000000).unwrap(), 0x12345678);
    assert_eq!(m.read32(0x58000088).unwrap(), 0);
    assert_eq!(m.read32(0xe000e200).unwrap(), 0);
}

#[test]
fn adc_results_preserve_fifo_order_and_signal_overrun_on_the_shared_irq() {
    use virtual_daisy::machine::{Carrier, Error};

    struct Input;
    impl Carrier for Input {
        fn adc_input(
            &mut self,
            _adc: u8,
            channel: u8,
            _outputs: &[u16; 11],
            _now: u64,
        ) -> Result<u32, Error> {
            Ok(u32::from(channel) * 110_000)
        }
    }

    const ADC1: u32 = 0x40022000;
    const ADC2: u32 = ADC1 + 0x100;
    const EOC: u32 = 1 << 2;
    const EOS: u32 = 1 << 3;
    const OVR: u32 = 1 << 4;
    const IRQ: u32 = 1 << 18;
    const POWER: u32 = 1 << 28;
    fn convert(m: &mut Machine, base: u32, channel: u32) {
        m.write32(base + 0x30, channel << 6).unwrap();
        m.write32(base + 8, POWER | 1 | (1 << 2)).unwrap();
        m.run_until(m.time_ns() + 500, 50_000).unwrap();
    }
    let expected = |channel: u32| channel * 65535 / 30;
    let mut m = Machine::from_binary(Board::Rev5, &firmware()).unwrap();
    m.attach(Box::new(Input));
    m.write32(0x580244d8, 1 << 5).unwrap();
    m.write32(0x40022308, 1 << 16).unwrap(); // CKMODE=adc_sclk/1.
    for base in [ADC1, ADC2] {
        m.write32(base + 8, POWER).unwrap();
        m.write32(base + 8, POWER | 1).unwrap();
        m.write32(base + 4, OVR).unwrap();
    }

    for channel in 1..=9 {
        convert(&mut m, ADC1, channel);
    }
    m.step().unwrap();
    assert_eq!(m.read32(0xe000e200).unwrap() & IRQ, IRQ);
    assert_eq!(m.read32(ADC1).unwrap() & (EOC | EOS | OVR), EOC | EOS | OVR);
    assert_eq!(m.read32(ADC1 + 0x40).unwrap(), expected(1));
    assert_eq!(m.read32(ADC1).unwrap() & (EOC | EOS | OVR), EOS | OVR);
    convert(&mut m, ADC1, 10); // Preserve mode discards until software acknowledges OVR.
    m.write32(ADC1, OVR).unwrap();
    m.step().unwrap();
    m.write32(0xe000e280, IRQ).unwrap();
    m.step().unwrap();
    assert_eq!(m.read32(0xe000e200).unwrap() & IRQ, 0);
    convert(&mut m, ADC1, 11);
    for channel in (2..=8).chain([11]) {
        assert_eq!(m.read32(ADC1 + 0x40).unwrap(), expected(channel));
    }
    assert_eq!(m.read32(ADC1).unwrap() & (EOC | EOS | OVR), EOS);

    m.write32(ADC2 + 0xc, 1 << 12).unwrap(); // OVRMOD, overwrite unread data.
    convert(&mut m, ADC2, 12);
    convert(&mut m, ADC2, 13);
    m.step().unwrap();
    assert_eq!(m.read32(0xe000e200).unwrap() & IRQ, IRQ);
    assert_eq!(m.read32(ADC2 + 0x40).unwrap(), expected(13));
    assert_eq!(m.read32(ADC2).unwrap() & (EOC | EOS | OVR), EOS | OVR);
    convert(&mut m, ADC2, 14);
    assert_eq!(m.read32(ADC2 + 0x40).unwrap(), expected(14));

    convert(&mut m, ADC1, 15);
    m.write32(0x58024480, 1 << 5).unwrap();
    m.write32(0x58024480, 0).unwrap();
    for base in [ADC1, ADC2] {
        assert_eq!(m.read32(base).unwrap(), 0);
        assert_eq!(m.read32(base + 0x40).unwrap(), 0);
    }
}

#[test]
fn adc_scan_samples_all_regular_ranks_and_ends_only_after_the_last_result() {
    use std::{cell::RefCell, rc::Rc};
    use virtual_daisy::machine::{Carrier, Error};

    type Samples = Rc<RefCell<Vec<(u8, u64)>>>;
    struct Sensor(Samples);
    impl Carrier for Sensor {
        fn adc_input(
            &mut self,
            adc: u8,
            channel: u8,
            _outputs: &[u16; 11],
            now: u64,
        ) -> Result<u32, Error> {
            assert_eq!(adc, 2);
            self.0.borrow_mut().push((channel, now));
            Ok(u32::from(channel) * 110_000)
        }
    }

    const ADC2: u32 = 0x40022100;
    const CR: u32 = ADC2 + 8;
    const POWER: u32 = (1 << 28) | 1;
    const ADSTART: u32 = 1 << 2;
    const EOC: u32 = 1 << 2;
    const EOS: u32 = 1 << 3;
    const OVR: u32 = 1 << 4;
    let mut m = Machine::from_binary(Board::Rev5, &firmware()).unwrap();
    let samples = Samples::default();
    m.attach(Box::new(Sensor(samples.clone())));
    m.write32(0x580244d8, 1 << 5).unwrap();
    m.write32(0x58024458, 2 << 16).unwrap(); // ADCSEL=per_ck=64 MHz.
    m.write32(0x40022308, 1 << 18).unwrap(); // PRESC=/2, rev V also divides by two.
    m.write32(ADC2 + 0xc, 1 << 2).unwrap(); // 14-bit.
    m.write32(ADC2 + 0x18, 1 << 27).unwrap(); // Channel 19 uses 2.5 sample clocks.
    m.write32(
        ADC2 + 0x30,
        15 | (1 << 6) | (5 << 12) | (3 << 18) | (7 << 24),
    )
    .unwrap();
    m.write32(
        ADC2 + 0x34,
        9 | (11 << 6) | (13 << 12) | (15 << 18) | (17 << 24),
    )
    .unwrap();
    m.write32(
        ADC2 + 0x38,
        16 | (14 << 6) | (12 << 12) | (10 << 18) | (8 << 24),
    )
    .unwrap();
    m.write32(ADC2 + 0x3c, 6 | (19 << 6)).unwrap();
    m.write32(CR, POWER).unwrap();
    let start = m.time_ns();
    m.write32(CR, POWER | ADSTART).unwrap();

    let channels = [1, 5, 3, 7, 9, 11, 13, 15, 17, 16, 14, 12, 10, 8, 6, 19];
    for (index, channel) in channels.into_iter().enumerate() {
        let last = index == 15;
        let end = ((index as u64 + 1) * 1125 + if last { 125 } else { 0 }).div_ceil(2);
        m.run_until(start + end + 40, 50_000).unwrap();
        let flags = if last { EOC | EOS } else { EOC };
        assert_eq!(m.read32(ADC2).unwrap() & (EOC | EOS | OVR), flags);
        assert_eq!(
            m.read32(CR).unwrap() & ADSTART,
            if last { 0 } else { ADSTART }
        );
        assert_eq!(
            m.read32(ADC2 + 0x40).unwrap(),
            u32::from(channel) * 16_383 / 30
        );
    }
    let mut expected: Vec<_> = channels[..15]
        .iter()
        .enumerate()
        .map(|(index, &channel)| (channel, start + (index as u64 * 2250 + 375).div_ceil(4)))
        .collect();
    expected.push((19, start + 8_594));
    assert_eq!(*samples.borrow(), expected);
}

#[test]
fn adc_immediate_timing_completes_on_the_trigger_write() {
    use virtual_daisy::machine::AdcTiming;

    const ADC1: u32 = 0x40022000;
    const CONTROL: u32 = ADC1 + 8;
    const POWER: u32 = (1 << 28) | 1;
    const ADSTART: u32 = 1 << 2;
    const STATUS: u32 = (1 << 1) | (1 << 2) | (1 << 3); // EOSMP, EOC, EOS
    let mut m = Machine::from_binary(Board::Rev5, &firmware()).unwrap();
    m.set_adc_timing(AdcTiming::Immediate).unwrap();
    m.write32(0x580244d8, 1 << 5).unwrap();
    m.write32(0x58024458, 2 << 16).unwrap();
    m.write32(ADC1 + 0x14, 7).unwrap(); // Longest sample window.
    m.write32(CONTROL, POWER).unwrap();
    let start = m.time_ns();
    m.write32(CONTROL, POWER | ADSTART).unwrap();
    assert_eq!(m.time_ns(), start);
    assert_eq!(m.read32(CONTROL).unwrap() & ADSTART, 0);
    assert_eq!(m.read32(ADC1).unwrap() & STATUS, STATUS);
    assert_eq!(m.read32(ADC1 + 0x40).unwrap(), 0);
    m.step().unwrap();
    assert!(m.set_adc_timing(AdcTiming::Modeled).is_err());
}

#[test]
fn adc_software_conversion_samples_before_completing() {
    use std::{cell::RefCell, rc::Rc};
    use virtual_daisy::machine::{Carrier, Error};

    type Samples = Rc<RefCell<Vec<(u8, u8, u64)>>>;
    struct Sensor(Samples);
    impl Carrier for Sensor {
        fn adc_input(
            &mut self,
            adc: u8,
            channel: u8,
            _outputs: &[u16; 11],
            now: u64,
        ) -> Result<u32, Error> {
            self.0.borrow_mut().push((adc, channel, now));
            Ok(1_650_000)
        }
    }

    const ADC1: u32 = 0x40022000;
    const CONTROL: u32 = ADC1 + 8;
    const POWER: u32 = (1 << 28) | 1;
    const ADSTART: u32 = 1 << 2;
    const EOSMP: u32 = 1 << 1;
    const EOC: u32 = 1 << 2;
    const EOS: u32 = 1 << 3;
    let mut m = Machine::from_binary(Board::Rev5, &firmware()).unwrap();
    let samples = Samples::default();
    m.attach(Box::new(Sensor(samples.clone())));
    m.write32(0x580244d8, 1 << 5).unwrap();
    m.write32(0x58024458, 2 << 16).unwrap(); // ADCSEL=per_ck=64 MHz.
    m.write32(0x40022308, 1 << 18).unwrap(); // PRESC=/2, and rev V applies another /2.
    m.write32(ADC1 + 0xc, 1 << 2).unwrap(); // 14-bit conversion.
    m.write32(ADC1 + 0x14, 1 << 15).unwrap(); // Channel 5, 2.5 sample clocks.
    m.write32(ADC1 + 0x30, 5 << 6).unwrap();
    m.write32(CONTROL, POWER).unwrap();
    let start = m.time_ns();
    m.write32(CONTROL, POWER | ADSTART).unwrap();
    assert!(samples.borrow().is_empty());
    assert_eq!(m.read32(CONTROL).unwrap() & ADSTART, ADSTART);

    m.run_until(start + 300, 50_000).unwrap();
    assert_eq!(*samples.borrow(), vec![(1, 5, start + 157)]);
    assert_eq!(m.read32(ADC1).unwrap() & (EOSMP | EOC | EOS), EOSMP);
    assert_eq!(m.read32(CONTROL).unwrap() & ADSTART, ADSTART);
    m.run_until(start + 625, 50_000).unwrap(); // (2.5 + 7.5) / 16 MHz.
    m.step().unwrap();
    assert_eq!(m.read32(CONTROL).unwrap() & ADSTART, 0);
    assert_eq!(m.read32(ADC1 + 0x40).unwrap(), 8191);
    assert_eq!(m.read32(ADC1).unwrap() & (EOSMP | EOC | EOS), EOSMP | EOS);

    m.write32(ADC1, EOSMP | EOS).unwrap();
    m.write32(CONTROL, POWER | ADSTART).unwrap();
    m.write32(CONTROL, POWER | (1 << 4)).unwrap(); // ADSTP.
    m.run_until(m.time_ns() + 1000, 50_000).unwrap();
    assert_eq!(samples.borrow().len(), 1);
    assert_eq!(m.read32(CONTROL).unwrap() & (ADSTART | (1 << 4)), 0);
    assert_eq!(m.read32(ADC1).unwrap() & (EOSMP | EOC | EOS), 0);
}

#[test]
fn serial_completion_acknowledges_irq_and_flushes_only_buffered_data() {
    const BASE: u32 = 0x40011000;
    const RQR: u32 = BASE + 0x18;
    const ISR: u32 = BASE + 0x1c;
    const ICR: u32 = BASE + 0x20;
    const RDR: u32 = BASE + 0x24;
    const TDR: u32 = BASE + 0x28;
    const RXFNE: u32 = 1 << 5;
    const TC: u32 = 1 << 6;
    const TXFE: u32 = 1 << 23;
    const IRQ: u32 = 1 << (37 - 32);

    let mut m = Machine::from_binary(Board::Rev5, &firmware()).unwrap();
    m.write32(0x580244f0, 1 << 4).unwrap();
    m.write32(BASE + 0xc, 2048).unwrap();
    m.write32(BASE, (1 << 29) | TC | 13).unwrap();
    m.step().unwrap();
    assert_eq!(m.read32(ISR).unwrap() & (TC | TXFE), TC | TXFE);
    assert_eq!(m.read32(0xe000e204).unwrap() & IRQ, IRQ);

    m.write32(ICR, TC).unwrap();
    m.step().unwrap();
    m.write32(0xe000e284, IRQ).unwrap();
    m.step().unwrap();
    assert_eq!(m.read32(ISR).unwrap() & TC, 0);
    assert_eq!(m.read32(0xe000e204).unwrap() & IRQ, 0);

    let tx_start = m.time_ns();
    for byte in [0x90, 0x45, 0x60] {
        m.write32(TDR, byte).unwrap();
    }
    assert_eq!(m.read32(ISR).unwrap() & (TC | TXFE), 0);
    m.write32(RQR, 1 << 4).unwrap();
    assert_eq!(m.read32(RQR).unwrap(), 0);
    assert_eq!(m.read32(ISR).unwrap() & (TC | TXFE), TXFE);
    m.run_until(tx_start + 320_000, 500_000).unwrap();
    m.step().unwrap();
    assert_eq!(m.take_serial(), vec![(tx_start + 320_000, 0x90)]);
    assert_eq!(m.read32(ISR).unwrap() & (TC | TXFE), TC | TXFE);
    assert_eq!(m.read32(0xe000e204).unwrap() & IRQ, IRQ);

    let rx_start = m.time_ns();
    m.receive_serial(&[1, 2, 3]).unwrap();
    m.run_until(rx_start + 640_000, 500_000).unwrap();
    assert_eq!(m.read32(ISR).unwrap() & RXFNE, RXFNE);
    m.write32(RQR, 1 << 3).unwrap();
    assert_eq!(m.read32(ISR).unwrap() & RXFNE, 0);
    m.run_until(rx_start + 960_000, 500_000).unwrap();
    assert_eq!(m.read32(RDR).unwrap(), 3);
    assert_eq!(m.read32(ISR).unwrap() & RXFNE, 0);
    assert!(m.take_serial().is_empty());
}

#[test]
fn serial_clock_selection_paces_tx_and_rx_independently_of_apb2() {
    const USART1: u32 = 0x40011000;
    const RCC: u32 = 0x58024400;
    const RXNE: u32 = 1 << 5;
    let mut m = Machine::from_binary(Board::Rev5, &firmware()).unwrap();
    m.write32(RCC + 0x1c, 4 << 8).unwrap(); // PCLK2 = HCLK / 2.
    m.write32(RCC + 0xf0, 1 << 4).unwrap(); // USART1 enable.
    m.write32(USART1 + 0xc, 2048).unwrap();
    m.write32(USART1, 13).unwrap(); // UE, RE and TE.

    for (source, frame_ns) in [(3 << 3, 320_000), (0, 640_000)] {
        m.write32(RCC + 0x54, source).unwrap();
        let start = m.time_ns();
        m.write32(USART1 + 0x28, 0x90).unwrap();
        m.receive_serial(&[0x45]).unwrap();
        m.run_until(start + frame_ns - 1000, 500_000).unwrap();
        assert!(m.take_serial().is_empty());
        assert_eq!(m.read32(USART1 + 0x1c).unwrap() & RXNE, 0);
        m.run_until(start + frame_ns, 500_000).unwrap();
        m.step().unwrap();
        assert_eq!(m.take_serial(), vec![(start + frame_ns, 0x90)]);
        assert_eq!(m.read32(USART1 + 0x24).unwrap(), 0x45);
    }
}

#[test]
fn serial_frames_are_baud_paced_and_rx_overrun_does_not_invent_bytes() {
    let mut m = Machine::from_binary(Board::Rev5, &firmware()).unwrap();
    m.write32(0x580244f0, 1 << 4).unwrap();
    m.write32(0x4001100c, 2048).unwrap(); // 64 MHz / 2048 = 31,250 baud.
    m.write32(0x40011000, 13 | (1 << 5)).unwrap();
    m.write32(0x40011028, 0x90).unwrap();
    m.run_until(319_000, 100_000).unwrap();
    assert!(m.take_serial().is_empty());
    m.run_until(321_000, 100_000).unwrap();
    assert_eq!(m.take_serial(), vec![(320_000, 0x90)]);
    m.receive_serial(&[0x12, 0x34]).unwrap();
    m.run_until(962_000, 100_000).unwrap();
    assert_eq!(m.read32(0x4001101c).unwrap() & 0x28, 0x28);
    assert_eq!(m.read32(0x40011024).unwrap(), 0x12);
    m.write32(0x40011020, 8).unwrap();
    assert_eq!(m.read32(0x4001101c).unwrap() & 0x28, 0);
}

#[test]
fn actual_arm_byte_and_halfword_uart_accesses_consume_and_transmit_one_character() {
    let mut code = vec![0; 0xac];
    code[..4].copy_from_slice(&0x20010000_u32.to_le_bytes());
    code[4..8].copy_from_slice(&0x08000081_u32.to_le_bytes());
    // Wait for the test's ready flag, then LDRB/LDRH RDR and STRB/STRH TDR.
    for (i, instruction) in [
        0x4d08_u16, 0x68ee, 0x2e00, 0xd0fc, 0x4805, 0x7801, 0x6029, 0x8802, 0x606a, 0x4b05, 0x7019,
        0x801a, 0x245a, 0x60ac, 0xe7fe,
    ]
    .iter()
    .enumerate()
    {
        code[0x80 + i * 2..0x82 + i * 2].copy_from_slice(&instruction.to_le_bytes());
    }
    for (at, value) in [
        (0xa0, 0x40011024_u32),
        (0xa4, 0x20000000),
        (0xa8, 0x40011028),
    ] {
        code[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    let mut m = Machine::from_binary(Board::Rev5, &code).unwrap();
    m.write32(0x580244f0, 1 << 4).unwrap();
    m.write32(0x4001100c, 2048).unwrap();
    m.write32(0x40011000, 13 | (1 << 29)).unwrap();
    m.receive_serial(&[0x90, 0x45]).unwrap();
    m.run_until(641_000, 200_000).unwrap();
    m.write32(0x2000000c, 1).unwrap();
    m.run_until(1_300_000, 200_000).unwrap();
    assert_eq!(m.read32(0x20000000).unwrap(), 0x90);
    assert_eq!(m.read32(0x20000004).unwrap(), 0x45);
    assert_eq!(m.read32(0x20000008).unwrap(), 0x5a);
    let serial = m.take_serial();
    assert_eq!(
        serial.iter().map(|(_, b)| *b).collect::<Vec<_>>(),
        [0x90, 0x45]
    );
    assert_eq!(serial[1].0 - serial[0].0, 320_000);
    assert_eq!(m.read32(0x4001101c).unwrap() & 0x28, 0);
    assert_eq!(m.read32(0xe000ed28).unwrap(), 0);
}

#[test]
fn systick_uses_the_selected_reference_clock_and_clear_on_read_flag() {
    for (source, flag) in [(0, 0), (4, 1 << 16)] {
        let mut m = Machine::from_binary(Board::Rev5, &firmware()).unwrap();
        m.write32(0xe000e014, 9).unwrap();
        m.write32(0xe000e018, 0).unwrap();
        m.write32(0xe000e010, source | 1).unwrap();
        m.run_until(1000, 3000).unwrap();
        assert_eq!(m.read32(0xe000e010).unwrap() & (1 << 16), flag);
        assert_eq!(m.read32(0xe000e010).unwrap() & (1 << 16), 0);
    }
}

#[test]
fn h750_priorities_and_icsr_pending_fields_follow_the_st_register_contract() {
    let mut m = Machine::from_binary(Board::Rev5, &firmware()).unwrap();
    m.write32(0xe000e400, 0x12345678).unwrap();
    assert_eq!(m.read32(0xe000e400).unwrap(), 0x10305070);
    m.pend_interrupt(0).unwrap();
    assert_ne!(m.read32(0xe000ed04).unwrap() & (1 << 22), 0);
    m.write32(0xe000e100, 1).unwrap();
    assert_eq!(m.read32(0xe000ed04).unwrap() & 0x1ff800, 0x10800);
    for bank in [5, 15] {
        m.write32(0xe000e100 + bank * 4, u32::MAX).unwrap();
        m.write32(0xe000e200 + bank * 4, u32::MAX).unwrap();
        assert_eq!(m.read32(0xe000e100 + bank * 4).unwrap(), 0);
        assert_eq!(m.read32(0xe000e200 + bank * 4).unwrap(), 0);
    }
}

#[test]
fn guest_sysreset_reboots_the_cpu_and_keeps_ram_and_external_flash() {
    let mut code = vec![0; 0xac];
    code[..4].copy_from_slice(&0x20010000u32.to_le_bytes());
    code[4..8].copy_from_slice(&0x08000081u32.to_le_bytes());
    code[0x80..0x94].copy_from_slice(&[
        7, 0x48, 1, 0x68, 1, 0x31, 1, 0x60, 1, 0x29, 2, 0xd1, 5, 0x48, 6, 0x49, 1, 0x60, 0xfe, 0xe7,
    ]);
    for (offset, value) in [
        (0xa0, 0x20000000u32),
        (0xa4, 0xe000ed0c),
        (0xa8, 0x05fa0004),
    ] {
        code[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    let mut m = Machine::from_binary(Board::Rev5, &code).unwrap();
    let mut chip = virtual_daisy::nor::NorFlash::default();
    chip.transact(6, 0, &[], 0, false).unwrap();
    chip.transact(2, 0, &[0xa5], 0, false).unwrap();
    chip.advance_time(1_000_000).unwrap();
    let flash = chip.nonvolatile_image();
    m.restore_nonvolatile_image(&flash).unwrap();
    m.write32(0xe000ed0c, 0x12340004).unwrap(); // Wrong key has no effect.
    m.write32(0xe000ed0c, 0x05fa0500).unwrap(); // Priority grouping, no reset.
    assert_eq!(m.read32(0xe000ed0c).unwrap(), 0xfa050500);
    m.run_until(10_000, 5000).unwrap();
    assert_eq!(m.resets(), 1);
    assert_eq!(m.read32(0x20000000).unwrap(), 2);
    assert_eq!(m.read32(0xe000ed0c).unwrap(), 0xfa050000);
    assert_eq!(m.nonvolatile_image(), flash);
    assert!(m.restore_nonvolatile_image(&flash).is_err());
}

fn codec_register(m: &mut Machine, register: u32, value: u32) {
    m.write32(0x580244e8, 1 << 22).unwrap();
    m.write32(0x40005800, 1).unwrap();
    m.write32(0x40005804, (0x1a << 1) | (2 << 16) | (1 << 25) | (1 << 13))
        .unwrap();
    m.write32(0x40005828, (register << 1) | ((value >> 8) & 1))
        .unwrap();
    m.write32(0x40005828, value & 255).unwrap();
}

#[test]
fn physical_codec_profiles_preserve_stereo_and_clock_frames() {
    for board in Board::ALL {
        let mut m = Machine::from_binary(board, &firmware()).unwrap();
        if board == Board::Rev5 {
            for (reg, value) in [
                (0, 23),
                (1, 23),
                (4, 0x12),
                (5, 0),
                (6, 0x42),
                (7, 9 | (1 << 5)),
                (8, 0),
                (9, 1),
            ] {
                codec_register(&mut m, reg, value);
            }
        } else if board == Board::Rev4 {
            m.write32(0x580244e0, 1 << 1).unwrap();
            m.write32(0x58020400, 1 << 22).unwrap();
            m.write32(0x58020418, 1 << 11).unwrap();
        }
        m.write32(0x580244f0, 1 << 22).unwrap();
        m.write32(0x58024450, 4).unwrap();
        let rx = board.rx_channel();
        for channel in 0..2 {
            let base = 0x40015800 + channel * 32;
            m.write32(base + 0xc, 63 | (31 << 8) | (1 << 16) | (1 << 18))
                .unwrap();
            m.write32(base + 0x10, 0x30180).unwrap();
            m.write32(
                base + 4,
                (4 << 20)
                    | (6 << 5)
                    | (channel << 1)
                    | u32::from(channel == rx)
                    | if channel == 1 { 1 << 10 } else { 0 },
            )
            .unwrap();
        }
        let tx = 0x40015820 + (1 - rx) * 32;
        m.write32(tx, 0x00100000).unwrap();
        m.write32(tx, 0x00e00000).unwrap();
        m.input(&[[0.5, -0.75]]).unwrap();
        for channel in [1, 0] {
            let cr = 0x40015804 + channel * 32;
            let value = m.read32(cr).unwrap();
            m.write32(cr, value | (1 << 16)).unwrap();
        }
        m.run_until(16_000, 5000).unwrap();
        assert_eq!(m.sample_rate().unwrap().hz(), 62_500.0);
        assert_eq!(
            m.take_audio(),
            if board == Board::Rev5 {
                vec![[-0.25, 0.125]]
            } else {
                vec![[0.125, -0.25]]
            }
        );
        let dr = 0x40015820 + rx * 32;
        assert_eq!(m.read32(dr).unwrap(), 0x00400000);
        assert_eq!(m.read32(dr).unwrap(), 0xffa00000);
    }
}

#[test]
fn sai_reset_keeps_undrained_audio_and_fifo_error_history() {
    let mut m = Machine::from_binary(Board::Rev7, &firmware()).unwrap();
    assert_eq!(m.audio_frame_span_ns(), None);
    m.write32(0x580244f0, 1 << 22).unwrap();
    m.write32(0x58024450, 4).unwrap();
    m.write32(0x4001580c, 63).unwrap();
    m.write32(0x40015820, 0x00100000).unwrap();
    m.write32(0x40015820, 0x00e00000).unwrap();
    m.write32(0x40015804, (4 << 20) | (6 << 5) | (1 << 16))
        .unwrap();
    m.run_until(32_000, 5000).unwrap();
    assert_eq!(m.read32(0x40015818).unwrap() & 1, 1);
    m.write32(0x4001581c, 1).unwrap();
    assert_eq!(m.read32(0x40015818).unwrap() & 1, 0);
    m.write32(0x58024498, 1 << 22).unwrap(); // RCC APB2 reset, SAI1 only.
    assert_eq!(m.take_audio(), [[0.125, -0.25], [0., 0.]]);
    assert!(m.take_audio().is_empty());
    let stats = m.audio_capture_stats();
    assert_eq!(stats.first_rate.unwrap().hz(), 62_500.);
    assert_eq!((stats.frames, stats.underruns, stats.overruns), (2, 1, 0));
    assert!(!stats.mixed_sample_rates);
    assert_eq!(m.audio_frame_span_ns(), Some((16_000, 32_000)));
}

#[test]
fn capture_history_remembers_a_transient_change_of_frame_rate() {
    let mut m = Machine::from_binary(Board::Rev7, &firmware()).unwrap();
    m.write32(0x580244f0, 1 << 22).unwrap();
    m.write32(0x58024450, 4).unwrap();
    m.write32(0x4001580c, 63).unwrap();
    for (divider, end) in [(4, 16_000), (5, 36_000), (4, 52_000)] {
        m.write32(0x40015804, 6 << 5).unwrap();
        m.write32(0x40015820, 0).unwrap();
        m.write32(0x40015820, 0).unwrap();
        m.write32(0x40015804, (divider << 20) | (6 << 5) | (1 << 16))
            .unwrap();
        m.run_until(end, 5000).unwrap();
    }
    let stats = m.audio_capture_stats();
    assert_eq!(stats.first_rate, m.sample_rate());
    assert_eq!(stats.frames, 3);
    assert!(stats.mixed_sample_rates);
}

#[test]
fn a_stalled_thumb32_flash_fetch_does_not_restart_its_first_half_forever() {
    let mut bytes = firmware();
    // BL to the existing marker-writing sequence; the return is never taken.
    bytes[0x80..0x84].copy_from_slice(&[0x00, 0xf0, 0x0e, 0xf8]);
    bytes.resize(0xb8, 0);
    bytes[0xa0..0xa8].copy_from_slice(&[3, 0x48, 4, 0x49, 1, 0x60, 0xfe, 0xe7]);
    bytes[0xb0..0xb4].copy_from_slice(&0x20000000u32.to_le_bytes());
    bytes[0xb4..0xb8].copy_from_slice(&0x12345678u32.to_le_bytes());
    let mut m = Machine::from_binary(Board::Rev5, &bytes).unwrap();
    m.run_until(10_000, 2000).unwrap();
    assert_eq!(m.read32(0x20000000).unwrap(), 0x12345678);
}
