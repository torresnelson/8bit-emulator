//! Controller input: remappable keyboard bindings and gamepads, merged
//! into the two [`pad`] button masks passed to `System::set_buttons`.
//!
//! The mapping logic is pure (config parsing, key names, stick deadzone,
//! gamepad button to pad button, slot assignment) so it is unit tested
//! without a window or real hardware; only [`Gamepads`] talks to `gilrs`.

use std::fmt::Write as _;
use std::path::PathBuf;

use gilrs::{Axis, Button, GamepadId, Gilrs, MappingSource};
use minifb::Key;

use crate::slot_menu::MenuKey;
use nes_core::CpuRevision;

use crate::system::{GbPalette, pad, parse_nes_cpu};

/// Config file setting for [`Controls::gb_palette`].
pub const GB_PALETTE_KEY: &str = "gb.palette";

/// Config file setting for [`Controls::nes_cpu`].
pub const NES_CPU_KEY: &str = "nes.cpu";

/// Stick travel (0.0 to 1.0) above which a direction counts as pressed.
pub const DEADZONE: f32 = 0.5;

/// Config file name below `$XDG_CONFIG_HOME/<CONFIG_DIR>/`.
pub const CONFIG_FILE: &str = "nes-input.conf";

/// Config directory below `$XDG_CONFIG_HOME`.
pub const CONFIG_DIR: &str = "retrobox";

/// Config directory used before the repo was renamed to retrobox; read
/// when the file in [`CONFIG_DIR`] does not exist.
pub const LEGACY_CONFIG_DIR: &str = "8bit-emulator";

/// Number of [`pad`] buttons.
pub const BUTTON_COUNT: usize = 12;

/// Button names as used in the config file, in [`pad`] bit order (the
/// index is the bit number).
pub const BUTTON_NAMES: [&str; BUTTON_COUNT] = [
    "a", "b", "select", "start", "up", "down", "left", "right", "x", "y", "l", "r",
];

/// Hotkey that resets the machine; it cannot be bound to a button.
pub const RESET_KEY: Key = Key::F5;

/// Hotkey that saves the machine state to the selected slot next to the
/// ROM; reserved like [`RESET_KEY`].
pub const SAVE_STATE_KEY: Key = Key::F2;

/// Hotkey that opens and closes the save slot menu; reserved.
pub const SLOT_MENU_KEY: Key = Key::F3;

/// Hotkey that loads the selected slot saved by [`SAVE_STATE_KEY`];
/// reserved.
pub const LOAD_STATE_KEY: Key = Key::F4;

/// Number keys (top row, then keypad) that jump to slots 1-9 in the menu.
const SLOT_KEYS: [[Key; 2]; 9] = [
    [Key::Key1, Key::NumPad1],
    [Key::Key2, Key::NumPad2],
    [Key::Key3, Key::NumPad3],
    [Key::Key4, Key::NumPad4],
    [Key::Key5, Key::NumPad5],
    [Key::Key6, Key::NumPad6],
    [Key::Key7, Key::NumPad7],
    [Key::Key8, Key::NumPad8],
    [Key::Key9, Key::NumPad9],
];

/// The save slot menu key pressed this update, if any; `pressed` tells
/// whether a key went down (edge, not held). The menu keys are fixed, not
/// the remappable gameplay keys: arrows move, 1-9 jump, Enter or
/// [`SLOT_MENU_KEY`] confirm, Esc goes back, F2/F4 save/load.
pub fn menu_key(pressed: impl Fn(Key) -> bool) -> Option<MenuKey> {
    let any = |keys: &[Key]| keys.iter().any(|&k| pressed(k));
    if any(&[Key::Escape]) {
        Some(MenuKey::Back)
    } else if any(&[Key::Enter, Key::NumPadEnter, SLOT_MENU_KEY]) {
        Some(MenuKey::Confirm)
    } else if any(&[SAVE_STATE_KEY]) {
        Some(MenuKey::Save)
    } else if any(&[LOAD_STATE_KEY]) {
        Some(MenuKey::Load)
    } else if any(&[Key::Up]) {
        Some(MenuKey::Up)
    } else if any(&[Key::Down]) {
        Some(MenuKey::Down)
    } else {
        (1..)
            .zip(SLOT_KEYS)
            .find(|(_, keys)| any(keys))
            .map(|(slot, _)| MenuKey::Slot(slot))
    }
}

/// Keys that cannot be bound to a button, with what they do.
const RESERVED_KEYS: &[(&str, &str)] = &[
    ("Escape", "quitting"),
    ("Esc", "quitting"),
    ("F2", "saving the state"),
    ("F3", "the save slot menu"),
    ("F4", "loading the state"),
    ("F5", "reset"),
];

