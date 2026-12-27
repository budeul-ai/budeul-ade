#!/usr/bin/env python3
"""Reproducible desktop pipe and MCP measurements with no provider credentials.

Run scripts/benchmark-reference.sh once and build the candidate using
cargo build --locked --release --features query-metrics.
"""

import argparse
import hashlib
import json
import math
import os
import secrets
import select
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import time
import uuid
from pathlib import Path

from smoke import connect

ROOT = Path(__file__).resolve().parents[1]
TARGET = Path(os.getenv("CARGO_TARGET_DIR", ROOT / "target"))


def sha(text):
    return hashlib.sha256(text.encode()).hexdigest()


def uid(n):
    return str(uuid.UUID(int=n + 1))


def seed(db, long):
    # Deterministic identifiers, timestamps and content. Long stays below
    # the 8 MiB output cap so equivalent complete snapshots can be checked.
    for k in range(50):
        sid = uid(k)
        db.execute("insert into sessions(id,request_id) values(?,?)", (sid, sid))
        for i in range(20):
            tid = uid(100 + 20 * k + i)
            text = f"answer-{k}-{i} " + "검토" * 640 if long else "OK"
            db.execute(
                "insert into turns(id,session_id,request_id,prompt_hash,status,created_at,finished_at,answer) values(?,?,?,?,?,?,?,?)",
                (tid, sid, tid, sha("test"), "succeeded", 1, 2, text),
            )
            artifacts = []
            if long:
                patch = (
                    "--- a/guide.md\n+++ b/guide.md\n@@ -1 +1 @@\n-before\n+"
                    + ("edit " * 200)
                    + tid
                    + "\n"
                )
                db.execute(
                    "insert into artifacts values(?,?,?,?)",
                    (tid, "patch", sha(patch), patch),
                )
                artifacts.append({"kind": "patch", "id": tid, "sha256": sha(patch)})
            receipt = json.dumps(
                {
                    "version": 1,
                    "turn_id": tid,
                    "session_id": sid,
                    "status": "succeeded",
                    "artifacts": artifacts,
                    "evidence_withheld": False,
                    "answer_sha256": sha(text),
                    "capture": "patch" if long else "disabled",
                }
            )
            db.execute(
                "insert into artifacts values(?,?,?,?)",
                (tid, "turn_receipt", sha(receipt), receipt),
            )
            db.execute("insert into events values(?,1,'state','succeeded')", (tid,))


class Pipe:
    def __init__(self, child, selection):
        self.child = child
        self.selection = selection

    def begin(self, **args):
        if self.selection:
            args["format"] = "selection"
        request = json.dumps({"name": "state", "arguments": args}).encode() + b"\n"
        self.started = time.monotonic_ns()
        self.child.stdin.write(request)
        self.child.stdin.flush()

    def end(self):
        line = self.child.stdout.readline()
        elapsed = (time.monotonic_ns() - self.started) / 1e6
        if not select.select([self.child.stderr], [], [], 4)[0]:
            raise RuntimeError(
                "Use binaries built with the full-request query-metrics feature"
            )
        stat = self.child.stderr.readline().decode().strip()
        assert stat.startswith("state_statements "), stat[:64]
        return (elapsed, len(line) - 1, int(stat.split()[1])), line

    def state(self, **args):
        self.begin(**args)
        return self.end()


def inventory(rows):
    # Include complete metadata, answers, progress, receipt and patch hashes.
    checked = {}
    for s in rows:
        for t in s["turns"]:
            assert t["output"]["answer"] and not t["output"].get("unverified")
            checked[(s["id"], t["id"])] = sha(json.dumps(t, sort_keys=True))
    return checked


def history_trial(pipe, variant, samples, log, expected, workload, round_id):
    ids = [uid(i) for i in range(50)]
    requests = {
        "serial": [{"session_id": sid, "history": True} for sid in ids],
        "full": [{}],
        "batch": [{"format": "histories", "session_ids": ids}],
    }[variant]
    for attempt in range(samples + 1):
        latest = {}
        total = [0, 0, 0]
        for args in requests:
            metric, raw = pipe.state(**args)
            total = [x + y for x, y in zip(total, metric, strict=True)]
            if attempt == 0:
                result = json.loads(raw)
                rows = result["sessions"]
                if variant == "batch":
                    assert [s["id"] for s in rows] == ids and not result[
                        "output_truncated"
                    ]
                latest.update(inventory(rows[:1] if variant == "serial" else rows))
        if attempt:
            log("all_turns", total)
        else:
            assert len(latest) == 1000
            fingerprint = sha(json.dumps(sorted(latest.items())))
            assert expected.setdefault(workload, fingerprint) == fingerprint
            print(
                "verified 1000 turns",
                workload,
                variant,
                round_id,
                fingerprint,
                flush=True,
            )


