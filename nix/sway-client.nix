# Runs the ignored tests that drive a real sway: a headless one, alone in the build sandbox.
{ pkgs }:
{
  nativeBuildInputs = [
    pkgs.sway-unwrapped
    pkgs.foot
  ];
  FONTCONFIG_FILE = pkgs.makeFontsConf { fontDirectories = [ pkgs.dejavu_fonts ]; };

  preBuild = ''
    export HOME=$TMPDIR XDG_RUNTIME_DIR=$TMPDIR/run
    mkdir -m 700 "$XDG_RUNTIME_DIR"
    echo 'workspace main' > "$TMPDIR/sway.conf"
    WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 \
      sway -c "$TMPDIR/sway.conf" > "$TMPDIR/sway.log" 2>&1 &
    for _ in $(seq 100); do
      [[ -n $(find "$XDG_RUNTIME_DIR" -name 'sway-ipc.*') ]] && break
      sleep 0.1
    done
  '';
}
