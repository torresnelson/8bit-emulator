Category: Fixed

- NES: `PPUDATA` palette reads apply greyscale mode (low 4 bits
  read 0), like the picture; AccuracyCoin "Palette RAM Quirks"
  passes.
- NES: each bit of the PPU's I/O latch decays to 0 when nothing
  drives it for more than 3 frames, and register reads refresh only
  the bits they drive; blargg's `ppu_open_bus` (now fetched and run)
  and AccuracyCoin "PPU Register Open Bus" pass. Save states move to
  version 9; older ones still load.
