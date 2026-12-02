Category: Fixed

- Game Boy Color: a DMG cartridge on a CGB, CGB0 or AGB now starts
  with the PPU where the boot ROM leaves it (line 148 in VBlank for
  most titles) instead of at power-on. The position, and DIV with it,
  follows the palette triplet and the logo tilemap rewrite, counted
  on ISSOtm's `gb-bootroms` disassembly and phased by the
  hardware-verified DIV values.
