# NixOS module: the rextile daemon as a systemd user service in the graphical session.
{ self }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.rextile;
  shared = import ./options.nix { inherit self lib pkgs; };
in
{
  options.services.rextile = shared.options;

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [ cfg.package ];

    systemd.user.services.rextile = {
      description = "Rex blocks as Hyprland windows";
      partOf = [ "graphical-session.target" ];
      after = [ "graphical-session.target" ];
      wantedBy = [ "graphical-session.target" ];
      serviceConfig = {
        ExecStart = "${cfg.package}/bin/rextile daemon --config ${shared.configFile cfg}";
        Restart = "on-failure";
        RestartSec = 2;
      };
    };
  };
}
