# Changelog

All notable changes to retrobox. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); numbers in
parentheses are pull requests on `torresnelson/retrobox`. New entries
go in `changelog.d/` fragments (see its README) and are folded in here
at release time by `scripts/changelog.sh release`.

## [Unreleased]

Everything up to now; the workspace version is `0.1.0` and no release
has been tagged yet.

### Added

CHIP-8

- `chip8-core` interpreter (all 35 opcodes, configurable quirks) and
  the `chip8` frontend binary using `minifb`.

NES

- `mos6502` NMOS 6502 core and `nes-core` CPU side, matching the
  nestest golden log on every line.
- Validation against Klaus Dormann's functional and decimal tests and
  SingleStepTests `nes6502` and `6502`, with hardware-order bus
  accesses and all unofficial opcodes except `JAM` (#8).
- 2C02 PPU, controllers and the `nes` frontend for NROM games (#10).
- `Mapper` trait with UxROM (2) and CNROM (3) (#13), AxROM (7) (#14),
  MMC1 (1) (#15), MMC3 (4) with A12-filtered scanline IRQ (#18) and the
  227 multicart board with a mapper reset hook (#28).
- MMC2 (9) with the `$FD`/`$FE` CHR latches, for Punch-Out!!.
- 2A03 APU and `cpal` audio with dynamic rate control in `nes` (#16).
- Gamepads (`gilrs`) and remappable keyboard controls (#20).

Browser frontend

- Handheld-style page in `web/` on top of the `nes-web` wasm C ABI,
  published to GitHub Pages (#22).
- Full-viewport layout with side controls (#24), web app manifest for
  home screen install (#25), grey handheld restyle (#27) and the white
  shell tone with restyled buttons (#29).

Game Boy and Game Boy Color

- `sm83` CPU core with an M-cycle bus, passing SingleStepTests `sm83`
  and blargg `cpu_instrs` (#30).
- `gb-core`: cartridge header and MBC1/2/3/5, `GbBus` memory map,
  timer, joypad, serial and DMA (#32); PPU rendering and STAT tests
  (#35); `GameBoy` system with blargg, Mooneye and acid2 runners (#39).
- `gb-apu` sound (#34), wired into `GbBus` (#42).
- Exact DMG PPU line timing and CPU access blocking (#50).
- DMG wave RAM access rules and retrigger corruption (#54).

SNES

- `wdc65816` 65C816 CPU core, passing all 5,080,400 SingleStepTests
  `65816` cases (#33).
- `spc700` sound CPU, passing SingleStepTests `spc700` (#31).
- `snes-apu`: ARAM, timers, ports, IPL ROM, S-DSP and `.spc` files
  (#37); `SnesApu` wiring the `spc700` into it (#41).
- `snes-core`: cartridge, bus, timing, DMA/HDMA, joypads (#36), the
  scanline PPU renderer (#40) and the `Snes` system (#44).
- 512-wide hi-res and 448-line interlaced frames (#48).
- `snes-dsp1` DSP-1 coprocessor HLE (#49), routed from `SnesBus` so
  DSP-1 games boot (#52).
- `snes-superfx` Super FX (GSU-1/GSU-2) core: instruction set, code
  cache, ROM/RAM buffers, pixel caches and save states.
- Super FX boards run in `snes-core`: memory map, RON/RAN bus
  arbitration, GSU catch-up and IRQ, save states (Yoshi's Island).
- Screenshot hash and `ControllerLatency` tests on krom's ROMs (#51).

Frontends

- `nes` and the browser page run Game Boy / Game Boy Color (#45) and
  SNES (#46) ROMs, picked by file extension (#43).

Save states

- `retro-state` crate: little-endian `StateWriter`/`StateReader`,
  `"RBXS"` header with system tag, version and CRC-32 ROM fingerprint,
  and the `Snapshot` trait the cores implement.
- NES: `Nes::save_state` / `Nes::load_state` covering CPU, RAM, PPU,
  APU, controllers, cartridge RAM and every mapper; failed loads leave
  the machine untouched.
- SNES: `Snes::save_state` / `Snes::load_state` cover the 65816, WRAM,
  SRAM, PPU (with the frame buffer), DMA/HDMA, timing, the whole sound
  module (SPC700, ARAM, timers, S-DSP voices and echo) and the DSP-1.

Tooling

- GitHub Actions CI, `scripts/check-repo.sh`, Nix dev shell check;
  Klaus and frontend smoke tests in CI with weekly full 6502 suites
  (#11); NES, GB, SM83, SPC700, 65816 and krom suites in CI with
  `REQUIRE_TESTDATA` so missing data fails (#47).
- `scripts/dev` cached dev shell and `CLAUDE.md` workflow (#9), seeded
  worktree builds (#19), `ai.skillz` skills submodule (#17), the
  `nes-frontend` agent and web check scripts (#23), project settings
  (#12, #21).

### Changed

- Project renamed from `8bit-emulator` to `retrobox`; the input config
  moved to `~/.config/retrobox/` with a fallback to the old directory
  (#57).
- SNES hi-res and interlaced frames are shown at the base 256:224
  aspect in a fixed-size window instead of resizing to the raw frame
  (#55).

### Fixed

- NES: catch the PPU up before each PPU register access, so vblank
  polls win the race against NMI (Baseball Stars 2 boots) (#26).
- Game Boy: OAM DMA blocking window matches Mooneye timing (#39).
- Game Boy: interrupts are sampled at the opcode fetch like hardware
  (#53).
- Game Boy: DMG post-boot DIV phase aligned with Mooneye `boot_div`
  (#56).
- Web: opt out of Chrome's automatic dark theme (#38).
- Web: drop the console trademark from the manifest description (#25).
