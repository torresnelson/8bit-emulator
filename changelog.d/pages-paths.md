Category: Fixed
Group: Tooling

- The Pages deploy also runs when a GBA crate, `retro-state`,
  `snes-dsp1` or `snes-superfx` changes on master (the web build
  compiles them all), and `scripts/check-repo.sh` fails when a web
  build dependency is missing from its paths.
