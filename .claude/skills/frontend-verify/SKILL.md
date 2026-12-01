---
name: frontend-verify
description: >
  Prove an NES frontend change works for a player, not just that it
  compiles: Xvfb smoke runs of the desktop `nes` binary, the Node wasm
  smoke test, headless Chromium screenshots of the web page, and reading
  the results. Use before opening a PR that touches `crates/nes-frontend`,
  `crates/nes-web`, `web/` or the frontend scripts, and when a frontend
  bug report needs reproducing.
metadata:
  version: "0.1"
argument-hint: "[desktop|web] [rom.nes]"
---

# Frontend Verification

Unit tests cover pure logic; these checks cover what a player sees and
hears. Pick the rows that match the change, run them, and report what
they showed.

## 1. ROMs To Use

- `testdata/nestest/nestest.nes` (shared across worktrees by
  `scripts/dev`): always available in CI; a menu screen, no sound.
- A real game for MMC3, sound and input paths, from the user's own files
  (for example a path under `$HOME` or `roms/`). Never copy a ROM into the
  repo, `target/web` that ships, or a PR.

## 2. Desktop `nes`

| Check | Command | Pass |
|-------|---------|------|
| Unit tests | `scripts/dev cargo test -p nes-frontend` | all pass |
| Xvfb smoke | `scripts/dev bash scripts/smoke-frontend.sh target/release/nes testdata/nestest/nestest.nes 5` (after `scripts/dev cargo build --release -p nes-frontend`) | prints `ran ... for 5s`; exit 1 means load or window error |
| Controls | `scripts/dev ./target/release/nes --print-controls [--input-config f]` | table matches the intended map |
| Frame content | `scripts/dev cargo run --release -p nes-core --example nes-screenshot -- <rom> <frames> out.ppm` | picture as expected (core output the frontend scales) |
| Real play | launch in the background for the user: `scripts/dev ./target/release/nes <rom>` | the user confirms; startup prints `player 1: <pad name>` when a gamepad is mapped |

No audio device under Xvfb is fine: one `warning: no audio output` line.

## 3. Browser

`scripts/web-check.sh <rom.nes> [out-dir]` runs everything below and
fails on the first problem:

1. `scripts/build-web.sh` -> `target/web`.
2. `scripts/web-smoke.mjs` in Node (from the dev shell; run it alone
   with `scripts/dev node scripts/web-smoke.mjs target/web/nes.wasm
   <rom> 300`): the wasm has no imports, the ROM
   loads, 300 frames run (Start pressed on 120-129); prints ms per frame
   (SMB3 is about 2.2 ms, 7x real time), audio samples (about 799 per
   frame at 48 kHz) and the last frame's color count and hash.
3. `scripts/web-browser-check.py` with Playwright Chromium from nixpkgs:
   first the install metadata (manifest fields, every icon served at its
   stated PNG size, apple-touch-icon), then
   desktop 1280x720, phone landscape 915x412, 844x390 and 740x360
   (touch emulation) and portrait 390x844; ROM via `#rom-input`,
   keyboard Start, on-screen A registers `.pressed`, every control is
   inside the viewport and clear of the canvas, the canvas is at least
   85% of the height on landscape phones (the ratio is printed per
   viewport), no page or console errors; one `<viewport>.png` each in
   the out dir (default `target/web-check`); the NES hides X/Y and L/R
   and keeps a 256:240 canvas. Then `snes-*.png` and `gb-phone.png`
   force those machines' aspect and buttons on the running page (the
   NES picture looks stretched there; only the layout matters), and a
   broken `.sfc` file must show the core's load error. With
   `testdata/acid2/` (`scripts/fetch-gb-testdata.sh acid2`) and
   `testdata/snes-peterlemon/` (`scripts/fetch-snes-testdata.sh`)
   fetched, `gb-dmg-acid2*.png`, `gbc-cgb-acid2.png` (160x144; compare
   with the `*-reference.png` next to them) and `snes-helloworld.png`,
   `snes-mode7-*.png` (256x224, X/Y/L/R shown) run the real ROMs, and
   the Node smoke runs them too: SNES wasm is about 3 ms per frame,
   which must stay well under 16.6 ms. Then
   `dark-preference.png`
   and `force-dark.png` (full Chromium with `WebContentsForceDark`,
   checked active on a white probe page): the shell must keep its light
   plastic and navy labels, and the root `color-scheme` must be
   `only light`.

Then read every screenshot (Read tool on the PNGs) and check: the shell
fits the viewport, the canvas shows the game (not the green empty
screen), controls are not clipped, labels are legible.

Pitfalls:

- Chromium `--screenshot` with `--virtual-time-budget` does not pace
  `requestAnimationFrame` reliably; use the Playwright script instead.
- Synthetic pointer events have no real pointer, so
  `setPointerCapture` throws; the page's `capture()` helper tolerates it.
- Headless Chromium has no audio device; sound is checked by the sample
  counts in the Node smoke and by the user in a real browser.

## 4. Live Site

After a merge that touches web paths:

```sh
gh run list --workflow pages.yml --limit 1
curl -s -o /dev/null -w '%{http_code} %{content_type}\n' \
  https://torresnelson.github.io/retrobox/nes.wasm   # 200 application/wasm
```

## 5. Report

Give the commands run with their results (test counts, ms per frame,
sample counts), the screenshot paths with one line on what each shows,
anything only a human can confirm (sound quality, feel of the controls,
a specific gamepad), and known gaps.
