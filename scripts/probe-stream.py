"""Milestone 0 probe: record one terminal data stream and its control traffic.

usage: probe-stream.py SOCKET SESSION_ID BLOCK_ID OUT_DIR

Attaches, opens the terminal stream, types a command, resizes, drops the data
connection and resumes it. Writes the raw stream bytes and a frame log to OUT_DIR.
"""

import base64
import socket
import json
import struct
import sys
import time
from pathlib import Path

from websockets.exceptions import ConnectionClosed
from websockets.sync.client import unix_connect

CONTROL_PROTOCOL = "rex.control.v1"
TERMINAL_PROTOCOL = "rex.data.terminal.v1"
API_REVISION = 52

HELLO = 0x01
RESUME = 0x02
WELCOME = 0x81
REJECT = 0x82
WELCOME_LEN = 32

sock, session_id, block_id, out = sys.argv[1:5]
out = Path(out)
out.mkdir(parents=True, exist_ok=True)
log = (out / "frames.log").open("w")


def note(line):
    log.write(line + "\n")
    print(line)


class Control:
    def __init__(self):
        self.ws = unix_connect(sock, uri="ws://localhost/api/control", subprotocols=[CONTROL_PROTOCOL])
        self.next_id = 0
        hello = {"type": "hello", "api_revision": API_REVISION, "client": {"kind": "other", "name": "hypr-rex-probe"}}
        self.ws.send(json.dumps(hello))
        welcome = json.loads(self.ws.recv())
        welcome["client"]["reconnect_token"] = "<redacted>"
        note(f"control welcome: {json.dumps(welcome)}")

    def call(self, method, payload):
        self.next_id += 1
        rid = str(self.next_id)
        self.ws.send(json.dumps({"type": "request", "id": rid, "method": method, "payload": payload}))
        while True:
            msg = json.loads(self.ws.recv())
            if msg["type"] == "event":
                note(f"event seq={msg['seq']}: {json.dumps(msg['payload'])[:300]}")
                continue
            if msg.get("id") == rid:
                return msg


def block_call(control, method, args):
    payload = {"session_id": session_id, "block_id": block_id, "args": args}
    return control.call(f"com.superlogical.terminal.{method}", payload)


def open_data(first_message):
    ws = unix_connect(sock, uri="ws://localhost/api/data", subprotocols=[TERMINAL_PROTOCOL], compression=None)
    ws.send(first_message)
    reply = ws.recv()
    if reply[0] == REJECT:
        note(f"data REJECT reason=0x{reply[1]:02x}")
        sys.exit(1)

    assert reply[0] == WELCOME and len(reply) == WELCOME_LEN, reply
    token = reply[1:17]
    keep_ms = struct.unpack_from("<I", reply, 20)[0]
    nonce = struct.unpack_from("<Q", reply, 24)[0]
    note(f"data WELCOME len={len(reply)} pad={reply[17:20].hex()} keep_ms={keep_ms} nonce={nonce}")
    return ws, token, nonce


def drain(ws, seconds, sink):
    deadline = time.monotonic() + seconds
    while (left := deadline - time.monotonic()) > 0:
        try:
            frame = ws.recv(timeout=left)
        except TimeoutError:
            return
        except ConnectionClosed as exc:
            note(f"data closed: code={exc.rcvd.code} reason={exc.rcvd.reason!r}")
            return
        note(f"data frame {len(frame)} bytes, head={frame[:48]!r}")
        sink.append(frame)


control = Control()
attach = control.call("session.attach", {"session_id": session_id})
note(f"attach: seq={attach['seq']} revision={attach['payload'].get('revision') if 'payload' in attach else attach}")
note(f"own_block: {json.dumps(control.call('session.own_block', {'session_id': session_id, 'block_id': block_id}))}")
note(f"modes: {json.dumps(block_call(control, 'modes', {}))[:600]}")
note(f"title: {json.dumps(block_call(control, 'title', {}))}")
note(f"size: {json.dumps(block_call(control, 'size', {}))}")

ticket = control.call("data.connect", {"session_id": session_id, "block_id": block_id, "data_ref_id": "terminal", "subprotocol": TERMINAL_PROTOCOL})
note(f"data.connect keys: {sorted(ticket['payload'])}")
raw_ticket = base64.urlsafe_b64decode(ticket["payload"]["ticket"] + "==")
assert len(raw_ticket) == 16

frames = []
ws, token, nonce = open_data(bytes([HELLO]) + raw_ticket)
drain(ws, 1.0, frames)
note("--- write 'printf hello-probe' ---")
note(f"write: {json.dumps(block_call(control, 'write', {'data': 'printf hello-probe; echo\n'}))}")
drain(ws, 1.0, frames)
note("--- resize 100x30 ---")
note(f"resize: {json.dumps(block_call(control, 'resize', {'columns': 100, 'rows': 30}))}")
drain(ws, 1.0, frames)

note("--- drop data connection without close frame, type while away, resume ---")
drain(ws, 0.5, frames)
received = sum(len(f) for f in frames)
note(f"received before drop: {received}")
# shutdown, not just close: the library's reader thread keeps a closed fd's socket alive,
# so the server would keep writing into it and refuse the resume (0x03).
ws.socket.shutdown(socket.SHUT_RDWR)
ws.socket.close()
block_call(control, "write", {"data": "echo typed-while-away\n"})
time.sleep(0.5)
ws, token, _ = open_data(bytes([RESUME]) + token + struct.pack("<Q", received))
drain(ws, 1.0, frames)

note("--- vt capture ---")
vt = block_call(control, "format", {"format": "vt"})
(out / "format-vt.json").write_text(json.dumps(vt, indent=2))
note(f"format vt keys: {sorted(vt.get('payload', vt))}")

note("--- exit the shell ---")
block_call(control, "write", {"data": "exit\n"})
drain(ws, 3.0, frames)

(out / "stream.bin").write_bytes(b"".join(frames))
note(f"total stream bytes: {sum(len(f) for f in frames)}")
