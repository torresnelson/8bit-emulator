Category: Fixed
Group: Game Boy

- Game Boy: clock the internal serial shift from falling edges of the
  system counter (bit 8, bit 3 for the CGB fast clock) instead of a
  divider started by the SC write, so transfers end aligned to reset
  as on hardware; passes Mooneye `boot_sclk_align-dmgABCmgb`.
