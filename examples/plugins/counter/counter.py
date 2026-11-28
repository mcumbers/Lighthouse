"""A Lighthouse plugin in plain Python (standard library only): a knob that counts.

Turning adds to the count, pressing (as a whole knob) resets it. It speaks the protocol
directly, as any language can: JSON-RPC 2.0, one message per line on stdin and stdout.
Logs go to stderr, which ends up in Lighthouse's log. See docs/plugins.md.

On macOS, change "python" to "python3" in plugin.json.
"""

import json
import sys

start = 0
counts = {}  # binding id -> count
names = {}  # binding id -> label


def send(message):
    message["jsonrpc"] = "2.0"
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()


def report(binding):
    n = counts.get(binding, start)
    send({
        "method": "feedback",
        "params": {"binding": binding, "value": max(0, min(100, n)), "text": str(n), "label": names[binding]},
    })


for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method, params = msg.get("method"), msg.get("params") or {}
    binding = params.get("binding")

    if method == "initialize":
        start = int(params["settings"].get("start", 0))
        send({"method": "status", "params": {"connected": True, "message": "Counting"}})
    elif method == "binding.added":
        names[binding] = params["settings"].get("name") or "Counter"
        report(binding)
    elif method == "binding.removed":
        counts.pop(binding, None)
        names.pop(binding, None)
    elif method == "turn":
        counts[binding] = counts.get(binding, start) + params["delta"]
        report(binding)
    elif method == "press":
        counts[binding] = start
        report(binding)

    if "id" in msg:  # a request: always answer (for "turn" the answer is the go-ahead)
        send({"id": msg["id"], "result": {}})
        if method == "shutdown":
            break

print("counter: stopped", file=sys.stderr)
