Category: Fixed

- NES: a 1-byte DMC sample that does not loop and ends on the APU
  cycle before the output unit empties the buffer still starts the
  reload DMA, which is aborted after its halt cycle (or dropped when
  that cycle is a CPU write). AccuracyCoin's `Implicit DMA Abort`
  passes as a pre-1990 CPU (`$09`, was error 2); the extra reload
  DMA of later RP2A03G and RP2A03H CPUs is not modelled.
