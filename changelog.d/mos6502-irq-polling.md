Category: Fixed

- NES: the 6502 samples IRQ and NMI after every bus access and
  polls them on an instruction's second-to-last cycle, so `CLI`,
  `SEI` and `PLP` unmask one instruction late, `RTI` at once, a
  taken branch delays a late interrupt, an NMI can take over `BRK`
  or an IRQ, and a handler's first instruction always runs; an IRQ
  raised during OAM DMA waits for the next instruction's poll and
  the DMA alignment cycle has the right parity. blargg's
  `cpu_interrupts_v2` passes 5 / 5 (was 0 / 5).
- NES: NMI follows the PPU's vblank-and-enable level as an edge, a
  `$2002` read one dot before vblank suppresses the flag and the
  NMI, and PPU writes land one dot later than reads, so blargg's
  `ppu_vbl_nmi` passes 10 / 10 (was 3 / 10). Save states are now
  version 2; version 1 states still load.
