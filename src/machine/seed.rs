use super::{
    adc::Scan,
    exti::Exti,
    reference_flash::ReferenceFlash,
    rng::Rng,
    serial::Serial,
    timer::Timer,
    wire::{I2c, Transfer},
    AudioCaptureStats, DmaService, Error,
};
use crate::{board::Board, clock::Rate, memory::SystemMemory, Peripheral};
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    rc::Rc,
};
use zmu_cortex_m::{bus::Bus, core::fault::Fault};

const RENODE_PERIPHERAL_POLL_NS: u64 = 1_000;
const RENODE_CPU_QUANTUM_NS: u64 = 1_000;

// TIM2_CH1–4 alternate-function 1 routes on the reference platform.
const TIM2_ROUTES: [&[(usize, usize)]; 4] = [
    &[(0, 0), (0, 5), (0, 15)],
    &[(0, 1), (1, 3)],
    &[(0, 2), (1, 10)],
    &[(0, 3), (1, 11)],
];

/// External devices attached to a Seed. Default methods leave them disconnected.
pub trait Carrier {
    /// External input mask and levels for each GPIO port A–K, at this board time.
    fn pins(&mut self, _outputs: &[u16; 11], _now: u64) -> [(u16, u16); 11] {
        [(0, 0); 11]
    }
    /// Acknowledge a seven-bit address on START or repeated START.
    /// Existing carriers accept the address and handle it in their data callbacks.
    fn i2c_ack(&mut self, _bus: u8, _address: u8, _read: bool) -> bool {
        true
    }
    /// Complete an I²C write to an external device. Buses are numbered 1 and 2.
    fn i2c_write(&mut self, _bus: u8, _address: u8, _bytes: &[u8]) -> Result<(), Error> {
        Err(Error::new("no I2C device attached at this address"))
    }
    /// Fill a master read segment from a seven-bit device on bus 1 or 2.
    fn i2c_read(&mut self, _bus: u8, _address: u8, _bytes: &mut [u8]) -> Result<(), Error> {
        Err(Error::new("no I2C read device attached at this address"))
    }
    /// Supply a single-ended ADC input in microvolts (0–3,300,000).
    fn adc_input(
        &mut self,
        _adc: u8,
        _channel: u8,
        _outputs: &[u16; 11],
        _now: u64,
    ) -> Result<u32, Error> {
        Ok(0)
    }
    /// Next external input change, in absolute virtual nanoseconds.
    fn next_event(&self) -> Option<u64> {
        None
    }
}
#[derive(Clone, Copy, PartialEq)]
struct Access {
    address: u32,
    width: usize,
    write: bool,
    value: u32,
    fault: Option<Fault>,
}
#[derive(Clone, Copy)]
struct Beat {
    source: u32,
    destination: u32,
    ticket: Option<u64>,
    word: Option<u32>,
}
type FetchAccess = (u32, Result<u16, Fault>);
type Replay = (Vec<Access>, Vec<FetchAccess>);
/// Physical Seed board state used by the Rust execution host.
pub struct Seed {
    pub(super) functional: bool,
    profile: Board,
    clock: Box<Peripheral>,
    fmc: Box<Peripheral>,
    codec: Box<Peripheral>,
    peripherals: BTreeMap<u32, (u32, Peripheral)>,
    gpio: Vec<Peripheral>,
    exti: Exti,
    memory: Box<SystemMemory>,
    itcm: Vec<u8>,
    pub(super) dtcm: Vec<u8>,
    mux: [u32; 16],
    serial: Serial,
    rng: Rng,
    timer: Timer,
    timer_pins: (u8, u8),
    i2c: [I2c; 2],
    adc: BTreeMap<u32, u32>,
    adc_results: [VecDeque<u32>; 2],
    adc_timing: super::AdcTiming,
    adc_conversions: [Option<Scan>; 2],
    pub(super) carrier: Option<Box<dyn Carrier>>,
    carrier_masks: [u16; 11],
    pub(super) now: u64,
    cycles: u64,
    fraction: u128,
    rate: Rate,
    next_audio: Option<u64>,
    next_tx_slot: Option<u64>,
    sample_rate: Option<Rate>,
    audio_capture: AudioCaptureStats,
    pub(super) audio_frame_span_ns: Option<(u64, u64)>,
    captured: Vec<[f32; 2]>,
    serial_output: Vec<(u64, u8)>,
    reset_at: Option<u64>,
    pub(super) input: super::input::Input,
    pub(super) error: Option<String>,
    pub(super) waiting: bool,
    pub(super) wait_ns: u64,
    context: Option<u64>,
    log: Vec<Access>,
    fetch_log: Vec<FetchAccess>,
    cursor: usize,
    replay: BTreeMap<u64, Replay>,
    phase: u8,
    failed_vector: Option<u32>,
    wait_deadline: u64,
    return_wait: bool,
    beats: [Option<Beat>; 8],
    disables: [Option<u32>; 8],
    pending_dma: u32,
    last_reported_cpu_time: Option<u64>,
    publish_after_retirement: bool,
    reference_flash: ReferenceFlash,
    pending_core_rate: Option<(u64, Rate)>,
    dma_service: DmaService,
    last_dma_poll: u64,
}
impl Seed {
    /// Construct a Rev4, Rev5, or Rev7 board with its physical codec and straps.
    pub fn new(profile: Board) -> Result<Self, Error> {
        let mut peripherals = BTreeMap::new();
        for (base, size, kind) in [
            (0x58024800, 0x400, 0),
            (0x58000400, 0x400, 2),
            (0x40020000, 0x400, 6),
            (0x40015800, 0x400, 7),
            (0x52005000, 0x400, 8),
        ] {
            peripherals.insert(base, (size, Peripheral::new(kind)));
        }
        let mut memory = Box::new(SystemMemory::default());
        peripherals
            .get_mut(&0x52005000)
            .unwrap()
            .1
            .attach_memory(&mut memory)?;
        peripherals
            .get_mut(&0x40015800)
            .unwrap()
            .1
            .configure_audio(profile.rx_channel())?;
        let mut gpio: Vec<_> = (0..11).map(|n| Peripheral::new(100 + n)).collect();
        gpio[3].configure_revision_straps(profile.grounded_straps())?;
        let mut seed = Self {
            functional: false,
            profile,
            clock: Box::new(Peripheral::new(13)),
            fmc: Box::new(Peripheral::new(1)),
            codec: Box::new(Peripheral::new(profile.codec_kind())),
            peripherals,
            gpio,
            exti: Exti::default(),
            memory,
            itcm: vec![0; 65536],
            dtcm: vec![0; 131072],
            mux: [0; 16],
            serial: Serial::default(),
            rng: Rng::default(),
            timer: Timer::default(),
            timer_pins: (0, 0),
            i2c: core::array::from_fn(|_| I2c::default()),
            adc: BTreeMap::new(),
            adc_results: Default::default(),
            adc_timing: super::AdcTiming::default(),
            adc_conversions: [None, None],
            carrier: None,
            carrier_masks: [0; 11],
            now: 0,
            cycles: 0,
            fraction: 0,
            rate: Rate {
                numerator: 64_000_000,
                denominator: 1,
            },
            next_audio: None,
            next_tx_slot: None,
            sample_rate: None,
            audio_capture: AudioCaptureStats::default(),
            audio_frame_span_ns: None,
            captured: Vec::new(),
            serial_output: Vec::new(),
            reset_at: None,
            input: super::input::Input::default(),
            error: None,
            waiting: false,
            wait_ns: 0,
            context: None,
            log: Vec::new(),
            fetch_log: Vec::new(),
            cursor: 0,
            replay: BTreeMap::new(),
            phase: 0,
            failed_vector: None,
            wait_deadline: 0,
            return_wait: false,
            beats: [None; 8],
            disables: [None; 8],
            pending_dma: 0,
            last_reported_cpu_time: None,
            publish_after_retirement: false,
            reference_flash: ReferenceFlash::default(),
            pending_core_rate: None,
            dma_service: DmaService::Bus,
            last_dma_poll: 0,
        };
        seed.sync_memory()?;
        Ok(seed)
    }
    pub(super) fn loadable(address: u32, width: usize) -> bool {
        Self::tcm(address, width).is_some()
            || SystemMemory::is_ram(address, width)
            || SystemMemory::is_flash(address, width)
    }
    fn tcm(address: u32, width: usize) -> Option<(bool, usize)> {
        let end = u64::from(address).checked_add(width as u64)?;
        if end <= 0x10000 {
            Some((false, address as usize))
        } else if address >= 0x20000000 && end <= 0x20020000 {
            Some((true, (address - 0x20000000) as usize))
        } else {
            None
        }
    }
    pub(super) fn load_bytes(&mut self, address: u32, data: &[u8]) -> Result<(), Error> {
        if !Self::loadable(address, data.len()) {
            return Err(Error::new("firmware segment outside populated memory"));
        }
        for (i, &b) in data.iter().enumerate() {
            let a = address + i as u32;
            if let Some((data_tcm, o)) = Self::tcm(a, 1) {
                if data_tcm {
                    self.dtcm[o] = b;
                } else {
                    self.itcm[o] = b;
                }
            } else if SystemMemory::is_flash(a, 1) {
                self.memory.load_flash(a, 1, u32::from(b))?;
            } else {
                self.memory.write_dma(a, 1, u32::from(b))?;
            }
        }
        Ok(())
    }
    pub(super) fn contains(&self, a: u32) -> bool {
        Self::tcm(a, 1).is_some()
            || SystemMemory::is_ram(a, 1)
            || SystemMemory::is_flash(a, 1)
            || SystemMemory::is_qspi(a, 1)
            || (0x40000000..0x60000000).contains(&a)
            || (0xe0001000..0xe0002000).contains(&a)
            || (0xe000ed78..=0xe000ed84).contains(&a)
            || (0xe000ed90..=0xe000edb8).contains(&a)
            || (0xe000ef50..=0xe000ef78).contains(&a)
    }
    fn sync_memory(&mut self) -> Result<(), &'static str> {
        crate::synchronize_memory(&mut self.memory, &self.clock, &mut self.fmc, self.now)
    }
    pub(super) fn reset_due(&self) -> bool {
        self.reset_at.is_some_and(|deadline| self.now >= deadline)
    }
    pub(super) fn reset_board(&mut self) -> Result<(), Error> {
        self.preserve_audio_capture();
        self.serial_output.extend(self.serial.reset(self.now));
        self.rng = Rng::default();
        self.clock.reset();
        self.fmc.reset();
        for (_, p) in self.peripherals.values_mut() {
            p.reset();
        }
        for p in &mut self.gpio {
            p.reset();
        }
        self.exti = Exti::default();
        self.memory.reset_registers();
        self.timer.reset();
        self.sync_timer_pins()?;
        self.i2c = core::array::from_fn(|_| I2c::default());
        self.adc.clear();
        self.adc_results = Default::default();
        self.adc_conversions = [None, None];
        self.mux = [0; 16];
        self.beats = [None; 8];
        self.disables = [None; 8];
        self.pending_dma = 0;
        self.context = None;
        self.log.clear();
        self.fetch_log.clear();
        self.replay.clear();
        self.cursor = 0;
        self.phase = 0;
        self.failed_vector = None;
        self.wait_deadline = self.now;
        self.return_wait = false;
        self.waiting = false;
        self.wait_ns = 0;
        self.reset_at = None;
        self.pending_core_rate = None;
        self.publish_after_retirement = false;
        self.reference_flash = ReferenceFlash::default();
        if let Some(time) = &mut self.last_reported_cpu_time {
            *time = self.now;
        }
        self.rate = Rate {
            numerator: 64_000_000,
            denominator: 1,
        };
        self.fraction = 0;
        self.next_audio = None;
        self.next_tx_slot = None;
        self.sample_rate = None;
        self.sync_memory()?;
        Ok(())
    }
    fn gate(address: u32) -> Option<(u64, u64, u32)> {
        Some(match address {
            0x48021800..=0x4802180b => (0xdc, 0x84, 1 << 6),
            0x58020000..=0x58022bff => (0xe0, 0x88, 1 << ((address - 0x58020000) / 0x400)),
            0x52004000..=0x52004fff => (0xd4, 0x7c, 1 << 12),
            0x52005000..=0x520053ff => (0xd4, 0x7c, 1 << 14),
            0x40020000..=0x400203ff | 0x40020800..=0x4002083f | 0x40020880..=0x40020887 => {
                (0xd8, 0x80, 1)
            }
            0x40015800..=0x400158ff => (0xf0, 0x98, 1 << 22),
            0x40011000..=0x400113ff => (0xf0, 0x98, 1 << 4),
            0x40000000..=0x400003ff => (0xe8, 0x90, 1),
            0x40005400..=0x400057ff => (0xe8, 0x90, 1 << 21),
            0x40005800..=0x40005bff => (0xe8, 0x90, 1 << 22),
            0x40022000..=0x400223ff => (0xd8, 0x80, 1 << 5),
            0x58000400..=0x580007ff => (0xf4, 0x9c, 1 << 1),
            _ => return None,
        })
    }
    fn active(&self, address: u32) -> bool {
        Self::gate(address).is_none_or(|(enable, reset, mask)| {
            self.clock.clocks().read(enable) & mask != 0
                && self.clock.clocks().read(reset) & mask == 0
        })
    }
    fn resets(&mut self, offset: u32, value: u32) {
        if offset == 0x98 && value & (1 << 22) != 0 {
            self.preserve_audio_capture();
        }
        for (&base, (_, p)) in &mut self.peripherals {
            if Self::gate(base)
                .is_some_and(|(_, reset, mask)| reset == u64::from(offset) && value & mask != 0)
            {
                p.reset();
            }
        }
        if offset == 0x9c && value & (1 << 1) != 0 {
            self.exti.routes = [0; 4];
        }
        if offset == 0x7c && value & (1 << 12) != 0 {
            self.fmc.reset();
        }
        if offset == 0x88 {
            for (port, gpio) in self.gpio.iter_mut().enumerate() {
                if value & (1 << port) != 0 {
                    gpio.reset();
                }
            }
        }
        if offset == 0x80 && value & 1 != 0 {
            self.beats = [None; 8];
            self.disables = [None; 8];
            self.pending_dma = 0;
            self.mux = [0; 16];
        }
        if offset == 0x80 && value & (1 << 5) != 0 {
            self.adc.clear();
            self.adc_results = Default::default();
            self.adc_conversions = [None, None];
        }
        if offset == 0x84 && value & (1 << 6) != 0 {
            self.rng = Rng::default();
        }
        if offset == 0x90 {
            if value & 1 != 0 {
                self.timer.reset();
            }
            for (bus, i2c) in self.i2c.iter_mut().enumerate() {
                if value & (1 << (21 + bus)) != 0 {
                    *i2c = I2c::default();
                }
            }
        }
        if offset == 0x98 && value & (1 << 4) != 0 {
            self.serial_output.extend(self.serial.reset(self.now));
        }
    }
    pub(super) fn synchronize(&mut self, cycles: u64) -> Result<(), Error> {
        if self.functional && cycles == self.cycles {
            return Ok(());
        }
        let mut delta = cycles
            .checked_sub(self.cycles)
            .ok_or("CPU clock moved backwards")?;
        let publish = delta != 0 && std::mem::take(&mut self.publish_after_retirement);
        self.cycles = cycles;
        if let Some((deadline, rate)) = self.pending_core_rate {
            let remaining_ns = deadline.saturating_sub(self.now);
            let phase = u128::from(remaining_ns) * u128::from(self.rate.numerator);
            let period = u128::from(self.rate.denominator) * 1_000_000_000;
            let old_cycles = phase.saturating_sub(self.fraction).div_ceil(period) as u64;
            if old_cycles <= delta {
                self.advance_core_time(old_cycles)?;
                delta -= old_cycles;
                self.pending_core_rate = None;
                self.apply_core_rate(rate);
            }
        }
        self.advance_core_time(delta)?;
        if publish {
            self.last_reported_cpu_time = Some(self.now);
        }
        Ok(())
    }
    fn advance_core_time(&mut self, delta: u64) -> Result<(), Error> {
        self.fraction += u128::from(delta) * u128::from(self.rate.denominator) * 1_000_000_000;
        let ns = self.fraction / u128::from(self.rate.numerator);
        self.fraction %= u128::from(self.rate.numerator);
        let end = self
            .now
            .checked_add(ns as u64)
            .ok_or("board time overflow")?;
        if self.dma_service == DmaService::Renode || self.last_reported_cpu_time.is_some() {
            // The peripheral clock can fire between two core clock edges.
            // Timestamp the bus beat at the poll, before advancing to the
            // next instruction or sampling the CPU's interrupt lines.
            let mut until_poll = RENODE_PERIPHERAL_POLL_NS - self.now % RENODE_PERIPHERAL_POLL_NS;
            while end - self.now > until_poll {
                self.advance_peripherals(self.now + until_poll)?;
                until_poll = RENODE_PERIPHERAL_POLL_NS;
            }
        }
        if let Some(slot) = self
            .next_tx_slot
            .filter(|&slot| self.now < slot && slot < end)
        {
            self.advance_peripherals(slot)?;
        }
        self.advance_peripherals(end)
    }
    fn advance_peripherals(&mut self, end: u64) -> Result<(), Error> {
        if let Some(reported) = &mut self.last_reported_cpu_time {
            // Renode synchronizes at the scheduler boundary and when it
            // resumes a memory transaction after yielding for the bus.
            if self.waiting {
                *reported = end;
            } else if end / RENODE_CPU_QUANTUM_NS != self.now / RENODE_CPU_QUANTUM_NS {
                *reported = end - end % RENODE_CPU_QUANTUM_NS;
            }
        }
        let previous = self.now;
        let ns = end - previous;
        self.now = end;
        if !self.functional {
            self.sync_memory()?;
        }
        self.serial.advance(self.now);
        let timer_rate = self.timer_rate()?;
        let timer_deadline = self.last_reported_cpu_time.is_some()
            && self
                .timer
                .next_ns(timer_rate)
                .is_some_and(|delay| delay <= ns);
        self.timer.advance(ns, timer_rate);
        if timer_deadline {
            self.last_reported_cpu_time = Some(self.now);
        }
        self.sync_timer_pins()?;
        self.advance_adc(ns)?;
        let qrate = self.clock.qspi_clock()?;
        self.peripherals
            .get_mut(&0x52005000)
            .unwrap()
            .1
            .advance_qspi(self.now, qrate)?;
        let (cr, frame) = self.audio_clock_registers()?;
        let count = self.advance_audio_clock(previous, cr, frame)?;
        if count > 0 {
            if self.last_reported_cpu_time.is_some() {
                // The reference DMA poll runs before the SAI tick. A new
                // frame's FIFO requests are available to the next poll.
                self.pump_dma()?;
            }
            let mclk = self.clock.clocks().sai_mclk(cr, frame)?;
            let rate = self.clock.clocks().sample_rate(cr, frame)?;
            self.codec.validate_codec_clocks(mclk, rate)?;
            self.sample_rate = Some(rate);
            let first = self.audio_capture.first_rate.get_or_insert(rate);
            self.audio_capture.mixed_sample_rates |= *first != rate;
            for _ in 0..count {
                let sample = self.input.next(rate);
                self.peripherals
                    .get_mut(&0x40015800)
                    .unwrap()
                    .1
                    .audio_frame_with_codec(&mut self.codec, sample, false)?;
                let first = self
                    .audio_frame_span_ns
                    .map_or(self.now, |(first, _)| first);
                self.audio_frame_span_ns = Some((first, self.now));
                self.pump_dma()?;
            }
        }
        self.service_tx_slot()?;
        self.pump_dma()?;
        if !self.functional
            || self
                .carrier
                .as_ref()
                .and_then(|c| c.next_event())
                .is_some_and(|t| t <= self.now)
        {
            self.update_carrier()?;
        }
        Ok(())
    }

    fn service_tx_slot(&mut self) -> Result<(), &'static str> {
        let sai = &mut self.peripherals.get_mut(&0x40015800).unwrap().1.sai;
        self.next_tx_slot = None;
        if self.next_audio.is_none() {
            sai.discard_first_tx_slot();
            return Ok(());
        }
        // At the empty watermark DMA fills only one FIFO word. Clock the
        // first stereo slot separately so DMA can refill before the second.
        if self.last_reported_cpu_time.is_none() && sai.needs_first_tx_slot() {
            let Some(delay) = self.clock.clocks().audio_midpoint_ns() else {
                return Ok(());
            };
            if delay == 0 {
                sai.service_first_tx_slot();
            } else {
                self.next_tx_slot =
                    Some(self.now.checked_add(delay).ok_or("SAI deadline overflow")?);
            }
        }
        Ok(())
    }
    fn advance_audio_clock(
        &mut self,
        previous: u64,
        cr: u32,
        frame: u32,
    ) -> Result<u32, &'static str> {
        let reference = self.last_reported_cpu_time.is_some();
        let (clock_time, elapsed) = if reference {
            let now = self.now - self.now % RENODE_PERIPHERAL_POLL_NS;
            let start = previous - previous % RENODE_PERIPHERAL_POLL_NS;
            (now, now - start)
        } else {
            (self.now, self.now - previous)
        };
        let count = if reference && elapsed == 0 {
            0
        } else {
            self.clock.audio_clock(cr, frame, elapsed)?
        };
        self.next_audio = self.clock.next_audio_ns(cr, frame)?.map(|delay| {
            clock_time
                + if reference {
                    delay.div_ceil(RENODE_PERIPHERAL_POLL_NS) * RENODE_PERIPHERAL_POLL_NS
                } else {
                    delay
                }
        });
        Ok(count)
    }
    fn audio_clock_registers(&mut self) -> Result<(u32, u32), &'static str> {
        let sai = &mut self.peripherals.get_mut(&0x40015800).unwrap().1;
        for base in [0, 32] {
            let cr = sai.read(base + 4)?;
            if cr & (1 << 16) != 0 && cr & 2 == 0 {
                return Ok((cr, sai.read(base + 0xc)?));
            }
        }
        Ok((sai.read(4)? & !(1 << 16), sai.read(0xc)?))
    }
    pub(super) fn next_cycles(&self, maximum_ns: u64) -> Result<u32, Error> {
        let mut ns = maximum_ns.max(1);
        // 100 us is also the bounded fallback for peripherals without an IRQ deadline.
        ns = ns.min(100_000);
        if self.beats.iter().any(Option::is_some) {
            ns = ns.min(1000);
            if self.dma_service == DmaService::Renode {
                ns = ns.min(RENODE_PERIPHERAL_POLL_NS - self.now % RENODE_PERIPHERAL_POLL_NS);
            }
        }
        for event in [
            self.serial.next(),
            self.peripherals[&0x52005000].1.next_qspi_event(),
            self.next_adc_event(),
            self.carrier.as_ref().and_then(|c| c.next_event()),
        ]
        .into_iter()
        .flatten()
        {
            ns = ns.min(event.saturating_sub(self.now).max(1));
        }
        if let Some(t) = self.timer.next_ns(self.timer_rate()?) {
            ns = ns.min(t);
        }
        if let Some((deadline, _)) = self.pending_core_rate {
            ns = ns.min(deadline.saturating_sub(self.now).max(1));
        }
        if let Some(deadline) = self.reset_at {
            ns = ns.min(deadline.saturating_sub(self.now).max(1));
        }
        // The SAI deadline is read without mutating FIFO state.
        if let Some(next) = self.next_audio {
            ns = ns.min(next.saturating_sub(self.now).max(1));
        }
        if let Some(next) = self.next_tx_slot {
            ns = ns.min(next.saturating_sub(self.now).max(1));
        }
        // Invert synchronize's accumulated phase, rather than starting a new
        // clock period at every wait. Select the first edge reaching the event.
        // The reference converts a bus wait into a whole number of CPU
        // cycles before it skips execution.
        let fraction = if self.waiting && self.last_reported_cpu_time.is_some() {
            0
        } else {
            self.fraction
        };
        let cycles = (u128::from(ns) * u128::from(self.rate.numerator) - fraction)
            .div_ceil(u128::from(self.rate.denominator) * 1_000_000_000)
            .max(1);
        Ok(cycles.min(u128::from(u32::MAX)) as u32)
    }
    fn timer_rate(&self) -> Result<Option<Rate>, &'static str> {
        if self.active(0x40000000) {
            self.clock.clocks().domain_rate(6)
        } else {
            Ok(None)
        }
    }
    fn sync_timer_pins(&mut self) -> Result<(), &'static str> {
        let (driven, levels) = self.timer.output_state();
        let (previous_driven, previous_levels) = self.timer_pins;
        let changed = (previous_driven ^ driven) | (previous_levels ^ levels);
        if changed == 0 {
            return Ok(());
        }
        for (channel, pins) in TIM2_ROUTES.into_iter().enumerate() {
            let mask = 1 << channel;
            if changed & mask == 0 {
                continue;
            }
            let level = (driven & mask != 0).then_some(levels & mask != 0);
            for &(port, pin) in pins {
                self.update_gpio(port, |gpio| {
                    gpio.drive_alternate_pin(pin as u32, 1, level);
                    Ok(())
                })?;
            }
        }
        self.timer_pins = (driven, levels);
        Ok(())
    }
    pub(super) fn take_exti_event(&mut self) -> bool {
        self.exti.take_event()
    }
    pub(super) fn interrupts(&mut self) -> impl Iterator<Item = (usize, bool)> {
        let dma = self.peripherals[&0x40020000].1.dma_interrupts();
        let other = [
            (4, self.memory.flash_irq()),
            (
                48,
                self.fmc.read(0x158).unwrap_or(0) & 1 != 0
                    && self.fmc.read(0x154).unwrap_or(0) & (1 << 14) != 0,
            ),
            (87, self.peripherals[&0x40015800].1.audio_interrupt()),
            (92, self.peripherals[&0x52005000].1.qspi_interrupt()),
            (37, self.serial.irq(self.now)),
            (28, self.timer.irq()),
            (31, self.i2c[0].event_irq() && self.active(0x40005400)),
            (33, self.i2c[1].event_irq() && self.active(0x40005800)),
            (
                18,
                self.active(0x40022000)
                    && [0, 0x100].into_iter().any(|base| {
                        self.adc.get(&base).copied().unwrap_or(0)
                            & self.adc.get(&(base + 4)).copied().unwrap_or(0)
                            & 0x7ff
                            != 0
                    }),
            ),
        ];
        [11, 12, 13, 14, 15, 16, 17, 47]
            .into_iter()
            .enumerate()
            .map(move |(i, irq)| (irq, dma & (1 << i) != 0))
            .chain(other)
            .chain(self.exti.interrupts())
    }
    fn outputs(&mut self) -> Result<[u16; 11], &'static str> {
        let mut r = [0; 11];
        for (i, p) in self.gpio.iter_mut().enumerate() {
            r[i] = p.read(0x10)? as u16;
        }
        Ok(r)
    }
    fn update_carrier(&mut self) -> Result<(), &'static str> {
        if self.carrier.is_none() {
            return Ok(());
        }
        let outputs = self.outputs()?;
        if let Some(carrier) = &mut self.carrier {
            let pins = carrier.pins(&outputs, self.now);
            for (port, (mask, levels)) in pins.into_iter().enumerate() {
                let previous = self.carrier_masks[port];
                if mask | previous != 0 {
                    self.update_gpio(port, |gpio| {
                        for pin in 0..16 {
                            if mask & (1 << pin) != 0 {
                                gpio.drive_pin(pin, levels & (1 << pin) != 0)?;
                            } else if previous & (1 << pin) != 0 {
                                gpio.release_pin(pin)?;
                            }
                        }
                        Ok(())
                    })?;
                }
                self.carrier_masks[port] = mask;
            }
        }
        Ok(())
    }
    fn update_gpio(
        &mut self,
        port: usize,
        update: impl FnOnce(&mut Peripheral) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let capture = port <= 1 && self.timer.uses_input_capture() && self.active(0x40000000);
        let gpio = &mut self.gpio[port];
        if !self.exti.watches_gpio() && !capture {
            return update(gpio);
        }
        let before = gpio.read(0x10)? as u16;
        update(gpio)?;
        let after = gpio.read(0x10)? as u16;
        self.exti.observe_gpio(port, before, after);
        if capture {
            let changed = before ^ after;
            for (channel, pins) in TIM2_ROUTES.into_iter().enumerate() {
                for &(route_port, pin) in pins {
                    let mask = 1 << pin;
                    if route_port == port
                        && changed & mask != 0
                        && gpio.alternate_pin_selected(pin, 1)
                    {
                        self.timer.capture_edge(channel, after & mask != 0);
                    }
                }
            }
        }
        Ok(())
    }
    pub(super) fn set_external_pin(
        &mut self,
        port: u8,
        pin: u8,
        level: Option<bool>,
    ) -> Result<(), &'static str> {
        if port > 10 || pin > 15 {
            return Err("GPIO port/pin outside A0..K15");
        }
        self.update_gpio(usize::from(port), |gpio| match level {
            Some(high) => gpio.drive_pin(u32::from(pin), high),
            None => gpio.release_pin(u32::from(pin)),
        })
    }
    pub(super) fn receive_serial(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        let rate = self
            .clock
            .clocks()
            .usart1_rate()?
            .ok_or("USART1 kernel clock is stopped")?;
        self.serial.receive(bytes, self.now, rate)
    }
    pub(super) fn receive_serial_immediate(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        self.serial.receive_immediate(bytes)
    }
    fn write_serial(&mut self, offset: u32, value: u32) -> Result<(), &'static str> {
        let rate = if offset == 0x28 {
            self.clock.clocks().usart1_rate()?
        } else {
            None
        };
        self.serial.write(offset, value, self.now, rate)
    }
    pub(super) fn take_serial(&mut self) -> Vec<(u64, u8)> {
        let mut output = std::mem::take(&mut self.serial_output);
        output.extend(self.serial.take());
        output
    }
    pub(super) fn take_audio(&mut self) -> Vec<[f32; 2]> {
        let mut output = std::mem::take(&mut self.captured);
        output.extend(
            self.peripherals
                .get_mut(&0x40015800)
                .unwrap()
                .1
                .take_audio()
                .unwrap_or_default(),
        );
        output
    }
    fn preserve_audio_capture(&mut self) {
        self.audio_capture = self.audio_capture_stats();
        self.captured
            .append(&mut self.peripherals.get_mut(&0x40015800).unwrap().1.sai.output);
    }
    pub(super) fn audio_capture_stats(&self) -> AudioCaptureStats {
        let sai = &self.peripherals[&0x40015800].1.sai;
        let mut stats = self.audio_capture;
        stats.frames += sai.frames as u64;
        stats.underruns += sai.underruns;
        stats.overruns += sai.overruns;
        stats
    }
    pub(super) fn sample_rate(&self) -> Option<Rate> {
        self.sample_rate
    }
    pub(super) fn nonvolatile_image(&self) -> Vec<u8> {
        self.peripherals[&0x52005000].1.nonvolatile_image()
    }
    pub(super) fn nonvolatile_revision(&self) -> u64 {
        self.peripherals[&0x52005000].1.nonvolatile_revision()
    }
    pub(super) fn restore_nonvolatile_image(&mut self, image: &[u8]) -> Result<(), &'static str> {
        self.peripherals
            .get_mut(&0x52005000)
            .unwrap()
            .1
            .restore_nonvolatile_image(image)
    }
    pub(super) fn contention(
        &mut self,
        target: usize,
        ns: u64,
        write: bool,
    ) -> Result<(), &'static str> {
        self.memory.inject_bus_load_kind(target, ns, write)
    }
    pub(super) fn memory_report(&self) -> String {
        format!(
            "{}{}",
            self.memory.stats(),
            self.clock.clocks().audio_observations().report()
        )
    }
    pub(super) fn host_read(&mut self, a: u32, w: usize) -> Result<u32, &'static str> {
        self.read(a, w, false)
    }
    pub(super) fn host_write(&mut self, a: u32, w: usize, v: u32) -> Result<(), &'static str> {
        self.write(a, w, v, false)
    }
    fn tcm_read(&self, a: u32, w: usize) -> Option<u32> {
        let (data, o) = Self::tcm(a, w)?;
        let bytes = if data { &self.dtcm } else { &self.itcm };
        Some(
            bytes[o..o + w]
                .iter()
                .enumerate()
                .fold(0, |v, (i, b)| v | (u32::from(*b) << (8 * i))),
        )
    }
    fn read(&mut self, a: u32, w: usize, cpu: bool) -> Result<u32, &'static str> {
        if let Some(v) = self.tcm_read(a, w) {
            return Ok(v);
        }
        if SystemMemory::is_ram(a, w) || SystemMemory::is_flash(a, w) || SystemMemory::is_qspi(a, w)
        {
            return if cpu {
                self.memory.read_cpu(a, w)
            } else {
                self.memory.read_dma(a, w)
            };
        }
        if !self.active(a) {
            return Ok(0);
        }
        if (0x58020000..0x58022c00).contains(&a) {
            let p = ((a - 0x58020000) / 0x400) as usize;
            self.update_carrier()?;
            return self.gpio[p].read(u64::from((a - 0x58020000) % 0x400));
        }
        // The HAL reads RDR as u8/u16. Each access consumes exactly one received character.
        if (w == 1 || w == 2) && a == 0x40011024 {
            return self
                .serial
                .read(0x24, self.now)
                .map(|value| value & if w == 1 { 0xff } else { 0xffff });
        }
        if w != 4 && !(0x52005000..0x52005034).contains(&a) {
            return Err("unsupported peripheral access width");
        }
        match a {
            // STM32H750 device ID and revision V silicon, independent of the codec profile.
            0x5c001000 => Ok(0x2003_0450),
            0x48021800..=0x48021808 => self.rng.read(a - 0x48021800),
            0x58000000..=0x580003ff => self.exti.read(a - 0x58000000),
            0x58000408 | 0x5800040c | 0x58000410 | 0x58000414 => {
                Ok(u32::from(self.exti.routes[((a - 0x58000408) / 4) as usize]))
            }
            0x58024400..=0x580247ff => self.clock.read(u64::from(a - 0x58024400)),
            0x52004000..=0x52004fff => self.fmc.read(u64::from(a - 0x52004000)),
            0x52002000..=0x520021ff => self.memory.flash_read_reg(u64::from(a - 0x52002000)),
            0x51000000..=0x510fffff => self.memory.fabric.axi.read(u64::from(a - 0x51000000)),
            0x40011000..=0x4001102c => self.serial.read(a - 0x40011000, self.now),
            0x40000000..=0x40000050 => self.timer.read(a - 0x40000000),
            0x40020800..=0x4002083f => Ok(self.mux[((a - 0x40020800) / 4) as usize]),
            0x40020880 | 0x40020884 => Ok(0), // Bypassed synchronization cannot overrun.
            0x40005400..=0x40005bff => {
                self.i2c[((a - 0x40005400) / 0x400) as usize].read((a - 0x40005400) % 0x400)
            }
            0x40022000..=0x400223ff => self.adc_read(a - 0x40022000),
            0xe0001000..=0xe0001fff => self.clock.dwt(u64::from(a - 0xe0001000), None, self.now),
            0xe000ed90 => Ok(16 << 8),
            0xe000ed94..=0xe000edb8 => self.memory.read_mpu(u64::from(a - 0xe000e000)),
            0xe000ed78..=0xe000ed84 => self.memory.read_scb(u64::from(a - 0xe000e000)),
            _ => {
                if let Some((&base, (size, p))) = self.peripherals.range_mut(..=a).next_back() {
                    if a - base < *size {
                        if base == 0x52005000 {
                            return p.qspi_read(u64::from(a - base), w);
                        }
                        return p.read(u64::from(a - base));
                    }
                }
                Err("unmapped peripheral read")
            }
        }
    }
    fn write(&mut self, a: u32, w: usize, v: u32, cpu: bool) -> Result<(), &'static str> {
        if self.functional
            && ((0x52002004..0x52002200).contains(&a)
                || (0x40020010..0x400200d0).contains(&a)
                    && (a - 0x40020010).is_multiple_of(0x18)
                    && v & 1 != 0)
        {
            return Err("flash programming and DMA require the timed runtime");
        }
        if let Some((data, o)) = Self::tcm(a, w) {
            let memory = if data { &mut self.dtcm } else { &mut self.itcm };
            memory[o..o + w].copy_from_slice(&v.to_le_bytes()[..w]);
            return Ok(());
        }
        if SystemMemory::is_ram(a, w) || SystemMemory::is_flash(a, w) || SystemMemory::is_qspi(a, w)
        {
            return if cpu {
                self.memory.write_cpu(a, w, v)
            } else {
                self.memory.write_dma(a, w, v)
            };
        }
        if !self.active(a) {
            return Ok(());
        }
        if (0x58020000..0x58022c00).contains(&a) && w == 4 {
            let p = ((a - 0x58020000) / 0x400) as usize;
            let offset = u64::from((a - 0x58020000) % 0x400);
            self.update_gpio(p, |gpio| gpio.write(offset, v))?;
            if p == 1 && self.profile == Board::Rev4 {
                let high = self.gpio[1].read(0x10)? & (1 << 11) != 0;
                self.codec.codec_control(high)?;
            }
            if self.functional {
                self.update_carrier()?;
            }
            return Ok(());
        }
        // TDR accepts the same byte/halfword accesses used by embedded-hal's serial Tx.
        if (w == 1 || w == 2) && a == 0x40011028 {
            return self.write_serial(0x28, v & if w == 1 { 0xff } else { 0xffff });
        }
        if w != 4 && !(0x52005000..0x52005034).contains(&a) {
            return Err("unsupported peripheral access width");
        }
        match a {
            0x48021800..=0x48021808 => self.rng.write(a - 0x48021800, v)?,
            0x58000000..=0x580003ff => self.exti.write(a - 0x58000000, v)?,
            0x58000408 | 0x5800040c | 0x58000410 | 0x58000414 => {
                self.exti.routes[((a - 0x58000408) / 4) as usize] = v as u16;
            }
            0x58024400..=0x580247ff => {
                self.resets(a - 0x58024400, v);
                self.clock.dwt(0, None, self.now)?;
                self.clock
                    .write(u64::from(a - 0x58024400), rcc_ready(a - 0x58024400, v))?;
                let rate = self
                    .clock
                    .clocks()
                    .core_rate()?
                    .ok_or("core clock stopped")?;
                self.set_core_rate(rate);
                self.sync_memory()?;
                self.sync_timer_pins()?;
            }
            0x52004000..=0x52004fff => {
                self.fmc.write(u64::from(a - 0x52004000), v)?;
                self.sync_memory()?;
            }
            0x52002000..=0x520021ff => {
                self.memory
                    .flash_write_reg(u64::from(a - 0x52002000), v, w)?
            }
            0x51000000..=0x510fffff => {
                self.memory.fabric.axi.write(u64::from(a - 0x51000000), v)?
            }
            0x40011000..=0x4001102c => self.write_serial(a - 0x40011000, v)?,
            0x40000000..=0x40000050 => {
                let offset = a - 0x40000000;
                let starts = cpu && offset == 0 && v & 1 != 0 && self.timer.read(0)? & 1 == 0;
                self.timer.write(offset, v)?;
                if let Some(published) = self.last_reported_cpu_time.filter(|_| starts) {
                    // The reference starts the timer on its published clock
                    // when CEN changes. Account for that elapsed fraction.
                    self.timer.advance(self.now - published, self.timer_rate()?);
                }
                self.sync_timer_pins()?;
            }
            0x40020800..=0x4002083f => {
                if v & !127 != 0 {
                    return Err("DMAMUX synchronization is unsupported");
                }
                self.mux[((a - 0x40020800) / 4) as usize] = v;
            }
            0x40020884 => {} // DMAMUX channel synchronization overrun flag clear.
            0x40005400..=0x40005bff => {
                let bus = ((a - 0x40005400) / 0x400) as usize;
                let carrier = &mut self.carrier;
                let profile = self.profile;
                let address_ack = |address, read| {
                    (bus == 1 && address == 0x1a && profile == Board::Rev5)
                        || carrier
                            .as_mut()
                            .is_some_and(|c| c.i2c_ack(bus as u8 + 1, address, read))
                };
                let offset = (a - 0x40005400) % 0x400;
                if let Some((address, transfer)) = self.i2c[bus].write(offset, v, address_ack)? {
                    self.i2c_transfer(bus, address, transfer)?;
                }
            }
            0x40022000..=0x400223ff => self.adc_write(a - 0x40022000, v)?,
            0xe0001000..=0xe0001fff => {
                self.clock
                    .dwt(u64::from(a - 0xe0001000), Some(v), self.now)?;
            }
            0xe000ed78..=0xe000edb8 | 0xe000ef50..=0xe000ef78 => {
                self.memory.write_scb(u64::from(a - 0xe000e000), v)?
            }
            _ => {
                if let Some((&base, (size, p))) = self.peripherals.range_mut(..=a).next_back() {
                    if a - base < *size {
                        if base == 0x52005000 {
                            p.qspi_write(u64::from(a - base), w, v)?;
                        } else {
                            let offset = u64::from(a - base);
                            let mut value = v;
                            if base == 0x40020000 && offset >= 0x10 {
                                let stream = ((offset - 0x10) / 0x18) as usize;
                                let register = (offset - 0x10) % 0x18;
                                if stream < 8 && self.beats[stream].is_some() {
                                    if matches!(register, 12 | 16) {
                                        let cr = p.read(0x10 + stream as u64 * 0x18)?;
                                        if cr & (1 << 18) != 0
                                            && ((register == 16) == (cr & (1 << 19) != 0))
                                        {
                                            return Err("active DMA double-buffer rewrite during an in-flight beat");
                                        }
                                    }
                                    if register == 0 && value & 1 == 0 {
                                        self.disables[stream] = Some(value);
                                        value |= 1;
                                    }
                                }
                            }
                            p.write(offset, value)?;
                        }
                        self.pump_dma()?;
                        return Ok(());
                    }
                }
                return Err("unmapped peripheral write");
            }
        }
        Ok(())
    }
    fn i2c_transfer(
        &mut self,
        bus: usize,
        address: u8,
        transfer: Transfer,
    ) -> Result<(), &'static str> {
        if bus == 1 && address == 0x1a && self.profile == Board::Rev5 {
            return match transfer {
                Transfer::Write(bytes) => self.codec.i2c_write(&bytes),
                Transfer::Read(_) => Err("reads from the built-in I2C codec are unsupported"),
            };
        }
        let carrier = self
            .carrier
            .as_mut()
            .ok_or("no I2C device attached at this address")?;
        let result = match transfer {
            Transfer::Write(bytes) => carrier.i2c_write(bus as u8 + 1, address, &bytes),
            Transfer::Read(mut bytes) => {
                let result = carrier.i2c_read(bus as u8 + 1, address, &mut bytes);
                if result.is_ok() {
                    self.i2c[bus].supply_read(bytes);
                }
                result
            }
        };
        if let Err(error) = result {
            self.error = Some(error.to_string());
            return Err("carrier I2C transaction failed");
        }
        Ok(())
    }
    fn stall(&mut self, ns: u64) -> Fault {
        self.memory.take_cpu_debt();
        self.waiting = true;
        self.wait_ns = ns.max(1);
        self.wait_deadline = self.now.saturating_add(self.wait_ns);
        if let Some(context) = self.context {
            self.replay
                .insert(context, (self.log.clone(), self.fetch_log.clone()));
        }
        Fault::Preciserr
    }
    fn stall_data_access(&mut self, ns: u64) -> Fault {
        if self.last_reported_cpu_time.is_some() {
            let pc = (self.context.unwrap_or(0) >> 32) as u32;
            if SystemMemory::is_flash(pc, 2) && self.memory.single_instruction_translation(pc) {
                // Retrying the reference block fetches uncached code again.
                // The transaction log still protects completed data accesses.
                self.fetch_log.clear();
            }
            let budget = self.reference_instruction_budget().unwrap_or(1);
            if self
                .reference_flash
                .interrupt_block(&mut self.memory, pc, budget)
            {
                self.fetch_log.clear();
            }
        }
        self.stall(ns)
    }
    pub(super) fn set_reference_timing(&mut self, enabled: bool) {
        self.timer.set_reference_timing(enabled);
        if !enabled {
            if let Some((_, rate)) = self.pending_core_rate.take() {
                self.apply_core_rate(rate);
            }
        }
        self.last_reported_cpu_time = enabled.then_some(self.now);
        self.publish_after_retirement = false;
        self.reference_flash = ReferenceFlash::default();
    }
    fn reference_instruction_budget(&self) -> Result<usize, &'static str> {
        let mut ns = RENODE_CPU_QUANTUM_NS - self.now % RENODE_CPU_QUANTUM_NS;
        if let Some(timer) = self.timer.next_ns(self.timer_rate()?) {
            ns = ns.min(timer);
        }
        let cycles = u128::from(ns) * u128::from(self.rate.numerator)
            / (u128::from(self.rate.denominator) * 1_000_000_000);
        Ok(cycles.max(1) as usize)
    }
    fn set_core_rate(&mut self, rate: Rate) {
        if rate == self.rate {
            self.pending_core_rate = None;
        } else if self.last_reported_cpu_time.is_some() {
            // Renode keeps the old MIPS value for its current CPU interval.
            let next = RENODE_CPU_QUANTUM_NS - self.now % RENODE_CPU_QUANTUM_NS;
            self.pending_core_rate = Some((self.now.saturating_add(next), rate));
        } else {
            self.apply_core_rate(rate);
        }
    }
    fn apply_core_rate(&mut self, rate: Rate) {
        self.fraction =
            crate::cpu_progress::rescale_phase(self.fraction, self.rate.numerator, rate.numerator);
        self.rate = rate;
    }
    pub(super) fn reference_bus_wait(&self) -> Option<(u64, bool)> {
        if !self.waiting || self.last_reported_cpu_time.is_none() {
            return None;
        }
        let remaining = self.wait_deadline.saturating_sub(self.now);
        (remaining != 0).then_some((remaining, self.memory.wait_interruptible))
    }
    fn failure(&mut self, a: u32, w: usize, write: bool, error: &str) -> Fault {
        if crate::qspi::mapped_bus_error(error)
            || crate::bus::sdram_bus_error(error)
            || crate::flash::bus_error(error)
        {
            if self.phase == 2 {
                self.failed_vector = Some(a);
            }
            return Fault::Preciserr;
        }
        if self.error.is_none() {
            self.error = Some(format!(
                "{}{} at 0x{a:08x}: {error}",
                if write { "write" } else { "read" },
                w
            ));
        }
        Fault::Preciserr
    }
    fn cpu_transfer(&mut self, a: u32, w: usize, write: bool, v: u32) -> Result<u32, Fault> {
        // The reference publishes memory time only on accesses routed through
        // the architecture adapter. DWT and ordinary MMIO have their own clocks.
        let synchronizes_memory = SystemMemory::is_ram(a, w)
            || SystemMemory::is_flash(a, w)
            || SystemMemory::is_qspi(a, w)
            || matches!(a, 0x51000000..=0x510fffff | 0x52002000..=0x520021ff)
            || (write
                && matches!(a, 0x58024400..=0x580247ff | 0xe000ed84 | 0xe000ed94..=0xe000edb8 | 0xe000ef50..=0xe000ef74));
        if self.phase == 0 && synchronizes_memory {
            if let Some(reported) = &mut self.last_reported_cpu_time {
                *reported = self.now;
            }
        }
        let previous = self.log.get(self.cursor).copied();
        if let Some(previous) = previous {
            if (previous.address, previous.width, previous.write) != (a, w, write)
                || (write && previous.value != v)
            {
                return Err(self.failure(
                    a,
                    w,
                    write,
                    "instruction retry changed its access sequence",
                ));
            }
            self.cursor += 1;
            return previous.fault.map_or(Ok(previous.value), Err);
        }
        let mut value = u64::from(v);
        let result = if SystemMemory::is_ram(a, w)
            || SystemMemory::is_flash(a, w)
            || SystemMemory::is_qspi(a, w)
        {
            let context = match self.phase {
                1 => u64::MAX - 1,
                2 => u64::MAX,
                3 => u64::MAX - 2,
                _ => self.context.unwrap_or(0),
            };
            if self.context.is_some() && self.phase == 0 {
                match self.memory.access_wait(a, w, write, false) {
                    Ok(0) => {
                        if write {
                            self.memory.write_cpu(a, w, v).map(|()| v)
                        } else {
                            self.memory.read_cpu(a, w)
                        }
                    }
                    Ok(ns) => return Err(self.stall_data_access(ns)),
                    Err(e) => Err(e),
                }
            } else if self.context.is_some() {
                match self.memory.cpu_access(context, a, w, write, &mut value) {
                    Ok(0) => Ok(value as u32),
                    Ok(ns) => return Err(self.stall(ns)),
                    Err(e) => Err(e),
                }
            } else if write {
                self.memory.write_cpu(a, w, v).map(|()| v)
            } else {
                self.memory.read_cpu(a, w)
            }
        } else if write {
            self.write(a, w, v, true).map(|()| v)
        } else {
            self.read(a, w, true)
        };
        match result {
            Ok(value) => {
                if previous.is_none() {
                    self.log.push(Access {
                        address: a,
                        width: w,
                        write,
                        value,
                        fault: None,
                    });
                }
                self.cursor += 1;
                Ok(value)
            }
            Err(error) => {
                let fault = self.failure(a, w, write, error);
                if self.error.is_none() {
                    self.log.push(Access {
                        address: a,
                        width: w,
                        write,
                        value: v,
                        fault: Some(fault),
                    });
                    self.cursor += 1;
                }
                Err(fault)
            }
        }
    }
    fn fetch(&mut self, a: u32) -> Result<u16, Fault> {
        if let Some(&(_, result)) = self.fetch_log.iter().find(|&&(address, _)| address == a) {
            return result;
        }
        let result = self.fetch_inner(a);
        if !self.waiting {
            self.fetch_log.push((a, result));
        }
        result
    }
    fn fetch_inner(&mut self, a: u32) -> Result<u16, Fault> {
        if let Some(value) = self.tcm_read(a, 2) {
            return Ok(value as u16);
        }
        if !(SystemMemory::is_flash(a, 2)
            || SystemMemory::is_ram(a, 2)
            || SystemMemory::is_qspi(a, 2))
        {
            return Err(self.failure(a, 2, false, "instruction fetch outside populated memory"));
        }
        let pc = (self.context.unwrap_or(0) >> 32) as u32;
        let quantum = self.now / RENODE_CPU_QUANTUM_NS;
        if self.last_reported_cpu_time.is_some() && a == pc {
            if let Some((first, second)) = self.reference_flash.instruction(pc, quantum) {
                if let Some(second) = second {
                    self.fetch_log.push((pc + 2, Ok(second)));
                }
                return Ok(first);
            }
        }
        self.memory
            .decode_instruction(a, 2)
            .map_err(|e| self.failure(a, 2, false, e))?;
        let prepare_block = self.last_reported_cpu_time.is_some()
            && a == pc
            && SystemMemory::is_flash(a, 2)
            && !self.memory.single_instruction_translation(a);
        let extent = if prepare_block {
            let budget = self
                .reference_instruction_budget()
                .map_err(|error| self.failure(a, 2, false, error))?;
            self.reference_flash
                .extent(&mut self.memory, a, budget)
                .map_err(|error| self.failure(a, 2, false, error))?
        } else {
            2
        };
        match self
            .memory
            .runtime_fetch_with_issue(a, extent, self.last_reported_cpu_time)
        {
            Ok(_) => {
                if self.memory.has_cpu_debt() {
                    let ns = self.memory.take_cpu_debt();
                    return Err(self.stall(ns));
                }
            }
            Err(e) => return Err(self.failure(a, 2, false, e)),
        }
        let value = self
            .memory
            .read_instruction(a, 2)
            .map(|v| v as u16)
            .map_err(|e| self.failure(a, 2, false, e))?;
        if prepare_block {
            self.reference_flash
                .install(&mut self.memory, a, extent, quantum, value)
                .map_err(|error| self.failure(a, 2, false, error))?;
        }
        // The modeled instruction service already transferred this line. Hold
        // both halves of a Thumb-32 word together instead of requesting it twice.
        // A word crossing the service-line boundary needs its second transaction.
        if value >> 11 >= 0b11101 {
            if let Some(next) = a.checked_add(2).filter(|&next| next & !31 == a & !31) {
                if self.memory.decode_instruction(next, 2).is_ok() {
                    if let Ok(second) = self.memory.read_instruction(next, 2) {
                        self.fetch_log.push((next, Ok(second as u16)));
                    }
                }
            }
        }
        Ok(value)
    }
    pub(super) fn request_dma(&mut self, stream: usize) -> Result<(), &'static str> {
        if stream >= 8 {
            return Err("DMA stream outside 0..7");
        }
        self.pending_dma |= 1 << stream;
        self.pump_dma()
    }
    pub(super) fn set_dma_service(&mut self, service: DmaService) -> Result<(), Error> {
        if self.functional && service == DmaService::Renode {
            return Err(Error::new("Renode DMA service requires the timed runtime"));
        }
        self.dma_service = service;
        self.last_dma_poll = self.now / RENODE_PERIPHERAL_POLL_NS;
        Ok(())
    }
    fn pump_dma(&mut self) -> Result<(), &'static str> {
        if self.functional {
            return Ok(());
        }
        let service_bus = match self.dma_service {
            DmaService::Bus => true,
            DmaService::Renode => {
                let poll = self.now / RENODE_PERIPHERAL_POLL_NS;
                poll != std::mem::replace(&mut self.last_dma_poll, poll)
            }
        };
        // Requests latch as soon as the peripheral asserts them. Only the
        // bus legs and the transfer-complete interrupt wait for a poll.
        for _ in 0..64 {
            let mut progressed = false;
            for stream in 0..8 {
                if let Some(mut beat) = self.beats[stream].filter(|_| service_bus) {
                    let write = beat.word.is_some();
                    let address = if write { beat.destination } else { beat.source };
                    if let Some(ticket) = beat.ticket {
                        if !self.memory.dma_ready(ticket) {
                            continue;
                        }
                        beat.ticket = None;
                        if let Some(word) = beat.word {
                            if let Err(error) = self.dma_write(beat.destination, word) {
                                self.dma_error(stream, error)?;
                                progressed = true;
                                continue;
                            }
                            self.peripherals
                                .get_mut(&0x40020000)
                                .unwrap()
                                .1
                                .dma_complete(stream)?;
                            self.beats[stream] = None;
                            if let Some(value) = self.disables[stream].take() {
                                self.peripherals
                                    .get_mut(&0x40020000)
                                    .unwrap()
                                    .1
                                    .write(0x10 + stream as u64 * 0x18, value)?;
                            }
                        } else {
                            match self.dma_read(beat.source) {
                                Ok(word) => beat.word = Some(word),
                                Err(error) => {
                                    self.dma_error(stream, error)?;
                                    progressed = true;
                                    continue;
                                }
                            }
                            self.beats[stream] = Some(beat);
                        }
                        progressed = true;
                        continue;
                    }
                    match self.memory.dma_submit(address, write) {
                        Ok(Some(ticket)) => {
                            beat.ticket = Some(ticket);
                            self.beats[stream] = Some(beat);
                            progressed = true;
                        }
                        Ok(None) => {}
                        Err(error) => {
                            self.dma_error(stream, error)?;
                            progressed = true;
                        }
                    }
                }
            }
            let lines = self.peripherals[&0x40015800].1.audio_requests();
            let mut requests = if self.beats.iter().all(Option::is_none) {
                self.pending_dma
            } else {
                0
            };
            for s in 0..8 {
                if self.beats.iter().all(Option::is_none)
                    && ((self.mux[s] == 87 && lines & 1 != 0)
                        || (self.mux[s] == 88 && lines & 2 != 0))
                {
                    requests |= 1 << s;
                }
            }
            if let Some((stream, source, destination)) = self
                .peripherals
                .get_mut(&0x40020000)
                .unwrap()
                .1
                .dma_transfer(requests)?
            {
                self.pending_dma &= !(1 << stream);
                self.beats[stream] = Some(Beat {
                    source,
                    destination,
                    ticket: None,
                    word: None,
                });
                progressed = true;
            }
            if !progressed {
                return Ok(());
            }
        }
        Err("DMA service failed to settle")
    }
    fn dma_read(&mut self, a: u32) -> Result<u32, &'static str> {
        if matches!(a, 0x40015820 | 0x40015840) {
            self.peripherals
                .get_mut(&0x40015800)
                .unwrap()
                .1
                .read(u64::from(a - 0x40015800))
        } else {
            self.memory.read_dma(a, 4)
        }
    }
    fn dma_error(&mut self, stream: usize, error: &'static str) -> Result<(), &'static str> {
        if !crate::qspi::mapped_bus_error(error) && !crate::bus::sdram_bus_error(error) {
            return Err(error);
        }
        self.peripherals
            .get_mut(&0x40020000)
            .unwrap()
            .1
            .dma_bus_error(stream)?;
        self.beats[stream] = None;
        self.disables[stream] = None;
        Ok(())
    }
    fn dma_write(&mut self, a: u32, v: u32) -> Result<(), &'static str> {
        if matches!(a, 0x40015820 | 0x40015840) {
            self.peripherals
                .get_mut(&0x40015800)
                .unwrap()
                .1
                .write(u64::from(a - 0x40015800), v)
        } else {
            self.memory.write_dma(a, 4, v)
        }
    }
    fn adc_register(&self, o: u32) -> Result<u32, &'static str> {
        if !o.is_multiple_of(4) || o > 0x308 || (0x200..0x300).contains(&o) {
            return Err("unsupported ADC register");
        }
        if matches!(o, 8 | 0x108) {
            Ok(self.adc.get(&o).copied().unwrap_or(1 << 29))
        } else {
            Ok(self.adc.get(&o).copied().unwrap_or(0))
        }
    }
    fn adc_read(&mut self, o: u32) -> Result<u32, &'static str> {
        let last = self.adc_register(o)?;
        if matches!(o, 0x40 | 0x140) {
            let base = o - 0x40;
            *self.adc.entry(base).or_default() &= !(1 << 2);
            if let Some(value) = self.adc_results[(base / 0x100) as usize].pop_front() {
                self.adc.insert(o, value);
                return Ok(value);
            }
        }
        Ok(last)
    }
    fn next_adc_event(&self) -> Option<u64> {
        if !self.active(0x40022000) {
            return None;
        }
        self.adc_conversions
            .iter()
            .flatten()
            .map(Scan::next_event)
            .min()
    }
    fn sample_adc(
        &mut self,
        adc: usize,
        channel: u8,
        scale: u32,
        sample_at: u64,
    ) -> Result<u32, &'static str> {
        let outputs = self.outputs()?;
        let microvolts = if let Some(carrier) = &mut self.carrier {
            carrier
                .adc_input((adc + 1) as u8, channel, &outputs, sample_at)
                .map_err(|_| "carrier ADC input failed")?
        } else {
            0
        };
        if microvolts > 3_300_000 {
            return Err("ADC input exceeds 3.3V");
        }
        Ok((u64::from(microvolts) * u64::from(scale) / 3_300_000) as u32)
    }
    fn advance_adc(&mut self, ns: u64) -> Result<(), &'static str> {
        if self.adc_conversions.iter().all(Option::is_none) {
            return Ok(());
        }
        if !self.active(0x40022000) {
            for scan in self.adc_conversions.iter_mut().flatten() {
                scan.pause(ns)?;
            }
            return Ok(());
        }
        for adc in 0..self.adc_conversions.len() {
            let base = adc as u32 * 0x100;
            while let Some(scan) = &self.adc_conversions[adc] {
                if self.now < scan.next_event() {
                    break;
                }
                let (channel, sample_at, result_at) = scan.timing();
                if scan.sampled.is_none() {
                    let value = self.sample_adc(adc, channel, scan.scale, sample_at)?;
                    self.adc_conversions[adc].as_mut().unwrap().sampled = Some(value);
                    *self.adc.entry(base).or_default() |= 1 << 1; // EOSMP
                }
                if self.now < result_at {
                    break;
                }
                let scan = self.adc_conversions[adc].as_mut().unwrap();
                let value = scan.sampled.expect("ADC sampling precedes conversion");
                let overwrite = scan.overwrite;
                let last = scan.finish_rank();
                self.adc_store_result(base, value, overwrite, last);
                if last {
                    *self.adc.entry(base + 8).or_default() &= !(1 << 2); // ADSTART
                    self.adc_conversions[adc] = None;
                }
            }
        }
        Ok(())
    }
    fn adc_schedule(
        &self,
        base: u32,
        sequence: u32,
        config: u32,
        resolution: u32,
    ) -> Result<Scan, &'static str> {
        let rate = self
            .clock
            .clocks()
            .adc_rate(self.adc_register(0x308)?)?
            .filter(|rate| rate.numerator != 0)
            .ok_or("ADC kernel clock is stopped")?;
        let mut channels = [0; 16];
        let len = ((sequence & 15) + 1) as usize;
        if len > 1 && config & ((1 << 16) | 3) != 0 {
            return Err("ADC scans require complete sequences and data register reads");
        }
        let sqr = [
            sequence,
            self.adc_register(base + 0x34)?,
            self.adc_register(base + 0x38)?,
            self.adc_register(base + 0x3c)?,
        ];
        for (index, channel) in channels[..len].iter_mut().enumerate() {
            let slot = index + 1; // SQR1's first slot holds the sequence length.
            *channel = ((sqr[slot / 5] >> (6 * (slot % 5))) & 31) as u8;
        }
        Scan::new(
            self.now,
            (self.adc_timing == super::AdcTiming::Modeled).then_some(rate),
            resolution,
            config & (1 << 12) != 0,
            &channels[..len],
            [
                self.adc_register(base + 0x14)?,
                self.adc_register(base + 0x18)?,
            ],
        )
    }
    fn adc_store_result(&mut self, base: u32, value: u32, overwrite: bool, last: bool) {
        const EOC: u32 = 1 << 2;
        const EOS: u32 = 1 << 3;
        const OVR: u32 = 1 << 4;
        let status = self.adc.entry(base).or_default();
        let results = &mut self.adc_results[(base / 0x100) as usize];
        if last {
            *status |= EOS;
        }
        if overwrite {
            if !results.is_empty() {
                *status |= OVR;
                results.clear();
            }
        } else if results.len() == 8 || *status & OVR != 0 {
            *status |= OVR;
            return;
        }
        results.push_back(value);
        *status |= EOC;
    }
    fn adc_write(&mut self, o: u32, mut v: u32) -> Result<(), &'static str> {
        let previous = self.adc_register(o)?;
        if matches!(o, 0x40 | 0x140) {
            return Err("ADC regular data register is read-only");
        }
        let base = o & !0xff;
        if o.is_multiple_of(0x100) {
            let status = self.adc.entry(o).or_default();
            *status &= !(v & 0x7ff);
            return Ok(());
        }
        if matches!(o, 8 | 0x108) {
            let adc = (base / 0x100) as usize;
            if self.adc_conversions[adc].is_some() {
                if v & (1 << 4) != 0 {
                    self.adc_conversions[adc] = None;
                    self.adc.insert(o, previous & !(1 << 2));
                }
                return Ok(());
            }
            v &= !(1 << 4); // Stop request self-clears when idle.
            if v & 2 != 0 {
                v &= !7; // ADDIS clears enable and does not start a conversion.
            } else {
                v |= previous & 1;
            }
            if v & (1 << 31) != 0 {
                if v & (1 << 28) == 0 || v & ((1 << 29) | 1) != 0 {
                    return Err("ADC calibration before power up");
                }
                v &= !(1 << 31);
            }
            if v & (1 << 28) != 0 {
                *self.adc.entry(base).or_default() |= 1 << 12;
            } else {
                *self.adc.entry(base).or_default() &= !(1 << 12);
            }
            if v & 1 != 0 && previous & 1 == 0 {
                *self.adc.entry(base).or_default() |= 1;
            }
            if v & 4 != 0 {
                let cfg = *self.adc.get(&(base + 0xc)).unwrap_or(&0);
                let sequence = *self.adc.get(&(base + 0x30)).unwrap_or(&0);
                if v & 1 == 0 || cfg & ((1 << 13) | (3 << 10)) != 0 {
                    return Err("ADC supports enabled single-ended software conversions");
                }
                let bits = match (cfg >> 2) & 7 {
                    0 => 16,
                    1 => 14,
                    2 => 12,
                    3 => 10,
                    4 => 8,
                    _ => return Err("unsupported ADC resolution"),
                };
                self.adc_conversions[adc] = Some(self.adc_schedule(base, sequence, cfg, bits)?);
            }
        }
        self.adc.insert(o, v);
        if self.adc_timing == super::AdcTiming::Immediate {
            self.advance_adc(0)?;
        }
        Ok(())
    }

    pub(super) fn set_adc_timing(&mut self, timing: super::AdcTiming) -> Result<(), &'static str> {
        if self.now != 0 || self.adc_conversions.iter().any(Option::is_some) {
            return Err("Choose ADC timing before running firmware or triggering a conversion");
        }
        self.adc_timing = timing;
        Ok(())
    }
}

