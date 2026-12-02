Category: Fixed

- NES: after the composite 2C02 skips the pre-render line's last dot
  on an odd frame, line 0's sprites draw their first pixel at x 0
  (where it can hit sprite 0) and leave a gap at their X position.
  AccuracyCoin's "Sprites On Scanline 0" now gives `$05`, the
  composite PPU pass, instead of the RGB PPU's `$09`. Save states
  move to version 10 (older ones still load).
