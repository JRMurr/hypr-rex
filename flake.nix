{
  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    # Its sources only: its flake's own inputs are for its development.
    crate2nix = {
      url = "github:nix-community/crate2nix/0.16.0";
      flake = false;
    };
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
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      flake-utils,
      rust-overlay,
      crate2nix,
      zig,
      nargs,
      rex,
      home-manager,
      ...
    }:
    {
      nixosModules.default = import ./nix/modules/nixos.nix { inherit self; };
      homeManagerModules.default = import ./nix/modules/home-manager.nix { inherit self; };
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
            crate2nix
            ghostty
            ;
        };
        vmTest =
          file: args:
          import file (
            {
              inherit pkgs;
              rex = rex.packages.${system}.rex;
              module = self.nixosModules.default;
            }
            // args
          );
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
        packages.crate2nix = rustAttrs.crate2nix;
        packages.mount = rustAttrs.mount;

        checks =
          rustAttrs.checks
          // pkgs.lib.optionalAttrs pkgs.stdenv.isLinux {
            vm = vmTest ./nix/vm/hyprland.nix { };
            vm-sway = vmTest ./nix/vm/sway.nix { };
            vm-dms = vmTest ./nix/vm/dms.nix { };
            vm-open = vmTest ./nix/vm/open.nix { };
            vm-ssh = vmTest ./nix/vm/ssh.nix { };
            vm-viewer = vmTest ./nix/vm/viewer.nix { };
            vm-drag = vmTest ./nix/vm/drag.nix { inherit (rustAttrs) mountTests; };
            hm-module = import ./nix/modules/home-manager-test.nix {
              inherit pkgs home-manager;
              module = self.homeManagerModules.default;
            };
          };
      }
    );
}
