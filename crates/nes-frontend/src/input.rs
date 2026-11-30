//! Controller input: remappable keyboard bindings and gamepads, merged
//! into the two NES button masks passed to `Nes::set_buttons`.
//!
//! The mapping logic is pure (config parsing, key names, stick deadzone,
//! gamepad button to NES button, slot assignment) so it is unit tested
//! without a window or real hardware; only [`Gamepads`] talks to `gilrs`.

use std::fmt::Write as _;
use std::path::PathBuf;

use gilrs::{Axis, Button, GamepadId, Gilrs, MappingSource};
use minifb::Key;
use nes_core::buttons;

/// Stick travel (0.0 to 1.0) above which a direction counts as pressed.
pub const DEADZONE: f32 = 0.5;

/// Config file name below `$XDG_CONFIG_HOME/8bit-emulator/`.
pub const CONFIG_FILE: &str = "nes-input.conf";

/// Button names as used in the config file, in `nes_core::buttons` bit
/// order (the index is the bit number).
pub const BUTTON_NAMES: [&str; 8] = ["a", "b", "select", "start", "up", "down", "left", "right"];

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
    ("F2", Key::F2),
    ("F3", Key::F3),
    ("F4", Key::F4),
    ("F5", Key::F5),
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
            let reason = if name.eq_ignore_ascii_case("escape") || name.eq_ignore_ascii_case("esc")
            {
                "Escape is reserved for quitting".to_string()
            } else {
                format!("unknown key name `{name}`")
            };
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
/// that press the NES button with mask `1 << bit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Controls {
    keys: [[Vec<Key>; 8]; 2],
}

impl Default for Controls {
    fn default() -> Self {
        // Order: A, B, Select, Start, Up, Down, Left, Right.
        let player = |keys: [&[Key]; 8]| keys.map(<[Key]>::to_vec);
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
                ]),
            ],
        }
    }
}

impl Controls {
    /// Button mask of keyboard `player` (0 or 1) given the key state.
    pub fn keyboard_mask(&self, player: usize, is_down: impl Fn(Key) -> bool) -> u8 {
        self.keys[player]
            .iter()
            .enumerate()
            .filter(|(_, keys)| keys.iter().any(|&k| is_down(k)))
            .fold(0, |mask, (bit, _)| mask | (1 << bit))
    }

    /// Applies config file text on top of the defaults. A line
    /// `p1.a = X` (or `p2.select = LeftShift, Tab`) replaces all keys of
    /// that button; `#` starts a comment. Errors name the line.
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
        for (player, pad) in self.keys.iter().enumerate() {
            let _ = writeln!(out, "player {} keyboard:", player + 1);
            for (bit, keys) in pad.iter().enumerate() {
                let names: Vec<&str> = keys.iter().map(|&k| key_name(k)).collect();
                let _ = writeln!(out, "  {:<6} = {}", BUTTON_NAMES[bit], names.join(", "));
            }
        }
        out.push_str(
            "gamepads (first -> player 1, second -> player 2): d-pad or left stick,\n  \
             South = A, West or East = B, Start = Start, Select/Back = Select\n\
             quit: Esc",
        );
        out
    }
}

/// `$XDG_CONFIG_HOME/8bit-emulator/nes-input.conf`, falling back to
/// `$HOME/.config/...`.
pub fn default_config_path(xdg: Option<String>, home: Option<String>) -> Option<PathBuf> {
    let base = match xdg.filter(|s| !s.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(home.filter(|s| !s.is_empty())?).join(".config"),
    };
    Some(base.join("8bit-emulator").join(CONFIG_FILE))
}

