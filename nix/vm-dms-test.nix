# NixOS VM test: rextile's plugin in a running DankMaterialShell. Run with
# `nix build .#checks.x86_64-linux.vm-dms -L`.
{
  pkgs,
  rex,
  module,
}:
let
  base = import ./vm/base.nix { inherit pkgs rex module; };

  settings = (pkgs.formats.json { }).generate "settings.json" {
    configVersion = 42;
    barConfigs = [
      {
        id = "main";
        name = "Main";
        enabled = true;
        position = 0;
        screenPreferences = [ "all" ];
        leftWidgets = [ { id = "rextile"; } ];
        centerWidgets = [ ];
        rightWidgets = [ ];
        hoverPopouts = true;
      }
    ];
  };
  pluginSettings = (pkgs.formats.json { }).generate "plugin_settings.json" {
    rextile.enabled = true;
  };
in
pkgs.testers.runNixOSTest {
  name = "rextile-vm-dms";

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
      pkgs.dux-shell
      pkgs.quickshell
    ];
    fonts.packages = [ pkgs.dejavu_fonts ];
  };

  testScript =
    { nodes, ... }:
    ''
      ${base.prelude}
      start_session()
      machine.wait_until_succeeds("as-user rextile ls --json", timeout=30 * SLOW)

      def listing():
          return json.loads(rextile("ls --json"))

      def tab(label):
          session = next(s for s in listing()["sessions"] if s["label"] == label)
          return session["windows"][0]

      def overview():
          return listing()["overview"]

      # SessionRow.qml's.
      ROW_HEIGHT = 32
      PILL = (30, 23)
      AWAY = (900, 600)

      def layer_of(namespace):
          """A layer's rectangle: x, y, width, height."""
          layers = json.loads(machine.succeed("as-user hyprctl layers -j"))
          return next(
              (
                  (layer["x"], layer["y"], layer["w"], layer["h"])
                  for monitor in layers.values()
                  for level in monitor["levels"].values()
                  for layer in level
                  if layer["namespace"] == namespace
              ),
              None,
          )

      def popout():
          """The open popout's rectangle, with its shadow."""
          return layer_of("dms:plugins:rextile")

      def click_row(name):
          """Clicks a row of the open popout, whose rows are centered in it."""
          names = [row["name"] for row in overview()["rows"]]
          x, y, width, height = popout()
          top = y + (height - ROW_HEIGHT * len(names)) // 2
          point(x + width // 2, top + ROW_HEIGHT * names.index(name) + ROW_HEIGHT // 2)
          time.sleep(1)
          machine.send_monitor_command(f"mouse_button {QEMU_LEFT_BUTTON}")
          machine.send_monitor_command("mouse_button 0")

      def open_popout():
          point(*PILL)
          wait_for(popout, "the popout")
          # Its opening animation.
          time.sleep(1)

      rex("new quiet")
      rex("new agent")
      wait_for(lambda: len(listing()["sessions"]) == 2, "the sessions")
      block = tab("agent")["blocks"][0]["block_id"]
      rex(f"send -b {block} --submit 'sh ${./vm/report-blocked.sh}'")
      wait_for(lambda: overview()["counts"]["needs_user"] == 1, "the report")

      machine.succeed(
          "as-user mkdir -p /home/alice/.config/dms/plugins",
          "as-user ln -s ${settings} /home/alice/.config/dms/settings.json",
          "as-user ln -s ${pluginSettings} /home/alice/.config/dms/plugin_settings.json",
          # No welcome pages.
          "as-user touch /home/alice/.config/dms/.firstlaunch /home/alice/.config/dms/.changelog-2.1",
          "as-user ln -s ${nodes.machine.services.rextile.package}/share/rextile/dms /home/alice/.config/dms/plugins/rextile",
          "as-user systemd-run --user --unit=shell -E PATH -E WAYLAND_DISPLAY -E HYPRLAND_INSTANCE_SIGNATURE dms run --session",
      )

      with subtest("the pill loads"):
          # Before its bar is up, `dms ipc` deletes the files a starting DMS is unpacking.
          wait_for(lambda: layer_of("dms:bar"), "DMS's bar", 60)
          machine.wait_until_succeeds("as-user dms ipc call widget list | grep -q '^rextile .visible'", timeout=10 * SLOW)
          time.sleep(1)
          machine.screenshot("pill")

      with subtest("resting on the pill opens the popout, and leaving closes it"):
          open_popout()
          machine.screenshot("popout")
          point(*AWAY)
          wait_for(lambda: popout() is None, "the popout to close")

      with subtest("the tab that needs the user is first, and a click shows it"):
          assert overview()["rows"][0]["name"] == "agent", overview()
          open_popout()
          click_row("agent")
          wait_for(lambda: tab("agent")["shown"], "the clicked tab")
          wait_for(lambda: popout() is None, "the popout to close")
          assert overview()["current"]["session"] == "agent", overview()
          time.sleep(1)
          machine.screenshot("shown")

      with subtest("an open popout follows new tabs"):
          point(*AWAY)
          open_popout()
          _, _, _, before = popout()
          rex_rows = len(overview()["rows"])
          rextile(f"new-tab {next(s['session_id'] for s in listing()['sessions'] if s['label'] == 'quiet')}")
          # One row for the session became a row for it and each of its two tabs.
          wait_for(lambda: len(overview()["rows"]) == rex_rows + 2, "the new rows")
          wait_for(lambda: popout() and popout()[3] == before + 2 * ROW_HEIGHT, "the popout to grow")
          time.sleep(1)
          machine.screenshot("tabs")

      with subtest("the widget's IPC toggles the popout, for a key"):
          point(*AWAY)
          wait_for(lambda: popout() is None, "the popout to close")
          machine.succeed("as-user dms ipc call widget toggle rextile")
          wait_for(popout, "the popout")
          machine.succeed("as-user dms ipc call widget toggle rextile")
          wait_for(lambda: popout() is None, "the popout to close")

      with subtest("the widget outlasts the daemon"):
          machine.succeed("as-user systemctl --user stop rextile")
          open_popout()
          machine.screenshot("offline")
          point(*AWAY)
          wait_for(lambda: popout() is None, "the popout to close")

          machine.succeed("as-user systemctl --user start rextile")
          machine.wait_until_succeeds("as-user rextile ls | grep -q quiet", timeout=30 * SLOW)
          rextile("show agent")
          wait_for(lambda: tab("agent")["shown"], "the agent's tab")
          # Its watch starts again within its restart delay.
          time.sleep(4)
          open_popout()
          click_row("quiet")
          wait_for(lambda: overview()["current"]["session"] == "quiet", "the clicked session")

      journal = machine.succeed("as-user journalctl --user -u shell -o cat")
      ours = [line for line in journal.splitlines() if "plugins/rextile" in line or "SessionRow" in line]
      assert not ours, ours
    '';
}
