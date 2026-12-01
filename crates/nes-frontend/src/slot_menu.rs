//! The save slot selector drawn over the paused game (`F3`): slots 1-9,
//! each with the local time its state file was written (`3  2026-12-01
//! 14:05`) or `EMPTY`, under a line naming the zone (`TIMES UTC-3`), the
//! highlighted one as an inverted row. The web page labels its slots the
//! same way.
//!
//! Everything here is pure but [`local_offset`]: [`SlotMenu::key`]
//! turns a menu key into an action for the loop, [`SlotMenu::lines`]
//! lays the text out and [`draw`] paints it into the window buffer with
//! a built-in 5x7 font (only digits, A-Z, space, `-`, `+` and `:`),
//! scaled by an integer factor like the game picture. The local offset
//! comes from libc `localtime_r`; `std` has no time zone data. The zone
//! is a line of its own because a row with it does not fit the 160
//! pixel wide Game Boy picture.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::state::{self, SLOT_COUNT};

/// Glyph size in font pixels; glyphs advance by one more column.
const GLYPH_WIDTH: usize = 5;
const GLYPH_HEIGHT: usize = 7;
const ADVANCE: usize = GLYPH_WIDTH + 1;
/// Text line height in font pixels (2 rows of spacing).
const LINE_HEIGHT: usize = GLYPH_HEIGHT + 2;
/// Panel border around the text, in font pixels.
const PADDING: usize = 4;

/// Colors (`0x00RRGGBB`).
const PANEL: u32 = 0x0010_1828;
const TEXT: u32 = 0x00F0_F0F0;
const TITLE: u32 = 0x00FF_D040;

/// Title line, then the zone line, then one line per slot.
const FIRST_SLOT_LINE: usize = 2;

/// Keys the open menu reacts to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKey {
    Up,
    Down,
    /// A number key: jump to that slot.
    Slot(u8),
    /// Enter or `F3`.
    Confirm,
    /// Esc.
    Back,
    /// `F2`: save to the highlighted slot.
    Save,
    /// `F4`: load the highlighted slot.
    Load,
}

/// What the loop does after a menu key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    /// Stay open (the highlight may have moved).
    Stay,
    /// Close and make this the selected slot.
    Select(u8),
    /// Close and keep the selected slot.
    Cancel,
    /// Select this slot, save to it and stay open (its time refreshes).
    Save(u8),
    /// Select this slot, load it and close.
    Load(u8),
}

/// The time zone slot times show in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    /// The system's local time ([`local_offset`]).
    Local,
    /// A fixed offset in seconds east of UTC (tests).
    #[cfg(test)]
    Fixed(i32),
}

impl Zone {
    /// Seconds east of UTC at `time`.
    pub fn offset(self, time: SystemTime) -> i32 {
        match self {
            Zone::Local => local_offset(time),
            #[cfg(test)]
            Zone::Fixed(offset) => offset,
        }
    }
}

/// The open selector: the highlighted slot and each slot's save time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotMenu {
    pub highlighted: u8,
    pub times: [Option<SystemTime>; SLOT_COUNT as usize],
    pub zone: Zone,
}

impl SlotMenu {
    /// Opens on the `selected` slot, times in local time.
    pub fn new(selected: u8, times: [Option<SystemTime>; SLOT_COUNT as usize]) -> Self {
        Self::in_zone(selected, times, Zone::Local)
    }

    /// Opens on the `selected` slot, times in `zone`.
    pub fn in_zone(
        selected: u8,
        times: [Option<SystemTime>; SLOT_COUNT as usize],
        zone: Zone,
    ) -> Self {
        Self {
            highlighted: selected.clamp(1, SLOT_COUNT),
            times,
            zone,
        }
    }

    /// Applies one key.
    pub fn key(&mut self, key: MenuKey) -> MenuAction {
        match key {
            MenuKey::Up => {
                self.highlighted = state::prev_slot(self.highlighted);
                MenuAction::Stay
            }
            MenuKey::Down => {
                self.highlighted = state::next_slot(self.highlighted);
                MenuAction::Stay
            }
            MenuKey::Slot(slot) if (1..=SLOT_COUNT).contains(&slot) => {
                self.highlighted = slot;
                MenuAction::Stay
            }
            MenuKey::Slot(_) => MenuAction::Stay,
            MenuKey::Confirm => MenuAction::Select(self.highlighted),
            MenuKey::Back => MenuAction::Cancel,
            MenuKey::Save => MenuAction::Save(self.highlighted),
            MenuKey::Load => MenuAction::Load(self.highlighted),
        }
    }

