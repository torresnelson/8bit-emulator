//! Battery saves on disk: the cartridge's save memory
//! ([`System::battery`]: GBA save chips, Game Boy and Game Boy Color
//! battery RAM) lives in `<rom>.sav` next to the ROM
//! (`roms/gba/zelda.gba` -> `roms/gba/zelda.sav`), the raw chip contents
//! other emulators read and write too.
//!
//! The file is read once before the first frame (games read their save
//! when they boot) and written atomically ([`state::write_atomic`]) when
//! the game changed it: at most once per [`FLUSH_INTERVAL`] while running,
//! so a game writing its save over several frames costs one disk write,
//! and once more on exit.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::state::write_atomic;
use crate::system::System;

/// Extension of the battery save file that replaces the ROM's.
pub const SAVE_EXTENSION: &str = "sav";

/// Shortest time between two writes of a changing battery save.
pub const FLUSH_INTERVAL: Duration = Duration::from_secs(1);

/// The battery save file of the ROM at `rom`.
pub fn sav_path(rom: &Path) -> PathBuf {
    rom.with_extension(SAVE_EXTENSION)
}

/// Loads `path` into the machine if the cartridge has a battery and the
/// file exists. Returns whether a save was loaded; an unreadable file or
/// one the cartridge refuses (wrong size) is an error naming the file.
pub fn load(machine: &mut dyn System, path: &Path) -> Result<bool, String> {
    if machine.battery().is_empty() {
        return Ok(false);
    }
    let data = match std::fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    machine
        .load_battery(&data)
        .map(|()| true)
        .map_err(|e| format!("cannot load {}: {e}", path.display()))
}

/// Whether to write a changed save now: `dirty` (the game wrote to it),
/// and either the frontend is `exiting` or [`FLUSH_INTERVAL`] passed
/// since the last write.
pub fn flush_due(dirty: bool, since_last: Duration, exiting: bool) -> bool {
    dirty && (exiting || since_last >= FLUSH_INTERVAL)
}

/// Writes the battery save to disk when [`flush_due`].
pub struct Saver {
    path: PathBuf,
    last: Instant,
}

impl Saver {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            last: Instant::now(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes the save if it is due (see [`flush_due`]) and marks it
    /// clean. Returns whether it wrote. On a failed write the save stays
    /// dirty, so the next call tries again.
    pub fn flush(&mut self, machine: &mut dyn System, exiting: bool) -> Result<bool, String> {
        let now = Instant::now();
        if !flush_due(machine.battery_dirty(), now - self.last, exiting) {
            return Ok(false);
        }
        self.last = now;
        write_atomic(&self.path, machine.battery())
            .map_err(|e| format!("cannot write {}: {e}", self.path.display()))?;
        machine.clear_battery_dirty();
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::{
        self, Kind,
        test_roms::{counter_gb, sram_gba},
    };

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nes-sav-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn sav_sits_next_to_the_rom() {
        assert_eq!(
            sav_path(Path::new("roms/gba/zelda.gba")),
            Path::new("roms/gba/zelda.sav")
        );
        assert_eq!(sav_path(Path::new("a.b/game")), Path::new("a.b/game.sav"));
    }

    #[test]
    fn flush_is_debounced() {
        let second = Duration::from_secs(1);
        assert!(!flush_due(false, second * 10, true));
        assert!(!flush_due(true, Duration::from_millis(200), false));
        assert!(flush_due(true, Duration::from_millis(200), true));
        assert!(flush_due(true, second, false));
    }

    #[test]
    fn save_survives_a_restart() {
        let dir = temp_dir("restart");
        let rom = sram_gba(0);
        let path = sav_path(&dir.join("game.gba"));
        let mut machine = system::load(Kind::GameBoyAdvance, &rom).unwrap();
        assert_eq!(load(machine.as_mut(), &path), Ok(false), "no file yet");
        let mut saver = Saver::new(path.clone());
        assert_eq!(saver.flush(machine.as_mut(), true), Ok(false), "clean");
        machine.run_frame().unwrap();
        assert!(machine.battery_dirty());
        // Written on exit even within the interval, then clean.
        assert_eq!(saver.flush(machine.as_mut(), true), Ok(true));
        assert!(!machine.battery_dirty());
        let data = std::fs::read(&path).unwrap();
        assert_eq!(data.len(), 0x8000);
        assert_eq!(data[0], 0x5A);

        let mut next = system::load(Kind::GameBoyAdvance, &rom).unwrap();
        assert_eq!(load(next.as_mut(), &path), Ok(true));
        assert_eq!(next.battery(), &data[..]);

        // A file of the wrong size is refused with its name.
        std::fs::write(&path, b"short").unwrap();
        let err = load(next.as_mut(), &path).unwrap_err();
        assert!(err.contains("game.sav"), "{err}");
        // Machines without a battery ignore the file.
        let mut nes = system::load(Kind::Nes, &nes_rom()).unwrap();
        assert_eq!(load(nes.as_mut(), &path), Ok(false));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn gb_save_survives_a_restart() {
        let dir = temp_dir("gb");
        let rom_path = dir.join("game.gbc");
        let path = sav_path(&rom_path);
        assert_eq!(path, dir.join("game.sav"));
        let rom = counter_gb(0x03);
        // Three sessions: each boot adds one to the saved counter.
        for boot in 1..=3u8 {
            let mut machine = system::load(Kind::from_path("game.gbc"), &rom).unwrap();
            assert_eq!(load(machine.as_mut(), &path), Ok(boot > 1));
            let mut saver = Saver::new(path.clone());
            machine.run_frame().unwrap();
            assert_eq!(saver.flush(machine.as_mut(), true), Ok(true));
            assert_eq!(saver.flush(machine.as_mut(), true), Ok(false), "clean");
            let data = std::fs::read(&path).unwrap();
            assert_eq!(data.len(), 0x2000);
            assert_eq!(data[0], boot);
        }
        // A cartridge without a battery neither reads nor writes one.
        let mut plain = system::load(Kind::GameBoy, &counter_gb(0x02)).unwrap();
        assert_eq!(load(plain.as_mut(), &path), Ok(false));
        plain.run_frame().unwrap();
        let other = dir.join("plain.sav");
        assert_eq!(
            Saver::new(other.clone()).flush(plain.as_mut(), true),
            Ok(false)
        );
        assert!(!other.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failed_write_keeps_the_save_dirty() {
        let dir = temp_dir("fail");
        let mut machine = system::load(Kind::GameBoyAdvance, &sram_gba(0)).unwrap();
        machine.run_frame().unwrap();
        // A directory in the way of the file.
        let mut saver = Saver::new(dir.clone());
        assert!(saver.flush(machine.as_mut(), true).is_err());
        assert!(machine.battery_dirty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn nes_rom() -> Vec<u8> {
        let mut rom = vec![0u8; 16 + 0x4000 + 0x2000];
        rom[..6].copy_from_slice(b"NES\x1A\x01\x01");
        rom[16..19].copy_from_slice(&[0x4C, 0x00, 0x80]); // JMP $8000
        rom[16 + 0x3FFD] = 0x80;
        rom
    }
}
