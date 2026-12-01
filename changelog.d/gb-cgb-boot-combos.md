Category: Added
Group: Game Boy and Game Boy Color

- `gb-core`: `GameBoy::with_model_and_boot_buttons` and
  `GbBus::with_model_and_boot_buttons` boot with buttons held, so a
  CGB, CGB0 or AGB applies the boot ROM's 12 button-combination
  palettes (a direction alone or with A or B) to any DMG-only
  cartridge instead of the title-checksum choice. Save states keep
  the palettes and a reset holds the same buttons. Frontends do not
  expose it yet.
