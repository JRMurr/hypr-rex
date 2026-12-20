# Milestone 0 findings

Answers to the discovery spike, run on 2026-12-17 against a throwaway server (`dev rex`).
Probe commands below use `dev rex cli`; `scripts/probe-stream.py` drives the data stream.

## 1. Versions

| Component | Version |
| --- | --- |
| Rex (pinned, `flake.lock`) | `1.0.2-snapshot.3443`, commit `8d9af231`, API revision 52 |
| Rex (system server) | `1.0.2-snapshot.3317`, API revision 47 |
| Hyprland | 0.57.2, commit `11cbc6c5`, Lua config |
| Ghostty | 1.4.0 from nixpkgs (not installed on the dev machine) |

```console
$ dev rex cli api call server.version
{"rex_version":"1.0.2-snapshot.3443","platform":"linux_amd64","commit":"8d9af2311a2d6021b1bf2b2b8e1f8b2b0cff965d","built_at":"2026-12-17T23:28:33Z","dirty":false,"api_revision":52}
```

The server translates older revisions, so a client pinned at 52 can talk to a server at 52 or above;
the system server (47) is older and would need `api_min_revision` at or below 47.

## 2. Pinned schema

- `docs/schema/rex-api.json`: `rex api list --json`. Identical to `GET /api/help`.
- `docs/schema/rex-block-creators.json`: `block_creator.list`, the block methods and events.
- `docs/schema/rex-llms.txt`: `GET /llms.txt`, the server's own protocol guide for revision 52.

## 3. SDK

rexrs (vendored in rex-rune) is a typed control client generated from Rex's schema at API revision 41.
It has no data-stream code: only the `data.connect` ticket. rex-rune does the data handshake itself.

The protocol is small: JSON over one WebSocket, and a 17-byte binary handshake for data.
Decision: a minimal client of our own on `tokio-tungstenite` over `UnixStream`, with
hand-written types for the methods we call, checked against the pinned schema.

## 4. Terminal data stream

Captured in `docs/fixtures/stream/` (`stream.bin`, `frames.log`).

1. Control: `session.attach`, `session.own_block`, then `data.connect` with
   `data_ref_id: "terminal"`, `subprotocol: "rex.data.terminal.v1"` → `{ticket, expires_in_ms}`.
2. Data WebSocket `/api/data`, uncompressed. Client sends HELLO `0x01 + 16 ticket bytes`.
3. Server WELCOME, 32 bytes: `0x81`, 16-byte reconnect token, 3 zero bytes, `keep_ms` u32 LE
   (60000), channel nonce u64 LE.