/// Host keys that can be bound. Names are matched case-insensitively.
const KEY_NAMES: &[(&str, Key)] = &[
    ("0", Key::Key0),
    ("1", Key::Key1),
    ("2", Key::Key2),
    ("3", Key::Key3),
    ("4", Key::Key4),
    ("5", Key::Key5),
    ("6", Key::Key6),
    ("7", Key::Key7),
    ("8", Key::Key8),
    ("9", Key::Key9),
    ("A", Key::A),
    ("B", Key::B),
    ("C", Key::C),
    ("D", Key::D),
    ("E", Key::E),
    ("F", Key::F),
    ("G", Key::G),
    ("H", Key::H),
    ("I", Key::I),
    ("J", Key::J),
    ("K", Key::K),
    ("L", Key::L),
    ("M", Key::M),
    ("N", Key::N),
    ("O", Key::O),
    ("P", Key::P),
    ("Q", Key::Q),
    ("R", Key::R),
    ("S", Key::S),
    ("T", Key::T),
    ("U", Key::U),
    ("V", Key::V),
    ("W", Key::W),
    ("X", Key::X),
    ("Y", Key::Y),
    ("Z", Key::Z),
    ("F1", Key::F1),
    ("F6", Key::F6),
    ("F7", Key::F7),
    ("F8", Key::F8),
    ("F9", Key::F9),
    ("F10", Key::F10),
    ("F11", Key::F11),
    ("F12", Key::F12),
    ("Up", Key::Up),
    ("Down", Key::Down),
    ("Left", Key::Left),
    ("Right", Key::Right),
    ("Enter", Key::Enter),
    ("Space", Key::Space),
    ("Tab", Key::Tab),
    ("Backspace", Key::Backspace),
    ("Delete", Key::Delete),
    ("Insert", Key::Insert),
    ("Home", Key::Home),
    ("End", Key::End),
    ("PageUp", Key::PageUp),
    ("PageDown", Key::PageDown),
    ("LeftShift", Key::LeftShift),
    ("RightShift", Key::RightShift),
    ("LeftCtrl", Key::LeftCtrl),
    ("RightCtrl", Key::RightCtrl),
    ("LeftAlt", Key::LeftAlt),
    ("RightAlt", Key::RightAlt),
    ("Apostrophe", Key::Apostrophe),
    ("Backquote", Key::Backquote),
    ("Backslash", Key::Backslash),
    ("Comma", Key::Comma),
    ("Equal", Key::Equal),
    ("LeftBracket", Key::LeftBracket),
    ("Minus", Key::Minus),
    ("Period", Key::Period),
    ("RightBracket", Key::RightBracket),
    ("Semicolon", Key::Semicolon),
    ("Slash", Key::Slash),
    ("NumPad0", Key::NumPad0),
    ("NumPad1", Key::NumPad1),
    ("NumPad2", Key::NumPad2),
    ("NumPad3", Key::NumPad3),
    ("NumPad4", Key::NumPad4),
    ("NumPad5", Key::NumPad5),
    ("NumPad6", Key::NumPad6),
    ("NumPad7", Key::NumPad7),
    ("NumPad8", Key::NumPad8),
    ("NumPad9", Key::NumPad9),
    ("NumPadDot", Key::NumPadDot),
    ("NumPadSlash", Key::NumPadSlash),
    ("NumPadAsterisk", Key::NumPadAsterisk),
    ("NumPadMinus", Key::NumPadMinus),
    ("NumPadPlus", Key::NumPadPlus),
    ("NumPadEnter", Key::NumPadEnter),
];

/// Looks a key up by name, ignoring case.
pub fn parse_key(name: &str) -> Result<Key, String> {
    KEY_NAMES
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|&(_, key)| key)
        .ok_or_else(|| {
            let reason = RESERVED_KEYS
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map_or_else(
                    || format!("unknown key name `{name}`"),
                    |(key, used)| format!("{key} is reserved for {used}"),
                );
            let valid: Vec<&str> = KEY_NAMES.iter().map(|(n, _)| *n).collect();
            format!("{reason}; valid names: {}", valid.join(", "))
        })
}

fn key_name(key: Key) -> &'static str {
    KEY_NAMES
        .iter()
        .find(|&&(_, k)| k == key)
        .map_or("?", |&(n, _)| n)
}

/// Keyboard bindings for both players: `keys[player][bit]` lists the keys
/// that press the [`pad`] button with mask `1 << bit`. The config file
/// also holds the Game Boy palette setting (`gb.palette = cgb`), kept
/// here as [`Controls::gb_palette`], and the NES CPU revision
/// (`nes.cpu = late`), kept as [`Controls::nes_cpu`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Controls {
    keys: [[Vec<Key>; BUTTON_COUNT]; 2],
    /// How DMG-only Game Boy cartridges run, when the file sets it.
    pub gb_palette: Option<GbPalette>,
    /// The NES CPU revision, when the file sets it.
    pub nes_cpu: Option<CpuRevision>,
}

