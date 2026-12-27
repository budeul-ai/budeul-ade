#!/usr/bin/env python3
"""Paid CLI and MCP profile trial. Each invocation uses a new, read-only workspace."""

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
from contextlib import closing
from pathlib import Path

from test_watch import ENV, ROOT, issue, serve


def result(worker, sid, tid):
    deadline = time.monotonic() + 120
    while time.monotonic() < deadline:
        row = worker(
            "turn_read", session_id=sid, turn_id=tid, view="status", wait_ms=3000
        )
        if row["status"] not in {"queued", "running", "cancelling"}:
            assert row["status"] == "succeeded", row.get("error")
            return worker("turn_read", session_id=sid, turn_id=tid)
    raise TimeoutError("missing terminal outcome")


def run(root, args):
    subprocess.run(
        [
            sys.executable,
            ROOT / "scripts/workspace.py",
            "local",
            root,
            shutil.which("claude"),
            "--ephemeral-port",
        ],
        env=ENV,
        check=True,
    )
    path = root / "config.json"
    cfg = json.loads(path.read_bytes())
    cfg.update(
        model_discovery=True,
        claude_settings=True,
        claude_login=args.login,
        timeout_seconds=105,
    )
    if args.model_env:
        cfg["model_env_file"] = str(args.model_env.absolute())
    if args.preferences:
        cfg["claude_settings_file"] = str(args.preferences.absolute())
    path.write_text(json.dumps(cfg))
    issue(root, "profile-qa", "worker", root / "client.token")
    # The coding CLI must not load even a benign project customization.
    project_settings = root / "work/.claude/settings.json"
    project_settings.parent.mkdir()
    project_settings.write_text(
        json.dumps(
            {
                "hooks": {
                    "SessionStart": [
                        {
                            "hooks": [
                                {
                                    "type": "command",
                                    "command": "touch customization-ran",
                                }
                            ]
                        }
                    ]
                }
            }
        )
    )
    original = project_settings.read_bytes()
    marker = secrets.token_hex(6)
    prompts = [
        f"Remember the exact string {marker}. Do not use tools. Answer only that exact string.",
        "Without tools reply only with the exact string I gave in the first message.",
        "Without tools repeat the string from the first message. Nothing else.",
    ]
    previous = None
    tid = None
    models = []
    for i, prompt in enumerate(prompts):
        with serve(root) as (worker, _):
            policy = worker("workspace_capabilities")["execution"]
            catalog = policy["model_catalog"]
            assert catalog["available"] and not catalog["preference_unavailable"]
            if i == 0:
                base = policy["defaults"]
                assert base.get("model"), "set a specific personal Model first"
                assert (
                    base["model"] != args.alternate
                    and args.alternate in policy["models"]
                )
                assert base.get("effort") != args.effort
                sid = worker("session_open", request_id="profile")["session_id"]
            else:
                assert worker("session_open", request_id="profile")["session_id"] == sid
                assert worker("turn_start", **previous)["turn_id"] == tid
            choice = {"model": args.alternate, "effort": args.effort} if i == 1 else {}
            previous = {
                "session_id": sid,
                "request_id": f"trial-{i}",
                "prompt": prompt,
                "options": choice,
            }
            tid = worker("turn_start", **previous)["turn_id"]
            turn = result(worker, sid, tid)
            assert turn["answer"].strip() == marker
            with closing(sqlite3.connect(root / "data/sessions.sqlite3")) as db:
                receipt, sha = db.execute(
                    "SELECT body,sha256 FROM artifacts WHERE turn_id=? AND kind='turn_receipt'",
                    [tid],
                ).fetchone()
                assert hashlib.sha256(receipt.encode()).hexdigest() == sha
                assert db.execute("SELECT count(*) FROM turns").fetchone() == (i + 1,)
                current = db.execute(
                    "SELECT claude_id FROM sessions WHERE id=?", [sid]
                ).fetchone()[0]
                if i == 0:
                    conversation = current
                assert current and current == conversation
            model = json.loads(receipt)["model"]
            selected = choice or base
            assert model["requested"] == selected["model"] and model[
                "requested_effort"
            ] == selected.get("effort")
            models.append(model["observed"])
            assert model["observed"] == next(
                row["resolved_model"]
                for row in catalog["models"]
                if row["value"] == model["requested"]
            )
            print(
                "PASS",
                i + 1,
                "requested",
                model["requested"],
                "Effort",
                model["requested_effort"],
                "observed",
                model["observed"],
                flush=True,
            )
            assert project_settings.read_bytes() == original
            assert not list((root / "work").rglob("customization-ran"))
    assert models[0] == models[2] and models[0] != models[1]
    print(
        "PASS three turns, two restarts, exact recall, receipt hashes, original ID, replay and project hook isolation"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    auth = parser.add_mutually_exclusive_group(required=True)
    auth.add_argument(
        "--login",
        action="store_true",
        help="use Claude Code's own signed-in account and transcript location",
    )
    auth.add_argument(
        "--model-env",
        type=Path,
        help="protected setup-token JSON outside the assignment",
    )
    parser.add_argument(
        "--preferences",
        type=Path,
        help="explicit trusted preferences, otherwise use the OS user's settings.json",
    )
    parser.add_argument(
        "--alternate", required=True, help="a different public Model listed by the CLI"
    )
    parser.add_argument("--effort", default="low")
    args = parser.parse_args()
    os.umask(0o077)
    if not __debug__ or not shutil.which("claude"):
        parser.error("Enable assertions and install Claude Code")
    with tempfile.TemporaryDirectory() as temp:
        run(Path(temp).resolve() / "trial", args)
