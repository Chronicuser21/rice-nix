{{
  description = "rice-nix — rice manager for NixOS";
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    crane = {
      url = "github:ipetkov/crane";
      inputs.flake-utils.follows = "flake-utils";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { self, nixpkgs, flake-utils, crane }:
    let
      pkgs = import nixpkgs { system = "aarch64-linux"; };
      craneLib = crane.lib.${system};
    in
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs { inherit system; };
        craneLib = crane.lib.${system};

        src = craneLib.cleanCargoSource (craneLib.path ./.);

        cargoArtifacts = craneLib.buildDepsOnly {
          inherit src;
          pname = "rice-nix-deps";
          args = { cargoLock = ./Cargo.lock; };
        };

        rice-nix = craneLib.buildPackage {
          inherit src cargoArtifacts;
          cargoExtraArgs = "--profile release";
        };
      in
      {
        packages."aarch64-linux" = rice-nix;
        defaultPackage = rice-nix;

        devShells.default = craneLib.devShell {
          inherit src cargoArtifacts;
          inputsFrom = [ cargoArtifacts ];
          packages = with pkgs; [
            rustc
            cargo
            pkg-config
          ];
        };
      }
    );
}}