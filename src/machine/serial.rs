use crate::{
    clock::Rate,
    uart::{FrameDeadline, FramePeriod, Transmitter},
};
use std::collections::VecDeque;

const IDLE: u32 = 1 << 4;
const TC: u32 = 1 << 6;
const TXFE: u32 = 1 << 23;
const RXFF: u32 = 1 << 24;
const RXFT: u32 = 1 << 26;
const TXFT: u32 = 1 << 27;
const TXFTIE: u32 = 1 << 23;
const RXFTIE: u32 = 1 << 28;
const FIFOEN: u32 = 1 << 29;
const FIFO_CAPACITY: usize = 16;

struct Incoming {
    start: u64,
    end: u64,
    idle: Option<u64>,
    byte: u8,
}

pub(super) struct Serial {
    regs: [u32; 12],
    tx: Transmitter,
    rx: VecDeque<u8>,
    incoming: VecDeque<Incoming>,
    tail: FrameDeadline,
    idle_armed: bool,
    idle_at: Option<u64>,
    last: u8,
}
impl Default for Serial {
    fn default() -> Self {
        let mut regs = [0; 12];
        regs[7] = TC;
        Self {
            regs,
            tx: Transmitter::new(1),
            rx: VecDeque::new(),
            incoming: VecDeque::new(),
            tail: FrameDeadline::default(),
            idle_armed: false,
            idle_at: None,
            last: 0,
        }
    }
}
impl Serial {
    pub fn reset(&mut self, now: u64) -> Vec<(u64, u8)> {
        self.advance(now);
        let completed = self.take();
        let incoming = std::mem::take(&mut self.incoming);
        let tail = self.tail;
        *self = Self::default();
        self.incoming = incoming;
        self.tail = tail;
        completed
    }
    fn period(&self, rate: Rate) -> Result<FramePeriod, &'static str> {
        if self.regs[0] & ((1 << 12) | (1 << 28) | (1 << 10)) != 0 {
            return Err("USART1 supports eight data bits without parity");
        }
        let brr = self.regs[3] & 0xffff;
        let over8 = self.regs[0] & (1 << 15) != 0;
        let divisor = if over8 {
            (brr & 0xfff0) | ((brr & 7) << 1)
        } else {
            brr
        };
        if divisor < 16 {
            return Err("USART1 baud divisor is below 16");
        }
        let prescalers = [1, 2, 4, 6, 8, 10, 12, 16, 32, 64, 128, 256];
        let prescaler = prescalers[((self.regs[11] & 15) as usize).min(11)];
        let clocks_per_bit = (divisor >> u32::from(over8)) * prescaler;
        let stop = ((self.regs[1] >> 12) & 3) as usize;
        FramePeriod::from_half_bits(rate, clocks_per_bit, 18 + [2, 1, 4, 3][stop])
    }
    pub fn advance(&mut self, now: u64) {
        while self.incoming.front().is_some_and(|v| v.end <= now) {
            let frame = self.incoming.pop_front().unwrap();
            self.advance_idle(frame.start);
            self.idle_at = None;
            if self.regs[0] & 5 != 5 {
                continue;
            }
            let capacity = if self.regs[0] & FIFOEN != 0 {
                FIFO_CAPACITY
            } else {
                1
            };
            if self.rx.len() >= capacity {
                self.regs[7] |= 1 << 3;
            } else {
                self.rx.push_back(frame.byte);
                self.idle_armed = true;
            }
            if self.idle_armed {
                self.idle_at = frame.idle;
            }
        }
        if let Some(start) = self
            .incoming
            .front()
            .map(|frame| frame.start)
            .filter(|t| *t <= now)
        {
            self.advance_idle(start);
            self.idle_at = None;
        } else {
            self.advance_idle(now);
        }
        let transmitting = self.tx.next_completion().is_some();
        if self.tx.complete(now) && transmitting {
            self.regs[7] |= TC;
        }
    }
    fn advance_idle(&mut self, now: u64) {
        if self.idle_at.is_some_and(|deadline| deadline <= now) {
            self.regs[7] |= IDLE;
            self.idle_armed = false;
            self.idle_at = None;
        }
    }
    pub fn receive(&mut self, bytes: &[u8], now: u64, rate: Rate) -> Result<(), &'static str> {
        let period = self.period(rate)?;
        if self.regs[0] & 5 != 5 {
            return Err("USART1 receiver is not enabled");
        }
        let mut deadline = if self.tail.ns > now {
            self.tail
        } else {
            FrameDeadline::at(now)
        };
        period.end_after(deadline, bytes.len())?;
        for &byte in bytes {
            let start = deadline.ns;
            deadline = period.end_after(deadline, 1)?;
            self.incoming.push_back(Incoming {
                start,
                end: deadline.ns,
                idle: period.end_after(deadline, 1).ok().map(|d| d.ns),
                byte,
            });
            self.tail = deadline;
        }
        Ok(())
    }
    pub fn receive_immediate(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        if self.regs[0] & 5 != 5 {
            return Err("USART1 receiver is not enabled");
        }
        // The Renode host queues supplied bytes directly in its receive buffer.
        self.rx.extend(bytes.iter().copied());
        Ok(())
    }
    pub fn read(&mut self, o: u32, now: u64) -> Result<u32, &'static str> {
        self.advance(now);
        if o > 0x2c || !o.is_multiple_of(4) {
            return Err("unsupported USART1 register");
        }
        Ok(match o {
            0x1c => {
                self.regs[7]
                    | (u32::from(self.tx.ready(now)) << 7)
                    | self.fifo_flags()
                    | if self.regs[0] & 1 != 0 {
                        ((self.regs[0] >> 2) & 1) << 22 | ((self.regs[0] >> 3) & 1) << 21
                    } else {
                        0
                    }
                    | if self.rx.is_empty() { 0 } else { 1 << 5 }
            }
            0x18 | 0x20 => 0,
            0x24 => {
                if let Some(b) = self.rx.pop_front() {
                    self.last = b;
                }
                u32::from(self.last)
            }
            _ => self.regs[o as usize / 4],
        })
    }
    pub fn write(
        &mut self,
        o: u32,
        v: u32,
        now: u64,
        rate: Option<Rate>,
    ) -> Result<(), &'static str> {
        if o > 0x2c || !o.is_multiple_of(4) {
            return Err("unsupported USART1 register");
        }
        self.advance(now);
        match o {
            0x1c | 0x24 => return Err("read-only USART1 register"),
            0x18 => {
                if v & (1 << 3) != 0 {
                    self.rx.clear();
                }
                if v & (1 << 4) != 0 && self.regs[0] & FIFOEN != 0 {
                    self.tx.flush_fifo();
                }
            }
            0x20 => self.regs[7] &= !v,
            0x28 => {
                if self.regs[0] & 9 != 9 {
                    return Err("USART1 transmitter is not enabled");
                }
                let period = self.period(rate.ok_or("USART1 kernel clock is stopped")?)?;
                self.tx.set_period(period);
                self.tx.write(v as u8, now)?;
                self.regs[7] &= !TC;
            }
            0 => {
                if v & 5 != 5 {
                    self.idle_at = None;
                    self.idle_armed = false;
                }
                if (self.regs[0] ^ v) & FIFOEN != 0 {
                    self.tx
                        .set_capacity(if v & FIFOEN != 0 { FIFO_CAPACITY } else { 1 });
                    self.regs[7] |= TC;
                }
                if self.regs[0] & 8 != 0 && v & 8 == 0 && self.tx.next_completion().is_none() {
                    self.regs[7] |= TC;
                }
                self.regs[0] = v;
            }
            _ => self.regs[o as usize / 4] = v,
        }
        Ok(())
    }
    fn fifo_flags(&self) -> u32 {
        if self.regs[0] & FIFOEN == 0 {
            return 0;
        }
        let tx = self.tx.fifo_len();
        let rx = self.rx.len();
        let threshold = |shift: u32| {
            [2, 4, 8, 12, 14, FIFO_CAPACITY]
                .get(((self.regs[2] >> shift) & 7) as usize)
                .copied()
        };
        (if tx == 0 { TXFE } else { 0 })
            | (if rx == FIFO_CAPACITY { RXFF } else { 0 })
            | (if threshold(29).is_some_and(|value| FIFO_CAPACITY - tx >= value) {
                TXFT
            } else {
                0
            })
            | (if threshold(25).is_some_and(|value| rx >= value) {
                RXFT
            } else {
                0
            })
    }
    pub fn irq(&mut self, now: u64) -> bool {
        self.advance(now);
        let fifo = self.fifo_flags();
        self.regs[0] & 1 != 0
            && ((!self.rx.is_empty() && self.regs[0] & ((1 << 5) | 4) == ((1 << 5) | 4))
                || (self.tx.ready(now) && self.regs[0] & ((1 << 7) | 8) == ((1 << 7) | 8))
                || (self.regs[7] & self.regs[0] & TC != 0)
                || (self.regs[7] & self.regs[0] & IDLE != 0)
                || (fifo & TXFE != 0 && self.regs[0] & ((1 << 30) | 8) == ((1 << 30) | 8))
                || (fifo & RXFF != 0 && self.regs[0] & ((1 << 31) | 4) == ((1 << 31) | 4))
                || (fifo & TXFT != 0 && self.regs[0] & 8 != 0 && self.regs[2] & TXFTIE != 0)
                || (fifo & RXFT != 0 && self.regs[0] & 4 != 0 && self.regs[2] & RXFTIE != 0)
                || (self.regs[7] & (1 << 3) != 0 && self.regs[2] & 1 != 0))
    }
    pub fn next(&self) -> Option<u64> {
        self.incoming
            .front()
            .map(|v| v.end)
            .into_iter()
            .chain(self.tx.next_completion())
            .chain(self.idle_at)
            .min()
    }
    pub fn take(&mut self) -> Vec<(u64, u8)> {
        self.tx.take_completed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immediate_dispatch_queues_the_whole_burst_with_rxne_and_no_wire_deadline() {
        let mut serial = Serial::default();
        assert!(serial.receive_immediate(&[0x91]).is_err());
        serial.write(0, 5 | (1 << 5), 0, None).unwrap();
        serial.receive_immediate(&[0x91, 57, 127]).unwrap();
        assert_eq!(serial.next(), None);
        assert_eq!(
            serial.read(0x1c, 0).unwrap() & ((1 << 5) | (1 << 3)),
            1 << 5
        );
        for expected in [0x91, 57, 127] {
            assert!(serial.irq(0));
            assert_eq!(serial.read(0x24, 0).unwrap(), expected);
        }
        assert!(!serial.irq(0));
    }

    #[test]
    fn idle_irq_waits_one_frame_and_rearms_on_new_reception() {
        let mut serial = Serial::default();
        let rate = Rate::new(64_000_000, 1);
        serial.write(0xc, 64, 0, None).unwrap(); // 10 us per frame.
        serial.write(0, FIFOEN | IDLE | 5, 0, None).unwrap();
        serial.receive(&[0x11], 0, rate).unwrap();
        serial.advance(10_000);
        assert_eq!(serial.next(), Some(20_000));
        serial.receive(&[0x22], 17_000, rate).unwrap();
        assert!(!serial.irq(20_000)); // Another frame has already started.
        assert!(!serial.irq(36_999));
        assert_eq!(serial.next(), Some(37_000));
        assert!(serial.irq(37_000));
        assert_eq!(serial.read(0x1c, 37_000).unwrap() & IDLE, IDLE);
        let clear = 0x20;
        serial.write(clear, IDLE, 37_000, None).unwrap();
        assert!(!serial.irq(100_000));
        assert_eq!(serial.next(), None);

        serial.receive(&[0x33, 0x44], 100_000, rate).unwrap();
        assert!(!serial.irq(129_999));
        assert!(serial.irq(130_000)); // One gap after the complete burst.
        assert_eq!(serial.read(0x24, 130_000).unwrap(), 0x11);
        assert_eq!(serial.read(0x1c, 130_000).unwrap() & IDLE, IDLE);
    }

    #[test]
    fn fifo_threshold_irqs_follow_rx_occupancy_and_tx_space() {
        let mut serial = Serial::default();
        let rate = Rate::new(64_000_000, 1);
        serial.write(0xc, 64, 0, None).unwrap(); // 10 us per frame.
        let thresholds = (2 << 29) | (1 << 25); // 8 TX slots or 4 RX bytes.
        serial
            .write(8, thresholds | TXFTIE | RXFTIE, 0, None)
            .unwrap();
        serial.write(0, FIFOEN | 13, 0, None).unwrap();
        assert_eq!(serial.read(0x1c, 0).unwrap() & (TXFT | RXFT), TXFT);
        assert!(serial.irq(0));
        for byte in 0..10 {
            serial.write(0x28, byte, 0, Some(rate)).unwrap();
        }
        serial.receive(&[1, 2, 3, 4], 0, rate).unwrap();
        assert_eq!(serial.read(0x1c, 9999).unwrap() & (TXFT | RXFT), 0);
        assert!(!serial.irq(9999));
        assert_eq!(serial.read(0x1c, 10_000).unwrap() & (TXFT | RXFT), TXFT);
        assert!(serial.irq(10_000));

        serial.write(8, thresholds | RXFTIE, 10_000, None).unwrap();
        assert!(!serial.irq(39_999));
        assert_eq!(
            serial.read(0x1c, 40_000).unwrap() & (TXFT | RXFT),
            TXFT | RXFT
        );
        assert!(serial.irq(40_000));
        assert_eq!(serial.read(0x24, 40_000).unwrap(), 1);
        assert_eq!(serial.read(0x1c, 40_000).unwrap() & RXFT, 0);
        assert!(!serial.irq(40_000));

        serial.write(8, (5 << 29) | TXFTIE, 40_000, None).unwrap();
        assert!(!serial.irq(89_999));
        assert!(serial.irq(90_000)); // Last byte moved into the shifter.
        assert_eq!(
            serial.read(0x1c, 90_000).unwrap() & (TXFT | TXFE | TC),
            TXFT | TXFE
        );
    }

    #[test]
    fn eight_times_oversampling_prescaler_and_stop_bits_set_frame_deadlines() {
        let mut serial = Serial::default();
        let rate = Rate::new(64_000_000, 1);
        serial.write(0x2c, 3, 0, None).unwrap(); // Divide kernel clock by six.
        serial.write(0xc, 0x35, 0, None).unwrap(); // USARTDIV=58 in OVER8.
        serial.write(4, 2 << 12, 0, None).unwrap(); // Two stop bits.
        serial.write(0, FIFOEN | (1 << 15) | 13, 0, None).unwrap();
        serial.write(0x28, 0x55, 0, Some(rate)).unwrap();
        serial.write(0x28, 0x5a, 0, Some(rate)).unwrap();
        serial.receive(&[0xa5, 0xaa], 0, rate).unwrap();
        // 29 × 6 × 11 kernel ticks per frame at 64 MHz.
        for (deadline, rx, tx) in [(29_907, 0xa5, 0x55), (59_813, 0xaa, 0x5a)] {
            serial.advance(deadline - 1);
            assert!(serial.take().is_empty());
            assert_eq!(serial.read(0x1c, deadline - 1).unwrap() & (1 << 5), 0);
            assert_ne!(serial.read(0x1c, deadline).unwrap() & (1 << 5), 0);
            assert_eq!(serial.read(0x24, deadline).unwrap(), rx);
            assert_eq!(serial.take(), vec![(deadline, tx)]);
        }
    }

    #[test]
    fn receive_carries_fraction_across_queued_slices() {
        let mut serial = Serial::default();
        let rate = Rate::new(64_000_000, 1);
        serial.write(0xc, 17, 0, None).unwrap();
        serial.write(0, FIFOEN | 5, 0, None).unwrap();
        serial.receive(&[0x90, 60], 0, rate).unwrap();
        serial.receive(&[100, 64], 1_000, rate).unwrap();
        for (time, byte) in [(2_657, 0x90), (5_313, 60), (7_969, 100), (10_625, 64)] {
            assert_eq!(serial.read(0x1c, time - 1).unwrap() & (1 << 5), 0);
            assert_ne!(serial.read(0x1c, time).unwrap() & (1 << 5), 0);
            assert_eq!(serial.read(0x24, time).unwrap(), byte);
        }
    }

    #[test]
    fn transmit_flush_retains_the_active_frames_fraction() {
        let mut serial = Serial::default();
        let rate = Some(Rate::new(64_000_000, 1));
        serial.write(0xc, 17, 0, None).unwrap();
        serial.write(0, FIFOEN | 9, 0, None).unwrap();
        for byte in 1..=3 {
            serial.write(0x28, byte, 0, rate).unwrap();
        }
        serial.write(0x18, 1 << 4, 1_000, None).unwrap();
        serial.write(0x28, 4, 1_000, rate).unwrap();
        serial.advance(5_313);
        assert_eq!(serial.take(), vec![(2_657, 1), (5_313, 4)]);
    }
}
