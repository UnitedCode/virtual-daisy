//! Deterministic polling model for the STM32H750 RNG registers.

const ENABLE: u32 = 1 << 2;
const CLOCK_ERROR_DISABLE: u32 = 1 << 5;

pub(super) struct Rng {
    control: u32,
    data: u32,
}

impl Default for Rng {
    fn default() -> Self {
        Self {
            control: 0,
            data: 0x48b1_3204,
        }
    }
}

impl Rng {
    pub(super) fn read(&mut self, offset: u32) -> Result<u32, &'static str> {
        match offset {
            0 => Ok(self.control),
            4 => Ok(u32::from(self.control & ENABLE != 0)),
            8 if self.control & ENABLE != 0 => {
                // A fixed seed makes firmware input and playback repeatable.
                self.data ^= self.data << 13;
                self.data ^= self.data >> 17;
                self.data ^= self.data << 5;
                Ok(self.data)
            }
            8 => Ok(0),
            _ => Err("unsupported RNG register read"),
        }
    }

    pub(super) fn write(&mut self, offset: u32, value: u32) -> Result<(), &'static str> {
        if offset != 0 || value & !(ENABLE | CLOCK_ERROR_DISABLE) != 0 {
            return Err("unsupported RNG configuration");
        }
        self.control = value;
        Ok(())
    }
}
