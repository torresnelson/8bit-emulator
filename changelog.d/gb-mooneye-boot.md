Category: Added
Group: Game Boy and Game Boy Color

- `gb-core`: DMG0, MGB, SGB and SGB2 models (`GameBoy::with_model`)
  with their post-boot CPU registers, DIV and PPU phase. The Mooneye
  runner picks the models from each ROM's suffix and passes the
  DMG0, MGB and SGB `boot_div`, `boot_hwio` and `boot_regs` ROMs.
- `gb-core`: after boot a DMG or MGB reads P1 = `$CF` and NR52 = `$F1`
  (channel 1 left on, silent), passing `boot_hwio-dmgABCmgb`.
