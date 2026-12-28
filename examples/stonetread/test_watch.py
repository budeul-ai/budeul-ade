#!/usr/bin/env python3
"""Two live MCP subscriptions, one replaced listener, no model credentials."""

import contextlib
import json
import os
import queue
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from urllib.parse import urlparse

from run import HERE, ROOT

sys.path.insert(0, str(ROOT / "scripts"))
from smoke import connect, finish

BINARY = Path(
    os.environ.get("ADE_TEST_BINARY", ROOT / "target/debug/budeul-ade")
).resolve()
HOST = Path(
    os.environ.get("ADE_TEST_CONTROLLER", HERE / "target/debug/ade-stonetread")
).resolve()
ENV = {
    k: os.environ[k]
    for k in ("HOME", "PATH", "LANG", "TMPDIR", "SHELL")
    if k in os.environ
}


def prepare(root):
    subprocess.run(
        [
            sys.executable,
            ROOT / "scripts/workspace.py",
            "local",
            root,
            ROOT / "fixtures/claude.py",
            "--ephemeral-port",
        ],
        env=ENV,
        check=True,
    )
    config = root / "config.json"
    cfg = json.loads(config.read_bytes())
    cfg.update(
        tools="edit",
        worker_features=["events", "sessions", "approval_status"],
        execution={"approval_seconds": 45},
    )
    config.write_text(json.dumps(cfg))
    assert not (root / "lease.json").exists() and not (root / "client.token").exists()


def access(root, operation, *args):
    return json.loads(
        subprocess.check_output(
            [BINARY, "access", operation, "--config", root / "config.json", *args],
            env=ENV,
            timeout=10,
        )
    )


def issue(root, name, role, path, until=None):
    tail = ["--until", str(until)] if until is not None else []
    result = access(
        root, "issue", "--client", name, "--role", role, "--token-out", path, *tail
    )
    assert result["role"] == role and result["version"] == 1
    assert result["expires_at"] == until and not path.stat().st_mode & 0o077


def provision(root):
    # Establish the binding only after the operator has finalized the policy.
    issue(root, "planner", "worker", root / "client.token")
    issue(root, "human", "reviewer", root / "review.token")


@contextlib.contextmanager
def serve(root, publish=True):
    with subprocess.Popen(
        [BINARY, "serve", "--config", root / "config.json"],
        env=ENV,
        stdout=subprocess.PIPE,
        text=True,
    ) as child:
        try:
            url = child.stdout.readline().strip().removeprefix("listening on ")
            assert url.startswith("http://127.0.0.1:")
            if publish:
                (root / "endpoint").write_text(url)
            yield connect(url, (root / "client.token").read_text().strip()), url
        finally:
            child.terminate()
            child.wait(timeout=8)


@contextlib.contextmanager
def observe(directory, roots):
    config = directory / "sources.json"
    config.write_text(
        json.dumps(
            [
                {
                    "name": root.name,
                    "token_file": str(root / "client.token"),
                    "endpoint_file": str(root / "endpoint"),
                }
                for root in roots
            ]
        )
    )
    with subprocess.Popen(
        [HOST, "--watch", config], stdout=subprocess.PIPE, text=True, env=ENV
    ) as process:
        lines = queue.Queue()

        def receive():
            for line in process.stdout:
                lines.put(line)
            lines.put(None)

        threading.Thread(target=receive, daemon=True).start()
        seen = []

        def wait(name, match, seconds=10):
            deadline = time.monotonic() + seconds
            while True:
                line = lines.get(timeout=max(0.01, deadline - time.monotonic()))
                assert line is not None, "monitor exited"
                assert not any(
                    s in line
                    for s in ("PRIVATE_INPUT", "review.txt", "private-message")
                )
                row = json.loads(line)
                seen.append(row)
                if (name is None or row["workspace"] == name) and match(row):
                    return row

        try:
            yield wait, seen
        finally:
            process.terminate()
            process.wait(timeout=8)


