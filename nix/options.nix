# Options the NixOS and home-manager modules share, and the config file they make of them.
{
  self,
  lib,
  pkgs,
}:
let
  toml = pkgs.formats.toml { };
in
{
  options = {
    enable = lib.mkEnableOption "the hypr-rex daemon";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      description = "hypr-rex. Its `share/hypr-rex/binds.lua` holds Rex-aware Hyprland binds.";
    };

    terminal = lib.mkPackageOption pkgs "ghostty" {
      extraDescription = "Each Rex block opens in it, so it must take Ghostty's `--class` and `-e`.";
    };

    settings = lib.mkOption {
      inherit (toml) type;
      default = { };
      example = {
        server = "unix:///run/rex/server.sock";
      };
      description = "config.toml settings besides `terminal`: `server` (Rex endpoint) and `menu`.";
    };
  };

  /**
    The daemon's config.toml.
    type: AttrSet -> Derivation
  */
  configFile =
    cfg: toml.generate "hypr-rex.toml" ({ terminal = lib.getExe cfg.terminal; } // cfg.settings);
}
