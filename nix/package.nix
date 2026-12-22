# The rextile package: the binary, what Hyprland and DankMaterialShell load from share/, and
# rex-or for sway. Apart from the Rust build, so that editing those doesn't rebuild it.
{
  pkgs,
  binary,
}:
pkgs.symlinkJoin {
  name = pkgs.lib.removePrefix "rust_" binary.name;
  paths = [ binary ];
  postBuild = ''
    install -Dm755 ${../share/rex-or} $out/bin/rex-or
    patchShebangs $out/bin/rex-or
    substituteInPlace $out/bin/rex-or \
      --replace-fail 'exec rextile ' "exec $out/bin/rextile "
    install -Dm644 ${../share/binds.lua} $out/share/rextile/binds.lua
    cp -r --no-preserve=mode ${../share/dms} $out/share/rextile/dms
    substituteInPlace $out/share/rextile/dms/Rextile.qml \
      --replace-fail 'string bin: "rextile"' "string bin: \"$out/bin/rextile\""
  '';
}
