//! Small Thumb program run by the actual emulated M7, independently of the ELF.
//! Generates code, records return values, and performs documented cache maintenance.
pub fn image() -> Vec<u8> {
    let mut code = Vec::<u16>::new();
    let mut literals = Vec::<(usize, u16, u32)>::new();
    fn load(code: &mut Vec<u16>, literals: &mut Vec<(usize, u16, u32)>, reg: u16, value: u32) {
        literals.push((code.len(), reg, value));
        code.push(0);
    }
    fn result(code: &mut Vec<u16>, word: u16) {
        code.extend([0x47a0, 0x6028 | (word << 6)]);
    } // blx r4; str r0,[r5,#word*4].
    fn maintain(code: &mut Vec<u16>, literals: &mut Vec<(usize, u16, u32)>, address: u32) {
        load(code, literals, 6, address);
        code.extend([0x6034, 0xf3bf, 0x8f4f, 0xf3bf, 0x8f6f]); // str r4,[r6]; dsb; isb.
    }
    load(&mut code, &mut literals, 4, 0x24040001); // BLX target with Thumb bit.
    load(&mut code, &mut literals, 5, 0x2001e000);
    result(&mut code, 0);
    load(&mut code, &mut literals, 1, 0x47702002);
    // Align r4 for data access while preserving the BLX target in r7.
    code.extend([0x4627, 0x3c01, 0x6021, 0x6823, 0x606b, 0x3401]);
    result(&mut code, 2);
    // Maintenance ignores low address bits; r4 is the Thumb pointer.
    maintain(&mut code, &mut literals, 0xe000ef58);
    result(&mut code, 3);
    maintain(&mut code, &mut literals, 0xe000ef64);
    result(&mut code, 4);
    maintain(&mut code, &mut literals, 0xe000ef58);
    result(&mut code, 5);
    code.extend([0x2042, 0x61a8]); // Phase-one sentinel at results+24.
    code.extend([0x6be8, 0x2800, 0xd0fc]); // Poll DTCM mailbox at results+60.
    result(&mut code, 7); // DMA changed RAM: I-cache must still return 2.
                          // Two other lines in the same two-way set, one flash and one RAM.
                          // This exercises the declared deterministic replacement policy, not a claim
                          // that silicon chooses the same victim sequence.
    load(&mut code, &mut literals, 4, 0x0801e001);
    result(&mut code, 8);
    load(&mut code, &mut literals, 4, 0x24042001);
    result(&mut code, 9);
    load(&mut code, &mut literals, 4, 0x24040001);
    result(&mut code, 10); // The old translated block must refetch and return 3.
    maintain(&mut code, &mut literals, 0xe000ef50);
    result(&mut code, 11);
    load(&mut code, &mut literals, 6, 0x51043100);
    code.extend([0x200f, 0x6030, 0x6830, 0x6368]); // CPU read QoS -> results+52.
    load(&mut code, &mut literals, 6, 0x51043108);
    code.extend([0x2001, 0x6030, 0x6830, 0x63a8]); // Read issue override -> results+56.
    code.extend([0x2043, 0x6328, 0xe7fe]); // Final sentinel at results+48.
    if !code.len().is_multiple_of(2) {
        code.push(0xbf00);
    }
    for (index, reg, value) in literals {
        let offset = (code.len() * 2) - ((index * 2 + 4) & !3);
        assert!(offset.is_multiple_of(4) && offset <= 1020);
        code[index] = 0x4800 | (reg << 8) | (offset as u16 / 4);
        code.extend([value as u16, (value >> 16) as u16]);
    }
    code.into_iter().flat_map(u16::to_le_bytes).collect()
}

