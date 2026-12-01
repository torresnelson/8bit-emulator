Category: Fixed
Group: Tooling

- `scripts/dev` keeps a Nix GC root for its cached dev shell, so
  `nix-collect-garbage` no longer deletes the toolchain under it
  (commands then failed with `cargo: not found`); caches without a root
  are rebuilt.
