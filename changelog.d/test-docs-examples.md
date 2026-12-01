Category: Changed
Group: Tooling

- The headless screenshot examples are renamed `nes-screenshot`,
  `gb-screenshot` and `snes-screenshot` (for example
  `cargo run --release -p gb-core --example gb-screenshot -- ...`),
  so they no longer collide at `target/release/examples/screenshot`.
