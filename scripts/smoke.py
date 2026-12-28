#!/usr/bin/env python3
"""Offline walk-through. Starts a disposable ADE with the local fake CLI."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import time
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
VERSION = "2025-11-25"


def write_private(path, data):
    path.touch(mode=0o600)
    path.write_text(json.dumps(data), encoding="utf-8")


def connect(url, token, *, announce=True):
    # Use loopback directly, even when the host defines an HTTP proxy.
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    serial = 0

    def rpc(method, params):
        nonlocal serial
        serial += 1
        payload = {"jsonrpc": "2.0", "method": method, "params": params}
        if not method.startswith("notifications/"):
            payload["id"] = serial
        headers = {
            "Authorization": "Bearer " + token,
            "Accept": "application/json, text/event-stream",
            "Content-Type": "application/json",
            "MCP-Protocol-Version": VERSION,
        }
        request = urllib.request.Request(url, json.dumps(payload).encode(), headers)
        with opener.open(request, timeout=10) as response:
            assert response.headers.get("Mcp-Session-Id") is None
            if "id" in payload:
                reply = json.load(response)
                assert reply["id"] == serial and "result" in reply, reply.get("error")
                return reply["result"]

    def call(name, **args):
        result = rpc("tools/call", {"name": name, "arguments": args})
        assert not result.get("isError"), result["structuredContent"].get("error")
        return result["structuredContent"]

    info = rpc("initialize", {"protocolVersion": VERSION, "capabilities": {},
                              "clientInfo": {"name": "demo", "version": "1"}})
    assert info["protocolVersion"] == VERSION
    rpc("notifications/initialized", {})
    tools = rpc("tools/list", {})["tools"]
    names = {tool["name"] for tool in tools}
    # The shared helper also connects independent review and settings clients.
    assert "workspace_capabilities" in names
    if "turn_start" in names:
        assert {"session_open", "turn_read", "turn_cancel"} <= names
    elif "approval_respond" in names:
        assert {"approval_read", "approval_list", "turn_read"} <= names
    else:
        assert names == {"workspace_capabilities", "workspace_settings"}
    if announce:
        print("Connected:", ", ".join(t["name"] for t in tools))
    return call


def finish(call, sid, key):
    for _ in range(150):
        turn = call("turn_read", session_id=sid, request_id=key)
        if turn["status"] not in {"queued", "running", "cancelling"}:
            return turn
        time.sleep(0.1)
    raise TimeoutError("turn did not finish")


def run(call):
    sid = call("session_open", request_id="conversation", label="Session smoke test")["session_id"]
    for key, text in (("a", "first"), ("b", "second")):
        started = call("turn_start", session_id=sid, request_id=key, prompt=text)
        turn = finish(call, sid, key)
        assert turn["turn_id"] == started["turn_id"]
        assert turn["status"] == "succeeded", turn.get("error")
        print(f"Turn {key}: {turn['answer']}")
    assert turn["answer"] == "first -> second"
    assert call("session_open", request_id="conversation")["session_id"] == sid


def demo(call):
    for name, label, prompts in [
        ("unused", "Review workspace permissions", []),
        ("permissions", "Validate launcher access", ["denied"]),
        ("storage", "SQLite transaction review", ["demo-storage"]),
        ("stopped", "Investigate a slow turn", ["wait"]),
        ("read", "Audit CLI output handling", ["demo-output"]),
        ("review", "Prevent duplicate turn execution", ["demo-review", "demo-fix"]),
    ]:
        sid = call("session_open", request_id=name, label=label)["session_id"]
        for prompt in prompts:
            turn = call("turn_start", session_id=sid, request_id=prompt, prompt=prompt)
            if prompt == "wait":
                for _ in range(100):
                    if call("turn_read", session_id=sid, request_id=prompt)["status"] == "running":
                        break
                    time.sleep(0.05)
                call("turn_cancel", session_id=sid, turn_id=turn["turn_id"])
            result = finish(call, sid, prompt)
            expected = {"denied": "failed", "wait": "cancelled"}.get(prompt, "succeeded")
            assert result["status"] == expected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dashboard", type=Path, help="write an offline example to a new directory")
    args = parser.parse_args()
    binary = Path(os.getenv("CARGO_TARGET_DIR", ROOT / "target")) / "debug/budeul-ade"
    (ROOT / "target").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
        root = Path(tmp)
        for folder in ("repo", "data", "homes"):
            (root / folder).mkdir(mode=0o700)
        token = secrets.token_urlsafe(32)
        binding = {"workspace_id": "demo", "generation": 1}
        lease = root / "lease.json"
        write_private(lease, {**binding, "worker_epoch": 1, "expires_at": int(time.time()) + 300,
                              "token_sha256": hashlib.sha256(token.encode()).hexdigest()})
        config = root / "config.json"
        if args.dashboard:
            (root / "repo/src").mkdir()
            (root / "repo/tests").mkdir()
            (root / "repo/src/retry.rs").write_text(
                "pub fn submit(key: Key) -> Turn {\n"
                "    let turn = run(key);\n"
                "    turn\n"
                "}\n"
            )
        write_private(config, {
            **binding, "listen": "127.0.0.1:0", "workspace": str(root / "repo"),
            "state_dir": str(root / "data"), "runner_home": str(root / "homes"),
            "lease_file": str(lease), "claude_path": str(ROOT / "fixtures/claude.py"),
            "timeout_seconds": 20,
            **({"tools": "edit", "workspace_label":"budeul-ade", "evidence_files": ["src/retry.rs", "tests/retry.rs"],
                "test_commands": ["ade-test-unit"]} if args.dashboard else {}),
        })
        child = subprocess.Popen([binary, "serve", "--config", config], stdout=subprocess.PIPE,
                                 text=True)
        try:
            url = child.stdout.readline().strip().removeprefix("listening on ")
            assert url.startswith("http://127.0.0.1:")
            call = connect(url, token)
            run(call)
            if args.dashboard:
                demo(call)
                subprocess.run([binary, "dashboard", "--config", config, "--out",
                                args.dashboard.absolute()], check=True)
        finally:
            child.terminate()
            child.wait(timeout=10)


if __name__ == "__main__":
    main()
