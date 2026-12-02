Category: Fixed

- NES: a `$4016` write reaches the controllers at the start of the
  next put cycle, so a put write followed by a get write never
  strobes them; AccuracyCoin's "Controller Strobing" passes.
- NES: back-to-back reads of `$4016` or `$4017` (an indexed dummy
  read then the real one) clock the controller once, like an
  NES-001; AccuracyCoin's "Controller Clocking" passes (was the
  Famicom result, `$09`).
