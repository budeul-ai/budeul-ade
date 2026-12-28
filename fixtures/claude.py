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


def demo_output(prompt, workspace):
    """Readable offline conversation. The supervisor captures the actual fixture edits."""
    def progress(text):
        emit("assistant", message={"content": [{"type": "text", "text": text}]})

    if prompt == "demo-review":
        progress("I traced the retry path from the MCP handler to the turn store.")
        return ("The listener can lose the reply after starting a turn. "
                "On reconnect, the same request reaches `submit` a second time. "
                "I’ll add a lookup before dispatch and a replay test.")
    if prompt == "demo-storage":
        progress("I checked the transaction boundary around turn creation.")
        return "The execution slot is reserved inside the write transaction. Readers can use a WAL snapshot."
    if prompt == "demo-output":
        progress("Reviewed the stream parser and the receipt format.")
        return "Assistant messages and terminal answers are recorded separately. Raw tool inputs stay out of the transcript."
    assert prompt == "demo-fix"
    progress("I found the duplicate launch in `src/retry.rs`. The retry path creates a new turn even when the request already has a result.")
    (workspace / "src/retry.rs").write_text(
        "pub fn submit(key: Key) -> Turn {\n"
        "    if let Some(turn) = find(&key) {\n"
        "        return turn;\n"
        "    }\n"
        "    reserve_and_run(key)\n"
        "}\n")
    progress("I added a lookup before dispatch and a regression test that sends the same request twice.")
    (workspace / "tests/retry.rs").write_text(
        "#[test]\n"
        "fn replay_returns_original_turn() {\n"
        "    let key = Key::new();\n"
        "    let first = submit(key.clone());\n"
        "    assert_eq!(submit(key), first);\n"
        "    assert_eq!(launches(), 1);\n"
        "}\n")
    emit("assistant", message={"content": [
        {"type": "tool_use", "id": "unit", "name": "Bash", "input": {"command": "ade-test-unit"}},
    ]})
    emit("user", message={"content": [
        {"type": "tool_result", "tool_use_id": "unit", "is_error": False, "content":
         "running 3 tests\ntest replay_returns_original_turn ... ok\n"
         "test conflicting_prompt_is_rejected ... ok\ntest resume_after_restart ... ok\n\n"
         "test result: ok. 3 passed; 0 failed; 0 ignored"},
    ]})
    return ("**Retries now return the original turn.** A reconnect using the same session and request ID reuses the stored result.\n\n"
            "The new test checks both the returned turn and the number of CLI launches.\n\n"
            "```rust\nassert_eq!(submit(key), first);\nassert_eq!(launches(), 1);\n```\n\n"
            "All three checks passed, including the listener restart case.")


