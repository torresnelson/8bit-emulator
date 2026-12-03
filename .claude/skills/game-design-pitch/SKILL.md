---
name: game-design-pitch
description: >
  Take a game from idea to approved design: concept, sell-sheet,
  one-page pitch, feasibility check and the game design document (GDD),
  kept current as the game changes. Use when starting a new game,
  turning a vague idea into a plan, writing or updating a GDD, or
  deciding whether a concept fits its platform, scope and budget.
metadata:
  version: "0.1"
argument-hint: "[idea or path to notes]"
---

# Concept, Pitch And Design Document

Design approval is a continuous process from the first idea until the
game ships. This skill covers the steps that produce and keep up the
written design.

## 1. Conceptualization

Start from a concept or an existing game. New ideas are usually a
variation on known concepts or a blend of genres, and that is fine.
State the following before anything else:

- **Experience statement:** one sentence on what the player feels or
  does, for example "outwit a patrol in tense two-minute heists".
- **Design driver:** market, design, technology or art (see the agent).
- **Hook:** the one thing that makes it different from its genre.
- **Platform and limits:** target system, controls, screen, ROM size.
- **Audience:** who plays, how long a session lasts, how skilled they are.

Generate several concepts before picking one. For each, write the
experience statement and the hook, then pick using the riskiest
unknown and the cost to prototype it.

## 2. Sell-Sheet (Several Concepts)

One short paragraph per concept: title, genre, hook, platform, and a
sample moment of play. Its purpose is to choose which concepts are
worth a pitch.

## 3. One-Page Pitch

```
Title / working title
Experience statement
Genre and references (mechanics borrowed, never another game's IP)
Core loop (one line: action -> reward -> investment)
Key features (3-5, each a player verb)
Audience and platform (system, controls, session length)
Scope (levels/areas, play time, content counts)
Team, schedule and budget (rough)
Top 3 unknowns and how a prototype answers them
```

## 4. Feasibility Check

Before approving, review the pitch with whoever owns each area: code
(the `emu-rust` or frontend agent in this repo), art, audio and
schedule. Check time, scope and budget. For retro hardware, also check
sprite and palette budgets, ROM size and mapper or MBC choice, and
CPU time per frame. Get cited figures from `emu-investigator`. Either
prototype the riskiest unknown first or move on to the GDD. Some teams
prototype before writing the document.

## 5. Game Design Document

The GDD is a living document. Update it whenever the game changes,
and keep a short decision log. Use this skeleton and leave out
sections that do not apply:

```
1. Overview: experience statement, pitch, driver, audience, platform
2. Core loop and moment-to-moment play
3. Controls (every button, every state)
4. Systems: rules, formulas, progression, economy  [game-systems-design]
5. Content: characters, enemies, items, puzzles, missions
6. World and levels: setting, map, level list, beat chart  [game-level-design]
7. Narrative: premise, structure, script index  [game-narrative-design]
8. UI, audio and feel: screens flow, HUD, sound list, feel spec  [game-ux-feel]
9. Technical budgets: sprites, palettes, tiles, ROM, RAM, CPU per frame
10. Asset lists: art and audio, with owners and status
11. Scope, milestones and cut list (ranked)
12. Unknowns, risks and decision log
13. Playtest plan and findings  [game-playtest]
```

## 6. Output

Return the requested artifact (sell-sheet, pitch or GDD) as Markdown.
Put open questions at the end, marking which ones need the user's
decision.