pub(super) struct Device(pub Rc<RefCell<Seed>>);
impl Bus for Device {
    fn systick_reference_divider(&self) -> u32 {
        8
    }
    fn systick_reloads_at_limit(&self) -> bool {
        self.0.borrow().last_reported_cpu_time.is_some()
    }
    fn validate_access(
        &self,
        address: u32,
        width: usize,
        kind: u8,
        privileged: bool,
        bypass: bool,
    ) -> Result<(), Fault> {
        let mut s = self.0.borrow_mut();
        if s.functional {
            return Ok(());
        }
        if s.phase == 2 {
            return Ok(());
        } // Vector reads bypass MPU permissions.
        for offset in 0..width {
            let (allowed, device) = s
                .memory
                .cpu_permission(
                    address.wrapping_add(offset as u32),
                    kind == 1,
                    kind == 2,
                    privileged,
                    bypass,
                )
                .map_err(|e| s.failure(address, width, kind == 1, e))?;
            if !allowed {
                return Err(if kind == 2 {
                    Fault::IAccViol
                } else {
                    Fault::DAccViol
                });
            }
            if kind != 2
                && (device || s.memory.read_scb(0xd14).unwrap_or(0) & 8 != 0)
                && !(address as usize).is_multiple_of(width)
            {
                return Err(Fault::Unaligned);
            }
        }
        Ok(())
    }
    fn transactional(&self) -> bool {
        !self.0.borrow().functional
    }
    fn observes_core_cycles(&self) -> bool {
        true
    }
    fn begin_instruction(&self, pc: u32, sp: u32, exception: bool) {
        let mut s = self.0.borrow_mut();
        if exception && s.waiting {
            let remaining = s.wait_deadline.saturating_sub(s.now);
            if remaining != 0 {
                s.memory.abandon_wait(remaining);
            }
        }
        if exception {
            s.reference_flash.abandon_block();
        }
        let context = ((u64::from(pc) << 32) | u64::from(sp)) ^ if exception { 1 << 63 } else { 0 };
        s.context = Some(context);
        (s.log, s.fetch_log) = s.replay.remove(&context).unwrap_or_default();
        s.cursor = 0;
        s.phase = 0;
        s.waiting = false;
        s.wait_ns = 0;
        s.memory.begin_cpu_block();
    }
    fn instruction_stalled(&self) -> bool {
        self.0.borrow().waiting
    }
    fn can_preempt(&self) -> bool {
        let s = self.0.borrow();
        if s.waiting {
            return s.memory.wait_interruptible;
        }
        s.reference_flash.at_boundary(s.now / RENODE_CPU_QUANTUM_NS)
    }
    fn exception_entry_cycles(&self) -> u32 {
        if self.0.borrow().last_reported_cpu_time.is_some() {
            0
        } else {
            12
        }
    }
    fn finish_instruction(&self) {
        let mut s = self.0.borrow_mut();
        if let Some(context) = s.context.take() {
            s.replay.remove(&context);
        }
        if s.last_reported_cpu_time.is_some() {
            let maintains_cache = s.log.iter().any(|access| {
                access.write
                    && access.fault.is_none()
                    && (0xe000ef50..=0xe000ef74).contains(&access.address)
            });
            if maintains_cache {
                // The active block continues with its prepared instruction
                // bytes. Only lookups for the next block are invalidated.
                s.reference_flash.invalidate_translations();
            }
            let publish = maintains_cache
                || s.log.iter().any(|access| {
                    access.write
                        && access.fault.is_none()
                        && matches!(
                            access.address,
                            0x58024400
                                ..=0x580247ff
                                    | 0x40000000
                                    | 0x40000014
                                    | 0x40000024
                                    | 0x40000028
                                    | 0x4000002c
                        )
                });
            s.publish_after_retirement |= s.reference_flash.publish_on_retirement(publish);
        }
        s.log.clear();
        s.fetch_log.clear();
        s.cursor = 0;
        s.phase = 0;
    }
    fn fetch16_at(&self, a: u32, cycles: u64) -> Result<(u16, bool), Fault> {
        let mut s = self.0.borrow_mut();
        // The scheduler already services the board before dispatch. Fetching
        // another halfword in this cycle cannot advance peripheral time.
        if cycles != s.cycles {
            s.synchronize(cycles)
                .map_err(|e| s.failure(a, 2, false, &e.to_string()))?;
        }
        s.fetch(a).map(|v| (v, false))
    }
    fn memory_barrier(&self, kind: u32) -> Result<(), Fault> {
        let mut s = self.0.borrow_mut();
        if s.functional {
            return Ok(());
        }
        if kind == 2 {
            return Ok(());
        }
        match s.memory.barrier(if kind == 0 { 5 } else { 4 }) {
            Ok(0) => Ok(()),
            Ok(ns) => Err(s.stall(ns)),
            Err(e) => Err(s.failure(0, 0, false, e)),
        }
    }
    fn exception_phase(&self, phase: u8, address: u32, bytes: u32) -> Result<(), Fault> {
        let mut s = self.0.borrow_mut();
        if s.functional {
            return Ok(());
        }
        let result = match phase {
            0 => {
                s.phase = 1;
                Ok(0)
            }
            1 => {
                if s.return_wait {
                    let remaining = s.wait_deadline.saturating_sub(s.now);
                    if remaining != 0 {
                        s.memory.abandon_wait(remaining);
                    }
                    s.memory.finish_exception_return();
                    s.return_wait = false;
                }
                s.phase = 2;
                if s.failed_vector == Some(address) {
                    Ok(0)
                } else {
                    let issue = s.last_reported_cpu_time;
                    s.memory.exception_entry_with_issue(address, issue)
                }
            }
            2 => {
                s.phase = 0;
                s.failed_vector = None;
                s.memory.finish_exception_entry().map(|()| 0)
            }
            3 => {
                s.phase = 3;
                s.return_wait = true;
                s.memory.exception_return(address, bytes)
            }
            4 => {
                s.phase = 0;
                s.return_wait = false;
                s.memory.finish_exception_return();
                Ok(0)
            }
            _ => Err("invalid exception phase"),
        };
        match result {
            Ok(0) => Ok(()),
            Ok(ns) => Err(s.stall(ns)),
            Err(e) => Err(s.failure(address, 4, false, e)),
        }
    }
    fn core_config_changed(&mut self, a: u32, v: u32) -> Result<(), Fault> {
        let mut s = self.0.borrow_mut();
        let result = if a == 0xe000ed0c {
            if v & 3 != 0 {
                Err("AIRCR debug-only reset/active-clear requests are unsupported")
            } else {
                if v & 4 != 0 && s.reset_at.is_none() {
                    let delay = if s.last_reported_cpu_time.is_some() {
                        // Renode queues SYSRESETREQ for its next synchronized
                        // scheduler state, after peripherals finish this interval.
                        RENODE_CPU_QUANTUM_NS - s.now % RENODE_CPU_QUANTUM_NS
                    } else {
                        0
                    };
                    s.reset_at = Some(s.now.saturating_add(delay));
                }
                Ok(())
            }
        } else if a == 0xe000edfc {
            let now = s.now;
            s.clock.trace_enable(v & (1 << 24) != 0, now)
        } else {
            s.memory.write_scb(u64::from(a - 0xe000e000), v)
        };
        if a == 0xe000ed14
            && result.is_ok()
            && s.context.is_some()
            && s.last_reported_cpu_time.is_some()
        {
            s.last_reported_cpu_time = Some(s.now);
            s.publish_after_retirement = true;
            s.reference_flash.abandon_block();
            s.reference_flash.invalidate_translations();
        }
        result.map_err(|e| s.failure(a, 4, true, e))
    }
    fn trace_config_changed(&mut self, v: u32) -> Result<(), Fault> {
        self.core_config_changed(0xe000edfc, v)
    }
    fn read32_at(&mut self, a: u32, cycles: u64) -> Result<(u32, bool), Fault> {
        let mut s = self.0.borrow_mut();
        s.synchronize(cycles)
            .map_err(|e| s.failure(a, 4, false, &e.to_string()))?;
        if s.functional {
            return s
                .read(a, 4, true)
                .map(|v| (v, true))
                .map_err(|e| s.failure(a, 4, false, e));
        }
        s.cpu_transfer(a, 4, false, 0)
            .map(|v| (v, !Seed::loadable(a, 4)))
    }
    fn read16_at(&self, a: u32, cycles: u64) -> Result<(u16, bool), Fault> {
        let mut s = self.0.borrow_mut();
        s.synchronize(cycles)
            .map_err(|e| s.failure(a, 2, false, &e.to_string()))?;
        if s.functional {
            return s
                .read(a, 2, true)
                .map(|v| (v as u16, true))
                .map_err(|e| s.failure(a, 2, false, e));
        }
        s.cpu_transfer(a, 2, false, 0)
            .map(|v| (v as u16, !Seed::loadable(a, 2)))
    }
    fn read8_at(&self, a: u32, cycles: u64) -> Result<(u8, bool), Fault> {
        let mut s = self.0.borrow_mut();
        s.synchronize(cycles)
            .map_err(|e| s.failure(a, 1, false, &e.to_string()))?;
        if s.functional {
            return s
                .read(a, 1, true)
                .map(|v| (v as u8, true))
                .map_err(|e| s.failure(a, 1, false, e));
        }
        s.cpu_transfer(a, 1, false, 0)
            .map(|v| (v as u8, !Seed::loadable(a, 1)))
    }
    fn write32_at(&mut self, a: u32, v: u32, cycles: u64) -> Result<bool, Fault> {
        let mut s = self.0.borrow_mut();
        s.synchronize(cycles)
            .map_err(|e| s.failure(a, 4, true, &e.to_string()))?;
        if s.functional {
            return s
                .write(a, 4, v, true)
                .map(|()| true)
                .map_err(|e| s.failure(a, 4, true, e));
        }
        s.cpu_transfer(a, 4, true, v).map(|_| !Seed::loadable(a, 4))
    }
    fn write16_at(&mut self, a: u32, v: u16, cycles: u64) -> Result<bool, Fault> {
        let mut s = self.0.borrow_mut();
        s.synchronize(cycles)
            .map_err(|e| s.failure(a, 2, true, &e.to_string()))?;
        if s.functional {
            return s
                .write(a, 2, u32::from(v), true)
                .map(|()| true)
                .map_err(|e| s.failure(a, 2, true, e));
        }
        s.cpu_transfer(a, 2, true, u32::from(v))
            .map(|_| !Seed::loadable(a, 2))
    }
    fn write8_at(&mut self, a: u32, v: u8, cycles: u64) -> Result<bool, Fault> {
        let mut s = self.0.borrow_mut();
        s.synchronize(cycles)
            .map_err(|e| s.failure(a, 1, true, &e.to_string()))?;
        if s.functional {
            return s
                .write(a, 1, u32::from(v), true)
                .map(|()| true)
                .map_err(|e| s.failure(a, 1, true, e));
        }
        s.cpu_transfer(a, 1, true, u32::from(v))
            .map(|_| !Seed::loadable(a, 1))
    }
    fn read32(&mut self, a: u32) -> Result<u32, Fault> {
        self.0.borrow_mut().cpu_transfer(a, 4, false, 0)
    }
    fn read16(&self, a: u32) -> Result<u16, Fault> {
        self.0
            .borrow_mut()
            .cpu_transfer(a, 2, false, 0)
            .map(|v| v as u16)
    }
    fn read8(&self, a: u32) -> Result<u8, Fault> {
        self.0
            .borrow_mut()
            .cpu_transfer(a, 1, false, 0)
            .map(|v| v as u8)
    }
    fn write32(&mut self, a: u32, v: u32) -> Result<(), Fault> {
        self.0.borrow_mut().cpu_transfer(a, 4, true, v).map(|_| ())
    }
    fn write16(&mut self, a: u32, v: u16) -> Result<(), Fault> {
        self.0
            .borrow_mut()
            .cpu_transfer(a, 2, true, u32::from(v))
            .map(|_| ())
    }
    fn write8(&mut self, a: u32, v: u8) -> Result<(), Fault> {
        self.0
            .borrow_mut()
            .cpu_transfer(a, 1, true, u32::from(v))
            .map(|_| ())
    }
    fn in_range(&self, a: u32) -> bool {
        if self.0.borrow().functional
            && ((0x08000000..0x08020000).contains(&a) || (0x20000000..0x20020000).contains(&a))
        {
            return false;
        }
        self.0.borrow().contains(a)
    }
}
fn rcc_ready(offset: u32, mut value: u32) -> u32 {
    let pairs: &[(u32, u32)] = match offset {
        0 => &[
            (0, 2),
            (7, 8),
            (12, 13),
            (16, 17),
            (24, 25),
            (26, 27),
            (28, 29),
        ],
        0x74 => &[(0, 1)],
        0x70 => &[(0, 1), (8, 9)],
        _ => &[],
    };
    for &(on, ready) in pairs {
        value = (value & !(1 << ready)) | (((value >> on) & 1) << ready);
    }
    if offset == 0x10 {
        value = (value & !0x38) | ((value & 7) << 3);
    }
    value
}

