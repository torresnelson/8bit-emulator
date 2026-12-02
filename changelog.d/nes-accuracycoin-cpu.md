Category: Fixed

- NES: a DMA that halts the 6502 on the dummy read just before an
  `SHA`/`SHS`/`SHX`/`SHY` write drops the `AND` with the address high
  byte plus one from the stored value, so AccuracyCoin's five SH*
  store tests pass (were error 7).
