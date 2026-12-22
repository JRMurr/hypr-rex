# The Rust crates, each a derivation of its own by way of crate2nix: a build redoes only the
# crates that changed. `dev crates` writes Cargo.nix again after Cargo.lock changes.
{
  /**
    type: pkgs :: Pkgs
  */
  pkgs,
  crate2nix,
  # Offline libghostty-vt inputs (nix/ghostty.nix).
  ghostty,
}:

let
  lib = pkgs.lib;
  toolchain = pkgs.rust-bin.fromRustupToolchainFile ../rust-toolchain.toml;
  tools = import "${crate2nix}/tools.nix" { inherit pkgs; };

  gpui = import ./gpui.nix { inherit pkgs; };

  # A crate's tests, with the fixtures that they read.
  withFixtures = crate: {
    test.build.src = lib.fileset.toSource {
      root = ../.;
      fileset = lib.fileset.unions [
        (../crates + "/${crate}")
        ../docs/fixtures
      ];
    };
    test.build.workspaceMember = "crates/${crate}";
  };

  workspace = pkgs.callPackage ../Cargo.nix {
    crate2nixLib = tools;
    crate2nixConfig = {
      baseConfig = "0.16";
      # A member gets the features it needs, whatever the others turn on.
      featureUnification = "package";
      toolchain.package = _: toolchain;

      localCrates.checks = {
        # Below: the tests need a process each.
        tests.enable = false;
        fmt.enable = true;
        clippy.enable = true;
        clippy.tests = true;
      };

      crates.ghostty-vt-sys = ghostty.inputs;
      # It looks for Lua's source where it was compiled itself, which is gone by then.
      crates.lua-src = {
        preConfigure = ''
          substituteInPlace src/lib.rs \
            --replace-fail 'env!("CARGO_MANIFEST_DIR")' "\"$lib/share\""
        '';
        postInstall = "mkdir -p $lib/share && cp -r lua-* $lib/share/";
      };
      crates.yeslogic-fontconfig-sys = {
        nativeBuildInputs = [ pkgs.pkg-config ];
        buildInputs = [ pkgs.fontconfig ];
      };
      crates.rextile-files.buildInputs = gpui.libraries;
      crates.rextile = withFixtures "rextile";
      crates.rextile-vt = withFixtures "rextile-vt";
      crates.rextile-wm = withFixtures "rextile-wm";
    };
  };
  members = workspace.workspaceMembers;

  tests =
    crate: args:
    import ./rust-tests.nix (
      {
        inherit pkgs;
        name = "${crate}-tests";
        member = members.${crate};
        attrs.HEGEL_TEST_CASES = "10000";
      }
      // args
    );
in
{
  inherit gpui;
  rust-shell = toolchain.override {
    extensions = [
      "rust-src"
      "rust-analyzer"
    ];
  };
  # Writes Cargo.nix.
  crate2nix = tools.internal.crate2nix;
  binary = members.rextile.build;
  # With where to find what it loads, which the build would strip as unused.
  files = pkgs.runCommand "rextile-files" { nativeBuildInputs = [ pkgs.patchelf ]; } ''
    install -Dm755 -t $out/bin ${members.rextile-files.build}/bin/rextile-files
    patchelf --add-rpath ${lib.makeLibraryPath gpui.loaded} $out/bin/rextile-files
  '';
  checks =
    workspace.checks
    // {
      rex-client-tests = tests "rex-client" { };
      rextile-files-tests = tests "rextile-files" { };
      rextile-tests = tests "rextile" { };
      rextile-vt-tests = tests "rextile-vt" { };
      rextile-wm-tests = tests "rextile-wm" { };
    }
    // lib.optionalAttrs pkgs.stdenv.isLinux {
      sway-client = tests "rextile-wm" {
        name = "sway-client";
        select = "--ignored";
        # One sway for all of them: one after another.
        jobs = "1";
        attrs = import ./sway-client.nix { inherit pkgs; };
      };
    };
}
