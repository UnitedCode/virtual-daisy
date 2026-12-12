//! Drain the first SEGGER RTT up channel the same way as a debug probe.
use crate::{machine::Machine, memory::SystemMemory};
use object::{read::elf::ElfFile32, LittleEndian, Object, ObjectSymbol};
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Recorder for an ELF's first SEGGER RTT up channel.
pub struct Rtt {
    control: u32,
    log: BufWriter<File>,
}

impl Rtt {
    /// Create a recorder if the ELF contains a valid `_SEGGER_RTT` symbol.
    pub fn open(image: &[u8], path: &Path) -> Result<Option<Self>> {
        let elf = ElfFile32::<LittleEndian>::parse(image)?;
        let Some(symbol) = elf.symbol_by_name("_SEGGER_RTT") else {
            return Ok(None);
        };
        let control = u32::try_from(symbol.address())?;
        if !control.is_multiple_of(4) || !in_ram(control, 44) {
            return Err("RTT control block lies outside populated RAM or is unaligned".into());
        }
        Ok(Some(Self {
            control,
            log: BufWriter::new(File::create(path)?),
        }))
    }

    /// Flush available bytes and advance the guest's read cursor.
    pub fn drain(&mut self, machine: &mut Machine) -> Result<()> {
        let base = self.control;
        if machine.read32(base)? != u32::from_le_bytes(*b"SEGG")
            || machine.read32(base + 4)? != u32::from_le_bytes(*b"ER R")
            || machine.read32(base + 8)? & 0xffff != u32::from(u16::from_le_bytes(*b"TT"))
            || machine.read32(base + 16)? == 0
        {
            return Ok(());
        }
        let buffer = machine.read32(base + 28)?;
        let capacity = machine.read32(base + 32)?;
        let write = machine.read32(base + 36)?;
        let mut read = machine.read32(base + 40)?;
        if buffer == 0
            || capacity > 65536
            || read >= capacity
            || write >= capacity
            || !in_ram(buffer, capacity as usize)
            || read == write
        {
            return Ok(());
        }
        while read != write {
            let end = if read < write { write } else { capacity };
            self.copy_bytes(machine, buffer + read, buffer + end)?;
            read = end % capacity;
        }
        self.log.flush()?;
        machine.write32(base + 40, write)?;
        Ok(())
    }

    fn copy_bytes(&mut self, machine: &mut Machine, mut from: u32, end: u32) -> Result<()> {
        while from < end {
            let aligned = from & !3;
            let bytes = machine.read32(aligned)?.to_le_bytes();
            let next = (aligned + 4).min(end);
            self.log
                .write_all(&bytes[(from - aligned) as usize..(next - aligned) as usize])?;
            from = next;
        }
        Ok(())
    }
}

fn in_ram(address: u32, length: usize) -> bool {
    let end = u64::from(address) + length as u64;
    end <= 0x10000
        || (address >= 0x2000_0000 && end <= 0x2002_0000)
        || SystemMemory::is_ram(address, length)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Board;
    use std::{fs, time::SystemTime};

    #[test]
    fn wrapped_channel_is_drained_and_acknowledged_in_guest_ram() {
        let stamp = SystemTime::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let directory =
            std::env::temp_dir().join(format!("daisy-rtt-{}-{stamp}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("wrapped.rtt");
        let base = 0x2000_0000;
        let buffer = base + 0x100;
        let firmware = [0x00, 0x10, 0x00, 0x20, 0x09, 0x00, 0x00, 0x08, 0xfe, 0xe7];
        let mut machine = Machine::from_binary(Board::Rev7, &firmware).unwrap();
        let mut rtt = Rtt {
            control: base,
            log: BufWriter::new(File::create(&path).unwrap()),
        };
        for (offset, value) in [
            (0, u32::from_le_bytes(*b"SEGG")),
            (4, u32::from_le_bytes(*b"ER R")),
            (8, u32::from_le_bytes(*b"TT\0\0")),
            (16, 1),
            (28, buffer),
            (32, 8),
            (36, 3),
            (40, 6),
            (0x100, u32::from_le_bytes(*b"abcd")),
            (0x104, u32::from_le_bytes(*b"efgh")),
        ] {
            machine.write32(base + offset, value).unwrap();
        }
        rtt.drain(&mut machine).unwrap();
        rtt.drain(&mut machine).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"ghabc");
        assert_eq!(machine.read32(base + 40).unwrap(), 3);
        drop(rtt);
        fs::remove_dir_all(directory).unwrap();
    }
}
