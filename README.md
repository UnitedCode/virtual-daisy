# Virtual Daisy

Test Daisy Seed firmware on your computer. Bring the ARM ELF you already
build, choose your board, replay inputs, and check GPIO, serial, or stereo
audio. The same commands work locally and in CI.

## Run your firmware

Install [Rust](https://rustup.rs/), then install Virtual Daisy:

```sh
cargo install --git https://github.com/UnitedCode/virtual-daisy --tag v0.4.0 --locked
virtual-daisy profiles
virtual-daisy emulate --board rev5 --elf /path/to/firmware.elf \
  --duration-ms 100 --out results/capture
```

Use the ELF from your regular build, such as `build/MyProject.elf` from a
[libDaisy C++ project](https://docs.daisy.audio/tutorials/cpp-dev-env/) or
the executable under Rust's `target/thumbv7em-none-eabihf/release/`.
Use a little-endian ARM ELF32 linked for the Seed's internal flash at
`0x08000000`. The [firmware testing guide](docs/firmware-testing.md)
walks through a complete GPIO test you can run before trying your own code.

The Rust runner works on Linux, macOS, and Windows. Every
execution gets its own folder with the ELF and hash, `report.txt`, and
serial output. Audio, RTT, and I²C files appear when captured. Failed
assertions return a nonzero exit code and keep the artifacts.

## Choose your Seed

| Profile | Codec | SAI receive / transmit |
| --- | --- | --- |
| `rev4` | AK4556 | B / A |
| `rev5` | WM8731 | A / B |
| `rev7` | PCM3060 | B / A |

Seed2 DFM and Seed3 need separate models. Attach external circuits through
the Rust `Carrier` API or use the CLI's GPIO inputs and I²C recording sink.
See [supported peripherals and limits](docs/rust-parity.md#supported-scope-and-remaining-limits)
for modeled modes. Electrical behavior, analog audio, and physical timing
still need hardware checks.

## Test something

| I want to… | Start here |
| --- | --- |
| Replay a button and assert a GPIO output | [GPIO test](docs/firmware-testing.md#test-a-gpio-response) |
| Replay USART1, capture RTT, or check audio | [Firmware testing recipes](docs/firmware-testing.md#use-your-own-firmware) |
| Model a carrier or write assertions in Rust | [Rust API](docs/rust-host.md) |
| See full firmware projects using Virtual Daisy | [Project examples](docs/firmware-testing.md#project-examples) |
| Reproduce the independent regression checks | [Reference captures](docs/reference-runner.md) |
| Work on the emulator | [Contributing](CONTRIBUTING.md) |

The v0.4 release uses `emulate` for firmware capture. The original Renode
commands are available in [v0.3.1](https://github.com/UnitedCode/virtual-daisy/tree/v0.3.1).

Virtual Daisy is [MIT licensed](LICENSE). The vendored CPU keeps its
[Apache-2.0 license and attribution](cpu/UPSTREAM.md). See [NOTICE](NOTICE).

<a href="https://0rwx.com/"><img src="https://0rwx.com/static/AI-X-dark.png" alt="0rwx X: AI made" width="100"></a>
