Category: Added
Group: Game Boy and Game Boy Color

- `gb-core`: `GameBoy::has_rtc`, `rtc_footer` and `load_rtc_footer`
  save and restore the MBC3 clock as the 48-byte `.sav` footer used
  by VBA-M, BGB, mGBA and SameBoy (44-byte variant accepted), and
  advance it by the host time that passed while the game was off.
