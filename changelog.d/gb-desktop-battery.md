Category: Added
Group: Frontends

- Game Boy and Game Boy Color battery saves in the desktop `nes`
  binary: carts whose header names a battery read `<rom>.sav` at
  start and write it back atomically at most once a second while
  the game changes it, and on exit, as for the GBA. The MBC3 clock
  is not saved yet.
