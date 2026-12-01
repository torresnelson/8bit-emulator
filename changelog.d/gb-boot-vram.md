Category: Fixed

- Game Boy: DMG and MGB start with the VRAM their boot ROM leaves:
  the cartridge's header logo in tiles 1-24, the (R) tile 25 and the
  logo tile map at `$9904-$992F`. VRAM was all zeros before.
