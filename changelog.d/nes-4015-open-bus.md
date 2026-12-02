Category: Fixed

- NES: a CPU read of `$4015` drives only the 2A03's internal data
  bus and leaves the external open bus alone; bit 5 of the status
  comes from the internal bus, which a DMC DMA conflicting with
  `$4015` does not change. AccuracyCoin's "Open Bus" and "Internal
  Data Bus" pass. Save states move to version 6 (1 to 5 still load).
