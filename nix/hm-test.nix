# Home-manager module check: builds a home with the daemon enabled and asserts its unit
# and config file.
{
  pkgs,
  home-manager,
  module,
}:
let
  # Stands in for a custom Ghostty build.
  terminal = pkgs.writeShellScriptBin "my-ghostty" "exec true";
  server = "unix:///run/rex/server.sock";

  home = home-manager.lib.homeManagerConfiguration {
    inherit pkgs;
    modules = [
      module
      {
        home = {
          username = "alice";
          homeDirectory = "/home/alice";
          stateVersion = "25.11";
        };
        services.rextile = {
          enable = true;
          inherit terminal;
          settings.server = server;
          sidebar = {
            enable = true;
            monitor = "DP-2";
          };
        };
      }
    ];
  };
  files = home.config.home-files;
in
pkgs.runCommand "rextile-hm-module" { } ''
  unit=${files}/.config/systemd/user/rextile.service
  sidebar=${files}/.config/systemd/user/rextile-sidebar.service
  config=${files}/.config/rextile/config.toml

  grep -qx 'WantedBy=hyprland-session.target' $unit
  grep -qx 'After=hyprland-session.target' $unit
  grep -q 'ExecStart=.*/bin/rextile daemon$' $unit

  grep -qx 'WantedBy=hyprland-session.target' $sidebar
  grep -qx 'ExecStart=.*/bin/quickshell -p .*/share/rextile/sidebar' $sidebar
  grep -qx 'Environment=REXTILE_BIN=.*/bin/rextile' $sidebar
  grep -qx 'Environment=REXTILE_SIDEBAR_MONITOR=DP-2' $sidebar

  grep -qx 'terminal = "${terminal}/bin/my-ghostty"' $config
  grep -qx 'server = "${server}"' $config

  test -x ${home.config.home.path}/bin/rextile
  touch $out
''
