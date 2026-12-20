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

  # Nested Hyprland, isolated from the host session. Its own XDG_RUNTIME_DIR keeps its sockets
  # and the daemon's apart from the host's, and puts the host's systemd user manager out of
  # reach. The name is short: Hyprland's socket paths under it must fit in 108 bytes.
  hyprland = "${pkgs.hyprland}/bin/Hyprland";
  nestRuntime = "\${XDG_RUNTIME_DIR:?}/hrx";
  nestConfig = "target/dev-nest.lua";

  # Points the environment at the running nest.
  enterNest = ''
    nest=${nestRuntime}
    sig=$(ls -t "$nest/hypr" 2>/dev/null | head -1)
    display=$(cd "$nest" 2>/dev/null && ls -t wayland-* | grep -v '\.lock$' | head -1)
    [[ -n $sig && -n $display ]] || { echo "no nested Hyprland; start one with dev nest" >&2; exit 1; }
    export XDG_RUNTIME_DIR=$nest HYPRLAND_INSTANCE_SIGNATURE=$sig WAYLAND_DISPLAY=$display
    unset DBUS_SESSION_BUS_ADDRESS
  '';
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

  nest =
    command "nest" { description = "run a nested Hyprland, isolated from this session"; } ''
      host_display=''${WAYLAND_DISPLAY:?dev nest needs a Wayland session}
      [[ $host_display == /* ]] || host_display=$XDG_RUNTIME_DIR/$host_display
      nest=${nestRuntime}

      # The config's binds run this build.
      cargo build --bin hypr-rex
      { printf 'local hypr_rex = "%s"\n' "$PWD/target/debug/hypr-rex"
        cat nix/nested/hyprland.lua; } > ${nestConfig}

      mkdir -p -m 700 "$nest"
      # A clean environment and a private D-Bus: nothing reaches the host's session services.
      # Its own PID namespace: whatever the nest starts dies with it.
      exec ${pkgs.util-linux}/bin/unshare --user --map-current-user --pid --fork --kill-child \
        --mount --mount-proc \
        env -i HOME="$HOME" USER="$USER" PATH="${pkgs.ghostty}/bin:$PATH" LANG="''${LANG:-}" \
        XDG_DATA_DIRS="''${XDG_DATA_DIRS:-}" XDG_RUNTIME_DIR="$nest" WAYLAND_DISPLAY="$host_display" \
        ${pkgs.dbus}/bin/dbus-run-session --config-file=nix/nested/dbus.conf -- \
        ${hyprland} -c ${nestConfig} "$@"
    ''
    // {
      run = command "nest-run" { description = "run a command inside the nested Hyprland"; } ''
        ${enterNest}
        exec "$@"
      '';

      daemon =
        command "nest-daemon" { description = "run the daemon from source in the nested Hyprland"; }
          ''
            ${enterNest}
            exec cargo run --bin hypr-rex -- --server "${devRexSocket}" daemon "$@"
          '';
    };

  check = command "check" {
    description = "fmt, clippy, tests; sandboxed (nix flake check)";
  } ''nix flake check "$@"'';
}
