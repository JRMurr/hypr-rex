# The VM tests, by the name of their flake check.
{
  pkgs,
  rex,
  module,
  # Those of rextile-mount, for vm-drag.
  mountTests,
}:
let
  vmTest = file: args: import file ({ inherit pkgs rex module; } // args);
in
{
  vm = vmTest ./hyprland.nix { };
  vm-sway = vmTest ./sway.nix { };
  vm-dms = vmTest ./dms.nix { };
  vm-mouse = vmTest ./mouse.nix { };
  vm-open = vmTest ./open.nix { };
  vm-ssh = vmTest ./ssh.nix { };
  vm-term = vmTest ./term.nix { };
  vm-term-hyprland = vmTest ./hyprland.nix { terminal = "rextile-term"; };
  vm-term-open = vmTest ./open.nix { terminal = "rextile-term"; };
  vm-term-sway = vmTest ./sway.nix { terminal = "rextile-term"; };
  vm-term-viewer = vmTest ./viewer.nix { terminal = "rextile-term"; };
  vm-viewer = vmTest ./viewer.nix { };
  vm-drag = vmTest ./drag.nix { inherit mountTests; };
  vm-term-drag = vmTest ./drag.nix {
    inherit mountTests;
    terminal = "rextile-term";
  };
}
