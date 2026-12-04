# Rust host parity

The Rust host runs unchanged ARM firmware against the same board, clock, memory,
cache and bus models used by the Renode host. The CPU is the vendored zmu
interpreter, not a Rust port of Renode.

**Functional comparisons pass for the cases below. Full physical-device or
cycle-for-cycle equivalence has not been established.**

## Current checkpoint

The Rust host boots the production Synthphone ELF on all three board profiles.
Twenty-two ARM tests pass with fresh Renode probe data in CI. Independent
QEMU fixtures check CPU behavior including
[interrupt masks and supervisor calls](#interrupt-masks-and-supervisor-calls-v0242).

Firmware can also use GPIO edge interrupts and WFE events, TIM2 compare
interrupts, ADC regular scans, I²C address probing and event interrupts, and
USART1 FIFO thresholds and receive-idle detection. The
[scope table](#supported-scope-and-remaining-limits) lists supported modes.

**Stereo loopback** matches sample for sample across the shared frames. The
80 ms captures use the same asymmetric stereo input and both DMA streams, with
zero CPU and FIFO errors on each board.

| Board | Rust frames | Renode frames | Identical stereo frames |
| --- | ---: | ---: | ---: |
| Rev4 | 4,997 | 4,996 | 4,996 |
| Rev5 | 4,996 | 4,995 | 4,995 |
| Rev7 | 4,998 | 4,996 | 4,996 |

The Rev5 [TX-interrupt loopback](#dma-bus-leg-handoff-v0248) also matches
all 4,997 frames across both runners.

**Production audio** still differs. In the latest Rev5 comparison with
[one-cycle pacing](#rev5-production-waveform), the Rust host emits 9,022
frames in 200 ms and Renode emits 9,023. Both runners report zero SAI FIFO
errors. The first sample difference is at frame 971, channel 0. The first
FFT block matches bit for bit before firmware writes it to the output ring.

**Keyboard MIDI** matches all 93 bytes in their original checkpoint windows in
the 350 ms Rev7 replay with
[one-cycle pacing and immediate ADC timing](rust-host.md#replay-keyboard-keyboard).
Scan counts and the 813-byte RTT log also match. Byte completion times differ
by up to 29.628 µs.

**Still open:** production waveform alignment and instruction/pipeline timing.
Physical audio, converter filters, electrical behavior and complete carrier UI
behavior need device validation. The historical checks below retain their
original firmware, stimulus and version context.

## Comparison coverage, updated 23 November 2026

Consumer firmware attachment exposed two additional missing paths. Keyboard
Keyboard's unchanged main ELF reaches `UQADD16`/`UQSUB16` in its drift clamp;
Synthphone's unchanged MIDI receiver uses byte reads of USART1 RDR. The Rust
host now executes the two saturating halfword operations and accepts byte and
halfword RDR/TDR accesses at their exact data-register addresses. Narrow control
register accesses remain outside the implemented contract.

`cpu/tests/device_dsp.rs` runs literal Thumb encodings, checks independent lane
results and unchanged NZCVQ/GE flags. `tests/rust_machine.rs` runs actual ARM
LDRB/LDRH/STRB/STRH instructions, checks receive consumption and verifies two
transmitted bytes remain 320 us apart at 31,250 baud. These tests establish the
emulator paths; complete device acceptance belongs to the project circuit labs.
Sources: [Arm instruction guide, UQADD16/UQSUB16](https://documentation-service.arm.com/static/5e7b6a6216d2907d594035c4),
[ST RM0433 USART registers](https://www.st.com/resource/en/reference_manual/rm0433-stm32h742-stm32h743-753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf).

Reference: Renode 1.17.0 macOS arm64 runtime, with the repository's pinned native
adapter. Infrastructure commit `066a7f13c052215632d469c995c89aea37c573b1`;
tlib commit `167decf9129758829762e582939128c0694e90d6`. Downloads are checksum-checked.
Guests were built with Rust 1.97.1 for `thumbv7em-none-eabihf`, Cortex-M7,
`opt-level=s`. Tests use the same guest sources, linker layout and stimuli.

| Executed firmware | Comparison |
| --- | --- |
| CPU faults and FPU | All 128 result words match for DTCM/shared SRAM stacks and lazy/eager FP saves. Includes division, alignment, MPU denied/XN access, NOCP, f64 arithmetic, FP identifiers/state, scalar/paired VMOV bit transfers, memory hints, literal loads and precise fault PCs. |
| Half-precision storage conversion | VCVTB/VCVTT convert directly between FP16 and binary32/binary64, preserving the other packed half. An ARM guest checks 6,144 register pairs, aliases and FPSCR. Restoring the reference's old double-half rejection must fault at the expected instruction. Numerical independence comes from the separate QEMU oracle below. |
| Fixed-point conversion | An ARM guest checks 40 QEMU-pinned boundary cases across all populated registers: 960 executions, including signed extension, unsigned saturation and fractional scaling. The separate 401,408-record oracle covers every legal fractional-bit count. |
| SysTick source selection | An ARM guest compares both CLKSOURCE settings against DWT cycles. The reference suite also restores the old core-only behavior as a required negative control. |
| Progress inside a translated block | A literal 128-NOP ITCM sequence checks progress before the block completes. A second sequence bounds short DWT intervals. Completed-block-only reporting and eight-cycle grouping at 64 MHz are both retained as failing controls. Fractional nanosecond phase is kept in Rust; neither backend has a calibrated M7 pipeline. |
| QSPI bus faults / DMA | Five fixtures: disabled mapping, valid DMA completion, controller disable, abort and aperture range error. Checks precise data/execute faults, escalation, flash key errors, TEIF/TCIF, EN, NDTR and interrupt delivery. |
| Demand instruction fetch | Valid prefixes execute; Thumb32 crossing the QSPI limit faults at the instruction's start; the faulting store does not occur; cached prefixes remain executable after controller disable. |
| SAI | Reset values, FIFO level, mute detect/clear and IRQ87 delivery. |
| SDRAM | Rows/banks, geometry BusFault, refresh error/clear and IRQ48. Activation, precharge, refresh and FIFO paths are exercised. |
| Vector faults | Ordinary, cached HardFault vector and enabled configurable faults. The original SRAM frame is reused and the original IRQ remains pending. |
| Interrupt transitions | Late arrival, equal priorities, nested preemption, tail chaining, interrupted return, lazy FP, PSP and FP+PSP. Checks handler order, frame addresses, EXC_RETURN, restored registers and exact frame-store counts. |
| Generated-code coherence | The original Thumb fixture checks dirty CPU code, DMA writes, separate I/D views, flash/RAM conflict eviction and explicit maintenance. All 15 result words match. |
| Internal flash | Erase/program completion, resumable STM/STRD writes, stale execution until invalidation and one-second modeled erase service. All 10 result words match. |
| QSPI persistence | Program/sector erase, controller-reset retention, cached data/execution, WFI/IRQ92 and timeout rescheduling after a kernel-clock change. All programmed, erased and cache result words match. |
| Writeback and interrupted loads | The original DSB, busy-vector and flash/shared-bus preemption programs preserve their frames and restart abandoned loads. DWT values are bounded independently; other result words match. |

These are assertions on firmware-written results, not just host counters or a
boot message. The Renode suite also runs its existing negative controls.
The Rust tests keep independent register expectations when no reference capture
directory is supplied.

Additional Rust tests cover all three revision straps, stereo ADC/DAC routing,
WM8731 DAC-only channel swap, RCC gates/resets, baud-paced USART1 TX/RX and overrun,
TIM2 update, SysTick clock selection, NVIC readbacks, keyed system reset, persistent
flash snapshots, malformed images and finite CLI budgets.

TIM2 regressions cover UDIS/URS, software updates, buffered PSC/ARR changes,
one-pulse stopping, a zero reload and UIF remapping. Batched clock advances must
agree with split advances across a pending prescaler change. The expectations
follow [RM0433, general-purpose timers](https://www.st.com/resource/en/reference_manual/dm00314099-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf),
CR1/EGR/PSC/ARR. CPU checks also cover every valid signed-bitfield width/offset
for representative positive/negative inputs, and reject invalid widths without
panicking. VMOV follows the [Armv7-M architecture manual](https://documentation-service.arm.com/static/606dc36485368c4c2b1bf62f),
A7.7.241–244; scalar words preserve the other half and paired moves allow odd S
registers while rejecting a pair beginning at S31.

Breakpoint regressions check HardFault/lockup delivery, the debug status bits,
DebugMonitor vector 12, priority masks/grouping and software monitor pending.
Without an explicitly installed semihosting handler, `BKPT #0xab` has the same
architectural behavior as other breakpoints. Unsupported semihosting operations
return to breakpoint fault delivery rather than panicking the host. These checks
follow the [Armv7-M manual](https://documentation-service.arm.com/static/606dc36485368c4c2b1bf62f),
B1.5.6, C1.5 and C1.6. They are independent CPU tests, not Renode comparisons.
Halting debug, hardware breakpoint comparators and monitor single stepping are
not implemented.

## Deliberate differences from the reference

### Half-precision conversion

The pinned Renode core rejects FP16/binary64 conversions and reports an ordinary
inexact binary32-to-half conversion as underflow. The adapter now calls the Rust
conversion kernel for all scalar half conversions. This makes the Renode guest
a check of decoding, register transfers and integration; it is **not an
independent numerical oracle** for these instructions.

QEMU 11.1.3 independently executed 331,776 conversion records. These include
every 16-bit encoding in IEEE and alternative-half formats, both full precisions,
all rounding/FZ/DN settings, NaN payloads, boundaries and sticky exception flags.
Both interpreter paths pass with native arithmetic enabled and disabled.
Binary64 narrows directly, avoiding intermediate binary32 rounding. Separate
checks cover IT conditions, disabled coprocessor access and unpopulated D registers.
The Cortex-M7 forms are specified in [Arm's instruction guide, section 3.11.6](https://documentation-service.arm.com/static/61efd6602dd99944d051417b).

The hardware manual takes precedence where the previous model is incomplete:

| Field | Rust behavior and comparison rule |
| --- | --- |
| ICSR pending fields | Reports enabled pending exception number and interrupt-pending state, with BASEPRI/FAULTMASK filtering and no PRIMASK filtering for VECTPENDING. The reference captures omit these fields. Transition/vector comparisons mask them; direct MMIO checks cover them. |
| FPCCR.THREAD | Retains that a lazy FP frame was allocated in Thread mode. Renode's transition capture clears this bit. The comparison excludes this bit and separately requires the documented value. |
| Nested interrupt's stacked PC | A timed arrival can stop at a different instruction of the same polling loop because CPU instruction timing differs. The test requires valid probe code, the interrupted handler's IPSR, restored state and the expected handler order; it does not require the same polling-loop instruction. |
| DWT probe timestamps | Writeback/vector and interrupted-load probes compare architectural results and independently require the specified before/after service boundaries. Their absolute DWT samples are excluded from equality because instruction costs differ. |

The first two follow ST's [PM0253 programming manual, Rev6](https://www.st.com/resource/en/programming_manual/pm0253-stm32f7-series-and-stm32h7-series-cortexm7-processor-programming-manual-stmicroelectronics.pdf),
ICSR Table53 and FPCCR Table96. The NVIC clear-register reads use the same
positive enabled/pending bits as the set-register reads; writing zero has no effect.

## Real firmware check

The frozen Synthphone ELF has SHA256
`6282df022fa18ec4f9ce22ab33bc3f4c2a66e82df7a9a4ac89d7d52464866ec6`.
Each run executes 200 virtual ms with the same 220 Hz, 0.15-amplitude recording
at 48,014 Hz, interpolated onto the derived serial clock. The display carrier
acknowledges I²C address `0x3c`; it does not validate OLED pixels or the complete UI.

| Board | Rust frames | Renode frames | First signal frame, Rust / Renode | Unshifted sample RMS error |
| --- | ---: | ---: | ---: | ---: |
| Rev4 | 9,497 | 9,515 | 536 / 487 | 0.109911 |
| Rev5 | 9,011 | 9,032 | 537 / 478 | 0.129409 |
| Rev7 | 9,497 | 9,515 | 536 / 487 | 0.109911 |

All six runs report zero CPU faults and zero SAI FIFO overruns/underruns.
Both Rust output channels stay finite and within full scale. The final 4,096
samples have RMS above 0.005 and no silent 256-sample block.
**These checks pass; the waveforms do not match at the same serial-frame index.**
Frame counts include startup, rather than discarding the differing beginning.

Two reference corrections matter for interpreting this result:

- Renode now follows the modeled RCC core clock, starting at 64 MHz, rather than
  running at a fixed 480 MIPS. This changed the Rev5 100 ms count from 4,731 to
  4,728 frames, explaining only three frames of the original gap.
- Its NVIC adapter now honors SysTick's selectable core/8 source. The upstream
  model forced CLKSOURCE high, ignoring this firmware's external-clock request.
  At 200 ms, correcting that changed Rev5 from 9,547 to 9,032 frames and reduced
  the Rust/reference startup gap from 536 to 21 frames. An independent ARM clock
  test and an old-model negative control guard the correction.

A separate, unshipped diagnostic forced ordinary Rust instruction retirement to
one cycle while retaining bus waits and exception costs. With the same Rev5 ELF
and input, the unshifted RMS error fell from 0.129409 to 0.007027; the first signal
moved from frame 537 to 488, versus reference frame 478. This establishes that
instruction pacing materially affects this comparison. It does not explain every
remaining difference or validate a one-cycle Cortex-M7 model. Production retains
its instruction costs. Neither backend models the full M7 pipeline.

No microphone, audio playback or physical device was used. Audio quality,
complete UI behavior and physical-device timing remain unverified.

### Newer compiler's fractional-clock regression

The current production ELF, built with Rust 1.100, has SHA256
`dcb44da90f428f7b7cd611acc1933e62771ff84e8622b21034ae48a8fa3f10ca`.
Its float-to-integer casts use FPv5 `VMAXNM`/`VMINNM`. Version 0.2.1 lacked
these instructions, and an incorrect generic MCR2 decode mask silently accepted
them as no-ops. That made the PLL fractional numerator zero: Rust reported
48,160.173 Hz while Renode programmed FRACN=827 and reported 48,187.487 Hz.

Version 0.2.2 implements both precisions and corrects the decode mask. The same
unmodified ELF now writes `PLL3FRACR=0x19d8` and derives exactly
`3256703125/67584` Hz on Rust, matching the reference. The earlier Rust 1.97.1
firmware comparisons above remain valid; their cast sequence did not use the
missing instructions.

An independent QEMU Cortex-M7 program supplies 7,296 bit-exact min/max result
and FPSCR records, including signaling/quiet NaNs, both zeros, denormals,
infinities and FZ/DN controls. Both interpreter execution paths pass with
native arithmetic on/off. Semantics follow the [Armv7-M manual](https://documentation-service.arm.com/static/606dc36485368c4c2b1bf62f),
A2.5 FPMinNum/FPMaxNum and A7.7.237. Unsupported coprocessor transfers now
raise NOCP or undefined-instruction faults instead of succeeding silently.
The vendored CPU is revision 0.1.31. Generated tables check their revision and
feature profile, and use deterministic ordering. Normal Rust builds emit an
`rlib`; the reference runner requests its C ABI library explicitly.

### Nonfused multiply-accumulates

The existing nonfused VMLA/VMLS/VNMLS/VNMLA implementation passes another
49,152 independent QEMU result/FPSCR records. Both precisions, all rounding and
flush/NaN controls, clear/sticky flags and both execution paths are covered with
native arithmetic on/off. These instructions are present in the production
firmware. The audit found no arithmetic mismatch in this corpus; it does not
explain the remaining waveform difference.

### Precision conversions

Single/double precision VCVT instructions now use integer-backed IEEE conversion
instead of host casts. An independent 32,768-record QEMU oracle checks both
directions, all rounding/FZ/DN combinations, signed NaN payloads, subnormal and
overflow boundaries, ties and sticky flags. Both execution paths pass with native
arithmetic on/off. Separate checks cover every legal register pair and source/
destination overlap. The old conversion lost exception flags and ignored the
configured rounding and flush behavior.

The full CPU suite also runs with FPv4-SP, FPv5-SP and no FPU. Unsupported
double-precision arithmetic and FPv5-only selection/rounding instructions must
decode as undefined in the corresponding profiles; the tests keep positive
expectations where supported. The FPv4 scope follows
[ST PM0214, floating-point instruction table](https://www.st.com/resource/en/programming_manual/DM00046982-.pdf).

### Matched current-firmware audio

A separate one-second Rev5 comparison uses that same Rust 1.100 ELF and the
exact `tone.f32le` input retained by the [successful reference CI job](https://github.com/UnitedCode/synth-phone-e-v2-rust/actions/runs/45105129094/job/137464538550):
224.492958 Hz at amplitude 0.2, timestamped at 48,014 Hz. Both hosts interpolate
that serial input onto the derived SAI clock. Rust uses v0.2.3's default timed
runtime with an explicit display-address sink. The reference job uses v0.2.2;
v0.2.3 changes only its host watchdog, not the shared models.

| Observation | Rust | Renode |
| --- | --- | --- |
| Output frames, including startup | 47,562 | 47,582 |
| First frame above 1e-7 | 518 | 483 |
| Derived sample clock | `3256703125/67584` Hz | `3256703125/67584` Hz |

Both complete without CPU fault flags or SAI FIFO errors. The stereo float32
comparison over 47,562 overlapping frames still has **0.165762603 unshifted RMS
error** and 0.271650553 peak absolute error on normalized samples. Skipping the
first 10,000 frames leaves 0.168667254 RMS error; discarding startup does not make
the waveforms match.

The first 4,096-frame diagnostic window reaches 0.021187815 channel-0 RMS error
with a -256-frame right offset. A later window reaches 0.018752754 at +1,494
frames. These short-window searches do not establish a unique delay for a
periodic tone or explain every difference. They are not parity passes. The clock
regression is fixed; exact DSP output and instruction/interrupt pacing still need
further comparison.

A second unshipped one-cycle diagnostic used this exact newer ELF and input.
It produced 47,565 frames, onset at frame 487, and 0.019424766 unshifted RMS
error (0.054696441 peak). Fault and FIFO flags remained clear. This independently
confirms a material pacing contribution for the current firmware. Production
retains its instruction costs; the diagnostic is not a calibrated M7 model or
a waveform parity pass.

The later fractional-progress reference adapter removes whole-cycle grouping
without fitting the waveform. A 200 ms nonperiodic-input comparison still has
9,012 Rust frames versus 9,037 reference frames, with onset at 1,794 versus 1,746.
Unshifted RMS error is 0.180121244 (peak 0.385588408). The first 4,096-frame
constant-offset diagnostic reaches 0.013076096 channel-0 RMS at -48 frames.
Neither this accounting correction nor an offset search establishes waveform
parity. The exact same firmware/input is retained for the next pacing comparison.

### FPv5 rounding and integer conversions

An independent Cortex-M7 QEMU guest adds 39,680 bit-exact result/FPSCR records
for VRINT A/N/P/M/Z/R/X, VCVT A/N/P/M, and existing VCVT/VCVTR integer
conversions. The tests cover both precisions, signed/unsigned destinations,
ties, integer bounds, very large integral values, tiny binary64 inputs, NaNs,
infinities, all applicable FPSCR rounding modes, FZ/DN and sticky exceptions.
Both execution paths pass with native arithmetic on/off. Separate register
tests cover all source/destination pairs, aliasing and the D16 register limit.

These checks found missing instruction decodes, inverted nearest-even integer
ties, overflow reported as OFC instead of IOC, and large/tiny operand errors
in the older generic integral conversion. The implementation now rounds the
encoded IEEE significand directly. Semantics follow
[ST PM0253 Rev6, sections 3.11.33–35](https://www.st.com/resource/en/programming_manual/DM00237416.pdf).
This establishes the tested instruction behavior; it does not settle audio
pacing or the remaining instruction coverage.

Floating-point register-boundary checks also cover every valid single-register
stack list and actual VPUSH/VPOP memory transfers, including untouched words,
registers, FPSCR and stack restoration. Oversized counts are rejected without
integer wraparound in debug and release builds. Raw D16–D31 encodings are
rejected before register conversion can alias them onto D0–D15. Single-only
profiles retain doubleword load/store/move operations but reject double-precision
arithmetic and immediate constants. The register-bank distinction follows
[PM0253 section 4.7](https://www.st.com/resource/en/programming_manual/DM00237416.pdf)
and [Arm's VMOV immediate encoding](https://support.arm.com/documentation/ddi0406/c/Application-Level-Architecture/Instruction-Details/Alphabetical-list-of-instructions/VMOV--immediate-).

A further 61,440 independently executed QEMU records check binary32/binary64
add, subtract, multiply, divide and square root under all four rounding modes,
FZ/DN combinations, clear/sticky flags and boundary/random operands. Both
execution paths pass with native arithmetic enabled and disabled. These caught
incorrect inexact flags for exact results and extreme-operand stalls in the old
generic numerical fallback.

The fallback now uses the [pure Rust LLVM APFloat port](https://github.com/rust-lang/rustc_apfloat),
with ARM NaN priority, FZ, before-rounding tininess and finite-overflow flags
applied explicitly. Square root uses an integer restoring algorithm and exact
remainder rounding. Guarded native arithmetic remains available. These are
instruction-level checks; they do not establish complete FPU or waveform parity.

Fused arithmetic has another 49,152 executed QEMU result/FPSCR records for
VFMA/VFMS/VFNMS/VFNMA in both precisions. All rounding/FZ/DN modes pass on both
execution paths with native arithmetic on/off and sticky-flag replay. Separate
checks cover register aliases, high registers, instruction size and bank limits.
These found a missing VFNMA decode, tiny binary64 results disappearing, incorrect
exception flags, and the wrong NaN sign in VFMS. Fused operations now use one
APFloat rounding step. Boundary checks include an overflowing product canceled
by its addend and a tiny product perturbing the normal/subnormal boundary.

Fixed-point VCVT had been decoded as integer conversion, treating fraction bits
as a source register. It now has a separate decoder and executes both precisions,
signed/unsigned 16/32-bit fixed values, and every legal scaling immediate.
Floating-to-fixed truncates and saturates at the selected integer width; signed
results extend through the full destination register. Fixed-to-float uses
nearest-even rounding and exact power-of-two scaling. The old generic division
helper introduced error at 19 fraction bits, including an incorrect inexact flag
for an exactly representable result.

QEMU independently executed 401,408 records with boundary/seeded inputs and all
FPSCR rounding/FZ/DN combinations. Both interpreter paths pass with native
arithmetic on/off and sticky flags. Register checks cover every legal encoding;
invalid fraction fields and unpopulated double registers remain undefined.
The legal 0–16/1–32 fraction ranges and extension behavior follow
[Arm's fixed-point conversion guide](https://documentation-service.arm.com/static/5e7b6a6216d2907d594035c4), C4.8,
and the [Cortex-M7 guide](https://support.arm.com/documentation/dui0646/c/The-Cortex-M7-Instruction-Set/Floating-point-instructions/VCVT-between-floating-point-and-fixed-point).

## Saturation and PSR integration

USAT, SSAT16 and USAT16 now execute. The existing SSAT and these additions pass
520,192 independently executed QEMU records: every saturation width, legal
scalar shift, representative lane/boundary/seeded inputs, sticky Q, and unchanged
NZCV/GE. Both execution paths pass. DSP-only halfword forms remain undefined in
base Armv7-M; CI now checks that profile separately. A standalone ARM guest tests
15,680 legal source/destination pairs, including LR and aliases.

QSUB, QDADD and QDSUB now execute alongside QADD. Another 8,192 independent
QEMU records cover all four word operations, signed boundaries, seeded operands
and sticky Q with unchanged NZCV/GE. Doubled forms saturate the second operand
before the final add/subtract; either saturation sets Q, even when the final
result fits. Both execution paths check every legal register triple and aliases.
The standalone saturation guest includes all four operations in its register
matrix. SP/PC operands fault, skipped conditions preserve state, and base
Armv7-M rejects these DSP-only encodings.

All 36 packed add/subtract forms now execute: signed/unsigned normal,
saturating and halving byte/halfword operations, including ASX/SAX exchange.
Another 73,728 independent QEMU records check lane results and APSR fields.
Normal forms replace GE from the full lane result; packed saturation and halving
preserve all flags, including Q. This differs from scalar saturation.
Tests cover every legal register triple, aliases, skipped conditions, invalid
registers and reserved encodings. The standalone ARM guest includes every form.
UADD8 keeps its typed instruction representation and uses the same lane kernel.
See [Arm's packed arithmetic definitions](https://arm-software.github.io/acle/main/acle.html#simd32-intrinsics).

The expanded guest found two reference defects: unsigned halfword subtraction
sign-extended its operands before computing GE, and exchanged halfwords wrote
GE to the opposite lane pair. Native adapter revision 16 corrects the existing
C operand representation and GE packing. The reference arithmetic remains
independent of Rust's lane kernel. A saved capture from revision 15 must fail
the register gate at UASX's APSR check.

### DSP multiply and absolute differences

The scalar multiply audit covers 28 forms with 229,376 independent QEMU
records. Eighteen previously missing forms now execute: dual-halfword multiply,
word-by-halfword multiply, their accumulates, high-word accumulates/subtracts,
and byte absolute differences. Rounded high-word forms wrap their intermediate
64-bit sum; Q changes only for the specified overflowing add/accumulate forms.
Both interpreter paths check every legal register and accumulator alias. The
ARM register matrix includes all 28 forms, raising its total to 15,680 cases.

The audit also found that SMULL widened negative operands as unsigned values.
It now sign-extends before multiplication. Another 2,048 QEMU records check
negative/boundary/seeded inputs and preserved flags; register tests cover all
legal output/source assignments and aliases. The architectural ARM guest checks
the pinned negative product before its fault probes. Invalid SP/PC operands and
equal output registers fault. Instruction semantics follow
[Arm's multiply guide](https://documentation-service.arm.com/static/61efd8352dd99944d05142d1), section 3.6.

### Long multiply-accumulates

UMAAL and the eight signed halfword/dual long-accumulate forms now execute.
Another 292,864 QEMU records cover all 13 long multiply forms, including the four
existing base instructions, boundary/seeded operands, accumulator carries/wrap
and preserved APSR fields. Both execution paths check every legal output/source
assignment and aliases. Base Armv7-M rejects the nine DSP-only forms.

A separate ARM guest checks 33,124 register cases across both hosts. It includes
all distinct output-register pairs, every legal second source including LR, and
overlap with its fixed first source. Its instruction trampoline sits separately
from the guest's executable code. Invalid SP/PC and equal output registers fault
consistently across the long instruction families.

That guest exposed three additional Rust bugs. A literal load into PC advanced
another four bytes after branching, and MSR's field masks for GE or combined
APSR fields fell through to branch decoding. EPSR MRS reads also leaked GE bits.
These paths are corrected. Another 768 QEMU records check PSR field masks, aliases,
privileged/unprivileged writes, and read-as-zero EPSR fields. A separate ARM guest
checks 48 pinned cases and requires GE preservation through SVC and return.

The pinned reference omitted GE from its xPSR state transfers and MRS results,
ignored MSR field masks, and required privilege for APSR writes. Native adapter
revision 15 repairs GE storage and uses the Rust PSR field kernel. This checks
integration; QEMU provides independent status-register expectations. Restoring
the old reference PSR behavior must fail the saturation guest's flag check.
The rules follow [Arm's saturation instructions](https://documentation-service.arm.com/static/61efd8352dd99944d05142d1),
sections 3.7.1–2, and [ST PM0253](https://www.st.com/resource/en/programming_manual/DM00237416.pdf),
the core-register summary and MRS/MSR descriptions.

## Startup clock observations

### Uncached instruction service (v0.2.24)

The Rust host requested the same modeled instruction service twice for the two
halves of a Thumb-32 word. It now holds both halves from one service when they
fit within the same line. A word crossing the line boundary still needs its
second transaction. Checks cover transaction counts, holding a fetched word
through a physical-code change, and seeing new uncached bytes on the next
instruction.

The reference previously charged uncached service per translated block/line.
It now uses one-instruction blocks for uncached executable memory. Cached code
keeps ordinary translated blocks; QSPI retains its precise single-instruction
policy. A policy query must not issue bus traffic. Explicit ELF program headers
also keep the probe's ITCM and AXI code in separate, bounded load segments.

The same ARM probe executes 128 narrow and 128 wide NOPs from uncached AXI SRAM.
Baseline-subtracted DWT results are:

| Host | Thumb-16 cycles | Thumb-32 cycles |
| --- | ---: | ---: |
| Rust | 768 | 768 |
| Reference | 631 | 630 |
| Saved old reference policy | 184 | 224 |

The width gate rejects the old capture. Absolute counts still differ: Rust
advances stalled CPUs in whole cycles, while the reference uses fractional MIPS
progress. This checks the declared service model, not M7 pipeline latency.

With the same production ELF and nonperiodic input, the first serial-frame gap
is now 103,637 ns, down from 504,872 ns. At 200 ms Rust produces 9,018 frames and
the reference 9,023, compared with 9,012 and 9,037 before these changes. First
frame edges are 12,860,390 ns and 12,756,753 ns respectively.

Waveform parity remains open. Unshifted RMS difference is 0.180187767, compared
with 0.180121244 before the fetch changes. The signal onset still differs by
about 49 frames at a 0.000001 threshold. Closer startup clocks do not establish
matching audio processing or physical-device behavior.

### Earlier measurements

The same unchanged production ELF and nonperiodic recording were rerun with
clock observations enabled on 23 November 2026. The native, reference and private
pacing-control WAVs each remain byte-identical to their earlier captures.

| Host | First running interval, ns | First serial-frame edge, ns | Frames at 200 ms |
| --- | ---: | ---: | ---: |
| Rust, normal instruction costs | 12,963,872 | 12,984,625 | 9,012 |
| Pinned reference | 12,459,000 | 12,479,753 | 9,037 |
| Private one-cycle retirement control | 12,915,474 | 12,936,227 | 9,015 |

The ordinary Rust first-frame edge is 504,872 ns later than the reference. The
private control still starts 456,474 ns later. This separates startup clock
activation from the later signal-processing delay; changing instruction costs
alone does not remove the startup gap. The control is not shipped.

The timestamps describe the rational clock model since its last reset. They are
not a trace of the enable-register write or calibrated silicon startup time.
The reference observes configuration on one-microsecond ticks; native execution
advances at instruction and bus-service boundaries. A native instruction ended
this run at 200,000,003 ns, three ns beyond the requested boundary.

## Supported scope and remaining limits

| Area | Current scope |
| --- | --- |
| Seed revisions | Rev4/AK4556, Rev5/WM8731 and Rev7/PCM3060. No Seed2 DFM or Seed3 profile. |
| CPU timing | Interpreter cycle counts and coupled functional bus service. No calibrated M7 pipeline, dual issue, speculation, store-buffer overlap or exception-entry latency. Startup frame counts and arbitrary timed interrupt PCs can differ. |
| CPU instruction coverage | Thumb interpreter with the tested DSP/FPv5 cases above, including half-storage and fixed-point conversions. Complete ISA coverage has not been established. |
| SysTick silicon scope | Selectable core and core/8 clocks, matching revision V. Earlier revision-Y behavior without the /8 divider is not a selectable silicon profile; see [ES0392](https://www.st.com/resource/en/errata_sheet/es0392-stm32h747xibixg-device-errata-stmicroelectronics.pdf), SysTick external-clock erratum. Board codec revisions do not identify the die revision. |
| Audio | Stereo serial PCM, codec routing/power/mute and validated clocks. Exact rational rate is recorded. Converter analog noise, clipping curves and complete filter coefficients/rounding are not modeled. |
| Memory | Populated H750 memories, shared cache/fabric, FMC SDRAM, internal flash and external IS25LP064A controller/chip models. Retention, electrical signal integrity and physical contention timing are unverified. |
| General peripherals | GPIO A–K with EXTI lines 0–15, DMA1 word transfers for SAI and explicit requests, USART1 eight data bits with selectable baud and stop bits, TIM2 edge-aligned counting with update and compare IRQs, PWM, latched compare levels and toggle output, blocking seven-bit I²C1/2 master reads and writes, and finite software ADC1/2 regular sequences. Other modes and peripherals require models. |
| Reset | Keyed SYSRESETREQ and modeled RCC controller resets. Reset transient timing, brownout and the boot ROM are not modeled. |
| Carrier hardware | Supplied by each project through `Carrier`; no implicit screen, keypad, pots, USB or Bluetooth device. |
| Physical acceptance | No independent real-board trace/audio captures have been compared. Reports retain `hardware_equivalence=UNVERIFIED`. |

Unsupported modeled configurations produce errors. This is not a promise that
every possible STM32H750 access is implemented. See [conformance notes](conformance.md)
for model-level details and primary sources.

## Test your setup

This check builds a small Rev5 guest and plays known stereo samples through
both SAI DMA streams. It requires the Rust ARM target. The test checks the
16-frame loopback delay, sample order, exact serial rate and FIFO errors.

```sh
rustup target add thumbv7em-none-eabihf
cargo test --locked --release --test arm_guests full_duplex_dma_preserves_stereo_frame_order -- --ignored
```

To save and compare WAVs from both backends, follow the
[Renode loopback instructions](reference-runner.md#compare-stereo-loopback).

## Reproduce

```sh
rustup target add thumbv7em-none-eabihf
cargo test --locked --release --test arm_guests -- --ignored
```

For a fresh cross-backend comparison, run the reference `cpu` command with an
explicit runtime, output directory, firmware ELF and board profile (see
[reference setup](reference-runner.md)), then:

```sh
VIRTUAL_DAISY_REFERENCE=/path/to/reference-results \
  cargo test --locked --release --test arm_guests -- --ignored
```

The original hand-generated Thumb programs need no ARM compiler:

```sh
cargo test --locked --test rust_probes
```

Use the reference runner's `probe` command for those captures, then set
`VIRTUAL_DAISY_REFERENCE` for both `arm_guests` and `rust_probes`. A `cpu`-only
reference directory does not contain the legacy memory/storage captures.

An optional Synthphone consumer check feeds deterministic serial PCM on Rev4,
Rev5 and Rev7 and checks both output channels, fault flags and FIFO status:

```sh
VIRTUAL_DAISY_FIRMWARE=/path/to/synthphone.elf \
VIRTUAL_DAISY_AUDIO_OUT=/path/to/new-capture-directory \
  cargo test --release --locked --test firmware_audio -- --ignored --nocapture
```

The output directory is optional and must be new. When provided, it retains the
ELF/hash, input WAV, each board's output WAV and memory/status reports. This uses
an explicit I2C display sink; it does not inspect pixels or open host audio.
The test is ignored in ordinary CI because the firmware belongs to its consumer
project. It is a finite capture, not a real-time host-performance test.
Set `VIRTUAL_DAISY_AUDIO_BOARD=rev5` to check just one supported board.
Set `VIRTUAL_DAISY_EXPECTED_AUDIO_HZ` to an independently established firmware
rate to require agreement within one ppm. Captures retain PLL3 register values
alongside the derived rate; a broad 47–49 kHz check alone misses this regression.

The recording is timestamped at 48,014 Hz. Both backends interpolate onto the
derived SAI clock; the Rust `input_at_rate` queue is checked sample-for-sample
against the original reference interpolator, including fractional clocks,
stereo data, empty input and chunked refills. `input` still means one queued
serial frame per SAI frame. Treating these two input modes as interchangeable
would introduce a pitch/phase difference before the firmware processes anything.

Compare saved stereo float32 WAVs without playing audio:

```sh
cargo run --release --locked --example compare_audio -- rust.wav reference.wav
```

The report preserves different frame counts and the unshifted error. A separate
offset search diagnoses constant delays; it does not establish timing parity.
A single tone cannot identify a unique delay because its waveform repeats.

Add `--require-exact-overlap` after the paths to make the command fail if any
overlapping channel sample differs at its original frame index. Recorded lengths
can differ. Run without the flag to inspect differences without a failed exit.

Use `--require-identical` to require equal frame counts and PCM bits. To also
check the first and last frame service timestamps, keep the timing reports and run:

```sh
cargo run --release --locked --example compare_audio -- \
  rust/audio.wav renode/capture.wav --require-frame-span \
  rust/audio.timing.txt renode/capture.wav.timing.txt
```

The command prints the two timestamp differences as Rust minus Renode in
nanoseconds. The reports record the first and last frame services only.

The reference directory must come from this guest revision and compiler build:
exact instruction addresses are intentionally compared. Keep its copied ELF,
hashes, `.host.log`, result binaries and model reports together.


### Rotated extensions and packing (v0.2.25)

The Rust CPU now implements the missing SXTAB, SXTAH, SXTAB16, SXTB16 and UXTAB16
forms at all rotations. UXTAB and UXTB16 are correctly restricted to DSP profiles;
base sign/zero extensions remain available on Cortex-M3. The independent QEMU
corpus adds 229,376 records across 112 extension/packing encodings, including all
PKHBT left shifts and PKHTB arithmetic right shifts (encoded zero means 32).
Both execution paths check every legal register assignment, aliases, unchanged
registers/APSR and skipped IT instructions. Invalid SP/PC operands fault before
writes. The same ARM guest now checks 37,632 register pairs against QEMU-pinned
results in both backends. Its longer run budget accommodates additional cases;
it does not calibrate CPU timing. These instructions preserve Q and GE.

Instruction semantics follow the [Cortex-M7 instruction guide](https://documentation-service.arm.com/static/61efd8352dd99944d05142d1),
section 3.8. This closes the audited extension gaps; it does not establish full
instruction, peripheral, audio-waveform or hardware timing parity.


### Event waits (v0.2.26)

WFE and SEV previously acted as no-ops. The Rust CPU now keeps the single event
latch: SEV coalesces events, WFE consumes a latched event or sleeps, and external
events wake WFE without waking WFI. Reset clears the latch and sleep state.
Exception return and preemptible asynchronous exceptions set the latch.
SEVONPEND signals new pending transitions, including disabled interrupts;
reasserting an already pending bit or enabling SEVONPEND after the transition
does not create another event. A PRIMASK-masked enabled interrupt wakes WFI;
without SEVONPEND it does not wake WFE. Both widths and execution paths are
checked, including skipped conditional instructions and preserved APSR.

A host-driven ARM guest stops at nine checkpoints. It distinguishes disabled
pending edges, repeated pending writes, SCR changes, explicit events, masked
interrupts, event retention through WFI and the exception-return event. Both
backends execute the same guest and stimuli. The reference's WFE/SEV-as-no-ops
option is a required failing control. This brings the executed ARM suite to
15 guests. CPU 0.1.16 adds event state to transactional rollback; decoder 15 and
native adapter 16 are unchanged.

The contract follows [Arm's event-register explanation](https://support.arm.com/documentation/ka001269/latest/)
and the [Cortex-M7 guide, power management and WFE/WFI](https://documentation-service.arm.com/static/61efd8352dd99944d05142d1).
This models digital sleep/wakeup behavior. WIC power states, electrical event
inputs, debug halt and physical wake latency remain outside the verified model.

The new event guest also exposed a reference defect. Its pending callback passed
`IsInterruptTargetNonSecure` directly to `SecurityBanked.Get(secure)`. On M7 this
selected the unused SCR bank, suppressing disabled-interrupt events. The managed
adapter now inverts that boolean and verifies the exact pinned patch site at
startup. `tests/fixtures/events_legacy_reference.bin` retains the failed capture.
The Rust event implementation is independent of this reference correction.


### Unprivileged transfers (v0.2.27)

Five unprivileged load forms previously faulted as undefined instructions. Their
three store counterparts incorrectly used the caller's privileged MPU access.
All eight now execute with unprivileged data permissions while retaining the
caller's actual CONTROL, exception mode and fault-delivery context. Rt=Rn loads,
SP bases, LR data registers, every imm8 offset and unchanged APSR are checked.
A 262,144-record QEMU oracle independently pins results and eight-byte memory
guards. All nineteen earlier numerical datasets regenerate unchanged.

A new ARM guest checks 74 cases: seven MPU permission settings, aligned and
unaligned transfers, CCR.UNALIGN_TRP, and USERSETMPEND-controlled STIR writes.
It checks results, untouched bytes, APSR, exact CFSR/MMFAR and the original base
register. The default MPU background does not grant unprivileged access. The
STIR path now retains disabled pending IRQs instead of making them eligible.
The executed ARM suite now has sixteen guests. CPU 0.1.17 uses decoder revision 16.

The reference passed the numerical/MPU cases but incorrectly allowed a user
STIR write with the MPU disabled and USERSETMPEND clear. Native adapter 17 checks
fixed PPB permissions using the access's user MMU index even in privileged
software's STRT/LDRT. It uses a one-use translation for the STIR exception so
permission changes cannot leave a writable user page. Saved native/reference
captures retain the old failures. The Rust and native implementations remain
independent. See the [Cortex-M7 guide](https://documentation-service.arm.com/static/61efd8352dd99944d05142d1),
sections 3.4.4, 4.2.8 and CCR.USERSETMPEND/UNALIGN_TRP. This validates functional
protection behavior; physical bus protection and latency remain unverified.


### Integer division overflow (v0.2.28)

SDIV of signed MIN by -1 previously panicked the Rust host even in a release
build. It now returns 0x80000000, matching independently executed ARM results.
SDIV/UDIV also reject SP/PC operands before side effects. A 4,096-record QEMU
oracle covers boundary/seeded pairs, zero divisors with trapping disabled,
signed truncation and preserved flags. Both paths check every legal register
triple and aliases; separate tests verify CCR.DIV_0_TRP and skipped conditions.

The architectural ARM guest appends MIN/-1, -7/3, unsigned MAX/3 and an untrapped
zero divisor to its existing results. It now captures 104 words; earlier 100 slots
and exception counts retain their meaning. Both backends run the same guest
under DTCM/shared-SRAM and lazy/eager-FP configurations. CPU 0.1.18 keeps decoder revision 16
and native adapter 17; retirement costs remain unchanged and uncalibrated.
All twenty earlier numerical datasets regenerate unchanged. Semantics follow
the [Cortex-M7 instruction guide, SDIV/UDIV](https://documentation-service.arm.com/static/61efd8352dd99944d05142d1)
and the independent QEMU corpus. No hardware division latency is claimed.

### Fractional wait deadlines (v0.2.29)

The Rust host retained fractional nanoseconds when advancing the CPU but
discarded them when converting a peripheral deadline back to CPU cycles. Some
waits therefore advanced one cycle too far. The inverse calculation now uses
the retained phase. RCC writes that leave the core rate unchanged also retain
that phase, including peripheral gate and audio-clock writes.

Two tests failed before the fix. One independently advances the chosen number
of cycles and requires the deadline to be reached on the first eligible edge,
across four integer/fractional rates, 32 starting phases and 256 short waits.
The other checks elapsed time across an unrelated GPIO clock-gate write.
Instruction retirement costs, CPU 0.1.18, decoder 16 and native adapter 17 are
unchanged.

For the fixed nonperiodic production input at 200 ms, the first Rust SAI frame
moves from 12,860,390 ns to 12,824,084 ns. The reference remains at 12,756,753 ns:
the gap falls from 103,637 ns to 67,331 ns. Rust produces 9,020 frames versus
9,023 in the reference, at the same exact rational sample rate and with no CPU
faults or FIFO errors. This does not establish waveform agreement. The 4,000-frame
comparison still finds a 48-frame offset and an aligned RMS difference of
0.012813561881. Physical pipeline and converter timing remain unverified.

### Cortex-M7 control register (v0.2.30)

The Daisy host now gives CCR its M7 reset value, 0x40200. BP and STKALIGN stay
set after writes; reserved fields ignore writes. Other CPU profiles retain
their existing configurable stack alignment. The effective CCR value reaches
the memory model, so reserved input bits cannot change its cache behavior.

Two tests failed before the fix: reset/readback and an executed SVC after
software wrote zero to CCR. The latter starts with SP offset by four bytes and
checks an eight-byte-aligned exception frame, stacked xPSR bit 9, the restored
SP and a clear fault status. Reset and all three board profiles are also checked.
The architectural ARM guest appends four readbacks and the same alignment
exercise, bringing its capture to 112 words. Its extra basic frame adds eight
shared-stack writes: lazy/eager totals are now 144/360.

The old reference returned zero on reset and also allowed STKALIGN to be
cleared. Native adapter 18 now applies the M7 contract independently in reset
and CCR access; its existing exception stacker performs the alignment. No
Rust exception implementation is shared with it. CPU 0.1.19 keeps decoder 16
and unchanged retirement costs. The contract follows the
[Cortex-M7 guide, sections 2.3.7 and 4.3.7](https://documentation-service.arm.com/static/61efd8352dd99944d05142d1).
This checks register and exception behavior, not physical branch-predictor
timing.

### Reserved FPSCR bits on exception return (v0.2.31)

VMSR already masked reserved FPSCR bits, but extended exception return copied
the saved word without that mask. A handler could therefore introduce reserved
bits through the frame. The generic FP exception helper also treated six of
those bits as exception enables and could panic the host.

Exception return now uses the same writable mask as VMSR. Cortex-M floating-point
exceptions accumulate status without enabling that host trap. The helper test
failed with a panic before the fix. The architectural guest independently failed
when its handler set every reserved FPSCR bit in the saved frame; restored
FPSCR must retain the valid rounding control and discard those bits. It checks
both stack regions and lazy/eager preservation without changing the 112-word
capture or frame counters. The classic native reference also preserved those
reserved bits. Adapter 19 masks them in its own FPSCR writer before updating
its floating-point state. The old failing capture is retained. No Rust FP
exception implementation is shared with that correction. Decoder 16 is
unchanged; CPU version is 0.1.20.

The register fields follow the
[Cortex-M7 guide, section 4.7.4](https://documentation-service.arm.com/static/61efd8352dd99944d05142d1).
This fixes exception-state handling; floating-point execution latency remains
uncalibrated.

### Core encodings and memory hints (v0.2.32)

PLI previously decoded as an undefined instruction. Some unallocated memory
hints instead reached a data-load path with PC as the destination, where they
could panic the host. The decoder now classifies the Armv7-M byte/halfword
memory-hint space first. PLI and unallocated hints execute as NOPs without data
access, writeback or flag changes. Reserved undefined forms fault. Existing
PLD decoding is retained; neither hint models measured prefetch traffic.

A bounded decoder/executor audit found forbidden PC destinations in arithmetic
and doubleword loads that also reached a host panic. Those encodings now fault
before operand changes. Tests retain legal MOV/ADD/LDR writes to PC and the
TST/TEQ/CMN/CMP aliases. Register combinations described as UNPREDICTABLE use
a deterministic undefined-instruction fault here; that is not a claim about
which permitted outcome a physical processor chooses for invalid software.

The skipped-instruction check exposed an additional defect: UDF faulted even
when its IT condition failed. UDF now checks that condition. The ARM guest
executes nine literal hint encodings, including unmapped addresses, and skips
both 16-bit and 32-bit UDFs under a false condition. It checks unchanged APSR,
base and offset, and appends four words to its capture, now 116 words. Existing
fault counts and 144/360 shared-stack counters retain their meaning.

CPU 0.1.21 uses decoder revision 17; native adapter 19 and retirement costs are
unchanged. The contracts follow the
[Armv7-M architecture manual](https://documentation-service.arm.com/static/5f8ff029f86e16515cdbf820),
the load byte/halfword memory-hint tables, A7.6 and UDF in A7.7.191. Numerical
coverage and physical timing are separate from the robustness input audit.

### Literal addressing and table branches (v0.2.33)

Five literal-load forms previously decoded as undefined. Negative word literals
could also be mistaken for register-offset loads when their immediate bits
matched a more specific mask. Literal decoding now takes precedence for Rn=PC,
after memory-hint classification. Byte, halfword, signed and doubleword literals
use the word-aligned PC base required by the architecture.

Tests cover every immediate and offset sign at both PC alignments through the
ordinary and compiled paths. Separate checks cover general-register destinations,
distinct doubleword pairs, unchanged registers and flags, word loads to PC, and
halfword alignment traps. TBB/TBH address and target arithmetic now wraps at
32 bits; the old address addition panicked in a debug build.

The architectural ARM guest checks positive and negative literal pools, including
a doubleword instruction at a halfword-aligned PC, and table addresses that wrap
into valid RAM. All 16 guests and reference comparisons pass. The architectural
capture is now 128 words; the adjacent configuration word is protected by a
compile-time size check. CPU 0.1.22 uses decoder revision 18. Native adapter 19
and retirement costs are unchanged.

The fixed 200 ms production captures retain their v0.2.32 hashes: Rust produces
9,020 frames and the reference 9,023, with no CPU faults or FIFO errors. The
67,331 ns startup gap and aligned RMS difference of 0.012813561881 remain.
These fixes add instruction coverage without establishing audio equivalence.
Literal addressing follows the load definitions in the
[Armv7-M architecture manual](https://documentation-service.arm.com/static/5f8ff029f86e16515cdbf820).

### Wide address and byte-reversal instructions (v0.2.34)

Negative wide ADR and wide REV/REV16/REVSH previously decoded as undefined.
ADR now carries an explicit add/subtract direction and wraps its word-aligned
PC calculation at 32 bits. Both wide directions reject SP/PC destinations.
The three reversals use the existing operations, with checks for forbidden
registers and inconsistent duplicated source fields.

Five regressions cover every ADR immediate and general-register destination,
both PC alignments, positive/negative offsets and address wrapping. Reversal
checks cover all general-register pairs and aliases, every low-halfword value
for REVSH, unchanged registers/flags and failed IT conditions. They pass in
debug builds as well as the ordinary and compiled release paths.

The architectural guest checks forward/backward ADR and each wide reversal,
including negative REVSH and an aliased high register. Its completion marker
requires those checks to pass; the result capture remains 128 words. CPU 0.1.23
uses decoder revision 19; native adapter 19 and retirement costs are unchanged.
The instruction contracts follow ADR and REV/REV16/REVSH in the
[Armv7-M architecture manual](https://documentation-service.arm.com/static/5f8ff029f86e16515cdbf820),
sections A7.7.7 and A7.7.111–113. These are functional checks, not calibrated
instruction timing.

### R7 in narrow store-multiple lists (v0.2.35)

The 16-bit STM decoder used a seven-bit register mask, silently omitting R7.
A list containing only R7 performed no store; mixed lists also wrote back the
wrong address. The decoder now retains all eight bits. Empty lists use the
existing deterministic undefined-encoding policy for unpredictable software.

The regression matrix executes 2,542 defined list/base combinations across
ordinary and compiled execution. It checks every transferred word, untouched
memory guards, base writeback, other registers, flags and PC. When a list
contains its base register, the matrix includes the defined lowest-register
case; combinations with an architecturally UNKNOWN stored base value are
excluded from numerical assertions. Both regressions failed before the fix.

The contract follows STM T1 in the
[Armv7-M architecture manual](https://documentation-service.arm.com/static/5f8ff029f86e16515cdbf820),
section A7.7.156. CPU 0.1.24 uses decoder revision 20 and native adapter 19.
The transfer-count cost formula is unchanged; including the missing register
corrects the transfer count as well as data and writeback.

### Decrement-before multiple loads and debug hints (v0.2.36)

LDMDB previously decoded as undefined. It now uses the same ordered-load path as
LDMIA, with a decremented start address and optional writeback to that address.
Alignment is checked before loads. PC writes occur after transfers/writeback,
retaining exception-return ordering. Wide multiple loads reject forbidden
lists, PC bases, writeback aliases and simultaneous LR/PC destinations.

Six regressions include 73,666 legal list/writeback/path cases and 260 base-field
cases, covering SP/LR bases, base-in-list loads without writeback, PC branches,
unchanged flags/registers/memory, alignment traps and failed conditions. Every
DBG option, 0–15, now decodes as a NOP-compatible hint; debug trace actions are
outside the model.

The ARM guest requires narrow STM with R7, LDMDB with/without writeback, SP and
PC forms, and all 16 debug hints to complete. The capture remains 128 words.
CPU 0.1.25 uses decoder revision 21; native adapter 19 and the existing
transfer-count cost formula are unchanged. The contracts follow the
[Armv7-M architecture manual](https://documentation-service.arm.com/static/5f8ff029f86e16515cdbf820),
sections A7.7.41 and A7.7.31. These tests do not establish physical bus or debug
trace timing.

### Wrapping addresses and data-fault reports (v0.2.37)

A debug-build input audit exposed arithmetic-overflow panics in negative literal
loads, floating-point loads and descending stores. Those address calculations,
stack/multiple-transfer offsets and register/PC increment helpers now explicitly
wrap at 32 bits. Valid wrapped addresses are accessed; invalid ones reach the
guest fault machinery instead of panicking the host.

The fault regressions also exposed missing address reporting for explicit FP
and multiple-register accesses. They now use the same fault-address helpers as
integer loads/stores. MMARVALID and MMFAR identify the attempted address for
data access violations. Automatic exception stacking keeps its separate fault
rules. The reporting contract follows the
[Cortex-M7 guide, MMFSR and fault address registers](https://documentation-service.arm.com/static/61efd8352dd99944d05142d1),
sections 4.3.9 and 4.3.12–13.

Eight regressions cover 24,480 FP loads that wrap into populated memory across
every single/double register and immediate, both executor paths, fault addresses,
preserved operands, invalid integer/FP stack extents and 32-bit register/PC
boundaries. A board-level ARM program loads/stores both FP widths through wrapped
ITCM addresses and writes a completion marker. CPU 0.1.26 keeps decoder 21,
native adapter 19 and unchanged retirement costs. This validates functional
addressing and diagnostics; physical memory latency remains uncalibrated.

### Conditional branches and unallocated hints (v0.2.38)

Wide conditional branches now assemble their immediate as `S:J2:J1:imm6:imm11:0`.
The old decoder swapped J1 and J2, sending some long branches to the wrong address.
Reserved condition fields no longer become unconditional branches; allocated
system instructions retain priority in the decoder table.

Unallocated narrow hints and wide hints with `op1=000` now behave as NOPs,
including inside IT blocks. Other reserved wide hint groups remain undefined.
Known event, wait, debug and system instructions keep their dedicated decoding.
These contracts follow the
[Armv7-M manual](https://documentation-service.arm.com/static/5f8ff029f86e16515cdbf820),
sections A5.2.5, A5.3.4 and A7.7.12.

An independent Cortex-M7 QEMU guest supplies 9,664 execution records: every
conditional branch with all NZCV patterns and eight signed offsets, plus every
unallocated hint with and without an IT block. Both execution paths check
returned PC, flags, untouched registers and fault status. Reserved encodings
have separate decoder checks. CPU 0.1.27 uses decoder 22; native adapter 19 and
retirement costs are unchanged. This checks functional behavior, not bus timing.

### Branch arithmetic boundaries (v0.2.39)

Moving the raw-instruction audit's PC exposed debug-build overflow panics in
conditional/unconditional branches. BL, BLX link formation and CBZ/CBNZ also
used checked host arithmetic. All now use explicit 32-bit wrapping, matching
the existing PC-register contract in release and debug builds.

Three regressions check 22,048 cases across both executor paths. The conditional
branch cases relocate independent QEMU PC results to six origins, covering
signed and unsigned boundaries; other checks cover direct/link branches,
every CBZ/CBNZ immediate and taken/skipped states, link values, flags and faults.
These are instruction-level checks, not evidence that the Daisy maps executable
memory at every tested origin. CPU 0.1.28 keeps decoder 22, native adapter 19 and
the existing retirement costs.

### Invalid Thumb execution state (v0.2.40)

Interworking branches update EPSR.T from the target's low bit. An even target
now raises INVSTATE on the following instruction, before a cached or fetched
target opcode executes. UsageFault delivery, HardFault escalation and the
stacked target PC/xPSR use the existing exception machinery. The branch itself
still completes without a synchronous fault, as specified by
[Armv7-M A2.3.1 and B1.3.3](https://documentation-service.arm.com/static/5f8ff029f86e16515cdbf820).

CPU checks cover BX, BLX, LDR-to-PC, POP and LDM, both fault-enable states,
cached/uncached execution, unchanged target registers and odd-target controls.
A small ARM image checks the same fault timing, escalation and frame through
both timed and functional board runtimes on Rev4/5/7. CPU 0.1.29 keeps decoder
22, native adapter 19 and instruction retirement costs. These tests use manual
expectations; they are not an independent Renode or physical-device comparison.

### Synchronous fault priorities (v0.2.41)

Enabled MemManage, BusFault and UsageFault delivery now checks group priority
against the effective execution priority, including PRIMASK, BASEPRI and
PRIGROUP. A synchronous fault that cannot preempt escalates to HardFault and
sets HFSR.FORCED. Faults at HardFault priority, including FAULTMASK in Thread
mode, report lockup without pushing another frame. HardFault's own cause bits
and breakpoint debug status retain their separate rules.

Two CPU regressions check 51 priority/mask/lockup cases, fault status, frame PCs
and unchanged stack pointers on lockup. A literal ARM CPSID/CPSIE + UDF image
checks 24 combinations across all three boards and both runtimes, including
enabled/disabled UsageFault and the stacked return state. Expectations follow
[Armv7-M B1.5.4 and B1.5.8](https://documentation-service.arm.com/static/5f8ff029f86e16515cdbf820).
CPU 0.1.30 keeps decoder 22, native adapter 19 and retirement costs. These new
cases are manual-based regressions, not physical-device measurements.

### Interrupt masks and supervisor calls (v0.2.42)

Unprivileged CPS instructions leave interrupt masks alone. The decoder accepts
the Armv7-M fault-mask and combined forms. BASEPRI and BASEPRI_MAX discard
unimplemented low priority bits before affecting the execution priority. Daisy
implements four priority bits. The standalone CPU's configured width also
applies to its NVIC and system handler priority registers.

SVC checks whether its handler can preempt. A blocked call escalates to HardFault
or locks up if that priority is also blocked. An exception frame stores the next
PC and the IT state for that instruction. A Cortex-M7 QEMU probe confirmed these
two stack fields for unmasked and PRIMASK-blocked calls. CPU regressions cover
BASEPRI, PRIGROUP, handler nesting, FAULTMASK and all mask operands across six
priority widths. See [Armv7-M B1.5 and B5.2](https://documentation-service.arm.com/static/5f8ff029f86e16515cdbf820).

### Capture integrity (v0.2.43)

Rust host captures retain audio buffered before a peripheral reset and expose
frame counts and cumulative SAI errors through `audio_capture_stats()`. The CLI
checks the rates of generated frames, including changes that occur between its
reporting intervals. It saves the diagnostic report without a WAV when captured
frames have mixed rates. A Rev7 ARM loopback that changes rate twice inside the
first millisecond reproduces the previous success with a mislabeled WAV.

### Full-duplex DMA (v0.2.44)

The Rev5 circular DMA loopback copies each received half-buffer to the transmit
ring. The former Renode bridge queued SAI request snapshots as pending events
while a DMA beat was already in flight. A later read could consume an empty
receive FIFO and abort the capture. The bridge now samples FIFO request levels
again after each beat. Explicit external request pulses keep their pending
behavior. The Rust board runtime already used live SAI levels.

The 80 ms full-duplex experiment uses distinct left and right input samples.
The corrected reference completes with zero FIFO errors. Its 4,995 frames
match the same first 4,995 Rust frames at their original sample indices. Rust
produces one additional frame. The ARM regression also checks the 16-frame
delay, both channels and zero CPU and FIFO errors. See the
[loopback commands](reference-runner.md#model-regression-checks).

### Renode audio capture across resets (v0.2.45)

The reference runner now keeps recorded PCM, FIFO error totals and the input
position when firmware resets SAI1. The reset still clears guest registers and
FIFO state. The first rate remains available after reset, so resuming at a
different rate fails the capture instead of silently saving just the final
segment. Firmware can resume at the original rate and save the entire capture.

### Renode DMA startup ordering (v0.2.46)

The reference DMA service retries asserted SAI requests while idle. A transmit
request can already be active when firmware enables a stream or connects its
DMAMUX route. Previously the reference could miss that request until an audio
frame arrived, while the firmware was itself waiting for the transmit FIFO to
fill before starting the frame clock.

The Rev5 loopback now configures the transmit request before the stream and
route, then waits for priming with the audio clock stopped. The bridge retries
the live request level at the next service tick and keeps the per-beat sampling
from v0.2.44.

### Mixed-rate reference captures (v0.2.47)

The reference runner tracks the exact clock ratio for generated frames. It can
finish a capture with a clock change, save CPU and cumulative SAI diagnostics,
and report a mixed-rate recording without a WAV. Returning to the initial rate
does not clear that observation, even when every rate rounds to one WAV
header value.

### DMA bus leg handoff (v0.2.48)

Renode submits the next DMA bus leg as soon as the previous leg completes.
The modeled bus still determines when the request completes. Previously a
callback interval elapsed before the next leg could be submitted, even when
the bus was available.

A Rev5 loopback uses two-word FIFO thresholds and reads the receive DMA ring
on the transmit interrupt. At 62,500 Hz, the old reference sometimes read a
different word from the same ring address because its interrupt arrived
later. After the change both backends produce the same 4,997 stereo frames
in 80 ms. This fixture checks service ordering within the models. Firmware
that reads a receive ring from a transmit interrupt can still observe an
older word if the receive transfer is pending.

The unchanged Synthphone ELF produces 3,241 Renode frames in 80 ms before
and after this change. The clean comparison between those versions has
0.004943 RMS error. Rust produces 3,238 frames and still differs from the new
reference by 0.071121 RMS on the overlap. Earlier 200 ms traces matched all
overlapping receive DMA words while transmit words differed.

### Reference capture provenance (v0.2.49)

The reference runner loads its run-local model copy instead of the shared
Cargo output. Its model hash and the model used by later probe processes
stay together when another run rebuilds into the same target directory.

The clock report uses the rate of the captured frames. A Rev7 guest records
2,200 frames at 62,500 Hz, then clears its SAI control register. Its previous
clock report used the final divider and showed 250,000 Hz beside the valid
62,500 Hz WAV. The new report retains the recording rate and keeps the final
register values for debugging.

### Instruction pacing control (v0.2.50)

The timed Rust host can run with one retirement cycle per instruction.
For the 80 ms Rev5 production check, the ordinary run differs from Renode
by 0.071121 RMS and the one-cycle run by 0.019469. The control matches
3,135 of 3,136 input-ring writes and places the first processed block at
the same output-ring position as Renode. The modeled bus and exception
service still contribute to timing. Use the [pacing option](rust-host.md#compare-instruction-pacing)
to repeat the comparison with the same ELF and stimulus.

### RCC enable registers (v0.2.51)

On the Rust host, writes to the nine C1 clock-enable aliases change the
same state as their primary registers. Both APB4 addresses read back
RTCAPBEN after system reset. The MMIO regression enables TIM2 through
the alias and checks the live clock gate through the primary address.
The Renode adapter also forwards each alias to the same gate callback
as its primary address.
See [ST RM0433, tables 66–74](https://www.st.com/resource/en/reference_manual/rm0433-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf).

Version 0.2.88 applies the STM32 reset values to Renode's AHB4 and APB4
clock gates when the machine starts and when RCC resets. One ARM guest
runs on both hosts. It reads both sets of aliases, then checks that GPIOA
ignores writes while gated and retains its output latch across a gate
change. See [AHB4ENR](https://www.st.com/resource/en/reference_manual/dm00314099-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf#page=457)
and [APB4ENR](https://www.st.com/resource/en/reference_manual/rm0433-stm32h742-stm32h743-753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf#page=470).

Version 0.2.90 applies the same reset handling to every AHB and APB enable
register. The guest checks all nine primary addresses and their C1 aliases.
At reset they read zero except APB4, which retains the RTC interface enable.
See [RM0433, tables 66–74](https://www.st.com/resource/en/reference_manual/dm00314099-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf#page=451).

Version 0.2.91 keeps the flash boot vector configured across a Renode
system reset. The runner reads the initial stack and reset-handler
addresses before translated instructions resume. The ARM loopback guest
issues `SYSRESETREQ`, checks all nine RCC enable registers and their aliases,
and starts SAI only after reset. Both runners emit 1,244 identical stereo
frames at 62,500 Hz in the 20 ms check.

### I²C master transmit reload (v0.2.52)

A 300-byte I²C1 write reaches the carrier at the original seven-bit address
with all 300 bytes in order. `TCR` holds the transaction open across reloads.
`TC` holds the bus busy in software-end mode and STOP releases it. See
[RM0433, master transmitter and I2C_ISR](https://www.st.com/resource/en/reference_manual/rm0433-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf).

### ADC regular data and overrun (v0.2.53)

The Rust host clears EOC on a data-register read and keeps EOS and OVR
available for software to acknowledge. Preserve mode reads the eight
queued samples in order and discards conversions during a pending overrun.
Overwrite mode keeps the newest result. Both ADCs can raise IRQ18.
The MMIO test feeds fixed carrier voltages and checks the result sequence,
overrun recovery, and RCC reset. See [RM0433, ADC regular conversion and overrun](https://www.st.com/resource/en/reference_manual/dm00314099-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32-bit-mcus-stmicroelectronics.pdf).

### USART completion and FIFO flush (v0.2.54)

USART1 retains a cleared TC flag until the last new frame finishes.
Writing TCCF acknowledges its interrupt. Transmit FIFO flush keeps the
frame already in the shifter, and receive flush keeps future wire arrivals.
A 31,250 baud MMIO check verifies the frame timestamp and USART1 NVIC line.
See [RM0433, USART_RQR and USART_ISR](https://www.st.com/resource/en/reference_manual/dm00314099-stm32h742-stm32h743-753-and-stm32h750-value-line-advanced-arm-based-32-bit-mcus-stmicroelectronics.pdf).

### UART fractional frame pacing (v0.2.55)

UART queues carry the fractional part of a frame deadline across consecutive
bytes. A burst with a 2,656.25 ns frame period completes at 2,657, 5,313,
7,969 and 10,625 ns. The tests check transmit, receive refills, and a transmit
FIFO flush followed by a refill. The 31,250 baud MIDI deadline is still
320,000 ns per frame at the tested clock and divisor.

### TIM2 exact update deadline (v0.2.56)

TIM2 uses the RCC clock ratio and carries partial kernel ticks across host
steps. At 192 MHz with ARR=191, the update interrupt now asserts at 1,000 ns
whether the scheduler advances in one step or 1,000 individual nanoseconds.
The regression also checks a fractional kernel clock, the prescaler, and the
deadline immediately before an update. A gated timer supplies no wake deadline.

### I²C master receive (v0.2.57)

A carrier can answer a seven-bit read after a register-pointer write and
repeated START. The fixture receives 257 bytes in two segments. It programs the
reload while the last byte of the first segment is still waiting in RXDR, then
checks that every byte arrives in order and that AUTOEND releases the bus.
See [RM0433, master receiver](https://www.st.com/resource/en/reference_manual/rm0433-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32-bit-mcus-stmicroelectronics.pdf).

### ADC sampling and conversion timing (v0.2.58)

The Rust host clocks ADC1/2 software conversions from the RCC source, CKMODE
and prescaler, including the rev V analog divide-by-two. SMPR selects the
sampling deadline. The carrier supplies its input at that deadline, then EOC
and EOS become available after the nominal resolution-dependent conversion
time. The test checks the 157 ns sample and 625 ns result for a 14-bit conversion
at 16 MHz. This models the nominal clocks from ADSTART and omits analog
settling and trigger resynchronization latency.
[RM0433, ADC clocks and SMPR](https://www.st.com/resource/en/reference_manual/rm0433-stm32h742-stm32h743-753-and-stm32h750-value-line-advanced-armbased-32-bit-mcus-stmicroelectronics.pdf)
[STM32H750 datasheet, ADC characteristics](https://www.st.com/resource/en/datasheet/stm32h750xb.pdf)

### USART1 kernel clock (v0.2.59)

USART1 uses USART16SEL for its frame rate. A test leaves PCLK2 at 32 MHz,
selects the 64 MHz HSI kernel clock and observes 320,000 ns transmit and
receive frames at BRR=2048. Selecting PCLK2 gives 640,000 ns with the same
divisor. PLL2Q and PLL3Q keep their rational frequency through the frame
scheduler. External LSE clocking remains unmodeled.
[RM0433, USART16SEL and Figure 53](https://www.st.com/resource/en/reference_manual/rm0433-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32-bit-mcus-stmicroelectronics.pdf)

### GPIO edge interrupts and events (v0.2.60)

SYSCFG routes digital pins to EXTI lines 0–15. Selected edges and software
triggers can pend an IRQ, including the shared IRQs for lines 5–9 and 10–15.
Each line has its own pending bit and acknowledgment. The event mask can wake
firmware from WFE without pending an IRQ. A real ARM WFE instruction wakes on
a carrier contact scheduled at 1 µs. This models digital GPIO events during
normal execution and core sleep. Non-GPIO EXTI lines and low-power domain
wakeup are outside this implementation.
[RM0433, SYSCFG and EXTI](https://www.st.com/resource/en/reference_manual/rm0433-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf)

### I²C address acknowledgment and event interrupts (v0.2.61)

A carrier can accept or reject each seven-bit address and direction. An absent
device produces NACKF and STOPF, including after a repeated START. The host
models the I²C1 and I²C2 event IRQs for TXIS, RXNE, NACKF, STOPF, TC and TCR.
The fixture checks rejected reads, a zero-byte probe, and independent interrupt
acknowledgment on both buses. Transfers remain instantaneous at the bus level.
[RM0433, I²C master transfers and event interrupts](https://www.st.com/resource/en/reference_manual/rm0433-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf)

### USART1 prescaler, oversampling and stop bits (v0.2.62)

The eight-data-bit, no-parity byte path uses PRESC, BRR, OVER8 and STOP to
calculate nominal frame boundaries. Two 8N2 frames from a 64 MHz kernel with
divide-by-six, oversampling by 8 and BRR=0x35 complete at 29,907 ns and 59,813 ns.
The test checks both TX capture and RX availability at those deadlines.
Bit-level receive sampling and parity errors remain unmodeled.
[RM0433, USART baud rate and stop bit settings](https://www.st.com/resource/en/reference_manual/rm0433-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf)

### ADC regular software scans (v0.2.63)

A single software trigger walks all 16 regular ranks in SQR1–4. Each rank uses
its channel's sample duration. EOC reports each result, while EOS and ADSTART
mark the end of the sequence. The 16-rank fixture checks every timestamp and
data register result across the register boundaries, including a different
SMPR duration on the final channel. The scan uses the regular data register.
Continuous conversion, discontinuous scans, DMA and external triggers remain
outside the scan model.
[RM0433, ADC regular sequence and result management](https://www.st.com/resource/en/reference_manual/rm0433-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf)

### TIM2 output-compare interrupts (v0.2.64)

TIM2 latches CC1–CC4 flags on count matches and supports their separate
interrupt enables and software compare triggers. Values above ARR set their
flag at overflow. A frozen-output compare wakes an ARM guest from WFI at the
10 µs match, ahead of its first 100 µs update. GPIO waveform generation,
capture inputs and other counter modes remain outside this timer model.
[RM0433, TIM2 status and event generation](https://www.st.com/resource/en/reference_manual/rm0433-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf)

### USART1 FIFO thresholds and receive idle (v0.2.65)

The FIFO threshold flags track RX bytes and free TX slots. RXFTIE and TXFTIE
independently drive the USART1 interrupt. The test crosses a half-empty TX
threshold and a quarter-full RX threshold, drains RX back below its threshold,
then verifies that TXFIFO can become empty while its last frame is still
shifting.

Receive IDLE asserts after one frame time without a new start. The test
interrupts a short gap with another byte and then checks the full gap,
IDLECF acknowledgment and rearming after new reception.
[RM0433, USART FIFO thresholds and IDLE](https://www.st.com/resource/en/reference_manual/rm0433-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf)

### Flash wait-state setup in the functional runtime (v0.2.66)

An unchanged clock setup can write and read back FLASH_ACR in functional mode.
An ARM fixture executes that write in both runtimes. Flash contents stay
immutable in functional mode, and the key and programming registers retain
their timed-runtime requirement.
[RM0433, FLASH_ACR](https://www.st.com/resource/en/reference_manual/rm0433-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf)

### TIM2 compare preload (v0.2.67)

Frozen compare mode supports separate OC1PE–OC4PE controls. Firmware reads back
the programmed CCR value, while the comparator uses the active value until an
update. The test checks transfer on rollover and software UG, and retention
when UDIS suppresses an update.
[RM0433, TIM2 output compare preload](https://www.st.com/resource/en/reference_manual/rm0433-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf)

### TIM2 down-counting (v0.2.68)

With DIR set, TIM2 reloads CNT from ARR on UG and counts down to zero. The
next edge underflows, applies pending ARR and PSC values, and asserts UIF.
Compare matches can wake firmware on the way down. The test covers exact
deadlines around a compare and underflow, followed by a batched advance
across repeated down-counting periods.
[RM0433, TIM2 edge-aligned down-counting](https://www.st.com/resource/en/reference_manual/rm0433-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf)

### Core clock switch phase (v0.2.69)

The Rust board scheduler keeps its fractional nanosecond across RCC core-rate
changes, using the same phase conversion as the Renode CPU adapter. The test
checks one cycle at 64 MHz followed by one at HSI/4 against the adapter's clock
accumulator. Both report 78 ns. The earlier Rust scheduler reported 77 ns.

### TIM2 PWM pin output (v0.2.70)

TIM2 PWM modes 1 and 2 drive GPIO through AF1. PWM pin edges are scheduled even
with compare interrupts disabled. The Rust tests cover AF selection, EXTI
edges, timer reset, and the down-count compare deadline.

The same ARM guest samples PA0 and PA1 at three points in an up-count period
before and after dividing HSI by four. The Renode bridge applies the RCC kernel
clock to the counter and its compare channels. The earlier bridge left the
channels at their platform startup frequency and produced different pin levels.
The probe covers active-high PWM on those two pins. Center-aligned PWM, capture,
trigger modes, and physical timing are outside this check.

### Keyboard scenario replay (v0.2.71)

The [Rust keyboard command](rust-host.md#replay-keyboard-keyboard) uses the
Renode scenario CSV and writes the same checkpoint file formats. In the
350 ms Rev7 replay the MIDI bytes match across the 36 startup bytes, the
48-byte All Notes Off burst, and the nine control and note bytes. The first
startup byte completes at 111.374 ms in Rust and 84.260 ms in Renode, so the
startup bytes fall in different checkpoint windows. The two later windows
agree on scan counts, 125 and 100. This replay uses one-cycle pacing.

### Renode ADC timing (v0.2.72)

Renode completes the keyboard fixture's ADC conversion on the trigger write.
The default Rust ADC schedules both sampling and conversion from RCC. The
same firmware's 50 ms busy wait lasts 50 ms on both runners. The next eight
calibration passes take about 5.67 ms each with modeled conversion and
2.34 ms each in Renode.

`keyboard-native --adc-timing immediate` uses the reference conversion
deadline. The first startup byte completes at 84.286 ms, within 27 µs of
the Renode capture. Use modeled timing to exercise ADC clock and sample time
configuration.

### Standalone Synthphone replay (v0.2.74)

The same Rev5 ELF now runs through the stock Rust CLI with an explicit
`--i2c-sink 1:0x3c` for the carrier display and `--rtt` to capture startup.
With the sink attached, the firmware reports completed startup and records
119 display writes in the 80 ms run. Its WAV is byte-identical to the SDK
capture with the same input and one-cycle pacing. The Renode waveform still
differs at the same frame indices. With the display address disconnected,
firmware reports a display initialization panic and produces silent output.

### Synthphone UART replay (v0.2.75)

The Rust CLI accepts the legacy UART-only CSV. A 120 ms Rev5 run sends the
same Note On and Note Off to the unchanged firmware on both hosts. Both have
silent output before and after the note, sustained stereo output while held,
and zero FIFO errors. The first nonzero Rust sample occurs 46 serial frames
later. At the configured MIDI baud rate, the three incoming bytes take 960 µs
on the Rust wire. Renode dispatches all three at the requested scenario step.

### Immediate UART arrival (v0.2.76)

`--serial-in-timing immediate` queues the same kind of receive burst as the
Renode scenario. In the Rev5 note replay, it brings the first nonzero sample
from 46 frames late to two frames early. Across the 120 ms capture, unshifted
RMS error falls from 0.132133 to 0.008877. Wire timing remains the default
for checking baud rate, FIFO occupancy and overrun.

### Synthphone settings across a virtual restart (v0.2.81)

The [shared settings scenario](../tests/fixtures/synthphone-settings.csv)
saved MIDI volume on both hosts. The three-second Rev5 runs produced zero
FIFO errors and silence after Note Off. RMS while the note was held measured
0.079495 in Rust and 0.079599 in Renode.

A second Rust run loaded the saved QSPI image and replayed the same short
note as a clean boot. Its held-note RMS was 0.096481 with the snapshot and
0.176882 with blank flash. The saved volume survived a new virtual boot.

### Production DSP mask timing

In the 80 ms Rev5 waveform comparison, the FFT handler starts 11.5 µs later
in Rust. The mask write inside that handler starts 16.0 µs later, shifting
the start of the protected window by another 4.5 µs relative to handler entry.
The TX DMA IRQ arrives about 3.9 µs before the Rust mask and about 1.0 µs after
the Renode mask. That difference changes whether the audio handler reads
one RX ring word before or after DMA writes it. The separate masked loopback
guest matches both runtimes when the mask and input are held constant.

From FFT entry to the mask write, the Rust host reports 3,151 ns more
CPU bus wait. Instruction fetches account for 2,688 ns of that difference.
In a private Renode control, synchronizing board time before translated
instruction fetches during the FFT window raised fetch waits from 4,506 ns
to 7,181 ns. The Rust run measured 7,194 ns.

The control matches Rust on all 3,240 shared stereo frames. Stock Renode
still differs by 0.019469 RMS across those frames. Synchronizing fetches
throughout the run leaves about 0.000118 RMS difference against Rust.
Synchronizing only cacheable fetches gives the same RMS to six decimal
places and preserves the stock Renode frame count. The release comparisons
use stock Renode as their baseline.

### Rev5 production waveform

Both hosts ran the [Rust 1.100 Synthphone ELF](#newer-compilers-fractional-clock-regression)
with the same 48,014 Hz stereo input. The input WAV SHA256 was
`54e159d0468842d31e1b0f8e9cce0087907679df0615236b1fcabc107ecde7b6`.
These runs use one-cycle pacing in Rust and stock Renode 1.17.0 with this
repository's adapter. No Seed was connected.

| Window | Rust frames | Renode frames | RMS error across shared samples |
| --- | ---: | ---: | ---: |
| 80 ms | 3,240 | 3,241 | 0.007931755 |
| 200 ms | 9,022 | 9,023 | 0.007031397 |

Both durations first emit signal at frame 480 and first differ at frame 971.
The comparison keeps the emitted frame indices. It makes no time shifts and
fails `compare_audio --require-identical` on both frame count and sample bits.

Two ring-buffer handoffs explain where the first differences arise.

- **Input.** Three writes to the firmware's input ring differ between 20
  and 80 ms. At the first differing write, both receivers have the same
  serial sequence, but the interrupt reads a different frame from DMA.
  Substituting just that input word in a private control made all 2,890
  traced writes agree and cut the 80 ms RMS error to 0.004479102.
- **Output.** The third FFT call, around 31 ms, receives the same 1,024
  floats and produces the same 1,024 floats in the original comparison.
  In Rust the TX interrupt clears six output-ring slots before the FFT
  begins writing the block. In Renode the FFT begins writing before that
  TX interrupt. The block begins six slots later in Rust.

From entry into that FFT handler to its interrupt-mask write, Rust takes
77.500 µs longer. Its retired-instruction counter advances 34,039 more times
and it records 6.510 µs more bus wait. Over the DSP call alone, both hosts
retire exactly 813,819 instructions with interrupts masked and produce
identical buffers. Their elapsed times are 1,720.929 µs in Rust and
1,719.015 µs in Renode. An earlier control left Rust's cached execution
priority unchanged when it set PRIMASK, allowing one 872-instruction
transmit interrupt. The corrected probe updates the priority and checks
the interrupt trace.

TIM2 starts 22.976 µs later in Rust. Two of its interrupts preempt this FFT
call in Rust, compared with one in Renode. Renode services its next TIM2
interrupt after the FFT call returns. The two runtimes expose a difference in
interrupt order here even though they run the same firmware and calculate the
same FFT output.

Fresh captures with v0.2.90 reproduce the Rev5 result. Rev4 and Rev7 also
start and emit nonzero audio with the same ELF and input. Both have 3,724
Rust frames against 3,725 Renode frames at 80 ms. Their first sample difference
is frame 973, with 0.002786734 RMS error across shared samples.

In a private control, delaying the second TIM2 interrupt and the transmit
interrupt moved the third FFT's first write to the same output slot as Renode.
The 80 ms error fell to 0.000270043 RMS. The strict comparison still failed.
The release leaves interrupt delivery under firmware and peripheral control.

The reference runner polls its DMA transfers on a 1 µs clock. In a private
control, applying that cadence to the Rust DMA service reduced the 80 ms
RMS error from 0.007931755 to 0.003020816. The first mismatch was still at
frame 971. Polling on a 0.5 µs clock gave a similar result. Advancing the
start of TIM2 by the measured 3.4 µs relative to SAI left the waveform
unchanged in the 1 µs DMA control.

An 80 ms timing control matches the reference frame count and output-ring
position for each FFT. With two input-ring writes replayed from Renode,
all 3,241 stereo frames match bit for bit. One of the writes changes the
third FFT's input. Later FFT calls can produce different output with
identical input blocks because they retain state from earlier calls.
The production captures above measure the gap with firmware-controlled
interrupts and DMA buffers.

### Renode timing profile

`emulate --timing renode` keeps the reference's whole-cycle bus waits
across peripheral ticks. A flash fetch can use the time since the last
CPU progress report when the flash port was idle. DMA polls every 1 µs.
These captures used v0.2.94.

| Board | Window | Rust frames | Renode frames | First differing frame | Shared sample RMS error |
| --- | ---: | ---: | ---: | ---: | ---: |
| Rev4 | 80 ms | 3,726 | 3,725 | 1,483 | 0.001393418 |
| Rev5 | 80 ms | 3,241 | 3,241 | None | 0 |
| Rev5 | 200 ms | 9,024 | 9,023 | None in overlap | 0 |
| Rev7 | 80 ms | 3,726 | 3,725 | 1,483 | 0.001393418 |

The same ELF and WAV described above produced these captures. Rev5
passes the full 80 ms bit-for-bit check. In the 200 ms run, all 9,023
shared frames match. The Rust serial clock starts about 11 µs earlier
and emits an extra frame before the capture ends. The normal firmware
ran on both hosts with no replayed ring data or forced interrupts.

In v0.2.95, the profile also keeps the old CPU rate through the current
1 µs scheduler interval when firmware switches clocks. This gives Rev4
and Rev7 bit-exact PCM across all 3,725 shared frames at 80 ms. Rust
captures one extra frame on each board. At 200 ms, Rev4 matches the
full 9,508-frame capture. Rev5 still matches all 3,241 frames at 80 ms
and all 9,023 shared frames at 200 ms.

In v0.2.96 the profile retries uncached flash fetches after data waits
and polls the SAI clock on the same 1 µs grid as Renode. The original
Synthphone input now passes `compare_audio --require-identical` on all
three boards at 80 ms and 200 ms. The captures contain 3,241 and 9,023
stereo frames on Rev5, and 3,725 and 9,508 on Rev4 and Rev7.

The first SAI frame remains 1 µs early on Rev5 and 2 µs early on Rev4
and Rev7. At 50 ms, Rev4 captures 2,280 Rust frames and 2,279 Renode
frames. All 2,279 shared frames match. An alternate stereo stimulus
matches the complete 80 ms and 200 ms Rev5 captures. Rev4 still differs
starting at frame 2,763 with that stimulus.

In v0.2.97 the profile publishes CPU progress at the end of a guest RCC
write before issuing the next flash fetch. With the original Synthphone
input, frame counts, PCM bits, and the first and last frame service
timestamps match Renode on all three boards at 80 and 200 ms. The
50 ms Rev4 capture also matches, with 2,279 frames. With the alternate
input, Rev4 and Rev7 still diverge at frame 2,763.

In v0.2.98 the Renode profile fires TIM2 at the programmed limit.
Synthphone sets ARR to 60,000 and uses a 60 MHz prescaled clock, so
the virtual update interrupt occurs every 1 ms. The previous native
interval in this profile included one more tick, about 17 ns per interrupt.

In v0.2.99, the CLI drains RTT every 10 ms with `--timing renode`, the
same cadence as the reference runner. Draining moves the firmware's RTT
read cursor and can change how its log writes execute. The ARM test
checks when the firmware first sees the cursor move and that a short
capture still drains its final output.

In v0.2.100 the profile reloads SysTick at the programmed count and
checks cached Thumb flash a block at a time, as the pinned Renode CPU
does. It publishes progress at the corresponding clock and interrupt
boundaries. The CLI also drains RTT when the ELF exposes the control
block, as the reference runner does.

Guest `SYSRESETREQ` takes effect at the next scheduler boundary. The
20 ms loopback capture after a guest reset matches all 1,244 frame
samples and both frame service timestamps.

The frozen Rev5 Synthphone ELF was run on all three board profiles.
Both stereo inputs match the entire PCM stream and the first and last
frame service timestamps. The 50 ms Rev4 boundary check also passes.

| Board | 80 ms frames per input | 200 ms frames per input |
| --- | ---: | ---: |
| Rev4 | 3,725 | 9,508 |
| Rev5 | 3,241 | 9,023 |
| Rev7 | 3,725 | 9,508 |

See [Compare audio with Renode](synthphone.md#compare-audio-with-renode)
for the fixture and commands.

### TIM2 compare toggle (v0.2.83)

In toggle mode, TIM2 reverses the channel output on each compare match. AF1
carries those edges to the GPIO pins even when compare IRQs are disabled and
the status flags are already set. Batched advances retain the level after
every complete period.

The same ARM guest reads PA0 at three points in an up-count period on each
side of a 64 MHz to 16 MHz clock change. Native Rust and Renode both report
`1, 0, 0` at 64 MHz and `0, 1, 1` at 16 MHz.

### TIM2 output compare levels (v0.2.89)

TIM2 can set or clear its output on a compare match. The level holds
across counter rollover. Frozen mode keeps the level present when
firmware selects it, and CCER polarity controls the physical AF1 output.

The ARM probe reads PA0 and PA1 before and after their compare matches.
Rust reports `2, 3, 1` in the first period and `1, 1, 1` after the clock
change and rollover. The pinned Renode timer pulses the outputs
and reports `2, 2, 2` in both periods. The Rust test follows
[RM0433, TIM2 CCMR1 and OC1M](https://www.st.com/resource/en/reference_manual/dm00314099-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf#page=1689).

### Alternate-function pin input (v0.2.84)

In alternate-function mode, GPIO IDR samples the pad. A peripheral can
drive it high or low, and a released pad follows external drive or its
pull resistor. The native TIM2 model releases the pin when the channel
is disabled or the timer resets. The tests cover an external high on
PA0 while TIM2 drives it low and after TIM2 releases it.
[STM32H750 reference manual, section 11.3.12](https://www.st.com/resource/en/reference_manual/dm00314099-stm32h742-stm32h743753-and-stm32h750-value-line-advanced-armbased-32bit-mcus-stmicroelectronics.pdf#page=537)

### TIM2 input capture (v0.2.85)

TIM2 can latch the running count on a rising or falling edge from an AF1 pin.
Each channel can use its own input or its paired channel's input. Rising,
falling and both-edge modes can capture every edge or divide the edge count by
two, four or eight. Reading CCR clears the capture flag. The overcapture flag stays set
until firmware clears it through SR.

The native machine test drives PA0 at counts 8, 10, 17 and 24. Channel 1
captures the second rising edge at 17. Channel 2 captures both falling edges
and leaves the count 24 with overcapture set. A Renode peripheral probe that
feeds those same counts and TI1 levels produces the same register values.
Digital filters and trigger-driven capture are outside this model.
