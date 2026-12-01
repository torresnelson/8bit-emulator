Category: Added
Group: Browser frontend

- Game Boy and Game Boy Color battery saves on the web page: the
  cartridge RAM of battery carts is kept in IndexedDB per ROM like
  GBA saves, survives a `GB (DMG) GAMES` restart and a reload, and
  works with `EXPORT .SAV`/`IMPORT`. The MBC3 clock is not saved.
