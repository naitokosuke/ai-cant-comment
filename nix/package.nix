{
  lib,
  rustPlatform,
  gitMinimal,
}:
let
  cargo = lib.importTOML ../Cargo.toml;
in
rustPlatform.buildRustPackage {
  pname = cargo.package.name;
  inherit (cargo.package) version;

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../clippy.toml
      ../rustfmt.toml
      ../src
      ../tests
    ];
  };

  cargoLock.lockFile = ../Cargo.lock;

  nativeCheckInputs = [ gitMinimal ];

  meta = {
    inherit (cargo.package) description;
    homepage = "https://github.com/naitokosuke/ai-cant-comment";
    license = lib.licenses.mit;
    mainProgram = "ai-cant-comment";
    platforms = lib.platforms.unix;
  };
}
