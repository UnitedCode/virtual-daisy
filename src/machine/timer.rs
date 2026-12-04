//! TIM2 internal-clock counter, output compare and input capture.
use crate::clock::Rate;

const NS_PER_SECOND: u128 = 1_000_000_000;
const COMPARE_FLAGS: u32 = 0x1e;
const CAPTURE_SELECTION: u32 = 0x0303;
const CHANNEL_ENABLE_OR_POLARITY: u32 = 0xbbbb;

pub struct Timer {
    regs: [u32; 21],
    // Full kernel ticks waiting in the prescaler, and the fractional
    // kernel tick scaled by the clock ratio's denominator times 1e9.
    ticks: u32,
    fraction: u128,
    frequency_denominator: u64,
    psc: u32,
    arr: u32,
    compare: [u32; 4],
    capture_edges: [u8; 4],
    compare_levels: u8,
    counter: u32,
    reference_period: bool,
}
impl Default for Timer {
    fn default() -> Self {
        let mut regs = [0; 21];
        regs[11] = u32::MAX;
        Self {
            regs,
            ticks: 0,
            fraction: 0,
            frequency_denominator: 1,
            psc: 0,
            arr: u32::MAX,
            compare: [0; 4],
            capture_edges: [0; 4],
            compare_levels: 0,
            counter: 0,
            reference_period: false,
        }
    }
}
impl Timer {
    pub(super) fn set_reference_timing(&mut self, enabled: bool) {
        self.reference_period = enabled;
    }

    pub(super) fn reset(&mut self) {
        *self = Self {
            reference_period: self.reference_period,
            ..Self::default()
        };
    }

