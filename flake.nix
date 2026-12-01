{
  description = "retrobox: retro console emulator in Rust (NES, Game Boy, Game Boy Color, SNES)";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      devShells = forAllSystems (
        pkgs:
        let
          # Libraries minifb loads or links at runtime for X11 and Wayland,
          # ALSA for cpal (the `nes` frontend's audio) and libudev for gilrs
          # (its gamepads). On NixOS with
          # PipeWire or PulseAudio, ALSA's default device routes to the
          # sound server through the plugins configured in /etc/alsa.
          runtimeLibs = with pkgs; [
            alsa-lib
            udev
            libx11
            libxcursor
            libxrandr
            libxi
            libxkbcommon
            wayland
          ];
        in
        {
          default = pkgs.mkShell {
            packages = with pkgs; [
              cargo
              rustc
              clippy
              rustfmt
              rust-analyzer
              pkg-config
              # wasm32 linker for the browser build (scripts/build-web.sh).
              lld
              # Frontend checks: the Xvfb smoke run (scripts/smoke-frontend.sh)
              # and the Node wasm smoke test (scripts/web-check.sh).
              xvfb-run
              nodejs
            ];
            buildInputs = runtimeLibs;
            LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath runtimeLibs;
            RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
          };
        }
      );

      formatter = forAllSystems (pkgs: pkgs.nixfmt);
    };
}
