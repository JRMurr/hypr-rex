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
in
{
  inherit zig;

  # Environment for any cargo build that compiles ghostty-vt-sys.
  env = {
    GHOSTTY_SOURCE_DIR = "${source}";
    GHOSTTY_ZIG_SYSTEM_DIR = "${deps}";
    ZIG = "${zig}/bin/zig";
  };

  # Zig needs a writable global cache even when offline.
  zigCacheHook = ''
    export ZIG_GLOBAL_CACHE_DIR="''${TMPDIR:-/tmp}/zig-cache"
    mkdir -p "$ZIG_GLOBAL_CACHE_DIR"
  '';
}
