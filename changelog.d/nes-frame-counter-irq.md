Category: Fixed

- NES: with frame IRQs inhibited (`$4017` bit 6), the frame IRQ flag
  still reads as set in `$4015` on cycles 29828 and 29829 of the
  4-step sequence and clears on 29830, without raising an IRQ.
  AccuracyCoin's "Frame Counter IRQ" now passes (was error J), and
  the AccuracyCoin runner also plays its "APU Tests" page.
