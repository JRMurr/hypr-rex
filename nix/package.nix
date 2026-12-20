# The rextile package: the binary, and what Hyprland and DankMaterialShell load from
# share/. Apart from the Rust build, so that editing those doesn't rebuild it.
{
  pkgs,
  binary,
}:
pkgs.symlinkJoin {
  inherit (binary) name;
  paths = [ binary ];
  postBuild = ''
    install -Dm644 ${../share/binds.lua} $out/share/rextile/binds.lua
    cp -r --no-preserve=mode ${../share/dms} $out/share/rextile/dms
    for qml in Widget Launcher; do
      substituteInPlace $out/share/rextile/dms/$qml.qml \
        --replace-fail 'string bin: "rextile"' "string bin: \"$out/bin/rextile\""
    done
  '';
}
