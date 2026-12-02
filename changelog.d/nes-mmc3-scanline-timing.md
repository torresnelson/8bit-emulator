Category: Fixed

- NES: the CPU polls the IRQ line on an instruction's penultimate
  cycle, sampled one PPU dot into the cycle, instead of after the
  whole instruction, so blargg's `mmc3_test_2/4-scanline_timing`
  now passes (all six `mmc3_test_2` ROMs pass).