    fn register_index(offset: u32) -> Result<usize, &'static str> {
        if !offset.is_multiple_of(4) || offset > 0x50 {
            return Err("unsupported TIM2 register");
        }
        Ok(offset as usize / 4)
    }
    pub fn read(&mut self, offset: u32) -> Result<u32, &'static str> {
        let register = Self::register_index(offset)?;
        if (13..=16).contains(&register) && self.channel_mode(register - 13) & 3 != 0 {
            self.regs[4] &= !(1 << (register - 12));
        }
        Ok(match offset {
            0x14 => 0,
            0x24 if self.regs[0] & (1 << 11) != 0 => {
                (self.counter & 0x7fff_ffff) | ((self.regs[4] & 1) << 31)
            }
            0x24 => self.counter,
            _ => self.regs[register],
        })
    }
    pub fn write(&mut self, offset: u32, value: u32) -> Result<(), &'static str> {
        let register = Self::register_index(offset)?;
        if matches!(offset, 4 | 8) && value != 0 {
            return Err("TIM2 trigger and slave modes are unsupported");
        }
        if offset == 0x20 && value & !CHANNEL_ENABLE_OR_POLARITY != 0 {
            return Err("TIM2 CCER supports channel enable and polarity only");
        }
        if offset == 0xc && value & !(1 | COMPARE_FLAGS) != 0 {
            return Err("TIM2 supports update and compare interrupts");
        }
        match offset {
            0 => {
                if value & (3 << 5) != 0 {
                    return Err("TIM2 center-aligned counting is unsupported");
                }
                self.regs[0] = value & 0xb9f;
            }
            0x10 => self.regs[4] &= value,
            0x14 => {
                if value & !(1 | COMPARE_FLAGS) != 0 {
                    return Err("TIM2 supports software update and compare events");
                }
                if value & 1 != 0 {
                    self.ticks = 0;
                    self.fraction = 0;
                    self.update(false);
                    self.counter = self.reload_count();
                }
                if self.uses_input_capture() {
                    for channel in 0..4 {
                        if value & (1 << (channel + 1)) != 0 && self.channel_mode(channel) & 3 != 0
                        {
                            self.latch_capture(channel);
                        }
                    }
                }
                self.regs[4] |= value & COMPARE_FLAGS;
            }
            0x18 | 0x1c => {
                let first_channel = (register - 6) * 2;
                if value & !0xffff != 0 {
                    return Err("unsupported TIM2 CCMR bits");
                }
                for (index, channel) in (first_channel..first_channel + 2).enumerate() {
                    let mode = (value >> (index * 8)) & 0xff;
                    match mode & 3 {
                        0 if mode & !0x78 == 0 => {}
                        1 | 2 if mode & !0xf == 0 => {}
                        _ => return Err("unsupported TIM2 compare mode or input capture filter"),
                    }
                    if (mode ^ self.channel_mode(channel)) & 3 != 0
                        && self.regs[8] & (1 << (channel * 4)) != 0
                    {
                        return Err(
                            "disable the TIM2 channel before changing its capture selection",
                        );
                    }
                }
                for channel in first_channel..first_channel + 2 {
                    let new_mode = (value >> ((channel % 2) * 8)) & 0xff;
                    if (self.channel_mode(channel) ^ new_mode) & 0xf != 0 {
                        self.capture_edges[channel] = 0;
                    }
                    let mask = 1 << channel;
                    if self.output_reference(channel) {
                        self.compare_levels |= mask;
                    } else {
                        self.compare_levels &= !mask;
                    }
                }
                self.regs[register] = value;
                for channel in first_channel..first_channel + 2 {
                    if !self.compare_preloaded(channel) {
                        self.compare[channel] = self.regs[13 + channel];
                    }
                }
            }
            0x20 => {
                let disabled = self.regs[8] & !value & 0x1111;
                if disabled != 0 {
                    for (channel, edges) in self.capture_edges.iter_mut().enumerate() {
                        if disabled & (1 << (channel * 4)) != 0 {
                            *edges = 0;
                        }
                    }
                }
                self.regs[8] = value;
            }
            0x24 => self.counter = value,
            0x28 => self.regs[10] = value & 0xffff,
            0x2c => {
                self.regs[11] = value;
                if self.regs[0] & (1 << 7) == 0 {
                    self.arr = value;
                }
            }
            0x34..=0x40 => {
                let channel = register - 13;
                if self.channel_mode(channel) & 3 == 0 {
                    self.regs[register] = value;
                    if !self.compare_preloaded(channel) {
                        self.compare[channel] = value;
                    }
                }
            }
            _ => self.regs[register] = value,
        }
        Ok(())
    }
    fn compare_preloaded(&self, channel: usize) -> bool {
        let mode = self.channel_mode(channel);
        mode & 3 == 0 && mode & 8 != 0
    }
    fn channel_mode(&self, channel: usize) -> u32 {
        (self.regs[6 + channel / 2] >> ((channel % 2) * 8)) & 0xff
    }
    fn output_mode(&self, channel: usize) -> u32 {
        (self.channel_mode(channel) >> 4) & 7
    }
    pub fn uses_input_capture(&self) -> bool {
        (self.regs[6] | self.regs[7]) & CAPTURE_SELECTION != 0
    }
    pub fn capture_edge(&mut self, input: usize, high: bool) {
        for channel in 0..4 {
            let mode = self.channel_mode(channel);
            let source = match mode & 3 {
                1 => channel,
                2 => channel ^ 1,
                _ => continue,
            };
            let control = (self.regs[8] >> (channel * 4)) & 0xf;
            if source != input || control & 1 == 0 {
                continue;
            }
            let matches_edge = match control & 0xa {
                0 => high,
                2 => !high,
                0xa => true,
                _ => false,
            };
            if matches_edge {
                self.capture_edges[channel] += 1;
                if self.capture_edges[channel] == 1 << ((mode >> 2) & 3) {
                    self.capture_edges[channel] = 0;
                    self.latch_capture(channel);
                }
            }
        }
    }
    fn latch_capture(&mut self, channel: usize) {
        let flag = 1 << (channel + 1);
        if self.regs[4] & flag != 0 {
            self.regs[4] |= flag << 8;
        }
        self.regs[4] |= flag;
        self.regs[13 + channel] = self.counter;
    }
    fn output_reference(&self, channel: usize) -> bool {
        match self.output_mode(channel) {
            0..=3 => self.compare_levels & (1 << channel) != 0,
            5 => true,
            mode @ (6 | 7) => {
                let compare = self.compare[channel];
                let pwm1 = self.counter < compare || self.counts_down() && self.counter == compare;
                pwm1 ^ (mode == 7)
            }
            _ => false,
        }
    }
    pub fn output_state(&self) -> (u8, u8) {
        let enable = self.regs[8];
        if enable & 0x1111 == 0 {
            return (0, 0);
        }
        let mut driven = 0;
        let mut levels = 0;
        for channel in 0..4 {
            if enable & (1 << (channel * 4)) == 0 || self.channel_mode(channel) & 3 != 0 {
                continue;
            }
            driven |= 1 << channel;
            let inverted = enable & (1 << (channel * 4 + 1)) != 0;
            levels |= u8::from(self.output_reference(channel) ^ inverted) << channel;
        }
        (driven, levels)
    }
    fn update(&mut self, rollover: bool) {
        if self.regs[0] & 2 != 0 {
            return;
        }
        self.psc = self.regs[10];
        self.arr = self.regs[11];
        self.compare.copy_from_slice(&self.regs[13..17]);
        if rollover || self.regs[0] & 4 == 0 {
            self.regs[4] |= 1;
        }
        if self.regs[0] & 8 != 0 {
            self.regs[0] &= !1;
        }
    }
    fn counts_down(&self) -> bool {
        self.regs[0] & (1 << 4) != 0
    }
    fn reload_count(&self) -> u32 {
        if self.counts_down() {
            self.arr
        } else {
            0
        }
    }
    fn after_steps(&self, start: u32, steps: u32) -> u32 {
        if self.counts_down() {
            start - steps
        } else {
            start + steps
        }
    }
    fn until_rollover(&self) -> u64 {
        if self.reference_period {
            // Renode's LimitTimer fires when the counter reaches its limit.
            let ticks = if self.counts_down() {
                self.counter
            } else {
                self.arr.saturating_sub(self.counter)
            };
            return u64::from(ticks.max(1));
        }
        if self.counts_down() {
            return u64::from(self.counter) + 1;
        }
        // CNT can be written above ARR. It then wraps at the counter's width.
        u64::from(if self.counter <= self.arr {
            self.arr
        } else {
            u32::MAX
        }) + 1
            - u64::from(self.counter)
    }
    fn latch_compares(&mut self, start: u32, steps: u32, wraps: bool, periods: u128) {
        if (steps == 0 && !wraps && periods == 0)
            || (self.regs[4] & COMPARE_FLAGS == COMPARE_FLAGS
                && (0..4).all(|channel| !matches!(self.output_mode(channel), 1..=3)))
        {
            return;
        }
        let end = self.after_steps(start, steps);
        let down = self.counts_down();
        let reload = self.reload_count();
        let mut matched = 0;
        for (channel, &compare) in self.compare.iter().enumerate() {
            if self.channel_mode(channel) & 3 != 0 {
                continue;
            }
            let crossed = if down {
                compare < start && compare >= end
            } else {
                compare > start && compare <= end
            };
            let reload_match = wraps && compare == reload;
            if (crossed && compare <= self.arr)
                || reload_match
                || (wraps && compare > self.arr)
                || periods != 0
            {
                matched |= 1 << (channel + 1);
            }
            if compare <= self.arr && (crossed || reload_match || periods != 0) {
                let mask = 1 << channel;
                match self.output_mode(channel) {
                    1 => self.compare_levels |= mask,
                    2 => self.compare_levels &= !mask,
                    3 if crossed ^ reload_match ^ !periods.is_multiple_of(2) => {
                        self.compare_levels ^= mask;
                    }
                    _ => {}
                }
            }
        }
        self.regs[4] |= matched;
    }
    fn fraction_at(&self, denominator: u64) -> u128 {
        if denominator == self.frequency_denominator {
            return self.fraction;
        }
        let from = u128::from(self.frequency_denominator);
        let to = u128::from(denominator);
        // Preserve the partial tick across clock changes. Split the
        // multiplication so large divisors cannot overflow the intermediate.
        (self.fraction / from) * to + (self.fraction % from) * to / from
    }

    pub fn advance(&mut self, ns: u64, rate: Option<Rate>) {
        let Some(rate) = rate.filter(|r| r.numerator != 0) else {
            return;
        };
        if self.regs[0] & 1 == 0 || self.arr == 0 {
            return;
        }
        let scale = u128::from(rate.denominator) * NS_PER_SECOND;
        let phase =
            self.fraction_at(rate.denominator) + u128::from(ns) * u128::from(rate.numerator);
        let mut ticks = u128::from(self.ticks) + phase / scale;
        self.fraction = phase % scale;
        self.frequency_denominator = rate.denominator;
        let divider = u128::from(self.psc) + 1;
        let steps = ticks / divider;
        let distance = u128::from(self.until_rollover());
        if steps < distance {
            self.latch_compares(self.counter, steps as u32, false, 0);
            self.ticks = (ticks % divider) as u32;
            self.counter = self.after_steps(self.counter, steps as u32);
            return;
        }
        let before_reload = if self.reference_period {
            if self.counts_down() {
                self.counter
            } else {
                self.arr.saturating_sub(self.counter)
            }
        } else {
            (distance - 1) as u32
        };
        self.latch_compares(self.counter, before_reload, true, 0);
        ticks -= distance * divider;
        self.update(true);
        self.counter = self.reload_count();
        if self.regs[0] & 1 == 0 || self.arr == 0 {
            self.ticks = 0;
            self.fraction = 0;
            return;
        }
        // After the first boundary, PSC/ARR are stable until the next MMIO
        // write. Batch further wraps without iterating over every clock edge.
        let divider = u128::from(self.psc) + 1;
        let steps = ticks / divider;
        let period = u128::from(self.arr) + u128::from(!self.reference_period);
        self.latch_compares(self.counter, (steps % period) as u32, false, steps / period);
        self.ticks = (ticks % divider) as u32;
        self.counter = self.after_steps(self.counter, (steps % period) as u32);
    }
    pub fn irq(&self) -> bool {
        self.regs[4] & self.regs[3] & (1 | COMPARE_FLAGS) != 0
    }
    pub fn next_ns(&self, rate: Option<Rate>) -> Option<u64> {
        let rate = rate.filter(|r| r.numerator != 0)?;
        if self.regs[0] & 1 == 0 || self.arr == 0 {
            return None;
        }
        let mut steps = self.until_rollover();
        let enabled = self.regs[3] & !self.regs[4] & COMPARE_FLAGS;
        let outputs = self.regs[8] & 0x1111;
        if enabled != 0 || outputs != 0 {
            for (channel, &compare) in self.compare.iter().enumerate() {
                if self.channel_mode(channel) & 3 != 0 {
                    continue;
                }
                let output_edge = outputs & (1 << (channel * 4)) != 0
                    && matches!(self.output_mode(channel), 1..=3 | 6 | 7);
                if (enabled & (1 << (channel + 1)) == 0 && !output_edge) || compare > self.arr {
                    continue;
                }
                let distance = if self.counts_down() {
                    self.counter.checked_sub(compare)
                } else {
                    compare.checked_sub(self.counter)
                };
                if let Some(distance) = distance.filter(|&distance| distance != 0) {
                    steps = steps.min(u64::from(distance));
                }
            }
        }
        let ticks = u128::from(steps) * (u128::from(self.psc) + 1) - u128::from(self.ticks);
        let scale = u128::from(rate.denominator) * NS_PER_SECOND;
        let remaining = ticks
            .checked_mul(scale)?
            .saturating_sub(self.fraction_at(rate.denominator));
        let ns = remaining.div_ceil(u128::from(rate.numerator)).max(1);
        Some(u64::try_from(ns).unwrap_or(u64::MAX))
    }
}

