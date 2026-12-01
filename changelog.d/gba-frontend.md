Category: Added
Group: Frontends

- Game Boy Advance in the desktop `nes` binary: `.gba` files run at
  240x160 (4x window) and 59.7275 Hz with sound, L/R on `Q`/`E` and
  the gamepad shoulders, save states and the `F3` slot menu, and an
  optional `--bios <path>` for a real BIOS image. The battery save
  is read from `<rom>.sav` at start and written back atomically at
  most once a second while the game changes it, and on exit.
- Game Boy Advance in the browser: `.gba` in LOAD ROM and drop, a
  3:2 screen with L/R buttons, save state slots, and battery saves
  kept in IndexedDB per ROM (restored before the first frame,
  stored a second after the game writes), `EXPORT .SAV` in the
  STATE menu and `.sav` import through IMPORT or a drop.