impl Default for Controls {
    fn default() -> Self {
        // Order: A, B, Select, Start, Up, Down, Left, Right, X, Y, L, R.
        // X, Y, L and R only matter on machines that have them (SNES).
        let player = |keys: [&[Key]; BUTTON_COUNT]| keys.map(<[Key]>::to_vec);
        Self {
            keys: [
                player([
                    &[Key::X],
                    &[Key::Z],
                    &[Key::RightShift, Key::Backspace],
                    &[Key::Enter],
                    &[Key::Up],
                    &[Key::Down],
                    &[Key::Left],
                    &[Key::Right],
                    &[Key::F],
                    &[Key::V],
                    &[Key::Q],
                    &[Key::E],
                ]),
                player([
                    &[Key::K],
                    &[Key::J],
                    &[Key::LeftShift],
                    &[Key::Space],
                    &[Key::W],
                    &[Key::S],
                    &[Key::A],
                    &[Key::D],
                    &[Key::I],
                    &[Key::U],
                    &[Key::O],
                    &[Key::P],
                ]),
            ],
            gb_palette: None,
            nes_cpu: None,
        }
    }
}

impl Controls {
    /// Button mask of keyboard `player` (0 or 1) given the key state.
    pub fn keyboard_mask(&self, player: usize, is_down: impl Fn(Key) -> bool) -> u16 {
        self.keys[player]
            .iter()
            .enumerate()
            .filter(|(_, keys)| keys.iter().any(|&k| is_down(k)))
            .fold(0, |mask, (bit, _)| mask | (1 << bit))
    }

    /// Applies config file text on top of the defaults. A line
    /// `p1.a = X` (or `p2.select = LeftShift, Tab`) replaces all keys of
    /// that button; `#` starts a comment. `gb.palette = cgb` sets
    /// [`Controls::gb_palette`] (a [`GbPalette`] name) and
    /// `nes.cpu = late` [`Controls::nes_cpu`] (`early` or `late`, see
    /// [`crate::system::NES_CPUS`]). Errors name the line.
    pub fn from_config(text: &str) -> Result<Self, String> {
        let mut controls = Self::default();
        let mut seen = Vec::new();
        for (index, raw) in text.lines().enumerate() {
            let at = |msg: String| format!("line {}: {msg}", index + 1);
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let (target, value) = line
                .split_once('=')
                .ok_or_else(|| at(format!("expected `pN.button = Key`, got `{line}`")))?;
            let target = target.trim().to_ascii_lowercase();
            if target == GB_PALETTE_KEY {
                if controls.gb_palette.is_some() {
                    return Err(at(format!("{GB_PALETTE_KEY} is set twice")));
                }
                controls.gb_palette = Some(GbPalette::parse(value).map_err(at)?);
                continue;
            }
            if target == NES_CPU_KEY {
                if controls.nes_cpu.is_some() {
                    return Err(at(format!("{NES_CPU_KEY} is set twice")));
                }
                controls.nes_cpu = Some(parse_nes_cpu(value).map_err(at)?);
                continue;
            }
            let (player, button) = target
                .split_once('.')
                .and_then(|(p, b)| match p {
                    "p1" => Some((0, b)),
                    "p2" => Some((1, b)),
                    _ => None,
                })
                .ok_or_else(|| at(format!("unknown player in `{target}`; use p1 or p2")))?;
            let bit = BUTTON_NAMES
                .iter()
                .position(|&n| n == button)
                .ok_or_else(|| {
                    at(format!(
                        "unknown button `{button}`; valid buttons: {}",
                        BUTTON_NAMES.join(", ")
                    ))
                })?;
            if seen.contains(&(player, bit)) {
                return Err(at(format!("p{}.{button} is set twice", player + 1)));
            }
            seen.push((player, bit));
            let keys = value
                .split(',')
                .map(|name| parse_key(name.trim()).map_err(at))
                .collect::<Result<Vec<_>, _>>()?;
            controls.keys[player][bit] = keys;
        }
        controls.check_conflicts()?;
        Ok(controls)
    }

