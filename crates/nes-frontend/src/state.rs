//! Save states on disk: one slot per ROM, `<rom>.state` next to the ROM
//! file (`roms/smb3.nes` -> `roms/smb3.state`), written atomically so a
//! crash or a full disk never leaves a half-written slot behind.
//!
//! The blob itself comes from the machine ([`System::save_state`]) and
//! carries the ROM fingerprint, so a state of another game is rejected by
//! the core on load. Failures come back as one status line for the window
//! (`load failed: ...`), never a panic, and leave the running game as it
//! was.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use crate::system::System;

/// Extension of the state file that replaces the ROM's.
pub const STATE_EXTENSION: &str = "state";

/// The state slot of the ROM at `rom`: the same path with the extension
/// replaced by [`STATE_EXTENSION`].
pub fn state_path(rom: &Path) -> PathBuf {
    rom.with_extension(STATE_EXTENSION)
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
    fn state_path_replaces_the_extension() {
        assert_eq!(
            state_path(Path::new("roms/smb3.nes")),
            Path::new("roms/smb3.state")
        );
        assert_eq!(
            state_path(Path::new("Tetris.GB")),
            Path::new("Tetris.state")
        );
        assert_eq!(state_path(Path::new("dump")), Path::new("dump.state"));
        assert_eq!(
            state_path(Path::new("a.b/game.v1.sfc")),
            Path::new("a.b/game.v1.state")
        );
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
