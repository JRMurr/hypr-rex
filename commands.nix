# Dev commands, run with `dev <command> [args]` (see github.com/JRMurr/nargs).
# Toolchain commands (cargo, nix) come from the dev shell's PATH.
{
  inputs,
  pkgs,
  command,
  ...
}:
let
  # Pinned by flake.lock; `rex` on PATH stays the user's own, for their real server.
  rex = "${inputs.rex.packages.${pkgs.stdenv.hostPlatform.system}.rex}/bin/rex";

  # Throwaway Rex server, isolated from the user's own: own socket, state and empty config.
  devRexDir = "target/dev-rex";
  devRexSocket = "unix://$PWD/${devRexDir}/server.sock";
in
{
  # Commands run in the caller's cwd; these all need the repo root.
  /**
    type: _wrapper :: Wrapper
  */
  _wrapper =
    { script, ... }:
    ''
      cd "$(git rev-parse --show-toplevel)"
      exec ${script} "$@"
    '';

  build = command "build" { } ''cargo build "$@"'' // {
    release = command "build-release" { } ''cargo build --release "$@"'';
  };

  run = command "run" {
    description = "run hypr-rex from source";
  } ''cargo run --bin hypr-rex -- "$@"'';

  test = command "test" { } ''cargo nextest run "$@"'';

  fmt = command "fmt" { } ''
    cargo fmt "$@"
    nixfmt flake.nix commands.nix nix/*.nix
  '';

  clippy = command "clippy" { } ''cargo clippy "$@"'';

  rex =
    command "rex" { description = "run a throwaway Rex server in the foreground"; } ''
      mkdir -p ${devRexDir}/state
      : > ${devRexDir}/init.lua
      exec ${rex} server run --listen "${devRexSocket}" --state-dir ${devRexDir}/state \
        --restore=false --config ${devRexDir}/init.lua "$@"
    ''
    // {
      cli = command "rex-cli" { description = "run rex against the throwaway server"; } ''
        exec ${rex} -S "${devRexSocket}" --autostart=false "$@"
      '';
    };

  check = command "check" {
    description = "fmt, clippy, tests; sandboxed (nix flake check)";
  } ''nix flake check "$@"'';
}
