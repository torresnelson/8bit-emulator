Category: Added
Group: NES

- `nes-core`: `CpuRevision` and `Nes::set_cpu_revision`. The default
  (`EarlyG`, a pre-1990 RP2A03G) keeps the current behaviour.
  `LateGOrH` models the extra 4-cycle DMC reload DMA of later
  RP2A03G and RP2A03H CPUs: a 1-byte sample's byte fetched on the
  cycle the output unit reloads plays twice. AccuracyCoin's
  "Implicit DMA Abort" then gives `$05` (post-1990 behaviour).
