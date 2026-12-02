Category: Fixed

- NES: a `$4016` write reaches the controllers at the start of the
  next put cycle, so a put write followed by a get write never
  strobes them; AccuracyCoin's "Controller Strobing" passes.
