# Contributing

Start with a small failing firmware or register-level example. Include the board
revision, firmware SHA256, input/stimulus and the expected result. A manual section
or physical capture makes a useful oracle; a second copy of the implementation
does not.

## Run the checks

Use stable Rust. The tests for the emulator use checked-in captures from the
archived Renode tool.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked

# The CPU is a separate workspace.
cargo test --locked --manifest-path cpu/Cargo.toml \
  --no-default-features --features armv7em,fpv5-d16

# Executed ARM firmware tests.
rustup target add thumbv7em-none-eabihf
cargo test --locked --release --test arm_guests -- --ignored
```

For new comparisons, see [how to refresh the reference captures](docs/reference-runner.md#refresh-captures).

Use the release build for ARM guests: these tests interpret entire firmware
programs. Ordinary unit tests still run in the debug build, locally and in CI.

## Where changes belong

| Area | Location |
| --- | --- |
| CPU decoder/interpreter | `cpu/` — keep Apache-2.0 attribution |
| Physical board models and shared bus/cache behavior | `src/lib.rs`, `src/clock.rs`, `src/memory.rs`, `src/bus.rs` |
| Rust host and carrier contracts | `src/machine/` |
| Firmware probes | `guests/`, `tests/arm_guests.rs` |
| Independent regression captures | `tests/fixtures/reference/` |
| Instrument-specific controls and UI | The consumer project |

Write new implementation and tooling in Rust. Keep the default setup free of
host-specific paths. Avoid invented timing constants: label functional service
scenarios separately from measured device timing.

Changes to observable behavior need a regression check. For parity fixes, run
the same guest against both hosts and record intentional differences supported
by the hardware documentation. Preserve the actual input ELF and hashes when
collecting evidence. Passing emulator tests does not establish physical parity.

Contributions to Virtual Daisy's own code are MIT licensed; changes in `cpu/`
retain its Apache-2.0 license. See [NOTICE](NOTICE).
