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
    environment.systemPackages = [ cfg.package ] ++ lib.optional cfg.mount.enable cfg.mount.package;
    programs.fuse.enable = lib.mkIf cfg.mount.enable true;

    systemd.user.services.rextile = {
      description = "Rex blocks as Hyprland or sway windows";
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
  };
}
