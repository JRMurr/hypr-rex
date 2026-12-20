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
  quickshell = lib.getExe cfg.sidebar.quickshell;
  sidebar = "${cfg.package}/share/rextile/sidebar";
in
{
  options = {
    enable = lib.mkEnableOption "the rextile daemon";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      description = "rextile. Its `share/rextile/binds.lua` holds Rex-aware Hyprland binds.";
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

    sidebar = {
      enable = lib.mkEnableOption "the sidebar, which lists every session and tab";

      quickshell = lib.mkPackageOption pkgs "quickshell" { };

      monitor = lib.mkOption {
        type = lib.types.nullOr lib.types.str;
        default = null;
        example = "DP-2";
        description = "The monitor it is on. The first one if null, or while this one is gone.";
      };

      toggle = lib.mkOption {
        type = lib.types.str;
        readOnly = true;
        default = "${quickshell} ipc -p ${sidebar} call sidebar toggle";
        defaultText = lib.literalMD "a `quickshell ipc` call";
        description = "The command that docks or hides it, to bind to a key.";
      };
    };
  };

  # The daemon's config.toml.
  configFile = toml.generate "rextile.toml" ({ terminal = lib.getExe cfg.terminal; } // cfg.settings);

  # The sidebar service's command and environment.
  sidebar = {
    command = "${quickshell} -p ${sidebar}";
    environment = {
      REXTILE_BIN = lib.getExe' cfg.package "rextile";
    }
    // lib.optionalAttrs (cfg.sidebar.monitor != null) {
      REXTILE_SIDEBAR_MONITOR = cfg.sidebar.monitor;
    };
  };
}
