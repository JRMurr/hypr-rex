# hypr-rex

Rex terminal blocks as Ghostty windows tiled by Hyprland, one special workspace per Rex tab.

## Commands

| Command | Does |
| --- | --- |
| `hypr-rex daemon` | Keeps the windows in step with Rex; the other commands talk to it |
| `hypr-rex ls [--json]` | Lists sessions and tabs |
| `hypr-rex show/hide/toggle <target>` | A session by label or ID (its active tab), or a tab by ID |
| `hypr-rex toggle` | Toggles the tab shown last |
| `hypr-rex new [label]` | Creates a session with one shell, and shows it |
| `hypr-rex new-tab <session>` | Opens a tab with one shell, and shows it |
| `hypr-rex kill <session>` | Destroys a session |
| `hypr-rex split [left\|right\|up\|down]` | Opens a shell beside the focused pane, right by default |
| `hypr-rex menu` | Picks a session, tab or action in rofi |

## Config

`~/.config/hypr-rex/config.toml`, all optional:

```toml
server = "unix:///run/user/1000/rex/server.sock"  # or --server, or REX_SERVER
terminal = "ghostty"
# dmenu-style picker run through sh -c; the prompt is in $HYPR_REX_PROMPT.
menu = 'rofi -dmenu -i -p "$HYPR_REX_PROMPT"'
```

## Home-manager

`homeManagerModules.default` runs the daemon from `hyprland-session.target` and writes the config
file:

```nix
services.hypr-rex = {
  enable = true;
  terminal = pkgs.ghostty; # the default; any Ghostty build
  settings.server = "unix:///run/rex/server.sock";
};
```

## Layout

The daemon loads a Lua layout into Hyprland (0.57, Lua config) and gives it each tab's split
tree; windows go where Rex puts their blocks. Changes made in Hyprland go to Rex, which sends the
new tree back:

| In Hyprland | In Rex |
| --- | --- |
| `hl.dsp.layout("resize <l\|r\|u\|d> [share]")` | grows the focused pane toward that side |
| `hl.dsp.layout("swap <side>")`, or Hyprland's own swap | swaps it with the neighbour on that side |
| `hl.dsp.layout("move <side>")` | moves it beside that neighbour |
| `hyprrex.drag_start()` / `hyprrex.drag_end()` | drags the border nearest the cursor |

Hyprland's own resize and move do nothing in a Rex tab: Lua layouts don't see them.

## Hyprland bindings

`share/hypr-rex/binds.lua` in the package lets your usual keys act on Rex when a Rex pane has
focus, and as before elsewhere. Hyprland 0.57 Lua config:

```lua
local rex = dofile("${hypr-rex}/share/hypr-rex/binds.lua")

hl.bind("SUPER + RETURN", rex.either(rex.split("right"), hl.dsp.exec_cmd("kitty")))
hl.bind("SUPER + SHIFT + RETURN", rex.either(rex.split("down"), hl.dsp.exec_cmd("kitty")))
hl.bind("SUPER + SHIFT + Q", rex.either(rex.close(), hl.dsp.window.close()))
hl.bind("SUPER + R", hl.dsp.exec_cmd("hypr-rex menu"))
hl.bind("SUPER + grave", hl.dsp.exec_cmd("hypr-rex toggle"))

for key, side in pairs({ left = "l", right = "r", up = "u", down = "d" }) do
    hl.bind("SUPER + SHIFT + " .. key, rex.either(rex.move(side), hl.dsp.window.move({ direction = side })))
end
hl.bind("SUPER + mouse:273", rex.drag_start)
hl.bind("SUPER + mouse:273", rex.drag_end, { release = true })
```

In a Rex tab, `SUPER + RETURN` opens a shell beside the focused pane, `SUPER + SHIFT + Q` closes its
block, and `SUPER + SHIFT + arrows` and the right-button drag rearrange Rex's splits.

## Development

`dev nest` builds hypr-rex, then runs a nested Hyprland with the daemon in the foreground, isolated
from your session (own runtime dir, D-Bus and PID namespace). It starts a throwaway Rex server unless
`dev rex` is running. Ctrl-C, or closing the nest, ends all of it. Binds use ALT; see
`nix/nested/hyprland.lua`.

```sh
dev nest
dev nest run target/debug/hypr-rex new scratch    # any command, in the nest
dev rex cli ls                                    # rex, against the throwaway server
```
