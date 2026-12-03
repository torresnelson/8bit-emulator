---
name: game-playtest
description: >
  Find and reduce a design's unknowns: plan prototypes for the riskiest
  questions, run and report playtests (including play sessions in the
  retrobox emulator), turn findings into design changes, manage scope
  cuts, and keep gameplay quality consistent through finalization and
  QA. Use when deciding what to prototype, planning or analysing a
  playtest, triaging feedback, cutting scope, or preparing a game to
  ship.
metadata:
  version: "0.1"
argument-hint: "[prototype, playtest or cut decision]"
---

# Prototyping, Playtesting And Finalization

Designers keep making decisions about things the design leaves out,
and the results are hard to predict until the game is built. These
unknowns are a design's main risk; finding them early reduces it.
Budget cuts and milestone changes force design cuts, and at the end
the designer is responsible for keeping gameplay at one standard
across the whole game.

## 1. Unknowns Register

Keep a table: unknown, why it matters, risk (high, medium or low),
cheapest test (paper, greybox, existing engine, on-target build), and
status. Always prototype the highest risk at the lowest cost first.

## 2. Prototypes

- **Paper:** rules, economy and turn structure. Use cards, dice and a
  spreadsheet or a short Python simulation (type hints, single quotes).
- **Greybox:** movement and level flow in a quick engine such as
  GameMaker, Godot, Unity or Construct, or as a simple homebrew build
  for the target system.
- **On-target:** anything that depends on hardware limits (flicker,
  palettes, CPU time, audio channels) must be tested on the target
  system. In this repo, run the ROM in the retrobox frontend for that
  system.
- Each prototype answers one question, stated before building it, and
  is thrown away afterwards unless it is meant to be kept.

## 3. Playtest Plan

```
Goal: the question(s) this session answers
Build: version, system, frontend (desktop or web), controls
Players: count, experience level, new or returning
Tasks: what they are asked to do (or nothing: free play)
Observe: deaths per area, time per section, where they look, quit points
Measures: completion %, time to first success, errors, self-reported fun 1-5
After: 3 open questions (what was confusing, best moment, worst moment)
```

- Watch, do not help. Note where players hesitate, misread or quit.
- Separate observation ("died 6 times at the 2nd pit") from the
  player's proposed fix ("make it easier"). Players are good at finding
  problems and poor at prescribing solutions.
- Include fresh players. The team cannot see its own game with new
  eyes.

## 4. From Findings To Changes

For each finding: severity, how often it happened, likely cause
(rules, layout, UI, feel or tuning), proposed change, and how the next
test will confirm it. Change one thing at a time where possible, and
record every change in the GDD decision log.

## 5. Scope Cuts

- Rank features by contribution to the experience statement against
  cost and risk.
- Cut from the bottom. Prefer cutting a whole feature over shipping
  several half-polished ones. A streamlined design whose essentials
  are polished is the goal.
- When a cut breaks other parts (a story beat, an upgrade gate),
  list and fix every dependent.

## 6. Finalization And QA

- Play the whole game start to finish on each build. Check that the
  last level gets the same care as the first.
- Keep a consistency checklist: controls, feedback, text style,
  difficulty curve, audio levels and the visual language of hazards.
- Bug triage: crash or softlock > progression blocker > wrong
  behaviour > cosmetic.
- Watch for crunch. When deadlines press, cut scope rather than the
  quality of the core gameplay.

## 7. Output

Return the unknowns register, the prototype or playtest plan, the
findings table with proposed changes, cut decisions with their
dependents, and the next test to run.
