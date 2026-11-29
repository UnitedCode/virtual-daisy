//! Baud-paced byte transmitter driven by virtual time.
use crate::clock::Rate;
use std::collections::VecDeque;

#[derive(Clone, Copy)]
pub(crate) struct FramePeriod {
    ns_numerator: u128,
    denominator: u64,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct FrameDeadline {
    pub(crate) ns: u64,
    remainder: u64,
    denominator: u64,
}

impl FrameDeadline {
    pub(crate) fn at(ns: u64) -> Self {
        Self {
            ns,
            ..Self::default()
        }
    }
}

impl FramePeriod {
    pub(crate) fn from_half_bits(
        rate: Rate,
        clocks_per_bit: u32,
        half_bits: u32,
    ) -> Result<Self, &'static str> {
        if rate.numerator == 0 || rate.denominator == 0 {
            return Err("invalid UART kernel clock");
        }
        let ns_numerator = 500_000_000u128 * u128::from(half_bits) * u128::from(clocks_per_bit);
        let ns_numerator = ns_numerator
            .checked_mul(u128::from(rate.denominator))
            .ok_or("UART frame overflow")?;
        u64::try_from(ns_numerator.div_ceil(u128::from(rate.numerator)))
            .map_err(|_| "UART frame overflow")?;
        Ok(Self {
            ns_numerator,
            denominator: rate.numerator,
        })
    }

    pub(crate) fn end_after(
        self,
        previous: FrameDeadline,
        frames: usize,
    ) -> Result<FrameDeadline, &'static str> {
        let remainder = if previous.denominator == self.denominator {
            previous.remainder
        } else {
            0
        };
        let elapsed = self
            .ns_numerator
            .checked_mul(frames as u128)
            .and_then(|ns| ns.checked_add(u128::from(remainder)))
            .ok_or("UART deadline overflow")?;
        let denominator = u128::from(self.denominator);
        // The previous published deadline already includes its fractional
        // ceiling. Remove that ceiling before rounding the new deadline.
        let delta = elapsed.div_ceil(denominator) - u128::from(remainder != 0);
        let ns = u64::try_from(delta)
            .ok()
            .and_then(|delta| previous.ns.checked_add(delta))
            .ok_or("UART deadline overflow")?;
        Ok(FrameDeadline {
            ns,
            remainder: (elapsed % denominator) as u64,
            denominator: self.denominator,
        })
    }
}

pub struct Transmitter {
    capacity: usize,
    period: Option<FramePeriod>,
    pending: VecDeque<(FrameDeadline, u8)>,
    completed: Vec<(u64, u8)>,
}
impl Transmitter {
    pub fn new(capacity: usize) -> Self {
        assert!(capacity > 0);
        Self {
            capacity,
            period: None,
            pending: VecDeque::new(),
            completed: Vec::new(),
        }
    }
    pub fn configure(&mut self, kernel_hz: u64, divisor: u32) -> Result<(), &'static str> {
        if kernel_hz == 0 || divisor < 16 {
            return Err("invalid oversampling-16 UART clock/divisor");
        }
        self.period = Some(FramePeriod::from_half_bits(
            Rate::new(kernel_hz, 1),
            divisor,
            20,
        )?);
        Ok(())
    }
    #[cfg(feature = "rust-host")]
    pub(crate) fn set_period(&mut self, period: FramePeriod) {
        self.period = Some(period);
    }
    pub fn ready(&mut self, now: u64) -> bool {
        self.advance(now);
        self.pending.len() < self.capacity + 1
    }
    pub fn complete(&mut self, now: u64) -> bool {
        self.advance(now);
        self.pending.is_empty()
    }
    #[cfg(feature = "rust-host")]
    pub(crate) fn fifo_len(&self) -> usize {
        self.pending.len().saturating_sub(1) // The first byte is in the shifter.
    }
    #[cfg(feature = "rust-host")]
    pub(crate) fn flush_fifo(&mut self) {
        // The first scheduled frame has already moved into the shifter.
        self.pending.truncate(1);
    }
    #[cfg(feature = "rust-host")]
    pub(crate) fn set_capacity(&mut self, capacity: usize) {
        self.pending.clear();
        self.capacity = capacity;
    }
    pub fn write(&mut self, byte: u8, now: u64) -> Result<(), &'static str> {
        let period = self.period.ok_or("UART clock not configured")?;
        if !self.ready(now) {
            return Err("UART transmit FIFO full");
        }
        let start = self.pending.back().map_or(FrameDeadline::at(now), |v| v.0);
        self.pending.push_back((period.end_after(start, 1)?, byte));
        Ok(())
    }
    fn advance(&mut self, now: u64) {
        while self.pending.front().is_some_and(|v| v.0.ns <= now) {
            let (deadline, byte) = self.pending.pop_front().unwrap();
            self.completed.push((deadline.ns, byte));
        }
    }
    pub fn take_completed(&mut self) -> Vec<(u64, u8)> {
        std::mem::take(&mut self.completed)
    }
    /// Absolute virtual time when the next transmitted frame completes.
    pub fn next_completion(&self) -> Option<u64> {
        self.pending.front().map(|v| v.0.ns)
    }
}
