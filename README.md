# retrobox

A multi-system retro console emulator (NES, Game Boy, Game Boy Color,
SNES) written in Rust. It grows one machine at a time, each with its own
well-tested core:

| Machine | Cores | Status |
|---------|-------|--------|
| CHIP-8 | `chip8-core` | complete, own `chip8` frontend |
| NES | `mos6502`, `nes-core` | CPU, PPU, APU, mappers 0/1/2/3/4/7/9/227; nestest, Klaus Dormann, SingleStepTests and blargg suites |
| Game Boy, Game Boy Color | `sm83`, `gb-core`, `gb-apu` | CPU, PPU with exact DMG line timing, APU, MBCs; blargg, Mooneye and acid2 suites |
| SNES | `wdc65816`, `spc700`, `snes-apu`, `snes-core`, `snes-dsp1` | CPU, PPU (hi-res and interlace), sound module, DMA/HDMA, DSP-1; SingleStepTests and krom suites |
| Game Boy Advance | `arm7tdmi`, `gba-ppu`, `gba-apu`, `gba-save`, `gba-core` | CPU, PPU, sound, DMA, timers, save chips, BIOS HLE, save states; SingleStepTests and jsmolka suites |

All four consoles run in the `nes` desktop binary and in the browser page
(<https://torresnelson.github.io/retrobox/>); the ROM file extension picks
the machine. See [CHANGELOG.md](CHANGELOG.md) for what changed.

## Layout

```
Cargo.toml                 workspace
flake.nix                  Nix dev shell (toolchain + windowing libraries)
crates/
  chip8-core/              CHIP-8 interpreter: no_std, no I/O, no dependencies
    src/lib.rs             machine state, decoder, all 35 opcodes
    src/quirks.rs          configurable interpreter quirks
    src/rng.rs             xorshift32 PRNG for CXNN
    src/tests.rs           per-opcode unit tests
  chip8-frontend/          `chip8` binary: window, keyboard, timing (minifb)
  mos6502/                 NMOS 6502 CPU: no_std, no dependencies
    src/lib.rs             registers, Bus trait, addressing, execution
    src/opcodes.rs         opcode decoder (mnemonic, mode, base cycles)
    src/tests.rs           per-instruction-group unit tests
  wdc65816/                WDC 65C816 CPU (SNES 5A22): no_std, no dependencies
    src/lib.rs             registers, Bus trait (24-bit, idle cycles), interrupts
    src/exec.rs            addressing modes, decoder and execution
    tests/single_step.rs   SingleStepTests 65816 runner
  nes-core/                NES: no_std + alloc, depends on mos6502, retro-state
    src/lib.rs             Nes, CPU memory map (NesBus), errors
    src/cartridge.rs       iNES / NES 2.0 header, Cartridge (memory + mapper)
    src/mapper/            Mapper trait, registration; one file per board
    src/ppu.rs             2C02 PPU: registers, VRAM, OAM, dot renderer
    src/apu.rs             2A03 APU: channels, frame counter, mixer, resampler
    src/controller.rs      standard controller shift register
    tests/nestest.rs       nestest golden-log runner
    tests/render.rs        headless nestest menu rendering (frame hashes)
    tests/apu_test.rs      blargg apu_test runner ($6000 status protocol)
    tests/mmc3_test.rs     blargg mmc3_test_2 runner (MMC3 IRQ counter)
    tests/interrupt_test.rs blargg cpu_interrupts_v2 and ppu_vbl_nmi runners
    tests/dmc_dma_test.rs  DMA runners: blargg dmc_dma_during_read4, sprdma_and_dmc_dma
    tests/sprite_test.rs   blargg sprite_hit_tests and sprite_overflow_tests runners
    tests/ppu_open_bus.rs  blargg ppu_open_bus runner (PPU I/O latch decay)
    tests/ppu_timing_test.rs PPU timing audit: vbl_nmi_timing, blargg_ppu_tests, ppu_read_buffer, OAM, dummy access and older MMC3 ROMs
    tests/accuracycoin.rs  AccuracyCoin runner (one test per menu page)
    tests/blargg/mod.rs    shared blargg runner ($6000 protocol, screen text)
    tests/save_state.rs    save-state replay on nestest, mmc3 and apu_test ROMs
    examples/nestest.rs    run any .nes in nestest automation mode
    examples/nes-screenshot.rs render N frames headlessly to a PPM image
  nes-frontend/            `nes` binary (all machines): window, keyboard + gamepads
                           (src/input.rs), pacing (minifb), audio output (cpal,
                           src/audio.rs), machine selection (src/system.rs)
  nes-web/                 the cores as a wasm32 C ABI for the browser page
  sm83/                    Sharp SM83 CPU (Game Boy): no_std, no dependencies
    src/lib.rs             registers, Bus trait (M-cycle ticks), interrupts, HALT/STOP
    src/exec.rs            decoder and execution, base and CB opcodes
    tests/single_step.rs   SingleStepTests sm83 runner
    tests/cpu_instrs.rs    blargg cpu_instrs runner on a minimal bus
  arm7tdmi/                ARM7TDMI CPU (Game Boy Advance): no_std, no dependencies;
                           ARM + Thumb, pipeline, banked modes; tests/single_step.rs
                           runs SingleStepTests ARM7TDMI (fetch-arm7tdmi-testdata.sh)
  gba-ppu/                 GBA LCD timing and scanline renderer: no_std
  gba-apu/                 GBA sound (PSG via gb-apu, Direct Sound FIFOs): no_std + alloc
  gba-save/                GBA save chips (SRAM, Flash, EEPROM): no_std + alloc
  gba-core/                Game Boy Advance: no_std + alloc, depends on the four above
    src/system.rs          Gba: CPU + bus, scheduler, frames, audio, battery
    src/bus.rs             memory map, I/O, interrupts, timers, DMA, waitstates
    src/bios.rs            stub BIOS image and SWI emulation (HLE)
    src/state.rs           save states
    tests/                 jsmolka gba-tests and real-game smoke runners
  gb-apu/                  Game Boy / CGB sound: no_std + alloc, no dependencies
  gb-core/                 Game Boy and Game Boy Color: no_std + alloc, depends on sm83, gb-apu
    src/system.rs          GameBoy: CPU + bus, frame stepping, audio
    src/bus.rs             GbBus: memory map, interrupts, OAM DMA, HDMA, speed switch
    src/cartridge.rs       header parsing; src/mbc.rs: MBC1/2/3/5
    src/ppu.rs             DMG/CGB PPU: mode timing, STAT, line renderer
    src/timer.rs           DIV/TIMA; src/joypad.rs, src/serial.rs
    tests/                 blargg, mooneye, sound and acid2 runners
    examples/gb-screenshot.rs render N frames headlessly to a PNG
  spc700/                  Sony SPC700 CPU (SNES sound CPU): no_std, no dependencies
    src/lib.rs             registers, Bus trait (read/write/idle), all 256 opcodes
    src/opcodes.rs         opcode mnemonics
    tests/single_step.rs   SingleStepTests spc700 runner
  snes-apu/                SNES audio unit (SnesApu = SPC700 + Apu): no_std + alloc
    src/lib.rs             Apu: ARAM, $F0-$FF registers, timers, ports, IPL ROM
    src/dsp.rs             S-DSP: BRR, Gaussian, ADSR/GAIN, noise, echo + FIR
    src/resample.rs        32 kHz -> host rate linear resampler (f32)
    src/system.rs          SnesApu: spc700 bus adapter, catch-up scheduling
    src/spc.rs             .spc v0.30 snapshot parser/writer
    tests/system.rs        IPL boot/upload, BRR voice, SPC load/save
    examples/spc_play.rs   render an .spc to a WAV file
  snes-core/               SNES: no_std + alloc, depends on wdc65816, snes-apu, snes-dsp1
    src/system.rs          Snes: 65816 bus adapter (master clock per cycle), APU port
    src/bus.rs             SnesBus: memory map, CPU I/O, H/V timing, NMI/IRQ
    src/ppu/               PPU registers and scanline renderer
    tests/system.rs        hand-assembled ROMs: timing, NMI, DMA, STP/reset, audio
    tests/peterlemon.rs    krom's CPU test ROMs (PASS/FAIL from VRAM), ROM smoke run
    examples/snes-screenshot.rs render N frames headlessly to a PNG
  snes-dsp1/               SNES DSP-1 math coprocessor (HLE): no_std, no dependencies
    src/lib.rs             Dsp1: DR/SR protocol, command table, address decode
    src/ops.rs             the DSP-1 commands (projection, mode 7 raster, ...)
    src/math.rs            fixed-point sin/cos, inverse, normalize, data ROM words
  snes-superfx/            SNES Super FX (GSU-1/GSU-2) coprocessor: no_std, retro-state only
    src/lib.rs             Gsu: registers, $3000-$34FF ports, code cache, run/step
    src/ops.rs             the GSU instruction set
    src/plot.rs            PLOT/RPIX, pixel caches, bitplane layouts
  retro-state/             save-state encoding (StateWriter/StateReader, header,
                           CRC-32 ROM fingerprint, Snapshot trait): no_std + alloc,
                           no dependencies
web/                       browser frontend (HTML, CSS, JS, audio worklet)
roms/                      your test ROMs (gitignored, not committed)
testdata/                  third-party suite data (gitignored)
```

The CHIP-8 core exposes `Chip8::step()` (one instruction), `Chip8::tick_timers()`
(call at 60 Hz), `Chip8::set_key()`, and `Chip8::display()`, so it can
be driven by any frontend or test harness.

`mos6502::Cpu::step(&mut bus)` runs one instruction against any type that
implements `mos6502::Bus` and returns the cycles taken. It implements the 151
official opcodes and the unofficial ones nestest uses (`LAX`, `SAX`, `DCP`,
`ISB`, `SLO`, `RLA`, `SRE`, `RRA`, unofficial `NOP`s, `SBC $EB`); other
unofficial opcodes return `Error::IllegalOpcode` instead of panicking.
`Config::RP2A03` disables decimal mode, as on the NES. `nes_core::Nes` wires
the CPU to 2K of mirrored RAM, the PPU, the APU, OAM DMA, two controllers and
the cartridge (see the mapper list in the NES sections).

## Development environment

With Nix flakes:

```sh
nix develop
```

This provides `cargo`, `rustc`, `clippy`, `rustfmt`, `rust-analyzer`,
`pkg-config`, the X11/Wayland libraries the frontends need and `alsa-lib`
(audio for `nes`, through `cpal`). It also sets
`LD_LIBRARY_PATH`, because minifb loads `libX11`, `libXcursor`, `libxkbcommon`,
`libwayland-client` and so on at runtime with `dlopen`. On NixOS, the window
will not open outside the dev shell unless those libraries can be found.

Without Nix, install a stable Rust toolchain (edition 2024, Rust 1.85 or newer)
and your distribution's X11/Wayland and ALSA development packages (for
example `libasound2-dev` and `pkg-config` on Debian/Ubuntu).

