Category: Fixed

- Game Boy Color: a DMG cartridge on a CGB, CGB0 or AGB now starts
  with DIV where the boot ROM's header lookup leaves it for every
  licensee and Nintendo title (checksum search, 4th-letter check,
  palette shuffle flags), and a button combination held from
  power-on moves the PPU and DIV one M-cycle later, as counted on
  ISSOtm's `gb-bootroms` disassembly.
