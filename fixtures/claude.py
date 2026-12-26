#!/usr/bin/env python3
"""Strict local test double. No provider, git or network access."""
import json
import os
import signal
from pathlib import Path
import subprocess
import sys
import time
import uuid


def emit(kind, **fields):
    print(json.dumps({"type": kind, **fields}), flush=True)


def main():
    argv = sys.argv[1:]
    for option in (
        "-p", "--verbose", "--bare", "--restricted", "--strict-mcp-config",
        "--disable-slash-commands",
    ):
        assert option in argv
    assert argv[argv.index("--output-format") + 1] == "stream-json"
    assert argv[argv.index("--permission-mode") + 1] == "dontAsk"
    assert "--continue" not in argv and "HOST_CANARY" not in os.environ
    access = os.environ["BUDEUL_ADE_ACCESS"]
    assert access in ("read", "edit")
    assert ("Edit" in argv[argv.index("--tools") + 1]) == (access == "edit")
    prompt = sys.stdin.read()
    if prompt.startswith("patch"):
        assert "Bash(ade-test-unit)" in argv
    else:
        assert "Bash" not in argv[argv.index("--tools") + 1]
    assert prompt and prompt not in argv
    home = Path.home()
    assert home != Path.cwd()
    assert Path(os.environ["CLAUDE_CONFIG_DIR"]) == home / ".claude"
    workspace = Path.cwd()
    with (workspace / "launches").open("a", encoding="utf-8") as log:
        log.write("launch\n")
    previous = home / "previous"
    if "--resume" in argv:
        stored = json.loads(previous.read_text())
        session = argv[argv.index("--resume") + 1]
        assert session == stored["session"]
        answer = f"{stored['message']} -> {prompt}"
    else:
        assert not previous.exists()
        session = str(uuid.uuid4())
        answer = prompt
    previous.write_text(json.dumps({"session": session, "message": prompt}))
    emit("system", subtype="init", session_id=session)
    print("STDERR_CANARY", file=sys.stderr)
    if prompt in ("orphan-pipe", "orphan-null"):
        # The CLI exits first. Its child outlives the leader and ignores TERM.
        out = None if prompt == "orphan-pipe" else subprocess.DEVNULL
        child = subprocess.Popen([sys.executable, "-c",
            "import signal,time; signal.signal(signal.SIGTERM, signal.SIG_IGN); time.sleep(12)"],
            stdout=out, stderr=subprocess.DEVNULL)
        (workspace / "pids").write_text(json.dumps([os.getppid(), os.getpid(), child.pid]))
    if prompt == "wait" or prompt == "crash":
        child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(20)"])
        def terminate(_signal, _frame):
            child.terminate()
            child.wait()
            raise SystemExit(0)

        signal.signal(signal.SIGTERM, terminate)
        (workspace / "pids").write_text(json.dumps([os.getppid(), os.getpid(), child.pid]))
        try:
            for _ in range(200):
                if (workspace / "release").exists():
                    break
                time.sleep(0.05)
        finally:
            child.terminate()
            child.wait()
    if prompt.startswith("patch"):
        (workspace / "demo.txt").write_text("after\n")
        (workspace / "new.txt").write_text("new file\n")
        (workspace / "unlisted.txt").write_text("UNLISTED_CANARY")
        emit("assistant", message={"content": [
            {"type": "tool_use", "id": "test1", "name": "Bash", "input": {"command": "ade-test-unit"}},
            {"type": "tool_use", "id": "test2", "name": "Bash", "input": {"command": "different"}},
        ]})
        line = "Authorization: Bearer LOG_CANARY" if prompt == "patch-secret" else "2 tests passed"
        emit("user", message={"content": [
            {"type": "tool_result", "tool_use_id": "test1", "is_error": False, "content": line},
            {"type": "tool_result", "tool_use_id": "test2", "content": "OTHER_CANARY"},
        ]})
    if prompt == "private":
        answer = "Authorization: Bearer SENSITIVE_CANARY"
    if prompt == "no-result":
        return
    if prompt == "bad-json":
        print("not JSON")
        return
    if prompt == "too-large":
        print("x" * (2 * 1024 * 1024 + 1))
        return
    if prompt == "mismatch":
        session = str(uuid.uuid4())
    for i in range(70 if prompt == "pages" else 1):
        emit("assistant", message={"content": [
            {"type": "text", "text": f"Step {i + 1}"},
            {"type": "thinking", "thinking": "HIDDEN_CANARY"},
            {"type": "tool_use", "input": {"value": "ARGUMENT_CANARY"}},
        ]})
    denied = [{"tool_name": "Read", "tool_input": "DENIED_CANARY"}] if prompt == "denied" else []
    emit("result", session_id=session, subtype="success", is_error=False, result=answer,
         permission_denials=denied, total_cost_usd=0.0123)
    if prompt == "bad-exit":
        sys.exit(1)


if __name__ == "__main__":
    main()