## Build, test, lint

```sh
cargo build --workspace --release
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
bash scripts/check-repo.sh
```

`scripts/check-repo.sh` checks that tracked files are ASCII only and that the
Claude agent and skill definitions in `.claude/` are well formed.

### Continuous integration

`.github/workflows/ci.yml` runs on every pull request and on pushes to
`master`; its jobs run in parallel:

| Job | What it checks |
|-----|----------------|
| Repo checks | `scripts/check-repo.sh` |
| Lint | `cargo fmt --check`, clippy with `-D warnings` |
| Test | fetches (and caches) nestest and the Klaus Dormann functional test, `cargo test --workspace`, then runs `chip8` (tiny ROM, 3 s) and `nes` (nestest.nes, 5 s) under Xvfb via `scripts/smoke-frontend.sh` |
| Reference suites | fetches (and caches, keyed on the fetch scripts) the NES, Game Boy, SNES (krom), SM83, SPC700 and 65816 suite data, then runs the integration tests of `nes-core`, `gb-core`, `snes-core`, `sm83`, `spc700` and `wdc65816` with `REQUIRE_TESTDATA=1`, so missing data fails instead of skipping |

The fetch scripts (`scripts/fetch-*-testdata.sh`) pin their upstream
commits or releases, so the cached data only changes with the scripts.
The 65816 suite is fetched with `--cases 1000`: the first 1000 cases of
each of its 512 files (about 300 MB instead of 2.8 GB), the same cases a
default local run checks; run all of them locally with `SST_LIMIT=0`.
The `snes-apu` SPC render test is not part of CI (its `.spc` files are
game rips and are never downloaded).

`.github/workflows/nix.yml` checks the Nix dev shell (`nix flake check`, the
toolchain and `chip8-core` tests inside `nix develop`) only when
`flake.nix` or `flake.lock` change.

`.github/workflows/suites.yml` runs the full 6502 reference suites (Klaus
functional and decimal, every SingleStepTests `nes6502` case with a cached
1.1 GB data set) weekly, on demand, and when `crates/mos6502` changes.

`.github/workflows/pages.yml` builds the browser frontend on pull requests
that touch it and publishes it to GitHub Pages from `master`.

## Run

```sh
cargo run --release -p chip8-frontend -- roms/some-rom.ch8
# or
./target/release/chip8 roms/some-rom.ch8 [--superchip] [--ips N]
```

- `--ips N` sets the instructions per second (default 700). Timers always run
  at 60 Hz.
- `--superchip` switches from the default COSMAC VIP quirks to CHIP-48 /
  SUPER-CHIP quirks, which many later games expect (low-resolution mode only;
  SUPER-CHIP extended opcodes are not implemented).
- Press `Esc` or close the window to quit. There is no audio; the window title
  shows `BEEP` while the sound timer is active.

### Keyboard map

```
CHIP-8 keypad      Host keyboard
1 2 3 C            1 2 3 4
4 5 6 D            Q W E R
7 8 9 E            A S D F
A 0 B F            Z X C V
```

## Quirks

`chip8_core::Quirks` selects behavior that differs between historical
interpreters. `Quirks::default()` is the original COSMAC VIP:

| Field                | VIP (default) | SUPER-CHIP | Effect                                      |
|----------------------|---------------|------------|---------------------------------------------|
| `vf_reset`           | on            | off        | 8XY1/8XY2/8XY3 clear VF                     |
| `memory_increment_i` | on            | off        | FX55/FX65 leave I incremented by X+1        |
| `shift_uses_vy`      | on            | off        | 8XY6/8XYE shift VY (off: shift VX in place) |
| `jump_uses_vx`       | off           | on         | BNNN acts as BXNN (XNN + VX)                |
| `clip_sprites`       | on            | on         | sprites clip at screen edges (off: wrap)    |
| `display_wait`       | on            | off        | DXYN waits for the next 60 Hz tick          |

## Test ROMs

