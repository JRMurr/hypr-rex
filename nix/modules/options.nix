# Options the NixOS and home-manager modules share, and what they make of them.
{
  self,
  lib,
  pkgs,
  # The module's `services.rextile`.
  cfg,
}:
let
  toml = pkgs.formats.toml { };

  # The type of a pane that runs a shell or a command.
  shell = "com.superlogical.terminal.shell";
  termCommand = lib.escapeShellArgs (
    [ (lib.getExe' cfg.term.package "rextile-term") ]
    ++ lib.optionals (cfg.term.font != null) [
      "--font"
      cfg.term.font
    ]
    ++ [
      "--font-size"
      (toString cfg.term.fontSize)
    ]
  );
  defaults = {
    terminal = lib.getExe cfg.terminal;
  }
  // lib.optionalAttrs cfg.term.enable { programs.${shell} = termCommand; };
in
{
  options = {
    enable = lib.mkEnableOption "the rextile daemon";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      description = "rextile. Its `share/rextile/binds.lua` holds Rex-aware Hyprland binds; its `rex-or` makes them for sway.";
    };

    terminal = lib.mkPackageOption pkgs "ghostty" {
      extraDescription = "Each Rex block opens in it with options only Ghostty takes, so it must be a Ghostty.";
    };

    term = {
      enable = lib.mkEnableOption "rextile's own terminal for shells, in place of Ghostty. It is experimental: it has no mouse, selection, clipboard, scrollback or images yet";

      package = lib.mkOption {
        type = lib.types.package;
        default = self.packages.${pkgs.stdenv.hostPlatform.system}.term;
        description = "The package that has `rextile-term`.";
      };

      font = lib.mkOption {
        type = lib.types.nullOr lib.types.str;
        default = null;
        example = "Fira Code";
        description = "Its font's family; `null` for the system's monospace font.";
      };

      fontSize = lib.mkOption {
        type = lib.types.numbers.positive;
        default = 14;
        description = "Its font's size, in pixels.";
      };
    };

    mount = {
      enable = lib.mkEnableOption "dragging files out of another machine's folders, which mounts them with FUSE";

      package = lib.mkOption {
        type = lib.types.package;
        default = self.packages.${pkgs.stdenv.hostPlatform.system}.mount;
        description = "The package that has `rextile-mount`.";
      };
    };

    settings = lib.mkOption {
      inherit (toml) type;
      default = { };
      example = {
        server = "unix:///run/rex/server.sock";
      };
      description = "config.toml settings besides `terminal`: `server` (Rex endpoint), `menu`, `hook` and `programs`.";
    };
  };

  # The daemon's config.toml.
  configFile = toml.generate "rextile.toml" (lib.recursiveUpdate defaults cfg.settings);
}
