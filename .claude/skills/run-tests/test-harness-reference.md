# Test Harness Reference: retrobox

Repository override for the global `run-tests` skill. This is a Rust cargo
workspace; there is no Python code or pytest here.

## Environment

- Preferred: `nix develop` from the repo root provides cargo, rustc,
  clippy, rustfmt, pkg-config, the X11/Wayland runtime libraries and
  `alsa-lib` and `udev` (needed to build `nes-frontend`, which uses `cpal` and `gilrs`; without
  Nix install `libasound2-dev`, `libudev-dev` and `pkg-config`), plus
  `xvfb-run` and `node` for the frontend checks.
  Flakes only see git-tracked files, so `flake.nix` must be committed.
- Fallback when `cargo` is not on `PATH`: prefix every command with

  ```sh
  nix shell nixpkgs#cargo nixpkgs#rustc nixpkgs#clippy nixpkgs#rustfmt nixpkgs#pkg-config -c
  ```

- Toolchain: stable Rust, edition 2024 (Rust 1.85 or newer).

## Test Roots

- `crates/<crate>/src/tests.rs`: unit tests (module `tests`).
- `crates/<crate>/tests/`: integration tests and reference suite runners.
- Third-party ROMs and suite data: `roms/`, `testdata/` (gitignored and
  possibly missing; runners must skip).
- `testdata/nestest/nestest.nes` and `testdata/nestest/nestest.log` (8991
  lines) feed `crates/nes-core/tests/nestest.rs`. Download commands are in
  `README.md` ("NES CPU: nestest"); CI fetches them before the Test step.
  `crates/nes-core/tests/render.rs` also uses `nestest.nes` (headless PPU
  rendering from the reset vector).
- `testdata/apu_test/*.nes` (blargg's `apu_test` single ROMs, fetched by
  `scripts/fetch-nes-testdata.sh apu_test`) feed
  `crates/nes-core/tests/apu_test.rs`; `testdata/mmc3_test_2/*.nes`
  (`fetch-nes-testdata.sh mmc3`) feed `tests/mmc3_test.rs`;
  `testdata/cpu_interrupts_v2/*.nes` and `testdata/ppu_vbl_nmi/*.nes`
  (`fetch-nes-testdata.sh cpu_interrupts ppu_vbl_nmi`, SHA-256
  checked) feed `tests/interrupt_test.rs`;
  `testdata/dmc_dma_during_read4/*.nes` and
  `testdata/sprdma_and_dmc_dma/*.nes` (`fetch-nes-testdata.sh
  dmc_dma`, SHA-256 checked) feed `tests/dmc_dma_test.rs`;
  `testdata/sprite_hit_tests/*.nes` and
  `testdata/sprite_overflow_tests/*.nes` (`fetch-nes-testdata.sh
  sprite_hit sprite_overflow`, SHA-256 checked) feed
  `tests/sprite_test.rs`;
  `testdata/ppu_open_bus/ppu_open_bus.nes` (`fetch-nes-testdata.sh
  ppu_open_bus`, SHA-256 checked) feeds `tests/ppu_open_bus.rs`;
  `testdata/accuracycoin/AccuracyCoin.nes` (`fetch-nes-testdata.sh
  accuracycoin`, SHA-256 checked) feeds `tests/accuracycoin.rs`;
  `testdata/{vbl_nmi_timing,blargg_ppu_tests,ppu_read_buffer,oam_read,oam_stress,cpu_dummy_writes,cpu_dummy_reads,cpu_exec_space,mmc3_test,mmc3_irq_tests}/`
  (`fetch-nes-testdata.sh ppu_timing`, SHA-256 checked) feed
  `tests/ppu_timing_test.rs`.
- 6502 suites (README "6502 test suites"), fetched by
  `scripts/fetch-6502-testdata.sh`: `testdata/klaus/` (Klaus Dormann
  functional test and the assembled decimal test, `decimal` target needs
  `dasm`) feeds `crates/mos6502/tests/klaus.rs`;
  `testdata/single-step/nes6502/` and `testdata/single-step/6502/`
  (SingleStepTests, about 1.1 GB each) feed
  `crates/mos6502/tests/single_step.rs`.
