Category: Fixed

- NES: sprites are evaluated and fetched dot by dot: evaluation
  starts at `OAMADDR` (its first sprite counts as sprite 0) and
  scans for overflow with the hardware's bug, the fetches check the
  range again with the current sprite height, the pre-render line
  fetches stale secondary OAM, and 8 output units keep their X
  counters and stale shifters through forced blank. blargg's
  `sprite_overflow_tests` all pass and six more AccuracyCoin sprite
  tests do; `sprite_hit_tests` and `sprite_overflow_tests` now run
  in CI. Save states move to version 7 (older ones still load).
