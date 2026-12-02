Category: Added
Group: Frontends

- `nes`: `--nes-cpu early|late` and the config key `nes.cpu` pick the
  NES CPU revision: `early` (letterless, RP2A03E or a pre-1990
  RP2A03G; the default) or `late` (a 1990+ RP2A03G or an RP2A03H,
  whose DMC replays a 1-byte sample on the implicit-abort glitch).
  The flag wins over the file; reset and state loads keep it, and
  the flag is refused for games of other machines.