#[cfg(test)]
mod tests {
    use super::Timer;
    use crate::clock::Rate;

    const MHZ: Option<Rate> = Some(Rate {
        numerator: 1_000_000,
        denominator: 1,
    });
    fn configured(cr1: u32) -> Timer {
        let mut t = Timer::default();
        t.write(0x2c, 9).unwrap();
        t.write(0x14, 1).unwrap();
        t.write(0x10, 0).unwrap();
        t.write(0, cr1).unwrap();
        t
    }
    #[test]
    fn reference_clock_uses_the_programmed_tick_limit() {
        let clock = Some(Rate::new(240_000_000, 1));
        for direction in [0, 1 << 4] {
            let mut t = Timer::default();
            t.set_reference_timing(true);
            t.reset();
            t.write(0, direction | 4).unwrap();
            t.write(0x28, 3).unwrap();
            t.write(0x2c, 60_000).unwrap();
            t.write(0x14, 1).unwrap();
            t.write(0xc, 1).unwrap();
            t.write(0, direction | 5).unwrap();
            assert_eq!(t.next_ns(clock), Some(1_000_000));
            t.advance(999_999, clock);
            assert!(!t.irq());
            t.advance(1, clock);
            assert!(t.irq());
            assert_eq!(t.read(0x2c).unwrap(), 60_000);
            assert_eq!(t.next_ns(clock), Some(1_000_000));
        }
    }
    #[test]
    fn disabled_update_keeps_preloads_and_ug_still_reinitializes_counter() {
        let mut t = configured(1 | 2 | 128);
        t.write(0x28, 1).unwrap();
        t.write(0x2c, 19).unwrap();
        t.advance(5000, MHZ);
        assert_eq!(t.read(0x24).unwrap(), 5);
        t.write(0x14, 1).unwrap();
        assert_eq!(t.read(0x24).unwrap(), 0);
        assert_eq!(t.read(0x10).unwrap() & 1, 0, "UDIS suppresses software UIF");
        t.advance(15_000, MHZ);
        assert_eq!(t.read(0x24).unwrap(), 5, "UDIS retains old PSC/ARR");
        assert_eq!(t.read(0x10).unwrap() & 1, 0);
    }
    #[test]
    fn overflow_loads_new_prescaler_and_reload_at_the_boundary() {
        let mut t = configured(1 | 128);
        t.write(0x28, 1).unwrap();
        t.write(0x2c, 19).unwrap();
        t.advance(15_000, MHZ);
        assert_eq!(t.read(0x24).unwrap(), 2);
        assert_eq!(t.next_ns(MHZ), Some(35_000));
        t.advance(35_000, MHZ);
        assert_eq!(t.read(0x24).unwrap(), 0);
    }
    #[test]
    fn one_pulse_stops_at_first_update_without_counting_remaining_time() {
        let mut t = configured(1 | 8);
        t.advance(35_000, MHZ);
        assert_eq!(t.read(0x24).unwrap(), 0);
        assert_eq!(t.read(0).unwrap() & 1, 0);
        assert_eq!(t.read(0x10).unwrap() & 1, 1);
    }
    #[test]
    fn disabled_updates_do_not_stop_one_pulse() {
        let mut t = configured(1 | 2 | 8);
        t.advance(35_000, MHZ);
        assert_eq!(t.read(0x24).unwrap(), 5);
        assert_eq!(t.read(0).unwrap() & 1, 1);
    }
    #[test]
    fn software_update_source_masks_irq_without_blocking_shadow_loads() {
        let mut t = configured(4 | 128);
        t.write(0x28, 1).unwrap();
        t.write(0x2c, 19).unwrap();
        t.write(0x14, 1).unwrap();
        assert_eq!(t.read(0x10).unwrap() & 1, 0);
        t.write(0, 1 | 4 | 128).unwrap();
        t.advance(39_000, MHZ);
        assert_eq!(t.read(0x24).unwrap(), 19);
        assert_eq!(t.read(0x10).unwrap() & 1, 0);
        t.advance(1000, MHZ);
        assert_eq!(t.read(0x10).unwrap() & 1, 1);
    }
    #[test]
    fn null_reload_blocks_counting_and_uif_remap_copies_the_flag() {
        let mut t = configured(1 | 2048);
        t.write(0x14, 1).unwrap();
        assert_eq!(t.read(0x24).unwrap(), 1 << 31);
        t.write(0x10, 0).unwrap();
        t.write(0x2c, 0).unwrap();
        t.advance(100_000, MHZ);
        assert_eq!(t.read(0x24).unwrap(), 0);
        assert_eq!(t.next_ns(MHZ), None);
    }
    #[test]
    fn batching_does_not_move_a_pending_prescaler_change() {
        let mut whole = configured(1 | 128);
        let mut split = configured(1 | 128);
        for t in [&mut whole, &mut split] {
            t.write(0x28, 2).unwrap();
            t.write(0x2c, 4).unwrap();
        }
        whole.advance(61_000, MHZ);
        for _ in 0..61 {
            split.advance(1000, MHZ);
        }
        assert_eq!(whole.read(0x24).unwrap(), split.read(0x24).unwrap());
        assert_eq!(whole.next_ns(MHZ), split.next_ns(MHZ));
    }

