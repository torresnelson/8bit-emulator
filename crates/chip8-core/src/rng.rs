/// Marsaglia xorshift32 PRNG used by `CXNN`.
///
/// Not cryptographic, just small, fast and deterministic for a given seed,
/// which keeps tests and replays reproducible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XorShift32 {
    state: u32,
}

impl XorShift32 {
    /// Seed used by `Default` and as a replacement for a zero seed, since
    /// xorshift gets stuck at zero.
    pub const DEFAULT_SEED: u32 = 0x2545_F491;

    pub const fn new(seed: u32) -> Self {
        Self {
            state: if seed == 0 { Self::DEFAULT_SEED } else { seed },
        }
    }

    pub fn next_u32(&mut self) -> u32 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        x
    }

    /// Returns the high byte of the next output, which has better
    /// statistical quality than the low byte.
    pub fn next_u8(&mut self) -> u8 {
        (self.next_u32() >> 24) as u8
    }
}

impl Default for XorShift32 {
    fn default() -> Self {
        Self::new(Self::DEFAULT_SEED)
    }
}