#[cfg(test)]
mod fetch_word_tests {
    use super::*;
    fn device(pc: u32) -> Device {
        let mut seed = Seed::new(Board::Rev5).unwrap();
        seed.load_bytes(pc, &[0xaf, 0xf3, 0x00, 0x80]).unwrap();
        seed.synchronize(0).unwrap();
        Device(Rc::new(RefCell::new(seed)))
    }
    fn fetch(device: &Device, pc: u32, address: u32, cycles: &mut u64) -> u16 {
        for _ in 0..128 {
            match device.fetch16_at(address, *cycles) {
                Ok((value, _)) => return value,
                Err(_) => {
                    assert!(
                        device.instruction_stalled(),
                        "unexpected instruction-fetch fault"
                    );
                    *cycles += 16;
                    device.begin_instruction(pc, 0x2001f000, false);
                }
            }
        }
        panic!("instruction fetch never completed")
    }
    fn completed(device: &Device) -> u64 {
        device
            .0
            .borrow()
            .memory
            .stats()
            .lines()
            .find_map(|line| line.strip_prefix("fabric_completed="))
            .unwrap()
            .parse()
            .unwrap()
    }
    #[test]
    fn thumb32_halves_share_one_service_request_and_hold_the_fetched_word() {
        let pc = 0x08000000;
        let device = device(pc);
        let mut cycles = 0;
        device.begin_instruction(pc, 0x2001f000, false);
        assert_eq!(fetch(&device, pc, pc, &mut cycles), 0xf3af);
        let first = completed(&device);
        assert!(first > 0);
        device
            .0
            .borrow_mut()
            .memory
            .load_flash(pc + 2, 2, 0x1234)
            .unwrap();
        assert_eq!(fetch(&device, pc, pc + 2, &mut cycles), 0x8000);
        assert_eq!(
            completed(&device),
            first,
            "second half requested the same instruction service twice"
        );
        device.finish_instruction();
        device.begin_instruction(pc, 0x2001f000, false);
        assert_eq!(fetch(&device, pc, pc, &mut cycles), 0xf3af);
        assert_eq!(
            fetch(&device, pc, pc + 2, &mut cycles),
            0x1234,
            "a new uncached instruction must see new physical bytes"
        );
        assert_eq!(completed(&device), first + 1);
    }
    #[test]
    fn reference_data_retry_refetches_flash_and_replays_completed_reads() {
        let pc = 0x08000000;
        for reference in [false, true] {
            let mut device = device(pc);
            device.0.borrow_mut().set_reference_timing(reference);
            let sp = 0x2001f000;
            let mut cycles = 0;
            device.begin_instruction(pc, sp, false);
            assert_eq!(fetch(&device, pc, pc, &mut cycles), 0xf3af);
            assert_eq!(device.read32_at(0x2000_0000, cycles).unwrap().0, 0);
            assert!(device.read32_at(0x2400_0000, cycles).is_err());
            let seed = device.0.borrow();
            let (data, instructions) = &seed.replay[&(u64::from(pc) << 32 | u64::from(sp))];
            assert_eq!(data.len(), 1);
            assert_eq!(data[0].address, 0x2000_0000);
            assert_eq!(instructions.is_empty(), reference);
        }
    }
    #[test]
    fn thumb32_crossing_a_service_line_keeps_the_second_transaction() {
        let pc = 0x0800001e;
        let device = device(pc);
        let mut cycles = 0;
        device.begin_instruction(pc, 0x2001f000, false);
        assert_eq!(fetch(&device, pc, pc, &mut cycles), 0xf3af);
        let first = completed(&device);
        device
            .0
            .borrow_mut()
            .memory
            .load_flash(pc + 2, 2, 0x1234)
            .unwrap();
        assert_eq!(fetch(&device, pc, pc + 2, &mut cycles), 0x1234);
        assert_eq!(completed(&device), first + 1);
    }
}