    #[test]
    fn compares_latch_at_the_match_and_wrap_and_allow_independent_acknowledgment() {
        let mut t = configured(1);
        t.write(0x34, 3).unwrap(); // Match before overflow.
        t.write(0x38, 20).unwrap(); // CCR above ARR matches at overflow.
        t.write(0x3c, 0).unwrap(); // Counter reaches zero at overflow.
        t.write(0x40, 9).unwrap(); // Match on the last count before overflow.
        t.write(0xc, 2 | 4).unwrap();
        assert_eq!(t.next_ns(MHZ), Some(3000));
        t.advance(2999, MHZ);
        assert!(!t.irq());
        assert_eq!(t.next_ns(MHZ), Some(1));
        t.advance(1, MHZ);
        assert!(t.irq());
        assert_eq!(t.read(0x10).unwrap(), 2);
        t.write(0x10, !2).unwrap();
        assert!(!t.irq());
        assert_eq!(t.next_ns(MHZ), Some(7000));
        t.advance(6000, MHZ);
        assert_eq!(t.read(0x10).unwrap(), 16); // Flag asserts with its IRQ masked.
        t.advance(1000, MHZ);
        assert!(t.irq());
        assert_eq!(t.read(0x10).unwrap(), 1 | 4 | 8 | 16);
        t.write(0x10, !4).unwrap();
        assert!(!t.irq());
        t.write(0x14, 2).unwrap(); // Software compare trigger.
        assert!(t.irq());
        assert_eq!(t.read(0x10).unwrap(), 1 | 2 | 8 | 16);
    }

