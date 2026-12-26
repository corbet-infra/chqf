# csrm: Storage Resource Management. The package is built from this repository's Cargo.lock; deployment is the module nixstorage.nixosModules.csrm.
{
  description = "csrm, Storage Resource Management (dry-run only in v1)";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  outputs =
    { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAll = f: nixpkgs.lib.genAttrs systems (s: f nixpkgs.legacyPackages.${s});
    in
    {
      packages = forAll (pkgs: rec {
        csrm = pkgs.rustPlatform.buildRustPackage {
          pname = "csrm";
          version = "0.0.0";
          src = self;
          cargoLock.lockFile = ./Cargo.lock;
          cargoBuildFlags = [ "-p" "csrm" ];
          cargoTestFlags = [ "--workspace" ];
          meta = {
            description = "Storage Resource Management";
            license = pkgs.lib.licenses.lgpl3Only;
            mainProgram = "csrm";
          };
        };
        default = csrm;
      });
    };
}
