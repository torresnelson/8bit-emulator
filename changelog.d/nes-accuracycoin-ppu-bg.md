Category: Fixed

- NES: the background pattern shifters shift in 1 (high plane) and 0
  (low plane) and the attribute shifters their 1-bit latches, and the
  background fetches and shifters see a rendering change one dot
  after the sprite logic, so toggling rendering mid-line shows the
  serial inputs. AccuracyCoin "BG Serial In" passes.
- NES: background fetches take 2 dots with an octal latch for the
  low address byte, a second `PPUADDR` write reaches `v` 2 dots
  late, and a `PPUDATA` read strobes the bus 5 dots late. A write
  between a fetch's two dots reads a hybrid address, and a read
  strobe on a fetch's first dot leaves the data byte in the latch.
  AccuracyCoin "ALE + Read" and "Hybrid Addresses" pass. Save
  states are now version 8 (7 and older still load).
