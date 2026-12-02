Category: Fixed

- NES: a DMA read while the CPU is halted on a `$4000-$401F` read
  also reads the 2A03 register `$4000 | (addr & $1F)`: `$xx15`
  clears the frame IRQ flag but leaves the sample byte on the bus,
  and `$xx16`/`$xx17` clock the pad, whose bits 0-4 replace the
  sample's. Otherwise DMA reads of `$4000-$401F` see open bus.
  AccuracyCoin's `DMC DMA Bus Conflicts` passes (was error 2).
