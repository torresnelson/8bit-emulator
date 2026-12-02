//! Save-state tests on a generated ROM (no test data needed) and on
//! every mapper.

use alloc::vec::Vec;

use retro_state::{
    HEADER_SIZE as STATE_HEADER_SIZE, StateHeader, StateReader, StateWriter, system,
};

use super::*;

/// Address of the NMI handler in [`PROGRAM`].
const NMI: u16 = 0x8022;

/// Turns on NMI, rendering, pulse 1 and noise, then spins. The NMI
/// handler changes the pulse and noise periods, the backdrop color and
/// the scroll every frame and reads controller 1 into `$01`.
const PROGRAM: &[u8] = &[
    0x78, // $8000 SEI
    0xA2, 0xFF, // LDX #$FF
    0x9A, // TXS
    0xA9, 0x0F, 0x8D, 0x15, 0x40, // LDA #$0F, STA $4015
    0xA9, 0xBF, 0x8D, 0x00, 0x40, // LDA #$BF, STA $4000
    0xA9, 0x3F, 0x8D, 0x0C, 0x40, // LDA #$3F, STA $400C
    0xA9, 0x80, 0x8D, 0x00, 0x20, // LDA #$80, STA $2000
    0xA9, 0x1E, 0x8D, 0x01, 0x20, // LDA #$1E, STA $2001
    0xE6, 0x10, // $801D INC $10
    0x4C, 0x1D, 0x80, // JMP $801D
    0xE6, 0x00, // $8022 INC $00
    0xA5, 0x00, // LDA $00
    0x8D, 0x02, 0x40, // STA $4002
    0x8D, 0x0E, 0x40, // STA $400E
    0xA9, 0x09, 0x8D, 0x03, 0x40, // LDA #$09, STA $4003
    0x8D, 0x0F, 0x40, // STA $400F
    0xA9, 0x3F, 0x8D, 0x06, 0x20, // LDA #$3F, STA $2006
    0xA9, 0x00, 0x8D, 0x06, 0x20, // LDA #$00, STA $2006
    0xA5, 0x00, 0x29, 0x3F, 0x8D, 0x07, 0x20, // LDA $00, AND #$3F, STA $2007
    0xA9, 0x01, 0x8D, 0x16, 0x40, // LDA #$01, STA $4016
    0xA9, 0x00, 0x8D, 0x16, 0x40, // LDA #$00, STA $4016
    0xAD, 0x16, 0x40, 0x85, 0x01, // LDA $4016, STA $01
    0xA5, 0x00, 0x8D, 0x05, 0x20, // LDA $00, STA $2005
    0x8D, 0x05, 0x20, // STA $2005
    0x40, // RTI
];

/// NROM-128 image running [`PROGRAM`].
fn rom() -> Vec<u8> {
    let mut data = ines(1, 1, 0, 0);
    let start = prg_offset(0);
    data[start..start + PROGRAM.len()].copy_from_slice(PROGRAM);
    assert_eq!(PROGRAM[usize::from(NMI - 0x8000)], 0xE6, "NMI label");
    let vectors = prg_offset(PRG_UNIT - 6);
    data[vectors..vectors + 2].copy_from_slice(&NMI.to_le_bytes());
    data[vectors + 2..vectors + 4].copy_from_slice(&0x8000u16.to_le_bytes());
    data[vectors + 4..vectors + 6].copy_from_slice(&0x8000u16.to_le_bytes());
    data
}

/// A machine running [`rom`], stopped mid-frame with no audio queued.
fn running_nes() -> Nes {
    let mut nes = Nes::from_ines(&rom()).unwrap();
    for _ in 0..5 {
        nes.run_frame().unwrap();
    }
    for _ in 0..1000 {
        nes.step().unwrap();
    }
    nes.take_audio(&mut Vec::new());
    nes
}

/// Frame hashes (FNV-1a), audio sample bits and the frame counter at
/// `$00` over `frames` frames, pressing A on odd frames.
fn record(nes: &mut Nes, frames: u8) -> (Vec<u64>, Vec<u32>, u8) {
    let mut hashes = Vec::new();
    let mut audio = Vec::new();
    let mut samples = Vec::new();
    for frame in 0..frames {
        nes.set_buttons(0, if frame & 1 != 0 { buttons::A } else { 0 });
        nes.run_frame().unwrap();
        hashes.push(
            nes.frame_buffer()
                .iter()
                .fold(0xCBF2_9CE4_8422_2325u64, |h, &b| {
                    (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3)
                }),
        );
        nes.take_audio(&mut samples);
        audio.extend(samples.drain(..).map(f32::to_bits));
    }
    (hashes, audio, nes.bus.peek(0x00))
}

