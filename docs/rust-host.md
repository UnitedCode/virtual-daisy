# Use the Rust host

## Load a Seed

Virtual Daisy loads little-endian ARM ELF32 executables. Load segments use their
physical addresses, preserving flash load addresses for initialized RAM data.
The default vector table is `0x08000000`; `Machine::from_elf_at` supports relocated
tables for probes and other firmware layouts. Raw images use `from_binary`.

```rust,no_run
use virtual_daisy::{board::Board, machine::Machine};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let firmware = std::fs::read("firmware.elf")?;
let mut seed = Machine::from_elf(Board::Rev5, &firmware)?;
seed.run_until(100_000_000, 5_000_000)?; // absolute ns, finite scheduler budget
let stereo = seed.take_audio();
let transmitted = seed.take_serial(); // (completed-frame time in ns, byte)
# Ok(())
# }
```

For an existing repository, add Virtual Daisy as a path dependency during local
development. Pin the Git revision or a release tag in shared projects:

```toml
[dependencies]
virtual-daisy = { git = "https://github.com/UnitedCode/virtual-daisy", tag = "v0.2.80" }
```

`rust-host` is enabled by default. Projects using only the peripheral models or
native FFI may set `default-features = false` to omit the interpreter.

To keep firmware settings between sessions, save `nonvolatile_image` and restore
it before running the next machine. This is a sparse, versioned `VDNOR001`
snapshot, not a raw flash dump. It retains programmed-cell history and protection
bits. The CLI accepts `--qspi previous.vdnor` and saves `qspi.vdnor` when firmware
changes the external flash.

## Attach your hardware

Implement `machine::Carrier`, then call `Machine::attach` before execution.
Only override the methods your carrier uses:

| Method | Contract |
| --- | --- |
| `pins` | GPIO ports A–K: `(driven_mask, high_levels)` for each port. Cleared mask bits release contacts previously owned by this carrier. |
| `i2c_ack` | Accept or reject a seven-bit address on START or repeated START. Override to support address scans or direction-specific devices. |
| `i2c_write` | Completed master writes; bus numbers 1/2 and seven-bit address. Model the addressed device or return an error. |
| `i2c_read` | Fill the supplied byte slice for a master read on bus 1/2, or return an error. Each read segment requests up to 255 bytes. |
| `adc_input` | Single-ended input in microvolts, 0–3,300,000; includes current GPIO outputs and virtual time. |
| `next_event` | Absolute time of the next input change, so sleeping firmware can wake at that boundary. |

Without a carrier, GPIO is disconnected, ADC inputs read zero, and unpopulated
I²C addresses return NACK. Rev5's WM8731 on I²C2/address `0x1a` belongs to the
Seed. Existing carriers can leave `i2c_ack` at its default and handle accepted
addresses in their read and write callbacks.

ADC1 and ADC2 call `adc_input` at each sampling deadline. A software-triggered
regular sequence can sample up to 16 ranks. Read each result through ADC_DR.

Firmware can route digital GPIO inputs to EXTI lines 0–15 through SYSCFG.
Use `Machine::drive_pin` to close a contact at a given level and
`Machine::release_pin` to let the pad follow its pull resistor. Resulting
edges can feed EXTI or TIM2 input capture. For a carrier contact that
changes while firmware sleeps, return its next transition time from
`next_event`.

A master write that uses I²C `RELOAD` reaches the carrier as one byte slice.
The bus stays busy through `TCR` and through software-end `TC`, until STOP.
For a register-pointer write followed by a repeated START, the same carrier
handles the write first and then fills the requested read segment.

ADC1 and ADC2 sample the carrier on a software conversion. The data register
acknowledges EOC when firmware reads it. Each ADC keeps up to eight unread
results in preserve mode, or the latest result in overwrite mode. Both ADCs
share IRQ18. The carrier is sampled at the end of the programmed sample time.
Conversion completes after the nominal resolution-dependent ADC clocks.

For a firmware run that expects an I²C display, acknowledge its write address
with a recording sink. Use your carrier's bus and seven-bit address.

```sh
virtual-daisy emulate --elf firmware.elf --board rev5 --out results/run \
  --i2c-sink 1:0x3c --rtt
```

The sink saves each completed payload to `i2c.csv`. It implements write
acknowledgement and recording. Use `--rtt` with an ELF that keeps the
`_SEGGER_RTT` symbol to save raw channel-zero bytes in `firmware.rtt`.
Use `--expect-rtt "Startup done"` to capture RTT and fail the run if the
firmware never logs that text. Failed checks keep their capture folder.

For API use, the [recording example](../examples/record_i2c.rs) shows how to
attach the same sink:

```sh
cargo run --release --locked --example record_i2c -- firmware.elf rev5 1 3c 100
```

For a modeled screen and keypad, use a carrier such as the one in the
separate Virtual Synthphone app.

## Replay Keyboard Keyboard

Use the same Keyboard Keyboard ELF and scenario CSV as the Renode runner:

```sh
cargo run --release --locked -- keyboard-native \
  --elf keyboard.elf --board rev7 --scenario actions.csv --out results/keyboard
```

