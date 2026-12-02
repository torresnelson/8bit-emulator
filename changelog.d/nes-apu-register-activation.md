Category: Fixed

- NES: an OAM DMA write to `$2004` drives the copied byte onto the
  data bus, so AccuracyCoin's "APU Register Activation" passes
  (OAM DMA from page `$50` while the CPU is halted on `$4001`).
