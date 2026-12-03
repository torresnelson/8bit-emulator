---
name: game-level-design
description: >
  Design the world and its levels: setting, theme and backstory, the
  world map and area structure, then individual levels with flow, beat
  charts, pacing, teaching through layout, and player guidance with
  light, framing, colour and contrast. Use when planning a world,
  laying out a level or area, sequencing how mechanics are introduced,
  or fixing a level where players get lost, bored or stuck.
metadata:
  version: "0.1"
argument-hint: "[world, area or level]"
---

# World And Level Design

World design sets the backstory, setting and theme, and the map of
areas the player will travel. Level design builds those areas and
their features. Through space, framing, light, colour and contrast, it
draws attention, guides the player and sometimes misleads them on
purpose.

## 1. World Design

- **Theme and setting:** one paragraph each. Theme is what the game
  is about; setting is where and when it happens.
- **Backstory:** only what the player can discover or needs. Keep the
  rest in a design bible, not on screen.
- **World structure:** linear, hub-and-spoke, branching, open world or
  interconnected (gated by abilities). Draw it as an ASCII graph of
  areas, with the gates between them (`-[double jump]->`).
- **Area list:** for each area give its mood, palette and tileset
  budget, the new mechanic it introduces, the main enemies, its
  length, and its story beat.

## 2. Level Planning Before Layout

1. **Purpose:** which mechanic it teaches or tests, and its place on
   the difficulty curve.
2. **Beat chart:** a sequence of beats (intro, teach, test, rest,
   twist, combine, climax, reward). Give each beat a length estimate
   in seconds.
3. **Teach -> test -> twist -> combine:** show a mechanic where failure
   is cheap, test it with stakes, change one variable, and mix it with
   earlier mechanics.
4. **Pacing:** alternate tension and release, and put a safe space
   after each peak.

## 3. Layout

- Sketch at tile resolution in ASCII (for example `#` solid, `.` empty,
  `^` hazard, `E` enemy, `P` start, `G` goal, `?` secret), with the
  screen boundaries marked at the target resolution.
- **Guidance:** lead the eye with light, contrast, colour, framing and
  lines such as paths and arrows of geometry. Place rewards on the
  critical path's sightlines. Use deliberate misdirection only for
  secrets or surprises the player can still find fairly.
- **Critical path versus optional:** mark both. Keep secrets optional
  and reward curiosity.
- **Readability:** hazards must look like hazards. Keep one visual
  language for solid, hazard, breakable and interactable things, and
  use it for the whole game.
- **Camera and screen:** on small retro screens, give the player room
  to see ahead in the direction of travel. Avoid off-screen leaps of
  faith and hazards that spawn on screen edges.

## 4. Retro Budgets Per Screen

- Count sprites per scanline for each enemy group or projectile
  pattern. Rearrange to avoid flicker, or design the flicker into the
  effect deliberately.
- Plan palettes and attribute regions: on the NES, colour is chosen
  per 16x16 area. Align terrain changes to that grid.
- Reuse tiles. Give each tileset a budget and list the tiles each
  level needs.
- Confirm exact limits with `emu-investigator` before finalizing.

## 5. Review Checklist

- Can a new player tell where to go within 5 seconds of entering?
- Is every mechanic taught before it is tested?
- Is there a rest after each difficulty peak?
- Can any hazard or enemy appear without warning?
- Does the level fit the sprite, palette and tile budgets?
- What does a speedrunner skip? Is that acceptable?

## 6. Output

Return the world graph, the area table, and per level: purpose, beat
chart, ASCII layout, guidance notes, budget counts and open
questions for playtest.