def scenario(
    command, root, workload, variant, samples, round_id, record, expected, batch=False
):
    env = {
        k: os.environ[k]
        for k in ("PATH", "HOME", "TMPDIR", "LANG", "SHELL")
        if k in os.environ
    }
    subprocess.run(
        [
            sys.executable,
            ROOT / "scripts/workspace.py",
            "init",
            root,
            ROOT / "fixtures/claude.py",
            "--ephemeral-port",
        ],
        check=True,
        env=env,
        stdout=subprocess.DEVNULL,
    )
    path = root / "config.json"
    secret = secrets.token_hex(32)
    cfg = json.loads(path.read_text())
    cfg.update(tools="edit", execution={"approval_sha256": sha(secret)})
    path.write_text(json.dumps(cfg))
    process = subprocess.Popen(
        [command, "serve", "--config", path, "--desktop-pipe"],
        stdout=subprocess.PIPE,
        stdin=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=env,
    )
    compact = variant in {"selection", "serial"}
    pipe = Pipe(process, compact)

    def log(name, values):
        ms, size, sql = values
        record(
            {
                "workload": workload,
                "variant": variant,
                "round": round_id,
                "operation": name,
                "ms": ms,
                "bytes": size,
                "sql": sql,
            }
        )

    try:
        url = process.stdout.readline().decode().strip().removeprefix("listening on ")
        assert url.startswith("http://127.0.0.1:")
        token = (root / "client.token").read_text().strip()
        worker = connect(url, token)
        reviewer = connect(url, token + "." + secret)
        db = sqlite3.connect(root / "data/sessions.sqlite3", timeout=4)
        with db:
            seed(db, workload == "long")
        if batch:
            history_trial(pipe, variant, samples, log, expected, workload, round_id)
            db.close()
            return
        _, line = pipe.state()
        loaded = json.loads(line)
        assert bool(loaded.get("format")) == compact
        complete = {}
        # Compare all 1,000 reconstructed turns, not just the response length.
        for k in range(50 if compact else 1):
            _, raw = pipe.state(session_id=uid(k), history=True)
            sessions = json.loads(raw)["sessions"]
            complete.update(inventory(sessions[:1] if compact else sessions))
        assert len(complete) == 1000
        fingerprint = sha(json.dumps(sorted(complete.items())))
        if workload in expected:
            assert expected[workload] == fingerprint
        expected[workload] = fingerprint
        print(
            "verified 1000 turns", workload, variant, round_id, fingerprint, flush=True
        )

        for i in range(samples):
            with db:
                db.execute(
                    "update turns set cost_usd=? where id=?", (float(i + 1), uid(1099))
                )
            metric, line = pipe.state()
            log("refresh", metric)
            current = json.loads(line)
            latest = current["sessions"][0]["turns"][0]
            assert latest["cost"] == float(i + 1) and latest["output"]["answer"]
            metric, raw = pipe.state(revision=current["revision"])
            assert json.loads(raw) is None
            log("unchanged", metric)
            metric, raw = pipe.state(
                known_turn_id=latest["id"], output_digest=latest.get("outputDigest")
            )
            if compact:
                assert json.loads(raw)["sessions"][0]["turns"][0]["outputUnchanged"]
            log("verified_reuse", metric)
            totals = [0, 0, 0]
            for k in range(50 if compact else 1):
                metric, _ = pipe.state(session_id=uid(k), history=True)
                totals = [x + y for x, y in zip(totals, metric)]
            log("all_turns", totals)

        sid = worker("session_open", request_id="progress")["session_id"]
        tid = worker(
            "turn_start", session_id=sid, request_id="progress", prompt="dashboard-live"
        )["turn_id"]
        for _ in range(250):
            if (root / "work/pids").exists() and db.execute(
                "select count(*) from events where turn_id=? and kind='tool'", (tid,)
            ).fetchone()[0]:
                break
            time.sleep(0.02)
        else:
            raise TimeoutError("CLI fixture was not ready")
        with db:
            for _ in range(30):
                db.execute(
                    "insert into events select ?,max(seq)+1,'assistant',? from events where turn_id=?",
                    (tid, "a" * 1024, tid),
                )
        _, raw = pipe.state(session_id=sid)
        last = json.loads(raw)["sessions"][0]["turns"][0]
        cursor = last["events"]
        for i in range(samples):
            with db:
                db.execute(
                    "insert into events select ?,max(seq)+1,'assistant',? from events where turn_id=?",
                    (tid, str(i), tid),
                )
            metric, raw = pipe.state(
                session_id=sid, known_turn_id=tid, after_seq=cursor
            )
            turn = json.loads(raw)["sessions"][0]["turns"][0]
            progress = turn["output"]["progress"]
            assert progress[-1]["text"] == str(i)
            if compact:
                assert len(progress) == 1 and turn["output"]["afterSeq"] == cursor
            cursor = turn["events"]
            log("progress", metric)
        (root / "work/release").touch()
        assert (
            worker(
                "turn_read", session_id=sid, turn_id=tid, view="status", wait_ms=4500
            )["status"]
            == "succeeded"
        )
        db.close()
        for op in ("approval_respond", "turn_cancel"):
            for i in range(samples):
                sid = worker("session_open", request_id=f"{op}-{i}")["session_id"]
                tid = worker(
                    "turn_start",
                    session_id=sid,
                    request_id="run",
                    prompt="write",
                    options={"permission_mode": "manual"},
                )["turn_id"]
                state = worker(
                    "turn_read",
                    session_id=sid,
                    request_id="run",
                    view="status",
                    wait_ms=4000,
                )
                assert state["approval"]["target"] == "review.txt"
                pipe.begin()
                time.sleep(0.002)
                now = time.monotonic_ns()
                if op == "approval_respond":
                    reviewer(
                        op,
                        session_id=sid,
                        turn_id=tid,
                        approval_id=state["approval"]["approval_id"],
                        decision="deny",
                    )
                else:
                    worker(op, session_id=sid, turn_id=tid)
                log(op, ((time.monotonic_ns() - now) / 1e6, None, None))
                pipe.end()
                status = worker(
                    "turn_read",
                    session_id=sid,
                    turn_id=tid,
                    view="status",
                    wait_ms=4500,
                )["status"]
                assert status in ("cancelled", "succeeded")
    finally:
        process.stdin.close()
        process.wait(timeout=12)


