Category: Changed
Group: Tooling

- CI pins the dev shell's Rust (1.99.1) instead of the latest stable,
  so local clippy runs match CI; `scripts/check-repo.sh` checks that
  every workflow uses the same pin and the Nix workflow that it is the
  dev shell's version.
