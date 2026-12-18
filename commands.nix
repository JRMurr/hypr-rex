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
  jq = "${pkgs.jq}/bin/jq";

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

  pane =
    command "pane"
      {
        description = "show a throwaway-server block here: dev pane <session label or ID> [block]";
      }
      ''
        api() { ${rex} -S "${devRexSocket}" --autostart=false api call "$@"; }
        session=''${1:?usage: dev pane <session label or ID> [block]}
        block=''${2:-}

        if [[ $session != session:* ]]; then
          label=$session
          session=$(api session.list '{}' | ${jq} -r --arg label "$label" \
            '.sessions[] | select(.label == $label) | .session_id' | head -1)
          [[ -n $session ]] || { echo "no session labeled $label" >&2; exit 1; }
        fi

        # Default to the first block in the session's layout.
        if [[ -z $block ]]; then
          block=$(api session.view "{\"session_id\":\"$session\"}" | ${jq} -r \
            '[.. | .block_id? // empty] | first // empty')
          [[ -n $block ]] || { echo "$session has no blocks" >&2; exit 1; }
        fi

        exec cargo run -q --bin hypr-rex -- --server "${devRexSocket}" pane "$session" "$block"
      '';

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

  vm =
    command "vm" { description = "VM test: Hyprland, Ghostty, Rex and the daemon in QEMU"; } ''
      nix build .#checks.x86_64-linux.vm -L --no-link "$@"
    ''
    // {
      shell =
        command "vm-shell" { description = "start the VM test's Python driver, VM kept running"; }
          ''
            nix run .#checks.x86_64-linux.vm.driverInteractive -- "$@"
          '';
    };

  check = command "check" {
    description = "fmt, clippy, tests; sandboxed (nix flake check)";
  } ''nix flake check "$@"'';
}
