//! Keypad button bits, as passed to [`crate::Bus::set_keys`] (1 means
//! pressed) and stored inverted in KEYINPUT (`0x04000130`, 0 means
//! pressed). KEYCNT (`0x04000132`) uses the same bits for its mask
//! (GBATEK "GBA Keypad Input").

/// Button A.
pub const A: u16 = 1 << 0;
/// Button B.
pub const B: u16 = 1 << 1;
/// Select.
pub const SELECT: u16 = 1 << 2;
/// Start.
pub const START: u16 = 1 << 3;
/// D-pad right.
pub const RIGHT: u16 = 1 << 4;
/// D-pad left.
pub const LEFT: u16 = 1 << 5;
/// D-pad up.
pub const UP: u16 = 1 << 6;
/// D-pad down.
pub const DOWN: u16 = 1 << 7;
/// Shoulder button R.
pub const R: u16 = 1 << 8;
/// Shoulder button L.
pub const L: u16 = 1 << 9;
/// All ten buttons.
pub const ALL: u16 = 0x03FF;

/// KEYCNT bit 14: raise the keypad interrupt.
pub const KEYCNT_IRQ: u16 = 1 << 14;
/// KEYCNT bit 15: condition is logical AND (all selected buttons)
/// instead of OR (any selected button).
pub const KEYCNT_AND: u16 = 1 << 15;

/// Whether KEYCNT `keycnt` requests an interrupt with `pressed` buttons
/// held (1 = pressed).
pub fn keycnt_match(keycnt: u16, pressed: u16) -> bool {
    if keycnt & KEYCNT_IRQ == 0 {
        return false;
    }
    let sel = keycnt & ALL;
    if keycnt & KEYCNT_AND != 0 {
        sel != 0 && pressed & sel == sel
    } else {
        pressed & sel != 0
    }
}
