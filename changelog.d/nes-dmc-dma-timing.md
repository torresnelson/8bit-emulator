Category: Fixed

- NES: DMC sample fetches and OAM DMA halt the CPU on its next read
  cycle, inside the instruction, instead of stalling it afterwards
  for a fixed 4 cycles. The halt and dummy cycles repeat the halted
  read (extra `$2007` increments, one extra controller shift), a
  fetch takes 4 cycles after a reload and 3 after a `$4015` start,
  and wins a get cycle over OAM DMA. A `$2007` read on the cycle
  right after another one is ignored, like the busy PPU does.
  blargg's `sprdma_and_dmc_dma` passes 2 / 2 (was 0 / 2) and
  `dmc_dma_during_read4` 5 / 5 (was 2 / 5). Save states are now
  version 3; versions 1 and 2 still load.
