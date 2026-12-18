# NixOS module: the hypr-rex daemon as a systemd user service in the graphical session.
# Hyprland must put HYPRLAND_INSTANCE_SIGNATURE in the systemd user environment, as
# home-manager's `wayland.windowManager.hyprland.systemd.enable` does.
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
    };
    settings = lib.mkOption {
      inherit (toml) type;
      default = { };
      example = {
        server = "unix:///run/rex/server.sock";
      };
      description = "config.toml settings for the daemon: `server` (Rex endpoint) and `terminal`.";
    };
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [ cfg.package ];

    systemd.user.services.hypr-rex = {
      description = "Rex blocks as Hyprland windows";
      partOf = [ "graphical-session.target" ];
      after = [ "graphical-session.target" ];
      wantedBy = [ "graphical-session.target" ];
      serviceConfig = {
        ExecStart = "${cfg.package}/bin/hypr-rex daemon --config ${toml.generate "hypr-rex.toml" cfg.settings}";
        Restart = "on-failure";
        RestartSec = 2;
      };
    };
  };
}
