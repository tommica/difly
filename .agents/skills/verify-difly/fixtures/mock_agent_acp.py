#!/usr/bin/env python3
"""Minimal ACP stdio mock for manual drawer smoke tests. Denies write permissions."""
import json
import sys


def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()


def read():
    line = sys.stdin.readline()
    if not line:
        return None
    return json.loads(line)


session_id = "sess_verify_fixture"
while True:
    frame = read()
    if frame is None:
        break
    method = frame.get("method")
    req_id = frame.get("id")

    if method == "initialize" and req_id is not None:
        send(
            {
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {"protocolVersion": 1, "agentInfo": {"name": "verify-mock"}},
            }
        )
        continue

    if method == "session/new" and req_id is not None:
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": session_id}})
        continue

    if method == "session/prompt" and req_id is not None:
        send(
            {
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": "mock acp agent: hello\n"},
                    },
                },
            }
        )
        send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
        continue

    if method == "session/cancel":
        continue

    if req_id is not None:
        send(
            {
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {"code": -32601, "message": f"unexpected {method}"},
            }
        )