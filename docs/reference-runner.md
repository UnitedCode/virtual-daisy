# Renode reference runner

<a href="https://0rwx.com/"><img src="https://0rwx.com/static/AI-X-dark.png" alt="0rwx X: AI made" width="100"></a>

This guide covers the optional previous backend. For the default Rust host,
start with the [quick start](../README.md) or [Rust API guide](rust-host.md).

A virtual Daisy Seed for running firmware without the board plugged in.

Rust models handle the codec, SAI, DMA, clocks, GPIO, flash, SDRAM and Cortex-M7
memory behavior. Renode runs the ARM instructions through a small C# API bridge.
The runner loads an existing ELF, records audio and peripheral counters, and
keeps the firmware unchanged.

This started in [Synthphone E](https://github.com/UnitedCode/synth-phone-e-v2-rust).
It lives here so other Daisy projects can use the same board models.

## Running firmware

Install Rust, a .NET 8 SDK, CMake, a C compiler, and the portable
[Renode 1.17.0 runtime](https://github.com/renode/renode/releases/tag/v1.17.0).
ARM conformance probes also need `rustup target add thumbv7em-none-eabihf`.
Build your firmware in its own project, then run:

```sh
cargo run --release --locked -- capture /path/to/renode-runtime results/capture \
  --elf /path/to/firmware.elf --board rev5
```

The runtime directory must contain `Infrastructure.dll`, `platform-lib/` and
`platforms/cpus/stm32h7.repl`. Set `VIRTUAL_DAISY_DOTNET` if the SDK executable
isn't named `dotnet`. The first run downloads pinned, checksum-verified CPU engine
sources and builds the native adapter. Later runs can reuse
`VIRTUAL_DAISY_CORE_CACHE`.

Each run keeps a copy of its compiled Rust model under `native/` in the
output directory. The model hash in `conformance.txt` describes that copy.
Shared build caches coordinate concurrent runners. Use separate output folders
when you want to keep both runs.

`--elf` takes precedence over `VIRTUAL_DAISY_ELF`. There is no assumed firmware
checkout, Cargo package name or parent directory. Firmware must use a flash
vector table at `0x08000000`. The Renode Monitor and Python execution are disabled.

| Board | Codec | SAI receive / transmit |
| --- | --- | --- |
| `rev4` | AK4556 | B / A |
| `rev5` | WM8731 | A / B |
| `rev7` | PCM3060 | B / A |

Use `cargo run -- profiles` to inspect the wiring. Seed2 DFM and Seed3 are not
supported.

`capture` runs one virtual second by default. `VIRTUAL_DAISY_AUDIO_STEPS` accepts
1–1000 steps of 10 ms. Input defaults to silence; append a mono or stereo 48014 Hz
WAV to replay up to 1.1 seconds. Captures contain WAV audio, optional RTT output,
register counters, runtime logs, and the copied ELF with its SHA256. A successful
capture means execution completed without an unexpected runtime warning; it does
not grade the application's behavior or require Synthphone startup messages.

Firmware that never starts audio completes without a WAV; `.wav.stats` reports
`capture_state=NO_AUDIO_FRAMES`. Unused SDRAM reports `CLOCK_DISABLED`,
`CLOCK_STOPPED` or `UNCONFIGURED` with its raw registers. Active unsupported
configurations still fail. A firmware SAI reset clears the emulated registers
and FIFOs. The capture keeps earlier samples and its FIFO error totals, and
input playback resumes at the next sample. If recorded frames use multiple
clock rates, the run keeps its diagnostic files and reports
`capture_state=MIXED_SAMPLE_RATES` in `.wav.stats`. A WAV is saved only when
the captured frames share a rate. The `.wav.clock.txt` rate describes the
recorded frames. The raw SAI and RCC registers describe the end of the run.

Reference boots and probes also have a separate **host wall-time** watchdog:
180 seconds normally, 600 for keyboard/settings captures. On a slower host, set
`VIRTUAL_DAISY_WALL_SECONDS=300` to choose a finite bound of 1–86,400 seconds per
process. This does not change virtual duration, CPU/clock settings or quality
assertions. Inspect the saved `.host.log` and `.progress.txt` before increasing
the bound: a progressing capture and a stuck guest need different fixes.

For direct use as a Rust dependency, see the [Rust host guide](rust-host.md).

## Checks

### Keyboard carrier

The `keyboard` command runs an existing keyboard-keyboard ELF with its carrier's
15 GPIO-selected analog multiplexers and a baud-paced polling USART1:

```sh
cargo run --release --locked -- keyboard /path/to/renode-runtime results/keyboard \
  --elf /path/to/keyboard.elf --board rev7 /path/to/scenario.csv
```

For the same scenario CSV without Renode, use [native keyboard replay](rust-host.md#replay-keyboard-keyboard).

CSV actions are `at_ns,input,mux_index,channel,microvolts`, `at_ns,save,label`,
and `at_ns,reset`. Indices are zero-based. Time is monotonic virtual nanoseconds.
`reset` clears host observations only; it never changes guest state. ADC sources
follow GPIO mux and decoder outputs, using ideal 0–3.3 V inputs. The fixture
accepts single-channel, software-triggered ADC conversions. The H7 ADC container
is corrected to expose channels 0–19, including PA5/channel 19.

The polling UART supports PCLK2, oversampling 16, 8N1 and a 16-byte FIFO plus
shifter. Unsupported configurations fail explicitly. Transmitted bytes are
timestamped when the full frame completes. `VIRTUAL_DAISY_UART_INSTANT=1` selects
an explicitly nonphysical negative control. Keyboard captures default to a
600-second host time limit; use the wall-time setting above for longer scenarios.

Artifacts include `.keyboard.txt` scan counts/gaps, `.midi.csv` completed bytes,
RTT output, the unchanged ELF/hash, runtime logs and model provenance. Runtime
warning checks reject unknown accesses, including ignored byte writes. The
existing functional I2C timing limitation and single-conversion ADC DISCEN flag
are documented exceptions; multi-channel/continuous conversion is rejected.
Scan boundaries are observed from ADC channel 10's GPIO-selected 7→0 sweep.

See the [keyboard diagnostic](https://github.com/UnitedCode/keyboard-keyboard/tree/main/tools/seed-tests)
for paired stimuli, MIDI and scan gates, and a continuous one-hour scenario.
The carrier is not a thermal or power model, and instruction timing remains
uncalibrated. These tests can expose software behavior without proving physical
board equivalence or ruling out a separate hardware fault.

### Model regression checks

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

### Compare stereo loopback

To exercise both SAI DMA streams, build the Rev5 loopback guest. It enables the
transmit DMA request before routing the stream and waits for the FIFO to prime
before starting the audio clock. Use the same
48,014 Hz stereo `input.wav` on both runners, with different signals on the two
channels so a channel swap is visible.

```sh
rustup target add thumbv7em-none-eabihf
mkdir -p results
rustc --edition=2021 --target thumbv7em-none-eabihf -C target-cpu=cortex-m7 \
  -C opt-level=s -C panic=abort -C link-arg=-Tguests/flash.ld \
  guests/audio_dma.rs -o results/loopback.elf
cargo run --release --locked -- emulate --board rev5 --duration-ms 80 \
  --elf results/loopback.elf --out results/rust --input input.wav --resample-input
VIRTUAL_DAISY_AUDIO_STEPS=8 cargo run --release --locked -- capture \
  /path/to/renode-runtime results/reference --board rev5 \
  --elf results/loopback.elf input.wav
```

Check `report.txt` and `capture.wav.stats` for FIFO errors. Use the run folder
printed by `emulate` in place of `RUN_ID` to compare the original frame indices.

```sh
cargo run --release --locked --example compare_audio -- \
  results/rust/RUN_ID/audio.wav results/reference/capture.wav --require-exact-overlap
```

Expect a successful exit and zero PCM error across the overlap. Total frame
counts can differ because the modeled clock starts at different times.
Use `--require-identical` for a full-capture check. It requires equal frame
counts and exact PCM at every original frame index. The report also shows
the first differing frame and channel when the shared samples differ.
The native `audio.timing.txt` and Renode `capture.wav.timing.txt` record
the first and last frame service times in virtual nanoseconds. Renode
services audio on a 1 µs grid. These files locate the capture on each
runner's timeline.

For the timing-sensitive variant, substitute `guests/audio_dma_tx_irq.rs` in
the build command and use fresh output folders. It uses a smaller ring and
copies RX words from the TX half-transfer and transfer-complete interrupts.
On the 80 ms Rev5 check, compare all 4,997 stereo frames at their original
indices. This guest deliberately exposes which receive words are visible
at the transmit interrupt.

Add `--cfg mask_tx` when building that guest to hold the first transmit DMA
interrupts behind BASEPRI. With nonzero stereo input, the 20 ms Rev5 capture
matches all 1,247 frames across Rust and Renode. The first signal moves from
frame 5 to frame 14 when the mask is enabled. Use `--instruction-pacing
one-cycle` and `--resample-input` for this comparison.

GitHub's **Renode reference** job compares the complete masked-loopback capture.
The job checks the frame count and every stereo sample, and saves both WAVs
with the comparison output.
It applies the same check to a flash guest that requests a system reset before
configuring SAI.

`cpu`, `storage`, `timing` and `probe` run standalone ARM conformance programs
and their negative controls. They still take an ELF for artifact provenance, but
do not test that application's audio. `run`, `startup`, `settings`, `levels` and
`autotune` retain the Synthphone regression fixtures and their application-specific
expectations. See the [Synthphone guide](synthphone.md) for those commands.

The CPU suite includes an ITCM instruction-clock guest. The native adapter reports
the completed prefix when a peripheral synchronizes time inside a translated
block, then bills the rest once on completion or unwind. A negative control
restores completed-block-only reporting. This fixes within-block progress;
the CPU also retains fractional nanosecond phase instead of waiting for a group
of whole cycles. Short DWT intervals reject the old grouping in a separate
negative control. Fixed-rate split advances preserve the exact integer elapsed
nanoseconds; a rate change rounds the retained fraction down by less than one
unit of the new fractional denominator. Functional instruction pacing remains.

The CPU suite also checks TIM2 PWM and toggle outputs before and after an HSI
clock switch. It saves the two GPIO results as `tim2-pwm.tim2-pwm.bin` and
`tim2-toggle.tim2-toggle.bin`. To compare with the native host, set
`VIRTUAL_DAISY_REFERENCE` to the CPU suite's output directory and run
`cargo test --release --test arm_guests tim2_output -- --ignored`.

The writeback and interrupt probes erase their temporary machine's internal flash
through the modeled controller before installing their fixtures. This keeps their
scratch area independent of the supplied firmware's size. ELF files stay unchanged;
production audio runs load the original firmware into a separate machine.

The models are functional service scenarios. Instruction timing is not cycle
accurate, analog behavior is incomplete, and hardware equivalence is unverified.
See [conformance and remaining gaps](conformance.md) before interpreting a
simulated pass as a hardware result.

The engine downloads retain the upstream Renode infrastructure and tlib licenses.
This repository does not bundle their binaries or change their licensing.
Source downloads use connection, transfer and retry limits. Only a complete,
checksum-verified file enters the cache. A later attempt replaces an older
partial or corrupt archive after verifying its replacement; a failed attempt
cleans up its own staging file. Verified cached archives work offline.

## Rust CPU core and instrument applications

The reusable ARM interpreter is in [`cpu`](../cpu), with its upstream license and
independent ARM reference fixtures. It builds for native hosts and WebAssembly.
Consumers can depend on the `virtual-daisy` board models and `zmu_cortex_m` CPU
crate from this repository, pinned to the same Git revision.

[Virtual Synthphone E](https://github.com/UnitedCode/virtual-synthphone-e) owns
the instrument UI, firmware image, Synthphone wiring, audio host, firmware-specific
instruction translation and website deployment. It uses Virtual Daisy as a
dependency. This repository does not host an instrument application.

Run the CPU checks separately:

```sh
cargo test --manifest-path cpu/Cargo.toml --no-default-features --features armv7em,fpv5-d16
```

The reference adapter requires the default `rust-host` feature. Its native core
revision 16 routes scalar half conversions and PSR field selection through Rust
kernels, whose source hashes are recorded in `cpu-core.txt`. QEMU supplies the
independent numerical and status-register oracles. Renode checks instruction
integration; negative controls restore its old double-half rejection and PSR GE
loss. A `--no-default-features` library is peripherals-only and does not provide
these CPU services.

Revision 16 also repairs unsigned halfword operand representation and exchanged
halfword GE packing in the pinned core. Packed arithmetic still executes its
independent native implementation. The ARM register matrix and a saved failing
revision-15 UASX capture check the positive and negative flag gates.

Uncached executable memory uses one-instruction translations so instruction
service does not depend on block length. Cached code keeps normal blocks.
The shared clock probe compares narrow/wide encodings in AXI SRAM; its counts
describe a functional service scenario and are not calibrated M7 cycle timings.
