/// Behavior differences between CHIP-8 interpreters.
///
/// `Default` is the original COSMAC VIP interpreter, matching what the
/// Timendus chip8-test-suite quirks test expects for the "CHIP-8" platform.
/// Many games written for CHIP-48 / SUPER-CHIP expect [`Quirks::superchip`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quirks {
    /// `8XY1`, `8XY2`, `8XY3` reset VF to 0 (VIP: on).
    pub vf_reset: bool,
    /// `FX55` / `FX65` leave I incremented by X + 1 (VIP: on).
    pub memory_increment_i: bool,
    /// `8XY6` / `8XYE` shift VY into VX; when off, VX is shifted in place
    /// and VY is ignored (VIP: on).
    pub shift_uses_vy: bool,
    /// `BNNN` behaves as `BXNN`, jumping to XNN + VX instead of
    /// NNN + V0 (VIP: off).
    pub jump_uses_vx: bool,
    /// Sprites are clipped at the screen edges instead of wrapping around.
    /// The start coordinate always wraps (VIP: on).
    pub clip_sprites: bool,
    /// `DXYN` waits for the next 60 Hz timer tick before execution
    /// continues, limiting drawing to one sprite per frame (VIP: on).
    pub display_wait: bool,
}

impl Quirks {
    /// Original COSMAC VIP interpreter.
    pub const fn cosmac_vip() -> Self {
        Self {
            vf_reset: true,
            memory_increment_i: true,
            shift_uses_vy: true,
            jump_uses_vx: false,
            clip_sprites: true,
            display_wait: true,
        }
    }

    /// CHIP-48 / SUPER-CHIP style behavior (low-resolution mode only).
    pub const fn superchip() -> Self {
        Self {
            vf_reset: false,
            memory_increment_i: false,
            shift_uses_vy: false,
            jump_uses_vx: true,
            clip_sprites: true,
            display_wait: false,
        }
    }
}

impl Default for Quirks {
    fn default() -> Self {
        Self::cosmac_vip()
    }
}
