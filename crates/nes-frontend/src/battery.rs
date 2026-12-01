//! Battery saves on disk: the cartridge's save memory
//! ([`System::battery`]: GBA save chips, Game Boy and Game Boy Color
//! battery RAM) lives in `<rom>.sav` next to the ROM
//! (`roms/gba/zelda.gba` -> `roms/gba/zelda.sav`), the raw chip contents
//! other emulators read and write too. A cartridge with a real-time
//! clock (Game Boy MBC3 with TIMER) appends the standard clock footer
//! after the RAM ([`System::rtc_footer`]: 48 bytes, timestamped with the
//! system clock, so the game's time moves on while the emulator is
//! closed); the RAM-less type `$0F` saves the footer alone. Footers of
//! 44 bytes (a 32-bit timestamp) load too.
//!
//! The file is read once before the first frame (games read their save
//! when they boot) and written atomically ([`state::write_atomic`]) when
//! the game changed it: at most once per [`FLUSH_INTERVAL`] while running,
//! so a game writing its save over several frames costs one disk write,
//! and once more on exit (always for a clock cartridge: the clock moved
//! even when the RAM did not).

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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

/// Sizes of the clock footer after the RAM: the standard 48 bytes and
/// the older 44 (32-bit timestamp).
pub const RTC_FOOTER_SIZES: [usize; 2] = [48, 44];

/// The system clock in Unix seconds (0 before 1970), the clock footer's
/// timestamp.
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Whether the machine keeps a `.sav` file: battery RAM or a clock.
pub fn has_save(machine: &dyn System) -> bool {
    !machine.battery().is_empty() || machine.has_rtc()
}

/// Splits a `.sav` file into the RAM part and the clock footer: with a
/// clock (`rtc`) and exactly one footer size past `ram_len` bytes, the
/// tail is the footer; otherwise the whole file is RAM (and its size
/// check reports a wrong one).
pub fn split_save(data: &[u8], ram_len: usize, rtc: bool) -> (&[u8], Option<&[u8]>) {
    match data.len().checked_sub(ram_len) {
        Some(extra) if rtc && RTC_FOOTER_SIZES.contains(&extra) => {
            let (ram, footer) = data.split_at(ram_len);
            (ram, Some(footer))
        }
        _ => (data, None),
    }
}

/// The `.sav` contents at `now_unix`: the battery RAM, then the clock
/// footer if the cartridge has a clock.
pub fn save_bytes(machine: &dyn System, now_unix: u64) -> Vec<u8> {
    let mut data = machine.battery().to_vec();
    if let Some(footer) = machine.rtc_footer(now_unix) {
        data.extend_from_slice(&footer);
    }
    data
}

