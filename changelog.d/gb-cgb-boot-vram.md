Category: Fixed

- Game Boy Color: CGB, CGB0 and AGB start with the VRAM their boot
  ROM leaves: the header logo in bank 0 tiles 1-24 and the (R) tile
  25, in CGB and compatibility mode. Compatibility mode also gets the
  DMG logo map for the Nintendo titles with compatibility ID `$43`
  or `$58`. VRAM was all zeros before.