#[cfg(test)]
mod clock_deadline_tests {
    use super::*;
    #[test]
    fn reference_core_clock_switch_waits_for_the_next_quantum() {
        let mut seed = Seed::new(Board::Rev5).unwrap();
        seed.set_reference_timing(true);
        seed.synchronize(32).unwrap();
        assert_eq!(seed.now, 500);
        seed.host_write(0x58024400, 4, 1 | (2 << 3)).unwrap(); // HSI / 4.
        assert_eq!(seed.rate, Rate::new(64_000_000, 1));
        seed.synchronize(63).unwrap();
        assert_eq!(seed.now, 984);
        assert_eq!(seed.rate, Rate::new(64_000_000, 1));
        seed.synchronize(65).unwrap();
        assert_eq!(seed.now, 1062);
        assert_eq!(seed.rate, Rate::new(16_000_000, 1));
    }

    #[test]
    fn reference_rcc_write_reports_the_retired_instruction() {
        let seed = Rc::new(RefCell::new(Seed::new(Board::Rev5).unwrap()));
        let device = Device(Rc::clone(&seed));
        seed.borrow_mut().set_reference_timing(true);
        seed.borrow_mut().synchronize(32).unwrap();
        device.begin_instruction(0x08000000, 0x2001f000, false);
        seed.borrow_mut()
            .cpu_transfer(0x58024400, 4, true, 1 | (2 << 3))
            .unwrap();
        device.finish_instruction();

        let mut seed = seed.borrow_mut();
        seed.synchronize(32).unwrap();
        assert_eq!(seed.last_reported_cpu_time, Some(500));
        seed.synchronize(33).unwrap();
        assert_eq!(seed.last_reported_cpu_time, Some(515));
        seed.synchronize(34).unwrap();
        assert_eq!(seed.now, 531);
        assert_eq!(seed.last_reported_cpu_time, Some(515));
    }