```csv
100000000,save,warmup
100000000,reset
130000000,input,10,7,2200000
180000000,input,10,7,1650000
250000000,save,early
```

Time is in virtual nanoseconds. `input` sets a zero-based mux and channel in
microvolts. `save` names a checkpoint. `reset` clears the observed scans and
completed MIDI bytes while the firmware keeps running.

The result folder includes the input ELF and CSV, a fault report, and
`keyboard.*.midi.csv` and `keyboard.*.keyboard.txt` for each checkpoint.
Their MIDI and scan formats match the reference runner. Replay defaults to
one-cycle instruction pacing. Pass `--instruction-pacing modeled` to compare the
Rust timing model. Byte timestamps can differ between runtimes.

For startup timing comparisons, add `--adc-timing immediate` to complete ADC
conversions on the trigger write, as the Renode keyboard runner does. The default
models sampling and conversion clocks. The report records which mode ran.

Replay models the analog mux wiring and provides an I²C write sink for the OLED.
If the ELF contains `_SEGGER_RTT`, the runner drains its first up channel into
`keyboard.rtt`. Keep symbols in the ELF when you need the log.

## Audio and serial

`input` queues stereo frames at the serial PCM boundary; no host microphone opens.
Use `input_at_rate` for recordings timestamped at another source rate. It performs
linear interpolation onto the actual SAI clock, retaining phase across refills.
Choose the mode before the first frame is consumed; don't mix modes or change
the source rate during a run. Queued samples and interpolation phase survive
SYSRESETREQ, just as the external signal and board time do.
Drain `take_audio` regularly during long runs. It returns **both channels** as
normalized `f32` samples. Codec power, input mute, DAC mute and WM8731 channel swap
still apply. Firmware must configure its codec and SAI clocks first.

The CLI accepts mono or stereo integer/float WAVs with at most two million
samples. Mono is copied to both channels. It rejects non-finite/out-of-range
samples. By default it rejects sample-rate mismatches. Pass `--resample-input`
to interpolate from the WAV's declared source rate; reports record that choice.
This is a file-input conversion, not a converter filter or analog model. WAV headers use an
integer rate; `report.txt` preserves the exact rational clock rate.
One WAV uses one sample rate. If captured frames span more than one rate, the
CLI saves a diagnostic report and omits the WAV, even if the original rate has
already returned. `Machine::audio_capture_stats()` keeps frame and FIFO error
counts across drains, SAI resets and board resets. Clearing a firmware status
flag does not erase its count, and resetting SAI preserves undrained audio.

`memory_report` also records when the modeled serial clock first ran and emitted
its first frame, its total elapsed nanoseconds and generated frame count. The
reference writes the same `sai_clock_*` fields in its WAV clock report. These
observations start again when the clock model resets. `NOT_OBSERVED` means no
running clock or frame has been seen. The first-frame timestamp is the integer
nanosecond ceiling of the model's rational edge; the running timestamp names the
beginning of its first active advance interval. Adapter scheduling still limits
when configuration changes are observed. These fields describe the model, not
measured physical startup latency.

`receive_serial` requires configured USART1 RX. Bytes arrive at the programmed
baud rate, including FIFO limits and overrun. RX availability and TX capture
use the end of each full frame.
Consecutive frames keep fractional nanoseconds across queue refills. The
runner rounds each cumulative deadline up to the next integer nanosecond.
USART1 uses the selected RCC kernel clock for both transmit and receive.
The Rust host supports PCLK2, PLL2Q, PLL3Q, HSI and CSI clock sources.
The byte interface supports eight data bits without parity, oversampling by
8 or 16, the USART prescaler, and all four stop-bit settings.
FIFO mode supports threshold interrupts for received bytes and free TX slots.
The active TX shifter sits outside the FIFO.
After reception, an idle gap of one configured frame raises IDLE. Firmware
can enable that interrupt with `CR1.IDLEIE` and clear it with `ICR.IDLECF`.

Firmware can acknowledge the transmit-complete interrupt with `ICR.TCCF`.
`RQR.RXFRQ` discards received bytes waiting in the FIFO. In FIFO mode,
`RQR.TXFRQ` discards queued transmit bytes and lets the frame already on
the wire finish.

Use `emulate --serial-in actions.csv` to replay the UART rows from a Renode
scenario. Each row is `step,uart,usart1,byte`. A step is 10 virtual ms,
the byte is decimal, and rows sharing a step transmit in file order.

```csv
4,uart,usart1,145
4,uart,usart1,57
4,uart,usart1,127
```

This sends a Note On starting at 40 ms. Let the firmware enable USART1 before
the first action. The Rust host sends bytes at the firmware's configured baud.
For legacy Renode timing, add `--serial-in-timing immediate`. That queues the
bytes directly at the requested scenario step, with no wire delay or overrun.

## Run boundaries and errors

`run_until` takes an absolute time and a finite scheduler-step budget. Waits stop
at board events and SysTick deadlines. An instruction can finish just after the
requested boundary; this is not a wall-clock or real-time guarantee.

