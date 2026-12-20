# Home-manager module: the hypr-rex daemon as a systemd user service, started once Hyprland
# has put HYPRLAND_INSTANCE_SIGNATURE in the systemd user environment, and the config file
# the daemon and the CLI share.
{ self }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.hypr-rex;
  toml = pkgs.formats.toml { };
in
{
  options.services.hypr-rex = {
    enable = lib.mkEnableOption "the hypr-rex daemon";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      description = "hypr-rex. Its `share/hypr-rex/binds.lua` holds Rex-aware Hyprland binds.";
    };

    terminal = lib.mkPackageOption pkgs "ghostty" {
      extraDescription = "Each Rex block opens in it, so it must take Ghostty's `--class` and `-e`.";
    };

    target = lib.mkOption {
      type = lib.types.str;
      default = "hyprland-session.target";
      description = "The systemd user target that starts the daemon. It must come after Hyprland's environment is imported.";
    };

    settings = lib.mkOption {
      inherit (toml) type;
      default = { };
      example = {
        server = "unix:///run/rex/server.sock";
      };
      description = "`~/.config/hypr-rex/config.toml`, besides `terminal`: `server` (Rex endpoint) and `menu`.";
    };
  };

  config = lib.mkIf cfg.enable {
    home.packages = [ cfg.package ];

    xdg.configFile."hypr-rex/config.toml".source = toml.generate "hypr-rex.toml" (
      { terminal = lib.getExe cfg.terminal; } // cfg.settings
    );

    systemd.user.services.hypr-rex = {
      Unit = {
        Description = "Rex blocks as Hyprland windows";
        PartOf = [ cfg.target ];
        After = [ cfg.target ];
        X-Restart-Triggers = [ config.xdg.configFile."hypr-rex/config.toml".source ];
      };
      Service = {
        ExecStart = "${lib.getExe' cfg.package "hypr-rex"} daemon";
        Restart = "on-failure";
        RestartSec = 2;
      };
      Install.WantedBy = [ cfg.target ];
    };
  };
}
