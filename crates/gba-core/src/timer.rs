//! Timers 0-3 (`0x04000100-0x0400010F`, GBATEK "GBA Timers").
//!
//! TMxCNT_L writes set the reload value and reads return the counter;
//! TMxCNT_H holds the prescaler (bits 0-1: 1, 64, 256, 1024 cycles),
//! count-up/cascade (bit 2, ignored on timer 0), IRQ enable (bit 6)
//! and start (bit 7). Starting a timer latches the reload value into the
//! counter. The prescaler runs per timer from its start; the hardware's
//! one or two cycle start delay is not modelled.

/// TMxCNT_H bit 2: count overflows of the previous timer.
pub const CASCADE: u16 = 1 << 2;
/// TMxCNT_H bit 6: interrupt on overflow.
pub const IRQ: u16 = 1 << 6;
/// TMxCNT_H bit 7: timer running.
pub const ENABLE: u16 = 1 << 7;

const PRESCALE_SHIFT: [u32; 4] = [0, 6, 8, 10];

/// One timer's registers and internal state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Timer {
    /// Reload value (TMxCNT_L as written).
    pub reload: u16,
    /// Current counter (TMxCNT_L as read).
    pub counter: u16,
    /// TMxCNT_H (bits 0-2, 6, 7).
    pub control: u16,
    /// Cycles accumulated towards the next prescaled tick.
    pub prescale_acc: u32,
}

impl Timer {
    fn enabled(&self) -> bool {
        self.control & ENABLE != 0
    }

    /// Adds `ticks` counter increments; returns how many times the
    /// counter overflowed (and reloaded).
    fn advance(&mut self, ticks: u64) -> u32 {
        if ticks == 0 {
            return 0;
        }
        let to_overflow = 0x1_0000 - u64::from(self.counter);
        if ticks < to_overflow {
            self.counter = (u64::from(self.counter) + ticks) as u16;
            return 0;
        }
        let rest = ticks - to_overflow;
        let period = 0x1_0000 - u64::from(self.reload);
        self.counter = (u64::from(self.reload) + rest % period) as u16;
        u32::try_from(1 + rest / period).unwrap_or(u32::MAX)
    }
}

/// The four timers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Timers {
    /// Timers 0-3.
    pub timers: [Timer; 4],
}

impl Timers {
    /// Reads the halfword I/O register at `offset` (`0x100-0x10E`).
    pub fn read16(&self, offset: u32) -> u16 {
        let t = &self.timers[((offset >> 2) & 3) as usize];
        if offset & 2 == 0 {
            t.counter
        } else {
            t.control
        }
    }

    /// Writes the bits of `value` selected by `mask` to the halfword
    /// register at `offset` (`0x100-0x10E`).
    pub fn write16(&mut self, offset: u32, value: u16, mask: u16) {
        let t = &mut self.timers[((offset >> 2) & 3) as usize];
        if offset & 2 == 0 {
            t.reload = (t.reload & !mask) | (value & mask);
        } else {
            let was_enabled = t.enabled();
            t.control = ((t.control & !mask) | (value & mask)) & 0x00C7;
            if !was_enabled && t.enabled() {
                t.counter = t.reload;
                t.prescale_acc = 0;
            }
        }
    }

    /// CPU cycles until the first running timer that counts the clock
    /// (not cascaded) overflows; `None` when there is none.
    pub fn cycles_to_overflow(&self) -> Option<u32> {
        self.timers
            .iter()
            .enumerate()
            .filter(|(n, t)| t.enabled() && !(*n > 0 && t.control & CASCADE != 0))
            .map(|(_, t)| {
                let shift = PRESCALE_SHIFT[usize::from(t.control & 3)];
                let ticks = 0x1_0000 - u64::from(t.counter);
                let cycles = (ticks << shift).saturating_sub(u64::from(t.prescale_acc));
                u32::try_from(cycles.max(1)).unwrap_or(u32::MAX)
            })
            .min()
    }

    /// Runs the timers for `cycles` CPU cycles. Returns, per timer, how
    /// many times it overflowed (the sound FIFOs consume one sample per
    /// timer 0/1 overflow). Interrupts are raised by the caller.
    pub fn step(&mut self, cycles: u32) -> [u32; 4] {
        let mut overflows = [0; 4];
        let mut prev = 0u32;
        for (n, t) in self.timers.iter_mut().enumerate() {
            if !t.enabled() {
                prev = 0;
                continue;
            }
            let ticks = if n > 0 && t.control & CASCADE != 0 {
                u64::from(prev)
            } else {
                let shift = PRESCALE_SHIFT[usize::from(t.control & 3)];
                let acc = u64::from(t.prescale_acc) + u64::from(cycles);
                t.prescale_acc = (acc & ((1 << shift) - 1)) as u32;
                acc >> shift
            };
            prev = t.advance(ticks);
            overflows[n] = prev;
        }
        overflows
    }
}