    /// The menu text, one string per line. Each row uses the offset at
    /// its own time (summer or winter time); the zone line names the
    /// current one.
    pub fn lines(&self) -> Vec<String> {
        let zone = zone_label(self.zone.offset(SystemTime::now()));
        let mut lines = vec!["SAVE SLOT".to_string(), format!("TIMES {zone}")];
        for (slot, time) in (1..=SLOT_COUNT).zip(self.times) {
            let time = time.map(|t| (t, self.zone.offset(t)));
            lines.push(slot_line(slot, time));
        }
        lines.push(String::new());
        lines.push("ENTER SELECT  ESC BACK".to_string());
        lines.push("F2 SAVE  F4 LOAD".to_string());
        lines
    }

    /// Index in [`SlotMenu::lines`] of the highlighted slot.
    pub fn highlight_line(&self) -> usize {
        FIRST_SLOT_LINE + usize::from(self.highlighted) - 1
    }
}

/// One slot's line from its time and that time's offset (seconds east
/// of UTC): `3  2026-12-01 14:05` or `3  EMPTY`.
pub fn slot_line(slot: u8, time: Option<(SystemTime, i32)>) -> String {
    match time {
        Some((time, offset)) => format!("{slot}  {}", format_local(time, offset)),
        None => format!("{slot}  EMPTY"),
    }
}

/// `YYYY-MM-DD HH:MM` at `offset` seconds east of UTC; times before
/// 1970 count as 1970-01-01 00:00 UTC.
pub fn format_local(time: SystemTime, offset: i32) -> String {
    let secs = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let secs = i64::try_from(secs).unwrap_or(i64::MAX / 2) + i64::from(offset);
    let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
    let minutes = secs.rem_euclid(86_400) / 60;
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        minutes / 60,
        minutes % 60
    )
}

/// The zone of an offset in seconds east of UTC: `UTC`, `UTC-3`,
/// `UTC+5:30`. The web page (`main.js` `zoneLabel`) writes the same.
pub fn zone_label(offset: i32) -> String {
    let minutes = offset / 60;
    let sign = if minutes < 0 { '-' } else { '+' };
    match (minutes.abs() / 60, minutes.abs() % 60) {
        (0, 0) => "UTC".to_string(),
        (h, 0) => format!("UTC{sign}{h}"),
        (h, m) => format!("UTC{sign}{h}:{m:02}"),
    }
}

/// Seconds east of UTC of the local time zone at `time`, from libc
/// `localtime_r` (it reads `TZ` and the zone database; this program
/// never changes the environment, so the call is sound with other
/// threads running); 0 when it fails.
#[cfg(unix)]
pub fn local_offset(time: SystemTime) -> i32 {
    let secs = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let Ok(secs) = libc::time_t::try_from(secs) else {
        return 0;
    };
    // SAFETY: `tm` is plain data (integers and, on some systems, a
    // pointer) for which all zero bytes are valid.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are valid for the call, which keeps neither.
    if unsafe { libc::localtime_r(&secs, &mut tm) }.is_null() {
        return 0;
    }
    i32::try_from(tm.tm_gmtoff).unwrap_or(0)
}

/// Systems without libc show slot times in UTC (labelled so).
#[cfg(not(unix))]
pub fn local_offset(_time: SystemTime) -> i32 {
    0
}

/// Proleptic Gregorian date of a day count since 1970-01-01 (Howard
/// Hinnant's `civil_from_days`).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Rows of a glyph, bit 4 the leftmost column; lower case draws as upper
/// case and anything without a glyph as a blank.
fn glyph(c: char) -> [u8; GLYPH_HEIGHT] {
    match c.to_ascii_uppercase() {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0A],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        _ => [0; GLYPH_HEIGHT],
    }
}

/// Fills a rectangle, clipped to the `width` x `height` buffer.
fn fill_rect(buf: &mut [u32], width: usize, rect: (usize, usize, usize, usize), color: u32) {
    let height = buf.len() / width.max(1);
    let (x, y, w, h) = rect;
    for row in y.min(height)..(y + h).min(height) {
        let line = &mut buf[row * width..(row + 1) * width];
        line[x.min(width)..(x + w).min(width)].fill(color);
    }
}

