Category: Fixed

- Game Boy: with LCDC bit 0 clear, the blank background and window
  draw color 0 through BGP and, on a CGB running a DMG game, through
  the boot ROM's BG palette 0 instead of the DMG green shade
  (dmg-acid2 lines 8-15). Such a CGB also starts on a white frame.
