# A crate's tests, each in a process of its own, as nextest runs them: some set the environment.
{
  pkgs,
  name,
  # The crate, a member of the workspace crate2nix gives.
  member,
  # Arguments that select tests, such as `--ignored`.
  select ? "",
  # How many run at once, for the shell.
  jobs ? "$NIX_BUILD_CORES",
  # More for the derivation: its `preRun` runs first.
  attrs ? { },
}:
let
  one = pkgs.writeShellScript "one-test" ''
    if "$1" --exact "$2" ${select} > "$TMPDIR/$$.log" 2>&1; then
      grep -q '1 passed' "$TMPDIR/$$.log" && echo "ok $2" || echo "ignored $2"
      exit
    fi
    echo "FAILED $2"
    cat "$TMPDIR/$$.log"
    exit 1
  '';
in
pkgs.runCommand name attrs ''
  runHook preRun
  for tests in ${member.testBuildOnly}/tests/*; do
    "$tests" --list --format terse ${select} | sed -n 's/: test$//p' |
      xargs -P "${jobs}" -I{} ${one} "$tests" {} | tee -a "$TMPDIR/results"
  done
  # None would mean that the list was misread.
  # Sorted, for `nix build --rebuild` to find it the same.
  grep '^ok ' "$TMPDIR/results" | sort > $out
''
