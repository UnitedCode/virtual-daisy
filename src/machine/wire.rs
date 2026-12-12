//! Blocking STM32 I²C master transactions. Attached devices own their behavior.
use std::collections::VecDeque;

const TXE: u32 = 1;
const TXIS: u32 = 1 << 1;
const RXNE: u32 = 1 << 2;
const NACKF: u32 = 1 << 4;
const STOPF: u32 = 1 << 5;
const TC: u32 = 1 << 6;
const TCR: u32 = 1 << 7;
const BUSY: u32 = 1 << 15;
const READ: u32 = 1 << 10;
const START: u32 = 1 << 13;
const STOP: u32 = 1 << 14;
const RELOAD: u32 = 1 << 24;
const AUTOEND: u32 = 1 << 25;

pub(super) enum Transfer {
    Write(Vec<u8>),
    Read(Vec<u8>),
}

pub(super) struct I2c {
    regs: [u32; 11],
    address: u8,
    reading: bool,
    tx_remaining: u32,
    tx_preload: Option<u8>,
    packet: Vec<u8>,
    receive: VecDeque<u8>,
}
impl Default for I2c {
    fn default() -> Self {
        let mut regs = [0; 11];
        regs[6] = TXE;
        Self {
            regs,
            address: 0,
            reading: false,
            tx_remaining: 0,
            tx_preload: None,
            packet: Vec::new(),
            receive: VecDeque::new(),
        }
    }
}
impl I2c {
    pub fn event_irq(&self) -> bool {
        let control = self.regs[0];
        let status = self.regs[6];
        control & 1 != 0
            && (control & status & (TXIS | RXNE | NACKF | STOPF) != 0
                || control & TC != 0 && status & (TC | TCR) != 0)
    }

    fn register_index(o: u32) -> Result<usize, &'static str> {
        if o > 0x28 || !o.is_multiple_of(4) {
            return Err("unsupported I2C register");
        }
        Ok(o as usize / 4)
    }
    pub fn read(&mut self, o: u32) -> Result<u32, &'static str> {
        let value = self.regs[Self::register_index(o)?];
        if o == 0x24 {
            self.regs[6] &= !RXNE;
            self.present_read_byte();
        }
        Ok(value)
    }
    pub fn write(
        &mut self,
        o: u32,
        v: u32,
        address_ack: impl FnOnce(u8, bool) -> bool,
    ) -> Result<Option<(u8, Transfer)>, &'static str> {
        let register = Self::register_index(o)?;
        match o {
            0 => {
                self.regs[0] = v;
                if v & 1 == 0 {
                    self.regs[6] = TXE;
                    self.tx_remaining = 0;
                    self.tx_preload = None;
                    self.packet.clear();
                    self.receive.clear();
                }
            }
            4 => {
                if self.regs[0] & 1 == 0 {
                    self.regs[1] = v & !(START | STOP);
                    return Ok(None);
                }
                if v & START != 0 {
                    if v & (1 << 11) != 0 {
                        return Err("I2C supports seven-bit master transfers");
                    }
                    if self.regs[6] & BUSY != 0 && self.regs[6] & TC == 0 {
                        return Err("I2C repeated START requires transfer complete");
                    }
                    self.address = ((v >> 1) & 127) as u8;
                    self.reading = v & READ != 0;
                    self.regs[1] = v & !(START | STOP);
                    if !address_ack(self.address, self.reading) {
                        self.tx_remaining = 0;
                        self.receive.clear();
                        self.set_transfer_flags(NACKF | STOPF);
                        return Ok(None);
                    }
                    return Ok(self.start_segment((v >> 16) & 255));
                } else if v & STOP != 0 && self.regs[6] & BUSY != 0 {
                    self.regs[1] = v & !STOP;
                    self.tx_remaining = 0;
                    self.receive.clear();
                    self.set_transfer_flags(STOPF);
                    return Ok(self.take_write());
                } else {
                    self.regs[1] = v & !STOP;
                    let count = (v >> 16) & 255;
                    if self.regs[6] & TCR != 0 && count != 0 {
                        return Ok(self.start_segment(count));
                    }
                }
            }
            0x18 if v & TXE != 0 => {
                self.tx_preload = None;
                self.regs[6] |= TXE;
            }
            0x18 => {}
            0x1c => self.regs[6] &= !(v & 0x3f38),
            0x24 => return Err("I2C receive data register is read-only"),
            0x28 => {
                if self.tx_remaining != 0 {
                    return Ok(self.transmit(v as u8));
                }
                // The HAL can fill TXDR before issuing START.
                self.tx_preload = Some(v as u8);
                self.regs[6] &= !TXE;
            }
            _ => self.regs[register] = v,
        }
        Ok(None)
    }

    fn set_transfer_flags(&mut self, flags: u32) {
        self.regs[6] = (self.regs[6] & !(BUSY | TXIS | TCR | TC)) | flags;
    }

    fn start_segment(&mut self, count: u32) -> Option<(u8, Transfer)> {
        if count == 0 {
            self.finish_count();
        } else if self.reading {
            self.set_transfer_flags(BUSY);
            return Some((self.address, Transfer::Read(vec![0; count as usize])));
        } else {
            self.tx_remaining = count;
            self.set_transfer_flags(BUSY | TXIS);
            if let Some(byte) = self.tx_preload.take() {
                self.regs[6] |= TXE;
                return self.transmit(byte);
            }
        }
        None
    }

    fn transmit(&mut self, byte: u8) -> Option<(u8, Transfer)> {
        self.packet.push(byte);
        self.tx_remaining -= 1;
        if self.tx_remaining == 0 {
            self.finish_count();
            if self.regs[6] & TCR == 0 {
                return self.take_write();
            }
        }
        None
    }

    pub fn supply_read(&mut self, bytes: Vec<u8>) {
        self.receive = bytes.into();
        if self.regs[6] & RXNE == 0 {
            self.present_read_byte();
        }
    }

    fn present_read_byte(&mut self) {
        if let Some(byte) = self.receive.pop_front() {
            self.regs[9] = u32::from(byte);
            self.regs[6] |= RXNE;
            if self.receive.is_empty() {
                self.finish_count();
            }
        }
    }

    fn finish_count(&mut self) {
        let flags = if self.regs[1] & RELOAD != 0 {
            BUSY | TCR
        } else if self.regs[1] & AUTOEND != 0 {
            STOPF
        } else {
            BUSY | TC
        };
        self.set_transfer_flags(flags);
    }

    fn take_write(&mut self) -> Option<(u8, Transfer)> {
        (!self.packet.is_empty()).then(|| {
            (
                self.address,
                Transfer::Write(std::mem::take(&mut self.packet)),
            )
        })
    }
}
