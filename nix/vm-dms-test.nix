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
    rextile = {
      enabled = true;
      inherit icons;
    };
  };
  # An icon for the reporting program, in a colour nothing else has.
  iconColor = "#ff00ff";
  icons = pkgs.runCommand "icons" { nativeBuildInputs = [ pkgs.imagemagick ]; } ''
    mkdir $out
    magick -size 64x64 "xc:${iconColor}" $out/agent.png
  '';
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
      import subprocess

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
      APP_ROW_HEIGHT = 44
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

      def click():
          machine.send_monitor_command(f"mouse_button {QEMU_LEFT_BUTTON}")
          machine.send_monitor_command("mouse_button 0")

      def click_row(name):
          """Clicks a row of the open popout, whose rows are centered in it."""
          rows = overview()["rows"]
          heights = [APP_ROW_HEIGHT if row["app"] else ROW_HEIGHT for row in rows]
          index = [row["name"] for row in rows].index(name)
          x, y, width, height = popout()
          top = y + (height - sum(heights)) // 2
          point(x + width // 2, top + sum(heights[:index]) + heights[index] // 2)
          time.sleep(1)
          click()

      def icon_pixels(screenshot):
          """How much of a screenshot is in the icon's colour."""
          share = subprocess.check_output([
              "${pkgs.imagemagick}/bin/magick", f"{machine.out_dir}/{screenshot}.png",
              "-fill", "black", "-fuzz", "5%", "+opaque", "${iconColor}", "-format", "%[fx:mean]", "info:",
          ])
          return float(share)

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
          assert overview()["rows"][0]["message"] == "Run the tests?", overview()
          machine.screenshot("popout")
          assert icon_pixels("popout") > 0, "no icon"
          point(*AWAY)
          wait_for(lambda: popout() is None, "the popout to close")

      with subtest("a click keeps the popout that hovering opened, and another closes it"):
          # Back on the pill from the list, the popout still closes by itself.
          open_popout()
          point(PILL[0], 100)
          time.sleep(1)
          point(*PILL)
          time.sleep(1)
          point(*AWAY)
          wait_for(lambda: popout() is None, "the popout to close")

          open_popout()
          click()
          time.sleep(1)
          assert popout(), "the click closed it"
          point(*AWAY)
          time.sleep(2)
          assert popout(), "leaving closed it"
          point(*PILL)
          click()
          wait_for(lambda: popout() is None, "the second click to close it")
          point(*AWAY)
          time.sleep(1)

      with subtest("the tab that needs the user is first, and a click shows it"):
          assert overview()["rows"][0]["name"] == "agent", overview()
          open_popout()
          click_row("agent")
          wait_for(lambda: tab("agent")["shown"], "the clicked tab")
          wait_for(lambda: popout() is None, "the popout to close")
          assert overview()["current"]["session"] == "agent", overview()
          time.sleep(1)
          machine.screenshot("shown")

      with subtest("a clicked tab stays shown over a regular window"):
          rextile("hide agent")
          wait_for(lambda: not tab("agent")["shown"], "the tab to hide")
          point(*AWAY)
          machine.succeed("as-user systemd-run --user --unit=regular -E WAYLAND_DISPLAY ${pkgs.foot}/bin/foot --app-id regular")
          machine.wait_until_succeeds("as-user hyprctl activewindow -j | jq -e '.class == \"regular\"'", timeout=30 * SLOW)

          def by_click():
              point(*PILL)
              click()

          def by_key():
              machine.succeed("as-user dms ipc call widget toggle rextile")

          failed = []
          for opened in [open_popout, by_click, by_key]:
              opened()
              wait_for(popout, "the popout")
              time.sleep(1)
              click_row("agent")
              # Past the popout's closing, when DMS gives focus back to the window before.
              time.sleep(3)
              if not tab("agent")["shown"]:
                  failed.append(opened.__name__)
              rextile("hide agent")
              wait_for(lambda: not tab("agent")["shown"], "the tab to hide")
              point(*AWAY)
              time.sleep(1)
          assert not failed, failed

          by_key()
          wait_for(popout, "the popout")
          time.sleep(1)
          point(*AWAY)
          click()
          wait_for(lambda: popout() is None, "a click elsewhere to close the popout")

          machine.succeed("as-user systemctl --user stop regular")
          rextile("show agent")

      with subtest("with a tab shown, a click on another switches to it"):
          failed = []
          for opened, name, other in [
              (open_popout, "quiet", "agent"),
              (by_click, "agent", "quiet"),
              (by_key, "quiet", "agent"),
          ]:
              point(*AWAY)
              time.sleep(1)
              opened()
              wait_for(popout, "the popout")
              time.sleep(1)
              click_row(name)
              time.sleep(3)
              if not tab(name)["shown"] or tab(other)["shown"]:
                  failed.append((opened.__name__, name))
                  rextile(f"show {name}")
                  time.sleep(1)
          assert not failed, failed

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

      with subtest("a toggle whose tab is gone can open the popout instead"):
          machine.succeed("as-user systemctl --user stop rextile")
          machine.succeed("as-user sh -c 'echo -n rex-gone > ~/.local/state/rextile/last-tab'")
          machine.succeed("as-user systemctl --user start rextile")
          machine.wait_until_succeeds("as-user rextile ls | grep -q quiet", timeout=30)
          machine.succeed("as-user sh -c 'rextile toggle || dms ipc call widget toggle rextile'")
          wait_for(popout, "the popout")
          # It opens empty, and fills once the widget has reached the new daemon.
          time.sleep(4)
          click_row("quiet")
          wait_for(lambda: (overview()["current"] or {}).get("session") == "quiet", "the clicked session")
          machine.succeed("as-user rextile toggle")
          wait_for(lambda: overview()["current"] is None or not any(r["shown"] for r in overview()["rows"]), "the tab to hide")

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