/// Runs from ITCM while the only user-flash sector is erased/programmed.
pub fn flash_image() -> Vec<u8> {
    let mut code = Vec::<u16>::new();
    let mut literals = Vec::<(usize, u16, u32)>::new();
    fn load(code: &mut Vec<u16>, literals: &mut Vec<(usize, u16, u32)>, reg: u16, value: u32) {
        literals.push((code.len(), reg, value));
        code.push(0);
    }
    fn record(code: &mut Vec<u16>, word: u16) {
        code.push(0x6028 | (word << 6));
    }
    load(&mut code, &mut literals, 5, 0x2001d000);
    load(&mut code, &mut literals, 4, 0x0801e001);
    code.push(0x47a0);
    record(&mut code, 0);
    load(&mut code, &mut literals, 6, 0x52002000);
    load(&mut code, &mut literals, 1, 0x45670123);
    code.push(0x6071);
    load(&mut code, &mut literals, 1, 0xcdef89ab);
    code.push(0x6071);
    code.extend([0x2111, 0x6031]); // ACR: HSI64MHz/VOS3 scenario, LATENCY1/WRHIGHFREQ1.
    code.extend([0x21b4, 0x60f1, 0x6930]);
    record(&mut code, 1); // SER0, x64, START; SR.
    load(&mut code, &mut literals, 7, 0x0801e000);
    code.push(0x6838);
    record(&mut code, 2); // Must stall until erase completes.
    code.push(0x6930);
    record(&mut code, 3);
    load(&mut code, &mut literals, 1, 1 << 16);
    code.push(0x6171); // CCR EOP W1C.
    code.extend([0x2132, 0x60f1]);
    load(&mut code, &mut literals, 1, 0x4770202a);
    load(&mut code, &mut literals, 2, u32::MAX);
    code.extend([0xe9c7, 0x1200, 0x3708]); // STRD r1,r2,[r7]; add r7,8.
    for reg in [0, 1, 3] {
        load(&mut code, &mut literals, reg, u32::MAX);
    }
    code.extend([0xc70f, 0xe9c7, 0x1200]); // STMIA r7!,{r0-r3}; STRD last8 bytes.
    code.push(0x6930);
    record(&mut code, 4);
    load(&mut code, &mut literals, 7, 0x0801e000);
    code.push(0x6838);
    record(&mut code, 5);
    code.push(0x47a0);
    record(&mut code, 6); // Stale I-cache still returns9.
    load(&mut code, &mut literals, 2, 0xe000ef58);
    code.extend([0x6014, 0xf3bf, 0x8f4f, 0xf3bf, 0x8f6f, 0x47a0]);
    record(&mut code, 7);
    code.push(0x6930);
    record(&mut code, 8);
    code.push(0x2055);
    record(&mut code, 9);
    code.push(0xe7fe);
    if !code.len().is_multiple_of(2) {
        code.push(0xbf00);
    }
    for (index, reg, value) in literals {
        let offset = code.len() * 2 - ((index * 2 + 4) & !3);
        assert!(offset.is_multiple_of(4) && offset <= 1020);
        code[index] = 0x4800 | (reg << 8) | (offset as u16 / 4);
        code.extend([value as u16, (value >> 16) as u16]);
    }
    code.into_iter().flat_map(u16::to_le_bytes).collect()
}

