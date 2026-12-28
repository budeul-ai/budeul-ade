#!/usr/bin/env python3
"""A new StoneTread process for every call. Only the test oracle sees host files."""

import hashlib
import json
import os
import subprocess
import tempfile
import time
from pathlib import Path
from urllib.parse import urlparse

from test_human import question
from test_watch import ENV, HOST, prepare, provision, serve


def invoke(url, root, mode, payload=None, reject=False):
    env = dict(
        ENV, ADE_PORT=str(urlparse(url).port), ADE_TOKEN_FILE=str(root / "client.token")
    )
    result = subprocess.run(
        [HOST, "--" + mode],
        check=False,
        env=env,
        input=json.dumps(payload),
        text=True,
        capture_output=True,
        timeout=30,
    )
    if reject:
        assert (
            result.returncode and "assignment or worker role changed" in result.stderr
        )
        return None
    assert result.returncode == 0, result.stderr
    return json.loads(result.stdout)


def collect(url, root, identity):
    until = time.monotonic() + 45
    while time.monotonic() < until:
        row = invoke(url, root, "collect", identity)
        if row.get("phase") or row["status"] not in ("running", "queued", "cancelling"):
            return row
        time.sleep(0.1)
    raise TimeoutError("no approval or terminal result")


def exercise(directory):
    root = directory / "assignment"
    prepare(root)
    config = root / "config.json"
    cfg = json.loads(config.read_text())
    cfg.update(
        evidence_files=["review.txt"],
        mcp_artifacts=["turn_receipt", "patch"],
        execution={"require_approval": True, "approval_seconds": 90},
        timeout_seconds=120,
    )
    config.write_text(json.dumps(cfg))
    provision(root)
    file = root / "work/review.txt"
    file.write_text("before\n")
    with serve(root) as (_, url):
        caps = invoke(url, root, "status")
        assert caps["coding_agent"]["id"] == "claude_code"
        assert caps["execution_slot"]["state"] == "idle"
        assert "execution" not in caps and caps["caller"]["role"] == "worker"
        assignment = caps["assignment_id"]
        payload = {
            "assignment_id": assignment,
            "session_request_id": "session-1",
            "request_id": "edit-1",
            "prompt": "review-edit",
        }
        invoke(url, root, "submit", dict(payload, assignment_id="other"), reject=True)
        first = invoke(url, root, "submit", payload)
        sid = first["session_id"]
        tid = first["turn_id"]
        key = {
            "assignment_id": assignment,
            "session_id": sid,
            "request_id": payload["request_id"],
        }
        waiting = collect(url, root, key)
        assert waiting.get("phase") == "waiting_for_approval", (
            waiting["status"],
            waiting.get("error"),
        )
        assert file.read_text() == "before\n"
    # Leave the independent supervisor blocked on its original decision.
    with serve(root) as (_, url):
        current = invoke(url, root, "status")
        assert current["assignment_id"] == assignment
        assert current["workspace_events"]["pending_approvals"] == 1
        assert current["execution_slot"]["turn_id"] == tid
        assert current["execution_slot"]["phase"] == "waiting_for_approval"
        replay = invoke(url, root, "submit", payload)
        assert (replay["session_id"], replay["turn_id"]) == (sid, tid)
        reviewer = dict(
            ENV,
            ADE_PORT=str(urlparse(url).port),
            ADE_TOKEN_FILE=str(root / "review.token"),
            ADE_REVIEW_TURN=tid,
        )
        with question(reviewer) as (process, view):
            assert view["can_allow"] and view["target"] == "review.txt"
            assert view["approval_id"] == waiting["approval"]["approval_id"]
            assert view["diff"].splitlines() == [
                "--- a/review.txt",
                "+++ b/review.txt",
                "@@ -1 +1 @@",
                "-before",
                "+after",
            ]
            response, _ = process.communicate(
                json.dumps({"review_id": view["review_id"], "decision": "allow"})
                + "\n",
                timeout=12,
            )
            assert process.returncode == 0 and json.loads(response)["state"] == "allow"
        result = collect(url, root, key)
        assert result["status"] == "succeeded", result.get("error")
        assert result["answer"].strip() == "approved" and result["turn_id"] == tid
        patch = result["evidence"]["patch"]
        receipt = json.loads(result["evidence"]["turn_receipt"])
        assert (
            receipt["artifacts"][0]["sha256"]
            == hashlib.sha256(patch.encode()).hexdigest()
        )
        clean = directory / "clean"
        clean.mkdir()
        (clean / "review.txt").write_text("before\n")
        for args in (["--check"], []):
            subprocess.run(
                ["git", "apply", "--no-index", *args, "-"],
                input=patch,
                text=True,
                cwd=clean,
                env=dict(ENV, GIT_CEILING_DIRECTORIES=str(directory)),
                check=True,
            )
        assert file.read_bytes() == (clean / "review.txt").read_bytes() == b"after\n"
    with serve(root) as (_, url):
        assert collect(url, root, key) == result
        follow = dict(key, request_id="recall-2")
        second = invoke(
            url, root, "submit", dict(follow, prompt="recall", read_only=True)
        )
        again = collect(url, root, follow)
        assert second["turn_id"] != tid and again["status"] == "succeeded", again.get(
            "error"
        )
        assert again["answer"].strip() == "review-edit -> recall"
        assert again["execution"]["options"]["read_only"]
        assert invoke(url, root, "status")["execution_slot"] == {"state": "idle"}
    assert (root / "work/launches").read_text().splitlines() == ["launch", "launch"]
    print(
        "PASS StoneTread headless submission, two reconnects, one approved edit, patch replay and recall"
    )


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Enable assertions")
    os.umask(0o077)
    with tempfile.TemporaryDirectory() as tmp:
        exercise(Path(tmp).resolve())
