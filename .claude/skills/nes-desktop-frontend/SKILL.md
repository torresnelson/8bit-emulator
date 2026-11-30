---
name: nes-desktop-frontend
description: >
  Change the desktop NES frontend (`crates/nes-frontend`, binary `nes`):
  the minifb window and pacing loop, keyboard mapping and its config file,
  gilrs gamepads, and cpal audio with dynamic rate control. Use when adding
  controls, hotkeys, CLI flags, display or audio behavior to the `nes`
  binary, or debugging lag, crackle, stutter or unresponsive input there.
metadata:
  version: "0.1"
argument-hint: "[feature or symptom]"
---

# Desktop NES Frontend

`crates/nes-frontend` is a thin shell around `nes_core::Nes`. Keep logic
that can be tested out of the window loop: put it in pure functions next
to the existing ones and unit test them.

## 1. Map Of The Crate

| File | Owns | Key items |
|------|------|-----------|
| `src/main.rs` | args, window, main loop, scaling | `parse_args`, `Options`, `window_scale`, `scale_frame`, `TARGET_HEIGHT`, `MAX_FRAME_TIME` |
| `src/system.rs` | the machine behind the window | `System` trait, `pad` (12-button superset), `Kind::from_path`, `load`, `NesSystem`, `GbSystem`, `SnesSystem`, `gb_buttons`, `snes_buttons` |
| `src/input.rs` | keyboard map, config file, gamepads | `Controls::{from_config, keyboard_mask, describe}`, `load_controls`, `default_config_path`, `parse_key`, `RESET_KEY`, `FaceLayout`, `pad_mask`, `stick_to_dpad`, `button_to_pad`, `is_player_pad`, `reconcile`, `Gamepads::{poll, mask}` |
| `src/audio.rs` | cpal output stream | `Audio::{open, sample_rate, push}`, `rate_adjustment`, `TARGET_LATENCY` 60 ms, `MAX_LATENCY` 250 ms, `MAX_RATE_ADJUST` 0.5% |

Dependencies (justified in README "Dependencies"): `minifb` window,
`cpal` audio (ALSA on Linux), `gilrs` gamepads (udev on Linux). Do not add
more without a reason; prefer extending these.

## 2. The Main Loop Contract

The loop drives a `Box<dyn System>` picked by `Kind::from_path` (ROM
extension: `.nes`, `.gb`, `.gbc`, `.sfc`/`.smc`) and built by
`system::load`. The window is the machine's `screen_size()` times
`window_scale(height)` (NES 3x, SNES 3x, Game Boy 5x). Per window update,
in this order:

1. `pads.poll()`; for each port OR the keyboard mask and the pad mask
   (`FaceLayout::for_buttons(machine.buttons())`) and call
   `machine.set_buttons(port, mask)` (a `system::pad` mask). `F5`
   (`RESET_KEY`) calls `machine.reset()`.
2. Add wall-clock time (capped at `MAX_FRAME_TIME`, 100 ms) to the budget;
   run `machine.run_frame()` while the budget holds a frame period
   (1 / `machine.frame_rate()`, NES NTSC 39375000 / 655171 Hz). Emulation
   speed comes from this budget, never from the window refresh rate.
3. `machine.take_audio(&mut samples)`, then
   `machine.set_audio_sample_rate(audio.push(&samples))`: `push` returns
   the adjusted rate that keeps the queue near `TARGET_LATENCY`.
4. `machine.frame_rgb` (`0x00RRGGBB`), `scale_frame` into the window
   buffer, `update_with_buffer`.

Machines: `NesSystem`, `GbSystem` (gb-core, `.gb`/`.gbc`) and
`SnesSystem` (snes-core, `.sfc`/`.smc`; its height can switch between
224 and 239, so the loop reads `screen_size()` every frame and minifb
stretches the buffer to the window). Adding a machine: implement
`System` for a small wrapper over the core in `system.rs` (picture as
RGB, buttons from `pad`: the low byte is A, B, Select, Start, Up, Down,
Left, Right, then X, Y, L, R, mapped to the core's own bit order like
`gb_buttons`/`snes_buttons`; `buttons()` returns the bits the machine
reads), add a `Kind` and its arm in `load`, add the core dependency, and
test it with a tiny ROM built in code like `snes_system_runs_frames`.

Without an audio device the rate is set to 0 (no mixing) and the binary
prints one warning. `--mute` skips opening the device.

## 3. Input Rules

- Defaults: player 1 arrows, X = A, Z = B, Enter = Start, RightShift or
  Backspace = Select, F = X, V = Y, Q = L, E = R; player 2 WASD, K = A,
  J = B, Space = Start, LeftShift = Select, I = X, U = Y, O = L, P = R.
  Esc quits, F5 resets (both reserved). The web page uses the same player 1 keys;
  keep them in sync.
- Config file `$XDG_CONFIG_HOME/retrobox/nes-input.conf` (old
  `8bit-emulator` directory read as a fallback; or
  `--input-config <path>`), lines like `p1.a = C`, several keys comma
  separated. Unknown keys or buttons are errors that name the line.
  `--print-controls` prints the effective map.
- Gamepads: first mapped pad -> player 1, second -> player 2; non-player
  devices (LED controllers, keyboards exposing a joystick) are skipped by
  `is_player_pad`. Mapping: South = A, West or East = B, Start, Select or
  Back, d-pad or left stick past `DEADZONE`, shoulders or triggers = L/R;
  on machines with X/Y (`FaceLayout::FourButton`) West = Y, North = X.
- New input behavior goes into `input.rs` as a pure function first
  (testable with fake key or button predicates), then is wired into the
  loop.

## 4. Adding A Feature

- CLI flag: extend `Options` and `parse_args`, the `usage()` text, the
  `parses_flags_and_rom` test and the README "NES: playing" section.
- Hotkey (pause, reset, turbo, save state): reserve keys that no default
  mapping uses, document them in `describe()` output and README, and keep
  Esc as quit.
- Display: keep integer scaling and nearest-neighbor; the size comes
  from `System::screen_size` (NES 256x240, GB 160x144, SNES 256x224).
- Audio: change constants in `audio.rs` only with a unit test of
  `rate_adjustment` or the underrun fade, and listen to a real game.

## 5. Verify

- `scripts/dev cargo test -p nes-frontend` and
  `scripts/dev cargo clippy -p nes-frontend --all-targets -- -D warnings`.
- Xvfb smoke and real-game checks: see the `frontend-verify` skill.
- Wayland prints `wl_* still attached` lines when the window closes; this
  is minifb noise, not an error.
