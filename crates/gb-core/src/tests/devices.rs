//! Timer, joypad, serial and sound register storage.

use alloc::vec::Vec;

use crate::*;

// ---- Timer ----

/// TAC = enabled, 16 T-cycles per tick (bit 3).
const TAC_FAST: u8 = 0x05;

#[test]
fn div_is_upper_byte_of_counter() {
    let mut t = Timer::new(0x00FC);
    assert_eq!(t.read(0xFF04), 0x00);
    t.tick_mcycle();
    assert_eq!(t.read(0xFF04), 0x01);
    t.write(0xFF04, 0x77);
    assert_eq!(t.counter(), 0);
}

#[test]
fn tima_counts_at_selected_rate() {
    for (tac, period) in [(0x04, 1024u32), (0x05, 16), (0x06, 64), (0x07, 256)] {
        let mut t = Timer::new(0);
        t.write(0xFF07, tac);
        for _ in 0..period / 4 * 3 {
            t.tick_mcycle();
        }
        assert_eq!(t.tima(), 3, "TAC {tac:02X}");
    }
    let mut t = Timer::new(0);
    t.write(0xFF07, 0x01);
    for _ in 0..100 {
        t.tick_mcycle();
    }
    assert_eq!(t.tima(), 0, "disabled");
}

#[test]
fn tima_overflow_reads_zero_for_one_cycle_then_reloads() {
    let mut t = Timer::new(0);
    t.write(0xFF06, 0xAB);
    t.write(0xFF05, 0xFF);
    t.write(0xFF07, TAC_FAST);
    // 4 M-cycles to the falling edge of bit 3.
    for _ in 0..3 {
        assert!(!t.tick_mcycle());
    }
    assert!(!t.tick_mcycle());
    assert_eq!(t.tima(), 0x00, "delay cycle reads $00");
    assert!(t.tick_mcycle(), "interrupt one M-cycle later");
    assert_eq!(t.tima(), 0xAB);
}

fn overflowed_timer() -> Timer {
    let mut t = Timer::new(0);
    t.write(0xFF06, 0xAB);
    t.write(0xFF05, 0xFF);
    t.write(0xFF07, TAC_FAST);
    for _ in 0..4 {
        t.tick_mcycle();
    }
    assert_eq!(t.tima(), 0);
    t
}

#[test]
fn tima_write_in_delay_cycle_cancels_reload() {
    let mut t = overflowed_timer();
    t.write(0xFF05, 0x42);
    assert!(!t.tick_mcycle());
    assert_eq!(t.tima(), 0x42);
}

#[test]
fn reload_cycle_ignores_tima_write_and_forwards_tma() {
    let mut t = overflowed_timer();
    assert!(t.tick_mcycle());
    t.write(0xFF05, 0x42);
    assert_eq!(t.tima(), 0xAB, "TIMA write ignored while reloading");
    t.write(0xFF06, 0x99);
    assert_eq!(t.tima(), 0x99, "TMA write lands in TIMA too");
}

#[test]
fn div_write_on_high_bit_increments_tima() {
    let mut t = Timer::new(0x0008);
    t.write(0xFF07, TAC_FAST);
    t.write(0xFF04, 0);
    assert_eq!(t.tima(), 1, "bit 3 fell");
    let mut t = Timer::new(0x0000);
    t.write(0xFF07, TAC_FAST);
    t.write(0xFF04, 0);
    assert_eq!(t.tima(), 0);
}

#[test]
fn tac_disable_on_high_bit_increments_tima() {
    let mut t = Timer::new(0x0008);
    t.write(0xFF07, TAC_FAST);
    t.write(0xFF07, 0x01);
    assert_eq!(t.tima(), 1);
    assert_eq!(t.read(0xFF07), 0xF9);
}

// ---- Joypad ----

