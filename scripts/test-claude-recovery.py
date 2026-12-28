#!/usr/bin/env python3
"""Paid, opt-in Claude Code recovery checks on a new, disposable assignment."""

import argparse
import hashlib
import json
import os
import secrets
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
from contextlib import closing, contextmanager
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import urlparse

from smoke import connect

ROOT = Path(__file__).resolve().parents[1]
ENV = {
    k: os.environ[k]
    for k in ("HOME", "PATH", "LANG", "TMPDIR", "SHELL")
    if k in os.environ
}
PROMPT = (
    "Use Write exactly once to create trial.txt in the current folder with only OK. "
    "If denied, stop immediately and say DENIED. Use no other tools."
)


@contextmanager
def listener(binary, root, secret):
    process = subprocess.Popen(
        [binary, "serve", "--config", root / "config.json"],
        env=ENV,
        stdout=subprocess.PIPE,
        text=True,
    )
    try:
        url = process.stdout.readline().strip().removeprefix("listening on ")
        endpoint = urlparse(url)
        assert endpoint.hostname == "127.0.0.1" and endpoint.port
        token = (root / "client.token").read_text().strip()
        yield (
            connect(url, token),
            connect(
                url,
                token + "." + secret
                if secret
                else (root / "review.token").read_text().strip(),
            ),
            str(endpoint.port),
        )
    finally:
        process.terminate()
        process.wait(timeout=10)


def wait(client, sid, key, *, pending=False):
    deadline = time.monotonic() + 110
    while time.monotonic() < deadline:
        row = client(
            "turn_read", session_id=sid, request_id=key, view="status", wait_ms=3000
        )
        if row.get("approval"):
            assert pending and row["phase"] == "waiting_for_approval"
            return row
        if row["status"] not in ("running", "queued", "cancelling"):
            assert not pending, (row["status"], row.get("error"))
            return row
    raise TimeoutError("Claude Code did not reach the expected phase")


def provider_id(root, sid):
    with closing(sqlite3.connect(root / "data/sessions.sqlite3")) as db:
        return db.execute(
            "SELECT claude_id FROM sessions WHERE id=?", (sid,)
        ).fetchone()[0]


def prepare(root, model, mode, binary, managed):
    subprocess.run(
        [
            sys.executable,
            ROOT / "scripts/workspace.py",
            "init" if managed else "local",
            root,
            shutil.which("claude"),
            "--ephemeral-port",
        ],
        check=True,
        env=ENV,
    )
    secret = secrets.token_hex(32) if managed else None
    path = root / "config.json"
    cfg = json.loads(path.read_text())
    cfg.update(
        tools="edit",
        model_env_file=str(model),
        allow_followups=True,
        worker_features=["legacy_resume"],
        timeout_seconds=100,
        evidence_files=["trial.txt"],
        execution={
            "models": {"fast": "sonnet"},
            "defaults": {"model": "fast", "effort": "low"},
            "require_approval": True,
            "approval_seconds": 8 if mode == "expire" else 55,
        },
    )
    if secret:
        cfg["execution"]["approval_sha256"] = hashlib.sha256(
            secret.encode()
        ).hexdigest()
    path.write_text(json.dumps(cfg))
    if not managed:
        assert not (root / "lease.json").exists()
        for role, name in [("worker", "client.token"), ("reviewer", "review.token")]:
            subprocess.run(
                [
                    binary,
                    "access",
                    "issue",
                    "--config",
                    path,
                    "--client",
                    role,
                    "--role",
                    role,
                    "--token-out",
                    root / name,
                ],
                env=ENV,
                check=True,
                timeout=10,
            )
    return secret


def snapshot(root, expected_version):
    # Only our own disposable assignment. Never print private identity or content.
    with closing(sqlite3.connect(root / "data/sessions.sqlite3")) as db:
        assert db.execute("PRAGMA quick_check").fetchall() == [("ok",)]
        assert db.execute("PRAGMA user_version").fetchone() == (expected_version,)
        tables = [
            x[0]
            for x in db.execute(
                "SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%'"
            )
        ]
        if expected_version >= 4:
            assert db.execute("SELECT count(*) FROM client_access").fetchone() == (0,)
        records = {
            t: db.execute(
                'SELECT * FROM "' + t.replace('"', '""') + '" ORDER BY rowid'
            ).fetchall()
            for t in tables
            if t != "client_access"
        }
        for body, sha in db.execute("SELECT body,sha256 FROM artifacts"):
            assert hashlib.sha256(body.encode()).hexdigest() == sha
    files = {
        p.relative_to(root): hashlib.sha256(p.read_bytes()).hexdigest()
        for folder in ("work", "homes")
        for p in (root / folder).rglob("*")
        if p.is_file() and not p.is_symlink()
    }
    assert any(p.suffix == ".jsonl" for p in files)
    return (
        records,
        files,
        (root / "lease.json").read_bytes(),
        (root / "config.json").read_bytes(),
    )


