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
          files.enable = true;
          settings = {
            inherit server;
            programs."com.superlogical.viewer.file" = "my-viewer";
          };
        };
      }
    ];
  };
  files = home.config.home-files;
in
pkgs.runCommand "rextile-hm-module" { } ''
  unit=${files}/.config/systemd/user/rextile.service
  config=${files}/.config/rextile/config.toml

  grep -qx 'WantedBy=hyprland-session.target' $unit
  grep -qx 'After=hyprland-session.target' $unit
  grep -q 'ExecStart=.*/bin/rextile daemon$' $unit

  grep -qx 'terminal = "${terminal}/bin/my-ghostty"' $config
  grep -qx 'server = "${server}"' $config

  # Beside the user's own programs.
  grep -qx '"com.superlogical.viewer.file" = "my-viewer"' $config
  browser=$(sed -n 's/^"com.superlogical.fs.browser" = "\(.*\)"$/\1/p' $config)
  test -x "$browser"

  test -x ${home.config.home.path}/bin/rextile
  test -x ${home.config.home.path}/bin/rex-or
  touch $out
''
