---
name: nes-web-frontend
description: >
  Change the browser NES frontend: the `nes-web` crate (nes-core compiled
  to wasm32-unknown-unknown behind a plain C ABI), the landscape
  handheld-style page in `web/` (layout, touch, keyboard, Gamepad API,
  AudioWorklet sound, ROM loading) and its GitHub Pages deploy. Use when
  adding a page feature or control, exporting new core functionality to
  JS, fixing layout on phones, or debugging the wasm build or deploy.
metadata:
  version: "0.1"
argument-hint: "[feature or symptom]"
---

# Browser NES Frontend

Live site: <https://torresnelson.github.io/8bit-emulator/> (public; the
repo is public for that reason). Every push to `master` that touches the
core, `nes-web`, `web/` or the build script redeploys it.

## 1. Pieces

| Path | Role |
|------|------|
| `crates/nes-web/src/lib.rs` | `WebNes` (safe wrapper, unit tested natively) and the `nes_*` exports over one `thread_local!` instance |
| `web/index.html` | console grid cells: `.cart-slot` (`#rom-input`), `#fullscreen`, `.left` d-pad (`#dpad`), `.screen-area` (`#screen` canvas, `#message`, `#led`), `.right` A/B, `.btn.select`, `.btn.start` |
| `web/style.css` | the shell fills the viewport (`dvh`/`dvw`, safe-area insets); `--canvas-w`/`--canvas-h` size the screen first (about 89% of a landscape viewport's height), the side columns take the rest and size the d-pad and A/B with container query units; portrait stacks the controls below |
| `web/main.js` | loads `nes.wasm`, input, rAF loop, drawing, audio posting |
| `web/audio-worklet.js` | ring buffer player, drops oldest beyond ~120 ms |
| `web/manifest.webmanifest`, `web/icon*.png`, `web/icon.svg`, `web/apple-touch-icon.png` | home screen install (fullscreen, landscape); the PNGs are rendered from `icon.svg` with `nix shell nixpkgs#librsvg -c rsvg-convert -w <n> -h <n> web/icon.svg -o <png>` (512, 192, 180); keep the art inside the central 80% for the maskable icon. `web/` stays flat: `build-web.sh` copies `web/*` without subfolders |
| `scripts/build-web.sh [out]` | release + LTO wasm build, copies `web/*` and `nes.wasm` to `target/web` |
| `.github/workflows/pages.yml` | builds on PRs touching the web paths, deploys `master` |

No wasm-bindgen, no bundler, no npm packages: the page is plain ES
modules and the wasm has zero imports. Keep it that way unless asked.

## 2. The C ABI

Exports (all `#[unsafe(no_mangle)] pub extern "C"`): `nes_rom_buffer(len)
-> *mut u8`, `nes_load() -> i32` (0 ok, 1 error), `nes_run_frame() -> i32`
(0 ok, 1 stopped, 2 no game), `nes_frame_ptr() -> *const u32` (256x240
RGBA words, little-endian R,G,B,A bytes for `ImageData`),
`nes_audio_ptr()`/`nes_audio_len()` (mono f32 of the last frame),
`nes_set_sample_rate(f64)`, `nes_set_buttons(port, mask)`, `nes_reset()`,
`nes_message_ptr()`/`nes_message_len()` (UTF-8 error text).

Adding an export:

1. Add the behavior to `WebNes` as a safe method and unit test it
   natively (`cargo test -p nes-web`; tests build tiny iNES images in
   code, see `red_screen_rom`).
2. Add a thin `nes_*` wrapper using only integers, floats and pointers;
   errors go through `set_message` and a nonzero return.
3. Extend `c_abi_round_trip` and call it from `main.js`.

JS memory rule: any export may grow wasm memory, which detaches earlier
`memory.buffer` views. Call the export first, then build the typed array
view from `wasm.memory.buffer` (never cache views across calls).

## 3. Page Behavior To Preserve

- Layout (landscape): LOAD ROM (and FULLSCREEN) on top, d-pad left,
  screen middle, B and A right, Select and Start bottom, with the game
  picture as large as the viewport allows. Portrait: screen on top,
  controls below. The look is original; no Nintendo names, logos or
  trademarked wording.
- Fullscreen: `requestFullscreen` on `<html>`, then a best-effort
  `screen.orientation.lock('landscape')`; the button stays hidden where
  the API is missing (iPhone Safari).
- ROMs: file input, drag and drop, or `?rom=<url>` (same origin or CORS).
  ROM bytes never leave the browser.
- Input sources are OR-ed per frame: keyboard (player 1 keys match the
  desktop defaults), on-screen pointers (`held` map for buttons,
  `dpadDirection` from the pointer offset, diagonals allowed), Gamepad API
  standard mapping (0 = A, 1 or 2 = B, 8 = Select, 9 = Start, 12-15 or the
  left stick for the d-pad; pad 0 -> player 1, pad 1 -> player 2).
- Pacing: rAF with a time budget of 1000 / (39375000 / 655171) ms per
  frame, capped at 100 ms per tick and never negative.
- Audio starts from a user gesture and the game never waits for it
  (`startAudio().then(...)`); without audio the sample rate stays 0.
- Use `touch-action: none` and `capture()` (best-effort pointer capture)
  on controls; add new controls with the same pointer handling.

## 4. Build And Run Locally

```sh
scripts/dev bash scripts/build-web.sh              # -> target/web
python3 -m http.server -d target/web 8000          # http://localhost:8000
```

The Nix shell provides `lld`, the wasm32 linker; CI uses rustup's
`rust-lld` via `dtolnay/rust-toolchain` with the wasm32 target.

## 5. Verify

- `scripts/dev cargo test -p nes-web`, clippy for the workspace and
  `scripts/dev cargo clippy -p nes-web --target wasm32-unknown-unknown --
  -D warnings`.
- `scripts/web-check.sh <rom.nes>`: build, Node wasm smoke, headless
  Chromium screenshots (see `frontend-verify`). Look at the screenshots;
  a passing script does not prove the layout looks right.
- For `pages.yml` edits run actionlint; after merging check the deploy run
  (`gh run list --workflow pages.yml --limit 1`) and that the live
  `nes.wasm` answers 200 with `application/wasm`.
