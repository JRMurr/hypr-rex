# rextile

Rex terminal blocks as Ghostty windows tiled by Hyprland or sway, one workspace per Rex tab: a
special one on Hyprland, one of its own on sway. The daemon uses whichever runs.

## Commands

| Command | Does |
| --- | --- |
| `rextile daemon` | Keeps the windows in step with Rex; the other commands talk to it |
| `rextile ls [--json]` | Lists sessions and tabs |
| `rextile watch` | Prints what `ls --json` gives, now and at each change, a line each |
| `rextile events` | Prints each change, such as a tab coming to need you, a JSON line each |
| `rextile actions [--json]` | Lists what can be done, and to what, as `rextile` commands |
| `rextile show/hide/toggle <target>` | A session (its active tab), or a tab by ID |
| `rextile toggle` | Toggles the tab shown last, also after a reboot; fails if it is gone |
| `rextile new [label] [--host H]` | Creates a session with one shell, on host `H` if given, and shows it |
| `rextile new-tab <session>` | Opens a tab with one shell, and shows it |
| `rextile kill <session>` | Destroys a session |
| `rextile close-tab <tab>` | Closes a tab by ID, ending its programs |
| `rextile move-tab <tab> [--before <tab>] [--to <session>]` | Moves a tab by ID before another, by default to the end, or to another session on its server |
| `rextile rename <target> [label]` | Renames a session, or a tab by ID; without a label, back to Rex's own |
| `rextile split [left\|right\|up\|down]` | Opens a shell beside the focused pane, right by default |
| `rextile back` | Returns the focused pane to its tab, if its window was moved elsewhere, and shows the tab |
| `rextile undo-close` | Brings back the pane `rextile close` closed last, up to 5 minutes later |
| `rextile menu` | Picks a session or tab in rofi, or one of `rextile actions` |

A session is named by ID, label or `label @ host`; a label several share is refused.

## Config

`~/.config/rextile/config.toml`, all optional:

```toml
server = "unix:///run/user/1000/rex/server.sock"  # or --server, or REX_SERVER
terminal = "ghostty"  # or a path to it; other terminals don't work
# dmenu-style picker run through sh -c; the prompt is in $REXTILE_PROMPT.
menu = 'rofi -dmenu -i -p "$REXTILE_PROMPT"'
rex = "rex"  # forwards ports and copies files for `rex open`
# Run through sh -c at each event: its JSON on stdin, its name in $REXTILE_EVENT.
hook = '~/.local/bin/rextile-hook'
```

The daemon reads it when it starts, and `rextile menu` uses the running daemon's `menu`.

## Other hosts

The daemon also shows the sessions of every host in the server's `hosts.list` (`rex hosts add`),
named `label @ host`. `rextile new --host` and the menu create sessions on a host; new tabs go
to their session's host. A session whose blocks the server runs on one host (`rex new --host`)
is named with that host too, and its new tabs and splits run there. Endpoints take `rex -S` forms: a socket path, `https://`, `wss://` or a bare
`host[:port]` for TLS (a tailnet address), `http://` or `ws://` for plain TCP. When Rex or a host
goes away, its windows stay, titled `[disconnected]`, and come back with it; what is typed
meanwhile is dropped.

### `rex open`

A pane answers `rex open` (and `$BROWSER`) itself, opening with `xdg-open` on this machine. From
another host's pane it forwards a `localhost` link's port here first (another port if that one's
taken; the forward lasts until the daemon stops), forwards a sign-in's return port until the
program stops listening on it, and copies a file to a new folder in `/tmp` before opening the
copy. Other hosts can open only `http`, `https` and `mailto` links. A tab never shown in rextile
has no pane, so `rex open` there still needs the Rex app.

## Home-manager

`homeManagerModules.default` runs the daemon from `hyprland-session.target`, or the `target` you
set, and writes the config file:

```nix
services.rextile = {
  enable = true;
  terminal = pkgs.ghostty; # the default; any Ghostty build
  settings.server = "unix:///run/rex/server.sock";
  # target = "sway-session.target"; # on sway
};
```

## DankMaterialShell

