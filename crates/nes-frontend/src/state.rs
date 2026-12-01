//! Save states on disk: [`SLOT_COUNT`] slots per ROM next to the ROM
//! file. Slot 1 is `<rom>.state` (`roms/smb3.nes` -> `roms/smb3.state`,
//! the file of the former single slot, so old saves still load) and
//! slot N >= 2 is `<rom>.N.state` (`roms/smb3.3.state`). Files are
//! written atomically so a crash or a full disk never leaves a
//! half-written slot behind.
//!
//! The blob itself comes from the machine ([`System::save_state`]) and
//! carries the ROM fingerprint, so a state of another game is rejected by
//! the core on load. Failures come back as one status line for the window
//! (`load failed: ...`), never a panic, and leave the running game as it
//! was.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::system::System;

/// Extension of the state file that replaces the ROM's.
pub const STATE_EXTENSION: &str = "state";

/// Number of save slots per game, numbered `1..=SLOT_COUNT`.
pub const SLOT_COUNT: u8 = 9;

/// The slot selected when the frontend starts.
pub const FIRST_SLOT: u8 = 1;

/// The slot after `slot`, wrapping from [`SLOT_COUNT`] back to 1.
pub fn next_slot(slot: u8) -> u8 {
    if slot >= SLOT_COUNT { 1 } else { slot + 1 }
}

/// The slot before `slot`, wrapping from 1 back to [`SLOT_COUNT`].
pub fn prev_slot(slot: u8) -> u8 {
    if slot <= 1 { SLOT_COUNT } else { slot - 1 }
}

/// When each slot's file was last written (`None`: no file), in slot
/// order, for the slot selector.
pub fn slot_times(rom: &Path) -> [Option<SystemTime>; SLOT_COUNT as usize] {
    std::array::from_fn(|i| {
        let path = state_path(rom, i as u8 + 1);
        std::fs::metadata(path).and_then(|m| m.modified()).ok()
    })
}

/// The file of save `slot` for the ROM at `rom`: the ROM's extension
/// replaced by [`STATE_EXTENSION`] for slot 1 (the path of the former
/// single slot), by `N.state` for slot N.
pub fn state_path(rom: &Path, slot: u8) -> PathBuf {
    if slot <= 1 {
        rom.with_extension(STATE_EXTENSION)
    } else {
        rom.with_extension(format!("{slot}.{STATE_EXTENSION}"))
    }
}

/// Window title status after selecting `slot`; `exists` tells whether
/// its file is on disk.
pub fn selected_status(slot: u8, exists: bool) -> String {
    let empty = if exists { "" } else { " (empty)" };
    format!("slot {slot} selected{empty}")
}

/// Window title status after `done` (`saved` or `loaded`) on `slot`.
pub fn done_status(slot: u8, done: &str) -> String {
    format!("slot {slot} {done}")
}

