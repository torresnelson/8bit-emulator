//! Timer, joypad and serial.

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

/// Clocks `s` one M-cycle from `counter` (advancing it by 4 T-cycles).
fn serial_tick(s: &mut Serial, counter: &mut u16) -> bool {
    let before = *counter;
    *counter = counter.wrapping_add(4);
    s.clock(before, *counter)
}

#[test]
fn serial_internal_transfer_captures_byte_and_interrupts() {
    let mut s = Serial::new(false);
    let mut counter = 0u16;
    s.write(0xFF01, b'O');
    s.write(0xFF02, 0x81);
    assert_eq!(s.read(0xFF02), 0xFF);
    let mut cycles = 0;
    while !serial_tick(&mut s, &mut counter) {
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
fn serial_clock_aligns_to_counter_not_sc_write() {
    // Started 4 T-cycles before counter bit 8 falls, the first bit
    // shifts at once and the transfer ends after 7 more 512-cycle
    // periods, not 8 periods after the SC write.
    let mut s = Serial::new(false);
    let mut counter = 0x01FCu16;
    s.write(0xFF02, 0x81);
    let mut cycles = 1;
    while !serial_tick(&mut s, &mut counter) {
        cycles += 1;
        assert!(cycles < 2000);
    }
    assert_eq!(cycles, 1 + 7 * 512 / 4);
    assert_eq!(counter, 0x0200 + 7 * 512);
}

#[test]
fn serial_div_reset_can_clock_a_bit() {
    let mut s = Serial::new(false);
    s.write(0xFF02, 0x81);
    // A DIV write while bit 8 is set is a falling edge.
    for _ in 0..7 {
        assert!(!s.clock(0x0100, 0));
    }
    assert!(s.clock(0x0100, 0));
    assert!(!s.clock(0x0000, 0), "no edge while bit 8 is low");
}

#[test]
fn serial_external_clock_never_finishes() {
    let mut s = Serial::new(false);
    let mut counter = 0u16;
    s.write(0xFF02, 0x80);
    for _ in 0..10_000 {
        assert!(!serial_tick(&mut s, &mut counter));
    }
    assert!(s.output().is_empty());
}

#[test]
fn serial_cgb_fast_clock() {
    let mut s = Serial::new(true);
    let mut counter = 0u16;
    s.write(0xFF02, 0x83);
    assert_eq!(s.read(0xFF02), 0xFF);
    let mut cycles = 1;
    while !serial_tick(&mut s, &mut counter) {
        cycles += 1;
    }
    assert_eq!(cycles, 8 * 16 / 4);
}
