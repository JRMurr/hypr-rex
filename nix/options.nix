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
  packages = self.packages.${pkgs.stdenv.hostPlatform.system};

  # `settings` override these.
  defaults = {
    terminal = lib.getExe cfg.terminal;
  }
  // lib.optionalAttrs cfg.files.enable {
    programs."com.superlogical.fs.browser" = "${cfg.files.package}/bin/rextile-files";
  };
in
{
  options = {
    enable = lib.mkEnableOption "the rextile daemon";

    package = lib.mkOption {
      type = lib.types.package;
      default = packages.default;
      description = "rextile. Its `share/rextile/binds.lua` holds Rex-aware Hyprland binds; its `rex-or` makes them for sway.";
    };

    terminal = lib.mkPackageOption pkgs "ghostty" {
      extraDescription = "Each Rex block opens in it with options only Ghostty takes, so it must be a Ghostty.";
    };

    files = {
      enable = lib.mkEnableOption "rextile-files, a native window for Rex's file browser";

      package = lib.mkOption {
        type = lib.types.package;
        default = packages.files;
        description = "The package that has `rextile-files`.";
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
  configFile = toml.generate "rextile.toml" (lib.recursiveUpdate defaults cfg.settings);
}
