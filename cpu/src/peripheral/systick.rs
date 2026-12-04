// Modified for Virtual Daisy's browser backend; see UPSTREAM.md.
//!
//! Cortex System Tick Simulation
//!

use crate::Processor;
use crate::core::bits::Bits;
use crate::core::exception::Exception;
use crate::core::exception::ExceptionHandling;

///
/// Register API for ```SysTick``` peripheral
///
pub trait SysTick {
    ///
    /// write to `SYST_RVR`, reload value register
    ///
    fn syst_write_rvr(&mut self, value: u32);

    ///
    /// write to current value register
    ///
    fn syst_write_cvr(&mut self, _value: u32);

    ///
    /// write to control and status register
    ///
    fn syst_write_csr(&mut self, value: u32);

    ///
    /// Read control and status register
    ///
    fn syst_read_csr(&mut self) -> u32;

    ///
    /// Read reload value register
    ///
    fn syst_read_rvr(&self) -> u32;

    ///
    /// Read current value register
    ///
    fn syst_read_cvr(&self) -> u32;

    ///
    /// Read calibration register value
    ///
    fn syst_read_calib(&self) -> u32;

    ///
    /// Step systick ```cycles``` clock cycles forward
    ///
    fn syst_step(&mut self, cycles: u32);
}

const SYST_CSR_ENABLE: u32 = 1;
const SYST_CSR_TICKINT: u32 = 1 << 1;
const SYST_CSR_COUNTFLAG: u32 = 1 << 16;

impl SysTick for Processor {
    fn syst_write_rvr(&mut self, value: u32) {
        let previous = self.syst_rvr;
        self.syst_rvr = value & 0x00ff_ffff;
        if previous == 0
            && self.syst_cvr == 0
            && self.syst_csr & SYST_CSR_ENABLE != 0
            && self.systick_reloads_at_limit()
        {
            self.syst_cvr = self.syst_rvr;
        }
    }

    fn syst_write_cvr(&mut self, _value: u32) {
        self.syst_cvr = if self.systick_reloads_at_limit() {
            self.syst_rvr
        } else {
            0
        };
        self.syst_fraction = 0;

        // writing to CVR always clears countflag
        self.syst_csr &= !SYST_CSR_COUNTFLAG;
    }

    fn syst_write_csr(&mut self, value: u32) {
        if (self.syst_csr ^ value) & 4 != 0 {
            self.syst_fraction = 0;
        }
        self.syst_csr.set_bits(0..3, value.get_bits(0..3));
    }

    fn syst_read_csr(&mut self) -> u32 {
        let res = self.syst_csr;
        self.syst_csr &= !SYST_CSR_COUNTFLAG;
        res
    }

    fn syst_read_rvr(&self) -> u32 {
        self.syst_rvr
    }

    fn syst_read_cvr(&self) -> u32 {
        self.syst_cvr
    }

    fn syst_read_calib(&self) -> u32 {
        0
    }

    #[inline(always)]
    fn syst_step(&mut self, cycles: u32) {
        if (self.syst_csr & SYST_CSR_ENABLE) == 0 {
            return;
        }

        let divider = self.systick_divider();
        let total = u64::from(cycles) + u64::from(self.syst_fraction);
        let cycles = (total / u64::from(divider)) as u32;
        self.syst_fraction = (total % u64::from(divider)) as u32;
        let reload = self.syst_rvr & 0x00ff_ffff;
        if cycles == 0 || (reload == 0 && self.syst_cvr == 0) {
            return;
        }
        let reload_at_limit = self.systick_reloads_at_limit();
        let period = reload + u32::from(!reload_at_limit);
        let distance = if self.syst_cvr != 0 {
            self.syst_cvr
        } else {
            period
        };
        if cycles < distance {
            self.syst_cvr = if self.syst_cvr != 0 {
                self.syst_cvr - cycles
            } else {
                period - cycles
            };
            return;
        }
        let remainder = (cycles - distance).checked_rem(period).unwrap_or(0);
        self.syst_cvr = if remainder == 0 && !reload_at_limit {
            0
        } else {
            period - remainder
        };
        self.syst_csr |= SYST_CSR_COUNTFLAG;
        if self.syst_csr & SYST_CSR_TICKINT != 0 {
            self.set_exception_pending(Exception::SysTick);
        }
    }
}

impl Processor {
    fn systick_reloads_at_limit(&self) -> bool {
        self.device
            .as_ref()
            .is_some_and(|bus| bus.systick_reloads_at_limit())
    }

