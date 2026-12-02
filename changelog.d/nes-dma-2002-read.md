Category: Fixed

- NES: a `$4015` read drops the frame IRQ output at once but clears
  the frame IRQ flag only when the next get cycle starts, so a read
  right after one on a get cycle still sees it set. AccuracyCoin's
  "DMA + $2002 Read" now passes (its `SLO $4015,X` parity sync puts
  the DMC enable on a get cycle, and the DMA's halt and dummy reads
  of `$2002` clear vblank before the CPU's read).