`read32`/`write32` expose debugger-style physical memory and MMIO. They bypass
CPU cache views. Guest instructions use the modeled instruction/data views.
`pend_interrupt`, `request_dma` and `inject_contention` support explicit fixtures;
they do not stand in for a functioning attached device.

A keyed AIRCR `SYSRESETREQ` reboots the CPU and resets its board controllers.
RAM, external flash, queued external serial arrivals, carrier state and completed
output observations survive. Time and the overall step budget stay monotonic.

Unsupported model behavior returns an error with address and PC. Documented
hardware bus/MPU faults go to firmware handlers. Cortex-M lockup stops the host.
A finite run that ends in an application's fault handler is not a successful
application test: check its completion markers, output and reported fault state.

## Compare instruction pacing

The timed host defaults to modeled instruction costs. For a comparison at
one retirement cycle per instruction, add `--instruction-pacing one-cycle`:

```sh
cargo run --release --locked -- emulate --elf firmware.elf --board rev5 \
  --out results/one-cycle --instruction-pacing one-cycle
```

In an SDK runner, call
`machine.set_instruction_pacing(InstructionPacing::OneCycle)?` before execution.
The setting persists across guest resets. Both policies retain the modeled
bus waits, exception entry and peripheral clocks. The CLI saves the selected
policy in `report.txt`.

Pair captures with the same ELF, board and input to measure the timing
contribution to a discrepancy. See the [production example](rust-parity.md#instruction-pacing-control-v0250).

### Compare against Renode

Add `--timing renode` to an `emulate` command.

```sh
virtual-daisy emulate --board rev5 --elf firmware.elf --out results/rust \
  --input input.wav --resample-input --duration-ms 80 --timing renode
```

The profile uses one cycle per instruction, Renode's CPU bus-wait
schedule and 1 µs polls for DMA and SAI. Guest CPU clock changes take effect at
the end of the current CPU interval. Each setting is recorded in `report.txt`.
`--instruction-pacing` and `--dma-service` override the profile's defaults
when supplied. SDK runners can call
`machine.set_timing_profile(TimingProfile::Renode)?` before starting the guest.

See the [Renode capture commands](reference-runner.md#compare-stereo-loopback)
and the [Synthphone results](rust-parity.md#renode-timing-profile).

### Compare DMA service timing

For comparisons with Renode, add `--dma-service renode` to poll DMA bus
transfers on a 1 µs clock, including polls between CPU cycles. By default,
`--dma-service bus` services each leg as
soon as the modeled bus makes it ready. The CLI records the policy in
`report.txt`. In an SDK runner, use
`machine.set_dma_service(DmaService::Renode)?`.

The [Rev5 production comparison](rust-parity.md#rev5-production-waveform)
shows the effect on the waveform. The two hosts still differ at frame 971.

## Functional browser execution

`Machine::from_elf_functional(board, elf)` is an explicit fast mode for immutable
on-chip flash and DTCM-based interrupt firmware. It executes the original ARM
instructions with cached decoding, direct flash/DTCM storage, and the same
codec, GPIO, clock and timer models. Board service occurs at MMIO, carrier and
peripheral deadlines rather than on every ordinary instruction.

Use this mode for responsive virtual instruments. It is not a substitute for
the default timed runtime's memory-bus, flash/cache, MPU or DMA checks. Flash
programming and DMA requests are rejected; instruction/exception bus delays are
omitted. Firmware can still configure and read back the flash wait-state
register during RCC setup. Audio FIFO batches, codec routing, GPIO contacts,
interrupt semantics, finite step budgets and keyed reset remain available. Functional
reset retains DTCM and time. `from_elf` retains its existing detailed behavior.

The separate Virtual AnsaLoop consumer compares this mode with the timed runtime
and runs the unchanged tape firmware for live recording, playback and cassette
exchange. Synthetic passes remain distinct from hardware validation.

## Troubleshooting

| Message or symptom | Check |
| --- | --- |
| Invalid reset vector | Build for the populated 128 KiB flash, or select the correct relocated table through the API. |
| No I²C device attached | Attach your carrier. The CLI models the Seed's codec, not external displays. |
| No audio | Check codec activation/power, physical A/B directions, RCC gate and SAI enable. The demo intentionally produces none. |
| Codec clocks disagree | Check PLL source/dividers, WM8731 sampling mode, MCLK/LRC ratio and board revision. |
| Step budget exhausted | Inspect the final PC and firmware polling condition; increase the budget only after understanding the loop. |
| Unsupported register/mode | Reduce to an ARM guest and open an issue with the access, firmware hash and expected register behavior. |

API documentation: `cargo doc --no-deps --open`.


## Event-driven firmware

`Machine::signal_event()` supplies a digital event to the core. Use it when an
attached device changes an event input; it wakes WFE and leaves WFI asleep.
`Machine::pend_interrupt(n)` supplies an external IRQ pending edge, including
while disabled in the NVIC. Firmware controls enabling, masking and SEVONPEND.
The runner advances board time and peripherals while the core sleeps. These
APIs do not simulate a board's electrical event pin or low-power supply state.
