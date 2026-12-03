#![no_std]
#![no_main]

use core::{
    arch::{asm, global_asm},
    ptr::{read_volatile, write_volatile},
};

const RCC: usize = 0x5802_4400;
const GPIOA: usize = 0x5802_0000;
const TIM2: usize = 0x4000_0000;
const RESULTS: usize = 0x2001_9000;
const TOGGLE: bool = cfg!(tim2_toggle);
const COMPARE_LEVELS: bool = cfg!(tim2_compare_levels);

global_asm!(
    ".section .vectors, \"a\", %progbits",
    ".word 0x2001f000, probe_main"
);

fn read(address: usize) -> u32 {
    unsafe { read_volatile(address as *const u32) }
}

fn write(address: usize, value: u32) {
    unsafe { write_volatile(address as *mut u32, value) }
}

fn wait_for_count(count: u32) {
    while read(TIM2 + 0x24) < count {}
}

fn sample_period(start: usize) {
    while read(TIM2 + 0x10) & 1 == 0 {}
    write(TIM2 + 0x10, 0);
    sample_at_counts(start);
}

fn sample_at_counts(start: usize) {
    for (index, count) in [10, 40, 70].into_iter().enumerate() {
        wait_for_count(count);
        let pin_mask = if TOGGLE { 1 } else { 3 };
        write(RESULTS + start + index * 4, read(GPIOA + 0x10) & pin_mask);
    }
}

#[no_mangle]
pub extern "C" fn probe_main() -> ! {
    write(RCC + 0xe0, 1);
    write(RCC + 0xe8, 1);
    write(GPIOA, (read(GPIOA) & !15) | 0b1010);
    write(GPIOA + 0x20, 0x11);
    write(TIM2 + 0x28, 63);
    write(TIM2 + 0x2c, 99);
    write(TIM2 + 0x34, 30);
    write(TIM2 + 0x38, 60);
    if TOGGLE {
        write(TIM2 + 0x18, 3 << 4);
        write(TIM2 + 0x20, 1);
    } else if COMPARE_LEVELS {
        write(TIM2 + 0x18, (4 << 4) | (5 << 12));
        write(TIM2 + 0x20, 0x11);
        write(TIM2 + 0x18, (1 << 4) | (2 << 12));
    } else {
        write(TIM2 + 0x18, (6 << 4) | (7 << 12));
        write(TIM2 + 0x20, 0x11);
    }
    write(TIM2 + 0x14, 1);
    write(TIM2 + 0x10, 0);
    write(TIM2, 1);
    if COMPARE_LEVELS {
        sample_at_counts(4);
    } else {
        sample_period(4);
    }
    // Change HSI from 64 MHz to 16 MHz while TIM2 is running.
    write(RCC, (read(RCC) & !(3 << 3)) | (2 << 3));
    sample_period(16);
    let marker = if TOGGLE {
        0x3254_4f47
    } else if COMPARE_LEVELS {
        0x3243_4d50
    } else {
        0x3257_4d50
    };
    write(RESULTS, marker);
    loop {
        unsafe { asm!("wfi") };
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        unsafe { asm!("wfi") };
    }
}