#[test]
fn save_state_replays_identically() {
    let mut nes = running_nes();
    let state = nes.save_state();
    let original = record(&mut nes, 20);
    // The program really changes the picture and makes sound.
    assert!(original.0.windows(2).any(|w| w[0] != w[1]));
    assert!(original.1.iter().any(|&s| f32::from_bits(s).abs() > 0.01));

    nes.load_state(&state).unwrap();
    assert_eq!(nes.save_state(), state, "load then save is not identity");
    assert_eq!(record(&mut nes, 20), original);

    let mut fresh = Nes::from_ines(&rom()).unwrap();
    fresh.load_state(&state).unwrap();
    assert_eq!(record(&mut fresh, 20), original);
}

/// Offset of the PPU's sprite state within the PPU's save state: the
/// registers, memories, position and background pipeline before it.
const PPU_SPRITE_STATE_OFFSET: usize = 4430;
/// Size of the PPU's sprite state before version 7: 8 sprites of 5
/// bytes, a count and 8 fetch addresses.
const LEGACY_SPRITE_STATE_LEN: usize = 8 * 5 + 1 + 8 * 2;

/// Range of the PPU's sprite state (version 7 layout) in `nes`'s save
/// state.
fn ppu_sprite_state(nes: &Nes) -> core::ops::Range<usize> {
    let mut w = StateWriter::new();
    nes.bus.ppu.save(&mut w);
    let len = w.len() - PPU_SPRITE_STATE_OFFSET - SCREEN_WIDTH * SCREEN_HEIGHT;
    let ppu = STATE_HEADER_SIZE + 2 + 5 + 8 + 2 + 2 + RAM_SIZE + 3 + 6;
    let start = ppu + PPU_SPRITE_STATE_OFFSET;
    start..start + len
}

/// Bytes of PPU state version 9 added at the end of the state.
const V9_PPU_SIZE: usize = 8 + 2;
/// Bytes of PPU state version 10 added after it.
const V10_PPU_SIZE: usize = 1;
/// Bytes of PPU state version 11 added after it.
const V11_PPU_SIZE: usize = 1;

/// `state` (current version) rewritten in the layout of `version` 1
/// to 10: version 10 lacked the `PPUDATA` write delay (a `u8` at the
/// end; nothing is pending in the running machine), version 9 lacked the PPU's skipped dot flag (a bool at the
/// end, which older layouts load as clear), version 8 lacked the PPU state at the end (the ages of the
/// I/O latch bits, a waiting `PPUDATA` read: older layouts load it as
/// zeros), version 7 lacked
/// the PPU's `PPUADDR` and `PPUDATA` delays and
/// address bus latches (four `u8`s at the end; nothing is pending in
/// the running machine, as older layouts assume), before version 7 the PPU's sprite state (at `sprites`) was the
/// sprites selected at dot 257 (here none, which loads as transparent
/// units), version 5 lacked the internal data bus (a `u8` after the
/// `$4016` output register; the running machine's equals its open bus,
/// which older layouts load it from), version 4 lacked the `$4016`
/// output register (a `u8` after the DMC disable delay; the running
/// machine's is 0, like its OUT0, so the older layouts' derived value
/// matches), version 3 lacked the DMC disable delay (a `u8` after the
/// `PPUDATA` flag), version 2 stored DMC stall cycles (a `u32`, always
/// 0 between steps) where version 3 stores the pending DMC DMA flag,
/// the DMC start delay and whether the last cycle read `PPUDATA`, and
/// version 1 also lacked the CPU's NMI line level and poll result, two
/// bools after the registers, NMI latch and IRQ line.
fn downgrade(state: &[u8], sprites: core::ops::Range<usize>, version: u16) -> Vec<u8> {
    let cpu_end = STATE_HEADER_SIZE + 2 + 5 + 8 + 2;
    let dmc = cpu_end + 2 + RAM_SIZE + 3;
    assert_eq!(state[dmc..dmc + 4], [0; 4], "nothing pending at the save");
    assert_eq!(state[dmc + 4], 0, "`$4016` register");
    assert_eq!(state[dmc + 5], state[dmc - 3], "internal bus = open bus");
    assert!(version < 11);
    let mut old = state.to_vec();
    old[8..10].copy_from_slice(&version.to_le_bytes());
    old.truncate(old.len() - V11_PPU_SIZE);
    if version == 10 {
        return old;
    }
    old.truncate(old.len() - V10_PPU_SIZE);
    if version == 9 {
        return old;
    }
    old.truncate(old.len() - V9_PPU_SIZE);
    if version == 8 {
        return old;
    }
    let v8 = old.len() - 4;
    assert_eq!(old[v8..v8 + 2], [0; 2], "PPU delays");
    old.truncate(v8);
    if version == 7 {
        return old;
    }
    old.splice(sprites, [0; LEGACY_SPRITE_STATE_LEN]);
    if version == 6 {
        return old;
    }
    old.remove(dmc + 5);
    if version == 5 {
        return old;
    }
    old.remove(dmc + 4);
    if version == 4 {
        return old;
    }
    if version == 3 {
        old.remove(dmc + 3);
        return old;
    }
    old.splice(dmc..dmc + 4, [0; 4]);
    if version == 1 {
        old.drain(cpu_end..cpu_end + 2);
    }
    old
}

