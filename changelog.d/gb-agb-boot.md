Category: Added
Group: Game Boy Color

- `gb-core`: `Model::Agb`, a Game Boy Advance running Game Boy
  software. It runs as a CGB; its boot ROM ends with one extra
  `INC B`, so B is one more than on a CGB, F holds that increment's
  flags, and DIV and the PPU are one M-cycle further along. The
  Mooneye runner runs `-A` ROMs on it (`misc/boot_regs-A`).
