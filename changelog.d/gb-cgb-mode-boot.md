Category: Fixed

- Game Boy Color: a CGB or AGB running a CGB cartridge hands over
  with DIV = `$1E` one M-cycle earlier than before and the PPU in
  VBlank (line 144) instead of on line 0, matching Gambatte's
  hardware-verified `display_startstate/` and `div/` hwtests. A new
  runner (`tests/gambatte.rs`, data from
  `scripts/fetch-gb-testdata.sh gambatte`) checks them.
