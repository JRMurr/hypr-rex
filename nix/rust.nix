{
  /**
    type: pkgs :: Pkgs
  */
  pkgs,
  crane,
  # Git short rev appended to the version (`0.1.0+abc1234`); null for plain.
  rev ? null,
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
    ];
  };

  commonArgs = {
    inherit src;
    pname = "hypr-rex";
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
      HYPR_REX_VERSION = fullVersion;
      # Tests run in checks.tests.
      doCheck = false;
    }
  );

  rustFmt = craneLib.cargoFmt {
    inherit src;
    pname = "hypr-rex";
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
      # TODO: drop --no-tests once the first test lands.
      cargoNextestExtraArgs = "--no-tests=pass --failure-output immediate --success-output never";
      HEGEL_TEST_CASES = "10000";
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
  };
}