    #[test]
    fn compare_preload_becomes_active_at_the_next_enabled_update() {
        let mut t = configured(1);
        t.write(0x34, 3).unwrap();
        t.write(0x18, 1 << 3).unwrap(); // OC1PE
        t.write(0x34, 6).unwrap();
        t.write(0xc, 2).unwrap();
        assert_eq!(t.read(0x34).unwrap(), 6);
        assert_eq!(t.next_ns(MHZ), Some(3000));
        t.advance(3000, MHZ);
        assert!(t.irq());
        t.write(0x10, !2).unwrap();

        t.write(0, 1 | 2).unwrap(); // UDIS blocks the shadow transfer.
        t.advance(7000, MHZ);
        assert_eq!(t.next_ns(MHZ), Some(3000));
        t.write(0, 1).unwrap();
        t.advance(10_000, MHZ);
        t.write(0x10, !2).unwrap();
        assert_eq!(t.next_ns(MHZ), Some(6000));
        t.advance(5999, MHZ);
        assert!(!t.irq());
        t.advance(1, MHZ);
        assert!(t.irq());

        t.write(0x1c, 1 << 11).unwrap(); // OC4PE
        t.write(0x40, 2).unwrap();
        t.write(0x14, 1).unwrap(); // Software update also loads the compare.
        t.write(0x10, 0).unwrap();
        t.write(0xc, 1 << 4).unwrap();
        assert_eq!(t.next_ns(MHZ), Some(2000));
        t.advance(2000, MHZ);
        assert!(t.irq());
    }

