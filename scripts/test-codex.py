#!/usr/bin/env python3
"""Run a real, logged-in Codex CLI against ADE. The default Claude side is offline."""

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

ROOT = Path(__file__).resolve().parents[1]


def run_controller(url, token, folder, prompt):
    env = dict(os.environ, ADE_MCP_BEARER=token)
    allowed = [
        "workspace_capabilities",
        "session_list",
        "session_open",
        "turn_start",
        "turn_read",
        "session_close",
    ]
    mutable = {"session_open", "turn_start", "session_close"}
    # Only this disposable server is enabled. Let Codex check the server's
    # read-only hints for queries, with scoped approval for the three mutations.
    policy = [
        f'mcp_servers.ade.tools.{name}.approval_mode="{mode}"'
        for name in allowed
        for mode in ["approve" if name in mutable else "writes"]
    ]
    command = [
        "codex",
        "exec",
        "--ephemeral",
        "--ignore-user-config",
        "--no-read-memories",
        "--no-subagents",
        "--skip-git-repo-check",
        "--sandbox",
        "read-only",
        "--web-search",
        "disabled",
        "--effort",
        "low",
        "--json",
        "-c",
        f'mcp_servers.ade.url="{url}"',
        "-c",
        'mcp_servers.ade.bearer_token_env_var="ADE_MCP_BEARER"',
        "-c",
        "mcp_servers.ade.required=true",
        "-c",
        "mcp_servers.ade.enabled_tools=" + json.dumps(allowed),
        *[arg for setting in policy for arg in ("-c", setting)],
        "-c",
        'shell_environment_policy.exclude=["ADE_MCP_BEARER"]',
        "-",
    ]
    result = subprocess.run(
        command,
        cwd=folder,
        env=env,
        input=prompt,
        text=True,
        capture_output=True,
        timeout=210,
        check=False,
    )
    calls = []
    failed = False
    for line in result.stdout.splitlines():
        try:
            record = json.loads(line)
        except ValueError:
            continue
        item = record.get("item", {})
        if record.get("type") == "item.completed":
            if item.get("type") == "mcp_tool_call":
                assert item["server"] == "ade"
                calls.append(item["tool"])
                if item.get("error"):
                    failed = True
                    detail = str(item["error"])
                    print("MCP error", "approval required" if "approval" in detail else "call failed")
            elif item.get("type") == "command_execution":
                raise RuntimeError("Unexpected host shell call")
    print("Codex MCP tool calls", calls, flush=True)
    if result.returncode or not calls or failed:
        # Only show diagnostic categories, never the process environment or raw transport.
        errors = result.stderr + result.stdout
        for hint in (
            "Unauthorized",
            "401",
            "not trusted",
            "initialization failed",
            "failed to start",
            "rate limit",
            "not supported",
            "timed out",
            "requires approval",
            "unrecognized",
            "unknown field",
            "invalid_request",
        ):
            if hint.lower() in errors.lower():
                print("Diagnostic", hint)
        raise RuntimeError(f"Codex failed or skipped MCP (exit {result.returncode})")
    return calls


def verify_edit(db, root):
    observed = json.loads((root / "work/retry.json").read_text())
    assert observed == {"attempts": 3, "timeoutMs": 2500, "backoff": "linear"}
    rows = db.execute("SELECT turn_id,body,sha256 FROM artifacts WHERE kind='patch'").fetchall()
    assert len(rows) == 1
    tid, patch, sha = rows[0]
    assert hashlib.sha256(patch.encode()).hexdigest() == sha
    receipt = json.loads(
        db.execute(
            "SELECT body FROM artifacts WHERE kind='turn_receipt' AND turn_id=?", (tid,)
        ).fetchone()[0]
    )
    assert receipt["capture"] == "patch" and receipt["status"] == "succeeded"
    assert any(a["kind"] == "patch" and a["sha256"] == sha for a in receipt["artifacts"])
    print("PASS Codex -> ADE MCP -> Claude Code, independent JSON and patch digest verification")


