# Options the NixOS and home-manager modules share, and what they make of them.
{
  self,
  lib,
  pkgs,
  # The module's `services.rextile`.
  cfg,
}:
let
  toml = pkgs.formats.toml { };
in
{
  options = {
    enable = lib.mkEnableOption "the rextile daemon";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      description = "rextile. Its `share/rextile/binds.lua` holds Rex-aware Hyprland binds; its `rex-or` makes them for sway.";
    };

    terminal = lib.mkPackageOption pkgs "ghostty" {
      extraDescription = "Each Rex block opens in it with options only Ghostty takes, so it must be a Ghostty.";
    };

    mount = {
      enable = lib.mkEnableOption "dragging files out of another machine's folders, which mounts them with FUSE";

      package = lib.mkOption {
        type = lib.types.package;
        default = self.packages.${pkgs.stdenv.hostPlatform.system}.mount;
        description = "The package that has `rextile-mount`.";
      };
    };

    settings = lib.mkOption {
      inherit (toml) type;
      default = { };
      example = {
        server = "unix:///run/rex/server.sock";
      };
      description = "config.toml settings besides `terminal`: `server` (Rex endpoint), `menu`, `hook` and `programs`.";
    };
  };

  # The daemon's config.toml.
  configFile = toml.generate "rextile.toml" ({ terminal = lib.getExe cfg.terminal; } // cfg.settings);
}
