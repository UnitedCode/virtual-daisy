//! Attach an explicit I²C recording sink to a firmware run.
use std::{error::Error, fs};
use virtual_daisy::{
    board::Board,
    machine::{I2cRecorder, Machine},
};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() != 5 {
        return Err("Usage: cargo run --release --example record_i2c -- FIRMWARE.elf rev5 BUS ADDRESS_HEX DURATION_MS".into());
    }
    let board: Board = args[1].parse()?;
    let bus: u8 = args[2].parse()?;
    let address = u8::from_str_radix(args[3].trim_start_matches("0x"), 16)?;
    let ms: u64 = args[4].parse()?;
    if !(1..=10_000).contains(&ms) {
        return Err("duration must be 1..10000 ms".into());
    }
    let recorder = I2cRecorder::new(bus, address)?;
    let mut machine = Machine::from_elf(board, &fs::read(&args[0])?)?;
    machine.attach(Box::new(recorder.clone()));
    machine.run_until(ms * 1_000_000, 50_000_000)?;
    println!(
        "elapsed_ns={}\ni2c_packets={}\naudio_frames={}\nfinal_pc=0x{:08x}\nsample_rate={:?}",
        machine.time_ns(),
        recorder.take_writes().len(),
        machine.take_audio().len(),
        machine.registers()[15],
        machine.sample_rate()
    );
    Ok(())
}
