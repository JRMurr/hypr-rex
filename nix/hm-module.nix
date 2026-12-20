# Home-manager module: the rextile daemon and sidebar as systemd user services in Hyprland's
# session, and the config file the daemon and the CLI share.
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
      description = "The systemd user target that starts the daemon and the sidebar.";
    };
  };

  config = lib.mkIf cfg.enable {
    home.packages = [ cfg.package ];

    xdg.configFile."rextile/config.toml".source = shared.configFile;

    systemd.user.services.rextile = {
      Unit = {
        Description = "Rex blocks as Hyprland windows";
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

    systemd.user.services.rextile-sidebar = lib.mkIf cfg.sidebar.enable {
      Unit = {
        Description = "Sidebar of Rex sessions and tabs";
        PartOf = [ cfg.target ];
        After = [ cfg.target ];
      };
      Service = {
        ExecStart = shared.sidebar.command;
        Environment = lib.mapAttrsToList (name: value: "${name}=${value}") shared.sidebar.environment;
        Restart = "on-failure";
        RestartSec = 2;
      };
      Install.WantedBy = [ cfg.target ];
    };
  };
}
