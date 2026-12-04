//! Report when the host first moves the RTT read cursor.
#![no_std]
#![no_main]

use core::{
    arch::{asm, global_asm},
    ptr::{read_volatile, write_volatile},
};

const RTT: usize = 0x2001_8000;
const BUFFER: usize = RTT + 64;
const TIM2: usize = 0x4000_0000;

global_asm!(
    ".global _SEGGER_RTT",
    ".set _SEGGER_RTT, 0x20018000",
    ".section .vector_table, \"a\", %progbits",
    ".word 0x20020000, Reset"
);

fn read(address: usize) -> u32 {
    unsafe { read_volatile(address as *const u32) }
}

fn write(address: usize, value: u32) {
    unsafe { write_volatile(address as *mut u32, value) }
}

#[no_mangle]
pub extern "C" fn Reset() -> ! {
    // Set a 5 ms deadline from the 64 MHz reset clock.
    write(0x5802_44e8, 1);
    write(TIM2 + 0x28, 63);
    write(TIM2 + 0x2c, 5_000);
    write(TIM2 + 0x14, 1);
    write(TIM2 + 0x10, 0);
    write(TIM2, 1);
    write(RTT, u32::from_le_bytes(*b"SEGG"));
    write(RTT + 4, u32::from_le_bytes(*b"ER R"));
    write(RTT + 8, u32::from_le_bytes(*b"TT\0\0"));
    write(RTT + 16, 1);
    write(RTT + 28, BUFFER as u32);
    write(RTT + 32, 4);
    write(BUFFER, u32::from(b'S'));
    write(RTT + 36, 1);
    while read(RTT + 40) == 0 {}

    let poll = if read(TIM2 + 0x10) & 1 == 0 {
        b'E'
    } else {
        b'L'
    };
    write(BUFFER, u32::from_le_bytes([b'S', poll, 0, 0]));
    write(RTT + 36, 2);
    halt()
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    halt()
}

fn halt() -> ! {
    loop {
        unsafe { asm!("wfi") }
    }
}
