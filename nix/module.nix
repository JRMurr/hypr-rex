# NixOS module: the rextile daemon and sidebar as systemd user services in the graphical session.
{ self }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.rextile;
  shared = import ./options.nix {
    inherit
      self
      lib
      pkgs
      cfg
      ;
  };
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
      # The session's PATH, which has `rex` and the apps `rex open` opens with.
      enableDefaultPath = false;
      serviceConfig = {
        ExecStart = "${cfg.package}/bin/rextile daemon --config ${shared.configFile}";
        Restart = "on-failure";
        RestartSec = 2;
      };
    };

    systemd.user.services.rextile-sidebar = lib.mkIf cfg.sidebar.enable {
      description = "Sidebar of Rex sessions and tabs";
      partOf = [ "graphical-session.target" ];
      after = [ "graphical-session.target" ];
      wantedBy = [ "graphical-session.target" ];
      inherit (shared.sidebar) environment;
      serviceConfig = {
        ExecStart = shared.sidebar.command;
        Restart = "on-failure";
        RestartSec = 2;
      };
    };
  };
}
