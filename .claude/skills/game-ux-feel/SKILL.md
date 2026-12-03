---
name: game-ux-feel
description: >
  Design how a game is operated and how it feels: controls and input
  mapping, HUD, menus and screen flow, information shown to the
  player, feedback, audio design (music, sound effects, jingles) and
  game feel (responsiveness, juice, hit-stop, camera). Use when
  specifying controls or menus, deciding what the HUD shows, writing a
  sound list, or making a game feel tighter, clearer or more
  satisfying.
metadata:
  version: "0.1"
argument-hint: "[controls, screen, sound or feel issue]"
---

# UI, Audio And Game Feel

UI covers menus, the HUD, and the input and feedback loop: how much
the player knows, how they give input, and how far they can interact.
These choices strongly affect the mood of the game. Audio design
covers music, sound effects, voice, and title and menu jingles.
Together with UI and the other disciplines, they form the user
experience: game feel, the smooth flow of input and response.

## 1. Controls

- Write a control table for every game state (field, menu, dialogue,
  pause), giving each button's action. Do not leave buttons
  unassigned without reason.
- Fit the target pad: NES and Game Boy have a D-pad, A, B, Start and
  Select; SNES adds X, Y, L and R; GBA adds L and R. Do not design a
  verb that needs more buttons than the pad has.
- Keep conventions consistent: confirm and cancel buttons never swap
  between screens, and Start pauses.
- Specify input timing in frames: buffer windows (accept a jump
  pressed 4 frames before landing), coyote time (jump allowed 5
  frames after leaving a ledge), repeat rates for held directions in
  menus.
- Keep the core matching the repo frontends: retrobox maps keyboards
  and gamepads to the console pad in the frontend crates, so design
  for the console pad, not for a PC keyboard.

## 2. Information And HUD

- List everything the player needs to know: health, resources, goal,
  position, timers, and enemy state. For each one, decide if it is
  always shown, shown on change, shown on request, or diegetic
  (shown in the world itself).
- Show only what changes decisions. Every HUD element takes tiles,
  sprites and screen space on small screens.
- On retro hardware, plan the HUD's region: a status bar split with a
  raster effect (sprite-0 hit, an LCD interrupt or HDMA), a window
  layer on Game Boy, or sprites. Check the budget with
  `emu-investigator`.

## 3. Screen Flow

Draw an ASCII flow of every screen: boot -> title -> file select ->
game -> pause -> game over -> continue or title. For each screen
give: inputs, outputs, default selection, and what Cancel does.

## 4. Feedback And Game Feel

For each player action, specify:
- **Input -> response latency** in frames (target: the next frame).
- **Animation:** anticipation, action and recovery frames, and which
  frames can be cancelled.
- **Juice:** squash and stretch, flash, particles, screen shake (amount
  in pixels and duration), hit-stop (frames to freeze on impact),
  knockback.
- **Sound:** which effect fires on which frame.
- **Camera:** dead zone, look-ahead, and how fast it catches up.

Tune feel with a prototype. A feel spec gives starting values, and
playtests fix them (`game-playtest`).

## 5. Audio Design

- **Sound list:** id, trigger, priority, channel, length and loop. On
  retro chips, sound effects steal music channels. Decide which
  channel each effect uses and which music part drops out.
- **Music list:** per area or state: mood, tempo, loop length, and
  transitions such as a fade or a sting.
- **Jingles:** title, level clear, item get, game over, each short and
  distinct.
- Audio is feedback: every important event has a sound, and different
  events never share one.
- All music and sounds are original. Never transcribe music from an
  existing game.

## 6. Accessibility

Remappable controls where the frontend allows, no colour-only
information (check in greyscale, which suits Game Boy too), no
mandatory rapid tapping, adjustable text speed, and readable contrast.

## 7. Output

Return the control tables, HUD list and layout sketch, screen flow,
feel spec per action, the sound and music lists, and the tuning knobs
for playtest.
