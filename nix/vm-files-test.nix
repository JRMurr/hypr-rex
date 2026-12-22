# NixOS VM tests: files dragged with the mouse between a file browser and Thunar, on this machine
# and with another. Run with `nix build .#checks.x86_64-linux.vm-files -L` for rextile-files, or
# `vm-drag` for Rex's own browser.
{
  pkgs,
  rex,
  module,
  # What shows folders: "rextile-files", or "kitty" with Rex's own browser in it.
  browser ? "rextile-files",
}:
let
  inKitty = browser == "kitty";
  # Ghostty 1.4 takes no part in drags.
  kitty = ''${pkgs.lib.getExe pkgs.kitty} --class "$REXTILE_CLASS" rextile pane "$REX_SESSION" "$REX_BLOCK"'';

  base = import ./vm/base.nix { inherit pkgs rex module; };

  # Not a socket, so rextile takes its files for another machine's.
  remoteUrl = "http://127.0.0.1:7999";
  remoteServer = pkgs.writeShellScript "remote-server" ''
    mkdir -p /tmp/remote/state
    : > /tmp/remote/init.lua
    exec rex server run --listen ${remoteUrl} --allow-anonymous --state-dir /tmp/remote/state \
      --config /tmp/remote/init.lua
  '';
in
pkgs.testers.runNixOSTest {
  name = if inKitty then "rextile-vm-drag" else "rextile-vm-files";

  nodes.machine = {
    imports = [ base.machine ];
    services.rextile = {
      enable = true;
      files.enable = !inKitty;
      settings = {
        server = base.rexSocket;
        programs = pkgs.lib.mkIf inKitty { "com.superlogical.fs.browser" = kitty; };
      };
    };
    # Rex takes no uploads when the disk has little room left.
    virtualisation.diskSize = 4096;
    environment.systemPackages = [ pkgs.thunar ];
  };

  testScript =
    { nodes, ... }:
    let
      files = nodes.machine.services.rextile.files.package;
      remoteConfig = pkgs.writeText "remote.toml" ''
        server = "${remoteUrl}"
        terminal = "${pkgs.lib.getExe pkgs.ghostty}"

        [programs]
        "com.superlogical.fs.browser" = '${if inKitty then kitty else "${files}/bin/rextile-files"}'
      '';
    in
    ''
      ${base.prelude}
      start_session()
      machine.wait_until_succeeds("as-user rextile ls --json", timeout=30 * SLOW)

      BROWSER = "com.superlogical.fs.browser"
      OUTBOX = "/tmp/outbox"
      INBOX = "/tmp/inbox"
      IN_KITTY = ${if inKitty then "True" else "False"}
      # rextile-files', in pixels.
      HEADER_HEIGHT = 28
      ROW_HEIGHT = 24
      # As it lists them: folders first.
      ROWS = ["photos", "disk.img", "notes.txt"]
      DISK_BYTES = 11 << 20
      DRAG_STEPS = 12
      MONITOR_HEIGHT = 800
      QEMU_AXIS_MAX = 0x7FFF
      # The first file's icon, from Thunar's corner.
      FIRST_ICON = (239, 111)

      def window(matches):
          clients = json.loads(machine.succeed("as-user hyprctl clients -j"))
          return next((c for c in clients if matches(c)), None)

      def browser():
          return window(lambda c: c["class"].startswith("dev.rextile.b") and OUTBOX in c["title"])

      def thunar():
          return window(lambda c: c["class"] == "thunar")

      def fill_outbox():
          machine.succeed(
              f"rm -rf {OUTBOX} {INBOX}",
              f"as-user mkdir -p {OUTBOX}/photos {INBOX}",
              f"as-user sh -c 'echo hello > {OUTBOX}/notes.txt; echo sea > {OUTBOX}/photos/beach.txt'",
              f"as-user sh -c 'head -c {DISK_BYTES} /dev/urandom > {OUTBOX}/disk.img'",
          )

      # Runs `rex` for the server whose folder shows.
      on_server = ""

      def show(server, unit):
          """Opens the outbox in the browser, with Thunar beside it."""
          global on_server
          fill_outbox()
          on_server = f"as-user rex -S {server} --autostart=false"
          machine.succeed(f"{on_server} new files")
          options = json.dumps({"working_dir": OUTBOX})
          machine.succeed(f"{on_server} block new -s files {BROWSER} '{options}'")
          machine.wait_until_succeeds("as-user rextile ls | grep -q files", timeout=30 * SLOW)
          rextile("show files")
          wait_for(browser, "the browser", 60)

          machine.succeed(
              f"as-user systemd-run --user --unit={unit} -E WAYLAND_DISPLAY thunar {INBOX}"
          )
          wait_for(thunar, "Thunar", 60)
          # Neither tells when it has drawn its files.
          time.sleep(3 * SLOW)

      def empty_part(target):
          (x, y), (width, height) = target["at"], target["size"]
          return x + width * 2 // 3, y + height * 2 // 3

      def mouse(*events):
          assert machine.qmp_client
          # Typed as if all arguments were strings.
          machine.qmp_client.send("input-send-event", {"events": list(events)})  # ty: ignore[invalid-argument-type]

      def move(x, y):
          """Not with Hyprland's cursor.move: it leaves out an event that GTK waits for."""
          mouse(*(
              {"type": "abs", "data": {"axis": axis, "value": at * QEMU_AXIS_MAX // size}}
              for axis, at, size in [("x", x, MONITOR_WIDTH), ("y", y, MONITOR_HEIGHT)]
          ))

      def left_button(down):
          mouse({"type": "btn", "data": {"button": "left", "down": down}})

      def drag(start, end):
          move(*start)
          time.sleep(SLOW)
          left_button(down=True)
          for step in range(1, DRAG_STEPS + 1):
              move(*(a + (b - a) * step // DRAG_STEPS for a, b in zip(start, end)))
              time.sleep(0.2 * SLOW)
          time.sleep(SLOW)
          left_button(down=False)

      def row_of(name, source):
          """Where the browser lists a file, in pixels from its top."""
          if not IN_KITTY:
              return HEADER_HEIGHT + ROW_HEIGHT * ROWS.index(name) + ROW_HEIGHT // 2

          block = "block:" + source["class"].removeprefix("dev.rextile.b")
          lines = machine.succeed(f"{on_server} capture -b {block}").rstrip("\n").split("\n")
          line = next(i for i, line in enumerate(lines) if name in line)
          return (2 * line + 1) * source["size"][1] // (2 * len(lines))

      def drag_out(name):
          """Drags a file from the browser into Thunar."""
          source, target = browser(), thunar()
          assert source and target
          x, y = source["at"]
          drag((x + 80, y + row_of(name, source)), empty_part(target))

      def drag_in():
          """Drags Thunar's first file into the browser."""
          source, target = thunar(), browser()
          assert source and target
          (x, y), (right, down) = source["at"], FIRST_ICON
          drag((x + right, y + down), empty_part(target))

      def arrives(name, content, folder=INBOX):
          machine.wait_until_succeeds(
              f"test \"$(sha256sum < {folder}/{name})\" = '{content}'", timeout=20 * SLOW
          )

      def content(name):
          return machine.succeed(f"sha256sum < {OUTBOX}/{name}").strip()

      with subtest("a file of this machine is dragged into Thunar"):
          show("${base.rexSocket}", "inbox")
          notes = content("notes.txt")
          drag_out("notes.txt")
          arrives("notes.txt", notes)

      with subtest("a file is dragged from Thunar into this machine's folder"):
          machine.succeed(f"rm -f {OUTBOX}/notes.txt")
          time.sleep(SLOW)
          drag_in()
          arrives("notes.txt", notes, OUTBOX)
          # The browser copies, where Thunar moves.
          machine.succeed(f"test -e {INBOX}/notes.txt")

      with subtest("the browser shows another machine's files"):
          machine.succeed("as-user systemctl --user stop rextile inbox")
          while left := browser():
              address = left["address"]
              dispatch(f'hl.dsp.window.close({{ window = "address:{address}" }})')
              time.sleep(SLOW)
          machine.succeed("as-user systemd-run --user --unit=remote-server ${remoteServer}")
          machine.wait_until_succeeds("curl -s ${remoteUrl}", timeout=30 * SLOW)
          machine.succeed(
              "as-user systemd-run --user --unit=rextile-remote"
              " rextile --config ${remoteConfig} daemon"
          )
          show("${remoteUrl}", "inbox-remote")

      with subtest("a small file of another machine is dragged into Thunar"):
          notes = content("notes.txt")
          drag_out("notes.txt")
          arrives("notes.txt", notes)
          # Thunar got a copy.
          assert content("notes.txt") == notes

      with subtest("a file is dragged from Thunar to another machine"):
          machine.succeed(f"rm {OUTBOX}/notes.txt")
          time.sleep(SLOW)
          drag_in()
          arrives("notes.txt", notes, OUTBOX)
          machine.succeed(f"test -e {INBOX}/notes.txt")

      with subtest("a folder of another machine is dragged into Thunar"):
          beach = content("photos/beach.txt")
          drag_out("photos")
          arrives("photos/beach.txt", beach)
          assert content("photos/beach.txt") == beach

      with subtest("a big file is copied only when asked for"):
          disk = content("disk.img")
          copies = "find /tmp/rextile-open-* -type f -size +1M"
          drag_out("disk.img")
          time.sleep(3 * SLOW)
          machine.screenshot("too-big")
          machine.fail(f"test -e {INBOX}/disk.img")
          assert machine.execute(copies)[1] == ""

          if not IN_KITTY:
              source = browser()
              assert source
              address = source["address"]
              dispatch(f'hl.dsp.focus({{ window = "address:{address}" }})')
              machine.send_key("c")
              machine.wait_until_succeeds(f"{copies} -name disk.img | grep -q .", timeout=30 * SLOW)
              time.sleep(SLOW)
              drag_out("disk.img")
              arrives("disk.img", disk)
              assert content("disk.img") == disk
              machine.screenshot("dropped")
    '';
}
