Category: Fixed
Group: Game Boy Advance

- A GBA save state taken right after a BIOS call (CPU pipeline empty)
  now loads back byte for byte: the pipeline words were dropped on
  load, so saving again before the next instruction gave a different
  state.