    #[test]
    fn dma_poll_is_serviced_between_core_clock_edges() {
        let mut seed = Seed::new(Board::Rev5).unwrap();
        seed.set_dma_service(DmaService::Renode).unwrap();
        seed.rate = Rate::new(62_500_000, 1);
        seed.beats[0] = Some(Beat {
            source: 0x2400_0000,
            destination: 0x2400_0004,
            ticket: None,
            word: None,
        });

        seed.synchronize(62).unwrap();
        assert_eq!(seed.now, 992);
        assert!(seed.beats[0].unwrap().ticket.is_none());
        seed.synchronize(63).unwrap();
        assert_eq!(seed.now, 1008);
        let ticket = seed.beats[0].unwrap().ticket.unwrap();

        // The SRAM read takes 16 ns. A 1,000 ns submission is ready by
        // 1,016 ns, before the next CPU clock edge at 1,024 ns.
        seed.memory.advance_time(1020).unwrap();
        assert!(seed.memory.dma_ready(ticket));
    }

    #[test]
    fn switching_the_rcc_core_rate_preserves_the_reported_nanosecond_phase() {
        let mut seed = Seed::new(Board::Rev5).unwrap();
        let mut reference = crate::cpu_progress::CpuProgress::default();
        seed.synchronize(1).unwrap();
        let first = reference.advance(1, 64).unwrap();
        assert_eq!(seed.now, first);
        seed.host_write(0x58024400, 4, 1 | (2 << 3)).unwrap(); // HSI / 4.
        assert_eq!(seed.rate, Rate::new(16_000_000, 1));
        seed.synchronize(2).unwrap();
        let expected = first + reference.advance(1, 16).unwrap();
        assert_eq!(seed.now, expected);
    }

