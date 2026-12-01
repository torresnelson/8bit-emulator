Category: Added
Group: Game Boy Advance

- `gba-apu`: GBA sound unit. The legacy PSG channels reuse `gb-apu`
  (new `Model::Gba`: two wave RAM banks, 64-sample mode, forced 75%
  wave volume), plus the Direct Sound A/B FIFOs with timer-driven
  playback and sound DMA requests, `SOUNDCNT_L/H/X`, `SOUNDBIAS`
  (bias and sampling resolution) and stereo `i16`/`f32` output
  resampled to the host rate.
