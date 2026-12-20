# Home-manager module: the hypr-rex daemon as a systemd user service in Hyprland's session,
# and the config file the daemon and the CLI share.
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
  options.services.hypr-rex = shared.options // {
    target = lib.mkOption {
      type = lib.types.str;
      default = "hyprland-session.target";
      description = "The systemd user target that starts the daemon.";
    };
  };

  config = lib.mkIf cfg.enable {
    home.packages = [ cfg.package ];

    xdg.configFile."hypr-rex/config.toml".source = shared.configFile cfg;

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
