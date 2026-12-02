Category: Fixed

- NES: a DMA that halts the 6502 on the dummy read just before an
  `SHA`/`SHS`/`SHX`/`SHY` write drops the `AND` with the address high
  byte plus one from the stored value, so AccuracyCoin's five SH*
  store tests pass (were error 7).
- NES: a taken branch polls interrupts only before its second cycle
  and, across a page, before its fixup cycle, so an IRQ raised
  during DMA cycles halting its third cycle waits for the next
  instruction and a request seen by the first poll is kept.
  AccuracyCoin's "Interrupt flag latency" passes (was error A).
