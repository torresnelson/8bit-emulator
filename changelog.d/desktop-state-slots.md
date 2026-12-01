Category: Added
Group: Save states

- Desktop `nes`: 9 save slots per game. `F3` selects the next slot
  (9 wraps to 1), `F2`/`F4` save and load the selected one; slot 1
  stays `<rom>.state` so existing saves load, slot N is
  `<rom>.N.state`. The window title names the slot (`slot 3 saved`,
  `slot 3 selected (empty)`). `F3` is now reserved and can no longer
  be bound in the input config file.
