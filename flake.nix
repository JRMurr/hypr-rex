{
  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    crane.url = "github:ipetkov/crane";
    flake-compat = {
      url = "github:edolstra/flake-compat";
      flake = false;
    };
    # Zig for building libghostty-vt (ghostty-vt crate); see nix/ghostty.nix.
    zig = {
      url = "github:mitchellh/zig-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    # Rex beta, snapshot channel. Lock pins the immutable release URL.
    rex = {
      url = "https://pkgs.superlogical.com/rex/nix/snapshot.tar.gz";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    # Only for checks.hm-module.
    home-manager = {
      url = "github:nix-community/home-manager";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    nargs = {
      url = "github:JRMurr/nargs";
      inputs.nixpkgs.follows = "nixpkgs";
      inputs.crane.follows = "crane";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      flake-utils,
      rust-overlay,
      crane,
      zig,
      nargs,
      rex,
      home-manager,
      ...
    }:
    let
      # `dirtyShortRev` covers builds from an uncommitted tree.
      rev = self.shortRev or self.dirtyShortRev or null;
    in
    {
      nixosModules.default = import ./nix/module.nix { inherit self; };
      homeManagerModules.default = import ./nix/hm-module.nix { inherit self; };
    }
    // flake-utils.lib.eachDefaultSystem (
      system:
      let
        overlays = [ (import rust-overlay) ];
        /**
          type: pkgs :: Pkgs
        */
        pkgs = import nixpkgs { inherit system overlays; };
        ghostty = import ./nix/ghostty.nix {
          inherit pkgs;
          zig = zig.packages.${system}."0.17.1";
        };
        rustAttrs = import ./nix/rust.nix {
          inherit
            pkgs
            crane
            rev
            ghostty
            ;
        };
      in
      {
        formatter = pkgs.nixfmt;

        devShells.default = pkgs.mkShell ({
          # `packages` (nativeBuildInputs) puts dev's share/ on XDG_DATA_DIRS,
          # which is how shells find its completions under direnv.
          packages = [
            (nargs.lib.mkCli pkgs {
              name = "dev";
              file = "commands.nix";
            })
          ];
          buildInputs = [
            rustAttrs.rust-shell
            pkgs.cargo-nextest
            pkgs.nixfmt
          ]
          ++ ghostty.inputs.nativeBuildInputs
          ++ ghostty.inputs.buildInputs;

          # tix stubs for commands.nix, pinned to the locked nargs (see tix.toml).
          shellHook = ''
            mkdir -p .nargs
            ln -sfn ${nargs}/nargs.tix .nargs/nargs.tix
          '';
        });

        packages.default = import ./nix/package.nix {
          inherit pkgs;
          inherit (rustAttrs) binary;
        };

        checks =
          rustAttrs.checks
          // pkgs.lib.optionalAttrs pkgs.stdenv.isLinux {
            vm = import ./nix/vm-test.nix {
              inherit pkgs;
              rex = rex.packages.${system}.rex;
              module = self.nixosModules.default;
            };
            vm-sway = import ./nix/vm-sway-test.nix {
              inherit pkgs;
              rex = rex.packages.${system}.rex;
              module = self.nixosModules.default;
            };
            vm-dms = import ./nix/vm-dms-test.nix {
              inherit pkgs;
              rex = rex.packages.${system}.rex;
              module = self.nixosModules.default;
            };
            vm-open = import ./nix/vm-open-test.nix {
              inherit pkgs;
              rex = rex.packages.${system}.rex;
              module = self.nixosModules.default;
            };
            vm-ssh = import ./nix/vm-ssh-test.nix {
              inherit pkgs;
              rex = rex.packages.${system}.rex;
              module = self.nixosModules.default;
            };
            vm-viewer = import ./nix/vm-viewer-test.nix {
              inherit pkgs;
              rex = rex.packages.${system}.rex;
              module = self.nixosModules.default;
            };
            hm-module = import ./nix/hm-test.nix {
              inherit pkgs home-manager;
              module = self.homeManagerModules.default;
            };
          };
      }
    );
}
