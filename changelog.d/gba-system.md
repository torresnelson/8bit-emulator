Category: Added
Group: Game Boy Advance

- `gba-core`: `Gba`, the whole handheld (no frontend yet). The
  ARM7TDMI runs with WAITCNT waitstates, the PPU, timers, DMA and
  APU follow it, the save chip comes from `gba-save` (EEPROM sized
  by its first DMA request), and games boot without a BIOS image:
  BIOS calls are emulated (memory copies, decompressors, math,
  affine setup, `IntrWait`, resets). A real BIOS image also works.
- `Gba` save states (tag `GBA`), battery `.sav` access with a dirty
  flag, and the `gba-apu`/`gba-ppu` snapshots they use.
- `scripts/fetch-gba-testdata.sh` and runners for jsmolka's
  gba-tests (arm, thumb, memory, bios, nes and save ROMs pass) plus
  a smoke run of games found in the gitignored `roms/gba/`.
- `arm7tdmi::Bus::store16`/`store32` see the unaligned address of a
  store, so 8-bit SRAM stores pick the right byte lane.
