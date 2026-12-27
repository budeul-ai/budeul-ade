#!/usr/bin/env python3
"""Measure 50 sessions x 20 synthetic turns and concurrent MCP requests.

Run cargo build --release --locked --features query-metrics first. For
comparison the workload includes a full refresh before each timed operation.
"""

import argparse
import hashlib
import json
import os
import secrets
import select
import sqlite3
import subprocess
import sys
import tempfile
import time
import uuid
from pathlib import Path

from smoke import connect

root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument(
    "--samples", type=int, default=20, choices=range(1, 201), metavar="N"
)
args = parser.parse_args()
request = {"name": "state", "arguments": {}}
binary = Path(os.getenv("CARGO_TARGET_DIR", root / "target")) / "release/budeul-ade"


def sha(b):
    return hashlib.sha256(b.encode()).hexdigest()


def uid():
    return str(uuid.uuid4())


os.umask(0o077)
env = {
    k: v
    for k, v in os.environ.items()
    if k in ("PATH", "HOME", "TMPDIR", "SHELL", "LANG")
}
with tempfile.TemporaryDirectory() as d:
    a = Path(d) / "scope"
    subprocess.run(
        [
            sys.executable,
            root / "scripts/workspace.py",
            "init",
            a,
            root / "fixtures/claude.py",
            "--ephemeral-port",
        ],
        env=env,
        check=True,
    )
    cfg = a / "config.json"
    secret = secrets.token_hex()
    data = json.loads(cfg.read_text())
    data.update(tools="edit", execution={"approval_sha256": sha(secret)})
    cfg.write_text(json.dumps(data))
    p = subprocess.Popen(
        [binary, "serve", "--config", cfg, "--desktop-pipe"],
        stdout=subprocess.PIPE,
        stdin=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=env,
    )
    try:
        url = p.stdout.readline().decode().strip().removeprefix("listening on ")
        assert url.startswith("http://127.0.0.1:")
        token = (a / "client.token").read_text().strip()
        client = connect(url, token)
        review = connect(url, token + "." + secret)
        with sqlite3.connect(a / "data/sessions.sqlite3") as db:
            for k in range(50):
                sid = uid()
                db.execute(
                    "INSERT INTO sessions(id,request_id) VALUES(?,?)", (sid, uid())
                )
                for i in range(20):
                    tid = uid()
                    db.execute(
                        "INSERT INTO turns(id,session_id,request_id,prompt_hash,status,created_at,finished_at,answer) values(?,?,?,?,?,?,?,?)",
                        (tid, sid, uid(), sha("test"), "succeeded", 1, 2, "OK"),
                    )
                    body = json.dumps(
                        {
                            "version": 1,
                            "turn_id": tid,
                            "session_id": sid,
                            "artifacts": [],
                            "answer_sha256": sha("OK"),
                            "capture": "disabled",
                        }
                    )
                    db.execute(
                        "INSERT INTO artifacts VALUES(?,?,?,?)",
                        (tid, "turn_receipt", sha(body), body),
                    )
                    db.execute(
                        "INSERT INTO events VALUES(?,1,'state','succeeded')", (tid,)
                    )

        def begin():
            p.stdin.write(json.dumps(request).encode() + b"\n")
            p.stdin.flush()

        def end():
            line = p.stdout.readline()
            if not select.select([p.stderr], [], [], 3)[0]:
                raise RuntimeError(
                    "build with --features query-metrics --release first"
                )
            stat = p.stderr.readline().decode().strip()
            assert stat.startswith("snapshot_statements "), stat[:40]
            return len(line) - 1, int(stat.split()[1]), line

        for _ in range(3):
            now = time.monotonic()
            begin()
            size, sql, line = end()
            print(
                "snapshot",
                round((time.monotonic() - now) * 1000, 1),
                "ms",
                size,
                "bytes",
                sql,
                "sql statements",
                flush=True,
            )
            assert (
                sum(
                    s.get("turnCount", len(s.get("turns", [])))
                    for s in json.loads(line)["sessions"]
                )
                == 1000
            )
        for action in ["approval_respond", "turn_cancel"]:
            samples = []
            for trial in range(args.samples):
                sid = client("session_open", request_id=uid())["session_id"]
                tid = client(
                    "turn_start",
                    session_id=sid,
                    request_id="run",
                    prompt="write",
                    options={"permission_mode": "manual"},
                )["turn_id"]
                state = client(
                    "turn_read",
                    session_id=sid,
                    turn_id=tid,
                    view="status",
                    wait_ms=3000,
                )
                assert state["approval"]["target"] == "review.txt"
                begin()
                time.sleep(0.002)
                now = time.monotonic()
                if action == "approval_respond":
                    review(
                        action,
                        session_id=sid,
                        turn_id=tid,
                        approval_id=state["approval"]["approval_id"],
                        decision="deny",
                    )
                else:
                    client(action, session_id=sid, turn_id=tid)
                samples.append((time.monotonic() - now) * 1000)
                end()
                done = client(
                    "turn_read",
                    session_id=sid,
                    turn_id=tid,
                    view="status",
                    wait_ms=3000,
                )
                assert done["status"] in ["cancelled", "succeeded"]
            print(
                action,
                "ms n",
                len(samples),
                "median",
                round(sorted(samples)[(len(samples) - 1) // 2], 1),
                "p95",
                round(sorted(samples)[(len(samples) * 95 - 1) // 100], 1),
                "max",
                round(max(samples), 1),
                flush=True,
            )
    finally:
        p.stdin.close()
        p.wait(timeout=8)
