Category: Fixed

- Game Boy: `GameBoy::reset` keeps the MBC3 real-time clock (live
  and latched registers, halt, carry and the sub-second phase), as
  the clock has its own battery; it used to restart from zero.
