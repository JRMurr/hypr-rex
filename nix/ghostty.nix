# Offline inputs for the ghostty-vt crate's build of libghostty-vt.
# The source commit must match the ghostty-vt-sys version in Cargo.lock (0.8.0+...-main.83fb956).
# Pins taken from rex-rune's nix/package.nix.
{
  /**
    type: pkgs :: Pkgs
  */
  pkgs,
  zig,
}:
let
  commit = "83fb95624b0439ee660c2679b43b38c8b63769cd";
  archive = pkgs.fetchurl {
    url = "https://tip.files.ghostty.org/${commit}/libghostty-vt-source.tar.gz";
    hash = "sha256-7Veum5VYHIjyYU6XbB0/FGwC1EOjwmE5IA653m5kXrQ=";
  };
  source = pkgs.runCommand "ghostty-vt-source" { } ''
    mkdir -p "$out"
    tar -xzf ${archive} --strip-components=1 -C "$out"
  '';
  depArchives = (pkgs.zig.fetchDeps.override { inherit zig; }) {
    pname = "ghostty-vt";
    version = builtins.substring 0 7 commit;
    src = archive;
    # VT enables lazy wuffs/highway dependencies after build configuration.
    fetchAll = true;
    hash = "sha256-82Ife6Av0wfZLmovdEdJFgsG5MI4swCeOB3dbvgBDSU=";
  };
  # Zig caches archives, but --system expects extracted package directories.
  deps = pkgs.runCommand "ghostty-vt-zig-deps" { } ''
    mkdir -p "$out"
    for archive in ${depArchives}/*.tar.gz; do
      tar -xzf "$archive" -C "$out"
    done
  '';

  # libghostty-vt built once, the way ghostty-vt-sys's build script would build it.
  lib = pkgs.stdenvNoCC.mkDerivation {
    pname = "libghostty-vt";
    version = builtins.readFile "${source}/VERSION";
    src = source;
    nativeBuildInputs = [ zig ];
    dontConfigure = true;
    dontInstall = true;
    buildPhase = ''
      export ZIG_GLOBAL_CACHE_DIR="$TMPDIR/zig-global"
      zig build -Demit-lib-vt -Doptimize=ReleaseFast -Dsimd=true \
        -Dtarget=${pkgs.stdenv.hostPlatform.parsed.cpu.name}-linux-gnu -Dcpu=baseline \
        -Dversion-string="$(cat VERSION)" -Demit-xcframework=false -Demit-themes=false \
        --prefix "$out" --cache-dir "$TMPDIR/zig-cache" --system ${deps}

      # ghostty-vt-sys adds link paths only from `-L`; Zig's file names the archive by path.
      substituteInPlace "$out/share/pkgconfig/libghostty-vt-static.pc" \
        --replace-fail 'Libs: ''${libdir}/libghostty-vt.a' 'Libs: -L''${libdir} -lghostty-vt'
    '';
  };
in
{
  inherit lib;

  # For any cargo build that compiles ghostty-vt-sys: with its `pkg-config` feature it links
  # `lib`, found by pkg-config's setup hook, instead of running Zig.
  inputs = {
    nativeBuildInputs = [ pkgs.pkg-config ];
    buildInputs = [ lib ];
  };

}