def trial(model_env, edit):
    os.umask(0o077)
    binary = Path(os.getenv("CARGO_TARGET_DIR", ROOT / "target")) / "debug/budeul-ade"
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        controller = folder / "controller"
        controller.mkdir()
        root = folder / "job"
        cli = shutil.which("claude") if model_env else ROOT / "fixtures/claude.py"
        subprocess.run(["python3", ROOT / "scripts/workspace.py", "init", root, cli], check=True)
        config = root / "config.json"
        cfg = json.loads(config.read_text())
        cfg.update(listen="127.0.0.1:0", timeout_seconds=90, allow_followups=True,
                   worker_features=["sessions"])
        if model_env:
            cfg["model_env_file"] = str(model_env.resolve(strict=True))
        if edit:
            cfg.update(tools="edit", evidence_files=["retry.json"])
            (root / "work/retry.json").write_text('{"attempts":1,"timeoutMs":500,"backoff":"linear"}\n')
        config.write_text(json.dumps(cfg))
        marker = "willow-" + secrets.token_hex(4)
        one = f"Remember {marker} for this conversation only. Reply only ACK. Do not use tools."
        two = "What marker did I ask you to remember? Reply with the marker only. Do not use tools."
        agent_prompt = f"""Use ONLY the ade MCP tools to control a disposable Claude Code session.
Do not run shell commands, read the host filesystem or use other integrations.
Check workspace capabilities. Open a session with request_id dogfood and label Codex handoff.
Run exactly two instructions, sequentially in that session. For the first issue turn_start twice
with the same request_id one and exactly the same prompt, simulating a dropped response.
Verify that the same turn_id is returned. Inspect session_list to recover the latest turn.
Use turn_read with view status and wait_ms 4000 until terminal, then read view answer.
First prompt (without quotes): "{one}"
On success, start request_id two with this exact prompt (without quotes): "{two}"
Wait and read the second answer. Close the idle session. Report both IDs, both answers and replay result.
If an operation fails, report its error. Never start a replacement session."""
        if edit:
            agent_prompt = """You are the host agent. Use ONLY the ade MCP tools to delegate this job to Claude Code.
No shell, other integrations or access to the host filesystem. This is a disposable assignment.
Inspect capabilities and create one new conversation. Use one coding turn to change retry.json in that
workspace to three attempts and a 2.5 second timeout. Preserve the existing format, unit and other fields.
Ask Claude Code to use only Read and Edit, and report the resulting values. Check the terminal outcome,
answer and patch reference using ADE. Close the idle conversation. Report verified facts and limitations.
If execution is uncertain do not issue another coding turn."""
        server = subprocess.Popen(
            [binary, "serve", "--config", config], text=True, stdout=subprocess.PIPE
        )
        try:
            url = server.stdout.readline().strip().removeprefix("listening on ")
            assert urlparse(url).hostname == "127.0.0.1"
            calls = run_controller(
                url, (root / "client.token").read_text().strip(), controller, agent_prompt
            )
            assert {"workspace_capabilities", "session_open", "session_close", "turn_read"} <= set(calls)
            db = sqlite3.connect(root / "data/sessions.sqlite3")
            assert db.execute("SELECT closed FROM sessions").fetchall() == [(1,)]
            rows = db.execute("SELECT request_id,status,answer FROM turns ORDER BY rowid").fetchall()
            if edit:
                assert len(rows) == 1 and rows[0][1] == "succeeded"
                verify_edit(db, root)
                db.close()
                return
            assert calls.count("turn_start") == 3 and "session_list" in calls
            assert [(k, s) for k, s, _ in rows] == [("one", "succeeded"), ("two", "succeeded")]
            assert db.execute(
                "SELECT count(*) FROM events WHERE kind='state' AND text='running'"
            ).fetchone() == (2,)
            if model_env:
                assert rows[0][2].strip() == "ACK" and rows[1][2].strip() == marker
            else:
                assert rows[1][2] == one + " -> " + two
                assert (root / "work/launches").read_text().splitlines() == ["launch", "launch"]
            db.close()
            print(
                "PASS Codex -> ADE MCP ->",
                "Claude Code" if model_env else "offline CLI",
                "two turns, replay and close",
            )
        finally:
            server.terminate()
            server.wait(timeout=10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--model-env", type=Path, help="use real Claude Code with this private operator file"
    )
    parser.add_argument(
        "--edit", action="store_true", help="ask Codex to plan and delegate a real JSON edit"
    )
    args = parser.parse_args()
    if args.edit and not args.model_env:
        parser.error("--edit requires --model-env")
    trial(args.model_env, args.edit)
