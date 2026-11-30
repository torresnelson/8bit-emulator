# 8bit-emulator

A multi-system 8-bit emulator written in Rust. The plan is to grow it one
machine at a time, each with its own well-tested core:

1. **CHIP-8** (this milestone): the interpreter core and a windowed frontend.
2. **MOS 6502** next, validated with Klaus Dormann's functional tests and
   Tom Harte's SingleStepTests, as the base for a full console later.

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
roms/                      your test ROMs (gitignored, not committed)
```

The core exposes `Chip8::step()` (one instruction), `Chip8::tick_timers()`
(call at 60 Hz), `Chip8::set_key()`, and `Chip8::display()`, so it can
be driven by any frontend or test harness.

## Development environment

With Nix flakes:

```sh
nix develop
```

This provides `cargo`, `rustc`, `clippy`, `rustfmt`, `rust-analyzer`,
`pkg-config` and the X11/Wayland libraries the frontend needs. It also sets
`LD_LIBRARY_PATH`, because minifb loads `libX11`, `libXcursor`, `libxkbcommon`,
`libwayland-client` and so on at runtime with `dlopen`. On NixOS, the window
will not open outside the dev shell unless those libraries can be found.

Without Nix, install a stable Rust toolchain (edition 2024, Rust 1.85 or newer)
and your distribution's X11/Wayland development packages.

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
`master`:

| Job | What it checks |
|-----|----------------|
| Repo checks | `scripts/check-repo.sh` |
| Rust | `cargo fmt --check`, clippy with `-D warnings`, tests, release build |
| Frontend smoke test | runs the release `chip8` binary on a tiny ROM for 3 s under Xvfb |
| Nix dev shell | `nix flake check` and the test suite inside `nix develop` |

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

## Dependencies

`chip8-core` has no dependencies. The frontend uses only
[`minifb`](https://crates.io/crates/minifb). It opens a window, takes a `u32`
framebuffer with integer scaling, and reports key state, which is everything a
64x32 monochrome display needs. It is much lighter than a `winit` + `pixels`
(wgpu) stack or SDL2, which needs a C library. Audio was left out so that no
audio crate (for example `cpal`) has to be added.
