Category: Added
Group: NES

- `nes-core`: the AccuracyCoin runner moves to
  `tests/accuracycoin.rs` and drives all 22 menu pages, one
  `accuracycoin_*` test each. Every result byte is pinned: 127 of
  152 tests pass and 25 known failures (unofficial SH* stores, the
  branch interrupt poll, PPU open bus decay, greyscale palette
  reads and the sprite and background evaluation pages) are kept
  with their error codes for follow-up fixes.
