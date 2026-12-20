# NixOS module: the hypr-rex daemon as a systemd user service in the graphical session.
{ self }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.hypr-rex;
  shared = import ./options.nix { inherit self lib pkgs; };
in
{
  options.services.hypr-rex = shared.options;

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [ cfg.package ];

    systemd.user.services.hypr-rex = {
      description = "Rex blocks as Hyprland windows";
      partOf = [ "graphical-session.target" ];
      after = [ "graphical-session.target" ];
      wantedBy = [ "graphical-session.target" ];
      serviceConfig = {
        ExecStart = "${cfg.package}/bin/hypr-rex daemon --config ${shared.configFile cfg}";
        Restart = "on-failure";
        RestartSec = 2;
      };
    };
  };
}
