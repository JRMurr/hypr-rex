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

  # As within a NixOS configuration, or `null` for home-manager by itself.
  homeOn =
    nixosConfig:
    home-manager.lib.homeManagerConfiguration {
      inherit pkgs;
      extraSpecialArgs = { inherit nixosConfig; };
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
            mount.enable = true;
            term = {
              enable = true;
              font = "Fira Code";
              theme = "Nord";
            };
            settings = {
              inherit server;
              programs."com.superlogical.viewer.file" = "my-viewer";
            };
          };
        }
      ];
    };
  home = homeOn null;
  files = home.config.home-files;

  # What the module warns of on a NixOS with or without FUSE.
  warnings =
    fuse:
    let
      nixos = {
        programs.fuse.enable = fuse;
        # Home-manager reads it.
        home-manager.useUserPackages = false;
      };
    in
    (homeOn nixos).config.warnings;
in
assert home.config.warnings == [ ];
assert warnings true == [ ];
assert builtins.length (warnings false) == 1;
pkgs.runCommand "rextile-hm-module" { } ''
  unit=${files}/.config/systemd/user/rextile.service
  config=${files}/.config/rextile/config.toml

  grep -qx 'WantedBy=hyprland-session.target' $unit
  grep -qx 'After=hyprland-session.target' $unit
  grep -q 'ExecStart=.*/bin/rextile daemon$' $unit

  grep -qx 'terminal = "${terminal}/bin/my-ghostty"' $config
  grep -qx 'server = "${server}"' $config

  grep -qx '"com.superlogical.viewer.file" = "my-viewer"' $config
  grep -q "^term = .*/bin/rextile-term --font 'Fira Code' --font-size 14 --themes ${terminal}/share/ghostty/themes --theme Nord" $config

  test -x ${home.config.home.path}/bin/rextile
  test -x ${home.config.home.path}/bin/rex-or
  test -x ${home.config.home.path}/bin/rextile-mount
  touch $out
''
