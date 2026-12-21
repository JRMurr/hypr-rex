{
  /**
    type: pkgs :: Pkgs
  */
  pkgs,
  crane,
  # Git short rev appended to the version (`0.1.0+abc1234`); null for plain.
  rev ? null,
  # Offline libghostty-vt inputs (nix/ghostty.nix).
  ghostty,
}:

let
  lib = pkgs.lib;
  rustVersion = pkgs.rust-bin.fromRustupToolchainFile ../rust-toolchain.toml;
  craneLib = (crane.mkLib pkgs).overrideToolchain rustVersion;

  baseVersion = (builtins.fromTOML (builtins.readFile ../Cargo.toml)).workspace.package.version;
  fullVersion = if rev == null then baseVersion else "${baseVersion}+${rev}";

  fs = lib.fileset;
  src = fs.toSource {
    root = ./..;
    fileset = fs.unions [
      ../crates
      ../Cargo.toml
      ../Cargo.lock
      # Test fixtures, read with include_bytes!.
      ../docs/fixtures
    ];
  };

  commonArgs = ghostty.inputs // {
    inherit src;
    pname = "rextile";
    version = baseVersion;
  };

  cargoArtifacts = craneLib.buildDepsOnly commonArgs;

  # Checks build with the `test` profile instead of crane's default `release`.
  checkArgs = commonArgs // {
    CARGO_PROFILE = "test";
    CARGO_PROFILE_TEST_DEBUG = "0";
  };
  checkArtifacts = craneLib.buildDepsOnly checkArgs;

  rustBin = craneLib.buildPackage (
    commonArgs
    // {
      inherit cargoArtifacts;
      # Only the final binary carries the rev, so dependency builds stay cached.
      version = fullVersion;
      REXTILE_VERSION = fullVersion;
      # Tests run in checks.tests.
      doCheck = false;
    }
  );

  rustFmt = craneLib.cargoFmt {
    inherit src;
    pname = "rextile";
    version = baseVersion;
  };

  rustClippy = craneLib.cargoClippy (
    checkArgs
    // {
      cargoArtifacts = checkArtifacts;
      cargoClippyExtraArgs = "-- -D warnings";
    }
  );

  rustTests = craneLib.cargoNextest (
    checkArgs
    // {
      cargoArtifacts = checkArtifacts;
      cargoNextestExtraArgs = "--failure-output immediate --success-output never";
      HEGEL_TEST_CASES = "10000";
    }
  );

  swayTest = import ./sway-client.nix { inherit pkgs; };
  swayClient = craneLib.cargoNextest (
    checkArgs
    // swayTest
    // {
      pname = "rextile-sway-client";
      cargoArtifacts = checkArtifacts;
      # One sway for all of them: one after another.
      cargoNextestExtraArgs = "--run-ignored only --test-threads 1 --no-fail-fast sway::";
      nativeBuildInputs = checkArgs.nativeBuildInputs ++ swayTest.nativeBuildInputs;
    }
  );
in
{
  rust-shell = rustVersion.override {
    extensions = [
      "rust-src"
      "rust-analyzer"
    ];
  };
  binary = rustBin;
  checks = {
    fmt = rustFmt;
    clippy = rustClippy;
    tests = rustTests;
  }
  // lib.optionalAttrs pkgs.stdenv.isLinux {
    sway-client = swayClient;
  };
}
