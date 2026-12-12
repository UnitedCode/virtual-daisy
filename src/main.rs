//! Command-line firmware runner for Virtual Daisy.
#[cfg(feature = "rust-host")]
mod emulate;
#[cfg(feature = "rust-host")]
mod gpio_input;
#[cfg(feature = "rust-host")]
mod serial_input;

use std::{env, error::Error};
use virtual_daisy::board::Board;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const HELP: &str = "Virtual Daisy — test Daisy Seed firmware

  virtual-daisy profiles
  virtual-daisy demo --board rev5 --out results/demo
  virtual-daisy emulate --board rev5 --elf firmware.elf --out results/capture
  virtual-daisy emulate --help";

fn main() {
    if let Err(error) = run() {
        eprintln!("virtual-daisy: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let command = args.first().and_then(|arg| arg.to_str());
    match command {
        None if args.is_empty() => println!("{HELP}"),
        Some("--help" | "-h") if args.len() == 1 => println!("{HELP}"),
        Some("profiles") if args.len() == 1 => {
            for board in Board::ALL {
                println!("{}", board.description());
            }
        }
        #[cfg(feature = "rust-host")]
        Some("emulate" | "demo") => emulate::run(&args)?,
        Some("capture" | "cpu" | "probe" | "storage" | "timing") => {
            return Err("Use 'emulate' for firmware capture. For the archived reference commands, use the v0.3.1 checkout and see docs/reference-runner.md.".into());
        }
        _ => return Err(HELP.into()),
    }
    Ok(())
}
