use super::{Carrier, Error};
use std::{cell::RefCell, rc::Rc};

/// Acknowledge writes to one I²C address and collect the completed transactions.
/// Attach a clone to a machine and drain the captures from the original handle.
#[derive(Clone)]
pub struct I2cRecorder {
    bus: u8,
    address: u8,
    writes: Rc<RefCell<Vec<Vec<u8>>>>,
}

impl I2cRecorder {
    /// Buses are 1 and 2. The address is the seven-bit value before the R/W bit.
    pub fn new(bus: u8, address: u8) -> Result<Self, Error> {
        if !(1..=2).contains(&bus) || address > 0x7f {
            return Err("I2C recorder requires bus 1 or 2 and a seven-bit address".into());
        }
        Ok(Self {
            bus,
            address,
            writes: Rc::default(),
        })
    }

    pub fn endpoint(&self) -> (u8, u8) {
        (self.bus, self.address)
    }

    /// Drain the completed write payloads in transfer order.
    pub fn take_writes(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut *self.writes.borrow_mut())
    }
}

impl Carrier for I2cRecorder {
    fn i2c_ack(&mut self, bus: u8, address: u8, read: bool) -> bool {
        !read && (bus, address) == self.endpoint()
    }

    fn i2c_write(&mut self, bus: u8, address: u8, bytes: &[u8]) -> Result<(), Error> {
        if !self.i2c_ack(bus, address, false) {
            return Err("I2C recorder received a write to an unselected address".into());
        }
        self.writes.borrow_mut().push(bytes.to_vec());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorder_acknowledges_only_selected_writes() {
        let recorder = I2cRecorder::new(1, 0x3c).unwrap();
        let mut carrier = recorder.clone();
        assert!(carrier.i2c_ack(1, 0x3c, false));
        assert!(!carrier.i2c_ack(1, 0x3c, true));
        assert!(!carrier.i2c_ack(2, 0x3c, false));
        assert!(!carrier.i2c_ack(1, 0x3d, false));
        assert!(carrier.i2c_write(1, 0x3d, &[0xff]).is_err());
        carrier.i2c_write(1, 0x3c, &[0x00, 0xae]).unwrap();
        assert_eq!(recorder.take_writes(), vec![vec![0x00, 0xae]]);
        assert!(recorder.take_writes().is_empty());
    }
}
