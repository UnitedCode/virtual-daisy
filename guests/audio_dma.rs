//! Rev5 stereo loopback with both SAI DMA streams active.
#![no_std]
#![no_main]

use core::arch::asm;

include!("audio_dma_board.rs");

const RX_RING: u32 = 0x30018000;
const TX_RING: u32 = 0x30018100;
const RING_WORDS: u32 = 32;
const MASTER: u32 = (4 << 20) | (6 << 5) | (1 << 17) | (1 << 16);

#[repr(C)]
#[derive(Clone, Copy)]
union Vector {
    stack: u32,
    handler: extern "C" fn() -> !,
}

#[used]
#[link_section = ".vector_table"]
static VECTORS: [Vector; 16] = {
    let mut table = [Vector { handler: stop }; 16];
    table[0] = Vector { stack: 0x20020000 };
    table[1] = Vector { handler: Reset };
    table
};

#[no_mangle]
extern "C" fn Reset() -> ! {
    #[cfg(rcc_reboot)]
    check_system_reset();

    configure_codec();
    write(RCC + 0xf0, read(RCC + 0xf0) | (1 << 22));
    write(RCC + 0xd8, read(RCC + 0xd8) | 1);
    write(RCC + 0x50, 4); // HSI64 / 4 / 256 gives 62,500 frames per second.
    for block in [SAI, SAI + 32] {
        write(block + 0xc, 63 | (31 << 8) | (1 << 16) | (1 << 18));
        write(block + 0x10, 0x30180);
    }
    write(SAI + 8, 0); // RX request at one word.
    // libDaisy uses the empty watermark. The regular DMA probe uses six words.
    write(SAI + 0x28, if cfg!(empty_tx_fifo) { 0 } else { 3 });
    for slot in 0..RING_WORDS {
        write(TX_RING + slot * 4, 0);
    }
    let transmitter = MASTER | (1 << 10) | 2;
    // Assert the transmit DMA request before enabling or routing its stream.
    write(SAI + 0x24, transmitter & !(1 << 16));
    let circular_word_stream = (2 << 13) | (2 << 11) | (1 << 10) | (1 << 8) | 1;
    for (number, request, data, memory, transmit) in [
        (0, 87, SAI + 0x20, RX_RING, false),
        (1, 88, SAI + 0x40, TX_RING, true),
    ] {
        let stream = DMA1 + 0x10 + number * 0x18;
        write(stream + 4, RING_WORDS);
        write(stream + 8, data);
        write(stream + 12, memory);
        write(stream, circular_word_stream | (u32::from(transmit) << 6));
        write(DMAMUX1 + number * 4, request);
    }
    while read(SAI + 0x38) & 8 != 0 {} // Prime TX before starting its clock.
    write(SAI + 0x24, transmitter); // Synchronous B transmitter.
    write(SAI + 4, MASTER | 1); // A receiver provides the frame clock.
    loop {
        let status = read(DMA1);
        for (flag, start) in [(1 << 4, 0), (1 << 5, RING_WORDS / 2)] {
            if status & flag == 0 {
                continue;
            }
            write(DMA1 + 8, flag);
            for slot in start..start + RING_WORDS / 2 {
                let offset = slot * 4;
                write(TX_RING + offset, read(RX_RING + offset));
            }
        }
    }
}

#[cfg(rcc_reboot)]
fn check_system_reset() {
    const RESTARTED: u32 = 0x2001_9000;
    const MAGIC: u32 = 0x5253_5452;
    const GPIOA_ODR: u32 = 0x5802_0014;
    if read(RESTARTED) != MAGIC {
        write(RCC + 0xe0, 1);
        write(GPIOA_ODR, 1);
        write(RCC + 0xe8, (1 << 22) | 1);
        write(RCC + 0xf0, (1 << 22) | (1 << 4));
        write(RCC + 0xf4, 0x0001_0002);
        write(RESTARTED, MAGIC);
        unsafe { asm!("dsb sy") };
        write(0xe000_ed0c, 0x05fa_0004);
        unsafe { asm!("dsb sy") };
        stop()
    }
    for offset in (0xd4..=0xf4).step_by(4) {
        let expected = if offset == 0xf4 { 0x0001_0000 } else { 0 };
        if read(RCC + offset) != expected || read(RCC + offset + 0x60) != expected {
            stop();
        }
    }
    write(RCC + 0xe0, 1);
    if read(GPIOA_ODR) != 0 {
        stop();
    }
}

extern "C" fn stop() -> ! {
    loop {
        unsafe { asm!("wfi") }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    stop()
}
