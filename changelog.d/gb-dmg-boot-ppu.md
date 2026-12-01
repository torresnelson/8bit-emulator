Category: Fixed

- Game Boy: the DMG and MGB boot ROMs now hand over with the PPU in
  VBlank on line 153 (LY already 0) instead of on line 0, so STAT
  reads `$85` then `$84` right after boot as on hardware (Gambatte
  `display_startstate/stat_{1,2}_dmg08`).
