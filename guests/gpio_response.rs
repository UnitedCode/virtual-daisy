//! Mirror a test button on PA0 to an output on PA1.
#![no_std]
#![no_main]

use core::{
    arch::global_asm,
    ptr::{read_volatile, write_volatile},
};

const GPIOA: usize = 0x5802_0000;

global_asm!(
    ".section .vector_table, \"a\", %progbits",
    ".word 0x20020000, Reset",
);

#[no_mangle]
pub extern "C" fn Reset() -> ! {
    unsafe {
        // Enable GPIOA and set PA0 to input, PA1 to push-pull output.
        write_volatile(0x5802_44e0 as *mut u32, 1);
        let mode = GPIOA as *mut u32;
        write_volatile(mode, (read_volatile(mode) & !0xf) | 4);
        loop {
            let pressed = read_volatile((GPIOA + 0x10) as *const u32) & 1 != 0;
            let bsrr = (GPIOA + 0x18) as *mut u32;
            write_volatile(bsrr, if pressed { 1 << 1 } else { 1 << 17 });
        }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop()
    }
}