def trial(args, root):
    mode = args.mode
    old = args.old or args.binary
    secret = prepare(root, args.model_env, mode, args.binary, bool(args.old))
    marker = secrets.token_hex(6)
    with listener(old, root, secret) as (worker, _, _):
        sid = worker("session_open", request_id="trial")["session_id"]
        if mode == "deny":
            worker(
                "turn_start",
                session_id=sid,
                request_id="remember",
                prompt=f"Remember the conversation marker {marker}. Use no tools. Reply only OK.",
            )
            assert wait(worker, sid, "remember")["status"] == "succeeded"
            provider = provider_id(root, sid)
            assert provider
        turn = {"session_id": sid, "request_id": "pause", "prompt": PROMPT}
        tid = worker("turn_start", **turn)["turn_id"]
        original = wait(worker, sid, "pause", pending=True)["approval"]
        assert (original["tool"], original["target"]) == ("Write", "trial.txt")
        followup = {"session_id": sid, "turn_id": tid, "request_id": "never"}
        assert (
            worker(
                "turn_followup",
                action="queue",
                prompt="Do not promote after a failure.",
                **followup,
            )["delivery"]
            == "pending"
        )

    # The old listener is gone. Connect through the freshly issued endpoint.
    with listener(old, root, secret) as (worker, reviewer, port):
        assert wait(worker, sid, "pause", pending=True)["approval"] == original
        review = {
            "session_id": sid,
            "turn_id": tid,
            "approval_id": original["approval_id"],
        }
        if args.prior_version != "0.1.3":
            preview = reviewer("approval_read", **review)
            assert preview["preview"] == "available" and not preview["stale"]
            assert "+++ b/trial.txt" in preview["diff"] and "+OK" in preview["diff"]
            review["review_id"] = preview["review_id"]
        if mode == "rotate":
            # There must be one exact, complete Write to our empty test file.
            assert preview["tool"] == "Write" and preview["target"] == "trial.txt"
            assert preview["diff"].splitlines() in [
                ["--- /dev/null", "+++ b/trial.txt", "@@ -0,0 +1 @@", "+OK"],
                [
                    "--- /dev/null",
                    "+++ b/trial.txt",
                    "@@ -0,0 +1 @@",
                    "+OK",
                    r"\ No newline at end of file",
                ],
            ]
            fresh = root / "next.token"
            subprocess.run(
                [
                    args.binary,
                    "access",
                    "rotate",
                    "--config",
                    root / "config.json",
                    "--client",
                    "worker",
                    "--expect",
                    "1",
                    "--token-out",
                    fresh,
                ],
                check=True,
                env=ENV,
                timeout=10,
            )
            try:
                worker("turn_cancel", session_id=sid, turn_id=tid)
            except HTTPError as denied:
                assert denied.code == 401
            else:
                raise AssertionError("former worker retained cancellation authority")
            fresh.replace(root / "client.token")
            worker = connect(
                f"http://127.0.0.1:{port}/mcp",
                (root / "client.token").read_text().strip(),
            )
            assert wait(worker, sid, "pause", pending=True)["approval"] == original
            reviewer("approval_respond", **review, decision="allow")
        elif mode == "deny":
            target = dict(**review, decision="deny")
            assert reviewer("approval_respond", **target) == reviewer(
                "approval_respond", **target
            )
        else:
            subprocess.run(
                [args.stonetread, f"--{mode}-pending"],
                env=dict(
                    ENV,
                    ADE_TOKEN_FILE=str(root / "client.token"),
                    ADE_PORT=port,
                    ADE_TRIAL_TURN=tid,
                ),
                check=True,
                timeout=45,
                cwd=root,
            )
            try:
                reviewer("approval_respond", **review, decision="allow")
            except AssertionError as err:
                assert str(err) == "approval_inactive"
            else:
                raise AssertionError("late approval succeeded")
        result = wait(worker, sid, "pause")
        outcome = {
            "rotate": ("succeeded", None),
            "deny": ("failed", "permission_denied"),
            "cancel": ("cancelled", "cancelled"),
            "expire": ("failed", "approval_expired"),
        }[mode]
        assert (result["status"], result.get("error")) == outcome
        if mode == "rotate":
            assert (root / "work/trial.txt").read_bytes() in (b"OK", b"OK\n")
            print(
                "PASS replaced worker received 401, running turn completed its approved Write, old follow-up discarded",
                flush=True,
            )
        else:
            assert not (root / "work/trial.txt").exists()
        assert (
            worker("turn_followup", action="status", **followup)["delivery"]
            == "discarded"
        )
        assert not list((root / "data").glob("preview-*.json"))
        assert any(a["kind"] == "turn_receipt" for a in result["artifacts"])

    before = snapshot(root, 3) if args.prior_version == "0.1.5" else None
    with listener(args.binary, root, secret) as (worker, _, _):
        if before:
            assert snapshot(root, 4) == before
            print(
                "PASS v0.1.5 schema 3 to 4, all existing rows, receipts, files, CLI history, policy and managed grant preserved",
                flush=True,
            )
        info = worker("session_list")["sessions"][0]
        assert info["session_id"] == sid
        assert worker("turn_start", **turn)["turn_id"] == tid
        assert wait(worker, sid, "pause")["artifacts"] == result["artifacts"]
        if mode == "deny":
            if args.prior_version == "0.1.3":
                assert info["status"] == "closed" and info["resume_turn_id"] == tid
                assert (
                    worker("session_resume", session_id=sid, turn_id=tid)["status"]
                    == "open"
                )
            else:
                assert info["status"] == "open" and result["session_open"]
            worker(
                "turn_start",
                session_id=sid,
                request_id="recall",
                prompt="Return only the original conversation marker, with no extra words. Use no tools or files.",
                options={"permission_mode": "plan"},
            )
            assert wait(worker, sid, "recall")["status"] == "succeeded"
            assert (
                worker("turn_read", session_id=sid, request_id="recall", view="answer")[
                    "answer_chunk"
                ].strip()
                == marker
            )
            assert provider_id(root, sid) == provider
            print(
                "PASS continued with original Claude conversation and private marker",
                flush=True,
            )
        elif mode == "rotate":
            assert info["status"] == "open"
        else:
            assert info["status"] == "closed" and "resume_turn_id" not in info
        with closing(sqlite3.connect(root / "data/sessions.sqlite3")) as db:
            assert db.execute("SELECT count(*) FROM turns").fetchone()[0] == (
                3 if mode == "deny" else 1
            )
            assert db.execute("SELECT count(*) FROM approvals").fetchone()[0] == 1
        print(
            f"PASS {mode}, listener restart while waiting, queue discarded, file outcome verified, preserved receipt and no duplicate turn",
            flush=True,
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model-env", type=Path, required=True)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/debug/budeul-ade")
    parser.add_argument(
        "--old", type=Path, help="v0.1.3 or v0.1.5 binary for the first two listeners"
    )
    parser.add_argument(
        "--mode", choices=["deny", "cancel", "expire", "rotate"], default="deny"
    )
    parser.add_argument(
        "--stonetread",
        type=Path,
        default=ROOT / "examples/stonetread/target/debug/ade-stonetread",
    )
    args = parser.parse_args()
    os.umask(0o077)
    if not __debug__ or not shutil.which("claude"):
        parser.error("Enable Python assertions and install Claude Code")
    args.binary = args.binary.resolve(strict=True)
    args.model_env = args.model_env.resolve(strict=True)
    if args.model_env.stat().st_mode & 0o077:
        parser.error("Supply an owner-only model environment file")
    args.prior_version = None
    if args.old:
        if args.mode != "deny":
            parser.error("Only denial recovery supports an older daemon")
        args.old = args.old.resolve(strict=True)
        version = subprocess.check_output(
            [args.old, "--version"], env=ENV, text=True
        ).strip()
        if version not in {"budeul-ade 0.1.3", "budeul-ade 0.1.5"}:
            parser.error("Supply a v0.1.3 or v0.1.5 binary")
        args.prior_version = version.split()[-1]
    if args.mode in {"cancel", "expire"}:
        args.stonetread = args.stonetread.resolve(strict=True)
    with tempfile.TemporaryDirectory() as tmp:
        trial(args, Path(tmp).resolve() / "trial")


if __name__ == "__main__":
    main()
