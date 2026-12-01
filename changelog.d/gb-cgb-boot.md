Category: Added
Group: Game Boy Color

- `gb-core`: the Mooneye runner also runs the `misc/` ROMs (CGB and
  AGB boot state) and guards the passing ones.
- `gb-core`: a CGB running a DMG cartridge reads SC = `$7E` (no fast
  clock outside CGB mode), NR52 = `$F1` (channel 1 left on, silent),
  VBK = `$FE`, BCPS/OCPS = `$C8`/`$D0` and the undocumented registers
  `$FF72-$FF75`, passing `boot_hwio-C` and `bits/unused_hwio-C`.
- Save states: layout version 2 stores `$FF72-$FF75`; version 1
  states still load.
- `gb-core`: `Model::Cgb0` (CGB revision 0 boot ROM). A CGB or CGB0
  running a DMG cartridge starts with the fitted DIV phase of its
  boot ROM and the licensee-based `B` and `HL`, passing
  `boot_div-cgbABCDE`, `boot_div-cgb0` and (AGB) `boot_div-A`.
