//! blargg's `ppu_open_bus` runner: which bits of each PPU register read
//! back the I/O latch, which bits a read refreshes, and the latch's
//! decay to 0 within a second.
//!
//! Data (not committed, see README): `ppu_open_bus/ppu_open_bus.nes`
//! from christopherpow/nes-test-roms in `testdata/ppu_open_bus/` at the
//! workspace root (`scripts/fetch-nes-testdata.sh ppu_open_bus`). When
//! the folder is missing the test prints a skip message and passes,
//! unless `REQUIRE_TESTDATA=1`.
//!
//! The ROM reports through PRG RAM like `mmc3_test_2` (see
//! `blargg/mod.rs`).

mod blargg;

use blargg::run_suite;

#[test]
fn ppu_open_bus() {
    run_suite("ppu_open_bus", "ppu_open_bus", &[("ppu_open_bus", None)]);
}
