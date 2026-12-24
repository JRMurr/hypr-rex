# The VM tests, by the name of their flake check: each runs with every terminal.
{
  pkgs,
  rex,
  module,
  # Those of rextile-mount, for the drags.
  mountTests,
}:
let
  inherit (pkgs) lib;

  # By what the names of its checks start with.
  terminals = {
    vm = "ghostty";
    vm-term = "rextile-term";
  };

  # By what the names of their checks end with.
  tests = {
    dms = ./dms.nix;
    drag = ./drag.nix;
    hyprland = ./hyprland.nix;
    mouse = ./mouse.nix;
    open = ./open.nix;
    ssh = ./ssh.nix;
    sway = ./sway.nix;
    viewer = ./viewer.nix;
  };

  vmTest =
    file: args:
    let
      all = {
        inherit
          pkgs
          rex
          module
          mountTests
          ;
      }
      // args;
    in
    import file (builtins.intersectAttrs (lib.functionArgs (import file)) all);

  matrix = lib.concatMapAttrs (
    start: terminal:
    lib.mapAttrs' (
      end: file: lib.nameValuePair "${start}-${end}" (vmTest file { inherit terminal; })
    ) tests
  ) terminals;
in
matrix
// {
  # What only rextile-term does.
  vm-term = vmTest ./term.nix { };
}