def states(record):
    return [event.get("state") for event in record["page"].get("events", [])]


def main():
    if not __debug__:
        raise SystemExit("Enable assertions")
    os.umask(0o077)
    with tempfile.TemporaryDirectory() as tmp, contextlib.ExitStack() as stack:
        base = Path(tmp).resolve()
        a, b = base / "a", base / "b"
        for workspace in [a, b]:
            prepare(workspace)
            provision(workspace)
        service_a = stack.enter_context(contextlib.ExitStack())
        first, _ = service_a.enter_context(serve(a))
        other, _ = stack.enter_context(serve(b))
        wait, seen = stack.enter_context(observe(base, [a, b]))
        connected = {
            wait(None, lambda r: r["event"] == "connected")["workspace"] for _ in [a, b]
        }
        assert connected == {"a", "b"}
        sid = first("session_open", request_id="a")["session_id"]
        tid = first(
            "turn_start",
            session_id=sid,
            request_id="write",
            options={"permission_mode": "manual"},
            prompt="write",
        )["turn_id"]
        wait("a", lambda r: r["page"].get("pending_approvals") == 1)
        assert not (a / "work/review.txt").exists()
        service_a.close()
        wait("a", lambda r: r["event"] == "disconnected")
        second = other("session_open", request_id="b")["session_id"]
        other("turn_start", session_id=second, request_id="b", prompt="private-message")
        wait("b", lambda r: "succeeded" in states(r))
        recovered, url = stack.enter_context(serve(a, publish=False))
        item = recovered("approval_list")["pending"][0]
        assert item["turn_id"] == tid
        reviewer = connect(url, (a / "review.token").read_text().strip())
        request = {
            "session_id": sid,
            "turn_id": tid,
            "approval_id": item["approval_id"],
        }
        review = reviewer("approval_read", **request)
        reviewer(
            "approval_respond",
            **request,
            review_id=review["review_id"],
            decision="deny",
        )
        assert finish(recovered, sid, "write")["answer"] == "denied"
        (a / "endpoint").write_text(url)
        replay = wait("a", lambda r: r["event"] == "connected")
        assert "deny" in states(replay) and "succeeded" in states(replay)
        assert replay["page"]["pending_approvals"] == 0
        # Inspect two chosen histories while retaining a third idle session.
        second_a = recovered("session_open", request_id="next")["session_id"]
        recovered(
            "turn_start",
            session_id=second_a,
            request_id="next",
            prompt="private-message",
        )
        assert finish(recovered, second_a, "next")["status"] == "succeeded"
        excluded = recovered("session_open", request_id="excluded")["session_id"]
        read_env = ENV | {
            "ADE_TOKEN_FILE": str(a / "client.token"),
            "ADE_PORT": str(urlparse(url).port),
        }
        for include in ["0", "1"]:
            page = json.loads(
                subprocess.check_output(
                    [HOST, "--history", sid, second_a],
                    env=read_env | {"ADE_INCLUDE_ANSWERS": include},
                    text=True,
                    timeout=12,
                )
            )
            assert [turn["session_id"] for turn in page["turns"]] == [second_a, sid]
            assert excluded not in str(page)
            assert [turn.get("answer") for turn in page["turns"]] == (
                ["private-message", "denied"] if include == "1" else [None, None]
            )
        print(
            "PASS StoneTread reads selected histories with and without verified answers"
        )
        ids = set()
        for record in seen:
            for item in record["page"].get("events", []):
                assert (
                    item["session_id"] == {"a": sid, "b": second}[record["workspace"]]
                )
                seq = item["turn_id"], item["seq"]
                assert seq not in ids
                ids.add(seq)
        assert not (a / "work/review.txt").exists()
        assert (a / "work/launches").read_text().splitlines() == ["launch", "launch"]
        assert (b / "work/launches").read_text().splitlines() == ["launch"]
        print(
            "PASS two StoneTread workspaces, approval notification, listener replacement, replay without duplicate or cross-workspace events"
        )


if __name__ == "__main__":
    main()
