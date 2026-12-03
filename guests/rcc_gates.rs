#![no_std]
#![no_main]

use core::{
    arch::{asm, global_asm},
    ptr::{read_volatile, write_volatile},
};

const RCC: usize = 0x5802_4400;
const GPIOA_ODR: usize = 0x5802_0014;
const RESULTS: usize = 0x2001_9000;

global_asm!(
    ".section .vectors, \"a\", %progbits",
    ".word 0x2001f000, probe_main"
);

fn read(address: usize) -> u32 {
    unsafe { read_volatile(address as *const u32) }
}

fn write(address: usize, value: u32) {
    unsafe { write_volatile(address as *mut u32, value) };
}

fn record(index: usize, value: u32) {
    write(RESULTS + index * 4, value);
}

#[no_mangle]
pub extern "C" fn probe_main() -> ! {
    for (index, offset) in [0xe0, 0x140, 0xf4, 0x154].into_iter().enumerate() {
        record(index, read(RCC + offset));
    }
    for (index, offset) in [0xd4, 0xd8, 0xdc, 0xe4, 0xe8, 0xec, 0xf0]
        .into_iter()
        .enumerate()
    {
        record(12 + index * 2, read(RCC + offset));
        record(13 + index * 2, read(RCC + offset + 0x60));
    }
    write(GPIOA_ODR, 1);
    write(RCC + 0x140, 1);
    record(4, read(RCC + 0xe0));
    record(5, read(GPIOA_ODR));
    write(GPIOA_ODR, 1);
    record(6, read(GPIOA_ODR));
    write(RCC + 0xe0, 0);
    record(7, read(RCC + 0x140));
    record(8, read(GPIOA_ODR));
    write(RCC + 0x140, 1);
    record(9, read(GPIOA_ODR));
    write(RCC + 0x154, 0x0001_0002);
    record(10, read(RCC + 0xf4));
    record(11, 0x5243_4347);
    sleep()
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    sleep()
}

fn sleep() -> ! {
    loop {
        unsafe { asm!("wfi") };
    }
}
