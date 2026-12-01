{
  lib,
  rustPlatform,
  esbuild,
}:
rustPlatform.buildRustPackage {
  pname = "wall-dashboards";
  version = "0.3.0";

  src = lib.fileset.toSource {
    root = ./.;
    fileset = lib.fileset.unions [
      ./Cargo.toml
      ./Cargo.lock
      ./build.rs
      ./src
      # Bundled by build.rs and baked into the binary with include_str!.
      ./pages
      ./web
    ];
  };

  nativeBuildInputs = [esbuild];

  # The lock file is the source of truth, so there is no cargoHash to keep in
  # step with it.
  cargoLock.lockFile = ./Cargo.lock;

  meta = {
    description = "Air quality, weather, departure and radio panels for a wall display";
    homepage = "https://github.com/float3/wall-dashboards";
    license = lib.licenses.mit;
    mainProgram = "wall-dashboards";
    platforms = lib.platforms.linux;
  };
}
