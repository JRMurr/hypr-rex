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
| `hypr-rex menu` | Picks a session, tab or action in rofi |

## Config

`~/.config/hypr-rex/config.toml`, all optional:

```toml
server = "unix:///run/user/1000/rex/server.sock"  # or --server, or REX_SERVER
terminal = "ghostty"
# dmenu-style picker run through sh -c; the prompt is in $HYPR_REX_PROMPT.
menu = 'rofi -dmenu -i -p "$HYPR_REX_PROMPT"'
```

## Hyprland bindings

Hyprland 0.57 Lua config:

```lua
hl.bind("SUPER + R", hl.dsp.exec_cmd("hypr-rex menu"))
hl.bind("SUPER + grave", hl.dsp.exec_cmd("hypr-rex toggle"))
```

Keep `dwindle = { preserve_split = true }`, so splits keep the direction they open with.
