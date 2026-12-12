# Test Daisy Seed firmware

Use `emulate` for a finite run of an existing ELF. Pick the same Seed
revision and firmware build you would use for a hardware test.

## Test a GPIO response

This example compiles a small Seed firmware that copies a button on PA0
to an output on PA1. The same test command works with your own ELF.

Clone the example sources, then build and run the guest.

```sh
git clone --branch v0.4.0 https://github.com/UnitedCode/virtual-daisy.git
cd virtual-daisy
rustup target add thumbv7em-none-eabihf
mkdir -p results
rustc --edition=2021 --target thumbv7em-none-eabihf \
  -C target-cpu=cortex-m7 -C opt-level=s -C panic=abort \
  -C link-arg=-Tguests/flash.ld guests/gpio_response.rs -o results/gpio-response.elf
printf '0,PA0,low\n1,PA0,high\n' > results/button.csv
virtual-daisy emulate --board rev5 --elf results/gpio-response.elf \
  --duration-ms 2 --gpio-in results/button.csv --expect-pin PA1=high \
  --expect-register 0xe000ed28=0 --out results/gpio
```

GPIO input rows are `time_ms,pin,level`. Use MCU pin names such as
`PA0` or `PC7`. A row sets the contact to `high` or `low` until
the next action for that pin. `release` lets the pad follow its configured
pull or peripheral. List actions in time order, before the end of the run.
The run folder keeps a copy of the input in `gpio-in.csv`.

The run checks the pad level and Cortex-M fault status at the end. See
`assertions.txt` in the printed run folder. Try `--expect-pin PA1=low`
to see a failed check and its report. For an end-of-run register check,
use an aligned address and a decimal or `0x` value. Reads of registers
with read side effects follow the peripheral model.

## Use your own firmware

For a C++ starting point, build the official [Seed Blink example](https://github.com/daisyaudio/DaisyExamples/tree/728e93d2fa213df4e2b74160fa02f0f146fede87/seed/Blink)
with libDaisy. This runs the board initialization and checks the built-in LED:

```sh
virtual-daisy emulate --board rev5 --elf build/Blink.elf --duration-ms 400 \
  --expect-pin PC7=high --expect-register 0xe000ed28=0 --out results/blink
```

**USART1 and logs.** Add `--serial-in commands.csv`. Each row is
`time_ms,byte`, with a decimal byte from 0 to 255. Let the firmware
configure USART1 RX before its first input. The runner sends bytes at
the configured baud rate, and `serial.csv` records completed TX frames
with virtual nanosecond timestamps. If your ELF has a SEGGER RTT control
block, add `--expect-rtt "ready"` to turn a message into a test gate.

**Stereo audio.** Provide a WAV with `--input test.wav --resample-input`.
Electro-Smith's [Seed bypass example](https://github.com/daisyaudio/DaisyExamples/tree/728e93d2fa213df4e2b74160fa02f0f146fede87/seed/bypass)
is a short C++ loopback. Give it at least 360 virtual ms for board setup and
audio. Check `audio.wav` and the FIFO
counters in `report.txt`. Keep a known-good capture from your firmware
and use the [WAV comparator](rust-parity.md#reproduce) in CI if it should
reproduce the same frame count and samples.

**External hardware.** Use `--i2c-sink 1:0x3c` to acknowledge and record
writes to a device at that address. Use the [Rust API](rust-host.md) to
implement reads, ADC inputs, or a circuit that reacts to GPIO outputs.
The bare Seed model does not supply a carrier's controls or display.

**CI.** Build the ARM ELF with the same locked inputs as your release
build. Run Virtual Daisy with explicit assertions and upload the output
directory even on failure. A completed run by itself means the emulator
ran for the requested virtual duration. Your assertions define what counts
as a firmware pass.

## Project examples

- **Synthphone** shows how to send a MIDI settings change over USART1,
  check the firmware's RTT log, and carry saved QSPI flash into the next
  boot. [MIDI settings replay](https://github.com/UnitedCode/synth-phone-e-v2-rust/blob/main/docs/virtual-daisy.md#replay-midi-settings)
- **Keyboard Keyboard** shows how a Rust carrier can model an instrument's
  analog multiplexer, drive its sensor inputs, and capture the MIDI it
  emits. [Carrier and scenario replay](https://github.com/UnitedCode/keyboard-keyboard/blob/main/tools/seed-tests/README.md#replay-a-scenario-on-the-rust-host)

## If the run stops early

- A vector or segment error usually means the ELF targets another address
  layout. The CLI expects the vector table in internal flash at `0x08000000`.
  For an alternate vector location, use [the Rust API](rust-host.md#load-a-seed).
- Firmware with no audio clock produces no WAV. Inspect the report and
  configure the appropriate codec and SAI clocks if audio is part of the test.
- An unmapped or unsupported peripheral access can stop a run. Check the
  address and last PC in `report.txt` and see the
  [supported modes](rust-parity.md#supported-scope-and-remaining-limits).
