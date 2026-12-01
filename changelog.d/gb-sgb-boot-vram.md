Category: Fixed

- Game Boy: SGB and SGB2 start with the same post-boot VRAM as the
  DMG (header logo tiles 1-24, the (R) tile 25 and the logo tile
  map), and DMG0 with the logo and its map but no (R). Their VRAM
  was all zeros before.
