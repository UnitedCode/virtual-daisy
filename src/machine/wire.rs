//! Blocking STM32 I²C master transactions. Attached devices own their behavior.
const TXE: u32 = 1;
const TXIS: u32 = 1 << 1;
const STOPF: u32 = 1 << 5;
const TC: u32 = 1 << 6;
const TCR: u32 = 1 << 7;
const BUSY: u32 = 1 << 15;
const START: u32 = 1 << 13;
const STOP: u32 = 1 << 14;
const RELOAD: u32 = 1 << 24;
const AUTOEND: u32 = 1 << 25;

pub(super) struct I2c {
    regs: [u32; 11],
    address: u8,
    remaining: u32,
    packet: Vec<u8>,
}
impl Default for I2c {
    fn default() -> Self {
        let mut regs = [0; 11];
        regs[6] = TXE;
        Self {
            regs,
            address: 0,
            remaining: 0,
            packet: Vec::new(),
        }
    }
}
impl I2c {
    pub fn read(&self, o: u32) -> Result<u32, &'static str> {
        if o > 0x28 || !o.is_multiple_of(4) {
            return Err("unsupported I2C register");
        }
        Ok(self.regs[o as usize / 4])
    }
    pub fn write(&mut self, o: u32, v: u32) -> Result<Option<(u8, Vec<u8>)>, &'static str> {
        self.read(o)?;
        match o {
            0 => {
                self.regs[0] = v;
                if v & 1 == 0 {
                    self.regs[6] = TXE;
                    self.remaining = 0;
                    self.packet.clear();
                }
            }
            4 => {
                if self.regs[0] & 1 == 0 {
                    self.regs[1] = v & !(START | STOP);
                    return Ok(None);
                }
                if v & START != 0 {
                    if v & ((1 << 10) | (1 << 11)) != 0 {
                        return Err("I2C supports seven-bit master writes");
                    }
                    if self.regs[6] & BUSY != 0 && self.regs[6] & TC == 0 {
                        return Err("I2C repeated START requires transfer complete");
                    }
                    self.address = ((v >> 1) & 127) as u8;
                    self.regs[1] = v & !(START | STOP);
                    self.remaining = (v >> 16) & 255;
                    if self.remaining == 0 {
                        return Ok(self.finish_count());
                    }
                    self.set_transfer_flags(BUSY | TXIS);
                } else if v & STOP != 0 && self.regs[6] & BUSY != 0 {
                    self.regs[1] = v & !STOP;
                    return Ok(self.finish_stop());
                } else {
                    self.regs[1] = v & !STOP;
                    let count = (v >> 16) & 255;
                    if self.regs[6] & TCR != 0 && count != 0 {
                        self.remaining = count;
                        self.set_transfer_flags(BUSY | TXIS);
                    }
                }
            }
            0x1c => self.regs[6] &= !(v & 0x3f38),
            0x28 => {
                if self.remaining == 0 {
                    return Err("I2C transmit without a transaction");
                }
                self.packet.push(v as u8);
                self.remaining -= 1;
                if self.remaining == 0 {
                    return Ok(self.finish_count());
                }
            }
            _ => self.regs[o as usize / 4] = v,
        }
        Ok(None)
    }

    fn set_transfer_flags(&mut self, flags: u32) {
        self.regs[6] = (self.regs[6] & !(BUSY | TXIS | TCR | TC)) | flags;
    }

    fn finish_count(&mut self) -> Option<(u8, Vec<u8>)> {
        if self.regs[1] & RELOAD != 0 {
            self.set_transfer_flags(BUSY | TCR);
            None
        } else if self.regs[1] & AUTOEND != 0 {
            self.finish_stop()
        } else {
            self.set_transfer_flags(BUSY | TC);
            self.take_packet()
        }
    }

    fn finish_stop(&mut self) -> Option<(u8, Vec<u8>)> {
        self.remaining = 0;
        self.set_transfer_flags(STOPF);
        self.take_packet()
    }

    fn take_packet(&mut self) -> Option<(u8, Vec<u8>)> {
        (!self.packet.is_empty()).then(|| (self.address, std::mem::take(&mut self.packet)))
    }
}