/// ITCM code checks writeback/DSB, a busy-flash SVC vector and a full SRAM
/// frame/return. SVC is fixed at 0x3100 so its stacked return PC is independent.
pub fn timing_image() -> Vec<u8> {
    let mut code = Vec::<u16>::new();
    let mut literals = Vec::<(usize, u16, u32)>::new();
    fn load(code: &mut Vec<u16>, literals: &mut Vec<(usize, u16, u32)>, reg: u16, value: u32) {
        literals.push((code.len(), reg, value));
        code.push(0);
    }
    load(&mut code, &mut literals, 5, 0x2001c000);
    load(&mut code, &mut literals, 4, 0x24040000);
    code.extend([0x202a, 0x6020]);
    load(&mut code, &mut literals, 6, 0xe000ef68);
    code.extend([0x6034, 0xf3bf, 0x8f4f, 0x20ab, 0x6028]);
    load(&mut code, &mut literals, 6, 0x52002000);
    code.extend([0x2011, 0x6030]);
    load(&mut code, &mut literals, 0, 0x45670123);
    code.push(0x6070);
    load(&mut code, &mut literals, 0, 0xcdef89ab);
    code.push(0x6070);
    code.extend([0x2032, 0x60f0]);
    load(&mut code, &mut literals, 4, 0x0801e100);
    code.push(0x202a);
    for word in 0..8 {
        code.push(0x6020 | (word << 6));
    }
    load(&mut code, &mut literals, 6, 0xe0001000);
    code.extend([0x6870, 0x6068]);
    load(&mut code, &mut literals, 0, 0x12345678);
    code.extend([0x4686, 0x2063]);
    assert!(code.len() < 128);
    code.resize(128, 0xbf00);
    code.extend([
        0xdf00, 0x20ef, 0x61a8, 0xa800, 0x61e8, 0x4670, 0x62e8, 0x2055, 0x6228, 0xe7fe,
    ]);
    if !code.len().is_multiple_of(2) {
        code.push(0xbf00);
    }
    for (index, reg, value) in literals {
        let offset = code.len() * 2 - ((index * 2 + 4) & !3);
        assert!(offset.is_multiple_of(4) && offset <= 1020);
        code[index] = 0x4800 | (reg << 8) | (offset as u16 / 4);
        code.extend([value as u16, (value >> 16) as u16]);
    }
    code.resize(0x400, 0xbf00); // Handler at ITCM 0x3800.
    code.extend([
        0x6870, 0x60a8, 0x9800, 0x60e8, 0xa800, 0x6128, 0x6968, 0x3001, 0x6168, 0x9806, 0x6268,
        0x9805, 0x62a8, 0x4770,
    ]);
    code.into_iter().flat_map(u16::to_le_bytes).collect()
}

/// A normal flash load is waiting for NVM programming. An IRQ with a TCM
/// vector/stack must preempt that wait, then the abandoned load must restart.
pub fn interrupt_image() -> Vec<u8> {
    interrupt_image_for(false)
}

pub fn interrupt_target_image() -> Vec<u8> {
    interrupt_image_for(true)
}

fn interrupt_image_for(other_target: bool) -> Vec<u8> {
    let mut code = Vec::<u16>::new();
    let mut literals = Vec::<(usize, u16, u32)>::new();
    fn load(code: &mut Vec<u16>, literals: &mut Vec<(usize, u16, u32)>, reg: u16, value: u32) {
        literals.push((code.len(), reg, value));
        code.push(0);
    }
    load(&mut code, &mut literals, 5, 0x2001b000);
    load(&mut code, &mut literals, 6, 0x52002000);
    code.extend([0x2011, 0x6030]);
    load(&mut code, &mut literals, 0, 0x45670123);
    code.push(0x6070);
    load(&mut code, &mut literals, 0, 0xcdef89ab);
    code.push(0x6070);
    code.extend([0x2032, 0x60f0]);
    load(&mut code, &mut literals, 4, 0x0801e100);
    code.push(0x202a);
    for word in 0..8 {
        code.push(0x6020 | (word << 6));
    }
    if other_target {
        load(&mut code, &mut literals, 4, 0x24040000);
    }
    load(&mut code, &mut literals, 6, 0xe0001000);
    code.extend([0x6820, 0x6028, 0x2055, 0x6068, 0xe7fe]);
    if !code.len().is_multiple_of(2) {
        code.push(0xbf00);
    }
    for (index, reg, value) in literals {
        let offset = code.len() * 2 - ((index * 2 + 4) & !3);
        assert!(offset.is_multiple_of(4) && offset <= 1020);
        code[index] = 0x4800 | (reg << 8) | (offset as u16 / 4);
        code.extend([value as u16, (value >> 16) as u16]);
    }
    code.resize(0x400, 0xbf00);
    code.extend([
        0x20ab, 0x60a8, 0x6870, 0x60e8, 0x6928, 0x3001, 0x6128, 0x4770,
    ]);
    code.into_iter().flat_map(u16::to_le_bytes).collect()
}
