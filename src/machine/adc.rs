use crate::clock::Rate;

#[derive(Clone, Copy, Default)]
struct Rank {
    channel: u8,
    sample_ns: u64,
    result_ns: u64,
}

/// One software-triggered regular sequence. Offsets are rounded from the
/// original trigger so fractional ADC clocks carry across ranks.
pub(super) struct Scan {
    ranks: [Rank; 16],
    start: u64,
    len: usize,
    index: usize,
    pub scale: u32,
    pub overwrite: bool,
    pub sampled: Option<u32>,
}

impl Scan {
    pub fn new(
        start: u64,
        rate: Option<Rate>,
        resolution: u32,
        overwrite: bool,
        channels: &[u8],
        smpr: [u32; 2],
    ) -> Result<Self, &'static str> {
        let offset = |half_clocks: u32| {
            let Some(rate) = rate else {
                return Ok(0);
            };
            let ns = (u128::from(half_clocks) * u128::from(rate.denominator) * 1_000_000_000)
                .div_ceil(2 * u128::from(rate.numerator));
            u64::try_from(ns).map_err(|_| "ADC conversion deadline overflow")
        };
        let mut ranks = [Rank::default(); 16];
        let mut elapsed = 0;
        for (&channel, rank) in channels.iter().zip(&mut ranks) {
            if channel > 19 {
                return Err("ADC channel outside 0..19");
            }
            let sample_code = smpr[usize::from(channel / 10)] >> (3 * (channel % 10)) & 7;
            let sample_half_clocks = [3, 5, 17, 33, 65, 129, 775, 1621][sample_code as usize];
            elapsed += sample_half_clocks;
            let sample_ns = offset(elapsed)?;
            // The conversion uses N/2 + 0.5 clocks after the sample.
            elapsed += resolution + 1;
            *rank = Rank {
                channel,
                sample_ns,
                result_ns: offset(elapsed)?,
            };
        }
        let scan = Self {
            ranks,
            start,
            len: channels.len(),
            index: 0,
            scale: (1 << resolution) - 1,
            overwrite,
            sampled: None,
        };
        scan.check_end(start)?;
        Ok(scan)
    }

    fn check_end(&self, start: u64) -> Result<(), &'static str> {
        start
            .checked_add(self.ranks[self.len - 1].result_ns)
            .map(|_| ())
            .ok_or("ADC conversion deadline overflow")
    }

    pub fn pause(&mut self, ns: u64) -> Result<(), &'static str> {
        let start = self.start.checked_add(ns).ok_or("ADC pause overflow")?;
        self.check_end(start)?;
        self.start = start;
        Ok(())
    }

    pub fn timing(&self) -> (u8, u64, u64) {
        let rank = self.ranks[self.index];
        (
            rank.channel,
            self.start + rank.sample_ns,
            self.start + rank.result_ns,
        )
    }

    pub fn next_event(&self) -> u64 {
        let (_, sample, result) = self.timing();
        if self.sampled.is_none() {
            sample
        } else {
            result
        }
    }

    /// Finish this rank and return whether the entire sequence has ended.
    pub fn finish_rank(&mut self) -> bool {
        self.sampled = None;
        self.index += 1;
        self.index == self.len
    }
}
