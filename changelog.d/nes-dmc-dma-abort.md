Category: Fixed

- NES: a `$4015` write that stops the DMC takes effect 2 or 3 CPU
  cycles later, by parity, instead of at once. A DMC DMA it catches
  before its halt cycle is dropped, and one it catches on the halt
  cycle stops after it, leaving 1 halted cycle. AccuracyCoin's
  `Explicit DMA Abort` passes (was error 2), and its DMA page runs
  from `testdata/` (`fetch-nes-testdata.sh accuracycoin`). Save
  states are now version 4; versions 1 to 3 still load.