- `testdata/65816/v1/` (SingleStepTests 65816, about 2.8 GB, fetched by
  `scripts/fetch-65816-testdata.sh`) feeds
  `crates/wdc65816/tests/single_step.rs`; `--cases 1000` fetches only the
  first 1000 cases per file (about 300 MB) into
  `testdata/65816-first1000/v1/` (use it with `SST65816_DIR`).
- SM83 suites (README "SM83 CPU"), fetched by
  `scripts/fetch-sm83-testdata.sh` (`sst`, `cpu_instrs`, or file stems
  like `3e cb11`): `testdata/sm83/v1/` (SingleStepTests, about 160 MB)
  feeds `crates/sm83/tests/single_step.rs`; `testdata/cpu_instrs/`
  (Blargg's individual ROMs) feeds `crates/sm83/tests/cpu_instrs.rs`.
- Game Boy ROMs (README "Game Boy test ROMs"), fetched by
  `scripts/fetch-gb-testdata.sh` (`blargg`, `mooneye`, `acid2`, `sound`,
  `gambatte`): `testdata/gb-blargg/`, `testdata/mooneye/`,
  `testdata/acid2/`, `testdata/gb-sound/` and `testdata/gambatte/` feed
  `crates/gb-core/tests/{blargg,mooneye,acid2,sound,gambatte,system,save_state}.rs`
  (blargg also runs `testdata/cpu_instrs/`).
- `testdata/gba-tests/` (jsmolka gba-tests, fetched by
  `scripts/fetch-gba-testdata.sh`) feeds
  `crates/gba-core/tests/jsmolka.rs`; `crates/gba-core/tests/games.rs`
  and `tests/rom_header.rs` use commercial dumps from the gitignored
  `roms/gba/` (this checkout, then the main checkout) and skip without
  them. GBA frames go to `target/gba-shots/`.
- `testdata/spc700/v1/` (SingleStepTests `spc700`, about 80 MB, fetched
  by `scripts/fetch-spc700-testdata.sh`) feeds
  `crates/spc700/tests/single_step.rs`.
- The fetch scripts pin their upstream commits. The CI `suites` job runs
  all of the above plus the `snes-core` krom runners
  (`scripts/fetch-snes-testdata.sh`) except the 6502 suites with the data present (65816
  as `--cases 1000`) and `REQUIRE_TESTDATA=1`, which makes every runner's
  skip message a test failure. Set it locally to check the data is
  really there.

## Commands

| Purpose | Command |
|---------|---------|
| Full suite | `cargo test --workspace` |
| One crate | `cargo test -p chip8-core` (or `mos6502`, `nes-core`, `spc700`) |
| Filter by name | `cargo test -p mos6502 <substring>` |
| NES mapper unit tests | `cargo test -p nes-core -- uxrom cnrom axrom mmc2 mmc3 m227 mapper a12` |
| nestest golden log | `cargo test -p nes-core --test nestest -- --nocapture` |
| nestest by hand | `cargo run -p nes-core --example nestest -- testdata/nestest/nestest.nes [testdata/nestest/nestest.log]` |
| Ignored suite runners | `cargo test -p <crate> -- --ignored` |
| 6502 suite data | `scripts/fetch-6502-testdata.sh klaus sst` (plus `sst6502`; `nix shell nixpkgs#dasm -c scripts/fetch-6502-testdata.sh decimal`) |
| Klaus functional + decimal | `cargo test -p mos6502 --test klaus -- --nocapture` |
| SingleStepTests | `cargo test -p mos6502 --test single_step -- --nocapture` |
| SingleStepTests, some opcodes, all cases | `SST_OPCODE=6b,a9 SST_LIMIT=0 cargo test -p mos6502 --test single_step -- --nocapture` |
| 65816 unit tests | `cargo test -p wdc65816 --lib` |
| SingleStepTests 65816 | `cargo test -p wdc65816 --test single_step -- --nocapture` |
| SingleStepTests 65816, some opcodes, all cases | `SST_OPCODE=54,a9.e SST_LIMIT=0 cargo test -p wdc65816 --test single_step -- --nocapture` |
| SM83 suite data | `scripts/fetch-sm83-testdata.sh` (both; or `sst`, `cpu_instrs`, `3e cb11`) |
| SM83 unit tests | `cargo test -p sm83 --lib` |
| SM83 SingleStepTests | `cargo test -p sm83 --test single_step -- --nocapture` (`SST_OPCODE=3e,cb11`, `SST_LIMIT=n`, `SST_SM83_DIR`) |
| Blargg cpu_instrs | `cargo test -p sm83 --test cpu_instrs -- --nocapture` |
| GB test data | `scripts/fetch-gb-testdata.sh` (or `blargg`, `mooneye`, `acid2`, `sound`, `gambatte`) |
| Gambatte boot state hwtests | `cargo test -p gb-core --test gambatte -- --nocapture` (`GAMBATTE_FILTER=div/`) |
| Blargg dmg_sound / cgb_sound | `cargo test -p gb-core --test sound -- --nocapture` |
| GB system + ROM suites | `cargo test -p gb-core -- --nocapture` |
| Mooneye full list | `MOONEYE_ALL=1 cargo test -p gb-core --test mooneye -- --nocapture` (`MOONEYE_FILTER=timer/`) |
| GB screenshot (PNG) | `cargo run --release -p gb-core --example gb-screenshot -- <rom.gb> <frames> <out.png> [grey]` |
| ARM7TDMI unit tests + SingleStepTests | `cargo test -p arm7tdmi -- --nocapture` (data: `scripts/fetch-arm7tdmi-testdata.sh [arm_mrs ...]`, about 900 MB; all 2,250,000 cases in under a second; `SST_FILE=arm_mrs,thumb_bx`, `SST_LIMIT=n`, `SST_ARM7TDMI_DIR`) |
| SPC700 SingleStepTests | `cargo test -p spc700 --test single_step -- --nocapture` (filter: `SST_OPCODE=9e,cf`, `SST_LIMIT=<n>`) |
| GBA test data | `scripts/fetch-gba-testdata.sh` (jsmolka gba-tests -> `testdata/gba-tests/`) |
| GBA unit tests (PPU, APU, save chips, core) | `cargo test -p gba-ppu`, `cargo test -p gba-apu`, `cargo test -p gba-save`, `cargo test -p gba-core --lib` |
| GBA jsmolka suite | `cargo test -p gba-core --test jsmolka -- --nocapture` (arm, thumb, memory, bios, nes, save x4 pass/fail; ppu pictures to `target/gba-shots/`) |
| GBA game smoke runs | `cargo test --release -p gba-core --test games -- --nocapture` (`GBA_GAME_FRAMES=n`, default 1200; ROMs in `roms/gba/`; frames to `target/gba-shots/`, never commit them) |
| Refresh the worktree build seed | `scripts/dev --refresh-seed` (builds origin/master into `~/.cache/retrobox/seed`; new worktrees copy their `target/` from it) |
| Format check | `cargo fmt --all --check` |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` |
| NES input unit tests | `cargo test -p nes-frontend input::` |
| NES controls dump | `cargo run -p nes-frontend -- --print-controls [--input-config <file>]` |
| Frontend build | `cargo build -p chip8-frontend` (or `nes-frontend`) |
| NES test data | `scripts/fetch-nes-testdata.sh` (or `nestest`, `apu_test`, `mmc3`, `cpu_interrupts`, `ppu_vbl_nmi`, `dmc_dma`, `sprite_hit`, `sprite_overflow`, `ppu_open_bus`, `accuracycoin`, `ppu_timing`; `fetch-apu-testdata.sh` still works) |
| 65816 / SPC700 test data | `scripts/fetch-65816-testdata.sh [--cases 1000] [a9 a9.e]`, `scripts/fetch-spc700-testdata.sh` |
| CI suite job locally | `REQUIRE_TESTDATA=1 SST65816_DIR=$PWD/testdata/65816-first1000/v1 cargo test -p nes-core -p gb-core -p snes-core -p sm83 -p spc700 -p wdc65816 --test '*' -- --nocapture` (a few minutes with a warm build, mostly the SNES smoke run) |
| blargg apu_test | `cargo test -p nes-core --test apu_test -- --nocapture` |
| APU unit tests | `cargo test -p nes-core apu::` |
| NES save states | `cargo test -p nes-core save_state -- --nocapture` (unit tests plus `tests/save_state.rs` with the NES data present) |
| blargg mmc3_test_2 (MMC3) | `cargo test -p nes-core --test mmc3_test -- --nocapture` (ROMs in `testdata/mmc3_test_2/`, see README) |
| blargg cpu_interrupts_v2 + ppu_vbl_nmi | `cargo test --release -p nes-core --test interrupt_test -- --nocapture` (about 2.5 s release) |
| blargg dmc_dma_during_read4 + sprdma_and_dmc_dma | `cargo test --release -p nes-core --test dmc_dma_test -- --nocapture` (about 2 s release) |
| blargg sprite_hit_tests + sprite_overflow_tests | `cargo test --release -p nes-core --test sprite_test -- --nocapture` (about 1.5 s release) |
| blargg ppu_open_bus (PPU I/O latch bits and decay) | `cargo test --release -p nes-core --test ppu_open_bus -- --nocapture` (under 1 s release) |
| PPU timing audit (`vbl_nmi_timing`, `blargg_ppu_tests`, `ppu_read_buffer`, `oam_read`, `oam_stress`, `cpu_dummy_writes`, `cpu_dummy_reads`, `cpu_exec_space`, older `mmc3_test` and `mmc3_irq_tests`; every ROM's result pinned) | `cargo test --release -p nes-core --test ppu_timing_test -- --nocapture` (about 7 s release, 17 s in the test profile; `ppu_read_buffer` and `oam_stress` are the slow ones) |
| AccuracyCoin (all 22 menu pages, one `accuracycoin_*` test each; known failures pinned by exact result byte) | `cargo test --release -p nes-core --test accuracycoin -- --nocapture` (about 4 s release; one page: append its test name, for example `accuracycoin_dma_tests`) |
| NES headless render test | `cargo test -p nes-core --test render -- --nocapture` |
| NES screenshot / frame hash | `cargo run --release -p nes-core --example nes-screenshot -- <rom.nes> <frames> <out.ppm> [start@61-63]` |
| nes-web unit tests | `cargo test -p nes-web` |
| SNES APU unit tests | `cargo test -p snes-apu` (DSP only: `cargo test -p snes-apu dsp::`) |
| SNES APU system (SPC700 + APU) | `cargo test -p snes-apu --test system -- --nocapture` (renders `testdata/spc/*.spc` if present) |
| SNES test data | `scripts/fetch-snes-testdata.sh` (krom's ROMs -> `testdata/snes-peterlemon/`) |
| SNES system + ROM runners | `cargo test --release -p snes-core -- --nocapture` (`SNES_FILTER=PPU/`, `SNES_SMOKE_FRAMES=300`) |
| SNES screenshot (PNG) | `cargo run --release -p snes-core --example snes-screenshot -- <rom.sfc> <out.png> [frames] [start@60-65]` |
| SPC to WAV | `cargo run --release -p snes-apu --example spc_play -- <file.spc> <out.wav> [seconds]` |
| SPC700 unit tests | `cargo test -p spc700 --lib` |
| SNES DSP-1 (HLE) unit tests | `cargo test -p snes-dsp1` |
| SNES Super FX (GSU) unit tests | `cargo test -p snes-superfx` |
| SNES Super FX board (synthetic GSU cartridge) | `cargo test -p snes-core --test superfx`, plus `cargo test -p snes-core --lib superfx` |
| SNES Super FX test ROMs (krom) | `cargo test --release -p snes-core --test gsu_suite -- --nocapture` (31 `GSUTest` PASS/FAIL ROMs plus 27 plot/fill demo hashes, `SNES_FILTER=XOR`; data under `testdata/snes-peterlemon/CHIP/GSU/`) |
| SNES save states | `cargo test -p snes-core --test save_state` (ROM cases skip without `testdata/snes-peterlemon/`); component round trips: `cargo test -p snes-apu state`, `cargo test -p snes-dsp1 state` |
| Save-state encoding unit tests | `cargo test -p retro-state` |
| nes-web wasm lint | `cargo clippy -p nes-web --target wasm32-unknown-unknown -- -D warnings` |
| Changelog fragments | `bash scripts/changelog.sh check` (also in `scripts/check-repo.sh`); script tests: `bash scripts/test-changelog.sh` |
| Web site build | `bash scripts/build-web.sh` (-> `target/web`) |
| Web end to end (Node + Chromium) | `bash scripts/web-check.sh <rom.nes> [out-dir]` (runs `scripts/dev` itself for the build and Node; Playwright Chromium comes from nixpkgs; screenshots in `target/web-check`) |
| NES frontend smoke (Xvfb) | `scripts/dev cargo build --release -p nes-frontend`, then `scripts/dev bash scripts/smoke-frontend.sh target/release/nes testdata/nestest/nestest.nes 5` (expect `ran ... under Xvfb`) |

A change is verified only when the format check, lint and full suite all
pass. Also run `bash scripts/check-repo.sh` when touching `.claude/` or any
docs. CI (`.github/workflows/ci.yml`) runs all of these plus an Xvfb
frontend smoke test (`scripts/smoke-frontend.sh <binary> <rom> [secs]`)
for `chip8` and `nes`, with nestest and Klaus data fetched;
its `suites` job runs the reference suites of the NES, GB, SNES, SM83,
SPC700 and 65816 cores with cached, pinned data and `REQUIRE_TESTDATA=1`;
`.github/workflows/nix.yml` checks the dev shell when the flake changes;
`.github/workflows/suites.yml` runs all suites incl. every SingleStepTests
case weekly and when `crates/mos6502` changes.

## Change-To-Test Mapping

| Changed paths | Run first |
|---------------|-----------|
| `crates/chip8-core/**` | `cargo test -p chip8-core`, then the full suite |
| `crates/chip8-frontend/**` | `cargo clippy -p chip8-frontend --all-targets -- -D warnings` |
| `crates/mos6502/**` | `cargo test -p mos6502` with the 6502 suite data present (`SST_LIMIT=0` for CPU semantics changes), then `cargo test -p nes-core` (nestest, and `interrupt_test`, `dmc_dma_test` and `accuracycoin` for interrupt, timing or DMA changes), then the full suite |
| `crates/wdc65816/**` | `cargo test -p wdc65816` with the 65816 data present (`SST_LIMIT=0` for CPU semantics changes), then the full suite |
| `scripts/fetch-6502-testdata.sh` | `bash scripts/fetch-6502-testdata.sh klaus a9`, then `cargo test -p mos6502 -- --nocapture` |
| `crates/sm83/**` | `cargo test -p sm83` with the SM83 suite data present (`--nocapture` to see the counts), then the full suite |
| `scripts/fetch-sm83-testdata.sh` | `bash scripts/fetch-sm83-testdata.sh 3e cb11 cpu_instrs`, then `cargo test -p sm83 -- --nocapture` |
| `crates/gb-core/**`, `scripts/fetch-gb-testdata.sh` | `cargo test -p gb-core -- --nocapture` with the GB data present, then the full suite |
| `crates/arm7tdmi/**` | `cargo test -p arm7tdmi -- --nocapture` with `testdata/arm7tdmi/v1` present (all 45 files must pass), then the full suite |
| `crates/gba-ppu/**`, `crates/gba-apu/**`, `crates/gba-save/**`, `crates/gba-core/**`, `scripts/fetch-gba-testdata.sh` | the crate's `cargo test -p <crate>`, then `cargo test -p gba-core -- --nocapture` with `testdata/gba-tests/` present (all jsmolka ROMs pass) and, if `roms/gba/` exists, the release game smoke run with a look at the screenshots, then the full suite |
| `crates/spc700/**` | `cargo test -p spc700` with `testdata/spc700/v1` present (all 256,000 cases), then the full suite |
| `crates/nes-core/**` | `cargo test -p nes-core` with nestest data present, then the full suite |
| `crates/nes-core/src/apu.rs`, `src/apu/` | `cargo test -p nes-core apu::` and `--test apu_test` with the data present, then the full suite |
| DMA in `crates/nes-core/src/lib.rs` (`NesBus::dma_cycle`), the DMC reader | `cargo test --release -p nes-core --test dmc_dma_test --test accuracycoin --test interrupt_test -- --nocapture` with the data present (`sprdma_and_dmc_dma` pins the get/put parity, `dma_4016_read` the repeated reads), then the full suite |
| `scripts/fetch-apu-testdata.sh`, `scripts/fetch-nes-testdata.sh` | `bash scripts/fetch-nes-testdata.sh`, then `REQUIRE_TESTDATA=1 cargo test -p nes-core -- --nocapture` |
| `scripts/fetch-65816-testdata.sh`, `scripts/fetch-spc700-testdata.sh` | run the script into a scratch copy of `scripts/` (see the CI suite job), then the CI suite job command; a pinned revision change refreshes the CI cache |
| `crates/nes-core/src/mapper/**`, `crates/nes-core/src/cartridge.rs` | `cargo test -p nes-core mapper` plus `uxrom`, `cnrom`, `m227` (or the new board's name), then `cargo test -p nes-core` (nestest and render hashes must stay unchanged) |
| `crates/nes-core/src/ppu.rs` | also `--test render`, `--release --test sprite_test`, `--release --test ppu_open_bus`, `--release --test ppu_timing_test` and `--release --test accuracycoin` (its PPU pages pin known failures by exact result byte: update the expectation of a test a fix makes pass); if a rendering change is intended, re-check pictures with the `nes-screenshot` example and update the hashes in `tests/render.rs` |
| `crates/nes-frontend/**` | `cargo test -p nes-frontend`, clippy for the crate, then the Xvfb smoke run |
| `crates/snes-apu/**` | `cargo test -p snes-apu`, then `cargo test --release -p snes-core` (the APU drives `Snes`), then the full suite |
| `crates/retro-state/**` | `cargo test -p retro-state`, then the full suite (every core's save states use it) |
| `crates/snes-superfx/**` | `cargo test -p snes-superfx`, then `cargo test --release -p snes-core --test gsu_suite -- --nocapture` (all 31 `GSUTest` ROMs PASS, 27 demo hashes), then the full suite |
| `crates/snes-dsp1/**` | `cargo test -p snes-dsp1`, then `cargo test --release -p snes-core` (its `dsp1_*` tests drive the chip through `SnesBus`), then the full suite |
| `crates/snes-core/**`, `crates/wdc65816/**`, `scripts/fetch-snes-testdata.sh` | `cargo test --release -p snes-core -- --nocapture` with `testdata/snes-peterlemon/` present (23 CPU tests PASS), screenshots of changed PPU areas, then the full suite |
| `crates/nes-web/**`, `web/**`, `scripts/build-web.sh`, `scripts/web-*` | `cargo test -p nes-web`, the wasm clippy, then `scripts/web-check.sh <rom>` and read the screenshots |
| `.github/workflows/ci.yml` | `nix shell nixpkgs#actionlint -c actionlint .github/workflows/ci.yml` |
| `Cargo.toml`, `Cargo.lock` | full suite and lint |
| `scripts/dev` | `scripts/dev --refresh-seed`, then a fresh worktree from origin/master: its first `scripts/dev cargo build -v --workspace --all-targets` must show registry crates as `Fresh` |
| `flake.nix` | `nix-instantiate --parse flake.nix > /dev/null`, `nix flake check --no-build`, then any `scripts/dev` command (re-evaluates the shell) |

## Known Outcomes

Every test in the workspace passes; `cargo test` prints the per-binary
counts, which change with each slice and are not listed here. The
counts below are fixed by the suite data. Without data every runner
prints `skipping ...` and passes (`REQUIRE_TESTDATA=1` turns the skip
into a failure).

- `chip8-core`: unit tests only.
- `mos6502`: unit tests plus `tests/klaus.rs` and
  `tests/single_step.rs`. With the data present (check with
  `--nocapture`): the functional test reaches the success trap `$3469`
  after 30,646,177 instructions (about 1.5 s), the decimal test ends with
  `ERROR = 0` (about 0.9 s), and SingleStepTests pass every case of all
  244 non-`JAM` opcodes in both `nes6502` and `6502` (default 1000 cases
  per file: about 7 s per variant on 4 cores; `SST_LIMIT=0`: 2,440,000
  cases per variant, about 5 s each on 12 cores). The `JAM` opcodes are
  skipped by design. Without data each prints `skipping ...` and passes.
- `wdc65816`: unit tests plus `tests/single_step.rs`. With the data present, SingleStepTests pass all 512 files
  (5,080,400 cases with `SST_LIMIT=0`, about 2.5 s on 12 cores; default
  1000 per file about 1.2 s), comparing registers, RAM and every bus
  cycle; the `--cases 1000` data set gives 508,400 / 508,400 (about
  0.6 s). Without data it prints `skipping SingleStepTests 65816: ...`.
- `sm83`: unit tests plus `tests/single_step.rs` and
  `tests/cpu_instrs.rs`. With the data present:
  SingleStepTests pass 498,000 / 498,000 cases in 498 files (about
  0.2 s; `10` STOP and `76` HALT are skipped by design, the suite
  models them as one-byte no-ops), and all 11 `cpu_instrs` ROMs print
  `Passed` (about 0.9 s). Without data each prints `skipping ...` and
  passes.
- `gb-core`: unit tests in `src/` plus the integration tests in
  `tests/` (`system.rs`, `blargg.rs`, `mooneye.rs`, `sound.rs`,
  `acid2.rs`, `gambatte.rs`, `save_state.rs`). With the
  data present every ROM suite passes in full, with no expected
  failures left: Blargg `cpu_instrs`, `instr_timing`, `mem_timing`,
  `mem_timing-2` and the 11 individual `cpu_instrs`; Mooneye
  acceptance 75 / 75 and misc 8 / 8 (also with `MOONEYE_ALL=1`, which
  prints `failed (0)` for both); `dmg_sound`/`cgb_sound` 24 / 24
  single ROMs; Gambatte 22 / 22 runs (`KNOWN_FAIL` is empty); both
  acid2 images match pixel for pixel; the smoke run plays every
  downloaded ROM (156) for 60 frames without a CPU error.
- `spc700`: unit tests plus `tests/single_step.rs`. With the data present it passes 256,000 / 256,000 cases (all
  256 opcodes: registers, RAM, cycle count and every bus cycle) in about
  0.5 s; without it, it prints `skipping SingleStepTests spc700: ...`.
- `nes-core`: unit tests (including the mapper tests, the A12/IRQ
  wiring checks with a probe mapper, the APU tests in
  `src/apu/tests.rs` and the save-state tests in
  `src/tests/save_state.rs`) plus `tests/nestest.rs`,
  `tests/render.rs`, `tests/apu_test.rs`, `tests/mmc3_test.rs`,
  `tests/interrupt_test.rs`, `tests/dmc_dma_test.rs`,
  `tests/sprite_test.rs`, `tests/ppu_open_bus.rs`,
  `tests/ppu_timing_test.rs`, `tests/accuracycoin.rs` and
  `tests/save_state.rs` (replay of nestest,
  `mmc3_test_2/4-scanline_timing` and `apu_test/4-jitter`, about 1 s).
  With the data present, `blargg_apu_test` passes all 8 `apu_test`
  ROMs (about 0.5 s in debug); without it, it prints
  `skipping apu_test: ...`. `mmc3_test_2` passes all 6 ROMs
  (`6-MMC3_alt` as NES 2.0 submapper 4, `4-scanline_timing` since
  the IRQ is polled on the penultimate CPU cycle); the runner keeps an
  expected result per ROM and fails if one flips either way.
  `interrupt_test` passes all 5 `cpu_interrupts_v2` and all 10
  `ppu_vbl_nmi` ROMs, with the same exact expected-result list (an
  expected failure records its code and full text).
  `ppu_timing_test` runs 32 ROMs with each result pinned: all pass
  except three that cannot pass here by design: `power_up_palette`
  (code 2, blargg's own console's power-up palette),
  `mmc3_irq_tests/5.MMC3_rev_A` (code 3, the mapper is revision B)
  and `mmc3_test/6-MMC6` (code 3, MMC6 IRQ not modeled). `accuracycoin`
  runs all 22 AccuracyCoin menu pages (23 tests with the DMA page on
  the late CPU revision, about 4 s release): all 152 results pass,
  each pinned by exact result byte (README "AccuracyCoin" table),
  none skipped. With the data present,
  `nestest_matches_golden_log` matches all 8991 lines (registers, cycles
  and the PPU scanline/dot column) and ends with `$02 = $03 = $00` (about
  0.02 s); without it, it prints `skipping nestest: ...` and passes.
  `nestest_menu_and_all_tests_pass_on_screen` renders 300 frames (about
  2 s in debug) and compares two recorded frame hashes; without the ROM it
  prints `skipping render test: ...`. Run with `--nocapture` to tell the
  cases apart.
- `nes-frontend`: unit tests (input mapping, config parsing, gamepad
  slots, 3x scaling, argument parsing, audio rate control, underrun
  fade, latency). The Xvfb smoke run
  exits 124 (still running after the timeout) when the window opens and
  frames run; exit 1 with a message means a load or window error. Without
  an audio device it prints one `warning: no audio output (...)` line
  (plus any ALSA library messages) and still exits 124.
- `nes-web`: unit tests (among them RGBA palette byte order, rendering
  and audio of a generated NROM image, C ABI round trip). `scripts/web-check.sh`
  with SMB3: about 2.2 ms per frame, about 799 samples per frame at
  48 kHz, then five viewport screenshots with the title screen and
  the canvas at about 89% of the height on landscape phones.
- `snes-apu`: unit tests (S-DSP tests in `src/dsp/tests.rs`; memory
  map, timer, port and audio output tests in `src/tests.rs`) plus
  `tests/system.rs` (IPL boot and upload protocol, BRR voice, catch-up
  conversion, SPC load/save/errors), in well under a second. `spc_files_in_testdata_render` prints `skipping ...` without
  `testdata/spc/`. The round-trip test leaves a generated
  `target/tmp/square.spc` for trying `spc_play`.
- `snes-core`: `tests/system.rs` (hand-assembled ROM tests: cycle
  costs, NMI, DMA, STP/reset, APU ports, audio, frame size) and
  `tests/peterlemon.rs` (`cpu_tests`: all 23 krom CPU ROMs PASS in
  about 1 s release; `smoke_all_roms`: 155 ROMs (58 Super FX) x 120
  frames in about 65 s release; `screenshot_hashes`: 12 eye-checked PPU ROMs, frame
  size and FNV-1a hash after 120 frames, including 512x224 pseudo
  hi-res and 512x448 interlace; `controller_latency_follows_pad`)
  and `tests/gsu_suite.rs` (`gsu_tests`: the 31 krom Super FX
  `GSUTest` ROMs, PASS/FAIL read from VRAM like `cpu_tests`, all 31
  PASS with an empty `KNOWN_FAILURES` list that must stay exact;
  `gsu_demo_hashes`: the
  27 `PlotPixel`/`PlotLine`/`FillPoly` demos, hashes checked against
  the upstream PNGs; about 15 s together).
  The ROM runners print `skipping ...` without data. A changed hash
  prints the new value: inspect the `snes-screenshot` example's PNG
  before updating the golden.
- `snes-superfx`: unit tests (moves and prefixes, ALU flags,
  shifts, multiplies, branches with delay slot, `LINK`/`JMP`/`LJMP`/
  `LOOP`, RAM loads/stores, ROM buffer, code cache and SNES window,
  `STOP`/IRQ, I/O mirrors, timing, plots at every depth and height,
  transparency/dither, random programs, save states), in milliseconds.
- `snes-dsp1`: unit tests (tables, fixed-point primitives, every
  command, the DR/SR byte protocol including continuous raster, freeze
  and a random byte stream, address decoding), in milliseconds.
- `arm7tdmi`: unit tests plus `tests/single_step.rs`. With
  `testdata/arm7tdmi/v1` present it passes all 45 files, 2,250,000 /
  2,250,000 cases, in under a second.
- `gba-core`: unit tests plus `tests/jsmolka.rs`, `tests/games.rs`
  and `tests/rom_header.rs`. With `testdata/gba-tests/` present all 10
  jsmolka tests pass (arm, thumb, memory, bios, nes, the 4 save types
  and the 3 PPU pictures in `target/gba-shots/`); the game runners
  skip without `roms/gba/`.
- `gb-apu`, `gba-ppu`, `gba-apu`, `gba-save`, `retro-state`: unit
  tests only.
- `chip8-frontend`: no tests. Running it needs a display and the dev shell
  (`LD_LIBRARY_PATH`), so it is not part of automated runs.

## Hangs

Unit tests run in milliseconds. A hang usually means an emulation loop
without an instruction cap (for example waiting on `FX0A`, or a ROM's
infinite success loop); always bound test loops by instruction count.
NES tests should bound loops by frames: `Nes::run_frame` always returns
(the PPU advances even while the CPU spins), unless the CPU errors.
