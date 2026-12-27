#!/usr/bin/env python3
"""Offline StoneTread user-interruption test. All answers concern disposable files."""

import contextlib
import hashlib
import json
import os
import secrets
import subprocess
import sys
import tempfile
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


@contextlib.contextmanager
def serve(root):
    child = subprocess.Popen(
        [BINARY, "serve", "--config", root / "config.json"],
        env=ENV,
        stdout=subprocess.PIPE,
        text=True,
    )
    try:
        url = child.stdout.readline().strip().removeprefix("listening on ")
        endpoint = urlparse(url)
        assert endpoint.hostname == "127.0.0.1" and endpoint.port
        yield (
            connect(url, (root / "client.token").read_text().strip()),
            dict(
                ENV,
                ADE_PORT=str(endpoint.port),
                ADE_TOKEN_FILE=str(root / "review.token"),
            ),
        )
    finally:
        child.terminate()
        child.wait(timeout=10)


@contextlib.contextmanager
def question(env):
    with subprocess.Popen(
        [HOST, "--review"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        env=env,
    ) as child:
        try:
            line = child.stdout.readline()
            assert line, "missing StoneTread question"
            view = json.loads(line)
            assert view["event"] == "approval_required"
            yield child, view
        finally:
            if child.poll() is None:
                child.terminate()
                child.wait(timeout=10)


def status(env, view):
    result = subprocess.run(
        [HOST, "--review-status"],
        input=json.dumps(view) + "\n",
        env=env,
        capture_output=True,
        text=True,
        check=True,
        timeout=12,
    )
    state = json.loads(result.stdout)
    assert "diff" not in state and "target" not in state
    assert state["review_id"] == view["review_id"]
    return state["state"]


def test(root, action):
    subprocess.run(
        [
            sys.executable,
            ROOT / "scripts/workspace.py",
            "init",
            root,
            ROOT / "fixtures/claude.py",
            "--ephemeral-port",
        ],
        env=ENV,
        check=True,
    )
    path = root / "config.json"
    cfg = json.loads(path.read_bytes())
    secret = secrets.token_hex(32)
    (root / "review.token").write_text(
        (root / "client.token").read_text().strip() + "." + secret
    )
    cfg.update(
        tools="edit",
        execution={
            "require_approval": True,
            "approval_seconds": 3 if action == "expire" else 45,
            "approval_sha256": hashlib.sha256(secret.encode()).hexdigest(),
        },
    )
    path.write_text(json.dumps(cfg))
    target = root / "work/review.txt"
    with serve(root) as (c, env):
        sid = c("session_open", request_id="s")["session_id"]
        tid = c("turn_start", session_id=sid, request_id="t", prompt="write")["turn_id"]
        with question(env) as (first, view):
            assert view["can_allow"] and view["turn_id"] == tid
            assert "+PRIVATE_INPUT" in view["diff"] and not target.exists()
            assert status(env, view) == "pending"
            if action == "expire":
                assert first.wait(timeout=8) != 0
                assert status(env, view) == "expired" and not target.exists()
                print("PASS timeout left no edit")
                return
            # A reply for another proposal must leave this one open.
            first.communicate(
                json.dumps({"review_id": "0" * 64, "decision": "allow"}) + "\n",
                timeout=8,
            )
            assert first.returncode and status(env, view) == "pending"
    with serve(root) as (c, env):
        with question(env) as (second, recovered):
            assert recovered == view and not target.exists()
            answer = json.dumps({"review_id": view["review_id"], "decision": action})
            response, _ = second.communicate(answer + "\n", timeout=12)
            assert second.returncode == 0 and json.loads(response)["state"] == action
        assert finish(c, sid, "t")["answer"] == (
            "approved" if action == "allow" else "denied"
        )
        assert target.exists() == (action == "allow")
    with serve(root) as (_, env):
        assert status(env, view) == action
        assert (root / "work/launches").read_text().splitlines() == ["launch"]
        print("PASS StoneTread interruption, reconnect, one decision, recovery", action)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Enable assertions")
    os.umask(0o077)
    for action in ("allow", "deny", "expire"):
        with tempfile.TemporaryDirectory() as tmp:
            test(Path(tmp).resolve() / "proj", action)
