---
name: game-systems-design
description: >
  Design a game's rules, mechanics and content: the core loop, player
  verbs, formulas, difficulty curves, balance, economy and progression,
  plus the characters, enemies, items, puzzles and missions built on
  them. Use when defining or tuning mechanics, writing balance tables,
  fixing a dominant strategy or a difficulty spike, or filling a game
  with content.
metadata:
  version: "0.1"
argument-hint: "[system or mechanic]"
---

# System And Content Design

System design is the creation of game rules and the mathematical
patterns beneath them. The player's experience comes from these
systems, and a deep system produces more surprising events. Content
design adds characters, items, puzzles and missions on top. This
skill covers both.

## 1. Core Loop First

1. List the player **verbs** (jump, shoot, trade, place). Keep to the
   fewest verbs that create interesting play. Retro games usually have
   two to four.
2. Write the loop at three scales:
   - seconds: verb -> feedback (hit, collect, dodge);
   - minutes: goal -> challenge -> reward (clear a room, earn an item);
   - session: progression -> new options (new area, upgrade, story beat).
3. Trace the loop through MDA: name each mechanic, the dynamic it
   creates in play, and the target aesthetic (challenge, discovery,
   fantasy and so on). Cut any mechanic that serves no target
   aesthetic.

## 2. Writing Rules

- Write every rule as state + trigger -> effect, with numbers and units.
  For example: "Grounded and A pressed -> vy = -4.0 px/frame; while A
  is held and vy < 0, gravity is 0.20 px/frame^2, otherwise 0.45".
- Use a state machine for each actor (player, enemy type, boss phase).
  List its states, transitions and per-state timings in frames at the
  target refresh rate.
- Name edge cases explicitly: simultaneous hits, pause timing, the
  frame when a player lands and jumps together, and inventory full.
- On fixed-point hardware, give speeds in sub-pixels (for example
  1/16 px), and check for overflow and rounding drift.

## 3. Balance

- **Formulas before tables.** Damage, health, cost and XP curves as
  formulas with tunable constants, for example
  `hp(level) = base * growth^level`. Choose linear, polynomial or
  exponential growth on purpose.
- **Tables across progression.** Evaluate each formula at every
  level or area. Report time-to-kill, hits-to-die, cost per hour of
  play and the share of content a typical player sees.
- **Dominant strategies.** For each choice, check whether one option
  is always best. Fix it with a trade-off (cost, risk, counter or
  situational value), not by nerfing until nobody picks it.
- **Transitive versus intransitive.** Better-costs-more (transitive)
  versus rock-paper-scissors (intransitive). Know which one each
  choice uses.
- **Economy.** List every faucet (sources) and sink (uses) of each
  resource. Simulate the balance over a session, with a short Python
  script when useful (type hints, single quotes), and catch inflation
  or starvation.
- **Randomness.** Separate input randomness (dealt before the choice,
  good for decisions) from output randomness (rolled after, adds
  tension). Cap bad streaks with pity timers or shuffle bags.

## 4. Difficulty And Flow

- Plot intended difficulty against time. Use a rising sawtooth:
  tension, release, then a higher baseline. Place rests after peaks.
- Introduce each mechanic with teach -> test -> twist -> combine (see
  `game-level-design`).
- Choose a failure cost (time lost, resources lost, progress lost) to
  match the audience. Checkpoint spacing is a difficulty lever.
- Assist options (more lives, slower speed, checkpoints) widen the
  audience without changing the core rules.

## 5. Content Design

For every content type, keep a table with the following columns:
id, name, role in the loop, stats, behaviour, introduced at, and
budget cost (sprites, tiles, palette, ROM).

- **Enemies:** each one asks a different question of the player's
  verbs. Two enemies that ask the same question are redundant.
- **Items and upgrades:** each one adds a new verb or changes an old
  verb's trade-off. A pure stat increase is the weakest kind.
- **Puzzles:** state the insight the player must have, the
  information shown, and the false leads. Test whether the puzzle is
  solvable from what is on screen.
- **Missions:** goal, constraint, twist, and reward.

## 6. Output

Return rules, state machines, formulas and balance tables, the
content tables, and a list of tuning knobs. Each knob gets a default,
a range and its effect. Flag each balance claim that needs a playtest
to confirm (`game-playtest`).