/// Writes `data` to `path` through a temporary file in the same
/// directory, renamed over `path` once complete and synced.
pub fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let result = std::fs::File::create(&tmp)
        .and_then(|mut file| {
            file.write_all(data)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Saves the machine state to `path`.
pub fn save(machine: &dyn System, path: &Path) -> Result<(), String> {
    write_atomic(path, &machine.save_state())
        .map_err(|e| format!("save failed: cannot write {}: {e}", path.display()))
}

/// Loads the state at `path` into the machine.
pub fn load(machine: &mut dyn System, path: &Path) -> Result<(), String> {
    let data = std::fs::read(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => format!("load failed: no saved state at {}", path.display()),
        _ => format!("load failed: cannot read {}: {e}", path.display()),
    })?;
    machine
        .load_state(&data)
        .map_err(|e| format!("load failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::{self, Kind};

    /// NROM image whose reset handler counts in zero page `$00` forever,
    /// so every frame changes RAM; `fill` makes the PRG differ per game.
    fn counter_rom(fill: u8) -> Vec<u8> {
        let mut rom = vec![fill; 16 + 0x4000 + 0x2000];
        rom[..16].copy_from_slice(b"NES\x1A\x01\x01\0\0\0\0\0\0\0\0\0\0");
        // $8000: INC $00; JMP $8000
        rom[16..21].copy_from_slice(&[0xE6, 0x00, 0x4C, 0x00, 0x80]);
        rom[16 + 0x3FFC] = 0x00; // reset vector -> $8000
        rom[16 + 0x3FFD] = 0x80;
        rom
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nes-state-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn slot_one_keeps_the_single_slot_path() {
        let path = |rom| state_path(Path::new(rom), 1);
        assert_eq!(path("roms/smb3.nes"), Path::new("roms/smb3.state"));
        assert_eq!(path("Tetris.GB"), Path::new("Tetris.state"));
        assert_eq!(path("dump"), Path::new("dump.state"));
        assert_eq!(path("a.b/game.v1.sfc"), Path::new("a.b/game.v1.state"));
    }

    #[test]
    fn later_slots_add_the_number() {
        let path = |rom, slot| state_path(Path::new(rom), slot);
        assert_eq!(path("roms/smb3.nes", 3), Path::new("roms/smb3.3.state"));
        assert_eq!(path("Tetris.GB", 2), Path::new("Tetris.2.state"));
        assert_eq!(path("dump", 9), Path::new("dump.9.state"));
        assert_eq!(path("a.b/game.v1.sfc", 5), Path::new("a.b/game.v1.5.state"));
        // Every slot has its own file.
        let all: std::collections::HashSet<_> = (1..=SLOT_COUNT)
            .map(|slot| path("roms/smb3.nes", slot))
            .collect();
        assert_eq!(all.len(), usize::from(SLOT_COUNT));
    }

    #[test]
    fn next_slot_cycles_through_all_slots() {
        assert_eq!(FIRST_SLOT, 1);
        let mut slot = FIRST_SLOT;
        let mut seen = vec![slot];
        for _ in 1..SLOT_COUNT {
            slot = next_slot(slot);
            seen.push(slot);
        }
        assert_eq!(seen, (1..=9).collect::<Vec<u8>>());
        assert_eq!(next_slot(9), 1);
        for slot in 1..=SLOT_COUNT {
            assert_eq!(prev_slot(next_slot(slot)), slot);
        }
        assert_eq!(prev_slot(1), 9);
    }

    #[test]
    fn slot_times_follow_the_files() {
        let dir = temp_dir("times");
        let rom = dir.join("game.nes");
        assert_eq!(slot_times(&rom), [None; SLOT_COUNT as usize]);
        write_atomic(&state_path(&rom, 1), b"one").unwrap();
        write_atomic(&state_path(&rom, 4), b"four").unwrap();
        let times = slot_times(&rom);
        assert!(times[0].is_some() && times[3].is_some());
        assert_eq!(times.iter().filter(|t| t.is_some()).count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn status_lines_name_the_slot() {
        assert_eq!(selected_status(3, true), "slot 3 selected");
        assert_eq!(selected_status(3, false), "slot 3 selected (empty)");
        assert_eq!(done_status(3, "saved"), "slot 3 saved");
        assert_eq!(done_status(1, "loaded"), "slot 1 loaded");
    }

    #[test]
    fn write_atomic_replaces_and_leaves_no_temp_file() {
        let dir = temp_dir("atomic");
        let path = dir.join("x.state");
        write_atomic(&path, b"first").unwrap();
        write_atomic(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert!(!dir.join("x.state.tmp").exists());
        // A directory in the way: the write fails and cleans up.
        assert!(write_atomic(&dir, b"data").is_err());
        assert!(!dir.with_extension("tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = temp_dir("round-trip");
        let path = dir.join("game.state");
        let mut machine = system::load(Kind::Nes, &counter_rom(0)).unwrap();
        for _ in 0..3 {
            machine.run_frame().unwrap();
        }
        save(machine.as_ref(), &path).unwrap();
        let saved = machine.save_state();

        for _ in 0..5 {
            machine.run_frame().unwrap();
        }
        assert_ne!(machine.save_state(), saved);
        load(machine.as_mut(), &path).unwrap();
        assert_eq!(machine.save_state(), saved);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn load_failures_are_reported() {
        let dir = temp_dir("failures");
        let path = dir.join("game.state");
        let mut machine = system::load(Kind::Nes, &counter_rom(0)).unwrap();
        let err = load(machine.as_mut(), &path).unwrap_err();
        assert!(err.starts_with("load failed: no saved state at"), "{err}");

        // A state of another game is rejected and the game keeps going.
        let other = system::load(Kind::Nes, &counter_rom(0xEA)).unwrap();
        save(other.as_ref(), &path).unwrap();
        let before = machine.save_state();
        let err = load(machine.as_mut(), &path).unwrap_err();
        assert!(err.starts_with("load failed: "), "{err}");
        assert_eq!(machine.save_state(), before);
        machine.run_frame().unwrap();

        std::fs::write(&path, b"garbage").unwrap();
        assert!(load(machine.as_mut(), &path).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