#[test]
fn version_1_to_10_states_still_load() {
    let nes = running_nes();
    let state = nes.save_state();
    let sprites = ppu_sprite_state(&nes);
    // Older layouts load the version 9 to 11 PPU state at the end as
    // zeros (version 9 only the version 10 and 11 state, version 10
    // only the version 11 state); before version 8 they cannot know the address bus latches (the
    // 2 bytes before it), before version 7 the sprite evaluation
    // state: compare the rest.
    let v11 = state.len() - V11_PPU_SIZE;
    let v10 = v11 - V10_PPU_SIZE;
    let v9 = v10 - V9_PPU_SIZE;
    let known = |s: &[u8], version: u16| {
        let end = match version {
            10.. => v11,
            9 => v10,
            8 => v9,
            _ => v9 - 2,
        };
        if version >= 7 {
            s[..end].to_vec()
        } else {
            [&s[..sprites.start], &s[sprites.end..end]].concat()
        }
    };
    for version in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10] {
        let mut loaded = Nes::from_ines(&rom()).unwrap();
        loaded
            .load_state(&downgrade(&state, sprites.clone(), version))
            .unwrap();
        // The derived values match what the running machine had.
        assert_eq!(loaded.cpu.interrupt_state(), nes.cpu.interrupt_state());
        let saved = loaded.save_state();
        assert_eq!(saved.len(), state.len(), "version {version}");
        assert_eq!(
            known(&saved, version),
            known(&state, version),
            "version {version}"
        );
        let zeros = match version {
            10.. => v11,
            9 => v10,
            _ => v9,
        };
        assert!(saved[zeros..].iter().all(|&b| b == 0), "version {version}");
    }
}

#[test]
fn save_state_header_and_size() {
    let nes = running_nes();
    let state = nes.save_state();
    let header = StateHeader::parse(&state).unwrap();
    assert_eq!(header.system, system::NES);
    assert_eq!(header.version, SAVE_STATE_VERSION);
    assert_eq!(header.rom_fingerprint, nes.bus.cartridge.rom_fingerprint());
    // Neither ROM is stored: about 2K RAM, 4K VRAM, 60K frame buffer and
    // 8K PRG RAM.
    assert!(state.len() < 80 * 1024, "state is {} bytes", state.len());
}

#[test]
fn load_state_rejects_other_rom_and_leaves_machine_untouched() {
    let saved = running_nes().save_state();
    let mut other_rom = rom();
    other_rom[prg_offset(0x1000)] ^= 1;
    let mut other = Nes::from_ines(&other_rom).unwrap();
    other.run_frame().unwrap();
    let before = other.save_state();
    assert!(matches!(
        other.load_state(&saved),
        Err(StateError::RomMismatch { .. })
    ));
    assert_eq!(other.save_state(), before);
}

#[test]
fn load_state_rejects_bad_headers() {
    let mut nes = running_nes();
    let state = nes.save_state();
    let mut bad = state.clone();
    bad[0] = b'X';
    assert_eq!(nes.load_state(&bad), Err(StateError::BadMagic));
    let mut bad = state.clone();
    bad[4..8].copy_from_slice(&system::GB);
    assert!(matches!(
        nes.load_state(&bad),
        Err(StateError::WrongSystem { .. })
    ));
    let mut bad = state.clone();
    bad[8..10].copy_from_slice(&(SAVE_STATE_VERSION + 1).to_le_bytes());
    assert!(matches!(
        nes.load_state(&bad),
        Err(StateError::UnsupportedVersion { .. })
    ));
    let mut long = state.clone();
    long.push(0);
    assert!(matches!(nes.load_state(&long), Err(StateError::Invalid(_))));
    assert_eq!(nes.save_state(), state);
}

