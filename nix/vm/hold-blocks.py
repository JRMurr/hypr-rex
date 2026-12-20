"""Another Rex client for the VM test: takes every block of a session and stays connected.

usage: hold-blocks.py SOCKET SESSION_ID ID_FILE

Writes its client ID to ID_FILE once it owns the blocks.
"""

import json
import sys
import time

from websockets.sync.client import unix_connect

API_REVISION = 52

sock, session_id, id_file = sys.argv[1:4]

ws = unix_connect(sock, uri="ws://localhost/api/control", subprotocols=["rex.control.v1"])
ws.send(json.dumps({
    "type": "hello",
    "api_revision": API_REVISION,
    "client": {"kind": "other", "name": "holder"},
}))
ws.recv()


def call(method, payload):
    ws.send(json.dumps({"type": "request", "id": method, "method": method, "payload": payload}))
    while True:
        message = json.loads(ws.recv())
        if message.get("id") == method:
            return message["payload"]


call("session.attach", {"session_id": session_id})
owned = call("session.own_block", {"session_id": session_id})
with open(id_file, "w") as out:
    out.write(owned["blocks"][0]["owner"])

while True:
    time.sleep(60)
