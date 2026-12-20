# NixOS VM test: `rex open` in panes of this machine and of another. Run with
# `nix build .#checks.x86_64-linux.vm-open -L`.
{
  pkgs,
  rex,
  module,
}:
let
  base = import ./vm/base.nix { inherit pkgs rex module; };
  atticSocket = "unix://${base.runtimeDir}/attic.sock";

  # A second Rex server with its own loopback, as on another machine.
  atticServer = pkgs.writeShellScriptBin "attic-server" ''
    mkdir -p /tmp/attic/state
    : > /tmp/attic/init.lua
    exec ${pkgs.util-linux}/bin/unshare -rn ${pkgs.writeShellScript "attic-inside" ''
      ${pkgs.iproute2}/bin/ip link set lo up
      exec rex server run --listen "${atticSocket}" --state-dir /tmp/attic/state \
        --config /tmp/attic/init.lua
    ''}
  '';

  # Stands in for the browser and every other app.
  xdgOpen = pkgs.writeShellScriptBin "xdg-open" ''
    printf '%s\n' "$1" >> /tmp/opened
  '';
in
pkgs.testers.runNixOSTest {
  name = "rextile-vm-open";

  nodes.machine = {
    imports = [ base.machine ];
    services.rextile = {
      enable = true;
      settings = {
        server = base.rexSocket;
        spawn_timeout_secs = 300;
      };
    };
    environment.systemPackages = [
      atticServer
      (pkgs.lib.hiPrio xdgOpen)
      pkgs.python3
    ];
  };

  testScript = ''
    import shlex

    ${base.prelude}
    start_session()
    machine.wait_until_succeeds("as-user rextile ls --json", timeout=30 * SLOW)

    def attic(args):
        return machine.succeed(f"as-user rex -S ${atticSocket} --autostart=false {args}")

    def listed(label):
        sessions = json.loads(rextile("ls --json"))["sessions"]
        return next((s for s in sessions if s["label"] == label), None)

    def show(label):
        """Shows a session; its only pane's block."""
        wait_for(lambda: listed(label) is not None, f"{label}", 30)
        rextile(f"show {label}")
        block = listed(label)["windows"][0]["blocks"][0]["block_id"]
        window = "dev.rextile.b" + block.removeprefix("block:")
        machine.wait_until_succeeds(
            f"as-user hyprctl clients -j | jq -e '.[] | select(.class == \"{window}\")"
            " | select(.title | test(\"Disconnected|rextile pane\"; \"i\") | not)'",
            timeout=60 * SLOW,
        )
        return block

    def type_in(server, block, command):
        server(f"send -b {block} --submit {shlex.quote(command)}")

    def rex_open(server, socket, block, target):
        """`rex open` in a pane: its exit code and what it said, and what opened here."""
        machine.succeed("rm -f /tmp/opened /tmp/said /tmp/code")
        command = f"rex -S {socket} open {shlex.quote(target)} > /tmp/said 2>&1; echo $? > /tmp/code"
        type_in(server, block, command)
        machine.wait_until_succeeds("test -s /tmp/code", timeout=30 * SLOW)
        code, said = machine.succeed("cat /tmp/code").strip(), machine.succeed("cat /tmp/said")
        if code == "0":
            machine.wait_until_succeeds("test -s /tmp/opened", timeout=20 * SLOW)
        _, opened = machine.execute("cat /tmp/opened 2>/dev/null")
        print(f"rex open {target}: [{code}] {said!r}, opened {opened!r}")
        return code, said, opened.strip()

    def opens(target):
        code, said, opened = rex_open(attic, "${atticSocket}", upstairs, target)
        assert code == "0", said
        return opened

    def page(url):
        return machine.succeed(f"curl -sS --max-time 5 '{url}'").strip()

    def forwards():
        return attic("forward ls -A")

    machine.succeed("as-user sh -c 'mkdir /tmp/web && echo from-the-attic > /tmp/web/index.html'")
    SERVE = "(cd /tmp/web && exec python3 -m http.server {port} --bind 127.0.0.1) & sleep 2"

    with subtest("a link in a pane opens here"):
        rex("new downstairs")
        block = show("downstairs")
        for target in ["https://example.com/a?b='c'&d=$(id)", "http://localhost:3000/"]:
            assert rex_open(rex, "${base.rexSocket}", block, target) == ("0", "", target), target

    machine.succeed("as-user systemd-run --user --unit=attic attic-server")
    machine.wait_until_succeeds("test -S ${base.runtimeDir}/attic.sock", timeout=30 * SLOW)
    put = json.dumps({"host": {"label": "attic", "endpoints": ["${atticSocket}"]}})
    rex(f"api call hosts.put '{put}'")
    attic("new upstairs")
    upstairs = show("upstairs")

    with subtest("a link in another machine's pane opens here"):
        assert opens("https://example.com/") == "https://example.com/"

    with subtest("another machine's localhost is forwarded"):
        type_in(attic, upstairs, SERVE.format(port=3000))
        machine.fail("curl -sS --max-time 5 http://localhost:3000/")
        assert opens("http://localhost:3000/index.html") == "http://localhost:3000/index.html"
        assert page("http://localhost:3000/index.html") == "from-the-attic"

        # Again, it's the same forward.
        assert opens("http://localhost:3000/") == "http://localhost:3000/"
        assert forwards().count("active") == 1, forwards()

    with subtest("a port taken here is forwarded to another"):
        machine.succeed("as-user systemd-run --user --unit=busy python3 -m http.server 4000 --bind 127.0.0.1")
        type_in(attic, upstairs, SERVE.format(port=4000))
        opened = opens("http://localhost:4000/index.html")
        assert opened != "http://localhost:4000/index.html", opened
        assert page(opened) == "from-the-attic"

    with subtest("a sign-in comes back to the program, and its forward then ends"):
        before = forwards().count("active")
        type_in(attic, upstairs, SERVE.format(port=5000))
        login = "https://id.example.com/auth?redirect_uri=http%3A%2F%2Flocalhost%3A5000%2Fback"
        assert opens(login) == login
        assert page("http://localhost:5000/index.html") == "from-the-attic"
        type_in(attic, upstairs, "kill %3")
        wait_for(lambda: forwards().count("active") == before, "the sign-in's forward to end", 20)
        machine.fail("curl -sS --max-time 5 http://localhost:5000/")

    with subtest("another machine's file opens as a copy"):
        machine.succeed("as-user sh -c 'echo secret plans > \"/tmp/web/my [1] plans.txt\"'")
        copy = opens("/tmp/web/my [1] plans.txt")
        assert copy.endswith("/my [1] plans.txt") and not copy.startswith("/tmp/web"), copy
        assert machine.succeed(f"cat {shlex.quote(copy)}") == "secret plans\n"

    with subtest("another machine can't start just any app"):
        code, said, opened = rex_open(attic, "${atticSocket}", upstairs, "slack://channel")
        assert code != "0" and "slack" in said and not opened, (code, said, opened)

    with subtest("a tab this machine's server runs on another forwards from that one"):
        rex("new relayed --host attic")
        relayed = show("relayed")
        type_in(rex, relayed, SERVE.format(port=6000))
        # The flake's rex finds no owner for a relayed block by itself; later ones do.
        size = json.dumps({"session_id": listed("relayed")["session_id"], "block_id": relayed, "args": {}})
        pane = json.loads(rex(f"api call com.superlogical.terminal.size '{size}'"))["owner"]
        code, said, opened = rex_open(rex, f"${base.rexSocket} -C {pane}", relayed, "http://localhost:6000/")
        assert (code, opened) == ("0", "http://localhost:6000/"), said
        assert page(opened) == "from-the-attic"

    with subtest("forwards end with the daemon"):
        machine.succeed("as-user systemctl --user stop rextile")
        wait_for(lambda: forwards().count("active") == 0, "the forwards to end", 20)
        machine.fail("curl -sS --max-time 5 http://localhost:3000/")
  '';
}