    /// Rejects a key bound to more than one button (of either player).
    fn check_conflicts(&self) -> Result<(), String> {
        let mut used: Vec<(Key, usize, usize)> = Vec::new();
        for (player, pad) in self.keys.iter().enumerate() {
            for (bit, keys) in pad.iter().enumerate() {
                for &key in keys {
                    if let Some(&(_, p, b)) = used.iter().find(|&&(k, _, _)| k == key) {
                        return Err(format!(
                            "key {} is bound twice: p{}.{} and p{}.{}",
                            key_name(key),
                            p + 1,
                            BUTTON_NAMES[b],
                            player + 1,
                            BUTTON_NAMES[bit]
                        ));
                    }
                    used.push((key, player, bit));
                }
            }
        }
        Ok(())
    }

    /// Human readable effective mapping (keyboard and gamepad).
    pub fn describe(&self) -> String {
        let mut out = String::new();
        for (player, bindings) in self.keys.iter().enumerate() {
            let _ = writeln!(out, "player {} keyboard:", player + 1);
            for (bit, keys) in bindings.iter().enumerate() {
                let names: Vec<&str> = keys.iter().map(|&k| key_name(k)).collect();
                let _ = writeln!(out, "  {:<6} = {}", BUTTON_NAMES[bit], names.join(", "));
            }
        }
        out.push_str(
            "gamepads (first -> player 1, second -> player 2): d-pad or left stick,\n  \
             South = A, West or East = B, Start = Start, Select/Back = Select;\n  \
             with X and Y (SNES): East = B, West = Y, North = X;\n  \
             L and R: shoulder buttons or triggers\n\
             x and y only act on the SNES, l and r on the SNES and GBA\n\
             save state: F2, save slot menu: F3, load state: F4,\n\
             reset: F5, quit: Esc",
        );
        out
    }
}

/// Candidate config files in lookup order:
/// `$XDG_CONFIG_HOME/retrobox/nes-input.conf`, then the same file in the
/// legacy `8bit-emulator` directory. `$XDG_CONFIG_HOME` falls back to
/// `$HOME/.config`.
pub fn default_config_paths(xdg: Option<String>, home: Option<String>) -> Vec<PathBuf> {
    let base = match xdg.filter(|s| !s.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => match home.filter(|s| !s.is_empty()) {
            Some(home) => PathBuf::from(home).join(".config"),
            None => return Vec::new(),
        },
    };
    [CONFIG_DIR, LEGACY_CONFIG_DIR]
        .iter()
        .map(|dir| base.join(dir).join(CONFIG_FILE))
        .collect()
}

/// Loads the effective controls: `explicit` (an error if unreadable),
/// else the first default config file that exists, else the defaults.
pub fn load_controls(explicit: Option<&str>) -> Result<Controls, String> {
    let (paths, required) = match explicit {
        Some(p) => (vec![PathBuf::from(p)], true),
        None => (
            default_config_paths(
                std::env::var("XDG_CONFIG_HOME").ok(),
                std::env::var("HOME").ok(),
            ),
            false,
        ),
    };
    for path in paths {
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if !required && e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        return Controls::from_config(&text).map_err(|e| format!("{}: {e}", path.display()));
    }
    Ok(Controls::default())
}

/// Direction bits for one stick or hat; y is positive up (gilrs).
pub fn stick_to_dpad(x: f32, y: f32) -> u16 {
    let mut mask = 0;
    if x <= -DEADZONE {
        mask |= pad::LEFT;
    }
    if x >= DEADZONE {
        mask |= pad::RIGHT;
    }
    if y <= -DEADZONE {
        mask |= pad::DOWN;
    }
    if y >= DEADZONE {
        mask |= pad::UP;
    }
    mask
}

/// How the gamepad face buttons map, chosen from the running machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaceLayout {
    /// Two face buttons (NES, Game Boy): South = A, West or East = B, so
    /// that Xbox and Nintendo style layouts both work.
    TwoButton,
    /// Four face buttons (SNES): South = A, East = B, West = Y, North = X.
    FourButton,
}

impl FaceLayout {
    /// The layout for a machine that reads the [`pad`] buttons `buttons`.
    pub fn for_buttons(buttons: u16) -> Self {
        if buttons & (pad::X | pad::Y) != 0 {
            Self::FourButton
        } else {
            Self::TwoButton
        }
    }
}

/// [`pad`] button for a gamepad button.
pub fn button_to_pad(button: Button, face: FaceLayout) -> u16 {
    match (button, face) {
        (Button::South, _) => pad::A,
        (Button::East, _) | (Button::West, FaceLayout::TwoButton) => pad::B,
        (Button::West, FaceLayout::FourButton) => pad::Y,
        (Button::North, FaceLayout::FourButton) => pad::X,
        (Button::LeftTrigger | Button::LeftTrigger2, _) => pad::L,
        (Button::RightTrigger | Button::RightTrigger2, _) => pad::R,
        (Button::Start, _) => pad::START,
        (Button::Select, _) => pad::SELECT,
        (Button::DPadUp, _) => pad::UP,
        (Button::DPadDown, _) => pad::DOWN,
        (Button::DPadLeft, _) => pad::LEFT,
        (Button::DPadRight, _) => pad::RIGHT,
        _ => 0,
    }
}

