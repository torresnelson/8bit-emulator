Category: Added
Group: Tooling

- `xvfb-run` and `nodejs` in the Nix dev shell, so
  `scripts/smoke-frontend.sh` and the Node wasm smoke in
  `scripts/web-check.sh` run through `scripts/dev` without
  `nix shell`.
