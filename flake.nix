{
  description = "Statically forbid code comments that AI coding agents add unless a human allows them";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      inherit (nixpkgs) lib;
      systems = [
        "aarch64-darwin"
        "x86_64-darwin"
        "aarch64-linux"
        "x86_64-linux"
      ];
      forAllSystems = f: lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      module = import ./nix/home-manager.nix self;
    in
    {
      packages = forAllSystems (pkgs: {
        ai-cant-comment = pkgs.callPackage ./nix/package.nix { };
        default = self.packages.${pkgs.stdenv.hostPlatform.system}.ai-cant-comment;
      });

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          packages = [
            pkgs.cargo
            pkgs.rustc
            pkgs.clippy
            pkgs.rustfmt
            pkgs.rust-analyzer
            pkgs.gitMinimal
            pkgs.nixfmt
          ];
          RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
        };
      });

      overlays.default = final: _prev: {
        ai-cant-comment = final.callPackage ./nix/package.nix { };
      };

      homeModules.default = module;
      homeManagerModules.default = module;

      checks = forAllSystems (
        pkgs:
        let
          package = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
          generated = import ./nix/generated.nix {
            inherit lib;
            exe = lib.getExe package;
          };
        in
        {
          inherit package;
          clippy = package.overrideAttrs (old: {
            pname = "${old.pname}-clippy";
            nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.clippy ];
            buildPhase = ''
              runHook preBuild
              cargo clippy --release --all-targets --offline -- -D warnings
              runHook postBuild
            '';
            doCheck = false;
            installPhase = "touch $out";
          });
          fmt =
            pkgs.runCommand "ai-cant-comment-fmt"
              {
                nativeBuildInputs = [
                  pkgs.cargo
                  pkgs.rustfmt
                ];
              }
              ''
                cp -r ${package.src} src
                chmod -R u+w src
                cd src
                cargo fmt --check
                touch $out
              '';
          nixfmt = pkgs.runCommand "ai-cant-comment-nixfmt" { nativeBuildInputs = [ pkgs.nixfmt ]; } ''
            nixfmt --check ${./flake.nix} ${./nix}/*.nix
            touch $out
          '';
          devShell = self.devShells.${pkgs.stdenv.hostPlatform.system}.default;
          nix-matches-cli =
            pkgs.runCommand "ai-cant-comment-nix-matches-cli"
              {
                nativeBuildInputs = [
                  package
                  pkgs.jq
                ];
              }
              ''
                ai-cant-comment print claude-settings --command ${lib.getExe package} | jq -S . > cli.json
                jq -S . > nix.json <<'JSON'
                ${builtins.toJSON { inherit (generated) hooks; }}
                JSON
                diff -u nix.json cli.json
                touch $out
              '';
        }
      );

      formatter = forAllSystems (pkgs: pkgs.nixfmt);
    };
}