    #[test]
    fn input_capture_interrupt_follows_the_capture_flag() {
        let mut t = configured(1);
        t.write(0x18, 1).unwrap(); // TI1, no input prescale.
        t.write(0x20, 0xb).unwrap(); // Capture both edges.
        t.write(0xc, 2).unwrap();
        t.advance(3000, MHZ);
        assert!(!t.irq());
        t.capture_edge(0, true);
        assert!(t.irq());
        t.advance(2000, MHZ);
        t.capture_edge(0, false);
        assert_eq!(t.read(0x10).unwrap() & 0x202, 0x202);
        t.write(0x34, 7).unwrap(); // The input capture register is read-only.
        assert_eq!(t.read(0x34).unwrap(), 5);
        assert!(!t.irq());
        assert_eq!(t.read(0x10).unwrap() & 0x202, 0x200);
        t.write(0x20, 0).unwrap();
        t.capture_edge(0, true);
        assert!(!t.irq());
    }

    #[test]
    fn toggle_output_follows_compare_matches_with_flags_already_set() {
        let mut t = configured(1);
        t.write(0x34, 3).unwrap();
        t.write(0x18, 3 << 4).unwrap();
        t.write(0x20, 1).unwrap();
        assert_eq!(t.output_state().1, 0);
        assert_eq!(t.next_ns(MHZ), Some(3000));
        t.advance(3000, MHZ);
        assert_eq!(t.output_state().1, 1);
        t.advance(7000, MHZ);
        assert_eq!(t.output_state().1, 1);
        assert_eq!(t.read(0x10).unwrap() & 0x1f, 0x1f);
        assert!(!t.irq());
        assert_eq!(t.next_ns(MHZ), Some(3000));

        t.advance(20_000, MHZ);
        assert_eq!(t.output_state().1, 1);
        t.advance(10_000, MHZ);
        assert_eq!(t.output_state().1, 0);
        t.write(0x20, 3).unwrap(); // Invert the pin, keeping the internal level.
        assert_eq!(t.output_state().1, 1);
        t.advance(3000, MHZ);
        assert_eq!(t.output_state().1, 0);
    }

