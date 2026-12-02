Category: Added
Group: Frontends

- `nes`: `--nes-cpu early|late` and the config key `nes.cpu` pick the
  NES CPU revision: `early` (letterless, RP2A03E or a pre-1990
  RP2A03G; the default) or `late` (a 1990+ RP2A03G or an RP2A03H,
  whose DMC replays a 1-byte sample on the implicit-abort glitch).
  The flag wins over the file; reset and state loads keep it, and
  the flag is refused for games of other machines.
- Browser: `2A03 CPU` in the STATE menu picks the same revision
  (`EARLY` or `LATE`), kept in localStorage, used by every NES load
  and applied to a running NES game at once;
  `nes_set_cpu_revision` and `nes_cpu_revision` in the `nes-web` C
  ABI.