    fn systick_divider(&self) -> u32 {
        if self.syst_csr & 4 != 0 {
            1
        } else {
            self.device
                .as_ref()
                .map_or(1, |bus| bus.systick_reference_divider().max(1))
        }
    }
    /// Core cycles until the next enabled `SysTick` interrupt, including a divided reference clock.
    pub fn next_systick_cycles(&self) -> Option<u32> {
        if self.syst_csr & 3 != 3 || self.syst_rvr == 0 && self.syst_cvr == 0 {
            return None;
        }
        let ticks = if self.syst_cvr == 0 {
            self.syst_rvr + u32::from(!self.systick_reloads_at_limit())
        } else {
            self.syst_cvr
        };
        Some(
            (u64::from(ticks) * u64::from(self.systick_divider()) - u64::from(self.syst_fraction))
                .min(u64::from(u32::MAX)) as u32,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::reset::Reset;
    #[test]
    fn batched_ticks_match_single_cycle_reference_across_reloads() {
        for reload in [0, 1, 2, 17, 1000, 0xffffff] {
            for current in [0, 1, 2, 19, 1001] {
                for cycles in [0, 1, 2, 3, 17, 64, 440, 10_001] {
                    let mut expected = current;
                    let mut flag = false;
                    for _ in 0..cycles {
                        if expected > 0 {
                            expected -= 1;
                            if expected == 0 {
                                flag = true;
                            }
                        } else {
                            expected = reload;
                        }
                    }
                    let mut c = Processor::new();
                    c.syst_rvr = reload;
                    c.syst_cvr = current;
                    c.syst_csr = 3;
                    c.syst_step(cycles);
                    assert_eq!(
                        c.syst_cvr, expected,
                        "reload={reload} current={current} cycles={cycles}"
                    );
                    assert_eq!(c.syst_csr & SYST_CSR_COUNTFLAG != 0, flag);
                    assert_eq!(c.exception_pending(Exception::SysTick), flag);
                }
            }
        }
    }

    #[test]
    fn test_nvic_rvr() {
        // Arrange
        let mut processor = Processor::new();

        processor.reset().unwrap();

        // Act
        processor.syst_write_rvr(0xffff_ffff);

        // Assert
        assert_eq!(processor.syst_read_rvr(), 0x00ff_ffff);
    }

    #[test]
    fn test_nvic_cvr() {
        // Arrange
        let mut processor = Processor::new();

        processor.reset().unwrap();

        // Act
        processor.syst_write_cvr(0xffff_ffff);

        // Assert
        assert_eq!(processor.syst_read_cvr(), 0);

        // Act
        processor.syst_write_cvr(0x1);

        // Assert
        assert_eq!(processor.syst_read_cvr(), 0);

        // Act
        processor.syst_write_cvr(42);

        // Assert
        assert_eq!(processor.syst_read_cvr(), 0);
    }

    #[test]
    fn test_nvic_csr() {
        // Arrange
        let mut processor = Processor::new();

        processor.reset().unwrap();

        // Act
        processor.syst_write_csr(0xffff_ffff);

        // Assert
        assert_eq!(processor.syst_read_csr(), 0b111);
    }

    #[test]
    fn test_nvic_reading_csr_clears_countflag() {
        // Arrange
        let mut processor = Processor::new();

        processor.reset().unwrap();

        //Arrange
        processor.syst_write_rvr(1);
        processor.syst_write_cvr(0);
        processor.syst_write_csr(SYST_CSR_ENABLE);

        // Act
        processor.syst_step(2);

        // Assert
        assert_eq!(
            processor.syst_read_csr(),
            SYST_CSR_COUNTFLAG | SYST_CSR_ENABLE
        );
        assert_eq!(processor.syst_read_csr(), SYST_CSR_ENABLE);
    }

    #[test]
    fn test_nvic_writing_cvr_clears_countflag() {
        // Arrange
        let mut processor = Processor::new();

        processor.reset().unwrap();

        //Arrange
        processor.syst_write_rvr(1);
        processor.syst_write_cvr(0);
        processor.syst_write_csr(SYST_CSR_ENABLE);
        processor.syst_step(2);

        // Act
        processor.syst_write_cvr(42);

        // Assert
        assert_eq!(processor.syst_read_csr(), SYST_CSR_ENABLE);
    }

    #[test]
    fn test_nvic_exception_is_set_pending_on_reaching_zero() {
        // Arrange
        let mut processor = Processor::new();

        processor.reset().unwrap();

        //Arrange
        processor.syst_write_rvr(1);
        processor.syst_write_cvr(0);
        processor.syst_write_csr(SYST_CSR_ENABLE | SYST_CSR_TICKINT);

        // Act
        processor.syst_step(2);

        // Assert
        assert_eq!(processor.get_pending_exception(), Some(Exception::SysTick));

        assert_eq!(
            processor.syst_read_csr(),
            SYST_CSR_COUNTFLAG | SYST_CSR_ENABLE | SYST_CSR_TICKINT
        );
    }
}