def main():
    argv = sys.argv[1:]
    if "--no-session-persistence" in argv:
        assert all(arg in argv for arg in ("--safe-mode", "--restricted", "--strict-mcp-config", "--disable-slash-commands"))
        assert argv[argv.index("--tools")+1]==""
        assert Path.cwd().name.startswith("catalog-")
        if "--settings" in argv:
            projected=json.loads(argv[argv.index("--settings")+1])
            assert set(projected) <= {"model","effortLevel","modelSettings"}
            assert "CANARY" not in json.dumps(projected)
        requests=[json.loads(line) for line in sys.stdin]
        assert [r["request"]["subtype"] for r in requests]==["list_models","get_settings","initialize"]
        assert all(r["type"]=="control_request" for r in requests)
        state=Path.cwd().parent
        with (state/"probe-count").open("a") as log:
            log.write("1\n")
        if (state/"unsupported").exists():
            print("older CLI unsupported CANARY")
            return
        rows=[
            {"value":"default","resolvedModel":"claude-sonnet-5-6","displayName":"Default (recommended)"},
            {"value":"sonnet","resolvedModel":"claude-sonnet-5-6","supportsEffort":True,"supportedEffortLevels":["low","medium"]},
            {"value":"claude-fable-5-2[1m]","resolvedModel":"claude-fable-5-2","supportsEffort":True,"supportedEffortLevels":["low","xhigh","max"],"supportsAutoMode":False},
            {"value":"future","resolvedModel":"claude-future-8-3","supportsEffort":False},
            {"value":"private-route-CANARY","resolvedModel":"/private/route"},
            {"value":"disabled","resolvedModel":"claude-disabled-8-2","disabled":True},
        ]
        if (state / "omit-sonnet").exists():
            rows = [row for row in rows if row["value"] != "sonnet"]
        for name,body in [("list_models",{"models":rows}),("get_settings",{"applied":{"model":"claude-sonnet-5-6","effort":"medium","apiProvider":"firstParty"}}),("initialize",{"account":"CANARY","claude_code_version":"2.1.354"})]:
            emit("control_response",response={"subtype":"success","request_id":name,"response":body})
        return
    token = os.environ.get("CLAUDE_CODE_OAUTH_TOKEN")
    assert argv.count("--safe-mode") == int(token is not None)
    native = "--setting-sources" in argv
    if native:
        assert not token and argv[argv.index("--setting-sources") + 1] == ""
    assert argv.count("--bare") == int(token is None and not native)
    if token is not None:
        assert token == "CANARY_offline_subscription_fixture"
        assert all(token not in arg for arg in argv)
        assert not any(key.startswith("ANTHROPIC_") for key in os.environ)
        assert "NODE_EXTRA_CA_CERTS" not in os.environ
        assert "Bash" not in argv[argv.index("--tools") + 1]
    for option in (
        "-p", "--verbose", "--restricted", "--strict-mcp-config",
    ):
        assert option in argv
    if "Skill" in argv[argv.index("--tools")+1].split(","):
        assert native and "Skill(demo:review)" in argv and "--disable-slash-commands" not in argv
    else:
        assert "--disable-slash-commands" in argv
    assert argv[argv.index("--output-format") + 1] == "stream-json"
    mode = argv[argv.index("--permission-mode") + 1]
    assert mode in ("dontAsk", "plan", "manual", "acceptEdits", "auto")
    assert "--continue" not in argv and "HOST_CANARY" not in os.environ
    access = os.environ["BUDEUL_ADE_ACCESS"]
    assert access in ("read", "edit")
    assert ("Edit" in argv[argv.index("--tools") + 1]) == (access == "edit")
    if mode == "manual":
        assert argv[argv.index("--permission-prompt-tool")+1] == "stdio"
        assert "Edit" not in argv[argv.index("--allowedTools")+1:]
        prompt = json.loads(sys.stdin.readline())["message"]["content"]
    else:
        prompt = sys.stdin.read()
    if prompt.startswith("subscription-"):
        assert token is not None
    if prompt.startswith("patch"):
        assert "Bash(ade-test-unit)" in argv
    if "Bash" in argv[argv.index("--tools") + 1]:
        assert "Bash(ade-test-unit)" in argv and access == "edit"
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
    if prompt == "inspect-extensions":
        def body(flag):
            path = Path(argv[argv.index(flag)+1])
            assert not path.stat().st_mode & 0o077
            return path.read_text()
        assert "PRIVATE_HINT" in body("--append-system-prompt-file")
        assert not any("PRIVATE_HINT" in arg for arg in argv)
        if native:
            assert "SessionStart" in json.loads(body("--settings"))["hooks"]
            assert "docs" in json.loads(body("--mcp-config"))["mcpServers"]
            assert "mcp__docs__lookup" in argv
            assert "mcp__docs__lookup" in json.loads(body("--agents"))["research"]["tools"]
            assert os.environ.get("ENABLE_TOOL_SEARCH") == "false"
            assert "--plugin-dir" in argv
        answer = "extensions loaded"
    if prompt == "inspect-options":
        def option(flag):
            return argv[argv.index(flag)+1] if flag in argv else None
        answer = json.dumps([option("--model"),option("--effort"),mode,access,option("--max-turns"),option("--max-budget-usd")])
    if mode == "manual":
        payload = {"file_path": str(workspace / "review.txt"), "content": "PRIVATE_INPUT"}
        tool = "Write"
        if prompt in ("review-edit", "review-all"):
            tool = "Edit"
            payload = {"file_path":str(workspace / "review.txt"), "old_string":"before", "new_string":"after",
                       "replace_all":prompt=="review-all"}
        elif prompt == "review-redacted":
            payload["content"]="Authorization: Bearer REDACTED_CANARY"
        elif prompt == "review-large":
            payload["content"]="a"*30000
        emit("control_request", request_id="private-request", request={"subtype":"can_use_tool","tool_name":tool,"input":payload})
        reply = json.loads(sys.stdin.readline())["response"]
        assert reply["request_id"] == "private-request"
        if reply["response"]["behavior"] == "allow":
            assert reply["response"]["updatedInput"] == payload
            if tool=="Edit":
                path = workspace / "review.txt"
                path.write_text(path.read_text().replace("before", "after"))
            else:
                (workspace / "review.txt").write_text("approved")
            answer = "approved"
        else:
            answer = "denied"
    print("STDERR_CANARY", file=sys.stderr)
    if prompt in ("orphan-pipe", "orphan-null"):
        # The CLI exits first. Its child outlives the leader and ignores TERM.
        out = None if prompt == "orphan-pipe" else subprocess.DEVNULL
        child = subprocess.Popen([sys.executable, "-c",
            "import signal,time; signal.signal(signal.SIGTERM, signal.SIG_IGN); time.sleep(12)"],
            stdout=out, stderr=subprocess.DEVNULL)
        (workspace / "pids").write_text(json.dumps([os.getppid(), os.getpid(), child.pid]))
    if prompt == "live-fixture":
        # Provider announcements cannot grant live input to a print-mode integration.
        emit("system", subtype="capabilities", live_input=True)
    if prompt == "steady-progress":
        for step in range(100):
            if (workspace / "release").exists():
                break
            emit("assistant", message={"content": [{"type": "text", "text": f"progress {step}"}]})
            time.sleep(0.08)
    if prompt == "dashboard-live":
        emit("assistant", message={"content": [{"type": "text", "text": "Checking the execution lock."}]})
        emit("assistant", message={"content": [
            {"type": "tool_use", "name": "Read", "input": {"file_path":"ARGUMENT_CANARY"}},
        ]})
        answer = "The execution lock is held by the supervisor."
    if prompt in ("wait", "crash", "live-fixture", "dashboard-live"):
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
        (workspace / "demo.txt").write_text("corrected\n" if prompt == "patch-two" else "after\n")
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
    if prompt.startswith("ADE fixture: update retry.json"):
        settings = json.loads((workspace / "retry.json").read_text())
        (home / "remembered-timeout").write_text(str(settings["timeoutMs"]))
        settings.update(timeoutMs=2500, attempts=3)
        (workspace / "retry.json").write_text(json.dumps(settings, indent=2) + "\n")
        answer = "UPDATED"
    if prompt.startswith("ADE fixture: recall"):
        answer = (home / "remembered-timeout").read_text()
    if prompt == "fix-check":
        (workspace / "demo.txt").write_text("after\n")
        (workspace / "unlisted.txt").write_text("UNLISTED_CANARY")
    if prompt == "subscription-leak":
        # Never write a real environment value, even if used outside the test.
        fake = "CANARY_offline_subscription_fixture"
        assert token == fake
        emit("assistant", message={"content": [
            {"type": "text", "text": "x" * 4088 + fake[:10]},
            {"type": "text", "text": fake[10:]},
        ]})
        print(fake, file=sys.stderr)
        (workspace / "demo.txt").write_text(fake)
        answer = fake
    if prompt == "large-review":
        answer = '한글"\\🙂\n' * 8000
    if prompt == "model-unavailable":
        emit("result", session_id=session, subtype="error_during_execution", is_error=True,
             result="PRIVATE_GATEWAY_CANARY")
        sys.exit(1)
    if prompt == "model-alias":
        emit("assistant", message={"model": "canonical-provider-name", "content": []})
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
    if prompt in ("mismatch", "denied-mismatch"):
        session = str(uuid.uuid4())
    if prompt.startswith("demo-"):
        answer = demo_output(prompt, workspace)
    steps = 70 if prompt in ("pages", "large-review") else int(not prompt.startswith("demo-"))
    for i in range(steps):
        emit("assistant", message={"content": [
            {"type": "text", "text": f"Step {i + 1}"},
            {"type": "thinking", "thinking": "HIDDEN_CANARY"},
            {"type": "tool_use", "input": {"value": "ARGUMENT_CANARY"}},
        ]})
    denied = [{"tool_name": "Read", "tool_input": "DENIED_CANARY"}] if prompt in ("denied","denied-bad-exit","denied-mismatch") else []
    emit("result", session_id=session, subtype="success", is_error=False, result=answer,
         permission_denials=denied, total_cost_usd=0.0123)
    if prompt in ("bad-exit","denied-bad-exit"):
        sys.exit(1)


if __name__ == "__main__":
    main()
