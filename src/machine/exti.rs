/// GPIO-sourced configurable EXTI lines 0–15.
pub(super) struct Exti {
    pub routes: [u16; 4],
    rising: u16,
    falling: u16,
    interrupt_mask: u32,
    event_mask: u32,
    pending: u16,
    event: bool,
}

impl Default for Exti {
    fn default() -> Self {
        Self {
            routes: [0; 4],
            rising: 0,
            falling: 0,
            interrupt_mask: 0xffc0_0000,
            event_mask: 0,
            pending: 0,
            event: false,
        }
    }
}

impl Exti {
    pub fn read(&self, offset: u32) -> Result<u32, &'static str> {
        Ok(match offset {
            0x00 => u32::from(self.rising),
            0x04 => u32::from(self.falling),
            0x08 => 0, // Software triggers are self-clearing.
            0x80 => self.interrupt_mask,
            0x84 => self.event_mask,
            0x88 => u32::from(self.pending),
            _ => return Err("unsupported EXTI register"),
        })
    }

    pub fn write(&mut self, offset: u32, value: u32) -> Result<(), &'static str> {
        let pins = value as u16;
        match offset {
            0x00 => {
                self.pending &= !(self.rising ^ pins);
                self.rising = pins;
            }
            0x04 => {
                self.pending &= !(self.falling ^ pins);
                self.falling = pins;
            }
            0x08 => self.trigger(pins),
            0x80 => self.interrupt_mask = value,
            0x84 => self.event_mask = value,
            0x88 => self.pending &= !pins,
            _ => return Err("unsupported EXTI register"),
        }
        Ok(())
    }

    pub fn watches_gpio(&self) -> bool {
        (self.rising | self.falling) != 0
    }

    pub fn observe_gpio(&mut self, port: usize, before: u16, after: u16) {
        let mut edges = (before ^ after) & ((after & self.rising) | (!after & self.falling));
        let mut selected = 0;
        while edges != 0 {
            let pin = edges.trailing_zeros() as usize;
            let line = 1 << pin;
            let route = (self.routes[pin / 4] >> (4 * (pin % 4))) & 0xf;
            if usize::from(route) == port {
                selected |= line;
            }
            edges &= !line;
        }
        self.trigger(selected);
    }

    fn trigger(&mut self, lines: u16) {
        self.pending |= lines & self.interrupt_mask as u16;
        self.event |= lines & self.event_mask as u16 != 0;
    }

    pub fn take_event(&mut self) -> bool {
        std::mem::take(&mut self.event)
    }

    pub fn interrupts(&self) -> [(usize, bool); 7] {
        let asserted = self.pending & self.interrupt_mask as u16;
        [
            (6, asserted & (1 << 0) != 0),
            (7, asserted & (1 << 1) != 0),
            (8, asserted & (1 << 2) != 0),
            (9, asserted & (1 << 3) != 0),
            (10, asserted & (1 << 4) != 0),
            (23, asserted & 0x03e0 != 0),
            (40, asserted & 0xfc00 != 0),
        ]
    }
}
