Category: Fixed

- NES: sprites are evaluated and fetched dot by dot: evaluation
  starts at `OAMADDR` (its first sprite counts as sprite 0) and
  scans for overflow with the hardware's bug, the fetches check the
  range again with the current sprite height, the pre-render line
  fetches stale secondary OAM, the secondary OAM address can freeze
  or fall behind like the hardware's, `PPUMASK` reaches the fetches
  one dot late, 8 output units keep their X counters and stale
  shifters through forced blank, and turning rendering off mid-frame
  corrupts an OAM row. A `PPUSTATUS` read samples the sprite flags
  as it ends. blargg's `sprite_overflow_tests` all pass and ten more
  AccuracyCoin tests do (every "Sprite Evaluation" and "Advanced
  Sprite Evaluation" test); `sprite_hit_tests` and
  `sprite_overflow_tests` now run in CI. Save states move to
  version 7 (older ones still load).
