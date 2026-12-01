Category: Added
Group: Frontends

- The desktop `nes` binary keeps the Game Boy MBC3 real-time clock
  in `<rom>.sav`: the standard 48-byte RTC footer after the battery
  RAM (the footer alone for RAM-less type `$0F`), written with every
  save and always on exit, and advanced by the time the emulator was
  closed when the game starts. 44-byte footers load too.
