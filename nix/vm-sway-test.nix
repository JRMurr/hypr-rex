# NixOS VM test: the daemon under sway, with Ghostty and a Rex server in QEMU. Run with
# `nix build .#checks.x86_64-linux.vm-sway -L`.
{
  pkgs,
  rex,
  module,
}:
let
  base = import ./vm/base.nix {
    inherit pkgs rex module;
    compositor = "sway";
  };
in
pkgs.testers.runNixOSTest {
  name = "rextile-vm-sway";

  nodes.machine = {
    imports = [ base.machine ];
    services.rextile = {
      enable = true;
      settings = {
        server = base.rexSocket;
        menu = "${base.stubPicker}";
        # Room for Ghostty under QEMU without KVM; see SLOW.
        spawn_timeout_secs = 300;
      };
    };
    environment.systemPackages = [
      pkgs.foot
      (pkgs.python3.withPackages (ps: [ ps.websockets ]))
    ];
  };

  testScript = ''
    ${base.prelude}
    MAIN = "main"

    def sway(command):
        machine.succeed(f"as-user swaymsg '{command}'")

    def asked(what):
        return json.loads(machine.succeed(f"as-user swaymsg -r -t {what}"))

    def windows():
        """Every window's app ID, with its workspace and whether it has the focus."""
        found = {}

        def walk(node, workspace):
            if node["type"] == "workspace":
                workspace = node["name"]
            if node.get("pid") and node["type"] != "root":
                found[node.get("app_id")] = (workspace, node["focused"])
            for child in node["nodes"] + node["floating_nodes"]:
                walk(child, workspace)

        walk(asked("get_tree"), None)
        return found

    def panes():
        return {w: at for w, at in windows().items() if w and w.startswith("dev.rextile.b")}

    def wait_panes(count):
        wait_for(lambda: len(panes()) == count, f"{count} panes", 30)

    def visible():
        """The workspace each output shows, and whether it has the focus."""
        return {w["output"]: (w["name"], w["focused"]) for w in asked("get_workspaces") if w["visible"]}

    def on_screen():
        [(name, _)] = visible().values()
        return name

    def session(label):
        return next(s for s in json.loads(rextile("ls --json"))["sessions"] if s["label"] == label)

    def tab(label):
        return session(label)["windows"][0]

    def blocks(label):
        return [b["block_id"] for b in tab(label)["blocks"]]

    def window_of(block):
        return "dev.rextile.b" + block.removeprefix("block:")

    def new(label):
        rex(f"new {label}")
        machine.wait_until_succeeds(f"as-user rextile ls | grep -q {label}", timeout=10 * SLOW)

    start_session()

    with subtest("the daemon finds sway without its environment"):
        machine.succeed("as-user systemctl --user unset-environment SWAYSOCK")
        machine.succeed("as-user systemctl --user start rextile")
        machine.wait_until_succeeds("as-user rextile ls --json", timeout=30 * SLOW)

    new("work")
    work = tab("work")["workspace"]
    [first] = blocks("work")

    with subtest("a session's panes open only once it is shown, focused"):
        assert panes() == {}, panes()
        assert on_screen() == MAIN, visible()
        rextile("toggle work")
        assert on_screen() == work, visible()
        wait_for(lambda: panes() == {window_of(first): (work, True)}, "the focused pane", 30)
        machine.screenshot("shown")

    with subtest("toggle goes back to the workspace the tab replaced, and brings the tab back"):
        rextile("toggle work")
        assert on_screen() == MAIN, visible()
        assert len(panes()) == 1, panes()
        rextile("toggle")
        assert on_screen() == work, visible()

    with subtest("a split in a hidden tab opens there, leaving the screen be"):
        rextile("hide work")
        sway("exec foot --app-id notes")
        wait_for(lambda: windows().get("notes") == (MAIN, True), "a window of the user's own")
        rex(f"split -b {first}")
        wait_panes(2)
        assert all(workspace == work for workspace, _ in panes().values()), panes()
        assert windows()["notes"] == (MAIN, True), windows()

    with subtest("a restarted daemon adopts windows instead of spawning more"):
        machine.succeed("as-user systemctl --user restart rextile")
        machine.wait_until_succeeds("as-user rextile ls | grep -q work", timeout=30 * SLOW)
        time.sleep(3 * SLOW)
        assert len(panes()) == 2, panes()

    with subtest("a tab switched to by hand is the last one shown, with its windows"):
        new("byhand")
        byhand = tab("byhand")["workspace"]
        sway(f"workspace {byhand}")
        wait_panes(3)
        assert [w for w, _ in panes().values()].count(byhand) == 1, panes()
        assert tab("byhand")["shown"] and not tab("work")["shown"], rextile("ls --json")
        rextile("toggle")
        assert on_screen() == MAIN, visible()
        rextile("kill byhand")
        wait_panes(2)

    with subtest("a pane takes its block back when it gains focus"):
        def owner(block):
            args = {"session_id": session("work")["session_id"], "block_id": block, "args": {}}
            return json.loads(rex(f"api call com.superlogical.terminal.size '{json.dumps(args)}'"))["owner"]

        rextile("show work")
        second = next(b for b in blocks("work") if b != first)
        sway(f'[app_id="{window_of(second)}"] focus')
        machine.succeed(
            "as-user systemd-run --user --unit=holder python3 ${./vm/hold-blocks.py} "
            f"${base.runtimeDir}/rex.sock {session('work')['session_id']} /tmp/holder-id"
        )
        machine.wait_until_succeeds("test -s /tmp/holder-id", timeout=10 * SLOW)
        holder = machine.succeed("cat /tmp/holder-id")
        assert owner(first) == holder and owner(second) == holder, (owner(first), owner(second))

        sway(f'[app_id="{window_of(first)}"] focus')
        wait_for(lambda: owner(first) != holder, "the focused pane to take its block")
        assert owner(second) == holder, owner(second)
        machine.succeed("as-user systemctl --user stop holder")
        sway(f'[app_id="{window_of(second)}"] focus')

    with subtest("a program's end closes its window, and split and close act on the focused pane"):
        rex(f"send -b {second} --submit exit")
        wait_panes(1)
        rextile("split down")
        wait_panes(2)
        third = next(b for b in blocks("work") if b != first)
        wait_for(lambda: panes()[window_of(third)][1], "the new pane to take focus")
        rextile("close")
        wait_panes(1)
        rextile("undo-close")
        wait_panes(2)

    with subtest("a tab on another output is focused, hidden and shown there"):
        [here] = visible()
        rextile("hide work")
        sway("create_output")
        wait_for(lambda: len(visible()) == 2, "the second output")
        [side] = [o for o in visible() if o != here]
        sway(f"focus output {side}")
        sway("workspace side")

        rextile("show work")
        assert visible() == {here: (MAIN, False), side: (work, True)}, visible()
        sway(f"focus output {here}")
        rextile("show work")
        assert visible() == {here: (MAIN, False), side: (work, True)}, visible()
        sway(f"focus output {here}")
        rextile("toggle work")
        assert visible() == {here: (MAIN, True), side: ("side", False)}, visible()
        rextile("toggle work")
        assert visible() == {here: (work, True), side: ("side", False)}, visible()
        sway(f"output {side} unplug")
        wait_for(lambda: len(visible()) == 1, "the second output to go")

    with subtest("killing the shown session gives the screen back"):
        assert on_screen() == work, visible()
        rextile("kill work")
        wait_panes(0)
        wait_for(lambda: on_screen() == MAIN, "the user's workspace")

    with subtest("the daemon ends with sway"):
        machine.execute("as-user swaymsg exit")
        machine.wait_until_succeeds("as-user journalctl --user -u rextile | grep -q 'lost the window manager'", timeout=30 * SLOW)
  '';
}
