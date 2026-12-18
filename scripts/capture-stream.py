"""Record the start of a block's terminal stream (snapshot and what follows) to a file.

usage: capture-stream.py SOCKET SESSION_ID BLOCK_ID OUT_FILE [SECONDS]

Does not claim the block, so its size stays as it is.
"""

import base64
import json
import sys
import time

from websockets.sync.client import unix_connect

TERMINAL_PROTOCOL = "rex.data.terminal.v1"
HELLO = 0x01
WELCOME = 0x81

sock, session_id, block_id, out = sys.argv[1:5]
seconds = float(sys.argv[5]) if len(sys.argv) > 5 else 1.0

control = unix_connect(sock, uri="ws://localhost/api/control", subprotocols=["rex.control.v1"])
control.send(json.dumps({"type": "hello", "api_revision": 52}))
control.recv()


def call(rid, method, payload):
    control.send(json.dumps({"type": "request", "id": rid, "method": method, "payload": payload}))
    while True:
        msg = json.loads(control.recv())
        if msg.get("id") == rid:
            return msg["payload"]


call("1", "session.attach", {"session_id": session_id})
ticket = call("2", "data.connect", {
    "session_id": session_id, "block_id": block_id,
    "data_ref_id": "terminal", "subprotocol": TERMINAL_PROTOCOL,
})["ticket"]

data = unix_connect(sock, uri="ws://localhost/api/data", subprotocols=[TERMINAL_PROTOCOL], compression=None)
data.send(bytes([HELLO]) + base64.urlsafe_b64decode(ticket + "=="))
welcome = data.recv()
assert welcome[0] == WELCOME, welcome

stream = b""
deadline = time.monotonic() + seconds
while (left := deadline - time.monotonic()) > 0:
    try:
        stream += data.recv(timeout=left)
    except TimeoutError:
        break

with open(out, "wb") as f:
    f.write(stream)
# The nonce marks Rex's own APC messages in the stream; tests need it to parse them.
print(int.from_bytes(welcome[24:32], "little"))