#[test]
fn joypad_reads_selected_lines_active_low() {
    let mut j = Joypad::new();
    j.set_buttons(buttons::A | buttons::DOWN);
    assert_eq!(j.read(), 0xFF, "nothing selected");
    j.write(0x20);
    assert_eq!(j.read(), 0xE7, "d-pad: DOWN low");
    j.write(0x10);
    assert_eq!(j.read(), 0xDE, "buttons: A low");
    j.write(0x00);
    assert_eq!(j.read(), 0xC6);
}

#[test]
fn joypad_interrupt_on_selected_press_only() {
    let mut j = Joypad::new();
    j.write(0x20);
    assert!(!j.set_buttons(buttons::START), "buttons not selected");
    assert!(j.set_buttons(buttons::START | buttons::LEFT));
    assert!(!j.set_buttons(buttons::START | buttons::LEFT), "no edge");
    assert!(!j.set_buttons(0), "release is not an interrupt");
    // Selecting a group with a held button pulls a line low.
    j.set_buttons(buttons::START);
    assert!(j.write(0x10));
}

// ---- Serial ----

#[test]
fn serial_internal_transfer_captures_byte_and_interrupts() {
    let mut s = Serial::new(false);
    s.write(0xFF01, b'O');
    s.write(0xFF02, 0x81);
    assert_eq!(s.read(0xFF02), 0xFF);
    let mut cycles = 0;
    while !s.tick_mcycle() {
        cycles += 1;
        assert!(cycles < 2000);
    }
    assert_eq!(cycles + 1, 8 * 512 / 4);
    assert_eq!(s.read(0xFF01), 0xFF, "nothing connected shifts in 1s");
    assert_eq!(s.read(0xFF02), 0x7F);
    assert_eq!(s.output(), b"O");
    let mut out = Vec::new();
    s.take_output(&mut out);
    assert_eq!(out, b"O");
    assert!(s.output().is_empty());
}

#[test]
fn serial_external_clock_never_finishes() {
    let mut s = Serial::new(false);
    s.write(0xFF02, 0x80);
    for _ in 0..10_000 {
        assert!(!s.tick_mcycle());
    }
    assert!(s.output().is_empty());
}

#[test]
fn serial_cgb_fast_clock() {
    let mut s = Serial::new(true);
    s.write(0xFF02, 0x83);
    assert_eq!(s.read(0xFF02), 0xFF);
    let mut cycles = 1;
    while !s.tick_mcycle() {
        cycles += 1;
    }
    assert_eq!(cycles, 8 * 16 / 4);
}

// ---- Sound registers ----

#[test]
fn apu_registers_read_back_with_masks() {
    let mut a = ApuRegs::new();
    a.write(0xFF11, 0x00);
    assert_eq!(a.read(0xFF11), 0x3F, "length bits write-only");
    a.write(0xFF13, 0x12);
    assert_eq!(a.read(0xFF13), 0xFF);
    a.write(0xFF24, 0x55);
    assert_eq!(a.read(0xFF24), 0x55);
    a.write(0xFF30, 0x9C);
    assert_eq!(a.read(0xFF30), 0x9C);
    assert_eq!(a.read(0xFF27), 0xFF);
    assert_eq!(a.read(0xFF26), 0xF0);
}

#[test]
fn apu_power_off_clears_and_locks_registers() {
    let mut a = ApuRegs::new();
    a.write(0xFF24, 0x55);
    a.write(0xFF26, 0x00);
    assert_eq!(a.read(0xFF26), 0x70);
    assert_eq!(a.read(0xFF24), 0x00);
    a.write(0xFF24, 0x33);
    assert_eq!(a.read(0xFF24), 0x00, "ignored while off");
    a.write(0xFF31, 0x11);
    assert_eq!(a.read(0xFF31), 0x11, "wave RAM still writable");
    a.write(0xFF26, 0x80);
    a.write(0xFF24, 0x33);
    assert_eq!(a.read(0xFF24), 0x33);
}
