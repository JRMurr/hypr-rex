# Home-manager module: the rextile daemon as a systemd user service in the
# compositor's session, and the config file the daemon and the CLI share.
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
  options.services.rextile = shared.options // {
    target = lib.mkOption {
      type = lib.types.str;
      default = "hyprland-session.target";
      description = "The systemd user target that starts the daemon; `sway-session.target` for sway.";
    };
  };

  config = lib.mkIf cfg.enable {
    home.packages = [ cfg.package ];

    xdg.configFile."rextile/config.toml".source = shared.configFile;

    systemd.user.services.rextile = {
      Unit = {
        Description = "Rex blocks as Hyprland or sway windows";
        PartOf = [ cfg.target ];
        After = [ cfg.target ];
        X-Restart-Triggers = [ config.xdg.configFile."rextile/config.toml".source ];
      };
      Service = {
        ExecStart = "${lib.getExe' cfg.package "rextile"} daemon";
        Restart = "on-failure";
        RestartSec = 2;
      };
      Install.WantedBy = [ cfg.target ];
    };
  };
}
