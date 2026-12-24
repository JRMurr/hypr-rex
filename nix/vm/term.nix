# NixOS VM test: shells in rextile-term, whose one process has windows in several tabs. Run with
# `nix build .#checks.x86_64-linux.vm-term -L`.
{
  pkgs,
  rex,
  module,
}:
let
  base = import ./base.nix { inherit pkgs rex module; };
in
pkgs.testers.runNixOSTest {
  name = "rextile-vm-term";

  nodes.machine = {
    imports = [ base.machine ];
    services.rextile = {
      enable = true;
      term.enable = true;
      settings = {
        server = base.rexSocket;
        spawn_timeout_secs = 300;
      };
    };
    environment.systemPackages = [ pkgs.wtype ];
  };

  testScript = ''
    ${base.prelude}

    SHELL = {"block": {"flavor": "com.superlogical.terminal.shell"}}
    PAIR = {"split": {"direction": "horizontal", "ratio": 0.5, "before": SHELL, "after": SHELL}}

    def new_tab(label):
        """A session of two panes; its tab's workspace and blocks."""
        rex_call("session.create", {"label": label, "initial_windows": [{"layout": PAIR}]})
        wait_for(lambda: listed(label), "the session")
        [tab] = listed(label)["windows"]
        return "special:" + tab["workspace"], [pane["block_id"] for pane in tab["blocks"]]

    # Its windows may be listed for a moment more.
    killed = None

    def homes():
        """The workspace of each window, by class."""
        clients = json.loads(machine.succeed("as-user hyprctl clients -j"))
        return {c["class"]: c["workspace"]["name"] for c in clients if c["pid"] != killed}

    def expect(tabs):
        want = {block_class(block): home for home, blocks in tabs for block in blocks}
        wait_for(lambda: len(homes()) >= len(want), f"{want}, not {homes()}", 60)
        assert homes() == want, (homes(), want)

    def focused():
        return json.loads(machine.succeed("as-user hyprctl activewindow -j")).get("class")

    def process():
        """The one left once those that asked it for a window have quit."""
        running = lambda: machine.execute("pgrep -x rextile-term")[1].split()
        wait_for(lambda: len(running()) == 1, f"one process, not {running()}")
        return running()[0]

    MONITOR_HEIGHT = 800
    QEMU_AXIS_MAX = 0x7FFF

    def device(*events):
        assert machine.qmp_client
        # Typed as if all arguments were strings.
        machine.qmp_client.send("input-send-event", {"events": list(events)})  # ty: ignore[invalid-argument-type]

    def move(x, y):
        device(*(
            {"type": "abs", "data": {"axis": axis, "value": at * QEMU_AXIS_MAX // size}}
            for axis, at, size in [("x", x, MONITOR_WIDTH), ("y", y, MONITOR_HEIGHT)]
        ))

    def click():
        for down in [True, False]:
            device({"type": "btn", "data": {"button": "left", "down": down}})

    def ctrl(down):
        device({"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": "ctrl"}}})

    start_session()
    wait_for_daemon()
    work, play = new_tab("work"), new_tab("play")

    with subtest("windows of one process open in the tabs of their panes"):
        rextile("show work")
        expect([work])
        first = process()
        rextile("show play")
        expect([work, play])
        assert process() == first

    with subtest("a pane of a hidden tab opens there and takes no focus"):
        before = focused()
        assert before in map(block_class, play[1]), before
        rex(f"split -b {work[1][0]}")
        [tab] = listed("work")["windows"]
        work = (work[0], [pane["block_id"] for pane in tab["blocks"]])
        assert len(work[1]) == 3, work
        expect([work, play])
        assert focused() == before, focused()

    with subtest("what is typed goes to the focused pane"):
        machine.succeed("as-user wtype 'echo typed-$((40 + 2))' -k Return")
        block = next(b for b in play[1] if block_class(b) == focused())
        wait_for(lambda: "typed-42" in rex(f"capture -b {block}"), "the typing")
        machine.screenshot("term")

    with subtest("a link opens with Ctrl and a click"):
        LINK = "https://rex.example/docs"
        rex(f"send -b {block} --submit 'clear; echo {LINK}'")
        wait_for(lambda: rex(f"capture -b {block}").startswith(LINK), "the link")
        clients = json.loads(machine.succeed("as-user hyprctl clients -j"))
        [(left, top)] = [c["at"] for c in clients if c["class"] == block_class(block)]

        move(left + 40, top + 10)
        time.sleep(SLOW)
        click()
        time.sleep(SLOW)
        assert machine.execute("test -e /tmp/opened")[0] != 0, "a click alone opens it"

        ctrl(down=True)
        time.sleep(SLOW)
        machine.screenshot("link")
        click()
        ctrl(down=False)
        machine.wait_until_succeeds(f"grep -qx {LINK} /tmp/opened", timeout=10 * PATIENCE)

    with subtest("the panes outlive the process, and open again in another"):
        machine.succeed(f"kill -9 {first}")
        killed = int(first)
        expect([work, play])
        assert LINK in rex(f"capture -b {block}")
        assert process() != first
  '';
}
