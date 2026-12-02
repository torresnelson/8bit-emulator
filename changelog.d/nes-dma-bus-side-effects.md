Category: Fixed

- NES: an OAM DMA's `$2004` writes fill the PPU I/O latch like a CPU
  write, so write-only PPU registers read back the last byte copied.
