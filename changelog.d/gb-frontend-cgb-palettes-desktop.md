Category: Added
Group: Frontends

- `nes`: `--gb-palette <name>` and the config key `gb.palette` run
  DMG-only Game Boy games on a Game Boy Color with the boot ROM's
  compatibility palettes: `cgb` (title checksum) or one of the 12
  button-combination palettes (`cgb-up`, `cgb-up-a`, ...,
  `cgb-right-b`). `dmg` stays the default; Color-aware games and
  other machines are unaffected. A save state from the other mode
  (DMG vs Color) is refused with a message naming the setting.