/// Draws `text` with its top-left corner at (`x`, `y`), each font pixel
/// a `scale` x `scale` square; clipped to the buffer.
pub fn draw_text(
    buf: &mut [u32],
    width: usize,
    x: usize,
    y: usize,
    scale: usize,
    text: &str,
    color: u32,
) {
    for (i, c) in text.chars().enumerate() {
        let left = x + i * ADVANCE * scale;
        for (row, bits) in glyph(c).into_iter().enumerate() {
            for col in 0..GLYPH_WIDTH {
                if bits & (0x10 >> col) != 0 {
                    let rect = (left + col * scale, y + row * scale, scale, scale);
                    fill_rect(buf, width, rect, color);
                }
            }
        }
    }
}

/// Size of the menu panel in font pixels for `lines`.
pub fn panel_size(lines: &[String]) -> (usize, usize) {
    let columns = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    (
        columns * ADVANCE - 1 + 2 * PADDING,
        lines.len() * LINE_HEIGHT - 2 + 2 * PADDING,
    )
}

/// Dims the picture in `buf` (the paused game) and draws the menu panel
/// centered on it, font pixels scaled by `scale`.
pub fn draw(buf: &mut [u32], width: usize, scale: usize, menu: &SlotMenu) {
    for pixel in buf.iter_mut() {
        *pixel = (*pixel >> 1) & 0x007F_7F7F;
    }
    let height = buf.len() / width.max(1);
    let lines = menu.lines();
    let (panel_w, panel_h) = panel_size(&lines);
    let (panel_w, panel_h) = (panel_w * scale, panel_h * scale);
    let left = width.saturating_sub(panel_w) / 2;
    let top = height.saturating_sub(panel_h) / 2;
    fill_rect(buf, width, (left, top, panel_w, panel_h), PANEL);
    let text_left = left + PADDING * scale;
    for (i, line) in lines.iter().enumerate() {
        let y = top + (PADDING + i * LINE_HEIGHT) * scale;
        let color = if i == 0 {
            TITLE
        } else if i == menu.highlight_line() {
            // Inverted row across the panel's inner width.
            let bar = (
                text_left - scale,
                y - scale,
                panel_w - 2 * (PADDING - 1) * scale,
                LINE_HEIGHT * scale,
            );
            fill_rect(buf, width, bar, TEXT);
            PANEL
        } else {
            TEXT
        };
        draw_text(buf, width, text_left, y, scale, line, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at(secs: u64) -> Option<SystemTime> {
        Some(UNIX_EPOCH + Duration::from_secs(secs))
    }

    fn empty() -> [Option<SystemTime>; SLOT_COUNT as usize] {
        [None; SLOT_COUNT as usize]
    }

    #[test]
    fn formats_dates_at_an_offset() {
        let fmt = |secs, offset| format_local(at(secs).unwrap(), offset);
        assert_eq!(fmt(0, 0), "1970-01-01 00:00");
        assert_eq!(fmt(1_796_133_900, 0), "2026-12-01 14:05");
        assert_eq!(fmt(951_868_740 + 59, 0), "2000-02-29 23:59");
        assert_eq!(fmt(4_107_542_400, 0), "2100-03-01 00:00");
        assert_eq!(
            format_local(UNIX_EPOCH - Duration::from_secs(5), 0),
            "1970-01-01 00:00"
        );
        // West of UTC back across midnight into a leap day, east by
        // 5:30 and by 14 hours into the next day.
        assert_eq!(fmt(1_796_133_900, -3 * 3600), "2026-12-01 11:05");
        assert_eq!(fmt(951_868_800, -3600), "2000-02-29 23:00");
        assert_eq!(fmt(1_796_133_900, 19_800), "2026-12-01 19:35");
        assert_eq!(fmt(1_796_133_900, 14 * 3600), "2026-12-02 04:05");
        assert_eq!(fmt(0, -3600), "1969-12-31 23:00");
    }

    #[test]
    fn labels_zones() {
        assert_eq!(zone_label(0), "UTC");
        assert_eq!(zone_label(-3 * 3600), "UTC-3");
        assert_eq!(zone_label(3600), "UTC+1");
        assert_eq!(zone_label(19_800), "UTC+5:30");
        assert_eq!(zone_label(-9_000), "UTC-2:30");
        assert_eq!(zone_label(12 * 3600 + 45 * 60), "UTC+12:45");
        assert_eq!(zone_label(30), "UTC");
    }

    #[test]
    fn local_offset_is_a_real_zone() {
        // Real zones lie between UTC-12 and UTC+14.
        let offset = local_offset(SystemTime::now());
        assert!((-12 * 3600..=14 * 3600).contains(&offset), "{offset}");
    }

    #[test]
    fn lines_list_every_slot() {
        let mut times = empty();
        times[2] = at(1_796_133_900);
        let menu = SlotMenu::in_zone(3, times, Zone::Fixed(-3 * 3600));
        let lines = menu.lines();
        assert_eq!(lines[0], "SAVE SLOT");
        assert_eq!(lines[1], "TIMES UTC-3");
        assert_eq!(lines[FIRST_SLOT_LINE], "1  EMPTY");
        assert_eq!(lines[FIRST_SLOT_LINE + 2], "3  2026-12-01 11:05");
        assert_eq!(lines[FIRST_SLOT_LINE + 8], "9  EMPTY");
        assert!(lines.contains(&"ENTER SELECT  ESC BACK".to_string()));
        assert_eq!(menu.highlight_line(), FIRST_SLOT_LINE + 2);
        let row = times[2].map(|t| (t, -3 * 3600));
        assert_eq!(lines[menu.highlight_line()], slot_line(3, row));
    }

    #[test]
    fn keys_move_wrap_and_close() {
        let mut menu = SlotMenu::new(1, empty());
        assert_eq!(menu.key(MenuKey::Up), MenuAction::Stay);
        assert_eq!(menu.highlighted, 9);
        assert_eq!(menu.key(MenuKey::Down), MenuAction::Stay);
        assert_eq!(menu.highlighted, 1);
        menu.key(MenuKey::Down);
        assert_eq!(menu.highlighted, 2);
        menu.key(MenuKey::Slot(7));
        assert_eq!(menu.highlighted, 7);
        menu.key(MenuKey::Slot(0));
        assert_eq!(menu.highlighted, 7);
        assert_eq!(menu.key(MenuKey::Confirm), MenuAction::Select(7));
        assert_eq!(menu.key(MenuKey::Back), MenuAction::Cancel);
        assert_eq!(menu.key(MenuKey::Save), MenuAction::Save(7));
        assert_eq!(menu.key(MenuKey::Load), MenuAction::Load(7));
        assert_eq!(SlotMenu::new(0, empty()).highlighted, 1);
    }

    #[test]
    fn draws_a_glyph_at_scale() {
        // `1`: rows 00100, 01100, 00100 ... 01110, at 2x.
        let width = 12;
        let mut buf = vec![0; width * 14];
        draw_text(&mut buf, width, 0, 0, 2, "1", 7);
        let lit = |x: usize, y: usize| buf[y * width + x] == 7;
        assert!(lit(4, 0) && lit(5, 1) && !lit(3, 0) && !lit(6, 0));
        assert!(lit(2, 2) && lit(4, 3) && !lit(0, 2));
        assert!(lit(2, 12) && lit(7, 13) && !lit(8, 12));
        assert_eq!(buf.iter().filter(|&&p| p == 7).count(), 10 * 4);
        // Clipped at the buffer edge, no panic.
        draw_text(&mut buf, width, 10, 12, 2, "WW", 1);
    }

    #[test]
    fn panel_fits_the_smallest_screen() {
        let times = empty().map(|_| at(4_107_542_400));
        // The longest zone line: TIMES UTC-12:45 style.
        let zone = Zone::Fixed(-(12 * 3600 + 45 * 60));
        let (w, h) = panel_size(&SlotMenu::in_zone(1, times, zone).lines());
        // Game Boy 160x144 is the smallest picture; the window is an
        // integer multiple of it, as is the font scale.
        assert!(w <= 160 && h <= 144, "{w}x{h}");
    }

    #[test]
    fn draw_dims_and_inverts_the_highlight() {
        let (width, height, scale) = (160, 144, 1);
        let mut buf = vec![0x00FF_FFFF; width * height];
        let menu = SlotMenu::new(2, empty());
        draw(&mut buf, width, scale, &menu);
        assert_eq!(buf[0], 0x007F_7F7F);
        let (pw, ph) = panel_size(&menu.lines());
        let (left, top) = ((width - pw) / 2, (height - ph) / 2);
        assert_eq!(buf[top * width + left], PANEL);
        // The highlight bar is TEXT colored just left of its text.
        let y = top + PADDING + menu.highlight_line() * LINE_HEIGHT;
        assert_eq!(buf[y * width + left + PADDING - 1], TEXT);
        // A row that is not highlighted keeps the panel color there.
        let y = top + PADDING + (menu.highlight_line() + 1) * LINE_HEIGHT;
        assert_eq!(buf[y * width + left + PADDING - 1], PANEL);
    }
}
