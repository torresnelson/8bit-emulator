Category: Fixed

- NES: the background pattern shifters shift in 1 (high plane) and 0
  (low plane) and the attribute shifters their 1-bit latches, and the
  background fetches and shifters see a rendering change one dot
  after the sprite logic, so toggling rendering mid-line shows the
  serial inputs. AccuracyCoin "BG Serial In" passes.
