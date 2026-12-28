#!/usr/bin/env python3
"""Paid, opt-in QA. Controller and reviewer use separate StoneTread runtimes."""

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

from run import HERE, ROOT, verify_terra


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model-env", required=True, type=Path)
    parser.add_argument("--planner", choices=("claude-planner", "terra"), required=True)
    args = parser.parse_args()
    os.umask(0o077)
    model = args.model_env.resolve(strict=True)
    cli = shutil.which("claude")
    if not cli or model.stat().st_mode & 0o077:
        parser.error(
            "Install Claude Code and provide an owner-only model environment file"
        )
    env = {
        k: os.environ[k]
        for k in ("HOME", "PATH", "LANG", "TMPDIR", "SHELL")
        if k in os.environ
    }
    if args.planner == "terra" and not os.getenv("OPENAI_API_KEY"):
        parser.error("Terra requires OPENAI_API_KEY")
    subprocess.run(["cargo", "build", "--locked"], cwd=ROOT, env=env, check=True)
    binary = ROOT / "target/debug/budeul-ade"
    example = HERE / "target/debug/ade-stonetread"
    planner = example
    build = ["cargo", "build", "--features", args.planner, "--bin", "ade-stonetread"]
    if args.planner == "claude-planner":
        planner = example.parent / "examples/ade-stonetread-dev"
        build.extend(["--example", planner.name])
    subprocess.run(build, cwd=HERE, env=env, check=True)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / "demo"
        subprocess.run(
            [
                "python3",
                ROOT / "scripts/workspace.py",
                "init",
                root,
                cli,
                "--ephemeral-port",
            ],
            env=env,
            check=True,
        )
        config = root / "config.json"
        cfg = json.loads(config.read_text())
        cfg["worker_features"] = ["sessions"]
        secret = secrets.token_hex(32)
        cfg.update(
            timeout_seconds=120,
            tools="edit",
            model_env_file=str(model),
            evidence_files=["retry.json"],
            execution={
                "models": {"fast": "sonnet"},
                "require_approval": True,
                "approval_sha256": hashlib.sha256(secret.encode()).hexdigest(),
                "approval_seconds": 45,
                "extensions": {
                    "qa": {"kind": "context", "text": "Keep answers concise."}
                },
                "profiles": {
                    "development": {
                        "permission_mode": "manual",
                        "model": "fast",
                        "extensions": ["qa"],
                        "max_turns": 8,
                    }
                },
            },
        )
        config.write_text(json.dumps(cfg))
        marker = secrets.token_hex(6)
        original = 10000 + secrets.randbelow(90000)
        (root / "work/retry.json").write_text(
            json.dumps({"attempts": 1, "timeoutMs": original, "marker": marker}) + "\n"
        )
        token = root / "client.token"
        reviewer = root / "review.token"
        reviewer.write_text(token.read_text().strip() + "." + secret)
        daemon = subprocess.Popen(
            [binary, "serve", "--config", config],
            cwd=root,
            stdout=subprocess.PIPE,
            text=True,
            env=env,
        )
        review = None
        try:
            url = urlparse(
                daemon.stdout.readline().strip().removeprefix("listening on ")
            )
            assert url.hostname == "127.0.0.1" and url.port
            env.update(ADE_PORT=str(url.port))
            review = subprocess.Popen(
                [example, "--review-only"],
                cwd=root,
                env=dict(
                    env,
                    ADE_TOKEN_FILE=str(reviewer),
                    ADE_TRIAL_ORIGINAL=str(original),
                    ADE_TRIAL_MARKER=marker,
                ),
            )
            controller = dict(env, ADE_TOKEN_FILE=str(token), ADE_EXECUTION_TRIAL="1")
            if args.planner == "terra":
                controller["OPENAI_API_KEY"] = os.environ["OPENAI_API_KEY"]
            else:
                controller.update(
                    ADE_LIVE_CLAUDE=cli,
                    CLAUDE_CODE_OAUTH_TOKEN=json.loads(model.read_text())[
                        "CLAUDE_CODE_OAUTH_TOKEN"
                    ],
                )
            result = subprocess.run(
                [planner, "--" + args.planner],
                cwd=root,
                env=controller,
                stdout=subprocess.PIPE,
                text=True,
                timeout=360,
                check=False,
            )
            with sqlite3.connect(root / "data/sessions.sqlite3") as db:
                states = db.execute(
                    "SELECT status,error FROM turns ORDER BY rowid"
                ).fetchall()
                print("Recorded outcomes", states, flush=True)
                assert result.returncode == 0 and review.wait(timeout=15) == 0
                records = [
                    json.loads(r[0])
                    for r in db.execute(
                        "SELECT effective FROM turn_settings ORDER BY rowid"
                    )
                ]
                assert len(records) == 2 and records[0]["profile"] == "development"
                assert all(
                    r["options"].get("effort") == "low"
                    and r["options"]["model"] == "fast"
                    and r["options"]["extensions"] == ["qa"]
                    for r in records
                )
                assert [r["options"]["permission_mode"] for r in records] == [
                    "manual",
                    "plan",
                ]
                approvals = db.execute(
                    "SELECT tool,target,decision FROM approvals"
                ).fetchall()
                assert approvals and all(
                    a == ("Edit", "retry.json", "allow") for a in approvals
                )
                print(
                    "PASS independent approvals, session profile and turn overrides",
                    len(approvals),
                )
            verify_terra(
                root,
                original,
                marker,
                result.stdout,
                False,
                controller_name=args.planner,
            )
        finally:
            if review and review.poll() is None:
                review.terminate()
                review.wait(timeout=10)
            daemon.terminate()
            daemon.wait(timeout=10)


if __name__ == "__main__":
    main()