4. Stream: a Ghostty snapshot (`GHOSTSNP` magic, 1731 bytes for an idle 80x24 shell), then
   `ESC _ rex1;<nonce>;{"type":"resize","cols":80,"rows":24,...} ESC \`, then raw PTY output.
   No `theme` message when the config sets no colors.
5. Resize: after `com.superlogical.terminal.resize {columns: 100, rows: 30}` the stream carries
   `{"type":"resize","cols":100,"rows":30,...}`. The method takes `columns`; the APC says `cols`.
6. Exit: `{"type":"child_exited","exit_code":0}` APC, then the server closes with
   code 4000, reason `block closed`.

Resume: RESUME `0x02 + token + u64 LE byte count` continues the stream and replays output
written while away (`typed-while-away` arrived after resume). Findings:

- The count includes the snapshot bytes. An exact count is accepted; one more gives REJECT `0x05`,
  one fewer or zero gives `0x03`.
- The old socket must really be gone. Python's `socket.close()` while a reader thread blocks on it
  leaves the kernel socket open; the server keeps writing into it, counts those bytes as sent,
  and refuses the resume with `0x03`. `shutdown()` first fixes it.
- A second HELLO for a block whose stream this client still holds is refused (`0x02`).

## 5. Block methods and events

| Need | API |
| --- | --- |
| Input | `com.superlogical.terminal.write {data}`; `input` for keys and pastes in one write |
| Resize | `com.superlogical.terminal.resize {columns, rows, cell_width_px?, cell_height_px?}`, applies at once for the owner |
| Size | `com.superlogical.terminal.size` → `{columns, rows, cell_*_px, owner, desired}` |
| VT capture | `com.superlogical.terminal.format {format: "vt"}` → `{content}` |
| Modes | `com.superlogical.terminal.modes` → `{screen, modes: [{name, number, ansi, set, default}]}` |
| Title | `com.superlogical.terminal.title` → `{title, owner: {pid, name}}` |
| Title changes | `block_event` named `title_changed`, payload `{title, owner?}` |

Ownership: `session.own_block` answers `{blocks: [{block_id, owner}]}` and emits
`block_owner_changed {block_id, owner, reason: "take"}`.

### Attach fidelity

A VT capture is not enough to restore a full-screen program. Under htop (`docs/fixtures/stream/format-vt-htop.json`,
`modes-htop.json`), `format vt` holds the alternate screen's cells and SGR colors only:
no `?1049h`, no mouse or cursor-key modes, no cursor position. `modes` reports
`screen: "alternate"` with `cursor_keys`, `keypad_keys`, `mouse_event_normal`, `mouse_format_sgr`
and `alt_screen_save_cursor_clear_enter` set. It does not cover Kitty keyboard flags, which fish sets (`ESC [=5u`).

Options for the pane bridge's first paint:

1. `modes` + `format vt`: emit mode sequences by hand, then the capture. Cursor position and
   Kitty keyboard flags stay unknown. Cheap.
2. Decode the stream's Ghostty snapshot with the `ghostty-vt` crate (0.8, libghostty-vt) and
   re-emit VT with its formatter, which writes modes, cursor, Kitty keyboard state, palette,
   scrolling region and charsets. Exact, but building it needs Zig 0.17 and Ghostty's source;
   rex-rune's `nix/package.nix` shows how. rex-rune already restores terminals this way.

Decision: option 2. A pane surface drawn with libghostty-vt (for example in gpui) is acceptable
instead of stock Ghostty, if that turns out simpler.

## 6. Split direction

`session.view` puts the tree at `windows[].layers[]` (kind `tiled`), as `layout`.
Each node has a normalized `rect: [x, y, w, h]`; a leaf has `block_id`, an inner node has
`split {split_id, direction, ratio, before, after}`.

- `horizontal`: side by side, `before` left, `after` right (`view-right.json`).
- `vertical`: stacked, `before` top, `after` bottom (`view-below.json`).
- `ratio` is the `before` side's share: `rex split --split left --ratio 30` gives 0.3,
  `rex split --split right --ratio 25` gives 0.75 (`view-deep.json`).

Fixtures in `docs/fixtures/`:

| File | Tree |
| --- | --- |
| `view-right.json` | `(h 0.5 A B)` |
| `view-below.json` | `(v 0.5 A B)` |
| `view-nested.json` | `(h 0.5 A (v 0.5 B C))` |
| `view-deep.json` | `(h 0.3 A (v 0.5 (h 0.75 B C) D))` |
| `view-tabs.json` | two windows: `(h 0.5 A B)` and `C` |

## 7. Hyprland dispatch

Run in a nested Hyprland 0.57.2 (`Hyprland -c minimal.lua` inside the session), with Ghostty 1.4.0.

0.57 configures in Lua, and `dispatch` takes a Lua dispatcher expression only:

```console
$ hyprctl dispatch togglespecialworkspace rexA
error: ... ')' expected near 'rexA'
 → Note: dispatch in lua is a shorthand for hl.dispatch(...), your syntax might need to be updated.
$ hyprctl dispatch 'hl.dsp.workspace.toggle_special("rexA")'
ok
```

Raw command socket (`$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/.socket.sock`), one
connection per request: `/dispatch <lua>` answers `ok`; `j/clients` answers JSON.
Event socket `.socket2.sock` sends `name>>args` lines.

| Need | Call | Verified result |
| --- | --- | --- |
| Spawn tagged window | `hl.dsp.exec_cmd("ghostty --class=dev.rextile.probe1 -e …")` | class `dev.rextile.probe1`; event `openwindow>>55e6de562440,1,dev.rextile.probe1,Ghostty` |
| Spawn into hidden workspace | `hl.dsp.exec_cmd(cmd, { workspace = "special:rexA silent" })` | window in `special:rexA`; workspace stays hidden; focus unchanged |
| Toggle special workspace | `hl.dsp.workspace.toggle_special("rexA")` | `activespecial>>special:rexA,WAYLAND-1`; again: `activespecial>>,WAYLAND-1` |
| Focus a window | `hl.dsp.focus({ window = "address:0x55e6de71e4c0" })` | focus moves |
| Direction of next split | `hl.dsp.layout("preselect u")` (`l`, `r`, `u`, `d`) on the focused window | see below |
| Split ratio | `hl.dsp.layout("splitratio 0.6 exact")` on the focused window | see below |

Window class: Ghostty sets the Wayland app id from `--class`, which must be a valid GTK
application id. `dev.rextile.b01a2870a-c00f-73cd-a0c4-547df66ec83b` is kept;
`dev.rextile.block:01a2870a` falls back to `com.mitchellh.ghostty`. So tag a window as
`dev.rextile.b<block uuid>`.

Preselect overrides dwindle's aspect-ratio choice. w1 and w2 were wide (1253x684), where dwindle
alone splits side by side:

```text
preselect u on w1 → w3 at [5,5] 1253x340, w1 at [5,351] 1253x338   (w3 above)
preselect l on w2 → w4 at [5,695] 624x684, w2 at [635,695] 623x684  (w4 left)
```

Ratio: dwindle's split ratio runs 0.1 to 1.9, with 1.0 an even split; the first child
(left or top, Rex's `before`) gets `ratio / 2`. With w4 left of w2:

```text
splitratio 0.3 exact → w4 184 px, w2 1063 px   (15%)
splitratio 0.6 exact → w4 373 px, w2 874 px    (30%)
splitratio 1.5 exact → w4 937 px, w2 310 px    (75%)
splitratio 0.3       → a delta, not a value
```

So Rex `ratio` r maps to `splitratio <2r> exact`, sent with a window of that split focused.

## 8. Focusing a window in a hidden special workspace

It reveals the workspace. With `special:rexA` hidden and `probe1` on workspace 1 focused:

```console
$ hyprctl dispatch 'hl.dsp.focus({ window = "address:0x55e6de71e4c0" })'
ok
$ hyprctl monitors -j | jq -c '.[] | {active: .activeWorkspace.name, special: .specialWorkspace.name}'
{"active":"1","special":"special:rexA"}
```

Events: `activewindow>>dev.rextile.probe2,sleep`, then `activespecial>>special:rexA,WAYLAND-1`.
Placement steps that focus an anchor window therefore show its workspace; hold them while the
workspace is hidden, as the plan says.