/// Loads the effective controls: `explicit` (an error if unreadable),
/// else the default config file when it exists, else the defaults.
pub fn load_controls(explicit: Option<&str>) -> Result<Controls, String> {
    let (path, required) = match explicit {
        Some(p) => (Some(PathBuf::from(p)), true),
        None => (
            default_config_path(
                std::env::var("XDG_CONFIG_HOME").ok(),
                std::env::var("HOME").ok(),
            ),
            false,
        ),
    };
    let Some(path) = path else {
        return Ok(Controls::default());
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if !required && e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Controls::default());
        }
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    Controls::from_config(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Direction bits for one stick or hat; y is positive up (gilrs).
pub fn stick_to_dpad(x: f32, y: f32) -> u8 {
    let mut mask = 0;
    if x <= -DEADZONE {
        mask |= buttons::LEFT;
    }
    if x >= DEADZONE {
        mask |= buttons::RIGHT;
    }
    if y <= -DEADZONE {
        mask |= buttons::DOWN;
    }
    if y >= DEADZONE {
        mask |= buttons::UP;
    }
    mask
}

/// NES button for a gamepad button (both West and East map to B so that
/// Xbox and Nintendo style layouts work).
pub fn button_to_nes(button: Button) -> u8 {
    match button {
        Button::South => buttons::A,
        Button::West | Button::East => buttons::B,
        Button::Start => buttons::START,
        Button::Select => buttons::SELECT,
        Button::DPadUp => buttons::UP,
        Button::DPadDown => buttons::DOWN,
        Button::DPadLeft => buttons::LEFT,
        Button::DPadRight => buttons::RIGHT,
        _ => 0,
    }
}

const MAPPED_BUTTONS: [Button; 9] = [
    Button::South,
    Button::West,
    Button::East,
    Button::Start,
    Button::Select,
    Button::DPadUp,
    Button::DPadDown,
    Button::DPadLeft,
    Button::DPadRight,
];

/// NES mask from gamepad state: buttons, left stick and hat axes.
pub fn pad_mask(is_pressed: impl Fn(Button) -> bool, stick: (f32, f32), hat: (f32, f32)) -> u8 {
    let from_buttons = MAPPED_BUTTONS
        .iter()
        .filter(|&&b| is_pressed(b))
        .fold(0, |mask, &b| mask | button_to_nes(b));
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
    pub fn mask(&self, port: usize) -> u8 {
        let (Some(gilrs), Some(id)) = (&self.gilrs, self.slots[port]) else {
            return 0;
        };
        let pad = gilrs.gamepad(id);
        pad_mask(
            |b| pad.is_pressed(b),
            (pad.value(Axis::LeftStickX), pad.value(Axis::LeftStickY)),
            (pad.value(Axis::DPadX), pad.value(Axis::DPadY)),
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
            buttons::A | buttons::START | buttons::LEFT
        );
        assert_eq!(c.keyboard_mask(0, down(&[Key::Z])), buttons::B);
        assert_eq!(c.keyboard_mask(0, down(&[Key::Backspace])), buttons::SELECT);
        assert_eq!(
            c.keyboard_mask(0, down(&[Key::RightShift])),
            buttons::SELECT
        );
        assert_eq!(c.keyboard_mask(0, down(&[Key::W])), 0);
        assert_eq!(
            c.keyboard_mask(1, down(&[Key::W, Key::D, Key::K, Key::J])),
            buttons::UP | buttons::RIGHT | buttons::A | buttons::B
        );
        assert_eq!(
            c.keyboard_mask(1, down(&[Key::Space, Key::LeftShift, Key::S, Key::A])),
            buttons::START | buttons::SELECT | buttons::DOWN | buttons::LEFT
        );
        assert_eq!(c.keyboard_mask(0, |_| true), 0xFF);
        assert_eq!(c.keyboard_mask(1, |_| true), 0xFF);
    }

    #[test]
    fn default_controls_have_no_conflicts() {
        assert_eq!(Controls::default().check_conflicts(), Ok(()));
    }

    #[test]
    fn config_valid_with_comments() {
        let text = "# my keys\n\n p1.a = c  # south paw\nP2.Select = Tab, LeftCtrl\n";
        let c = Controls::from_config(text).unwrap();
        assert_eq!(c.keyboard_mask(0, |k| k == Key::C), buttons::A);
        assert_eq!(c.keyboard_mask(0, |k| k == Key::X), 0);
        assert_eq!(c.keyboard_mask(1, |k| k == Key::LeftCtrl), buttons::SELECT);
        assert_eq!(c.keyboard_mask(1, |k| k == Key::LeftShift), 0);
        assert_eq!(Controls::from_config("").unwrap(), Controls::default());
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
        assert_eq!(
            default_config_path(some("/x"), some("/h")),
            Some(PathBuf::from("/x/8bit-emulator/nes-input.conf"))
        );
        assert_eq!(
            default_config_path(None, some("/h")),
            Some(PathBuf::from("/h/.config/8bit-emulator/nes-input.conf"))
        );
        assert_eq!(
            default_config_path(some(""), some("/h")),
            Some(PathBuf::from("/h/.config/8bit-emulator/nes-input.conf"))
        );
        assert_eq!(default_config_path(None, None), None);
    }

    #[test]
    fn stick_deadzone() {
        assert_eq!(stick_to_dpad(0.0, 0.0), 0);
        assert_eq!(stick_to_dpad(0.49, -0.49), 0);
        assert_eq!(stick_to_dpad(0.5, 0.0), buttons::RIGHT);
        assert_eq!(stick_to_dpad(-0.9, 0.0), buttons::LEFT);
        assert_eq!(stick_to_dpad(0.0, 0.7), buttons::UP);
        assert_eq!(stick_to_dpad(0.0, -1.0), buttons::DOWN);
        assert_eq!(stick_to_dpad(1.0, 1.0), buttons::RIGHT | buttons::UP);
    }

    #[test]
    fn gamepad_buttons_map_to_nes() {
        assert_eq!(button_to_nes(Button::South), buttons::A);
        assert_eq!(button_to_nes(Button::West), buttons::B);
        assert_eq!(button_to_nes(Button::East), buttons::B);
        assert_eq!(button_to_nes(Button::North), 0);
        assert_eq!(button_to_nes(Button::Start), buttons::START);
        assert_eq!(button_to_nes(Button::Select), buttons::SELECT);
        assert_eq!(button_to_nes(Button::DPadRight), buttons::RIGHT);
        assert_eq!(pad_mask(|_| true, (0.0, 0.0), (0.0, 0.0)), 0xFF);
        let some = pad_mask(
            |b| b == Button::South || b == Button::Start,
            (-1.0, 0.0),
            (0.0, 1.0),
        );
        assert_eq!(
            some,
            buttons::A | buttons::START | buttons::LEFT | buttons::UP
        );
    }

    #[test]
    fn merged_keyboard_and_pad() {
        let c = Controls::default();
        let kb = c.keyboard_mask(0, |k| k == Key::X);
        let pad = pad_mask(|b| b == Button::East, (0.0, 0.0), (0.0, 0.0));
        assert_eq!(kb | pad, buttons::A | buttons::B);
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