const MAPPED_BUTTONS: [Button; 14] = [
    Button::South,
    Button::West,
    Button::East,
    Button::North,
    Button::LeftTrigger,
    Button::LeftTrigger2,
    Button::RightTrigger,
    Button::RightTrigger2,
    Button::Start,
    Button::Select,
    Button::DPadUp,
    Button::DPadDown,
    Button::DPadLeft,
    Button::DPadRight,
];

/// [`pad`] mask from gamepad state: buttons, left stick and hat axes.
pub fn pad_mask(
    is_pressed: impl Fn(Button) -> bool,
    stick: (f32, f32),
    hat: (f32, f32),
    face: FaceLayout,
) -> u16 {
    let from_buttons = MAPPED_BUTTONS
        .iter()
        .filter(|&&b| is_pressed(b))
        .fold(0, |mask, &b| mask | button_to_pad(b, face));
    from_buttons | stick_to_dpad(stick.0, stick.1) | stick_to_dpad(hat.0, hat.1)
}

/// Whether a device is a real gamepad: it has a known mapping and the
/// South and Start buttons. Filters out LED controllers and the like that
/// show up as joysticks.
pub fn is_player_pad(mapped: bool, has_south: bool, has_start: bool) -> bool {
    mapped && has_south && has_start
}

/// A change of the player slot assignment.
#[derive(Debug, PartialEq, Eq)]
pub enum SlotChange<Id> {
    Lost(usize, Id),
    Assigned(usize, Id),
}

/// Updates `slots` given the currently connected usable pads (in
/// discovery order): pads that vanished free their slot, free slots take
/// the first pads not yet assigned.
pub fn reconcile<Id: Copy + PartialEq>(
    slots: &mut [Option<Id>; 2],
    present: &[Id],
) -> Vec<SlotChange<Id>> {
    let mut changes = Vec::new();
    for (port, slot) in slots.iter_mut().enumerate() {
        if let Some(id) = *slot
            && !present.contains(&id)
        {
            *slot = None;
            changes.push(SlotChange::Lost(port, id));
        }
    }
    for &id in present {
        if slots.contains(&Some(id)) {
            continue;
        }
        if let Some(port) = slots.iter().position(Option::is_none) {
            slots[port] = Some(id);
            changes.push(SlotChange::Assigned(port, id));
        }
    }
    changes
}

/// Connected gamepads assigned to players, polled through `gilrs`.
pub struct Gamepads {
    gilrs: Option<Gilrs>,
    slots: [Option<GamepadId>; 2],
}

impl Gamepads {
    /// Starts gamepad support; warns once and runs without it on failure.
    pub fn new() -> Self {
        let gilrs = match Gilrs::new() {
            Ok(g) => Some(g),
            Err(e) => {
                eprintln!("warning: gamepads unavailable ({e}); keyboard only");
                None
            }
        };
        let mut pads = Self {
            gilrs,
            slots: [None; 2],
        };
        pads.poll();
        pads
    }

    /// Drains pending events (which updates the cached pad state) and
    /// handles hotplug by reconciling the player slots.
    pub fn poll(&mut self) {
        let Some(gilrs) = &mut self.gilrs else {
            return;
        };
        while gilrs.next_event().is_some() {}
        let present: Vec<GamepadId> = gilrs
            .gamepads()
            .filter(|(_, pad)| {
                pad.is_connected()
                    && is_player_pad(
                        pad.mapping_source() != MappingSource::None,
                        pad.button_code(Button::South).is_some(),
                        pad.button_code(Button::Start).is_some(),
                    )
            })
            .map(|(id, _)| id)
            .collect();
        for change in reconcile(&mut self.slots, &present) {
            match change {
                SlotChange::Assigned(port, id) => {
                    println!("player {}: {}", port + 1, gilrs.gamepad(id).name());
                }
                SlotChange::Lost(port, id) => {
                    println!(
                        "player {}: {} disconnected",
                        port + 1,
                        gilrs.gamepad(id).name()
                    );
                }
            }
        }
    }