def summarize(rows):
    for key in sorted({(r["workload"], r["operation"], r["variant"]) for r in rows}):
        group = [
            r for r in rows if (r["workload"], r["operation"], r["variant"]) == key
        ]
        fields = {}
        for field in ["ms", "bytes", "sql"]:
            values = sorted(r[field] for r in group if r[field] is not None)
            if values:
                fields[field] = [
                    round(statistics.median(values), 3),
                    round(values[math.ceil(0.95 * len(values)) - 1], 3),
                ]
        print(*key, len(group), json.dumps(fields), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--samples", type=int, default=20, choices=range(1, 61), metavar="1..60"
    )
    parser.add_argument(
        "--batch-history",
        action="store_true",
        help="Compare 50 selection calls and full snapshot on 0.1.4 with the 0.1.5 histories request",
    )
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--raw", type=Path, required=True)
    parser.add_argument(
        "--reference", type=Path, default=ROOT / "target/bench-ref/release/budeul-ade"
    )
    parser.add_argument("--candidate", type=Path, default=TARGET / "release/budeul-ade")
    parser.add_argument("--workload", choices=["short", "long", "both"], default="both")
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("at least one round is required")
    os.umask(0o077)
    rows = []
    expected = {}
    variants = (
        ["serial", "full", "batch"]
        if args.batch_history
        else ["reference", "full", "selection"]
    )
    with args.raw.open("x") as output:

        def record(row):
            rows.append(row)
            print(json.dumps(row), file=output, flush=True)

        for r in range(args.rounds):
            for workload in (
                ["short", "long"] if args.workload == "both" else [args.workload]
            ):
                # Rotate the order each round to reduce warm-cache bias.
                for j in range(len(variants)):
                    variant = variants[(j + r) % len(variants)]
                    baseline = (
                        variant in {"serial", "full"}
                        if args.batch_history
                        else variant == "reference"
                    )
                    exe = args.reference if baseline else args.candidate
                    with tempfile.TemporaryDirectory() as tmp:
                        scenario(
                            exe.resolve(),
                            Path(tmp).resolve() / "scope",
                            workload,
                            variant,
                            args.samples,
                            r + 1,
                            record,
                            expected,
                            args.batch_history,
                        )
    summarize(rows)


if __name__ == "__main__":
    main()