`share/rextile/dms` in the package is a [DankMaterialShell](https://github.com/duxlabs-dev/dux-shell)
(2.1) bar widget: the shown tab, and counts of the tabs that need you (`!`), failed (`×`), are
working (`●`) or finished unseen (`✓`). Its popout lists every session, those that need you first;
click a row to show it, right-click to rename or close it, open a tab, or open a port its programs
listen on here (forwarded first from another host). Below the sessions it lists the daemon's
forwards, to open or stop, and the hosts, to add or remove. With its home-manager module:

```nix
programs.dank-material-shell = {
  plugins.rextile.src = "${config.services.rextile.package}/share/rextile/dms";
  managePluginSettings = true; # enables it
  # Optional: a folder of <app>.png, such as claude-code.png. Without one, a generic icon.
  plugins.rextile.settings.icons = "/path/to/icons";
  # And in a bar of settings.barConfigs:
  #   leftWidgets = [ { id = "rextile"; } ];
  #   hoverPopouts = true; # open the popout on hover, not only on a click
};
```

`dms ipc call widget toggle rextile` opens or closes the popout, to bind to a key. To pick a tab
when the last one is gone, bind `rextile toggle || dms ipc call widget toggle rextile`.

It also adds a launcher mode: type `rx` in DMS's launcher, or bind
`dms ipc call spotlight openQuery "rx "`. It lists `rextile actions`, tabs to show first; words
filter, and text after a `:` is the input, as in `rx new session : notes` or
`rx add host : studio studio.tail1234.ts.net`. What ends programs asks first: Enter again.

## Other bars and shells

[docs/ipc.md](docs/ipc.md) describes the state, the actions and the events in full.

`rextile watch` prints a JSON line at each change. Its `overview` is ready to draw:

| Field | Holds |
| --- | --- |
| `current` | The shown tab: `session`, `tab`, `target`; or null |
| `counts` | Tabs per level: `needs_user`, `error`, `working`, `done` |
| `rows` | The list: `kind` (`host`, `session`, `tab`), `name`, `host`, `target`, `shown`, `away`, `notice`, `app`, `message` |

A `notice` has a `text` and a `level` to colour it by: one of the above, or `quiet`. Clicking a row
runs `rextile show <target>`; headers have none. `away` rows are on a disconnected server. `app` is
the program reporting, such as `claude-code`, and `message` what it says it is doing.

## Layout on Hyprland

The daemon loads a Lua layout into Hyprland (0.57, Lua config) and gives it each tab's split
tree; windows go where Rex puts their blocks. Changes made in Hyprland go to Rex, which sends the
new tree back:

| In Hyprland | In Rex |
| --- | --- |
| `hl.dsp.layout("resize <l\|r\|u\|d> [share]")` | grows the focused pane toward that side |
| `hl.dsp.layout("swap <side>")`, or Hyprland's own swap | swaps it with the neighbour on that side |
| `hl.dsp.layout("move <side>")` | moves it beside that neighbour |
| `rextile.drag_start()` / `rextile.drag_end()` | drags the border nearest the cursor |

Hyprland's own resize and move do nothing in a Rex tab: Lua layouts don't see them.

## Hyprland bindings

`share/rextile/binds.lua` in the package lets your usual keys act on Rex when a Rex pane has
focus, and as before elsewhere. Hyprland 0.57 Lua config:

```lua
local rex = dofile("${rextile}/share/rextile/binds.lua")

hl.bind("SUPER + RETURN", rex.either(rex.split("right"), hl.dsp.exec_cmd("kitty")))
hl.bind("SUPER + SHIFT + RETURN", rex.either(rex.split("down"), hl.dsp.exec_cmd("kitty")))
hl.bind("SUPER + SHIFT + Q", rex.either(rex.close(), hl.dsp.window.close()))
hl.bind("SUPER + SHIFT + B", rex.back())
hl.bind("SUPER + SHIFT + Z", rex.undo_close())
hl.bind("SUPER + R", hl.dsp.exec_cmd("rextile menu"))
hl.bind("SUPER + grave", hl.dsp.exec_cmd("rextile toggle"))

for key, side in pairs({ left = "l", right = "r", up = "u", down = "d" }) do
    hl.bind("SUPER + SHIFT + " .. key, rex.either(rex.move(side), hl.dsp.window.move({ direction = side })))
end
hl.bind("SUPER + mouse:273", rex.drag_start)
hl.bind("SUPER + mouse:273", rex.drag_end, { release = true })
```

In a Rex tab, `SUPER + RETURN` opens a shell beside the focused pane, `SUPER + SHIFT + Q` closes its
block, and `SUPER + SHIFT + arrows` and the right-button drag rearrange Rex's splits. The close
works on a pane moved to another workspace too: use `SUPER + SHIFT + B` to return it to its tab, or
`SUPER + SHIFT + Z` to bring back a closed one.

## Layout on sway

Tried with sway 1.12. The daemon nests and sizes a tab's containers as Rex splits it. Your own
`resize`, `move`, `swap` and `layout toggle split` binds, and dragging a border, change Rex's
splits too. A few limits:

- Sway makes no pane smaller than 100x60 px by command, so narrower Rex splits show wider.
- Tabbed and stacked containers stay in sway: Rex has none. The next change in Rex undoes them.
- `swaymsg swap` from a script, not a bind, goes unseen if both panes have the same size.

## Sway bindings

Sway's config can't tell what has focus. `rex-or <rextile arguments> -- <sway command>` runs the
first when a Rex pane has focus, and the second elsewhere:

```
bindsym $mod+Return exec rex-or split right -- exec foot
bindsym $mod+Shift+Return exec rex-or split down -- exec foot
bindsym $mod+Shift+q exec rex-or close -- kill
bindsym $mod+Shift+b exec rextile back
bindsym $mod+Shift+z exec rextile undo-close
bindsym $mod+r exec rextile menu
bindsym $mod+grave exec rextile toggle
```

## Development

`dev nest` builds rextile, then runs a nested Hyprland with the daemon in the foreground, isolated
from your session (own runtime dir, D-Bus and PID namespace). It starts a throwaway Rex server unless
`dev rex` is running. Ctrl-C, or closing the nest, ends all of it. Binds use ALT; see
`nix/nested/hyprland.lua`.

```sh
dev nest
dev nest run target/debug/rextile new scratch    # any command, in the nest
dev rex cli ls                                    # rex, against the throwaway server
```