/// Loads `path` into the machine if the cartridge has a battery save
/// ([`has_save`]) and the file exists; a clock footer is advanced to
/// `now_unix`. Returns whether a save was loaded; an unreadable file or
/// one the cartridge refuses (wrong size) is an error naming the file.
/// A file of the RAM alone on a clock cartridge loads the RAM and keeps
/// the clock as it powered on.
pub fn load(machine: &mut dyn System, path: &Path, now_unix: u64) -> Result<bool, String> {
    if !has_save(machine) {
        return Ok(false);
    }
    let data = match std::fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let fail = |e: String| format!("cannot load {}: {e}", path.display());
    let ram_len = machine.battery().len();
    let (ram, footer) = split_save(&data, ram_len, machine.has_rtc());
    if ram_len > 0 {
        machine.load_battery(ram).map_err(fail)?;
    } else if footer.is_none() {
        return Err(fail(format!(
            "expected a 48 or 44 byte clock footer, got {} bytes",
            data.len()
        )));
    }
    if let Some(footer) = footer {
        machine.load_rtc_footer(footer, now_unix).map_err(fail)?;
    }
    Ok(true)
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

    /// Writes the save if it is due (see [`flush_due`]; on exit a clock
    /// cartridge always is) and marks it clean, the clock stamped with
    /// the system clock. Returns whether it wrote. On a failed write the
    /// save stays dirty, so the next call tries again.
    pub fn flush(&mut self, machine: &mut dyn System, exiting: bool) -> Result<bool, String> {
        self.flush_at(machine, exiting, unix_now())
    }

    /// [`Saver::flush`] with the clock footer stamped `now_unix`.
    pub fn flush_at(
        &mut self,
        machine: &mut dyn System,
        exiting: bool,
        now_unix: u64,
    ) -> Result<bool, String> {
        let now = Instant::now();
        let dirty = machine.battery_dirty() || (exiting && machine.has_rtc());
        if !flush_due(dirty, now - self.last, exiting) {
            return Ok(false);
        }
        self.last = now;
        write_atomic(&self.path, &save_bytes(machine, now_unix))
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
        test_roms::{counter_gb, gb_with_ram, sram_gba},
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
        assert_eq!(load(machine.as_mut(), &path, 0), Ok(false), "no file yet");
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
        assert_eq!(load(next.as_mut(), &path, 0), Ok(true));
        assert_eq!(next.battery(), &data[..]);

        // A file of the wrong size is refused with its name.
        std::fs::write(&path, b"short").unwrap();
        let err = load(next.as_mut(), &path, 0).unwrap_err();
        assert!(err.contains("game.sav"), "{err}");
        // Machines without a battery ignore the file.
        let mut nes = system::load(Kind::Nes, &nes_rom()).unwrap();
        assert_eq!(load(nes.as_mut(), &path, 0), Ok(false));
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
            assert_eq!(load(machine.as_mut(), &path, 0), Ok(boot > 1));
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
        assert_eq!(load(plain.as_mut(), &path, 0), Ok(false));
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

    /// Some Unix time of a first session.
    const T0: u64 = 1_700_000_000;

    /// Live seconds, minutes, hours and day low byte of a clock footer.
    fn clock(footer: &[u8]) -> [u8; 4] {
        [footer[0], footer[4], footer[8], footer[12]]
    }

    #[test]
    fn split_save_takes_a_footer_only_with_a_clock() {
        let data = [1u8; 8 + 48];
        assert_eq!(split_save(&data, 8, true), (&data[..8], Some(&data[8..])));
        assert_eq!(split_save(&data[..52], 8, true).1, Some(&data[8..52]));
        assert_eq!(split_save(&data, 8, false), (&data[..], None));
        assert_eq!(split_save(&data[..8], 8, true), (&data[..8], None));
        assert_eq!(split_save(&data[..20], 8, true), (&data[..20], None));
        assert_eq!(split_save(&data[..4], 8, true), (&data[..4], None));
        assert_eq!(
            split_save(&data[..48], 0, true),
            (&[][..], Some(&data[..48]))
        );
    }

    #[test]
    fn clock_and_ram_survive_a_restart() {
        let dir = temp_dir("rtc");
        let path = sav_path(&dir.join("clock.gbc"));
        // MBC3+TIMER+RAM+BATTERY with 8 KiB of RAM.
        let rom = counter_gb(0x10);
        let mut machine = system::load(Kind::GameBoy, &rom).unwrap();
        assert!(machine.has_rtc() && has_save(machine.as_ref()));
        assert_eq!(load(machine.as_mut(), &path, T0), Ok(false));
        let mut saver = Saver::new(path.clone());
        machine.run_frame().unwrap();
        assert_eq!(saver.flush_at(machine.as_mut(), true, T0), Ok(true));
        let data = std::fs::read(&path).unwrap();
        assert_eq!(data.len(), 0x2000 + 48);
        assert_eq!(data[0], 1, "boot counter");
        assert_eq!(data[0x2000 + 40..], T0.to_le_bytes(), "timestamp");
        // The clock moves on even with clean RAM, so exit writes it.
        assert!(!machine.battery_dirty());
        assert_eq!(saver.flush_at(machine.as_mut(), false, T0 + 5), Ok(false));
        assert_eq!(saver.flush_at(machine.as_mut(), true, T0 + 5), Ok(true));
        assert_eq!(
            std::fs::read(&path).unwrap()[0x2000 + 40..],
            (T0 + 5).to_le_bytes()
        );

        // One day, 1 hour, 2 minutes and 3 seconds later.
        let later = T0 + 5 + 86_400 + 3_723;
        let mut next = system::load(Kind::GameBoy, &rom).unwrap();
        assert_eq!(load(next.as_mut(), &path, later), Ok(true));
        assert_eq!(next.battery()[0], 1);
        let footer = next.rtc_footer(later).unwrap();
        assert_eq!(clock(&footer), [3, 2, 1, 1]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clock_without_ram_saves_the_footer_alone() {
        let dir = temp_dir("rtc-only");
        let path = sav_path(&dir.join("clock.gb"));
        // MBC3+TIMER+BATTERY: no RAM, still a `.sav`.
        let rom = gb_with_ram(0x0F, 0x00);
        let mut machine = system::load(Kind::GameBoy, &rom).unwrap();
        assert!(machine.battery().is_empty());
        assert!(has_save(machine.as_ref()));
        machine.run_frame().unwrap();
        let mut saver = Saver::new(path.clone());
        assert_eq!(saver.flush_at(machine.as_mut(), false, T0), Ok(false));
        assert_eq!(saver.flush_at(machine.as_mut(), true, T0), Ok(true));
        let data = std::fs::read(&path).unwrap();
        assert_eq!(data.len(), 48);

        let mut next = system::load(Kind::GameBoy, &rom).unwrap();
        assert_eq!(load(next.as_mut(), &path, T0 + 59), Ok(true));
        assert_eq!(clock(&next.rtc_footer(T0 + 59).unwrap()), [59, 0, 0, 0]);
        // Anything but a footer is refused with the file's name.
        std::fs::write(&path, [0u8; 47]).unwrap();
        let err = load(next.as_mut(), &path, T0).unwrap_err();
        assert!(
            err.contains("clock.sav") && err.contains("47 bytes"),
            "{err}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn short_footers_and_odd_sizes() {
        let dir = temp_dir("rtc-sizes");
        let path = dir.join("clock.sav");
        let rom = counter_gb(0x10);
        let mut ram = vec![0u8; 0x2000];
        ram[0] = 7;
        // A 44-byte footer (32-bit timestamp) at 10:20:30 on day 2.
        let mut footer = [0u8; 44];
        for (i, v) in [30u8, 20, 10, 2].into_iter().enumerate() {
            footer[4 * i] = v;
            footer[20 + 4 * i] = v;
        }
        footer[40..].copy_from_slice(&(T0 as u32).to_le_bytes());
        std::fs::write(&path, [&ram[..], &footer[..]].concat()).unwrap();
        let mut machine = system::load(Kind::GameBoy, &rom).unwrap();
        assert_eq!(load(machine.as_mut(), &path, T0 + 30), Ok(true));
        assert_eq!(machine.battery()[0], 7);
        assert_eq!(clock(&machine.rtc_footer(T0 + 30).unwrap()), [0, 21, 10, 2]);

        // The RAM alone (a save from before clocks were kept) loads.
        std::fs::write(&path, &ram).unwrap();
        let mut machine = system::load(Kind::GameBoy, &rom).unwrap();
        assert_eq!(load(machine.as_mut(), &path, T0), Ok(true));
        assert_eq!(machine.battery()[0], 7);
        // Any other size is the RAM's wrong size, as before.
        for extra in [1, 40, 47, 49, 96] {
            std::fs::write(&path, vec![0u8; 0x2000 + extra]).unwrap();
            let mut machine = system::load(Kind::GameBoy, &rom).unwrap();
            let err = load(machine.as_mut(), &path, T0).unwrap_err();
            assert!(err.contains("clock.sav"), "{extra}: {err}");
        }
        // Without a clock a footer-sized tail is not split off either.
        std::fs::write(&path, vec![0u8; 0x2000 + 48]).unwrap();
        let mut plain = system::load(Kind::GameBoy, &counter_gb(0x03)).unwrap();
        assert!(load(plain.as_mut(), &path, T0).is_err());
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
