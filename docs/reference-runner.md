# Renode reference captures

Virtual Daisy runs firmware with its Rust CPU and board models. The archived
v0.3.1 runner provides a separate comparison against Renode 1.17.0. Parity
checks exercise a second CPU and scheduler while sharing board models.
Physical timing and electrical behavior need measurements on a Seed.

## Model regression checks

The Rust tests replay the [checked-in reference captures](../tests/fixtures/README.md).
These checks work offline with the locked Rust dependencies and the ARM target
installed for the compiled guests.

```sh
cargo test --locked --test rust_probes --test reference_audio
rustup target add thumbv7em-none-eabihf
cargo test --locked --release --test arm_guests -- --ignored
```

The memory, flash, storage and interrupt probes run in `rust_probes`.
`arm_guests` builds the ARM CPU and peripheral fixtures. `reference_audio`
runs the two archived audio ELFs using the captured input and checks the
output against Renode.

## Refresh captures

Run **Refresh Renode reference captures** from GitHub Actions when comparing a
model change. The job builds the pinned reference tool from its own checkout
and publishes the firmware, input and output WAVs, timing reports and probe
records.

```sh
gh workflow run renode-reference.yml
```

For a local capture, use a separate checkout of [Virtual Daisy v0.3.1](https://github.com/UnitedCode/virtual-daisy/tree/v0.3.1)
and follow its [reference setup](https://github.com/UnitedCode/virtual-daisy/blob/v0.3.1/docs/reference-runner.md#running-firmware).
Run the archived `probe` command for the full reference suite. From the
current checkout, point the ARM and memory probe tests at the new result
directory.

```sh
VIRTUAL_DAISY_REFERENCE=/path/to/daisy-reference cargo test --locked --test rust_probes
VIRTUAL_DAISY_REFERENCE=/path/to/daisy-reference \
  cargo test --locked --release --test arm_guests -- --ignored
```

Keep the exact ARM guest sources and compiler when regenerating register
captures. Some checks compare instruction addresses as well as values. Review
any differences against the firmware, emulator and hardware documentation
before updating the checked-in fixtures.

## Compare stereo loopback

Run the same ELF and input WAV on both hosts. Use one board revision and the
same duration. `--timing renode` selects the reference-style schedule in the
Rust runner. The [archived loopback recipe](https://github.com/UnitedCode/virtual-daisy/blob/v0.3.1/docs/reference-runner.md#compare-stereo-loopback)
has the commands for producing both captures.

```sh
cargo run --release --locked --example compare_audio -- \
  rust/audio.wav renode/capture.wav --require-frame-span \
  rust/audio.timing.txt renode/capture.wav.timing.txt
```

The comparator checks the PCM bits, frame count and first and last frame
service timestamps. The reports measure virtual time.
