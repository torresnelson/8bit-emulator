//! Header parsing and save type detection on real cartridge dumps.
//!
//! Optional: the ROMs are not in the repository. Each known dump is
//! looked up as `roms/gba/<file>` under the repository root (and under
//! the main checkout when running from a linked worktree); `GBA_ROM`
//! adds one more file, which is checked for a valid header only. Missing
//! files are skipped with a message, also in CI.

use std::path::{Path, PathBuf};
use std::process::Command;

use gba_core::{Bus, Cartridge, SaveType};

/// File name, title, game code, maker code, save type.
const KNOWN: [(&str, &str, &str, &str, SaveType); 2] = [
    (
        "minish-cap.gba",
        "GBAZELDA MC",
        "BZME",
        "01",
        SaveType::EepromUnknownSize,
    ),
    (
        "dragon-ball-aa.gba",
        "DRAGONBALLAA",
        "BDVE",
        "70",
        SaveType::EepromUnknownSize,
    ),
];

/// Candidate `roms/gba` folders: this checkout, then the main checkout.
fn rom_dirs() -> Vec<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut dirs = vec![root.join("roms/gba")];
    let common = Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(&root)
        .output();
    if let Ok(out) = common
        && out.status.success()
    {
        let git_dir = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        if let Some(main) = git_dir.parent() {
            dirs.push(main.join("roms/gba"));
        }
    }
    dirs
}

fn find(file: &str) -> Option<PathBuf> {
    rom_dirs()
        .into_iter()
        .map(|d| d.join(file))
        .find(|p| p.is_file())
}

fn load(path: &Path) -> Cartridge {
    let data = std::fs::read(path).unwrap();
    Cartridge::from_bytes(&data).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn known_dumps_parse() {
    for (file, title, code, maker, save) in KNOWN {
        let Some(path) = find(file) else {
            eprintln!("skipping {file}: not found under roms/gba");
            continue;
        };
        let cart = load(&path);
        let h = &cart.header;
        assert!(h.checksum_ok(), "{file}");
        assert_eq!(h.title(), title, "{file}");
        assert_eq!(h.game_code(), code, "{file}");
        assert_eq!(h.maker_code(), maker, "{file}");
        assert_eq!(h.fixed, 0x96, "{file}");
        assert_eq!(cart.save_type, save, "{file}");
        // The entry branch reads back through the bus in all mirrors.
        let mut bus = Bus::new(cart.clone());
        for base in [0x0800_0000, 0x0A00_0000, 0x0C00_0000] {
            assert_eq!(bus.read32(base), h.entry, "{file}");
        }
    }
}

#[test]
fn env_rom_parses() {
    let Some(path) = std::env::var_os("GBA_ROM") else {
        eprintln!("skipping: GBA_ROM not set");
        return;
    };
    let cart = load(Path::new(&path));
    eprintln!(
        "{}: title {:?}, code {:?}, save {:?}",
        Path::new(&path).display(),
        cart.header.title(),
        cart.header.game_code(),
        cart.save_type
    );
}