    /// Button mask of the pad assigned to `port`, 0 when none.
    pub fn mask(&self, port: usize, face: FaceLayout) -> u16 {
        let (Some(gilrs), Some(id)) = (&self.gilrs, self.slots[port]) else {
            return 0;
        };
        let pad = gilrs.gamepad(id);
        pad_mask(
            |b| pad.is_pressed(b),
            (pad.value(Axis::LeftStickX), pad.value(Axis::LeftStickY)),
            (pad.value(Axis::DPadX), pad.value(Axis::DPadY)),
            face,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_player_masks() {
        let c = Controls::default();
        let down = |keys: &'static [Key]| move |k| keys.contains(&k);
        assert_eq!(c.keyboard_mask(0, |_| false), 0);
        assert_eq!(
            c.keyboard_mask(0, down(&[Key::X, Key::Enter, Key::Left])),
            pad::A | pad::START | pad::LEFT
        );
        assert_eq!(c.keyboard_mask(0, down(&[Key::Z])), pad::B);
        assert_eq!(c.keyboard_mask(0, down(&[Key::Backspace])), pad::SELECT);
        assert_eq!(c.keyboard_mask(0, down(&[Key::RightShift])), pad::SELECT);
        assert_eq!(c.keyboard_mask(0, down(&[Key::W])), 0);
        assert_eq!(
            c.keyboard_mask(1, down(&[Key::W, Key::D, Key::K, Key::J])),
            pad::UP | pad::RIGHT | pad::A | pad::B
        );
        assert_eq!(
            c.keyboard_mask(1, down(&[Key::Space, Key::LeftShift, Key::S, Key::A])),
            pad::START | pad::SELECT | pad::DOWN | pad::LEFT
        );
        assert_eq!(
            c.keyboard_mask(0, down(&[Key::F, Key::V, Key::Q, Key::E])),
            pad::X | pad::Y | pad::L | pad::R
        );
        assert_eq!(
            c.keyboard_mask(1, down(&[Key::I, Key::U, Key::O, Key::P])),
            pad::X | pad::Y | pad::L | pad::R
        );
        assert_eq!(c.keyboard_mask(0, |_| true), 0x0FFF);
        assert_eq!(c.keyboard_mask(1, |_| true), 0x0FFF);
    }

    #[test]
    fn hotkeys_are_reserved() {
        let err = Controls::from_config("p1.l = F5").unwrap_err();
        assert!(err.contains("reserved for reset"), "{err}");
        let err = Controls::from_config("p1.a = f2").unwrap_err();
        assert!(err.contains("F2 is reserved for saving the state"), "{err}");
        let err = Controls::from_config("p1.start = F3").unwrap_err();
        assert!(
            err.contains("F3 is reserved for the save slot menu"),
            "{err}"
        );
        let err = Controls::from_config("p2.b = F4").unwrap_err();
        assert!(
            err.contains("F4 is reserved for loading the state"),
            "{err}"
        );
        let defaults = Controls::default();
        for key in [RESET_KEY, SAVE_STATE_KEY, SLOT_MENU_KEY, LOAD_STATE_KEY] {
            assert_eq!(defaults.keyboard_mask(0, |k| k == key), 0);
            assert_eq!(defaults.keyboard_mask(1, |k| k == key), 0);
        }
        let text = defaults.describe();
        assert!(
            text.contains("save state: F2, save slot menu: F3, load state: F4"),
            "{text}"
        );
    }

    #[test]
    fn menu_keys() {
        let only = |key: Key| menu_key(move |k| k == key);
        assert_eq!(only(Key::Escape), Some(MenuKey::Back));
        assert_eq!(only(Key::Enter), Some(MenuKey::Confirm));
        assert_eq!(only(SLOT_MENU_KEY), Some(MenuKey::Confirm));
        assert_eq!(only(SAVE_STATE_KEY), Some(MenuKey::Save));
        assert_eq!(only(LOAD_STATE_KEY), Some(MenuKey::Load));
        assert_eq!(only(Key::Up), Some(MenuKey::Up));
        assert_eq!(only(Key::Down), Some(MenuKey::Down));
        assert_eq!(only(Key::Key1), Some(MenuKey::Slot(1)));
        assert_eq!(only(Key::NumPad9), Some(MenuKey::Slot(9)));
        assert_eq!(only(Key::Key0), None);
        assert_eq!(only(Key::X), None);
        // Esc wins over anything else pressed in the same update.
        assert_eq!(menu_key(|_| true), Some(MenuKey::Back));
    }

    #[test]
    fn reserved_keys_are_not_bindable() {
        for (reserved, _) in RESERVED_KEYS {
            assert!(
                !KEY_NAMES
                    .iter()
                    .any(|(n, _)| n.eq_ignore_ascii_case(reserved)),
                "{reserved} is reserved but listed as bindable"
            );
        }
    }

    #[test]
    fn default_controls_have_no_conflicts() {
        assert_eq!(Controls::default().check_conflicts(), Ok(()));
    }

    #[test]
    fn config_valid_with_comments() {
        let text = "# my keys\n\n p1.a = c  # south paw\nP2.Select = Tab, LeftCtrl\n";
        let c = Controls::from_config(text).unwrap();
        assert_eq!(c.keyboard_mask(0, |k| k == Key::C), pad::A);
        assert_eq!(c.keyboard_mask(0, |k| k == Key::X), 0);
        assert_eq!(c.keyboard_mask(1, |k| k == Key::LeftCtrl), pad::SELECT);
        assert_eq!(c.keyboard_mask(1, |k| k == Key::LeftShift), 0);
        assert_eq!(Controls::from_config("").unwrap(), Controls::default());
    }

    #[test]
    fn config_sets_the_gb_palette() {
        assert_eq!(Controls::default().gb_palette, None);
        let c = Controls::from_config("p1.a = C\nGB.Palette = cgb-left-b # warm").unwrap();
        assert_eq!(c.gb_palette, GbPalette::parse("cgb-left-b").ok());
        assert_eq!(c.keyboard_mask(0, |k| k == Key::C), pad::A);
        let err = Controls::from_config("\ngb.palette = sepia").unwrap_err();
        assert!(
            err.starts_with("line 2:") && err.contains("cgb-up"),
            "{err}"
        );
        let err = Controls::from_config("gb.palette = dmg\ngb.palette = cgb").unwrap_err();
        assert!(err.starts_with("line 2:") && err.contains("twice"), "{err}");
    }

    #[test]
    fn config_sets_the_nes_cpu() {
        assert_eq!(Controls::default().nes_cpu, None);
        let c = Controls::from_config("p1.a = C\nNES.CPU = Late # 1990+").unwrap();
        assert_eq!(c.nes_cpu, Some(CpuRevision::LateGOrH));
        assert_eq!(c.keyboard_mask(0, |k| k == Key::C), pad::A);
        let c = Controls::from_config("nes.cpu = early\ngb.palette = cgb").unwrap();
        assert_eq!(c.nes_cpu, Some(CpuRevision::EarlyG));
        let err = Controls::from_config("\nnes.cpu = h").unwrap_err();
        assert!(
            err.starts_with("line 2:") && err.contains("early, late"),
            "{err}"
        );
        let err = Controls::from_config("nes.cpu = late\nnes.cpu = early").unwrap_err();
        assert!(err.starts_with("line 2:") && err.contains("twice"), "{err}");
    }

    #[test]
    fn config_bad_key_lists_valid_names() {
        let err = Controls::from_config("p1.a = X\np1.b = Banana").unwrap_err();
        assert!(err.starts_with("line 2:"), "{err}");
        assert!(
            err.contains("Banana") && err.contains("valid names") && err.contains("RightShift")
        );
        let err = Controls::from_config("p1.b = Escape").unwrap_err();
        assert!(err.contains("reserved"), "{err}");
    }

    #[test]
    fn config_bad_button_player_and_syntax() {
        let err = Controls::from_config("p1.turbo = X").unwrap_err();
        assert!(err.starts_with("line 1:") && err.contains("turbo") && err.contains("select"));
        let err = Controls::from_config("p3.a = X").unwrap_err();
        assert!(err.contains("p1 or p2"), "{err}");
        let err = Controls::from_config("\nnonsense").unwrap_err();
        assert!(err.starts_with("line 2:"), "{err}");
        assert!(Controls::from_config("p1.a =").is_err());
    }

    #[test]
    fn config_duplicates() {
        let err = Controls::from_config("p1.a = C\np1.a = V").unwrap_err();
        assert!(err.starts_with("line 2:") && err.contains("twice"), "{err}");
        let err = Controls::from_config("p1.a = Z").unwrap_err();
        assert!(err.contains("key Z is bound twice"), "{err}");
        let err = Controls::from_config("p2.a = X").unwrap_err();
        assert!(err.contains("p1.a") && err.contains("p2.a"), "{err}");
        // Swapping two keys is fine as long as the result is conflict free.
        assert!(Controls::from_config("p1.a = Z\np1.b = X").is_ok());
    }

    #[test]
    fn key_names_round_trip() {
        for &(name, key) in KEY_NAMES {
            assert_eq!(parse_key(name), Ok(key));
            assert_eq!(parse_key(&name.to_lowercase()), Ok(key));
            assert_eq!(key_name(key), name);
        }
    }

    #[test]
    fn describe_lists_both_players() {
        let text = Controls::default().describe();
        assert!(text.contains("player 1 keyboard") && text.contains("player 2 keyboard"));
        assert!(text.contains("select = RightShift, Backspace"));
        assert!(text.is_ascii());
    }

    #[test]
    fn config_path_resolution() {
        let some = |s: &str| Some(s.to_string());
        let paths = |base: &str| {
            vec![
                PathBuf::from(format!("{base}/retrobox/nes-input.conf")),
                PathBuf::from(format!("{base}/8bit-emulator/nes-input.conf")),
            ]
        };
        assert_eq!(default_config_paths(some("/x"), some("/h")), paths("/x"));
        assert_eq!(default_config_paths(None, some("/h")), paths("/h/.config"));
        assert_eq!(
            default_config_paths(some(""), some("/h")),
            paths("/h/.config")
        );
        assert!(default_config_paths(None, None).is_empty());
    }

    #[test]
    fn stick_deadzone() {
        assert_eq!(stick_to_dpad(0.0, 0.0), 0);
        assert_eq!(stick_to_dpad(0.49, -0.49), 0);
        assert_eq!(stick_to_dpad(0.5, 0.0), pad::RIGHT);
        assert_eq!(stick_to_dpad(-0.9, 0.0), pad::LEFT);
        assert_eq!(stick_to_dpad(0.0, 0.7), pad::UP);
        assert_eq!(stick_to_dpad(0.0, -1.0), pad::DOWN);
        assert_eq!(stick_to_dpad(1.0, 1.0), pad::RIGHT | pad::UP);
    }

    #[test]
    fn gamepad_buttons_map_two_button() {
        let two = |b| button_to_pad(b, FaceLayout::TwoButton);
        assert_eq!(two(Button::South), pad::A);
        assert_eq!(two(Button::West), pad::B);
        assert_eq!(two(Button::East), pad::B);
        assert_eq!(two(Button::North), 0);
        assert_eq!(two(Button::Start), pad::START);
        assert_eq!(two(Button::Select), pad::SELECT);
        assert_eq!(two(Button::DPadRight), pad::RIGHT);
        assert_eq!(two(Button::LeftTrigger), pad::L);
        assert_eq!(two(Button::RightTrigger2), pad::R);
        let all = pad_mask(|_| true, (0.0, 0.0), (0.0, 0.0), FaceLayout::TwoButton);
        assert_eq!(all, pad::BASIC | pad::L | pad::R);
        let some = pad_mask(
            |b| b == Button::South || b == Button::Start,
            (-1.0, 0.0),
            (0.0, 1.0),
            FaceLayout::TwoButton,
        );
        assert_eq!(some, pad::A | pad::START | pad::LEFT | pad::UP);
    }

    #[test]
    fn gamepad_buttons_map_four_button() {
        let four = |b| button_to_pad(b, FaceLayout::FourButton);
        assert_eq!(four(Button::South), pad::A);
        assert_eq!(four(Button::East), pad::B);
        assert_eq!(four(Button::West), pad::Y);
        assert_eq!(four(Button::North), pad::X);
        assert_eq!(four(Button::LeftTrigger2), pad::L);
        assert_eq!(four(Button::RightTrigger), pad::R);
        let all = pad_mask(|_| true, (0.0, 0.0), (0.0, 0.0), FaceLayout::FourButton);
        assert_eq!(all, 0x0FFF);
    }

    #[test]
    fn face_layout_follows_machine_buttons() {
        assert_eq!(FaceLayout::for_buttons(pad::BASIC), FaceLayout::TwoButton);
        assert_eq!(FaceLayout::for_buttons(0x0FFF), FaceLayout::FourButton);
    }

    #[test]
    fn merged_keyboard_and_pad() {
        let c = Controls::default();
        let kb = c.keyboard_mask(0, |k| k == Key::X);
        let from_pad = pad_mask(
            |b| b == Button::East,
            (0.0, 0.0),
            (0.0, 0.0),
            FaceLayout::TwoButton,
        );
        assert_eq!(kb | from_pad, pad::A | pad::B);
    }

    #[test]
    fn only_real_pads_qualify() {
        assert!(is_player_pad(true, true, true));
        assert!(!is_player_pad(false, true, true));
        assert!(!is_player_pad(true, false, true));
        assert!(!is_player_pad(true, true, false));
    }

    #[test]
    fn slots_assign_and_reassign() {
        let mut slots = [None; 2];
        assert_eq!(
            reconcile(&mut slots, &[10, 11, 12]),
            vec![SlotChange::Assigned(0, 10), SlotChange::Assigned(1, 11)]
        );
        assert_eq!(reconcile(&mut slots, &[10, 11, 12]), vec![]);
        // Player 1 leaves: pad 12 takes the free slot 0.
        assert_eq!(
            reconcile(&mut slots, &[11, 12]),
            vec![SlotChange::Lost(0, 10), SlotChange::Assigned(0, 12)]
        );
        assert_eq!(slots, [Some(12), Some(11)]);
        assert_eq!(
            reconcile(&mut slots, &[]),
            vec![SlotChange::Lost(0, 12), SlotChange::Lost(1, 11)]
        );
    }
}
