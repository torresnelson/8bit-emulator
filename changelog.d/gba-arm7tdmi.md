Category: Added
Group: Game Boy Advance

- `arm7tdmi`: ARM7TDMI (ARMv4T) CPU core for the Game Boy Advance:
  ARM and Thumb states, banked modes, exceptions, visible pipeline,
  `Bus` trait with fetch and idle hooks, `skip_bios` boot state.
- `scripts/fetch-arm7tdmi-testdata.sh` and a SingleStepTests ARM7TDMI
  runner: 2,250,000 / 2,250,000 cases pass (registers, pipeline and
  bus access order).
