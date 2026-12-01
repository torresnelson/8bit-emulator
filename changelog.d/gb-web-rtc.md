Category: Added
Group: Browser frontend

- Game Boy MBC3 clock in web battery saves: the RAM is followed by
  the 48-byte `.sav` RTC footer, stamped with the wall clock and
  stored again when the page is hidden, so the clock runs on across
  reloads. `EXPORT .SAV` includes it and `IMPORT` accepts a 48- or
  44-byte footer after the RAM; clock carts without RAM save the
  footer alone.