    #[test]
    fn downcount_pwm_changes_level_on_compare_and_underflow() {
        const DIR: u32 = 1 << 4;
        let mut t = configured(DIR | 1);
        t.write(0x34, 6).unwrap();
        t.write(0x18, 7 << 4).unwrap(); // PWM2
        t.write(0x20, 1).unwrap();
        t.write(0x14, 1).unwrap();
        t.write(0x10, 0).unwrap();
        assert_eq!(t.output_state().1, 1);
        assert_eq!(t.next_ns(MHZ), Some(3000));
        t.advance(3000, MHZ);
        assert_eq!(t.output_state().1, 0);
        assert!(!t.irq());
        assert_eq!(t.next_ns(MHZ), Some(7000));
        t.advance(7000, MHZ);
        assert_eq!(t.output_state().1, 1);
    }

    #[test]
    fn downcounter_uses_compare_deadlines_and_loads_new_arr_on_underflow() {
        const DIR: u32 = 1 << 4;
        let mut t = Timer::default();
        t.write(0, DIR | 128).unwrap();
        t.write(0x2c, 9).unwrap();
        t.write(0x34, 6).unwrap();
        t.write(0x38, 12).unwrap();
        t.write(0x14, 1).unwrap();
        assert_eq!(t.read(0x24).unwrap(), 9);
        t.write(0x10, 0).unwrap();
        t.write(0xc, 1 | 2).unwrap();
        t.write(0, DIR | 128 | 1).unwrap();
        assert_eq!(t.next_ns(MHZ), Some(3000));
        t.advance(2999, MHZ);
        assert!(!t.irq());
        assert_eq!(t.next_ns(MHZ), Some(1));
        t.advance(1, MHZ);
        assert_eq!(t.read(0x24).unwrap(), 6);
        assert!(t.irq());
        t.write(0x10, !2).unwrap();

        t.write(0x2c, 5).unwrap();
        t.write(0x28, 1).unwrap();
        assert_eq!(t.next_ns(MHZ), Some(7000));
        t.advance(6999, MHZ);
        assert_eq!(t.read(0x24).unwrap(), 0);
        assert!(!t.irq());
        t.advance(1, MHZ);
        assert_eq!(t.read(0x24).unwrap(), 5);
        assert_eq!(t.read(0x10).unwrap() & 7, 1 | 4);
        t.write(0x10, 0).unwrap();
        assert_eq!(t.next_ns(MHZ), Some(12_000));
        t.advance(27_000, MHZ);
        assert_eq!(t.read(0x24).unwrap(), 4);
        assert_eq!(t.next_ns(MHZ), Some(9000));
    }

    #[test]
    fn exact_update_is_independent_of_host_step_size() {
        for (rate, reload, deadline) in [
            (Rate::new(192_000_000, 1), 191, 1_000),
            (Rate::new(500_000_000, 3), 4, 30),
        ] {
            let rate = Some(rate);
            let mut whole = Timer::default();
            let mut split = Timer::default();
            for t in [&mut whole, &mut split] {
                t.write(0x2c, reload).unwrap();
                t.write(0xc, 1).unwrap();
                t.write(0, 1).unwrap();
                assert_eq!(t.next_ns(rate), Some(deadline));
            }
            whole.advance(deadline, rate);
            for _ in 0..deadline - 1 {
                split.advance(1, rate);
            }
            assert!(!split.irq());
            assert_eq!(split.read(0x24).unwrap(), reload);
            assert_eq!(split.next_ns(rate), Some(1));
            split.advance(1, rate);
            for t in [&mut whole, &mut split] {
                assert!(t.irq());
                assert_eq!(t.read(0x24).unwrap(), 0);
                assert_eq!(t.next_ns(rate), Some(deadline));
            }
        }
    }
}
