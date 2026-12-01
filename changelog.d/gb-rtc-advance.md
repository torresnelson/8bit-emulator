Category: Added
Group: Game Boy and Game Boy Color

- `gb-core`: `GameBoy::advance_rtc(micros)` advances the MBC3 clock
  by host time without running the CPU, carrying the sub-second
  phase (base-clock cycles, fraction rounded down per call).
