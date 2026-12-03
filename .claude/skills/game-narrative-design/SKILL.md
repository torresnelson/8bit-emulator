---
name: game-narrative-design
description: >
  Design and write a game's narrative: premise, characters, story
  structure, how story is delivered through play, environment and
  text, branching and choice, and the dialogue and on-screen text
  itself within retro text budgets. Use when adding story to a game,
  writing dialogue or item text, deciding how much narrative a game
  needs, or fixing story that fights the gameplay.
metadata:
  version: "0.1"
argument-hint: "[premise, scene or script]"
---

# Narrative Design And Game Writing

Narrative gives context to what happens in play and can add
entertainment value, but not every game needs it: the original
*Tetris* has none. Narrative can drive development from the start or
be layered onto a design that began with mechanics. Game writing is
the dialogue, text and story, delivered through text, voice, images
and music.

## 1. Decide How Much Narrative

- **None:** pure systems; the rules are the experience.
- **Framing:** a premise and an ending (a title screen line and a
  final scene).
- **Environmental:** the story told through places, objects and
  enemy design, with little text.
- **Embedded:** scripted scenes and dialogue on a fixed path.
- **Branching or emergent:** player choices, or stories that arise
  from the systems.

Choose the lightest level that serves the experience statement.

## 2. Story Foundations

- **Premise:** who wants what, what stops them, and what is at stake.
  One sentence.
- **Player role:** is the player the character, the character's
  guide, or a witness? Align the character's goal with the player's
  goal so the story never asks for what the rules do not let the
  player do (ludonarrative consistency).
- **Characters:** for each: want, need, voice (three adjectives), and
  role in play (ally, rival, boss, merchant).
- **Structure:** three acts, kishotenketsu, or a loop structure for
  repeating games. Map each story beat to a level beat in
  `game-level-design`.

## 3. Delivery

- **Show through play first:** the environment, enemy behaviour and
  the level itself. Use text only for what play cannot carry.
- **Short, skippable and replayable:** never block play for long; let
  the player skip text, and make important information available again.
- **Tutorial text:** prefer teaching through the level. When text is
  needed, give the verb and the button, once, at the moment of use.
- **Branching:** list every choice, what it changes and when the
  player sees the effect. Keep branches converging to control scope.

## 4. Writing Within Retro Limits

- Measure every text box in characters per line and lines per box at
  the target resolution and font (for example 8x8 tiles give 32
  columns on a 256-pixel-wide screen, minus borders).
- Count the font's tiles against the tile budget. A limited character
  set may forbid lowercase letters or punctuation.
- Estimate script size in ROM bytes, and note whether text compression
  (dictionary or DTE) is needed.
- Write for scanning: short sentences, one idea per box, and a
  distinct voice per speaker that survives the limits.
- Keep all text ASCII in repository files; the in-game font maps those
  characters to tiles.

## 5. Script Format

```
SCENE  area-1/intro   trigger: enter room 1-3, once
SPEAKER  KEEPER  (portrait: keeper_neutral)
  The lift has been dead
  since the storm.
SPEAKER  PLAYER  (no portrait)
  [choice] Fix it / Leave
    Fix it -> flag lift_quest = 1
```

Keep an index: scene id, trigger, speakers, flags set and read, and
line count.

## 6. Output

Return the narrative level and why, the premise and characters, a
structure mapped to levels, the script or text in the format above,
text budget counts, and every flag or state the story needs from the
systems.
