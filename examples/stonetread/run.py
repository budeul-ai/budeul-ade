#!/usr/bin/env python3
"""Exercise a StoneTread agent against a private, disposable ADE server."""

import argparse
import hashlib
import json
import os
import secrets
import shutil
import sqlite3
import subprocess
import tempfile
from pathlib import Path
from urllib.parse import urlparse

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


def verify_terra(root, old_timeout, marker, answer, fixture, controller_name=None):
    db = sqlite3.connect(root / "data/sessions.sqlite3")
    try:
        rows = db.execute("SELECT request_id,status,answer FROM turns ORDER BY rowid").fetchall()
        assert [(r[0], r[1]) for r in rows] == [("fix", "succeeded"), ("recall", "succeeded")]
        assert db.execute("SELECT closed FROM sessions").fetchall() == [(1,)]
        assert rows[0][2].strip() == "UPDATED"
        assert rows[1][2].strip() == str(old_timeout) == answer.strip()
        result = json.loads((root / "work/retry.json").read_text())
        assert result == {"attempts": 3, "timeoutMs": 2500, "marker": marker}
        patches = db.execute("SELECT turn_id,sha256,body FROM artifacts WHERE kind='patch'").fetchall()
        assert len(patches) == 1
        tid, sha, body = patches[0]
        assert hashlib.sha256(body.encode()).hexdigest() == sha
        receipt = db.execute(
            "SELECT body FROM artifacts WHERE turn_id=? AND kind='turn_receipt'", (tid,)
        ).fetchone()
        assert any(
            a["kind"] == "patch" and a["sha256"] == sha for a in json.loads(receipt[0])["artifacts"]
        )
    finally:
        db.close()
    controller = controller_name or ("Responses fixture" if fixture else "GPT-6.1 Terra")
    print(f"PASS {controller} -> StoneTread -> ADE: edit, unchanged field, patch, recall and close")


def run(model_env, terra=False, fixture=False):
    os.umask(0o077)
    env = dict(os.environ)
    key = env.pop("OPENAI_API_KEY", None)
    env.pop("CLAUDE_CODE_OAUTH_TOKEN", None)
    if terra and (not model_env or not key):
        raise SystemExit("--terra requires OPENAI_API_KEY and --model-env")
    subprocess.run(["cargo", "build", "--locked"], cwd=ROOT, env=env, check=True)
    features = ["--features", "terra"] if terra or fixture else []
    subprocess.run(["cargo", "build", *features], cwd=HERE, env=env, check=True)
    target = os.getenv("CARGO_TARGET_DIR")
    ade = Path(target or ROOT / "target") / "debug/budeul-ade"
    example = Path(target or HERE / "target") / "debug/ade-stonetread"
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / "demo"
        cli = shutil.which("claude") if model_env else ROOT / "fixtures/claude.py"
        if not cli:
            raise SystemExit("Claude Code is required for live mode")
        subprocess.run(
            ["python3", ROOT / "scripts/workspace.py", "init", root, cli], env=env, check=True
        )
        config = root / "config.json"
        cfg = json.loads(config.read_text())
        cfg["worker_features"] = ["sessions"]
        cfg["listen"] = "127.0.0.1:0"
        cfg["timeout_seconds"] = 100
        if model_env:
            cfg["model_env_file"] = str(model_env.resolve(strict=True))
        if terra or fixture:
            # The planner has no workspace access. It must obtain the old value via Claude.
            old_timeout = 10000 + secrets.randbelow(90000)
            marker = secrets.token_hex(6)
            cfg.update(tools="edit", evidence_files=["retry.json"])
            (root / "work/retry.json").write_text(
                json.dumps({"attempts": 1, "timeoutMs": old_timeout, "marker": marker}, indent=2) + "\n"
            )
        config.write_text(json.dumps(cfg))
        child = subprocess.Popen(
            [ade, "serve", "--config", config], stdout=subprocess.PIPE, text=True, env=env
        )
        try:
            url = urlparse(child.stdout.readline().strip().removeprefix("listening on "))
            assert url.hostname == "127.0.0.1"
            env.update(ADE_PORT=str(url.port), ADE_TOKEN_FILE=str(root / "client.token"))
            if terra or fixture:
                if fixture:
                    from responses_fixture import exercise

                    answer = exercise(example, env)
                else:
                    env["OPENAI_API_KEY"] = key
                    result = subprocess.run(
                        [example, "--terra"],
                        env=env,
                        check=True,
                        timeout=240,
                        text=True,
                        stdout=subprocess.PIPE,
                    )
                    answer = result.stdout
                verify_terra(root, old_timeout, marker, answer, fixture)
            else:
                subprocess.run(
                    [example, *(["--live"] if model_env else [])], env=env, check=True, timeout=260
                )
                if not model_env:
                    assert (root / "work/launches").read_text().splitlines() == ["launch", "launch"]
        finally:
            child.terminate()
            child.wait(timeout=10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model-env", type=Path, help="opt in to two real Claude Code turns")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--responses-fixture",
        action="store_true",
        help="exercise the Responses adapter locally with a deterministic SSE server",
    )
    mode.add_argument(
        "--terra", action="store_true", help="use OpenAI GPT-6.1 Terra as the real controller"
    )
    args = parser.parse_args()
    run(args.model_env, args.terra, args.responses_fixture)