    #[test]
    fn wait_budget_selects_the_first_core_edge_reaching_the_deadline() {
        let mut seed = Seed::new(Board::Rev5).unwrap();
        for rate in [
            Rate::new(64_000_000, 1),
            Rate::new(480_000_000, 1),
            Rate::new(64_000_001, 3),
            Rate::new(3_932_160_000_333, 8192),
        ] {
            seed.rate = rate;
            let period = u128::from(rate.denominator) * 1_000_000_000;
            for start in 0..32u128 {
                seed.fraction = (start * period) % u128::from(rate.numerator);
                for ns in 1..=256u64 {
                    let cycles = seed.next_cycles(ns).unwrap();
                    let elapsed =
                        (seed.fraction + u128::from(cycles) * period) / u128::from(rate.numerator);
                    let previous = (seed.fraction + u128::from(cycles - 1) * period)
                        / u128::from(rate.numerator);
                    assert!(elapsed >= u128::from(ns), "deadline not reached");
                    assert!(previous<u128::from(ns),"{rate:?} phase {} wait {ns}: {cycles} cycles chosen; previous edge already reaches {previous}",seed.fraction);
                }
            }
        }
    }
    #[test]
    fn a_gate_write_that_keeps_the_core_rate_preserves_fractional_phase() {
        let mut seed = Seed::new(Board::Rev5).unwrap();
        seed.synchronize(1).unwrap();
        let fraction = seed.fraction;
        let rate = seed.rate;
        assert_ne!(fraction, 0);
        seed.host_write(0x580244e0, 4, 1).unwrap();
        assert_eq!(seed.rate, rate);
        assert_eq!(seed.fraction, fraction);
        seed.synchronize(2).unwrap();
        assert_eq!(seed.now, 31);
    }
}