ROMs are not committed. To validate the interpreter, download the
[Timendus chip8-test-suite](https://github.com/Timendus/chip8-test-suite)
(see its releases page) and put the `.ch8` files in `roms/`, which is
gitignored:

```sh
mkdir -p roms
# copy e.g. 1-chip8-logo.ch8 ... 6-keypad.ch8 into roms/
./target/release/chip8 roms/3-corax+.ch8
./target/release/chip8 roms/4-flags.ch8
./target/release/chip8 roms/5-quirks.ch8   # choose "CHIP-8" in the menu
```

## NES CPU: nestest

[nestest.nes](https://www.nesdev.org/wiki/Emulator_tests) by kevtris checks
every official and most unofficial 6502 opcodes. In "automation mode"
(execution starts at `$C000`, no PPU needed) it is compared line by line
against Nintendulator's golden log. Neither file is committed; fetch them
into the gitignored `testdata/` folder:

```sh
mkdir -p testdata/nestest
curl -fsSL -o testdata/nestest/nestest.nes https://www.nickmass.com/images/nestest.nes
curl -fsSL -o testdata/nestest/nestest.log https://www.qmtpro.com/~nes/misc/nestest.log
wc -l testdata/nestest/nestest.log   # 8991
```

Or run `scripts/fetch-nes-testdata.sh nestest` (the same files from the
pinned mirror below; it also fetches `apu_test`, `mmc3`,
`cpu_interrupts`, `ppu_vbl_nmi`, `dmc_dma`, `sprite_hit`,
`sprite_overflow`, `ppu_open_bus`, `accuracycoin` and `ppu_timing`
without arguments). Mirror if those hosts are down:
`https://raw.githubusercontent.com/christopherpow/nes-test-roms/master/other/`
(same file names).

Run the golden-log test (it prints a skip message and passes when the files
are missing):

```sh
cargo test -p nes-core --test nestest -- --nocapture
```

It compares PC, A, X, Y, P, SP and the cycle counter on all 8991 lines (the
PPU column and the disassembly are ignored) and checks that the result codes
at `$02` and `$03` are `00`.

To try it by hand:

```sh
# Trace (nestest-style lines) and result codes:
cargo run -p nes-core --example nestest -- testdata/nestest/nestest.nes
# Diff summary against the golden log:
cargo run -p nes-core --example nestest -- testdata/nestest/nestest.nes testdata/nestest/nestest.log
```

Any `.nes` file is accepted: the example prints its header (format, mapper,
PRG/CHR sizes, mirroring) and reports a clear error for unsupported mappers.

Limitations: cycles are counted per instruction, not per bus access; most
dummy reads are not performed; interrupt polling has no one-instruction
delay after `CLI`/`SEI`/`PLP`. The PPU position column of the log is checked
too (3 PPU dots per CPU cycle); see the next section for the PPU itself.

## Playing games (NES, Game Boy, SNES, Game Boy Advance)

`nes-core` emulates the 2C02 PPU, OAM DMA and two standard controllers, and
`nes-frontend` (binary `nes`) shows the picture in a window:

```sh
cargo run --release -p nes-frontend -- roms/some-game.nes
# or
./target/release/nes roms/some-game.nes
```

The ROM file extension picks the machine: `.gb` and `.gbc` run the Game
Boy (`gb-core`; DMG or CGB from the cartridge header, one player), `.sfc`
and `.smc` the SNES (`snes-core`; two pads with X, Y, L and R; boards
with a coprocessor are rejected with the core's message), `.gba` the
Game Boy Advance (`gba-core`; one player with L and R, BIOS calls
emulated unless `--bios <path>` names a 16 KiB BIOS image), anything else
the NES (`System` in `crates/nes-frontend/src/system.rs`). The window
follows the picture size (NES 256x240 at 3x, Game Boy 160x144 at 5x,
SNES 256x224 at 3x, Game Boy Advance 240x160 at 4x, 59.7275 Hz). A
GBA, Game Boy or Game Boy Color cartridge's battery save is read from
`<rom name>.sav` next to the ROM at start (the raw RAM or chip
contents, as other emulators write them) and written back atomically
at most once a second while the game changes it, and on exit. Game
Boy carts save only when the header names a battery; the RAM survives
`F5`. MBC3 carts with a clock append the standard 48-byte RTC footer
(stamped with the system clock, written on every save and always on
exit), so the game's time moves on while the emulator is closed;
type `$0F` without RAM saves the footer alone, and 44-byte footers
from other emulators load too.
The window is sized once from the machine's
display size and every frame is scaled into it, so SNES overscan (239
lines), hi-res (512 wide) and interlaced (448 or 478 lines) frames keep
the base aspect and a mode switch mid-game does not resize the window;
the browser page does the same. The
console runs at the NTSC frame rate (about 60.1 Hz), paced by wall-clock
time. `F5` resets the game. Each game has 9 save slots; slot 1 is
selected at start. `F3` pauses the game and opens the save slot menu
over the dimmed picture: each slot shows when it was saved, in local
time with the zone on the line above (`TIMES UTC-3`), or
`EMPTY`; Up/Down (wrapping) or 1-9 pick a slot, Enter or `F3` selects
it, Esc closes the menu without changing the slot (it only quits the
game when the menu is closed), and `F2`/`F4` save to or load the
highlighted slot from inside the menu. `F2`
saves the whole machine state to the selected slot next to the ROM:
slot 1 is `<rom name>.state` (`roms/smb3.nes` -> `roms/smb3.state`, the
file of earlier single-slot builds), slot N is `<rom name>.N.state`
(`roms/smb3.3.state`); files are written to a temporary file and renamed
so a crash never leaves half a file. `F4` loads the selected slot back.
The result (`slot 3 selected (empty)`, `slot 3 saved`, `slot 3 loaded`)
shows in the window title for 3 seconds and on the terminal with the
file path. A state saved by another
game (or a damaged file) is refused with `load failed: ...` and the game
keeps running. Sound plays on the default output
device; `--mute` skips opening it (`nes --mute roms/some-game.nes`). Without
an audio device or backend (headless machines, CI under Xvfb) the frontend
prints one warning and runs silently.

Original (DMG-only) Game Boy games run as a DMG in the green shades by
default. `--gb-palette <name>` (or `gb.palette = <name>` in the input
config file; the flag wins) runs them on a Game Boy Color instead, in
its compatibility mode: `cgb` uses the palette the Color's boot ROM
picks for the title, and `cgb-up`, `cgb-up-a`, `cgb-up-b`, `cgb-left`,
`cgb-left-a`, `cgb-left-b`, `cgb-down`, `cgb-down-a`, `cgb-down-b`,
`cgb-right`, `cgb-right-a` and `cgb-right-b` pick one of the 12
palettes the boot ROM offers for a button combination held at power-on.
`dmg` is the default. The choice applies when the game starts (restart
`nes` to change it; the battery save is untouched) and Color-aware
games ignore it; the terminal prints the palette in use
(`game boy palette: Color: Up+A (gbc)`). A save state remembers whether
it was saved on a DMG or a Game Boy Color: loading it under the other
setting is refused with `this state was saved in DMG mode; restart with
--gb-palette dmg to load it` (or the Color counterpart) and the game
keeps running.

NES games run on an early CPU revision by default (letterless,
RP2A03E, or an RP2A03G made before 1990). `--nes-cpu late` (or
`nes.cpu = late` in the input config file; the flag wins) runs them on
a late one (an RP2A03G from 1990 on, or an RP2A03H), whose DMC does an
extra sample fetch on the implicit-abort glitch, so a 1-byte sample
can play twice; `--nes-cpu early` picks the default explicitly. The
terminal prints the revision in use (`nes cpu: late (RP2A03G 1990 or
later, RP2A03H)`). It is a hardware setting: `F5` and save state loads
keep it, and a state saved on one revision loads on the other.
`--nes-cpu` with a game of another machine is refused; the config
file's `nes.cpu` is ignored there.

### In the browser

`crates/nes-web` compiles `nes-core` to WebAssembly with a plain C ABI (no
bindings generator), and `web/` is a landscape handheld-style page around
it: `LOAD ROM` on top opens a ROM from the device (or drop one on
the page; `.gb` and `.gbc` run the Game Boy, `.sfc` and `.smc` the
SNES, which also shows X/Y and L/R buttons, `.gba` the Game Boy
Advance with L/R and a 3:2 screen), the d-pad is on the left, B and A on the right, Select and Start
at the bottom, around a screen as tall as the viewport allows (portrait
puts the controls below it). `FULLSCREEN` hides the browser bars where
the browser supports it. It takes touch, the keyboard (player 1 keys below) and
gamepads, and plays sound through an `AudioWorklet`. ROMs never leave the
browser. `?rom=<url>` loads a ROM from a URL (same origin or CORS).

`STATE` (top right) or `F3` pauses the game and opens the save state
menu, whose list of 9 slots per game (each with its save time in local
time, like `2026-12-01 14:05`, or `EMPTY`; the info line above names
the zone, `SLOT 1 - TIMES UTC-3`) is the slot selector: tap a slot, or
use ArrowUp/ArrowDown or 1-9, and Enter goes back to the game (slot 1
on every game load). `SAVE` keeps a snapshot in the
selected slot in the browser's IndexedDB (keyed by the SHA-256 of the
ROM, so renaming the file keeps its slots), `LOAD` restores it,
`DELETE` (tap twice) empties it, `EXPORT` downloads the current moment
as `<rom name>.state` and `IMPORT` loads a `.state` file (dropping one
on the page works too). `F2` saves and `F4` loads the selected slot
without the menu, as on the desktop. A state of another game
is refused with `LOAD FAILED: ...` and the game keeps running. Clearing
the site data deletes the saved states; export the ones to keep.

GBA and Game Boy (Color) battery saves (the game's own save) are kept
in IndexedDB too, one per ROM (keyed by its hash, so a Game Boy game
keeps its save in every `GB (DMG) GAMES` mode), restored before the
game starts and stored about a second after the game writes them (and
when the page is hidden). Only Game Boy cartridges with a battery
save. MBC3 clock cartridges append the usual 48-byte RTC footer of
other emulators to the RAM (a footer alone without RAM), stamped with
the wall clock and stored again whenever the page is hidden or another
game loads, so the game's clock runs on by the time the page was
closed. Like the battery-backed clock of the real cartridge it also
keeps time while the page runs no frames (a background tab, the
STATE menu): when the game runs again the clock moves on by the time
that passed, keeping its sub-second phase. The footer holds whole
seconds, so a page closed and reopened can lose the partial second.
`EXPORT .SAV` in the STATE menu downloads `<rom name>.sav`; `IMPORT`
(or a drop) of a `.sav` file of the RAM size, or on clock cartridges
the RAM size plus a 48- or 44-byte footer, replaces it and restarts
the game.

`GB (DMG) GAMES` at the bottom of the STATE menu is the page's version
of `--gb-palette`, with the same ids: `DMG (GREEN SHADES)` (the
default), `COLOR (BOOT ROM PALETTE)` or `COLOR: UP` ... `COLOR:
RIGHT+B` for the 12 button-combination palettes. The browser keeps the
choice (localStorage); it applies to the next Game Boy load, and a
running DMG-only game restarts with it at once (toast `RESTARTED IN
COLOR` or `RESTARTED AS DMG`; its cartridge RAM is kept, the moment is
not). Color-aware games always run in colour. A save state from the
other setting is refused with `LOAD FAILED: THIS STATE WAS SAVED IN DMG
MODE; ...` and the game keeps running.

`2A03 CPU` below it is the page's version of `--nes-cpu` for NES
games: `EARLY (TO 1989)` (the default) or `LATE (1990+)`.
The browser keeps the choice (localStorage); every NES load uses it,
and a running NES game switches at once without a restart (toast
`CPU: LATE (1990+ G, H)`). Resets and save state loads keep it.

```sh
scripts/dev bash scripts/build-web.sh          # -> target/web
python3 -m http.server -d target/web 8000      # open http://localhost:8000
```

It can be installed to the home screen (`web/manifest.webmanifest`, icon
`web/icon.svg` rendered to `icon-192.png`, `icon-512.png` and
`apple-touch-icon.png`): Android Chrome "Install app" or "Add to Home
screen", iPhone Safari Share -> "Add to Home Screen". Installed, it opens
without browser bars (fullscreen, landscape on Android; standalone on iOS)
and hides the FULLSCREEN button.

Pushes to `master` publish it at
<https://torresnelson.github.io/retrobox/>.

### Controls

Both controllers work from the keyboard and from gamepads at the same time
(the masks are OR-ed). `Esc` or closing the window quits.

| NES button | Player 1 key                 | Player 2 key |
|------------|------------------------------|--------------|
| D-pad      | arrow keys                   | `W` `A` `S` `D` |
| A          | `X`                          | `K`          |
| B          | `Z`                          | `J`          |
| Start      | `Enter`                      | `Space`      |
| Select     | `Right Shift` or `Backspace` | `Left Shift` |
| X          | `F`                          | `I`          |
| Y          | `V`                          | `U`          |
| L          | `Q`                          | `O`          |
| R          | `E`                          | `P`          |

X, Y, L and R only act on machines that have them (SNES); the web page
shows their on-screen buttons only for such machines.

Gamepads (through [`gilrs`](https://crates.io/crates/gilrs), hotplug
supported): the first connected pad is player 1, the second player 2; when
one disconnects, the next unassigned pad takes its slot. The frontend
prints `player N: <name>` per connect and a line per disconnect. Devices
without a known gamepad mapping or without South and Start buttons (LED
controllers, wheels exposed as joysticks) are ignored. If gamepad support
cannot start (no udev, no permissions) it warns once and uses the keyboard.

| NES button | Gamepad                                           |
|------------|---------------------------------------------------|
| D-pad      | D-pad or left stick (deadzone 0.5)                |
| A          | South (Xbox A, PS Cross)                          |
| B          | West (Xbox X, PS Square) or East (Xbox B, PS Circle) |
| Start      | Start                                             |
| Select     | Select / Back                                     |
| X, Y       | North, West (only on machines with X and Y; West is then Y, not B) |
| L, R       | left, right shoulder or trigger                   |

Remapping: `nes --print-controls` prints the effective mapping and exits;
the same text is printed at startup. Keys come from an optional file,
`$XDG_CONFIG_HOME/retrobox/nes-input.conf` (fallback
`~/.config/retrobox/nes-input.conf`; the same file in the old
`8bit-emulator` directory is read when it does not exist), or
`--input-config <path>` (which must exist). One
`pN.button = Key[, Key...]` per line, `#` starts a comment, names are case-insensitive. A line replaces all keys of that
button; unlisted buttons keep their defaults. Buttons: `a b select start up
down left right x y l r`. A key may not be bound twice, and `Escape` (quit),
`F2` (save state), `F4` (load state) and `F5` (reset) are reserved.
Errors name the line, and an unknown key lists all valid names.

```
# nes-input.conf
p1.a = C
p1.b = X, Z
p2.select = Tab
p2.start = RightCtrl
```

Supported cartridges (`nes_core::mapper::SUPPORTED_MAPPERS`):

| Mapper | Board | PRG | CHR | Notes |
|--------|-------|-----|-----|-------|
| 0 | NROM | 16K (mirrored) or 32K, 8K PRG RAM at `$6000-$7FFF` | 8K ROM or RAM | |
| 1 | MMC1 | 16K/32K switchable, fixed first or last bank, 8K PRG RAM (enable bit), SUROM 512K | 4K or 8K banks, ROM or RAM | serial register; writes in the same instruction ignored |
| 2 | UxROM | 16K switchable at `$8000`, last bank fixed at `$C000` | 8K RAM (or ROM) | AND bus conflicts |
| 3 | CNROM | 16K or 32K fixed | 8K banks switched by `$8000-$FFFF` writes | AND bus conflicts |
| 4 | MMC3 (TxROM) | four 8K windows: two switchable, second-last bank at `$8000` or `$C000`, last fixed; 8K PRG RAM (enable / write-protect) | 2x 2K + 4x 1K banks, halves swappable, ROM or RAM | scanline IRQ from filtered PPU A12 rises; Sharp IRQ behavior, NEC MMC3A for NES 2.0 submapper 4 |
| 7 | AxROM | 32K switchable at `$8000` | 8K RAM | single-screen select; bus conflicts only for NES 2.0 submapper 2 |
| 9 | MMC2 (PxROM) | 8K switchable at `$8000`, last three 8K banks fixed; 8K PRG RAM (PlayChoice-10 boards only, always mapped here) | two 4K windows, each picking one of two banks by a latch the PPU flips on reading tiles `$FD`/`$FE` | mirroring register; Mike Tyson's Punch-Out!! / Punch-Out!! |
| 227 | multicart address latch (e.g. 1200-in-1) | 16K/32K NROM or UNROM-like (`$C000` fixed to inner bank 0 or 7) in 128K outer blocks, up to 1M; 8K PRG RAM only with battery | 8K RAM, write-protected in NROM modes on multicarts | mirroring from the latch; the reset button returns to the menu; solder-pad menu select (submapper 1) not emulated |

Mirroring is horizontal, vertical or four-screen as set in the header.
Bus conflicts (the written value ANDed with the ROM byte at the address)
apply unless a NES 2.0 header sets submapper 1 (no conflicts). Any other
mapper is rejected with a message such as `mapper 5 is not supported
(supported: 0 NROM, 1 MMC1, 2 UxROM, 3 CNROM, 4 MMC3, 7 AxROM, 9 MMC2, 227 multicart
227)`. Boards live in
`crates/nes-core/src/mapper/`, one file each, behind the `Mapper` trait
(CPU `$4020-$FFFF`, CHR, mirroring, IRQ line, PPU A12 notifications,
reset button); a
new board adds its file plus one arm in `mapper::create`. No game ROMs are
included or linked here.

MMC3 test ROMs: blargg's `mmc3_test_2` (from christopherpow/nes-test-roms)
feed `crates/nes-core/tests/mmc3_test.rs`, which skips when they are
missing. All six pass (`6-MMC3_alt` as NES 2.0 submapper 4), including
`4-scanline_timing`, which checks the IRQ against `$2002` to the PPU
dot: the bus samples the IRQ line one dot into each CPU cycle and the
CPU polls it on an instruction's penultimate cycle.

```sh
scripts/fetch-nes-testdata.sh mmc3     # into testdata/mmc3_test_2/
cargo test -p nes-core --test mmc3_test -- --nocapture
```

Interrupt and vblank timing ROMs (blargg, from the same pinned
christopherpow/nes-test-roms commit, checked against SHA-256 sums by
the fetch script) feed `crates/nes-core/tests/interrupt_test.rs`. It
keeps the expected outcome of every ROM and fails if one changes
either way; all of them pass:

| Suite | ROMs | Result | What it needs |
|-------|------|--------|---------------|
| `cpu_interrupts_v2` | `1-cli_latency`, `2-nmi_and_brk`, `3-nmi_and_irq`, `4-irq_and_dma`, `5-branch_delays_irq` | 5 / 5 | `mos6502` polls on each instruction's second-to-last cycle (`CLI`/`SEI`/`PLP` latency, `RTI` immediate, taken-branch delay), NMI hijacks `BRK`/IRQ, a handler's first instruction always runs, OAM DMA alignment |
| `ppu_vbl_nmi` | `01-vbl_basics` to `10-even_odd_timing` | 10 / 10 | NMI as an edge of the PPU's vblank-and-enable level sampled every CPU cycle, the `$2002` read one dot before vblank suppressing it, PPU writes one dot later than reads |

```sh
scripts/fetch-nes-testdata.sh cpu_interrupts ppu_vbl_nmi
cargo test --release -p nes-core --test interrupt_test -- --nocapture
```

DMA timing ROMs (blargg, same commit, SHA-256 checked) feed
`crates/nes-core/tests/dmc_dma_test.rs`, with the same expected-outcome
lists; all of them pass. The `dmc_dma_during_read4` ROMs only print to
the screen, which the runner reads from the nametable; `dma_2007_read`
and `double_2007_read` print just a CRC, checked against the accepted
values in their sources (`159A7A8F` and `F018C287` here):

| Suite | ROMs | Result | What it needs |
|-------|------|--------|---------------|
| `dmc_dma_during_read4` | `dma_2007_read`, `dma_2007_write`, `dma_4016_read`, `double_2007_read`, `read_write_2007` | 5 / 5 | DMC DMA halting the CPU on a read inside the instruction (writes delay it), the halt and dummy cycles repeating the read (`$2007` increments, one extra controller shift), a `$2007` read on the cycle right after another one ignored (Mesen 2's window; `double_2007_read` and `read_write_2007` test the CPU's dummy reads, no DMC) |
| `sprdma_and_dmc_dma` | `sprdma_and_dmc_dma`, `sprdma_and_dmc_dma_512` | 2 / 2 | DMC and OAM DMA in one get/put cycle stream: a DMC fetch wins a get cycle (+2 in the middle of an OAM DMA, +1 or +3 at its end), 4-cycle reloads, 3-cycle starts after `$4015` |

```sh
scripts/fetch-nes-testdata.sh dmc_dma
cargo test --release -p nes-core --test dmc_dma_test -- --nocapture
```

blargg's 2005 sprite ROMs (same commit, SHA-256 checked) feed
`crates/nes-core/tests/sprite_test.rs`. They predate the `$6000`
protocol: the runner waits for the final `JMP` to itself and reads
the result code from zero page `$F8` (1 = passed), with the same
exact expected-result list:

| Suite | ROMs | Result |
|-------|------|--------|
| `sprite_hit_tests_2005.10.05` | `01.basics` to `11.edge_timing` | 11 / 11 |
| `sprite_overflow_tests` | `1.Basics` to `5.Emulator` | 5 / 5 |

```sh
scripts/fetch-nes-testdata.sh sprite_hit sprite_overflow
cargo test --release -p nes-core --test sprite_test -- --nocapture
```

blargg's `ppu_open_bus` (same commit, SHA-256 checked) feeds
`crates/nes-core/tests/ppu_open_bus.rs` and passes: each bit of the
PPU's I/O latch decays to 0 when nothing drives it for more than 3
frames, and a register read refreshes only the bits it drives (bits
5-7 for `PPUSTATUS`, 0-5 for a palette read, none for write-only
registers).

```sh
scripts/fetch-nes-testdata.sh ppu_open_bus
cargo test --release -p nes-core --test ppu_open_bus -- --nocapture
```

PPU timing audit: `crates/nes-core/tests/ppu_timing_test.rs` runs the
remaining ROMs of that commit that report a result
(`scripts/fetch-nes-testdata.sh ppu_timing`, SHA-256 checked), with
every result pinned like the runners above. `vbl_nmi_timing` and
`mmc3_irq_tests` keep their code in `$F8`, `blargg_ppu_tests` in
`$F0`; `cpu_dummy_reads` only prints to the screen; and
`ppu_read_buffer` is a CNROM board without PRG RAM, so the runner
reads its code from A at the final `$6000` report call:

| Suite | ROMs | Result |
|-------|------|--------|
| `vbl_nmi_timing` | `1.frame_basics` to `7.nmi_timing` | 7 / 7 |
| `blargg_ppu_tests_2005.09.15b` | `palette_ram`, `power_up_palette`, `sprite_ram`, `vbl_clear_time`, `vram_access` | 4 / 5: `power_up_palette` fails with 2 (blargg's own console's power-up palette, not a hardware rule) |
| `ppu_read_buffer` | `test_ppu_read_buffer` | 1 / 1 (about 1270 frames) |
| `oam_read`, `oam_stress` | one ROM each | 2 / 2 |
| `cpu_dummy_writes` | `cpu_dummy_writes_oam`, `cpu_dummy_writes_ppumem` | 2 / 2 |
| `cpu_dummy_reads` | `cpu_dummy_reads` | 1 / 1 |
| `cpu_exec_space` | `test_cpu_exec_space_ppuio` | 1 / 1 |
| `mmc3_test` (older) | `1-clocking` to `6-MMC6` | 5 / 6: `6-MMC6` fails with 3 (MMC6 IRQ not modeled) |
| `mmc3_irq_tests` | `1.Clocking` to `6.MMC3_rev_B` | 5 / 6: `5.MMC3_rev_A` fails with 3 (the mapper is revision B; at most one of 5 and 6 can pass) |

```sh
scripts/fetch-nes-testdata.sh ppu_timing
cargo test --release -p nes-core --test ppu_timing_test -- --nocapture
```

Which ROMs pin the PPU's tuned delays (each value nudged in a scratch
build and every `nes-core` ROM runner re-run):

| Value | Now | ROMs accept | Pinned by |
|-------|-----|-------------|-----------|
| `PPUMASK` -> sprites, output, OAM corruption | 1 dot | 1 | AccuracyCoin: 0 fails "Misaligned OAM2 Address" and "BG Serial In", 2 fails "Stale Sprite Shift Regs", "Frozen OAM2 Increment" and "$2007 Stress Test" |
| `PPUMASK` -> background (extra dots) | +1 | +1 | AccuracyCoin: +0 fails "BG Serial In", +2 fails "$2007 Stress Test" |
| `V_DELAY` (`PPUADDR` -> `v`) | 3 | 2 to 7 | AccuracyCoin "Hybrid Addresses" fails at 1; nothing tells 2 to 7 apart |
| `PPUDATA_RD_DELAY` | 6 | 5 or 6 | AccuracyCoin "ALE + Read" fails at 4 and 7 ("$2007 Stress Test" too at 4) |
| `IO_DECAY_FRAMES` | 3 | 0 to 59 | `ppu_open_bus` fails with 3 at 60; nothing sets a lower bound |

None of the audit ROMs above flips for any of these nudges.

The `dmc_tests` ROMs of that repository are not run: they only play
sounds for a listener to judge.

`crates/nes-core/tests/accuracycoin.rs` plays 100thCoin's
AccuracyCoin (MIT, `github.com/100thCoin/AccuracyCoin`, pinned commit,
SHA-256 checked; `scripts/fetch-nes-testdata.sh accuracycoin`), whose
answer keys were measured on an RP2A03G console. It drives the menu
with the controller, one `accuracycoin_*` test per menu page: Right
taps select the page, A on its header runs every test on it, and the
runner reads each result byte from RAM. Every result is pinned
exactly (a pass, a pass with a given success code, or a known failure
with its error code), so a fix or a regression changes a test's
expectation. All 22 pages run, 152 tests (147 tests plus 5 "DRAW"
tests that only print the power-on state): all 152 pass, and none
needs to be skipped. The whole runner takes about 4 s
in release; "PPU VBlank Timing" is the slowest page (about 1430
frames, 3.7 s).

| Page (index) | Tests | Pass | Known failures (error code) |
|--------------|-------|------|-----------------------------|
| CPU Behavior (0) | 9 | 9 | |
| Addressing mode wraparound (1) | 6 | 6 | |
| Unofficial SLO, RLA, SRE, RRA, *AX, DCP, ISC (2-8) | 52 | 52 | |
| Unofficial SH* (9) | 6 | 6 | |
| Unofficial Immediates (10) | 8 | 8 | |
| CPU Interrupts (11) | 3 | 3 | |
| APU Registers and DMA tests (12) | 10 | 10 | |
| APU Tests (13) | 9 | 9 | |
| CPU Behavior 2 (14) | 8 | 8 | |
| Power On State (15) | 5 DRAW | 5 | |
| PPU Behavior (16) | 5 | 5 | |
| PPU VBlank Timing (17) | 7 | 7 | |
| Sprite Evaluation (18) | 8 | 8 | |
| PPU Misc. (19) | 7 | 7 | |
| Advanced Background Evaluation (20) | 5 | 5 | |
| Advanced Sprite Evaluation (21) | 4 | 4 | |

Notes on the passing DMA and APU pages: `Explicit DMA Abort` needs a
`$4015` stop to take effect 2 or 3 cycles after the write, and one
landing on a DMC DMA's halt cycle cuts it to that 1 cycle;
`DMC DMA Bus Conflicts` a DMA read while the CPU is halted on `$40xx`
also reading register `$4000 | (addr & $1F)`; `DMA + $2002 Read` a
`$4015` read clearing the frame IRQ flag only when the next get cycle
starts; `Implicit DMA Abort` gives `$09` (pre-mid-1990 CPU, the
default `CpuRevision`) or `$05` with `CpuRevision::LateGOrH`. The frame
IRQ flag reads as set on cycles 29828 and 29829 even with IRQs
inhibited; `Controller Strobing` needs a `$4016` write to reach the
pads at the start of the next put cycle and `Controller Clocking`
(`$05`) the NES double-read, back-to-back reads of a port clocking the
pad once. `APU Register Activation` (`$09`) runs an OAM DMA from page
`$40` while executing at `$3FFE`. "PPU Read Buffer" passes with `$41`,
success code G (a revision G or earlier PPU), and "Address $2004
behavior" with `$41`, success code G (revision G or later
behaviour). The sprite pages need
the dot-by-dot sprite pipeline (`ppu.rs`); "Sprites On Scanline 0"
gives `$05`, the composite 2C02 result (line 0's sprites draw their
first pixel at x 0 after the odd frame's skipped dot; RGB PPUs, which
never skip it, give `$09`).

```sh
scripts/fetch-nes-testdata.sh accuracycoin
cargo test --release -p nes-core --test accuracycoin -- --nocapture
```

Headless rendering, handy for debugging and for recording test hashes:

```sh
# Run 300 frames and save the last one as a PPM, holding Start on frames
# 61-63; the hold argument is optional.
cargo run --release -p nes-core --example nes-screenshot -- \
    testdata/nestest/nestest.nes 300 out.ppm start@61-63
```

`crates/nes-core/tests/render.rs` runs `nestest.nes` from its reset vector
this way: it checks that the menu is drawn and stable, presses Start, and
compares the frame hashes of the menu and of the "all OK" result screen. It
uses the nestest data above and skips when it is missing.

How it works: `Nes::step` runs one CPU instruction (plus an OAM DMA stall of
513 or 514 cycles if it wrote `$4014`), then runs the PPU 3 dots per CPU
cycle and forwards a vblank NMI to the CPU. `Nes::run_frame` steps until the
next vblank. The PPU renders dot by dot: 341 dots x 262 scanlines, vblank
and NMI at scanline 241 dot 1, the odd-frame skipped dot, background through
the loopy `v`/`t`/`x`/`w` scroll registers and shift registers, 8x8 and 8x16
sprites, sprite 0 hit, sprite overflow and left-column masking. The frame
buffer holds palette indices, mapped to RGB through `nes_core::NES_PALETTE`.

The visual-only ROMs of the
[nes-test-roms](https://github.com/christopherpow/nes-test-roms) collection
(`scanline`, `nmi_sync`, `full_palette`) can be checked by hand (not
committed; put them in the gitignored `roms/` and run them with the
`nes-screenshot` example or the frontend); the ROMs that report a result
run automatically (see the PPU timing audit above).

### Audio (APU)

`nes_core::Apu` emulates the 2A03 sound hardware (NESdev wiki "APU" pages,
NTSC): both pulse channels (duty, envelope, sweep with the pulse 1 ones'
complement and pulse 2 two's complement negate, length counter, muting below
period 8 or above `$7FF`), the triangle (linear counter), noise (both LFSR
modes, period table) and the DMC (rate table, output unit, sample reader with
memory reads through the bus, loop and IRQ). The frame counter runs the
4-step and 5-step sequences with the frame IRQ, IRQ inhibit and the 3 or 4
cycle `$4017` write delay; `$4015` reports length counters, DMC activity and
both IRQ flags (reading clears the frame IRQ). The APU IRQ is OR-ed with the
mapper IRQ into the CPU IRQ line.

The APU is clocked once per CPU bus access (the 6502 core performs one access
per cycle), so register reads and writes land on the right cycle, then caught
up after each instruction. Every cycle the channels go through the standard
nonlinear mixer (lookup tables); the result is averaged over each output
sample period, filtered like the console (high-pass 90 Hz and 440 Hz,
low-pass 14 kHz) and buffered. `Nes::take_audio(&mut Vec<f32>)` drains the
mono samples, `Nes::set_audio_sample_rate` sets the rate (default 44.1 kHz,
0 turns generation off).

Audio pacing in the frontend: video keeps its wall-clock pacing, and the
samples go into a queue that the `cpal` callback drains. To absorb the drift
between the sound card clock and the system clock, the frontend adjusts the
APU output rate by up to 0.5% (inaudible) to keep the queue near 60 ms
(dynamic rate control). On underrun the callback fades the last sample to
silence; above 250 ms the oldest samples are dropped; samples are discarded
until the device first asks for data.

blargg's `apu_test` (from
[nes-test-roms](https://github.com/christopherpow/nes-test-roms), not
committed) passes all eight single ROMs: `1-len_ctr`, `2-len_table`,
`3-irq_flag`, `4-jitter`, `5-len_timing`, `6-irq_flag_timing`,
`7-dmc_basics` and `8-dmc_rates`. Fetch them and run the checker with:

```sh
scripts/fetch-apu-testdata.sh   # into testdata/apu_test/
cargo test -p nes-core --test apu_test -- --nocapture
```

APU limitations:

- DMC DMA halts the CPU inside the instruction, on the right cycle,
  and repeats the halted read (NESdev wiki "DMA", Mesen 2's model).
  Not modeled: aborting a DMA by disabling the DMC just as it halts
  (the request is dropped only before the halt), the 2A03 reading its
  own `$4015-$4017` registers when the DMA fetch is halted on one of
  them, and PAL and Famicom controller behavior.
- Triangle periods 0 and 1 freeze the sequencer instead of producing an
  ultrasonic tone (common practice; it avoids aliasing).
- Not modeled: reading `$4015` on the same cycle the frame IRQ is set, the
  length counter reload/halt races with a simultaneous half-frame clock,
  the hardware's slightly different mixer per console revision, expansion
  audio and PAL timing.

Limitations:

- The CPU is instruction-stepped. PPU register reads catch the PPU up
  to the start of their bus cycle and writes one dot later (so a
  `BIT $2002` vblank poll can win the race against the NMI, which
  Baseball Stars 2 needs), and the CPU samples IRQ and NMI one dot into
  every cycle and polls them on the second-to-last one, so blargg's
  `cpu_interrupts_v2` and `ppu_vbl_nmi` pass, and so do the older
  `vbl_nmi_timing` ROMs. Mid-scanline
  `PPUMASK` effects can be a few pixels off (`scanline.nes`).
- Sprites are evaluated and fetched dot by dot (including the buggy
  diagonal overflow scan). A `PPUMASK` write reaches the fetches one
  dot after it lands, a fixed stand-in for the hardware's 2-3 dot,
  alignment-dependent delay. `OAMDATA` reads during rendering return
  the OAM bus of evaluation and loading, and writes then only bump
  `OAMADDR`. A `PPUDATA` access while rendering does a coarse X and
  a Y increment, and a read fills the buffer on its /RD strobe from
  that dot's rendering fetch.
- Not modeled: the power-up register warm-up period, color emphasis
  bits and PAL timing.

## 6502 test suites

Besides nestest, the `mos6502` crate is checked against three reference
suites. Their data is third-party and not committed; one script fetches it
into the gitignored `testdata/` folder (it never runs during `cargo test`):

```sh
scripts/fetch-6502-testdata.sh klaus      # Klaus Dormann functional test, ~1.2 MB
nix shell nixpkgs#dasm -c scripts/fetch-6502-testdata.sh decimal
                                          # assemble the decimal mode test
scripts/fetch-6502-testdata.sh sst        # SingleStepTests nes6502, ~1.1 GB
scripts/fetch-6502-testdata.sh sst6502    # SingleStepTests 6502, ~1.1 GB (optional)
scripts/fetch-6502-testdata.sh a9 6c      # only some nes6502 opcode files
```

The SingleStepTests downloads take about 20 s each on a fast link
(256 files, 8 in parallel). Every runner prints a skip message and passes
when its data is missing, so a fresh clone stays green.

| Suite | Source | Runner | Config | Result |
|-------|--------|--------|--------|--------|
| 6502 functional test | [Klaus2m5/6502_65C02_functional_tests](https://github.com/Klaus2m5/6502_65C02_functional_tests) `bin_files/6502_functional_test.bin` | `crates/mos6502/tests/klaus.rs` | `Config::NMOS` | success trap `$3469` after 30,646,177 instructions (96,241,367 cycles), about 1.5 s in a debug build |
| Decimal mode test | same repository, `6502_decimal_test.a65` (Bruce Clark, public domain) | `crates/mos6502/tests/klaus.rs` | `Config::NMOS` | `ERROR = 0` with A, N, V, Z and C all checked, about 0.9 s |
| SingleStepTests `nes6502/v1` | [SingleStepTests/65x02](https://github.com/SingleStepTests/65x02) | `crates/mos6502/tests/single_step.rs` | `Config::RP2A03` | 2,440,000 / 2,440,000 cases (244 opcodes, all 10000 cases each) |
| SingleStepTests `6502/v1` | same repository | `crates/mos6502/tests/single_step.rs` | `Config::NMOS` | 2,440,000 / 2,440,000 cases |

Run them:

```sh
cargo test -p mos6502 --test klaus -- --nocapture
cargo test -p mos6502 --test single_step -- --nocapture
SST_OPCODE=6b,a9 SST_LIMIT=0 cargo test -p mos6502 --test single_step -- --nocapture
```

- Klaus functional test: the 64K image loads at `$0000` and starts at
  `$0400`. Every check traps in a `JMP *` or `Bxx *` loop, so the runner
  stops when `PC` stops changing and compares it with the success trap,
  which it reads from `6502_functional_test.lst` (`$3469` for the current
  binary). On failure it prints the trap address and the test number at
  `$0200`; look the address up in the listing.
- Decimal test: it only ships as source for the as65 assembler. The fetch
  script converts it to `dasm` syntax with `sed`, enables the N, V and Z
  checks (NMOS predictions), replaces the final `$DB` byte (65C02 `STP`,
  but `DCP abs,Y` on NMOS) with a `JMP` self-trap, and assembles a raw
  image for `$0200`. Without `dasm` it prints a message and skips.
- SingleStepTests: each case runs one `Cpu::step` from the initial state
  and compares `PC`, `S`, `A`, `X`, `Y`, `P` (bits 4 and 5 ignored), every
  listed RAM byte, the cycle count and the full bus access sequence
  (address, value, read or write, in order). The twelve `JAM` opcodes are
  skipped. Environment variables: `SST_DIR` and `SST_6502_DIR` (data
  folders), `SST_OPCODE` (comma-separated hex filter), `SST_LIMIT` (cases
  per file, default 1000, `0` for all 10000). The default run takes about
  7 s per variant on 4 cores in a debug build, mostly JSON parsing; all
  cases take about 5 s each on 12 cores.

What the suites changed in `mos6502`:

- Bus accesses: every instruction now performs all of its bus accesses
  in hardware order, one per cycle, including the dummy reads (operand
  byte of one-byte instructions, unindexed zero-page base, unfixed
  indexed address, stack before pulls, `JSR`/`RTS` internals, taken
  branches, two reads before an NMI/IRQ push). Registers, RAM and cycle
  counts already matched; only the bus order did not, which matters on
  the NES because reads of `$2002`, `$2007` and `$4016` have side effects.
- Unofficial opcodes: `ANC`, `ALR`, `ARR` (with the NMOS decimal mode
  variant), `AXS`, `LAS`, `XAA`, `LAX #imm`, `AHX`, `SHX`, `SHY` and `TAS`
  are implemented, so every opcode except the `JAM`s decodes. `XAA` and
  `LAX #imm` use the magic constant `$EE`, and the `SH*` stores use the
  "AND with high byte + 1, corrupt the high byte on page cross" model, as
  SingleStepTests do, except that a DMA halting the read before the
  write drops the AND from the stored value (AccuracyCoin, NESdev
  wiki); real chips vary on these.
- Interrupt polling (from blargg's `cpu_interrupts_v2`, which the
  SingleStepTests do not cover): the CPU samples its inputs after every
  bus access, through `Bus::interrupt_lines` or the levels set with
  `set_irq`/`trigger_nmi`, and an interrupt follows an instruction only
  when requested by its second-to-last cycle; see the crate docs.

## 65816 test suite

The `wdc65816` crate (the SNES CPU core) is checked against Tom Harte's
[SingleStepTests/65816](https://github.com/SingleStepTests/65816): one
file per opcode and mode (`v1/<op>.n.json`, `v1/<op>.e.json`), 10000
cases each (100 for `MVN`/`MVP`), about 2.8 GB. Not committed; fetch it
into the shared `testdata/` folder:

```sh
scripts/fetch-65816-testdata.sh          # all 512 files, ~2.8 GB, into testdata/65816/v1
scripts/fetch-65816-testdata.sh --cases 1000   # first 1000 cases per file, ~300 MB
SST65816_DIR=$PWD/testdata/65816-first1000/v1 cargo test -p wdc65816 --test single_step
cargo test -p wdc65816 --test single_step -- --nocapture
SST_OPCODE=54,a9.e SST_LIMIT=0 cargo test -p wdc65816 --test single_step -- --nocapture
```

All 5,080,400 cases pass: registers, RAM and every bus cycle (address,
value and read/write for memory cycles, address for internal cycles;
the trailing address-less cycle after `WAI`/`STP` is not counted).
`MVN`/`MVP` cases step until `PC` leaves the instruction. Environment
variables: `SST65816_DIR` (data folder, default `testdata/65816/v1`),
`SST_OPCODE` (hex opcodes, optional `.n`/`.e` suffix) and `SST_LIMIT`
(cases per file, default 1000, `0` for all). Interrupts, `WAI` wake-up
and `STP` are not in the suite; unit tests cover them.

## SM83 CPU

`crates/sm83` is the Sharp SM83 core of the Game Boy and Game Boy Color
(`no_std`, no dependencies): all 245 base and 256 `CB` opcodes with
M-cycle timing (one `Bus::tick` per M-cycle, then the access), `EI`
delay, `HALT` and the HALT bug, `STOP` with a CGB speed-switch hook,
interrupt dispatch through `Bus::pending_interrupts` and post-boot
register states (`Cpu::post_boot_dmg`, `post_boot_cgb`,
`post_boot_cgb_dmg_mode`). The crate docs describe the bus contract.

```sh
scripts/fetch-sm83-testdata.sh            # SingleStepTests sm83 (~160 MB) + cpu_instrs
cargo test -p sm83 --test single_step -- --nocapture
SST_OPCODE=3e,cb11 cargo test -p sm83 --test single_step -- --nocapture
cargo test -p sm83 --test cpu_instrs -- --nocapture
```

| Suite | Source | Runner | Result |
|-------|--------|--------|--------|
| SingleStepTests `sm83/v1` | [SingleStepTests/sm83](https://github.com/SingleStepTests/sm83) | `crates/sm83/tests/single_step.rs` | 498,000 / 498,000 cases (registers, RAM, M-cycles, per-cycle bus accesses); `STOP` and `HALT` skipped (the suite models them as 1-byte no-ops) |
| Blargg `cpu_instrs` | [retrio/gb-test-roms](https://github.com/retrio/gb-test-roms) `cpu_instrs/individual/` | `crates/sm83/tests/cpu_instrs.rs` | 11 / 11 ROMs print `Passed` (minimal bus: flat RAM, timer, serial capture, `LY = 144`) |

## Game Boy test ROMs

`gb_core::GameBoy` wires the `sm83` CPU and the `gb-apu` APU to `GbBus`
(post-boot state, no boot ROM; `take_audio` gives mono samples like
`nes_core::Nes`). Its runners live in `crates/gb-core/tests/`
and skip when the data is missing.

```sh
scripts/fetch-gb-testdata.sh              # blargg, mooneye, acid2, sound, gambatte (or some)
cargo test -p gb-core -- --nocapture
MOONEYE_ALL=1 cargo test -p gb-core --test mooneye -- --nocapture   # full pass/fail list
cargo run --release -p gb-core --example gb-screenshot -- testdata/acid2/dmg-acid2.gb 60 dmg.png grey
```

| Suite | Source | Runner | Result |
|-------|--------|--------|--------|
| Blargg `cpu_instrs` (combined), `instr_timing`, `mem_timing`, `mem_timing-2` | [retrio/gb-test-roms](https://github.com/retrio/gb-test-roms) | `tests/blargg.rs` | 4 / 4 `Passed`, plus the 11 individual `cpu_instrs` ROMs |
| Mooneye acceptance | [mts-20240926-1737-443f6e1](https://gekkio.fi/files/mooneye-test-suite/) | `tests/mooneye.rs` | 75 / 75 pass, each on every model its suffix names (DMG0, DMG, MGB, SGB, SGB2, CGB, CGB0, AGB) |
| Mooneye misc | same release | `tests/mooneye.rs` | 8 / 8 pass, on CGB, CGB0 and AGB |
| Blargg `dmg_sound`, `cgb_sound` (single ROMs) | [retrio/gb-test-roms](https://github.com/retrio/gb-test-roms) | `tests/sound.rs` | 24 / 24 `Passed` |
| dmg-acid2, cgb-acid2 | [mattcurrie/dmg-acid2](https://github.com/mattcurrie/dmg-acid2) v1.0, [cgb-acid2](https://github.com/mattcurrie/cgb-acid2) v1.1 | `tests/acid2.rs` | both match the reference image pixel for pixel |
| Gambatte hwtests `display_startstate/`, `div/` (post-boot LY, STAT, IF, DIV) | [c-sp/game-boy-test-roms](https://github.com/c-sp/game-boy-test-roms) v7.0 (prebuilt) | `tests/gambatte.rs` | 22 runs on DMG and CGB, all pass |

## SPC700 test suite

`spc700` is checked against Tom Harte's
[SingleStepTests/spc700](https://github.com/SingleStepTests/spc700) (MIT,
`v1/`, 256 files of 1000 cases, about 80 MB unpacked). Fetch it into the
gitignored `testdata/spc700/` (shared across worktrees by `scripts/dev`):

```sh
scripts/fetch-spc700-testdata.sh         # pinned commit, into testdata/spc700/v1
cargo test -p spc700 --test single_step -- --nocapture
SST_OPCODE=9e,cf cargo test -p spc700 --test single_step -- --nocapture
```

Each case runs one `Cpu::step` and compares the registers, the listed RAM,
the cycle count and every bus cycle (reads and writes with address and
value, `wait` cycles against `Bus::idle`). `SLEEP`/`STOP` cases record
7 cycles of the halted loop, so the runner keeps stepping until it has
run as many. Result: 256,000 / 256,000 cases (all 256 opcodes), about
0.5 s. Without the data the runner prints `skipping ...` and passes.

## SNES audio unit (snes-apu)

`snes-apu` is everything in the SNES sound module except the SPC700 CPU
(which lives in its own crate and drives this one through a bus adapter):

- `Apu::read`, `Apu::write` and `Apu::tick(spc_cycles)`: the S-SMP memory
  map (64K ARAM, the `$F0-$FF` registers, the 64-byte IPL boot ROM at
  `$FFC0` while CONTROL bit 7 is set) and its clocks at 1.024 MHz: timers
  0/1 at 8 kHz, timer 2 at 64 kHz, one DSP sample every 32 clocks.
- `Apu::cpu_read_port` / `Apu::cpu_write_port`: the S-CPU side of the four
  `$2140-$2143` ports (two separate latches per port).
- `Apu::take_samples` (interleaved stereo `f32`) or `take_samples_mono`
  at `set_sample_rate` (default 44.1 kHz), like `nes-core`'s APU; the raw
  32 kHz `i16` output is available with `set_raw_capture`.

The S-DSP runs a whole sample at a time (all voices, then echo), with
the hardware arithmetic of the per-clock pipeline (BRR filters and wrap,
Gaussian table, rate counter, KON/KOFF every other sample, echo FIR and
feedback) but not its exact per-clock register timing.

`SnesApu` (`src/system.rs`) is the complete sound module: the `spc700`
CPU on top of `Apu`, one APU clock per bus cycle, booting from the IPL
ROM. The S-CPU side drives it catch-up style: `catch_up(master_cycles)`
converts elapsed NTSC master clocks to SPC700 clocks exactly
(5632/118125) and runs the SPC700 to that point; call it before
`cpu_read_port`/`cpu_write_port`. `load_spc`/`save_spc` handle `.spc`
v0.30 snapshots (`src/spc.rs`), and an example renders one to WAV:

```sh
cargo run --release -p snes-apu --example spc_play -- song.spc out.wav [seconds]
```

Tests: `cargo test -p snes-apu` (BRR blocks, Gaussian table, envelope
timings, echo addressing and FIR tap order, timers, IPL mapping, ports,
resampling; `tests/system.rs`: IPL boot and upload protocol end to end,
a keyed-on BRR voice, catch-up conversion, SPC load/save). Any
`testdata/spc/*.spc` files (not provided, never committed) are also
rendered for one second each.

## SNES system (snes-core)

`snes_core::Snes` is the whole console: the `wdc65816` CPU and the
`snes-apu` sound module wired to `SnesBus` (memory map, DMA/HDMA, PPU,
joypads). It mirrors `Nes` and `GameBoy`:

- `Snes::new(rom)` loads a `.sfc`/`.smc` image (copier header optional)
  and rejects coprocessor boards (SA-1, DSP-2/3/4, ...) with
  `Error::UnsupportedCoprocessor`. DSP-1 boards run with `snes-dsp1`
  and Super FX boards with `snes-superfx` (see below).
- Super FX boards (Yoshi's Island, Star Fox, ...): `SnesBus::superfx`
  holds the GSU; its registers and cache sit at `$3000-$34FF`, the
  Game Pak RAM (size from the extended header, `$FFBD`) is the
  cartridge SRAM at `$70-$71` and `$6000-$7FFF`, and the ROM is mapped
  LoROM style and linearly at `$40-$5F`. The GSU is caught up to the
  master clock before each CPU instruction and each access to its
  registers or the Game Pak (on its own 21.477 MHz clock on PAL
  consoles); while it owns the ROM (`SCMR` RON) the SNES reads the
  dummy vectors, while it owns the RAM (RAN) RAM is open bus. Its IRQ
  goes to the CPU, and save states include it.
- `run_frame()` runs to the next VBlank (capped at two frame times),
  `framebuffer()` is `width()` x `height()` `0x00RRGGBB` pixels: 256
  wide, or 512 when a line of the frame is hi-res (BG modes 5/6 or
  pseudo hi-res); 224 lines, or 239 with overscan, doubled to 448/478
  when the frame is interlaced (both fields woven), `frame_rate()` is 60.0988 (NTSC) or
  50.007 (PAL).
- `set_buttons(port, mask)` with `snes_core::buttons`, `reset()` (the
  reset button: WRAM/VRAM kept), `power_cycle()`, `sram()`/`load_sram()`.
- `set_sample_rate(hz)`, `take_samples(&mut Vec<f32>)` (stereo
  interleaved) and `take_samples_mono`; `audio()` is the `SnesApu`.
- `save_state()` returns the whole machine as bytes (`retro-state`
  format, system tag `SNES`, version `STATE_VERSION`, CRC-32 of the
  ROM; the ROM is not stored) and `load_state(&data)` restores it, or
  fails with a `StateError` (other ROM, truncated, corrupt) leaving the
  machine untouched. The output sample rate is kept and audio buffered
  before the load is dropped. Tests: `cargo test -p snes-core --test
  save_state` (replays frames and audio bit for bit after a load).

Each CPU bus cycle advances the master clock by its access time (6, 8
or 12; internal cycles 6), reads sample 4 cycles before the end of the
cycle as in bsnes, general DMA runs right after the `MDMAEN` write and
HDMA time is paid after each cycle. The SPC700 is caught up before
every `$2140-$2143` access and once per frame (PAL master cycles are
rescaled, since the SPC700 has its own crystal).

### SNES test ROMs

`scripts/fetch-snes-testdata.sh` fetches Peter Lemon's (krom) prebuilt
test ROMs (https://github.com/PeterLemon/SNES, pinned commit, MSU-1
ROMs skipped) into `testdata/snes-peterlemon/`. Then:

```sh
cargo test --release -p snes-core --test peterlemon -- --nocapture
cargo run --release -p snes-core --example snes-screenshot -- rom.sfc out.png [frames] [hold]
```

`cpu_tests` runs the 23 `CPUTest/CPU` ROMs and reads PASS/FAIL from the
BG1 text map in VRAM (all 23 pass; `CPUMSC` gets a reset press after
its `STP` case, as its screen asks). `smoke_all_roms` runs every
fetched ROM for 120 frames (`SNES_SMOKE_FRAMES`, `SNES_FILTER`).
`screenshot_hashes` renders 12 PPU ROMs (BG maps, color math, HDMA,
windows, pseudo hi-res and Mode 5 interlace) for 120 frames and
compares each frame's size and FNV-1a hash with a recorded golden
value (the `snes-screenshot` example prints the same hash; look at its PNG
before updating an entry). `controller_latency_follows_pad` checks
that `ControllerLatency` turns white on the frame a button is pressed.

`cargo test --release -p snes-core --test gsu_suite -- --nocapture`
runs the Super FX ROMs in `CHIP/GSU`: `gsu_tests` reads PASS/FAIL of
the 31 `GSUTest` ROMs (one per GSU opcode group, plus cache injection)
from VRAM, and `gsu_demo_hashes` hashes the 27 `PlotPixel`, `PlotLine`
and `FillPoly` demos (2/4/8 BPP, 128/160/192 lines), whose frames
match the upstream screenshots.
All of them skip when the data is missing.

## SNES DSP-1 (snes-dsp1)

`snes-dsp1` is a high-level emulation of the DSP-1 math coprocessor
(Super Mario Kart, Pilotwings and about 15 other games): the command
set is implemented directly from the reverse-engineered fixed-point
routines, so no NEC uPD77C25 program or data ROM is needed. The few
data ROM words the routines read (powers of two, reciprocal seeds,
square roots, four constants) are rebuilt from formulas.

- `Dsp1::write_data`, `read_data`, `read_status` and `reset`: the DR
  and SR ports as the SNES sees them (16-bit words LSB first, RQM, DRS
  and DRC status bits, `$80` after a command, continuous raster).
- `decode(Dsp1Map, rom_size, addr)`: which port a 24-bit address hits
  on the LoROM (`$30-$3F:$8000-$FFFF`, or `$60-$6F:$0000-$7FFF` above
  1M) and HiROM (`$00-$1F:$6000-$7FFF`) boards.

`snes-core` uses it when the header's chipset says DSP: `SnesBus::dsp1`
holds the chip, `read`/`write`/DMA reach it at the decoded addresses,
and the reset button resets it. The header cannot tell DSP-1 from
DSP-2/3/4, so the single DSP-2/3/4 games (Dungeon Master, SD Gundam
GX, Top Gear 3000) are still rejected by title.

Results are ready immediately (no execution time) and the DSP-1/1A bug
of command `$28` is not modeled (the DSP-1B routine is used). Tests:
`cargo test -p snes-dsp1`, plus the `dsp1_*` tests of `snes-core`.

## SNES Super FX (snes-superfx)

`snes-superfx` emulates the GSU-1/GSU-2 ("Mario Chip") RISC
coprocessor instruction by instruction: R0-R15, SFR flags, the
`ALT1`/`ALT2`/`ALT3`, `TO`/`FROM`/`WITH` prefixes, the whole opcode
set (multiplies, `MERGE`, `GETxx`, loads/stores, `RAMB`/`ROMB`,
`LINK`, `LOOP`, `IBT`/`IWT`, `LM`/`SM`/`LMS`/`SMS`), the branch delay
slot, the 512-byte code cache (`CACHE`, `LJMP`, line fills, the SNES
window at `$3100-$32FF`), the ROM read buffer and RAM write buffer
delays, and `PLOT`/`RPIX`/`COLOR`/`CMODE` with both pixel caches for
2/4/8 bpp at heights 128/160/192 and the OBJ layout.

- `Gsu::read_io` / `write_io` / `peek_io`: the SNES ports
  `$3000-$34FF` with the GSU-2 mirrors; writing `$301F` starts the
  chip, reading `$3031` clears the IRQ.
- `Gsu::run(&mut impl GsuBus, master_cycles)`: catch-up execution in
  21.477 MHz master cycles (`CLSR` selects 10.74 or 21.48 MHz);
  `Gsu::step` runs one opcode byte.
- `GsuBus`: ROM and RAM reads/writes by offset (`GamePak` wraps two
  slices); the GSU decodes its own banks.
- `irq_line`, `running`, `rom_owned` / `ram_owned` (`SCMR` RON/RAN
  while `GO`), `ROM_VECTORS` (what the SNES reads from ROM meanwhile),
  and `retro_state::Snapshot` for save states.

Not modeled: the GSU waiting for the buses while the SNES owns them,
the `IL`/`IH` flags and exact cycle counts (approximate, from fullsnes
and bsnes). Tests: `cargo test -p snes-superfx`.

## Game Boy Advance (gba-core)

`gba_core::Gba` is the whole handheld: the `arm7tdmi` CPU wired to
`gba_core::Bus` (memory map, waitstates, interrupts, timers, DMA,
keypad) with the `gba-ppu`, `gba-apu` and `gba-save` chips. Same shape
as `GameBoy`: `Gba::new(rom)` (or `Gba::with_bios(rom, bios)` for a real
16 KiB BIOS), `run_frame()`, `framebuffer()` (240x160 `0x00RRGGBB`),
`set_buttons(mask)` with `gba_core::keypad` bits, `reset()`,
`frame_rate()` (59.7275), `set_audio_sample_rate(hz)`, `take_audio`,
`save_data()`/`load_save_data()`/`save_dirty()`/`clear_save_dirty()`
for the `.sav` file and `save_state()`/`load_state()` (system tag `GBA`).

Without a BIOS image the machine starts in the post-BIOS state and the
BIOS calls (SWI) are emulated: memory copies, decompressors, math,
affine setup, `Halt`/`IntrWait`/`VBlankIntrWait` and resets; the
interrupt dispatcher is a small stub at the real BIOS address, so BIOS
reads return the hardware latch values. The save chip is detected from
the ROM's library ID string; EEPROM size comes from the first DMA
request.

Test ROMs: `scripts/fetch-gba-testdata.sh` fetches Julian Smolka's
gba-tests (MIT, pinned) into `testdata/gba-tests/`; `cargo test -p
gba-core --test jsmolka` runs arm, thumb, memory, bios, nes and the four
save tests (result register `r12`/`r7`) and renders the three PPU
pictures to `target/gba-shots/`. `tests/games.rs` boots games from the
gitignored `roms/gba/` when present (smoke checks only, frames go to
`target/gba-shots/`).

Not modeled yet: the prefetch buffer beyond a one-cycle approximation,
DMA video capture, mid-line PPU register changes, serial/link, the
real-time clock and the BIOS sound driver calls.

## Save states

`retro-state` defines the save-state format shared by the cores: a
14-byte header (`RBXS`, a system tag, a layout version and the CRC-32 of
the ROM data) followed by each component's fields in a fixed order,
little endian. ROMs are never stored; the CRC makes a state load only
into the game it came from. Components implement `retro_state::Snapshot`
(`save` into a `StateWriter`, `load` from a `StateReader` with range
checks, so corrupt data returns `StateError` instead of panicking).

NES: `Nes::save_state() -> Vec<u8>` and
`Nes::load_state(&[u8]) -> Result<(), StateError>` cover the CPU, work
RAM, PPU (including the frame buffer), APU (including the resampler
phase, so replays are sample exact), controllers, PRG RAM, CHR RAM and
every mapper's registers. `load_state` decodes into a copy, so a failed
load leaves the machine untouched. `cargo test -p nes-core save_state`
runs the unit tests (a generated ROM, every mapper) and
`tests/save_state.rs` replays real ROMs from `testdata/`.

SNES: `Snes::save_state` / `Snes::load_state`, see "SNES system
(snes-core)" above.

## Dependencies

`chip8-core`, `mos6502`, `retro-state`, `sm83`, `spc700` and
`wdc65816` have no dependencies; `gb-apu`, `snes-dsp1` and
`snes-superfx` depend only
on `retro-state`, `nes-core` on `mos6502` and `retro-state`, `gb-core`
on `sm83`, `gb-apu` and `retro-state`, `snes-apu` on `spc700` and
`retro-state`, `snes-core` on `wdc65816`, `snes-apu`, `snes-dsp1` and
`retro-state`. `nes-frontend`
and `nes-web` use `nes-core`, `gb-core` and `snes-core`. Both desktop
frontends use
[`minifb`](https://crates.io/crates/minifb). It opens a window, takes a `u32`
framebuffer with integer scaling, and reports key state, which is everything a
64x32 monochrome display needs. It is much lighter than a `winit` + `pixels`
(wgpu) stack or SDL2, which needs a C library.

`nes-frontend` also uses [`cpal`](https://crates.io/crates/cpal) for sound:
it is the standard pure-Rust audio output crate (ALSA on Linux, CoreAudio on
macOS, WASAPI on Windows), needs only the system ALSA library on Linux, and
`minifb` has no audio. The sample queue between the emulator and the audio
callback is a `Mutex<VecDeque<f32>>` rather than a ring buffer crate.

`nes-frontend` also uses [`gilrs`](https://crates.io/crates/gilrs) for
gamepads: it is the standard pure-Rust gamepad crate (evdev + udev on Linux,
with SDL controller mappings so Xbox and PlayStation pads report the same
buttons), and `minifb` has no gamepad support. On Linux it needs `libudev`
at build time (`libudev-dev`; `udev` in `flake.nix`).

On Unix `nes-frontend` also uses [`libc`](https://crates.io/crates/libc)
(already built for `cpal`, `gilrs` and `minifb`) for `localtime_r`, the
local UTC offset of the slot menu's times: `std` has no time zone data,
and the `time` crate's local offset is unsound on multi-threaded Linux.
Elsewhere the menu shows UTC, labelled so.