#[test]
fn load_state_rejects_truncated_data_atomically() {
    let mut nes = running_nes();
    let state = nes.save_state();
    for len in (0..64).chain((64..state.len()).step_by(997)) {
        assert_eq!(
            nes.load_state(&state[..len]),
            Err(StateError::Truncated),
            "length {len}"
        );
    }
    // The failed loads, including partly decoded ones, changed nothing.
    let mut reference = running_nes();
    assert_eq!(nes.save_state(), state);
    assert_eq!(record(&mut nes, 3), record(&mut reference, 3));
}

#[test]
fn corrupt_states_never_panic() {
    let mut nes = running_nes();
    let state = nes.save_state();
    let mut x = 0x2545_F491u32;
    let mut loaded = 0;
    for pos in (STATE_HEADER_SIZE..state.len()).step_by(97) {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        let mut bad = state.clone();
        bad[pos] = x as u8;
        bad[pos - 1] ^= 0xFF;
        let mut target = nes.clone();
        if target.load_state(&bad).is_ok() {
            loaded += 1;
            // An accepted corrupt state may stop on an illegal opcode,
            // but never panics.
            let _ = target.run_frame();
        }
    }
    assert!(loaded > 0);
    // Valid header, garbage body.
    let mut garbage = state[..STATE_HEADER_SIZE].to_vec();
    garbage.extend((0..state.len()).map(|i| (i * 7 + 3) as u8));
    assert!(nes.load_state(&garbage).is_err());
    assert_eq!(nes.save_state(), state);
}

/// Feeds `cart` a pseudo-random stream of register, PRG RAM and CHR
/// writes and A12 edges (pattern fetches that also toggle the MMC2
/// latches).
fn exercise(cart: &mut Cartridge, seed: u32, count: usize) {
    let mut x = seed;
    let mut cycle = 0u64;
    for _ in 0..count {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        cycle += 10;
        cart.begin_instruction(cycle);
        cart.cpu_write(0x6000 + (x as u16 % 0xA000), (x >> 16) as u8);
        cart.chr_write((x >> 8) as u16 & 0x1FFF, x as u8);
        // $0FD8/$0FE8 and $1FD8/$1FE8 also flip the MMC2 latches.
        cart.notify_ppu_a12(0x0FD8 | (x as u16 & 0x30), cycle * 3);
        cart.notify_ppu_a12(0x1FD8 | ((x >> 4) as u16 & 0x30), cycle * 3 + 20);
    }
}

/// What the console can observe of a cartridge.
type CartView = (Vec<Option<u8>>, Vec<u8>, Mirroring, bool);

fn view(cart: &Cartridge) -> CartView {
    let cpu = (0x6000..=0xFFFFu16)
        .step_by(0x3F)
        .map(|a| cart.cpu_read(a))
        .collect();
    let chr = (0..0x2000u16)
        .step_by(0x1F)
        .map(|a| cart.chr_read(a))
        .collect();
    (cpu, chr, cart.mirroring(), cart.irq_pending())
}

#[test]
fn every_mapper_round_trips_its_state() {
    // (mapper, 16K PRG banks, 8K CHR banks, flags 6)
    let boards: &[(u8, u8, u8, u8)] = &[
        (0, 2, 0, 0),
        (1, 16, 4, 0),
        (1, 32, 0, 0x02), // SUROM, CHR RAM
        (2, 8, 0, 0),
        (3, 2, 4, 0),
        (4, 16, 16, 0),
        (4, 16, 0, 0x08), // CHR RAM, four-screen
        (7, 8, 0, 0),
        (9, 8, 16, 0),
        (227, 32, 0, 0),
        (227, 32, 0, 0x02),
    ];
    for &(mapper, prg, chr, flags6) in boards {
        let data = mapper_image(mapper, prg, chr, flags6);
        let mut cart = Cartridge::from_ines(&data).unwrap();
        exercise(&mut cart, 0x1234_5678 ^ u32::from(mapper), 300);
        let mut w = StateWriter::new();
        cart.save(&mut w);
        let state = w.finish();

        let mut copy = Cartridge::from_ines(&data).unwrap();
        assert_ne!(view(&copy), view(&cart), "mapper {mapper}: no change");
        let mut r = StateReader::new(&state);
        copy.load(&mut r).unwrap();
        r.finish().unwrap();
        assert_eq!(view(&copy), view(&cart), "mapper {mapper}");
        // Hidden state (MMC1 shift register, MMC3 IRQ counter) shows once
        // both carts see the same further writes.
        exercise(&mut cart, 0xCAFE_F00D, 200);
        exercise(&mut copy, 0xCAFE_F00D, 200);
        assert_eq!(view(&copy), view(&cart), "mapper {mapper} later");
    }
}
